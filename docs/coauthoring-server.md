# Co-authoring server: running it, the protocol, and what is MVP

Several people can edit one WordCraft document at the same time through a co-authoring server.
WordCraft ships a small reference server, `wordcraft-coauthor-server` (`apps/wordcraft-coauthor-server`),
and a client in the desktop app and `wordcraft-cli` (`crates/coauthor`). This guide says how to run the
server, how to put it behind TLS, what goes over the wire, and what this first version does not do.

> **Status, December 2026: a working minimal version (MVP).** Paragraphs are merged as whole paragraphs,
> with the later edit winning. Only the body's paragraphs and tables are shared. Read section 7 before
> you rely on it.

## 1. What is shared and how

* **The unit is a block of the body**: a paragraph, or a whole table. Each block has a stable id that the
  session keeps beside the body (`crates/engine/src/coauthor/sync.rs`); the document model itself has no
  paragraph ids. Ids are `<client id>.<n>`, so two clients never make the same one.
* **Operations** are `insert` (a new block after another), `delete` and `replace` (the block's whole
  content and formatting). After every command WordCraft compares the body with what it last sent and
  turns the difference into operations (`coauthor/diff.rs`). Enter in the middle of a paragraph keeps
  the paragraph's id on the first half and inserts the second; merging two paragraphs replaces the first
  and deletes the second.
* **The server orders operations.** Each accepted batch gets the next revision number and goes to everyone
  in the room. A client keeps the server's state as last confirmed, and its own operations the server
  hasn't confirmed yet; its document is always the confirmed state with its own operations replayed on top,
  by the same rules the server applies them with. So once nothing is pending, every copy is the server's.
* **Conflicts: the later operation wins.** When two people change the same block at once, the one the
  server receives second replaces the first. The server tells the author whose edit was replaced
  (`overwritten`), and WordCraft shows it in the status bar and announces it to screen readers. A change to
  a block someone else deleted is dropped, and its author is told.
* **Undo stays yours.** Remote changes are not undo steps. They are also applied to the undo steps that still
  hold the blocks they change, so Undo takes back only your own edits and never someone else's.
* **Block Authors goes through the server while connected.** Review › Protect › Block Authors asks the server
  for a lock over the selected paragraphs; the server grants it to everyone (or refuses, naming the holder).
  Every client refuses local edits inside another author's lock, and the server refuses them too
  (`refused`, code `blocked`), so a lock holds even against a modified client. A new paragraph the holder
  makes inside the lock joins it. A lock ends when its holder unblocks it, or when its lease runs out:
  clients send a heartbeat every few seconds, each heartbeat extends the holder's leases, and a disconnected
  author's locks go once the lease ends (120 seconds by default), so a short network drop keeps them.

## 2. Build and run the reference server

```sh
cargo build --release -p wordcraft-coauthor-server
# A shared secret: everyone who knows it may connect; the name others see is the one each person types.
head -c 32 /dev/urandom | base64 > secret.txt
./target/release/wordcraft-coauthor-server --listen 127.0.0.1:8787 --data-dir ./rooms --secret-file secret.txt
```

Then in WordCraft: File › Share › Co-author on a Server…, address `ws://127.0.0.1:8787/`, the secret as the
token, and any document id (`team-notes`). Plain `ws://` is accepted only to this computer; anything else
must be `wss://` (section 4).

From an agent or a script, use a session that stays open: the MCP server (`wordcraft-cli mcp`) or the
app's control channel. (`wordcraft-cli run` ends when its commands end, which disconnects at once.)

```json
{"command": "share.coauthorConnect", "params": {"url": "wss://docs.example.com/v1/docs", "token": "…", "document": "team-notes"}}
```

The commands are `share.coauthorConnect {url, token, document}`, `share.coauthorDisconnect` and
`share.coauthorStatus` (state, people, locks, unconfirmed operations, recent notices). Headless sessions
apply what arrived at the start of each command; the desktop app does it once a frame.

## 3. Configuration

