#![doc = include_str!("../README.md")]
#![deny(missing_docs, rustdoc::broken_intra_doc_links)]

pub use cavalry_client::{
    ASSEMBLY_MEMORY, Action, ArmedRecording, AssemblyFault, BufferClaim, Cavalry, ClientError,
    Closed, ClusterError, ClusterService, ClusterSession, Committed, CommittedLog, Counter,
    DataFrameHeader, Entry, FOLLOW_LENGTH, Fault, Flags, FragmentAssembler, FrameType, Image,
    LOG_REPLAY_STREAM_ID, MAX_IMAGES, NULL_LENGTH, NULL_POSITION, Offer, Positions, Publication,
    Recording, Replay, ReplayStopReason, Replies, Reply, ReplyHeader, Restored,
    SERVICE_LOG_STREAM_ID, SnapshotCause, Subscription, TimersFull,
};
pub use cavalry_driver::{
    Driver, DriverError, DriverThread, IdleStrategy, Idler, ThreadStart, spec,
};
pub use cavalry_log::index;

/// A cluster member: `cavalry-raft`, whose `ConsensusModule` replicates the cluster's
/// log across drivers and commits it at a quorum, a client of the driver beside it
/// (ADR 0063). `cavalry run` starts one when `cluster.members` and `cluster.member.id`
/// are set.
pub use cavalry_raft as cluster;

#[cfg(feature = "cli")]
pub use cavalry_control::{config, doctor};
