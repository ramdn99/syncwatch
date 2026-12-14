//! Host succession without a server (ADR 0017): the line of succession, standby links,
//! takeover and fencing. Part of [`super::RoomSession`]; manual-invite rooms only (the dev
//! signaling server keeps its own succession, ADR 0007).
//!
//! * The main host announces the line (sync-core `Command::Line`): the successors that keep
//!   standby links, with their identities.
//! * Every member offers an idle WebRTC link to each successor ranked above it. The offer,
//!   answer and candidates travel through the main host (`Message::Standby`), which relays
//!   only pairs in the line and sets the sender itself. The link authenticates like any room
//!   link: the successor proves the identity the host announced, the member proves its own.
//! * Deliberate hand-over: the host sends the full `HostTransfer` first; the new host says
//!   `Takeover` on its standby links and the members switch at once.
//! * Crash, kill, power loss or a cut network: the successor ranked r takes over once its
//!   own link to the host has been silent for grace x (r + 1). Members accept a takeover only
//!   when their own host link is silent or closed (or the host announced the hand-over).
//! * Fencing: every frame carries the term. A member that switched answers the old host with
//!   `Fenced` and the new host's signed proof; the old host steps down for good.

use super::*;
use crate::auth::{sign_takeover, verify_takeover};
use syncwatch_protocol::{LineEntry, StandbySignal};

/// A failed standby link is tried again after this.
pub(super) const STANDBY_RETRY_US: i64 = 10_000_000;
/// Host: at most this many standby signals per member and minute are relayed.
const RELAY_PER_MINUTE: u32 = 120;
/// Member: after the host said it hands over, wait this long for the new host's takeover.
const HANDOVER_WAIT_US: i64 = 10_000_000;
/// Members wait this long beyond the last successor's turn before giving up.
const TAKEOVER_EXTRA_US: i64 = 10_000_000;
/// The old host link is kept this long after a switch, to fence a host that comes back.
pub(super) const STALE_KEEP_US: i64 = 60_000_000;

/// One standby link's role.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Standby {
    /// We are the member: this link goes to successor `to`.
    ToSuccessor { to: MemberId, identity: Identity },
    /// We are the successor: this link comes from member `from`.
    FromMember { from: MemberId, identity: Identity },
}

/// A takeover in progress (the new host's side).
#[derive(Debug, Clone, Copy)]
pub(super) struct TakeoverState {
    pub at: i64,
    pub accepted: u32,
    pub refused: u32,
    /// Made by a crash takeover (not a hand-over): undone if only refusals come back.
    pub crash: bool,
    /// Made by a member that was alone with the host: nobody can accept, and it still fences
    /// the old host if that comes back.
    pub alone: bool,
}

pub(super) fn to_wire(d: SignalData) -> StandbySignal {
    match d {
        SignalData::Offer { sdp } => StandbySignal::Offer(sdp),
        SignalData::Answer { sdp } => StandbySignal::Answer(sdp),
        SignalData::Candidate {
            candidate,
            sdp_mid,
            sdp_m_line_index,
        } => StandbySignal::Candidate {
            candidate,
            mid: sdp_mid,
            mline: sdp_m_line_index,
        },
        SignalData::EndOfCandidates => StandbySignal::End,
    }
}

fn from_wire(s: StandbySignal) -> SignalData {
    match s {
        StandbySignal::Offer(sdp) => SignalData::Offer { sdp },
        StandbySignal::Answer(sdp) => SignalData::Answer { sdp },
        StandbySignal::Candidate {
            candidate,
            mid,
            mline,
        } => SignalData::Candidate {
            candidate,
            sdp_mid: mid,
            sdp_m_line_index: mline,
        },
        StandbySignal::End => SignalData::EndOfCandidates,
    }
}

impl RoomSession {
    /// Manual-invite rooms run succession over standby links.
    pub(super) fn succession_on(&self) -> bool {
        self.is_manual() && !self.ended
    }

    fn room_key(&self) -> String {
        self.room.clone().unwrap_or_default()
    }

    /// The line of succession as this side knows it.
    fn line(&self) -> Vec<LineEntry> {
        match &self.peer {
            Peer::Host(h) => h.standby_successors(),
            Peer::Member(m) => m.line.clone(),
        }
    }

    fn my_member_id(&self) -> Option<MemberId> {
        match &self.peer {
            Peer::Host(h) => Some(h.me),
            Peer::Member(m) => m.me,
        }
    }

