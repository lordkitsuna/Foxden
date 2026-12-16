//! Waits for everyone end: when all are ready, at the deadline, or when
//! the slow member leaves.

use chrono::TimeDelta;
use foxden_core::ItemId;
use foxden_sync_play::CommandKind;
use foxden_sync_play::GroupState;
use foxden_sync_play::Message;
use foxden_sync_play::QueuedItem;
use foxden_sync_play::Request;
use foxden_sync_play::SyncPlaySettings;
use foxden_sync_play::Ticks;
use uuid::Uuid;

use crate::common;
use crate::common::Room;

fn state(room: &Room) -> GroupState {
    let group = room
        .groups
        .group_of(&common::session("a"))
        .expect("a group");
    group.playback().state()
}

fn play(room: &mut Room) {
    room.request(
        "a",
        Request::Play {
            items: vec![
                QueuedItem {
                    item_id: ItemId::from_uuid(Uuid::from_u128(1)),
                    run_time: Some(common::seconds(3600)),
                },
                QueuedItem {
                    item_id: ItemId::from_uuid(Uuid::from_u128(2)),
                    run_time: None,
                },
            ],
            index: 0,
            start: Ticks::ZERO,
        },
    );
}

#[test]
fn everyone_ready_starts_the_group_together() {
    let mut room = Room::new(SyncPlaySettings::default(), &["a", "b"]);
    play(&mut room);
    assert!(matches!(room.take("b")[..], [Message::PlayQueue(_)]));
    room.clear();
    room.ready("a", Ticks::ZERO, false);
    common::only_command(&room.take("a"), CommandKind::Pause);
    assert_eq!(state(&room), GroupState::Waiting);
    room.clear();
    room.ready("b", Ticks::ZERO, false);
    let to_a = common::only_command(&room.take("a"), CommandKind::Unpause);
    let to_b = common::only_command(&room.take("b"), CommandKind::Unpause);
    assert_eq!(to_a, to_b, "the same start");
    assert!(to_a.when > room.now, "after the start delay");
    assert_eq!(state(&room), GroupState::Playing);
}

#[test]
fn a_member_that_never_loads_is_not_waited_for_long() {
    let mut room = Room::new(SyncPlaySettings::default(), &["a", "b"]);
    play(&mut room);
    room.ready("a", Ticks::ZERO, false);
    room.pass(TimeDelta::seconds(14));
    assert_eq!(state(&room), GroupState::Waiting);
    room.clear();
    room.pass(TimeDelta::seconds(1));
    assert_eq!(state(&room), GroupState::Playing, "15 s at most");
    common::only_command(&room.take("a"), CommandKind::Unpause);
}

#[test]
fn a_member_whose_session_ends_is_not_waited_for() {
    let mut room = Room::new(SyncPlaySettings::default(), &["a", "b"]);
    play(&mut room);
    room.ready("a", Ticks::ZERO, false);
    room.clear();
    room.groups
        .session_ended(&common::session("b"), room.now, &mut room.sent);
    assert_eq!(state(&room), GroupState::Playing, "a plays at once");
    assert!(
        room.take("a")
            .iter()
            .all(|message| !matches!(message, Message::UserLeft(_))),
        "b may come back"
    );
    room.clear();
    room.pass(TimeDelta::seconds(61));
    assert_eq!(room.take("a"), [Message::UserLeft("b".to_owned())]);
    assert!(
        room.groups.group_of(&common::session("b")).is_none(),
        "b is out"
    );
}

#[test]
fn waiting_for_everyone_pauses_for_a_stall_after_a_grace() {
    let settings = SyncPlaySettings {
        wait_for_everyone: true,
    };
    let mut room = Room::playing(settings, &["a", "b"]);
    let position = room.position();
    room.buffering("b", position);
    room.pass(TimeDelta::seconds(1));
    assert!(room.take("a").is_empty(), "a short stall goes unnoticed");
    room.pass(TimeDelta::seconds(1));
    common::only_command(&room.take("a"), CommandKind::Pause);
    assert_eq!(state(&room), GroupState::Waiting);
    room.clear();
    let paused_at = room.position();
    room.ready("b", paused_at, false);
    common::only_command(&room.take("a"), CommandKind::Unpause);
    assert_eq!(state(&room), GroupState::Playing);
}

#[test]
fn only_the_first_member_at_the_end_moves_the_group_on() {
    let mut room = Room::playing(SyncPlaySettings::default(), &["a", "b"]);
    room.request(
        "a",
        Request::Queue {
            items: vec![QueuedItem {
                item_id: ItemId::from_uuid(Uuid::from_u128(2)),
                run_time: None,
            }],
            mode: foxden_sync_play::QueueMode::Queue,
        },
    );
    let first = room.playing_entry();
    room.request("a", Request::NextItem(first));
    let second = room.playing_entry();
    assert_ne!(first, second);
    room.request("b", Request::NextItem(first));
    assert_eq!(room.playing_entry(), second, "b's late request is ignored");
    assert_eq!(state(&room), GroupState::Waiting, "everyone loads the next");
}

#[test]
fn queue_snapshots_are_stamped_later_each_time() {
    let mut room = Room::playing(SyncPlaySettings::default(), &["a"]);
    room.request(
        "a",
        Request::SetRepeatMode(foxden_sync_play::RepeatMode::All),
    );
    room.request(
        "a",
        Request::SetShuffleMode(foxden_sync_play::ShuffleMode::Shuffle),
    );
    let mut stamps = Vec::new();
    for message in room.take("a") {
        if let Message::PlayQueue(snapshot) = message {
            stamps.push(snapshot.last_update);
        }
    }
    assert_eq!(stamps.len(), 2, "two updates");
    assert!(stamps[0] < stamps[1], "{stamps:?}");
}
