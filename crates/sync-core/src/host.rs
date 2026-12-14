//! The host: the single authority of a room (host-star topology).
//!
//! Members send requests; the host validates them (permissions, epochs, limits), applies them
//! and broadcasts ONE authoritative command that everyone, including the requester and the host
//! itself, applies. Track control and moderation are host-only; anything a member sends that
//! only a host may send is rejected and logged as a protocol violation.

use crate::chat::{CHAT_FRAME_BUDGET, ChatEngine, Submit, fit_chat, sanitize_name};
use crate::gate::{Gate, Pending};
use crate::local::Local;
use crate::timing::*;
use crate::types::*;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use syncwatch_protocol::limits::*;
use syncwatch_protocol::*;

#[derive(Debug, Clone)]
pub struct HostConfig {
    pub identity: Identity,
    pub display_name: String,
    /// Members including the host (snapped to a `limits::MEMBER_LIMITS` choice; 12 by default).
    pub max_members: usize,
    pub gate_timeout_us: i64,
    /// External file ceilings; `None` = "No limit".
    pub max_external_sub: Option<u64>,
    pub max_external_audio: Option<u64>,
    /// How long a dropped member's seat is kept (20 s with a signaling server; minutes with
    /// manual invites, where coming back needs a re-invite from the host, ADR 0014).
    pub seat_keep_us: i64,
    /// Most co-hosts at once; `None` = no limit beyond the member limit.
    pub max_cohosts: Option<u8>,
    /// Invite rooms: once every member has DROPPED (transport gone, no Bye) for this long and
    /// one of them was a standby successor, they have probably taken over without us; the host
    /// then gives up the room ([`Effect::LostAllMembers`], ADR 0017). `None` = off (signaling
    /// rooms, where members come back through the server).
    pub lost_all_grace_us: Option<i64>,
}

/// A co-host's external file on its way to the main host (the extra hop, ADR 0017).
#[derive(Debug, Clone)]
struct Stage {
    kind: ExternalKind,
    display_name: String,
    format: String,
    size: u64,
    blake3: [u8; 32],
    received: u64,
}

/// A co-host's .torrent metadata on its way to the main host.
#[derive(Debug, Clone)]
struct MetaStage {
    infohash: Infohash,
    total: u32,
    data: Vec<u8>,
}

/// A co-host's torrent source change waits for its metadata (at most `PARK_US`).
const PARK_US: i64 = 15_000_000;

impl HostConfig {
    pub fn new(identity: Identity, display_name: &str) -> Self {
        Self {
            identity,
            display_name: sanitize_name(display_name),
            max_members: DEFAULT_MEMBER_LIMIT as usize,
            gate_timeout_us: GATE_TIMEOUT_US,
            max_external_sub: Some(DEFAULT_MAX_EXTERNAL_SUB),
            max_external_audio: Some(DEFAULT_MAX_EXTERNAL_AUDIO),
            seat_keep_us: SEAT_RETENTION_US,
            max_cohosts: None,
            lost_all_grace_us: None,
        }
    }
}

#[derive(Debug, Clone)]
struct MemberEntry {
    identity: Identity,
    name: String,
    perms: Permissions,
    status: Option<MemberStatus>,
    connected: bool,
    /// When the transport dropped; the seat is kept for [`SEAT_RETENTION_US`].
    left_at: Option<i64>,
    /// It was a standby successor when it dropped (so it may have taken over without us).
    dropped_as_successor: bool,
}

#[derive(Debug)]
pub struct HostMachine {
    cfg: HostConfig,
    pub me: MemberId,
    pub local: Local,
    descriptor: Option<MediaDescriptor>,
    tracks: TrackState,
    members: BTreeMap<MemberId, MemberEntry>,
    default_perms: Permissions,
    bans: Vec<Identity>,
    locked: bool,
    next_member_id: u32,
    next_external_id: u32,
    chat: ChatEngine,
    gate: Gate,
    last_change: Option<(MemberId, u32, i64)>,
    last_heartbeat_us: Option<i64>,
    last_members: Vec<MemberInfo>,
    local_mutes: HashSet<MemberId>,
    handover: Option<HostHandover>,
    /// The succession state last sent to each standby successor (sent again on change).
    successors_sent: BTreeMap<MemberId, SuccessionState>,
    /// The line of succession last announced, and the members that have it.
    line_sent: Option<Vec<LineEntry>>,
    line_to: BTreeSet<MemberId>,
    closed: bool,
    /// [`Effect::LostAllMembers`] was emitted (once).
    lost_all: bool,
    /// The Host-controls settings last shown to the UI (sent again only when they change).
    settings_shown: Option<HostSettings>,
    /// Members including the host this room admits (a `MEMBER_LIMITS` choice).
    max_members: u8,
    /// Co-host identities, most senior first (by identity: a co-host that comes back with a
    /// fresh invite, so with a new seat, is a co-host again).
    cohosts: Vec<Identity>,
    stages: BTreeMap<MemberId, Stage>,
    meta_stages: BTreeMap<MemberId, MetaStage>,
    /// A co-host's torrent source change waiting for its metadata: (who, request, until).
    parked: Option<(MemberId, Request, i64)>,
    /// The settings view last sent to each connected co-host.
    views_sent: BTreeMap<MemberId, CoHostView>,
}

impl HostMachine {
    pub fn new(cfg: HostConfig, now: i64) -> Self {
        let me = MemberId::HOST;
        let mut cfg = cfg;
        cfg.max_members = cfg.max_members.clamp(2, MAX_MEMBERS);
        let max_members = member_limit(cfg.max_members as u8);
        let gate = Gate::new(cfg.gate_timeout_us);
        Self {
            max_members,
            cfg,
            me,
            local: {
                let mut l = Local::new(me, now);
                l.is_host = true;
                l
            },
            descriptor: None,
            tracks: TrackState::default(),
            members: BTreeMap::new(),
            default_perms: Permissions::default(),
            bans: Vec::new(),
            locked: false,
            next_member_id: 1,
            next_external_id: 1,
            chat: ChatEngine::default(),
            gate,
            last_change: None,
            last_heartbeat_us: None,
            last_members: Vec::new(),
            local_mutes: HashSet::new(),
            handover: None,
            successors_sent: BTreeMap::new(),
            line_sent: None,
            line_to: BTreeSet::new(),
            closed: false,
            lost_all: false,
            settings_shown: None,
            cohosts: Vec::new(),
            stages: BTreeMap::new(),
            meta_stages: BTreeMap::new(),
            parked: None,
            views_sent: BTreeMap::new(),
        }
    }

    /// Becomes host from a handover (the former host's state) keeping our local participant.
    pub fn from_handover(h: HostHandover, mut local: Local, mut cfg: HostConfig, now: i64) -> Self {
        // The new host keeps the torrent metadata it already holds and serves it from now on.
        local.is_host = true;
        cfg.identity = h.new_host_identity;
        let me = h.new_host;
        let mut members = BTreeMap::new();
        for m in &h.members {
            if m.id == me {
                continue;
            }
            let identity = h
                .identities
                .iter()
                .find(|(id, _)| *id == m.id)
                .map(|(_, i)| *i)
                .unwrap_or(Identity([0; 32]));
            members.insert(
                m.id,
                MemberEntry {
                    identity,
                    name: m.display_name.clone(),
                    perms: m.permissions,
                    status: None,
                    // After a succession the others still have to reconnect: their seats
                    // are kept for the usual retention time.
                    connected: m.connected,
                    left_at: (!m.connected).then_some(now),
                    dropped_as_successor: false,
                },
            );
        }
        let muted: Vec<Identity> = h.muted.clone();
        let next_member_id = h.members.iter().map(|m| m.id.0).max().unwrap_or(0) + 1;
        let mut gate = Gate::new(cfg.gate_timeout_us);
        gate.wait_for_everyone = h.wait_for_everyone;
        let max_members = if h.max_members == 0 {
            DEFAULT_MEMBER_LIMIT
        } else {
            member_limit(h.max_members)
        };
        let mut host = Self {
            max_members,
            gate,
            cfg,
            me,
            local,
            descriptor: h.descriptor,
            tracks: h.tracks,
            members,
            default_perms: h.default_permissions,
            bans: h.bans,
            locked: h.locked,
            next_member_id,
            next_external_id: h.next_external_id,
            chat: ChatEngine::from_handover(h.chat, h.chat_config, h.chat_next_seq, muted),
            last_change: None,
            last_heartbeat_us: None,
            last_members: Vec::new(),
            local_mutes: HashSet::new(),
            handover: None,
            successors_sent: BTreeMap::new(),
            line_sent: None,
            line_to: BTreeSet::new(),
            closed: false,
            lost_all: false,
            settings_shown: None,
            cohosts: Vec::new(),
            stages: BTreeMap::new(),
            meta_stages: BTreeMap::new(),
            parked: None,
            views_sent: BTreeMap::new(),
        };
        let mine = host.cfg.identity;
        for i in h.cohosts {
            if i != mine && !host.cohosts.contains(&i) {
                host.cohosts.push(i);
            }
        }
        host.local.room = h.playback;
        host
    }

