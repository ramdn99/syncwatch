# ADR 0017: Succession without a server, standby links, co-hosts

Status: accepted (Milestone 9 follow-up, 2026-12-14). Protocol 6 added succession, protocol 7
added co-hosts. Supersedes the "the room ends when the host leaves" rule of ADR 0014 for
invite rooms. ADR 0007 still describes succession in dev rooms that use the signaling server.

## Context

Release builds join with copy-and-paste invites (ADR 0014). With no server, nobody can tell
the members who the new host is or how to reach them. Until now a host that left or crashed
ended the room. The maintainer asked for:
- **Close room** ends the room for everyone;
- closing the window, quitting, an update or the end of the Windows session **hands the room
  over**, after a question that can be turned off ("Ask before closing while hosting");
- a crash or a lost connection leads to an **automatic takeover** after a grace period;
- the line of succession: co-hosts first, by seniority, then the members present longest;
- **co-hosts**: host powers except over hosts, with enforcement on the main host;
- protection against two hosts at once (split brain).

## Decisions

### The line of succession (`crates/sync-core/src/host.rs`)

- The main host computes the line: co-hosts in the order they were made, then the connected
  members by how long they have been present. It sends the line to everyone
  (`Command::Line`: id, identity, name).
- The first successors get the full `SuccessionState`: every kept seat with its identity,
  custom permissions, mutes, bans, lock, member limit, co-host list and chat history (cut to
  40 KB). Two successors get it while the room has at most 7 members besides the host
  (`STANDBY_TWO_UP_TO`), only the first above that.

### Standby links (`crates/net/src/session_succession.rs`)

- Every member keeps an idle WebRTC link to each successor ranked above it. The offer,
  answer and ICE candidates travel through the main host (`Message::Standby`). The host relays
  only pairs that are in the line, fills in the sender itself, and relays at most 120 signals
  per member and minute.
- A standby link authenticates like any room link (ADR 0006). The successor proves the
  identity the host announced, and the member proves its own. A failed link is retried after
  10 s.
- Members with no working standby link see "Waiting for the new host to invite you". The new
  host gets a **Re-invite** list of the kept seats.

### Hand-over and takeover

- **Hand-over** (window close, quit, update, Windows session end): the host sends the full
  `HostTransfer`. The new host says `Takeover` on its standby links, the members switch at
  once, and the old host leaves. The exit waits at most 1.8 s, plus 150 ms for the last
  frames. Windows logoff, restart and shutdown arrive through a `WM_QUERYENDSESSION` subclass
  (`apps/desktop/src-tauri/src/native/session_end.rs`).
- **Crash** (kill, power loss, a cut network): the successor ranked r takes over once its own
  link to the host has been silent for grace × (r + 1). The grace period is 8 s by default,
  4-60 s in Settings > Room defaults. A member accepts a takeover only when its own host link
  is silent or closed, or the host announced the hand-over. The exchange has two phases:
  `Takeover` carries a signed proof, and `TakeoverAnswer` follows.
- **Close room** ends the room for everyone; there is no takeover.

### Fencing (split brain)

- Every frame carries the succession term (`Envelope.term`), and each takeover raises it.
- A member that has switched answers the old host with `Fenced` and the new host's signed
  takeover proof (`sign_takeover`/`verify_takeover`: room id, term, new host identity). The
  old host checks the proof, steps down for good and sees "The room moved to <name>". It can
  come back only as a member, through a fresh invite.
- The old host's invites become void, because the new host does not know them.
- A member that joins later adopts the term from its host's frames.

### Co-hosts (protocol 7)

- The main host makes a member a co-host ("Make host") or removes the status. The co-host
  list is kept **by identity**, so a co-host that rejoins with a fresh invite gets the status
  back. A former main host becomes the first co-host under the new main host.
