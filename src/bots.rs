//! The bot API under `/api/bot/…`: a bot reads its own chats over HTTP.
//!
//! A bot is an account of the cloud (created by its owner in «Настройки →
//! Мои боты», not here), and a request with the bot's token comes to the app
//! with the bot as the user — so its chats are its own AppData, read and
//! written by the same [`crate::store`] code as a person's. What differs:
//!
//! - a bot has no page, so [`crate::inbox`] accepts its contact requests at
//!   once (and [`crate::delivery`] answers with `contact_accept`);
//! - it works outside the cloud: it takes [`updates`], answers with
//!   [`crate::api`]'s send and confirms what it has dealt with.
//!
//! | request                          | body           | what                                       |
//! |----------------------------------|----------------|--------------------------------------------|
//! | `GET  /bot/state`                |                | me, contacts, rooms                        |
//! | `GET  /bot/updates`              |                | rooms with unconfirmed messages, and these |
//! | `POST /bot/read`                 | `{room, ids}`  | these messages are dealt with              |
//! | `POST /bot/send`                 | `{room, text}` | send in a room the bot is in               |
//!
//! Each message others sent is kept in [`Room::pending`] until the bot
//! confirms its id, so updates are at least once, and never the bot's own
//! messages. A bot tells repeats apart by message id.

use std::collections::BTreeMap;

use serde::Deserialize;
use serde_json::json;

use crate::api::{self, Answer};
use crate::model::{Message, Pending, Room};
use crate::store;
use crate::User;

/// How many messages `updates` takes from one room at most; the rest come
/// when these are confirmed.
const PER_ROOM: usize = 100;

#[derive(Deserialize)]
struct Read {
    room: String,
    /// Ids of messages from `updates`.
    ids: Vec<String>,
}

#[derive(Deserialize)]
struct Send {
    room: String,
    text: String,
}

/// The routes of `/api/bot/…`, past the `bot` segment.
pub fn handle(user: &User, method: &str, segments: &[&str], body: &[u8]) -> Answer {
    match (method, segments) {
        ("GET", ["state"]) => {
            let state = api::load(user)?;
            Ok(api::state_json(&state, user))
        }
        ("GET", ["updates"]) => updates(user),
        ("POST", ["read"]) => {
            let read: Read = api::parse(body)?;
            api::change_room(user, &read.room, |room| room.confirm(&read.ids))
        }
        ("POST", ["send"]) => {
            let send: Send = api::parse(body)?;
            api::send(user, &send.room, &send.text)
        }
        _ => Err(api::NOT_FOUND),
    }
}

/// The rooms with unconfirmed messages and the first of these.
fn updates(user: &User) -> Answer {
    let state = api::load(user)?;
    let mut updates = Vec::new();
    for room in state.rooms.values().filter(|r| !r.left) {
        let messages = unconfirmed(&room.pending, PER_ROOM, |day| store::read_day(&room.id, day)).map_err(api::fail)?;
        if !messages.is_empty() {
            updates.push(json!({ "room": summary(room), "messages": messages }));
        }
    }
    Ok(json!({ "updates": updates }))
}

/// A room without its `pending`, which is ours to keep.
fn summary(room: &Room) -> Room {
    Room { pending: Vec::new(), ..room.clone() }
}

/// The first `want` messages of `pending`, in the order they came. One not in
/// its day file yet (the delivery is still writing, or will be retried) is
/// left for the next time.
fn unconfirmed<E>(
    pending: &[Pending],
    want: usize,
    mut read_day: impl FnMut(&str) -> Result<Vec<Message>, E>,
) -> Result<Vec<Message>, E> {
    let mut days: BTreeMap<&str, Vec<Message>> = BTreeMap::new();
    let mut out = Vec::new();
    for Pending { id, day } in pending {
        if out.len() == want {
            break;
        }
        if !days.contains_key(day.as_str()) {
            days.insert(day, read_day(day)?);
        }
        out.extend(days[day.as_str()].iter().find(|m| m.id == *id).cloned());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MAX_PENDING;

    fn message(id: &str, from: &str) -> Message {
        Message {
            id: id.into(),
            from: from.into(),
            at: chrono::Utc::now(),
            text: id.into(),
            edited: false,
            deleted: false,
        }
    }

    fn pending(id: &str, day: &str) -> Pending {
        Pending { id: id.into(), day: day.into() }
    }

    fn room(pending: Vec<Pending>) -> Room {
        Room {
            id: "d1".into(),
            peer: Some("alice".into()),
            title: String::new(),
            owner: "alice".into(),
            members: Vec::new(),
            names: Default::default(),
            last_at: None,
            last_text: String::new(),
            unread: pending.len() as u32,
            pending,
            left: false,
        }
    }

    fn ids(messages: &[Message]) -> Vec<&str> {
        messages.iter().map(|m| m.id.as_str()).collect()
    }

    /// The days of a chat: the bot wrote after m1 and after m2.
    fn day(day: &str) -> Result<Vec<Message>, String> {
        Ok(match day {
            "2026-12-01" => vec![message("late", "alice")],
            "2026-12-02" => {
                vec![message("m1", "alice"), message("r1", "bot"), message("m2", "alice"), message("r2", "bot")]
            }
            _ => Vec::new(),
        })
    }

    #[test]
    fn updates_are_what_others_wrote_whatever_the_bot_wrote_since() {
        let waiting = [pending("m1", "2026-12-02"), pending("m2", "2026-12-02"), pending("late", "2026-12-01")];
        assert_eq!(ids(&unconfirmed(&waiting, 100, day).unwrap()), ["m1", "m2", "late"]);
    }

    #[test]
    fn a_long_queue_comes_oldest_first_in_parts() {
        let mut room =
            room(vec![pending("m1", "2026-12-02"), pending("m2", "2026-12-02"), pending("late", "2026-12-01")]);
        let first = unconfirmed(&room.pending, 2, day).unwrap();
        assert_eq!(ids(&first), ["m1", "m2"]);
        room.confirm(&first.into_iter().map(|m| m.id).collect::<Vec<_>>());
        assert_eq!(room.unread, 1);
        assert_eq!(ids(&unconfirmed(&room.pending, 2, day).unwrap()), ["late"]);
    }

    #[test]
    fn a_message_not_written_yet_waits_and_a_failed_read_is_an_error() {
        let waiting = [pending("soon", "2026-12-02"), pending("m2", "2026-12-02")];
        assert_eq!(ids(&unconfirmed(&waiting, 1, day).unwrap()), ["m2"]);
        assert!(unconfirmed(&waiting, 1, |_| Err("disk")).is_err());
    }

    #[test]
    fn the_queue_is_bounded_and_reading_the_room_empties_it() {
        let mut room = room(Vec::new());
        for i in 0..MAX_PENDING + 5 {
            room.add_pending(&format!("m{i}"), "2026-12-02".into());
        }
        assert_eq!((room.unread as usize, room.pending[0].id.as_str()), (MAX_PENDING, "m5"));
        room.read_all();
        assert_eq!((room.unread, room.pending.len()), (0, 0));
    }

    #[test]
    fn only_a_bots_state_has_the_queue() {
        let saved = serde_json::to_value(room(Vec::new())).unwrap();
        assert!(saved.get("pending").is_none());
        assert_eq!(serde_json::from_value::<Room>(saved).unwrap(), room(Vec::new()));
    }

    #[test]
    fn read_needs_the_ids() {
        assert!(api::parse::<Read>(br#"{"room":"d1"}"#).is_err());
        assert_eq!(api::parse::<Read>(br#"{"room":"d1","ids":["m1"]}"#).unwrap().ids, ["m1"]);
    }
}
