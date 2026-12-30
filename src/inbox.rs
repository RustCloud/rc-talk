//! What a recipient does with an envelope: who may send what, and what
//! changes. Pure: the caller loads the state, applies, then saves the state
//! and carries out the [`Effect`]s on the day files.
//!
//! Everyone is matched by account id ([`Sender::id`]); names are only shown.
//!
//! Rules:
//! - a message in a direct chat from someone unknown takes them in: the
//!   contact is accepted at once and the chat opens — there is no request to
//!   answer. A chat opened with a first message by username (the peer's id
//!   unknown, its id made of the username) moves onto the peer's id;
//! - nothing from a blocked contact;
//! - a group is created only by an invite from its owner, an accepted contact;
//!   only the owner changes it; a member leaves only by themself; messages
//!   come only from its members;
//! - a message is edited or deleted only by its author (checked by the store,
//!   which has the message).

use crate::model::*;

/// The most members a group has (as `jobs.add-for` takes at most 50 recipients).
pub const MAX_MEMBERS: usize = 50;

/// The state of who the user knows and what conversations they have.
#[derive(Clone, Debug)]
pub struct State {
    pub me: Sender,
    pub book: Book,
    pub rooms: Rooms,
    /// Whether this is a bot account (from `accounts::is-bot`).
    pub is_bot: bool,
}

#[derive(Debug, PartialEq)]
pub enum Effect {
    Append {
        room: String,
        message: Message,
    },
    Edit {
        room: String,
        day: String,
        msg: String,
        from: String,
        text: String,
    },
    Delete {
        room: String,
        day: String,
        msg: String,
        from: String,
    },
    /// A chat opened with a first message by username (its id is made of the
    /// peer's username) moves onto the peer's id: the day files follow.
    Migrate {
        from: String,
        to: String,
    },
}

impl State {
    /// A contact whose nothing is cut off (an old `Incoming` reads as taken).
    pub fn accepted(&self, id: &str) -> bool {
        self.book.contacts.get(id).is_some_and(|c| c.state != ContactState::Blocked)
    }

    /// The number by Talk in the side panel: unread messages.
    pub fn waiting(&self) -> u32 {
        self.rooms.values().filter(|r| !r.left).map(|r| r.unread).sum()
    }

    /// The number to show in the side panel; a bot has none.
    pub fn badge(&self) -> Option<u32> {
        (!self.is_bot).then(|| self.waiting())
    }

    /// The direct chat with `peer`, made if there is none.
    pub fn direct_room(&mut self, peer: &str, person: Person) -> &mut Room {
        let id = direct_room_id(&self.me.id, peer);
        let me = self.me.clone();
        let room = self.rooms.entry(id.clone()).or_insert_with(|| Room {
            id,
            peer: Some(peer.to_owned()),
            title: String::new(),
            owner: peer.to_owned(),
            members: vec![me.id.clone(), peer.to_owned()],
            names: [(me.id.clone(), Person::from(&me))].into(),
            last_at: None,
            last_text: String::new(),
            unread: 0,
            pending: Vec::new(),
            left: false,
        });
        room.title = person.label();
        room.names.insert(peer.to_owned(), person);
        room
    }

