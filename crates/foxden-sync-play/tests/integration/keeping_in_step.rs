//! While the group plays, a member that falls behind catches up alone.

use chrono::TimeDelta;
use foxden_sync_play::CommandKind;
use foxden_sync_play::GroupState;
use foxden_sync_play::Message;
use foxden_sync_play::SyncPlaySettings;
use foxden_sync_play::SyncStatus;
use foxden_sync_play::Ticks;

use crate::common;
use crate::common::Room;

fn status(room: &Room, name: &str) -> SyncStatus {
    let group = room
        .groups
        .group_of(&common::session(name))
        .expect("a group");
    let member = group
        .members()
        .iter()
        .find(|member| member.session_id == common::session(name))
        .expect("a member");
    member.sync
}

#[test]
fn a_stalled_member_catches_up_without_the_others() {
    let mut room = Room::playing(SyncPlaySettings::default(), &["a", "b", "c"]);
    let stalled_at = room.position();
    room.buffering("b", stalled_at);
    room.pass(TimeDelta::seconds(4));
    assert!(room.take("a").is_empty(), "a plays on: {:?}", room.sent);
    assert!(room.take("c").is_empty(), "c plays on");

    // b plays again, four seconds behind: it is sent ahead of the group.
    room.ready("b", stalled_at, true);
    let seek = common::only_command(&room.take("b"), CommandKind::Seek);
    assert!(seek.position > room.position(), "ahead of the group");
    assert!(room.take("a").is_empty(), "a is not disturbed");
    room.clear();

    // It loads in a second and waits there for the group.
    room.pass(TimeDelta::seconds(1));
    room.ready("b", seek.position, false);
    let unpause = common::only_command(&room.take("b"), CommandKind::Unpause);
    assert_eq!(unpause.position, seek.position);
    assert!(unpause.when > room.now, "when the group gets there");
    let group_then = room.position() + Ticks::from_time_delta(unpause.when - room.now);
    assert_eq!(group_then, seek.position, "exactly in step");
    assert_eq!(status(&room, "b"), SyncStatus::InSync);
    assert!(
        room.take("a").is_empty() && room.take("c").is_empty(),
        "nobody else hears of it"
    );
}

#[test]
fn a_small_drift_is_left_alone() {
    let mut room = Room::playing(SyncPlaySettings::default(), &["a", "b"]);
    let behind = room.position() - Ticks::from_millis(300);
    room.ready("b", behind, true);
    assert!(room.take("b").is_empty(), "within 500 ms");
    assert_eq!(status(&room, "b"), SyncStatus::InSync);
}

#[test]
fn a_slightly_late_catch_up_starts_where_the_group_is() {
    let mut room = Room::playing(SyncPlaySettings::default(), &["a", "b"]);
    let stalled_at = room.position();
    room.buffering("b", stalled_at);
    room.pass(TimeDelta::seconds(4));
    room.ready("b", stalled_at, true);
    let seek = common::only_command(&room.take("b"), CommandKind::Seek);
    room.clear();
    // Its load took longer than the lead: the group passed that point
    // 300 ms ago, within the tolerance.
    let lead = seek.position - room.position();
    room.pass(lead.to_time_delta() + TimeDelta::milliseconds(300));
    room.ready("b", seek.position, false);
    let unpause = common::only_command(&room.take("b"), CommandKind::Unpause);
    let group_then = room.position() + Ticks::from_time_delta(unpause.when - room.now);
    assert_eq!(
        unpause.position, group_then,
        "the group's position, for the player to close the gap"
    );
    assert_eq!(status(&room, "b"), SyncStatus::InSync);
}

#[test]
fn a_member_that_keeps_missing_plays_on_its_own_for_a_while() {
    let mut room = Room::playing(SyncPlaySettings::default(), &["a", "b"]);
    let start = room.position();
    room.ready("b", start - common::seconds(10), true);
    for attempt in 1..=3 {
        let seek = common::only_command(&room.take("b"), CommandKind::Seek);
        room.clear();
        // Its player keeps failing to seek: it reports where it was.
        room.pass(TimeDelta::seconds(1));
        room.ready("b", seek.position - common::seconds(30), false);
        let messages = room.take("b");
        if attempt < 3 {
            let next = common::only_command(&messages, CommandKind::Seek);
            assert!(
                next.position > room.position(),
                "a longer lead: attempt {attempt}"
            );
        } else {
            let unpause = common::only_command(&messages, CommandKind::Unpause);
            assert_eq!(
                unpause.position,
                seek.position - common::seconds(30),
                "from where it is"
            );
            assert!(matches!(status(&room, "b"), SyncStatus::OnItsOwn { .. }));
        }
    }
    room.clear();
    room.pass(TimeDelta::seconds(30));
    assert!(room.take("b").is_empty(), "left alone");
    room.pass(TimeDelta::seconds(31));
    common::only_command(&room.take("b"), CommandKind::Seek);
    assert!(room.take("a").is_empty(), "a never noticed");
}

#[test]
fn a_late_joiner_starts_where_the_group_is() {
    let mut room = Room::playing(SyncPlaySettings::default(), &["a", "b"]);
    room.pass(TimeDelta::seconds(60));
    room.clear();
    let group = room.group.expect("a group");
    room.groups
        .join(group, common::member("c"), room.now, &mut room.sent);
    let messages = room.take("c");
    let Some(Message::PlayQueue(snapshot)) = messages.get(1) else {
        panic!("the queue after GroupJoined: {messages:?}");
    };
    assert!(snapshot.is_playing);
    assert_eq!(snapshot.last_update, room.now, "stamped when sent");
    assert_eq!(
        snapshot.start_position,
        room.position(),
        "the position then"
    );
    assert_eq!(
        room.take("a"),
        [Message::UserJoined("c".to_owned())],
        "a only hears of c"
    );
    room.clear();

    // Its player took 3 s to start: it is sent ahead, nobody waits.
    room.pass(TimeDelta::seconds(3));
    room.ready("c", snapshot.start_position, false);
    let seek = common::only_command(&room.take("c"), CommandKind::Seek);
    assert!(seek.position > room.position());
    assert!(room.take("a").is_empty());
    let state = room
        .groups
        .group_of(&common::session("a"))
        .expect("a group")
        .playback()
        .state();
    assert_eq!(state, GroupState::Playing);
}
