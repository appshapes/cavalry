//! The one way a client opens a file of the driver directory by its name after it has
//! attached (`spec/client-protocol.md`, "The driver directory"; ADR 0186).
//!
//! A path names the file of whichever driver holds the directory when it is opened,
//! and registration ids begin again with each driver. A client that is stopped between
//! the event that names a log and its open of that log, while its driver crashes and
//! another starts in its place and gives the same id to another stream's log, opens
//! that other log, and would write into it or read it as its own.
//!
//! So every such open is followed by a look, through the handle on `clients/` the
//! client opened before its attach, for the client's own lock file
//! ([`cavalry_shm::client_lock::ClientsDir::holds`]). A driver that starts removes
//! `clients/` with everything the last one left before it creates anything, so while
//! the file is found there, nothing that was opened before the look can be a later
//! driver's. Nothing opened reaches the caller before the look has passed: [`open`]
//! takes the open as a closure and returns its value only after the look. When the
//! file is not found, the client is closed with `client-timeout`: either the driver
//! timed it out, or a later driver has started in the directory, and in both cases it
//! is no longer a client of a driver that runs.

use crate::conductor::Shared;
use crate::error::Closed;

/// Runs `open`, a file of the driver directory opened by its name, then looks for this
/// client's lock file through its handle, and returns what `open` returned only when
/// the look passed. An open that failed is looked after too, so that a log the next
/// driver removed is reported as the close it is. When the look fails the client is
/// closed, and the error is why it is closed: its first reason, which is
/// `client-timeout` unless the client was closed already.
pub(crate) fn open<T, E: From<Closed>>(
    shared: &Shared,
    open: impl FnOnce() -> Result<T, E>,
) -> Result<T, E> {
    let opened = open();
    shared.attached().map_err(E::from)?;
    opened
}
