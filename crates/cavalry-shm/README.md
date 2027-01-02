# cavalry-shm

Memory-mapped log buffers, ring buffers and the counters file. Data plane, and one of
the two crates where `unsafe` is permitted.

## What this does

- Maps the log buffers that clients and the driver share: a stream's log is three
  fixed-size terms and a metadata page, and a position is a byte offset into the stream
  that increases across terms. `LogBuffers` creates and opens one, a `TermAppender`
  claims a frame in place and commits it with one release store, a `TermReader` reads
  committed frames where its position says, to the end of what is committed or, with
  `bounded_poll`, no further than a limit position
  ([ADR 0066](../../docs/decisions/0066-feed-the-committed-log-to-a-service-through-a-replay-of-the-members-recording.md)),
  or, with `controlled_poll`, no further than a frame its handler does not take, which
  stays at the reader's position for the next read
  ([ADR 0114](../../docs/decisions/0114-give-a-subscription-a-controlled-poll-whose-handler-can-leave-a-fragment-unread.md)),
  or scans a `Block` of them with their
  headers for the recorder to write in one go
  ([ADR 0025](../../docs/decisions/0025-record-a-stream-in-the-driver.md)) or, from any
  position with `block_from`, for the driver's sender to put a burst or a retransmit on
  the wire ([ADR 0041](../../docs/decisions/0041-send-from-a-sender-thread-through-nix.md)), a
  `TermWriter` puts a recording's frames back into a replay's log, created at the
  recording's position with `LogBuffers::create_at`, by the claim protocol
  ([ADR 0030](../../docs/decisions/0030-replay-a-recording-into-a-subscription.md)),
  and the driver's duties, the limit, cleaning, unblocking and end of stream, are
  methods on the log ([`spec/log-buffer.md`](../../spec/log-buffer.md)).
- Reads no frame of a term that is not its position's: a reader that the driver stopped
  counting, because its process was stopped, finds a later term in its partition, and each
  read ends there with the reason `term`, or with `overwritten` when that happened while
  its handler ran ([ADR
  0232](../../docs/decisions/0232-hand-a-reader-no-message-of-a-term-that-is-not-its-positions.md)).
- Writes an image, a log of type 2, for the driver's receiver: `ImageWriter::insert`
  puts a frame from the wire at its term offset, the first eight bytes last with a
  release store and only where the frame length is 0, so a duplicate changes nothing and
  a subscriber's reader stops at a gap until it is filled, and a padding frame, which
  crosses the wire as its 32-byte header alone, as that header and nothing after it
  ([`spec/log-buffer.md`](../../spec/log-buffer.md), version 1, "The receiver"; ADR
  0040; ADR 0045); `ImageWriter::scan` reads the frame length words from a position to the
  high-water mark, bounded in bytes per call, for the end of the contiguous frames from
  it, the image's rebuild position when the scan starts at that, and the next frame
  after a gap, which is what the receiver's NAK names; a call that continues a scan the
  bound ended inside a gap extends the gap and moves no rebuild position
  ([ADR 0042](../../docs/decisions/0042-rebuild-an-image-on-a-receiver-thread.md)).
  An image lives under `images/`, and a reader of version 1 reads a version 0 log as one
  whose receiver window length is 0.
- Pre-touches every mapping it makes: in `create` and `open`, every page of a log buffer,
  the counters file, the command ring and the broadcast buffer is made resident before
  the mapping is handed out, with Linux's populate advice where the kernel has it and one
  read per page elsewhere, so the data plane never takes a page fault and two mappings
  never race on a fresh page
  ([ADR 0027](../../docs/decisions/0027-pre-touch-shared-mappings-at-map-time.md)).
- Gives a new file its room before it maps it, on Linux: `create` asks the filesystem
  for the room of the whole file, and a tmpfs first for how much it has free, so a
  directory that cannot hold the file fails there, by name. On a tmpfs, which the
  default driver directory is on wherever `/dev/shm` exists, that is so with the
  kernel's populate advice and without it, and never a bus error at the touch of a
  page
  ([ADR 0175](../../docs/decisions/0175-give-a-new-shared-file-its-room-before-it-is-mapped.md)).
  A log buffer that fails there leaves no file behind
  ([ADR 0172](../../docs/decisions/0172-remove-the-file-of-a-log-that-could-not-be-created.md)).
- Carries the control plane's two queues between the processes on a host: the command
  ring, through which every client sends the driver its commands, with a `Producer` per
  client thread and the driver's one `Consumer`, which only the ring's creator hands
  out, clears what it read and unblocks a claim a dead client left once the head has
  stood still for the unblock timeout; and the broadcast buffer, through which the driver sends
  every client its events, with the driver's one `Transmitter`, which never waits, and a
  `Receiver` per client, which is told `lapped` when it fell a ring behind
  ([`spec/command-ring.md`](../../spec/command-ring.md),
  [`spec/broadcast-buffer.md`](../../spec/broadcast-buffer.md)). Both are lock-free,
  with 64-byte alignment on shared state and a 128-byte slot of its own for every field
  one party writes and another reads in its hot loop, such as a counter's value
  ([ADR 0011](../../docs/decisions/0011-pad-peer-shared-fields-to-128-bytes.md)).
