#![allow(clippy::unwrap_used, clippy::expect_used)] // integration tests
//! Co-hosts (ADR 0017): the main host promotes and demotes; a co-host's host powers travel as
//! HostAction requests the main host validates by identity and target; nothing may touch the
//! main host or another co-host; files and .torrent metadata from a co-host go through the
//! main host; the co-host list reaches late joiners, the successor and the next host.
mod common;
use common::*;
use syncwatch_protocol::*;
use syncwatch_sync_core::*;

fn id(w: &sim::World, idx: usize) -> MemberId {
    w.nodes[idx].id
}

fn make_cohost(w: &mut sim::World, idx: usize) {
    let m = id(w, idx);
    w.ui(
        HOST,
        UiAction::SetCoHost {
            member: m,
            on: true,
        },
    );
    w.run_for(500_000);
}

fn info(w: &sim::World, viewer: usize, of: usize) -> MemberInfo {
    let of = id(w, of);
    member(w, viewer)
        .members
        .iter()
        .find(|i| i.id == of)
        .cloned()
        .expect("listed")
}

fn violations(w: &sim::World, idx: usize) -> Vec<&'static str> {
    w.nodes[idx].violations.clone()
}

fn kicked(w: &sim::World, idx: usize) -> bool {
    w.nodes[idx]
        .ui_events()
        .any(|u| matches!(u, UiEvent::Kicked { .. }))
}

/// Sends a raw room message from a member to the host, as a modified client could.
fn forge(w: &mut sim::World, from: usize, msg: Message) {
    let sender = Sender {
        member: w.nodes[from].id,
        identity: w.nodes[from].identity,
    };
    let h = w.host_idx();
    w.deliver_event(h, Event::Net { from: sender, msg });
}

#[test]
fn the_main_host_promotes_and_demotes_and_everyone_sees_the_badge() {
    let (mut w, ids) = room(3, 101);
    make_cohost(&mut w, ids[0]);
    let a = id(&w, ids[0]);
    assert!(host(&w).is_cohost(a));
    for v in &ids {
        assert!(info(&w, *v, ids[0]).cohost, "everyone sees the co-host");
        assert!(!info(&w, *v, ids[1]).cohost);
    }
    assert!(member(&w, ids[0]).is_cohost());
    // A co-host acts with every permission, even where the room's default is "Only me".
    w.ui(
        HOST,
        UiAction::ApplyPreset {
            preset: Preset::OnlyMe,
            custom: Permissions::NONE,
        },
    );
    w.run_for(500_000);
    w.ui(ids[0], UiAction::Pause);
    w.run_for(800_000);
    assert!(host(&w).room().paused, "a co-host may pause under Only me");
    w.ui(ids[1], UiAction::Play);
    w.run_for(800_000);
    assert!(host(&w).room().paused, "a member may not");
    // Demoted: an ordinary member again, with its own permissions.
    w.ui(
        HOST,
        UiAction::SetCoHost {
            member: a,
            on: false,
        },
    );
    w.run_for(500_000);
    assert!(!host(&w).is_cohost(a));
    assert!(!member(&w, ids[0]).is_cohost());
    w.ui(ids[0], UiAction::Play);
    w.run_for(800_000);
    assert!(host(&w).room().paused, "no longer allowed");
    assert!(
        violations(&w, HOST).is_empty(),
        "{:?}",
        violations(&w, HOST)
    );
}