- A co-host's host action travels as `Message::HostAction` to the main host. The main host
  checks two things: that the sender's identity is on the co-host list, and that the target
  is neither the main host nor a co-host. Only then does it apply the action, the same way as
  its own. Anything else is refused and logged as a protocol violation.
- A co-host can: choose tracks and delays, add audio and subtitle files, set permissions and
  presets, change chat settings, mute, delete and clear chat, kick, ban, lock, set the
  ready-gate options, change the source and set the member limit.
- A co-host cannot: act on a host, promote or demote anyone, hand over the main role, or close
  the room. It only has **Leave**. The UI shows these actions disabled, with the reason as a
  tooltip, and sync-core refuses them before anything is sent.
- **The extra hop.** Files and torrent metadata from a co-host go to the main host first.
  - Files: `StageExternal`, then `StageRequest`, then `StageChunk` (bulk lane). The main host
    checks the blake3 hash and adds the file as its own, and it then goes to everyone as usual.
  - Torrent metadata: `StageTorrentMeta`, then chunks, with the infohash checked.
  - Cost: a co-host's file crosses the network twice, and the room waits for the upload to
    the main host. A co-host's file always keeps the standard size ceilings (20 MB subtitles,
    1 GB audio), even when the room says "No limit".
  - A co-host's torrent change waits for its file list for at most 15 s. After that the host
    looks the torrent up in the swarm as before.
- The co-host limit is a setting: 0 means no limit beyond the member limit, otherwise 1-15.
- Co-hosts see the room settings in Host controls (`Command::CoHostView`, sent only to
  co-hosts).

## Measurements

### Takeover time

| Case | Where | Result |
|---|---|---|
| Hand-over on close | session harness (`crates/net/tests/session.rs`) | everyone on the new host in under 2 s |
| Crash, first in line | session harness | 8-9 s (grace 8 s) |
| Crash, first and second in line both gone | session harness | 16-17 s |
| Crash with a co-host first in line | session harness | under 10 s |
| 16 people, a co-host first in line, host killed | session harness | all 14 members on the co-host after 8.0 s |
| 3 real windows over invites, direct, host killed (taskkill /F) | `two-windows.ps1 -Scenario succession -Handshake manual` | B took over 8.03 s after its last host frame; C followed 57 ms later; worst position difference afterwards 65 ms |
| Same, relay-only through local coturn (every link `relayed=true`, the standby link too) | `... -Ice coturn` | C (admitted 4.5 s before B, so longest present) took over 8.04 s after its last host frame; B followed 42 ms later; worst position difference 42 ms. The standby link was ready 0.4 s after B joined |

### Co-hosts and hand-over in real windows

Command: `two-windows.ps1 -Scenario cohost -Handshake manual` (3 debug windows, real mpv, no
mouse or keyboard input). Both runs passed all 17 checks.

