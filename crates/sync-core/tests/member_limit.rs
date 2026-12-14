//! The member limit (2, 4, 8, 12 or 16, the host counts as one): only those choices, never below
//! the seats taken, enforced by the host for new identities (kept seats count), and room state
//! that reaches members, late joiners and the next host.
mod common;
use common::*;
use syncwatch_protocol::limits::{DEFAULT_MEMBER_LIMIT, MEMBER_LIMITS};
use syncwatch_protocol::*;
use syncwatch_sync_core::*;

fn limits_seen(w: &sim::World, idx: usize) -> Vec<u8> {
    w.nodes[idx]
        .ui_events()
        .filter_map(|u| match u {
            UiEvent::MemberLimit(n) => Some(*n),
            _ => None,
        })
        .collect()
}

fn kicked(w: &sim::World, idx: usize) -> bool {
    w.nodes[idx]
        .ui_events()
        .any(|u| matches!(u, UiEvent::Kicked { .. }))
}

fn denied(w: &sim::World, idx: usize) -> usize {
    notices(w, idx)
        .iter()
        .filter(|n| {
            matches!(
                n,
                Notice::RequestDenied {
                    reason: DenyReason::Invalid
                }
            )
        })
        .count()
}

#[test]
fn a_new_room_admits_twelve_and_only_the_five_choices_are_accepted() {
    let (mut w, _) = room(1, 81);
    assert_eq!(host(&w).max_members(), DEFAULT_MEMBER_LIMIT);
    assert_eq!(DEFAULT_MEMBER_LIMIT, 12);
    for bad in [0u8, 1, 3, 5, 13, 17, 255] {
        w.ui(HOST, UiAction::SetMaxMembers(bad));
    }
    w.run_for(100_000);
    assert_eq!(denied(&w, HOST), 7);
    assert_eq!(host(&w).max_members(), 12);
    for good in MEMBER_LIMITS {
        w.ui(HOST, UiAction::SetMaxMembers(good));
        w.run_for(100_000);
        assert_eq!(host(&w).max_members(), good);
    }
    assert_eq!(
        protocol_limit_choices(),
        vec![2, 4, 8, 12, 16],
        "exactly these values"
    );
}

fn protocol_limit_choices() -> Vec<u8> {
    MEMBER_LIMITS.to_vec()
}

#[test]
fn a_full_room_refuses_a_new_member_and_nobody_is_kicked() {
    let (mut w, ids) = room(3, 82);
    w.ui(HOST, UiAction::SetMaxMembers(4));
    w.run_for(300_000);
    let late = w.add_member(sim::NodeConfig::named("Fifth"));
    w.run_for(1_000_000);
    assert!(
        kicked(&w, late),
        "the fifth person is refused: the room is full"
    );
    assert!(member(&w, late).me.is_none());
    for m in &ids {
        assert!(!kicked(&w, *m));
        assert!(member(&w, *m).me.is_some());
    }
    assert_eq!(host(&w).seat_count(), 4);
}

#[test]
fn lowering_never_goes_below_the_seats_taken_and_lowering_to_them_stops_admissions() {
    let (mut w, ids) = room(3, 83);
    w.ui(HOST, UiAction::SetMaxMembers(2));
    w.run_for(100_000);
    assert_eq!(denied(&w, HOST), 1, "4 seats taken: 2 is refused");
    assert_eq!(host(&w).max_members(), 12);
    w.ui(HOST, UiAction::SetMaxMembers(4));
    w.run_for(300_000);
    assert_eq!(host(&w).max_members(), 4);
    for m in &ids {
        assert!(!kicked(&w, *m), "lowering removes nobody");
    }
    let late = w.add_member(sim::NodeConfig::named("Late"));
    w.run_for(1_000_000);
    assert!(kicked(&w, late));
}

#[test]
fn a_kept_seat_counts_and_its_owner_still_gets_back_in() {
    let (mut w, ids) = room(3, 84);
    w.ui(HOST, UiAction::SetMaxMembers(4));
    w.run_for(300_000);
    let dropped = ids[1];
    let (id, identity) = (w.nodes[dropped].id, w.nodes[dropped].identity);
    w.disconnect(dropped);
    w.run_for(1_000_000);
    assert_eq!(
        host(&w).seat_count(),
        4,
        "the dropped member's seat is kept"
    );
    let stranger = w.add_member(sim::NodeConfig::named("Stranger"));
    w.run_for(1_000_000);
    assert!(kicked(&w, stranger), "a kept seat is not free");
    // The owner comes back within the keep time: its seat, not a new one.
    let h = w.host_idx();
    w.deliver_event(
        h,
        Event::PeerJoined {
            member: id,
            identity,
            display_name: "M1".into(),
        },
    );
    w.run_for(500_000);
    assert_eq!(host(&w).seat_count(), 4);
    assert_eq!(host(&w).seat_of(&identity), Some(id));
}

