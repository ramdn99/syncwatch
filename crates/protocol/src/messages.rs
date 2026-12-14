//! The message enum. Topology is a host star: members talk only to the host.
//! Members send REQUESTS; the host validates and broadcasts one authoritative COMMAND.

use crate::ProtocolError;
use crate::ids::*;
use crate::limits::*;
use crate::media::{Infohash, MediaDescriptor};
use crate::permissions::{Permissions, Preset};
use crate::tracks::{ExternalEntry, ExternalKind, MAX_DELAY_MS, Selection, TrackState};
use serde::{Deserialize, Serialize};

/// Authoritative room playback state, anchored at a host time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoomPlayback {
    pub media_epoch: MediaEpoch,
    pub epoch: Epoch,
    /// Position at `anchor_host_us`.
    pub position_ms: MediaMs,
    /// When this state takes effect (host clock). May be in the FUTURE for a scheduled play.
    pub anchor_host_us: HostMicros,
    pub paused: bool,
    pub speed: SpeedPermille,
}

impl RoomPlayback {
    pub fn initial(media_epoch: MediaEpoch, now: HostMicros) -> Self {
        Self {
            media_epoch,
            epoch: Epoch(0),
            position_ms: 0,
            anchor_host_us: now,
            paused: true,
            speed: 1000,
        }
    }

    /// Position at host time `t`. Before the anchor (a scheduled start) the position is held.
    pub fn position_at(&self, t: HostMicros) -> MediaMs {
        if self.paused || t <= self.anchor_host_us {
            return self.position_ms;
        }
        let elapsed_us = (t - self.anchor_host_us) as i128;
        let advanced_ms = elapsed_us * self.speed as i128 / 1_000_000;
        self.position_ms.saturating_add(advanced_ms as i64)
    }

