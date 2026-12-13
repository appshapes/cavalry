# 0188. Start a driver only in an empty directory or a driver's, and remove only a driver's names

- **Status:** Accepted
- **Date:** 2026-12-13
- **Invariants affected:** 1, 3, 5, 6
- **Supersedes:** none. Amends `spec/client-protocol.md`, "The driver directory", within
  version 11: a starter's check before its first write, and what it removes. No file,
  field, byte or event changes, and a client sees nothing new.

## Context

`spec/client-protocol.md`, "The driver directory", said that a starter, once it holds
the directory's lock (ADR 0079), "writes its pid in `pid`, removes everything else in
the directory and creates its files". `prepare_dir` in
`crates/cavalry-driver/src/conductor.rs` did that: `remove_dir_all` on every
directory in it and `remove_file` on every file, `pid` aside. Nothing checked first
that the directory was a driver's. `cavalry run --dir ~/Documents`, a mistyped
`CAVALRY_DIR`, or `Driver::start(std::env::temp_dir(), ...)` in an application that
embeds the driver, removed every entry of that directory and everything under it, and
wrote over a file named `pid` there. GitHub issue 17 raised it, from the review of pull
request 15.

The same removal reached a log directory kept inside the driver directory. The tests
of `crates/cavalry-driver/tests/driver.rs` start a driver with `dir.join("log")` as
its log directory, and a person can run `cavalry run --dir D --log-dir D/log`. The
starter takes the driver directory before it opens the log directory
(`crates/cavalry-driver/src/lib.rs`, `Driver::start_with_threads`), so on master each
restart removed the log and every recording in it.

A start can be cut short at any step, and each step leaves the directory in a state
the next start must still take, or a crash at the wrong moment leaves a directory that
no driver starts in. Those states are: no directory, or an empty one; `pid` alone, or
beside the names the starter was removing, after a crash before `counters`; a
`counters`, `command-ring` or `broadcast-buffer` whose magic is not written yet, as a
creator writes it last (`spec/counters-file.md`, `spec/command-ring.md`,
`spec/broadcast-buffer.md`), which is the `command-ring` that is `not-ready`; and the
files of a driver of an earlier version, which writes no `pid`. A log directory kept
inside the driver directory adds one more: the starter takes the driver directory
before it opens and recovers its log directory, and creates `counters` after, so a
crash anywhere in that span leaves the log directory beside `pid` and no magic, and a
driver of an earlier version that crashed there left the log directory alone. An
operator may also make the log directory before the first start. Two other sentences of
the page rest on the removal. A client's attach (ADR 0179), and the look after an open
by name of pull request 414 (work item 509), hold because "a driver that starts removes
everything the driver before it left, `clients/` with it, before it creates a file of
its own".

## Decision

With the lock taken and before it writes anything, the starter checks that the
directory is empty or a driver's, and refuses any other with `not-driver-directory`,
having written, removed and created nothing. A directory is a driver's by either of
two marks. One: a `counters`, `command-ring` or `broadcast-buffer` in it is a regular
file that holds its page's magic where its page's "Header" puts it, whatever else is
beside it. For `counters` that is the file's first eight bytes
(`spec/counters-file.md`). For `command-ring` and `broadcast-buffer` it is the first
eight bytes of the trailer, the file's last 768 and 512 bytes (`spec/command-ring.md`
and `spec/broadcast-buffer.md`, "File"), and the file's first bytes are the ring's
first record. Two: every entry has a name of the page's table, and among them is a
`pid` that is a regular file of at most 32 bytes, empty or holding a pid in decimal,
or one of those three files that is a regular file whose magic, read where its page
puts it, is eight zero bytes, or that is too short to hold its magic there, shorter
than eight bytes for `counters` and than its trailer for a ring, and all zero. A name
alone is no mark. The entry that holds the starter's own log directory, when the log
directory is inside the driver directory as the two paths are given and the entry's
name is not in the table, is not counted at all: under a name of the table it is
counted as any entry is, since the removal would take it whole, and a person's
`images/` holding the log directory is refused. Then the starter writes its pid and
removes only the entries whose names are in the table, the `.tmp` of a member's
`log-recordings-<member id>` among them and `publications/`, `images/` and `clients/`
whole, and leaves every other entry where it is. The refusal names the directory, how
many entries it holds and up to three of their names: first those of the entries that
are not a driver's, which are a name that is not in the table, a `pid` that is not a
pid file as above, and a `counters`, `command-ring` or `broadcast-buffer` whose magic
is neither written nor zero or that is not a regular file; then the rest; each group
in order. So a refusal after a crash early in a start names a person's entries, a
`counters` of their own among them, before the driver's names beside them. It says to
give the driver a directory that is empty or not there yet, by `--dir` or
`CAVALRY_DIR`, or the default, and it names
`docs/reference/client-protocol.md#the-driver-directory`. No configuration key is
added. The sentence that the attach and pull request 414 rest on stays true and is not
changed: a driver and its clients make only the table's names, and a log directory
kept there is no file a client opens, so what the driver before left is gone,
`clients/` whole, before the starter creates anything but `pid`.

