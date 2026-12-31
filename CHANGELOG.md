# Changelog

All notable changes to Cavalry are recorded here, in the reader's words, one line per
user-visible change, added in the same commit as the change. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

Since 2026-11-11 a change's entry is a file of its own under
[`changelog.d/`](changelog.d/README.md), so that two changes never edit this file at
once; a release folds those files in below, in the order they landed
([ADR 0075](docs/decisions/0075-keep-each-changes-changelog-entry-in-a-file-of-its-own.md)).
Until then the newest entries are there.

## Unreleased

## 0.1.0 - 2026-12-31

### Added

- Repository scaffold: `CLAUDE.md` invariants and gates, documentation rules, ADR
  template and ADR 0001, glossary, and the competitive brief
  (`docs/explanation/why-cavalry.md`).
- ADR 0002: `cavalry` is the one crate users add and install; `cavalry-cli` is
  removed from the crate map; the crate family is reserved on crates.io.
- Claude Code skills under `.claude/skills/`, ported from Brigade: `/commit` runs
  `just lint` and `just test`, then commits, pulls and pushes to `master`;
  `/trello-create` and `/trello-read` work the Cavalry list on the AppShapes board;
  `/playwright-cli` drives a browser.
- Cargo workspace with the nine crates from the repository map, one shared version
  0.1.0, edition 2024, `publish = false` on every crate. `cavalry` builds a binary
  that prints "not built yet" and exits 1.
- `just lint` passes for real: `unsafe` is denied outside `cavalry-shm` and
  `cavalry-ffi`, locks are banned on the data plane through `clippy.toml`, and
  `scripts/lint-workspace.py` checks the data-plane flags, the dependency allowlist,
  the absence of `async`, and that `cavalry` holds only re-exports.
- GitHub Actions runs `just lint` and `just test` on Linux and macOS Blacksmith
  runners for every push to `master` and every pull request. Actions are pinned to
  commit SHAs; Dependabot opens a weekly pull request to move them.
- A README in every crate says what it does and what it must never do, and is the
  crate's rustdoc front page. The example and reading list say "not yet" and link
  ADR 0003.
- ADR 0003: one workspace version, `publish = false` until the first release, where
  each lint lives and why, why crate README examples are deferred, and that bots and
  agent workflows use pull requests while developers commit to `master`.
- ADR 0004: bots and agents work on branches; the writer, reviewer and
  auto-merge workflows, which token each job holds and why, squash merges whose
  message is the pull request body, and Blacksmith runners for every job.
- A reviewer agent reviews every same-repository pull request, read-only, and
  approves or requests changes; the job fails if no review lands. The `review` label
  runs it again. The briefs for the reviewer and the writer are in `.claude/agents/`
  (ADR 0004).
- A writer agent implements an issue labelled `claude` on a branch and opens the
  pull request, answers `@claude` comments, and applies the reviewer's blockers up to
  three times. `docs/how-to/ask-the-agent.md` is the page for asking (ADR 0004).
- A pull request labelled `auto-merge` squash-merges on its own once the reviewer
  approves its head and the two CI checks pass; the commit's subject and body are the
  pull request's. Dependabot labels its pull requests `auto-merge` (ADR 0004).
- ADR 0005: the reviewer runs on `master`, started by a small dispatcher
  from each same-repository pull request's events, so a pull request that changes the
  reviewer's own workflow file, Dependabot's bumps of its pins included, is
  agent-reviewed, Dependabot's pull requests are reviewed directly, and the hand-off
  workflow is gone, and so is the "cannot run on this pull request" comment. The
  `review pr` run is on the Actions tab, not among the pull request's checks.
- `just docs` builds rustdoc with warnings denied and the mdBook under `target/book`,
  runs the book's Rust code blocks, and checks every relative link and anchor in
  `docs/` and the READMEs. `just lint-docs` fails a change to a public item, `spec/`,
  `counters.toml` or `config.toml` that touches no documentation, a page missing from
  `docs/SUMMARY.md`, a malformed ADR, or an edit to an accepted ADR. CI runs both
  (ADR 0006).
- ADR 0007: the first slice is publish/subscribe over shared memory on one host,
  with the README's ten-minute path as its test, built as five features in a fixed
  order, the data frame header first; UDP, the durable log, Raft and the language
  clients wait for the next slice.
- `spec/` exists. `spec/README.md` states the conventions, and `spec/frame.md`
  specifies the 32-byte data frame header at version 0, Aeron's layout field for
  field, with the checks a reader runs and the reason it reports. Its 18 test
  vectors are written by a reference encoder, `spec/vectors/frame.py`, and the book
  includes the page as its first reference page (ADR 0008).
- ADR 0009: `cavalry-proto` reads and writes wire structs through `zerocopy`, its
  first dependency, so that a struct is the layout table.
- `docs/explanation/should-zigbolt-inform-cavalry.md` answers whether ZigBolt's
  design should inform Cavalry's: no, except two shared-memory layout points,
  proposed as ADR 0010 (validate every peer-written shared-memory field before
  using it) and ADR 0011 (pad peer-shared hot fields to 128 bytes). The data
  frame header of ADR 0008 is unchanged.
- `cavalry-proto` reads and writes the data frame header. `DataFrameHeader::parse`
  runs the spec's four checks in order and names the reason it rejects a frame,
  `write` puts a header in place, and every error message says what to do and ends
  with the docs anchor. The 18 spec vectors run on every `just test` and alone under
  `just conformance`, a no-panic test feeds the parser generated bytes on every
  commit, and `just fuzz` runs cargo-fuzz over it (ADR 0008, ADR 0009).
- Dependabot moves Cargo dependencies as it moves action pins: one grouped pull
  request a week for the workspace and one for the fuzz crate, reviewed by the agent
  and merged when CI is green (ADR 0009).
- `docs/how-to/implement-a-feature.md`: the four steps from a card to commits on
  `master`, for people and agents, with the data frame header (card 80) as the worked
  example, commit by commit. The README's "Start here" table and the writer agent's
  brief point at it.
- `spec/counters-file.md` specifies the counters file at version 0: a 128-byte header
  written magic-last, Aeron's counter metadata records at 256 bytes, a 128-byte value
  slot per counter, a writer, reader and bound for every field, the checks a reader
  runs in order, and what happens when the file is full. Its 21 vectors come from
  `spec/vectors/counters-file.py`, and the book includes the page (ADR 0012).
- `counters.toml` is the single source of every counter, starting with
  `counters.allocated` and `counters.allocation_failed` (ADR 0012).
- `/next-task` says what the next task is, read from the repository alone: `master`'s
  CI, open pull requests and issues, the Cavalry list, the slice's feature order (ADR
  0007), the gates that print `not built yet`, Proposed ADRs, fired Revisit clauses and
  the active sessions. `/next-task 3` lists three, in order, with what each waits on,
  and every task names its source.
- `cavalry-shm` has its first public items: the counters file. `CountersFile::create`
  lays out the file of `spec/counters-file.md`, allocates every static counter and
  publishes the header magic-last; `allocate` hands out a `Counter` whose `increment` is
  one relaxed add, and fails with `full` when every record is in use;
  `CountersReader::open` runs the spec's checks in order and names the reason it
  rejects a file. `scripts/gen-counters.py` writes `docs/reference/counters.md` and the
  Rust constants from `counters.toml`; `just lint-counters` fails when they are stale and
  is part of `just lint`. `just loom` checks the publish protocols and `just miri` the
  layout layer (ADR 0012).
- `spec/log-buffer.md` specifies the log buffer at version 0: Aeron's three term
  buffers and metadata page, with Cavalry's magic-last header, a 128-byte slot for every
  field written after creation, the claim, commit, abort, rotation and reading
  protocols, the driver's duties, and the eleven checks a reader runs in order. Its
  vectors come from `spec/vectors/log-buffer.py`, and the book includes the page
  (ADR 0013).
- The log buffer's positions are counters: `publication.position`, `publication.limit`
  and `subscription.position` in `counters.toml`, written by their owners, the driver or
  a client, with release stores; `spec/counters-file.md` now says so, and the one-writer
  rule of ADR 0012 is amended by ADR 0013. `publication.unblocked` and three
  `log_buffer.rejected_*` counters count the driver's unblocks and refusals.
- `DataFrameHeader::parse_within` runs the frame checks for a reader that holds the
  header's bytes and knows how many bytes the frame may occupy, which is how the log
  buffer's reader checks a frame in a term (ADR 0013).
- `cavalry-shm` builds the log buffer. `LogBuffers::create` lays out the file of
  `spec/log-buffer.md` and `open` runs the spec's checks in order; a `TermAppender`
  claims a frame in place with one fetch-and-add and commits it with one release store,
  offers a message by copy with fragmentation, pads and rotates at the end of a term and
  refuses a claim by name at the limit; a `TermReader` reads committed frames where its
  position says after the checks of `spec/frame.md`; the driver's duties, the producer
  position, cleaning, unblocking, the connected flag and the end of stream position, are
  methods on the log. A position counter is stored with release and loaded with acquire
  through `Counter::store_release` and `CountersReader::read_acquire`. The 51 spec
  vectors run on every `just test`, `just loom` checks the claim protocol and the tail,
  and the README example is the log buffer (ADR 0013).
- `just bench` is real: `cavalry-bench` under `bench/` drives a publisher, a
  subscriber and a conductor thread over a real log buffer and counters file and
  reports HdrHistogram p50, p99, p99.99 and max of claim and commit, of publish to
  delivery and of a slot-padding microbench, with zero allocations per message asserted;
  `just bench-compare` fails a p99.99 regression over 5 percent against
  `bench/baseline.json` for the runner's profile, and CI runs both and keeps the result
  as an artifact. `docs/how-to/run-the-bench.md` is the page (ADR 0015).
- `just bench-unchecked` runs the harness with the data-plane checks built out, under
  the profile `<profile>-unchecked`, so that what ADR 0010's checks cost is measured on
  every CI run; the slot-padding microbench now times the store side as well as the
  load side (ADR 0011).
- ADRs 0010 and 0011 are Accepted on the bench's evidence from both CI runners: the
  per-frame and per-claim checks cost nothing measurable at p99.99, and a field 64 bytes
  from a hot store pays for the prefetcher's pair while 128 bytes does not. The data-plane
  rules and the explanation page now say 128 bytes for a peer-shared hot field, and
  `just lint` refuses an atomic in an `align(64)` wrapper. `bench/baseline.json` holds
  the runners' baselines, checked and unchecked, so `just bench-compare` now fails a
  regression in CI. Both specs say that whoever branches on a position, the driver or
  the publisher, loads it with an acquire load.
- The latency gate runs on a dedicated bench host, a self-hosted runner with the label
  `bench-linux`, tuned by `bench/host/setup-ubuntu.sh` and checked by
  `bench/host/check.sh` on every run; the shared CI runners still run `just bench` and
  keep the table, but their numbers are not compared. `just bench --pin P,S,C` binds
  the publisher, the subscriber and the conductor to those CPUs on Linux,
  `just bench --repeat N` runs every benchmark N times and reports the median run by
  p99.99 with every run's on record, the warm-up is now one rotation through all
  three terms so that no measured message first-touches a page, and the files go under
  `/dev/shm` on Linux. `docs/how-to/set-up-a-bench-host.md` is the page (ADR 0016).
- `just bench-compare` fails the gate on the `claim_commit` and `one_way` rows only;
  the `timer` and `slot_padding` rows, which run no Cavalry code and sit within one
  10 ns clock step of their baseline, are printed as `reported` (ADR 0017).
- `spec/command-ring.md` specifies the command ring at version 0: the many-to-one ring
  through which every client sends the driver its commands, with Cavalry's magic-last
  header, a 128-byte slot per trailer field, the claim, commit, abort, read, unblock and
  heartbeat protocols, and the seven checks a reader runs in order. Three counters,
  `command_ring.unblocked`, `command_ring.rejected_tail` and `command_ring.rejected_record`,
  count the driver's unblocks and refusals. Its vectors come from
  `spec/vectors/command-ring.py`, and the book includes the page (ADR 0014).
- `spec/broadcast-buffer.md` specifies the broadcast buffer at version 0: the one-to-many
  ring through which the driver sends every client its events, lossy by design and so
  control plane only; a receiver that falls a ring behind is told `lapped`. Its vectors
  come from `spec/vectors/broadcast-buffer.py`, and the book includes the page (ADR 0014).
- `cavalry-shm` builds the command ring and the broadcast buffer. `CommandRing::create`
  and `open` run the checks of `spec/command-ring.md` in order; a `Producer` takes
  correlation ids and claims a record in place with one compare-and-swap, or writes one by
  copy, and a `Claim` commits with one release store or aborts, on drop too; the driver's
  `Consumer`, one per ring and only from the ring `create` returned, reads in place,
  clears what it read, unblocks a claim a dead client left once the head has stood still
  for the unblock timeout it was given, stores the heartbeat and closes, and stops the ring by name at a corrupt record or tail.
  `BroadcastBuffer::create` and `open` do the same for `spec/broadcast-buffer.md`; the
  driver's `Transmitter`, one per buffer and only from the buffer `create` returned, never
  waits for a receiver, and a `Receiver` copies each event
  out, validates the copy against the tail intent, and reports `lapped` rather than a torn
  record. The 56 and 54 vectors run on every `just test`, six loom models check the claim,
  read, unblock, transmit and receive protocols, and the layout layers run under Miri
  (ADR 0014).
- `just tidy` retires branches whose work is on master, locally and on origin: every
  branch whose pull request merged, or the one named, with its worktree when the
  worktree is clean. `CLAUDE.md`'s working rules name it as the step after a merge.
- The command ring is version 1: every contended change to a record's word is a
  compare-and-swap from the value its writer last loaded, the claim from 0, the commit
  and the abort from the claim word, the driver's padding from the word it unblocked,
  so a producer whose claim the driver unblocked gets `unblocked` instead of leaving a
  command nobody sent behind the head, and a padding never covers a record committed in
  the same instant; the claim's message write checks the claim first. `Claim::commit`,
  `Claim::abort` and `Claim::body` return a result (ADR 0018, GitHub issue 8).
- CI's two `gates` jobs run `just conformance`, `just loom` and `just miri` after
  `just test`, on Linux and macOS, with the nightly toolchain and Miri installed by the
  pinned toolchain action; a pull request now proves the three cavalry-shm gates
  instead of claiming them (GitHub issue 9).
- The client protocol is specified: `spec/client-protocol.md` version 0 is Aeron's
  control protocol as command ring and broadcast buffer records, with the driver
  directory, the seven commands and eight events of IPC publish/subscribe, their
  bounds and rejections, the timeouts, the file sizes and the registries' capacities,
  and 36 vectors; five counters, `client.timed_out`, `client_protocol.rejected_command`,
  `client_protocol.errors`, `driver.registry_full` and `driver.log_create_failed`
  (ADR 0019).
- `cavalry-proto` reads and writes the client protocol: `client_protocol::Command`
  and `client_protocol::Event` decode a command ring or broadcast buffer record's
  message with the spec's checks in order and write one in place; every vector of
  `spec/vectors/client-protocol.json` runs on every `just test` and under
  `just conformance`, and random bytes under every type id never panic.
- `cavalry-driver` runs: `Driver::start` keeps a directory as `spec/client-protocol.md`
  says, refusing one whose driver is alive and remaking one whose driver is gone, creates
  the counters file, the command ring and the broadcast buffer, and runs the conductor on
  its own thread with a busy-spin, yield or backoff idle strategy. The conductor answers
  every command of the protocol, shares concurrent publications, joins images at the
  producer's position, keeps each publication's positions, limit, cleaning, unblocking
  and closing per `spec/log-buffer.md`, times clients out, and counts every refusal;
  `Driver::close` leaves −1 in the heartbeat for `doctor`.
- `cavalry-control` explains a driver: `doctor::examine` opens a driver directory's
  counters file and command ring read-only and reports whether the driver is running,
  closed or stopped, the command ring's and the counters file's fill, every static
  counter whose `doctor` text applies, and on Linux the host's huge pages, governor,
  isolated CPUs and `/dev/shm`; every finding names the docs anchor that explains it.
- The `cavalry` binary runs: `cavalry run` starts a driver on the default directory
  and stops it on Ctrl-C or SIGTERM, leaving the directory for doctor; `cavalry doctor`
  prints the report and exits 0 when no check failed; `just doctor` runs it; no command
  prints the usage and exits 2. `cargo add cavalry` gives `cavalry::Driver` and, behind
  the `cli` feature, `cavalry::doctor`. The how-to is `docs/how-to/run-the-driver.md`.
- The driver records the conductor's idle strategy in a new static counter,
  `conductor.idle_strategy` (0 backoff, 1 yield, 2 busy-spin), and `IdleStrategy` has
  a name, `backoff`, `yield` or `busy-spin`, and parses one, so that `doctor` can say
  which strategy a running driver uses from the counters file alone.
- Configuration keys exist, two of them: `dir` (`CAVALRY_DIR`, `--dir` on `cavalry run`
  and `cavalry doctor`) and `conductor.idle.strategy` (`CAVALRY_CONDUCTOR_IDLE_STRATEGY`,
  `backoff`, `yield` or `busy-spin`). Every key lives in `config.toml` with its
  `why_not_default` and its `doctor` check; `docs/reference/config.md` and the key table
  in `cavalry-control` are generated from it, and `just lint-config`, now in `just lint`,
  fails a key without them. `doctor` warns when the driver directory is not on a
  filesystem in memory and when the conductor busy-spins with no isolated CPU, and notes
  isolated CPUs a backoff conductor is not using. A value a key does not take stops the
  command before anything starts, with what to do (ADR 0020).
- `cavalry-shm` gains `spsc::queue`, a bounded lock-free queue between two threads of
  one process with one producer and one consumer, for the client's conductor to hand
  images to the user's thread; `offer` returns the item when the queue is full, and the
  protocol has a `loom` model and runs under Miri.
- `cavalry-shm`'s `CountersReader::value` gives a reader a handle on one counter's
  value, resolved once, so a publisher reads its limit with one acquire load per claim
  and no check in its hot loop.
- `cavalry-client` attaches: `Cavalry::connect()` finds the driver through `CAVALRY_DIR`
  or the default directory, `connect_to(dir)` names one, and the client conductor thread
  keeps the client alive with a keepalive every 500 ms, closes it when the driver closes
  or its heartbeat goes stale, when the driver times the client out, when the
  broadcast buffer laps it, and when an event fails a decoding check or the command ring
  or broadcast buffer fails a check of its page (`corrupt`), and `closed()` says which; `close()` tells the driver. A
  directory with no driver, or a driver that is gone, is refused with what to do
  (ADR 0021).
- `cavalry-shm`'s `CountersWriter` opens the counters file writable for a client, so a
  subscriber stores its `subscription.position` through the owner's `Counter` handle
  without being able to allocate or free a record; `spsc` halves report
  `peer_dropped()`, so a conductor sweeps a registration whose subscription is gone.
- `cavalry-client` publishes: `add_publication` and `add_exclusive_publication` wait for
  the driver's answer up to the response timeout and return a `Publication`, whose
  `try_claim` writes a frame in place and `offer` copies a message in, each against the
  limit the driver maintains with one acquire load; the refusals are `Offer`, Aeron's
  codes as a result (`not-connected`, `back-pressured`, `admin-action`,
  `max-position-exceeded`, `closed`, `too-long`); `close` sends `remove publication`.
  After the client closes, `is_closed` is true and a refusal is `closed`. A command the
  driver refuses is `ClientError::Refused` with the error code and message (ADR 0021).
- `cavalry-client` subscribes: `add_subscription` returns a `Subscription` whose `poll`
  hands each fragment to a handler as a view into the log, across one `Image` per
  connected publication in turn, storing each image's `subscription.position` with a
  release store after its share; images join and go as the driver announces them,
  opened and unmapped by the conductor, never by the poll; a frame that fails a check
  retires its image and is reported as a `Fault`, and a poll after the client closes is
  `Fault::Closed`. A subscription the client's conductor cannot hold is
  `ClientError::SubscriptionsFull` and is removed again. The README example is now the
  ten-minute path's program: publish and subscribe in one process (ADR 0021).
- The driver's conductor copies each command into scratch sized once at start, so its
  command read allocates nothing, keepalives included; a record longer than any command
  of this version is not copied past that bound, and is refused by the spec's checks in
  their order on the copy: `type` with code 6, `string` or `length` with code 7.
- `just bench` gains the client rows, `claim_commit_32_client` and `one_way_32_client`:
  publish to delivery through `cavalry-client` and a real driver in the harness's
  process, with the zero-allocation assertion over that path too, so the gate holds the
  path a user takes to the budget. The client rows are in the bench host's baseline,
  so a p99.99 regression over 5% on the client path fails CI. A client subscriber that fails or stops reading
  fails the run with its reason instead of leaving the publisher retrying.