    fn host_link_ok(&self) -> bool {
        self.host_link
            .and_then(|h| self.links.get(&h))
            .is_some_and(|l| l.authed() && !l.interrupted)
    }

    fn standby_link(&self, f: impl Fn(&Standby) -> bool) -> Option<PeerId> {
        self.links
            .iter()
            .find(|(_, l)| l.standby.as_ref().is_some_and(&f))
            .map(|(id, _)| *id)
    }

    // ------------------------------------------------------------------ upkeep ------------

    /// After every input: the host hands the room secret to new successors; a member opens
    /// the standby links it should have and closes the ones it should not.
    pub(super) fn succession_upkeep(&mut self, now: i64, out: &mut Vec<Output>) {
        if !self.succession_on() || self.ending.is_some() {
            return;
        }
        if self.peer.is_host() {
            self.host_upkeep(out);
        } else {
            self.member_upkeep(now, out);
        }
        self.publish_standby(out);
    }

    fn host_upkeep(&mut self, out: &mut Vec<Output>) {
        let next = self.line();
        for e in &next {
            self.announced.insert(e.identity.0);
            if self.secret_sent.contains(&e.id) {
                continue;
            }
            if let Some(link) = self.link_of_member(e.id) {
                // The room password (members of a password room know it already) so the
                // successor can check the members on its standby links, and later the joiners.
                self.send_auth(
                    link,
                    &AuthMsg::HandoverSecret {
                        password: self.password.clone(),
                    },
                    out,
                );
                self.secret_sent.insert(e.id);
            }
        }
        self.secret_sent.retain(|m| next.iter().any(|e| e.id == *m));
    }

    fn member_upkeep(&mut self, now: i64, out: &mut Vec<Output>) {
        let Some(me) = self.my_member_id() else {
            return;
        };
        if !self.joined_once || self.takeover.is_some() {
            return;
        }
        let line = self.line();
        let my_rank = line.iter().position(|e| e.id == me);
        // Links I offer: to every successor ranked above me.
        let want: Vec<LineEntry> = line
            .iter()
            .enumerate()
            .filter(|(r, e)| e.id != me && my_rank.is_none_or(|mr| *r < mr))
            .map(|(_, e)| e.clone())
            .collect();
        let mut close = Vec::new();
        for (id, l) in &self.links {
            match l.standby {
                Some(Standby::ToSuccessor { to, identity }) => {
                    if !want.iter().any(|e| e.id == to && e.identity == identity) {
                        close.push(*id);
                    }
                }
                Some(Standby::FromMember { from, .. }) => {
                    // Only a successor keeps links from members ranked below it.
                    let keep = my_rank.is_some()
                        && line
                            .iter()
                            .position(|e| e.id == from)
                            .is_none_or(|r| Some(r) > my_rank);
                    if !keep {
                        close.push(*id);
                    }
                }
                None => {}
            }
        }
        for id in close {
            tracing::info!(link = id, "standby link no longer needed");
            self.close_link_now(id, out);
        }
        // New links only while the host can relay the handshake.
        if !self.host_link_ok() {
            return;
        }
        for e in want {
            let have = self
                .standby_link(|s| matches!(s, Standby::ToSuccessor { to, .. } if *to == e.id))
                .is_some();
            if have || self.standby_retry.get(&e.id).is_some_and(|t| now < *t) {
                continue;
            }
            let id = self.alloc_link(None);
            if let Some(l) = self.links.get_mut(&id) {
                l.standby = Some(Standby::ToSuccessor {
                    to: e.id,
                    identity: e.identity,
                });
                l.connect_deadline = Some(now + CONNECT_WAIT_US);
            }
            tracing::info!(
                link = id,
                to = e.id.0,
                "opening a standby link to a successor"
            );
            out.push(Output::CreatePeer {
                peer: id,
                role: IceRole::Offerer,
                ice: self.cfg.ice.clone(),
            });
        }
    }

    /// Diagnostics: standby links ready out of wanted (sent on change).
    fn publish_standby(&mut self, out: &mut Vec<Output>) {
        let wanted = self.links.values().filter(|l| l.standby.is_some()).count() as u32;
        let ready = self
            .links
            .values()
            .filter(|l| l.standby.is_some() && l.authed())
            .count() as u32;
        if self.standby_shown != (ready, wanted) {
            self.standby_shown = (ready, wanted);
            out.push(Output::Ui(RoomUi::Standby { ready, wanted }));
        }
    }