| Step | Direct | Relay-only (local coturn) |
|---|---|---|
| Co-host's subtitle file: listed on the co-host after the main host took it / selected on C | 154 ms / 290 ms | passed |
| Lock, unlock, member limit 8, a refused kick of the main host | passed | passed |
| A quits with "Hand over" (what the close dialog calls): B is main host / C follows | about 250 ms / 30 ms later (749 ms in the lab's measure, which includes a 500 ms pause before the quit) | 756 ms in the same measure |
| Chat and pause under B | passed | passed |
| B's Close room reaches C | 582 ms | passed |

Two bugs that only the real windows showed, both fixed with tests:
- The room state sent `isCohost` while the UI read `isCoHost`, so a co-host never saw its own
  host powers. `room_state_keys_match_the_typescript_interface` now compares every key with
  `RoomState` in `room.ts`.
- A co-host's top-level `locked` flag (the "Locked" label) did not follow the room. It now
  comes from the co-host's settings view.

### A member alone with the host takes over (revised 2026-12-14)

The first version required a successor to reach at least one other member on a standby link,
so a member alone with the host never took over. The maintainer removed that rule:
- **Two people:** when the host crashes, is killed or loses its connection, the member takes
  over like any successor, after the same grace period. It keeps the room, its rules and the
  chat history, as the main host of a room of one.
- **Old host comes back:** split-brain rules apply. A lone new host fences it like any other
  (`TakeoverState.alone`), even though no member accepted its takeover.
- **Three or more people:** a successor still needs one working standby link. With nobody
  reachable, its own network is the likely problem, and the members would refuse it anyway.
- **Cost:** a member whose own link dropped cannot tell that from a lost host, so it takes
  over a copy of the room. Since the rule below, the host, which then has no member left, gives
  up its side after the same grace: in a two-person room the room effectively moves to the
  member.

Tests: `a_member_alone_with_a_crashed_host_keeps_the_room` (sync-core),
`two_people_the_member_takes_over_when_the_host_is_killed` and
`two_people_an_old_host_back_after_a_cut_steps_down` (session).

### An old host that lost every member gives up the room (2026-12-14)

Fencing needs a link that survives the cut. The real-window checks showed that after a long cut
(ICE gives up after about 30 s; a frozen bridge closes its links at once) the old host's links
are closed before any `Fenced` reaches it. With manual invites nothing else can tell it, so it
stayed the "host" of an empty room, with every member shown as "Disconnected, seat kept".

- **Rule** (`HostConfig::lost_all_grace_us`, `Effect::LostAllMembers`): in an invite room,
  once every member has DROPPED (transport closed, no `Bye`), at least one of them was a standby
  successor when it dropped, and the last drop is older than the succession grace (the same
  setting, 8 s by default), the host ends its part with `EndReason::LostAllMembers`: "You lost
  all members. Someone else has probably taken over: ask them for a new invite." The successors
  wait the same grace from the last frame they got, so by then they have taken over.
- **Members who left** with Leave (a `Bye`) never count: their seats are removed at once. A host
  whose members all left keeps its room. A dropped member that comes back (re-invite) within
  the grace cancels it.
- **Off in signaling rooms** (dev and tests only since ADR 0014): members come back through the
  server there.
- **Cost:** a host cannot tell a cut of its own network from every member's PC failing at once
  (or the only member's). In that rare case it also gives up the room, and the members create a
  new one. Keeping an empty room nobody can rejoin was worse: with manual invites, a dropped
  member needs the host to re-invite it, and a host that is itself cut off cannot.

Tests: `a_host_that_lost_every_member_gives_up_the_room`,
`two_people_the_host_gives_up_after_the_member_dropped`,
`members_who_left_do_not_make_the_host_give_up`,
`one_left_and_the_successor_dropped_counts_as_lost`,
`a_member_back_within_the_grace_keeps_the_host` and `lost_all_is_off_by_default` (sync-core);
`an_old_host_cut_for_long_gives_up_the_room`,
`two_people_an_old_host_cut_for_long_gives_up_the_room` and
`a_host_whose_members_left_keeps_its_room` (session).

### Simulator, 16 peers (`syncwatch-sim`)

Command:
```
cargo run --release -p syncwatch-sim -- --members 14 --latency-ms 150 --jitter-ms 60 --loss 0.2 --cohost-at 80 --crash-at 90 --duration-s 140
```
The run has 14 members, a late joiner (16 in all) and a co-host promotion at 80 s. The host
crashes at 90 s.

| Result | Value |
|---|---|
| Who took over | the co-host |
| Members welcomed by the new host | all, 1 s of simulated network after the takeover |
| Chat after the takeover | reached 15 of 15 |
| Former host listed as co-host | yes |
| Worst steady-state divergence (6 s windows after each disruption excluded) | 117.6 ms |
| New host after the takeover: room-data upload | 5.9 KB/s |
| New host after the takeover: messages | 56.6/s |
| New host after the takeover: state-machine CPU | 0.026% of one core |
| Protocol violations | 0 |

The simulator does not detect the crash itself: it waits the grace period, then runs the
takeover as the session does. Detection is covered by the session harness and the real windows.

### What a standby link costs (the riskiest part)

How many links:

| Room | Standby links in all | The busiest member (first in line) |
|---|---|---|
| 3 people (host + 2) | 1 | 1 |
| 8 people (host + 7, two successors) | 11 | 6 |
| 16 people (host + 15, one successor) | 14 | 14, plus its link to the host |

Idle traffic per standby link. **This is an estimate**: it is worked out from packet sizes, not
measured on the wire.
- Each open link sends a 13-byte keepalive every second in each direction
  (`KEEPALIVE_EVERY_US`). With SCTP, DTLS (AES-GCM), UDP and IPv4 headers that is about 106
  bytes on the wire, and the SCTP SACK back is about 93 bytes.
- Chromium's ICE checks on the selected pair add about 0.1 KB/s.
- Total: about **0.3 KB/s in each direction**, about 1.1 MB per hour each way.
- The first in line in a 16-person room carries 14 of them: about **4 KB/s each way**, about
  15 MB per hour each way.
- Every other member carries one.

TURN: a relayed standby link sends the same traffic through the relay. For 14 relayed standby
links in a 2-hour room, that is about 60 MB through the relay, or about twice as much when both
ends relay. The real number depends on which candidate pair ICE picks. Allocations, seen in the
relay-only lab:
- each end of a link gathered one relay candidate per TURN URL: 2 with the local coturn list
  (UDP and TCP), so 2 allocations per end and 4 per standby link;
- the Metered list has 4 TURN URLs, so up to 8 allocations per relayed standby link while it
  gathers;
- coturn logs nothing per session without verbose mode, and Chromium may release the
  allocations ICE did not pick. Neither was measured, so treat these as upper bounds.

Not measured:
- The successor's real CPU and memory with 14 open WebView2 peer connections. Only the
  state-machine CPU above is measured.
- Metered's limits on concurrent allocations per account (TODO-VERIFY at
  https://www.metered.ca/ before relying on 16-person relay-only rooms).
- WebView2's own limit on peer connections per page is far above 16 (Chromium allows hundreds),
  but SyncWatch has not tested more than 3 real windows.

### Reliability: what is and is not proven

Proven:
- In process: hand-over, crash, the second in line, fencing a returning host, co-host takeover,
  16 people, wrong proofs and forged co-host actions (`crates/net/tests/session.rs`,
  `crates/sync-core/tests/cohosts.rs`).
- With 3 real windows on one PC: a host killed with taskkill, direct and relay-only; the co-host
  powers, a hand-over on quit and Close room, direct and relay-only (above).

Not proven:
- Standby links between two members behind hard NATs (symmetric on both ends) **without** TURN.
  Such a link never opens. The member then sees "Waiting for the new host to invite you", and
  the new host re-invites it.
- Two machines on different networks, a real network cut (needs an elevated firewall rule),
  Windows logoff, the hand-over dialog itself on a real window close (the lab calls what its
  button calls), the member menu with real clicks, and release builds with three instances. These are on the list of real-window checks still owed (see
  the Milestone 9 follow-up report).
- More than 3 real instances.

## Consequences

- Invite rooms survive the host leaving or crashing, at the cost of idle links and about 4 KB/s
  each way for the first in line in a full room.
- A takeover after a crash takes the grace period (8 s by default) of frozen room control.
  Playback keeps going on every machine during it.
- The main host is still the only authority. Co-hosts add no second decision point, only a
  checked request path and one more hop for their files.
- Protocol 6 and 7 are not compatible with earlier builds. Both sides are told:
  - an invite or reply from another version is refused when it is pasted, naming the other
    side's SyncWatch version (`crates/net/src/invite.rs`);
  - on a live link the member sees "The other side runs a different version of SyncWatch (the
    host)", and the host gets the notice "someone could not join. Both of you need the same
    version."
