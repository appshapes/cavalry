# Record a stream to the durable log

A how-to page: one task, record a stream's live publication to disk while a driver
runs, watch the recording's progress in `doctor`, stop it, and then cut, purge or
delete it. What the files hold is
[`spec/durable-log.md`](../reference/durable-log.md); what the commands mean is
[`spec/client-protocol.md`](../reference/client-protocol.md), "Commands".

## Prerequisites

- A driver running on this host ([Run a driver and read doctor](run-the-driver.md)).
  Its log directory, where recordings go, is `~/.local/share/cavalry/log` by default,
  `$XDG_DATA_HOME/cavalry/log` when that variable is set, and `/var/lib/cavalry/log`
  when the driver runs as root; `--log-dir <path>` on `run`, or `CAVALRY_LOG_DIR`,
  chooses another, on a disk with room. One driver holds a log directory at a time; a
  second refuses to start with `log directory locked`. `cavalry doctor --log-dir <path>`
  warns when the directory is in memory, on a network or overlay filesystem, not
  writable by the driver's user, under 1 GiB free, or at a path over 337 bytes, where
  a segment roll would allocate on the recorder thread (`log-directory-backing`).
- A live publication on the stream. The tutorial's program publishes on stream 1001
  ([Publish and subscribe in ten minutes](../tutorials/publish-and-subscribe.md)); a
  program of your own adds one with `Cavalry::add_publication`. A publication closes
  with its client, and a recording follows its publication to the end of stream.
- Over `cavalry:udp`, a receiver for the publication, or `ssc=true` on its channel. A
  `cavalry:udp` publication takes no message until a receiver answers, whether it is
  recorded or not. A stream that is recorded before any host receives it names the
  key on the publication's channel, `cavalry:udp?endpoint=<host>:<port>|ssc=true`: the
  recording then connects the publication, and a receiver that joins later is given
  the stream from where the sender stands and replays the recording for what came
  before ([Replay a recording](replay-a-recording.md)). While no receiver answers,
  `doctor` has a `note udp-publication-recorded-alone` line for the publication, with
  the bytes that went to the recording alone. A channel that also names a short
  `term-length` needs a term that holds what the publisher writes in 16 milliseconds
  at its fastest, 64 KiB for 4 MiB a second: with a shorter one a receiver cannot join
  while the publication is alone, and `doctor` warns with
  `udp-publication-join-refused`.

## Steps

Each command below names the driver with `--dir <driver directory>`. Put your driver's
directory there. It is the path after `driver started on` in the line that `cavalry run`
printed when it started. **Keep `--dir` in every command.** Without it a command goes to
the driver of `CAVALRY_DIR`, or of the default directory when that variable is not set. If
that is another driver, the same id names another recording there, and the command stops,
cuts or deletes that one.

1. Start the recording, naming the stream:

   ```sh
   cargo run --release -p cavalry -- record --dir <driver directory> 1001
   ```

   You will see `recording 0 started: stream 1001 session <session> on cavalry:ipc,
   position <p>, synced <q>; cavalry record --dir <the driver's directory> --stop 0
   stops it, and doctor lists it`, and the command exits: the recording is the driver's,
   not the command's. The number after `recording` is the recording's id, 0 here. **Put
   your own recording's id in the place of `<id>` in the steps below.** The id is the slot
   in the catalog, never reused. When
   several publications are live on the stream, one concurrent and some exclusive, each
   `record` records the next one, the lowest registration id first; when every one is
   recorded the command is refused with error code 22, naming the recording.

2. Watch it:

   ```sh
   cargo run --release -p cavalry -- doctor --dir <driver directory>
   ```

   The report has a `note recording` line, `recording 0 of stream 1001 session
   <session>: position <p>, synced <q>`: the position is what the operating system
   holds, within a millisecond of the publisher; the synced position is what a sync has
   made durable, within a second. The log directory holds `catalog`, `0-0.rec`, the
   first segment file of 128 MiB (sparse until written), and `0.idx`, the time index.
   The publisher's limit respects the recording's position, so a disk slower than the
   stream back-pressures the publisher and never loses a byte; `doctor` says
   `recording-stalled` when the publisher's position has reached its limit and the
   recorder is the reader the limit waits for: the recorder holds the publisher then.
   When the room between the recorder and the limit is 4 MiB or less the finding says
   that the window is a short term's, and names `term-length`: a burst longer than
   half the term waits for the recorder on any disk.

