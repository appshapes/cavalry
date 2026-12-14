# 0191. Refuse a log directory a driver's start would remove, and know a driver's directories by what they hold

- **Status:** Accepted
- **Date:** 2026-12-13
- **Invariants affected:** 1, 3, 5, 6
- **Supersedes:** the sentences of ADR 0188 named under "Decision" below, on the
  second mark, the log directory's entry, the refusal's list of what is not a
  driver's, and three of its Consequences. ADR 0188 stays Accepted for the rest.
  Amends `spec/client-protocol.md`, "The driver directory", within version 11. No
  file, field, byte or event changes, and a client sees nothing new.

## Context

ADR 0188 made a starter refuse a directory that is not empty and not a driver's, and
remove only a driver's names from one that is. After it landed (91c8ab5, pull request
417), the repository's `reviewer` agent read the change and found four faults (work
item 571):

1. **The page said less than the code.** Its second mark was "every entry in it has a
   name of the table above, and among them is a `pid`". The code also refused a
   `counters` that held text, beside a `pid`, though its name is in the table. So the
   page and the code gave two answers for one directory.
2. **A person's directory could be taken.** A `pid` that is empty or holds a number
   marked a directory whose other entries had a table name, whatever those entries
   held. A person's `images/` of photos, or `clients/`, beside a `pid` of another
   program's, was taken, and the start removed `images/` whole. A name alone was no
   mark, but a `pid` beside names was one.
3. **A log directory under a table name lost its recordings at each start**
   (invariant 1). `--log-dir D/publications/log` passed the check in a driver's
   directory, and each start removed `publications/` whole, the log in it. ADR 0188's
   Consequences said so and left it.
4. **A log directory that is the driver directory could wedge it.** With
   `--dir D --log-dir D`, a log that failed to open, or a crash in the log's
   recovery, left `pid` beside the log's `catalog` and segment files, with no
   `counters` magic yet. The next start counted those files as a stranger's and
   refused, and every later start did too, until a person removed them by hand. The
   two paths were also compared as given, so `--dir ./d --log-dir d/publications/log`,
   or a path through a link, escaped the table-name rule.

The leader's conditions for the fix included a bound on reading `publications/`,
`images/` and `clients/`: the registry's capacity plus one, so that the extra entry is
a stranger. Reading the code showed that no registry bounds what these directories
hold. A client makes `clients/<client id>.lock` just before its first command, and
does not remove it ("The records a client writes"). When the client registry is full,
`touch_client` in `crates/cavalry-driver/src/conductor.rs` answers `Touch::Full`. The
driver refuses the command, registers nothing, takes no lock and removes no file. So
every attach against a full registry leaves one file until the next start. A client
killed between making its file and its first command leaves one the same way. The
conductor removes a log buffer with `let _ = std::fs::remove_file(...)` (`remove_log`
and `remove_image_log`), so a removal that fails leaves a file that the registries no
longer count. A bound at any count would refuse a directory a driver left behind, and
no driver would start there again. The leader ruled that never wedging a directory
outranks the bound.

## Decision

**The log directory.** Before it creates or locks anything, in either directory, a
starter refuses with `log-in-driver-directory`, and makes nothing, when the log
directory is the driver directory, or when its path goes through an entry of the
driver directory whose name is in the page's table, `pid` among them. The name is
compared in any case of its ASCII letters: on a filesystem that ignores case, as
macOS's does by default, `Publications` is `publications`. The starter follows each
path as the filesystem walks it, and makes nothing to do so:
- An entry that exists is taken by the name the filesystem keeps.
- A link is followed by its target, at most 40 links, as Linux allows. A relative
  target is read from the link's directory, and a target that is not there yet is
  followed by its name. The system refuses a path with more links when the log opens.
- A `..` goes to the directory above where the walk stands.
- An entry that is not there is taken by its name.

The entries judged are all those of the driver directory that the walk to the log
directory steps into. That is the entry the log lies under, a link there that leads to
the log elsewhere, and an entry the walk steps out of again by `..`: a start that
removes it changes where the path leads. A log directory whose walk passes through only
other names, such as `log`, is allowed, and those entries are not counted, as under
ADR 0188, matched in any case of their ASCII letters. That includes a `log` link to a
log on another disk.

**The second mark.** Every entry is a driver's, and among them is a `pid` that is a
pid file, or a `counters`, `command-ring` or `broadcast-buffer` whose magic is not
written yet, as ADR 0188 defines them. An entry of another name of the table is a
driver's when it is what a driver or its clients make by that name:

- `log-recordings-<member id>`, or its `.tmp`: a regular file.
- `publications/` and `images/`: a directory that holds only regular files named
  `<id>.logbuffer`.
- `clients/`: a directory that holds only regular files named `<client id>.lock` or
  `<client id>.gone`.