    /// Right after becoming host: re-announce room, tracks and members under OUR clock.
    pub fn after_takeover(&mut self, now: i64) -> Vec<Effect> {
        let mut out = Out::default();
        let r = self.local.room;
        let p = RoomPlayback {
            position_ms: r.position_at(now),
            anchor_host_us: if r.paused { now } else { now + self.lead_us() },
            ..r
        };
        self.local.room = RoomPlayback {
            epoch: r.epoch,
            ..p
        };
        self.commit(p, now, &mut out);
        self.broadcast_cmd(Command::Tracks(self.tracks.clone()), &mut out);
        out.ui(UiEvent::BecameHost);
        self.broadcast_members_if_changed(&mut out);
        self.settings_shown = None;
        self.emit_settings(&mut out);
        out.into_vec()
    }

    pub fn take_handover(&mut self) -> Option<HostHandover> {
        self.handover.take()
    }

    pub fn room(&self) -> RoomPlayback {
        self.local.room
    }

    pub fn tracks(&self) -> &TrackState {
        &self.tracks
    }

    pub fn chat_history(&self) -> Vec<ChatMessage> {
        self.chat.history()
    }

    /// The room's current media (None until the host picks a source).
    pub fn descriptor(&self) -> Option<&MediaDescriptor> {
        self.descriptor.as_ref()
    }

    /// One member's chat state (global switch, slow mode, its own mute flag).
    fn chat_state_for(&self, m: MemberId) -> ChatState {
        ChatState {
            config: self.chat.config,
            muted: self
                .members
                .get(&m)
                .is_some_and(|e| self.chat.is_muted(&e.identity)),
        }
    }

    pub fn chat_state(&self) -> ChatState {
        ChatState {
            config: self.chat.config,
            muted: false,
        }
    }

    /// The seat a (re)connecting identity gets back, if it is still kept.
    pub fn seat_of(&self, identity: &Identity) -> Option<MemberId> {
        self.members
            .iter()
            .find(|(_, e)| e.identity == *identity)
            .map(|(id, _)| *id)
    }

    /// A member number no current or kept seat uses (for a newly authenticated member).
    pub fn free_member_id(&self) -> MemberId {
        let mut n = self.next_member_id.max(1);
        while self.members.contains_key(&MemberId(n)) || MemberId(n) == self.me {
            n += 1;
        }
        MemberId(n)
    }

    /// Identity of a seat (connected or kept).
    pub fn identity_of(&self, m: MemberId) -> Option<Identity> {
        self.members.get(&m).map(|e| e.identity)
    }

    /// Seats whose member is currently marked connected.
    pub fn connected_members(&self) -> Vec<MemberId> {
        self.members
            .iter()
            .filter(|(_, e)| e.connected)
            .map(|(id, _)| *id)
            .collect()
    }

    pub fn is_locked(&self) -> bool {
        self.locked
    }

    /// Members including the host this room admits.
    pub fn max_members(&self) -> u8 {
        self.max_members
    }

    /// Seats taken: the host, connected members and kept seats of dropped members (a kept
    /// seat counts until its owner is back or the keep time is over).
    pub fn seat_count(&self) -> usize {
        1 + self.members.len()
    }

    pub fn bans(&self) -> &[Identity] {
        &self.bans
    }

    /// A member whose identity is on the co-host list (main host: false).
    pub fn is_cohost(&self, m: MemberId) -> bool {
        self.members
            .get(&m)
            .is_some_and(|e| self.cohosts.contains(&e.identity))
    }

    /// Co-host identities, most senior first.
    pub fn cohosts(&self) -> &[Identity] {
        &self.cohosts
    }

    pub fn permissions_of(&self, m: MemberId) -> Option<Permissions> {
        if m == self.me || self.is_cohost(m) {
            return Some(Permissions::ALL);
        }
        self.members.get(&m).map(|e| e.perms)
    }

    pub fn next_deadline(&self) -> Option<i64> {
        self.local.next_deadline(Some)
    }

    pub fn handle(&mut self, clock: Clock, ev: Event) -> Vec<Effect> {
        let mut out = Out::default();
        if self.closed {
            return out.into_vec();
        }
        let now = clock.mono_us;
        match ev {
            Event::Tick => self.on_tick(now, &mut out),
            Event::Ui(a) => self.on_ui(clock, a, &mut out),
            Event::Net { from, msg } => self.on_net(clock, from, msg, &mut out),
            Event::PeerJoined {
                member,
                identity,
                display_name,
            } => self.on_join(member, identity, &display_name, now, &mut out),
            Event::PeerLeft { member } => {
                let successor = self
                    .line_sent
                    .as_ref()
                    .is_some_and(|l| l.iter().any(|e| e.id == member));
                if let Some(e) = self.members.get_mut(&member) {
                    e.connected = false;
                    e.left_at = Some(now);
                    e.dropped_as_successor |= successor;
                }
                self.stages.remove(&member);
                self.meta_stages.remove(&member);
                self.try_resume(now, &mut out);
            }
            Event::Player(obs) => {
                self.local.on_player(obs, Some(now), now, &mut out);
                self.check_buffering(MemberId(u32::MAX), now, &mut out);
                self.try_resume(now, &mut out);
            }
            Event::LocalFile(e) => self.local.on_local_file(e, &mut out),
            Event::Torrent(e) => self.local.on_torrent(e, &mut out),
            Event::ExternalCached(_) => {}
            Event::TorrentMeta {
                infohash,
                torrent,
                host_port,
            } => {
                let fresh = !self.local.has_meta(&infohash);
                if self.local.set_meta(TorrentMetaStore {
                    infohash,
                    torrent,
                    host_port,
                }) && fresh
                {
                    self.send_meta(None, &mut out);
                }
            }
        }
        self.broadcast_members_if_changed(&mut out);
        self.update_successor(&mut out);
        self.emit_settings(&mut out);
        self.update_cohost_views(&mut out);
        out.into_vec()
    }

    /// Co-hosts see the room settings in their Host controls (sent on change, ADR 0017).
    fn update_cohost_views(&mut self, out: &mut Out) {
        let v = CoHostView {
            default_permissions: self.default_perms,
            wait_for_everyone: self.gate.wait_for_everyone,
            locked: self.locked,
        };
        let now: Vec<MemberId> = self
            .members
            .iter()
            .filter(|(_, e)| e.connected && self.cohosts.contains(&e.identity))
            .map(|(id, _)| *id)
            .collect();
        self.views_sent.retain(|id, _| now.contains(id));
        for m in now {
            if self.views_sent.get(&m) != Some(&v) {
                self.views_sent.insert(m, v);
                out.push(Effect::SendTo(m, Message::Command(Command::CoHostView(v))));
            }
        }
    }

