//! The bot API under `/api/bot/…`: a bot polls its own chats over HTTP.
//!
//! A bot is an account of the cloud (created by its owner in «Настройки →
//! Мои боты», not here), and a request with the bot's token comes to the app
//! with the bot as the user — so its chats are its own AppData, read and
//! written by the same [`crate::store`] code as a person's. What differs:
//!
//! - a bot has no page, so [`crate::inbox`] accepts its contact requests at
//!   once (and [`crate::delivery`] answers with `contact_accept`);
//! - it works outside the cloud: it polls [`updates`] and answers with
//!   [`crate::api`]'s send, Telegram-style — read, do the work, reply.
//!
//! | request                          | body                          | what                                |
//! |----------------------------------|-------------------------------|-------------------------------------|
//! | `GET  /bot/state`                |                               | me, contacts, rooms (no badge)      |
//! | `GET  /bot/updates`              |                               | rooms with unread and their messages |
//! | `POST /bot/read`                 | `{room, last_at?}`            | nothing unread since `last_at`      |
//! | `POST /bot/send`                 | `{room, text}`                | send in a room the bot is in        |
//!
//! Updates are at least once: a message that arrives while the bot reads
//! keeps `unread`, and `read` with a stale `last_at` changes nothing, so the
//! next poll brings it. A bot tells repeats apart by message id.

use serde::Deserialize;
use serde_json::json;

use crate::api::{self, Answer};
use crate::store;
use crate::User;

/// The suffix a bot's username has; the cloud gives people none such.
pub const BOT_SUFFIX: &str = "_bot";

/// How many messages `updates` takes from one room at most.
const PER_ROOM: usize = 100;

pub fn is_bot_name(username: &str) -> bool {
    username.ends_with(BOT_SUFFIX)
}

#[derive(Deserialize)]
struct Read {
    room: String,
    /// The `last_at` of the room as `updates` showed it: `unread` goes to
    /// zero only if nothing arrived since.
    #[serde(default)]
    last_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Deserialize)]
struct Send {
    room: String,
    text: String,
}

/// The routes of `/api/bot/…`, past the `bot` segment.
pub fn handle(user: &User, method: &str, segments: &[&str], _query: &str, body: &[u8]) -> Answer {
    match (method, segments) {
        ("GET", ["state"]) => {
            let state = api::load(user)?;
            Ok(api::state_json(&state, user))
        }
        ("GET", ["updates"]) => updates(user),
        ("POST", ["read"]) => {
            let read: Read = api::parse(body)?;
            api::read(user, &read.room, read.last_at.as_ref())
        }
        ("POST", ["send"]) => {
            let send: Send = api::parse(body)?;
            api::send(user, &send.room, &send.text)
        }
        _ => Err(api::NOT_FOUND),
    }
}

/// The rooms with unread messages and their newest messages, oldest first.
fn updates(user: &User) -> Answer {
    let state = api::load(user)?;
    let mut updates = Vec::new();
    for room in state.rooms.values().filter(|r| r.unread > 0 && !r.left) {
        let want = room.unread.min(PER_ROOM as u32) as usize;
        let (messages, _) = store::recent(&room.id, "", want).map_err(api::fail)?;
        // Whole days come back; the newest `want` of them are what's unread.
        let messages = &messages[messages.len().saturating_sub(want)..];
        if !messages.is_empty() {
            updates.push(json!({ "room": room, "messages": messages }));
        }
    }
    Ok(json!({ "updates": updates }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_names_end_with_the_suffix() {
        assert!(is_bot_name("helper_bot"));
        assert!(is_bot_name("my_cool_bot"));
        assert!(!is_bot_name("alice"));
        assert!(!is_bot_name("bot"));
        assert!(!is_bot_name("bot_alice"));
    }
}
