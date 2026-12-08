# Co-authoring server: design and deployment guide

This guide explains how to build and run a server that lets several people edit one WordCraft document at
the same time. It covers what the server does, the messages WordCraft would exchange with it, how Block
Authors locks work across the network, and how to deploy the server on a Linux machine.

> **Status, December 2026.** WordCraft has **no network co-authoring client yet**. What exists today is
> local: Review › Protect › Block Authors (`review.blockAuthors`, `review.unblockAll`, `review.blocks`)
> stores locks in the document, refuses other authors' edits inside them, shows them in the margin and
> saves them in .docx files. The server and the client code that talks to it are future work. This
> document is the plan for that work. It is not a description of a feature you can use now.

## 1. What WordCraft already does locally, and what needs the server

| Capability | Today (local) | Needs the server |
|---|---|---|
| Block the selected paragraphs for yourself | Yes: `review.blockAuthors`. The lock is a `w:permStart w:ed="<user name>"` … `w:permEnd` range (ECMA-376 §17.13.7) around whole paragraphs | Telling other people's open copies about the lock at once |
| Refuse edits inside someone else's block | Yes. Every editing command is checked, and a refused edit leaves nothing behind | Enforcement that the user can't get around, done on the server |
| Margin marker with the author's name and a tooltip | Yes | Live updates as other people lock and unlock |
| Unblock All | Yes: `review.unblockAll` removes every block in the file | Only the lock holder, or an owner, may release a lock |
| Locks survive save and reopen | Yes, in .docx | Locks that expire when their holder disconnects |
| Who is in the document, and where their caret is | No | Presence service |
| Two people typing at once, merged | No | Sync service with an operation log or CRDT |
| Identity | The local user name (File › Options › General). Anyone can type any name | Sign-in (OIDC) and signed tokens (JWT) |

The local lock is advisory. Someone who changes their user name to the lock holder's name can edit the
blocked paragraphs. Only a server that knows who each connection belongs to can enforce a lock for real.

## 2. Architecture

```
 ┌──────────────┐   WSS (JSON messages)   ┌────────────────────────────────────────────┐
 │ WordCraft    │◄───────────────────────►│  Reverse proxy (TLS)  nginx / Caddy        │
 │ desktop/web  │                          └───────────────┬────────────────────────────┘
 └──────────────┘                                          │ plain WS on localhost
 ┌──────────────┐                          ┌───────────────▼────────────────────────────┐
 │ WordCraft    │◄────────────────────────►│  Sync server (one process, or several)     │
 │ (2nd author) │                          │   • session hub: one room per document     │
 └──────────────┘                          │   • op log / CRDT merge                    │
                                           │   • presence + Block Authors lock table    │
                                           │   • auth: validates JWT from the IdP       │
                                           └──────┬──────────────────┬─────────────────┘
                                                  │                  │
                                      ┌───────────▼──────┐  ┌────────▼──────────────┐
                                      │ Postgres         │  │ Object storage (S3)   │
                                      │ op log, locks,   │  │ or a directory:       │
                                      │ ACLs, snapshots  │  │ .docx snapshots       │
                                      │ index            │  │                       │
                                      └──────────────────┘  └───────────────────────┘
                                                  ▲
                                      ┌───────────┴──────┐
                                      │ Identity provider│  (Keycloak, Authentik, Entra ID,
                                      │ (OIDC)           │   Google Workspace, Okta…)
                                      └──────────────────┘
```

* **Clients.** WordCraft keeps its own copy of the document and applies changes locally first, so typing
  never waits for the network. It sends each change to the server and applies the changes other people
  make when they arrive.
* **Sync server.** It keeps one *room* per open document. A room holds the document's current revision
  number, the people connected to it and their locks. It puts every change into one order, saves it,
  and sends it to everyone in the room.
* **Document storage.** The operation log and the lock table go in Postgres. Snapshots (a whole .docx
  every N operations) go in S3-compatible storage, or a directory for a small installation.
* **Authentication.** People sign in with your identity provider over OpenID Connect. WordCraft gets an
  access token (a JWT) and sends it when it connects. The server checks the token and reads the user's
  id and display name from it.

## 3. What runs on the server

### 3.1 WebSocket sync service