    /// A standby link failed or closed: try again later.
    pub(super) fn standby_failed(&mut self, peer: PeerId, out: &mut Vec<Output>) -> bool {
        let Some(sb) = self.links.get(&peer).and_then(|l| l.standby) else {
            return false;
        };
        if let Standby::ToSuccessor { to, .. } = sb {
            self.standby_retry
                .insert(to, self.last_now + STANDBY_RETRY_US);
        }
        tracing::info!(link = peer, "standby link failed; retried later");
        self.close_link_now(peer, out);
        true
    }

    // ------------------------------------------------------------------ handshake relay ---

    /// A local offer, answer or candidate of a standby link goes to the other end through the
    /// main host.
    pub(super) fn standby_local_signal(
        &mut self,
        peer: PeerId,
        data: SignalData,
        out: &mut Vec<Output>,
    ) -> bool {
        let Some(sb) = self.links.get(&peer).and_then(|l| l.standby) else {
            return false;
        };
        let other = match sb {
            Standby::ToSuccessor { to, .. } => to,
            Standby::FromMember { from, .. } => from,
        };
        if let Some(h) = self
            .host_link
            .filter(|h| self.links.get(h).is_some_and(Link::authed))
        {
            let msg = Message::Standby {
                peer: other,
                signal: to_wire(data),
            };
            self.send_room(h, &msg, out);
        }
        true
    }

    /// Host: relay one standby signal from member `from` (only pairs in the line).
    pub(super) fn relay_standby(
        &mut self,
        now: i64,
        from: MemberId,
        to: MemberId,
        signal: StandbySignal,
        out: &mut Vec<Output>,
    ) {
        let line = self.line();
        let in_line = |m: MemberId| line.iter().any(|e| e.id == m);
        let pair_ok = from != to && (in_line(from) || in_line(to));
        let budget = self.relay_budget.entry(from).or_insert((now, 0));
        if now - budget.0 >= 60_000_000 {
            *budget = (now, 0);
        }
        budget.1 += 1;
        let over = budget.1 > RELAY_PER_MINUTE;
        let target = self.link_of_member(to);
        if !pair_ok || over {
            let what = if pair_ok {
                "too many standby signals"
            } else {
                "standby signal for a pair outside the line of succession"
            };
            tracing::warn!(member = from.0, to = to.0, what, "protocol violation");
            out.push(Output::Ui(RoomUi::Rejected {
                member: Some(from),
                what: format!("protocol violation: {what}"),
            }));
            return;
        }
        if let Some(t) = target {
            let msg = Message::Standby { peer: from, signal };
            self.send_room(t, &msg, out);
        }
    }

    /// Member: a standby signal relayed by the host.
    pub(super) fn on_standby_signal(
        &mut self,
        now: i64,
        from: MemberId,
        signal: StandbySignal,
        out: &mut Vec<Output>,
    ) {
        let data = from_wire(signal);
        let existing = self.standby_link(|s| match s {
            Standby::ToSuccessor { to, .. } => *to == from,
            Standby::FromMember { from: f, .. } => *f == from,
        });
        let id = match (existing, &data) {
            (Some(id), _) => id,
            (None, SignalData::Offer { .. }) => {
                // A member ranked below us wants a standby link to us.
                let Some(me) = self.my_member_id() else {
                    return;
                };
                let line = self.line();
                let Some(my_rank) = line.iter().position(|e| e.id == me) else {
                    return;
                };
                if line
                    .iter()
                    .position(|e| e.id == from)
                    .is_some_and(|r| r < my_rank)
                {
                    return;
                }
                // Its identity comes from the room rules the host keeps us updated with.
                let identity = match &self.peer {
                    Peer::Member(m) => m
                        .succession
                        .as_ref()
                        .and_then(|s| s.seats.iter().find(|x| x.id == from).map(|x| x.identity)),
                    Peer::Host(_) => None,
                };
                let Some(identity) = identity else {
                    tracing::info!(from = from.0, "standby offer from an unknown seat ignored");
                    return;
                };
                let id = self.alloc_link(None);
                if let Some(l) = self.links.get_mut(&id) {
                    l.standby = Some(Standby::FromMember { from, identity });
                    l.connect_deadline = Some(now + CONNECT_WAIT_US);
                }
                tracing::info!(link = id, from = from.0, "standby link from a member");
                out.push(Output::CreatePeer {
                    peer: id,
                    role: IceRole::Answerer,
                    ice: self.cfg.ice.clone(),
                });
                id
            }
            (None, _) => return,
        };
        if let SignalData::Offer { sdp } | SignalData::Answer { sdp } = &data
            && let Some(l) = self.links.get_mut(&id)
        {
            l.expect_fp = crate::sdp::dtls_fingerprint(sdp);
        }
        out.push(Output::RemoteSignal { peer: id, data });
    }