    /// Whether the room is actually moving at host time `t`.
    pub fn is_playing_at(&self, t: HostMicros) -> bool {
        !self.paused && t >= self.anchor_host_us
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Request {
    Play,
    Pause,
    Seek {
        position_ms: MediaMs,
    },
    SetSpeed {
        speed: SpeedPermille,
    },
    ChangeMedia {
        request_id: u32,
        descriptor: MediaDescriptor,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MediaStatus {
    NoMedia,
    Missing,
    Verifying,
    Ready,
    /// The member's file differs from the host's; they chose to proceed anyway.
    Mismatch,
    Downloading {
        permille: u16,
    },
    /// The member declined to download the host's magnet.
    Declined,
    /// Torrent engine not available (before Milestone 7) or failed.
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TrackSyncStatus {
    InSync,
    Applying,
    Unresolved,
    Downloading { permille: u16 },
}

/// A member's torrent download phase (spec section 10, host's progress block).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TorrentPhase {
    Metadata,
    /// Member: waiting for the host to offer the file list (members never ask the swarm).
    WaitingForHost,
    Downloading,
    /// Playing while downloading.
    Streaming,
    NoPeers,
    /// 100% verified; downloading and sharing have stopped.
    Complete,
    Failed,
}

/// Torrent progress in member status reports: whole percent steps (permille rounded down to a
/// multiple of 10) so a download sends at most ~100 updates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct TorrentProgress {
    pub phase: TorrentPhase,
    pub permille: u16,
}

/// Why a participant cannot continue at the room position: the data for the room position plus
/// the read-ahead window is not on its disk yet (torrent streaming, ADR 0012). Sizes in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BufferWait {
    /// The room position the window starts at.
    pub at_ms: MediaMs,
    /// Bytes of the window still missing.
    pub missing: u64,
    /// How much of the window is already there (0..=1000).
    pub permille: u16,
}

/// Member -> host status report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberStatus {
    pub media_epoch: MediaEpoch,
    pub media: MediaStatus,
    /// Highest playback epoch the member has fully applied (seeked and loaded).
    pub ready_epoch: Epoch,
    /// Needs data before it can continue at the room position (window not on disk, or the
    /// player really stalled). NOT the torrent's overall progress (ADR 0012).
    pub buffering: bool,
    pub tracks: TrackSyncStatus,
    pub rtt_ms: Option<u32>,
    /// Torrent rooms only.
    pub torrent: Option<TorrentProgress>,
    /// Torrent rooms: the missing window while buffering (target and progress).
    pub wait: Option<BufferWait>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberInfo {
    pub id: MemberId,
    pub display_name: String,
    /// The main host.
    pub is_host: bool,
    /// A co-host: host powers except over the main host and other co-hosts (protocol 7,
    /// ADR 0017).
    pub cohost: bool,
    pub permissions: Permissions,
    pub media: MediaStatus,
    pub buffering: bool,
    pub tracks: TrackSyncStatus,
    pub chat_muted: bool,
    /// False while a dropped member's seat is kept (shown as reconnecting).
    pub connected: bool,
    /// Torrent rooms only.
    pub torrent: Option<TorrentProgress>,
    /// Torrent rooms: what a buffering member is waiting for.
    pub wait: Option<BufferWait>,
    /// Round-trip time between this member and the host (clock sync), as last reported.
    /// None for the host itself and until the first report.
    pub rtt_ms: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Moderation {
    Delete(ChatId),
    Clear,
    Mute(MemberId),
    Unmute(MemberId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatConfig {
    /// Global switch: when off, only the host can send (everyone still sees all messages).
    pub enabled: bool,
    /// 0 = off.
    pub slow_mode_secs: u16,
}

/// The chat state of ONE member, pushed by the host to that member on every change (mute,
/// unmute, chat on/off, slow mode) and carried in every join/reconnect snapshot. The member's
/// UI derives whether it can chat from this alone. The host is never muted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ChatState {
    pub config: ChatConfig,
    /// This member is muted by the host (keyed by identity; survives reconnects).
    pub muted: bool,
}

impl Default for ChatConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            slow_mode_secs: 0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NotReadyReason {
    MissingFile,
    Verifying,
    Downloading,
    /// Data for the room position is missing (with the target and progress when known).
    Buffering(Option<BufferWait>),
    Loading,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GateInfo {
    pub active: bool,
    pub waiting: Vec<(MemberId, NotReadyReason)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DenyReason {
    NoPermission,
    StaleMedia,
    Invalid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Notice {
    /// Your ChangeMedia request was replaced by a later one from `by`.
    MediaChangeSuperseded {
        request_id: u32,
        by: MemberId,
    },
    RequestDenied {
        reason: DenyReason,
    },
    MemberDeclinedMagnet {
        member: MemberId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatRejectReason {
    /// Chat is turned off for members (the host can still send).
    ChatDisabled,
    Muted,
    Empty,
    TooLong,
    RateLimited,
    SlowMode,
    Invalid,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMessage {
    pub id: ChatId,
    pub seq: u64,
    pub host_wall_ms: i64,
    pub sender: MemberId,
    pub display_name: String,
    pub media_epoch: MediaEpoch,
    /// Room media position when sent; None when no media.
    pub media_time_ms: Option<MediaMs>,
    pub text: String,
    /// Sender's client id, so the sender can reconcile its optimistic copy.
    pub client_id: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RejectReason {
    Version,
    Full,
    Locked,
    Banned,
    BadPassword,
    TooManyAttempts,
}

/// Late-joiner / reconnect snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    pub your_id: MemberId,
    pub host_identity: Identity,
    pub descriptor: Option<MediaDescriptor>,
    pub playback: RoomPlayback,
    pub tracks: TrackState,
    pub members: Vec<MemberInfo>,
    pub your_permissions: Permissions,
    pub chat: Vec<ChatMessage>,
    /// Your chat state (global switch, slow mode, whether you are muted).
    pub chat_state: ChatState,
    /// Members including the host this room admits (protocol 5).
    pub max_members: u8,
}

/// Everything that moves with the host role (spec section 9 "Host transfer").
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HostHandover {
    pub new_host: MemberId,
    pub new_host_identity: Identity,
    pub descriptor: Option<MediaDescriptor>,
    pub playback: RoomPlayback,
    pub tracks: TrackState,
    pub members: Vec<MemberInfo>,
    pub identities: Vec<(MemberId, Identity)>,
    pub default_permissions: Permissions,
    pub chat: Vec<ChatMessage>,
    pub chat_config: ChatConfig,
    pub chat_next_seq: u64,
    /// Muted identities (the mute list moves with the host role).
    pub muted: Vec<Identity>,
    pub bans: Vec<Identity>,
    pub locked: bool,
    pub next_external_id: u32,
    /// "Wait for everyone before playing" (protocol 4).
    pub wait_for_everyone: bool,
    /// The member limit (protocol 5).
    pub max_members: u8,
    /// Co-host identities, most senior first; the former main host is added first
    /// (protocol 7). A co-host that comes back with a fresh invite is a co-host again.
    pub cohosts: Vec<Identity>,
}

/// The room switches to new media (or to none). Everyone stops the old source completely.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaChange {
    pub descriptor: Option<MediaDescriptor>,
    pub playback: RoomPlayback,
    pub tracks: TrackState,
    pub requested_by: MemberId,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Command {
    Playback(RoomPlayback),
    /// Boxed: by far the largest command.
    MediaChange(Box<MediaChange>),
    Tracks(TrackState),
    Permissions {
        member: MemberId,
        permissions: Permissions,
    },
    Members(Vec<MemberInfo>),
    ChatModeration(Moderation),
    /// To one member: its chat state changed (sent on every mute/unmute/config change).
    ChatState(ChatState),
    ReadyGate(GateInfo),
    Notice(Notice),
    Kicked {
        banned: bool,
    },
    HostTransfer(Box<HostHandover>),
    RoomClosed,
    /// To everyone: the room's member limit changed (protocol 5).
    MemberLimit(u8),
    /// To everyone: the line of succession, first = takes over first (protocol 6, ADR 0017).
    /// Only the successors that keep standby links are listed, with the identity every member
    /// pins when it connects to them.
    Line(Vec<LineEntry>),
    /// To co-hosts only: the room settings their Host controls show (protocol 7). Sent on
    /// every change and when a member becomes a co-host.
    CoHostView(CoHostView),
    /// To the designated successor only (the lowest connected member id): what it needs to
    /// keep the room's rules if the host crashes. Sent again whenever it changes. ADR 0007.
    Succession(Box<SuccessionState>),
}

/// Room rules the designated successor keeps for a host crash (a host transfer carries the
/// full [`HostHandover`] instead).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SuccessionState {
    /// Every kept seat except the host's: member id, identity, name and custom permissions.
    pub seats: Vec<SuccessorSeat>,
    pub default_permissions: Permissions,
    pub muted: Vec<Identity>,
    pub bans: Vec<Identity>,
    pub locked: bool,
    /// "Wait for everyone before playing" (protocol 4).
    pub wait_for_everyone: bool,
    /// The member limit (protocol 5; 0 = unknown, the default applies).
    pub max_members: u8,
    /// Co-host identities, most senior first (protocol 7).
    pub cohosts: Vec<Identity>,
}

/// The room settings a co-host sees in its Host controls (the rest, the member limit and the
/// track delays, every member already has).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoHostView {
    pub default_permissions: Permissions,
    pub wait_for_everyone: bool,
    pub locked: bool,
}

/// What a co-host asks the main host to do (protocol 7, ADR 0017). The main host checks the
/// sender's identity against its co-host list and the target of every action: nothing here
/// may touch the main host or another co-host. Promoting, demoting, handing over the main
/// role and closing the room are not in this list at all.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum HostAction {
    SelectAudio(Selection),
    SelectSub(Selection),
    SetSubDelay(i32),
    SetAudioDelay(i32),
    SetPermissions {
        member: MemberId,
        permissions: Permissions,
    },
    SetDefaultPermissions(Permissions),
    ApplyPreset {
        preset: Preset,
        custom: Permissions,
    },
    Kick(MemberId),
    Ban(MemberId),
    Lock(bool),
    SetMaxMembers(u8),
    Moderate(Moderation),
    SetChatConfig(ChatConfig),
    SetWaitForEveryone(bool),
    ResumeWithoutWaiting,
    /// An external file the co-host picked: the main host asks for it (StageRequest), checks
    /// its blake3 and only then adds it to the room (the extra hop).
    StageExternal {
        kind: ExternalKind,
        display_name: String,
        format: String,
        size: u64,
        blake3: [u8; 32],
    },
    /// The co-host's .torrent metadata follows as StageChunks; the main host verifies it
    /// and serves it to everyone. Sent right before the matching ChangeMedia request.
    StageTorrentMeta {
        infohash: Infohash,
        total: u32,
    },
}

/// What a stage chunk belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum StageKey {
    External([u8; 32]),
    TorrentMeta(Infohash),
}

/// One successor in the line (see [`Command::Line`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineEntry {
    pub id: MemberId,
    pub identity: Identity,
    pub display_name: String,
}

/// A standby-link handshake step, relayed by the main host (ADR 0017). Mirrors the
/// signaling `SignalData` in a form postcard can encode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum StandbySignal {
    Offer(String),
    Answer(String),
    Candidate {
        candidate: String,
        mid: Option<String>,
        mline: Option<u16>,
    },
    End,
}

impl StandbySignal {
    pub fn validate(&self) -> Result<(), ProtocolError> {
        use crate::signaling::{MAX_CANDIDATE, MAX_SDP};
        match self {
            StandbySignal::Offer(s) | StandbySignal::Answer(s) => {
                if s.is_empty() {
                    return Err(ProtocolError::Limit("standby sdp"));
                }
                check_str(s, MAX_SDP, "standby sdp")
            }
            StandbySignal::Candidate { candidate, mid, .. } => {
                check_str(candidate, MAX_CANDIDATE, "standby candidate")?;
                check_str(mid.as_deref().unwrap_or(""), 64, "standby mid")
            }
            StandbySignal::End => Ok(()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SuccessorSeat {
    pub id: MemberId,
    pub identity: Identity,
    pub display_name: String,
    pub permissions: Permissions,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Message {
    // --- handshake (authentication details: Milestone 5) ---
    Hello {
        protocol: u16,
        display_name: String,
        identity: Identity,
    },
    Welcome(Box<Snapshot>),
    Reject {
        reason: RejectReason,
    },
    Bye,
    // --- clock sync and liveness (unreliable channel) ---
    TimePing {
        id: u32,
        t0_us: i64,
    },
    TimePong {
        id: u32,
        t0_us: i64,
        t1_host_us: HostMicros,
        t2_host_us: HostMicros,
    },
    Heartbeat {
        playback: RoomPlayback,
        host_now_us: HostMicros,
        /// The host's media duration once known: lets a member that has not opened the file yet
        /// map the room position to bytes (torrent read window, ADR 0012).
        duration_ms: Option<u64>,
    },
    // --- member -> host ---
    Request(Request),
    Status(MemberStatus),
    ChatSend {
        client_id: u32,
        text: String,
        claimed_media_ms: Option<MediaMs>,
    },
    // --- host -> members ---
    Command(Command),
    Chat(ChatMessage),
    ChatRejected {
        client_id: u32,
        reason: ChatRejectReason,
    },
    // --- external subtitle/audio transfer (manifest entries ONLY) ---
    FileRequest {
        external_id: ExternalId,
        offset: u64,
    },
    FileChunk {
        external_id: ExternalId,
        offset: u64,
        data: Vec<u8>,
    },
    /// Member already holds an identical file (blake3 match); host skips the transfer.
    FileHave {
        external_id: ExternalId,
    },
    /// Member cancels/declines their own download.
    FileCancel {
        external_id: ExternalId,
    },
    /// Host -> member: this file will not be sent to you (the host chose not to send large
    /// files to members whose connection goes through the relay). The member stops waiting.
    FileWithheld {
        external_id: ExternalId,
    },
    // --- torrent METADATA (never media): the room's announced torrent only ---
    /// Host -> member: a chunk of the room torrent's metadata (.torrent bytes; the member checks
    /// that its info dictionary hashes to `infohash`). `host_port` is the host's torrent engine
    /// port (a local peer for members on the same machine).
    TorrentMeta {
        infohash: Infohash,
        total: u32,
        offset: u32,
        host_port: u16,
        data: Vec<u8>,
    },
    /// Member -> host: send the metadata of the room's announced torrent.
    TorrentMetaRequest {
        infohash: Infohash,
    },
    // --- succession without a server (ADR 0017) ---
    /// A standby-link handshake step relayed by the main host. Member -> host: `peer` is the
    /// other end. Host -> member: `peer` is the sender (set by the host, never taken from the
    /// sender), and only pairs in the line of succession are relayed.
    Standby {
        peer: MemberId,
        signal: StandbySignal,
    },
    /// Successor -> member on an authenticated standby link: the main host is gone (or handed
    /// over to us); the room continues with us under `term`.
    Takeover {
        term: u64,
        /// The successor's signature over the room and `term` (see `Fenced`).
        proof: Vec<u8>,
    },
    /// Member -> successor: accepted (the successor then welcomes us as usual) or refused
    /// (our link to the main host is fine).
    TakeoverAnswer {
        term: u64,
        accepted: bool,
    },
    /// To a host that is no longer the main host: the room continues under `term` with
    /// `host`. The receiver steps down for good, but only for a valid `proof`: the new
    /// host's signature over the room and `term`, from an identity the receiver itself
    /// announced as a successor (a member cannot end the room by claiming it moved).
    Fenced {
        term: u64,
        host: String,
        identity: Identity,
        proof: Vec<u8>,
    },
    // --- co-hosts (protocol 7, ADR 0017) ---
    /// Co-host -> main host.
    HostAction(HostAction),
    /// Main host -> co-host: send the staged external file from `offset`.
    StageRequest {
        blake3: [u8; 32],
        offset: u64,
    },
    /// Co-host -> main host: a chunk of a staged external file or of .torrent metadata.
    StageChunk {
        key: StageKey,
        offset: u64,
        data: Vec<u8>,
    },
}

/// Data-channel kind a message travels on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channel {
    Reliable,
    Unreliable,
}

/// Outbound priority class (control/chat/heartbeat before file chunks).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    Control = 0,
    Chat = 1,
    Heartbeat = 2,
    Bulk = 3,
}

/// Field-free mirror of [`Message`] for enumeration tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MessageKind {
    Hello,
    Welcome,
    Reject,
    Bye,
    TimePing,
    TimePong,
    Heartbeat,
    Request,
    Status,
    ChatSend,
    Command,
    Chat,
    ChatRejected,
    FileRequest,
    FileChunk,
    FileHave,
    FileCancel,
    FileWithheld,
    TorrentMeta,
    TorrentMetaRequest,
    Standby,
    Takeover,
    TakeoverAnswer,
    Fenced,
    HostAction,
    StageRequest,
    StageChunk,
}

impl MessageKind {
    pub const ALL: [MessageKind; 27] = [
        MessageKind::Hello,
        MessageKind::Welcome,
        MessageKind::Reject,
        MessageKind::Bye,
        MessageKind::TimePing,
        MessageKind::TimePong,
        MessageKind::Heartbeat,
        MessageKind::Request,
        MessageKind::Status,
        MessageKind::ChatSend,
        MessageKind::Command,
        MessageKind::Chat,
        MessageKind::ChatRejected,
        MessageKind::FileRequest,
        MessageKind::FileChunk,
        MessageKind::FileHave,
        MessageKind::FileCancel,
        MessageKind::FileWithheld,
        MessageKind::TorrentMeta,
        MessageKind::TorrentMetaRequest,
        MessageKind::Standby,
        MessageKind::Takeover,
        MessageKind::TakeoverAnswer,
        MessageKind::Fenced,
        MessageKind::HostAction,
        MessageKind::StageRequest,
        MessageKind::StageChunk,
    ];

    /// Whether this kind carries an opaque byte payload. Exhaustive on purpose: adding a message
    /// type forces a decision here, and the no-media test allows exactly one such kind
    /// (`FileChunk`, which only ever refers to a manifest ExternalId).
    pub fn carries_bulk_bytes(self) -> bool {
        match self {
            // External files (manifest only) and torrent METADATA (announced infohash only,
            // capped): never main media.
            // Co-host staging: an external file or .torrent metadata on its way to the main
            // host, which checks it before anyone else gets it.
            MessageKind::FileChunk | MessageKind::TorrentMeta | MessageKind::StageChunk => true,
            MessageKind::Hello
            | MessageKind::Welcome
            | MessageKind::Reject
            | MessageKind::Bye
            | MessageKind::TimePing
            | MessageKind::TimePong
            | MessageKind::Heartbeat
            | MessageKind::Request
            | MessageKind::Status
            | MessageKind::ChatSend
            | MessageKind::Command
            | MessageKind::Chat
            | MessageKind::ChatRejected
            | MessageKind::FileRequest
            | MessageKind::FileHave
            | MessageKind::FileCancel
            | MessageKind::FileWithheld
            | MessageKind::TorrentMetaRequest
            | MessageKind::Standby
            | MessageKind::Takeover
            | MessageKind::TakeoverAnswer
            | MessageKind::Fenced
            | MessageKind::HostAction
            | MessageKind::StageRequest => false,
        }
    }
}

fn check_str(s: &str, max: usize, what: &'static str) -> Result<(), ProtocolError> {
    if s.len() > max {
        Err(ProtocolError::Limit(what))
    } else {
        Ok(())
    }
}

fn check_chat_message(m: &ChatMessage) -> Result<(), ProtocolError> {
    check_str(&m.display_name, MAX_NAME_BYTES, "chat display name")?;
    check_str(&m.text, MAX_CHAT_BYTES, "chat text")
}

fn check_members(v: &[MemberInfo]) -> Result<(), ProtocolError> {
    if v.len() > MAX_MEMBERS {
        return Err(ProtocolError::Limit("member list"));
    }
    v.iter()
        .try_for_each(|m| check_str(&m.display_name, MAX_NAME_BYTES, "member name"))
}

impl Message {
    pub fn kind(&self) -> MessageKind {
        match self {
            Message::Hello { .. } => MessageKind::Hello,
            Message::Welcome(_) => MessageKind::Welcome,
            Message::Reject { .. } => MessageKind::Reject,
            Message::Bye => MessageKind::Bye,
            Message::TimePing { .. } => MessageKind::TimePing,
            Message::TimePong { .. } => MessageKind::TimePong,
            Message::Heartbeat { .. } => MessageKind::Heartbeat,
            Message::Request(_) => MessageKind::Request,
            Message::Status(_) => MessageKind::Status,
            Message::ChatSend { .. } => MessageKind::ChatSend,
            Message::Command(_) => MessageKind::Command,
            Message::Chat(_) => MessageKind::Chat,
            Message::ChatRejected { .. } => MessageKind::ChatRejected,
            Message::FileRequest { .. } => MessageKind::FileRequest,
            Message::FileChunk { .. } => MessageKind::FileChunk,
            Message::FileHave { .. } => MessageKind::FileHave,
            Message::FileCancel { .. } => MessageKind::FileCancel,
            Message::FileWithheld { .. } => MessageKind::FileWithheld,
            Message::TorrentMeta { .. } => MessageKind::TorrentMeta,
            Message::TorrentMetaRequest { .. } => MessageKind::TorrentMetaRequest,
            Message::Standby { .. } => MessageKind::Standby,
            Message::Takeover { .. } => MessageKind::Takeover,
            Message::TakeoverAnswer { .. } => MessageKind::TakeoverAnswer,
            Message::Fenced { .. } => MessageKind::Fenced,
            Message::HostAction(_) => MessageKind::HostAction,
            Message::StageRequest { .. } => MessageKind::StageRequest,
            Message::StageChunk { .. } => MessageKind::StageChunk,
        }
    }

    pub fn channel(&self) -> Channel {
        match self.kind() {
            MessageKind::TimePing | MessageKind::TimePong | MessageKind::Heartbeat => {
                Channel::Unreliable
            }
            _ => Channel::Reliable,
        }
    }

    pub fn priority(&self) -> Priority {
        match self.kind() {
            MessageKind::FileChunk | MessageKind::TorrentMeta | MessageKind::StageChunk => {
                Priority::Bulk
            }
            MessageKind::TimePing | MessageKind::TimePong | MessageKind::Heartbeat => {
                Priority::Heartbeat
            }
            MessageKind::Chat | MessageKind::ChatSend | MessageKind::ChatRejected => Priority::Chat,
            _ => Priority::Control,
        }
    }

    /// Size limits on every field (untrusted input).
    pub fn validate(&self) -> Result<(), ProtocolError> {
        match self {
            Message::Hello { display_name, .. } => {
                check_str(display_name, MAX_NAME_BYTES, "hello name")
            }
            Message::Welcome(s) => {
                if let Some(d) = &s.descriptor {
                    d.validate()?;
                }
                s.tracks.validate()?;
                check_members(&s.members)?;
                if s.chat.len() > SNAPSHOT_CHAT {
                    return Err(ProtocolError::Limit("snapshot chat"));
                }
                s.chat.iter().try_for_each(check_chat_message)
            }
            Message::Request(Request::ChangeMedia { descriptor, .. }) => descriptor.validate(),
            Message::Request(_) => Ok(()),
            Message::ChatSend { text, .. } => check_str(text, MAX_CHAT_BYTES, "chat text"),
            Message::Chat(m) => check_chat_message(m),
            Message::FileChunk { data, .. } => {
                if data.len() > CHUNK_BYTES || data.is_empty() {
                    Err(ProtocolError::Limit("chunk size"))
                } else {
                    Ok(())
                }
            }
            Message::TorrentMeta {
                total,
                offset,
                data,
                ..
            } => {
                let end = (*offset as usize).checked_add(data.len());
                if data.len() > CHUNK_BYTES
                    || data.is_empty()
                    || *total as usize > MAX_TORRENT_META_BYTES
                    || end.is_none_or(|e| e > *total as usize)
                {
                    Err(ProtocolError::Limit("torrent metadata chunk"))
                } else {
                    Ok(())
                }
            }
            Message::Standby { signal, .. } => signal.validate(),
            Message::Fenced { host, proof, .. } => {
                if proof.len() != 64 {
                    return Err(ProtocolError::Limit("fencing proof"));
                }
                check_str(host, MAX_NAME_BYTES, "fenced host name")
            }
            Message::StageChunk { data, .. } => {
                if data.len() > CHUNK_BYTES || data.is_empty() {
                    Err(ProtocolError::Limit("stage chunk size"))
                } else {
                    Ok(())
                }
            }
            Message::HostAction(a) => match a {
                HostAction::SelectAudio(Selection::Track(r))
                | HostAction::SelectSub(Selection::Track(r)) => r.validate(),
                HostAction::SetSubDelay(ms) | HostAction::SetAudioDelay(ms)
                    if ms.abs() > MAX_DELAY_MS =>
                {
                    Err(ProtocolError::Limit("delay"))
                }
                HostAction::StageExternal {
                    kind,
                    display_name,
                    format,
                    size,
                    blake3,
                } => ExternalEntry {
                    external_id: ExternalId(0),
                    kind: *kind,
                    display_name: display_name.clone(),
                    format: format.clone(),
                    size: *size,
                    blake3: *blake3,
                    added_at_epoch: TrackEpoch(0),
                }
                .validate(),
                HostAction::StageTorrentMeta { total, .. }
                    if *total == 0 || *total as usize > MAX_TORRENT_META_BYTES =>
                {
                    Err(ProtocolError::Limit("staged metadata size"))
                }
                _ => Ok(()),
            },
            Message::Takeover { proof, .. } => {
                if proof.len() != 64 {
                    Err(ProtocolError::Limit("takeover proof"))
                } else {
                    Ok(())
                }
            }
            Message::Command(c) => match c {
                Command::MediaChange(mc) => {
                    let MediaChange {
                        descriptor, tracks, ..
                    } = mc.as_ref();
                    if let Some(d) = descriptor {
                        d.validate()?;
                    }
                    tracks.validate()
                }
                Command::Tracks(t) => t.validate(),
                Command::Members(m) => check_members(m),
                Command::ReadyGate(g) => {
                    if g.waiting.len() > MAX_MEMBERS {
                        Err(ProtocolError::Limit("gate list"))
                    } else {
                        Ok(())
                    }
                }
                Command::Line(v) => {
                    if v.len() > MAX_MEMBERS {
                        return Err(ProtocolError::Limit("succession line"));
                    }
                    v.iter().try_for_each(|e| {
                        check_str(&e.display_name, MAX_NAME_BYTES, "successor name")
                    })
                }
                Command::HostTransfer(h) => {
                    if let Some(d) = &h.descriptor {
                        d.validate()?;
                    }
                    h.tracks.validate()?;
                    check_members(&h.members)?;
                    if h.chat.len() > HISTORY_CHAT
                        || h.bans.len() > 1024
                        || h.identities.len() > MAX_MEMBERS
                    {
                        return Err(ProtocolError::Limit("handover"));
                    }
                    h.chat.iter().try_for_each(check_chat_message)
                }
                _ => Ok(()),
            },
            _ => Ok(()),
        }
    }
}
