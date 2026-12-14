//! SyncWatch wire protocol (spec sections 6, 8, 9, 11). Pure: no I/O.
//!
//! Every frame is an [`Envelope`] `{ version, message }` encoded with postcard. Decoding checks
//! the frame size first, then the protocol version, then [`Message::validate`] (string, list and
//! chunk size limits). The only message type that carries bulk bytes is
//! [`Message::FileChunk`], and it always names a manifest `ExternalId`. The main media is never
//! transmitted; see [`MessageKind::carries_bulk_bytes`] and its exhaustive test.

pub mod auth;
pub mod ids;
pub mod limits;
pub mod magnet;
pub mod media;
pub mod messages;
pub mod permissions;
pub mod signaling;
pub mod tracks;

pub use ids::*;
pub use media::*;
pub use messages::*;
pub use permissions::*;
pub use tracks::*;

use serde::{Deserialize, Serialize};

/// Bumped on any incompatible change. A room frame with another version cannot be decoded;
/// the session ends such a join with the reason "version" (crates/net, session tests
/// `an_older_member_is_told_the_versions_differ`, `a_member_of_another_version_than_the_host_is_told_so`).
/// 4 (Milestone 9): "wait for everyone" moves with the host role (HostHandover, SuccessionState).
/// 5 (Milestone 9): the member limit (2 to 16).
/// 6: succession without a server: the term in every envelope, the line, standby links,
/// takeover and fencing (ADR 0017).
/// 7: co-hosts: host actions through the main host, staged files and metadata (ADR 0017).
pub const PROTOCOL_VERSION: u16 = 7;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub version: u16,
    /// The succession term (fencing token, ADR 0017) of the room as the sender knows it: 0 for
    /// the room's first host, one more for every takeover. A host that sees a newer term is
    /// stale and steps down; a member answers an older host term with [`Message::Fenced`].
    pub term: u64,
    pub message: Message,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ProtocolError {
    #[error("frame too large ({0} bytes)")]
    FrameTooLarge(usize),
    #[error("malformed frame")]
    Malformed,
    #[error("unsupported protocol version {0}")]
    Version(u16),
    #[error("field out of limits: {0}")]
    Limit(&'static str),
}

/// Encodes a message into a frame (term 0).
pub fn encode(message: &Message) -> Result<Vec<u8>, ProtocolError> {
    encode_term(0, message)
}

/// Encodes a message into a frame carrying the sender's succession term.
pub fn encode_term(term: u64, message: &Message) -> Result<Vec<u8>, ProtocolError> {
    message.validate()?;
    let env = Envelope {
        version: PROTOCOL_VERSION,
        term,
        message: message.clone(),
    };
    let bytes = postcard::to_allocvec(&env).map_err(|_| ProtocolError::Malformed)?;
    if bytes.len() > limits::MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge(bytes.len()));
    }
    Ok(bytes)
}

/// Decodes and validates a frame received from the network (untrusted input).
pub fn decode(frame: &[u8]) -> Result<Message, ProtocolError> {
    decode_term(frame).map(|(_, m)| m)
}

/// Decodes and validates a frame, with the sender's succession term. The version is read on
/// its own first, so a frame of another version is reported as such (whatever its layout).
pub fn decode_term(frame: &[u8]) -> Result<(u64, Message), ProtocolError> {
    if frame.len() > limits::MAX_FRAME_BYTES {
        return Err(ProtocolError::FrameTooLarge(frame.len()));
    }
    let (version, _) =
        postcard::take_from_bytes::<u16>(frame).map_err(|_| ProtocolError::Malformed)?;
    if version != PROTOCOL_VERSION {
        return Err(ProtocolError::Version(version));
    }
    let env: Envelope = postcard::from_bytes(frame).map_err(|_| ProtocolError::Malformed)?;
    env.message.validate()?;
    Ok((env.term, env.message))
}