* One endpoint, for example `wss://docs.example.com/v1/docs/{docId}`.
* One task per connection reads messages, checks them and forwards them to the room.
* The room is the only place where operations are given an order: one task per room, fed by a channel.
  There are no locks shared between threads.
* To run more than one server process, send every connection for one document to the same process.
  Hash `docId` at the proxy, or keep a room directory in Postgres or Redis.

### 3.2 Operation log (or CRDT) per document

You can use either model. Pick one and use it for every document.

* **Server-ordered operation log (recommended to start).** Each client change is an operation
  (`insertText`, `deleteRange`, `setParaProps`, `insertObject`…) made against a known revision `base`.
  The room transforms it against the operations accepted since `base` (operational transformation),
  gives it revision `base + k + 1`, saves it and sends it out. This is simpler to reason about, and it
  fits Block Authors well, because the server sees every operation before anyone else does.
* **CRDT (for example a sequence CRDT per paragraph).** Clients can merge changes without the server
  putting them in order, so offline editing gets easier. On the other hand, locks become hints that
  every client has to respect, because the server no longer judges each change before others see it.

Table `ops(doc_id, rev, author_id, op jsonb, created_at)`, with primary key `(doc_id, rev)`.

### 3.3 Presence and locks service (Block Authors)

The room keeps this in memory and copies it to Postgres so it survives a restart:

* **Presence:** who is connected, their display name and colour, and their caret or selection.
  Presence is never saved in the document.
* **Locks:** `locks(doc_id, lock_id, holder_id, holder_name, first_para_id, last_para_id, granted_at,
  lease_until)`. A lock covers a range of paragraphs. Paragraphs are named by **stable paragraph ids**
  that the server assigns, because positions move whenever someone types above them.

### 3.4 Storage

* **Postgres** for the op log, the locks, the document list and the access lists (who may read or write).
* **S3 / MinIO / a directory** for snapshots: `snapshots/{docId}/{rev}.docx`. To open a document, a client
  takes the newest snapshot and then the operations after it.
* **Compaction:** every 500 operations, or after 10 idle minutes, the room writes a snapshot. When the
  snapshot is safely stored, the operations before it can be archived.

### 3.5 Authentication (OIDC / JWT)

* WordCraft signs the user in with the authorization-code flow with PKCE, in the system browser.
* The server checks every token's signature against the identity provider's published keys (JWKS), and
  checks `iss`, `aud`, `exp` and `nbf`. It reads `sub` as the user id and `name` as the display name.
* The server checks the access list on `join` (`read` or `write` for `docId`) and again on every `op`
  and `lock`.
* Tokens expire. When the client refreshes its token, it sends `{"type":"auth","token":…}` on the open
  connection, without reconnecting.

## 4. Wire protocol

Messages are JSON text frames over WSS, one object per frame. Every message has `type`. A message sent
by the client may have `id`; the server's reply to it carries the same value in `re`. Positions are
`{"para": "<stable paragraph id>", "off": <UTF-8 byte offset>}`.

### Client → server

```json
{"type": "join", "id": 1, "doc": "d_8f2c", "token": "<JWT>", "client": "wordcraft/0.21", "haveRev": 1840}
```
`haveRev` is optional. It is the revision the client already has, so the server sends only what came
after it.

```json
{"type": "presence", "caret": {"para": "p_19", "off": 42}, "anchor": {"para": "p_19", "off": 30}}
```

```json
{"type": "op", "id": 7, "base": 1843, "ops": [
  {"kind": "insertText", "at": {"para": "p_19", "off": 42}, "text": "quarterly "},
  {"kind": "deleteRange", "from": {"para": "p_20", "off": 0}, "to": {"para": "p_20", "off": 5}}
]}
```

```json
{"type": "lock", "id": 8, "first": "p_19", "last": "p_23"}
{"type": "unlock", "id": 9, "lock": "l_51"}
{"type": "unlockAll", "id": 10}
{"type": "heartbeat"}
```
`unlockAll` releases only the sender's own locks, unless the sender is the document's owner.

### Server → client

