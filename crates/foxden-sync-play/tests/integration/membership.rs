//! Joining, leaving and errors.

use foxden_sync_play::CommandKind;
use foxden_sync_play::GroupId;
use foxden_sync_play::Message;
use foxden_sync_play::Request;
use foxden_sync_play::SyncPlaySettings;

use crate::common;
use crate::common::Room;

#[test]
fn joining_an_idle_group_stops_the_joiner() {
    let mut room = Room::new(SyncPlaySettings::default(), &["a"]);
    let group = room.group.expect("a group");
    room.groups
        .join(group, common::member("b"), room.now, &mut room.sent);
    let messages = room.take("b");
    assert!(
        matches!(messages[0], Message::GroupJoined(ref info) if info.participants == ["a", "b"])
    );
    common::only_command(&messages, CommandKind::Stop);
    assert_eq!(room.take("a"), [Message::UserJoined("b".to_owned())]);
}

#[test]
fn leaving_tells_both_sides_and_empty_groups_go() {
    let mut room = Room::new(SyncPlaySettings::default(), &["a", "b"]);
    room.groups
        .leave(&common::session("b"), room.now, &mut room.sent);
    assert_eq!(room.take("b"), [Message::GroupLeft]);
    assert_eq!(room.take("a"), [Message::UserLeft("b".to_owned())]);
    room.clear();
    room.groups
        .leave(&common::session("b"), room.now, &mut room.sent);
    assert_eq!(room.take("b"), [Message::NotInGroup], "already out");
    room.groups
        .leave(&common::session("a"), room.now, &mut room.sent);
    assert!(room.groups.is_empty(), "the group is gone");
}

#[test]
fn requests_outside_a_group_and_unknown_groups_are_answered() {
    let mut room = Room::new(SyncPlaySettings::default(), &["a"]);
    room.request("x", Request::Pause);
    assert_eq!(room.take("x"), [Message::NotInGroup]);
    room.clear();
    room.groups.join(
        GroupId::new_random(),
        common::member("x"),
        room.now,
        &mut room.sent,
    );
    assert_eq!(room.take("x"), [Message::GroupDoesNotExist]);
}

#[test]
fn a_member_coming_back_is_told_where_the_group_is() {
    let mut room = Room::playing(SyncPlaySettings::default(), &["a", "b"]);
    room.request("a", Request::Pause);
    room.groups
        .session_ended(&common::session("b"), room.now, &mut room.sent);
    room.clear();
    room.groups
        .session_connected(&common::session("b"), room.now, &mut room.sent);
    let pause = common::only_command(&room.take("b"), CommandKind::Pause);
    assert_eq!(pause.position, room.position());
    assert!(room.take("a").is_empty());
}

#[test]
fn joining_again_restores_quietly() {
    let mut room = Room::playing(SyncPlaySettings::default(), &["a", "b"]);
    let group = room.group.expect("a group");
    room.clear();
    // b's page reloads and joins the group it is in.
    room.groups
        .join(group, common::member("b"), room.now, &mut room.sent);
    let messages = room.take("b");
    assert!(
        matches!(messages[0], Message::GroupJoined(ref info) if info.participants == ["a", "b"]),
        "{messages:?}"
    );
    assert!(
        matches!(messages[1], Message::PlayQueue(_)),
        "where the group is: {messages:?}"
    );
    assert!(room.take("a").is_empty(), "nobody hears it joined again");
}

#[test]
fn a_group_nobody_is_connected_to_is_not_listed() {
    let mut room = Room::playing(SyncPlaySettings::default(), &["a", "b"]);
    room.groups
        .session_ended(&common::session("a"), room.now, &mut room.sent);
    assert_eq!(room.groups.list(room.now).len(), 1, "b is still there");
    room.groups
        .session_ended(&common::session("b"), room.now, &mut room.sent);
    assert!(
        room.groups.list(room.now).is_empty(),
        "waiting for them, unlisted"
    );
    room.groups
        .session_connected(&common::session("b"), room.now, &mut room.sent);
    assert_eq!(room.groups.list(room.now).len(), 1, "b is back");
}