Each id is an integer of 64 bits in decimal, as the driver and its clients write one:
no `+`, no zero before its first other digit, and a `-` only before a number other
than 0. A conforming client's ids are 0 or more. But the driver names a log buffer by
the correlation id a command carries, so a client that breaks the page can make it
name one below 0, and a start must still take the directory that leaves. The starter
reads names and types alone, with `symlink_metadata` and the type a directory read
gives. It opens and follows nothing in these entries, and its read of each of the
three directories stops at the first entry that is not a driver's. None of the three
directories is held to a count. For `clients/`, a client the registry refused leaves its lock file. For
`publications/` and `images/`, a log buffer whose removal failed stays. The removal
that follows the check walks the same entries, so the read adds no work of a new kind.
The first mark is read by path before the walk, so a directory a driver started in is
taken without reading what its three directories hold.

**The pid file's read** stops at 33 bytes, one past the 32 that a pid file may hold, so
a file that grows after its size was read is not read whole.

**What it replaces in ADR 0188.** These sentences of 0188's Decision no longer hold:

- "Two: every entry has a name of the page's table, and among them is a `pid` …". It
  is now "every entry is a driver's", as above.
- "The entry that holds the starter's own log directory, when the log directory is
  inside the driver directory as the two paths are given and the entry's name is not
  in the table, is not counted at all: under a name of the table it is counted as any
  entry is, since the removal would take it whole, and a person's `images/` holding
  the log directory is refused." Now the paths are resolved, and a log directory under
  a table name is refused before anything is made.
- The refusal's list of what is not a driver's ("a name that is not in the table, a
  `pid` that is not a pid file as above, and a `counters`, `command-ring` or
  `broadcast-buffer` whose magic is neither written nor zero or that is not a regular
  file"). The list now adds "and any other entry of a table name that is not a
  driver's".

And three of 0188's Consequences:

- "A directory whose every entry has a driver's name, with a numeric or empty `pid`
  … is still taken for a driver's." A table-named entry must now hold what a driver
  makes there.
- "Under a name of the table the removal takes it whole, so a log directory kept
  there, `--log-dir D/publications/log`, is still removed at each start …". Such a
  start is now refused.
- "The paths are compared as given …". They are now resolved.

**Every state a start can leave still starts.** Each is a case of
`every_state_a_driver_leaves_is_a_drivers_directory_and_other_entries_stay`:

1. No directory, or an empty one.
2. `pid` alone, after a crash before the removal.
3. `pid` beside driver entries, after a crash in the removal: `publications/`,
   `images/` and `clients/` whole or partly emptied, with log buffers and lock files of
   any number, more lock files than the client registry has places among them, and
   `log-recordings-<member id>` and its `.tmp`.
4. A `counters`, `command-ring` or `broadcast-buffer` whose magic is not written yet,
   after a crash in its creation; a `command-ring` that is `not-ready`.
5. A driver's files with their magic: a driver that ran and stopped or crashed, and a
   driver of an earlier version, with no `pid`. Whatever is beside them stays.
6. The log directory under a name not in the table, or a link of such a name to a log
   elsewhere, beside any of these. A crash in the log's recovery leaves it, and an
   operator may make it before the first start.

A log directory that is the driver directory, or under a table name, is not among
them. This version refuses the start before it makes either directory, so it leaves
no such state.

## Alternatives considered

- **Refuse any log directory inside the driver directory.** The rule would be simpler,
  and the check would pass over no entry. But 103 driver starts in 21 files of the
  workspace keep the log as `log` inside the driver directory. Six of them are
  doctests of `cavalry-client`'s public API (`src/client.rs` and `src/service.rs`, in
  lines the rendered page hides), and the rest are tests of `cavalry-driver`,
  `cavalry-client` and `cavalry-ffi`. A person who copied that layout would be
  refused after an upgrade. Keeping it costs one
  comparison of names at a start.
- **Bound each of the three directories at its registry's capacity plus one.** That
  was the leader's first condition. It refuses a directory that a driver leaves after
  clients the registry refused, or after a log buffer whose removal failed, so no
  driver would start there again. See Context.
- **Compare the paths as given (ADR 0188).** `./d` and `d/publications/log`, or a path
  through a link, would escape the rule, and the log under them would be removed at
  each start.
- **Compare only where the two paths end, each resolved.** That was the first version
  of this change, and the `reviewer` agent's read before the push found two faults.
  A `log` link to a log on another disk ends outside the driver directory, so its
  entry was counted as a stranger's. The first start was refused, and after a crash
  every start was. An `images` link to a log elsewhere was not refused, so the start
  removed the link, and the log began again, empty, in a directory of that name.
  Judging every entry the walk passes through answers both.
- **Forget the entries a `..` steps back out of.** That was the second version, and
  the second read found the fault. `D/images` as a link to `sub/..`, with
  `--log-dir D/images/log`, is `D/log` to the walk. The start then removes the
  `images` link, and the log opens again, empty, in a new `D/images/log`. Every entry
  the walk steps into is now judged. The only cost is a refusal of a path such as
  `D/publications/../log`.
- **Create both directories, then resolve them.** The leader's conditions say a
  refusal leaves the tree as it was found. Creating a directory to compare its path
  breaks that.
- **Compare names with case.** On macOS's default filesystem, a log directory under
  `Publications` is under the driver's `publications/`, and would be removed with it.
  Refusing `Publications` on a filesystem with case costs nobody a layout they need.