    /// The room `id` if `sender` may write in it now, and what the day files
    /// must do about it. In a direct chat an unknown person takes themselves
    /// in: the contact is accepted at once. A chat opened with a first message
    /// by username (its id is made of the username, the peer's id unknown)
    /// moves onto the peer's id: [`Effect::Migrate`]. An edit or a delete in
    /// such a chat of the sender's applies to the chat here as it is.
    fn room_for(
        &mut self,
        id: &str,
        sender: &Sender,
        now: chrono::DateTime<chrono::Utc>,
    ) -> (Option<&mut Room>, Vec<Effect>) {
        let canonical = direct_room_id(&self.me.id, &sender.id);
        let pseudo = direct_room_id(&self.me.id, &sender.username);
        if *id == canonical {
            if !self.book.contacts.contains_key(&sender.id) {
                self.book.contacts.insert(
                    sender.id.clone(),
                    Contact {
                        state: ContactState::Accepted,
                        username: sender.username.clone(),
                        display_name: sender.display_name.clone(),
                        since: now,
                    },
                );
            }
            // The chat here may have been opened by username while their id
            // was unknown: it moves onto it, day files and all.
            let mut effects = Vec::new();
            if pseudo != canonical {
                if let Some(old) = self.rooms.get(&pseudo) {
                    let (unread, last_at, last_text) = (old.unread, old.last_at, old.last_text.clone());
                    let room = self.direct_room(&sender.id, Person::from(sender));
                    room.unread += unread;
                    if room.last_at.is_none_or(|last| last_at.is_none_or(|old| last <= old)) {
                        room.last_at = last_at;
                        room.last_text = last_text;
                    }
                    self.rooms.remove(&pseudo);
                    effects.push(Effect::Migrate { from: pseudo, to: canonical.clone() });
                }
            }
            return (Some(self.direct_room(&sender.id, Person::from(sender))), effects);
        }
        // The sender's chat opened by username (theirs, not ours): their edit
        // or delete of it is our chat's edit or delete.
        if *id == pseudo && self.book.contacts.get(&sender.id).is_some_and(|c| c.username == sender.username) {
            return match self.rooms.get_mut(&canonical) {
                Some(room) => {
                    room.names.insert(sender.id.clone(), Person::from(sender));
                    (Some(room), Vec::new())
                }
                None => (None, Vec::new()),
            };
        }
        let Some(room) = self
            .rooms
            .get_mut(id)
            .filter(|room| room.peer.is_none() && !room.left && room.members.contains(&sender.id))
        else {
            return (None, Vec::new());
        };
        // The server's word on who wrote replaces the owner's.
        room.names.insert(sender.id.clone(), Person::from(sender));
        (Some(room), Vec::new())
    }

    /// Keeps a contact's names as the server gives them.
    fn refresh_contact(&mut self, sender: &Sender) {
        if let Some(contact) = self.book.contacts.get_mut(&sender.id) {
            contact.username = sender.username.clone();
            contact.display_name = sender.display_name.clone();
        }
    }
}

/// Members from an invite or update: valid ids, unique, not too many.
fn members_of(list: &[Member]) -> Option<Vec<Member>> {
    let mut out: Vec<Member> = Vec::new();
    for member in list {
        if !valid_user_id(&member.id) {
            return None;
        }
        if !out.iter().any(|m| m.id == member.id) {
            out.push(member.clone());
        }
    }
    (out.len() <= MAX_MEMBERS).then_some(out)
}

/// Sets a group's members; names we already had (the server's word) stay.
fn set_members(room: &mut Room, members: &[Member]) {
    room.members = members.iter().map(|m| m.id.clone()).collect();
    for member in members {
        room.names
            .entry(member.id.clone())
            .or_insert_with(|| Person { username: member.username.clone(), display_name: member.display_name.clone() });
    }
}