- Carries items between two threads of one process: `spsc::queue(capacity)` is a
  bounded queue with one `Producer` and one `Consumer`, no lock and no allocation after
  construction, whose `offer` returns the item when the queue is full and whose `poll`
  returns `None` when it is empty. The client's conductor hands the user's thread its
  images through one, and gets the mappings back through another
  ([ADR 0021](../../docs/decisions/0021-shape-the-client-api-with-a-conductor-thread-and-no-lock.md)). The
  MPSC queue between the driver's own threads comes with the sender and receiver.
- Owns the counters file, the shared-memory file where the driver publishes every
  counter. It is the primary instrument: cheaper than a log line, and it survives a
  crash. `CountersFile` creates it and allocates counters, a `Counter` moves a value
  with one relaxed add, and `CountersReader` reads it after the checks of
  [`spec/counters-file.md`](../../spec/counters-file.md); its `value` handle resolves
  one counter's slot once, so a publisher's hot loop reads its limit with one acquire
  load and no check. `CountersWriter` is a client's writable view: the owner's `Counter`
  handle on the `subscription.position` the driver allocated for it, and nothing that
  allocates or frees a record.
- Reads the two clocks a process has: `clock::epoch_time`, the host's wall clock, for
  what another process or a later run reads, the consumer heartbeat and every
  timestamp; and `clock::nano_time`, which never goes back and which a step of the
  host's clock does not move, for every interval a process measures by itself. A
  freed counter's reclaim deadline is a reading of the nano clock
  ([ADR 0109](../../docs/decisions/0109-measure-every-interval-on-a-nano-clock-and-keep-the-epoch-clock-for-what-another-process-reads.md)).
- Keeps every shared layout `#[repr(C)]` with a version in its header. Atomics use
  `Acquire` for loads that gate reads of other memory and `Release` for stores that
  publish it.
- Gives a counter's value slot a release word, by which a writer in a client says
  that it has made its last store, and lets the driver hold a freed record until
  that word is stored: `Counter::release` and `CountersWriter::release` store it,
  and `CountersFile::hold`, `released` and `let_go` are the driver's side. A record
  that is held is no counter to a reader and is not allocated again, whatever the
  clock reads. The counters file is at version 1 for it, and a reader of either
  version refuses the other's file with a message that says which side is the older
  (`spec/counters-file.md`, "Metadata record" and "Value slot"; ADR 0179).
- Makes a client's lock file through a handle on `clients/` of the driver's
  directory, `client_lock::ClientsDir`, and never by a path: no file is made in a
  directory that has been removed, so a client of the driver before a restart makes
  none in the directory of the driver that started. `share` on the command ring and
  on a counters writer gives a second handle on one mapping, where a second open by
  name could map another driver's file (`spec/client-protocol.md`, "The driver
  directory" and "The records a client writes"; ADR 0179).

## What it must never do

- Carry an `unsafe` block without a `// SAFETY:` comment naming the invariant and where
  it is established. New `unsafe` needs a `loom` test in the same commit, and the crate
  passes `loom` and Miri as a release gate.
- Change a shared layout without bumping its version. Another process may be mapping the
  old one.
- Grow. Every buffer, queue and map has a capacity fixed at startup and a documented
  behaviour when full (invariant 3). Back-pressure is returned to the caller, never
  absorbed.
- Allocate, lock, make a syscall, await or panic per message (invariant 2). A page fault
  is a kernel entry too, so no mapping leaves `create` or `open` with a page that is not
  resident.
- Trust a field another process wrote. A reader checks every field against the bound
  the spec names before using it, and a check that fails is an error with a name,
  never "no data".

## Example

The driver creates a log, a publisher claims a frame in place and commits it, a
subscriber reads it back, and a claim at the limit is refused by name. This is the
crate's doctest.