    /// The designated successor: the first in the line of succession.
    pub fn designated_successor(&self) -> Option<MemberId> {
        self.succession_line().first().map(|e| e.id)
    }

    /// The line of succession (ADR 0017): the connected members in the order they would take
    /// over. Longest present first (member ids grow with each new person, and a member that
    /// reconnects keeps its seat and so its place).
    pub fn succession_line(&self) -> Vec<LineEntry> {
        let entry = |(id, e): (&MemberId, &MemberEntry)| LineEntry {
            id: *id,
            identity: e.identity,
            display_name: e.name.clone(),
        };
        let present = || {
            self.members
                .iter()
                .filter(|(id, e)| e.connected && **id != self.me)
        };
        // Co-hosts first, by seniority (ADR 0017), then everyone else, longest present first.
        let mut line: Vec<LineEntry> = self
            .cohosts
            .iter()
            .filter_map(|c| present().find(|(_, e)| e.identity == *c).map(entry))
            .collect();
        line.extend(
            present()
                .filter(|(_, e)| !self.cohosts.contains(&e.identity))
                .map(entry),
        );
        line
    }

    /// The successors that keep standby links: the first two while the room has at most
    /// `STANDBY_TWO_UP_TO` members besides the host, otherwise only the first (each one
    /// costs every member one more idle connection; ADR 0017 has the numbers).
    pub fn standby_successors(&self) -> Vec<LineEntry> {
        let mut line = self.succession_line();
        let k = if line.len() <= STANDBY_TWO_UP_TO {
            2
        } else {
            1
        };
        line.truncate(k);
        line
    }

    /// A member's display name (seat kept or connected).
    pub fn member_name(&self, m: MemberId) -> Option<String> {
        self.members.get(&m).map(|e| e.name.clone())
    }

    /// This host's display name.
    pub fn cfg_name(&self) -> String {
        self.cfg.display_name.clone()
    }

    /// A host made by a takeover uses this machine's own settings (seat keep time, ready-gate
    /// timeout, external-file ceilings), not the defaults.
    pub fn configure(&mut self, f: impl FnOnce(&mut HostConfig)) {
        f(&mut self.cfg);
        self.gate.timeout_us = self.cfg.gate_timeout_us;
    }

    /// What the successor needs to keep the room's rules after a host crash.
    pub fn succession_state(&self) -> SuccessionState {
        let mut muted = self.chat.muted();
        muted.sort_by_key(|i| i.0);
        SuccessionState {
            seats: self
                .members
                .iter()
                .filter(|(id, _)| **id != self.me)
                .map(|(id, e)| SuccessorSeat {
                    id: *id,
                    identity: e.identity,
                    display_name: e.name.clone(),
                    permissions: e.perms,
                })
                .collect(),
            default_permissions: self.default_perms,
            muted,
            bans: self.bans.clone(),
            locked: self.locked,
            wait_for_everyone: self.gate.wait_for_everyone,
            max_members: self.max_members,
            cohosts: self.cohosts.clone(),
        }
    }

    /// What the Host controls show, from this host's state.
    pub fn host_settings(&self) -> HostSettings {
        let preset = preset_of(self.default_perms);
        HostSettings {
            default_permissions: self.default_perms,
            preset,
            wait_for_everyone: self.gate.wait_for_everyone,
            sub_delay_ms: self.tracks.sub_delay_ms,
            audio_delay_ms: self.tracks.audio_delay_ms,
            locked: self.locked,
            max_members: self.max_members,
        }
    }

    fn emit_settings(&mut self, out: &mut Out) {
        let s = self.host_settings();
        let prev_limit = self.settings_shown.map(|p| p.max_members);
        if self.settings_shown != Some(s) {
            self.settings_shown = Some(s);
            if prev_limit != Some(s.max_members) {
                out.ui(UiEvent::MemberLimit(s.max_members));
            }
            out.ui(UiEvent::HostSettings(s));
        }
    }

    /// Keeps the line of succession known to everyone (sent on change, and to every member
    /// that joins or comes back) and the standby successors up to date with the room rules
    /// (sent on every change and to every new successor). ADR 0017.
    fn update_successor(&mut self, out: &mut Out) {
        let next = self.standby_successors();
        let connected: BTreeSet<MemberId> = self
            .members
            .iter()
            .filter(|(id, e)| e.connected && **id != self.me)
            .map(|(id, _)| *id)
            .collect();
        if self.line_sent.as_ref() != Some(&next) {
            self.broadcast_cmd(Command::Line(next.clone()), out);
            out.ui(UiEvent::Line(next.clone()));
            self.line_sent = Some(next.clone());
            self.line_to = connected.clone();
        } else {
            for m in &connected {
                if self.line_to.insert(*m) {
                    out.push(Effect::SendTo(
                        *m,
                        Message::Command(Command::Line(next.clone())),
                    ));
                }
            }
        }
        self.line_to.retain(|m| connected.contains(m));
        let st = self.succession_state();
        self.successors_sent
            .retain(|id, _| next.iter().any(|e| e.id == *id));
        for e in &next {
            if self.successors_sent.get(&e.id) != Some(&st) {
                out.push(Effect::SendTo(
                    e.id,
                    Message::Command(Command::Succession(Box::new(st.clone()))),
                ));
                self.successors_sent.insert(e.id, st.clone());
            }
        }
    }

    /// Offers the room torrent's metadata (chunked) to one member, or to everyone.
    fn send_meta(&self, to: Option<MemberId>, out: &mut Out) {
        let Some(m) = &self.local.torrent_meta else {
            return;
        };
        if self.local.room_infohash() != Some(m.infohash) {
            return;
        }
        let total = m.torrent.len() as u32;
        for (i, chunk) in m
            .torrent
            .chunks(syncwatch_protocol::limits::CHUNK_BYTES)
            .enumerate()
        {
            let msg = Message::TorrentMeta {
                infohash: m.infohash,
                total,
                offset: (i * syncwatch_protocol::limits::CHUNK_BYTES) as u32,
                host_port: m.host_port,
                data: chunk.to_vec(),
            };
            out.push(match to {
                Some(id) => Effect::SendTo(id, msg),
                None => Effect::Broadcast(msg),
            });
        }
    }

    // ------------------------------------------------------------------ helpers -----------

    fn broadcast_cmd(&self, c: Command, out: &mut Out) {
        out.push(Effect::Broadcast(Message::Command(c)));
    }

    fn notify(&self, to: MemberId, n: Notice, out: &mut Out) {
        if to == self.me {
            out.ui(UiEvent::Notice(n));
        } else {
            out.push(Effect::SendTo(to, Message::Command(Command::Notice(n))));
        }
    }

    fn lead_us(&self) -> i64 {
        let max_rtt_ms = self
            .members
            .values()
            .filter(|m| m.connected)
            .filter_map(|m| m.status.and_then(|s| s.rtt_ms))
            .max()
            .unwrap_or(0) as i64;
        (max_rtt_ms * 1_000 + 200_000).clamp(MIN_LEAD_US, MAX_LEAD_US)
    }

    /// Commit a new room playback state: broadcast it and apply it locally.
    fn commit(&mut self, mut p: RoomPlayback, now: i64, out: &mut Out) {
        p.epoch = Epoch(self.local.room.epoch.0 + 1);
        p.media_epoch = self.local.room.media_epoch;
        self.broadcast_cmd(Command::Playback(p), out);
        self.local.apply_room(p, Some(now), now, out);
    }