Flags, or a TOML file given with `--config` (flags win over the file):

```toml
# /etc/wordcraft-coauthor/config.toml
listen = "127.0.0.1:8787"                     # keep it on localhost behind the proxy
data_dir = "/var/lib/wordcraft-coauthor"      # leave out to keep rooms in memory only
tokens_file = "/etc/wordcraft-coauthor/tokens" # or secret_file = "…/secret"
lock_lease_secs = 120                         # how long a lock lasts without a heartbeat
snapshot_every = 200                          # operations between snapshots
max_message_bytes = 33554432                  # largest message, either way
max_locks_per_user = 50
```

| Flag | Meaning |
|---|---|
| `--config FILE` | the TOML file above |
| `--listen ADDR` | where to listen (default `127.0.0.1:8787`) |
| `--data-dir DIR` | where rooms are saved |
| `--secret-file FILE` | a shared secret (at least 16 characters); or set `WORDCRAFT_COAUTHOR_SECRET` |
| `--tokens-file FILE` | one person per line: `token name…` (tokens at least 16 characters, `#` comments) |
| `--lock-lease-secs N`, `--snapshot-every N` | as in the file |

The server refuses to start without a secret or a token file. With a token file the name others see is
the file's, not the one the person typed, so people can't pass as each other; with a shared secret anyone
who has it can pick any name.

**Storage.** One folder per document id under `data_dir`: `snapshot.json` (the document at one revision:
the non-body parts as WordCraft's native JSON, the blocks by id, and the bookkeeping for placing inserts
and recognising resent operations) and `ops.jsonl` (each operation after the snapshot, one line each,
synced to disk before it is acknowledged). Every `snapshot_every` operations a new snapshot is written to a
temporary file, renamed over the old one, and the log is emptied. Back up the folder like any other data
(`restic`, `borg`, a nightly copy). Locks and presence are kept in memory only.

**Health check.** `GET /healthz` (a plain request, not a WebSocket upgrade) answers `200 ok`.

**Logs** go to standard error (`RUST_LOG=warn|info|debug`): connection ids, room ids and revisions, never
document content or tokens.

### systemd

```ini
# /etc/systemd/system/wordcraft-coauthor.service
[Unit]
Description=WordCraft co-authoring server
After=network-online.target
Wants=network-online.target

[Service]
User=wordcraft-coauthor
Group=wordcraft-coauthor
ExecStart=/usr/local/bin/wordcraft-coauthor-server --config /etc/wordcraft-coauthor/config.toml
Restart=on-failure
NoNewPrivileges=true
ProtectSystem=strict
ProtectHome=true
ReadWritePaths=/var/lib/wordcraft-coauthor
PrivateTmp=true

[Install]
WantedBy=multi-user.target
```

```sh
sudo adduser --system --group --home /var/lib/wordcraft-coauthor wordcraft-coauthor
sudo install -m 0755 target/release/wordcraft-coauthor-server /usr/local/bin/
sudo install -d -m 0750 -o root -g wordcraft-coauthor /etc/wordcraft-coauthor
sudo install -m 0640 -o root -g wordcraft-coauthor tokens /etc/wordcraft-coauthor/tokens
sudo systemctl daemon-reload && sudo systemctl enable --now wordcraft-coauthor
journalctl -u wordcraft-coauthor -f
```

## 4. Behind nginx with TLS

