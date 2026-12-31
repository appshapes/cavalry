#![doc = include_str!("../README.md")]
#![deny(missing_docs, rustdoc::broken_intra_doc_links)]

mod by_name;
mod client;
mod cluster;
mod committed_log;
mod conductor;
mod counter;
mod error;
mod fragment_assembler;
mod owned;
mod publication;
mod recording;
mod replay;
mod response;
mod service;
mod subscription;
mod watch;

pub use cavalry_proto::client_protocol::{
    FOLLOW_LENGTH, NULL_LENGTH, NULL_POSITION, ReplayStopReason,
};
pub use cavalry_proto::cluster::TimersFull;
pub use cavalry_proto::cluster::{LOG_REPLAY_STREAM_ID, SERVICE_LOG_STREAM_ID};
pub use cavalry_proto::frame::{DataFrameHeader, Flags, FrameType};
pub use cavalry_shm::log::{Action, BufferClaim, Positions};
pub use client::{Cavalry, DIR_ENV};
pub use cluster::{ClusterError, ClusterSession, ReplyHeader, SnapshotCause};
pub use committed_log::CommittedLog;
pub use counter::Counter;
pub use error::{ClientError, Closed};
pub use fragment_assembler::{ASSEMBLY_MEMORY, AssemblyFault, FragmentAssembler};
pub use publication::{Offer, Publication};
pub use recording::{ArmedRecording, Recording};
pub use replay::Replay;
pub use service::{ClusterService, Committed, Entry, Replies, Reply, Restored};
pub use subscription::{Fault, Image, MAX_IMAGES, Subscription};
