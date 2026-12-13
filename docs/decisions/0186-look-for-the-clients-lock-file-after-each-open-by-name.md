# 0186. Look for the client's lock file after each open by name

- **Status:** Accepted
- **Date:** 2026-12-13
- **Invariants affected:** 1, 6
- **Supersedes:** none

## Context

A client opens three kinds of file by name after its attach. Each is named by the
driver, by a registration id:

- a publication's log, when it reads `publication ready`;
- an image's log, when it reads `available image`, a replay's included;
- a cluster member's `log-recordings-<member id>`, when a service opens the
  committed log.

Registration ids begin again with each driver, and a name is the file of whichever
driver holds the directory when it is opened. Say a client is stopped between the
event and its open. While it is stopped, its driver crashes, another starts in the
directory, and another client's publication of another stream is given the same id.
The continued client then maps that publication's log as its own. It appends into the
log, beside that log's own writer, until its conductor finds the old ring's
heartbeat stale. A subscriber of the other stream reads the messages as its own
publisher's. Invariant 1: a stream is ordered, and a message is delivered once, or its
absence is reported.

Work item 509 found this by reading, on 2026-11-26, and this change reproduces it in
`a_client_stopped_before_it_opens_its_log_does_not_write_the_next_drivers_log`
(`crates/cavalry-client/src/client.rs`).
- The first driver runs in a child process and is killed, so its heartbeat stays
  fresh, as a crash leaves it.
- A second driver starts in the directory, and a second client adds publications of
  stream 2 until one has the held client's id.
- The held client's publication of stream 1 then succeeds, and so does its offer.
- The subscriber of stream 2 reads the message. It failed 10 times in 10 runs before
  this change. One condition: the first driver must have raised the publication's
  limit, which takes a subscriber of the stream there, as a stream in use has.

ADR 0179 closed the same window for the one file a client makes, its lock file. The
client makes that file through a handle on `clients/` that it opens before its attach.
A driver that starts removes `clients/` with everything else before it creates
anything, and no file can be made in a directory that has been removed.

The opens by name after the attach, every one there is (work item 509, step 2). They
were found by reading the `src/` of every crate that runs as a client, and the
`by name` check of `scripts/lint-workspace.py` now holds the list:

| Where | What | Kind |
| --- | --- | --- |
| `crates/cavalry-client/src/client.rs`, `Cavalry::publication` | `publications/<registration id>.logbuffer`, writable, on `publication ready` | open |
| `crates/cavalry-client/src/conductor.rs`, `announced` | `publications/<id>.logbuffer` or `images/<id>.logbuffer`, read-only, on `available image`, a replay's image included | open |
| `crates/cavalry-client/src/committed_log.rs`, `recording_at` | `log-recordings-<member id>`, read whole, when a service opens the committed log | open and read |
| `crates/cavalry-raft/src/module.rs`, `write_log_recordings` | `log-recordings-<member id>.tmp`, written, then renamed to `log-recordings-<member id>` | write and rename |
| `crates/cavalry-raft/src/module.rs`, `close_observed` | the same two names, removed at the member's close | removal |

`cavalry-ffi` opens no file: it calls `cavalry-client`. The `cavalry` binary opens no
file of the driver directory outside its tests: `cavalry replay` and the rest are the
client's API. No generated client's own code opens a file of the driver directory:
every client in `clients/` goes through `cavalry-ffi`. The attach's own opens, of
`clients/`, the command ring, the broadcast buffer and the counters file, are by name
too. They are ADR 0179's: they come before the lock file, and the lock file's making
proves them.

## Decision

After each open by name, a client looks up `clients/<client id>.lock` through its
handle on `clients/`, the handle ADR 0179 opens before the attach. The client keeps
that handle with its lock for its life. The look compares the device and the inode of
what it finds with the lock file it holds, so a file of that name is not enough: the
next driver's client of the same id has one. Only when the two are the same file does
the client write into what it opened, read it as its own, or hand it on. An open that
failed is looked after too.

