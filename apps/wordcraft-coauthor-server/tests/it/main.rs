//! The whole path: an in-process server and WordCraft sessions with the native client, over real
//! WebSocket connections on this computer.

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use wordcraft_coauthor_server::{Config, Handle, start};
use wordcraft_engine::doc::{Document, Path, Pos, StoryRef};
use wordcraft_engine::{Selection, Session};

const SECRET: &str = "a-test-secret-long-enough";

fn server(cfg: Config) -> Handle {
    wordcraft_coauthor::install();
    start(cfg).unwrap()
}

fn session(name: &str, text: &str) -> Session {
    let mut s = Session::new(Document::from_text(text));
    s.author = name.into();
    s
}

fn connect(s: &mut Session, h: &Handle, doc: &str) {
    let url = format!("ws://{}/v1/docs", h.addr);
    s.run("share.coauthorConnect", &json!({"url": url, "token": SECRET, "document": doc})).unwrap();
}

fn status(s: &Session) -> Value {
    s.coauthor_status()
}

fn text(s: &Session) -> String {
    s.doc.plain_text(StoryRef::Body)
}

/// Pumps every session until `done` holds, or fails after a while.
fn until(sessions: &mut [&mut Session], what: &str, mut done: impl FnMut(&[&mut Session]) -> bool) {
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        for s in sessions.iter_mut() {
            s.coauthor_pump();
        }
        if done(sessions) {
            return;
        }
        assert!(Instant::now() < end, "timed out waiting for {what}: {:?}", sessions.iter().map(|s| (text(s), status(s))).collect::<Vec<_>>());
        std::thread::sleep(Duration::from_millis(15));
    }
}

fn settled(s: &Session) -> bool {
    let st = status(s);
    st["state"] == "connected" && st["unconfirmed"] == 0
}

/// Both connected with nothing unconfirmed and the same text.
fn converged(sessions: &[&mut Session]) -> bool {
    sessions.iter().all(|s| settled(s)) && sessions.windows(2).all(|w| text(w[0]) == text(w[1]))
}

fn caret_in(s: &mut Session, block: usize, off: usize) {
    s.sel = Selection::caret(Pos { story: StoryRef::Body, path: Path::top(block), off });
}

fn type_at(s: &mut Session, block: usize, off: usize, t: &str) -> Result<Value, wordcraft_engine::CmdError> {
    caret_in(s, block, off);
    s.run("text.insert", &json!({"text": t}))
}

/// A shares its document, then B joins it and gets A's copy.
fn pair(h: &Handle, doc: &str) -> (Session, Session) {
    let mut a = session("Ada", "One\nTwo\nThree");
    let mut b = session("Grace", "something else entirely");
    connect(&mut a, h, doc);
    until(&mut [&mut a], "A to share", |s| settled(s[0]));
    connect(&mut b, h, doc);
    until(&mut [&mut a, &mut b], "B to join", |s| converged(s) && s.iter().all(|x| status(x)["people"].as_array().is_some_and(|p| p.len() == 2)));
    (a, b)
}

#[test]
fn two_authors_editing_different_paragraphs_converge() {
    let h = server(Config::local(SECRET));
    let (mut a, mut b) = pair(&h, "converge");
    assert_eq!(text(&b), "One\nTwo\nThree", "B joined with the room's copy, not its own");
    // Both edit before either hears of the other's edit.
    type_at(&mut a, 0, 0, "Ada: ").unwrap();
    type_at(&mut b, 2, 5, " (Grace)").unwrap();
    caret_in(&mut b, 1, 3);
    b.run("text.newParagraph", &json!({})).unwrap();
    until(&mut [&mut a, &mut b], "convergence", converged);
    let t = text(&a);
    assert!(t.contains("Ada: One") && t.contains("Three (Grace)"), "{t}");
    assert_eq!(t.lines().count(), 4, "B's new paragraph reached A: {t}");
    let server_text: Vec<String> =
        h.with_room("converge", |r| r.blocks()).iter().map(|b| b["text"].as_str().unwrap_or_default().to_string()).collect();
    assert_eq!(server_text.join("\n"), t, "the server holds what both clients hold");
    // A remote edit is not part of the local undo history: Undo takes back A's own typing only.
    a.run("edit.undo", &json!({})).unwrap();
    until(&mut [&mut a, &mut b], "the undo to reach B", converged);
    let t = text(&b);
    assert!(!t.contains("Ada: ") && t.contains("Three (Grace)"), "{t}");
}

#[test]
fn the_later_edit_of_the_same_paragraph_wins_and_the_other_author_is_told() {
    let h = server(Config::local(SECRET));
    let (mut a, mut b) = pair(&h, "lww");
    type_at(&mut a, 1, 3, " by Ada").unwrap();
    // A's edit reaches the server first; B hasn't heard of it when it edits the same paragraph.
    until(&mut [&mut a], "A's edit to be confirmed", |s| settled(s[0]));
    type_at(&mut b, 1, 0, "Grace's ").unwrap();
    until(&mut [&mut a, &mut b], "convergence", converged);
    let lines: Vec<String> = text(&a).lines().map(str::to_string).collect();
    assert_eq!(lines.get(1).map(String::as_str), Some("Grace's Two"), "the later edit replaced the earlier one");
    let told = |s: &Session| s.coauthor_notices_since(0).into_iter().any(|(_, n)| n.contains("Grace") && n.contains("replaced yours"));
    until(&mut [&mut a], "A to be told", |s| told(s[0]));
}

