//! Confere as utilidades do chat com a versão em C# (ScreenFlow 1.8.5, cultura pt-BR): menções, o "@" sendo digitado,
//! nomes parecidos, palco, quem está digitando, reações e os pedidos de fala no palco (cenários passo a passo).

mod common;

use std::collections::HashMap;

use common::{b, lines, s, text_of};
use screenflow_room::control::ChatActivity;
use screenflow_room::reactions::ReactionBook;
use screenflow_room::stage::{self, StageBook};
use screenflow_room::typing::{TypingSender, TypingTracker};
use screenflow_room::{friends, mentions};
use uuid::Uuid;

const VECTORS: &str = include_str!("data/csharp-chat-tools-1.8.5.txt");

fn g(id: Uuid) -> String {
    id.simple().to_string()
}

fn guid(text: &str) -> Uuid {
    text.parse().unwrap()
}

fn activity(text: &str) -> ChatActivity {
    ChatActivity::from_byte(text.parse().unwrap()).unwrap()
}

#[test]
fn mentions_match_csharp() {
    let mut failures = Vec::new();
    for f in lines(VECTORS, "mention") {
        let (text, name) = (text_of(f[0]), text_of(f[1]));
        if b(mentions::mentions(text.as_deref(), name.as_deref())) != f[2] {
            failures.push(format!("{text:?} {name:?} C# {}", f[2]));
        }
    }
    assert!(failures.is_empty(), "{} diferenças:\n{}", failures.len(), failures.join("\n"));
    for f in lines(VECTORS, "partial") {
        let text = text_of(f[0]).unwrap();
        let caret: i64 = f[1].parse().unwrap();
        let got = if caret < 0 { None } else { mentions::partial(&text, caret as usize) };
        let got = got.map_or(("-1".to_string(), "-".to_string()), |(at, typed)| (at.to_string(), s(Some(&typed))));
        assert_eq!((got.0.as_str(), got.1.as_str()), (f[2], f[3]), "{text:?} {caret}");
    }
}

#[test]
fn friend_names_and_stage_match_csharp() {
    for f in lines(VECTORS, "fold") {
        let (a, other) = (text_of(f[0]).unwrap(), text_of(f[2]).unwrap());
        assert_eq!(s(Some(&friends::fold(Some(&a)))), f[1], "{a:?}");
        assert_eq!(b(friends::look_alike(Some(&a), Some(&other))), f[3], "{a:?} {other:?}");
        assert_eq!(b(stage::is_stage(Some(&a))), f[4], "{a:?}");
    }
}

#[test]
fn typing_matches_csharp() {
    let mut trackers: HashMap<&str, (TypingTracker, TypingSender)> = HashMap::new();
    for f in lines(VECTORS, "typing") {
        let (tracker, sender) = trackers.entry(f[0]).or_default();
        let channel = text_of(f[5]);
        let now: i64 = f[6].parse().unwrap();
        let got = match f[1] {
            "update" => b(tracker.update(guid(f[2]), &text_of(f[3]).unwrap(), activity(f[4]), channel.as_deref(), now)).to_string(),
            "clear" => b(tracker.clear(guid(f[2]))).to_string(),
            "expire" => b(tracker.expire(now)).to_string(),
            "send" => b(sender.should_send(activity(f[4]), channel.as_deref(), now)).to_string(),
            "active" => {
                let except = (f[2] != "-").then(|| guid(f[2]));
                let active = tracker.active(channel.as_deref(), now, except);
                let list: Vec<String> = active.iter().map(|(id, name, a)| format!("{}/{}/{}", g(*id), s(Some(name)), *a as u8)).collect();
                format!("{}|{}", list.join(","), s(Some(&TypingTracker::describe(&active))))
            }
            other => panic!("{other}"),
        };
        assert_eq!(got, f[7], "{} {:?}", f[0], f);
    }
}

#[test]
fn reactions_match_csharp() {
    let mut books: HashMap<&str, ReactionBook> = HashMap::new();
    for f in lines(VECTORS, "react") {
        let book = books.entry(f[0]).or_default();
        let (author, id, emoji, reactor) = (guid(f[2]), f[3].parse().unwrap(), f[4].parse().unwrap(), guid(f[5]));
        match f[1] {
            "set" => {
                let stamp = (f[7] != "-").then(|| f[7].parse().unwrap());
                assert_eq!(b(book.set(author, id, emoji, reactor, f[6] == "1", stamp)), f[8], "{f:?}");
            }
            "for" => {
                let list: Vec<String> = book.for_message(author, id, reactor).iter().map(|(e, c, m)| format!("{e}/{c}/{}", b(*m))).collect();
                assert_eq!(list.join(","), f[8], "{f:?}");
            }
            "has" => {
                assert_eq!(book.last_stamp(author, id, emoji, reactor).to_string(), f[7]);
                assert_eq!(b(book.has(author, id, emoji, reactor)), f[8], "{f:?}");
            }
            "forget" => book.forget(author, id),
            other => panic!("{other}"),
        }
    }
    let expected = lines(VECTORS, "reactbig")[0][0];
    let mut book = ReactionBook::new();
    let (a, r) = (Uuid::from_u128(1), Uuid::from_u128(2));
    for i in 0..2100u64 {
        book.set(a, i, 0, r, true, None);
    }
    book.forget(a, 150);
    book.set(a, 5000, 0, r, true, None);
    let got: String = (0..2100u64).chain([5000]).map(|i| b(book.has(a, i, 0, r))).collect();
    assert_eq!(got, expected);
}

#[test]
fn stage_matches_csharp() {
    let mut books: HashMap<&str, StageBook> = HashMap::new();
    for f in lines(VECTORS, "stage") {
        let book = books.entry(f[0]).or_default();
        let (member, channel) = (guid(f[2]), text_of(f[3]));
        let (time, now): (i64, i64) = (f[5].parse().unwrap(), f[6].parse().unwrap());
        let got = match f[1] {
            "hand" => b(book.set_hand(member, channel.as_deref().unwrap(), f[4] == "1", time, now)).to_string(),
            "grant" => b(book.set_grant(member, channel.as_deref().unwrap(), f[4] == "1", time, now)).to_string(),
            "query" => {
                let ch = channel.as_deref();
                let mut hands: Vec<String> = book.hands(ch, now).into_iter().map(g).collect();
                hands.sort();
                format!(
                    "{}{}/{}/{}",
                    b(book.has_hand(member, ch, now)),
                    b(book.is_granted(member, ch, now)),
                    book.last_grant_stamp(member),
                    hands.join(",")
                )
            }
            "expire" => b(book.expire(now)).to_string(),
            "forget" => {
                book.forget_stamps_before(time);
                "-".into()
            }
            "clear" => {
                book.clear();
                "-".into()
            }
            other => panic!("{other}"),
        };
        assert_eq!(got, f[7], "{f:?}");
    }
}