    fn member_infos(&self) -> Vec<MemberInfo> {
        let host_status = self.local.status(None, None);
        let mut v = vec![MemberInfo {
            id: self.me,
            display_name: self.cfg.display_name.clone(),
            is_host: true,
            cohost: false,
            permissions: Permissions::ALL,
            media: host_status.media,
            buffering: host_status.buffering,
            tracks: host_status.tracks,
            chat_muted: false,
            connected: true,
            torrent: host_status.torrent,
            wait: host_status.wait,
            rtt_ms: None,
        }];
        v.extend(
            self.members
                .iter()
                // Disconnected members stay listed (as reconnecting) while their seat is kept.
                .map(|(id, e)| MemberInfo {
                    id: *id,
                    display_name: e.name.clone(),
                    is_host: false,
                    cohost: self.cohosts.contains(&e.identity),
                    permissions: e.perms,
                    media: e.status.map(|s| s.media).unwrap_or(MediaStatus::NoMedia),
                    buffering: e.status.is_some_and(|s| s.buffering),
                    tracks: e
                        .status
                        .map(|s| s.tracks)
                        .unwrap_or(TrackSyncStatus::Applying),
                    chat_muted: self.chat.is_muted(&e.identity),
                    connected: e.connected,
                    torrent: e.status.and_then(|s| s.torrent),
                    wait: e.status.and_then(|s| s.wait),
                    rtt_ms: e.status.and_then(|s| s.rtt_ms),
                }),
        );
        v
    }

    fn broadcast_members_if_changed(&mut self, out: &mut Out) {
        let infos = self.member_infos();
        if infos != self.last_members {
            self.last_members = infos.clone();
            out.ui(UiEvent::Members(infos.clone()));
            self.broadcast_cmd(Command::Members(infos), out);
        }
    }

    // ------------------------------------------------------------------ gate --------------

    fn blockers(&self) -> Vec<(MemberId, NotReadyReason)> {
        let room = self.local.room;
        let ignore = self
            .gate
            .pending
            .as_ref()
            .map(|p| p.ignore.clone())
            .unwrap_or_default();
        let mut v = Vec::new();
        if self.descriptor.is_some() {
            let me = self.local.status(None, None);
            if let Some(r) = self.gate.blocks(Some(&me), &room)
                && !ignore.contains(&self.me)
            {
                v.push((self.me, r));
            }
        }
        for (id, e) in &self.members {
            if !e.connected || ignore.contains(id) {
                continue;
            }
            if let Some(r) = self.gate.blocks(e.status.as_ref(), &room) {
                v.push((*id, r));
            }
        }
        v
    }

    fn publish_gate(
        &mut self,
        active: bool,
        waiting: Vec<(MemberId, NotReadyReason)>,
        out: &mut Out,
    ) {
        self.local.gate_active = active;
        let g = GateInfo { active, waiting };
        out.ui(UiEvent::Gate(g.clone()));
        self.broadcast_cmd(Command::ReadyGate(g), out);
    }

    /// Play requested: start now (scheduled with lead) if everyone needed is ready, else wait.
    fn request_play(&mut self, now: i64, out: &mut Out) {
        if self.gate.pending.is_none() {
            self.gate.pending = Some(Pending {
                since_us: now,
                ignore: HashSet::new(),
            });
        }
        self.try_resume(now, out);
    }

    fn try_resume(&mut self, now: i64, out: &mut Out) {
        if self.gate.pending.is_none() {
            return;
        }
        let waiting = self.blockers();
        if !waiting.is_empty() && !self.gate.timed_out(now) {
            self.publish_gate(true, waiting, out);
            return;
        }
        // Whoever still blocks (timeout) or was ignored is excused until ready again.
        let ignored = self
            .gate
            .pending
            .as_ref()
            .map(|p| p.ignore.clone())
            .unwrap_or_default();
        self.gate.excused.extend(waiting.iter().map(|(m, _)| *m));
        self.gate.excused.extend(ignored);
        self.gate.pending = None;
        let r = self.local.room;
        if r.paused {
            let p = RoomPlayback {
                position_ms: r.position_ms,
                anchor_host_us: now + self.lead_us(),
                paused: false,
                ..r
            };
            self.commit(p, now, out);
        }
        self.publish_gate(false, Vec::new(), out);
    }

    /// A member (or the host) that holds the media started buffering while playing: pause
    /// everyone at the current position and resume automatically when ready.
    fn check_buffering(&mut self, _who: MemberId, now: i64, out: &mut Out) {
        let r = self.local.room;
        if r.paused || !r.is_playing_at(now) {
            return;
        }
        let excused = self.gate.excused.clone();
        let buffering = self
            .blockers()
            .iter()
            .any(|(m, why)| matches!(why, NotReadyReason::Buffering(_)) && !excused.contains(m));
        if buffering {
            let p = RoomPlayback {
                position_ms: r.position_at(now),
                anchor_host_us: now,
                paused: true,
                ..r
            };
            self.commit(p, now, out);
            self.gate.pending = Some(Pending {
                since_us: now,
                ignore: HashSet::new(),
            });
            let waiting = self.blockers();
            self.publish_gate(true, waiting, out);
        }
    }

    /// The old host after a long cut (ADR 0017): every member DROPPED (a Bye removes the seat at
    /// once, so members who left never count), one of them was a standby successor, and the last
    /// drop is older than the grace. The successors have taken over by now (they wait the same
    /// grace), so this side stops being a host instead of keeping an empty room.
    fn check_lost_all(&mut self, now: i64, out: &mut Out) {
        let Some(grace) = self.cfg.lost_all_grace_us else {
            return;
        };
        if self.lost_all || self.closed {
            return;
        }
        let others = || self.members.iter().filter(|(id, _)| **id != self.me);
        let Some(last_drop) = others()
            .map(|(_, e)| e.left_at)
            .try_fold(i64::MIN, |acc, t| {
                // Any connected member: not lost.
                t.map(|t| acc.max(t))
            })
        else {
            return;
        };
        if last_drop == i64::MIN || !others().any(|(_, e)| e.dropped_as_successor) {
            return;
        }
        if now - last_drop >= grace {
            self.lost_all = true;
            out.push(Effect::LostAllMembers);
        }
    }

    // ------------------------------------------------------------------ tick --------------

    fn on_tick(&mut self, now: i64, out: &mut Out) {
        // A dropped member keeps their seat for a while (20 s by default, spec section 1).
        let keep = self.cfg.seat_keep_us;
        self.members
            .retain(|_, e| e.connected || e.left_at.is_none_or(|t| now - t < keep));
        self.check_lost_all(now, out);
        self.local.tick(Some(now), now, out);
        if self.gate.pending.is_some() {
            self.try_resume(now, out);
        }
        // A parked co-host torrent change whose metadata never came: go ahead without it (the
        // engine then fetches the file list from the swarm, as for any other member).
        if self
            .parked
            .as_ref()
            .is_some_and(|(_, _, until)| now >= *until)
            && let Some((who, r, _)) = self.parked.take()
        {
            self.meta_stages.remove(&who);
            self.on_request(who, r, now, out);
        }
        if self
            .last_heartbeat_us
            .is_none_or(|t| now - t >= HEARTBEAT_US)
        {
            self.last_heartbeat_us = Some(now);
            out.push(Effect::Broadcast(Message::Heartbeat {
                playback: self.local.room,
                host_now_us: now,
                duration_ms: self.local.media_duration_hint(),
            }));
            // The host's own torrent engine follows the room position too.
            self.local.on_heartbeat_info(None, Some(now), out);
        }
    }

    // ------------------------------------------------------------------ join --------------