The reason is ADR 0179's, read the other way round. A driver that starts removes
`clients/` with everything else before it creates a file. A name removed from a
directory that has been removed never comes back. So while the lock file is found, no
later driver has created anything, and the file opened before the look is the
attached driver's.

When the look fails, the client closes with `client-timeout`, an existing reason, and
the open's caller gets that close. There are two causes, and the client cannot tell
them apart:
- the driver timed the client out and gave its file the `.gone` name;
- a later driver removed `clients/`.

In both, no driver that runs counts the client as its own. The reason's message now
names both causes and says to connect a new client. Its code in the C ABI is
unchanged. Only the header's comment on `CAVALRY_CLOSED_CLIENT_TIMEOUT` changes, to
name both causes, and the generated clients do not carry that comment.

The shape holds the order. `crate::by_name::open` takes the open as a closure, runs it,
looks, and returns what the closure returned only once the look has passed. A caller
cannot use the file before the look. The three opens of `cavalry-client` go through
it.

A cluster member is a client in another crate, so `cavalry-client` gives it one public
item, `Cavalry::confirm_attached`. It does the look and closes the client when the
look fails. It is nothing in the C ABI. The member uses it in two places:
- **The write:** the member looks, writes the `.tmp` file, looks again, then renames.
  A failed look stops the member with its client's `client-timeout`, before the next
  step.
- **The removal at close:** the member looks before its client closes, and removes
  the two names only when the look passed.

The looks narrow the member's write, but do not close it. A look proves that no later
driver had created anything when the look was made. The write, the rename and the
removal each come after their look, and a driver that starts in between may already
have read its directory to empty it. It may also miss an entry added while it reads, since a read
of a directory need not see one. So a member whose driver was replaced a moment
before can still:
- write its file, under either name, into the next driver's directory, or
- remove that directory's file of its member id.

That needs a second member of the same id, on another log directory, beside the same
driver directory, while the stale member still runs, in the 10 s before its client is
timed out. A second member on the same log directory is refused by its hold (ADR
0152). One member id on two logs is against the operator's rule for this version: each
member id runs on one host at a time (ADR 0187, condition 6). `spec/cluster.md`, "The
log's recordings", names this exception. It says which of the service's checks hold a
stale file and which do not:
- a stale file of another live recording id is refused;
- a stale file of the same id, which another log can have, is read;
- a removed file leaves the service replaying its live recording alone, and the driver
  refuses a position that recording does not hold.

A check keeps the rule. `scripts/lint-workspace.py`, check 10, `by name`, reads the
`src/` of `cavalry-client` and `cavalry-raft` outside their test modules. It finds:
- `LogBuffers::open`, `open_named` and `open_image`;
- `File::open` and `File::create`;
- `OpenOptions`;
- `std::fs`'s `read`, `read_to_string`, `write`, `rename`, `remove_file`, `copy` and
  `hard_link`.

Each one it finds must be inside a `by_name::open(...)` call, or carry a comment
`// by name: <why>` on its line or the line above. It lets through:
- the attach's own opens, which are other forms;
- test modules;
- a file of another directory that is marked: the member's hold on its log
  directory;
- the member's write, rename and removals, which are marked and named by the spec.

It cannot tell a file of the driver directory from another file. A new open that it
finds, someone either routes through the helper or marks with a reason that a
reviewer reads.

The look adds no file, no field and no version. `spec/client-protocol.md` stays at
version 11, and no layout's version moves. A driver that a client attaches to has
`clients/`. A driver of an earlier version has none, and the client refuses it with
`version` from its counters file, before it would read the ring again. The same change
writes that clause into "The driver directory": the review of pull request 396 left
it for this ADR.

## Alternatives considered