```json
{"type": "snapshot", "re": 1, "rev": 1843, "format": "docx", "url": "https://docs.example.com/s/…", "sha256": "…",
 "opsSince": [{"rev": 1841, "author": "u_ada", "ops": [ … ]}],
 "locks": [{"lock": "l_44", "holder": "u_ada", "name": "Ada Lovelace", "first": "p_3", "last": "p_6", "leaseUntil": "2026-12-08T10:15:00Z"}],
 "presence": [{"user": "u_ada", "name": "Ada Lovelace", "color": "#8a3ffc", "caret": {"para": "p_4", "off": 0}}]}
```
The snapshot link is signed and expires after a short time. Small documents may be sent inline as
`"data": "<base64>"` instead.

```json
{"type": "ack", "re": 7, "rev": 1844}
```
The server accepted the operation and gave it revision 1844. If the server transformed it, the reply
also carries `"ops": [ … ]`, the form that was applied.

```json
{"type": "op", "rev": 1845, "author": "u_grace", "ops": [ … ]}
```
Someone else's change, already in the server's order.

```json
{"type": "presence", "user": "u_grace", "name": "Grace Hopper", "color": "#007d79", "caret": {"para": "p_30", "off": 7}}
{"type": "presence", "user": "u_grace", "left": true}
```

```json
{"type": "lock", "lock": "l_51", "holder": "u_ada", "name": "Ada Lovelace", "first": "p_19", "last": "p_23", "leaseUntil": "2026-12-08T10:20:00Z"}
{"type": "unlock", "lock": "l_51", "reason": "released"}
```
These go to everyone in the room, including the person who asked. `reason` is `released`,
`expired`, `holderLeft` or `owner`.

```json
{"type": "lockDenied", "re": 8, "reason": "overlaps", "lock": "l_44", "holder": "u_ada", "name": "Ada Lovelace"}
```
The server refused a lock. `reason` is `overlaps`, `forbidden` (read-only access) or `tooMany`.

```json
{"type": "error", "re": 7, "code": "blocked", "lock": "l_44", "name": "Ada Lovelace",
 "message": "Ada Lovelace has blocked this part of the document"}
```
The server refused an operation. `code` is `blocked`, `stale` (the base is too old, so the client should
fetch a new snapshot), `forbidden`, `invalid` or `tooLarge`.

In WordCraft, a received `lock` and `unlock` would become the same `w:permStart w:ed` ranges that
`review.blockAuthors` makes locally. That way the margin markers, the local refusal and the saved file
work the same way whether a lock came from you or from the network.

## 5. How Block Authors locks are granted and released

1. **Asking.** The client sends `lock` with the first and last paragraph id of the selection.
2. **Granting.** The room grants the lock when no lock held by another user overlaps the range. If the
   sender's own locks overlap it, they are merged into one. The room saves the lock with
   `lease_until = now + 5 minutes` and sends `lock` to everyone in the room.
3. **Refusing.** If another user's lock overlaps the range, the room answers `lockDenied` with the holder's
   name. WordCraft shows "Ada Lovelace has blocked part of the selection".
4. **Enforcing.** Before the room accepts an `op`, it works out which paragraph ids the operation
   touches. That includes paragraphs a deletion removes, and both sides of a paragraph merge. If any of
   them is under another user's lock, the room refuses with `error` `blocked` and does not apply or send
   the operation. The client then undoes its own optimistic copy of the change.
5. **Releasing.** The holder sends `unlock` (Block Authors again) or `unlockAll`. The document's owner may
   release anyone's lock. The room sends `unlock` to everyone.
6. **Leases and disconnects.**
   * While a client is connected, it sends `heartbeat` every 30 seconds. Each heartbeat moves the leases
     of all its locks forward to `now + 5 minutes`.
   * When the connection drops, the room starts a 2-minute grace period. The holder may come back during
     it (a laptop waking up, a network change) and keeps the locks.
   * When the grace period or a lease runs out, the room releases the lock, sends `unlock` with `reason`
     `holderLeft` or `expired`, and logs it.
   * When the server restarts, it reloads the locks from Postgres and keeps the ones whose leases haven't
     run out. Clients reconnect, and any lock nobody comes back for expires on its own.
7. **Saving.** When the server writes a snapshot, it can write the active locks as `w:permStart w:ed`
   ranges, so that a copy downloaded and opened offline still shows who was working where. When the copy
   is uploaded again, the server ignores those ranges. The lock table is the authority.

## 6. Conflict handling

* **Order.** The room gives the order. The first operation to arrive gets the next revision. Each later
  operation is transformed against the ones accepted since its `base`.