    // ------------------------------------------------------------------ authentication ----

    /// A standby link opened: authenticate it like a room link. Returns false if `peer` is
    /// not a standby link.
    pub(super) fn standby_open(
        &mut self,
        peer: PeerId,
        local: String,
        remote: String,
        out: &mut Vec<Output>,
    ) -> bool {
        let Some(sb) = self.links.get(&peer).and_then(|l| l.standby) else {
            return false;
        };
        let room = self.room_key();
        match sb {
            Standby::ToSuccessor { identity, .. } => {
                let fps = Fingerprints {
                    member: local,
                    host: remote,
                };
                let auth = MemberAuth::new(
                    self.cfg.key.clone(),
                    &self.cfg.display_name,
                    &room,
                    self.password.clone(),
                    fps,
                    Some(identity),
                );
                if let Some(l) = self.links.get_mut(&peer) {
                    l.auth = LinkAuth::Member(Box::new(auth));
                }
            }
            Standby::FromMember { .. } => {
                let cfg = HostAuthConfig {
                    room,
                    key: self.cfg.key.clone(),
                    password: self.room_secret.clone().unwrap_or(None),
                };
                let fps = Fingerprints {
                    member: remote,
                    host: local,
                };
                let (h, hello) = HostAuth::start(&cfg, fps, random_nonce());
                if let Some(l) = self.links.get_mut(&peer) {
                    l.auth = LinkAuth::Host(Box::new(h));
                }
                self.send_auth(peer, &hello, out);
            }
        }
        true
    }

    /// Successor side of a standby link's authentication.
    pub(super) fn standby_host_step(
        &mut self,
        peer: PeerId,
        step: HostStep,
        out: &mut Vec<Output>,
    ) {
        match step {
            HostStep::Wait => {}
            HostStep::Send(v) => {
                for m in &v {
                    self.send_auth(peer, m, out);
                }
            }
            HostStep::Reject { send, .. } => {
                for m in &send {
                    self.send_auth(peer, m, out);
                }
                self.standby_failed(peer, out);
            }
            HostStep::Authenticated { identity, send, .. } => {
                for m in &send {
                    self.send_auth(peer, m, out);
                }
                let Some(l) = self.links.get_mut(&peer) else {
                    return;
                };
                match l.standby {
                    Some(Standby::FromMember { identity: want, .. }) if want == identity => {
                        l.auth = LinkAuth::Done;
                        tracing::info!(link = peer, "standby link ready (successor side)");
                    }
                    _ => {
                        tracing::warn!(link = peer, "standby link: not the member the host named");
                        self.standby_failed(peer, out);
                    }
                }
            }
        }
    }

    /// The standby link's password for a successor: the room password the host sent.
    pub(super) fn standby_member_step(
        &mut self,
        peer: PeerId,
        step: MemberStep,
        out: &mut Vec<Output>,
    ) {
        match step {
            MemberStep::Wait => {}
            MemberStep::Send(v) => {
                for m in &v {
                    self.send_auth(peer, m, out);
                }
            }
            MemberStep::Authenticated { host, .. } => {
                let Some(l) = self.links.get_mut(&peer) else {
                    return;
                };
                match l.standby {
                    Some(Standby::ToSuccessor { identity, .. }) if identity == host => {
                        l.auth = LinkAuth::Done;
                        l.identity = Some(host);
                        tracing::info!(link = peer, "standby link ready (member side)");
                    }
                    _ => {
                        self.standby_failed(peer, out);
                    }
                }
            }
            MemberStep::NeedPassword | MemberStep::Rejected { .. } | MemberStep::Failed(_) => {
                tracing::warn!(link = peer, "standby link authentication failed");
                self.standby_failed(peer, out);
            }
        }
    }

    // ------------------------------------------------------------------ hand-over ---------