#[test]
fn a_cohost_uses_every_host_power_on_members() {
    let (mut w, ids) = room(4, 102);
    make_cohost(&mut w, ids[0]);
    let c = ids[0];
    let (b, k, x) = (id(&w, ids[1]), id(&w, ids[2]), id(&w, ids[3]));
    // Tracks and delays.
    w.ui(c, UiAction::SelectSub(Selection::Off));
    w.ui(c, UiAction::SetSubDelay(250));
    w.ui(c, UiAction::SetAudioDelay(-100));
    // Permissions and presets.
    w.ui(
        c,
        UiAction::SetPermissions {
            member: b,
            permissions: Permissions::NONE,
        },
    );
    w.run_for(500_000);
    assert_eq!(host(&w).permissions_of(b), Some(Permissions::NONE));
    w.ui(
        c,
        UiAction::ApplyPreset {
            preset: Preset::OnlyMe,
            custom: Permissions::NONE,
        },
    );
    // Chat: settings, mute, delete, clear.
    w.ui(
        c,
        UiAction::SetChatConfig(ChatConfig {
            enabled: true,
            slow_mode_secs: 10,
        }),
    );
    w.ui(c, UiAction::Moderate(Moderation::Mute(b)));
    // Lock, member limit, ready gate.
    w.ui(c, UiAction::Lock(true));
    w.ui(c, UiAction::SetMaxMembers(8));
    w.ui(c, UiAction::SetWaitForEveryone(true));
    w.run_for(1_000_000);
    let s = host(&w).host_settings();
    assert_eq!(
        (
            s.sub_delay_ms,
            s.audio_delay_ms,
            s.locked,
            s.max_members,
            s.wait_for_everyone,
            s.preset
        ),
        (250, -100, true, 8, true, Preset::OnlyMe)
    );
    assert_eq!(host(&w).tracks().subtitle, Selection::Off);
    assert_eq!(host(&w).chat_state().config.slow_mode_secs, 10);
    assert!(info(&w, ids[3], ids[1]).chat_muted);
    // Kick and ban members.
    w.ui(c, UiAction::Kick(k));
    w.ui(c, UiAction::Ban(x));
    w.run_for(1_000_000);
    assert!(kicked(&w, ids[2]) && kicked(&w, ids[3]));
    assert!(host(&w).bans().contains(&w.nodes[ids[3]].identity));
    // The co-host sees the room's settings in its Host controls.
    let last = w.nodes[c]
        .ui_events()
        .filter_map(|u| match u {
            UiEvent::HostSettings(s) => Some(*s),
            _ => None,
        })
        .last()
        .expect("co-host settings");
    assert_eq!(
        (last.locked, last.max_members, last.preset),
        (true, 8, Preset::OnlyMe)
    );
    assert!(
        violations(&w, HOST).is_empty(),
        "{:?}",
        violations(&w, HOST)
    );
}

#[test]
fn every_forbidden_cohost_action_is_refused() {
    let (mut w, ids) = room(3, 103);
    make_cohost(&mut w, ids[0]);
    make_cohost(&mut w, ids[1]);
    let (c, other) = (ids[0], id(&w, ids[1]));
    let main = host(&w).me;
    // From the UI: promote, demote, hand over and close are not sent at all.
    let host_actions = |w: &sim::World| {
        w.nodes[c]
            .sent
            .iter()
            .filter(|(_, m)| matches!(m, Message::HostAction(_) | Message::Request(_)))
            .count()
    };
    let sent_before = host_actions(&w);
    for a in [
        UiAction::SetCoHost {
            member: id(&w, ids[2]),
            on: true,
        },
        UiAction::SetCoHost {
            member: other,
            on: false,
        },
        UiAction::MakeHost(id(&w, ids[2])),
        UiAction::CloseRoom,
    ] {
        w.ui(c, a);
    }
    w.run_for(500_000);
    assert_eq!(
        host_actions(&w) - sent_before,
        0,
        "nothing reached the host"
    );
    let denied = notices(&w, c)
        .iter()
        .filter(|n| {
            matches!(
                n,
                Notice::RequestDenied {
                    reason: DenyReason::NoPermission
                }
            )
        })
        .count();
    assert_eq!(denied, 4);
    // Against the main host or a co-host: refused by the main host and logged.
    for target in [main, other] {
        for a in [
            UiAction::Kick(target),
            UiAction::Ban(target),
            UiAction::Moderate(Moderation::Mute(target)),
            UiAction::SetPermissions {
                member: target,
                permissions: Permissions::NONE,
            },
        ] {
            w.ui(c, a);
        }
    }
    w.run_for(1_000_000);
    let v = violations(&w, HOST);
    assert_eq!(
        v.iter()
            .filter(|w| **w == "co-host action against the main host or a co-host")
            .count(),
        8,
        "{v:?}"
    );
    assert!(host(&w).is_cohost(other) && !kicked(&w, ids[1]));
    assert!(!info(&w, ids[2], ids[1]).chat_muted);
    assert!(host(&w).bans().is_empty());
    assert!(
        !w.nodes[HOST]
            .ui_events()
            .any(|u| matches!(u, UiEvent::RoomClosed))
    );
}