    fn on_join(
        &mut self,
        member: MemberId,
        identity: Identity,
        name: &str,
        now: i64,
        out: &mut Out,
    ) {
        let reject = |reason, out: &mut Out| {
            out.push(Effect::SendTo(member, Message::Reject { reason }));
            out.push(Effect::Disconnect(member));
        };
        if self.bans.contains(&identity) {
            return reject(RejectReason::Banned, out);
        }
        // A reconnecting identity gets its seat back.
        let existing = self
            .members
            .iter()
            .find(|(_, e)| e.identity == identity)
            .map(|(id, _)| *id);
        let id = match existing {
            Some(id) => {
                if let Some(e) = self.members.get_mut(&id) {
                    e.connected = true;
                    e.left_at = None;
                    e.dropped_as_successor = false;
                    e.status = None;
                }
                id
            }
            None => {
                if self.locked {
                    return reject(RejectReason::Locked, out);
                }
                // Kept seats of dropped members count: their owners may come back.
                if self.seat_count() >= self.max_members as usize {
                    return reject(RejectReason::Full, out);
                }
                self.next_member_id = self.next_member_id.max(member.0 + 1);
                self.members.insert(
                    member,
                    MemberEntry {
                        identity,
                        name: sanitize_name(name),
                        perms: self.default_perms,
                        status: None,
                        connected: true,
                        left_at: None,
                        dropped_as_successor: false,
                    },
                );
                member
            }
        };
        let snapshot = Snapshot {
            your_id: id,
            host_identity: self.cfg.identity,
            descriptor: self.descriptor.clone(),
            playback: self.local.room,
            tracks: self.tracks.clone(),
            members: self.member_infos(),
            your_permissions: self.members.get(&id).map(|e| e.perms).unwrap_or_default(),
            chat: fit_chat(self.chat.snapshot(), CHAT_FRAME_BUDGET),
            chat_state: self.chat_state_for(id),
            max_members: self.max_members,
        };
        out.push(Effect::SendTo(id, Message::Welcome(Box::new(snapshot))));
        // Late joiners and reconnects get the torrent metadata with the media state.
        self.send_meta(Some(id), out);
        let _ = now;
    }

    // ------------------------------------------------------------------ network -----------

    fn on_net(&mut self, clock: Clock, from: Sender, msg: Message, out: &mut Out) {
        let now = clock.mono_us;
        let seat = self
            .members
            .get(&from.member)
            .filter(|e| e.identity == from.identity);
        // A member that just left or dropped (for example the old host right after a
        // hand-over) may still have frames in flight: drop them quietly.
        // The same for the old host that handed over and left: its link has no seat here and
        // still speaks as the host id (no seat ever has that id).
        if seat.is_some_and(|e| !e.connected) || (seat.is_none() && from.member == MemberId::HOST) {
            return;
        }
        if seat.is_none() {
            out.push(Effect::ProtocolViolation {
                from: from.member,
                what: "message from unknown or disconnected member",
            });
            return;
        }
        let m = from.member;
        match msg {
            Message::TimePing { id, t0_us } => out.push(Effect::SendTo(
                m,
                Message::TimePong {
                    id,
                    t0_us,
                    t1_host_us: now,
                    t2_host_us: now,
                },
            )),
            Message::Request(r) => {
                // A co-host's torrent change waits for the .torrent metadata it is staging.
                if let Request::ChangeMedia {
                    descriptor: MediaDescriptor::Torrent(t),
                    ..
                } = &r
                    && self
                        .meta_stages
                        .get(&m)
                        .is_some_and(|s| s.infohash == t.infohash)
                {
                    if let Some((who, old, _)) = self.parked.take() {
                        self.on_request(who, old, now, out);
                    }
                    self.parked = Some((m, r, now + PARK_US));
                    return;
                }
                self.on_request(m, r, now, out)
            }
            Message::HostAction(a) => self.on_host_action(clock, m, a, out),
            Message::StageChunk { key, offset, data } => {
                self.on_stage_chunk(m, key, offset, data, now, out)
            }
            Message::StageRequest { .. } => out.push(Effect::ProtocolViolation {
                from: m,
                what: "host-only stage message from a member",
            }),
            Message::Status(s) => {
                let prev = self.members.get(&m).and_then(|e| e.status);
                if let Some(e) = self.members.get_mut(&m) {
                    e.status = Some(s);
                }
                if self.gate.excused.contains(&m)
                    && self.gate.blocks(Some(&s), &self.local.room).is_none()
                {
                    self.gate.excused.remove(&m);
                }
                // A member whose player has just opened the file (late join, torrent opened at
                // the room position before its data arrived) catches up without pausing the
                // room: excused until it has been ready once (ADR 0012).
                let joined = prev.is_none_or(|p| {
                    !matches!(p.media, MediaStatus::Ready | MediaStatus::Mismatch)
                        || p.media_epoch != s.media_epoch
                });
                if joined
                    && matches!(s.media, MediaStatus::Ready | MediaStatus::Mismatch)
                    && s.buffering
                {
                    self.gate.excused.insert(m);
                }
                if s.media == MediaStatus::Declined
                    && prev.is_none_or(|p| p.media != MediaStatus::Declined)
                {
                    out.ui(UiEvent::Notice(Notice::MemberDeclinedMagnet { member: m }));
                }
                if s.buffering {
                    self.check_buffering(m, now, out);
                }
                self.try_resume(now, out);
            }
            Message::ChatSend {
                client_id,
                text,
                claimed_media_ms,
            } => self.submit_chat(clock, m, client_id, &text, claimed_media_ms, out),
            Message::FileRequest {
                external_id,
                offset,
            } => match self.tracks.external(external_id) {
                Some(e) if offset <= e.size => out.push(Effect::StartUpload {
                    to: m,
                    external_id,
                    offset,
                }),
                _ => out.push(Effect::ProtocolViolation {
                    from: m,
                    what: "file request outside the external manifest",
                }),
            },
            Message::FileHave { .. } => {}
            Message::FileCancel { external_id } => {
                out.push(Effect::CancelUpload { to: m, external_id })
            }
            // A deliberate leave frees the seat at once (no 20 s retention).
            Message::Bye => {
                self.members.remove(&m);
            }
            Message::Command(Command::Tracks(_)) => out.push(Effect::ProtocolViolation {
                from: m,
                what: "forged track command from a member",
            }),
            Message::Command(Command::ChatModeration(_)) => out.push(Effect::ProtocolViolation {
                from: m,
                what: "forged moderation command from a member",
            }),
            Message::Command(_) => out.push(Effect::ProtocolViolation {
                from: m,
                what: "host command from a member",
            }),
            Message::FileChunk { .. } => out.push(Effect::ProtocolViolation {
                from: m,
                what: "file chunk from a member",
            }),
            Message::FileWithheld { .. } | Message::TorrentMeta { .. } => {
                out.push(Effect::ProtocolViolation {
                    from: m,
                    what: "host-only file message from a member",
                })
            }
            Message::TorrentMetaRequest { infohash } => {
                if self.local.room_infohash() == Some(infohash) {
                    self.send_meta(Some(m), out);
                } else {
                    // Only the room's announced torrent; nothing else is ever sent.
                    out.push(Effect::ProtocolViolation {
                        from: m,
                        what: "torrent metadata request for another torrent",
                    });
                }
            }
            Message::Hello { .. }
            | Message::Welcome(_)
            | Message::Reject { .. }
            | Message::TimePong { .. }
            | Message::Heartbeat { .. }
            | Message::Chat(_)
            | Message::ChatRejected { .. } => out.push(Effect::ProtocolViolation {
                from: m,
                what: "unexpected message from a member",
            }),
            // Handled by the room session (standby links); never reach the state machine.
            Message::Standby { .. }
            | Message::Takeover { .. }
            | Message::TakeoverAnswer { .. }
            | Message::Fenced { .. } => out.push(Effect::ProtocolViolation {
                from: m,
                what: "succession message outside the session",
            }),
        }
    }

    fn perm(&self, who: MemberId, f: impl Fn(&Permissions) -> bool) -> bool {
        self.permissions_of(who).is_some_and(|p| f(&p))
    }