The reference server speaks plain WebSocket; the proxy does TLS. WordCraft connects with `wss://`, checking
the certificate against the usual public roots (Mozilla's list), so use a real certificate
(Let's Encrypt).

```nginx
# /etc/nginx/sites-available/wordcraft-coauthor
map $http_upgrade $connection_upgrade { default upgrade; '' close; }

server {
    listen 443 ssl;
    server_name docs.example.com;
    # certbot fills in ssl_certificate and ssl_certificate_key

    location /v1/ {
        proxy_pass http://127.0.0.1:8787;
        proxy_http_version 1.1;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection $connection_upgrade;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_read_timeout 120s;       # longer than the clients' heartbeat interval
        client_max_body_size 32m;      # the largest message (a snapshot)
    }
    location = /healthz { proxy_pass http://127.0.0.1:8787; }
}
```

```sh
sudo ln -s /etc/nginx/sites-available/wordcraft-coauthor /etc/nginx/sites-enabled/
sudo nginx -t && sudo systemctl reload nginx
sudo certbot --nginx -d docs.example.com
```

People then connect to `wss://docs.example.com/v1/docs`. The server accepts any path. Caddy works too:
`docs.example.com { reverse_proxy 127.0.0.1:8787 }`.

## 5. The protocol as implemented (version 1)

WebSocket (RFC 6455) text messages, one JSON object each, told apart by `type`. Why WebSocket rather than
JSON lines over TCP: it goes through ordinary HTTPS proxies (nginx, Caddy, load balancers) with no special
setup, and a browser can speak it, so the web build can join later. The framing is WordCraft's own small
implementation (`crates/coauthor/src/ws.rs`; no WebSocket library), with SHA-1 and Base64 for the handshake.
It handles text and binary messages, fragmentation, ping, pong and close; it offers no extensions
(no compression). Every frame's length is checked against the 32 MiB cap before any of it is kept; reserved
bits, unknown opcodes, long or fragmented control frames, unmasked client frames and masked server frames
are protocol errors and close the connection.

An operation is `{"kind": "insert", "id", "after": id|null, "block"}`, `{"kind": "delete", "id"}` or
`{"kind": "replace", "id", "block"}`. `block` is a WordCraft block in its native JSON (a paragraph with
`text`, `runs`, `props`…, or a table). Ids are 1–64 of `A–Z a–z 0–9 . - _ :`.

### Client → server

| Message | Fields | Meaning |
|---|---|---|
| `join` | `doc`, `token`, `name`, `client`, `haveRev`?, `seed`?, `version` | Must be first, within 10 s. `client` is the client's random id, the same across its reconnects. `haveRev`: the revision it already has. `seed`: `{doc, paras: [{id, block}]}`, the client's document, used only if the room is empty |
| `op` | `seq`, `base`, `ops` | Operations made against revision `base`. `seq` rises with every request of this client |
| `lock` | `seq`, `first`, `last` | Block Authors over the blocks from `first` to `last` |
| `unlock` | `seq`, `lock` | Release one of your locks |
| `unlockAll` | `seq` | Release all your locks |
| `presence` | `para` | The block your caret is in |
| `heartbeat` | | Keeps the connection and your locks' leases alive; answered with a WebSocket pong |

### Server → client

| Message | Fields | Meaning |
|---|---|---|
| `snapshot` | `rev`, `doc`?, `paras`?, `ops`, `locks`, `people`, `you`, `seeded`, `leaseSecs` | The answer to `join`. A new client gets the whole room (`doc` without its body, `paras`). A reconnecting client whose `haveRev` the room still has in its log gets no `paras`, only the `ops` it missed |
| `op` | `rev`, `author`, `name`, `client`, `seq`, `ops` | Someone else's operations, in the server's order, in the form the server applied them |
| `ack` | `seq`, `rev`, `ops`, `dropped`, `overwrote` | Your operations were applied as revision `rev`, in the form `ops` (an insert after a deleted block is placed after the block before it). `dropped`: ids of blocks someone else had deleted. `overwrote`: names whose simultaneous edit yours replaced |
| `refused` | `seq`, `code`, `name`?, `message` | Not applied (`blocked` by `name`'s lock, `invalid`, `tooLarge`); the client undoes its copy |
| `lock` | `lock`, `holder`, `name`, `paras` | A lock was granted or changed (to everyone) |
| `unlock` | `lock`, `reason` | `released`, `expired`, `holderLeft`, `merged` (into a larger lock of the same holder) or `empty` |
| `lockDenied` | `seq`, `reason`, `name`? | `overlaps` (`name` holds part of it), `tooMany`, `invalid` |
| `people` | `people: [{conn, user, name, para}]` | Who is connected, after every change |
| `overwritten` | `by`, `para` | A later edit by `by` replaced yours |
| `error` | `code`, `message` | The server ends the session (`unauthorized`, `badDocument`, `badMessage`, `invalid`); the client does not retry |

**Reconnecting.** The client reconnects by itself, waiting longer each time (up to 30 s). Its operations the
server hasn't acknowledged are sent again after the new `snapshot`; the server recognises ones it already
applied by `client` and `seq` and acknowledges them without applying them twice. Edits made while offline
are queued and sent the same way.

## 6. Security

* Use `wss://` through a proxy with a real certificate. WordCraft refuses `ws://` except to this computer,
  because the token and the document would cross the network in the clear.
* Prefer a token file over a shared secret: names then come from the server. Tokens and secrets are
  compared in constant time and never logged. WordCraft keeps the token in memory only while connected.
* Every message is treated as hostile: sizes are capped, ids checked, and every block must read as a
  WordCraft block before it is stored or sent on. A client too slow to keep up is disconnected rather than
  sent a partial stream.
* Report security problems through the repository's private security advisory, never in a public issue.

## 7. What is MVP and what is not

| Area | Now | Not yet |
|---|---|---|
| Merging | Whole blocks; the later edit of a block wins, the other author is told | Character-level merging (operational transformation or a CRDT inside a paragraph) |
| Conflict resolution | Last writer wins; changes to deleted blocks are dropped with a notice | Showing both versions, or offering the replaced edit back as a tracked change |
| What is shared | The body's paragraphs and tables (a table is one unit) | Headers, footers, footnotes, comments, styles and numbering changed after joining, section setup, and pictures inserted while connected (their image data isn't sent; other copies show a missing picture) |
| Undo | Per author; remote changes are patched into your undo steps where those still hold the same blocks | An undo step whose block was later rewritten wholesale by a command may still bring an older version back (which is then sent as a new edit) |
| Joining | The first client's document seeds the room; later clients replace their open document with the room's | Merging a local copy into an existing room |
| Presence | Names in the status bar and the dialog | Other people's carets and selections drawn on the page |
| Locks | Server-granted, leased, enforced on the server and in every client, kept through short drops | Locks surviving a server restart; an owner who can release anyone's lock |
| Identity | A shared secret, or a token file naming each person | Sign-in with OIDC and signed tokens (below) |
| Scaling | One process, one thread per connection, a room per document in memory, files on disk | Several processes, a database, horizontal scaling |
| Platforms | Desktop app and `wordcraft-cli` | The web build (it says co-authoring isn't available) |

### The production path

* **Identity: OIDC and JWT.** People sign in with your identity provider (Keycloak, Authentik, Entra ID,
  Google Workspace, Okta) using the authorization-code flow with PKCE in the system browser; WordCraft sends
  the access token (a JWT) as the `join` token. The server checks its signature against the provider's
  published keys (JWKS) and `iss`, `aud`, `exp` and `nbf`, takes `sub` as the user id and `name` as the
  display name, checks an access list for the document, and closes connections whose access is revoked.
  Tokens should be short-lived (5–15 minutes) and refreshed without reconnecting. The reference server's
  `Auth` (`apps/wordcraft-coauthor-server/src/config.rs`) is where a JWT check goes.
* **Storage:** Postgres for the operation log (`ops(doc_id, rev, author_id, op jsonb, created_at)`), locks,
  documents and access lists; S3-compatible storage for snapshots. Point-in-time backups of the database.
* **Scaling:** route every connection for one document to the same process (hash the document id at the
  proxy, or keep a room directory in Postgres or Redis); a room stays the one place its operations are
  ordered.
* **Finer merging:** a sequence CRDT or operational transformation per paragraph, so two people can type in
  one paragraph at once; Block Authors locks then remain the way to keep a part to yourself.
* **Limits:** rate limits per connection and per user, and compaction that archives old logs.