    /// Main host: hand the room to `to` (or the first in line), and leave afterwards if
    /// `leave`. The full room state goes first (sync-core `HostTransfer`); the new host then
    /// says `Takeover` on its standby links. Returns false if there is nobody to hand over to.
    pub(super) fn hand_over(
        &mut self,
        clock: Clock,
        to: Option<MemberId>,
        leave: bool,
        out: &mut Vec<Output>,
    ) -> bool {
        let line = self.line();
        let target = match to {
            Some(m) => line.iter().find(|e| e.id == m),
            None => line.first(),
        };
        let Some(target) = target.cloned() else {
            return false;
        };
        let Some(link) = self.link_of_member(target.id) else {
            return false;
        };
        self.send_auth(
            link,
            &AuthMsg::HandoverSecret {
                password: self.password.clone(),
            },
            out,
        );
        self.transfer_target = Some((link, None));
        self.leave_after_handover = leave;
        tracing::info!(to = target.id.0, leave, "handing the room over");
        self.core(clock, Event::Ui(UiAction::MakeHost(target.id)), out);
        true
    }

    // ------------------------------------------------------------------ host loss ---------

    /// Member: our link to the host went silent (`since` = when the silence began) or closed.
    pub(super) fn host_went_silent(&mut self, since: i64) {
        if self.succession_on() && !self.peer.is_host() && self.joined_once {
            self.host_silent_since.get_or_insert(since);
        }
    }

    /// Member: the host link came back.
    pub(super) fn host_back(&mut self) {
        self.host_silent_since = None;
    }

    /// Whether the member waits for a takeover instead of ending when the host link is lost:
    /// the host announced a hand-over, or there is a line and either somebody else to continue
    /// with or this member is in it (alone with the host, it keeps the room as its host).
    pub(super) fn awaiting_succession(&self) -> bool {
        if !self.succession_on() || self.peer.is_host() || !self.joined_once {
            return false;
        }
        if self.host_leaving_to.is_some() {
            return true;
        }
        let Peer::Member(m) = &self.peer else {
            return false;
        };
        let others = m
            .members
            .iter()
            .any(|i| !i.is_host && Some(i.id) != m.me && i.connected);
        !m.line.is_empty() && (others || self.alone_with_host())
    }

    /// Member: nobody but the host and us was in the room (as the host last told us), and we
    /// are in the line. A host crash then leaves a room of one, which this member keeps.
    pub(super) fn alone_with_host(&self) -> bool {
        let Peer::Member(m) = &self.peer else {
            return false;
        };
        let others = m
            .members
            .iter()
            .any(|i| !i.is_host && Some(i.id) != m.me && i.connected);
        !others && m.line.iter().any(|e| Some(e.id) == m.me)
    }

    /// Successor: standby links from members that are up (evidence that our own network works
    /// and somebody is there to continue with).
    fn working_standby(&self) -> usize {
        self.links
            .values()
            .filter(|l| {
                matches!(l.standby, Some(Standby::FromMember { .. }))
                    && l.authed()
                    && !l.interrupted
            })
            .count()
    }

    /// Timers: takeover by rank, giving up, undoing a refused takeover, dropping stale links.
    pub(super) fn succession_tick(&mut self, clock: Clock, out: &mut Vec<Output>) {
        let now = clock.mono_us;
        self.last_now = now;
        if !self.succession_on() || self.ending.is_some() {
            return;
        }
        // The new host: a crash takeover that only got refusals is undone (our own network was
        // the problem; the room is still with the old host).
        if let Some(t) = self.takeover
            && self.peer.is_host()
            && t.crash
            && t.accepted == 0
            && t.refused > 0
            && now - t.at >= 2_000_000
        {
            tracing::warn!(
                refused = t.refused,
                "takeover refused by every member: stepping back"
            );
            let seat_keep_secs = self.seat_keep_secs();
            self.end_now(EndReason::ConnectionLost { seat_keep_secs }, out);
            return;
        }
        if self.peer.is_host() {
            return;
        }
        let Some(since) = self.host_silent_since else {
            return;
        };
        let line = self.line();
        let me = self.my_member_id();
        let grace = self.cfg.succession_grace_us.max(1_000_000);
        // A successor takes over in rank order (not while the host said it hands over to
        // someone else). With other members in the room it needs at least one of them reachable
        // on a standby link: with none, our own connection is the likely problem. A member alone
        // with the host takes over without one and keeps the room of one; if the old host comes
        // back, fencing makes it step down.
        let my_rank = line.iter().position(|e| Some(e.id) == me);
        if let Some(rank) = my_rank
            && self.host_leaving_to.is_none()
            && now - since >= grace * (rank as i64 + 1)
            && (self.working_standby() > 0 || self.alone_with_host())
        {
            tracing::info!(
                rank,
                silent_ms = (now - since) / 1000,
                "host gone: taking over"
            );
            self.take_over(clock, true, out);
            return;
        }
        let deadline = if self.host_leaving_to.is_some() {
            since + HANDOVER_WAIT_US
        } else {
            (since + grace * line.len() as i64 + TAKEOVER_EXTRA_US).max(since + LOST_WAIT_US)
        };
        if now >= deadline {
            let host = self
                .host_leaving_to
                .and_then(|m| line.iter().find(|e| e.id == m))
                .or(line.iter().find(|e| Some(e.id) != me))
                .map(|e| e.display_name.clone());
            let seat_keep_secs = self.seat_keep_secs();
            tracing::warn!("no takeover reached this member");
            match host {
                Some(host) => self.end_now(
                    EndReason::WaitingForNewHost {
                        host,
                        seat_keep_secs,
                    },
                    out,
                ),
                None => self.end_now(EndReason::ConnectionLost { seat_keep_secs }, out),
            }
        }
    }