    fn on_request(&mut self, who: MemberId, r: Request, now: i64, out: &mut Out) {
        let deny = |s: &Self, out: &mut Out| {
            s.notify(
                who,
                Notice::RequestDenied {
                    reason: DenyReason::NoPermission,
                },
                out,
            )
        };
        let room = self.local.room;
        match r {
            Request::Play => {
                if !self.perm(who, |p| p.can_play_pause) {
                    return deny(self, out);
                }
                if room.paused {
                    self.request_play(now, out);
                }
            }
            Request::Pause => {
                if !self.perm(who, |p| p.can_play_pause) {
                    return deny(self, out);
                }
                let was_pending = self.gate.pending.take().is_some();
                if !room.paused {
                    let p = RoomPlayback {
                        position_ms: room.position_at(now),
                        anchor_host_us: now,
                        paused: true,
                        ..room
                    };
                    self.commit(p, now, out);
                }
                if was_pending {
                    self.publish_gate(false, Vec::new(), out);
                }
            }
            Request::Seek { position_ms } => {
                if !self.perm(who, |p| p.can_seek) {
                    return deny(self, out);
                }
                let mut pos = position_ms.max(0);
                if let Some(d) = self.local.duration_ms {
                    pos = pos.min(d.max(0));
                }
                let was_playing = !room.paused || self.gate.pending.is_some();
                let p = RoomPlayback {
                    position_ms: pos,
                    anchor_host_us: now,
                    paused: true,
                    ..room
                };
                self.commit(p, now, out);
                if was_playing {
                    // Ready gate after a seek: resume once everyone has seeked.
                    self.gate.pending = Some(Pending {
                        since_us: now,
                        ignore: HashSet::new(),
                    });
                    self.try_resume(now, out);
                }
            }
            Request::SetSpeed { speed } => {
                if !self.perm(who, |p| p.can_change_speed) {
                    return deny(self, out);
                }
                let speed = speed.clamp(250, 4000);
                let at = if room.paused {
                    now
                } else {
                    now + self.lead_us()
                };
                let p = RoomPlayback {
                    position_ms: room.position_at(at),
                    anchor_host_us: at,
                    speed,
                    ..room
                };
                self.commit(p, now, out);
            }
            Request::ChangeMedia {
                request_id,
                descriptor,
            } => {
                if !self.perm(who, |p| p.can_change_media) {
                    return deny(self, out);
                }
                if descriptor.validate().is_err() {
                    return self.notify(
                        who,
                        Notice::RequestDenied {
                            reason: DenyReason::Invalid,
                        },
                        out,
                    );
                }
                self.change_media(who, request_id, Some(descriptor), now, out);
            }
        }
    }

    fn change_media(
        &mut self,
        who: MemberId,
        request_id: u32,
        descriptor: Option<MediaDescriptor>,
        now: i64,
        out: &mut Out,
    ) {
        // Concurrent requests: the later one wins; the earlier requester gets a toast.
        if let Some((prev_who, prev_req, at)) = self.last_change
            && prev_who != who
            && now - at < CONCURRENT_CHANGE_US
        {
            self.notify(
                prev_who,
                Notice::MediaChangeSuperseded {
                    request_id: prev_req,
                    by: who,
                },
                out,
            );
        }
        self.last_change = Some((who, request_id, now));
        let media_epoch = MediaEpoch(self.local.room.media_epoch.0 + 1);
        let playback = RoomPlayback {
            media_epoch,
            epoch: Epoch(self.local.room.epoch.0 + 1),
            position_ms: 0,
            anchor_host_us: now,
            paused: true,
            speed: 1000,
        };
        let tracks = TrackState {
            track_epoch: TrackEpoch(self.tracks.track_epoch.0 + 1),
            ..TrackState::default()
        };
        self.descriptor = descriptor.clone();
        self.tracks = tracks.clone();
        self.gate.pending = None;
        // Statuses refer to the old media now.
        for e in self.members.values_mut() {
            e.status = None;
        }
        self.broadcast_cmd(
            Command::MediaChange(Box::new(MediaChange {
                descriptor: descriptor.clone(),
                playback,
                tracks: tracks.clone(),
                requested_by: who,
            })),
            out,
        );
        self.local
            .on_media_change(descriptor, playback, tracks, Some(who), Some(now), now, out);
        // Already known (e.g. switching back to a torrent): offer it with the change.
        self.send_meta(None, out);
    }

    fn submit_chat(
        &mut self,
        clock: Clock,
        who: MemberId,
        client_id: u32,
        text: &str,
        claimed: Option<MediaMs>,
        out: &mut Out,
    ) {
        let now = clock.mono_us;
        let is_host = who == self.me;
        let (name, identity) = if is_host {
            (self.cfg.display_name.clone(), self.cfg.identity)
        } else {
            match self.members.get(&who) {
                Some(e) => (e.name.clone(), e.identity),
                None => return,
            }
        };
        let room_pos = self
            .descriptor
            .as_ref()
            .map(|_| self.local.room.position_at(now));
        let res = self.chat.submit(
            Submit {
                sender: who,
                sender_identity: identity,
                display_name: &name,
                is_host,
                mono_us: now,
                wall_ms: clock.wall_ms,
                media_epoch: self.local.room.media_epoch,
                room_pos_ms: room_pos,
                claimed_ms: claimed,
                client_id,
            },
            text,
        );
        match res {
            Ok(msg) => {
                if !self.local_mutes.contains(&who) {
                    out.ui(UiEvent::ChatMessage(msg.clone()));
                }
                // Everyone sees all chat (muted members and members while chat is off too).
                out.push(Effect::Broadcast(Message::Chat(msg)));
            }
            Err(reason) => {
                if is_host {
                    out.ui(UiEvent::ChatRejected { client_id, reason });
                } else {
                    out.push(Effect::SendTo(
                        who,
                        Message::ChatRejected { client_id, reason },
                    ));
                }
            }
        }
    }

    // ------------------------------------------------------------------ host UI ------------

    fn set_tracks(&mut self, f: impl FnOnce(&mut TrackState), out: &mut Out) {
        let mut t = self.tracks.clone();
        f(&mut t);
        t.track_epoch = TrackEpoch(self.tracks.track_epoch.0 + 1);
        if t.validate().is_err() {
            out.ui(UiEvent::Notice(Notice::RequestDenied {
                reason: DenyReason::Invalid,
            }));
            return;
        }
        self.tracks = t.clone();
        self.broadcast_cmd(Command::Tracks(t.clone()), out);
        self.local.tracks.set_desired(t, out);
    }