* **Text.** Inserts at the same position are ordered by author id, so every client ends with the same
  text. A deletion that overlaps another deletion removes the union of the two ranges.
* **Structure.** "Split paragraph", "merge paragraphs" and "insert table row" are operations of their
  own, with their own transform rules. A split keeps the paragraph id on the first half and creates a
  new id for the second.
* **Formatting.** Character and paragraph properties are set per property and per range, and the later
  revision wins. Two people making the same text bold produce the same result.
* **Stale clients.** If `base` is older than the oldest operation the room still keeps in memory (for
  example 10,000 revisions back), the room answers `stale`. The client then fetches a snapshot and
  replays its own unsent changes on top of it, as a new local edit.
* **Undo.** Undo is per user. It undoes only that user's own operations, by sending their inverses as new
  operations. It never rewinds the shared document.
* **Locks reduce conflicts.** Parts that someone is actively rewriting can be blocked, so the transform
  rules are a safety net rather than an everyday event.

## 7. Security

* **TLS only.** WordCraft must refuse `ws://` except for `localhost` while developing.
* **Check every message.** Enforce size limits (for example 1 MB per frame and 10,000 operations per
  message), check that every paragraph id exists, and check that offsets fall on UTF-8 character
  boundaries. Treat every field as hostile.
* **Authorization on every operation, not only on join.** Access can be revoked while someone is
  connected: the room checks the access list again every minute and closes connections that lost it.
* **Rate limits** per connection and per user, for operations and lock requests. Cap the number of locks
  one user may hold in one document (for example 50).
* **No document content in logs.** Log ids, revisions and sizes only.
* **Encryption at rest:** Postgres with disk encryption, and S3 with server-side encryption. Snapshot links
  are signed and expire after a few minutes.
* **Tokens:** short-lived access tokens (5–15 minutes), refreshed in the background. Never put a token in a
  URL.
* **Origin checks** for the web client: accept the WebSocket upgrade only from your own origins.
* Report security problems in the server through the repository's private security advisory, never in a
  public issue.

## 8. Deploying on a Linux server, step by step

The steps below assume a fresh Ubuntu 24.04 or Debian 12 machine and the domain `docs.example.com`.

### 8.1 Prepare the machine

```sh
sudo apt update && sudo apt upgrade -y
sudo apt install -y nginx certbot python3-certbot-nginx postgresql ufw
sudo ufw allow OpenSSH && sudo ufw allow 'Nginx Full' && sudo ufw enable
sudo adduser --system --group --home /var/lib/wordcraft-sync wordcraft-sync
```

### 8.2 Database

```sh
sudo -u postgres createuser wordcraft_sync --pwprompt
sudo -u postgres createdb -O wordcraft_sync wordcraft_sync
```
The server runs its own schema migrations at startup (tables `documents`, `acl`, `ops`, `locks`,
`snapshots`).

### 8.3 Configuration

`/etc/wordcraft-sync/config.toml`, readable only by the service user (`chmod 640`, group `wordcraft-sync`):

```toml
listen = "127.0.0.1:8787"
database_url = "postgres://wordcraft_sync:CHANGE_ME@localhost/wordcraft_sync"
snapshot_store = "file:///var/lib/wordcraft-sync/snapshots"   # or "s3://bucket/prefix"
oidc_issuer = "https://id.example.com/realms/main"
oidc_audience = "wordcraft"
lock_lease_secs = 300
disconnect_grace_secs = 120
max_frame_bytes = 1048576
```
Keep the database password and any S3 keys in an environment file, `/etc/wordcraft-sync/env`
(`chmod 600`), not in the TOML file or in Git.

### 8.4 Run it with systemd

`/etc/systemd/system/wordcraft-sync.service`:

```ini
[Unit]
Description=WordCraft co-authoring sync server
After=network-online.target postgresql.service
Wants=network-online.target

[Service]
User=wordcraft-sync
Group=wordcraft-sync
EnvironmentFile=/etc/wordcraft-sync/env
ExecStart=/usr/local/bin/wordcraft-sync --config /etc/wordcraft-sync/config.toml
Restart=on-failure
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/var/lib/wordcraft-sync
PrivateTmp=true

[Install]
WantedBy=multi-user.target
```

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now wordcraft-sync
journalctl -u wordcraft-sync -f
```

### 8.5 …or run it with Docker Compose

```yaml
services:
  sync:
    image: registry.example.com/wordcraft-sync:1.0
    restart: unless-stopped
    env_file: /etc/wordcraft-sync/env
    volumes:
      - /etc/wordcraft-sync/config.toml:/config.toml:ro
      - snapshots:/var/lib/wordcraft-sync/snapshots
    command: ["--config", "/config.toml"]
    ports: ["127.0.0.1:8787:8787"]
    depends_on: [db]
  db:
    image: postgres:16
    restart: unless-stopped
    environment:
      POSTGRES_USER: wordcraft_sync
      POSTGRES_DB: wordcraft_sync
      POSTGRES_PASSWORD_FILE: /run/secrets/db_password
    secrets: [db_password]
    volumes: [pgdata:/var/lib/postgresql/data]
secrets:
  db_password:
    file: /etc/wordcraft-sync/db_password
volumes:
  snapshots:
  pgdata:
```
In this setup, set `database_url` to the host `db` instead of `localhost`.

### 8.6 Reverse proxy with TLS (nginx)

`/etc/nginx/sites-available/wordcraft-sync`:

```nginx
map $http_upgrade $connection_upgrade { default upgrade; '' close; }

