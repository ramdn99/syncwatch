#![allow(clippy::unwrap_used, clippy::expect_used)] // integration tests
//! Crash succession in sync-core (ADR 0017). The session decides when to take over; these
//! tests check what the successor's state machine keeps.

mod common;
use common::*;
use syncwatch_protocol::*;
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