    fn on_ui(&mut self, clock: Clock, a: UiAction, out: &mut Out) {
        let now = clock.mono_us;
        let me = self.me;
        match a {
            UiAction::Play => self.on_request(me, Request::Play, now, out),
            UiAction::Pause => self.on_request(me, Request::Pause, now, out),
            UiAction::Seek(p) => self.on_request(me, Request::Seek { position_ms: p }, now, out),
            UiAction::SetSpeed(s) => self.on_request(me, Request::SetSpeed { speed: s }, now, out),
            UiAction::ChangeMedia {
                descriptor,
                own_file,
            } => {
                if descriptor.validate().is_err() {
                    return out.ui(UiEvent::Notice(Notice::RequestDenied {
                        reason: DenyReason::Invalid,
                    }));
                }
                if let (true, MediaDescriptor::LocalFile(l)) = (own_file, &descriptor) {
                    self.local.set_own_pending(Some(l.identity));
                }
                self.change_media(me, 0, Some(descriptor), now, out);
            }
            UiAction::ProceedWithMismatch => self.local.proceed_with_mismatch(out),
            UiAction::AcceptMagnet => self.local.accept_magnet(out),
            UiAction::DeclineMagnet => self.local.decline_magnet(),
            UiAction::SendChat { client_id, text } => {
                self.submit_chat(clock, me, client_id, &text, None, out)
            }
            UiAction::LocalMute { member, muted } => {
                if muted {
                    self.local_mutes.insert(member);
                } else {
                    self.local_mutes.remove(&member);
                }
            }
            UiAction::CancelExternalDownload(_) => {}
            UiAction::SelectAudio(sel) => self.set_tracks(|t| t.audio = sel, out),
            UiAction::SelectSub(sel) => self.set_tracks(|t| t.subtitle = sel, out),
            UiAction::SetSubDelay(ms) => self.set_tracks(|t| t.sub_delay_ms = ms, out),
            UiAction::SetAudioDelay(ms) => self.set_tracks(|t| t.audio_delay_ms = ms, out),
            UiAction::AddExternal {
                kind,
                display_name,
                format,
                size,
                blake3,
            } => {
                let limit = match kind {
                    ExternalKind::Subtitle => self.cfg.max_external_sub,
                    ExternalKind::Audio => self.cfg.max_external_audio,
                };
                if limit.is_some_and(|l| size > l) || size == 0 {
                    return out.ui(UiEvent::Notice(Notice::RequestDenied {
                        reason: DenyReason::Invalid,
                    }));
                }
                let entry = ExternalEntry {
                    external_id: ExternalId(self.next_external_id),
                    kind,
                    display_name,
                    format: format.to_ascii_lowercase(),
                    size,
                    blake3,
                    added_at_epoch: TrackEpoch(self.tracks.track_epoch.0 + 1),
                };
                if entry.validate().is_err() || self.tracks.manifest.len() >= MAX_MANIFEST_ENTRIES {
                    return out.ui(UiEvent::Notice(Notice::RequestDenied {
                        reason: DenyReason::Invalid,
                    }));
                }
                self.next_external_id += 1;
                let id = entry.external_id;
                self.set_tracks(|t| t.manifest.push(entry), out);
                // The host already holds the file.
                self.local.tracks.external_ready(id, out);
            }
            UiAction::SetPermissions {
                member,
                permissions,
            } => {
                if let Some(e) = self.members.get_mut(&member) {
                    e.perms = permissions;
                    out.push(Effect::SendTo(
                        member,
                        Message::Command(Command::Permissions {
                            member,
                            permissions,
                        }),
                    ));
                }
            }
            UiAction::SetDefaultPermissions(p) => self.default_perms = p,
            UiAction::ApplyPreset { preset, custom } => {
                let p = Permissions::for_preset(preset, custom);
                self.default_perms = p;
                let ids: Vec<MemberId> = self.members.keys().copied().collect();
                for id in ids {
                    if let Some(e) = self.members.get_mut(&id) {
                        e.perms = p;
                    }
                    out.push(Effect::SendTo(
                        id,
                        Message::Command(Command::Permissions {
                            member: id,
                            permissions: p,
                        }),
                    ));
                }
            }
            UiAction::Kick(m) | UiAction::Ban(m) => {
                let banned = matches!(a, UiAction::Ban(_));
                if let Some(e) = self.members.remove(&m) {
                    // A removed co-host loses the status (a new invite admits a member).
                    self.cohosts.retain(|i| *i != e.identity);
                    self.stages.remove(&m);
                    self.meta_stages.remove(&m);
                    if banned && !self.bans.contains(&e.identity) {
                        self.bans.push(e.identity);
                    }
                    out.push(Effect::SendTo(
                        m,
                        Message::Command(Command::Kicked { banned }),
                    ));
                    out.push(Effect::Disconnect(m));
                }
                self.try_resume(now, out);
            }
            UiAction::Lock(l) => self.locked = l,
            UiAction::SetMaxMembers(n) => self.set_max_members(n, out),
            UiAction::MakeHost(m) => self.make_host(m, out),
            UiAction::SetCoHost { member, on } => self.set_cohost(member, on, out),
            UiAction::CloseRoom => {
                self.broadcast_cmd(Command::RoomClosed, out);
                out.ui(UiEvent::RoomClosed);
                self.closed = true;
            }
            UiAction::Moderate(m) => match m {
                Moderation::Mute(who) | Moderation::Unmute(who) => {
                    let muted = matches!(m, Moderation::Mute(_));
                    let Some(identity) = self.members.get(&who).map(|e| e.identity) else {
                        return;
                    };
                    if self.chat.set_muted(identity, muted) {
                        // The affected member learns it at once; everyone sees the flag in the
                        // member list.
                        out.push(Effect::SendTo(
                            who,
                            Message::Command(Command::ChatState(self.chat_state_for(who))),
                        ));
                    }
                }
                Moderation::Delete(id) => {
                    self.chat.moderate(m);
                    out.ui(UiEvent::ChatDeleted(id));
                    self.broadcast_cmd(Command::ChatModeration(m), out);
                }
                Moderation::Clear => {
                    self.chat.moderate(m);
                    out.ui(UiEvent::ChatCleared);
                    self.broadcast_cmd(Command::ChatModeration(m), out);
                }
            },
            UiAction::SetChatConfig(c) => {
                self.chat.config = c;
                out.ui(UiEvent::ChatState(ChatState {
                    config: c,
                    muted: false,
                }));
                // Each member gets its own state (the global switch plus its mute flag).
                let ids: Vec<MemberId> = self.members.keys().copied().collect();
                for m in ids {
                    out.push(Effect::SendTo(
                        m,
                        Message::Command(Command::ChatState(self.chat_state_for(m))),
                    ));
                }
            }
            UiAction::SetWaitForEveryone(w) => {
                self.gate.wait_for_everyone = w;
                self.try_resume(now, out);
            }
            UiAction::ResumeWithoutWaiting => {
                let blockers: Vec<MemberId> = self.blockers().into_iter().map(|(m, _)| m).collect();
                if let Some(p) = self.gate.pending.as_mut() {
                    p.ignore.extend(blockers);
                }
                self.try_resume(now, out);
            }
            // Member-only actions.
            UiAction::TakeOverAsSuccessor | UiAction::ExpectNewHost => {}
        }
    }

    /// A new member limit: one of the choices, never below the seats taken now (lowering it to
    /// the current count only stops new admissions; nobody is removed).
    fn set_max_members(&mut self, n: u8, out: &mut Out) {
        if !MEMBER_LIMITS.contains(&n) || (n as usize) < self.seat_count() {
            return out.ui(UiEvent::Notice(Notice::RequestDenied {
                reason: DenyReason::Invalid,
            }));
        }
        if n != self.max_members {
            self.max_members = n;
            self.broadcast_cmd(Command::MemberLimit(n), out);
        }
    }

    /// Main host: promote a member to co-host or demote one (ADR 0017).
    fn set_cohost(&mut self, m: MemberId, on: bool, out: &mut Out) {
        let Some(identity) = self.members.get(&m).map(|e| e.identity) else {
            return;
        };
        let has = self.cohosts.contains(&identity);
        if on && !has {
            if self
                .cfg
                .max_cohosts
                .is_some_and(|n| self.cohosts.len() >= usize::from(n.max(1)))
            {
                return out.ui(UiEvent::Notice(Notice::RequestDenied {
                    reason: DenyReason::Invalid,
                }));
            }
            self.cohosts.push(identity);
        } else if !on && has {
            self.cohosts.retain(|i| *i != identity);
            self.stages.remove(&m);
            self.meta_stages.remove(&m);
        } else {
            return;
        }
        // The member's own view of its permissions: everything as a co-host, its own again
        // after a demotion.
        let permissions = if on {
            Permissions::ALL
        } else {
            self.members.get(&m).map(|e| e.perms).unwrap_or_default()
        };
        out.push(Effect::SendTo(
            m,
            Message::Command(Command::Permissions {
                member: m,
                permissions,
            }),
        ));
    }