## Alternatives considered

- **The issue's proposal: the directory's name begins with `cavalry-`, or one of the
  three files carries its magic.** A name says nothing of what a directory holds.
  `--dir /tmp/cavalry-notes`, a person's directory, would be emptied. A driver
  directory of another name, `--dir /srv/feed`, that a crash left with `pid` and no
  `counters` would be refused, and no driver would start there until a person emptied
  it. The magic is kept as the first mark. The second mark replaces the name.
- **Remove by name, and check nothing.** This narrows what a driver's own directory
  loses, but a person's directory is no safer: `images/`, `clients/` and
  `publications/` are names that a person's directory can have, and each is removed
  whole. The check is what protects a directory that is not a driver's. Removal by name
  protects only an entry that someone put into a driver's directory, or a log
  directory kept there.
- **Check, but go on removing everything in a driver's directory.** The log directory
  kept inside the driver directory would still be removed at every restart, and so
  would anything a person put beside a driver's files. Removing by name costs one
  match on each entry's name.
- **A `pid` that holds a pid as a mark whatever is beside it.** It would take the
  directory after a crash in the span before `counters` whatever was kept there. But a
  person's directory can hold a `pid` of another program's beside `images/` or
  `clients/`, and each would be removed whole. Passing over the starter's own log
  directory covers every state the driver itself leaves, and nothing more.
- **A marker file, written when a driver first takes a directory.** It adds a name to
  the table and gives nothing the magic does not already give. A driver of an earlier
  version writes no marker, so its directory still has to be known by its magic.
- **A flag or a key to take any directory.** Invariant 5 asks for a reason why the
  default cannot be right. Here the default is right, and an operator who means a
  directory empties it, or names an empty one.

## Evidence

On the laptop (macOS, Apple silicon), at the branch's head:

- `crates/cavalry-driver/src/conductor.rs`, unit tests:
  - `a_directory_that_is_not_a_drivers_is_refused_and_nothing_in_it_changes`: these
    are refused and left unchanged: a person's `images/photo`, `clients/`, `notes.txt`
    and a `pid` holding 77; `images/` and `clients/` alone; a `counters` holding text;
    and a zero `broadcast-buffer` beside `notes.txt`.
  - `every_state_a_driver_leaves_is_a_drivers_directory_and_other_entries_stay`: the
    starter takes each state of the Context, the three with the log directory inside
    the driver directory among them. In each, the table's names are gone, and an entry
    that is not a driver's, the log directory with what is in it, stays. With the log
    directory's entry counted as the others are, the test fails: the state that a crash
    after `pid` leaves beside `log/` is refused.
  - In the first test, a `log/` beside a `pid` is refused when the starter's log
    directory is elsewhere.
  - `a_drivers_names_are_the_tables`: the names a starter removes, and names that look
    close but are not removed.
  - `a_drivers_files_are_known_by_the_magic_where_each_page_keeps_it`: a driver's
    files as `CountersFile::create`, `CommandRing::create` and
    `BroadcastBuffer::create` make them, the broadcast buffer having carried one event,
    so its first record, not its magic, is at offset 0. With `counters`, or `counters`
    and `command-ring`, removed and a `pid` written, as a start that stopped part of the
    way through its removal leaves them, the next start takes the directory and
    removes the rest. Each ring alone beside `notes.txt` is a mark, and `notes.txt`
    stays. A ring whose magic is at offset 0 and not at its trailer is no mark. The
    first version of this change read every file's magic at offset 0. That refused the
    first of these states, and a review found it (pull request 417).