#[test]
fn a_forged_cohost_request_from_a_member_is_rejected_and_logged() {
    let (mut w, ids) = room(2, 104);
    let victim = id(&w, ids[1]);
    for msg in [
        Message::HostAction(HostAction::Kick(victim)),
        Message::HostAction(HostAction::Lock(true)),
        Message::HostAction(HostAction::SetMaxMembers(2)),
        Message::HostAction(HostAction::StageExternal {
            kind: ExternalKind::Subtitle,
            display_name: "x.srt".into(),
            format: "srt".into(),
            size: 10,
            blake3: [7; 32],
        }),
        Message::StageChunk {
            key: StageKey::External([7; 32]),
            offset: 0,
            data: vec![1; 10],
        },
    ] {
        forge(&mut w, ids[0], msg);
    }
    w.run_for(500_000);
    let v = violations(&w, HOST);
    assert_eq!(
        v.iter().filter(|x| x.contains("not a co-host")).count(),
        5,
        "{v:?}"
    );
    assert!(!kicked(&w, ids[1]));
    assert!(!host(&w).is_locked());
    assert_eq!(host(&w).max_members(), 12);
    assert!(host(&w).tracks().manifest.is_empty());
    // A co-host that forges a chunk out of order loses the transfer (and it is logged).
    make_cohost(&mut w, ids[0]);
    w.nodes[ids[0]].stage_files.insert([9; 32], vec![1; 10]);
    forge(
        &mut w,
        ids[0],
        Message::HostAction(HostAction::StageExternal {
            kind: ExternalKind::Subtitle,
            display_name: "y.srt".into(),
            format: "srt".into(),
            size: 10,
            blake3: [9; 32],
        }),
    );
    forge(
        &mut w,
        ids[0],
        Message::StageChunk {
            key: StageKey::External([9; 32]),
            offset: 4,
            data: vec![1; 6],
        },
    );
    w.run_for(500_000);
    assert!(violations(&w, HOST).contains(&"stage chunk out of order or out of bounds"));
    assert!(host(&w).tracks().manifest.is_empty());
}

#[test]
fn a_cohost_file_goes_to_the_main_host_first_then_to_everyone() {
    let (mut w, ids) = room(3, 105);
    make_cohost(&mut w, ids[0]);
    let c = ids[0];
    let bytes: Vec<u8> = (0..40_000u32).map(|i| (i % 251) as u8).collect();
    let blake3 = *blake3::hash(&bytes).as_bytes();
    w.nodes[c].stage_files.insert(blake3, bytes.clone());
    w.ui(
        c,
        UiAction::AddExternal {
            kind: ExternalKind::Subtitle,
            display_name: "cohost.srt".into(),
            format: "srt".into(),
            size: bytes.len() as u64,
            blake3,
        },
    );
    w.run_for(4_000_000);
    // The main host received and checked it, then added it like its own.
    assert_eq!(w.nodes[HOST].stage_files.get(&blake3), Some(&bytes));
    let entry = host(&w)
        .tracks()
        .manifest
        .iter()
        .find(|e| e.blake3 == blake3)
        .cloned()
        .expect("in the room");
    // Everyone else downloaded it from the main host (the extra hop): byte for byte.
    for m in &ids[1..] {
        assert_eq!(
            w.nodes[*m].ext_files.get(&entry.external_id),
            Some(&bytes),
            "member {m}"
        );
    }
    // Only StageChunks went from the co-host; the members got FileChunks from the main host.
    let staged = w.nodes[c]
        .sent
        .iter()
        .filter(|(_, m)| matches!(m, Message::StageChunk { .. }))
        .count();
    assert_eq!(staged, bytes.len().div_ceil(limits::CHUNK_BYTES));
    assert!(
        violations(&w, HOST).is_empty(),
        "{:?}",
        violations(&w, HOST)
    );
}