#[test]
fn members_and_late_joiners_see_the_limit_and_every_change() {
    let (mut w, ids) = room(1, 85);
    assert_eq!(limits_seen(&w, ids[0]).last(), Some(&12), "in the snapshot");
    w.ui(HOST, UiAction::SetMaxMembers(8));
    w.run_for(500_000);
    assert_eq!(limits_seen(&w, ids[0]).last(), Some(&8), "live change");
    assert_eq!(
        limits_seen(&w, HOST).last(),
        Some(&8),
        "the host's own view"
    );
    let late = w.add_member(sim::NodeConfig::named("Late"));
    w.run_for(1_000_000);
    assert_eq!(limits_seen(&w, late).last(), Some(&8), "late joiner");
    assert_eq!(member(&w, late).max_members, 8);
}

#[test]
fn the_limit_moves_with_a_host_transfer_and_is_in_the_successor_state() {
    let (mut w, ids) = room(2, 86);
    w.ui(HOST, UiAction::SetMaxMembers(4));
    w.run_for(500_000);
    assert_eq!(host(&w).succession_state().max_members, 4);
    w.ui(HOST, UiAction::MakeHost(w.nodes[ids[0]].id));
    w.run_for(2_000_000);
    assert_eq!(w.host_idx(), ids[0]);
    assert_eq!(host(&w).max_members(), 4);
}

/// The largest room really works: host + 15 members over links with latency, jitter and loss
/// stay in sync through play, a seek and a speed change, and chat reaches everyone.
#[test]
fn sixteen_peers_stay_in_sync_with_latency_jitter_and_loss() {
    let mut host_cfg = sim::NodeConfig::named("Host");
    host_cfg.file = Some(sim::World::sample_identity());
    let mut w = sim::World::new(160, host_cfg);
    w.ui(HOST, UiAction::SetMaxMembers(16));
    let mut ids = Vec::new();
    for i in 0..15 {
        let mut c = sim::NodeConfig::named(&format!("M{i}"));
        c.file = Some(sim::World::sample_identity());
        c.clock_offset_us = (i as i64 - 7) * 3_000_000;
        c.link = sim::LinkConfig {
            latency_us: 40_000 + 10_000 * i as i64,
            jitter_us: 60_000,
            loss: 0.2,
        };
        ids.push(w.add_member(c));
    }
    w.run_for(500_000);
    w.ui(
        HOST,
        UiAction::ChangeMedia {
            descriptor: sim::World::local_descriptor(),
            own_file: true,
        },
    );
    w.run_for(3_000_000);
    assert_eq!(host(&w).seat_count(), 16);
    for m in &ids {
        assert!(member(&w, *m).me.is_some(), "member {m} joined");
    }
    w.ui(HOST, UiAction::Play);
    w.run_for(15_000_000);
    assert!(w.max_divergence_ms() < 150.0, "{}", w.max_divergence_ms());
    w.ui(ids[7], UiAction::Seek(300_000));
    w.run_for(15_000_000);
    assert!(
        w.max_divergence_ms() < 150.0,
        "after a seek: {}",
        w.max_divergence_ms()
    );
    w.ui(HOST, UiAction::SetSpeed(1250));
    w.run_for(15_000_000);
    assert!(
        w.max_divergence_ms() < 150.0,
        "after a speed change: {}",
        w.max_divergence_ms()
    );
    w.ui(
        ids[14],
        UiAction::SendChat {
            client_id: 1,
            text: "sixteen".into(),
        },
    );
    w.run_for(2_000_000);
    for i in std::iter::once(HOST).chain(ids.iter().copied()) {
        assert_eq!(chat_texts(&w, i), vec!["sixteen".to_string()], "node {i}");
    }
    for n in &w.nodes {
        assert!(n.violations.is_empty(), "{:?}", n.violations);
    }
}