- `crates/cavalry-driver/tests/driver.rs`:
  - `a_directory_that_is_not_a_drivers_is_refused_with_nothing_changed`:
    `Driver::start` refuses a person's directory, and the directory then holds only
    what it held: no `pid`, no log directory. The message is checked. Once emptied, the
    directory is taken.
  - `a_live_directory_is_refused_and_a_dead_one_is_remade`: a file in the log directory
    `dir/log` survives a restart, and `left-behind`, a name no driver makes, stays,
    where master's version of this test asserted that it was removed.
- `cavalry run --dir` on a directory of a person's files, the message as an operator
  reads it, in the pull request's body.

## Consequences

Easier:
- A mistyped `--dir`, `CAVALRY_DIR` or `Driver::start` path costs a refusal that says
  what was found, and no files.
- A log directory kept inside the driver directory keeps its recordings across a
  restart.
- An entry that someone put into a driver's directory is kept.

Harder:
- The starter reads the directory once more, and the eight bytes of magic of each of
  the three files it finds there, where each page puts them, before its first write: at
  most a ring's trailer, 768 bytes, for a ring too short to hold one. This is one more
  step on the control plane, once per start.
- A directory whose every entry has a driver's name, with a numeric or empty `pid`, or
  a file named `counters`, `command-ring` or `broadcast-buffer` whose magic is eight
  zero bytes where its page puts it, among them, is still taken for a driver's. Its entries with a driver's names are removed. A
  person's directory has to look like that to lose them.
- A driver of an earlier version, started in any directory, still removes everything,
  as it always did. That includes a downgrade.
- The check passes over the entry that holds the log directory only under a name that
  is not in the table. Under a name of the table the removal takes it whole, so a log
  directory kept there, `--log-dir D/publications/log`, is still removed at each start
  of a driver whose directory it is, as it was before this change; in a directory that
  is not a driver's, that entry is counted, and the start is refused.
- An entry that a person put into a driver's directory, other than the log directory,
  is refused after a crash in the span before `counters` has its magic. The message
  names it, and the operator moves it out and starts again. The paths are compared as
  given: a log directory named by another path to the same place, through a link or
  `..`, is counted as any entry is.

A driver or a client that makes a new name in the directory adds it to the page's table
and to `is_driver_name` in the same change. Until both have it, a starter leaves the
new name behind, and a directory holding it can be refused after a crash before
`counters`. `a_drivers_names_are_the_tables` lists the names.

Revisit if `doctor` should report entries in a driver's directory that no driver
made, or if the driver directory should hold anything other than the table's names.

## References

- GitHub issue 17, raised in the review of pull request 15.
- `spec/client-protocol.md`, "The driver directory".
- `crates/cavalry-driver/src/conductor.rs`, `prepare_dir`, `foreign_entries`,
  `is_driver_name` and `file_head`; `crates/cavalry-driver/src/lib.rs`,
  `Driver::start_with_threads`; `crates/cavalry-driver/src/error.rs`,
  `DriverError::NotDriverDirectory`.
- `docs/how-to/run-the-driver.md`, "When it does not work".
- ADR 0079 (the directory's lock), ADR 0103 (a member's `log-recordings-<member id>`),
  ADR 0179 (a client's lock file in `clients/`), work item 509 and pull request 414
  (the look after an open by name).