#[test]
fn a_cohost_torrent_file_list_goes_through_the_main_host() {
    let (mut w, ids) = room(2, 106);
    make_cohost(&mut w, ids[0]);
    let c = ids[0];
    let infohash = Infohash([5; 20]);
    let meta: Vec<u8> = (0..70_000u32).map(|i| (i % 7) as u8).collect();
    w.deliver_event(
        c,
        Event::TorrentMeta {
            infohash,
            torrent: meta.clone(),
            host_port: 0,
        },
    );
    w.ui(
        c,
        UiAction::ChangeMedia {
            descriptor: MediaDescriptor::Torrent(TorrentMedia {
                infohash,
                file_index: 0,
                name: "movie.mkv".into(),
                size: 1_000_000,
                magnet: "magnet:?xt=urn:btih:0505050505050505050505050505050505050505".into(),
            }),
            own_file: false,
        },
    );
    w.run_for(3_000_000);
    // The main host has the co-host's file list (the app verifies and serves it), and the
    // source change went ahead once it was complete.
    assert_eq!(w.nodes[HOST].staged_meta.len(), 1);
    assert_eq!(w.nodes[HOST].staged_meta[0].1, infohash);
    assert_eq!(w.nodes[HOST].staged_meta[0].2, meta);
    assert!(matches!(
        host(&w).descriptor(),
        Some(MediaDescriptor::Torrent(t)) if t.infohash == infohash
    ));
    assert!(
        violations(&w, HOST).is_empty(),
        "{:?}",
        violations(&w, HOST)
    );
}

#[test]
fn late_joiners_reconnects_and_the_successor_get_the_cohost_list_and_the_limit() {
    let (mut w, ids) = room(2, 107);
    w.ui(HOST, UiAction::SetMaxMembers(8));
    make_cohost(&mut w, ids[1]);
    let late = w.add_member(sim::NodeConfig::named("Late"));
    w.run_for(1_000_000);
    assert!(info(&w, late, ids[1]).cohost);
    assert_eq!(member(&w, late).max_members, 8);
    // Co-hosts come first in the line of succession, then the longest present.
    let line: Vec<MemberId> = host(&w).succession_line().iter().map(|e| e.id).collect();
    assert_eq!(line, vec![id(&w, ids[1]), id(&w, ids[0]), id(&w, late)]);
    let st = host(&w).succession_state();
    assert_eq!(st.cohosts, vec![w.nodes[ids[1]].identity]);
    assert_eq!(st.max_members, 8);
    // A co-host that comes back with a fresh invite (new seat, same identity) is a co-host
    // again.
    w.disconnect(ids[1]);
    w.run_for(25_000_000);
    assert_eq!(
        host(&w).seat_of(&w.nodes[ids[1]].identity),
        None,
        "the seat expired"
    );
    let back = w.add_member_with_identity(sim::NodeConfig::named("M1"), w.nodes[ids[1]].identity);
    w.run_for(1_000_000);
    assert!(member(&w, back).is_cohost());
    let seat = host(&w).seat_of(&w.nodes[back].identity).expect("seated");
    assert!(host(&w).is_cohost(seat));
}

#[test]
fn a_hand_over_keeps_the_cohosts_and_the_former_host_becomes_one() {
    let (mut w, ids) = room(3, 108);
    make_cohost(&mut w, ids[1]);
    let old_identity = w.nodes[HOST].identity;
    w.ui(HOST, UiAction::MakeHost(id(&w, ids[0])));
    w.run_for(2_000_000);
    let h = host(&w);
    assert_eq!(h.me, id(&w, ids[0]));
    assert_eq!(h.cohosts(), &[old_identity, w.nodes[ids[1]].identity]);
    assert!(
        h.is_cohost(MemberId::HOST),
        "the former main host is a co-host"
    );
    assert!(h.is_cohost(id(&w, ids[1])));
    // The new line: the co-hosts by seniority, the former host first.
    let line: Vec<MemberId> = h.succession_line().iter().map(|e| e.id).collect();
    assert_eq!(line[..2], [MemberId::HOST, id(&w, ids[1])]);
}

#[test]
fn the_cohost_limit_is_enforced() {
    let (mut w, ids) = room(3, 109);
    // One co-host at most (Settings > Room defaults).
    w.set_host_config(|c| c.max_cohosts = Some(1));
    make_cohost(&mut w, ids[0]);
    make_cohost(&mut w, ids[1]);
    assert!(host(&w).is_cohost(id(&w, ids[0])));
    assert!(!host(&w).is_cohost(id(&w, ids[1])));
    assert!(notices(&w, HOST).contains(&Notice::RequestDenied {
        reason: DenyReason::Invalid
    }));
}
