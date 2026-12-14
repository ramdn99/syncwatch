#![allow(clippy::unwrap_used, clippy::expect_used)] // integration tests
//! Crash succession in sync-core (ADR 0017). The session decides when to take over; these
//! tests check what the successor's state machine keeps.

mod common;
use common::*;
use syncwatch_protocol::*;
use syncwatch_sync_core::sim::World;
use syncwatch_sync_core::*;

/// Two people: the member alone with a crashed host takes over a room of one and keeps the
/// media, playback, the room rules and the chat history (2026-12-14: no lone-member rule).
#[test]
fn a_member_alone_with_a_crashed_host_keeps_the_room() {
    let (mut w, ids) = room(1, 61);
    let m = ids[0];
    w.ui(HOST, UiAction::Lock(true));
    w.ui(HOST, UiAction::Play);
    w.ui(
        m,
        UiAction::SendChat {
            client_id: 1,
            text: "before the crash".into(),
        },
    );
    w.run_for(3_000_000);
    assert!(!member(&w, m).line.is_empty(), "the member is in the line");
    w.crash(HOST);
    w.run_for(8_000_000);
    w.take_over(m);
    w.run_for(1_000_000);
    assert!(w.nodes[m].peer.is_host());
    let h = host(&w);
    assert!(h.is_locked(), "the room rules carry over");
    assert!(
        h.chat_history()
            .iter()
            .any(|c| c.text == "before the crash"),
        "the chat history carries over"
    );
    assert!(h.connected_members().is_empty(), "a room of one");
    assert!(w.nodes[m].player.loaded && !w.nodes[m].player.paused);
    assert!(w.nodes[m].violations.is_empty());
}

/// Regression (real windows, 2026-12-14): right after a hand-over, the old host's last frames
/// (still sent as the host id) and frames from a member whose seat just dropped reach the new
/// host. They are dropped quietly; a stranger is still a protocol violation.
#[test]
fn late_frames_from_a_departed_host_or_dropped_seat_are_not_violations() {
    let mut h = HostMachine::new(HostConfig::new(Identity([1; 32]), "New host"), 0);
    let _ = h.handle(
        clock(1),
        Event::PeerJoined {
            member: MemberId(2),
            identity: Identity([2; 32]),
            display_name: "B".into(),
        },
    );
    let _ = h.handle(
        clock(2),
        Event::PeerLeft {
            member: MemberId(2),
        },
    );
    let ping = || Message::TimePing { id: 1, t0_us: 3 };
    let violations = |fx: Vec<Effect>| {
        fx.iter()
            .filter(|e| matches!(e, Effect::ProtocolViolation { .. }))
            .count()
    };
    let old_host = Sender {
        member: MemberId::HOST,
        identity: Identity([7; 32]),
    };
    let dropped = Sender {
        member: MemberId(2),
        identity: Identity([2; 32]),
    };
    let stranger = Sender {
        member: MemberId(9),
        identity: Identity([9; 32]),
    };
    for from in [old_host, dropped] {
        let fx = h.handle(clock(3), Event::Net { from, msg: ping() });
        assert_eq!(violations(fx), 0, "{from:?}");
    }
    let fx = h.handle(
        clock(4),
        Event::Net {
            from: stranger,
            msg: ping(),
        },
    );
    assert_eq!(violations(fx), 1);
}

const GRACE_US: i64 = 8_000_000;

fn lost_all_count(w: &World) -> usize {
    w.nodes[HOST]
        .effects
        .iter()
        .filter(|(_, e)| matches!(e, Effect::LostAllMembers))
        .count()
}

/// A member's deliberate leave as the session delivers it: Bye, then the transport closes.
fn leave(w: &mut World, m: usize) {
    let from = Sender {
        member: w.nodes[m].id,
        identity: w.nodes[m].identity,
    };
    w.deliver_event(
        HOST,
        Event::Net {
            from,
            msg: Message::Bye,
        },
    );
    w.disconnect(m);
}

fn lost_all_room(n: usize, seed: u64) -> (World, Vec<usize>) {
    let (mut w, ids) = room(n, seed);
    w.set_host_config(|c| c.lost_all_grace_us = Some(GRACE_US));
    w.run_for(3_000_000);
    (w, ids)
}

/// The old host after a long cut (2026-12-14): every member dropped for longer than the grace,
/// so the successors have taken over without it. It gives up the room, once.
#[test]
fn a_host_that_lost_every_member_gives_up_the_room() {
    let (mut w, ids) = lost_all_room(2, 71);
    for &m in &ids {
        w.disconnect(m);
    }
    w.run_for(GRACE_US - 500_000);
    assert_eq!(lost_all_count(&w), 0, "not before the grace");
    w.run_for(1_000_000);
    assert_eq!(lost_all_count(&w), 1);
    w.run_for(30_000_000);
    assert_eq!(lost_all_count(&w), 1, "only once");
}

/// Two people: the member that dropped was the successor, so it has taken over by now.
#[test]
fn two_people_the_host_gives_up_after_the_member_dropped() {
    let (mut w, ids) = lost_all_room(1, 72);
    w.disconnect(ids[0]);
    w.run_for(GRACE_US + 500_000);
    assert_eq!(lost_all_count(&w), 1);
}

/// Members who left with a Bye do not count: the host keeps its (empty) room.
#[test]
fn members_who_left_do_not_make_the_host_give_up() {
    let (mut w, ids) = lost_all_room(2, 73);
    for &m in &ids {
        leave(&mut w, m);
    }
    w.run_for(60_000_000);
    assert_eq!(lost_all_count(&w), 0);
}

/// One left, the other (the successor) dropped: the dropped one may have taken over.
#[test]
fn one_left_and_the_successor_dropped_counts_as_lost() {
    let (mut w, ids) = lost_all_room(2, 74);
    let line = host(&w).standby_successors();
    let (succ, other) = if line.first().map(|e| e.id) == Some(w.nodes[ids[0]].id) {
        (ids[0], ids[1])
    } else {
        (ids[1], ids[0])
    };
    leave(&mut w, other);
    w.disconnect(succ);
    w.run_for(GRACE_US + 500_000);
    assert_eq!(lost_all_count(&w), 1);
}

/// A member back within the grace (re-invited into its kept seat): nothing happens, and the
/// clock starts again from the next drop.
#[test]
fn a_member_back_within_the_grace_keeps_the_host() {
    let (mut w, ids) = lost_all_room(2, 75);
    for &m in &ids {
        w.disconnect(m);
    }
    w.run_for(5_000_000);
    let (member, identity, display_name) = (
        w.nodes[ids[0]].id,
        w.nodes[ids[0]].identity,
        w.nodes[ids[0]].cfg.name.clone(),
    );
    w.deliver_event(
        HOST,
        Event::PeerJoined {
            member,
            identity,
            display_name,
        },
    );
    w.run_for(30_000_000);
    assert_eq!(lost_all_count(&w), 0);
}

/// Off unless the session turns it on (signaling rooms: members come back through the server).
#[test]
fn lost_all_is_off_by_default() {
    let (mut w, ids) = room(2, 76);
    w.run_for(3_000_000);
    for &m in &ids {
        w.disconnect(m);
    }
    w.run_for(60_000_000);
    assert_eq!(lost_all_count(&w), 0);
}
