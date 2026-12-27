//! Joining, leaving and errors.

use foxden_core::ItemId;
use foxden_sync_play::CommandKind;
use foxden_sync_play::GroupId;
use foxden_sync_play::Message;
use foxden_sync_play::QueueMode;
use foxden_sync_play::QueueUpdateReason;
use foxden_sync_play::QueuedItem;
use foxden_sync_play::Request;
use foxden_sync_play::SyncPlaySettings;
use uuid::Uuid;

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
fn a_member_coming_back_after_a_queue_change_is_told_the_queue() {
    let mut room = Room::playing(SyncPlaySettings::default(), &["a", "b"]);
    room.groups
        .session_ended(&common::session("b"), room.now, &mut room.sent);
    // While b is gone, the group moves on to another item.
    room.request(
        "a",
        Request::Queue {
            items: vec![QueuedItem {
                item_id: ItemId::from_uuid(Uuid::from_u128(2)),
                run_time: Some(common::seconds(3600)),
            }],
            mode: QueueMode::Queue,
        },
    );
    let first = room.playing_entry();
    room.request("a", Request::NextItem(first));
    let while_gone = room.take("b");
    assert!(while_gone.is_empty(), "b is gone: {while_gone:?}");
    room.clear();
    room.groups
        .session_connected(&common::session("b"), room.now, &mut room.sent);
    let messages = room.take("b");
    let [Message::PlayQueue(snapshot)] = messages.as_slice() else {
        panic!("the queue, not a command for an entry b does not know: {messages:?}");
    };
    assert_eq!(snapshot.reason, QueueUpdateReason::NewPlaylist);
    assert_eq!(snapshot.playing_index, Some(1), "the new item");
    assert_eq!(snapshot.entries.len(), 2, "the queue as it is now");
    assert!(room.take("a").is_empty());
    // A second time, with nothing missed, b only hears where the group is.
    room.groups
        .session_ended(&common::session("b"), room.now, &mut room.sent);
    room.clear();
    room.groups
        .session_connected(&common::session("b"), room.now, &mut room.sent);
    let messages = room.take("b");
    assert!(
        !messages
            .iter()
            .any(|message| matches!(message, Message::PlayQueue(_))),
        "nothing missed: {messages:?}"
    );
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
