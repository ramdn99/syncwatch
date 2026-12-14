//! `syncwatch-sim`: runs a scripted room in the deterministic simulator and prints a report.
//!
//! Scenario: host + N members (one muted in chat, one without the file), playback starts, a
//! seek, a speed change, a late joiner, chat traffic, and an external subtitle transfer.
//! Optional (ADR 0017): a co-host promotion (`--cohost-at`) and a host crash (`--crash-at`):
//! the first in line (the co-host, if any) takes over after `--grace-s` of silence, the others
//! are welcomed by it, then a seek and chat show the room works under the new host.
//! Exit code 1 if steady-state divergence exceeds the threshold or a protocol violation occurs.

#![allow(clippy::print_stdout)]

use clap::Parser;
use syncwatch_protocol::*;
use syncwatch_sync_core::sim::{LinkConfig, NodeConfig, World};
use syncwatch_sync_core::{Peer, UiAction, UiEvent};

#[derive(Parser, Debug)]
#[command(about = "Simulate a SyncWatch room")]
struct Args {
    /// Members besides the host (at least 3 for the full scenario).
    #[arg(long, default_value_t = 4)]
    members: usize,
    /// One-way latency per member link (ms).
    #[arg(long, default_value_t = 60)]
    latency_ms: i64,
    #[arg(long, default_value_t = 20)]
    jitter_ms: i64,
    /// Loss on the unreliable channel (heartbeats, clock pings), 0..1.
    #[arg(long, default_value_t = 0.05)]
    loss: f64,
    /// Max local clock offset per member (s); members get spread offsets.
    #[arg(long, default_value_t = 30)]
    skew_s: i64,
    /// Player rate drift per member (ppm, spread +-).
    #[arg(long, default_value_t = 300.0)]
    player_drift_ppm: f64,
    #[arg(long, default_value_t = 7)]
    seed: u64,
    /// Simulated duration (s).
    #[arg(long, default_value_t = 120)]
    duration_s: i64,
    /// Fail if steady-state divergence exceeds this (ms).
    #[arg(long, default_value_t = 200.0)]
    max_divergence_ms: f64,
    /// Make member 4 a co-host at this second (0 = never).
    #[arg(long, default_value_t = 0)]
    cohost_at: i64,
    /// Crash the host at this second (0 = never); the first in line takes over.
    #[arg(long, default_value_t = 0)]
    crash_at: i64,
    /// Silence before the first in line takes over (the room default, 8 s).
    #[arg(long, default_value_t = 8)]
    grace_s: i64,
}

