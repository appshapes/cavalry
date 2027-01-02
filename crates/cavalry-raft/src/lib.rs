#![doc = include_str!("../README.md")]
#![deny(missing_docs, rustdoc::broken_intra_doc_links)]

pub mod consensus;
pub mod memory;
pub mod module;
pub mod sessions;
mod snapshot;
pub mod timers;
mod toggle;

pub use consensus::{
    Clock, Consensus, Counts, ElectionCause, ElectionState, Io, Log, MembersRefused, NO_SESSION,
    Refused, ReplayStopped, Role,
};
#[doc(hidden)]
pub use consensus::{Head, PARTS};
pub use module::{ConsensusModule, ListedFound, MAX_PAYLOAD_LENGTH, RaftError, SNAPSHOT_INTERVAL};
pub use sessions::{Ingress, Leadership, OpenSession, SessionCounts, SessionIo, Sessions};
pub use snapshot::{LOG_SYNC_WAIT, SNAPSHOT_TIMEOUT, ServiceSnapshotCounts, SnapshotCounts};
pub use timers::{MemberTimers, Scheduled, TimerCounts};