    pub(super) fn seat_keep_secs(&self) -> u64 {
        match self.cfg.handshake {
            HandshakeMode::ManualInvite { seat_keep_us, .. } => (seat_keep_us / 1_000_000) as u64,
            HandshakeMode::Signaling => 0,
        }
    }

    // ------------------------------------------------------------------ takeover ----------

    /// Successor: continue the room as its main host (crash takeover, `crash`), or right
    /// after a hand-over made us host (`crash` false: sync-core is already the host).
    pub(super) fn take_over(&mut self, clock: Clock, crash: bool, out: &mut Vec<Output>) {
        if crash {
            self.takeover_crash = true;
            self.takeover_alone = self.alone_with_host();
            self.core(clock, Event::Ui(UiAction::TakeOverAsSuccessor), out);
            self.takeover_crash = false;
            self.takeover_alone = false;
            if !self.peer.is_host() {
                tracing::warn!("takeover: no room state to continue with");
            }
        }
    }

    /// New host (manual invites), right after sync-core became the host: by hand-over
    /// (`crash` false) or by a crash takeover.
    pub(super) fn became_host_manual(&mut self, clock: Clock, crash: bool, out: &mut Vec<Output>) {
        let now = clock.mono_us;
        if let Some(pw) = self.handover_password.take() {
            self.password = pw;
        } else if let Some(pw) = self.room_secret.clone() {
            self.password = pw;
        }
        self.term += 1;
        let room = self.room_key();
        self.proof = Some((
            self.cfg.key.public(),
            self.cfg.display_name.clone(),
            sign_takeover(&self.cfg.key, &room, self.term),
        ));
        let old_host = self.host_identity;
        let old_link = self.host_link.take();
        if let Some(id) = old_link {
            if crash {
                // Kept to tell the old host, if it comes back, that the room moved.
                if let Some(l) = self.links.get_mut(&id) {
                    l.stale_host = true;
                    l.close_at.get_or_insert(now + STALE_KEEP_US);
                }
            } else if let (Peer::Host(h), Some(ident)) = (&self.peer, old_host) {
                // Hand-over: the old host continues as a member on this link.
                let seat = h.seat_of(&ident);
                if let Some(l) = self.links.get_mut(&id) {
                    l.member = seat;
                    l.identity = Some(ident);
                }
            }
        }
        self.host_identity = None;
        self.host_silent_since = None;
        self.host_leaving_to = None;
        // This machine's own room settings, not the defaults.
        let seat_keep_us = match self.cfg.handshake {
            HandshakeMode::ManualInvite { seat_keep_us, .. } => Some(seat_keep_us),
            HandshakeMode::Signaling => None,
        };
        let gate = self.cfg.gate_timeout_us;
        let max_cohosts = self.cfg.max_cohosts;
        let grace = self.cfg.succession_grace_us;
        if let Peer::Host(h) = &mut self.peer {
            h.configure(|c| {
                c.max_cohosts = max_cohosts;
                if let Some(s) = seat_keep_us {
                    c.seat_keep_us = s;
                    c.lost_all_grace_us = Some(grace);
                }
                if let Some(g) = gate {
                    c.gate_timeout_us = g;
                }
                c.max_external_sub = None;
                c.max_external_audio = None;
            });
        }
        // Members not on a link wait for theirs: their seats are kept meanwhile.
        if let Peer::Host(h) = &self.peer {
            let linked: Vec<MemberId> = self.links.values().filter_map(|l| l.member).collect();
            for m in h.connected_members() {
                if !linked.contains(&m) {
                    self.pending_left.push(m);
                }
            }
        }
        // Everyone on a standby link is told; each one that accepts is welcomed back.
        let proof = self.proof.as_ref().map(|p| p.2.clone()).unwrap_or_default();
        let ready: Vec<PeerId> = self
            .links
            .iter()
            .filter(|(_, l)| matches!(l.standby, Some(Standby::FromMember { .. })) && l.authed())
            .map(|(id, _)| *id)
            .collect();
        let pending: Vec<PeerId> = self
            .links
            .iter()
            .filter(|(_, l)| l.standby.is_some() && !l.authed())
            .map(|(id, _)| *id)
            .collect();
        for id in pending {
            self.close_link_now(id, out);
        }
        let mine: Vec<PeerId> = self
            .links
            .iter()
            .filter(|(_, l)| matches!(l.standby, Some(Standby::ToSuccessor { .. })))
            .map(|(id, _)| *id)
            .collect();
        for id in mine {
            self.close_link_now(id, out);
        }
        let msg = Message::Takeover {
            term: self.term,
            proof,
        };
        for id in &ready {
            self.send_room(*id, &msg, out);
        }
        self.takeover = Some(TakeoverState {
            at: now,
            accepted: 0,
            refused: 0,
            crash,
            alone: crash && self.takeover_alone,
        });
        self.transfer = None;
        self.set_phase(Phase::InRoom, out);
        tracing::info!(
            term = self.term,
            standby = ready.len(),
            crash,
            "became the main host"
        );
        out.push(Output::Ui(RoomUi::HostIs {
            name: self.cfg.display_name.clone(),
            you: true,
        }));
        // A fresh invite list: the old host's invites are void.
        self.invites.clear();
        self.publish_invites(out);
    }