- **Open each log buffer and check its header.** Opening files in a directory that may
  be a person's reads their data, and a pipe of that name could block the start. Names
  and types tell a driver's file from a person's well enough.

## Evidence

On the laptop (macOS, Apple silicon), at the branch's head:

- `crates/cavalry-driver/src/conductor.rs`, unit tests:
  - `a_log_directory_the_drivers_start_would_remove_is_refused_before_anything_is_made`:
    a log directory that is the driver directory, by its path, by an unresolved path
    to it, by `log/../.` and by a link, is refused. So is one under `publications`,
    `images`, `clients`, `pid`, `log-recordings-3` and `Publications`, and one under
    `x/../images`. Neither directory is made. In a directory that exists, a refusal
    leaves it as it was. An `images` link to a log elsewhere, beside a driver's
    `counters`, is refused, and the link and the log stay. A `log` link to a log
    elsewhere is taken, alone and beside a `pid`, and the link stays. A link to a
    driver directory not made yet is that directory. Relative paths are read from the
    current directory without making anything, `./d` against `d/log` among them. The
    driver directory inside the log directory is outside it.
  - `a_directory_that_is_not_a_drivers_is_refused_and_nothing_in_it_changes`: a
    person's `images/`, `clients/` or `publications/` holding `photo.jpg`, beside a
    `pid` that is empty or holds 77, is refused, and the photo and the `pid` stay.
    Each table-named entry is held to what a driver makes there: a file of no
    driver's name, a driver's name in the wrong directory, `041.lock`,
    `01.logbuffer`, `+9.logbuffer`, `-0.logbuffer`, a link named `3.logbuffer`, a
    directory named `9.gone`, and a `log-recordings-2` that is a directory are each
    refused.
  - `every_state_a_driver_leaves_is_a_drivers_directory_and_other_entries_stay`: the
    states listed under "Decision", among them a `clients/` holding 261 files, more
    than `MAX_CLIENTS`, 256, and a `publications/` holding `-9.logbuffer`.
- `crates/cavalry-driver/tests/driver.rs`,
  `a_log_directory_the_start_would_remove_is_refused_before_anything_is_made`:
  `Driver::start` refuses `D` as its own log directory and `D/publications/log`, and
  makes neither directory. The messages are checked. Under `D/log` it starts, and a
  file in the log directory stays across a restart.
- Each fix taken out in turn fails its test. With table-named entries judged by name
  alone, the person's `images/` beside a `pid` is taken. With no log refusal, the log
  test fails. With the paths compared as given, it fails at the unresolved path.

## Consequences

Easier:
- No start removes a log directory, whatever path names it, through links, `.` and
  `..`. Two limits remain:
  - Two directories that a mount makes one, which no path shows, are not seen as one.
    A bind mount of a driver's `publications/` holding the log would lose the log at
    the next start.
  - On a filesystem that ignores case, two paths that differ only in case and are not
    there yet are not seen as one. The next start reads the names the filesystem
    keeps, and refuses before it removes anything.
- A person's directory with a table-named entry of their own is refused, not emptied.
- The page and the code give one rule.

Harder:
- In a directory with no driver's magic, the starter reads the names in
  `publications/`, `images/` and `clients/` before it writes: one directory read
  each, which the removal repeats. A directory with a driver's magic is not read.
  This is control plane, once per start.
- `--log-dir D/Publications/log` is refused on Linux too, where it would have been
  safe.
- A layout an ADR 0188 driver allowed, the log directory as the driver directory or
  under a table name, is refused at the next start. The message names both
  directories and says to give the log a directory of its own. ADR 0188 never
  shipped in a release.
- An entry a person puts into a driver's `publications/`, `images/` or `clients/`, a
  Finder `.DS_Store` among them, makes the directory refused after a crash before
  `counters`. The message names that directory, and the operator moves the entry
  out. The audit folder holds that note.
- The paths are resolved once, at the start. A link changed afterwards is not
  followed again. The log directory's own lock (`spec/durable-log.md`) still keeps a
  second driver out of it.

A driver or a client that makes a new name in one of the three directories adds it to
the page's table and to `is_drivers_file_in` in the same change. Until both have it, a
directory holding it is refused after a crash before `counters`.

Revisit if a driver comes to keep anything in its directory other than the table's
names, or if `doctor` should count the files in `clients/` that no registered client
has.

## References

- Work item 571 on the Brigade Board, from the `reviewer` agent's read of 91c8ab5.
- ADR 0188, which this amends; ADR 0079 (the directory's lock); ADR 0179 (a client's
  lock file in `clients/`); ADR 0103 (a member's `log-recordings-<member id>`).
- `spec/client-protocol.md`, "The driver directory" and "The records a client writes".
- `crates/cavalry-driver/src/conductor.rs`: `prepare_dir`, `log_place`, `resolved`,
  `foreign_entries`, `is_drivers_entry`, `is_drivers_file_in` and `is_pid_file`.
  `crates/cavalry-driver/src/error.rs`: `DriverError::LogInDriverDirectory`.
- `docs/how-to/run-the-driver.md`, "When it does not work".