#[test]
fn a_block_held_by_one_author_refuses_another_authors_edit() {
    let h = server(Config::local(SECRET));
    let (mut a, mut b) = pair(&h, "locks");
    caret_in(&mut a, 1, 0);
    let r = a.run("review.blockAuthors", &json!({"value": true})).unwrap();
    assert_eq!(r["pending"], true);
    until(&mut [&mut a, &mut b], "B to see the block", |s| !wordcraft_engine::cmd::block_authors::blocks(s[1]).is_empty());
    let blocks = wordcraft_engine::cmd::block_authors::blocks(&b);
    assert!(blocks.iter().all(|x| x.author == "Ada" && !x.mine));
    let before = text(&b);
    let err = type_at(&mut b, 1, 1, "x").unwrap_err();
    assert!(err.to_string().contains("Ada has blocked"), "{err}");
    assert_eq!(text(&b), before, "the refused edit left nothing behind");
    // Outside the block B edits freely, and A, the holder, edits inside it.
    type_at(&mut b, 0, 0, "ok ").unwrap();
    type_at(&mut a, 1, 0, "mine ").unwrap();
    until(&mut [&mut a, &mut b], "convergence", converged);
    assert!(text(&b).contains("mine Two") && text(&a).contains("ok One"));
    // B can't release A's block either.
    caret_in(&mut b, 1, 0);
    assert!(b.run("review.blockAuthors", &json!({"value": true})).is_err());
}

#[test]
fn an_authors_blocks_go_when_the_lease_runs_out_after_they_disconnect() {
    let mut cfg = Config::local(SECRET);
    cfg.lock_lease_secs = 30;
    let h = server(cfg);
    let (mut a, mut b) = pair(&h, "lease");
    caret_in(&mut a, 2, 0);
    a.run("review.blockAuthors", &json!({"value": true})).unwrap();
    until(&mut [&mut a, &mut b], "B to see the block", |s| !wordcraft_engine::cmd::block_authors::blocks(s[1]).is_empty());
    a.run("share.coauthorDisconnect", &json!({})).unwrap();
    until(&mut [&mut b], "A to leave", |s| status(s[0])["people"].as_array().is_some_and(|p| p.len() == 1));
    h.sweep();
    b.coauthor_pump();
    assert!(type_at(&mut b, 2, 0, "x").is_err(), "the block outlives the connection until its lease ends");
    h.clock().advance(Duration::from_secs(31));
    h.sweep();
    until(&mut [&mut b], "the block to go", |s| wordcraft_engine::cmd::block_authors::blocks(s[0]).is_empty());
    type_at(&mut b, 2, 0, "free ").unwrap();
}

#[test]
fn a_client_that_reconnects_gets_what_it_missed_and_sends_what_it_did_offline() {
    let h = server(Config::local(SECRET));
    let (mut a, mut b) = pair(&h, "reconnect");
    h.drop_connections("reconnect");
    until(&mut [&mut b], "B to notice", |s| status(s[0])["state"] != "connected");
    // While B is away, both edit.
    type_at(&mut a, 0, 3, " while B was away").unwrap();
    type_at(&mut b, 2, 0, "offline ").unwrap();
    until(&mut [&mut a, &mut b], "convergence after the reconnect", converged);
    let t = text(&b);
    assert!(t.contains("One while B was away") && t.contains("offline Three"), "{t}");
}

#[test]
fn a_room_is_kept_on_disk_and_a_new_server_serves_it() {
    let dir = std::env::temp_dir().join(format!("wordcraft-coauthor-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut cfg = Config::local(SECRET);
    cfg.data_dir = Some(dir.clone());
    cfg.snapshot_every = 2;
    let h = server(cfg.clone());
    let mut a = session("Ada", "First\nSecond");
    connect(&mut a, &h, "kept");
    until(&mut [&mut a], "A to share", |s| settled(s[0]));
    for (i, w) in ["x", "y", "z"].iter().enumerate() {
        type_at(&mut a, i % 2, 0, w).unwrap();
        until(&mut [&mut a], "confirmation", |s| settled(s[0]));
    }
    let expected = text(&a);
    // A second server over the same folder: a snapshot and the operations logged after it.
    let h2 = server(cfg);
    let mut c = session("Carol", "");
    connect(&mut c, &h2, "kept");
    until(&mut [&mut c], "C to join", |s| settled(s[0]));
    assert_eq!(text(&c), expected);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_wrong_token_is_refused_and_the_session_says_why() {
    let h = server(Config::local(SECRET));
    let mut a = session("Ada", "One");
    let url = format!("ws://{}/", h.addr);
    a.run("share.coauthorConnect", &json!({"url": url, "token": "not-the-secret", "document": "x"})).unwrap();
    until(&mut [&mut a], "the refusal", |s| status(s[0])["state"] == "failed");
    assert_eq!(text(&a), "One", "nothing of the document changed");
}

#[test]
fn unencrypted_connections_to_other_computers_are_refused() {
    let mut a = session("Ada", "One");
    wordcraft_coauthor::install();
    let err = a.run("share.coauthorConnect", &json!({"url": "ws://docs.example.com/", "token": SECRET, "document": "x"})).unwrap_err();
    assert!(err.to_string().contains("wss://"), "{err}");
}
