#![allow(clippy::unwrap_used, clippy::expect_used)] // integration tests
//! Crash succession in sync-core (ADR 0017). The session decides when to take over; these
//! tests check what the successor's state machine keeps.

mod common;
use common::*;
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