```rust
use cavalry_shm::log::{HeaderFields, LogBuffers, LogType};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The driver's directory. A log lives at publications/<correlation id>.logbuffer.
    let dir = std::env::temp_dir().join(format!("cavalry-shm-readme-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;

    // The driver creates the log of publication 7, session 1 on stream 1001: 64 KiB terms,
    // frames of at most 1408 bytes, a window of half a term; then a subscriber connects.
    let fields = HeaderFields::new(LogType::Exclusive, 7, 0, 65_536, 1408, 32_768, 1, 1001)?;
    let log = LogBuffers::create(&dir, &fields)?;
    log.set_connected(true)?;

    // The publisher claims a frame in place, writes the body and commits with one release
    // store, while its position is below the limit the driver maintains in a counter.
    let publisher = LogBuffers::open(&dir, 7, true)?;
    let mut appender = publisher.appender()?;
    let limit = i64::from(fields.publication_window_length());
    let mut claim = appender.try_claim(8, limit)?;
    claim.body().copy_from_slice(b"cavalry!");
    assert_eq!(claim.commit(), 64); // a 40-byte frame, aligned to 32

    // The subscriber maps the log read-only and reads the frame where its position says,
    // checked as spec/frame.md says before the body is handed over.
    let subscriber = LogBuffers::open(&dir, 7, false)?;
    let mut reader = subscriber.reader(0)?;
    let poll = reader.poll(16, |body, header| {
        assert_eq!(body, b"cavalry!");
        assert_eq!(header.stream_id(), 1001);
    })?;
    assert_eq!((poll.fragments, poll.position), (1, 64));

    // At the limit the claim is refused by name and nothing is written; the driver raises
    // the limit as the slowest subscriber advances.
    let refused = appender.try_claim(8, 64).unwrap_err();
    println!("{refused}");

    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
```

Running it prints one line, the refusal with its reason, what to do and the docs
anchor:

```text
claim refused (back-pressured): the slowest subscriber is a window behind; try again later, and read subscription.position to find it; see https://appshapes.github.io/cavalry/0.1.0/reference/log-buffer.html#claim-commit-and-abort
```

The counters file has its own example, the doctest of the `counters` module.

## What to read next

- [`spec/log-buffer.md`](../../spec/log-buffer.md): the layout, who writes and who reads
  every field, the claim, commit, abort and rotation protocols, the reader, the driver's
  duties and the checks a reader runs, in order. The book shows the same page as
  [`docs/reference/log-buffer.md`](../../docs/reference/log-buffer.md).
  [ADR 0013](../../docs/decisions/0013-lay-out-the-log-buffer.md) is why the layout is
  this one and why positions are counters.
  [`spec/vectors/log-buffer.json`](../../spec/vectors/log-buffer.json) runs in
  `tests/log_buffer_conformance.rs` on every `just test`; `tests/log_buffer.rs` is the
  file on disk, the full term first.
- [`spec/command-ring.md`](../../spec/command-ring.md) and
  [`spec/broadcast-buffer.md`](../../spec/broadcast-buffer.md): the two control-plane
  queues, who writes and who reads every field, the claim, read, unblock, transmit and
  receive protocols, what a full ring and a lapped receiver do, and the checks a reader
  runs, in order; the book shows them as
  [`docs/reference/command-ring.md`](../../docs/reference/command-ring.md) and
  [`docs/reference/broadcast-buffer.md`](../../docs/reference/broadcast-buffer.md).
  [ADR 0014](../../docs/decisions/0014-lay-out-the-command-ring-and-broadcast-buffer.md)
  is why the two are laid out this way behind a Cavalry header. Their
  vectors run in `tests/command_ring_conformance.rs` and
  `tests/broadcast_buffer_conformance.rs` on every `just test`; `tests/command_ring.rs`
  and `tests/broadcast_buffer.rs` are the files on disk, the full ring and the lapped
  receiver first; each module's docs carry its example as a doctest.
- [`spec/counters-file.md`](../../spec/counters-file.md): the layout, who writes and
  who reads every field, the creation and allocation protocols, and the checks a reader
  runs, in order. The book shows the same page as
  [`docs/reference/counters-file.md`](../../docs/reference/counters-file.md).
- [`docs/reference/counters.md`](../../docs/reference/counters.md): every counter, what
  a change means and what to do, generated from [`counters.toml`](../../counters.toml)
  by `scripts/gen-counters.py`. `just lint-counters` fails when it is stale.
- [ADR 0027](../../docs/decisions/0027-pre-touch-shared-mappings-at-map-time.md), why
  every mapping is made resident when it is made, with the trace that found the faults;
  `tests/pre_touch.rs` reads the residency back from `/proc/self/smaps` on Linux.
- [ADR 0012](../../docs/decisions/0012-lay-out-the-counters-file.md), why the layout is
  these records behind a Cavalry header and why `memmap2` maps it;
  [ADR 0010](../../docs/decisions/0010-validate-peer-written-shared-memory.md), why
  every peer-written field is checked against a bound; and
  [ADR 0011](../../docs/decisions/0011-pad-peer-shared-fields-to-128-bytes.md), why a
  value slot is 128 bytes.
- [`spec/vectors/counters-file.json`](../../spec/vectors/counters-file.json), which
  `tests/conformance.rs` runs on every `just test`; `tests/counters_file.rs`, the file
  on disk, the full case first; `just loom` for the publish protocols and `just miri`
  for the layout layer.