- The ten-minute path exists: `cargo add cavalry` gives `cavalry::Cavalry`,
  `Publication` and `Subscription`, the README's five commands build the binary and the
  example, start a driver, publish 1,000 messages and read them back, read doctor and
  stop the driver, and `just quickstart` runs them end to end in CI on Linux and macOS;
  `docs/tutorials/publish-and-subscribe.md` is the tutorial (ADR 0007's acceptance test).
- ADR 0021, the client API shaped after Aeron's with a conductor thread and no lock, is
  Accepted on `master`'s evidence: the README doctest, fourteen end-to-end tests against
  a real driver, zero allocations per message on the client rows, `just quickstart` green
  on both runners, and the public API within 10 to 40 ns of the raw log on the bench
  host. Its text now says what landed: `poll` returns a count or a `Fault`, the handler
  receives the data frame header, a full image queue closes the client with `overrun`
  and is not counted until clients have counters, and the image queue holds 64 events.
- ADR 0022: the driver loads a publication's producer position at most once per
  millisecond, by `spec/log-buffer.md`, so the publisher's cache line is no longer read
  on every duty cycle; `publication.position` is at most a millisecond behind the
  publisher, and closing and a subscription joining still load it afresh, for the end
  of stream position and the join position. On the bench host the conductor's loads
  were the exclusive row's p99.99 band and a third of the publisher's p50; the driver,
  the harness and the baseline follow in their own commits.
- The driver's conductor loads a publication's producer position at most once per
  millisecond, as ADR 0022 and `spec/log-buffer.md` say, and a move of it is no longer
  work for the idle strategy, so a backoff conductor parks while only the publisher
  moves; closing and a subscription's join still load it afresh. `publication.position`
  says it is at most a millisecond behind the publisher.
- `just bench`'s conductor thread loads the publisher's producer position about once per
  millisecond, the driver's cadence from ADR 0022, counted in spins rather than read
  from the clock, so the raw rows measure the log buffer and not the harness's loads of
  the publisher's cache line. On the bench host the raw `claim_commit` rows fall by
  about half at p99.99 and the raw `one_way` rows by about a tenth, in every process
  measured; reading the clock on every spin of the conductor instead cost the raw rows
  about 100 ns at p99.99 on that host. The host's baseline is re-recorded from
  this change's run in a commit of its own, a person's decision.
- The bench host's baseline is re-recorded from the harness at ADR 0022's cadence, both
  profiles: at p99.99 `claim_commit_32_exclusive` 380 to 220 ns with its band of 21 runs
  at 210 to 250 instead of 270 to 430 between processes, `one_way_32_exclusive` 660 to
  600, and the client rows 460 to 280 and 670 to 600. The gate still compares a
  result's median with the baseline's slowest run, now as sharp on that row as on the
  others, which closes ADR 0016's Revisit; the how-to says why the median rule ADR 0022
  named is not taken.
- ADR 0023: the second slice is the durable log and replay on one host, in four
  features (cards 92 to 95): the on-disk format specified first and accepted by a person,
  recording in the driver, replay with `cavalry replay` and `just replay-check`, then
  retention and the ten-minute path. UDP is the third slice, once a dedicated second
  bench host exists (card 91).
- ADR 0024, Proposed: the durable log's on-disk format, a fixed-slot catalog whose slot
  index is the recording id, never reused, with a state written last, one CRC32 over the
  fields written once and another over the stop fields, and a recovery rule for a crash
  that rebuilds only the stop fields, stops an empty recording at its start and never
  re-signs damage; Aeron's segment files of raw term bytes with no header, aligned as
  Aeron aligns them; and a time index of one entry per
  millisecond for `cavalry replay --from <instant>`. The spec page and its vectors land
  with the acceptance, which is a person's, since the format cannot be undone.
- ADR 0024 is Accepted and `spec/durable-log.md` version 0 is the durable log's on-disk
  format, with its vectors; `cavalry-log` gains the layout types, a catalog writer that
  creates and stops recordings in the page's order and a reader that retries a stop in
  progress, the conformance test under `just conformance`, a no-panic test over generated
  input, and its first README example. A state-2 slot reads as `invalid`, a missing
  middle segment is damage, and recovery's actions get counters in the recorder's feature.
  The catalog writer writes the header's magic last and writes again a header torn while
  it was created, a descriptor reports its first fault in one order (state, `invalid`,
  `checksum`, then the fields), and `CatalogWriter::rewrite` refuses a slot it does not
  hold, an empty or invalid one, or another recording's descriptor. A descriptor's stop
  position is −1 exactly when its stop timestamp is −1, and a reader rejects a mix of the
  two as `position`. The writer's only state writes are a delete of a stopped recording
  and an invalidation of a damaged one, and a stop is written once; any other transition
  is refused as `transition` with nothing written, and opening the catalog truncates the
  bytes a crash left past its last whole slot.
- ADR 0025, Proposed: the driver records a stream to the durable log. `start recording`
  and `stop recording` join the client protocol as version 1 with `recording ready` and
  `recording stopped`, under type ids from ranges of Cavalry's own that keep Aeron's
  numbers free for Aeron's features; a recorder thread writes committed frames in blocks
  straight from the log buffer into segment files, holds a `recording.position` the publisher's limit
  respects so that a slow disk back-pressures and never loses, and syncs once per second
  behind a `recording.synced_position`; the log directory is the key `log.dir`, with an
  absolute per-user default and an advisory lock on the catalog that moves the Rust floor
  to 1.89; a recording belongs to the driver and outlives the client that started it.
- `cavalry-shm`: `TermReader::block` scans a block of committed frames with their
  headers, up to a limit, as Aeron's `TermBlockScanner` does, taking a padding frame as
  a block of its own with its header alone, so that the recorder writes each block from
  the log buffer into a segment file with one positional write (ADR 0025); a loom model
  checks the one read the scan adds, of the frame word's own bytes after its acquire.
- `cavalry-log`: `dir::LogDir` opens a log directory under an exclusive advisory lock on
  the catalog, through the standard library's `File::try_lock`, so a second driver on
  the same directory is refused with `locked` and a crash never leaves a stale lock, and
  runs the recovery pass of `spec/durable-log.md` before any recording is added: a torn
  catalog is truncated and an empty last slot dropped, an empty slot before the last or a
  creation checksum that fails is set to state 2, a recording live at a crash or with a
  torn stop gets its stop fields from its files with its time index repaired, segments
  wholly past the stop are removed, and a deleted recording's files are removed again;
  every action is reported for the driver to count. The workspace's Rust floor moves
  from 1.85 to 1.89 for the lock (ADR 0025).
- `cavalry-log`: the recorder's side of a recording. `LogDir::start` takes the catalog
  slot in the page's order and creates the time index with its start entry and the
  first segment file at its full length, synced; `recorder::RecordingWriter::write`
  writes one block of committed frames with one positional write, a padding block as its
  header alone, appends a time index entry at most once per millisecond with timestamps
  that never go back, and rolls into the next segment file at the segment's end, syncing
  the one it closes; `sync` syncs the segment and the index once per second while bytes
  are unsynced and moves `synced_position` up to `position`; `LogDir::stop` writes the
  stop entry, syncs, removes a segment wholly past the stop and then writes the
  catalog's stop fields, so a crash between the two leaves a live slot recovery repairs.
  A block that is empty, unaligned, longer in bytes than in length or that would cross
  its segment is refused with nothing moved (ADR 0025). A roll that fails, a full disk
  at the next segment, is `io` and is retried at the next write; on any error, the block
  was taken exactly when `position()` moved, so the caller compares it before and after.
  A start that fails after its slot is written stops the slot at its start, as recovery
  would. The README
  example is this path, from open to read-back.
- A weekly release-notes email (ADR 0026): the `send release notes` workflow runs on
  Mondays, covers the commits on `master` since the last email, has a writer agent draft
  what a reader can now do and what was decided, refuses a draft that names a recipe,
  command, key, counter, ADR, path or link that does not exist in the checkout, has a
  reviewer agent read it against the sources, and sends only an approved draft, `bcc`, to
  the list in the secret `RELEASE_NOTES_RECIPIENTS`. A run by hand is a preview to one
  address; `draft_run` sends what a preview approved. `docs/how-to/send-the-release-notes.md`
  is the page, and `just test-scripts`, which `just test` now runs first, tests the scripts.
- Two counters for the counters file's own transitions: `counters.allocations` adds one
  for every record allocated, the static counters' own records included, and
  `counters.freed` for every record freed, so that the `counters.allocated` gauge's moves
  are counted and allocations minus freed is the gauge, as invariant 4 asks of every state
  transition (`spec/counters-file.md`, Metadata record).
- `spec/client-protocol.md` version 1: `start recording` (type id `0x0101`) and `stop
  recording` (`0x0102`), the first commands of Cavalry's own, in a type id range beside
  Aeron's; `recording ready` (`0x1001`) with the recording id, the session id and the two
  position counter ids, and `recording stopped` (`0x1002`) with the stop position, sent to
  every client; error codes 20 (no publication to record), 21 (unknown recording) and 22
  (already recording); a `recordings` registry of 1024; 22 new vectors, among them one
  reserved id per range the page names. A version 0 client closes on the first recording
  event, so an upgrade restarts the clients before the driver (ADR 0025, accepted).
- The driver records a stream: a second thread, the recorder, with the conductor's idle
  strategy, takes blocks of committed frames from the publication's log buffer and writes
  them into the log directory with one positional write each, syncing once per second;
  the conductor never touches the disk and hands the recorder its starts and stops
  through two bounded queues. `recording.position` bounds the publisher's limit and the
  cleaning, so a slow disk back-pressures the publisher and never loses a byte; a
  recording alone connects its publication; a closed publication's log goes only once
  its recording has stopped; a start the counters file refuses after the recorder took
  the slot is answered with code 10 and stopped, and the limit holds at the start
  position until that stop is written; a `start recording` while stops and attaches wait
  for room in the recorder's queue is answered with code 10. `Driver::start` takes the log directory, opened under a
  lock and recovered at start, with `Driver::default_log_dir()` as the rule until the
  `log.dir` key arrives; counters `recording.started`, `recording.stopped`,
  `recording.write_failed`, `recording.start_failed`, `recording.catalog_full`, the six
  recovery counters, and the gauges `recording.position` and `recording.synced_position`
  per recording (ADR 0025).
- `cavalry-log`: `CatalogWriter::delete` leaves until card 95 brings the purge with its
  counter and its caller in the driver, so that every catalog transition on `master` is
  one the driver performs and counts (CLAUDE.md, invariant 4); the catalog's truncation
  of a torn tail at open is now synced.
- `just lint-counters` checks the state machines of the data plane: a `[[state_machine]]`
  in `counters.toml` names its states, every `[[transition]]` names the counter of kind
  `counter` it adds one to, whose generated constant some crate's code names, and the
  enum marked `// state machine: <name>` has those states as its variants; the counters
  reference page lists each machine with its transitions. It fails closed: an enum named
  `*State`, `*Status` or `*Phase` with neither that mark nor `// not a state machine:
  <why>` fails it. Three machines register with it: the counters file's metadata record
  (`counters.allocations`, `counters.freed`), the recording catalog's descriptor
  (a slot taken in `recording.started`, `recording.start_failed` or
  `driver.registry_full`, a slot set to invalid in `recording.invalidated`) and the
  driver's view of a recording
  (`recording.started`, `recording.stopped`, the failure counters); the two ring record
  states are exempt with their reasons. This is the gate CLAUDE.md names for a transition
  with no counter (ADR 0024, ADR 0025, card 93).
- The `log.dir` configuration key: the log directory, `--log-dir` on `run` and `doctor`
  or `CAVALRY_LOG_DIR`, defaulting to `$XDG_DATA_HOME/cavalry/log`, else
  `~/.local/share/cavalry/log`, and `/var/lib/cavalry/log` as root; with neither a home
  nor root `cavalry run` refuses to start and names the key. Its doctor check,
  `log-directory-backing`, warns on a directory in memory, on an overlay or network
  filesystem, not writable by this user (the directory's mode bits, before any driver
  has used it, and the catalog once there is one), or under 1 GiB free (ADR 0025).
- `cavalry record <stream id>` records a stream's live publication to the durable log and
  prints the recording id; `cavalry record --stop <id>` stops it. `Cavalry::start_recording`
  and `Cavalry::stop_recording` are the same in the client API, with a `Recording` handle
  whose two positions read from the counters file and whose `stop` stops it; dropping it
  stops nothing. `cavalry
  doctor` lists every recording's position and synced position, and adds
  `recording-stalled` (a recorder a full window behind its publisher),
  `recording-write-failed` and `recording-invalid`, which names the catalog slots recovery
  could not repair when run with `--log-dir`. The how-to page is
  `docs/how-to/record-a-stream.md` (ADR 0025).
- Bench rows with a recording on: `claim_commit_<body>_recorded` and
  `one_way_<body>_recorded` repeat the client rows while the driver's recorder writes the
  stream to the durable log under the bench directory, and the run fails unless the
  recording reached the publisher's final position; new rows, reported until the bench
  host records their baseline (ADR 0025, ADR 0023's measurement with recording on).
  The rows found the one allocation the recorder made after a start, at a segment
  roll, and the roll now formats the next file's name on the stack into a path the
  writer keeps, so the bench's zero-allocation gate holds with a recording on.
- The writer and the reviewer of the pull-request workflows run on Fable 5.1 at xhigh
  effort, in `claude.yml`, `review-pull-request.yml` and their briefs' frontmatter, so that
  the agents that gate and write this repository have the highest reasoning available. The
  release-notes agents stay on Opus 5.5: the account's Fable usage limit was reached inside
  a preview run and nothing was sent, and a weekly email that fails at a limit is worse than
  one reviewed by Opus.
- The second bench host, `kip` (card 91), a Minisforum MS-01 with an Intel Core
  i9-13900H, tuned on three P-cores, joined to `bench` by a direct cable with hardware
  timestamps at both ends and chrony across it. `bench/host/setup-ubuntu.sh` now turns
  turbo off through intel_pstate's `no_turbo` and limits Intel's idle driver to C1 with
  `intel_idle.max_cstate=1`, both inert on AMD; `bench/host/check.sh` prints the turbo
  switch and the idle states and fails when turbo is on or a state deeper than C1 is
  enabled; the how-to covers hybrid parts, a second host's runner label and the link.
- Every shared mapping is pre-touched when it is made (ADR 0027): the log buffers, the
  counters file, the command ring and the broadcast buffer are made resident in `create`
  and `open`, in the driver, every client, the recorder, `doctor` and the bench, so the
  data plane never takes a page fault; on Linux the kernel's populate advice does it in
  one call. Found on the second bench host, where the first touch of every page of every
  term faulted inside the measured loops and the threads woke each other across CPUs
  (card 136). A driver directory that cannot hold a log now fails at creation with an
  error that names `--dir` and the `driver-directory-backing` doctor check, instead of a
  bus error in a publisher later; and a log buffer's memory is allocated when the
  publication or subscription is added, not as the stream reaches it, so a host holds as
  many live publications as its driver directory holds whole logs, 192 MiB each for the
  spec's three 64 MiB terms, and the next `add_publication` is refused by name.
- The bench's third pin holds the driver's conductor alone: under `--pin P,S,C` the
  driver's recorder and the client's conductor run on the lowest CPU outside the pins,
  through `Driver::start_with_threads`, a hook each driver thread runs first, which
  `cavalry` re-exports with its `DriverThread` and `ThreadStart`, and every histogram's
  counts are written once before the measured loop, so a rare sample never first-touches
  a page of them. Both came from the second bench host's trace (card 136). A pin a
  driver thread could not take, or a process with no CPU outside the pins, fails the run
  with the next step in the message; `docs/how-to/run-the-bench.md`, "When it does not
  work", is the page.
- A reviewer session that ends without submitting a review is run again once by the
  `review pr` workflow itself, with a comment on the pull request saying so; the second
  miss fails the run. Every run is named with its pull request number and attempt, and
  its job summary carries the session's result, the tool calls the settings denied and,
  on a miss, the session's final text. A push by the agent to a pull request branch now
  gets its review without a person: GitHub raises no `dispatch review` run for it, so
  the `claude` workflow adds the `review` label after the push. `docs/how-to/ask-the-agent.md`,
  "When it does not work", says what to do when a review is fifteen minutes late (card 139).
- The bench harness stamps every sample with the time stamp counter, calibrated once
  against the monotonic clock through `quanta` (ADR 0028), instead of the OS clock
  through the vDSO, which the timekeeper's tick rewrites a thousand times a second and
  which was the harness's own tail: 280 ns at p99.99 on the bench host and 1.4 µs on the
  second, in clusters spaced exactly 1 ms apart. `one_way` p99.99 reads 330 ns on `bench`
  and 350 ns on `kip` with the counter, against 610 and 1,650 with the OS clock; every
  baseline moves down and is re-recorded by a person (card 138, card 109).
- The latency gate fails a row only when its p99.99 is more than 5 percent and more than
  one step of the harness's clock above the baseline's slowest run (ADR 0029): the
  harness measures its clock's step at start, prints it in nanoseconds and in the
  counter's ticks, and writes it into the result as `clock_step_ns`; `bench-compare`
  prints `within a step` for a row the clock cannot tell from an unchanged commit, 10 ns
  of a 160 ns row on the bench host, and `clock step unknown` for a result from before
  the field, which the 5 percent rule alone judges. The rule has its tests,
  `scripts/bench-compare-test.py`, under `just test-scripts` (card 143).
- The latency gate's floor is the smaller of the result's clock step and the baseline's:
  `--update` writes the step into the baseline's entry, the two bench hosts' entries
  carry it (10 ns on `bench`, 1 ns on `kip`), and `bench-compare` says which step it took
  when the two differ, so a change to the harness that over-read its step cannot widen
  the gate by itself. A result without the step is told so on the failure line too, in
  place of a step of 0 ns. `cargo test -p cavalry-bench`, now under `just test`, holds
  the step reading over the two hosts' advance histograms (ADR 0029, card 146).
- `TermReader::poll`, the subscriber's per-message loop in `cavalry-shm`, is always
  inlined into its caller. Whether the compiler inlined it was the whole of a 60 ns move
  at p99.99, 20 ns at p50, of the bench's `one_way` rows on the bench host, flipped by an
  unrelated change to the harness's code size and blamed on a 16 KiB heap allocation;
  the rows no longer move with the harness's code, and the bench how-to says what to
  check when they move with a change outside the data plane (card 144).
- `/pr`, a Claude Code skill for a session that lands a card through a pull request: the
  four gates one command at a time with each exit code read, CI's `lint-docs` range run
  before the push, the review record as the pull request's body with the `auto-merge`
  label, then the review loop from the author's side, with the wait each stage needs and
  the one manual step each stall needs, and `just tidy` after the merge. `/commit` now
  says to run each gate as its own command. `docs/how-to/ask-the-agent.md` gains the
  rule that cost pull request 57 two fix runs: push nothing while a fix run is working,
  one writer per cycle.
- `cavalry doctor --log-dir` warns when the log directory's path is over 337 bytes, the
  most under which a segment roll opens its file on the standard library's stack buffer
  instead of allocating on the recorder thread; the bound is
  `cavalry_log::recorder::LOG_DIR_PATH_LIMIT`, the log crate's README and the `log.dir`
  key state it exactly, and the record how-to says what to do (card 108).
- The bench host's two baselines, `bench-linux` and `bench-linux-unchecked`, are
  re-recorded from master's run at 96fb91a (CI run 40787078643): the unchecked
  `claim_commit_32_recorded` row's slowest run rises from 300 to 320 ns, where master
  itself had read 300 to 310 against it, and eight rows tighten, `claim_commit_32_concurrent`
  and `_exclusive` from 170 to 150 and the `one_way_32_concurrent` and `_exclusive` rows
  from 300 to 230 and 210 unchecked, the gain card 144 made
  ([Run the bench](docs/how-to/run-the-bench.md), step 4).
- Replay: the client protocol is at version 2 with `start replay` and `stop replay`,
  `replay ready` and `replay stopped`, and error code 23, position out of range; the
  driver plays a recording from a position or its start, for a length, to its extent
  or following it live, into a replay publication a subscription on the replay stream
  reads as any stream, on a third driver thread, the replayer, that plays only what the
  recorder has synced and no faster than the slowest subscriber, plays whole frames, so
  a length that ends inside a frame ends at that frame's end, and parks while it has
  nothing to play; counters
  `replay.started`, `replay.stopped`, `replay.ended`, `replay.not_connected`,
  `replay.failed`, `replay.start_failed` and the gauge `replay.position`
  ([ADR 0030](docs/decisions/0030-replay-a-recording-into-a-subscription.md),
  [the client protocol](docs/reference/client-protocol.md)). The client API, the
  `cavalry replay` command and `just replay-check` follow.
- `Cavalry::start_replay` and `stop_replay` with the `Replay` handle, whose `ended()`
  says where and why a replay ended; `Image::position_of` and `Image::positions`, a
  frame's position in the recording from its header, which a padding frame moves
  without a handler seeing it; `cavalry::index::position_at` and `position_after`, an
  instant to a position through the time index; and `cavalry replay --recording <id>
  --from <position or instant> [--to ...] [--stream <id>] [--follow]`, which prints
  one line per message, the position from the frame's header, and exits 1 naming the
  positions it did not print when the replay's log went before it had read to the end
  ([Replay a recording](docs/how-to/replay-a-recording.md); ADR 0030). The client
  follows the end of every replay it started while the handle lives, as many as the
  driver allows live at once; one more is `ClientError::ReplaysFull` and stopped again.
- `just replay-check` is built, the gate CLAUDE.md names for invariant 1: a driver on a
  directory of its own records 100,000 hash-chained messages, with a padding frame a
  quarter of the way, while a live subscriber prints them, `cavalry replay` plays the
  recording twice from the start and once from an instant, and the three outputs must
  hash the same and the replay from the instant start where the time index says; CI
  runs it on Linux and macOS. With it, the second slice's third feature is done
  (ADR 0023, ADR 0030).
- A baseline profile records the date its numbers were measured: `bench-compare.py
  --update` writes the result's `date_unix` as a UTC date-time under `date`, where it
  read a field the harness never wrote and left `null`; the four profiles carry their
  runs' dates (card 158; [Run the bench](docs/how-to/run-the-bench.md), step 4).
- The bench harness's conductor loads the producer position once per millisecond by
  the clock, which it reads every 256 spins, instead of every 10,000 spins, which was
  a millisecond on the bench host and half of one on kip; the loads per run are
  printed and written to the result as `producer_position_loads`, so each host's
  cadence is on record. `cavalry-bench --only NAME` runs only the benchmarks with a row
  whose name contains NAME, for a profile of one row, under the profile with `-only`
  appended; a NAME no row contains is an error that lists the rows. The result carries
  the allocation count as `allocations` beside the ratio, which `bench-compare` judges
  when no message row ran, and `bench-compare` picks the newest result by the time in
  its name, not by name (card 161;
  [bench/README.md](bench/README.md)).
- CI runs the latency gate on the second bench host too: the `bench (kip)` job in
  `.github/workflows/ci.yml` runs on `kip` (`[self-hosted, kip-linux]`, pinned to CPUs
  6,8,10) against the `kip-linux` and `kip-linux-unchecked` baselines, on every push and
  on pull requests from this repository, beside `bench (linux)`
  ([Set up a bench host](docs/how-to/set-up-a-bench-host.md), step 6).
- The ten-minute path records and replays: the quickstart program starts a recording of
  its stream before it publishes and stops it after, and `cavalry replay --recording 0
  --from 0` plays the 1,000 messages back from the durable log as the path's fourth
  command, which `just quickstart` checks on Linux and macOS: the second slice's
  acceptance test (card 95, ADR 0023;
  [the tutorial](docs/tutorials/publish-and-subscribe.md)).
- The driver loads a publication's producer position at most once every two
  milliseconds, where it was one: at ten million claims a second the transfer the
  publisher's next store paid after each load landed on one claim in ten thousand, the
  gate's percentile, so `claim_commit_32_exclusive` on kip read 107 or 156 ns by the
  process; now one in twenty thousand, and the first runs at two milliseconds read 119
  to 152 on kip inside one process, within its spread. The harness follows the same
  constant; `publication.position` is at most two milliseconds behind the publisher;
  neither bench host's baseline moves
  ([ADR 0032](docs/decisions/0032-load-the-producer-position-every-two-milliseconds.md)).
- A bench host's baseline is recorded from every process the host has run at the
  baseline's tree, three at least, and the gate compares a row's median with the
  slowest run over all of them: `scripts/bench-compare.py --update` takes the result
  files and writes `processes: N`, `--join` adds a later process of the tree that read
  a row above the baseline, and the comparison's first line says how many. `kip`'s two
  baselines are re-recorded that way at the tree of 4a09b6e, eight and five processes,
  where master's own runs had failed against one process's band: the exclusive claim
  row's slowest run moves from 132 to 162 ns and the concurrent row's from 154 to 169
  (card 168 owns the spread), the unchecked `_recorded` row's from 234 to 257 (card
  169), and four rows tighten. Both bench jobs run the unchecked profile after a failed
  checked comparison, so every run yields both profiles' results
  ([ADR 0033](docs/decisions/0033-record-a-bench-baseline-from-every-process-at-one-tree.md)).
- ADR 0033 is Accepted on three consecutive green `bench (kip)` runs at the tree of
  4a09b6e with no process joining, and its text says what a joining process is not: a
  run whose row moved as a whole, p50 and p99 with p99.99 and the rate down against the
  tree's other processes, is a disturbed host, joins no baseline and is re-run; the
  bench how-to's troubleshooting list reads it that way
  ([ADR 0033](docs/decisions/0033-record-a-bench-baseline-from-every-process-at-one-tree.md)).
- `bench`'s two baselines are re-recorded from every process the host has run at the
  tree of 4a09b6e, twelve, as ADR 0033 defines a baseline, so both hosts' baselines now
  hold a band; the one process the host's `sysstat-collect` timer disturbed on
  2026-10-30 joins nothing (card 170). Every process's medians sit where the
  one-process baselines of 96fb91a were, and what the entries gain is the band's edge:
  the compared value, the slowest run over the processes, moves on eight gated rows by
  more than 5 percent, the checked concurrent claim row 150 to 169, exclusive 160 to
  170 and `_recorded` 320 to 339, the unchecked concurrent 150 to 180, exclusive 150 to
  180, `_recorded` 320 to 350, one-way client 300 to 340 and one-way exclusive 210 to
  240 (card 168 owns the claim rows' spread); four rows move by one 10 ns step, the two
  one-way `_recorded` rows by two, and the two client claim rows hold
  ([ADR 0033](docs/decisions/0033-record-a-bench-baseline-from-every-process-at-one-tree.md)).
- ADR 0031, Proposed: a stopped recording is truncated to a position, purged of the
  whole segments before a position, or deleted, with Aeron Archive's three commands,
  `truncate recording`, `purge segments` and `purge recording`, as the client protocol's
  version 3, answered with `operation success` or a new error, `recording busy`; the
  catalog moves to version 1 for a retained position in the descriptor, which a purge
  moves forward and a replay's −1 starts at, read beside version 0's slots with no
  migration pass, a slot moving to the new form at its first purge, and a truncate
  reopens the stop to −1 while it cuts the files so that a crash at any point is the
  torn stop recovery already rebuilds; the checks that read the disk and the file work
  run on the replayer thread, the checks before any catalog write, so a refused command
  writes nothing; there is no `log.retain` key, since no default
  can be right, so retention is the operator's command or script and never a schedule
  the user did not set
  ([ADR 0031](docs/decisions/0031-truncate-purge-and-delete-a-stopped-recording.md)).
- The latency gate's second host is `grip`, a Dell with an Intel Core i7-10700 tuned on
  CPUs 4 to 7, as the `bench (grip)` job in `.github/workflows/ci.yml`
  (`[self-hosted, grip-linux]`, pinned to CPUs 4,5,6, profiles `grip-linux` and
  `grip-linux-unchecked`), and `kip` becomes the soak host (card 159): pinned at
  stock, grip's exclusive claim row held its p99.99 median within 2 ns over three
  processes where kip's moved 46 ns over eight
  ([ADR 0034](docs/decisions/0034-run-the-gate-on-grip-and-the-soak-on-kip.md),
  Proposed; `bench (kip)` runs beside grip's job until grip's has been green over a
  handful of pushes). `bench/host/setup-ubuntu.sh` now stops and masks the twelve
  timers a stock Ubuntu Server starts jobs from, `sysstat-collect` every ten minutes
  among them, and `bench/host/check.sh` prints how many timers are active and fails
  when one of the twelve is; applied on `grip` at its set-up and on `bench` and `kip`
  on 2026-10-31 (card 170; [Set up a bench host](docs/how-to/set-up-a-bench-host.md),
  "Updating the host").
- A replay of a recording that stopped at its start position, from that position,
  ends at once: `replay ready`, then `replay stopped` at the position with reason 0,
  and `cavalry replay` prints `0 messages`, where the driver refused it with error 12
  (storage space) because the recorder keeps no segment file for an empty recording.
  The replayer opens no file for a replay with nothing to play
  ([ADR 0035](docs/decisions/0035-end-a-replay-with-nothing-to-play-at-once.md); card
  165, found by `just quickstart` on 2026-10-29).
- `bench/host/setup-ubuntu.sh` installs `cavalry-bench-irqs.service`, which binds every
  device interrupt a driver bound itself to the housekeeping CPUs once the network is
  up, and `bench/host/check.sh` lists those interrupts and fails when one names an
  isolated CPU. On `grip`, Intel's Wi-Fi driver had given each receive queue one CPU,
  the isolated ones included, so the runner's own traffic during a job interrupted the
  publisher's and the subscriber's CPUs and one one_way run in about twenty read 17 to
  64 µs at p99.99; bench's and kip's isolated CPUs took no such interrupts. Applied on
  all three hosts on 2026-10-31 (card 159; [Set up a bench host](docs/how-to/set-up-a-bench-host.md),
  "Updating the host").
- `grip`'s first baselines, `grip-linux` and `grip-linux-unchecked`, recorded from
  master's three processes at 0782ec5 (run 41196273792, attempts 3 to 5), the host's
  first with its Wi-Fi interrupts off the isolated CPUs, and joined by a fourth, this
  change's own run, which read the checked client claim row at 133 ns against the
  three's slowest 118 (ADR 0033): the exclusive claim row's slowest run 92 ns at p99.99
  over runs of 73 to 92, the client row's 138, the one_way rows 423 to 720. The
  `bench` host's two re-recorded from the same three runs after the two host changes
  of the day ended its tree (ADR 0033): twelve rows move by a step or less and four
  tighten by more than one, the checked concurrent claim row 169 to 150 ns, the checked
  recorded claim row 339 to 310, the unchecked recorded claim row 350 to 330 and the
  unchecked `one_way_32_client` row 340 to 290, as the twelve-process band gives way to
  three
  ([ADR 0034](docs/decisions/0034-run-the-gate-on-grip-and-the-soak-on-kip.md); cards
  159 and 170).
- A replay of a live recording ends on the recorder's word: when the recorder reports
  the stop, the conductor hands the replayer the stop position and the replay ends
  there with reason 0 in the replayer's next cycle, where it read the catalog once a
  second and, standing at a segment boundary, could trust a freed and reused counter
  past the stop and fail with reason 3. The replay publications, live or lingering
  after their replay ended, are bounded at 128, twice the replays registry; a `start
  replay` past it is refused with error 10 naming them. `cavalry replay --from start`
  names a recording's start position without knowing it, alone or with `--follow`, and
  is refused with `--to`, whose length needs the position; the client's full replay
  start queue is `ClientError::ReplayQueueFull` (reason `replay-queue-full`, explained
  in the replay how-to), not an error that blamed the driver; and the replays bound has
  one definition, in `cavalry-proto`
  ([ADR 0036](docs/decisions/0036-hand-the-replayer-the-stop-and-bound-the-replay-publications.md);
  card 160).
- The harness reads a coarse counter's clock step from its jump: when most pairs of
  consecutive readings show no advance, the counter moves less often than the harness
  reads it, and the step is the smallest frequent advance rather than the divisor of
  the advances, which read 1 ns on an Apple silicon laptop whose clock resolves 41 ns
  (now `clock step 41 ns (41 ticks)` there); the bench hosts' steps are unchanged
  ([ADR 0037](docs/decisions/0037-read-a-coarse-counters-step-from-its-jump.md); card
  154).
- ADR 0031 is Accepted, with the four amendments its review asked for: the client
  protocol moves to version 3 with `truncate recording` (261), `purge segments` (262)
  and `purge recording` (263), error code 24 `recording busy` and a registry of the
  commands in progress (64), and the catalog to version 1, whose descriptor carries a
  retained position under its own checksum, read by a two-range rule so that a slot in
  either form holds and a directory nobody has purged still opens under a version 0
  driver. The spec pages, both vector sets, `cavalry-proto`'s commands and
  `cavalry-log`'s layout follow; `counters.toml` gains `recording.truncated`,
  `recording.segments_purged`, `recording.deleted`, `recording.retention_failed` and
  the `recording.bytes` gauge. The driver decodes the three commands and refuses them
  with error 11 until the change that implements them lands
  ([ADR 0031](docs/decisions/0031-truncate-purge-and-delete-a-stopped-recording.md);
  card 95).
- ADR 0034 is Accepted: `grip` is the latency gate's second host and `kip` the soak
  host. `bench (grip)` is a required check of `master`, `bench (kip)` is gone from CI
  after three green pushes with grip's baselines in place, and `kip`'s baselines stay
  in `bench/baseline.json` as the record of its run as the second host. The three
  hosts' exclusive claim row, from their baselines: grip holds its median within 3 ns
  across processes, bench within one 10 ns step, kip wanders by 46 ns
  ([ADR 0034](docs/decisions/0034-run-the-gate-on-grip-and-the-soak-on-kip.md); cards
  159 and 168).
- The driver truncates, purges and deletes a stopped recording: `truncate recording`
  cuts the segment file and the time index at a position and rewrites the stop, `purge
  segments` moves the retained position and removes the segment files before it, one
  per duty cycle, and `purge recording` removes every file and marks the slot deleted;
  each counts in its counter. A recording that is live, read by a replay or under
  another command is refused with error 24, a slot that is not a valid recording with
  21, a position outside its rule with 23, and a file the driver cannot read, cut or
  remove with 12, after which the slot is repaired from its files; a `start replay` of
  a recording under a command is error 24, counted in `replay.start_failed`. Recovery
  rebuilds a retained group torn by a crash from the files and removes a segment file
  before the retained position, counted in `recording.recovered` and
  `recording.files_removed`. `cavalry doctor --log-dir` gains `log-directory-space`,
  which under a tenth of the log directory's filesystem free names the stopped
  recording a `purge segments` frees the most of and the command, and
  `recording-over-half`, which names a recording over half the filesystem, live by its
  `recording.bytes` gauge or stopped by its descriptor. The client API and the
  `cavalry record` forms follow in the next change
  ([ADR 0031](docs/decisions/0031-truncate-purge-and-delete-a-stopped-recording.md);
  card 95).
- `cavalry record --truncate <id> --to <position or instant>`, `--purge <id> --before
  <position or instant>` and `--delete <id>` cut, purge and delete a stopped recording;
  an instant is resolved through the time index as `replay` resolves one, and for
  `--before` rounded down to the segment base at or before it, printed, so that no
  byte recorded after the instant goes. The client API gains
  `Cavalry::truncate_recording`, `purge_segments` and `purge_recording`. The two
  doctor findings name the `cavalry record` commands to send; the record how-to has
  the three as steps 4 to 6; the glossary has retained position, truncate recording,
  purge segments, purge recording and recording busy
  ([ADR 0031](docs/decisions/0031-truncate-purge-and-delete-a-stopped-recording.md);
  card 95).
- A retention command whose catalog write fails is refused with error 12 and its slot
  repaired as after a file error, so a truncate's failed last write never leaves the
  recording reading live over files already cut
  ([ADR 0038](docs/decisions/0038-repair-a-retention-commands-slot-after-a-failed-catalog-write.md);
  card 95).
- A soak host: `scripts/soak.sh` runs a driver recording a steady stream for days,
  samples `cavalry doctor` and the counters file every minute, rotates the recording
  every hour and purges and deletes by the rotation, stopping cleanly on SIGTERM and
  exiting 1 when the program or the driver ended the run on its own; the
  stream comes from `crates/cavalry/examples/soak.rs`, which publishes at a fixed rate
  and reads every message back once and in order. `docs/how-to/set-up-a-soak-host.md`
  sets the host up, `kip`, with a volume for the log directory and a systemd service,
  and says why the user must linger: logind removes a user's shared memory, the
  driver's files among them, when the user's last session ends, which the driver's
  how-to now names under "When it does not work"
  ([ADR 0034](docs/decisions/0034-run-the-gate-on-grip-and-the-soak-on-kip.md); card
  159).
- ADR 0039, Proposed: the third slice is publish/subscribe over UDP unicast between two
  hosts on the same API as IPC, in four features (cards 179 to 182): the transport
  specified first, Aeron's control frames, log buffer version 1 and client protocol
  version 4 under an ADR a person accepts; the sender thread; the receiver thread and
  the image, with the fault-injection gate for loss, reordering and duplication; then
  the UDP rows on the two bench hosts, a cross-host round trip in the gate, and the
  ten-minute path publishing over UDP. Multicast, the min and tagged strategies, kernel
  bypass and encryption wait for later slices. The cross-host rows need the cable and
  the clock link moved to `grip`, by hand, before the fourth feature starts
  ([ADR 0039](docs/decisions/0039-build-udp-between-hosts-third.md); card 183).
- ADR 0039 Accepted: Rjae accepted the third slice as proposed on 2026-10-31; card 179,
  the UDP transport's specification, is the next feature
  ([ADR 0039](docs/decisions/0039-build-udp-between-hosts-third.md); card 183).
- The review loop's fixer commits each blocker as that blocker's test passes and pushes
  as it goes, so a run that ends early leaves what it finished on the pull request; its
  comment says which gates ran on the head it left, and the four gates still run on the
  last head and in CI. A review whose only blocker is the pull request body is fixed by
  editing the body, and the run asks for the review of the unchanged head as it does
  for a push, instead of failing for want of a commit (issue 11). The agent's `just
  lint-docs` runs over CI's range, the whole branch. `docs/how-to/implement-a-feature.md`
  and the `/pr` skill say when a card's change is more than one pull request: about a
  thousand changed lines (card 178).
- ADR 0040, Proposed: the UDP transport's wire format, Aeron's control frames field for
  field (setup, status message, NAK, RTT measurement, the heartbeat as a data frame of
  length 0) with the sender's and the receiver's rules and Aeron's values, the channel
  URI `cavalry:udp?endpoint=<host>:<port>` with `interface` as its one option, log
  buffer version 1 with the image type and the receiver window, and client protocol
  version 4 with the `cavalry:udp` channel, the channel status indicator id and error
  codes 4 and 9; the pages, their vectors and the two crates land with the acceptance
  ([ADR 0040](docs/decisions/0040-adopt-aerons-transport-frames-as-the-udp-transport.md);
  card 179).
- ADR 0040 Accepted: the UDP transport's wire format is specified. `spec/udp.md`
  version 0 has Aeron's control frames field for field, the setup frame, the status
  message, the NAK, the RTT measurement and the heartbeat, the sender's and the
  receiver's rules with Aeron's values, the channel URI `cavalry:udp?endpoint=<host>:<port>`
  with `interface` as its one option, and 96 vectors; `spec/log-buffer.md` version 1
  adds the image type and the receiver window length; `spec/client-protocol.md` version
  4 accepts a `cavalry:udp` channel, adds the channel status indicator id to the three
  ready events, error codes 4 and 9, two endpoint registries and a 16384-counter file.
  `cavalry-proto` reads and writes the frames, walks a datagram and parses a channel,
  fuzzed; `cavalry-shm` reads and writes version 1 logs and inserts frames into an
  image with a loom model. The driver refuses a `cavalry:udp` channel with code 11 and a
  message naming the sender's change until card 180 lands, and a malformed one with
  code 1 and the reason. A version 3 client closes on a version 4 driver's first
  `publication ready`; restart clients before the driver. The soak host's samples
  double with the counters file, to about 9 GB a day
  ([ADR 0040](docs/decisions/0040-adopt-aerons-transport-frames-as-the-udp-transport.md);
  card 179).
- ADR 0041, Proposed: the UDP sender is the driver's fourth dedicated thread,
  `DriverThread::Sender`, linked to the conductor by two bounded queues as the recorder
  is, owning the send endpoints' sockets and each publication's send state; the socket
  calls `std` lacks come through `nix` 0.31 (`socket`, `uio`, `net`): `sendmmsg` per
  burst on Linux and `sendmsg` per datagram elsewhere, `recvmmsg` and `recvmsg` for the
  control frames, `SndBuf` and `RcvBuf` read back into the endpoint's counters, none of
  them allocating per call; the dependency needs Rjae's approval before it exists
  ([ADR 0041](docs/decisions/0041-send-from-a-sender-thread-through-nix.md); card 180).
- ADR 0041 Accepted: a `cavalry:udp` publication reaches the wire. `add publication` on
  `cavalry:udp?endpoint=<host>:<port>` resolves the host once (code 9 when it does not),
  opens the channel's send endpoint (code 4 when the socket cannot be opened, bound or
  connected; 64 endpoints, code 10 past them, and code 10 when the sender's queue has
  no room), creates the log with the UDP sizes and names the endpoint's
  `channel.status` counter in `publication ready`; the driver's fourth thread, the
  sender, sends setup frames until a status message answers, data in bursts of whole
  frames up to the sender limit in one `sendmmsg` per burst on Linux and one `sendmsg`
  per datagram elsewhere, heartbeats when idle and with EOS after the close, and the
  frames a NAK names; the publisher reads connected from the first status message and
  its limit runs a publication window ahead of the sender position; a closed
  publication lingers until the receiver acknowledges the end of stream or five seconds
  pass, and the last publication's close closes the endpoint. The counters `sender.*`
  (fifteen, with `sender.position` and `sender.limit` per publication),
  `publication.connected` and `publication.disconnected`, `channel.opened`,
  `channel.closed` and the endpoint's five, and `receiver.receive_failed` are in
  `counters.toml` with the publication connection and endpoint state machines.
  `cavalry-driver` depends on `nix` for the socket calls `std` lacks.
  `TermReader::block_from` scans a block from any position. `spec/udp.md`, "The
  sender", cleans a term behind the sender position so the resend window stays, and
  `spec/client-protocol.md`'s `add publication` names the sender's queue as a code 10;
  the receiver, the image and `start recording` over UDP follow with card 181
  ([ADR 0041](docs/decisions/0041-send-from-a-sender-thread-through-nix.md); card 180).
- The client's tests drive a `cavalry:udp` publication against a receiver by hand on the
  loopback, and an allocation gate holds the send path at zero allocations per message
  under the counting allocator, alone in its process (card 180).
- `Driver::start_with_threads` names a fourth thread, `DriverThread::Sender`, which
  parks while it holds nothing to send, as the replayer does with no replay; the bench
  places it on the housekeeping CPU beside the recorder and the replayer until the UDP
  rows give it a core (card 182).
- `cavalry doctor` names a `cavalry:udp` publication no receiver has answered
  (`udp-publication-not-connected`, from a `sender.limit` of 0 and the endpoint the
  label names) and a send endpoint's socket buffer the host capped
  (`udp-socket-buffers`: a send buffer below one datagram of the MTU, Aeron's rule, or
  below a burst on Linux, where one `sendmmsg` hands the socket sixteen; a receive
  buffer reading back less than a host that granted the 131072 asked reads back, twice
  that on Linux), each naming the sysctl of the driver's platform that moves it,
  `net.core.wmem_default` for the send buffer the driver never sets, and the remove,
  wait the linger, add again step that opens a new socket; lists every send endpoint
  (`note udp-endpoint`); and reads a rising `receiver.receive_failed` on an unanswered
  endpoint as the kernel's port unreachable, not a starved socket, from the counters
  file alone
  ([ADR 0039](docs/decisions/0039-build-udp-between-hosts-third.md),
  [ADR 0041](docs/decisions/0041-send-from-a-sender-thread-through-nix.md); card 180).
- ADR 0042 Accepted: the UDP receiver is the driver's fifth dedicated thread,
  `DriverThread::Receiver`, linked to the conductor by two bounded queues as the sender
  is; it rebuilds an image through `cavalry-shm`'s image writer and two bounded scans of
  the frame length word, 1 MiB of term per image per cycle, NAKs the gap they find, keeps
  its readers, every subscription's position and a recording's, to set the status
  message's consumption position and to clean a term behind the slowest, and finds a
  datagram's session in a hash table of 4096 records. Three spec pages are amended
  within their versions, none changing a byte on the wire: `spec/udp.md`, where a
  status message whose frame length is 44 in a datagram shorter than 44 bytes is
  `length`, with a vector; a committed frame the window does not cover whole counts
  `sender.flow_control_limited`; an interface keys a receive endpoint's channel and
  binds nothing; the rebuild scan runs on every cycle on which the high-water mark is
  past the rebuild position, bounded at 1 MiB of term per image; a recording of an
  image is one of its readers, for the status message's trigger and consumption
  position and for the cleaning; an RTT measurement for another receiver counts
  `receiver.dropped_unwanted`; `start recording` records one log per command, a
  publication or an image, the lowest registration id first; and a recording of an
  image stops when the image is retired, before its log is removed.
  `spec/log-buffer.md`, where the receiver window and the cleaning of an image read the
  slowest reader's position, a subscription's or a recording's. `spec/client-protocol.md`,
  where `add subscription` over UDP is code 10 when the receiver's request queue has no
  room, `start recording` over UDP answers 20 and 22 counting images, and `start replay`
  over UDP stays code 11 and is a card of its own
  ([ADR 0042](docs/decisions/0042-rebuild-an-image-on-a-receiver-thread.md); card 181).
- `cavalry-shm`: `ImageWriter::scan` walks an image's frame length words from a
  position to the high-water mark, bounded in bytes per call, and reports the rebuild
  position, the next frame after a gap and where it stopped, so that the driver's
  receiver finds the gap a NAK names in bounded work per cycle
  ([ADR 0042](docs/decisions/0042-rebuild-an-image-on-a-receiver-thread.md); card 181).
- A `cavalry:udp` subscription receives its stream. `add subscription` on
  `cavalry:udp?endpoint=<host>:<port>` resolves the host once (code 9 when it does
  not), binds the channel's receive endpoint (code 4 when the socket cannot be opened or
  bound, and code 4 saying so when the channel's previous endpoint is still closing with
  the receiver; 64 endpoints, code 10 past them, and code 10 when the receiver's queue
  has no room) and answers `subscription ready` with the endpoint's `channel.status`; a setup
  frame from a sender creates an image under `images/` with a registration id of its
  own, announced with `available image` and the sender's address as the source
  identity, which a subscriber reads as any log while the driver's fifth thread, the
  receiver, fills it: frames inserted by term offset within the window the last status
  message set, duplicates changing nothing, a gap NAKed after the NAK delay and every
  NAK retry and nothing delivered past it until it is filled, status messages on the
  three triggers, a heartbeat with EOS ending the stream, and an image retired when its
  stream ends, when it goes quiet for the liveness timeout or when its last subscription
  leaves, with `unavailable image` and the log unlinked; a session record in one of four
  states, pending, in progress, with an image or on cool-down, in a table of 4096, keeps
  a second setup or a late retransmit from creating a second image. The 20 `receiver.*`
  counters, `image.hwm_position` and `image.rebuild_position` per image, and the image's
  state machine, `image.created`, `image.ended`, `image.timed_out`, `image.unsubscribed`
  and `image.removed`, in `counters.toml`. `start recording` on a `cavalry:udp` channel
  records a publication sending on it or an image received on it, the recording one of
  the image's readers. `start replay` on a `cavalry:udp` channel stays code 11, naming
  card 192 ([ADR 0042](docs/decisions/0042-rebuild-an-image-on-a-receiver-thread.md);
  card 181).
- `DriverThread::Receiver` names the fifth thread to the `start_with_threads` hook; the
  bench places it with the housekeeping threads until card 182's rows give it a core.
- The client's tests drive a `cavalry:udp` subscription against a real driver through a
  shim on the loopback that drops every seventh data datagram, duplicates every fifth
  and holds every third until the next has gone: four thousand messages arrive once and
  in order, the gaps NAKed and mended, and the close delivers EOS and the image's end;
  a late subscription elicits the setup; a recording of an image on a second driver
  replays byte for byte; and an allocation gate holds the receive path at zero
  allocations per message under the counting allocator, alone in its process (CLAUDE.md,
  gate 3 for the wire; card 181).
- `cavalry doctor` reads two more `cavalry:udp` findings from the counters file alone:
  loss on an image (`udp-image-loss`: `image.hwm_position` past `image.rebuild_position`,
  the gap's bytes and the counters that say whether it is being mended) and a receive
  endpoint with no image (`udp-subscription-no-image`: no sender's setup frame reached
  the port for a stream a subscription wants, with what to check); the endpoint note
  and the capped receive buffer's finding say send or receive endpoint and the receive
  endpoint's cost ([ADR 0042](docs/decisions/0042-rebuild-an-image-on-a-receiver-thread.md);
  card 181).
- The receiver's id in every status message is drawn through the standard library's
  `RandomState`, seeded from the operating system, as the spec's "random i64" says,
  where it mixed the clock and the process id; `cavalry doctor`'s
  `udp-subscription-no-image` prints the driver-wide `image.created` and `image.ended`
  and says what they settle, a stream that never came told from one that ended while
  the subscription stayed on a driver with one receive endpoint and no earlier stream,
  the checks for a stream that never came kept on any other, and its endpoint note
  calls an endpoint that is closing with nothing on it an endpoint; the shim test
  asserts the image's end of stream lands where the stream stopped (the review notes of
  card 181's pull requests; card 195).
- ADR 0043: `start replay` takes a `cavalry:udp` replay channel, the replay's
  publication put on the wire by the driver's sender as a client's `cavalry:udp`
  publication is, with the recording's term length and MTU; for the replay connect
  timeout the replay has a subscriber while its publication is connected, as
  `spec/udp.md`, "The sender", defines it; the sender holds a status message's term
  offset, and a NAK's term offset and range, against the publication's own term, since
  a replay's keeps its recording's, which `sender.status_messages_rejected` and
  `sender.naks_ignored` now name; `replay.position` and `replay.not_connected` explain
  the UDP case from `sender.position`, `sender.limit` and the publication's connection;
  and the sender's bounds count a replay's publication beside a client's, four counters
  per replay publication. `spec/client-protocol.md`, "Commands", "Events", "Liveness and
  timeouts" and "Sizes", and `spec/udp.md`, "The sender" and "Counters", say so, and
  error code 11 for a `cavalry:udp` replay channel, ADR 0042's one open point, is
  withdrawn; the implementation follows in its own change
  ([ADR 0043](docs/decisions/0043-replay-a-recording-over-a-udp-channel-through-the-sender.md);
  card 192).
- `start replay` takes a `cavalry:udp` replay channel: the replay's publication is put
  on the wire by the driver's sender as a client's `cavalry:udp` publication is, from
  the recording's start position or a position inside it, with the recording's term
  length and MTU, so that a subscription on that channel's endpoint on another host
  reads the recording in order at the recording's positions; the replay ends and
  lingers as over `cavalry:ipc`, it has a subscriber for the connect timeout while its
  publication is connected, and the send endpoints registry, the counters file and the
  sender's queue refuse it with code 10, a refused socket with code 4, each leaving
  nothing behind. The sender now checks a control frame's shape against the largest
  term and its offsets against the publication's own term, as the receiver does, since
  a replay's publication keeps its recording's term, and its bounds count a replay's
  publication beside a client's. Error code 11 for a `cavalry:udp` replay channel is
  gone, and so is the last command that refused the transport
  ([ADR 0043](docs/decisions/0043-replay-a-recording-over-a-udp-channel-through-the-sender.md);
  card 192).
- `cavalry replay --channel <uri>` plays a recording to a `cavalry:udp` channel's
  endpoint, on this host or another, and prints the summary alone; it needs `--stream`,
  the stream the subscriber there reads. It exits 1 after the summary line when no
  subscriber on the endpoint answered the replay within the replay connect timeout,
  5 s, so a script sees a replay that delivered nothing fail, and exits 1 naming the
  reason, with no summary, when its client closes before the replay ends, the driver
  gone among the reasons. `just replay-check` no longer fails when the
  time index resolves its instant to the padding frame's own position, where the first
  line is 64 bytes past it
  ([ADR 0043](docs/decisions/0043-replay-a-recording-over-a-udp-channel-through-the-sender.md);
  card 192).
- ADR 0044 is accepted: the bench is to measure UDP with one message in flight, on the
  loopback in rows every pass runs and across the direct cable between `bench` and
  `grip` in a pair of jobs that meet over it, the round trip gated against `bench`'s
  baseline alone and the one-way reported beside the clock offset; the ten-minute
  path's program is to gain a UDP step on the same stream and `doctor` the interface
  MTU check, each in its own change. The set-up page's "Further hosts" now describes
  `bench` and `grip` with the link's record, and its firewall step the reply path a
  stateless ruleset must open
  ([ADR 0044](docs/decisions/0044-gate-udp-on-the-two-bench-hosts.md); card 182).
- `grip` selects `bench-link` as its clock source: `noselect` on its Ubuntu pool
  lines, which carried `prefer` too and outranked the link by stratum, so `chronyc
  tracking` reads the link and the one-way row across the cable carries the link's
  offset, a standard deviation of 51 ns on 2026-11-04 against 863 ns while the pools
  steered the clock; the set-up page's clock step has the line (ADR 0044's Revisit;
  card 182).
- The bench gains the UDP rows: `claim_commit_32_udp` and `one_way_32_udp` take the
  client rows' path over `cavalry:udp` on the loopback through the driver's sender and
  receiver, one message in flight, a tenth of `--messages` per run, on both bench
  hosts, whose jobs now pin four CPUs, `--pin 8,10,12,14` and `4,5,6,7`, the fourth for
  the receiver; and `udp_round_trip_32` and `udp_one_way_32` cross the direct cable
  between `bench` and `grip` with `--link-here` and `--link-peer` to a peer running
  `--echo`, the new `bench (udp)` job and its `bench (udp peer)`, the round trip held
  to `bench-linux-link` and the one-way reported beside the clock offset the peer job
  prints. The new rows and the new profile gate once their baselines are recorded from
  three of the jobs' processes at one tree, and read `no baseline` until then. The
  harness keeps each benchmark's allocations under its name, prints them under the
  table as `allocations by benchmark`, writes them to the result as
  `allocations_by_benchmark` and names the benchmarks that allocated in the failure
  it exits with, so a run that fails the allocation gate says which row to look at
  ([ADR 0044](docs/decisions/0044-gate-udp-on-the-two-bench-hosts.md); card 182).
- The ten-minute path publishes over UDP: the quickstart program publishes its 1,000
  messages again on `cavalry:udp?endpoint=127.0.0.1:40123`, the same stream through
  the same API, reads them back through the driver's sender and receiver, and prints a
  fourth line, which `just quickstart` checks on Linux and macOS, the third slice's
  acceptance test; the README's status says the first three slices work
  ([ADR 0044](docs/decisions/0044-gate-udp-on-the-two-bench-hosts.md); card 182).
- ADR 0045 is accepted: a padding frame crosses the wire as its 32-byte header alone,
  the last frame of its datagram, its length checked against the term and counted by
  its aligned length, and the receiver writes the header and nothing after it. Before
  it, a `cavalry:udp` stream whose frame length did not divide the 16 MiB term stalled
  at the first term end, the receiver rejecting the padding header and NAKing it for
  ever; every body of 32 or 8 bytes divided the term, so no test had met it. The spec
  says the rule, the vectors carry it and `cavalry-proto`'s datagram check and
  `cavalry-shm`'s image writer follow it
  ([ADR 0045](docs/decisions/0045-carry-a-padding-frame-as-its-header-alone.md);
  card 196).
- `cavalry doctor` reports `udp-interface-mtu` on Linux when an endpoint's address
  routes over an interface whose MTU is below 1436 bytes, the stream's datagram with
  its headers, naming the interface and its MTU; and the new how-to
  [Publish between two hosts](docs/how-to/publish-between-two-hosts.md) is the task of
  a publisher on one host and a subscriber on another, with the channel, the firewall
  and every line `doctor` says when the stream does not connect
  ([ADR 0044](docs/decisions/0044-gate-udp-on-the-two-bench-hosts.md); card 182).
- The fixer and the reviewer of the pull-request workflows run on Opus 5.5 at xhigh
  effort, in `claude.yml`, `review-pull-request.yml` and their briefs' frontmatter: the
  account behind the workflows' token reached its Fable usage limit on 2026-11-04 and
  every reviewer and fixer session died at its first call, while the implementation
  sessions still need Fable; a reviewer from another lab would need API billing to run
  headless, so the loop stays on one action and one token.
- The UDP rows gate on both bench hosts and across the cable: `claim_commit_32_udp`
  and `one_way_32_udp` are recorded in `bench-linux`, `bench-linux-unchecked`,
  `grip-linux` and `grip-linux-unchecked`, and `bench-linux-link` is recorded for
  `udp_round_trip_32`, gated, and `udp_one_way_32`, reported, each from the three
  processes at the tree of 08ce56c, pull request 106's run and attempts 1 and 2 of
  master's run 41830565569, every process the tree had
  ([ADR 0033](docs/decisions/0033-record-a-bench-baseline-from-every-process-at-one-tree.md)),
  so the rows and the profile that read `no baseline` above are judged from this
  change on. The offset beside the one-way row moves from the peer job's print on
  `grip`, whose `chronyc sourcestats` line is the link's own error, nanoseconds, to
  the "System time" line of `chronyc tracking` on `bench`, the residual chronyd has
  still to apply to `bench`'s clock against the public pools, hundreds of
  microseconds, which the `bench (udp)` job prints after the run: `grip` follows the
  time `bench` serves, the raw clock corrected by that residual, while the harness
  stamps with the raw clock on each host, and the line's wording is its sign, the row
  reading the path plus the line on a "slow of NTP time" day and the path minus it on
  a "fast" one ([Run the bench](docs/how-to/run-the-bench.md), step 5;
  [Set up a bench host](docs/how-to/set-up-a-bench-host.md), the clock; card 182).
- [Publish between two hosts](docs/how-to/publish-between-two-hosts.md), followed once
  between `bench` and `grip` on 2026-11-04, now says two things it did not: a driver
  started over SSH on Linux loses its directory when the user's last session ends unless
  the user lingers, the logind default, so the page asks for a session that outlives the
  driver, through the checks that read its directory;
  and `cavalry doctor` prints none of the four counters the page names while the stream
  is healthy, so they are read from the counters file by its layout until the console
  exists, with the values the tutorial's 1,000 messages give (card 182).
- `grip`'s two bench profiles, `grip-linux` and `grip-linux-unchecked`, are re-recorded
  at the tree of 7248621 from its thirteen processes, pull request 109's two runs,
  master's five, pull request 111's three, pull request 113's two and pull request
  114's own, with every gated row's slowest run before and after in the commit and
  the process behind each row that loosened. The unchecked `claim_commit_32_client`
  row had turned `bench (grip)` red on pull requests 102, 103, 106 and 111 at 120 to
  132 ns against a slowest run of 119 ns recorded on 2026-10-31, while the checked
  build did not move and master's own runs at the tree passed. Those reds are not one
  slow run: a whole process sits higher, as pull request 111's first attempt did, all
  twenty-one runs at 119 to 134 ns, where its rerun read 113 to 117. In master's run
  at a718d63 two checked rows stepped up partway through the process and set their new
  slowest runs: `claim_commit_32_recorded` from 126 to 133 ns over its first eleven
  runs to 160 to 171 over the last ten, and `claim_commit_32_client` from 107 to 111
  over its first twelve to 132 to 134 over the last nine. The other seven rows that
  loosened by more than 5 percent did so on one run of one process, 1.3 to 2.3 times
  the median of the row's 273 runs. The host's journal holds nothing in any of the
  thirteen processes' windows but the runner's own line, and its kernel log's only
  events of the afternoon, a snap refresh at 17:14:41 UTC and a packet capture's
  promiscuous mode on the link port at 17:37 to 17:41, fall outside every window;
  card 198 holds all three effects. The trigger in
  [ADR 0033](docs/decisions/0033-record-a-bench-baseline-from-every-process-at-one-tree.md),
  master's own run failing or brushing the gate, did not fire, and a process of a new
  tree never joins an older tree's entry, so the re-record is a person's commit under
  [ADR 0032](docs/decisions/0032-load-the-producer-position-every-two-milliseconds.md),
  made by the owner on 2026-11-04; the rule for a pull request that reads red at a new
  tree while master is green is card 199's (card 182).
- `just bench` names the frame when a measured loop allocates: the harness counts with
  an allocator hook that keeps the first allocation's backtrace and prints it under the
  failure line, frame by frame from the hook to the thread's start, so a run that
  fails the allocation gate says where and not only how many; `stats_alloc` gives way
  to `tracking-allocator` in the harness alone. The count now includes reallocations:
  a measured loop that grows a vector past a capacity it already had fails the gate,
  where before it passed
  ([ADR 0047](docs/decisions/0047-keep-the-first-allocations-backtrace-in-the-bench.md);
  card 176).
- The review loop's fixer run ends the `ci` runs GitHub held on the heads it pushed
  before its last as cancelled, where it left them held, and the `auto merge` run sweeps
  what is still held right before the merge: a held run ended as a failure, with a mail,
  when the branch was deleted at the merge, twenty times in the week to 2026-11-04. And
  the `auto merge` run names its cause when GitHub refuses a merge on a
  branch that moved after the approval: a notice when GitHub has the new head's runs,
  which the loop reviews, and a failure that says what to push when it has none, as on
  pull request 106 (`.github/workflows/auto-merge.yml`, header; card 210).
- The client's replay test no longer reads the replay's image after the drain as if
  it stayed: the driver retires a replay's image once every subscriber has read to the
  end of stream position or the publication linger has passed, as the client protocol
  page says, so the test takes the image's identity from the poll that found it and
  then waits for the image to end or go, which is what the third replay test already
  did; the flake it fixes was the test's race, not the driver's, and
  [Replay a recording](docs/how-to/replay-a-recording.md) now says when the image goes
  (card 185, issue 88).
- ADR 0046, Proposed: the fourth slice is the C ABI and the five language clients over
  it, in six features (cards 204 to 209): the ABI specified first under an ADR a person
  accepts, with Aeron's C client's names and result codes, a committed cbindgen header
  held by `just lint`, a C conformance runner that starts `conformance/`, and two ABI
  rows in the bench; then the Python, Node, Go, JVM and .NET clients, each generated
  from the header and run by `just conformance` on both runners. Invariant 2's
  per-message rules hold the Rust core behind the ABI, under its gate; the code each
  client's generator writes takes no lock, makes no syscall, never awaits, returns
  `Offer`'s codes as values, and makes no allocation of its own per message beyond the
  objects its runtime makes for the crossing, keeping one view per subscription, and one view
  and one buffer claim per publication, across messages where its runtime allows, as
  the ABI's buffer claim is a struct the caller owns and every claim fills, and
  recording with its reason any allocation it cannot avoid; card 205's check in
  `just lint` holds it for locks, `await` and raises, cards 206 to 209 each extend the
  check with their language's forms, and it fails on generated code in a language it
  has no rules for; each card records the rest, and its allocations are counted
  together with the runtime's side; and the runtime's side, its trampoline and the
  objects it makes, may allocate or take the runtime's own lock per message, which
  each client's runner reports beside its one-way p50, p99.99 and max, without a gate.
  Raft is the fifth slice; the first release, with `conformance/upgrade/` and the
  ABI's freeze, is an ADR of its own. Nothing in the
  slice needs a hand on the hosts. `why-cavalry.md`'s "One core, every language" now
  says every client reaches the header through its language's foreign-function
  interface, where it named PyO3 and napi-rs, which bind the Rust crates instead
  ([ADR 0046](docs/decisions/0046-build-the-c-abi-and-the-clients-fourth.md); card 203).
- A publisher that waits for `is_connected()` and then claims reads the limit raised
  for the subscriber or recording that connects it: the driver's conductor stores the
  connected flag's 1 in its limit pass, after the limit's raise, where it set the flag
  as an image joined, a recording started or a status message arrived and raised the
  limit a step later in the cycle. So the claim's `BackPressured` with no subscriber
  behind, which card 187 saw on the macOS gate, is not read. The 0 is still stored
  where the last subscriber, receiver or recording goes, before the limit pass lowers
  the limit, so `BackPressured` comes only while something reads the stream, and a
  publisher at the old limit or the lowered one is told `NotConnected` from that
  moment. The flag holds while the publication stays connected, so a publisher whose
  subscriber reaches the limit while cleaning holds the next raise back reads
  `BackPressured`, with the subscriber at the limit, not `NotConnected`; and a claim,
  which loads the limit before the flag, can read `BackPressured` once when its two
  loads straddle a raise. `spec/log-buffer.md`, "The driver", says the order
  ([ADR 0048](docs/decisions/0048-store-the-connected-flag-after-the-limit.md); card 187).
- ADR 0046 Accepted: Rjae accepted the fourth slice as proposed on 2026-11-05; card 204,
  the C ABI's specification, is the next feature
  ([ADR 0046](docs/decisions/0046-build-the-c-abi-and-the-clients-fourth.md); card 203).
- The reviewer's run has sixty minutes, twice the longest review observed, where
  thirty cancelled four reviews on 2026-11-05 with no verdict and no retry; the
  how-to and the pull request skill say a review takes up to thirty minutes and
  when to add the `review` label (`.github/workflows/review-pull-request.yml`;
  card 213).
- ADR 0051, Proposed: the C ABI, version 0, is the client API as it stands under
  Aeron's C client's names, seven opaque handles, one publication type for both kinds,
  a caller-owned buffer claim that names its publication and its position, so that a
  stale one commits nothing, synchronous adds, Aeron's six result codes with
  `TooLong` as `ERROR` and `CAVALRY_ERR_TOO_LONG`, one table of error codes with the
  driver's on their values from 1 to 99, an error message that keeps its docs anchor
  when it is cut, a refusal of a channel that is not UTF-8 and of an empty directory,
  a frame's position from its image's constants, a poll's fault as a struct, an
  answer for every call made during a claim or a poll, lifetime rules by convention
  with debug builds poisoning what is released, every handle used from one thread at
  a time, and a `cavalry_context_init` that refuses a header of another ABI version;
  its page is `spec/c-abi.md` with the committed
  header as the artefact and vectors from the page's table, cbindgen 0.29.4 is a
  pinned tool of `just lint` and not a dependency, `conformance/c/` is the first
  runner, and two bench rows run through the ABI. The page, the crate, the runner and
  the rows land with the acceptance
  ([ADR 0051](docs/decisions/0051-expose-the-client-api-as-a-c-abi-with-aerons-names.md);
  card 204).
- The driver's replayer removes a purged, truncated or deleted recording's segment
  files without allocating, while the log directory's path is at most 337 bytes, the
  limit `cavalry doctor --log-dir` already checks for the recorder's roll: each file's
  name is formatted on the stack, as the recorder's roll does. `recording.segments_purged`
  now moves one per file as a purge removes it, not by the whole count when the purge
  ends, so the counter reads a running purge's progress, and a purge beside the bench's
  recorded rows adds nothing to the allocation gate's count. `cavalry-log` shares the
  name formatting as `layout::segment_file_name_into` (card 177).
- The `bench (udp)` and `bench (udp peer)` jobs each wait, before their run, until the
  run's other job is in progress, for up to 45 minutes, so the two ends of one run
  meet each other. Before, each host started its end from its own queue: the harness's
  ten-minute wait ended one end whenever the other started more than ten minutes
  later, twice on master on 2026-11-05, and the end that passed had measured against
  another run's end, built from another tree. When two runs' pairs each hold one host
  and wait for each other, the newer run's end fails at once and names the older run.
  A refused token fails the wait at once, an API that does not answer after three
  tries and a wrong job name after a minute, each with its reason. Each failure names
  the re-run that brings both ends back, `gh run rerun <run id> --failed` when both
  failed and the whole run when one passed, since a re-run of one end alone finds its
  partner's earlier result and fails at once saying so. Each of `bench-linux` and
  `grip-linux` names one runner
  (`scripts/wait-for-partner-job.py`; `.github/workflows/ci.yml`;
  [Run the bench](docs/how-to/run-the-bench.md), step 5; card 212).
- ADR 0051 Accepted: Rjae accepted the C ABI as proposed on 2026-11-05, and
  `spec/c-abi.md`, version 0, is its page: eight opaque handles, nine caller-owned
  structs, 58 functions, the six result codes, one table of error codes with the
  driver's below 100, the string, lifetime and thread rules, which claim a struct
  names, a frame's position from its image's constants, and the version check a reader
  runs first; `spec/vectors/c-abi.json`, written by `spec/vectors/c-abi.py`, will hold
  the committed header to the page once `cavalry-ffi`'s test reads it. `spec/README.md` admits an ABI page and its kind of
  vector, and `spec/client-protocol.md` keeps its error codes below 100 for the ABI
  ([ADR 0051](docs/decisions/0051-expose-the-client-api-as-a-c-abi-with-aerons-names.md);
  card 204).
- `CLAUDE.md`'s working rules say which decisions a session makes and which it sends:
  a choice between options is the session's own, on its recommendation, recorded with
  the work, and a `brigade decision` goes to a person only for what needs their own
  hand, a host, a credential, an account, or reverses a decision they made. An ADR,
  one on the wire format, the on-disk log format or the C ABI included, lands Accepted
  on its evidence and names no person to accept it
  ([Implement a feature](docs/how-to/implement-a-feature.md), step 2; card 214).
- The review loop's sweep of the `ci` runs GitHub holds on a fixer's superseded pushes
  deletes each run instead of approving and cancelling it, in the fixer's last job and
  again right before the merge: the approval queued the run into `ci.yml`'s concurrency
  group, which cancelled the head's live run three seconds later (measured on pull
  request 131), so the sweep had to stop while a run at the head was live, which at the
  merge is usual, and what it left held still failed with a mail at the merge (pull
  request 121); a held run accepts a delete, which queues nothing. And the auto-merge an
  approval armed is disarmed by what moves the pull request past that approval: a push
  by a person (`.github/workflows/dispatch-review.yml`), a push by the fixer
  (`.github/workflows/claude.yml`, its last job, before it approves the pushed head's
  held run) and a review that requests changes on the approved head
  (`.github/workflows/auto-merge.yml`), since GitHub's auto-merge survives a push by a
  person with write access and the branch protection requires no review; a head with an
  approval of its own stays armed, and the reviewer's approval of the new head arms it
  again. [Ask the agent to make a change](docs/how-to/ask-the-agent.md) says what
  disarms a merge (card 217).
- `cavalry-ffi` exposes the client API as the C ABI of `spec/c-abi.md`, version 0:
  58 `extern "C"` functions over eight opaque handles, the caller-owned buffer claim,
  header values, fault and constants structs, the codes and the thread-local error
  message, built as a shared library, a static library and an rlib, with the header
  `crates/cavalry-ffi/include/cavalry.h` generated by cbindgen 0.29.4 and held to it
  by `just lint`'s new `lint-header` recipe; the crate's conformance test holds the
  header to the page's vectors, its allocation test counts zero across the seven
  per-message functions, and its README's example calls the ABI from Rust with an
  embedded driver. `CLAUDE.md`'s definition of the data plane gains the boundary's
  three parts
  ([ADR 0051](docs/decisions/0051-expose-the-client-api-as-a-c-abi-with-aerons-names.md);
  card 204).
- The bench's client rows no longer count the driver's conductor retiring the
  subscriber's subscription inside the measured loop: the subscriber thread hands its
  subscription back with its histogram, as the UDP rows' does, and the publisher closes
  it after the counting window, where dropping it on the thread's way out reached the
  conductor's `drop_subscription`, which allocates, while the window was still open
  once in twenty million messages on the macOS gate; the first backtrace the harness
  printed named the frame ([Run the bench](docs/how-to/run-the-bench.md); card 176).
- A merge conflict anywhere is the session's to resolve: `CLAUDE.md`'s working rules,
  the `pr` skill and the `commit` skill say to keep what both changes meant, run the
  gates, and name the files and the resolution in the commit message or the pull
  request body, where the two skills said to stop and hand it back; rebase, a force
  push and `git merge --abort` as a way out stay out (card 218).
- Removing and adding a subscription on one `cavalry:udp` channel in one client no
  longer needs a retry: an `add subscription` that finds the channel's previous
  receive endpoint still closing waits in the driver, with nothing registered, until
  the receiver has closed it and then runs as it arrived, binding the endpoint again;
  waiting adds hold slots of the subscriptions registry, on `cavalry:ipc` adds as on
  `cavalry:udp` ones, and go with a client that closes first;
  `subscription.add_deferred` counts them and `subscription.add_deferred_waiting` says
  how many wait now; an add still waiting after 5 s, a receiver starved that long, is
  refused with code 4 inside the client's response timeout, counted in
  `subscription.add_deferred_timed_out`, which `cavalry doctor` reports
  ([ADR 0049](docs/decisions/0049-hold-an-add-until-the-closing-endpoint-has-closed.md);
  card 194).
- `conformance/c/`, the first runner of the directory gate 1 names: `quickstart.c`, a
  C11 program over the committed header that checks the ABI version both ways,
  publishes 1,000 messages by claim and commit over `cavalry:ipc` and reads them back
  once and in order with the header's fields checked, records the stream, does the
  same over `cavalry:udp` on the loopback, and replays the recording to another
  stream at the positions the recording holds each frame, computed from the image's
  constants; `run.sh` builds the driver and the library, compiles and links the
  program with the runner's C compiler, and runs it against a driver on a directory
  of its own; `just conformance` runs it after the Rust vector suites, with
  `cavalry-ffi`'s header test among them
  ([ADR 0051](docs/decisions/0051-expose-the-client-api-as-a-c-abi-with-aerons-names.md);
  card 204).
- `just bench` measures the client path through the C ABI, `claim_commit_32_ffi` and
  `one_way_32_ffi`: `cavalry-ffi`'s `extern "C"` functions in the bench's own binary,
  behind the crate's `harness` module, with the client rows' driver, pins, warm-up and
  allocation window, so the two sets of rows differ by the boundary alone; the rows
  join each host's baseline as ADR 0033's rule for a new row has it
  ([ADR 0051](docs/decisions/0051-expose-the-client-api-as-a-c-abi-with-aerons-names.md);
  card 204).
- `cavalry-ffi` takes its reviews' notes: `cavalry_replay_ended` refuses a null
  `position` or `reason` as it refuses any null required pointer; the
  `cavalry_context_init` macro sits inside the header's include guard; `just
  lint-header` shows cbindgen's own output when it fails and says what to do next;
  every handle type is asserted `Send` at compile time, which the subscription
  handle's self-pointing views need an `unsafe impl` for (card 204).
- A claim or an offer on a publication whose client has closed is now
  `Offer::Closed`, `CAVALRY_PUBLICATION_CLOSED` in C, before anything is reserved,
  where one that still fit the publisher limit used to read a position: the driver
  ends the stream at the producer position it loads on `client close`, so such a
  frame could land past the stream's end with no subscriber told of it
  ([log buffer, "Closing"](spec/log-buffer.md); card 204).
- `bench`'s two bench profiles, `bench-linux` and `bench-linux-unchecked`, are
  re-recorded at the tree of 3fe13b4 from its twenty processes, pull request 128's
  four runs, master's five with both attempts of a re-run, pull requests 129's four,
  130's two, 132's one and 134's four, with every gated row's slowest run before and
  after in the commit and the process behind each row that loosened. The checked
  `claim_commit_32_recorded` row had turned `bench (linux)` red four times at that
  tree, master's own run among them, at 330 ns against a slowest run of 310 ns
  recorded on 2026-10-31. Card 216 measured card 177's commit against its parent on
  the idle host, three 21-run processes of each interleaved, and found them not
  separated, the parent reading 320 with runs to 330 as the commit does, so any shift
  at the code is under the gate's one clock step of 10 ns, where CI's own processes at
  the two trees sat about one step apart, and the band rose with the host. Seven rows
  loosen by more than 5 percent: the recorded row to 360 ns; the checked
  `claim_commit_32_client` row to 170 ns, by 25 runs in eight of the twenty processes
  with every process's median at 159 or 160 ns; the unchecked `claim_commit_32_udp`
  and `one_way_32_client` rows, each by one run of one process; and three rows by the
  two whole processes that card 219 holds, where one run of a third process also
  reaches the checked `one_way_32_concurrent` row's new 250 ns. The commit is the
  owner's under ADR 0032 (card 216).
- A pull request that changes none of the bench's tree paths and reads red on a bench
  row, at a tree where master's own runs pass against an entry recorded at an older
  tree, now has a rule: the first such red on a row of a profile is a rerun, which a
  person's session starts, and the second on the same row re-records that profile's
  baseline at the tree from every process at it whose artifact is still kept and
  from every red's record, as a person's commit naming the reds. The second red
  re-records only when no commit since the entry's tree touched the tree's paths
  outside `crates/cavalry-control` and `crates/cavalry`: a data-plane crate, built by
  the harness or not yet, its tests, the harness, its host check or the build.
  Otherwise it is a card on those commits, and the pull request waits for the card's
  answer. A third red on the row,
  or a later one, is recorded the same way and waits on that re-record or card. A
  disturbed run, whose row moved as a whole, counts for nothing and joins no entry,
  and a red read before master's own run at the tree waits for that run. Each red
  that counts is recorded before its re-run in a comment on its pull request that
  carries the attempt's result files and starts with a key that the next session
  lists the repository's comments for (`docs/how-to/run-the-bench.md`, step 4). An
  agent's session that holds a red, the fixer, records it, reruns nothing and
  changes no baseline, and its pull request waits for a person's session. Pull request 111's red on `grip`'s unchecked client row at
  7248621's tree on 2026-11-04 was such a red, with no rule then; pull requests 102,
  103 and 106 read red on the same row at trees of their own, which stay changes
  under ADR 0033 and which this rule does not count
  ([ADR 0050](docs/decisions/0050-re-record-at-a-tree-where-pull-requests-read-red.md);
  card 199).
- The udp pair's wait reads the workflow's runs listed as queued as well as in progress
  when it looks for a crossed pair: GitHub lists a run whose jobs are part queued and
  part in progress under queued, so the wait never saw the other run's end holding the
  partner's host, and on 2026-11-06 two pairs crossed for 38 and 23 minutes until a
  person cancelled one end (card 212).
- The two rows through the C ABI, `claim_commit_32_ffi` and `one_way_32_ffi`, have their
  baselines on both bench hosts, in `bench-linux`, `bench-linux-unchecked`, `grip-linux`
  and `grip-linux-unchecked`, from the three processes at c208279's tree, pull request
  139's run and master's at fa0c352 and 5dedadf, as a row added by hand to an entry that
  already exists: each percentile the largest over the processes, no runs list, and the
  compared value the slowest of the 63 runs. The rows are gated from here on (card 204).
- The Python client, `clients/python`, generated from the committed C header by
  `clients/generate.py` (`just generate-clients`): a `ctypes` binding over
  `libcavalry_ffi` that refuses a library of another ABI version when it loads it,
  before any other function, and the client's own code, a `Client` that is a context
  manager and may be shared between threads, a `Publication` whose `try_claim` and
  `offer` return the position or the result code and whose `offer` takes `bytes`, a
  `Subscription` polled with a callable fragment handler that every delivered fragment
  reaches, a `Recording` and a `Replay`; a call the ABI refuses during a claim or a poll
  leaves the client's state as it was; `just lint` regenerates the package and reads its
  per-message functions, and the package's functions they call, for Python's locks,
  `async def`, `await` and `raise`; `just conformance` runs `conformance/python/`, the
  ten-minute path's shape through the client and the README's example, with a report
  of its one-way latency over 100,000 messages and its allocations per message
  ([clients/python/README.md](clients/python/README.md); ADR 0046, card 205).
- `scripts/bench-compare.py --join` adds a process to an entry that holds a row added
  by hand, one with no `p99_99_ns_runs` list (`docs/how-to/run-the-bench.md`, step 4):
  the row keeps no list, each percentile the larger of the row's and the process's and
  `p99_99_ns` the slowest run of both. Before, the join padded the row with its p99.99,
  sliced it per process and exited with "has 0 runs where the harness setting is 21"
  for every process after the first (card 221).
- The Node client, `clients/node`, generated from the committed C header by
  `clients/generate.py node` (`just generate-clients`): a native addon in C over N-API,
  built by `npm install` against the header and linked with `libcavalry_ffi.a`, so the
  package has no runtime dependency, that refuses a library of another ABI version when
  the package loads, before any other function; and the client's own code, typed by
  `index.d.ts`, a `Client`, a `Publication` whose `tryClaim` and `offer` return the
  position or the result code and whose `claim` is a `Buffer` over the log, a
  `Subscription` polled with a fragment handler that every delivered fragment reaches,
  the body a `Buffer` into the log for the call and the header's `reservedValue` a
  `BigInt`, exact for any int64 a publisher sets, whose `poll` throws `HandlerError`
  with the counts when a handler threw or the runtime kept a fragment from the
  handler, a `Recording` and a `Replay`; `buffersHeld()`, the `Buffer`s, received
  bodies and claims' views, whose native objects Node frees only when its event loop
  turns, which a program that runs for long lets turn between batches; a call
  the ABI refuses during a claim or a poll leaves the client's state as it was; `just
  lint` regenerates the package and reads its per-message functions, and the package's
  functions they call, for JavaScript's `async`, `await`, `Promise`, `.then`, `throw`
  and `Atomics.wait`, and the addon's per-message C, the trampoline, the `Buffer`s'
  finalizer, `poll`, `headerField`, `view`, `detach` and the wrappers of the claim, the
  reserved value, the commit, the abort and the offer, for C's locks
  (`pthread_mutex_*`, `pthread_rwlock_*`, `mtx_*`, `uv_mutex_*`, `uv_rwlock_*`,
  `napi_*threadsafe_function*`) and raises (`napi_throw*` and `napi_fatal_*` outside
  the argument readers); `just conformance` runs `conformance/node/`, the ten-minute
  path's shape through the client and the README's example, with a report of its
  one-way latency over 100,000 messages and its allocations per message
  ([clients/node/README.md](clients/node/README.md); ADR 0046, card 206).
- The Go client, `clients/go`, generated from the committed C header by
  `clients/generate.py go` (`just generate-clients`): the module
  `github.com/appshapes/cavalry/clients/go` over the header through cgo, linked with
  `libcavalry_ffi.a` and depending on nothing beyond Go's standard library, whose
  `NewClient` refuses a library of another ABI version before any other function; a
  `Client` that goroutines may share, which holds its own mutex around every call on
  its handle and whose `Close` leaves each handle it made to its own `Close`, a
  `Publication` whose `TryClaim` and `Offer` return the position or the
  result code and whose `Claim` is a `[]byte` over the log, a `Subscription` polled
  with a fragment handler that every delivered fragment reaches, the body a `[]byte`
  into the log for the call and a panic recovered and returned by `Poll` as a
  `*HandlerError`, a `Recording` and a `Replay`; a per-message call that fails keeps
  the ABI's code and message in its handle's `Err`, copied in the C call that failed,
  and every other call returns an `*Error` read on the OS thread of the call that
  failed, held with `runtime.LockOSThread`, since the ABI's error is the thread's and Go
  moves goroutines between threads; a call the ABI refuses during a claim
  or a poll leaves the client's state as it was; `just lint` regenerates the module and
  reads its per-message functions, and the functions they call, for Go's `sync`, a lock
  or a wait through a variable or a field (`.Lock()`, `.RLock()`, `.TryLock()`,
  `.TryRLock()`, `.Wait()`), `go`, channels, `select`, `panic` and `make`, `new` and
  `append`, and the C shim's locks, and fails a function that reads the thread's error
  without holding its thread;
  `just conformance` runs the package's test of its subscription table at its bound of
  4,096 with `go test`, then `conformance/go/`, the ten-minute path's shape through the
  client and the README's example, with a report of its one-way latency over 100,000
  messages and its allocations per message, counted exactly by `runtime.ReadMemStats`
  ([clients/go/README.md](clients/go/README.md); ADR 0046, card 207).
- The JVM client, `clients/jvm`, generated from the committed C header by
  `clients/generate.py jvm` (`just generate-clients`): the package
  `com.appshapes.cavalry` over the shared library through Java's foreign function and
  memory API, Java 25 and nothing else, no build tool and no dependency, whose `Abi`
  refuses a library of another ABI version when it loads, before it binds any other
  function; a `Client` whose methods are `synchronized`, so threads may share it, a
  `Publication` whose `tryClaim` and `offer` return the position or the result code and
  whose `claim()` is a `MemorySegment` over the claimed bytes of the log, one object per
  claim, a slice of a private segment over the address space, a `Subscription` polled with a
  `FragmentHandler` that every delivered fragment reaches, the body a `MemorySegment`
  into the log for the call and the `Header`'s `reservedValue` a `long`, whose `poll`
  throws `HandlerException` with the counts and the first throwable once the ABI has
  returned, a `Recording` and a `Replay`; a call the ABI refuses during a claim or a
  poll leaves the client's state as it was, and a commit, an abort or a reserved value
  after a publication's close answers `ERR_NO_CLAIM`, since the close zeroes the claim
  struct before the ABI frees the handle it names; `just lint` regenerates the package and
  reads its per-message methods, and the package's methods they call, for Java's
  `synchronized`, the locks of `java.util.concurrent`, a lock taken on any receiver, a
  blocking wait, a future, a thread started, `throw` and `new`; `just conformance` runs
  `conformance/jvm/`, the ten-minute path's shape through the client and the README's
  example, with a report of its one-way latency over 100,000 messages and its
  allocations per message ([clients/jvm/README.md](clients/jvm/README.md); ADR 0046,
  card 208).
- The .NET client, `clients/dotnet`, generated from the committed C header by
  `clients/generate.py dotnet` (`just generate-clients`): the namespace `Cavalry`
  over the shared library through P/Invoke with the source-generated marshalling,
  .NET 10 and nothing else, no package reference and no native shim, whose `Abi`
  refuses a library of another ABI version when it loads, before any other function;
  a `Client` whose methods hold its lock, so threads may share it, a `Publication`
  whose `TryClaim` and `Offer` return the position or the result code and whose
  `Claim` is a `Span<byte>` over the log, a `Subscription` polled with a
  `FragmentHandler` that every delivered fragment reaches, the body a
  `ReadOnlySpan<byte>` into the log for the call and the `Header`'s `ReservedValue` a
  `long`, whose `Poll` throws `HandlerException` with the counts and the first
  exception once the ABI has returned, a `Recording` and a `Replay`; a call the ABI
  refuses during a claim or a poll leaves the client's state as it was; `just lint`
  regenerates the package and reads its per-message members, and the package's
  members they call, for C#'s `lock`, the locks and waits of `System.Threading`,
  `async`, `await`, `Task`, `.Wait(`, `.Result`, a thread started, `throw`, `new` and
  an interpolated string; `just conformance` runs `conformance/dotnet/`, the
  ten-minute path's shape through the client and the README's example, with a report
  of its one-way latency over 100,000 messages and its allocations per message
  ([clients/dotnet/README.md](clients/dotnet/README.md); ADR 0046, card 209).
- The Python, Go and Node clients zero a publication's claim struct when they close
  it, so a `commit`, `abort` or `set_reserved_value` after the close hands the ABI a
  struct that names no publication, answered with -1 and `CAVALRY_ERR_NO_CLAIM`, and
  the ABI reads no handle the close freed (`spec/c-abi.md`, "Which claim a struct
  names"); each runner checks the three calls after a close, and the generator's tests
  hold each close to the zeroing. Found by pull request 146's review in the JVM client,
  which card 208 fixed, and fixed in the .NET client before card 209's pull request
  (issue 147; card 222).
- ADR 0052, Accepted: the fifth slice is Raft on the durable log, in eight features,
  one card each: multi-destination cast on `cavalry:udp` as the fan-out, decided over
  one publication per follower; the cluster protocol page under Aeron Cluster's names;
  the replicated log with a commit at a quorum and the service a subscriber in any
  language; the election with gate 3's fault injection; the cluster client through the
  ABI and the five clients; catch-up, snapshots and standby in the open core; a rolling
  upgrade that builds `conformance/upgrade/`; and the cross-host gate with `kip` as the
  third host after card 159's week, the one card that needs a hand on a host
  ([ADR 0052](docs/decisions/0052-build-raft-on-the-durable-log-fifth.md); cards 224
  to 232).
- ADR 0053, Accepted: multi-destination cast on `cavalry:udp`, the fifth slice's
  first feature, specified: `spec/udp.md` moves to version 1 with a publication
  channel `cavalry:udp?control=<host>:<port>|control-mode=manual` whose sender binds
  the control address and sends every datagram to the destinations a client names,
  `fc=max|min` on a publication's channel with `min` the slowest receiver's pace and a
  receiver dropped after 5 s without a status message, and the counters for both;
  `spec/client-protocol.md` moves to version 5 with `add destination` and `remove
  destination` under Aeron's type ids 7 and 8; every frame's version byte stays 0.
  31 channel vectors and 13 client protocol vectors pin the grammar and the layouts,
  `cavalry-proto` parses and encodes them, and the driver answers a control channel,
  `fc=min` and the two commands with error code 11 naming card 225 until its sender
  change lands, and a subscription's channel that names a publication's keys with
  code 1 ([ADR 0053](docs/decisions/0053-add-multi-destination-cast-to-cavalry-udp.md);
  card 225).
- The driver sends a control channel's publications to every destination a client
  adds with `add destination`, binding the control address and sending each burst to
  each destination in turn, a datagram one destination did not take whole going to all
  again and a destination the socket cannot reach holding the others back by nothing;
  `fc=min` keeps a table of at most 64 receivers per publication, the sender limit the
  slowest answering receiver's position plus window, a receiver dropped after 5 s
  without a status message or on end of stream; the counters
  `sender.flow_control_receivers_timed_out`, `sender.flow_control_receivers_full`,
  `sender.flow_control_receivers` and `channel.destinations` explain both, and
  `cavalry doctor` names a control channel with no destination, a `min` publication
  with fewer receivers answering than destinations, a dropped receiver and a full
  table ([ADR 0053](docs/decisions/0053-add-multi-destination-cast-to-cavalry-udp.md);
  `docs/reference/udp.md`; card 225).
- A control channel's closed publication lingers for the linger timeout, 5 s, sending
  heartbeats with EOS and answering every destination's NAKs: a status message with
  the end-of-stream flag from one destination no longer ends the linger for all of
  them, so a slower destination still recovers the stream's tail; on a channel with an
  endpoint the flag ends the linger as before. Under `fc=min` a receiver dropped from
  the table because its stream ended is no longer counted in
  `sender.flow_control_receivers_timed_out`, so a clean close leaves `cavalry doctor`
  with nothing to report, and a status message with the flag adds no receiver to the
  table
  ([ADR 0054](docs/decisions/0054-linger-a-control-channels-publication-for-its-timeout.md);
  `docs/reference/udp.md`; card 225).
- An `add publication`, or a replay's publication, on a channel whose previous send
  endpoint is still closing after its last publication's linger, its socket still
  holding the control address or the interface's port, is answered with code 4 and a
  message saying so and to send the command again after a moment, in place of a
  message about a port in use; an add during the linger uses the endpoint that is
  still open, as before
  ([ADR 0055](docs/decisions/0055-answer-an-add-publication-on-a-closing-send-endpoint-with-a-retry.md);
  card 225).
- Under `fc=min`, a receiver whose stream ended stays in a closed publication's table
  until the linger ends, so `sender.flow_control_receivers` keeps counting it, and
  `cavalry doctor` no longer warns for 5 s after every clean close on a control
  channel that the destinations stopped answering; on a live publication such a
  receiver is still dropped on the next cycle
  ([ADR 0056](docs/decisions/0056-keep-an-ended-receiver-in-a-closed-publications-table.md);
  card 225).
- The C ABI moves to version 1 with `cavalry_add_destination` and
  `cavalry_remove_destination`, each taking the client, the publication and the
  destination channel, and the Rust client gains `Cavalry::add_destination` and
  `remove_destination` by the publication's registration id; the five generated
  clients gain the method on their client object, a package of version 0 refusing the
  library until it is regenerated, as the clients README says; the C runner sends one
  stream to two destinations and checks a duplicate add, an absent remove and a
  destination of the other family ([ADR 0057](docs/decisions/0057-take-the-c-abi-to-version-1-with-destinations.md);
  card 225).
- `just bench` measures multi-destination cast on the loopback, `claim_commit_32_udp_mdc`
  and `one_way_32_udp_mdc`, a control channel under `fc=min` to two subscriptions of the
  driver, and the link pass runs the same rows over the cable to the peer and this host
  at once after the link rows, the peer's `--echo` reading the second stream without
  echoing it; both are reported and never gated until a host change
  gives them cores ([ADR 0052](docs/decisions/0052-build-raft-on-the-durable-log-fifth.md),
  feature 1; `docs/how-to/run-the-bench.md`; card 225).
- `spec/cluster.md` version 0 specifies the cluster protocol before any of it is built:
  the members string and the four streams, the message header with schema 1 and
  version 0, the log's entries, the eight consensus messages, the session protocol, the
  snapshot marker, the election's eighteen states, the quorum and commit position rules,
  the sessions, Aeron's timeouts as constants and what a reader rejects, with 181 vectors
  from `spec/vectors/cluster.py` and a glossary row per term
  ([ADR 0058](docs/decisions/0058-specify-the-cluster-protocol-from-aerons-codecs.md);
  `docs/reference/cluster.md`; card 226).
- `cavalry-proto` reads and writes every message of `spec/cluster.md` in `cluster`, the
  members string and the protocol's arithmetic, allocating nothing, and `just
  conformance` runs its 181 vectors through `tests/cluster_conformance.rs`, with a
  no-panic test on every commit and a `cluster` fuzz target under `just fuzz`
  ([ADR 0058](docs/decisions/0058-specify-the-cluster-protocol-from-aerons-codecs.md);
  card 226).
- `spec/udp.md` version 2 adds the position keys `init-term-id`, `term-id` and
  `term-offset`, which create a publication at a position, and `spec/client-protocol.md`
  version 6 arms a recording: `start recording` on a `cavalry:udp` stream with a live
  subscription and no image answers `operation success` and starts the recording at the
  next image's join position, then answers again with `recording ready`, or with
  `error` when the start fails or when the stream's last subscription goes first and
  drops the armed recording, counted in `recording.armed`, `recording.armed_started`,
  `recording.armed_failed` and `recording.armed_dropped`; `cavalry-proto` parses the
  keys with 16 new channel
  vectors, the driver refuses the keys on a subscription, a destination and a replay
  channel with code 1, the replay's with the reason `position`, since a replay starts
  at its own position, and it creates the log at the keys' position, joins under the
  same keys alone, and arms, starts, fails or drops the recording as the page says
  ([ADR 0059](docs/decisions/0059-create-a-publication-at-a-position-and-arm-a-recording.md);
  card 227).
- The release-notes email's subject is the product and its version, `Cavalry 0.1.0`:
  the highest `version` under `Cargo.toml`'s `[workspace.package]` among the commits
  the email covers, in place of `Cavalry: what's new, October 26 to November 1, 2026`,
  the shape Brigade's email uses too. A preview still starts with `[preview]`, and the
  email's own title still names the dates it covers (card 189).
- The finish line for early testers is drawn: Cavalry is ready for an engineer outside
  AppShapes when version 0.1.0 is published and six conditions hold, each proved by a
  gate or a record: the five slices work, the binary and the five clients install from
  their registries, no known defect lies about delivery, the frozen surfaces are named
  and an upgrade across two published versions has run, a cluster of three has soaked
  for a week, and the README says what is not built. The sixth slice is the first
  release
  ([ADR 0061](docs/decisions/0061-draw-the-finish-line-for-early-testers-at-the-first-release.md)).
  A new page surveys the project from its first commit and gives the roadmap to that
  line, with what waits on a person and an estimate
  ([Where is Cavalry, and what is left before early testers?](docs/explanation/where-cavalry-is-and-what-is-left.md);
  card 234).
- `spec/durable-log.md` version 2 adds the terms file, a cluster member's record of
  recorded terms and its candidate term, with 27 vectors, and `cavalry-log::terms`
  creates, reads, appends to, truncates and stores it, two synced writes for a term
  and one for a vote, each write a crash tears read as the state before it: the
  candidate term has two slots under a checksum each, so a member that crashes while
  it stores a vote restarts with the vote stored before, never with none; the file is
  created with its magic last, so a creation a crash tore is written again; and a
  checksum that fails in an entry, the last one's too, or in both candidate slots, and
  an empty entry before the last, are refused as damage with what to do, the file left
  as it was and no term dropped; ADR 0060 decides the replicated log's shape
  for card 227: the consensus channel one publication per peer, a member's append
  position its recording's synced position, the leader appointed by the members
  string's order until card 228, the keys `cluster.members` and `cluster.member.id`,
  and the service's bounded poll
  ([ADR 0060](docs/decisions/0060-replicate-the-log-with-an-appointed-leader.md);
  card 227).
- The five language runners' handler round no longer fails about one CI run in
  several with "it saw []". The round offered ten messages and polled once; a
  publication can accept an offer before the subscription holds its image, which it
  takes on a poll after the client's conductor hands it over, so that one poll could
  deliver nothing. No message was lost: the ten arrived on a later poll, once and in
  order. The runners now poll until `image_count` is above 0 before the ten offers,
  and `Subscription::poll`'s and `cavalry_subscription_poll`'s documentation says
  what a caller sees and what to do (cards 223, 233 and 235). The
  [publish and subscribe tutorial](docs/tutorials/publish-and-subscribe.md), the
  `cavalry-client` and `cavalry-ffi` READMEs and `examples/quickstart.rs` said
  `not-connected` lasts until the subscription's image joins; they now say it lasts
  until the driver has made the image, which the subscription takes on a later poll.
- `spec/client-protocol.md` version 7 adds a client's counter: `add counter` and
  `remove counter`, Aeron's commands 9 and 10, answered with `counter ready` and
  `unavailable counter`, Aeron's events 3848 and 3849, and error code 5, `unknown
  counter`. A client adds a counter of a type `counters.toml` gives the new scope
  `client`, with a key of at most 112 bytes and a label of at most 124, owns it and
  alone writes its value; the driver frees it when the client removes it, closes or
  is timed out, and holds at most 256. Every version 6 encoding is unchanged; a
  version 6 client closes on the first of the two events, so an upgrade restarts
  the clients before the driver. `cavalry-proto` reads and writes the two commands
  and the two events over 28 new vectors, 143 in all, and the driver answers both
  commands with code 11 until its registry lands, the second of the ADR's three
  changes
  ([ADR 0062](docs/decisions/0062-add-a-clients-counter-with-aerons-counter-commands.md);
  card 227).
- The driver adds and frees a client's counter: `add counter` allocates a record of
  the counters file with the type id, key and label the client gave and answers
  `counter ready`; `remove counter` answers `operation success`, then `unavailable
  counter` to every client, and frees the record; a client that closes or is timed
  out loses its counters the same way. The driver holds at most 256, refuses a type
  that is not a client's with code 11 and another client's remove with code 5.
  `counters.toml` gains the scope `client` and its first counter,
  `cluster.commit_position`, which a cluster member's consensus module will add; the
  code 11 the driver answered both commands with is gone
  ([ADR 0062](docs/decisions/0062-add-a-clients-counter-with-aerons-counter-commands.md);
  card 227).
- The Rust client adds a counter: `Cavalry::add_counter(type_id, key, label)` returns a
  `Counter` the client owns, whose value it alone writes, with `store_release` for a
  position another process loads, `set`, `increment` and `add`; `cavalry doctor` and
  every reader of the counters file see it under its label. The driver frees it when
  the `Counter` is closed or dropped and when the client closes or is timed out, and a
  `Counter` stores nothing once its client is closed. A key or a label past its bound
  is refused before anything is sent. `cavalry` re-exports `Counter`
  ([ADR 0062](docs/decisions/0062-add-a-clients-counter-with-aerons-counter-commands.md);
  card 227).
- A driver's session ids start at a random i32, as `spec/client-protocol.md` has
  always said. The first id came from the driver's clock, in steps of 256 ns, so two
  drivers that read the same clock value as they started, the same microsecond where
  the clock steps by one, chose the same session ids. When both then sent one stream to
  one receive endpoint, as the members of a cluster started together send their
  consensus streams, the receiver held the two publications as one session, answered
  the first, and never answered the second: its publisher read `not connected` for as
  long as it ran, and `cavalry doctor` reported `udp-publication-not-connected` on a
  subscription that was there. On a macOS laptop, 2 of 42 starts of three members
  together did this. The id is now drawn from the operating system's randomness (card
  227).
- A replay that follows a live recording no longer allocates on the driver's replayer
  thread. Once a second the replayer reads the recording's catalog slot to learn
  whether it stopped, and each read built the descriptor's channel and source
  identity as two strings: two allocations a second for every such replay, on a
  thread that copies frames. The replayer now reads the stop alone, through
  `CatalogReader::stop_position` in `cavalry-log`, which runs the checks `get` runs.
  A new allocation gate, `cavalry-client`'s `replay_follow_allocations`, holds three
  seconds of a following replay to no allocation at all (invariant 2; card 227).
- The cluster protocol says how an appointed leader leads: `spec/cluster.md` gains "The
  appointed leader", the path the replicated log takes through the election's states
  until the election is built. Every member canvasses, and the member with the lowest
  id is the one that may lead: it leads where canvass would have it nominate, with no
  ballot, and never while a member that reported holds a log ahead of its own, so a
  leader that lost its log directory does not lead a second time. In leader ready it
  waits for every member it has heard to join its log, for at most 10 s, before it appends the
  term's first entry. A member that would need the catch-up or a truncation fails its
  election and is counted; a leader below a quorum stays the leader and is counted; a
  member leaves the live log when it begins an election, and a follower whose image of
  the log is gone begins one; a member does not restart on a log that holds a term,
  and a cluster is started again as a new cluster, every member on a new log
  directory. A session message with cluster session id −1 is one the leader's own
  process appended, of no session. `cavalry-proto` has the three rules,
  `cluster::appointed_leader`, `cluster::appointed_canvass` and
  `cluster::leader_ready`, with their vectors, and the Counters table names
  `cluster.terms_led`, `cluster.appointed_leader_behind`,
  `cluster.leader_quorum_losses` and `cluster.log_images_lost`. The consensus module is
  a client of its driver, not a thread linked to the conductor by queues
  ([ADR 0063](docs/decisions/0063-run-the-consensus-module-as-a-client-and-lead-by-appointment.md);
  card 227).
- A `Recording` follows its recording's stop. `Recording::stop_position()` says where
  the recording stopped once the driver has sent `recording stopped`, whichever
  client stopped it or whatever ended it, and `position()` and `synced_position()` are
  that position from then on. That position is durable: the catalog's stop, or the
  position last synced when the stop's own writes failed
  ([ADR 0064](docs/decisions/0064-announce-a-failed-stop-at-the-position-last-synced.md)).
  Before this, a handle kept reading the two counters of
  a stopped recording, which the driver frees at the stop and gives to other counters
  a second later, so a position could become another counter's value. Each read now
  checks that the record is still the recording's, by the recording id in its key, and
  returns the last value read from the recording's own record when it is not and the
  stop has not arrived. `MAX_RECORDINGS`, 1,024, moves to `cavalry-proto`, where the
  driver's registry and the client's take it (card 227).
- The Rust client holds an armed recording: `Cavalry::arm_recording(channel,
  stream_id)` returns an `ArmedRecording`, and `ArmedRecording::poll()` returns the
  `Recording` once the driver has started it with the stream's next image, or the
  driver's error when it dropped the armed recording or its start failed. Before
  this, a `start recording` the driver answered by arming was an error that named a
  driver bug, and the second answer was dropped. `Cavalry::start_recording` now
  returns `ClientError::RecordingArmed`, reason `recording-armed`, on such a stream,
  with what to call instead. `cavalry` re-exports `ArmedRecording`. The C ABI is
  unchanged: its call for an armed recording and the error's own code come with its
  next version
  ([ADR 0059](docs/decisions/0059-create-a-publication-at-a-position-and-arm-a-recording.md);
  card 227).
- The driver announces a stop whose own writes or syncs failed at the position last
  synced. A full disk can refuse the stop's index entry, its syncs or its catalog write.
  The recording is still stopped, and `recording.write_failed` counts the failure.
  `recording stopped` now carries the position the recorder had synced before the stop,
  where it carried the position written, which no sync may have covered. So the stop
  position a client reads is durable on every path, and the stop that recovery rebuilds
  at the next open is at or above it. The `stop recording` command is still answered
  with `operation success`
  ([ADR 0064](docs/decisions/0064-announce-a-failed-stop-at-the-position-last-synced.md);
  card 227).
- The driver gives up a recording one of whose syncs failed, and runs no stop for
  it. Before, it ran the recording's stop, whose sync, asked about bytes a sync had
  already failed on, can return success and write nothing: the catalog then held the
  position written as the stop and `recording stopped` carried it, for bytes that may
  not be on the disk. Now the recorder writes and syncs nothing more of such a
  recording, `recording stopped` carries the position the last sync that succeeded
  covered, and the catalog's slot stays live until the next start's recovery. A write
  the disk refused with no sync failing is followed by a stop as before, at the
  position written. `recording.write_failed` counts a recording once, whichever of
  its writes, its syncs and its stop failed. With ADR 0064, the position a client
  reads from `recording stopped` is on every path one a sync that returned success
  covered
  ([ADR 0065](docs/decisions/0065-give-up-a-recording-whose-sync-failed-without-a-stop.md);
  card 227).
- The cluster protocol says how a service reads the committed log, and the client has
  the poll it needs. A service is a client of its member's driver: it reads the
  member's own recording of the log through a replay that follows the recording, on
  the `cavalry:ipc` service log stream, 104, and polls it no further than the member's
  commit position, so the path is the same on the leader and on a follower and a
  service may start at any time, from any entry the recording its member names
  holds. `spec/cluster.md`, "The service",
  says so, with the member's new counter `cluster.log_recording_id` and the two
  checks a service makes before it takes a commit position as its bound;
  `spec/log-buffer.md`, "Reading", says what a bounded read is. The Rust client gains
  `Subscription::bounded_poll(session_id, handler, limit_position, fragment_limit)`,
  which reads one image and delivers no frame that begins at or past the limit, and
  `cavalry-shm` the `TermReader::bounded_poll` under it. The reader of the committed
  log and the counter follow
  ([ADR 0066](docs/decisions/0066-feed-the-committed-log-to-a-service-through-a-replay-of-the-members-recording.md);
  card 227).
- `cavalry-raft` has its first public items: the core of a cluster member.
  `Consensus` is one member's state machine on the appointed leader's path of
  `spec/cluster.md`: the leader canvasses, leads when no member's log is ahead of its
  own, records its term, announces it, appends the term's first entry and commits what
  a quorum has recorded; a follower canvasses, joins the leader's log at its append
  position and reports that position as it rises. It does no I/O of its own: it
  reaches the consensus stream, the log, its recording and its `terms` file through
  the `Io` trait. `memory::Cluster` gives it that in memory, one to eight members in
  one process on a clock the caller steps, with loss, delay up to 10 s, cuts, paused
  syncs and a member started again on an empty log directory to set, which the
  crate's README example and its tests run; its consensus stream holds at most 4,096
  messages in flight and loses, and counts, one sent while it is full. The module
  that runs the core over a driver follows
  ([ADR 0063](docs/decisions/0063-run-the-consensus-module-as-a-client-and-lead-by-appointment.md);
  card 227).
- The election of a cluster member is a registered state machine, `cluster_election`,
  and every move of it adds one to a counter: `counters.toml` has the eleven
  `cluster.*` counters a member's core keeps, ids 110 to 120, among them two new ones,
  `cluster.election_steps` and `cluster.elections_closed`, and
  `cavalry_raft::Counts::by_counter` pairs each count with its counter's id for the
  module to store. `docs/reference/counters.md` lists them and the machine's
  transitions
  ([ADR 0067](docs/decisions/0067-register-the-elections-state-machine-with-its-core-and-count-each-step.md);
  card 227).
- A cluster member runs over a driver: `cavalry_raft::ConsensusModule` is the consensus
  module of the replicated log, a client of the driver in its directory. Three members
  on three drivers appoint their leader, the followers arm their recordings before its
  first frame, and an entry the leader's process offers is committed once a quorum has
  synced it, with every member's recording holding the same bytes. The module stores
  the member's role, election state, term, append position and commit position, the
  recording that holds its log, and what it counts, as client counters in the
  driver's counters file: the eleven counts of its core, from `Counts::by_counter`,
  `cluster.commit_position`, and six counters this change registers in
  `counters.toml`, ids 121 to 126, `cluster.role`, `cluster.election_state`,
  `cluster.leadership_term_id`, `cluster.append_position`,
  `cluster.messages_rejected` and `cluster.log_recording_id`, with the member's role
  as the state machine `cluster_role`. `cluster.log_recording_id` names the
  recording a service replays, −1 while the member records none, and is added
  holding −1 before `cluster.commit_position` is added and stored before each
  commit position, as `spec/cluster.md`, "The service", orders it
  ([ADR 0066](docs/decisions/0066-feed-the-committed-log-to-a-service-through-a-replay-of-the-members-recording.md)).
  Every counter holds the member's value from its add: −1 for the term before the
  first, never the 0 of its allocation. A follower that leaves the log holds its
  recording until the driver has said where it stopped, and takes that stop as its
  log's end. A stop that fails, or whose position the member has not read within
  1 s (`stop-timeout`), is tried again on the next duty cycle and is never dropped.
  A member does not start again on
  a log directory that holds a term: the error says to start the cluster again as a
  new cluster, every member on a new log directory
  ([ADR 0063](docs/decisions/0063-run-the-consensus-module-as-a-client-and-lead-by-appointment.md);
  card 227).
- `cavalry run` starts a cluster member. Two configuration keys name the cluster,
  `cluster.members`, the members string every member is given, and
  `cluster.member.id`, this host's id in it, set as `CAVALRY_CLUSTER_MEMBERS` and
  `CAVALRY_CLUSTER_MEMBER_ID`. With both set, `run` starts the member's consensus
  module beside the driver, on a thread of its own with the conductor's idle strategy,
  and stops it before the driver; with one set and not the other it starts nothing and
  says which is missing. Its start line names the member's role and election state,
  the counters labelled `cluster.role <id>` and `cluster.election_state <id>` in the
  driver's `counters` file. `CAVALRY_CLUSTER_MEMBER_ID=-1`, the id's default written out,
  is no member, the same as the variable unset. `cavalry doctor` checks both keys, `cluster-members` and
  `cluster-member-id`: set together, a members string the protocol takes, an id the
  string holds, and every endpoint a name that resolves. `cavalry::cluster` re-exports
  `ConsensusModule` for a program that runs a member itself
  ([ADR 0060](docs/decisions/0060-replicate-the-log-with-an-appointed-leader.md);
  card 227).
- The allocation tests of `cavalry-client` over the UDP send path and the UDP receive
  path fail on a reallocation as well as on an allocation, which is what the bench's
  gate has counted since
  [ADR 0047](docs/decisions/0047-keep-the-first-allocations-backtrace-in-the-bench.md).
  Before, a `Vec` or a `String` grown past a capacity it already had inside a test's
  window was not counted, so the tests and the bench disagreed on what an allocation
  is. `just lint` refuses an allocation test that reads one count without the other,
  and `crates/cavalry-client/tests/reallocation_counted.rs` holds the counting
  allocator to it ([Run the bench](docs/how-to/run-the-bench.md), "When it does not
  work"; card 211).
- The fixer's run finds the `ci` run GitHub held on its push when the listing by commit
  leaves it out, by reading `ci.yml`'s own newest runs, and approves it; it reads the
  branch's tip, so a pull request object that lags the push no longer hides the run.
  When the head has no `ci` run the step can find after two minutes, on a pull request
  that does not conflict with `master`, or a held run refuses the approval, the run now
  fails and says what to run, where it printed `approved 0` and passed before, so a
  fixer's push no longer goes without its gates in silence
  ([Ask the agent to make a change](docs/how-to/ask-the-agent.md), "The fixer's push
  has no gates"; card 215).
- A subscription added right after a stream's last one was removed is no longer given
  an image the driver is retiring. Removing the last subscription on a `cavalry:udp`
  endpoint and stream starts the retire of its image, and until the receiver had
  finished the driver still listed the image as live: a subscription added in that
  moment was sent `available image` for it, the image's log was unlinked a duty cycle
  later, and a client that had not opened the log yet closed with `corrupt`. A cluster
  follower that leaves the log and joins it again adds its subscription in that
  moment. The add now waits for the endpoint to close and binds it again, as an add
  on a closing endpoint does, and is given the stream's next image at once; on an
  endpoint that another stream's subscription keeps open it runs at once and is not
  given the image being retired. An add that waits past 5 s is code 4 as before, and
  its message and `cavalry doctor`'s `subscription.add_deferred_timed_out` finding now
  name both causes and what to do for each: a recording of the image being retired
  that has not yet stopped, its recorder behind, and a receiver thread starved of CPU
  ([ADR 0068](docs/decisions/0068-give-an-image-being-retired-to-no-new-subscription.md);
  card 227).
- The soak samples its processes: each minute `scripts/soak.sh` adds one line for the
  driver and one for the soak program to `samples/processes-<start>.txt`, one file
  for each run, with the process's
  resident memory, its three parts on Linux (heap and stacks, files on a disk, files
  on a tmpfs, which is where the driver's mappings are), its virtual size, its
  threads and its open descriptors, so that a week shows a course and not one
  reading. [Set up a soak host](docs/how-to/set-up-a-soak-host.md), steps 5 and 6,
  says what a line holds and how to tell growth from the mappings a driver brings
  into RAM when it starts (card 240).
- `cavalry doctor` explains a cluster member from its counters. On a driver that is a
  member it prints `cluster-member`, a note with the member's id, whether it leads or
  follows, its term, its election's state and its append and commit positions. It
  warns when the member follows no leader (`cluster-no-leader`), saying from
  `CAVALRY_CLUSTER_MEMBERS` whether it is the appointed leader and what it waits for,
  or which member is and on whose host to look next. It notes a member that has
  taken its leader and joins its log, with the network path that needs
  (`cluster-joining`). It warns when the member's elections fail
  (`cluster-joined-late`), because the leader's log does not reach it, which it names
  first with the two endpoints to check before a new cluster, or because it started
  late or lost its log; and when the leader has lost its quorum
  (`cluster-quorum-lost`). It fails when the appointed leader found
  members ahead of its own log and so does not lead, or leads and does not close its
  election (`cluster-leader-behind`), and it notes a commit position behind the
  leader's own append position (`cluster-commit-waits`). It warns too, with the
  counter's own advice, when the member rejected consensus messages, as from a member
  of another version (`cluster.messages_rejected`), stopped hearing its leader
  (`cluster.leader_heartbeat_timeouts`) or lost the leader's log stream
  (`cluster.log_images_lost`). Each names what to do. An armed recording that has
  started, which every follower has, is no longer reported: `recording.armed` warns
  only for recordings still waiting for their image. The new how-to,
  [Run a cluster of three members](docs/how-to/run-a-cluster.md), starts three members
  on one host and reads each finding (card 227).
- CI takes the two bench hosts only for a change that can move the bench. A first
  job reads the change's files, and when every one of them is on a list of paths known
  not to matter, pages, ADRs, spec pages, other workflows, scripts the bench does not
  run and the clients, the four bench checks keep their names and pass in seconds on a
  hosted runner; anything under `crates/` or `bench/`, a manifest, the `justfile`,
  `ci.yml` or a path nobody listed runs the bench as before, a run started by hand
  always does, and so does a push onto a commit that has no green run of its own, so a
  page never turns an unmeasured or red `master` green. 22 of the last 80 commits were
  of the first kind and each had held the hosts for about 21 minutes a run
  ([ADR 0071](docs/decisions/0071-run-the-bench-jobs-only-for-a-change-that-can-move-the-bench.md);
  [Run the bench](docs/how-to/run-the-bench.md), step 3; card 246).
- A reviewer session that ends without a review can now be read from its run's log as
  well as from its job summary. The `review pr` run's log holds the session's result,
  the tool calls the settings denied and, on a miss, the session's last text, after
  the line `## Reviewer session, attempt 1 of 2` or `attempt 2 of 2`, and
  `gh run view <run id> --log` prints them; before, only the job summary had them,
  and `gh` prints no job summary. Workflow commands are stopped around these lines,
  so nothing the session wrote can act as one. The note the run leaves on the pull
  request after a first miss gives the command with the run's own id
  ([Ask the agent to make a change](docs/how-to/ask-the-agent.md), "No review
  arrived"; card 247).
- `just replay-check` covers a cluster. After the recording it always checked, three
  members on the loopback, each a driver with its consensus module, replicate and
  commit 100,000 entries whose payloads carry a hash chain; a driver started on each
  member's directories replays that member's recording of the log; and the gate fails
  unless the three members' lines, positions and bodies, hash the same and their
  payloads are the ones the leader was offered, in order. `examples/cluster-replay-check.rs`
  in `cavalry` is its program
  ([ADR 0052](docs/decisions/0052-build-raft-on-the-durable-log-fifth.md), feature 3;
  [Run a cluster of three members](docs/how-to/run-a-cluster.md); card 227).
- A client that connects while its driver is still starting now waits for it. A
  driver takes a few milliseconds to create its three files, and a client started in
  that time, a program run right after `cavalry run` or after `cavalry doctor` first
  passes, was refused with `not-ready`, a message that told the operator to wait and
  try again. `Cavalry::connect`, and so every `cavalry` command and every client over
  the C ABI, now reads the driver directory again every 10 ms while the command ring
  is there and one of the files is missing, empty or `not-ready`, for up to the
  driver timeout, 10 s. A driver that died while it created its files is refused at
  that bound with `driver-gone`, which says to start one. A directory with no command
  ring is `not-found` at once and one a stopped driver left is `driver-gone` at once,
  as before, so a program that starts a driver and a client together still waits for
  `cavalry doctor` to pass
  ([ADR 0072](docs/decisions/0072-wait-in-a-clients-connect-for-a-driver-that-is-creating-its-files.md);
  card 243).
- A service reads a cluster's committed log through the Rust client.
  `Cavalry::committed_log(position)` opens the log of the cluster member on the
  client's driver, or returns `None` while the driver has no member with a log, and
  `CommittedLog::poll(handler, fragment_limit)` hands over every committed entry, in
  order, each once, with its position; `position()` is where to open the log again,
  `commit_position()` the bound of the last read, and `is_ended()` says that no poll
  will deliver another entry, so a service stops on it and not on a poll of 0. Once it
  is ended, `failed_at()` and `withdrawn_at()` are both `None` when every entry below
  the last bound has been delivered. `failed_at()` is the position the driver's replay
  of the recording failed at, and `withdrawn_at()` the position the undelivered
  entries begin at when the driver withdrew the replay's image unread, 5 s after the
  replay ended, from a service that had stopped polling. The same call serves the
  leader's service and a follower's, and a service may start before, with or after
  its member. The service finds the recording to replay in its member's
  `cluster.log_recording_id` counter, which the consensus module already keeps, and
  takes a commit position as its bound only while that counter still names the
  recording it replays, so a record the driver gave to another counter, or a later
  member's commit position, is never a bound. `cavalry` re-exports `CommittedLog`;
  `examples/cluster-service.rs` is a service that prints each entry, and the how-to is
  [Read a cluster's committed log from a service](docs/how-to/read-the-committed-log.md)
  ([ADR 0066](docs/decisions/0066-feed-the-committed-log-to-a-service-through-a-replay-of-the-members-recording.md);
  card 227).
- `just replay-check` runs a service beside each of its three cluster members. Each
  reads the committed log while the 100,000 entries are committed and writes a line
  an entry, and the gate fails unless each service's lines are the lines of its
  member's replay: six equal hashes where there were three (card 227).
- The reviewer no longer waits for CI, and submits its review in a form its
  permissions always allow. A review starts when CI does, and a reviewer session that
  chose to wait for a check and ended its turn was never resumed: both sessions for
  one head of pull request 185 ended that way, with no review. The reviewer now gives
  its verdict on the change when it is ready, treats a check that has failed as a
  blocker, and names in the review the checks that had not finished; GitHub merges an
  approved pull request only once the required checks pass. It passes the review's
  body on standard input, because a body given on the command line was refused when a
  line of it began with `#`, as a heading does
  ([Ask the agent to make a change](docs/how-to/ask-the-agent.md); card 247).
- `cavalry doctor`'s `recording-write-failed` finding says where such a recording
  stopped: at the position written after a write the disk refused, and at the position
  last synced, with no stop in the catalog until the driver starts again, after a sync
  or a stop that failed. It said "at the position written" for all of them. The
  `recording.stopped` counter's description names a failed sync among the stops
  (ADR 0064, ADR 0065; card 227).
- A client can have the recorder sync a recording at once. The recorder syncs a
  recording once a second, so a program that acknowledges what it recorded, a cluster
  member counting towards a commit for one, waited up to a second with nothing to do.
  `Cavalry::sync_recording(id)` and `Recording::sync(&mut client)` send the new
  `sync recording` command and return when the recorder has synced what it had
  written; `Recording::request_sync(&mut client)` sends it and does not wait, and
  allocates nothing. A sync that fails is error code 12, and the recording is given
  up at the position last synced, as after any failed sync. The command is client
  protocol version 8, type id 264; every version 7 encoding is unchanged, and a
  version 7 driver answers it with error code 6
  ([ADR 0069](docs/decisions/0069-sync-a-recording-on-command-as-client-protocol-version-8.md);
  card 227).
- `just bench --purging` runs the recorded rows a second time, as
  `claim_commit_<body>_recorded_purging` and `one_way_<body>_recorded_purging`, while
  one `purge segments` removes a stopped recording's sparse segment files on the
  driver's replayer, one file per duty cycle, from before the warm-up until past the
  measured loop, the measurement ADR 0031's Evidence named; the pile has as many files
  as the bench directory's file system removes in about 2.5 s, measured before each
  run, the lines under the table say how many went during the loop and whether the
  purge outlasted it, and the rows are reported until a baseline holds them. The client
  rows' log directory now sits beside the bench directory, as `cavalry-client`'s
  doctest places it ([Run the bench](docs/how-to/run-the-bench.md); card 177).
- A cluster commits an entry after one sync on a quorum, not at the recorders' next
  second. A member's append position is what its recorder has synced, and a recorder
  syncs a recording by itself once a second, so an entry was committed up to a second
  after it was appended, with every member idle in between. Each member's consensus
  module now asks its driver to sync its recording of the log as soon as the recorder
  has written an entry. On three members on a macOS laptop, ten entries, each
  appended once the last was committed, took 10.0 s before and take from 186 ms to
  228 ms now, over twenty runs
  ([ADR 0069](docs/decisions/0069-sync-a-recording-on-command-as-client-protocol-version-8.md);
  card 227).
- A landing takes the bench hosts once, and a pull request no longer waits for macOS.
  `master`'s run at a merge reports its bench jobs without the hosts when the pull
  request's own run measured the same tree on them, and its `changes` job names that
  run, whose figures are `master`'s
  ([ADR 0074](docs/decisions/0074-do-not-run-the-bench-on-master-for-a-tree-its-pull-request-measured.md)).
  `gates (macos)` runs for every commit on `master` and for runs by hand, not for pull
  requests, and is no longer a required check: in 92 runs it failed alone twice, on an
  intermittent failure no change caused
  ([ADR 0073](docs/decisions/0073-run-the-macos-gates-for-master-and-not-for-pull-requests.md);
  [Run the bench](docs/how-to/run-the-bench.md), "When the bench jobs run"; card 254).
- A change's changelog entry is now a file of its own under `changelog.d/`, and
  nobody appends to `CHANGELOG.md` between releases. Two pull requests that each
  appended to the end of Unreleased always conflicted, whatever else they changed, so
  the second to land went round again: merge, gates, review and, for most, the bench
  hosts. `just lint-docs` checks an entry's name and shape,
  `python3 scripts/changelog.py fold` moves the entries into `CHANGELOG.md` at a
  release in the order they landed, and the weekly release notes read both places
  ([how to add an entry](changelog.d/README.md);
  [ADR 0075](docs/decisions/0075-keep-each-changes-changelog-entry-in-a-file-of-its-own.md);
  card 255).
- A client's conductor no longer allocates for an image that is another client's.
  The driver announces every image to every client of its directory, and the
  conductor made a `String` of each one's source identity, `cavalry:ipc` for an image
  on the host, before it looked for the subscription: 11 bytes allocated and freed
  for every image a neighbour gained. It now copies nothing from an `available image`
  whose subscription is not its own. That allocation is what failed `cavalry-raft`'s
  allocation gate now and then in CI, when a member's client read its service's
  image inside the gate's window (card 253).
- `just bench` removes, before its first row, the directories that bench processes
  killed before their end left under `/dev/shm`, and says how many: a CI job cancelled
  by a newer push left its rows' files there, 11 G on one gate host and nearly half
  of the other's `/dev/shm`, and nothing removed them. An entry of a process that
  still runs, and an entry of another user's, is never removed.
  `bench/host/check.sh` prints how full `/dev/shm` is
  ([Run the bench](docs/how-to/run-the-bench.md#when-it-does-not-work); card 251).
- The C ABI is at version 2 and feeds a cluster's committed log to a service in C.
  `cavalry_committed_log(&log, client, position)` opens the log of the cluster member
  on the client's driver, with a null handle and no error while the driver hosts no
  member; `cavalry_committed_log_poll` hands the fragment handler each entry a quorum
  has committed, none past the commit position, and
  `cavalry_committed_log_entry_position(header)` gives the handler the entry's position
  in the log; `cavalry_committed_log_position` is where a service that has applied
  every entry opens the log again; and once `cavalry_committed_log_is_ended` is true,
  `cavalry_committed_log_failed_at` and `cavalry_committed_log_withdrawn_at` say
  whether the handle ended short of the entries it was owed, and where. The Python,
  Node, Go, JVM and .NET packages are regenerated from the version 2 header and
  refuse a version 1 library; each gets its own committed log object in a later
  change
  ([ADR 0070](docs/decisions/0070-take-the-c-abi-to-version-2-with-the-committed-log.md);
  card 227).
- `just lint-docs` now passes an entry line added to `CHANGELOG.md` in two cases only:
  a fold moved it there out of the entry files under `changelog.d/` in the same
  change, or it replaces an entry line where that line stands, a correction. Before,
  the removal of any file under `changelog.d/` let any line through, and a corrected
  typo was refused. `python3 scripts/changelog.py fold` now orders entries by where
  their commits stand on `master` and not by the commits' dates, and refuses an entry
  file that is not as its last commit holds it
  ([how](changelog.d/README.md);
  [ADR 0076](docs/decisions/0076-let-the-changelog-grow-by-a-folds-lines-and-a-corrections-alone.md);
  card 255).
- The Python client reads a cluster's committed log. `client.committed_log(position)`
  returns a `CommittedLog`, or `None` while the driver hosts no cluster member with a
  log; `log.poll(handler, fragment_limit)` calls `handler(body, header, position)` for
  each entry a quorum has committed, none past the commit position, and returns the
  count, or `-1` when the poll stopped on a fault, which `log.fault()` reads until
  the next poll; `log.position()` is where a service opens the log again. Once
  `log.is_ended` is true, the log delivered every entry it was owed only when
  `log.failed_at()` and `log.withdrawn_at()` are both `None` and no poll returned
  `-1` with the fault of the log's own image, `CAVALRY_ERR_FAULT_IMAGE` or
  `CAVALRY_ERR_FAULT_IMAGES_FULL`: that fault is reported once, so a service keeps
  it. A handler's exception is raised after the poll, as a subscription's is, and its
  entry is not delivered again. The Python runner starts a cluster of three members
  and reads its log
  ([ADR 0070](docs/decisions/0070-take-the-c-abi-to-version-2-with-the-committed-log.md);
  card 227).
- The Node client reads a cluster's committed log. `client.committedLog(position)`
  returns a `CommittedLog`, or `null` while the driver hosts no cluster member with a
  log; `log.poll(handler, fragmentLimit)` calls `handler(body, header, position)` for
  each entry a quorum has committed, none past the commit position, and returns the
  count, or `-1` when the poll stopped on a fault, which `log.fault()` reads until
  the next poll; `log.position()` is where a service opens the log again. Once
  `log.isEnded` is true, the log delivered every entry it was owed only when
  `log.failedAt()` and `log.withdrawnAt()` are both `null` and no poll returned `-1`
  with the fault of the log's own image, `CAVALRY_ERR_FAULT_IMAGE` or
  `CAVALRY_ERR_FAULT_IMAGES_FULL`: that fault is reported once, so a service keeps
  it. A handler's exception is thrown after the poll as `HandlerError`, as a
  subscription's is, and its entry is not delivered again. When the runtime keeps an
  entry from the handler, the handler is handed no later entry of that poll, and
  `HandlerError.undeliveredAt` is the first one's position, where the service opens
  the log again. The Node runner starts a
  cluster of three members and reads its log
  ([ADR 0070](docs/decisions/0070-take-the-c-abi-to-version-2-with-the-committed-log.md);
  card 227).
- A client no longer closes as `corrupt` when an image comes and goes before its
  conductor has read the image's announcement: a publication added and removed with
  nothing published beside a subscriber, a replay that fails at its first frame, a
  committed log closed straight after its open, or a subscription removed with no
  poll. The driver now keeps the log and the position counter an `available image`
  names for the counter reuse timeout, 1 s, unless the subscription is removed first.
  A client that still finds one gone reports it on that subscription, as
  `Fault::Image` with the reason `gone` and no position (C ABI: fault 120 with
  `CAVALRY_NULL_POSITION`), and stays open. `cavalry replay --from` at a position
  inside a frame now prints `the replay failed at position N`
  ([replay a recording](docs/how-to/replay-a-recording.md#when-it-does-not-work);
  [ADR 0078](docs/decisions/0078-keep-an-announced-images-log-for-the-counter-reuse-timeout.md);
  card 241).
- The Go client reads a cluster's committed log. `client.CommittedLog(position)`
  returns a `*CommittedLog`, or `nil` and no error while the driver hosts no cluster
  member with a log; `log.Poll(handler, fragmentLimit)` calls `handler(body, header,
  position)` for each entry a quorum has committed, none past the commit position,
  and returns the count, or `-1` when the poll stopped on a fault, which `log.Err()`
  and, until the next poll, `log.Fault()` read; `log.Position()` is where a service
  opens the log again. Once `log.IsEnded()` is true, the log delivered every entry it
  was owed only when `log.FailedAt()` and `log.WithdrawnAt()` are both `false` and no
  poll returned `-1` with the fault of the log's own image, `ErrFaultImage` or
  `ErrFaultImagesFull`: that fault is reported once, so a service keeps it. A
  handler's panic is returned as a `*HandlerError` after the poll, as a
  subscription's is, and its entry is not delivered again. An open log holds one slot
  of the table of 4,096. The Go runner starts a cluster of three members and reads
  its log
  ([ADR 0070](docs/decisions/0070-take-the-c-abi-to-version-2-with-the-committed-log.md);
  card 227).
- The .NET client reads a cluster's committed log. `client.CommittedLog(position)`
  returns a `CommittedLog`, or `null` while the driver hosts no cluster member with a
  log; `log.Poll(handler, fragmentLimit)` calls the `EntryHandler`, `handler(body,
  header, position)`, for each entry a quorum has committed, none past the commit
  position, and returns the count, or `-1` when the poll stopped on a fault, which
  `log.GetFault()` reads until the next poll; `log.Position()` is where a service
  opens the log again. Once `log.IsEnded()` is true, the log delivered every entry it
  was owed only when `log.FailedAt()` and `log.WithdrawnAt()` are both `null` and no
  poll returned `-1` with the fault of the log's own image, `Abi.ERR_FAULT_IMAGE` or
  `Abi.ERR_FAULT_IMAGES_FULL`: that fault is reported once, so a service keeps it. A
  handler's exception is thrown after the poll as `HandlerException`, as a
  subscription's is, and its entry is not delivered again. The .NET runner starts a
  cluster of three members and reads its log
  ([ADR 0070](docs/decisions/0070-take-the-c-abi-to-version-2-with-the-committed-log.md);
  card 227).
- Of two drivers started on one directory at nearly the same moment, exactly one now
  runs and the other is refused with `driver-active`, naming the first's pid. Before,
  a second `cavalry run` within about 15 ms of the first could remove the first's
  half-made directory, fail with an I/O error that named no driver, or leave a
  driver that no client could use. A driver now holds its directory by a lock of the
  operating system on the directory until it stops, so a driver whose process is
  stopped keeps its files, and a driver that was killed no longer holds up the next
  start for ten seconds
  ([run the driver](docs/how-to/run-the-driver.md#when-it-does-not-work);
  [ADR 0079](docs/decisions/0079-hold-the-driver-directory-by-a-lock-for-the-drivers-life.md);
  card 250).
- The JVM client reads a cluster's committed log. `client.committedLog(position)`
  returns a `CommittedLog`, or `null` while the driver hosts no cluster member with a
  log; `log.poll(handler, fragmentLimit)` calls the `EntryHandler`,
  `handler.onEntry(body, header, position)`, for each entry a quorum has committed,
  none past the commit position, and returns the count, or `-1` when the poll stopped
  on a fault, which `log.fault()` reads until the next poll; `log.position()` is
  where a service opens the log again. Once `log.isEnded()` is true, the log
  delivered every entry it was owed only when `log.failedAt()` and
  `log.withdrawnAt()` are both empty and no poll returned `-1` with the fault of the
  log's own image, `Abi.ERR_FAULT_IMAGE` or `Abi.ERR_FAULT_IMAGES_FULL`: that fault
  is reported once, so a service keeps it. A handler's exception is thrown after the
  poll as `HandlerException`, as a subscription's is, and its entry is not delivered
  again. The JVM runner starts a cluster of three members and reads its log. With
  this, a service can be written in each of the five clients' languages
  ([ADR 0070](docs/decisions/0070-take-the-c-abi-to-version-2-with-the-committed-log.md);
  card 227).
- The cluster protocol closes a candidate's ballot on the members it has heard: a
  candidate leads at once when the votes for its term make a quorum and every member
  it has read a consensus message from since its election began has cast one of
  them, so a leader that was killed is not waited for until the election timeout.
  `cavalry_proto::cluster::ballot` takes the members heard. No member takes a vote
  yet: the election is card 228's next changes
  ([ADR 0077](docs/decisions/0077-elect-the-leader-by-vote-and-close-a-ballot-on-the-members-heard.md)).
- `just tidy` now retires a worktree and a local branch whose name is not the name of
  the pull request's head they were pushed to: it matches a merged pull request by
  the upstream a local branch tracks as well as by name. A branch matched that way is
  retired only when it was made before its pull request was opened and holds no
  commit the pull request did not; a branch on origin is deleted only while it stands
  where its pull request merged; and `just tidy` names each branch it leaves, with
  the reason and with what retires it. `just tidy <branch>` now refuses, and says
  what to do, when `gh` is not installed or signed out, where it went on and could
  delete the head of an open pull request it had not seen
  ([how](docs/how-to/implement-a-feature.md); card 262).
- `cavalry_raft::memory::Cluster` keeps a log for each member: `log(member)` returns
  the bytes that reached that member, so a test of a service or of the cluster's
  safety can find two members that hold different bytes at one position, which a
  single shared log could not show. `cut_between(a, b)` and `heal_between(a, b)` part
  two members from each other and from nobody else. `cut(member)` of the leader now
  stops its log reaching every follower too, where before only a follower's own cut
  stopped the log reaching it: what a cut leader appends extends its own log alone
  until the cut ends ([the crate's README](crates/cavalry-raft/README.md)).
- The Go client's committed log reads each entry's position in its C trampoline,
  where the Go side made a cgo call of its own for it: one cgo call fewer for each
  entry ([the Go client](clients/go/README.md#the-call-back-by-construction); card
  260).
- The Python, Node, .NET and JVM clients close a committed log whose constants they
  cannot read, as the Go client does. The ABI fails that read for a null argument
  alone, so no program met it (card 260).
- `cavalry doctor`'s `cluster-joining` note now names what the member's election
  still waits for in the state it is in: its own replay first in `follower replay`,
  which fails the election where it leaves the member's log behind the leader's;
  and in `follower ready`, where the image of the leader's log has arrived, the
  append position alone and the way to the leader's consensus endpoint. Before, it
  said in every state that an image must still arrive. The cluster how-to says, as
  `doctor` does, to run `doctor` on each member's host when the commit position
  stays behind
  ([run a cluster](docs/how-to/run-a-cluster.md#when-it-does-not-work); card 258).
- A refused command's message names the page and section that explains it once, and
  ends with it. The client no longer adds `; see
  docs/reference/client-protocol.md#error-codes` after a driver's message that
  already ends with its section, and the driver's refusal of a `sync recording`
  whose sync failed now ends with its section, after what the sync said, as every
  other error message does
  ([error codes](docs/reference/client-protocol.md#error-codes); card 258).
- `cavalry_raft::Consensus::with_election(member_ids, member_id, seed)` makes a cluster
  member that elects its leader: it canvasses, nominates itself after a delay drawn
  from its seed, and leads the term a quorum votes for, at once when every member it
  has heard has voted for it. Four counters follow the ballot: `cluster.candidacies`,
  `cluster.ballots_lost`, `cluster.votes_for` and `cluster.votes_against`. A member
  started with `cavalry run` is unchanged: its leader is appointed until the election
  is whole, and the crate's README lists what the electing path does not do yet
  ([ADR 0081](docs/decisions/0081-build-the-election-beside-the-appointed-leader-and-move-the-module-to-it-once.md)).
- `cavalry_raft::memory::Cluster::with_election(member_ids, seed)` is a cluster in
  memory whose members elect their leader, with the same elections at every run of
  one seed. `leader()` names the member that leads, `offer` goes to it, and
  `log_to(member, position)` returns a member's log up to a position. A leader that
  stops with its followers level is replaced within a second of the first heartbeat
  timeout; a member that is behind or ahead of the new leader does not join yet
  ([the crate's README](crates/cavalry-raft/README.md), "What the election does not
  do yet").
- A committed log keeps the fault that ended it. When a service's read of its replay
  stops on a fault of the replay's image, the poll that meets it still returns the
  fault once, and `CommittedLog::faulted()` now answers it for as long as the handle
  is held, so a service that polled on can tell this end from a whole one. The C ABI
  is at version 3 with `cavalry_committed_log_faulted`, and the Python, Node, Go,
  .NET and JVM clients each have the read on their committed log
  ([read the committed log](docs/how-to/read-the-committed-log.md);
  [ADR 0080](docs/decisions/0080-keep-the-fault-that-ended-a-committed-log-and-take-the-c-abi-to-version-3.md);
  card 259).
- Fixed, for a cluster member made with `cavalry_raft::Consensus::with_election`: a
  leader named its own term as the next term of every member whose log was of an
  older term, where its record of terms held a term between the two. A member that
  had missed that term, and held in its place an entry no quorum had recorded that
  ended at the leader's term base, joined the leader with bytes that were never
  committed. A leader now names the lowest term its record holds above the member's,
  with that term's base and end, as `spec/cluster.md` gives the next fields of new
  leadership term, through a new method of `cavalry_raft::Io`, `terms_after`. A
  member started with `cavalry run` was not affected: its leader is appointed, and
  an appointed leader's record holds its own term alone.
- A cluster member made with `cavalry_raft::Consensus::with_election` gives up the
  lead: a leader holds an election when fewer than a quorum of members report to it
  for the leader heartbeat timeout, 10 s, and when a canvass position, a request vote
  or a commit position carries a term above its own, and it is a follower from then
  on. A follower holds an election on a request vote or a commit position of a higher
  term too. Two counters follow: `cluster.leader_step_downs` and
  `cluster.higher_terms_seen`; `cluster.leader_quorum_losses` now counts a leader
  that held an election. `cavalry_raft::Io` has one more method, `remove_log`, by
  which a leader gives its log publication up. A member started with `cavalry run`
  is unchanged: its leader is appointed, and those two counters stay 0
  ([ADR 0082](docs/decisions/0082-give-up-the-lead-on-a-higher-term-or-a-lost-quorum.md)).
- `cavalry_raft::memory::Cluster` has two more faults to set. `cut_one_way(member,
  other)` stops what one member sends from reaching another and nothing else, and
  `heal_between` ends it. `stall(member)` stops a member's consensus module while
  its driver runs: what is sent to it waits, and it reads it in order after
  `unstall(member)`. With either, a test brings a leader the request vote of a later
  term before its own quorum check: it steps down, counted in
  `cluster.leader_step_downs`, and a follower that still heard it counts
  `cluster.higher_terms_seen`
  ([ADR 0082](docs/decisions/0082-give-up-the-lead-on-a-higher-term-or-a-lost-quorum.md)).
- A cluster member made with `cavalry_raft::Consensus::with_election` truncates its
  log to join a leader: told a next term whose base is below its append position, it
  cuts what it holds above that base, the tail of an older term that no quorum
  recorded, before it records or reports anything. It never cuts below the commit
  position it knows: told to, it keeps its log and fails its election. Two counters
  follow, `cluster.log_truncations` and `cluster.truncations_refused`, and
  `cavalry_raft::Io` has one more method, `truncate_log`. A member started with
  `cavalry run` is unchanged: its leader is appointed, and both counters stay 0
  ([ADR 0083](docs/decisions/0083-truncate-to-the-next-terms-base-and-never-below-the-commit-position.md)).
- A recorded stream's publisher no longer pays for its recorder on every message. The
  recorder reads at the position of a publisher that does not pause once in 50 µs,
  where it read there every duty cycle, and writes what is committed before a
  `stop recording` or a `sync recording` it is asked for. `Recording::position()`
  trails such a publisher by about 50 µs of its messages, and by what the recorder's
  idle strategy parks for. See
  [ADR 0084](docs/decisions/0084-let-the-recorder-trail-a-publisher-it-is-keeping-up-with.md)
  for the measurement, and
  [Record a stream](docs/how-to/record-a-stream.md) for what to wait for before a sync.
- A cluster leader made with `cavalry_raft::Consensus::with_election` answers a
  member that asks for a term it missed: a catch-up position below the leader's term
  base log position starts a replay of the leader's own recordings, from the position
  asked to the end of the term that holds it, one replay a member at a time. The
  leader stops the replay of a member that canvasses or asks again, and every replay
  when it holds an election. One counter follows, `cluster.log_replications`, and
  `cavalry_raft::Io` has four more methods: `term_base_above`, `start_replay`,
  `stop_replay` and `replay_stopped`. No member asks yet, and a member started with
  `cavalry run` is unchanged: its leader is appointed, and the counter stays 0
  ([ADR 0085](docs/decisions/0085-serve-a-replication-from-the-leaders-core-to-the-endpoint-the-members-string-names.md)).
- A cluster member made with `cavalry_raft::Consensus::with_election` replicates a
  term it missed: told a new leadership term that leaves it below the leader's term
  base, it asks the leader for the log from its append position, records what the
  leader replays to the end of that term, and canvasses again, one term at a time,
  until it is at the leader's base. It records a term it holds none of before it
  asks for it, so a replication that fails midway is carried on from where it
  stopped. Its election fails when its append position does not move for the leader
  heartbeat timeout, counted in the new `cluster.log_replications_unavailable`, or
  when a replay joins somewhere else than where its log ends, counted in
  `cluster.join_position_mismatches`, whose `doctor` text now says what to check
  for that case and not only for a late start. `cluster.election_steps` counts the
  steps into and out of follower log replication, two more for each term a member
  replicates, and its text says so. `cavalry_raft::Io` has
  four more methods, `add_catchup`, `send_catchup_position`, `catchup_image` and
  `remove_catchup`, and `ElectionState` has `FollowerLogReplication`. A member that
  is then behind its leader's log within the leader's term still cannot join: that
  is the catch-up, the next step. A member started with `cavalry run` is unchanged:
  its leader is appointed, and both replication counters stay 0
  ([ADR 0086](docs/decisions/0086-record-a-term-when-its-replication-begins-and-check-each-replays-image-against-the-position-last-sent.md)).
- A cluster leader made with `cavalry_raft::Consensus::with_election` answers a
  member that is behind within the leader's own term: a catch-up position from the
  leader's term base to its append position starts a replay of the leader's live
  recording, which follows the recording until the leader stops it. The leader stops
  it, and sends stop catch-up, when the member reports from the replay an append
  position at or past the leader's own. One counter follows, `cluster.catchups`, and
  `cavalry_raft::Io::start_replay` takes an end that may be none. No member asks for
  a catch-up yet, and a member started with `cavalry run` is unchanged: its leader
  is appointed, and the counter stays 0
  ([ADR 0087](docs/decisions/0087-serve-a-catch-up-from-the-leaders-core-and-stop-it-at-the-leaders-own-append-position.md)).
- A cluster member made with `cavalry_raft::Consensus::with_election` catches up
  within its leader's term: one that has joined the term and is behind the leader's
  log asks for the log from its append position, records the leader's replay, adds
  the live log when it is within 1,048,576 bytes of the leader's position, and joins
  when the leader sends stop catch-up. The catch-up flag of an append position now
  says that the member is on the live log, its append position at or past where its
  live image joined: the member sets it from then on, and the leader stops its
  replay on that report, where it compared the position with its own append
  position. So a leader that gave up the lead, and a
  member that was cut off or stopped, come back onto the new leader's log, where
  they failed an election every 100 ms before. `ElectionState` has three more
  states, `FollowerCatchupInit`, `FollowerCatchupAwait` and `FollowerCatchup`, and
  `cluster.catchups` now rises on the member too. A member started with `cavalry
  run` is unchanged: its leader is appointed
  ([ADR 0088](docs/decisions/0088-catch-up-within-a-leaders-term-and-join-the-live-log-from-the-replay.md)).
- A cluster leader made with `cavalry_raft::Consensus::with_election` closes its
  election when a quorum of members, itself among them, has joined its log, as row 8
  of `spec/cluster.md` has it. It waited for every member it had heard, for the
  leader heartbeat timeout, 10 s, at most. A member that joins after the term's first
  entry catches up with it. A member started with `cavalry run` is unchanged: its
  leader is appointed, and waits as before
  ([ADR 0088](docs/decisions/0088-catch-up-within-a-leaders-term-and-join-the-live-log-from-the-replay.md)).
- A cluster member made with `cavalry_raft::Consensus::with_election` starts on the
  log directory it kept: in its first init it reads the candidate term it stored
  and the highest term of its record of terms, so it votes once in a term across a
  restart and canvasses with the log it holds. `Io` has two more operations,
  `candidate_term` and `log_leadership_term_id`. A new leadership term's `is
  startup` is 1 only in a term its leader leads from its first election since it
  started. `memory::Cluster::restart` starts a member again on what its recordings
  had synced. A member started with `cavalry run` is unchanged: its leader is
  appointed, and it still refuses a log directory that holds a term
  ([ADR 0089](docs/decisions/0089-start-a-member-that-elects-on-the-log-directory-it-kept.md)).
- The consensus module's I/O can give a leader's log up and replay it, for the
  election a member over a driver does not hold yet: it keeps the last 1,024
  recordings of the log it has stopped, stops a leader's recording and closes its
  publication so that the member can lead a later term in the same process, and
  replays the recording that holds a position to a member's `catchup` endpoint, to
  an end or following its live recording. `ConsensusModule::do_work` now stores the
  member's counters before it returns a fault. A member started with `cavalry run`
  is unchanged: its leader is appointed and asks for none of it
  ([ADR 0091](docs/decisions/0091-give-a-leaders-log-up-and-replay-it-over-a-driver-from-the-recordings-the-module-stopped.md)).
- A cluster member made with `cavalry_raft::Consensus::with_election` that
  replicates a term it missed now asks its leader for each replay: when a replay's
  image has gone and the member's log ends further on, it subscribes again and sends
  catch-up position from there, so that a recording is armed for every image. A
  leader starts no replay by itself after one has stopped. `cluster.log_replications`
  rises on the member once for each replay it asks for.
  `memory::Cluster::end_recording` ends a member's recording where its log stands,
  for a test of a term that lies in two recordings. No member started with
  `cavalry run` elects yet, so none replicates
  ([ADR 0092](docs/decisions/0092-have-the-member-ask-for-each-replay-of-a-replication-so-that-a-recording-is-armed-for-its-image.md)).
- `just bench` no longer records a delivery's latency in a histogram inside a message
  row's measured loop. The subscriber counts its samples under 256 ns in a kilobyte of
  counts and writes the later ones in order into a buffer made at setup, and the
  one-way histogram is made of both after the loop, to the same nanosecond. A late
  delivery used to be recorded in a part of the histogram that was cold in the
  subscriber's cache, and the miss made the next delivery later: on one bench host
  that was most of the one-way rows' tail, and about one run in two hundred read two
  or three times its row's p99.99 with nothing wrong on the host. The publisher's
  samples are recorded as before. `--messages` is now at most 100,000,000, since a
  subscriber has room for 8 bytes a message, 16 in the link rows, until its loop is
  over
  ([ADR 0090](docs/decisions/0090-keep-a-subscribers-samples-out-of-the-histogram-until-its-loop-is-over.md); card 198).
- Fixed: a cluster follower whose leader's image arrived between its subscription
  and the arming of its recording counted the recording from the image's join
  position, though the recording began later, at what the image had received by
  then: it could report an append position for bytes no recording of its held. The
  consensus module now reads where a recording begins from the driver's catalog and
  tells its election that position, so such a follower fails one election, counted
  in `cluster.join_position_mismatches`, and joins again. A recording taken by an
  image of another session is no longer counted either. `ConsensusModule::start`
  needs its `log_dir` to be its driver's log directory, as it has always said, and
  returns the new `RaftError::Catalog` when the directory holds no catalog, before
  it writes anything there, or when the catalog's slot does not hold the recording
  the driver started
  ([ADR 0093](docs/decisions/0093-take-where-a-members-recording-of-the-log-begins-from-the-catalog-and-count-it-once-its-image-is-checked.md)).
- A recorded `cavalry:udp` publication now waits for its recorder, as a recorded
  `cavalry:ipc` publication does. The publisher's limit is the publication window past
  the lesser of the sender position and the recording's position, and the log is
  cleaned no further than the recording's position. Before, the driver cleaned the log
  a term behind the sender position wherever the recorder stood, so a recorder more
  than a term behind, on a disk that stalled, lost bytes that receivers were given.
  A publisher on such a stream now reads `back pressured` until the recorder catches
  up
  ([ADR 0097](docs/decisions/0097-count-the-recorder-among-a-cavalry-udp-publications-readers.md);
  card 270).
- The consensus module's I/O can record the replays a member asks its leader for
  and catch up, for the election a member over a driver does not hold yet: it
  subscribes on the member's `catchup` endpoint with a recording armed for each
  replay, sends catch-up position with the member's own endpoint, and counts the
  member's append position across the recordings it stopped, its recording of a
  replay and its recording of the live log. A member started with `cavalry run` is
  unchanged: its leader is appointed and asks for none of it
  ([ADR 0094](docs/decisions/0094-record-a-members-replays-over-a-driver-and-count-the-live-recording-once-the-log-reaches-it.md)).
- The latency gate's baselines for the two bench hosts are re-recorded on the harness
  that keeps a subscriber's samples out of the histogram until its loop is over: the
  profiles `bench-linux`, `bench-linux-unchecked`, `grip-linux` and
  `grip-linux-unchecked` in `bench/baseline.json`, each from the eight processes its
  host ran at one tree on 2026-11-12. The gate compares a row's p99.99 with the slowest
  run in its baseline, and on the one-way rows that run is now the path's and not a
  cache miss in the harness: 494 ns and 498 ns on `grip`'s `one_way_32_client` and
  `one_way_32_recorded` rows, where 1,117 ns and 1,152 ns stood, and 520 ns on
  `bench`'s `one_way_32_recorded` row, where 730 ns stood. Of the 48 gated rows, 21
  are held to a slowest run more than 5 percent below the one that stood and six to
  one more than 5 percent above it, each named with its process in the commit. The
  link's profile, `bench-linux-link`, is as it was
  ([Run the bench](docs/how-to/run-the-bench.md), step 4;
  [ADR 0090](docs/decisions/0090-keep-a-subscribers-samples-out-of-the-histogram-until-its-loop-is-over.md);
  card 198).
- `cavalry doctor`'s `recording-stalled` now reads a publisher held by its recorder
  from the publication's own limit: it warns when the publisher's position has
  reached its limit and the recorder is the reader the limit waits for, which is when
  the publisher is refused. It compared every recorder's lag with the `cavalry:ipc` window,
  32 MiB, and asked for a whole window, so it could not fire for a `cavalry:udp`
  publication, which the driver holds 8 MiB past its recorder, and it rarely fired
  over `cavalry:ipc` either. The message gives both numbers. A recording `doctor`
  cannot place, of a stream the driver also receives or of one of two publications
  with the same session id and stream id, is listed and not judged
  ([ADR 0101](docs/decisions/0101-read-a-publisher-held-by-its-recorder-from-its-limit-in-doctor.md);
  card 270).
- The consensus module's I/O can truncate a member's log, for the election a member
  over a driver does not hold yet: it purges the recordings that begin above the
  position, truncates the ones that stopped above it, and takes the terms based
  above it out of the `terms` file. It was the last operation of the election the
  module refused. A member started with `cavalry run` is unchanged: its leader is
  appointed and asks for none of it
  ([ADR 0095](docs/decisions/0095-truncate-a-members-log-over-a-driver-recording-by-recording-then-its-record-of-terms.md)).
- A `cavalry:udp` publication's channel may name `ssc=true`: a live recording of the
  publication then connects it while no receiver answers, so that a publisher appends
  to a recorded stream that nobody receives yet. The sender sends no data meanwhile and
  moves its position with the recorder's; `sender.bytes_unsent`, a gauge of the
  publication's own, holds what went to the recording alone, and never reads below
  zero when a receiver comes back behind what it was sent. A receiver that joins is
  sent the stream from where its own image begins, the sender going back up to a term
  for it, and what came before that is in the recording, for a replay. Without the
  key nothing changes: a publication is connected by a receiver. In Aeron, this is
  the channel parameter `ssc`, spies simulate connection. `spec/udp.md` is at version
  3 and `spec/client-protocol.md` at version 9; a subscription's, a destination's and
  a replay's channel refuse the key with code 1, and a join under another `ssc` is
  refused
  ([ADR 0098](docs/decisions/0098-let-a-recording-connect-a-cavalry-udp-publication-whose-channel-names-ssc.md),
  [ADR 0112](docs/decisions/0112-count-unsent-bytes-above-the-sent-position-and-refuse-a-recording-position-the-sender-cannot-follow.md);
  card 271).
- `scripts/test-times.sh <times> <cargo test arguments>` runs one `cargo test` command
  many times in a row: it builds once, prints one line after each run and one at the
  end, and stops at the first run that fails, with that run's exit code. The `test
  times` workflow, started by hand with `gh workflow run test-times.yml`, runs the
  script on the Linux runner and on the macOS runner at the branch it is started on.
  The tests of a cluster over three drivers are held to twenty such runs on both
  runners before they are trusted, and a test that failed once in CI is run until it
  fails again
  ([Run a test many times in a row](docs/how-to/run-a-test-many-times.md); card 228).
- A bench baseline's re-record is now made by a person or by a person's session, a
  Claude Code session that works a card for a person, on a branch of its own through
  the review loop. Until now the pages called it a person's commit. It is made in
  three cases only: master's own run fails or brushes the latency gate at a new tree,
  pull requests at master's tree read red while master's own runs there pass, or a
  change to the harness under `bench/` asks for one in its Accepted ADR. A session
  tells the person before it starts, which case, which tree and how long it holds the
  two bench hosts, and does not wait for an answer. The loop's writer and fixer still
  never change `bench/baseline.json`
  ([ADR 0110](docs/decisions/0110-let-a-persons-session-re-record-a-bench-baseline-after-telling-the-person.md);
  [Run the bench](docs/how-to/run-the-bench.md), step 4; card 198).
- Fixed: a cluster member made with `cavalry_raft::Consensus::with_election` that
  had recorded a term which fewer than a quorum recorded kept it in its record
  under a leader whose record had none; when that member led, another could be
  asked for a truncation below a commit position it knew, refuse it at every
  election, and never join. A leader now answers a member for the highest term its
  own record holds at or below the one reported, and a member told a term below its
  own drops the terms its leader's record lacks, counted in the new
  `cluster.terms_dropped`. `Io` has two more operations, `term_at_or_below` and
  `drop_terms_above`; `cavalry_proto::cluster` has `answered_term`,
  `cavalry_raft::consensus` has `term_at_or_below`, and
  `cavalry_log::terms::TermsFile` has `drop_above_term`. No
  member started with `cavalry run` elects yet
  ([ADR 0096](docs/decisions/0096-answer-a-member-for-a-term-the-leaders-record-holds-and-drop-the-terms-its-leaders-lacks.md)).
- A step of the host's clock no longer moves the driver's timeouts. The driver, a
  client and the recorder measure every interval on a clock that never goes back and
  that a time service, a clock set by hand or a suspended host does not move: a step
  forward of 10 s or more used to time out every client, withdraw every image over
  UDP and end every linger, and a step back held a recording's sync and an idle
  client's keepalives for its length. The consumer heartbeat and a recording's
  timestamps stay on the wall clock, and the driver stores its heartbeat again on
  its next duty cycle after a step. Two things still follow the wall clock. A client
  can report `driver-timeout` when the clock steps forward by more than 10 s, or the
  host is suspended for longer, and it loads the heartbeat before the driver has
  stored it again. And a client that stopped sending is timed out the length of a
  step back later, as before, so that a client of an earlier release, which is
  silent for that long after a step back, is not timed out by a newer driver
  ([ADR 0109](docs/decisions/0109-measure-every-interval-on-a-nano-clock-and-keep-the-epoch-clock-for-what-another-process-reads.md)).
- Added: two gauges a cluster member stores in its driver's counters file.
  `cluster.leader_member_id` is the id of the member it leads as or follows, and -1
  while it has none: in init, canvass, nominate and the two ballots, so from the
  start of an election until it leads or takes a leader's new leadership term, and
  in the canvass between two replications of terms it missed.
  `cluster.election_cause` says why its last election
  began: 0 it started, 1 its leader said nothing for the leader heartbeat timeout, 2
  its image of the leader's log was lost, 3 it led and lost its quorum, 4 a message
  carried a term above its own, 5 its election before failed. `cavalry-raft` gains
  `Consensus::leader_gauge`, `Consensus::election_cause` and `ElectionCause`
  ([ADR 0102](docs/decisions/0102-publish-who-a-member-follows-and-why-its-last-election-began-as-two-gauges-on-both-paths.md)).
- A `cavalry:udp` publication's channel may name `term-length=<length>`, the term
  length of its log: a power of two from 65536 to 67108864, written in bytes or with
  `k`, `m` or `g`, as `term-length=1m`. A log is three terms and resident from its
  creation, so a stream that names `256k` holds under 1 MiB where the default holds
  48 MiB: three servers that each record one feed and follow the two others held
  11.8 MiB of driver directory each with the key and 248 MiB without it. The longest
  message is the term ÷ 8 and the publication window half the term, so name a term
  that holds what the publisher writes in 16 milliseconds at its fastest. A channel
  that names none has the 16 MiB term, as before. In Aeron, this is the `term-length`
  channel parameter. A publication on `ssc=true` has a new counter,
  `sender.joins_refused`: the status messages of receivers that could not join it while
  it was alone with its recording, because the publisher wrote more than a term before
  they answered, which a longer term ends, or while they were away. The refusal of a
  message that is too long names the key, and so does the refusal of a publication
  whose log the driver directory has no room for.
  `spec/udp.md` is at version 4 and `spec/client-protocol.md` at version 10; a
  subscription's, a destination's and a replay's channel refuse the key with code 1,
  and a join under another term length is refused
  ([ADR 0099](docs/decisions/0099-let-a-cavalry-udp-publications-channel-name-its-term-length.md);
  card 272).
- Changed: `cavalry doctor`'s `cluster-member` note ends with who the member follows
  and why its last election began, read from `cluster.leader_member_id` and
  `cluster.election_cause`, and `cluster-joining` names the leader the member has
  taken from that gauge. A member that elects its leader, which no member started
  with `cavalry run` is yet, gets findings of its own: `cluster-no-leader` says why
  the election began and that a quorum elects a leader, `cluster-joining` covers a
  replication and a catch-up, and neither says to start the cluster again
  ([Run a cluster](docs/how-to/run-a-cluster.md#when-it-does-not-work)).
- `cavalry doctor` now tells a publication that is connected by its recording alone
  from one that nobody answers. A `cavalry:udp` publication whose channel names
  `ssc=true` and whose stream has a live recording gets a note,
  `udp-publication-recorded-alone`, with the bytes its sender passed without sending
  them, where it got the `udp-publication-not-connected` warning. That warning now
  names the key when the stream is recorded and the channel does not name it, and
  says that a recording would connect the publication when the channel names it and
  nothing records the stream
  ([Record a stream](docs/how-to/record-a-stream.md); ADR 0098; card 271).
- `cavalry doctor` now says when a term is too short for its stream. A `cavalry:udp`
  publication that is alone with its recording under `ssc=true` and has refused a
  receiver's join, because the publisher wrote more than a term before the receiver
  answered, gets the warning `udp-publication-join-refused`, read from the
  publication's `sender.joins_refused`, where it got the note
  `udp-publication-recorded-alone`. `recording-stalled` says when the room it reads
  is a short window, 4 MiB or less. Both name `term-length` as the remedy
  ([Record a stream](docs/how-to/record-a-stream.md); ADR 0099; card 272).
- A cluster member that is a candidate goes back to canvass as soon as it cannot win
  its ballot: when it reads a vote against its candidate term, or holds no vote of
  its own for that term. It waited out the election timeout, 1 s, before. A split
  vote, two members that nominate themselves within a few milliseconds of each
  other, now costs a second nomination delay of at most 500 ms: in memory the
  same election closes 132 ms after the cluster's start where it took 1,129 ms.
  `cavalry_proto::cluster::ballot` says whether a vote against has lost a ballot,
  and `cluster.ballots_lost` counts as before
  ([ADR 0105](docs/decisions/0105-lose-a-ballot-at-its-first-vote-against.md)).
- A cluster member that replicated a term it lacked goes back to canvass with no
  member's report, and so waits for its leader's answer. With the reports it held
  before, read against the shorter log it had then, it could nominate itself the
  moment it had caught up and cost a running cluster its leader for an election:
  in memory, at eight of twenty seeds, after a leader had started again on an
  empty log directory
  ([ADR 0106](docs/decisions/0106-canvass-with-no-reports-after-a-replication.md)).
- `cavalry-proto` reads and writes the file in which a cluster member lists the
  recordings that hold its log, so that a service can read a log that is in several
  recordings: `LogRecordings::read`, `LogRecordings::recording_at` and
  `write_log_recordings`, with the file's layout in `spec/cluster.md`, "The log's
  recordings". No member writes the file yet and no service reads it: the changes
  that follow build both
  ([ADR 0103](docs/decisions/0103-list-the-recordings-of-a-members-log-in-its-driver-directory-for-a-service-to-read-in-order.md)).
- A cluster member lists the recordings that hold its log in a file in its driver
  directory, `log-recordings-<member id>`, written before its
  `cluster.log_recording_id` counter names a recording and removed when the member
  closes, after the member has stored −1 in that counter. `ConsensusModule::do_work` returns the new `RaftError::LogRecordings`,
  with what to do, when the member cannot write the file: to make the driver
  directory writable, or, when the list the member made is one the file's format
  refuses, that the fault is the member's own and is to be reported. In each duty cycle
  that fails so the member still replicates, and it names no recording to a service
  until the file is written; `cavalry run` tries such a cycle again every 100 ms and
  stops the member after 10 s of them, as for any error of a duty cycle, and
  `cluster.log_recordings_unwritten` counts each. A member
  truncates no recording of its log while the counter names one. No service reads
  the file yet: the change that follows does
  ([ADR 0103](docs/decisions/0103-list-the-recordings-of-a-members-log-in-its-driver-directory-for-a-service-to-read-in-order.md)).
- A service reads its cluster member's committed log across the member's recordings.
  A member's log is in several recordings once the member has left the log and
  joined it again or caught up through a replay, and a service whose position was
  below the newest one was refused with error code 23. The member lists the
  recordings of its log in a file in its driver directory, `log-recordings-<member
  id>`, and `Cavalry::committed_log(position)`, `cavalry_committed_log` in C and
  each client's call now open the recording that holds the position. A handle is ended
  at its recording's stop with nothing reported, and the log opened again at the
  handle's position is the next recording, so a service that starts at 0 reads
  every entry once, in order. The example service opens the log again by itself. At
  the stop of a live recording that has stopped while the member still names it, as
  for the seconds a follower takes to leave a leader it lost, the log opened again
  is that recording, ended at once with nothing reported; the example then asks
  again after 100 ms, and not in a loop that spins. A
  service that opens the log while its member closes is told there is no log, and
  asks again: with no file the call loads the member's counter a second time, and
  opens the live recording only when the counter still names it. No
  call is added and none changes
  ([Read a cluster's committed log from a service](docs/how-to/read-the-committed-log.md);
  [ADR 0103](docs/decisions/0103-list-the-recordings-of-a-members-log-in-its-driver-directory-for-a-service-to-read-in-order.md)).
- The five clients' committed log rounds under `conformance/` read beside a cluster
  member whose log is one recording that begins at position 0, which
  `conformance/log-member.sh` finds from each member's file of its log's
  recordings, and check that recording's id where they expected recording 0 beside
  member 1. A member that joined its leader's log late holds its log in two
  recordings, and a round beside it would read its one entry from a recording that
  has stopped
  ([ADR 0103](docs/decisions/0103-list-the-recordings-of-a-members-log-in-its-driver-directory-for-a-service-to-read-in-order.md)).
- A cluster started with `cavalry run` elects its leader. The members canvass, one
  nominates itself and wins the others' votes, and when the leader is lost the two
  that remain elect another after the leader heartbeat timeout, 10 s, in an election
  of some tenths of a second. A leader whose member stops running while its driver
  runs on is replaced too, after one election or several, each 10 s after the last:
  10 s to 52 s in the runs measured. Which member leads is no
  longer the one with the lowest id; `cavalry doctor` names the leader on every
  member and says why its last election began. A member that starts late, or that
  is behind its leader, catches up and joins where it was left out before
  ([Run a cluster of three members](docs/how-to/run-a-cluster.md);
  [ADR 0104](docs/decisions/0104-have-the-consensus-module-elect-its-leader-and-take-the-appointed-leader-out.md)).
- Changed: do not start one member alone on a new log directory beside the others. It
  now joins and votes, with no record of its earlier votes. A member still does not
  start again on the log directory it kept; the cluster goes on with the two that
  remain, and `cavalry run` says so when it refuses. It also refuses, as
  `member refused (terms-lost)`, a log directory that holds the cluster's log and no
  `terms` file, which a new one would have been made for before. Keep each member's
  log directory on a volume, and run every member on this version: a member of the
  version before casts no vote
  ([Run a cluster of three members](docs/how-to/run-a-cluster.md#prerequisites)).
- Removed: `Consensus::new` and `memory::Cluster::new` in `cavalry-raft`, the
  appointed leader's path; `Consensus::with_election` and
  `memory::Cluster::with_election` are the constructors. `appointed_leader`,
  `appointed_canvass` and `leader_ready` in `cavalry_proto::cluster`, with their 25
  vectors. `cluster.appointed_leader_behind` is added by no member.
- A cluster's fault injection runs with `just test`: a member cut off from the others
  through a relay that loses and reorders datagrams, and a member throttled to a
  twentieth of a processor (`crates/cavalry-raft/tests/partition.rs` and
  `tests/throttle.rs`). In both the cluster commits while a quorum remains and every
  member's log holds every committed entry afterwards. What they measured on a
  laptop: a member cut off for 10 s or more joins again about 10 s after the cut is
  mended, the image cool-down of [`spec/udp.md`](spec/udp.md); and one throttled
  follower, stopped for 95 ms of every 100 ms as the test throttles on macOS, slows
  the cluster's commits to about 12,000 entries of 96 bytes a second, one receiver
  window each 100 ms, because the leader's log is sent under `fc=min`
  ([ADR 0052](docs/decisions/0052-build-raft-on-the-durable-log-fifth.md);
  [ADR 0111](docs/decisions/0111-cut-a-cluster-member-off-through-a-relay-in-the-test-and-throttle-one-as-a-process.md)).
- Removed: `cavalry doctor`'s checks `cluster-leader-behind` and
  `cluster-joined-late`, and every text of `doctor` that named an appointed leader
  or told an operator to start the cluster again. A cluster elects its leader, and
  `doctor` now says of every member what it said of a member that elects:
  `cluster-no-leader` and `cluster-joining`, each ending with the elections the
  member has failed and the counter of each rule. On a cluster member's driver the
  `checks run:` count of the report is 2 lower
  ([Run a cluster of three members](docs/how-to/run-a-cluster.md#when-it-does-not-work);
  [ADR 0107](docs/decisions/0107-take-the-appointed-leader-out-of-cavalry-doctor-and-retire-its-counter.md)).
- Removed: the counter `cluster.appointed_leader_behind`, id 113, which no member
  added since a cluster elects its leader. The id is never used again, and a driver
  refuses `add counter` for it. The `cluster.member.id` key's doc no longer calls
  the member with the lowest id the appointed leader.
- The durable log's format is version 3: the log recordings file is new, and no
  other file changes (`spec/durable-log.md`, "Log recordings").
- `cavalry-log` reads and writes the log recordings file, `log-recordings` in a
  cluster member's log directory: the list of the recordings that hold the member's
  log, kept in two slots so that a write a crash tore reads as the list before it
  (`recordings::RecordingsFile`). No member writes the file yet, and `cavalry run`
  still refuses a log directory that holds a term: the change that follows starts a
  member on the log directory it kept
  ([ADR 0108](docs/decisions/0108-list-the-recordings-of-a-members-log-in-its-log-directory-and-start-a-member-on-the-log-it-kept.md)).
- A cluster member that stopped starts again on the log directory it had. It reads
  its log back, joins the leader the others elected and replicates what it lacks,
  where before `cavalry run` refused the directory and a cluster that had lost a
  member could only be started again as a new one. The member keeps a list of the
  recordings that hold its log in a new file in its log directory, `log-recordings`.
  A log directory written before this change has no such file, and its member is
  refused as before, now with `member stopped (recordings)` where the message was
  `member refused (restart)`, and with what to do. Two members are still not started again: one
  whose host lost power or whose operating system crashed while it ran, which
  nothing refuses and the how-to tells you to leave stopped, and one whose log is
  in more than 1,024 recordings, which `cavalry run` refuses with `log-forgotten`.
  Four counters say what a member's list did: `cluster.log_recordings_listed`,
  `cluster.log_recordings_unsynced`, `cluster.log_recordings_forgotten` and
  `cluster.truncations_finished`
  ([Run a cluster of three members](docs/how-to/run-a-cluster.md), step 7;
  [ADR 0108](docs/decisions/0108-list-the-recordings-of-a-members-log-in-its-log-directory-and-start-a-member-on-the-log-it-kept.md)).
- `cavalry doctor` now reports three more of a cluster member's counts, each with
  what to do: `WARN cluster.log_recordings_unwritten`, a member that could not
  write the file of its log's recordings for its service in its driver directory;
  `WARN cluster.log_recordings_unsynced`, one that could not write or sync the list
  of them in its log directory; and
  `WARN cluster.log_recordings_forgotten`, one whose log is in more than 1,024
  recordings and that will not start again on its log directory. On a cluster
  member's driver the `checks run:` count of the report is 3 higher
  ([Run a cluster of three members](docs/how-to/run-a-cluster.md#when-it-does-not-work);
  [ADR 0108](docs/decisions/0108-list-the-recordings-of-a-members-log-in-its-log-directory-and-start-a-member-on-the-log-it-kept.md)).
- A cluster member whose duty cycle faults on one consensus message no longer loses
  the messages read with it: each is handed to the election as the next cycle would
  have handed it, and the cycle returns the first fault. Before, up to fifteen
  messages of the same poll were taken from the stream and dropped with no count
  ([`cavalry-raft`'s README](crates/cavalry-raft/README.md)).
- A leader whose log publication refuses an entry for a reason that waiting does not
  mend now says what to do: `member stopped (append)` names the refusal, `closed`,
  `max-position-exceeded` or `too-long`, and the next step for each, where the
  message was a driver error with none
  ([Run a cluster of three members](docs/how-to/run-a-cluster.md#when-it-does-not-work)).
- A cluster member no longer holds its duty cycle's thread while it waits for a
  recording to stop, which it did for up to 1 s each time it left the log, gave up
  the lead or ended a catch-up. The cycle that asks the stop returns at once, the
  member stays where it is, and a later cycle reads where the recording stopped. A
  member in init now leaves the consensus messages that arrive on the stream and
  acts on them once it has left init, where before it read and dropped them with no
  count. `Io::leave_log`, `Io::remove_log` and `Io::remove_catchup` return whether
  they are done ([`cavalry-raft`'s README](crates/cavalry-raft/README.md)).
- `cavalry run` now stops at once when the thread of its cluster member panics.
  Before, the member was gone and the process ran on as a driver in no cluster until
  a signal. It says so in the line `cavalry run: the cluster member stopped, so the
  driver stops`, closes the driver and exits 1, as it does after 10 s of duty cycles
  that fail ([Run a cluster](docs/how-to/run-a-cluster.md#when-it-does-not-work); card 257).
- `cavalry doctor` now says why such a driver closed. The new counter
  `run.member_given_up` counts each time `cavalry run` gives its cluster member up. It
  is one of the driver's own counters, so it is in the directory the closed driver
  leaves, and `doctor` reports it there as `WARN run.member_given_up` with what to do
  ([Counters](docs/reference/counters.md)). Its id is 148, and a static counter is in
  the record of its id, so `cavalry_shm::counters::CountersFile::create` now refuses a
  capacity of 64 or 128 with `full`; a driver's own file has 16,384 records.
- `cavalry doctor` now looks up each host name of `CAVALRY_CLUSTER_MEMBERS` once. A
  name that resolves to no address is one `FAIL cluster-members` finding that names
  every endpoint the host has, where each of a member's five endpoints was looked up
  and reported by itself.
- `cavalry::Idler` is new: an idle strategy with the state of its backoff, the one
  each thread of the driver holds, for a duty cycle a program runs beside the driver.
  The thread of `cavalry run`'s cluster member idles with it, so the backoff's figures
  are written once.
- `Subscription::controlled_poll` reads a stream with a handler that answers for each
  fragment whether the read takes it: `Action::Continue` takes it and goes on,
  `Action::Break` takes it and ends the read of that image, and `Action::Abort` leaves
  it at the image's position, so that the next read hands the same fragment over
  again. A reader that cannot use a fragment yet, because the publication it would
  offer it on is back-pressured, leaves it unread, and its own publisher is held at
  its window with nothing buffered between them. In Aeron, this is
  `Subscription.controlledPoll` with a `ControlledFragmentHandler`, without its
  `COMMIT` action. `TermReader::controlled_poll` is the same read of one log in
  `cavalry-shm`. `spec/log-buffer.md` stays at version 1: no byte of the file changes
  ([ADR 0114](docs/decisions/0114-give-a-subscription-a-controlled-poll-whose-handler-can-leave-a-fragment-unread.md);
  work item 229).
- Cavalry's work is tracked as work items on the team's Brigade Board instead of Trello
  cards ([ADR 0113](docs/decisions/0113-track-cavalrys-work-on-the-brigade-board-and-map-the-trello-cards-it-carried.md)):
  the Claude Code skill `/work-item-start` takes a work item through to `master`;
  `/next-task`, `/pr` and `/commit` read and name work items; and `/trello-create`,
  `/trello-read` and `/trello-start` are removed. A commit's number is its work item's
  ([Implement a feature](docs/how-to/implement-a-feature.md)).
- `cavalry-raft` has a cluster member's sessions, the member's side of the session
  protocol: `Sessions` answers a session connect with a redirect on a follower, and on
  the leader refuses it or accepts it, appends a session's messages to the log, closes
  a session that is silent for 10 s, and tells every open session of a new term. A
  session is opened and closed by committed entries of the log on every member, so a
  new leader has the sessions of the leader before it. Eight counters are new in
  `counters.toml`: the gauge `cluster.sessions`, and `cluster.sessions_accepted`,
  `cluster.sessions_opened`, `cluster.sessions_closed`, `cluster.sessions_timed_out`,
  `cluster.sessions_refused`, `cluster.connects_dropped` and `cluster.ingress_ignored`.
  No member reads the ingress stream yet: the consensus module drives `Sessions` in
  the next change, and a client has nothing to connect to until then.
  `spec/cluster.md` stays at version 0: no field of a message changes
  ([ADR 0115](docs/decisions/0115-keep-a-clusters-sessions-on-every-member-opened-and-closed-by-the-log.md);
  work item 229).
- A cluster member serves sessions: `cavalry run` in a member's role, and
  `ConsensusModule` in a program, read the ingress stream on the member's `ingress`
  endpoint. A follower answers a session connect with a redirect to its leader; the
  leader opens the session, appends its messages to the log with its own term and
  the cluster's time, closes it when its client is silent for 10 s, and a member
  that replaces a lost leader has the session from its log and sends the client the
  new leader event. The member's `cluster.sessions` gauge and its seven session
  counters are in its driver's counters file. A message of a session is one frame,
  1,344 bytes of payload at most: a longer one, a fragment or a message whole in
  one frame of a longer MTU, is counted in `cluster.messages_rejected` and nothing
  of it is acted on. A members string whose ingress endpoints are
  longer than 1,320 bytes as a redirect lists them is refused when the member
  starts. The member's consensus module reads its own log for its sessions on a
  stream of its own, the log replay stream, 103: `Cavalry::committed_log_on(stream_id,
  position)` is `Cavalry::committed_log` on a stream the caller names, and
  `LOG_REPLAY_STREAM_ID` names that one. No client of Cavalry's own speaks the
  protocol yet, and a service does not
  reply to a session yet. `spec/cluster.md` stays at version 0: no field of a
  message changes
  ([ADR 0116](docs/decisions/0116-read-a-members-sessions-from-its-committed-log-and-serve-them-from-its-terms-base.md);
  work item 229).
- A Rust client holds a session with a cluster: `Cavalry::connect_cluster(members,
  response_channel)` asks the members in turn, follows a redirect to the leader and
  returns a `ClusterSession`, or a `ClusterError` that says what to do.
  `ClusterSession::offer` sends the leader a message of one frame, and
  `ClusterSession::poll` hands over the cluster's replies with the cluster's time,
  sends the session's keepalive every 500 ms, follows the cluster to a new leader and
  says when the cluster closed the session, or when the session's leader was lost
  and no member took its place in 20 s. Call `poll` at least every 500 ms. The
  session's calls for the C ABI and the five other languages come with the next
  change ([ADR 0117](docs/decisions/0117-open-a-cluster-session-from-the-client-with-a-publication-to-every-member.md);
  work item 229).
- A decision that waits, on the owner, on another session or on evidence not yet
  measured, is a work item on the Brigade Board tagged `decision` and `cavalry`, and
  no ADR file is Proposed any more: an ADR lands Accepted with the change it
  explains, and names the work item it was carried by or made in. `just lint-docs`
  refuses a file whose Status is Proposed and says what to do, and `/next-task` reads
  the board for the decisions that wait
  ([ADR 0119](docs/decisions/0119-keep-a-decision-that-waits-on-the-brigade-board-and-never-as-a-proposed-file.md);
  work item 307).
- The book's search returns pages, not the headings within a page: a result opens
  its page with the words highlighted. The search index is 7.3 MB where it was
  9.9 MB, close to the 10 MB at which mdBook warns and `just docs` fails
  ([ADR 0120](docs/decisions/0120-index-the-books-search-by-page-so-that-its-index-stays-under-mdbooks-warning.md);
  work item 229).
- A Rust program runs a cluster's service: `Cavalry::cluster_service()` returns a
  `ClusterService` beside the cluster member on the client's driver, and
  `ClusterService::poll` hands over each committed entry, a session's message, a
  session's open or close, or a term's first entry, with its position, its term and
  the cluster's time. The handler answers a session with `Replies::reply`, from the
  session's own open event on: a reply that reaches a client before its
  `connect_cluster` returns is kept, and the session's polls hand it over. Every
  member's service runs the same handler, and the one beside the member that led the
  entry's term sends, while that member leads the term still: a member that has
  stopped leading it has a service that sends nothing for it, so a reply of an
  earlier term does not come long after the next leader's. A reply a client does not take is tried again for 500 ms and
  then dropped, counted in the new counter `cluster.replies_dropped`, so one client
  that does not read delays the others once and never stops the service. The
  service's calls for the C ABI and the five other languages come with the next
  change ([ADR 0118](docs/decisions/0118-reply-to-a-session-from-the-service-beside-the-entrys-leader-and-wait-for-no-client-past-the-keepalive-interval.md);
  work item 229).
- A cluster session's replies never go back a term. `ClusterSession::poll` now hands
  its handler each reply with a `ReplyHeader`, the leadership term of the entry the
  reply answers and the cluster's time, where it handed over the time alone: a
  handler `|payload, time|` becomes `|payload, header|`, with `header.timestamp`. A
  reply of a term below that of a reply the session has handed over is a stale
  reply. It reaches a client only around a change of leader, while the member that
  led before still answers. The session passes it over and counts it, in the new
  counter `cluster.replies_stale` on the client's driver and in
  `ClusterSession::stale_replies()`, and `cavalry doctor` on the client's host
  reports the count above 0 with the session's id. Once a program has read a reply of
  a term, it
  reads no reply to an entry of an earlier term: where its service answers each
  message at the message's own entry, a message it offered in an earlier term that
  has no answer yet has none coming, and it sends the message again
  ([ADR 0121](docs/decisions/0121-hand-a-sessions-handler-each-replys-term-and-pass-over-a-reply-of-a-term-below-one-handed-over.md);
  work item 229).
- A program in C holds a session with a cluster. The C ABI is at version 4:
  `cavalry_connect_cluster` opens the session, `cavalry_cluster_session_offer` sends
  the leader a message with a publication's result codes, and
  `cavalry_cluster_session_poll` hands the fragment handler each reply and is the
  session's duty cycle. The handler reads a reply's leadership term and the
  cluster's time with `cavalry_cluster_reply_values`. A header now says what it
  carries: `cavalry_header_values` refuses a cluster session's header, and
  `cavalry_cluster_reply_values` a subscription's or a committed log's, each with
  the new code `CAVALRY_ERR_WRONG_HEADER`. The connect's own refusals are the codes
  140 to 143, `CAVALRY_ERR_CLUSTER_*`. A package generated for version 3 refuses
  the library until it is regenerated; the five clients bind the new functions, and
  each gains its session object in the change after this one. A cluster's service
  comes with version 5
  ([ADR 0122](docs/decisions/0122-take-the-c-abi-to-version-4-with-the-cluster-session-through-the-one-fragment-handler.md);
  work item 229).
- A program in C runs a cluster's service. The C ABI is at version 5:
  `cavalry_cluster_service` makes a service beside the member on the client's
  driver, and `cavalry_cluster_service_poll` hands the fragment handler each
  committed entry and is the service's duty cycle. The handler reads the entry with
  `cavalry_cluster_entry_values`, answers a session with
  `cavalry_cluster_service_reply`, which returns one of six reply codes,
  `CAVALRY_CLUSTER_REPLY_*`, and says whether the entry is taken with
  `cavalry_cluster_service_action` and `CAVALRY_ACTION_ABORT`, `_BREAK` or
  `_CONTINUE`. A service's poll holds the client it was called with: from inside
  the handler a function that takes that client answers `CAVALRY_ERR_POLLING`, a
  refusal that is new for every function that takes a client. The new error codes
  are 144 to 146, `CAVALRY_ERR_CLUSTER_ENTRY`, `_NO_ENTRY` and `_ACTION`. A package
  generated for version 4 refuses the library until it is regenerated; the five
  clients bind the new functions, and each gains its service object in a change
  after this one
  ([ADR 0123](docs/decisions/0123-take-the-c-abi-to-version-5-with-the-cluster-service-answered-from-inside-the-one-fragment-handler.md);
  work item 229).
- A Python program holds a session with a cluster and runs a cluster's service.
  `client.connect_cluster(members, response_channel)` returns a `ClusterSession`:
  `offer` sends the leader a message, and `poll` hands a handler each reply with its
  leadership term and the cluster's time. `client.cluster_service()` returns a
  `ClusterService`: `poll` hands a handler each committed entry with its values, the
  handler answers a session with `service.reply`, and what it returns, nothing,
  `cavalry.CONTINUE`, `cavalry.BREAK` or `cavalry.ABORT`, says what becomes of the
  entry. A service's handler that raises, or returns anything else, `True` among
  them, has its entry aborted: the poll ends at it,
  raises `HandlerError`, and the next poll hands the entry over again, so a service
  never passes an entry it did not apply. `just conformance` runs the cluster round
  through the Python client
  ([ADR 0124](docs/decisions/0124-give-each-client-a-session-object-and-a-service-object-whose-handlers-failure-aborts-its-entry.md);
  [the Python client](clients/python/README.md); work item 229).
- A Node program holds a session with a cluster and runs a cluster's service.
  `client.connectCluster(members, responseChannel)` returns a `ClusterSession`:
  `offer` sends the leader a message, and `poll` hands a handler each reply with its
  leadership term and the cluster's time. `client.clusterService()` returns a
  `ClusterService`: `poll` hands a handler each committed entry with its values, the
  handler answers a session with `service.reply`, and what it returns, nothing,
  `cavalry.CONTINUE`, `cavalry.BREAK` or `cavalry.ABORT`, says what becomes of the
  entry. A service's handler that throws, or returns anything else, has its entry
  aborted: the poll ends at it, throws `HandlerError`, and the next poll hands the
  entry over again. An `async` handler returns a promise, which is no action, so write
  the handler as a plain function. `just conformance` runs the cluster round through
  the Node client
  ([ADR 0124](docs/decisions/0124-give-each-client-a-session-object-and-a-service-object-whose-handlers-failure-aborts-its-entry.md);
  [the Node client](clients/node/README.md); work item 229).
- A Go program holds a session with a cluster and runs a cluster's service.
  `client.ConnectCluster(members, responseChannel)` returns a `*ClusterSession`:
  `Offer` sends the leader a message, and `Poll` hands a handler each reply with its
  leadership term and the cluster's time. `client.ClusterService()` returns a
  `*ClusterService`: `Poll` hands a handler each committed entry with its values, the
  handler answers a session with `service.Reply`, and what it returns,
  `ActionContinue`, `ActionBreak` or `ActionAbort`, says what becomes of the entry. A
  service's handler that panics, or returns any other value, has its entry aborted:
  the poll ends at it, returns a `*HandlerError`, and the next poll hands the entry
  over again. A service's `Poll` is a call on its client and takes no lock, so that
  client is one goroutine's from `ClusterService` to the service's `Close`. Every call
  on that client from inside the service's handler, `client.Close()` among them, is
  refused with `ErrPolling`, and a refused `client.Close()` leaves the client open. `just
  conformance` runs the cluster round through the Go client
  ([ADR 0124](docs/decisions/0124-give-each-client-a-session-object-and-a-service-object-whose-handlers-failure-aborts-its-entry.md);
  [the Go client](clients/go/README.md); work item 229).
- A Java program holds a session with a cluster and runs a cluster's service.
  `client.connectCluster(members, responseChannel)` returns a `ClusterSession`:
  `offer` sends the leader a message, and `poll` hands a `ReplyHandler` each reply with
  its leadership term and the cluster's time. `client.clusterService()` returns a
  `ClusterService`: `poll` hands a `ServiceHandler` each committed entry with its
  values, the handler answers a session with `service.reply`, and what it returns,
  `Abi.ACTION_CONTINUE`, `Abi.ACTION_BREAK` or `Abi.ACTION_ABORT`, says what becomes of
  the entry. A service's handler that throws, or returns any other value, has its entry
  aborted: the poll ends at it, throws `HandlerException`, and the next poll hands the
  entry over again. A service's `poll` is a call on its client and takes no lock, so
  that client is one thread's from `clusterService()` to the service's `close()`.
  Every call on that client from inside the service's handler, `client.close()` among
  them, is refused with `Abi.ERR_POLLING`, and a refused `client.close()` leaves the
  client open.
  `just conformance` runs the cluster round through the JVM client
  ([ADR 0124](docs/decisions/0124-give-each-client-a-session-object-and-a-service-object-whose-handlers-failure-aborts-its-entry.md);
  [the JVM client](clients/jvm/README.md); work item 229).
- A .NET program holds a session with a cluster and runs a cluster's service.
  `client.ConnectCluster(members, responseChannel)` returns a `ClusterSession`:
  `Offer` sends the leader a message, and `Poll` hands a `ReplyHandler` each reply with
  its leadership term and the cluster's time. `client.ClusterService()` returns a
  `ClusterService`: `Poll` hands a `ServiceHandler` each committed entry with its
  values, the handler answers a session with `service.Reply`, and what it returns,
  `Abi.ACTION_CONTINUE`, `Abi.ACTION_BREAK` or `Abi.ACTION_ABORT`, says what becomes of
  the entry. A service's handler that throws, or returns any other value, has its entry
  aborted: the poll ends at it, throws `HandlerException`, and the next poll hands the
  entry over again. A service's `Poll` is a call on its client and takes no lock, so
  that client is one thread's from `ClusterService()` to the service's `Close()`.
  Every call on that client from inside the service's handler, `client.Close()` among
  them, is refused with `Abi.ERR_POLLING`, and a refused `client.Close()` leaves the
  client open.
  `just conformance` runs the cluster round through the .NET client, the last of the
  five: every generated client now has a session object and a service object
  ([ADR 0124](docs/decisions/0124-give-each-client-a-session-object-and-a-service-object-whose-handlers-failure-aborts-its-entry.md);
  [the .NET client](clients/dotnet/README.md); work item 229).
- `just bench` reads a shared-memory message benchmark's claim row with its subscriber
  held behind the publisher. Each such benchmark, the two log types, `client`,
  `recorded`, `recorded_purging` and `ffi`, now runs `--messages` twice in one loop:
  first with the subscriber at the publisher's tail, where the `one_way` row is read
  and the claim is reported as a new row, `claim_commit_<body>_<name>_at_tail`, never
  gated; then with the subscriber staying away from the log for as long as the
  publisher takes to claim 64 messages, where the gated `claim_commit` row is
  read. A subscriber at the tail reads the cache line the publisher writes next, and
  how many claims waited for that line followed a build's layout and a process's
  address space, so a claim row's p99.99 moved by a tenth or more with no instruction
  changed. The result carries each benchmark's meetings with the tail as `held_polls`
  ([ADR 0127](docs/decisions/0127-measure-a-claim-row-with-its-subscriber-held-behind-the-publisher.md); work item 316).
- The latency gate's baselines for the two bench hosts are re-recorded on the harness
  that reads a claim row with its subscriber held behind the publisher: the profiles
  `bench-linux`, `bench-linux-unchecked`, `grip-linux` and `grip-linux-unchecked` in
  `bench/baseline.json`, each from the eight processes its host ran at one tree on
  2026-11-14 and 2026-11-15. The gate compares a row's p99.99 with the slowest run in
  its baseline, and on `grip` that run is now 95 ns and 117 ns on the checked
  `claim_commit_32_client` and `claim_commit_32_recorded` rows, where 139 ns and
  160 ns stood since that profile was widened for one pull request, and 5,827 ns on
  `one_way_32_udp`, where 20,639 ns stood. Of the 48 gated rows, 19 are held to a
  slowest run more than 5 percent below the one that stood and three, all on
  `bench`'s checked profile, to one more than 5 percent above it, each named with its
  process in the commit. Each profile also holds the five `_at_tail` rows, which are
  reported and never gated. The link's profile, `bench-linux-link`, is as it was
  ([Run the bench](docs/how-to/run-the-bench.md), step 4;
  [ADR 0127](docs/decisions/0127-measure-a-claim-row-with-its-subscriber-held-behind-the-publisher.md);
  work item 316).
- The latency gate's baseline for the link between the two bench hosts,
  `bench-linux-link`, is re-recorded from the three link processes at `master`'s tree
  on 2026-11-15, after `master`'s own run there failed `udp_round_trip_32` twice with
  no line of the link rows changed. The row's tail had risen on the hosts: its runs
  read 190,207 to 244,863 ns where the entry of 2026-11-04 held 188,671 to 190,591,
  with the median where it was. The gate now fails that row above 257,106 ns, where
  it failed it above 200,120 ns; what widened the tail is not found and is with the
  bench hosts' other effects. `scripts/bench-compare.py --update` now writes a row
  that the harness runs once a process, as the link pass's two `_udp_mdc` rows are,
  with no runs list, where it refused the link's result files
  ([Run the bench](docs/how-to/run-the-bench.md), steps 4 and 5;
  [ADR 0033](docs/decisions/0033-record-a-bench-baseline-from-every-process-at-one-tree.md);
  work items 316 and 198).
- A tutorial runs a cluster in ten minutes:
  [Run a cluster in ten minutes](docs/tutorials/run-a-cluster.md). Three members on one
  host, a service beside each, and a client that sends numbers and reads the total. The
  leader is stopped, another member's service answers with the same total, and the
  stopped member comes back and reads the log to it. Its two programs are examples of
  the `cavalry` crate, `adder-service` and `adder-client`, and `just quickstart` runs
  the page's path after the README's
  ([ADR 0126](docs/decisions/0126-run-the-cluster-tutorials-path-in-just-quickstart.md);
  work item 229).
- The durable log's format is version 4: the snapshots file is new, and no other
  file changes (`spec/durable-log.md`, "Snapshots").
- `cavalry-log` reads and writes the snapshots file, `snapshots` in a cluster
  member's log directory: the list of the snapshots a start may begin from, each
  with its recording, its log position, its term and whose state it is, kept in two
  slots so that a write a crash tore reads as the list before it
  (`snapshots::SnapshotsFile`). No member takes a snapshot yet or writes the file:
  the changes that follow in work item 230 do
  ([ADR 0128](docs/decisions/0128-list-a-members-snapshots-in-a-file-of-their-own-in-its-log-directory.md)).
- A cluster member takes snapshots of its sessions. The leader asks for one each
  time its log has grown by 256 MiB, with a cluster action in the log, and every
  member writes its snapshot when it reads that entry: the open sessions and the
  next session id, as a recording of its own, listed in the member's snapshots
  file. The three members' snapshots are of one position and hold the same bytes.
  The member's counter `cluster.snapshot_position` says where its newest snapshot
  is, and `cavalry doctor` reports `cluster.snapshots_failed` above 0, a snapshot
  that a member gave up with its log whole ([ADR 0129](docs/decisions/0129-snapshot-a-members-sessions-when-its-read-of-its-log-reaches-the-leaders-action.md);
  [the cluster protocol](docs/reference/cluster.md)).
- `cavalry-raft`: `ConsensusModule::snapshot()` asks for a snapshot for the leader's
  own process, and `snapshot_position()` and `snapshot_counts()` say what a member
  took. `cavalry-proto` reads and writes a snapshot's two messages, cluster session
  and consensus module.
- A cluster member starts from its newest snapshot. Its start takes its sessions
  from the snapshot and reads its log from the snapshot's position, and no longer
  from position 0, so a start reads the log written since that snapshot: at most
  the 256 MiB between two snapshots and what was appended after. A member needs
  its log from that position alone. An operator can purge the recordings of a
  member's log that end below its newest snapshot while the member is stopped, and
  a member whose log is in more than 1,024 recordings starts again when its newest
  snapshot is at or above where the log it kept begins. A snapshot that a start
  cannot read is passed over for the one listed before it, or for none:
  `cluster.snapshots_passed_over` counts it and `cavalry doctor` reports it, and
  `cluster.snapshot_start_position` says where the member's read began. A service
  that starts from no snapshot reads its member's log from position 0, so purge
  nothing above `cluster.log_purge_position`, and nothing at all beside a service
  whose program does not call `ClusterService::restore`
  ([ADR 0130](docs/decisions/0130-start-a-member-from-its-newest-snapshot-and-hold-its-log-to-that-position-alone.md);
  [Run a cluster of three members](docs/how-to/run-a-cluster.md#when-it-does-not-work)).
- A member whose log's last recordings are gone, so that its log ends below the
  snapshot its start would read from, does not start on the shorter log: `cavalry
  run` refuses it with `member refused (listed-recording)`, naming the recording
  gone and both positions, as after a `purge recording` of one recording too many.
  Recordings purged below a snapshot are not counted in
  `cluster.truncations_finished`, which counts a truncation that a member's stop
  cut short
  ([Run a cluster of three members](docs/how-to/run-a-cluster.md#when-it-does-not-work)).
- A member whose log ends below its newest snapshot with no recording gone, as
  after a `truncate recording` of its log or a log directory put back from an older
  copy, does not start either: `cavalry run` refuses it with `member refused
  (log-short)`, naming both positions
  ([Run a cluster of three members](docs/how-to/run-a-cluster.md#when-it-does-not-work)).
- `cavalry-raft`: `ListedFound` gains `EndsBelowSnapshot`, with `end_position` and
  `from_position`, the refusal of a start whose log's last recordings are gone, and
  `RaftError` gains `LogShort`, with the same two positions, the refusal of one
  whose recordings are all held.
- `cavalry-raft`: `RaftError::LogForgotten` gains `from_position`, the position the
  start would read the log from, beside `floor_position`, and
  `snapshots_passed_over`, how many newer snapshots the start could not read. Its
  message names the two positions and, above 0, the count, with what to do first.
- A cluster's service takes a snapshot of its program's state. The leader's request
  for a snapshot is a new entry for a service's handler, `Entry::Snapshot`, and the
  poll that hands it over ends after it. `ClusterService::snapshot(client, state)`
  then writes the program's state, 1 GiB at most, with the open sessions, to a
  recording of the service's own, and tells the member, which lists the snapshot in
  its snapshots file beside its own. `ClusterService::snapshot_due()` says when one
  is asked for. The member's counter `cluster.service_snapshot_position` says where
  the newest one is, and `cavalry doctor` reports a snapshot that a service gave up,
  `cluster.service_snapshots_failed`, and one that a member could not list,
  `cluster.service_acks_rejected`. A program that takes no snapshots changes
  nothing. A service written in Python, Node, Go, the JVM or .NET takes none yet
  ([ADR 0131](docs/decisions/0131-have-a-service-write-its-own-snapshot-and-its-member-list-it.md);
  [the cluster protocol](docs/reference/cluster.md)).
- `cavalry-client`: `ClusterError` gains `NoSnapshotDue`, `SnapshotTooLong` and
  `SnapshotFailed`, whose `SnapshotCause` names the step. `cavalry-raft`:
  `ConsensusModule::service_snapshot_position()` and `service_snapshot_counts()`.
  `cavalry-proto` reads and writes the client session of a service's snapshot and
  the service ack.
- A cluster's service starts from its snapshot. `ClusterService::restore(client)`,
  called before the first poll, gives the program its state back as the newest
  snapshot of the service held it, and the service then reads its member's log
  from that snapshot's position, with the sessions that were open there. A program
  that does not call it reads the log from position 0, as before, and needs its
  member's whole log. A snapshot that the service cannot take is passed over,
  counted in `cluster.service_snapshots_passed_over` and reported by `cavalry
  doctor`, and the service reads from position 0. A driver that refuses the start
  for anything but the snapshot's recording, a registry at its bound among them,
  makes `restore` return the driver's error, and the program calls it again. The
  member's counter `cluster.log_purge_position` says from which position its log
  is needed, the lower of its own snapshot's and its service's: when the service's
  program calls `restore`, a recording of the member's log that stopped at or below
  it may be purged while the member is stopped. Beside a service whose program
  takes snapshots and never calls `restore`, purge nothing: the member cannot tell
  it apart, and the counter rises all the same
  ([ADR 0132](docs/decisions/0132-start-a-service-from-the-snapshot-its-member-names-when-its-program-asks.md);
  [the cluster protocol](docs/reference/cluster.md)).
- `cavalry-client`: `Restored`, what `restore` found, and
  `ClusterError::RestoreTooLate`. `cavalry-raft`:
  `ConsensusModule::log_purge_position()`.
- A cluster member's list of snapshots keeps the newest snapshot of each state. The
  list names 64 snapshots at most, and one more used to push out the oldest,
  whichever state it was of: a service that took no snapshot while its member took
  64 lost the one it had, and with a log purged below that snapshot it could not
  start. A full list now leaves out the oldest snapshot of a state that has a newer
  one. The file's format does not change
  ([ADR 0133](docs/decisions/0133-keep-the-newest-snapshot-of-each-state-in-a-members-list.md);
  [the durable log](docs/reference/durable-log.md)).
- A cluster can hold a standby: a member that follows the log and has no vote. Mark
  it in the members string with a seventh field, `,standby`, after its five
  endpoints. A standby records the log, takes snapshots and redirects clients, and
  it never leads and counts toward no quorum, so members that run with the same
  string wait for it in no election, and the commit position waits for no
  standby. It receives the leader's log as a follower
  does, so a standby that runs slowly, on a loaded host or over a slow link, holds
  the leader's log back as a slow follower does, and one that stops answering
  holds it for up to 5 s before the leader drops it: run a standby on a host and
  a link as fast as a voter's
  ([ADR 0134](docs/decisions/0134-mark-a-standby-in-the-members-string-and-change-one-mark-at-a-time.md),
  Consequences). A string names at least one voter (`members-voters`). To promote a
  standby, or to replace a lost voter with one, change one member's mark in the
  string and start each member again with it, the leader last:
  [Promote a standby to a voter](docs/how-to/promote-a-standby.md). Change one mark
  at a time, and make the next change only once every member that runs was started
  with the new string and follows one leader, and a quorum of the new voters is
  among them:
  two marks changed at once can lose a committed entry, and no member refuses it.
  A member on a host that does not answer may still run, with the older string:
  before you replace a lost voter, make sure that its process has ended and cannot
  come back
  ([ADR 0134](docs/decisions/0134-mark-a-standby-in-the-members-string-and-change-one-mark-at-a-time.md);
  [the cluster protocol](docs/reference/cluster.md)).
- `cavalry doctor` names a standby as one, counts a quorum over the voters, and
  reports a member that runs with other voters than the members string on its host
  (`cluster-voters`) and a standby that was asked for a vote
  (`cluster.standby_vote_requests`). Every member's `note cluster-member` line now
  ends with the members that its own string gives a vote to, `its members string
  gives a vote to members 0, 1 and 2`: read the lines of all members together to
  find one that was started with another string. Two gauges say which string a
  member runs: `cluster.voters` and `cluster.standby`.
- `cavalry-proto`: `Member::standby`, `STANDBY_MARK` and `MembersError::NoVoter`.
  `cavalry-raft`: `Consensus::with_standbys`, `Consensus::is_standby`,
  `Consensus::voters`, `MembersRefused::NoVoter`, and in its in-memory cluster
  `Cluster::with_standbys` and `Cluster::restart_with`.
- A cluster member whose catch-up ended ahead of its recording of the live log runs
  on. A follower that joins late catches up through a replay, and that replay can
  pass what the follower's live recording has synced while a slower member paces
  the leader's log. The member's read of its own log then asked its driver for a
  position that the live recording had not reached, the driver refused with error
  23, and each duty cycle failed on that refusal for as long as the live recording
  was behind: `cavalry run` gave the member up when that lasted 10 s. There is now
  no log at that position yet. The member waits and reads on when its live
  recording has reached it, and `Cavalry::committed_log` and
  `cavalry_committed_log` answer a service beside it with no log, `None` and a
  null handle, where they returned the refusal. A position past the end of a
  member's log is answered so too, where it was refused with error 23:
  `cluster-service --from` with such a position now waits, and the example's last
  line when its member has no log at its position reads `the member has no log
  from position`, where it read `the member's log ended`. Error 23 is still the
  answer for a position that is not a multiple of 32, for one below every recording
  the member keeps, for one that a purge of a stopped member's log took, and,
  beside a member of a version that writes no file of its log's recordings, for
  one past where its live recording stopped
  ([Read the committed log](docs/how-to/read-the-committed-log.md#when-it-does-not-work);
  [ADR 0135](docs/decisions/0135-answer-no-log-yet-where-a-members-live-recording-has-not-reached-the-position.md);
  work item 352).
- A cluster can be upgraded one member at a time, and one of three voters or more
  without stopping it. The cluster protocol moves to version 1, and `spec/cluster.md` now has the rule it lacked:
  the versions of one major form one cluster, and no version of a major changes a
  message's layout or what an entry does. Version 1 adds no message, field or
  entry. A member and a client of version 1 write 256, their version in semantic
  form, where those of version 0 wrote 0, in canvass position, request vote,
  session connect and session event; every message's header still carries 0, so
  a member of version 0 reads a member of version 1, and the two elect and commit
  as one cluster. `just conformance` now runs `conformance/upgrade/`, the gate of
  invariant 3 that no feature had needed: it builds the last tree of the version
  before beside the tree under test, upgrades a cluster of three on the loopback
  one member at a time, with a ballot that crosses the two versions, and holds
  every acknowledged entry to every member's log
  ([Upgrade a cluster one member at a time](docs/how-to/upgrade-a-cluster.md);
  [ADR 0136](docs/decisions/0136-run-the-versions-of-one-major-as-one-cluster-and-upgrade-from-the-last-tree-of-the-version-before.md);
  work item 231).
- `cavalry doctor` now names the version of the cluster protocol that a cluster
  member runs, at the end of the member's `note cluster-member` line: `it runs
  version 1 of the cluster protocol, 0.1.0`. While a cluster is upgraded, run
  `doctor` on each member to see which members are of the newer version. A member
  holds its own version in a new gauge, `cluster.protocol_version`, 256 for version
  1, and holds no other member's. A member of a build older than the gauge has
  none: every member of version 0, and one of the first build of version 1. Of
  such a member `doctor` says that `it has no cluster.protocol_version, so it runs
  a build older than that counter`, and an older build's own `doctor` prints no
  such clause at all. `WARN cluster.messages_rejected` now tells you to run every
  member on one major of the cluster protocol, where it said one version: members
  of one major read each other. `conformance/upgrade/` now holds what `doctor`
  names each member to the build that member runs, after every step of the upgrade
  ([Upgrade a cluster one member at a time](docs/how-to/upgrade-a-cluster.md);
  [ADR 0137](docs/decisions/0137-hold-a-members-version-of-the-cluster-protocol-in-a-counter-and-no-peers.md);
  work item 231).
- The finish line moved. The first release, version 0.1.0, is a beta that a team can
  use in place of Aeron's open-source Transport, Archive and Cluster, with a cluster
  that fails over by itself and with what Brigade's server runs held by a gate. It
  has nine conditions and twelve features, the sixth slice. Once the slice's first
  feature lands, the latency gate runs each night as a coarse check and paces no
  pull request, until the slice in which Cavalry is measured against Aeron. ADR 0061
  is superseded, and the gate across three hosts runs each night and for the release
  candidate instead of at every push. The survey page was read again at 20741de3,
  and the README's status now says that the cluster works on one host
  ([ADR 0138](docs/decisions/0138-draw-the-finish-line-at-a-beta-that-is-an-alternative-to-aeron-and-build-it-sixth.md);
  [Where is Cavalry, and what is left before the beta?](docs/explanation/where-cavalry-is-and-what-is-left.md);
  work item 360).
- The latency gate no longer paces a change. No pull request and no push takes a bench
  host: the gate runs each night at 07:17 UTC on `master`, and on demand for a branch
  with `gh workflow run bench.yml -f branch=<name>`. It fails a row whose p99.99 is
  more than 50 percent, and more than one step of the clock, above the slowest run
  recorded, where it failed at 5 percent; it is at 5 percent again when the slice that
  measures Cavalry against Aeron arms it. The allocation tests, the harness's own
  refusal of an allocation in a measured loop, and the lints still run for every pull
  request. A commit message and a pull request body carry no histograms: a change that
  adds work per message says what and why in one sentence. `scripts/bench-needed.py`,
  the `changes` job and `ci.yml`'s bench jobs are gone, and branch protection on
  `master` requires `gates (linux)` alone. A run of the workflow by hand is a report:
  it prints its comparisons and does not fail on them. A result names the commit it
  measured, which the workflow gives the harness in `CAVALRY_BENCH_GIT`. `/next-task`
  reads the scheduled runs, where two red nights in a row on one row are a task, and
  takes the three chains of ADR 0138 as the slice's order
  ([ADR 0139](docs/decisions/0139-run-the-latency-gate-each-night-as-a-coarse-check.md);
  [Run the bench](docs/how-to/run-the-bench.md); work item 361).
- The review loop's agent can now write a page of `spec/` when its pull request's
  branch adds an Accepted ADR that names the page: that page, its vectors and
  `spec/README.md`. The other files under `spec/` stay denied, and with no such ADR all
  of `spec/` is denied, as before. A review's blocker under `spec/` then costs one fix
  cycle, where it cost every cycle and then a person's session. The job asks `master`'s
  copy of `scripts/fixer-spec-pages.py` right after the checkout, takes its answer only
  when it is deny entries for `spec/`, and denies all of `spec/` without one. A run
  that an `@claude` comment starts is still denied `spec/`
  ([ADR 0140](docs/decisions/0140-let-the-fixer-write-a-spec-page-that-an-accepted-adr-on-its-branch-names.md);
  [Ask the agent to make a change](docs/how-to/ask-the-agent.md); work item 340).
- What Brigade's server runs on an embedded driver is a test of `just test`. Two test
  programs, `crates/cavalry/tests/feed_shape.rs` and
  `crates/cavalry/tests/feed_held_still.rs`, run the server's own use of Cavalry, call
  for call, in the shape it is pinned to and in the one it moves to, `ssc=true` with
  `term-length=1m`: the second holds a feed process still for 12 s and then kills it.
  A change that breaks a call the server makes fails there. A new page lists those
  calls and what the server relies on in each, and a how-to has the steps for a change
  to one of them. The page also names two things that do not hold: a `start
  recording` sent beside an earlier client that the driver has not timed out yet,
  which is work item 372, and the server's own read of a recording that ends in
  padding
  ([What does Brigade's server rely on?](docs/explanation/what-brigades-server-relies-on.md);
  [Change a call that Brigade's server makes](docs/how-to/change-a-call-that-brigades-server-makes.md);
  [ADR 0138](docs/decisions/0138-draw-the-finish-line-at-a-beta-that-is-an-alternative-to-aeron-and-build-it-sixth.md),
  condition 9; work item 362).
- `just conformance` holds that a log directory written by an older build opens under
  this one in place. `conformance/upgrade/log-directory.sh` builds the tree that
  Brigade's servers run, 620a2e29, has it write a log directory as a server writes its
  own, with two purges in it, once stopped and once killed, and then holds that this
  tree's `cavalry run` starts on it, that every record is read back at its position,
  that what was purged stays gone, and that the directory takes a new recording, in the
  server's shape and in the one it moves to. It is the rule for every change of the
  durable log's format: a driver opens a directory of the format before it with no step
  by an operator
  ([ADR 0141](docs/decisions/0141-open-in-place-a-log-directory-written-by-the-tree-that-servers-run-and-build-that-tree-on-every-run.md);
  [conformance/README.md](conformance/README.md), "The log directory's upgrade gate";
  work item 362).
- Brigade's server is built against `master` each night. The new workflow
  `.github/workflows/brigade-server.yml` runs at 06:43 UTC and by hand. It takes
  Brigade's `master`, points its server at this repository's tree in place of the
  commit the server pins, with the new `scripts/brigade-server-patch.py`, and runs
  Brigade's own tests of the server, its conformance suite on the Cavalry feed among
  them. The run is reported and not required: it is no required check and no check of
  a pull request. It runs on a runner of GitHub's own with a read-only token, no
  secret and no cache, since it runs another repository's code. A red night is a
  regression here, which is fixed, or a change made on purpose, which is said in the
  changelog and told to Brigade's sessions, or a failure of Brigade's own.
  `/next-task` reads the newest runs on `master` and names a red one that nobody has
  read ahead of the features. `gh workflow run brigade-server.yml --ref <branch>`
  builds the server against a branch before it lands, and the script does the same on
  a laptop
  ([Read the nightly run of Brigade's server](docs/how-to/read-the-nightly-run-of-brigades-server.md);
  [ADR 0142](docs/decisions/0142-build-brigades-server-against-master-each-night-through-a-cargo-patch.md);
  [ADR 0138](docs/decisions/0138-draw-the-finish-line-at-a-beta-that-is-an-alternative-to-aeron-and-build-it-sixth.md),
  feature 2; work item 362).
- A cluster member lists a snapshot of its consensus module only once its own log has
  synced to the snapshot's position, up to 2 s after the snapshot's recording stops,
  so that no crash leaves it a snapshot that its log does not reach and its start
  refuses; a log that does not sync in that time gives the snapshot up, counted in
  `cluster.snapshots_failed`
  ([ADR 0143](docs/decisions/0143-list-a-members-snapshot-once-its-log-has-synced-to-the-snapshots-position.md)).
- The durable log is at version 5: a recording's time index keeps the position its
  recorder last synced, and when the driver starts after a crash of any kind, a power
  loss included, it cuts each recording that was being made to that position and
  zeroes what lay past it, so that no frame a power loss left without its body is read
  back or replicated. `recording.cut_to_synced` counts each recording cut, and
  `cavalry doctor` explains it. A cluster member whose host lost power starts again on
  its log directory. A directory an earlier version wrote opens in place
  ([ADR 0144](docs/decisions/0144-keep-a-recordings-synced-position-in-its-time-index-and-cut-a-recording-a-crash-left-live-to-it.md)).
- A cluster member started on a new log directory beside members that hold the
  cluster's log comes back by itself. It takes a leader only once it has heard every
  other member, so it follows no leader that a later term deposed, and
  `cluster.leaders_withheld` counts the waits. It replicates the log, and it casts
  no vote and seeks no leadership until its log reaches what its leader held when it
  joined, the vote floor `cluster.vote_floor` holds. Meanwhile it votes only when
  every voter has reported a log the candidate's is at least and no other voter has
  named the term it is asked to vote in, and
  `cluster.votes_withheld` counts the requests it left unanswered. A follower now
  answers the canvass of a member whose log is empty. The rule "never start one
  member alone on a new log directory" is gone. Two cases that the rule held now
  lose a committed entry. In one, the member that lost its log and a member that
  never caught up elect while the one that holds the log is stopped. In the other, a
  new leadership term that the leader's sender held back by flow control, written
  before an entry the member had acknowledged, gives it a vote floor below that
  entry, and an election while it catches up loses the entry (work item 411). A
  volume for each log directory avoids both. The durable log is at version 6, a slot of
  the terms file's header
  ([ADR 0145](docs/decisions/0145-withhold-the-vote-of-a-member-that-lost-its-log-until-it-holds-what-the-cluster-held.md)).
- `cavalry doctor` names a cluster member that came back on an empty log directory.
  `WARN cluster.vote_floor` says how far its log is below its vote floor while it
  withholds its vote, and goes once it has caught up. `WARN cluster.votes_withheld`
  counts the requests it answered with no vote, and `WARN cluster.leaders_withheld`
  the leaders it passed over while its log is still empty and it has none, which
  names a member that is stopped or cannot reach it. Each line says what to do
  ([Run a cluster](docs/how-to/run-a-cluster.md);
  [ADR 0145](docs/decisions/0145-withhold-the-vote-of-a-member-that-lost-its-log-until-it-holds-what-the-cluster-held.md)).
- The C ABI is at version 6: a cluster service written in C takes a snapshot of its
  program's state with `cavalry_cluster_service_snapshot` after a poll that ends at
  the leader's request, now handed over as `CAVALRY_CLUSTER_ENTRY_SNAPSHOT`, and
  starts from its last snapshot with `cavalry_cluster_service_restore` before its
  first poll. The four ways these fail have codes of their own, 147 to 150. A program
  or a generated client's package built against version 5 is refused by a version 6
  library until it is rebuilt or regenerated; the five clients' packages in the
  repository are regenerated
  ([ADR 0146](docs/decisions/0146-take-the-c-abi-to-version-6-with-a-services-snapshot-and-its-start-from-one.md);
  [C ABI](docs/reference/c-abi.md#a-services-snapshot-and-its-start)).
- A cluster's leader takes a control toggle: a counter, `cluster.control_toggle`, that
  a command on its host adds to ask it for a snapshot. The leader appends one cluster
  action for each toggle it takes and says what it took in `cluster.control_toggle_taken`
  and `cluster.control_toggle_snapshot_position`. The command that adds the toggle,
  `cavalry snapshot`, is the next change
  ([ADR 0147](docs/decisions/0147-ask-a-member-for-a-snapshot-with-a-control-toggle-that-the-asking-command-owns.md);
  [Cluster protocol](docs/reference/cluster.md#snapshots)).
- `cavalry snapshot` asks a cluster for a snapshot now: run on the host of the member
  that leads, it has every member take one and prints the snapshot's log position once
  that member lists its own. Beside a member that does not lead it asks nothing and
  names the leader
  ([Ask a cluster for a snapshot](docs/how-to/ask-for-a-snapshot.md);
  [ADR 0147](docs/decisions/0147-ask-a-member-for-a-snapshot-with-a-control-toggle-that-the-asking-command-owns.md)).
- `cavalry doctor` names a request for a snapshot that waits beside a member now, as
  `cluster.control_toggle`: a note beside a leader that has not taken it yet, which
  names what holds it back, and a warning beside a member that does not lead, which
  names the leader or the election, or beside a leader of a build that takes no
  request
  ([Ask a cluster for a snapshot](docs/how-to/ask-for-a-snapshot.md#when-it-does-not-work);
  [ADR 0147](docs/decisions/0147-ask-a-member-for-a-snapshot-with-a-control-toggle-that-the-asking-command-owns.md)).
- The review loop's fixer now waits for each gate it runs, for up to 20 minutes. Before,
  a gate that ran past the Bash tool's 120 s bound, `just test` above all, went to the
  background, the session ended its turn and the run ended with nothing pushed and the
  pull request body unedited. A fix run that lands nothing now says so in a comment on
  the pull request, which hands the review's blockers to the author. And the run has a
  step, "What the session did with the Bash tool", that lists the programs the session
  ran or was denied, the bound it asked for and how it ended, by known names alone
  ([Ask the agent to make a change](docs/how-to/ask-the-agent.md); work item 409).
- A cluster's service written in Python takes a snapshot of its program's state and
  starts from one: `service.snapshot_due()`, `service.snapshot(state)` and
  `service.restore()`. `just conformance` holds them beside three members, with
  `cavalry snapshot` asking for the snapshot
  ([the Python client's README](clients/python/README.md);
  [ADR 0149](docs/decisions/0149-give-each-clients-service-a-snapshot-and-a-start-from-one-with-the-state-copied-to-the-caller.md)).
- A how-to shows a cluster's service that takes a snapshot of its state and starts
  from it, in Python, and `just conformance` runs the page's program as its steps do
  ([Take a snapshot of a service's state](docs/how-to/take-a-services-snapshot.md)).
- A cluster's service written for Node takes a snapshot of its program's state and
  starts from one: `service.snapshotDue()`, `service.snapshot(state)` and
  `service.restore()`. `just conformance` holds them beside three members
  ([the Node client's README](clients/node/README.md);
  [ADR 0149](docs/decisions/0149-give-each-clients-service-a-snapshot-and-a-start-from-one-with-the-state-copied-to-the-caller.md)).
- A cluster's service written for the JVM takes a snapshot of its program's state and
  starts from one: `service.snapshotDue()`, `service.snapshot(state)` and
  `service.restore()`. `just conformance` holds them beside three members
  ([the JVM client's README](clients/jvm/README.md);
  [ADR 0149](docs/decisions/0149-give-each-clients-service-a-snapshot-and-a-start-from-one-with-the-state-copied-to-the-caller.md)).
- A cluster's service written in Go takes a snapshot of its program's state and starts
  from one: `service.SnapshotDue()`, `service.Snapshot(state)` and
  `service.Restore()`. `just conformance` holds them beside three members
  ([the Go client's README](clients/go/README.md);
  [ADR 0149](docs/decisions/0149-give-each-clients-service-a-snapshot-and-a-start-from-one-with-the-state-copied-to-the-caller.md)).
- A cluster's service written for .NET takes a snapshot of its program's state and
  starts from one: `service.SnapshotDue()`, `service.Snapshot(state)` and
  `service.Restore()`. `just conformance` holds them beside three members
  ([the .NET client's README](clients/dotnet/README.md);
  [ADR 0149](docs/decisions/0149-give-each-clients-service-a-snapshot-and-a-start-from-one-with-the-state-copied-to-the-caller.md)).
- The C runner of `just conformance` holds a service's snapshot and its start from one
  over the header alone, as each client's runner does through its client. `cavalry
  doctor`'s text for a request for a snapshot that waits names each reason a leader
  leaves it, and the C ABI's page says that a snapshot's adds and commands wait the
  response timeout, 10 s, not the snapshot timeout
  ([ADR 0150](docs/decisions/0150-say-on-the-c-abis-page-that-a-snapshots-adds-and-commands-wait-the-response-timeout.md)).
- The copy of Brigade's feed in `just test` now follows its server 0.10.0, the tag
  `server-v0.10.0`, and its fix for a recording that ends in a term's padding: the
  reader keeps the furthest position the replay's image stood at, so a start reads such
  a recording to its end however late it learns that the replay ended. Two new tests
  hold it, one on a recording a stop left and one on a recording a kill left, which
  ends at its last record answered or at the term's end. The pages on Brigade's server
  now tell apart server 0.9.0, which the servers in production run on 620a2e29, server
  0.10.0 on d265af82, and what Brigade's `master` pins
  ([What does Brigade's server rely on?](docs/explanation/what-brigades-server-relies-on.md);
  work item 410).
- A cluster member whose truncation of its log faults part way, on a driver's refusal,
  a command not answered in time or a failed write, now owes that truncation. It asks
  for it again at each duty cycle, and until it finishes it neither leads nor joins a
  log, so it no longer stands in an election on an end it no longer holds or lists a
  recording past the cut that its next start would refuse (`listed-recording`).
  `cluster.truncations_faulted` counts such truncations, `cluster.truncation_owed`
  gives the position while one is owed, and `cavalry doctor` names the member
  ([ADR 0148](docs/decisions/0148-keep-a-member-whose-truncation-faulted-out-of-the-log-until-it-finishes-the-truncation.md);
  [Run a cluster](docs/how-to/run-a-cluster.md); work item 277).
- A cluster member's consensus module holds its log directory for its life, and a
  second module on it, of any member id, is refused with `log-directory-held` and
  writes nothing. A member whose process was killed holds nothing and starts again at
  once. On Linux, `cavalry doctor --log-dir` names the pid of the module that holds
  the directory. A member's `terms` file now syncs the log directory when it is
  created, as its other two files do
  ([ADR 0152](docs/decisions/0152-sync-the-log-directory-when-a-members-terms-file-is-created-and-hold-the-directory-for-the-consensus-modules-life.md)).
- A cluster member that led and steps down now follows the next leader at once. Its
  log subscription binds its own `log` endpoint, which its closed log publication held
  through a 5 s linger: before, the subscription was refused, and the member's duty
  cycles failed until the linger ended. The driver now ends a closed control-channel
  publication's linger when a subscription on the same driver needs its control
  address, counted in `subscription.lingers_ended`, and holds the subscription until
  the socket is gone
  ([ADR 0153](docs/decisions/0153-end-a-closed-control-publications-linger-for-a-subscription-on-its-control-address.md)).
- A cluster member that followed and wins an election now leads at once. Its log
  publication binds its own `log` endpoint as its control address, which its follower
  subscription's endpoint held until the receiver closed it. Before, an election that
  closed while the receiver was still closing that endpoint failed the new leader's
  duty cycle. The driver now holds an `add publication` whose control address a
  receive endpoint still holds while that endpoint closes, counted in
  `publication.add_deferred`, and refuses one whose address a live subscription holds
  with a message that names it
  ([ADR 0154](docs/decisions/0154-hold-an-add-publication-while-a-receive-endpoint-that-holds-its-control-address-closes.md)).
- The cluster protocol is at version 2, which says how a cluster's service schedules
  and cancels a timer and how the timer's event reaches every member's service once,
  at one position. A member of this build writes version 2, which `cavalry doctor`
  names as `it runs version 2 of the cluster protocol, 0.2.0`, and forms one cluster
  with members of version 1. No service has the calls yet
  ([the cluster protocol](docs/reference/cluster.md);
  [ADR 0151](docs/decisions/0151-give-a-clusters-service-timers-that-every-service-decides-from-the-log.md)).
- `cavalry doctor` now reports the `add subscription` and `add publication` commands
  the driver holds behind an endpoint that is closing
  (`subscription.add_deferred_waiting`, `publication.add_deferred_waiting`). It says
  what holds them and what to do, and, when `driver.registry_full` is above 0, that
  a registry refused as full may have been full while fewer were registered, since
  held adds take slots too, though the counters do not say whether an add was held
  when the refusal came
  ([Publish between two hosts](docs/how-to/publish-between-two-hosts.md)).
- A cluster's service now ends one way when its member's driver stops.
  `ClusterService::poll` of a closed client returns one error,
  `ClusterError::Client(ClientError::Closed(reason))`, and
  `cavalry_cluster_service_poll` −1 with `CAVALRY_ERR_CLOSED`, at every poll. Before,
  the poll gave that error, a fault of the log's read (`CAVALRY_ERR_FAULT_CLOSED`),
  the command ring's refusal, or 0 for as long as it was called, by what the service
  held and when it polled. A command that tells its caller how it went and finds
  the driver gone on the command ring now closes the client and returns
  `ClientError::Closed`, where it returned `ClientError::CommandRing` until the
  client's conductor saw the same. A service's close at a client that is closed is
  no error, as a publication's is none. The tutorial's `adder-service` ends on the one
  error with the line the tutorial shows, where `just quickstart` failed now and
  then for the other endings, and the Python service of
  `docs/how-to/take-a-services-snapshot.md` ends on a poll that failed, where it
  polled a stopped driver for ever
  ([ADR 0155](docs/decisions/0155-give-a-poll-of-a-closed-client-one-error-and-close-the-client-at-a-command-that-finds-the-driver-gone.md)).
- `just conformance` holds every log directory that Brigade's servers hold or may hold,
  since both servers moved from Brigade's server 0.9.0 to 0.10.0 on 2026-11-24.
  `conformance/upgrade/log-directory.sh` builds both trees the servers have run,
  620a2e29 and d265af82, where it built 620a2e29 alone. It has them write three
  directories, each in its server's shape: 620a2e29's alone, 620a2e29's and then
  d265af82's in place, and d265af82's alone. It writes each with its last run stopped
  and again killed, and the one written in turn a third time, with 620a2e29's last run
  killed. This tree then opens each in place and reads back every record left
  ([ADR 0156](docs/decisions/0156-hold-in-the-upgrade-gate-every-directory-a-server-holds-each-trees-alone-and-the-trees-in-turn.md);
  [conformance/README.md](conformance/README.md), "The log directory's upgrade gate";
  work item 441). On CI's macOS runner alone, the gate writes server 0.9.0's directory
  alone, as before: with all seven, that runner was lost in 2 of 8 jobs, and with one
  tree in 2 of 39
  ([ADR 0160](docs/decisions/0160-keep-the-log-directorys-gate-on-one-tree-on-cis-macos-runner-and-track-the-lost-runner-as-a-fault-of-its-own.md);
  work item 456).
- A cluster member holds the timers that the service beside it tells it of, and
  its leader appends a timer event for each when it is due, the lower correlation
  id first of two with one deadline. Four counters say what it holds and did,
  `cluster.timers`, `cluster.timer_events`, `cluster.timers_replaced` and
  `cluster.timers_cleared`, and `cavalry doctor` reports a member that removed
  every timer it held. No service has the calls yet
  ([Run a cluster](docs/how-to/run-a-cluster.md#when-it-does-not-work);
  [ADR 0151](docs/decisions/0151-give-a-clusters-service-timers-that-every-service-decides-from-the-log.md);
  [ADR 0158](docs/decisions/0158-append-the-timer-event-of-the-lower-correlation-id-first-of-two-timers-with-one-deadline.md)).
- A cluster's service has timers in Rust: its program calls
  `Replies::schedule_timer` and `Replies::cancel_timer` while it handles an entry
  and is handed `Entry::Timer` when the timer is due, once, at one position beside
  every member. `Entry` gains that variant, so a `match` that names every entry
  needs an arm for it. A program schedules its first timer only once every member
  of its cluster runs version 2 of the cluster protocol. Three counters say what a
  service holds and did, `cluster.service_timers`,
  `cluster.service_timer_events_passed_over` and
  `cluster.service_timer_cancels_dropped`, and `cavalry doctor` names a leader
  that was not told of the timers its service has pending and a service that
  dropped a cancel. A service written through the C ABI has no timer yet
  ([cavalry-client](crates/cavalry-client/README.md);
  [Run a cluster](docs/how-to/run-a-cluster.md#when-it-does-not-work);
  [ADR 0151](docs/decisions/0151-give-a-clusters-service-timers-that-every-service-decides-from-the-log.md);
  [ADR 0159](docs/decisions/0159-report-to-the-program-a-publication-the-driver-refuses-while-a-service-tells-its-member-of-a-timer.md)).
- `just replay-check` holds a cluster service's timers. After the cluster it already
  checked, three more members on the loopback each run a program beside them that
  schedules a timer at each message, 200 in all; one program starts again from its
  snapshot, and the leader stops with its service while half the timers are pending.
  The gate fails unless the two members left and a program that reads one member's
  log from position 0, as a replay does, were each handed the same 200 timers, each
  once, at the same positions and times. It prints a `timers <program> <count>
  <hash>` line for each of the three. `examples/cluster-timers-check.rs` in `cavalry`
  is its program
  ([ADR 0151](docs/decisions/0151-give-a-clusters-service-timers-that-every-service-decides-from-the-log.md);
  [Run a cluster](docs/how-to/run-a-cluster.md); work item 419).
- The C ABI is at version 7 and gives a service's program its timers:
  `cavalry_cluster_service_schedule_timer` and
  `cavalry_cluster_service_cancel_timer`, for a call from inside the handler, and an
  entry of the kind `CAVALRY_CLUSTER_ENTRY_TIMER` with the timer's id in the new
  field `correlation_id` of `cavalry_cluster_entry_values_t`. A program built
  against version 6 is refused at its first call until it is rebuilt against this
  header, and a client's package of version 6 when it loads. A program of version
  6 was handed every timer event of the log as `_OTHER`; a program of this version
  is handed the event of a timer that is pending and due, as `_TIMER`, and no other
  ([cavalry-ffi](crates/cavalry-ffi/README.md);
  [ADR 0157](docs/decisions/0157-take-the-c-abi-to-version-7-with-a-services-timers.md)).
- A cluster member no longer drops consensus messages when one of them moves it to
  init. A message that moves the member to init in the middle of a poll, by a term
  above its own or a step that fails its election, now ends the read there. The
  messages the poll would have read after it, 15 at most, stay on the stream and are
  acted on once the member has left init. Before, they were handed to the member in
  init, which acts on nothing, and nothing counted them. The module reads its
  consensus stream with a controlled poll
  ([ADR 0114](docs/decisions/0114-give-a-subscription-a-controlled-poll-whose-handler-can-leave-a-fragment-unread.md); work item 282).
- The Python client gives a cluster service's program its timers:
  `ClusterService.schedule_timer(correlation_id, deadline)` and
  `ClusterService.cancel_timer(correlation_id)`, for a call from inside the
  handler, which is handed a timer that is due as an entry of the type
  `CAVALRY_CLUSTER_ENTRY_TIMER` with the timer's id in `entry.correlation_id`. An
  id or a deadline that is no int64 raises before the ABI is called, `TypeError`
  for a value that is no `int` and `OverflowError` for an `int` outside the range,
  which `ctypes` would have passed as another value. The docstring of
  `ClusterService.poll` now says what a poll with a client its driver closed
  answers, −1 with `CAVALRY_ERR_CLOSED` at every poll, and the Python conformance
  runner holds it, with the timers, beside real drivers
  ([clients/python](clients/python/README.md);
  [ADR 0157](docs/decisions/0157-take-the-c-abi-to-version-7-with-a-services-timers.md)).
- The Node client gives a cluster service's program its timers:
  `service.scheduleTimer(correlationId, deadline)` and
  `service.cancelTimer(correlationId)`, for a call from inside the handler, which
  is handed a timer that is due as an entry of the type
  `CAVALRY_CLUSTER_ENTRY_TIMER` with the timer's id in `entry.correlationId`, a
  BigInt. An id and a deadline are each a BigInt or a number that is an integer
  a number carries exactly: a number with a fraction or past the safe integers,
  and a BigInt outside int64, throw a `RangeError` before the ABI is called, where
  N-API would have passed another value. The docstring of `ClusterService.poll`
  now says what a poll with a client its driver closed answers, −1 with
  `CAVALRY_ERR_CLOSED` at every poll, and the Node conformance runner holds it,
  with the timers, beside real drivers
  ([clients/node](clients/node/README.md);
  [ADR 0157](docs/decisions/0157-take-the-c-abi-to-version-7-with-a-services-timers.md)).
- The Go client gives a cluster service's program its timers:
  `service.ScheduleTimer(correlationID, deadline)` and
  `service.CancelTimer(correlationID)`, for a call from inside the handler, which
  is handed a timer that is due as an entry of the type `ClusterEntryTimer` with
  the timer's id in `entry.CorrelationID`. The comment of `ClusterService.Poll`
  now says what a poll with a client its driver closed answers, −1 with
  `ErrClosed` at every poll, and the Go conformance runner holds it, with the
  timers, beside real drivers
  ([clients/go](clients/go/README.md);
  [ADR 0157](docs/decisions/0157-take-the-c-abi-to-version-7-with-a-services-timers.md)).
- The JVM client gives a cluster service's program its timers:
  `service.scheduleTimer(correlationId, deadline)` and
  `service.cancelTimer(correlationId)`, for a call from inside the handler, which
  is handed a timer that is due as an entry of the type
  `Abi.CLUSTER_ENTRY_TIMER` with the timer's id in `entry.correlationId()`. The
  documentation of `ClusterService.poll` now says what a poll with a client its
  driver closed answers, −1 with `Abi.ERR_CLOSED` at every poll, and the JVM
  conformance runner holds it, with the timers, beside real drivers
  ([clients/jvm](clients/jvm/README.md);
  [ADR 0157](docs/decisions/0157-take-the-c-abi-to-version-7-with-a-services-timers.md)).
- The .NET client gives a cluster service's program its timers:
  `service.ScheduleTimer(correlationId, deadline)` and
  `service.CancelTimer(correlationId)`, for a call from inside the handler, which
  is handed a timer that is due as an entry of the type
  `Abi.CLUSTER_ENTRY_TIMER` with the timer's id in `entry.CorrelationId`. The
  documentation of `ClusterService.Poll` now says what a poll with a client its
  driver closed answers, −1 with `Abi.ERR_CLOSED` at every poll, and the .NET
  conformance runner holds it, with the timers, beside real drivers
  ([clients/dotnet](clients/dotnet/README.md);
  [ADR 0157](docs/decisions/0157-take-the-c-abi-to-version-7-with-a-services-timers.md)).
- A how-to page, "Schedule a timer in a cluster's service": a service in Python that
  keeps its deadlines in its own state behind one timer, run beside three members,
  with what a reader sees at each step, the rule that every member runs version 2
  of the cluster protocol first, what happens when the program beside the leader
  stops, and what to do when a line does not come. `just
  conformance` runs the page's program as its steps do
  ([docs/how-to/schedule-a-services-timer.md](docs/how-to/schedule-a-services-timer.md)).
- A cluster member that came back with its log empty now withholds its vote until it
  has joined its leader's live log as well as caught up past its vote floor. This closes the case ADR 0145 left open: a new leadership term the
  leader wrote before an entry the member had acknowledged, held back by flow control
  and read after the member lost its log, gave a vote floor below that entry, and an
  election while the member caught up could lose it. The member clears its floor once
  it has both, counted in the new `cluster.vote_floors_cleared`, and a new
  leadership term at position 0 now gives a floor too. `cavalry doctor` names a member
  that holds a floor at or past its position and has not joined since it started
  ([ADR 0161](docs/decisions/0161-hold-a-members-vote-floor-until-it-has-joined-the-live-log-and-then-clear-it.md);
  work item 411).
- The Python client now refuses an integer argument that its parameter cannot hold,
  before the ABI is called. `ctypes` passed such an `int` as its low bits and said
  nothing: a truncate at `2 ** 64 + 96` was a truncate at 96, and a subscription to
  stream `2 ** 32 + 1001` one to stream 1001. An add or a command now raises
  `ctypes.ArgumentError`, and `try_claim`, `set_reserved_value`, a poll and a service's
  `reply` raise `OverflowError`. Each message names the parameter and its range. An
  action a service's handler returns that is outside int32 is no action, where
  `ctypes` passed its low 32 bits. An integer in range is passed as before, an `int`
  or a value with an `__index__`, such as a numpy integer. A program that passed no
  out-of-range `int` meets the change in two places. A `bool` was passed as 0 or 1
  and is now refused. A value that is no integer, a `float`, a `str` or `None`, given
  to one of those per-message functions, was refused with `ctypes.ArgumentError` and
  is now refused with a `TypeError`
  ([ADR 0162](docs/decisions/0162-refuse-in-a-generated-client-an-integer-argument-its-parameter-cannot-hold-before-the-abi-is-called.md)).
- The Node client now reads every integer argument exactly, and refuses one its
  parameter cannot hold before the ABI is called. N-API read a `NaN` or an infinity
  as 0, dropped a fraction, held a number past int64 to the nearest int64 and kept the
  low 32 bits of a stream id: `client.truncateRecording(recordingId, NaN)` truncated
  the recording at 0. An int64 argument is a number that is an integer from
  −(2^53 − 1) to 2^53 − 1 or a BigInt in int64, a count or a length the same from 0,
  and a stream id a number in int32; anything else is a `RangeError`, or a `TypeError`
  for a value of another type, with the parameter's name and its range. The types
  say `number | bigint` for each int64 and each count, so `startReplay` takes
  `constants.CAVALRY_FOLLOW_LENGTH` as it is; as the number `2 ** 63` it is now
  refused. Refused too, where each was taken before: a stream id from 2^31 to
  2^32 − 1, which wrapped the same way for a publisher and a subscriber, and a
  number at or past 2^53 as a fragment limit. A count below zero is a `RangeError`
  where it was a `TypeError`
  ([ADR 0162](docs/decisions/0162-refuse-in-a-generated-client-an-integer-argument-its-parameter-cannot-hold-before-the-abi-is-called.md)).
- The Node client now refuses a typed array of a kind its addon does not name, a
  `Float16Array`, in `offer`, a session's `offer`, a service's `reply` and its
  `snapshot`, with a `TypeError` that says to pass a `Uint8Array` over the same
  bytes. The addon took such an array's elements for 8 bytes wide, and handed the
  ABI four times a `Float16Array`'s length
  ([the Node client](clients/node/README.md#what-it-must-never-do)).
- Version 3 of the cluster protocol. A cluster member that came back with its log empty
  now also waits for its leader's answer to its present run before it votes again. While
  it holds a vote floor it asks with a bit of its append position that earlier versions
  ignore, and a leader of version 3 answers with its append position and the session id
  of the member's report. The member takes only an answer to its own run and clears its
  floor once its log reaches it, so a report that its earlier run sent and that reaches
  the leader late can no longer commit an entry the member's vote could lose. The new
  `cluster.floor_answers_sent`, `cluster.floor_answers_ignored` and the gauge
  `cluster.floor_answer` count it, and `cavalry doctor` names a member whose floor no
  leader has answered, as beside a leader of an earlier version during an upgrade
  ([ADR 0163](docs/decisions/0163-clear-a-vote-floor-only-on-a-leaders-answer-to-the-present-run.md);
  work item 463).
- The Go, the JVM and the .NET client now refuse a count or a length below zero before
  the ABI is called: a claim's length, a poll's fragment limit, and the index of the
  image at an index. The ABI takes a count as a `size_t`, and each client cast its
  signed integer with the bits kept, so `TryClaim(-1)` was a claim of 2^64 − 1 bytes,
  refused with a length the caller never gave, and `Poll(handler, -1)` a poll with no
  limit. The JVM client throws `IllegalArgumentException` and the .NET client
  `ArgumentOutOfRangeException`, each naming the parameter. The Go client returns the
  function's own failure, the ABI's code for an error from `TryClaim` and −1 from a
  poll, with an `Err` whose `Code` is the new `ErrNegative`, and an error from
  `ImageAt`; it does not panic. A program that passed −1 as a fragment limit to mean
  no limit now passes a count that says so, such as the greatest `int`: the ABI reads
  a limit above 2^31 − 1 as 2^31 − 1
  ([ADR 0164](docs/decisions/0164-refuse-a-count-below-zero-in-the-go-the-jvm-and-the-dotnet-client-before-the-abi-is-called.md)).
- `spec/c-abi.md` now says that no error code of the ABI is below zero, in this
  version or a later one, so that a client can give a failure of its own a code the
  ABI never gives. The Go client's `ErrNegative` is −1.
- A refusal of the Node client now names the parameter as its method names it,
  `recordingId`, `responseChannel` and `message`, where it named the ABI's,
  `recording_id`, `response_channel` and `buffer`
  ([ADR 0164](docs/decisions/0164-refuse-a-count-below-zero-in-the-go-the-jvm-and-the-dotnet-client-before-the-abi-is-called.md)).
- The list of a subscription's images, and the image at an index, are now each a
  refusal where the ABI refuses them: from inside a handler of that subscription's own
  poll, with the ABI's code for a call during a poll, and after the subscription's own
  close, with its code for a null handle. The ABI answers −1 for the count there and
  no image for an index, which is also its answer for an index past the count, so
  each client asks the count when it is handed no image. The Go client's `Images`
  and `ImageAt` return the ABI's `*Error`, where `Images` panicked, "makeslice: cap
  out of range", and `ImageAt` returned no image and no error. The JVM's `images()`
  and `imageAt` and the .NET client's `Images()` and `ImageAt` throw their
  `CavalryException`, where the list threw a bare exception of its runtime for a
  capacity of −1 and the image was `null`. The Python client's `images()` and
  `image_at_index` raise `CavalryError` and the Node client's `images()` and
  `imageAtIndex` throw it, where they returned an empty list and no image. So a
  handler that asked for its own subscription's images and went on now fails at that
  line, and its `poll` raises `HandlerError`, or throws `HandlerException`, once the
  ABI has returned: a Python or a Node handler for the list or the image, a JVM or a
  .NET handler for the image at an index. The image count itself still returns −1
  there. Each client's README has the rule, in "What it
  must never do"
  ([the Go client's](clients/go/README.md#what-it-must-never-do)).
- The book's search now finds a decision by its number, its title and the text of its
  Decision section, on pages under "Decisions, by what each decided" that the build
  makes from the decisions, 25 to a page, and it no longer indexes the decisions' own
  pages. A word that a decision has only in its context, its alternatives, its
  evidence or its consequences is found in the files instead, with `git grep`. The
  search index was 24 KB under the size at which mdBook warns and `just docs` fails,
  and is now under half of it; one more decision adds about a sixth of what it did
  ([Decisions, by what each decided](docs/reference/decisions.md);
  [ADR 0165](docs/decisions/0165-index-the-decisions-in-the-books-search-by-what-each-decided-and-leave-their-pages-out.md)).
- `just docs` now checks the built book's index of the decisions: each decision reads
  on its generated page as its Decision section reads on its own page, text and
  links, the search holds those pages, and the search index's file is under an early
  bound of 7,000,000 bytes, whose failure says what to do.
- A page's "edit" link in the book now opens the page's file: the link had `docs/`
  twice in its path.
- `cavalry doctor` now names a cluster leader beside which no service runs, as
  `cluster-no-service`. Where the leader holds timers, the program beside it has
  stopped, and the line is a warning: where the program runs beside the other
  members, its timers wait until the program beside the leader runs again. Where
  the leader holds none, the line is a note, which a cluster that runs no program
  yet may pass over. `spec/cluster.md` had said that doctor reports this, and doctor
  had no such line
  ([ADR 0167](docs/decisions/0167-have-doctor-name-a-leader-beside-which-no-service-runs.md)).
- The Python client now has a package a user installs: a wheel named `cavalry-client`
  that holds the shared library beside the client, so a program that uses it needs no
  checkout and no Rust toolchain. `python3 clients/python/cavalry_package.py
  target/package`, or `pip wheel clients/python`, builds it from a checkout with
  nothing from a package index, and the wheel's platform tag is read from the library
  itself. No wheel is published yet
  ([The package](clients/python/README.md#the-package);
  [ADR 0166](docs/decisions/0166-carry-the-native-library-inside-a-clients-package-and-look-for-it-there-first.md)).
- The Python client now looks for the shared library in its own package's directory
  first, then at `CAVALRY_FFI_LIBRARY`, then in the checkout it sits in. A
  `CAVALRY_FFI_LIBRARY` that is a path with no file at it is now an error where the
  client looks for the library, not a failure of the loader; a bare name, with no
  directory in it, is still the system loader's to find. The error for a library that
  is found nowhere names every path that was tried and what to do.
- `just package` builds the Python client's wheel, installs it into a new environment
  outside the checkout and runs the client README's example there. CI runs it on
  Linux for every pull request and every commit on `master`, and on macOS each week.
- `cavalry doctor` names a cluster member whose start failed under `cavalry run`:
  `run.member_refused` counts it in the driver's counters file before `cavalry run`
  closes the driver, and `doctor` reports `WARN run.member_refused` from the directory
  the closed driver left, with where the reason was printed and what to do.
  [Run a cluster of three members](docs/how-to/run-a-cluster.md), "When it does not
  work".
- Commit messages and pull request bodies no longer end with Claude Code's attribution
  lines: no `Co-Authored-By:` line that names Claude, no `Claude-Session:` link and no
  "Generated with Claude Code" line. The `/commit` and `/pr` skills say so, `/pr` has
  the check of a pull request's body, and a new `.claude/settings.json` turns the
  lines off for every session in the repository. Commits already on `master` keep
  theirs ([Implement a feature](docs/how-to/implement-a-feature.md), step 4).
- CI runs the macOS gates once a week at `master`'s head, each Monday at 04:23 UTC,
  by hand, and at a release, and no longer for every commit on `master`. A new
  workflow, `macos`, runs them, and `ci` runs the gates on Linux alone, a run by hand
  included: `gh workflow run macos.yml --ref <branch>` is how the macOS gates are
  started at a branch, and in such a run `just lint-docs` reads the branch's whole
  change against `master`, as a pull request's run does
  ([ADR 0170](docs/decisions/0170-run-the-macos-gates-each-week-and-at-a-release-and-not-for-every-commit.md);
  [Read the weekly run of the macOS gates](docs/how-to/read-the-weekly-run-of-the-macos-gates.md)).
- A cluster member whose read of the consensus stream fails after a message of the
  same read faulted in the election now reports both faults, the message's first:
  `ConsensusModule::do_work` returns the message's fault from that call and the
  read's, `RaftError::Poll`, from the next. Before, it returned the read's error and
  dropped the message's, so the member's end named the wrong cause
  ([`cavalry-raft`'s README](crates/cavalry-raft/README.md)).
- A cluster service now adds its five counters and its publication to its member when
  it first opens its member's log, and no longer in the poll in which its program
  first schedules a timer. That poll waited tens of milliseconds, with the entries
  behind it waiting too: the publication's log is 192 MiB, and the driver and then
  the service's client touch every page of it. A program's first timer now costs what
  a later one costs: its event was stamped 15 to 27 ms after its message in ten runs
  of each client's round on a laptop, where it was 38 to 68 ms. Every service holds
  those counters and that log from its first open, a program that schedules no timer
  and takes no snapshot included: about 240 MiB of logs in the driver's directory for
  such a service, where it was about 48 MiB. A driver that refuses one of the six,
  as where its directory has no room for the log, is the error of the poll that first
  opens the log, and of one poll each second after it while the refusal lasts, where
  it was the error of the polls after a program's first schedule
  ([ADR 0168](docs/decisions/0168-add-a-services-counters-and-its-publication-to-its-member-when-it-first-opens-its-members-log.md)).
- A driver's stop and a client's close no longer wait on a thread's idle wait to
  time out: the idle loops park where they slept, for the same 1 µs to 1 ms, and a
  stop wakes every thread it joins. On one Mac a timed wait of 1 ms in about 40
  million was never ended by its timer, and a test run or a `cavalry run` then hung
  in its stop. A loop of your own that idles with `Idler` and is stopped from another
  thread needs the same: store its flag, then unpark its thread
  ([ADR 0171](docs/decisions/0171-park-the-idle-loops-where-a-stop-can-wake-them-and-wake-every-thread-at-a-stop.md);
  [Find a wait that does not return](docs/how-to/find-a-wait-that-does-not-return.md)).
- `just conformance`'s C quickstart and the bench harness's multi-destination rows
  take the ports a step needs together, so that no two of them can be the same.
  Each used to take them one at a time, and the system could give one port twice:
  the C quickstart's step 2b then failed with `ChannelEndpointError`, about two runs
  in ten thousand. `quickstart-c --pick-ports <draws>` tests the picker alone
  ([`conformance/README.md`](conformance/README.md)).
- A log that the driver cannot create now leaves no file in its directory. Where the
  directory's filesystem had no room for a log, each refused publication or image
  left a file as long as the log, under a new name each time, and the first kept
  whatever room was left until the driver's next start: 249 files after 25 seconds of
  an image asked for ten times a second, in a container whose `/dev/shm` is 64 MiB.
  The driver now removes the file before it refuses, so the room is the filesystem's
  again however often it is asked. And a `start replay` whose correlation id is a
  live publication's no longer removes that publication's log when it is refused
  ([ADR 0172](docs/decisions/0172-remove-the-file-of-a-log-that-could-not-be-created.md)).
- On macOS a driver now has a sixth thread, the watch, which ends a park of one of
  its five threads that outlived its timeout by more than 200 ms, and counts it in
  the new counter `driver.parks_overdue`, which `cavalry doctor` explains. On one
  Mac the system loses about one timer wake-up in 40 million, and a driver left
  running there went silent one thread at a time: a lost wake-up now costs a stall of
  at most 300 ms past its timeout. Drivers on other systems have no watch and are unchanged
  ([ADR 0176](docs/decisions/0176-watch-the-drivers-parks-and-end-one-that-outlived-its-timeout.md);
  [Find a wait that does not return](docs/how-to/find-a-wait-that-does-not-return.md)).
- On macOS a client now has a second thread, its watch: the client's conductor and
  the watch each end a park of the other that outlived its timeout by more than
  200 ms. On one Mac the system loses about one timer wake-up in 40 million, and a
  client whose conductor was held sent no keepalive and was timed out by its driver
  after 10 s. A park so ended is counted in a counter the client adds for itself at
  the first one, `client.conductor_parks_overdue`, which `cavalry doctor` explains
  with the client's id; `doctor`'s `checks run:` count is one higher for that check.
  Clients on other systems have no watch and are unchanged
  ([ADR 0177](docs/decisions/0177-watch-a-clients-conductor-and-count-its-overdue-parks-in-a-counter-the-client-adds.md)).
- The Go client's conformance runner tests the library it has just built. cgo links
  `libcavalry_ffi.a` by its path, Go's build cache does not see that file change, and
  with no Go source changed `go run` ran the program it had linked with the library of
  an earlier build: after a change to the C ABI's Rust alone, `conformance/go/run.sh`
  on a machine whose Go cache is on its disk ran its quickstart against the old
  library and passed. The runner now names the contents of the library and of the
  header in its build's flags, and each of its programs that links the library stops
  unless it was linked with the one just built. CI's Linux runner was measured and was
  not affected: its Go cache is a cache program's, set in `GOCACHEPROG`, and Go keeps
  a `go run` program only in a cache on its own disk. A program of
  your own has the same cache, and the Go client's README says what `go run`,
  `go test` and `go build` each need after the library is rebuilt
  ([the Go client's README](clients/go/README.md#example)).
- The Node client's TypeScript declarations say where a subscription's `imageCount`
  answers −1 and where `imageAtIndex` and `images` throw `CavalryError`: from inside a
  handler of that subscription's own poll, and after its own `close()`. `index.js` said
  so since the three became a refusal there, and `index.d.ts`, which a TypeScript
  reader's editor shows, declared them with no comment. No method changes. The
  quickstart runner of each of the five clients now also asks a subscription for its
  images after its close, which until now only the generators' tests held
  ([the Node client's README](clients/node/README.md#what-it-must-never-do)).
- Every native file of Cavalry for Linux, the `cavalry` binary and the clients'
  library, is now built for glibc 2.28, the C library of RHEL 8, and no longer for
  the glibc of the machine that linked it, which on CI's runner was 2.34 for the
  library: it loads on RHEL 8 and its rebuilds,
  Debian 10, Ubuntu 20.04 and every later release of the three. The Python client's
  wheel is `manylinux_2_28_x86_64`, and its build backend tags no library below that
  floor. `just package` on Linux now runs in a container of glibc 2.28 and needs
  Docker; `scripts/floor.sh` runs any command there, and `scripts/glibc-floor.py`
  fails a file that needs a newer glibc
  ([ADR 0178](docs/decisions/0178-build-every-native-artefact-for-glibc-2-28-in-an-image-of-it-and-run-it-there.md);
  [Build a native artefact at the floor](docs/how-to/build-a-native-artefact-at-the-floor.md)).
- A new cluster now elects its first leader only once every one of its members has
  started. Two members that run while the third has never started wait for it, where
  before they elected one of the two after the 60 s startup canvass timeout. A member
  that holds nothing, its log empty and no candidate term stored, beside members
  whose logs are empty too, votes only once it has heard every member, so a member
  that lost its log directory during the cluster's first ballot can no longer vote a
  second time in that term and leave two leaders of one term. Start every member of
  a new cluster. The gauge `cluster.voters_unheard` counts the members such a member
  waits for, and `cavalry doctor`'s `cluster-no-leader` says how many there are and
  to start them.
  [Run a cluster of three members](docs/how-to/run-a-cluster.md), step 3.
- The Python, JVM and .NET clients' conformance runners test the library they have just
  built whatever `CAVALRY_FFI_LIBRARY` holds in the caller's shell. Each client takes
  that variable's path before the checkout's library, and no runner set it, so a value
  left from trying a packaged library by hand was what `just conformance` tested for
  those three clients. Each runner now sets it to the library it built, and the Python
  runner stops where a library is packaged beside the module, which that client loads
  before either. The README's example alone still runs without the variable, as a
  reader runs it, so the client's own search for the checkout's library stays tested
  ([the suite's page](conformance/README.md)).
- The counters file is at version 1 and the client protocol at version 11, and a
  client and a driver of the two sides of this change do not attach to each other:
  each refuses with `counters file rejected (version)` and says which side is the
  older. On one host, stop the driver and every client of it together and start
  them from the newer build, the driver first. Between hosts nothing changes
  ([Upgrade a cluster one member at a time](docs/how-to/upgrade-a-cluster.md);
  [ADR 0179](docs/decisions/0179-give-a-record-a-client-writes-to-another-owner-only-when-its-writer-has-let-it-go.md)).
- The name `cavalry-client` is held on PyPI, Python's package index, by one development
  build of the Python client, version 0.0.0 for Linux on x86-64. It is not a release
  and is not to be installed: PyPI holds a name for nobody until a version is published
  under it ([The package](clients/python/README.md#the-package)).
- A subscriber no longer loses messages when its client's conductor is not run for
  more than a second while one publication of its stream ends and the next begins,
  and a client that was stopped past the driver's timeout no longer stores into a
  counter another client owns. In both, a thread stored a position into a record of
  the counters file that the driver had given to another owner after a second. In the
  first case a publisher was let 256 MiB past its window and its subscriber lost
  98,304 messages with no fault reported. The driver now gives a record that a client
  writes to another owner only when the thread that writes it has stored the record's
  release word, or when the client is gone, which a lock the client holds on
  `clients/<client id>.lock` says. `counters.held` counts the records held meanwhile
  ([ADR 0179](docs/decisions/0179-give-a-record-a-client-writes-to-another-owner-only-when-its-writer-has-let-it-go.md)).
- A driver whose directory has no room for a log refuses the log on a Linux kernel
  without the populate advice too. On a kernel before 5.14, the ones under RHEL 8,
  Ubuntu 20.04, Debian 11 and Amazon Linux 2, such a driver was killed by a bus error
  at its first touch of the log's pages, and the file stayed. The driver now asks the
  filesystem for a new file's room before it maps it. On a tmpfs, which the default
  directory is on wherever `/dev/shm` exists, a refused ask is also cheap again: 0.13
  to 0.41 ms in a container, where it took 20 to 55 ms, since the filesystem is no
  longer filled and emptied by it. The refusal's message says "could not give the
  file its room", and gives the file's length and the free room where a tmpfs has
  less than the file. On macOS a full volume is still not refused
  ([ADR 0175](docs/decisions/0175-give-a-new-shared-file-its-room-before-it-is-mapped.md)).
- `cavalry doctor` names a client that closed or was timed out and whose process still
  holds its lock, with the file in the driver's directory that says so, once it has
  held it for 2 s while the driver runs: the driver gives that client's counters'
  records to nobody until then. And for a counters file of a newer build than its own, `doctor` says to run
  that build's `cavalry doctor`, where it said to restart the driver
  ([ADR 0179](docs/decisions/0179-give-a-record-a-client-writes-to-another-owner-only-when-its-writer-has-let-it-go.md)).
- CI runs on GitHub's own runners, `ubuntu-24.04` and `macos-15`, and no longer on
  Blacksmith's, which billed each minute with no spending cap. What runs, and when, is
  unchanged; the gates job's bound was 70 minutes, from a 34-minute Linux run there,
  until ADR 0183 made it 60
  ([ADR 0180](docs/decisions/0180-run-every-job-on-githubs-own-runners-and-none-on-blacksmiths.md)).
- The macOS gates run once a week at `master`'s head and no longer at a release
  ([ADR 0182](docs/decisions/0182-run-the-macos-gates-each-week-and-not-at-a-release.md)).
- CI's hosted runners no longer run the heavy tests, the tests that start cluster
  members on drivers, whose verdicts came and went with a hosted runner's memory and
  disk. `just test-light` runs every other test there, for every pull request and
  every commit on `master`; `just test` still runs every test, on a developer's
  machine before a commit and on the host `kip` each night at `master`'s head;
  `heavy-tests.txt` lists the heavy tests and `just lint` holds the list. Before a
  release, the release's commit is given every test on `kip` and `just pre-release`
  on a Mac
  ([ADR 0183](docs/decisions/0183-run-the-heavy-tests-on-kip-each-night-and-the-light-tests-on-the-hosted-runners.md),
  which supersedes ADR 0181;
  [Read the nightly run of the heavy tests](docs/how-to/read-the-nightly-run-of-the-heavy-tests.md);
  [Check a commit before a release](docs/how-to/check-a-commit-before-a-release.md)).
- `cavalry replay` no longer ends with nothing read when it sees the replay's end before
  the replay's image has joined its subscription, which a short replay did about once
  in three runs of the upgrade gate on CI. It now reads the end before it polls, as
  `CommittedLog` does, and an unread replay's message says whether the image joined
  and went or never joined
  ([Replay a recording](docs/how-to/replay-a-recording.md#when-it-does-not-work)).
- `dispatch review`, the workflow that starts the reviewer, runs only because an
  Actions policy of the repository allows its `pull_request_target` trigger. GitHub
  restricts that event on public repositories by default, and from 2026-12-05 every
  run ended in `startup_failure` until the policy was made. A fork, or a repository
  made again from this one, makes the policy too: the workflow's header has the
  command, and [Ask the agent to make a change](docs/how-to/ask-the-agent.md), "When it does not work",
  says how to recognise its absence
  ([ADR 0184](docs/decisions/0184-allow-pull-request-target-for-dispatch-review-by-an-actions-policy.md)).
- The beta's finish line is redrawn by the owner's rulings of 2026-12-13. Version
  0.1.0 is still a beta, and it ships the cluster's failover as it is: a leader whose
  process or host is lost is replaced in about 11 s. A leader replaced however it
  stops, a lost member replaced from a peer's snapshot, more than 10 sessions, a
  session message longer than one frame, a whole message handed to a subscriber, a
  list of recordings, `cavalry counters` and a term length on `cavalry:ipc` follow the
  beta, and so do the fault suite over processes, the job across three hosts and a
  soak of a release candidate. The release is proved by the gates at its commit and
  one read of the soak that has run since 2026-10-31
  ([ADR 0187](docs/decisions/0187-redraw-the-betas-finish-line-at-what-the-first-release-must-have.md),
  which supersedes ADR 0138 in part;
  [Where is Cavalry, and what is left before the beta?](docs/explanation/where-cavalry-is-and-what-is-left.md);
  work item 562).
- [Run a cluster of three members](docs/how-to/run-a-cluster.md) now states the rule
  that holds a committed entry when one member id could run on two hosts: run each
  member id on one host at a time, end its process before you start it on another
  host, and do not start it again on the log directory of the host before. No member
  checks this rule yet; its check follows the beta (work item 470,
  [ADR 0187](docs/decisions/0187-redraw-the-betas-finish-line-at-what-the-first-release-must-have.md)).
- [Run a cluster of three members](docs/how-to/run-a-cluster.md) now says that about
  1 start in 100 takes one leader heartbeat timeout more, about 11 s. An election after
  a lost leader can take about 21 s in place of 11 s. In both, a follower handed a log
  image of a term its leader gave up waits out the timeout and then elects again, and
  nothing is lost. The fix follows the beta
  ([ADR 0187](docs/decisions/0187-redraw-the-betas-finish-line-at-what-the-first-release-must-have.md);
  work item 510).
- A client stopped across a driver's restart no longer writes into, or reads as its
  own, the next driver's log of another stream that has its log's registration id.
  After each open of a log or file by its name, the client looks for its own lock
  file through its handle on `clients/`. It closes with `client-timeout` when that
  file is gone, before anything it opened reaches it. A cluster member does the same
  look before it renames or removes its file of its log's recordings.
  [ADR 0186](docs/decisions/0186-look-for-the-clients-lock-file-after-each-open-by-name.md)
- `cavalry doctor` warns on Linux, before the driver refuses anything and before a
  driver has run, when the filesystem under the driver directory has less room than the
  log of one `cavalry:ipc` publication, 192 MiB and 4 KiB, as the 64 MiB that Docker
  gives a container's `/dev/shm` has (`driver-directory-room`). For a driver directory
  in memory it warns when the memory limit of the driver's control group is below that
  (`driver-memory-limit`). Each says what to change. The driver's refusal of a log
  for want of room now names `driver-directory-room` and links the entry that says what
  to do, where it named `driver-directory-backing`, which is silent on a tmpfs. Doctor
  reads a filesystem's room in its own process and no longer runs `df`
  ([ADR 0185](docs/decisions/0185-have-doctor-say-when-the-driver-directory-or-its-memory-limit-has-no-room-for-a-log.md),
  [Run a driver and read doctor](docs/how-to/run-the-driver.md#when-it-does-not-work)).
- A driver starts only in a directory that is empty or a driver's. Any other is refused
  with `driver refused (not-driver-directory)`, which names the directory and what is in
  it, and nothing there changes. A mistyped `--dir` or `CAVALRY_DIR` used to remove
  everything in the directory it named. In a driver's directory the starter now removes
  only the names a driver or its clients make, so a log directory kept inside the driver
  directory keeps its recordings across a restart
  ([ADR 0188](docs/decisions/0188-start-a-driver-only-in-an-empty-directory-or-a-drivers.md);
  [Run the driver](docs/how-to/run-the-driver.md)).
- The .NET client now has a package a program adds: `AppShapes.Cavalry`, a NuGet
  package that holds the shared library under `runtimes/<rid>/native/`, so a program
  that uses it needs no checkout and no Rust toolchain. `dotnet pack
  clients/dotnet/Cavalry.csproj` with `-p:CavalryNativeLibrary=<path>` and
  `-p:CavalryRid=<rid>` builds it from a checkout with nothing from a package registry.
  No package is published yet
  ([The package](clients/dotnet/README.md#the-package);
  [ADR 0166](docs/decisions/0166-carry-the-native-library-inside-a-clients-package-and-look-for-it-there-first.md)).
- The .NET client now looks for the shared library first in the directories the
  runtime lists for native libraries, where a restored package puts it, then at
  `CAVALRY_FFI_LIBRARY`, then in the checkout it sits in. A `CAVALRY_FFI_LIBRARY` that
  is a path with no file at it is now the client's error, not a failure of the loader.
  The error for a library that is found nowhere names every path that was tried and
  what to do.
- `just package` also packs the .NET client's package, restores it from a folder into
  a new project outside the checkout and runs the client README's example there, then
  shows that the same package without its library fails. On Linux it runs at the
  floor, glibc 2.28, with the host's .NET SDK.
- `just lint-docs` reads a pull request's change from where its branch left the
  base, the merge base, and no longer from the base's newest commit. A change that
  landed on `master` while a pull request's run waited was read, backwards, as the
  pull request's own, and failed it with a finding that was not its own: a page
  under `spec/` with no accepted ADR, for a pull request that touched neither.
- The JVM client now has a jar a program depends on: `com.appshapes:cavalry`, which
  holds the shared library beside the client's classes, so a program that uses it needs
  no checkout and no Rust toolchain. `python3 scripts/package-jvm.py build
  target/package` builds it from a checkout with the JDK's `javac` and `jar` alone, and
  the jar carries a generated `pom.xml`. No jar is published yet
  ([The package](clients/jvm/README.md#the-package);
  [ADR 0166](docs/decisions/0166-carry-the-native-library-inside-a-clients-package-and-look-for-it-there-first.md)).
- The JVM client now looks for the shared library first in its own jar, then at
  `CAVALRY_FFI_LIBRARY`, then in the checkout it sits in. It copies the jar's library to
  a new directory of its own under `java.io.tmpdir` and removes the copy as soon as it
  is loaded. A `java.io.tmpdir` on a filesystem mounted `noexec` is refused with an error
  that says to give another. A `CAVALRY_FFI_LIBRARY` that is a path with no file at it is
  now the client's error. The error for a library that is found nowhere names every
  place that was tried and what to do. `Abi.library()` returns the path it loaded.
- `just package` also builds the JVM client's jar, runs the client README's example
  with the jar alone on the class path outside the checkout, and shows that the same jar
  without its library fails.
- A driver refuses to start, with `driver refused (log-in-driver-directory)`, when its
  log directory is the driver directory or lies under a name the driver removes at
  each start, such as `--log-dir <dir>/publications/log`. Each start used to remove
  such a log's recordings. The refusal makes nothing in either directory, and two
  paths to one place, through `.`, `..` or a link, count as one. A driver's
  `publications/`, `images/` or `clients/` now counts as the driver's only when it
  holds what a driver makes there, so a person's `images/` beside a `pid` of another
  program's is refused instead of removed
  ([ADR 0191](docs/decisions/0191-refuse-a-log-directory-a-drivers-start-would-remove.md);
  [Run the driver](docs/how-to/run-the-driver.md)).
- The nine crates are publishable to crates.io, with the metadata crates.io shows:
  description, licence, repository, documentation at docs.rs, README, keywords and
  categories. Each depends on the others at exactly the workspace's version, so the
  family is always used together. `just package` dry-runs their publish in dependency
  order, with `cargo publish --workspace --dry-run`, and fails when crates.io would
  refuse one. It also builds their documentation as docs.rs does, for Linux x86-64 and
  macOS on Apple silicon. Nothing is published, and no account is needed
  ([ADR 0192](docs/decisions/0192-make-the-nine-crates-publishable-and-dry-run-their-publish-in-ci.md);
  [Check that the crates would publish](docs/how-to/check-that-the-crates-would-publish.md)).
- The Node client is now the npm package `@appshapes/cavalry`, which holds the addon
  already built for Linux on x86-64 (glibc 2.28 or later) and macOS on Apple silicon, so
  installing it runs no compiler and downloads nothing. The client looks for the addon
  first in the package, then in the checkout it sits in, and its error names both
  places. No package is published yet
  ([The package](clients/node/README.md#the-package);
  [ADR 0166](docs/decisions/0166-carry-the-native-library-inside-a-clients-package-and-look-for-it-there-first.md)).
- In a checkout, the Node client's addon is now built with `npm run build` in
  `clients/node`, not `npm install`.
- `just package` also packs the Node client's package, installs it from the tarball
  into a new project outside the checkout, runs the client README's example there, and
  shows that the same package without its addon fails.
- `spec/client-protocol.md` now says what a reader does with a string's padding, or a
  bytes field's, when the padding is not zero. The reader passes over it without
  reading it, and the field's value is the same as with zero padding. A writer still
  writes zeros, and the page's version is still 11. The test vectors gain an optional
  key, `encoded`: the bytes a valid vector's fields encode to, where they differ from
  the vector's own. Four new vectors pin the rule, and an implementation in another
  language can check itself against them
  ([ADR 0189](docs/decisions/0189-let-a-reader-pass-over-a-strings-padding.md)).
- A subscription is now told when the driver could not make one of its images: its
  next poll returns `Fault::ImageRefused`, `image-refused`, with how many images were
  refused since the poll before and the driver's latest code. Until now the client
  dropped the driver's `error`, and that publisher's messages never reached the
  subscription with nothing said. The subscription's other images and the client go
  on. Code 10 means the driver's 2,048 images or its counters file were full. Remove
  the subscriptions and publications nobody reads, then remove the subscription and
  add it again. In the C ABI the fault is code 123, `CAVALRY_ERR_FAULT_IMAGE_REFUSED`,
  and the ABI is now version 8. The five clients have the code under their own names,
  and a program built against version 7 is refused at its first call. A cluster's
  consensus module passes a refusal over and does not stop its member. A committed
  log ends on a refusal only when its replay's image has still not joined at the
  replay's end or 5 s after the log was opened. It used to end at that moment with no
  fault, or, when another reader on the driver kept its replay playing, never. Its
  polls after that end return 0, even when the replay's image arrives later or fails
  to join. A
  cluster session's connect fails with the fault where it waited for its timeout.
  `spec/client-protocol.md` and `spec/log-buffer.md` now say which event evicts a
  client: a subscriber position out of its bound removes the client and sends `client
  timeout`
  ([ADR 0190](docs/decisions/0190-make-an-image-the-driver-refuses-a-fault-on-its-subscriptions-poll.md)).
- `spec/cluster.md`, "A member's start", now states the rule that keeps a cluster from
  losing a committed entry when one member id runs in two places. A member id runs
  on one host and one log directory at a time. Once it has run on another log
  directory, it never starts on the one before again, or on an older copy of it. No
  member checks this in this version, and no counter names the breach that loses an
  entry. The page
  says which forms of endpoint let two hosts run one member id, and how the entry is
  then lost. [Run a cluster of three members](docs/how-to/run-a-cluster.md) and [Promote a
  standby to a voter](docs/how-to/promote-a-standby.md) point at it. The page's
  version is still 3
  ([ADR 0173](docs/decisions/0173-state-that-a-member-id-runs-on-one-host-and-one-log-directory-at-a-time.md)).
- `spec/client-protocol.md` now says which driver a client works with. A client
  attaches to a driver only when each of the driver's three files is of the version
  the client reads; it reads them as it attaches, before it sends a command, and
  refuses a driver whose files are of another version with an error. The counters
  file's error says which side is the older build and what to do. The pairs Cavalry
  supports are a release's clients and that release's driver: for 0.1.0, the driver
  of 0.1.0. Every client's conformance runner now shows the refusal in its own error
  form, `cavalry_init`'s `CAVALRY_ERR_COUNTERS`, for a driver of an older build and for
  one of a newer build. Nothing a client does changes. The Python client's README and
  its ABI-version error now say that a process keeps the first library that loads,
  and that a library refused for its ABI version is not kept
  ([ADR 0194](docs/decisions/0194-state-which-driver-a-client-works-with-and-show-its-refusal-in-every-client.md)).
- The publish dry run in `just package` (`scripts/publish-dry-run.py`) no longer checks a
  crate against a build of a sibling left from an earlier run. Its verify build now
  starts from nothing every time, with a target directory and a cargo home of its own.
  Before, on a machine that keeps its target directory and cargo home, the check could
  fail on a change that the sibling's source explains, or pass while a crate would not
  build against the sibling that would be published.
  [Check that the crates would publish](docs/how-to/check-that-the-crates-would-publish.md)
- Release 0.1.0's surfaces are named. The ADR states the version of each of the ten
  `spec/` pages it ships, the C ABI at version 8 among them, and what 0.1.x promises.
  A 0.1.x release moves the version of no `spec/` page, so of no wire format,
  shared-memory layout or on-disk format, nor the C ABI's. It breaks no public API of
  the `cavalry` crate or of a client. The nine crates and the five clients of a 0.1.x
  release are released together, at one version. A change that moves one of those
  versions, or breaks one of those APIs, is released as 0.2.0, with its upgrade rule in
  its own ADR. The ADR also says how each registry spells 0.1.0, what two later
  changes may still refine, and what 0.1.0 does not hold
  ([ADR 0195](docs/decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md)).
- The Go client now builds with `go get github.com/appshapes/cavalry/clients/go` and no
  checkout beside it, from a release's version on: a release's tag of the module holds
  the static library for Linux on x86-64 (glibc 2.28 or later) and macOS on Apple
  silicon, and the program needs Go and a C compiler alone. No tag is pushed yet
  ([The module](clients/go/README.md#the-module);
  [ADR 0193](docs/decisions/0193-hold-the-go-modules-static-libraries-in-its-release-tags-commit.md)).
- In a checkout, every `go` command for the Go client now takes `-tags
  cavalry_checkout`, which links the library `cargo` built. Without it, a guard stops
  the build with a message that names the README.
- `just package` also makes a release's tagged commit of the Go module on `HEAD`, never
  pushed to origin, and builds the client README's example from that commit's module
  alone; it shows that the module without its library fails to link.
- The Python, Node, .NET and Java packages and the Go module's release tag now carry
  `THIRD-PARTY-NOTICES.txt`: the licence notices of the 17 crates the native library
  and the driver's binary are built from, of Rust's standard library, and of Node's
  N-API headers. It is in the wheel's `.dist-info`, at the root of the npm and NuGet
  packages, under the jar's `META-INF`, and under `clients/go/` in the Go module's
  tagged commit. `scripts/notices.py` writes the file from `Cargo.lock`. `just lint`
  fails when the file is out of step, and `just package` fails when a package lacks
  it. Packing the .NET client by hand now takes `-p:CavalryNotices=`, naming the file.
  The driver's release file carries it too
  ([ADR 0196](docs/decisions/0196-ship-the-driver-as-one-release-file-for-each-platform.md)).
  [ADR 0195](docs/decisions/0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md)
- The driver runs without a Rust toolchain: from a release's version on, each release
  attaches `cavalry-<version>-<target>.tar.gz` and its `.sha256` to its GitHub
  Release, for Linux on x86-64 (glibc 2.28 or later) and macOS 11 or later on Apple
  silicon, holding the `cavalry` binary, `LICENSE`, `THIRD-PARTY-NOTICES.txt` and a
  `README.md`. No
  release is published yet ([Without Rust](README.md#without-rust);
  [ADR 0196](docs/decisions/0196-ship-the-driver-as-one-release-file-for-each-platform.md)).
- `just quickstart` also runs the README's path without Rust, with `cargo`, `rustc` and
  `rustup` answering as commands that are not installed: the driver from its release
  file, and the Python client's example from its wheel in a new environment.
- `just package` also packs the driver's release file and checks it as a download: its
  sum, its files, the floor, and the unpacked driver started, checked by `cavalry
  doctor` and stopped
  ([Check the driver's release files](docs/how-to/check-the-drivers-binaries.md)).
- Two how-to pages for a user with a package and no checkout:
  [Install Cavalry](docs/how-to/install-cavalry.md) installs the driver and the client
  for each of the six languages and checks them together, and
  [Report a problem](docs/how-to/report-a-problem.md) says what to attach to an issue:
  the report of `cavalry doctor` and the driver's counters file. The README's status
  now says what 0.1.0 does not have: the transport is neither encrypted nor
  authenticated, a cluster's leader is replaced within a stated bound only when its
  process or host is lost, 0.1.0 makes no claim against Aeron's numbers, and what an
  Aeron user reaches for first and 0.1.0 lacks.
- [SECURITY.md](SECURITY.md) says how to report a vulnerability: privately, through
  the repository's "Report a vulnerability", never in an issue.
- The .NET client's pack takes `CavalryNatives`, a directory of each platform's library
  under its runtime identifier, and packs every one of them into `runtimes/`, as a
  release does ([The .NET client](clients/dotnet/README.md)).
- The JVM, .NET and Node package scripts each have `gather <natives> <directory>`, which
  packs one package that holds the Linux and the macOS native files, and every package
  script has `check <package>`, which runs the README's example from that package on this
  platform against a running driver. A release publishes those packages, checked on each
  platform; no release is published yet
  ([ADR 0198](docs/decisions/0198-release-from-a-tag-through-one-approval-and-read-every-registry-before-each-publish.md)).
- Every error message and every `cavalry doctor` finding names the section that
  explains it by its URL in the book of its own version,
  `https://appshapes.github.io/cavalry/<version>/<page>.html#<section>`, where it
  named a path in a checkout. Each release's book is held by its GitHub Release and
  put on that site by a workflow
  ([ADR 0197](docs/decisions/0197-publish-each-versions-book-at-a-url-and-name-its-pages-by-it-in-every-message.md);
  [Publish the book](docs/how-to/publish-the-book.md)).
- The book's first page names the page to start at for each kind of page, and the
  links of the reference pages that hold a spec page reach the glossary.
- `.github/workflows/release.yml` publishes a version under its fifteen names from a tag
  `v<version>`, after the owner's one approval, and reads every registry before each
  publish; run by hand, it is a dry run that builds and checks every file on Linux and
  macOS and publishes nothing ([Cut a release](docs/how-to/cut-a-release.md)). The
  Release it publishes holds the version's book, `cavalry-book-<version>.tar.gz`, for
  the book's site. The JVM
  package script has `maven <directory>`, which writes the pom, the sources jar and the
  javadoc jar that Maven Central requires. No release is published yet.
- The path without Rust of `just quickstart` now requires `cavalry doctor` to exit 0, as
  the README says it does.
- A work item's scratch is removed when the work item lands. `CLAUDE.md`'s working
  rules say where scratch goes (`.ignored/` or the session's scratchpad, named for the
  work item's number), that nothing depends on a path there, what is moved out before
  the landing and how the rest is removed. `/work-item-start` has the step, before its
  landing comment, and its leader tells a follower to remove its own
  ([Implement a feature](docs/how-to/implement-a-feature.md), step 4).
