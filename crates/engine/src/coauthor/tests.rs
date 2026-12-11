//! Co-authoring's engine side; the whole path through a server is tested in
//! `apps/wordcraft-coauthor-server/tests`.

use std::sync::Arc;

use wordcraft_doc::{Block, Document};

use super::diff::{Local, apply, diff};
use super::{check_document, check_url};

fn body(text: &str) -> Vec<Arc<Block>> {
    Document::from_text(text).body
}

fn ids(n: usize) -> Vec<String> {
    (1..=n).map(|i| format!("p{i}")).collect()
}

fn minter() -> impl FnMut() -> String {
    let mut n = 100;
    move || {
        n += 1;
        format!("p{n}")
    }
}

#[test]
fn splitting_a_paragraph_keeps_its_id_on_the_first_half_and_every_other_id() {
    let old = body("a\nbc\nd");
    // The middle paragraph split in two; the others are the same allocations as before.
    let mut new = old.clone();
    let halves = body("b\nc");
    new.splice(1..2, halves);
    let (ops, new_ids) = diff(&old, &ids(3), &new, minter());
    assert!(matches!(&ops[..], [Local::Replace { id, .. }, Local::Insert { after: Some(a), .. }] if id == "p2" && a == "p2"), "{ops:?}");
    assert_eq!(new_ids.first().map(String::as_str), Some("p1"));
    assert_eq!(new_ids.last().map(String::as_str), Some("p3"));
    assert_eq!(new_ids.len(), 4);
}

#[test]
fn a_new_paragraph_at_the_start_of_one_is_an_insert_before_it_not_a_rewrite() {
    let old = body("a\nb");
    let mut new = old.clone();
    new.insert(1, body("").remove(0));
    let (ops, new_ids) = diff(&old, &ids(2), &new, minter());
    assert!(matches!(&ops[..], [Local::Insert { after: Some(a), .. }] if a == "p1"), "{ops:?}");
    assert_eq!(new_ids.get(2).map(String::as_str), Some("p2"), "the paragraph that moved down keeps its id");
}

#[test]
fn merging_paragraphs_replaces_the_first_and_deletes_the_second() {
    let old = body("a\nb\nc");
    let mut new = old.clone();
    new.splice(0..2, body("ab"));
    let (ops, new_ids) = diff(&old, &ids(3), &new, minter());
    assert!(matches!(&ops[..], [Local::Replace { id: r, .. }, Local::Delete { id: d }] if r == "p1" && d == "p2"), "{ops:?}");
    assert_eq!(new_ids, ["p1", "p3"]);
}

#[test]
fn an_insert_whose_paragraph_went_lands_after_the_nearest_one_still_there() {
    let mut list: Vec<(String, Arc<Block>)> = ids(3).into_iter().zip(body("a\nb\nc")).collect();
    let hint = ids(3);
    apply(&mut list, &Local::Delete { id: "p2".into() }, &hint);
    let block = body("x").remove(0);
    assert!(apply(&mut list, &Local::Insert { id: "p9".into(), after: Some("p2".into()), block }, &hint));
    assert_eq!(list.iter().map(|(i, _)| i.as_str()).collect::<Vec<_>>(), ["p1", "p9", "p3"]);
    // A change to a paragraph that is gone does nothing.
    assert!(!apply(&mut list, &Local::Delete { id: "p2".into() }, &hint));
}

#[test]
fn unencrypted_addresses_are_for_this_computer_only() {
    assert!(check_url("wss://docs.example.com/v1/docs").is_ok());
    assert!(check_url("ws://127.0.0.1:8787").is_ok());
    assert!(check_url("ws://[::1]:8787/x").is_ok());
    assert!(check_url("ws://docs.example.com").is_err());
    assert!(check_url("https://docs.example.com").is_err());
    assert!(check_document("team-notes_1.v2").is_ok());
    assert!(check_document("../etc").is_err() && check_document(".hidden").is_err() && check_document("").is_err());
}

#[test]
fn without_a_connector_the_commands_say_co_authoring_is_unavailable() {
    let mut s = crate::Session::new(Document::from_text("x"));
    let err = s.run("share.coauthorConnect", &serde_json::json!({"url": "wss://a.example/", "token": "t", "document": "d"})).unwrap_err();
    assert!(err.to_string().contains("isn't set up"), "{err}");
    assert_eq!(s.run("share.coauthorStatus", &serde_json::json!({})).unwrap()["state"], "off");
}