    /// Co-host -> main host: validated by identity (the sender must be on the co-host list)
    /// and by target (never the main host or another co-host). Anything else is a forged
    /// request and logged as a protocol violation.
    fn on_host_action(&mut self, clock: Clock, m: MemberId, a: HostAction, out: &mut Out) {
        if !self.is_cohost(m) {
            return out.push(Effect::ProtocolViolation {
                from: m,
                what: "host action from a member who is not a co-host",
            });
        }
        let protected = |s: &Self, t: MemberId| t == s.me || s.is_cohost(t);
        let target = match &a {
            HostAction::Kick(t) | HostAction::Ban(t) => Some(*t),
            HostAction::SetPermissions { member, .. } => Some(*member),
            HostAction::Moderate(Moderation::Mute(t) | Moderation::Unmute(t)) => Some(*t),
            _ => None,
        };
        if target.is_some_and(|t| protected(self, t)) {
            return out.push(Effect::ProtocolViolation {
                from: m,
                what: "co-host action against the main host or a co-host",
            });
        }
        let ui = match a {
            HostAction::SelectAudio(s) => UiAction::SelectAudio(s),
            HostAction::SelectSub(s) => UiAction::SelectSub(s),
            HostAction::SetSubDelay(ms) => UiAction::SetSubDelay(ms),
            HostAction::SetAudioDelay(ms) => UiAction::SetAudioDelay(ms),
            HostAction::SetPermissions {
                member,
                permissions,
            } => UiAction::SetPermissions {
                member,
                permissions,
            },
            HostAction::SetDefaultPermissions(p) => UiAction::SetDefaultPermissions(p),
            HostAction::ApplyPreset { preset, custom } => UiAction::ApplyPreset { preset, custom },
            HostAction::Kick(t) => UiAction::Kick(t),
            HostAction::Ban(t) => UiAction::Ban(t),
            HostAction::Lock(l) => UiAction::Lock(l),
            HostAction::SetMaxMembers(n) => {
                if !MEMBER_LIMITS.contains(&n) || (n as usize) < self.seat_count() {
                    return self.notify(
                        m,
                        Notice::RequestDenied {
                            reason: DenyReason::Invalid,
                        },
                        out,
                    );
                }
                UiAction::SetMaxMembers(n)
            }
            HostAction::Moderate(x) => UiAction::Moderate(x),
            HostAction::SetChatConfig(c) => UiAction::SetChatConfig(c),
            HostAction::SetWaitForEveryone(w) => UiAction::SetWaitForEveryone(w),
            HostAction::ResumeWithoutWaiting => UiAction::ResumeWithoutWaiting,
            HostAction::StageExternal {
                kind,
                display_name,
                format,
                size,
                blake3,
            } => {
                // A co-host's file never goes past the standard ceilings, even where the main
                // host chose "No limit" for its own files.
                let limit = match kind {
                    ExternalKind::Subtitle => self
                        .cfg
                        .max_external_sub
                        .unwrap_or(DEFAULT_MAX_EXTERNAL_SUB),
                    ExternalKind::Audio => self
                        .cfg
                        .max_external_audio
                        .unwrap_or(DEFAULT_MAX_EXTERNAL_AUDIO),
                };
                if size > limit
                    || size == 0
                    || self.tracks.manifest.len() >= MAX_MANIFEST_ENTRIES
                    || self.tracks.manifest.iter().any(|e| e.blake3 == blake3)
                {
                    return self.notify(
                        m,
                        Notice::RequestDenied {
                            reason: DenyReason::Invalid,
                        },
                        out,
                    );
                }
                self.stages.insert(
                    m,
                    Stage {
                        kind,
                        display_name,
                        format,
                        size,
                        blake3,
                        received: 0,
                    },
                );
                return out.push(Effect::SendTo(
                    m,
                    Message::StageRequest { blake3, offset: 0 },
                ));
            }
            HostAction::StageTorrentMeta { infohash, total } => {
                self.meta_stages.insert(
                    m,
                    MetaStage {
                        infohash,
                        total,
                        data: Vec::new(),
                    },
                );
                return;
            }
        };
        self.on_ui(clock, ui, out);
    }

    /// Co-host -> main host: the next in-order chunk of a staged file or of .torrent metadata.
    fn on_stage_chunk(
        &mut self,
        m: MemberId,
        key: StageKey,
        offset: u64,
        data: Vec<u8>,
        now: i64,
        out: &mut Out,
    ) {
        let violation = |out: &mut Out, what| out.push(Effect::ProtocolViolation { from: m, what });
        if !self.is_cohost(m) {
            return violation(out, "stage chunk from a member who is not a co-host");
        }
        match key {
            StageKey::External(blake3) => {
                let Some(s) = self.stages.get_mut(&m).filter(|s| s.blake3 == blake3) else {
                    return violation(out, "stage chunk for a file nobody asked for");
                };
                let end = offset.checked_add(data.len() as u64);
                if offset != s.received || end.is_none_or(|e| e > s.size) {
                    self.stages.remove(&m);
                    return violation(out, "stage chunk out of order or out of bounds");
                }
                s.received += data.len() as u64;
                let done = s.received == s.size;
                out.push(Effect::WriteStageChunk {
                    from: m,
                    blake3,
                    offset,
                    data,
                });
                if done && let Some(s) = self.stages.remove(&m) {
                    out.push(Effect::StageComplete {
                        from: m,
                        kind: s.kind,
                        display_name: s.display_name,
                        format: s.format,
                        size: s.size,
                        blake3: s.blake3,
                    });
                }
            }
            StageKey::TorrentMeta(infohash) => {
                let Some(s) = self
                    .meta_stages
                    .get_mut(&m)
                    .filter(|s| s.infohash == infohash)
                else {
                    return violation(out, "metadata chunk nobody asked for");
                };
                let end = (offset as usize).checked_add(data.len());
                if offset as usize != s.data.len() || end.is_none_or(|e| e > s.total as usize) {
                    self.meta_stages.remove(&m);
                    return violation(out, "metadata chunk out of order or out of bounds");
                }
                s.data.extend_from_slice(&data);
                if s.data.len() == s.total as usize
                    && let Some(s) = self.meta_stages.remove(&m)
                {
                    out.push(Effect::StagedMeta {
                        from: m,
                        infohash,
                        torrent: s.data,
                    });
                    // The source change that waited for it goes ahead now.
                    if self.parked.as_ref().is_some_and(|(who, _, _)| *who == m)
                        && let Some((who, r, _)) = self.parked.take()
                    {
                        self.on_request(who, r, now, out);
                    }
                }
            }
        }
    }

    fn make_host(&mut self, m: MemberId, out: &mut Out) {
        let Some(target) = self.members.get(&m).filter(|e| e.connected) else {
            return;
        };
        let mut members = self.member_infos();
        // The former host stays as a co-host (ADR 0017); the new host leaves the co-host list.
        let mut cohosts = vec![self.cfg.identity];
        cohosts.extend(self.cohosts.iter().filter(|i| **i != target.identity));
        for info in &mut members {
            info.is_host = info.id == m;
            info.cohost = info.id == self.me || (info.cohost && info.id != m);
            if info.id == self.me {
                info.permissions = self.default_perms;
            }
            if info.id == m {
                info.permissions = Permissions::ALL;
            }
        }
        let mut identities: Vec<(MemberId, Identity)> = self
            .members
            .iter()
            .map(|(id, e)| (*id, e.identity))
            .collect();
        identities.push((self.me, self.cfg.identity));
        let h = HostHandover {
            new_host: m,
            new_host_identity: target.identity,
            descriptor: self.descriptor.clone(),
            playback: self.local.room,
            tracks: self.tracks.clone(),
            members,
            identities,
            default_permissions: self.default_perms,
            chat: fit_chat(self.chat.history(), CHAT_FRAME_BUDGET),
            chat_config: self.chat.config,
            muted: self.chat.muted(),
            chat_next_seq: self.chat.next_seq(),
            bans: self.bans.clone(),
            locked: self.locked,
            next_external_id: self.next_external_id,
            wait_for_everyone: self.gate.wait_for_everyone,
            max_members: self.max_members,
            cohosts,
        };
        self.broadcast_cmd(Command::HostTransfer(Box::new(h.clone())), out);
        out.ui(UiEvent::HostChanged { new_host: m });
        self.handover = Some(h);
    }
}