pub fn apply(state: &mut State, from: &Sender, envelope: &Envelope, now: chrono::DateTime<chrono::Utc>) -> Vec<Effect> {
    if envelope.v > ENVELOPE_VERSION || from.id == state.me.id || !valid_user_id(&from.id) {
        return Vec::new();
    }
    match state.book.contacts.get(&from.id).map(|c| c.state) {
        Some(ContactState::Blocked) => return Vec::new(),
        Some(_) => state.refresh_contact(from),
        None => {}
    }
    match &envelope.body {
        Body::RoomInvite { room, title, members } => {
            let Some(members) = members_of(members) else { return Vec::new() };
            let me = state.me.id.clone();
            let rejoin = state.rooms.get(room).is_some_and(|r| r.peer.is_none() && r.left && r.owner == from.id);
            if !valid_room_id(room)
                || !room.starts_with('g')
                || !state.accepted(&from.id)
                || !members.iter().any(|m| m.id == me)
                || (state.rooms.contains_key(room) && !rejoin)
            {
                return Vec::new();
            }
            let entry = state.rooms.entry(room.clone()).or_insert_with(|| Room {
                id: room.clone(),
                peer: None,
                title: String::new(),
                owner: from.id.clone(),
                members: Vec::new(),
                names: Default::default(),
                last_at: Some(now),
                last_text: String::new(),
                unread: 0,
                pending: Vec::new(),
                left: false,
            });
            entry.title = title.chars().take(100).collect();
            entry.left = false;
            entry.names.insert(from.id.clone(), Person::from(from));
            entry.names.insert(me, Person::from(&state.me));
            set_members(entry, &members);
            Vec::new()
        }
        Body::RoomUpdate { room, title, members } => {
            let Some(members) = members_of(members) else { return Vec::new() };
            let me = state.me.id.clone();
            if let Some(room) = state.rooms.get_mut(room).filter(|r| r.peer.is_none() && r.owner == from.id && !r.left)
            {
                room.title = title.chars().take(100).collect();
                set_members(room, &members);
                room.left = !room.members.contains(&me);
            }
            Vec::new()
        }
        Body::RoomLeave { room } => {
            if let Some(room) = state.rooms.get_mut(room).filter(|r| r.peer.is_none() && !r.left) {
                // Only the sender themself leaves: nobody else is taken out this way.
                room.members.retain(|m| *m != from.id);
            }
            Vec::new()
        }
        Body::Msg { room, text } => {
            let is_bot = state.is_bot;
            let (Some(room), mut effects) = state.room_for(room, from, now) else { return Vec::new() };
            let message = Message {
                id: envelope.id.clone(),
                from: from.id.clone(),
                at: envelope.sent_at,
                text: text.clone(),
                edited: false,
                deleted: false,
            };
            if is_bot {
                room.add_pending(&message.id, day_of(&message.at));
            } else {
                room.unread += 1;
            }
            if room.last_at.is_none_or(|last| last <= envelope.sent_at) {
                room.last_at = Some(envelope.sent_at);
                room.last_text = text.chars().take(100).collect();
            }
            effects.push(Effect::Append { room: room.id.clone(), message });
            effects
        }
        Body::MsgEdit { room, msg, at, text } => {
            let (room, mut effects) = state.room_for(room, from, now);
            if let Some(room) = room {
                effects.push(Effect::Edit {
                    room: room.id.clone(),
                    day: day_of(at),
                    msg: msg.clone(),
                    from: from.id.clone(),
                    text: text.clone(),
                });
            }
            effects
        }
        Body::MsgDelete { room, msg, at } => {
            let (room, mut effects) = state.room_for(room, from, now);
            if let Some(room) = room {
                effects.push(Effect::Delete {
                    room: room.id.clone(),
                    day: day_of(at),
                    msg: msg.clone(),
                    from: from.id.clone(),
                });
            }
            effects
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn sender(name: &str) -> Sender {
        Sender { id: format!("id-{name}"), username: name.into(), display_name: name.to_uppercase() }
    }

    fn state(me: &str) -> State {
        State { me: sender(me), book: Book::default(), rooms: Rooms::new(), is_bot: false }
    }

    fn member(name: &str) -> Member {
        let s = sender(name);
        Member { id: s.id, username: s.username, display_name: s.display_name }
    }

    fn envelope(body: Body) -> Envelope {
        Envelope { v: ENVELOPE_VERSION, id: "m1".into(), sent_at: Utc::now(), body }
    }

    fn befriend(s: &mut State, name: &str) {
        let who = sender(name);
        s.book.contacts.insert(
            who.id,
            Contact {
                state: ContactState::Accepted,
                username: who.username,
                display_name: who.display_name,
                since: Utc::now(),
            },
        );
    }

    fn block(s: &mut State, name: &str) {
        let who = sender(name);
        s.book.contacts.insert(
            who.id.clone(),
            Contact {
                state: ContactState::Blocked,
                username: who.username,
                display_name: who.display_name,
                since: Utc::now(),
            },
        );
    }

    #[test]
    fn a_stranger_message_takes_them_in_and_opens_the_chat() {
        let mut bob = state("bob");
        let room = direct_room_id("id-bob", "id-alice");
        let msg = envelope(Body::Msg { room: room.clone(), text: "hi".into() });
        let effects = apply(&mut bob, &sender("alice"), &msg, Utc::now());
        assert_eq!(bob.book.contacts["id-alice"].state, ContactState::Accepted);
        assert!(
            matches!(&effects[..], [Effect::Append { room: r, message }] if *r == room && message.from == "id-alice")
        );
        assert_eq!(bob.rooms[&room].unread, 1);
        assert_eq!(bob.rooms[&room].title, "ALICE (alice)");
    }

    #[test]
    fn the_badge_counts_unread_messages() {
        let mut alice = state("alice");
        befriend(&mut alice, "bob");
        let room = direct_room_id("id-alice", "id-bob");
        for _ in 0..2 {
            let msg = Body::Msg { room: room.clone(), text: "hi".into() };
            apply(&mut alice, &sender("bob"), &envelope(msg), Utc::now());
        }
        assert_eq!(alice.waiting(), 2);
        alice.rooms.get_mut(&room).unwrap().left = true;
        assert_eq!(alice.waiting(), 0);
    }

    #[test]
    fn an_old_incoming_contact_reads_as_taken() {
        // Talk 0.2 saved contacts with an `Incoming` state; there is no
        // request to answer now, so their messages are taken.
        let mut bob = state("bob");
        block(&mut bob, "someone");
        bob.book.contacts.insert(
            "id-old".into(),
            Contact {
                state: serde_json::from_str("\"incoming\"").unwrap(),
                username: "old".into(),
                display_name: "Old".into(),
                since: Utc::now(),
            },
        );
        assert!(bob.accepted("id-old"));
        let room = direct_room_id("id-bob", "id-old");
        let msg = Body::Msg { room, text: "hi".into() };
        assert_eq!(apply(&mut bob, &sender("old"), &envelope(msg), Utc::now()).len(), 1);
    }

    #[test]
    fn a_chat_opened_by_username_moves_onto_the_peer_id() {
        // Bob wrote first by username: his chat lives under bob's id made of
        // alice's username. Now alice answers in the real direct room.
        let mut alice = state("alice");
        let pseudo = direct_room_id("id-alice", "bob");
        let canonical = direct_room_id("id-alice", "id-bob");
        alice.rooms.insert(
            pseudo.clone(),
            Room {
                id: pseudo.clone(),
                peer: Some("bob".into()),
                title: "bob".into(),
                owner: "bob".into(),
                members: vec!["id-alice".into(), "bob".into()],
                names: Default::default(),
                last_at: Some(Utc::now()),
                last_text: "hello?".into(),
                unread: 1,
                pending: vec![],
                left: false,
            },
        );
        let msg = Body::Msg { room: canonical.clone(), text: "hi".into() };
        let effects = apply(&mut alice, &sender("bob"), &envelope(msg), Utc::now());
        assert_eq!(alice.book.contacts["id-bob"].state, ContactState::Accepted);
        assert!(!alice.rooms.contains_key(&pseudo));
        let room = &alice.rooms[&canonical];
        assert_eq!(room.unread, 2);
        assert_eq!(room.title, "BOB (bob)");
        assert!(matches!(&effects[..],
                [Effect::Migrate { from, to }, Effect::Append { room: r, .. }]
                    if from == &pseudo && to == &canonical && r == &canonical));
    }

    #[test]
    fn blocked_sender_is_ignored() {
        let mut bob = state("bob");
        let mallory = sender("mallory");
        block(&mut bob, "mallory");
        let room = direct_room_id("id-bob", &mallory.id);
        let msg = Body::Msg { room, text: "hi".into() };
        assert!(apply(&mut bob, &mallory, &envelope(msg), Utc::now()).is_empty());
        assert!(!bob.rooms.values().any(|r| r.peer.as_deref() == Some(&mallory.id)));
        assert_eq!(bob.book.contacts[&mallory.id].state, ContactState::Blocked);
    }

    #[test]
    fn only_the_owner_changes_a_group_and_only_members_write() {
        let mut bob = state("bob");
        befriend(&mut bob, "alice");
        befriend(&mut bob, "carol");
        let invite =
            Body::RoomInvite { room: "g1".into(), title: "Team".into(), members: vec![member("alice"), member("bob")] };
        apply(&mut bob, &sender("alice"), &envelope(invite), Utc::now());
        assert_eq!(bob.rooms["g1"].owner, "id-alice");

        let hijack =
            Body::RoomUpdate { room: "g1".into(), title: "Mine".into(), members: vec![member("bob"), member("carol")] };
        apply(&mut bob, &sender("carol"), &envelope(hijack), Utc::now());
        assert_eq!(bob.rooms["g1"].title, "Team");

        let msg = Body::Msg { room: "g1".into(), text: "hi".into() };
        assert!(apply(&mut bob, &sender("carol"), &envelope(msg.clone()), Utc::now()).is_empty());
        assert_eq!(apply(&mut bob, &sender("alice"), &envelope(msg), Utc::now()).len(), 1);

        let kick = Body::RoomUpdate { room: "g1".into(), title: "Team".into(), members: vec![member("alice")] };
        apply(&mut bob, &sender("alice"), &envelope(kick), Utc::now());
        assert!(bob.rooms["g1"].left);
    }

    #[test]
    fn owner_names_give_way_to_the_server() {
        let mut bob = state("bob");
        befriend(&mut bob, "alice");
        let lie = Member { id: "id-carol".into(), username: "admin".into(), display_name: "Administrator".into() };
        let invite = Body::RoomInvite {
            room: "g1".into(),
            title: "T".into(),
            members: vec![member("alice"), member("bob"), lie],
        };
        apply(&mut bob, &sender("alice"), &envelope(invite), Utc::now());
        assert_eq!(bob.rooms["g1"].names["id-carol"].username, "admin");
        apply(&mut bob, &sender("carol"), &envelope(Body::Msg { room: "g1".into(), text: "hi".into() }), Utc::now());
        assert_eq!(bob.rooms["g1"].names["id-carol"].username, "carol");
    }

    #[test]
    fn a_member_leaves_only_by_themself() {
        let mut bob = state("bob");
        befriend(&mut bob, "alice");
        let members = vec![member("alice"), member("bob"), member("carol")];
        apply(
            &mut bob,
            &sender("alice"),
            &envelope(Body::RoomInvite { room: "g1".into(), title: "T".into(), members }),
            Utc::now(),
        );
        apply(&mut bob, &sender("carol"), &envelope(Body::RoomLeave { room: "g1".into() }), Utc::now());
        assert_eq!(bob.rooms["g1"].members, vec!["id-alice", "id-bob"]);
        assert!(!bob.rooms["g1"].left);
    }

    #[test]
    fn invite_cannot_take_a_direct_chat_id() {
        let mut bob = state("bob");
        befriend(&mut bob, "alice");
        let room = direct_room_id("id-bob", "id-carol");
        let invite = Body::RoomInvite { room: room.clone(), title: "x".into(), members: vec![member("bob")] };
        apply(&mut bob, &sender("alice"), &envelope(invite), Utc::now());
        assert!(!bob.rooms.contains_key(&room));
    }
}
