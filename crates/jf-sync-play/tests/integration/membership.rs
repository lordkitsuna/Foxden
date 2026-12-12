//! Joining, leaving and errors.

use jf_sync_play::CommandKind;
use jf_sync_play::GroupId;
use jf_sync_play::Message;
use jf_sync_play::Request;
use jf_sync_play::SyncPlaySettings;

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