- **A handle on `publications/` and `images/`, taken at the attach, and every log
  opened with `openat` through it:** the bracket work item 509 first described. A
  driver creates those two directories lazily, at its first log, so a client of a
  driver with no publication yet has nothing to take a handle on. The driver would have
  to create them at start, as it does `clients/`. That changes the directory table,
  and a client of this version would meet a driver of the same protocol version
  without them. To refuse that driver takes a version of the client protocol, which
  work items 490 and 487 would carry, for no more safety than the look gives. It
  would not reach the member's file either, which is in the directory itself. Lost.
- **The member's file moved under a directory the driver removes whole, written with
  `openat` and `renameat` through a handle:** this closes the member's exception, as
  `clients/` closes the lock file's. It is a layout change of the driver directory, for
  both the member and the service, and needs a version. It is not the beta's to carry
  for a window an operator's rule already holds. Recorded in
  `.brigade/audit/2026-12-13-the-member-file-under-a-directory-the-driver-removes.md`.
- **The driver's start removes `clients/` first and reads the rest after, and the
  member looks after its rename:** a look that fails then still cannot say whether
  the sweep has passed the new name. It closes nothing. Lost.
- **A look by name alone:** whether `clients/<client id>.lock` exists. The next
  driver's client of the same id has a file of that name. Lost.

## Evidence

- The reproduction failed 10 times in 10 runs on `master` at bb46a666's descendant
  7b559941, before the change. It also fails with the look taken out of
  `by_name::open`: the subscriber of stream 2 read 1 message. It passes with the look
  in: the add answers `client closed (client-timeout)`, and nothing reaches the other
  stream.
- `an_announced_image_is_its_log_and_counter_or_gone_and_corrupt_only_on_a_failed_check`
  (`crates/cavalry-client/src/conductor.rs`) now also checks the image's open.
  - With the lock file where it was made, the image is handed out.
  - After `clients/` is removed and made again, the same log is not handed out, and
    the client is closed with `client-timeout`.
- `a_client_finds_its_own_lock_file_and_no_other_of_its_name`
  (`crates/cavalry-shm/src/client_lock.rs`) checks the look itself. It finds the
  client's own file, and not:
  - another file;
  - another id's name;
  - the `.gone` name;
  - the next directory's file of the same name.
- `a_member_whose_lock_file_is_gone_neither_writes_nor_removes_its_file`
  (`crates/cavalry-raft/src/module/tests.rs`) checks the member's side. Once its
  client's lock file is removed:
  - the member's next write of its file fails with `client-timeout`;
  - the file keeps what was written before, and nothing is left under the `.tmp` name;
  - the member's close leaves the file in place.
  The test fails with the member's looks taken out.
- Twenty runs of the reproduction on the Linux runner and on the laptop are in the
  pull request.

## Consequences

- An open by name costs two system calls more, an `fstatat` and an `fstat`, on the
  control plane: at a publication's add, at an image's announcement, at a service's
  open of the committed log. Nothing per message changes. The look writes the lock
  file's name on the stack and allocates nothing, so the member's write of its file
  still allocates nothing.
- A client that is stopped across a driver's restart, or past its own timeout,
  closes at its next open by name instead of writing into a log that is not its own.
- The client's lock now also keeps a handle on `clients/`, one file descriptor for
  each client.
- A new open, write or removal by name in `cavalry-client` or `cavalry-raft` fails
  `just lint` until it goes through the helper or carries its reason.
- Revisit if the driver directory's layout takes a version for another reason. The
  member's file can then move under a directory the driver removes whole, and the
  exception closes.

## References

- Work item 509 on the Brigade Board, and its comment of 2026-11-26 from pull request
  396's review.
- ADR 0179: the client's lock file and its handle. ADR 0152: the member's hold on its
  log directory. ADR 0187: condition 6. ADR 0103: the member's file.
- `spec/client-protocol.md`, "The driver directory". `spec/cluster.md`, "The log's
  recordings".