3. Stop it:

   ```sh
   cargo run --release -p cavalry -- record --dir <driver directory> --stop <id>
   ```

   You will see `recording <id> stopped`. The catalog holds the stop position, every
   client hears `recording stopped`, and `doctor` no longer lists the recording. A
   recording also stops by itself when its publication closes, once the recorder has
   written up to the end of stream.

4. Cut it, when the end of the recording is not wanted:

   Do not cut, stop, purge or delete a recording of a cluster member's log or of its
   newest snapshots: committed entries can be lost. Its older snapshots can be deleted, as
   [Delete a member's older snapshots](run-a-cluster.md#delete-a-members-older-snapshots)
   says. `cavalry record` refuses the rest where it can see that the recording is a member's,
   and not everywhere. [Run a cluster of three
   members](run-a-cluster.md#what-cavalry-record-refuses) has the two ways that nothing
   refuses.

   **A program of yours that stops, cuts or deletes recordings** does it only to those that
   it started itself, by the ids it was given when it started them. It never goes through
   the ids of a log directory, and it never chooses by age or by size among all of them. On
   a driver that hosts a cluster member some of them are the member's log, the driver does
   not refuse the cut, and nothing prints which stream a stopped recording was of. Give a
   program that records much a driver and a log directory of its own.

   ```sh
   cargo run --release -p cavalry -- record --dir <driver directory> --truncate <id> \
       --to 2026-10-29T09:36:00Z
   ```

   You will see `recording <id> truncated to <position>`: the driver resolved the instant
   through the recording's time index to the first position written after it, removed
   the segment files past that position, cut the one holding it so the bytes past it
   are zero, cut the time index, and moved the stop there. A position in place of the
   instant (`--to 3200`) is taken as given: a multiple of 32 at which a frame begins,
   from the recording's retained position to its stop. The command reads the log
   directory of the driver it sends to, which that driver names, so it needs no
   `--log-dir`. A replay of the recording now ends at the
   new stop.

5. Purge the segment files before a point, when the disk is wanted back:

   ```sh
   cargo run --release -p cavalry -- record --dir <driver directory> --purge <id> \
       --before 2026-10-29T09:36:00Z
   ```

   You will see `--before resolved to position <p>; purging before the segment base
   <b>` and `recording <id> purged before <b>`: the instant resolved to the position
   recorded at it, which is almost never a segment base, so the command rounded it
   down to the segment base at or before it and sent that, so that no byte recorded
   after the instant goes. The driver wrote the base as the recording's retained
   position and removed the segment files wholly before it, one per duty cycle; the
   time index keeps its entries. A replay from the start, or from a position before
   the retained position, is refused with error 23 naming it. A base at or below the
   retained position is nothing to purge, which the driver refuses with error 23 and
   the retained position, so you see that an earlier purge already took it. A
   position in place of the instant (`--before 134217728`) is sent as given and must
   be a segment base.

6. Delete it, when none of it is wanted:

   ```sh
   cargo run --release -p cavalry -- record --dir <driver directory> --delete <id>
   ```

   You will see `recording <id> deleted`: every file of the recording is gone and its
   catalog slot reads deleted, which no command reads again; the id is never reused.

From a program, the same six steps are `client.start_recording("cavalry:ipc", 1001)?`,
which returns a `Recording` with `recording_id()`, `position()` and `synced_position()`
read from the counters file, `client.stop_recording(id)?`, from any client, or
`recording.stop(&mut client)?`, the same command with the handle's id, and
`client.truncate_recording(id, position)?`, `client.purge_segments(id, segment_base)?`
and `client.purge_recording(id)?`, each with a position, since a program resolves an
instant through `cavalry::index::position_after` or `position_at` itself. Dropping the
`Recording` stops nothing. After a stop, whichever client asked for it,
`recording.stop_position()` is the position the recording stopped at, and `position()`
and `synced_position()` return it too. That position is durable: the stop synced it, or,
when the stop's own writes failed, the last sync before the stop covered it (see
`recording-write-failed` below).

A program that must know its messages are on the disk before it goes on, to
acknowledge them for one, does not wait for the recorder's sync once a second. It
waits until `recording.position()` has reached the position its last `offer` returned,
or until `recording.stop_position()` is `Some`. Then it calls
`recording.sync(&mut client)?` and reads `recording.synced_position()`. It
acknowledges its messages up to that position and no further, never up to the
position `offer` returned. While the recording is live, `synced_position()` is then at
or past the position `position()` had reached. The call returns when the recorder has
synced what it had written. Before it syncs, the recorder writes what was committed
when it took the request, up to 1 MiB of it, so a message offered before the call is
covered as a rule. Waiting for `position()` first makes it certain: `position()` trails
a publisher that does not pause by about 50 µs of its messages, more while the
recorder's idle strategy has it parked, and a recorder behind a slow disk can be
further back than the request reaches
([ADR 0084](../decisions/0084-let-the-recorder-trail-a-publisher-it-is-keeping-up-with.md)).
Once `stop_position()` is `Some`, the
recording has stopped: `position()` and `synced_position()` return the stop position
and never move again, so the program stops waiting for them, and `sync` is `Ok` with
nothing done. After a sync that failed, or a stop whose own writes failed, on a
failing or full disk, the stop position is the position last synced, below what was
written, and the messages past it may not be on the disk; `recording-write-failed`
below says why and what to do.
`recording.request_sync(&mut client)?` asks for the same sync and returns at once, for
a program that polls `synced_position()` in a loop of its own
([ADR 0069](../decisions/0069-sync-a-recording-on-command-as-client-protocol-version-8.md)).

## How to verify it worked

- `ls -l` on the driver's log directory, the path after `recording into` in the line that
  `cavalry run` printed, lists `catalog`, and for the recording with the id 0 `0-0.rec`
  and `0.idx`; the first bytes of `0-0.rec` are the stream's frames as the publisher wrote
  them, header and body, so a position in the recording is a position in the stream.
- `cavalry doctor --dir <driver directory>` after the stop lists no recording and reports
  no `recording-*` finding.
- After step 4, `cavalry replay --dir <driver directory> --recording <id> --from start`
  ends at the new stop; after step 5, `ls -l` on the log directory no longer lists the
  segment files before the base you purged, and a replay from a position before it is
  refused with error 23; after step 6, the directory holds no `<id>-*.rec` and no
  `<id>.idx`, and the command of step 6 again is refused with error 21, whose message says
  the slot is deleted.
- The command of step 3 a second time prints `recording <id> stopped` again: a stop of a
  stopped recording is success with nothing written.

## When it does not work

- `error 20 (no publication to record)`: nothing live publishes on that stream and
  channel; start the publisher first. A publication is gone once its client is.
- `error 22 (already recording)`: every live publication on the stream is recorded; the
  message names the recording. Stop one with `--stop`, or let it be.
- `no recording yet (recording-armed)` from `start_recording` in a program: the stream
  is a `cavalry:udp` stream with a subscription and no publication or image, so the
  driver holds the recording armed and starts it when the stream's next image arrives.
  Call `client.arm_recording(channel, stream_id)?` before the publisher starts and
  poll the `ArmedRecording` it returns, which hands over the `Recording` at the
  image's first frame; or call `start_recording` once the image is there.
- `error 21 (unknown recording)`: the id is not in the catalog; `doctor` lists the live
  recordings by id.
- `error 10 (resource temporarily unavailable)`: the recordings registry (1024), the
  catalog (1048576 slots over the directory's life), the counters file or the recorder's
  queue is full; stop recordings that are not needed, or start the driver on a new log
  directory.
- `error 12 (storage space)`: the time index or the first segment file could not be
  created; `doctor --log-dir` says what the directory is short of. The catalog slot is
  taken and stopped at its start.
- `error 12 (storage space)` from `sync_recording` or `recording.sync`: the sync
  failed, and the driver has given the recording up at the position last synced, as
  `recording-write-failed` below describes; `recording.stop_position()` gives that
  position. Check the disk the log directory is on, then start a new recording.
- `error 6 (unknown command type)` from `sync_recording` or `recording.sync`: the
  driver is older than this client and does not know the command; upgrade the driver.
- `recording-write-failed` in `doctor`: a write or a sync of a recording failed, and
  the recording stopped. After a write that the disk refused, it stopped at the
  position written, and the recording is whole and replayable up to there. After a
  sync that failed, or when the writes of the stop itself failed, it stopped at the
  position last synced: `recording stopped` and `recording.stop_position()` give that
  position, which can be below what `position()` returned before, since what was
  written after the last sync that succeeded may not be on the disk, and the driver
  tells no client of it and replays none of it. The catalog then lists the recording
  as live until the driver's next start, which rebuilds its stop from the files, at
  or above that position. Free space, or move the log directory, start the driver
  again, and start the recording again
  ([ADR 0064](../decisions/0064-announce-a-failed-stop-at-the-position-last-synced.md),
  [ADR 0065](../decisions/0065-give-up-a-recording-whose-sync-failed-without-a-stop.md)).
  For a cluster member's log the steps are others:
  [Run a cluster of three members](run-a-cluster.md#free-room-on-a-members-disk).
- `driver failed (log-dir): log directory locked`: another driver holds the directory;
  stop it, or give this one its own with `--log-dir`.
- `error 24 (recording busy)`: the recording is live, read by a replay, or under
  another truncate, purge or delete; the message says which and what to do: `--stop`
  it, `cavalry replay --stop` the replay, or wait for the other command's answer.
- `error 23 (position out of range)` from `--truncate` or `--purge`: the position is
  not at a frame of the recording between its retained position and its stop, or not
  a segment base above the retained position; the message names both. An instant that
  resolves before the retained position means an earlier purge already took it.
- `<path> is not the log directory the driver records into`: `--log-dir` or
  `CAVALRY_LOG_DIR` names another directory. Nothing was sent. An instant read there
  would be a position of another recording with the same id, and the driver would cut its
  own at it
  ([ADR 0234](../decisions/0234-have-the-driver-name-its-log-directory-in-a-counter.md)).
  Leave out the flag and unset the variable: the command then reads the driver's own
  directory. **A recording id or a position that you read in the other directory names
  another recording in the driver's own,** so look the recording up first: run `cavalry
  doctor --dir <driver directory>` without `--log-dir`, or take the id that `cavalry
  record` printed when it started the recording. `cavalry doctor` prints the driver's log
  directory as `log-directory-of-driver`, and warns when it was given another. Where it says that the
  path is too long, give both commands the driver's directory with `--log-dir`.
- `that path does not lead to the driver's catalog from here`: the driver runs in another
  container, or its log directory was moved. Run the command where the driver runs, or name
  the directory with `--log-dir` by its path where you are.
- `the path of the driver's log directory is too long for the driver to say`: the path is
  over 110 bytes, or is not UTF-8. Name the directory with `--log-dir`. The command checks
  that it is the driver's.
- `the driver does not say which log directory it records into`: the driver is still
  starting, or is from before this command. Give the command again. When the message comes
  again, use the `cavalry` command of the driver's version, or start the driver with this
  version.
- `cavalry record: --stop 0 was not sent`, or another of the four: the recording is part
  of a cluster member's log or holds its newest snapshot, or the command cannot tell
  whether it does, and the message says which. A member whose log was cut by command can vote without entries it has
  acknowledged, and then entries that the cluster answered are lost. To free room on a member's disk, do as
  [Free room on a member's disk](run-a-cluster.md#free-room-on-a-members-disk) says.
- `error 12 (storage space)` from `--truncate`, `--purge` or `--delete`: a file could
  not be read, cut or removed; the message names it, and the driver has repaired the
  recording's catalog slot from what its files hold. Fix the directory's permissions
  or disk, and send the command again.
- **The commands that `cavalry doctor` prints to stop, purge or delete a recording name
  the driver that it read, with `--dir`,** so you can type them as printed from any shell.
  Keep that `--dir` when you change one: without it the command goes to your shell's own
  driver, where the same id is another recording.
- `log-directory-space` in `doctor --log-dir`: the log directory's filesystem has under
  a tenth free. The finding names the stopped recording whose segment files a purge
  frees the most of, and the `cavalry record --purge` and `--delete` commands that
  remove them, with the files and MiB each frees. For a recording of a cluster member it
  names no command: [Run a cluster of three
  members](run-a-cluster.md#free-room-on-a-members-disk) says why, and what to do.
- `log-directory-snapshots` in `doctor --log-dir`: the recordings that hold older
  snapshots of a cluster member or its service, by their numbers. They can be deleted:
  [Delete a member's older
  snapshots](run-a-cluster.md#delete-a-members-older-snapshots).
- `recording-over-half` in `doctor --log-dir`: one recording takes over half the
  filesystem, a live one by its `recording.bytes` gauge, a stopped one by its
  descriptor. Stop a live one with `--stop`, then purge its segments before the
  filesystem fills, as step 5 does. For a recording of a cluster member it names no
  command, as above.
- `log-directory-backing` in `doctor` says the log directory's path is over 337 bytes:
  the recorder opens each segment file by its full path, and the standard library
  allocates for a path of 384 bytes or more instead of using its stack buffer, so a
  roll would allocate on the recorder thread, a data-plane thread, which the bench's
  zero-allocation gate catches only on a host whose directory is that long. The bound
  is `cavalry_log::recorder::LOG_DIR_PATH_LIMIT`, the directory and the longest segment
  name under 384. Set `--log-dir` (`CAVALRY_LOG_DIR`) to a shorter absolute path before
  starting the driver.