server {
    server_name docs.example.com;
    location /v1/ {
        proxy_pass http://127.0.0.1:8787;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_read_timeout 120s;      # longer than the heartbeat interval
        client_max_body_size 50m;     # snapshot uploads
    }
}
```

```sh
sudo ln -s /etc/nginx/sites-available/wordcraft-sync /etc/nginx/sites-enabled/
sudo nginx -t && sudo systemctl reload nginx
sudo certbot --nginx -d docs.example.com      # gets the certificate and renews it automatically
```
Caddy works too. Its configuration is just `docs.example.com { reverse_proxy /v1/* 127.0.0.1:8787 }`,
and it gets and renews the certificate itself.

### 8.7 Backups

* **Postgres:** a nightly `pg_dump -Fc wordcraft_sync > /backup/wordcraft_sync-$(date +%F).dump`, from a
  systemd timer or cron. For point-in-time recovery, also archive the write-ahead log continuously
  (pgBackRest or WAL-G).
* **Snapshots:** turn on bucket versioning and replication (S3), or `restic`/`borg` the snapshot
  directory every night.
* **Keep** 7 daily, 4 weekly and 12 monthly backups. Copy at least one of them off the machine.
* **Test a restore every month** on a scratch machine. Restore the dump, point a test server at it, and
  open a document.

### 8.8 Upgrades and monitoring

* Deploy a new binary or image, then restart. Clients reconnect and resume from `haveRev`, and leases plus
  the grace period keep locks through a short restart.
* Expose `/healthz` (process up, database reachable) for the proxy or an uptime checker. Expose
  `/metrics` (rooms, connections, operations per second, refused operations, locks held) for Prometheus,
  bound to localhost only.

## 9. Minimal reference server, in outline

The outline below is Rust-flavoured pseudo-code. It is **not** part of the WordCraft workspace. A real
server would live in its own repository and would use an async runtime, a WebSocket library, a Postgres
client and a JWT library. Each of these needs the usual licence check before it is adopted.

```rust
// main: load config, connect to Postgres, start the HTTP + WebSocket listener.
async fn main() {
    let cfg = Config::load(args.config)?;
    let db = Db::connect(&cfg.database_url).await?;
    db.migrate().await?;
    let jwks = Jwks::fetch(&cfg.oidc_issuer).await?;          // refreshed every hour
    let hub = Hub::new(db.clone(), SnapshotStore::open(&cfg.snapshot_store)?);
    serve(cfg.listen, move |ws, doc_id| connection(ws, doc_id, hub.clone(), jwks.clone())).await;
}

// One task per connection: authenticate, join the room, then forward messages both ways.
async fn connection(ws: WebSocket, doc: DocId, hub: Hub, jwks: Jwks) {
    let Join { token, have_rev, .. } = ws.recv_json().await?;
    let user = jwks.verify(&token)?;                           // sub, name; checks exp/aud/iss
    let room = hub.room(doc).await;                            // spawns the room task if needed
    let (to_client, mut from_room) = channel();
    room.send(RoomMsg::Join { user: user.clone(), have_rev, to_client }).await;
    loop {
        select! {
            msg = ws.recv_json() => match msg? {
                Client::Op { id, base, ops } => room.send(RoomMsg::Op { user: user.id, id, base, ops }).await,
                Client::Lock { id, first, last } => room.send(RoomMsg::Lock { user: user.clone(), id, first, last }).await,
                Client::Unlock { id, lock } => room.send(RoomMsg::Unlock { user: user.id, id, lock }).await,
                Client::Presence(p) => room.send(RoomMsg::Presence { user: user.id, p }).await,
                Client::Heartbeat => room.send(RoomMsg::Heartbeat { user: user.id }).await,
            },
            out = from_room.recv() => ws.send_json(&out?).await?,
        }
    }
    // on exit (error or close): room.send(RoomMsg::Left { user: user.id })
}

// One task per document: the only place operations are ordered and locks are decided.
async fn room(doc: DocId, db: Db, mut inbox: Receiver<RoomMsg>) {
    let mut state = db.load_room(doc).await?;   // rev, recent ops, paragraph ids, locks
    let mut tick = interval(Duration::from_secs(10));
    loop {
        select! {
            Some(msg) = inbox.recv() => match msg {
                RoomMsg::Join { user, have_rev, to_client } => {
                    to_client.send(state.snapshot_since(have_rev));
                    state.members.insert(user.id, Member::new(user, to_client));
                    state.cancel_grace(user.id);
                    state.broadcast_presence(user.id);
                }
                RoomMsg::Op { user, id, base, ops } => {
                    let ops = match state.transform_since(base, ops) {
                        Ok(ops) => ops,
                        Err(Stale) => { state.reply(user, error(id, "stale")); continue }
                    };
                    if let Some(lock) = state.locks.blocking(&ops, user) {
                        state.reply(user, error_blocked(id, lock)); continue
                    }
                    let rev = state.apply(&ops)?;                       // also updates paragraph ids
                    db.append_op(doc, rev, user, &ops).await?;
                    state.reply(user, ack(id, rev));
                    state.broadcast_except(user, op(rev, user, &ops));
                    if state.should_snapshot() { state.spawn_snapshot(); }
                }
                RoomMsg::Lock { user, id, first, last } => match state.locks.grant(&user, first, last) {
                    Ok(lock) => { db.save_lock(doc, &lock).await?; state.broadcast(lock_msg(&lock)); }
                    Err(Overlap(other)) => state.reply(user.id, lock_denied(id, &other)),
                },
                RoomMsg::Unlock { user, id, lock } => {
                    if state.locks.release(user, lock).is_ok() {
                        db.delete_lock(doc, lock).await?;
                        state.broadcast(unlock_msg(lock, "released"));
                    }
                }
                RoomMsg::Heartbeat { user } => state.locks.extend_leases(user, LEASE),
                RoomMsg::Left { user } => state.start_grace(user, GRACE),
                RoomMsg::Presence { user, p } => state.broadcast_presence_update(user, p),
            },
            _ = tick.tick() => {
                for lock in state.locks.expired(now()) {                // lease or grace ran out
                    db.delete_lock(doc, lock.id).await?;
                    state.broadcast(unlock_msg(lock.id, lock.reason()));
                }
                if state.members.is_empty() && state.idle_for() > IDLE { state.snapshot_and_close().await; break }
            }
        }
    }
}
```

## 10. What WordCraft needs on the client side (future work)

1. A `collab` module in the engine that turns the effects of each local command into operations, and
   applies the operations it receives, keeping the undo history per user.
2. Stable paragraph ids in the document model, kept through editing and written to the files they are
   saved in.
3. A connection in the app: sign-in, a reconnect loop with `haveRev`, an offline queue, and a status
   indicator.
4. Block Authors switched over to the network: `review.blockAuthors` sends `lock` and waits for the reply
   before making the local range, and `lockDenied` and `error: blocked` show as the same messages the
   local check shows today.
5. Presence drawn on the page: other people's carets and selections, in their colours, with their names.

Until those exist, Block Authors works within one machine and one file. It marks the paragraphs, refuses
other user names' edits in them, and keeps the blocks in the saved .docx.