fn main() {
    let a = Args::parse();
    // Host + members + the late joiner never exceed the largest room (16).
    let members = a.members.clamp(3, limits::MAX_MEMBERS - 2);
    let mut host = NodeConfig::named("Host");
    host.file = Some(World::sample_identity());
    let mut w = World::new(a.seed, host);
    // The largest member limit, so every simulated member fits (the default is 12).
    let h0 = w.host_idx();
    w.ui(h0, UiAction::SetMaxMembers(limits::MAX_MEMBERS as u8));

    let mut idx = Vec::new();
    for i in 0..members {
        let mut c = NodeConfig::named(&format!("Member{}", i + 1));
        let spread = if members > 1 {
            (i as f64 / (members - 1) as f64) * 2.0 - 1.0
        } else {
            0.0
        };
        c.clock_offset_us = (spread * a.skew_s as f64 * 1e6) as i64;
        c.clock_drift_ppm = spread * 50.0;
        c.player_drift_ppm = -spread * a.player_drift_ppm;
        c.link = LinkConfig {
            latency_us: a.latency_ms * 1000,
            jitter_us: a.jitter_ms * 1000,
            loss: a.loss,
        };
        // Member 2 is missing the file.
        c.file = if i == 1 {
            None
        } else {
            Some(World::sample_identity())
        };
        idx.push(w.add_member(c));
    }
    let h = w.host_idx();
    w.run_for(500_000);
    w.ui(
        h,
        UiAction::ChangeMedia {
            descriptor: World::local_descriptor(),
            own_file: true,
        },
    );
    // Member 1 is muted in chat by the host.
    let muted = w.nodes[idx[0]].id;
    w.ui(h, UiAction::Moderate(Moderation::Mute(muted)));
    w.run_for(2_000_000);
    w.ui(h, UiAction::Play);
    w.run_for(10_000_000);

    let mut report: Vec<(String, f64)> = Vec::new();
    let mut worst_steady = 0.0f64;
    let total = a.duration_s * 1_000_000;
    let mut t = 0;
    let mut seeked = false;
    let mut sped = false;
    let mut late: Option<usize> = None;
    // Succession (ADR 0017).
    let mut succ: Option<usize> = None;
    let mut took_at: Option<i64> = None;
    let mut moved_after_us: Option<i64> = None;
    let mut after_takeover = (0u64, 0u64, 0u128);
    let crash = a.crash_at > 0;
    let in_takeover = |s: i64| crash && (a.crash_at..a.crash_at + a.grace_s + 8).contains(&s);
    while t < total {
        w.run_for(1_000_000);
        t += 1_000_000;
        let d = w.max_divergence_ms();
        let s = t / 1_000_000;
        // Steady state: ignore the 6 s after each disruption.
        let disrupted = (seeked && (30..36).contains(&s))
            || (sped && (50..56).contains(&s))
            || (late.is_some() && (70..80).contains(&s))
            || in_takeover(s)
            || (crash && (a.crash_at + a.grace_s + 12..a.crash_at + a.grace_s + 18).contains(&s));
        if !disrupted {
            worst_steady = worst_steady.max(d);
        }
        if s % 10 == 0 {
            report.push((format!("t={s:>4}s"), d));
        }
        match s {
            30 => {
                w.ui(idx[2], UiAction::Seek(600_000));
                seeked = true;
            }
            40 => w.ui(
                idx[0],
                UiAction::SendChat {
                    client_id: 1,
                    text: "muted member says hi".into(),
                },
            ),
            41 => w.ui(
                idx[2],
                UiAction::SendChat {
                    client_id: 1,
                    text: "great scene".into(),
                },
            ),
            50 => {
                w.ui(h, UiAction::SetSpeed(1250));
                sped = true;
            }
            60 => {
                w.ui(h, UiAction::SetSpeed(1000));
                let bytes: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
                w.host_add_external(ExternalKind::Subtitle, "extra.ass", "ass", bytes);
            }
            s if s == a.cohost_at => {
                let c = w.nodes[idx[3]].id;
                let h = w.host_idx();
                w.ui(
                    h,
                    UiAction::SetCoHost {
                        member: c,
                        on: true,
                    },
                );
            }
            s if crash && s == a.crash_at => {
                let h = w.host_idx();
                let first = match &w.nodes[h].peer {
                    Peer::Host(host) => host.succession_line().first().map(|e| e.id),
                    Peer::Member(_) => None,
                };
                succ = first.and_then(|id| w.nodes.iter().position(|n| n.id == id));
                w.crash(h);
            }
            s if crash && s == a.crash_at + a.grace_s => {
                if let Some(n) = succ {
                    w.take_over(n);
                    took_at = Some(w.now);
                    let x = &w.nodes[n];
                    after_takeover = (x.tx_bytes - x.tx_file_bytes, x.tx_msgs, x.cpu_ns);
                }
            }
            s if crash && s == a.crash_at + a.grace_s + 10 => {
                let h = w.host_idx();
                w.ui(h, UiAction::Seek(1_200_000));
                let m = idx[5];
                w.ui(
                    m,
                    UiAction::SendChat {
                        client_id: 9,
                        text: "after the takeover".into(),
                    },
                );
            }
            70 => {
                let mut c = NodeConfig::named("LateJoiner");
                c.file = Some(World::sample_identity());
                c.clock_offset_us = -7_000_000;
                c.link.latency_us = a.latency_ms * 1000;
                late = Some(w.add_member(c));
            }
            _ => {}
        }
        // Members are back in the room once the new host welcomed every live one.
        if let (Some(n), Some(t0), None) = (succ, took_at, moved_after_us) {
            let new_id = w.nodes[n].identity;
            let all = w.nodes.iter().enumerate().all(|(i, x)| {
                i == n
                    || x.dead
                    || !x.connected
                    || matches!(&x.peer, Peer::Member(m) if m.host_identity == Some(new_id) && m.me.is_some())
            });
            if all {
                moved_after_us = Some(w.now - t0);
            }
        }
    }

    println!(
        "SyncWatch simulation: host + {members} members (+1 late joiner), seed {}",
        a.seed
    );
    println!(
        "latency {} ms +-{} ms, loss {:.0}% (unreliable), clock skew +-{} s, player drift +-{} ppm",
        a.latency_ms,
        a.jitter_ms,
        a.loss * 100.0,
        a.skew_s,
        a.player_drift_ppm
    );
    println!();
    println!("{:<10} {:>18}", "time", "max divergence");
    for (label, d) in &report {
        println!("{label:<10} {d:>15.1} ms");
    }
    println!();
    let mut violations = 0;
    for n in &w.nodes {
        let chat = n
            .ui_events()
            .filter(|u| matches!(u, UiEvent::ChatMessage(_)))
            .count();
        let status = n.peer.local().media;
        println!(
            "{:<11} id={:<3} loaded={:<5} pos={:>9.0} ms  media={:?}  chat-msgs={}  externals={}  violations={}",
            n.cfg.name,
            n.id.0,
            n.player.loaded,
            n.player.pos_ms,
            status,
            chat,
            n.ext_complete.len(),
            n.violations.len()
        );
        for v in &n.violations {
            println!("            violation: {v}");
        }
        violations += n.violations.len();
    }
    println!();
    println!("traffic: {:?}", w.traffic);
    let hn = &w.nodes[w.host_idx()];
    let sim_s = w.now as f64 / 1e6;
    println!(
        "host load: upload {:.1} KB/s room data without file transfers ({:.1} MB of external files on top), \
         {} messages ({:.1}/s; transport overhead not included), \
         state-machine CPU {:.1} ms total = {:.3}% of one core over {:.0} s",
        (hn.tx_bytes - hn.tx_file_bytes) as f64 / 1e3 / sim_s,
        hn.tx_file_bytes as f64 / 1e6,
        hn.tx_msgs,
        hn.tx_msgs as f64 / sim_s,
        hn.cpu_ns as f64 / 1e6,
        hn.cpu_ns as f64 / 1e9 / sim_s * 100.0,
        sim_s
    );
    println!(
        "room size at the end: {} (host included)",
        w.nodes.iter().filter(|n| n.connected).count()
    );
    println!(
        "worst steady-state divergence: {worst_steady:.1} ms (limit {:.0} ms)",
        a.max_divergence_ms
    );
    if let Some(l) = late {
        println!(
            "late joiner position: {:.0} ms vs host {:.0} ms",
            w.pos(l),
            w.pos(w.host_idx())
        );
    }
    let mut succession_ok = true;
    if crash {
        let n = succ.unwrap_or(0);
        let x = &w.nodes[n];
        let since = (w.now - took_at.unwrap_or(w.now)).max(1) as f64 / 1e6;
        let heard = w
            .nodes
            .iter()
            .filter(|y| !y.dead && y.connected)
            .filter(|y| {
                y.ui_events()
                    .any(|u| matches!(u, UiEvent::ChatMessage(c) if c.text == "after the takeover"))
            })
            .count();
        let live = w.nodes.iter().filter(|y| !y.dead && y.connected).count();
        let cohost = matches!(&x.peer, Peer::Host(h) if !h.cohosts().is_empty());
        println!(
            "succession: {} took over (co-host: {}); detection = grace {} s (the session's watchdog), then all members welcomed after {:.0} ms of simulated network",
            x.cfg.name,
            a.cohost_at > 0 && n == idx[3],
            a.grace_s,
            moved_after_us.unwrap_or(-1) as f64 / 1e3
        );
        println!(
            "new host load after the takeover: upload {:.1} KB/s, {:.1} msgs/s, state-machine CPU {:.3}% of one core; chat after the takeover reached {heard} of {live}; former host kept as co-host: {cohost}",
            (x.tx_bytes - x.tx_file_bytes - after_takeover.0) as f64 / 1e3 / since,
            (x.tx_msgs - after_takeover.1) as f64 / since,
            (x.cpu_ns - after_takeover.2) as f64 / 1e9 / since * 100.0,
        );
        succession_ok = moved_after_us.is_some() && heard == live && cohost;
    }
    if worst_steady > a.max_divergence_ms || violations > 0 || !succession_ok {
        println!("RESULT: FAIL");
        std::process::exit(1);
    }
    println!("RESULT: PASS");
}
