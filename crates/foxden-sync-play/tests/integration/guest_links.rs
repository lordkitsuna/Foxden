//! Guests let in through a link (P21.5).

use chrono::TimeDelta;
use foxden_sync_play::GuestLink;
use foxden_sync_play::GuestLinkOptions;
use foxden_sync_play::GuestRefusal;
use foxden_sync_play::Message;
use foxden_sync_play::NewGuest;
use foxden_sync_play::NewMember;
use foxden_sync_play::SyncPlaySettings;
use uuid::Uuid;

use crate::common;
use crate::common::Room;

fn room_with_link(max_guests: Option<u32>) -> Room {
    let mut room = Room::new(SyncPlaySettings::default(), &["a"]);
    let link = GuestLink {
        code: "code".to_owned(),
        group_id: room.group.expect("a group"),
        creator_id: Uuid::from_u128(u128::from(b'a')),
        options: GuestLinkOptions {
            control: true,
            max_guests,
            expires: room.now + TimeDelta::hours(24),
        },
        created: room.now,
    };
    assert!(room.groups.add_guest_link(link), "the group exists");
    room
}

fn guest(token: &str) -> NewGuest {
    NewGuest {
        code: "code".to_owned(),
        token: token.to_owned(),
        name: "Gus".to_owned(),
        device_id: format!("guest-{token}"),
    }
}

/// The guest of `token` joins as session `name`.
fn join(room: &mut Room, token: &str, name: &str) -> bool {
    let group = room.group.expect("a group");
    let member = NewMember {
        session_id: common::session(name),
        user_id: Uuid::from_u128(u128::from(b'a')),
        user_name: format!("{name} (guest)"),
    };
    room.groups
        .join_guest(token, group, member, room.now, &mut room.sent)
}

#[test]
fn a_guest_joins_only_its_links_group() {
    let mut room = room_with_link(None);
    room.groups
        .admit_guest(guest("t"), room.now)
        .expect("let in");
    let other = room
        .groups
        .create(common::member("b"), "other", None, room.now, &mut room.sent);
    let member = NewMember {
        session_id: common::session("g"),
        user_id: Uuid::nil(),
        user_name: "g".to_owned(),
    };
    assert!(
        !room
            .groups
            .join_guest("t", other.id, member, room.now, &mut room.sent),
        "not another group"
    );
    assert!(join(&mut room, "t", "g"), "its own group");
    assert!(
        room.groups.group_of(&common::session("g")).is_some(),
        "joined"
    );
}

#[test]
fn revoking_a_link_puts_its_guests_out() {
    let mut room = room_with_link(None);
    room.groups
        .admit_guest(guest("t"), room.now)
        .expect("let in");
    assert!(join(&mut room, "t", "g"), "joined");
    room.clear();
    room.groups
        .revoke_guest_link("code", room.now, &mut room.sent);
    assert_eq!(room.take("g"), [Message::GroupLeft]);
    assert!(room.groups.guest("t", room.now).is_none());
    assert!(room.groups.guest_link("code", room.now).is_none());
}

#[test]
fn a_guest_leaving_frees_its_place() {
    let mut room = room_with_link(Some(1));
    room.groups
        .admit_guest(guest("t1"), room.now)
        .expect("let in");
    assert_eq!(
        room.groups.admit_guest(guest("t2"), room.now),
        Err(GuestRefusal::Full)
    );
    assert!(join(&mut room, "t1", "g"), "joined");
    room.groups
        .leave(&common::session("g"), room.now, &mut room.sent);
    assert!(
        room.groups.guest("t1", room.now).is_none(),
        "its pass ended"
    );
    assert!(
        room.groups.admit_guest(guest("t2"), room.now).is_ok(),
        "a place is free"
    );
}

#[test]
fn the_link_ends_with_its_group_and_at_its_expiry() {
    let mut room = room_with_link(None);
    room.groups
        .admit_guest(guest("t"), room.now)
        .expect("let in");
    assert!(join(&mut room, "t", "g"), "joined");
    room.now += TimeDelta::hours(25);
    room.clear();
    room.groups.tick(room.now, &mut room.sent);
    assert_eq!(room.take("g"), [Message::GroupLeft], "expired");
    assert_eq!(
        room.groups.guest_links(room.group.expect("a group")).len(),
        0
    );

    let mut room = room_with_link(None);
    room.groups
        .leave(&common::session("a"), room.now, &mut room.sent);
    assert!(
        room.groups.guest_link("code", room.now).is_none(),
        "group gone"
    );
}