    /// A room frame on a standby link (only takeover messages are expected there).
    pub(super) fn standby_frame(
        &mut self,
        clock: Clock,
        peer: PeerId,
        term: u64,
        msg: Message,
        out: &mut Vec<Output>,
    ) {
        let Some(sb) = self.links.get(&peer).and_then(|l| l.standby) else {
            return;
        };
        match (sb, msg) {
            (Standby::ToSuccessor { to, identity }, Message::Takeover { term: t, proof }) => {
                self.on_takeover(clock, peer, to, identity, t.max(term), proof, out)
            }
            (
                Standby::FromMember { from, identity },
                Message::TakeoverAnswer { term: t, accepted },
            ) => self.on_takeover_answer(clock, peer, from, identity, t, accepted, out),
            (_, m) => {
                tracing::info!(link = peer, kind = ?m.kind(), "message on a standby link ignored");
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_takeover(
        &mut self,
        clock: Clock,
        peer: PeerId,
        to: MemberId,
        identity: Identity,
        term: u64,
        proof: Vec<u8>,
        out: &mut Vec<Output>,
    ) {
        let now = clock.mono_us;
        let room = self.room_key();
        let host_down = self.host_silent_since.is_some() || !self.host_link_ok();
        let announced = self.host_leaving_to == Some(to);
        let valid = term > self.term && verify_takeover(&identity, &room, term, &proof);
        if !valid || !(host_down || announced) || self.peer.is_host() {
            tracing::info!(
                term,
                valid,
                host_down,
                announced,
                "takeover refused: the host is still here"
            );
            let msg = Message::TakeoverAnswer {
                term: self.term,
                accepted: false,
            };
            self.send_room(peer, &msg, out);
            return;
        }
        let name = self
            .line()
            .iter()
            .find(|e| e.id == to)
            .map(|e| e.display_name.clone())
            .unwrap_or_else(|| "A member".into());
        // The old host link is kept a while to fence the old host if it comes back.
        if let Some(old) = self.host_link.take()
            && let Some(l) = self.links.get_mut(&old)
        {
            l.stale_host = true;
            l.close_at = Some(now + STALE_KEEP_US);
        }
        if let Some(l) = self.links.get_mut(&peer) {
            l.standby = None;
            l.identity = Some(identity);
        }
        self.host_link = Some(peer);
        self.host_identity = Some(identity);
        self.term = term;
        self.proof = Some((identity, name.clone(), proof));
        self.host_silent_since = None;
        self.host_leaving_to = None;
        self.transfer = None;
        // The other standby links belonged to the old line; the new host announces its own.
        let others: Vec<PeerId> = self
            .links
            .iter()
            .filter(|(id, l)| **id != peer && l.standby.is_some())
            .map(|(id, _)| *id)
            .collect();
        for id in others {
            self.close_link_now(id, out);
        }
        self.standby_retry.clear();
        self.core(clock, Event::Ui(UiAction::ExpectNewHost), out);
        let msg = Message::TakeoverAnswer {
            term,
            accepted: true,
        };
        self.send_room(peer, &msg, out);
        tracing::info!(term, host = %short_id(&identity), "switched to the new host");
        let st = self.links.get(&peer).map(Link::steady_state);
        if let Some(st) = st {
            out.push(Output::Ui(RoomUi::Link {
                member: None,
                state: st,
            }));
        }
        self.set_phase(Phase::InRoom, out);
        out.push(Output::Ui(RoomUi::HostIs { name, you: false }));
    }

    #[allow(clippy::too_many_arguments)]
    fn on_takeover_answer(
        &mut self,
        clock: Clock,
        peer: PeerId,
        from: MemberId,
        identity: Identity,
        term: u64,
        accepted: bool,
        out: &mut Vec<Output>,
    ) {
        if !self.peer.is_host() || self.takeover.is_none() {
            return;
        }
        if !accepted || term != self.term {
            if let Some(t) = self.takeover.as_mut() {
                t.refused += 1;
            }
            tracing::info!(member = from.0, "takeover refused by a member");
            self.close_link_now(peer, out);
            return;
        }
        if let Some(t) = self.takeover.as_mut() {
            t.accepted += 1;
        }
        let (seat, name) = match &self.peer {
            Peer::Host(h) => {
                let seat = h.seat_of(&identity).unwrap_or_else(|| h.free_member_id());
                (seat, h.member_name(seat).unwrap_or_else(|| "Member".into()))
            }
            Peer::Member(_) => return,
        };
        let st = {
            let Some(l) = self.links.get_mut(&peer) else {
                return;
            };
            l.standby = None;
            l.member = Some(seat);
            l.identity = Some(identity);
            l.steady_state()
        };
        tracing::info!(member = seat.0, "member came over to the new host");
        self.core(
            clock,
            Event::PeerJoined {
                member: seat,
                identity,
                display_name: name,
            },
            out,
        );
        out.push(Output::Ui(RoomUi::Link {
            member: Some(seat),
            state: st,
        }));
    }

    // ------------------------------------------------------------------ fencing -----------

    /// A room frame on a stale host link (the old host after a switch): tell it the room
    /// moved, once in a while, and drop the frame.
    pub(super) fn stale_frame(&mut self, now: i64, peer: PeerId, term: u64, out: &mut Vec<Output>) {
        let Some((identity, host, proof)) = self.proof.clone() else {
            return;
        };
        // The new host fences only once at least one member came over (its own network may
        // have been the problem), or when it was alone with the old host (a room of one).
        if self.peer.is_host() && self.takeover.is_some_and(|t| t.accepted == 0 && !t.alone) {
            return;
        }
        if term >= self.term {
            return;
        }
        let Some(l) = self.links.get_mut(&peer) else {
            return;
        };
        if l.fenced_at.is_some_and(|t| now - t < 5_000_000) {
            return;
        }
        l.fenced_at = Some(now);
        tracing::info!(
            link = peer,
            "the old host is back: telling it the room moved"
        );
        let msg = Message::Fenced {
            term: self.term,
            host,
            identity,
            proof,
        };
        self.send_room(peer, &msg, out);
    }

    /// Host: a member says the room moved. Valid only with a proof from a successor this host
    /// announced, for a newer term.
    pub(super) fn on_fenced(
        &mut self,
        from: Option<MemberId>,
        term: u64,
        host: String,
        identity: Identity,
        proof: Vec<u8>,
        out: &mut Vec<Output>,
    ) {
        let room = self.room_key();
        let ok = self.peer.is_host()
            && term > self.term
            && self.announced.contains(&identity.0)
            && verify_takeover(&identity, &room, term, &proof);
        if !ok {
            tracing::warn!("protocol violation: an invalid 'room moved' message");
            out.push(Output::Ui(RoomUi::Rejected {
                member: from,
                what: "protocol violation: an invalid 'room moved' message".into(),
            }));
            return;
        }
        tracing::warn!(term, "this host was replaced while away: stepping down");
        self.end_now(EndReason::RoomMoved { host }, out);
    }
}
