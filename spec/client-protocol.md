# Client protocol, version 11

The client protocol is how a client and the driver on one host talk: the driver's
directory, which a client opens to find the driver; the commands a client sends through
the command ring (`spec/command-ring.md`); the events the driver answers with through the
broadcast buffer (`spec/broadcast-buffer.md`); and the timeouts by which each side tells
the other is gone. This page is the record types and message encodings both ring pages
defer to, and it says what the driver does with a command and what it rejects, which is
what bounds the late message write of ADR 0018. It is control plane: a command per
publication or subscription, never a message per frame (ADR 0019;
`docs/glossary.md`). Version 1 adds the recording commands and events, the first of a
second range of type ids for each, beside version 0's, and the error codes they
answer with (ADR 0025); every version 0 encoding is unchanged, so a version 0 client's
commands are version 1 commands. Version 2 adds the replay commands and events, the next
ids in the same ranges, and error code 23 (ADR 0030); every version 1 encoding is
unchanged. Version 3 adds the retention commands, `truncate recording`, `purge segments`
and `purge recording`, the next three ids, error code 24 and a registry of the commands
in progress (ADR 0031); every version 2 encoding is unchanged. Version 4 accepts a
`cavalry:udp` channel wherever a command carries one (`spec/udp.md`, "The channel
URI"), adds the channel status indicator id to `publication ready`, `exclusive
publication ready` and `subscription ready`, the field ADR 0019 left to the UDP
version, names an image's source identity by its sender's address, takes error
codes 4 and 9, adds the two endpoint registries and the `images/` directory, and grows
the counters file (ADR 0040); every version 3 encoding is unchanged but those three
events, so a version 3 client closes on the first `publication ready` or `subscription
ready` a version 4 driver sends, as the reserved-id rule below says, and an upgrade
restarts the clients before the driver. Version 5 adds `add destination` and `remove
destination`, type ids 7 and 8, for a publication on a control channel of
`spec/udp.md`, version 1, and reads `control`, `control-mode` and `fc` on a
publication's channel (ADR 0053); every version 4 encoding is unchanged, so a version
4 client's commands are version 5 commands, and a version 4 driver answers the two
commands with code 6. Version 6 arms a recording: a `start recording` on a
`cavalry:udp` channel and stream with a live subscription and no live publication or
image is answered with `operation success` and starts the recording when the stream's
next image arrives, at the image's join position, answering the command a second time
with `recording ready`, or with `error` when that start fails or the armed recording
is dropped with its stream's last subscription; and it reads the position keys of
`spec/udp.md`, version 2, on a publication's channel, refusing them on a subscription's,
a destination's and a replay's and reading past them on a recording's (ADR 0059); every
version 5
encoding is unchanged, so a version 5 client's commands are version 6 commands, and a
version 5 driver answers the arming case with code 20. Version 7 adds `add counter`
and `remove counter`, type ids 9 and 10, their events `counter ready` and
`unavailable counter`, 3848 and 3849, error code 5 and a registry of
the counters clients have added, for a counter whose type `counters.toml` gives a
client (`spec/counters-file.md`, "`counters.toml`"; ADR 0062); every version 6
encoding is unchanged, so a version 6 client's commands are version 7 commands, a
version 6 driver answers the two commands with code 6, and a version 6 client closes
on the first of the two events a version 7 driver sends, as the reserved-id rule
below says. Version 8 adds `sync recording`, the next type id of the second range, 264,
by which a client has the recorder sync what it has written of a recording without
waiting for the recorder's sync once a second (ADR 0069); every version 7 encoding is
unchanged, so a version 7 client's commands are version 8 commands, and a version 7
driver answers the command with code 6. Version 9 reads `ssc` of `spec/udp.md`, version
3, on a publication's channel, by which a live recording connects the publication,
refusing it on a subscription's, a destination's and a replay's and reading past it on
a recording's (ADR 0098); every version 8 encoding is unchanged, so a version 8
client's commands are version 9 commands, and a version 8 driver answers a channel
that names `ssc` with code 1, as a key it does not name. Version 10 reads `term-length`
of `spec/udp.md`, version 4, on a publication's channel, by which the publication's log
has the term length the channel names, refusing it on a subscription's, a
destination's and a replay's and reading past it on a recording's (ADR 0099); every
version 9 encoding is unchanged, so a version 9 client's commands are version 10
commands, and a version 9 driver answers a channel that names `term-length` with code
1, as a key it does not name. Version 11 adds no command, no event and no encoding. It
says when a counter's record that a client writes is given to another owner: when its
writer has stored the release word of `spec/counters-file.md`, version 1, or when the
client is gone, which the driver reads from a lock the client holds on a file of its
own in `clients/` ("The records a client writes"; ADR 0179). A version 10
client does not attach to a version 11 driver, nor a version 11 client to a version 10
driver: each rejects the other's counters file with `version`, before it sends a
command. So this version is the exception to the order of an upgrade that the
versions before it kept, the clients before the driver: a host crosses to version 11
with its driver and every client of that driver stopped together ("The records a
client writes", "Crossing to this version").

## The driver directory

One driver per directory, and the directory is how a client finds a driver. The default
is `/dev/shm/cavalry-<user>` on Linux when `/dev/shm` exists, and `<tmp>/cavalry-<user>`
otherwise, where `<tmp>` is the system's temporary directory (`/tmp` on macOS) and
`<user>` the name of the user running the driver. The directory holds:

| Path | Page | Created |
| --- | --- | --- |
| `pid` | below | when a driver has taken the directory, before its other files |
| `counters` | `spec/counters-file.md` | when the driver starts, first |
| `command-ring` | `spec/command-ring.md` | when the driver starts, after `clients/` |
| `broadcast-buffer` | `spec/broadcast-buffer.md` | when the driver starts, last |
| `publications/<registration id>.logbuffer` | `spec/log-buffer.md` | when a publication is added, named by the publication's registration id; when a replay starts, named by the replay session id |
| `images/<registration id>.logbuffer` | `spec/log-buffer.md`, type 2 | when a setup frame creates an image over UDP (`spec/udp.md`, "The receiver"), named by the image's own registration id, taken from the correlation id counter as a publication's is |
| `clients/` | "The records a client writes" | when the driver starts, empty, after `counters` and before `command-ring` |
| `clients/<client id>.lock` | "The records a client writes" | by a client, through a handle on `clients/`, just before its first command; empty, and locked by that client for as long as it has anything that can store into a counter; the client does not remove it |
| `clients/<client id>.gone` | "The records a client writes" | by the driver, which gives this name to the lock file of a client that closed or was timed out; the driver removes it when it has taken the lock |
| `log-recordings-<member id>` | `spec/cluster.md`, "The log's recordings" | by a cluster member's consensus module, a client of the driver and not the driver, each time the member names a recording of its log, written as `log-recordings-<member id>.tmp` and renamed, each step once the member has found its client's lock file again, and removed at its close only after the same look; the driver neither reads nor writes it, and removes it with the rest when it starts (ADR 0103). The one file of the directory that a client writes by name after its attach: a write, a rename or a removal that lands after its look is the exception "The log's recordings" names (ADR 0186) |

A driver's log directory (`spec/durable-log.md`) is never one that a driver's start
removes. Before it creates or locks anything, in either directory, a starter refuses
with `log-in-driver-directory`, naming both directories, a log directory that is the
driver directory itself, or whose path goes through an entry of the driver directory
whose name is in the table above, `pid` among them, whatever the case of its ASCII
letters (ADR 0191). Each start removes such an entry whole, the log's recordings with
it, or writes its `pid` there; a link of such a name is removed and a directory made
in its place for the log; and a filesystem that ignores case, as macOS's does by
default, makes `Publications` the driver's `publications`. A log directory that is the
driver directory would leave its `catalog` and segment files beside `pid` after a
crash in the log's recovery, and no later start could tell them from a person's files.

The starter follows each path as the filesystem walks it, and makes nothing to do so.
A relative path is read from the current directory. An entry that exists is taken by
the name the filesystem keeps; a link is followed by its target, read from the link's
directory when it is relative, at most 40 links, so that a link whose target is not
there yet is followed too, and a path with more is one the system refuses when the log
opens; a `..` goes to the directory above where the walk stands; and an entry that is
not there is taken by its name. So a relative path, a path through a link, and `.`
and `..` name one place one way. The entries the starter judges are all those of the
driver directory that the walk to the log directory steps into: the one the log lies
under, a link there that leads to the log elsewhere, and one the walk steps out of
again by `..`, since a start that removes it changes where the path leads. One of
them with a name of the table is refused. A log directory whose walk passes through
only other names, such as `log`, a link to a log on another disk among them, is
allowed, and the starter does not count those entries, matched in any case of their
ASCII letters (below).

A driver holds the directory by an exclusive advisory lock of the operating system on
the directory itself, from before it reads or changes anything in it until it stops.
The operating system drops the lock when the driver's process ends, however it ends,
so the lock is never stale, and a driver whose process is stopped or slow still holds
it. A driver that starts creates the directory when it is not there and tries the lock
once, without waiting. When another holds it, a driver is running there or starting
there, and the starter refuses with `driver-active`, naming the directory and the
process id in `pid`; it changes nothing. So of two drivers started at the same moment
exactly one takes the lock, and the other is refused, at any offset between them (ADR
0079).

With the lock taken, and before it writes anything, the starter checks that the
directory is empty or a driver's (ADR 0188, ADR 0191). A directory is a driver's by either of
two marks. A `counters`, `command-ring` or `broadcast-buffer` in it is a regular file
that holds its page's magic where its page's "Header" puts it: every driver of every
version leaves one once it has started, and the directory is a driver's whatever else
is in it. The magic of `counters` is its first eight bytes (`spec/counters-file.md`).
The magic of `command-ring` and of `broadcast-buffer` is the first eight bytes of the
trailer, the file's last 768 and 512 bytes (`spec/command-ring.md` and
`spec/broadcast-buffer.md`, "File"); the first bytes of a ring are its first record.
Or every entry in it is a driver's, and among them is a `pid` that is
a regular file of at most 32 bytes, empty or holding a pid in decimal, or a
`counters`, `command-ring` or `broadcast-buffer` that is a regular file whose magic is
eight zero bytes, read where its page puts it, or that is too short to hold its magic
there, shorter than eight bytes for `counters` and than its trailer for a ring, and
holds only zeros. Those are the states a start that was cut short leaves: `pid` alone,
or beside the names of what it was removing, after a crash before `counters`; a file
still being created, as a `command-ring` that is `not-ready` is; the files of a driver
of an earlier version, with no `pid`; and `publications/`, `images/` and `clients/`
holding what a driver and its clients made there, whole or in part, as a crash in the
removal leaves them.

An entry other than `pid` and those three files is a driver's when it is what a driver
or its clients make by its name. A `log-recordings-<member id>`, or its `.tmp`, is a
regular file. A `publications/`, `images/` or `clients/` is a directory that holds
only regular files of the names the table gives there: `<id>.logbuffer` in
`publications/` and `images/`, and `<client id>.lock` or `<client id>.gone` in
`clients/`, each id an integer of 64 bits in decimal, with no `+`, no zero before its
first other digit, and a `-` only before a number other than 0. A conforming client's
ids are 0 or more, but the driver names a log buffer by the correlation id a command
carries, and a start must still take the directory that a client breaking this page
leaves. The starter reads
the names and types of these entries alone. It opens and follows nothing in them, and
it stops reading at the first entry that is not a driver's. It does not count them.
A client makes its lock file just before its first command, and the driver removes it
once the client has closed or been timed out and the driver has taken its lock ("The
records a client writes"). A client the client registry refused is never registered,
so its file stays until the next start, as does the file of a client killed before
its first command. A log buffer whose removal failed stays too. So no registry bounds
what these directories hold, and a bound would refuse a directory a driver left. A name alone is not a mark, and neither is a `pid`: a
person's directory can hold `images/`, `clients/` or `publications/`, and a `pid` of
another program's, and a table-named entry that holds anything a driver does not make
there is a person's.

The entries that the walk to the starter's own log directory passes through, under
names that are not in the table (above), are not counted at all: a crash after `pid`
and before `counters` has its magic, a span that holds the log's recovery, leaves
them beside `pid`, and an operator may make them before the first start. A directory that is neither empty nor a
driver's is refused with `not-driver-directory`, naming the directory, how many
entries it holds and up to three of their names: first those of the entries that are
not a driver's, which are a name that is not in the table, a `pid` that is not a
regular file of at most 32 bytes holding a pid or nothing, a `counters`,
`command-ring` or `broadcast-buffer` whose magic is neither written nor zero or that
is not a regular file, and any other entry of a name in the table that is not a
driver's, as above; then the rest; each group in order. It says to start the driver on a directory
that is empty or not there yet. The starter lets go of the lock and has written,
removed and created nothing.

`pid` holds the pid of the driver that took the directory, in decimal, and a line
break. With the lock taken, it tells the starter whose the directory was. A pid there
is a driver of this version, which held this lock and has gone, whatever its heartbeat
says: one that was killed leaves a heartbeat that is fresh for the driver timeout, and
the starter does not wait for it. No `pid` is a directory that is new, or a driver of
an earlier version, which holds no lock and is told as it was before this file. The
starter loads the command ring's consumer heartbeat with an acquire load: a heartbeat
fresher than the driver timeout is `driver-active`, and the starter lets go of the
lock and refuses, naming the directory and the ring's creator pid, with nothing
written; a heartbeat of −1 or older than the driver timeout is a dead driver. A
`command-ring` that is missing, or fails a check of its page other than `not-ready`, is
a dead driver's too. A `command-ring` that is `not-ready` is a driver of an earlier
version creating it now: the starter waits up to the driver timeout for the magic,
then treats the file as a dead driver's.

The starter then writes its pid in `pid`, removes every other entry whose name is in
the table above, `log-recordings-<member id>.tmp` among them and `publications/`,
`images/` and `clients/` whole, and creates its files, each with create-new semantics.
So every name a driver or its clients create is gone before the starter creates
anything but `pid`. An entry of any other name is not a driver's, and it stays where
it is. A driver of this version never removes a file whose creator is alive: a creator
that is alive holds the lock. The one file a client creates in the directory, a
cluster member's `log-recordings-<member id>`, is removed with the rest: its member is
a client of the driver that is gone, and writes the file again beside the next. A
driver that stops stores −1 in the consumer heartbeat, lets go of the lock and leaves
the directory in place, so that `doctor` can read the counters of a driver that has
gone; the next driver removes them. A driver of an earlier version that starts in the
directory removes it whole, `pid` with it, as it always did.

A client attaches in this order. It opens a handle on the directory `clients/`. It
opens the command ring writable and loads the consumer heartbeat, which is
`driver-closed` or `driver-timeout` as the ring page says; then the broadcast buffer
read-only, joining at the latest record; then the counters file, read-only and once
more to write. It takes its client id from the ring's correlation id counter, so that
no two clients of one driver share an id. It creates its lock file through the handle
on `clients/`, and takes its lock ("The records a client writes"). Then it sends its
first command. A command ring with no `clients/` beside it is read again, as a file
that is still being created is (below), once the client has opened the broadcast
buffer and the counters file after it: a driver of a version before `clients/` has a
counters file of an earlier version, which is refused with `version` at once, with no
wait (`spec/counters-file.md`). A `clients/` that is there and cannot be
opened, or that is a file or a link and no directory, is refused at once, with its
path.

That order makes everything a client holds one driver's, and its lock file that
driver's client's, with no clock and no name in the reason. A file is made in no
directory that has been removed, though another directory has its name by then. A
driver that starts removes everything the driver before it left, `clients/` with it,
before it creates a file of its own. So when the lock file is made, the directory
that the handle is on was still there: the driver that starts next had created
nothing yet, and the driver whose `clients/` it is had removed everything of the one
before it. Every file the client opened between the handle and the lock file is that
one driver's. A client whose lock file is refused because the directory is gone
gives up what it opened and its id, and attaches again from the beginning. A client
that cannot make or lock its file for another reason does not attach, and says which
file: a client without its lock sends no command. A name that is already there is
not a file of this driver's client, since ids are distinct within a ring: the client
takes its next id, eight in all, and then does not attach. Every mapping a client
makes later is a second handle on one of those it opened then, or a file it opens by
its name and keeps only once it has found its lock file again (below).

A driver that removes `clients/` while a client of the driver before it is making
its file there can find the directory not empty. Such a client makes one file, so
the driver removes the directory once more. A start that still finds it not empty
fails, with an error that says to start the driver again, and has created nothing
but `pid`.

After its attach a client opens three kinds of file by name, each named by the
driver: a publication's log when it reads `publication ready`; an image's log when it
reads `available image`, under `publications/` for a publication or a replay and under
`images/` for an image over UDP; and a cluster member's `log-recordings-<member id>`,
when a service opens the member's committed log. A name is the file of whichever
driver holds the directory when it is opened, and registration ids begin again with
each driver. So a client that is stopped between an event and its open, while its
driver ends, another starts in the directory and gives the same id to another
stream's log, would open that log, and write into it, or read it, as its own (ADR
0186).

So after each such open the client looks up `clients/<client id>.lock` through its
handle on `clients/`, and compares the device and the inode of what it finds with the
lock file it holds. A file of that name is not enough: the next driver's client of the
same id has one. Only when the two are the same file does the client write into what
it opened, read it, or hand it on; it may read a log's header to check it before the
look. An open that failed is followed by the look too. The look rests on the starter's
rule above. A driver that starts removes everything the driver before it left,
`clients/` with it, before it creates a file of its own, and a name removed from a
directory that has been removed never comes back. So while the lock file is found, no
later driver has created anything, and the file opened before the look is a file of
the driver the client attached to. When the lock file is not found, the driver timed
the client out and gave the file its `.gone` name, or a later driver has removed
`clients/`. The client cannot tell which, and in both no driver that runs counts it as
its client: it gives up what it opened and closes with `client-timeout`. The look adds
no file, no field and no version to the directory. A driver that a client attaches to
has `clients/`, and one of an earlier version is refused with `version` (above).

The look proves where a file opened before it was opened. It proves nothing of a step
taken after it. A cluster member's consensus module, a client that writes a file in
the directory by name, writes, renames and removes its file each after a look of its
own, and each step can land after a later driver has started: "The log's
recordings" in `spec/cluster.md` names this exception and what it takes to meet it.

The driver learns of a client from the first command that names its client id. When
a client closes or is timed out, the driver notes it as a client that has gone, and
forgets it when three things hold: it has taken the client's lock, nothing of the
client's is left to free, and it has read the command ring up to where the ring's
producers stood when it took the lock. A ring that the driver found corrupt is read
no more, and the third does not count then. A command that names a client that has
gone is dropped: the driver registers nobody for it and answers nothing, and
`client_protocol.dropped_command` counts it. Such commands are an ordinary thing: a
client that was stopped past its timeout and is continued sends a keepalive before
it reads its `client timeout`, a thread of a client that closes can write one, and
so can a client that ends just after it wrote. A client writes a command before it
lets go of its lock, so every command of a client is in the ring before the driver
can take the lock, and the driver has read them all, and dropped them, before it
forgets the client: no command of a client that the driver noted as gone registers a
client again.

A first command whose client's lock the driver can take is of a client that has
ended since it wrote the command: its process ended, or everything of it was
dropped. The driver registers nobody for it, removes the file, drops the command
and counts it, and notes the client as one that has gone and whose lock is taken, so
that what else it wrote is dropped the same way.

A client that the driver cannot ask about ("The records a client writes") is
forgotten when it goes, so a command that arrives from it afterwards is a new
client's first command. One that went while the driver's list of the clients that
have gone was full still holds its lock, on a file that was never renamed, and is
registered with it. It is the client that acts on `client timeout`: a client that
receives one with its own id closes, since its publications and subscriptions are
gone. A first command that finds the client registry full is answered with error
code 10 and registers nothing.

A client that attaches while the driver is still creating its files waits for them (ADR
0072). The driver creates each of the three files, sizes it and writes its magic last,
so for a few milliseconds a client that has found the command ring can find one of the
three unfinished: missing; empty, created and not yet sized, which its page calls
`too-short`; or `not-ready`. Such a file is a driver creating it now, and the client
reads the directory again from the command ring, every 10 ms, for up to the driver
timeout from its first read, a time it measures on its nano clock ("Liveness and
timeouts"), which never goes back. A
command ring still unfinished then is a dead driver's, as it is to a starting driver,
and the client refuses with `driver-timeout`. So is a finished ring whose heartbeat
has not been stored again since the client first read it: a driver that runs stores
its heartbeat every heartbeat interval, and one that stopped after it made its ring
never does. Another file still unfinished then, beside a heartbeat the driver has
stored meanwhile, is refused with its own check: a driver that runs made its files
before it ran, so the directory is damaged. The wait is for an unfinished file alone.
A directory with no command ring is no driver, a ring that holds −1 is a driver that
closed and a ring whose heartbeat is older than the driver timeout is a dead driver's,
on the first read as on any other, and the client refuses each at once: it cannot tell
a driver about to start there from none.

### Which driver a client works with

A client attaches to a driver only when each of the driver's three files is of the
version the client reads (ADR 0194). There is nothing to negotiate: no command and no
event carries a version. The client reads the three versions as it attaches, in the
order above, before it makes its lock file or sends a command. They are the command
ring's (`spec/command-ring.md`), the broadcast buffer's (`spec/broadcast-buffer.md`)
and the counters file's (`spec/counters-file.md`), each the `i32` at offset 8 of the
file's header, and each compared with the version of its page. A file of another
version is refused with `version`, as that file's page says, and the client does not
attach: it has sent no command and made no file. Each refusal's message gives both
versions. The counters file's also says which of the two programs is the older build,
and says to stop the driver and every client of it and start them from one build, the
driver first. The command ring's and the broadcast buffer's say to upgrade the older
side. Through the C ABI each is `cavalry_init`'s −1, with the thread's error
`CAVALRY_ERR_COMMAND_RING`, `CAVALRY_ERR_BROADCAST` or `CAVALRY_ERR_COUNTERS` and the
message as `cavalry_errmsg` gives it (`spec/c-abi.md`, "Versions and what a reader
rejects"). Every client of `clients/` shows the counters file's refusal in its own
error form in `conformance/`, for a driver of an older build and for a driver of a
newer one.

A generated client reads one number before these: the C ABI's version, when it loads
the library (`spec/c-abi.md`, "Versions and what a reader rejects"). That number is
between the client's package and the library, which holds the client's core, and says
nothing of the driver.

The pairs Cavalry supports are a release's clients and that release's driver: Cavalry
releases them together, from one build. For release 0.1.0, the first, that is one
pair: the clients and the driver of 0.1.0. A client and a driver of two releases are
not supported, even where the three versions agree and the client attaches; a later
release states the pairs it supports in an ADR of its own. To change a host's
release, stop its driver and every client of the driver, and start them from the new
release, the driver first, as version 11 needs ("Crossing to this version").

## Encoding

A command is a command ring record whose type is the command's type id and whose message
is the fields in the command's table, in order, with no gaps; an event is a broadcast
buffer record the same way. Integers are little-endian (`spec/README.md`). A string field
is an i32 length, from 0 to 4096, the string's bytes in UTF-8, and zero bytes to the next
multiple of 4, so that the field after it is 4-byte aligned. A bytes field is encoded
as a string field is and checked as one, and its bytes are opaque. A reader passes over
a string's padding, and a bytes field's, without reading it: padding that is not zero is
not rejected, and the field's value is the same as with zero padding. A writer writes
zero padding, so a message whose padding is not zero decodes to fields that encode to
other bytes (ADR 0189). The message's length is
exactly the length of its fields: a record whose message is shorter is `too-short`, one
whose message is longer is `length`, and a string whose length is below 0, above 4096 or
whose bytes or padding run past the message is `string`.

## Commands

| Type id | Command | Fields |
| --- | --- | --- |
| 1 | add publication | client id, correlation id, stream id, channel |
| 2 | remove publication | client id, correlation id, registration id |
| 3 | add exclusive publication | client id, correlation id, stream id, channel |
| 4 | add subscription | client id, correlation id, stream id, channel |
| 5 | remove subscription | client id, correlation id, registration id |
| 6 | client keepalive | client id, correlation id |
| 7 | add destination | client id, correlation id, registration id, channel |
| 8 | remove destination | client id, correlation id, registration id, channel |
| 9 | add counter | client id, correlation id, counter type id, key, label |
| 10 | remove counter | client id, correlation id, registration id |
| 11 | client close | client id, correlation id |
| 257 (`0x0101`) | start recording | client id, correlation id, stream id, channel |
| 258 (`0x0102`) | stop recording | client id, correlation id, recording id |
| 259 (`0x0103`) | start replay | client id, correlation id, recording id, position, length, replay stream id, replay channel |
| 260 (`0x0104`) | stop replay | client id, correlation id, replay session id |
| 261 (`0x0105`) | truncate recording | client id, correlation id, recording id, position |
| 262 (`0x0106`) | purge segments | client id, correlation id, recording id, new start position |
| 263 (`0x0107`) | purge recording | client id, correlation id, recording id |
| 264 (`0x0108`) | sync recording | client id, correlation id, recording id |

Type ids 1 to 255 (`0x01` to `0xFF`) are the first range: 12 to 255 are reserved,
and a later version takes one with its feature, as version 5 took 7 and 8 and version
7 took 9 and 10. They are not taken in order: the ADR that adds the feature names its
id. Type ids 257 to 511 (`0x0101` to
`0x01FF`) are the second range, taken in order from 257, and 265 to 511 are reserved for
later versions; 256, and 512 and above, lie outside both ranges and are reserved too. The
driver answers any reserved id with an `error` event whose code is 6. Every command
begins with the same 16 bytes:

| Offset | Size | Field | Type | Bound |
| --- | --- | --- | --- | --- |
| 0 | 8 | client id | i64 | 0 or more: the id the client took from the correlation id counter |
| 8 | 8 | correlation id | i64 | 0 or more: the id the client took from the correlation id counter for this command; the event that answers it names it, and an armed `start recording` alone is answered twice ("Commands") |

Then, by command:

| Command | Offset | Size | Field | Type | Bound |
| --- | --- | --- | --- | --- | --- |
| add publication, add exclusive publication, add subscription, start recording | 16 | 4 | stream id | i32 | any |
| add publication, add exclusive publication, add subscription, start recording | 20 | 4 + n + pad | channel | string | `cavalry:ipc`, or a `cavalry:udp` channel as `spec/udp.md`, "The channel URI", says; any other string is answered with error code 1, a host that does not resolve with code 9 |
| remove publication, remove subscription | 16 | 8 | registration id | i64 | 0 or more: the correlation id of the add command that registered it |
| add destination, remove destination | 16 | 8 | registration id | i64 | 0 or more: the client's registration of the publication, the correlation id of its add publication or add exclusive publication command |
| add counter | 16 | 4 | counter type id | i32 | the `id` of a counter to which `counters.toml` gives the scope `client`; any other is answered with error code 11 |
| add counter | 20 | 4 + n + pad | key | bytes | 0 to 112 bytes, opaque: what the counter's `doc` in `counters.toml` says its key is; a longer one is `counter` ("What the driver rejects") |
| add counter | after key | 4 + n + pad | label | string | 0 to 124 bytes of UTF-8: the counter's name in `counters.toml`, a space and the key's text, as `spec/counters-file.md` says of an instance counter's; a longer one, or one that is not UTF-8, is `counter` |
| remove counter | 16 | 8 | registration id | i64 | 0 or more: the client's registration of the counter, the correlation id of its add counter command |
| add destination, remove destination | 24 | 4 + n + pad | channel | string | the destination: `cavalry:udp?endpoint=<host>:<port>` and nothing else (`spec/udp.md`, "The channel URI"); `cavalry:ipc`, a control channel, one naming `interface`, `fc` or a position key, an endpoint the control address cannot send to (add destination) or any other string is answered with error code 1, a host that does not resolve with code 9 |
| stop recording | 16 | 8 | recording id | i64 | 0 or more: the recording id that `recording ready` carried |
| sync recording | 16 | 8 | recording id | i64 | 0 or more: the recording id that `recording ready` carried |
| start replay | 16 | 8 | recording id | i64 | 0 or more: a recording id that `recording ready` carried |
| start replay | 24 | 8 | position | i64 | −1 for the recording's retained position, its start position until a purge moves it; else a multiple of 32 from the retained position to the extent |
| start replay | 32 | 8 | length | i64 | −1 for everything up to the recording's extent when the replay starts; 0 or more bytes, a frame that begins within them played whole; 2^63 − 1 to follow a live recording until it stops |
| start replay | 40 | 4 | replay stream id | i32 | any: the stream the replay's publication is on |
| start replay | 44 | 4 + n + pad | replay channel | string | `cavalry:ipc`, or a `cavalry:udp` channel; any other string is answered with error code 1, a host that does not resolve with code 9 |
| stop replay | 16 | 8 | replay session id | i64 | 0 or more: the replay session id that `replay ready` carried |
| truncate recording | 16 | 8 | recording id | i64 | 0 or more: a recording id that `recording ready` carried |
| truncate recording | 24 | 8 | position | i64 | a multiple of 32 from the recording's retained position to its stop position, at which a frame begins or which is the stop position |
| purge segments | 16 | 8 | recording id | i64 | 0 or more: a recording id that `recording ready` carried |
| purge segments | 24 | 8 | new start position | i64 | a segment base of the recording above its retained position and at most its stop position |
| purge recording | 16 | 8 | recording id | i64 | 0 or more: a recording id that `recording ready` carried |

A recording's *extent* is the bytes a replay may read: its stop position once it is
stopped, and its synced position, `recording.synced_position`, while it is live, since a
replay plays no byte a restart would not find (CLAUDE.md, invariant 1). By
convention, −1 is `NULL_POSITION` and `NULL_LENGTH`, and 2^63 − 1 is the largest `i64`
(ADR 0030).

What the driver does with each, after the checks of "What the driver rejects":

- **add publication.** If a concurrent publication with the same stream id and channel is
  live on this driver, the command joins it: the client's registration is the command's
  correlation id, and the publication, its registration id, session id, log and counters
  are the shared ones, so `publication ready` carries a registration id that differs
  from its correlation id. Otherwise the driver picks a session id, creates the log in
  `publications/` as `spec/log-buffer.md` says, type 0, with the sizes of "Sizes",
  allocates its `publication.position` and `publication.limit` counters
  (`counters.toml`), and registers the publication under the command's correlation id,
  which is then its registration id and names its log. It answers with `publication
  ready`, then sends `available image` to every subscription whose stream id and
  channel match, as under add subscription. On a `cavalry:udp` channel the driver first
  resolves the endpoint and, for the first publication on that resolved channel, opens
  its send endpoint, one socket, whose `channel.status` counter the event names as its
  channel status indicator id; the log has the UDP sizes of "Sizes", with the term
  length its channel names when it names one (`spec/udp.md`, version 4; ADR 0099), and
  an add that would join a live publication whose term length is not its own is error
  code 1 with the reason `term-length`; the publication is
  connected by the first status message and not before, or, on a channel that names
  `ssc=true`, by a live recording of it, and the sender puts the stream
  on the wire (`spec/udp.md`, "The sender"). On a control channel the send endpoint's
  socket is bound to the control address and the stream goes to the endpoint's
  destinations, none until a client adds one with `add destination`; the publication's
  flow control strategy is its channel's `fc`, `max` when it names none, and an add
  that would join a live publication under a different `fc` is error code 1 with the
  reason `fc`. A channel that names `ssc=true` (`spec/udp.md`, version 3; ADR 0098)
  has its publication connected by a live recording of it as well as by a receiver,
  with a `sender.bytes_unsent` counter of its own beside its `sender.position`, keyed
  and labelled as that is, and an add that would join a live publication under another `ssc`, `true` against
  `false` or against a channel that names none, is error code 1 with the reason `ssc`.
  A channel that names the position keys of `spec/udp.md`, version 2,
  `init-term-id`, `term-id` and `term-offset`, has its log created at the position they
  name with `init-term-id` as its initial term id, as a replay's log is created at a
  position (`spec/log-buffer.md`, "The driver"; ADR 0059), and an add that would join a
  live publication whose position keys differ from its own, or that names them where
  the live one named none or the reverse, is error code 1 with the reason `position`.
  A registry at capacity, a counters file
  with no free record, or the sender's request queue with no room for the endpoint and
  the publication, or with a remove still waiting for room (ADR 0041), is error code
  10; a log that cannot be created or sized is error code 12; a socket that cannot be
  opened, bound or connected is code 4; a host that does not resolve is code 9. An add
  on a control channel whose control address a receive endpoint on the driver holds,
  that endpoint's last subscription removed and the endpoint not yet closed, waits
  with nothing registered and no event sent until the receiver has closed it, and then
  runs as if it had just arrived, as an `add subscription` waits for a closing
  endpoint: it holds a slot of the publications registry, goes with a client that
  closes or times out first, and is counted in `publication.add_deferred`, those
  waiting now in `publication.add_deferred_waiting`; it runs, with the adds of either
  kind held behind the same endpoint, in the order they arrived; one still
  waiting once the closing endpoint wait has passed is code 4, counted in
  `publication.add_deferred_timed_out`, with nothing registered. While a subscription
  is still on that endpoint the add is code 4 at once, its message naming the
  subscription's channel (`spec/udp.md`, "The receiver"; ADR 0154).
- **add exclusive publication.** As add publication, with a new session and a log of
  type 1 every time, never shared; the answer is `exclusive publication ready`.
- **remove publication.** The command names the client's registration, the correlation
  id of its add command. The driver removes it and answers `operation success`; once the
  last registration sharing the publication is removed, it stores the end of stream
  position and lingers as `spec/log-buffer.md`, "Closing" says, over UDP as
  `spec/udp.md`, "The sender" says, and a send endpoint closes when its last
  publication's linger ends. A registration the
  driver does not know, or that belongs to another client, is error code 3.
- **add destination.** The command names the client's registration of a publication
  and a destination channel. The driver resolves the destination's endpoint once, as
  it resolves every channel's host, to the first address of the control address's
  family, IPv4 or IPv6, that the resolver returns, and adds it to the publication's
  send endpoint, whose every publication then sends to it (`spec/udp.md`, "The
  sender"); it answers `operation success` once it has queued the change for the
  sender, which takes its requests in the order they were queued, at most the sender
  requests per cycle of `spec/udp.md`, "Values", at the start of each duty cycle, and
  none while its replies wait for room, so that the change takes effect at the start
  of the cycle that takes it, the next cycle only when nothing waits ahead of it, and
  until then nothing the endpoint sends reaches the destination; the answer does not
  wait for the sender (ADR 0057). A destination is its endpoint as the add
  writes it, the host compared byte for byte and the port by value: one the endpoint
  already has is added again by nothing and answered the same, so that a client that
  retries after a response timeout is not refused, and two writings of one address
  are two destinations. A registration the driver does not know, or that belongs to
  another client, is error code 3; a publication whose channel names no control
  address, a `cavalry:ipc` publication among them, is code 1 with the reason
  `control` and a message saying what to add to the channel; a destination channel
  that is `cavalry:ipc` or a control channel, one that names `interface`, `fc`, `ssc`,
  `term-length` or a position key, or
  whose endpoint has no address of the
  control address's family, an address of the other family written in the channel
  among them, or is not a loopback address beside a loopback control address, is code
  1 with the reason `destination` and a message naming the destination, the control
  address and what to change; a host that resolves to no address at all is code 9; a
  65th destination on the endpoint is code
  10 and adds one to `driver.registry_full` ("Sizes"); the sender's request queue with
  no room for the destination, or with a request still waiting for room, is code 10 as
  it is for an `add publication`.
- **remove destination.** The same fields. The driver removes from the publication's
  send endpoint the destination whose endpoint, as its add wrote it, is the one this
  command writes, and resolves nothing, so that a name whose address changed after the
  add removes the address the add resolved; it answers `operation success` once it
  has queued the change for the sender, as an add does, so that the change takes
  effect at the start of the cycle that takes it, the next cycle only when nothing
  waits ahead of it in the sender's queue, and until then everything the endpoint
  sends, data, retransmissions, setup frames and heartbeats, still reaches the
  removed destination (ADR 0057). A
  destination the endpoint does not have is removed by nothing and answered the same,
  as `stop recording` of a stopped recording is. The codes are `add destination`'s,
  but code 9, the refusal of an endpoint the control address cannot send to and a
  full table, which a remove that resolves nothing and adds nothing never meets.
- **add counter.** The command names a counter type id, a key and a label. The type id
  is the `id` of a counter to which `counters.toml` gives the scope `client`
  (`spec/counters-file.md`, "`counters.toml`"); any other id, one of the driver's own
  static or instance counters among them, is error code 11, with a message that names
  the id and the page that lists the counters a client adds. The driver registers the
  counter under the command's correlation id, its registration id; allocates a record
  of the counters file as that page says, with the type id, the key's bytes followed by
  zero bytes to the record's 112, and the label; and answers `counter ready` with the
  counter id. From then on the client that added the counter is its owner and the one
  writer of its value, with the stores `spec/counters-file.md`, "Value slot", gives an
  owner, and the driver never writes it. The driver compares the counter with none it
  holds: two commands with one type id and one key register two counters. The client
  counters registry at capacity is code 10 and adds one to `driver.registry_full`
  ("Sizes"); a counters file with no free record is code 10 too, and adds one to
  `driver.registry_full`, as it does for every command that needs a counter, and to
  `counters.allocation_failed`. Either registers nothing (ADR 0062).
- **remove counter.** The command names the client's registration of a counter. The
  driver forgets the registration, answers `operation success`, sends `unavailable
  counter` with the registration id and the counter id, and frees the record, which
  is not allocated again before the counter reuse timeout has passed ("Liveness and
  timeouts"; `spec/counters-file.md`, "Metadata record"). The owner stores no value
  after it sends the command, and a client that reads another client's counter stops
  at the `unavailable counter` that names it. A registration the driver does not
  know, or that belongs to another client, is error code 5.
- **add subscription.** The driver registers the subscription under the command's
  correlation id and answers `subscription ready`. Then, for every live publication whose
  stream id and channel match, now and whenever one is added later, it allocates a
  `subscription.position` counter for the client, owned by the client (ADR 0013), with
  the publication's producer position as its value, and sends `available image`: the
  subscription joins the stream at the producer's position. On a `cavalry:udp` channel
  the driver resolves the endpoint and, for the first subscription on that resolved
  channel, binds its receive endpoint, one socket, whose `channel.status` counter the
  event names; an image is created when a setup frame for the stream arrives, with a
  registration id of its own, and `available image` then carries that id, the image's
  log under `images/` and the sender's address as the source identity (`spec/udp.md`,
  "The receiver"). A channel that names `control`, `control-mode`, `fc`, `ssc`,
  `term-length` or a position key is error code 1 with the reason `subscription`: this
  version receives on no control address, reads no `fc` and no `ssc` on a
  subscription, and gives an image its sender's term length (`spec/udp.md`, "The
  channel URI"). A registry
  at capacity, a counters file with no free record, or the
  receiver's request queue with no room for the endpoint and the subscription, or with
  a request still waiting for room (ADR 0042), is error code 10, as it is for an `add
  publication`; a socket that cannot be opened or bound is code 4; a host that does
  not resolve is code 9. An add on a `cavalry:udp` channel whose previous receive
  endpoint has lost its last subscription and has not yet closed, its images still
  being retired or its socket still with the receiver, waits with nothing
  registered and no event sent until the receiver has closed it, one receiver cycle
  while the receiver keeps up, and then runs as if it had just arrived, the first such
  add binding the endpoint again; waiting adds hold slots of the subscriptions
  registry, run in the order they arrived, and go with a client that closes or times
  out first. An add still waiting once the closing endpoint wait of "Liveness and
  timeouts" has passed since the driver read it is code 4, the bind it would have
  made, with nothing registered, and the close that comes later runs nothing for it
  (ADR 0049; ADR 0068 for an endpoint whose images are still being retired). An add
  whose endpoint a send endpoint on the driver holds as its control address, every
  publication on it closed, waits in the same way and under the same bound: the driver
  ends those publications' linger, counted in `subscription.lingers_ended`, and the add
  runs once the sender has dropped the socket. While a publication on it is open the
  add is code 4 at once, its message naming that publication's channel, and a
  publication that opens there while the add waits makes it code 4 then (`spec/udp.md`,
  "The sender", "The receiver"; ADR 0153).
- **remove subscription.** The driver removes the subscription and every image it has,
  frees their position counters, and answers `operation success`; an image over UDP
  shared with other subscriptions on the endpoint and stream goes on with them, one the
  subscription held alone is retired as `spec/udp.md`, "The receiver", step 5 says, and
  a receive endpoint left with no subscription and no image closes; no `unavailable image`
  is sent for a subscription its client removed. An unknown registration id, or one that
  belongs to another client, is error code 2.
- **client keepalive.** The driver refreshes the client's liveness. No answer.
- **client close.** The driver removes the client's publications, subscriptions and
  counters as if each had been removed, a counter with its `unavailable counter` and
  without an `operation success`, and forgets the client. No answer.
- **start recording.** A position key on the channel takes no part, as its `fc`, its
  `ssc` and its `term-length` take none: the command matches a stream by its resolved channel, so a
  client records the publication it created at a position under the channel it holds
  (ADR 0059). A recording of a `cavalry:udp` publication whose own channel names
  `ssc=true` connects that publication while it is live, from `recording ready` until
  its stop is asked (`spec/udp.md`, "The sender"; ADR 0098). The driver finds the live publications whose stream id and channel
  match, those that it has not closed, whether an end of stream position is stored for the
  closed ones or not (`spec/log-buffer.md`, "Checks"; ADR 0235), and takes the one with the
  lowest registration id that is not yet being recorded, so that a second command records
  the next one. None live: error code 20. Every one being recorded, or its recording
  starting: error code 22, and the message names the recording id once the recorder has
  given it. The recordings registry at capacity, or the recorder's request queue full or
  holding requests that are still waiting for room in it: code 10, adding one to
  `driver.registry_full`. Otherwise the recording starts at the publication's producer
  position, loaded afresh as a join loads it (ADR 0022): from this command on the
  publication's limit and cleaning respect that position (`spec/log-buffer.md`, "The
  driver"), and the driver asks its recorder for a catalog slot. The recorder takes the
  slot and creates the time index and the first segment file as `spec/durable-log.md`,
  "The driver" says; the driver then allocates the recording's `recording.position` and
  `recording.synced_position` counters (`counters.toml`), keyed by the recording id and
  set to the start position, adds one to `recording.started`, and answers `recording
  ready` with the recording id, the session id and the two counter ids, within the
  client's response timeout. The catalog's slots used up is code 10 and adds one to
  `recording.catalog_full`; a time index or segment file that cannot be created is code 12
  and adds one to `recording.start_failed`; either frees the publication's limit from the
  recording. A counters file with no free record for the two counters, once the recorder
  has taken the slot, is code 10 and adds one to `driver.registry_full`. The slot is taken
  and the recorder is already writing, so the driver stops the recording as a `stop
  recording` would, at the position written, and the limit and the cleaning respect the
  start position until that stop is done. The stop adds one to `recording.stopped` and is
  announced to every client with `recording stopped`, for an id the starting client was
  never given; the catalog keeps the stopped recording. A recording belongs to the driver,
  not to the client that started it: it outlives that client, and any client may stop it.
  On a `cavalry:udp` channel the logs that match are the live publications sending on
  the resolved channel and the images received on it with the stream id, and the rule
  and the codes are the same across both: one recording per command, the lowest
  registration id not yet being recorded, code 20 when there is neither a publication,
  an image nor a subscription, code 22 when every one is being recorded; a recording of
  an image starts at the image's rebuild position when the command is handled and stops
  when the image is retired (`spec/udp.md`, "The receiver", step 5; ADR 0042). When the
  stream has no live publication and no image but a live subscription on the resolved
  channel and stream, the command *arms* the recording: the driver answers `operation
  success` at once, counted in `recording.armed`, and holds one armed recording per
  receive endpoint and stream, at most one for each endpoint and stream a live
  subscription holds, so that the subscriptions registry bounds them; when the next
  image of that stream arrives on the endpoint it starts the recording at the image's
  initial position, its join position, before `available image` is sent, so that every
  frame the image holds is in the recording, with the steps a start on a live image
  has, and sends `recording ready` to the arming client with the arming command's
  correlation id, counted in `recording.armed_started`. A start that fails then, the
  recordings registry, the recorder's queue, the catalog or the counters file at
  capacity, code 10, or files that cannot be created, code 12, each counted as a live
  start's failure is, sends `error` with the arming command's correlation id and that
  code, announces the image all the same and frees its limit from the recording,
  counted in `recording.armed_failed`. A second `start recording` on the stream while
  one is armed is code 22 with a message saying the recording is armed. An armed
  recording is dropped, counted in `recording.armed_dropped` and answered with `error`
  code 20 under the arming command's correlation id, when the last subscription on its
  stream and endpoint goes, by `remove subscription`, `client close` or `client
  timeout`, the endpoint's close among those cases, since no image is created for a
  stream no subscription on the endpoint wants (`spec/udp.md`, "The receiver"). An
  armed `start recording` is so the one command answered twice, its second answer
  exactly one event, `recording ready` or `error`, so that the arming client learns
  every outcome, and `recording.armed` is `recording.armed_started`,
  `recording.armed_dropped` and `recording.armed_failed` together with the recordings
  still armed or starting (ADR 0059).
- **stop recording.** The driver hands the command to its recorder. The recorder first
  writes what is committed of the stream at the recording's position, block after
  block, until it finds no committed frame there, has written four blocks or 1 MiB,
  meets a frame that fails its check, or a write fails; a block ends at its term's end,
  and a padding frame is a block of its own (ADR 0084). A recorder reads at the
  position of a publisher that does not pause once in 50 µs, and a stop does not leave
  unwritten what was committed since. The driver
  stops the recording at the position
  the recorder has then written and answers `operation success` once the catalog's stop
  fields are written and
  synced (`spec/durable-log.md`, "The driver"); then every client gets `recording
  stopped`. A stop whose own writes or syncs fail is answered with `operation success`
  all the same, once the failure is counted: the recording is stopped, and the
  `recording stopped` that follows carries the position last synced, as the paragraph
  on the driver's own stops below says (ADR 0064). A recording id below 0, or at or
  past the next recording id, the number of
  slots the catalog holds, is error code 21; one below the next id that no live recording
  holds is already stopped, and the answer is `operation success` with nothing written,
  since a recording id is never reused.
- **sync recording.** The driver hands the command to its recorder through the request
  queue that carries a recording's start and stop. When the recorder takes the request,
  it first writes what is committed of the stream at the recording's position, as for a
  `stop recording` and with the same bound (ADR 0084); then
  it syncs what it has written of the recording, the segment file and the time index,
  stores the position in `recording.synced_position`, and the driver answers
  `operation success`; when nothing written is unsynced it makes no sync and the
  answer is the same. The recorder's own sync is next due a second after this one. For
  a live recording the answer means that everything the recorder had written when it
  synced is covered by a sync that returned success, and that includes every frame
  that was committed when it took the request and that it reached within its four
  blocks and 1 MiB. It does not mean that
  everything the client published before the command is covered: a frame claimed and
  not yet committed ends the recorder's scan, and so does the bound for a recorder
  that was further behind. A client that needs a position reads
  `recording.synced_position`, and sends the command again while that is behind; one
  sync covers everything written since the last. A recording id below 0, or at or past
  the next recording id, is error code 21. One below the next id that no live recording
  holds has stopped, as has one the recorder stopped by itself before it took the
  request: the answer is `operation success` with nothing done, and it means only that
  nothing is left to sync, since what a stopped recording holds is what its `recording
  stopped` said. The recorder's request queue full, or holding requests that are still
  waiting for room in it, is error code 10, adding one to `driver.registry_full`, and
  the client sends the command again. A sync that fails is error code 12, and the
  recording is given up as the paragraph on the driver's own stops below says of a
  recording one of whose syncs failed: `recording stopped` follows with the position
  last synced. A command for a recording one of whose syncs has already failed, and
  which the recorder has not yet given up, is answered with error code 12 and no sync
  is made, since a sync is not asked a second time about bytes a sync has failed on
  (ADR 0065, ADR 0069).
- **start replay.** A replay channel that names a position key is error code 1 with
  the reason `position`, before its host is resolved and the replay is registered, so
  that one with a key and a host that does not resolve is code 1 and not 9, since the
  replay's publication is created at the replay's position under its recording's
  initial term id (ADR 0059). One that names `ssc` is error code 1 with the reason
  `ssc`, at the same point, since a replay moves only while a receiver answers and a
  recording of the replay's publication must not move it (ADR 0098), and one that names
  `term-length` is error code 1 with the reason `term-length`, since a replay's
  publication keeps its recording's term length (ADR 0099); a channel that names more
  than one of the three is refused for the first of them in this order, a position
  key, `ssc`, `term-length`, the order in which this protocol came to read them. A replay channel that is neither `cavalry:ipc` nor a `cavalry:udp`
  channel this version accepts is error code 1; a `cavalry:udp` replay channel's host is
  resolved once as the command is handled, as every command's is (`spec/udp.md`, "The
  channel URI"; ADR 0043), code 9 when it does not resolve; a length below
  −1 is code 7; the replays registry at capacity, the replay publications at their
  bound (the publications of every replay, live or lingering after its end, with the
  replays still starting; "Sizes"), or the replayer's request queue full or holding
  requests that are still waiting for room in it, is code 10, adding one to
  `driver.registry_full`. Otherwise the driver registers the replay under the command's
  correlation id, which is its *replay session id*, and asks its replayer to read the
  recording's catalog slot: a recording id the catalog does not hold as a valid
  recording, state 1, is code 21; a recording a retention command is working on is code
  24, since its slot's stop reads −1 while a truncate cuts; a position of −1 is the
  recording's *retained position*, its start position until a `purge segments` moves it
  (`spec/durable-log.md`, "Descriptor"; ADR 0031), and a position that is not a
  multiple of 32, below the retained position or above the extent is code 23, position
  out of range, the message naming both; a segment file the replayer cannot open at the
  position is code 12. Each of the four, 21, 24, 23 and 12, adds one to
  `replay.start_failed`. The
  replay's *end position* is the position plus the length: the extent when the replay
  starts for a length of −1, and 2^63 − 1 for a length of 2^63 − 1 or a sum past it.
  A replay of a stopped recording whose position is its end position or the extent has
  nothing to play: the replayer opens no segment file for it, since the recorder keeps
  none for a recording that stopped at its start (`spec/durable-log.md`, "The driver"),
  and the replay is answered `replay ready` as any replay is and ends with reason 0 at
  that position on the replayer's first visit once its publication exists.
  The replay plays the recording's frames from the position up to the earlier of its end
  position and the recording's stop position, so a length past a live recording's
  extent, 2^63 − 1 among them, plays bytes as they are synced and ends when the
  recording stops; a length within the extent ends at the end position, and since
  frames are played whole, a frame that begins before the end position is played to its
  end and the replay ends at the first frame boundary at or after the end position, so
  that the position `replay stopped` carries is a multiple of 32 as every position is.
  The driver
  then creates the replay's *publication*: a log in `publications/<replay session
  id>.logbuffer` of the recording's term length, MTU length and initial term id, type 1
  (exclusive), with a new session id and the replay stream id, created at the replay's
  start position (`spec/log-buffer.md`, "Metadata page") so that the first frame lands
  at its recorded term offset and a position in the replay is the position in the
  recording; allocates its `publication.position` and `publication.limit` counters,
  keyed by the replay session id, the session id and the stream id as a publication's
  are, and `replay.position`, keyed by the replay session id; answers `replay ready`;
  and sends `available image` to every subscription whose stream id and channel match,
  now and whenever one is added while the replay lives, with the subscriber's position
  counter at the publication's producer position as for any publication: the start
  position for a subscription that was there first, and where the replay has reached
  for one added later, which joins there and sees nothing before it. A log
  that cannot be created or sized is code 12, adding one to `driver.log_create_failed`;
  a counters file with no free record is code 10, adding one to `driver.registry_full`;
  either leaves nothing of the replay behind. Over a `cavalry:udp` replay channel the
  publication is put on the wire by the sender as a client's `cavalry:udp` publication
  is (`spec/udp.md`, "The sender"; ADR 0043): the driver opens the resolved channel's
  send endpoint when no publication sends on it or shares the open one, allocates the
  publication's `sender.position` and `sender.limit` beside its two, labelled as a
  publication's with the endpoint's registration id last, hands the sender the
  endpoint's socket when new and the publication with a reader at the replay's start
  position, and keeps the publication's limit at the sender position plus the
  publication window while the publication is connected and at the sender position
  otherwise, so that the replay goes no faster than the receivers' window and does not
  move until the publication is connected, a recording of the replay's own publication
  counted as `spec/udp.md`, "The sender", counts one of any publication (ADR 0097); no `available image` goes to any
  subscription on this driver for the replay stream, since the image is the receiving
  driver's, created from the sender's setup frame, and a `cavalry:udp` subscription on
  this driver on the same resolved channel gets its image from the receiver when that
  setup frame arrives at its endpoint, as it does for a client's `cavalry:udp`
  publication under add publication. The send endpoints registry at capacity, or the sender's request queue
  with no room for the endpoint and the publication or holding a request still waiting
  for room, is code 10, adding one to `driver.registry_full`; a socket that cannot be
  opened, bound or connected is code 4; each leaves nothing of the replay behind. The
  replay publication is the driver's:
  no client holds a registration of it, `remove publication` cannot name it, and the
  driver's duties on it are a publication's (`spec/log-buffer.md`, "The driver"), and
  so is every other command's view of it: `start recording` on the replay stream records
  it as any publication, from the position the replay has reached, into a recording
  whose positions are the recording's played, since the log carries its initial term id.
  Its limit is the publication window past the slowest subscriber's position over
  `cavalry:ipc`, and past the sender position over `cavalry:udp` while the publication
  is connected (`spec/udp.md`, "The sender"), and the replay goes no faster; with no
  subscriber, or the publication not connected, the limit is the position reached, and
  the replay does not move. Over `cavalry:udp` nothing tells the receiving program which
  image is the replay's or where the replay began: `replay ready` has both, the session id
  and the start position, and answers the client that asked, which passes them on. Two
  replays to one endpoint and stream id are two images there. An image begins at the
  sender position that its setup frame names, as any publication's does. So a
  receiver that comes late, or starts again while the replay runs, gets an image that
  begins after the start position. What lies before it is not sent to that image, and no
  event or counter says so: the receiving program sees it by its image's first position
  (ADR 0230). A start adds one to `replay.started`.
- **stop replay.** A replay session id a live replay holds: the driver stops the replay
  at the position reached, answers `operation success` once the replayer has written
  its last frame, and sends `replay stopped` with reason 1 to every client; a second
  stop while one is on its way is answered with `operation success` at once. A replay
  session id no live replay holds is already stopped, and the answer is `operation
  success` with nothing done, since a correlation id is never reused. Any client may
  stop any replay.
- **truncate recording.** The recording keeps its
  bytes before the position and loses the rest. The checks, in order: a recording id
  below 0 or at or past the next recording id is code 21; a recording that is live or
  stopping, that a replay starting or live is reading, or that one of the three
  retention commands is working on is code 24, `recording busy`, the message saying
  which and what to do; the commands in progress at their capacity ("Sizes"), or the
  replayer's request queue full or holding requests still waiting for room, is code 10,
  adding one to `driver.registry_full`. The driver then enters the command in the
  registry of commands in progress and the replayer reads the slot: a state other than
  1 is code 21; a position that is not a multiple of 32, below the retained position or
  above the stop position is code 23, the message naming both; a position below the
  stop at which no frame begins, the frame header there failing the `frame` check or
  reading a length of 0, is code 23 with "no frame begins at the position"; a segment
  file the replayer cannot open or read is code 12. Each refusal before the first
  catalog write writes nothing. Otherwise the cut runs in `spec/durable-log.md`, "The
  driver"'s three steps: the stop fields written as −1 and −1, the files past the
  position removed from the highest base down one per duty cycle and the segment that
  holds the position cut and extended, the index truncated to the entries at or before
  the position, and the stop written as recovery would rebuild it; `operation success`
  then answers, and `recording.truncated` adds one. A file the driver could not remove,
  cut or extend is code 12 after the catalog write, adding one to
  `recording.retention_failed`; the driver then runs recovery's rule for the slot at
  once, so that the slot and the files agree before the error is answered, and the
  message names the file and what the recording holds now. A catalog write of the
  command's that fails is code 12 the same way, with the same repair, so a failed last
  write of a truncate never leaves the slot reading live over files already cut.
- **purge segments.** The recording's segment files
  whose bytes lie wholly before the new start position go, and the position becomes the
  recording's retained position. The same first checks as truncate recording; then a
  new start position that is not a segment base of the recording, at or below the
  retained position or above the stop position is code 23, the message naming the
  bounds. The driver writes the retained position under its checksum, migrating a slot
  in version 0's form first (`spec/durable-log.md`, "The driver"), then removes the
  segment files before it, one per duty cycle, and answers `operation success`;
  `recording.segments_purged` adds one per file removed. The time index keeps its
  entries, so an instant before the purge resolves as before and `start replay` refuses
  the position it resolves to with code 23, naming the retained position. A file the
  driver could not remove is code 12 as for a truncate.
- **purge recording.** The delete `spec/durable-log.md`
  reserved as state 3. The same first checks as truncate recording, and a recording a
  live replay reads is code 24. The driver writes the state, 3, then removes the segment
  files and the time index, one per duty cycle, and answers `operation success`;
  `recording.deleted` adds one. The slot stays, so the id never names another
  recording, and a `start replay` of it is code 21 as of any slot whose state is not 1.
  A file the driver could not remove is code 12 as for a truncate, and the slot's files
  are removed again at the next start, as `spec/durable-log.md`, "The driver", says of
  state 3.

The commands in progress are a registry ("Sizes"): a command leaves it when its answer
is sent. While a command is in it, the other two commands and `start replay` on its
recording are code 24, and `stop recording` finds no live recording and answers
`operation success` as today. The checks that need the disk run on the replayer before
the first catalog write; the catalog is written through the recorder, one slot and a
sync, as a stop is; the file work runs on the replayer; the conductor never touches the
disk (ADR 0030, ADR 0031).

The disk work of a replay is a third driver thread, the *replayer*, fed and answered
through bounded queues as the recorder is: the conductor never touches the disk, and the
recorder's writes never wait behind a replay's reads (ADR 0030). While it holds a replay
the replayer idles with the conductor's idle strategy; while it holds none it parks, for
at most a second at a time, until the conductor hands it a request and unparks it, so a
replayer with nothing to play wakes no CPU. On each duty cycle the replayer visits every
live replay: it reads the next block of the recording from its segment file, from the
replay's position up to the nearest of the recording's extent, the end of the position's
term, the end of the segment file, the publication's limit plus one MTU length, its end
position plus one MTU length and 1048576 bytes on, and writes the block's frames into
the replay log at their recorded term offsets, whole frames in order, each begun below the end position and the
publication's limit, each checked as `spec/frame.md` and `spec/durable-log.md`,
"Segment files", say before it is written, and each as recorded
but for the session id and the stream id, which are the replay publication's: a padding
frame is written as padding, a data frame's body before its header's first eight bytes,
which go in with a release store as a commit's do, so that a subscriber's poll sees whole
frames in order, and the tail is stored after each frame with a release store, as an
exclusive publisher stores it. A frame that would start at or past the publication's
limit waits for the limit to move, and one that would start at or past the replay's end
position ends the replay; a term that is full is rotated as a publisher rotates it. After each block the replayer stores `replay.position` with a release store. A frame
that fails a check stops the replay with reason 3, adding one to
`log_buffer.rejected_frame`; a segment file that cannot be read stops it with reason 3.
A replay of a live recording reads up to the synced position and waits for it to move.
When the recorder reports the recording's stop, the conductor hands the replayer the
stop position, and every replay of the recording that still followed its synced
counter takes it as its final extent in the replayer's next duty cycle, so that the
replay ends at the stop position, reason 0, without trusting the counter past the stop,
since the conductor frees that counter at the stop and another may hold its record
after the counter reuse timeout; the replayer also reads the recording's catalog slot
again once per second and whenever a frame length of 0 is found below the extent, so
that a stop the hand-off missed ends the replay within a second.

A replay ends by itself when its position reaches or passes its end position, or
reaches the recording's stop position, which a replay that starts there, with nothing
to play, does on the replayer's first visit: the driver stores the end of stream position on the replay log, as it
does for a closed publication, and sends `replay stopped` with reason 0; the images go
as a closed publication's do, once every subscriber has reached the end of stream
position or the linger has passed, and then the log. `stop replay` ends a replay at the
position reached, with reason 1. A replay whose publication has had no subscriber for
the replay connect timeout, from its start or from the moment its last subscriber went,
ends with reason 2; over `cavalry:udp` the replay has a subscriber while its
publication is connected as `spec/udp.md`, "The sender", says, from the first status
message without the send-setup flag until the connection timeout passes without one,
so that a replay nobody answers ends after the replay connect timeout from its start,
and one whose receiver went ends after the connection timeout and then the replay
connect timeout; and the publication's close goes to the sender, which lingers it as it
lingers any publication (`spec/udp.md`, "The sender"; ADR 0043). Every end adds one to
`replay.stopped`, and reasons 0, 2 and 3 add one to `replay.ended`,
`replay.not_connected` and `replay.failed`; the replay's `replay.position` counter is
freed after the counter reuse timeout, and its publication's two with its log; over
`cavalry:udp` the publication's four go with its log, its sender position and sender
limit among them, and its send endpoint is released, once the sender has replied to the
close, as for any publication.

Session ids are the driver's to choose: it starts at a random i32 and adds 1 per new
publication, skipping any id a live publication of the same stream id holds.
Stream ids are the client's: any i32. A client's registration of a
publication or subscription is the correlation id of the command that added it, and
`remove publication` and `remove subscription` name it. A publication's registration id
is the first such registration, the one that created its log: it names the log file, it
is what `publication ready` and `exclusive publication ready` carry as registration id,
and it is the correlation id of the publication's images in `available image` and
`unavailable image`. For an exclusive publication, or a concurrent one with one
registration, the two are the same number.

The driver stops a recording by itself when its publication closes: at the end of stream
position, once the recorder has written up to it; and when its image is retired, at the
position `spec/udp.md`, "The receiver", step 5 names. It also stops a recording whose write
failed, at the position written, and one whose sync failed, at the position last
synced and with no stop run, as this paragraph says below, each adding one to
`recording.write_failed`; and one whose
block scan found a committed frame that fails a check of `spec/frame.md`, at that frame,
adding one to `log_buffer.rejected_frame`, as a subscriber that found it would stop
delivering, so the recording ends at the last frame that checked. A stop is writes and
syncs of its own: the time index's stop entry, the syncs of the segment file and the
time index, the removal of a segment file wholly past the stop with its directory's
sync, and the catalog's stop fields (`spec/durable-log.md`, "Time index" and
"Descriptor"; ADR 0025). When one of them fails, the recording is stopped all the
same: the recorder writes no more of it, the failure adds one to
`recording.write_failed`, and the catalog slot is left live for
the next open's recovery to rebuild its stop from the files. The stop position the
driver then announces, and hands to the replayer, is the position the recorder had
synced before the stop began, the value of `recording.synced_position`; every frame
below it survives a power loss, so the stop recovery rebuilds is at or above it.
`recording.position` keeps the position written (ADR 0064). A recording one of whose
syncs failed, the recorder's sync once a second, the sync a `sync recording` asked
for or the sync of a segment a write
closes, is stopped the same way with no stop run at all: from the failure on the
recorder writes and syncs nothing of it, in that duty cycle or a later one, and it
makes none of the stop's writes or syncs, since a sync asked a second time about
bytes a sync has failed on can return success and write nothing. The catalog slot is
left live for the next open's recovery, and the stop position the driver announces,
and hands to the replayer, is the position the last sync that returned success
covered, the start position when none did (ADR 0065). A write that failed with no
sync failing, a full disk's refusal of a block or of the next segment file, is
followed by a stop that runs, at the position written. `recording.write_failed`
counts a recording once, whichever of its writes, its syncs and its stop failed. So
the position in `recording stopped` is on every path one that a sync which returned
success covered. Every stop, by command,
by close or by failure, adds one to `recording.stopped`, is announced to every client with
`recording stopped`, and frees the recording's two counters after the counter reuse
timeout; the log of a recorded publication or image is removed only once its recording is
stopped (`spec/log-buffer.md`, "Closing", "The receiver"). The recorder's lag behind the publisher is bounded by
the publication window, since the limit respects its position.

## Events

| Type id | Event | Fields |
| --- | --- | --- |
| 3841 (`0x0F01`) | error | offending correlation id, error code, error message |
| 3842 (`0x0F02`) | available image | correlation id, session id, stream id, subscriber registration id, subscriber position counter id, log file name, source identity |
| 3843 (`0x0F03`) | publication ready | correlation id, registration id, session id, stream id, publication limit counter id, channel status indicator id, log file name |
| 3844 (`0x0F04`) | operation success | correlation id |
| 3845 (`0x0F05`) | unavailable image | correlation id, subscriber registration id, stream id, channel |
| 3846 (`0x0F06`) | exclusive publication ready | as publication ready |
| 3847 (`0x0F07`) | subscription ready | correlation id, channel status indicator id |
| 3848 (`0x0F08`) | counter ready | correlation id, counter id |
| 3849 (`0x0F09`) | unavailable counter | registration id, counter id |
| 3850 (`0x0F0A`) | client timeout | client id |
| 4097 (`0x1001`) | recording ready | correlation id, recording id, session id, recording position counter id, recording synced position counter id |
| 4098 (`0x1002`) | recording stopped | recording id, stop position |
| 4099 (`0x1003`) | replay ready | correlation id, replay session id, recording id, start position, session id, stream id |
| 4100 (`0x1004`) | replay stopped | replay session id, position, reason |

Type ids 3841 to 4095 (`0x0F01` to `0x0FFF`) are the first range of events: 3851 to
4095 are reserved, and are taken as the first range of commands is, by the id that the
feature's ADR names. Type ids
4097 to 4351 (`0x1001` to `0x10FF`) are the second range, taken in order from 4097, and 4101
to 4351 are reserved for later versions; 4096, and 4352 and above, lie outside both ranges
and are reserved too. A client that receives any reserved id reports `type` and closes,
since an event it cannot decode may be the one it needed. A version 0 client therefore
closes on the first recording event a version 1 driver sends, a version 1 client on
the first replay event a version 2 driver sends, and a version 6 client on the first
`counter ready` or `unavailable counter` a version 7 driver sends, so an upgrade
restarts the clients before the driver; a client that sends a command to a driver of an earlier version is
answered with code 6 and keeps running. Neither holds across version 11, where a
client and a driver of the two sides do not attach to each other at all ("The records
a client writes", "Crossing to this version").

| Event | Offset | Size | Field | Type | Bound |
| --- | --- | --- | --- | --- | --- |
| error | 0 | 8 | offending correlation id | i64 | 0 or more: the correlation id of the command it answers, or, for an image the driver could not make, the registration id of the image's subscription, which answers no command ("An image the driver could not make") |
| error | 8 | 4 | error code | i32 | one of "Error codes" |
| error | 12 | 4 + n + pad | error message | string | what the operator does next, ending with the page and section that explains it |
| available image | 0 | 8 | correlation id | i64 | 0 or more: the publication's registration id, the one that created its log, which names the image; for an image over UDP, the image's own registration id |
| available image | 8 | 4 | session id | i32 | any |
| available image | 12 | 4 | stream id | i32 | any |
| available image | 16 | 8 | subscriber registration id | i64 | 0 or more: the subscription this image belongs to |
| available image | 24 | 4 | subscriber position counter id | i32 | 0 to the counters file's capacity − 1: the `subscription.position` counter the client owns for this image |
| available image | 28 | 4 + n + pad | log file name | string | the log's path relative to the driver's directory, `publications/<registration id>.logbuffer`, or `images/<registration id>.logbuffer` for an image over UDP, 1 to 4096 bytes |
| available image | after log file name | 4 + n + pad | source identity | string | `cavalry:ipc` for an image of a publication on this host; `<host>:<port>`, the sender's address, for an image over UDP |
| publication ready, exclusive publication ready | 0 | 8 | correlation id | i64 | 0 or more: the add command's |
| publication ready, exclusive publication ready | 8 | 8 | registration id | i64 | 0 or more: the publication's registration id; equal to the correlation id unless the command joined a live concurrent publication |
| publication ready, exclusive publication ready | 16 | 4 | session id | i32 | any |
| publication ready, exclusive publication ready | 20 | 4 | stream id | i32 | any |
| publication ready, exclusive publication ready | 24 | 4 | publication limit counter id | i32 | 0 to the counters file's capacity − 1: the `publication.limit` counter the publisher loads |
| publication ready, exclusive publication ready | 28 | 4 | channel status indicator id | i32 | −1 for `cavalry:ipc`, which has no endpoint; else 0 to the counters file's capacity − 1: the endpoint's `channel.status` counter |
| publication ready, exclusive publication ready | 32 | 4 + n + pad | log file name | string | as available image's |
| operation success | 0 | 8 | correlation id | i64 | 0 or more: the command's |
| unavailable image | 0 | 8 | correlation id | i64 | 0 or more: the image's, as available image named it |
| unavailable image | 8 | 8 | subscriber registration id | i64 | 0 or more |
| unavailable image | 16 | 4 | stream id | i32 | any |
| unavailable image | 20 | 4 + n + pad | channel | string | the publisher's channel |
| subscription ready | 0 | 8 | correlation id | i64 | 0 or more: the add command's, which is the subscription's registration id |
| subscription ready | 8 | 4 | channel status indicator id | i32 | −1 for `cavalry:ipc`; else 0 to the counters file's capacity − 1: the endpoint's `channel.status` counter |
| counter ready | 0 | 8 | correlation id | i64 | 0 or more: the add counter command's, which is the counter's registration id |
| counter ready | 8 | 4 | counter id | i32 | 0 to the counters file's capacity − 1: the record the driver allocated, whose value the client owns |
| unavailable counter | 0 | 8 | registration id | i64 | 0 or more: the counter's, as `counter ready` named it |
| unavailable counter | 8 | 4 | counter id | i32 | 0 to the counters file's capacity − 1: the record the driver is about to free |
| client timeout | 0 | 8 | client id | i64 | 0 or more: the client the driver timed out |
| recording ready | 0 | 8 | correlation id | i64 | 0 or more: the start recording command's |
| recording ready | 8 | 8 | recording id | i64 | 0 or more: the recording's slot in the catalog (`spec/durable-log.md`) |
| recording ready | 16 | 4 | session id | i32 | any: the session of the publication or image being recorded |
| recording ready | 20 | 4 | recording position counter id | i32 | 0 to the counters file's capacity − 1: the `recording.position` counter, what the operating system holds |
| recording ready | 24 | 4 | recording synced position counter id | i32 | 0 to the counters file's capacity − 1: the `recording.synced_position` counter, what a sync has made durable |
| recording stopped | 0 | 8 | recording id | i64 | 0 or more |
| recording stopped | 8 | 8 | stop position | i64 | 0 or more, a multiple of 32: the catalog's stop position; for a stop whose own writes or syncs failed, and for a recording given up after a sync of its own failed, the position the last sync that returned success covered ("Commands"; ADR 0064, ADR 0065) |
| replay ready | 0 | 8 | correlation id | i64 | 0 or more: the start replay command's |
| replay ready | 8 | 8 | replay session id | i64 | 0 or more: the command's correlation id, which names the replay's log and which `stop replay` names |
| replay ready | 16 | 8 | recording id | i64 | 0 or more: the recording being played |
| replay ready | 24 | 8 | start position | i64 | 0 or more, a multiple of 32: where the replay starts, the recording's start position when the command passed −1 |
| replay ready | 32 | 4 | session id | i32 | any: the replay publication's, which its images carry |
| replay ready | 36 | 4 | stream id | i32 | any: the replay stream id |
| replay stopped | 0 | 8 | replay session id | i64 | 0 or more |
| replay stopped | 8 | 8 | position | i64 | 0 or more, a multiple of 32: the position after the last frame written, where the replay's images end |
| replay stopped | 16 | 4 | reason | i32 | 0 ended, the end position or the recording's stop position reached; 1 stopped by `stop replay`; 2 no subscriber, or over `cavalry:udp` the publication not connected (`spec/udp.md`, "The sender"), for the replay connect timeout; 3 failed, a segment file could not be read or a frame failed a check |

The driver sends `unavailable image` for an image once the publication's end of stream
position is stored and every subscriber of the image has reached it or the linger has
passed, then removes the log (`spec/log-buffer.md`, "Closing"). It keeps the log and
the position counter an `available image` names for the counter reuse timeout after
it sends the event, unless the image's subscription is removed first or the
subscriber has moved the position, which shows that its client has both ("Liveness
and timeouts"; ADR 0078). A client that reads an `available image` for a subscription of
its own opens the log and takes the counter. When the log is not there, or the
counter is not allocated or its key names another image, the image is `gone`
(`spec/log-buffer.md`, "What a reader rejects"): the client's own `remove
subscription` was on its way, or the client read the event more than the counter
reuse timeout after the driver sent it. The client does not add the image and does
not close. It stores the release word of the position record the event named, by the
record's id: the record is that client's from the event on, and the driver gives it to
nobody until the word is stored ("The records a client writes"). It tells the subscription, whose next poll reports the image with the
reason `gone`: frames its publisher published after the join, if any, were not
delivered to that subscription. A log that is there and fails another check is
`corrupt`, as before. It sends `unavailable
counter` for a counter a client added before it frees the counter's record, when the
counter's owner removes it, closes or is timed out, so that a client reading the
counter stops before the record can be allocated again. It sends `client timeout`
after it has removed a timed-out client's publications, subscriptions and counters, so that the
client, if it is only slow, learns that it must attach again. It sends it too when it
evicts a client, one that wrote a subscriber position outside its bound
(`spec/log-buffer.md`, "The driver"; ADR 0010): it adds one to
`log_buffer.rejected_position`, removes the client's publications, subscriptions and
counters as `client close` would, and sends `client timeout` with the client's id.
Eviction has no event of its own in this version. `client timeout` is the one event
that tells a client its registrations are gone, and the counter tells an eviction
from a timeout, which adds to `client.timed_out` instead (ADR 0190). It sends `recording stopped`
after the catalog's stop fields are synced, so the position a client reads from the event
is what the catalog holds; for a stop whose own writes or syncs failed, and for a
recording given up after a sync of its own failed, it sends it after the
failure with the position the last sync that returned success covered, so the position a
client reads from the event is one such a sync covered on every path (ADR 0064, ADR
0065). It sends `replay stopped`
after the replayer has written its
last frame and the end of stream position is stored, so the position a client reads from
the event is where the replay's images end. Every event goes to every client; a client acts on the ones
whose correlation id, registration id or client id is its own and ignores the rest.

### An image that goes

A client that reads `unavailable image` for an image of its own hands it to the
subscription, whose next poll decides whether the image's stream was read to its end
(`spec/log-buffer.md`, "Reading"). When it was, the image goes and nothing is reported.
When it was not, a poll returns a fault with the image's session id, the subscriber's
position and one of two reasons (ADR 0220):

| Reason | What happened | What the program does |
| --- | --- | --- |
| `unread` | messages from the position on were in the image, or its publisher is known to have written them, and they were not read. The publisher may have sent more than arrived | the publication closed, or its publisher went silent, while the subscriber was behind: read faster, or close a publication once its subscribers have answered; a recording of the stream, if there is one, has the rest from the position |
| `end-not-seen` | everything up to the position was read, no message stands there, and no end of the stream was seen, so the publisher may have sent more. Over UDP a message that arrived behind a gap is not delivered | the publisher's host, its driver or the network went away; the publisher removed this host from its destinations; the publication closed with messages unsent; a client damaged the publication's log, and its driver closed it, on this host too; or it closed whole and its end did not arrive in time, and then nothing is missing. `cavalry doctor` on both hosts |

Each image is reported once. The subscription, its other images and its client go on,
and the program polls on. A subscription's own close reports nothing of its images. Once
the client has closed, for whatever reason, every poll returns that it is closed, and the
faults that still waited are not returned: the close is the report.

One poll applies every event that waits for the subscription and returns the oldest
fault; the polls after it return the others, before they read. Images that the driver
could not make (below) come first and alone: the poll that returns them applies no event,
and the next poll does.

An image is out of the subscription from the poll that applied its going, and its fault
may still wait then. A program may take an image that is gone, and that it got no fault
for, as read to its end only after a poll that returned no fault.

A subscription holds 256 faults that wait. At that bound a poll leaves the next event in
the client's queue of 64, and a client whose queue is full closes, as it does for a
subscription that is not polled.

The client's own readers of an image report it in their own words: a committed log by
where it was withdrawn, a replay by the end that `replay stopped` names, and a cluster
session reports `unread` and passes `end-not-seen` over, because it learns of a leader
that went by the image going.

### An image the driver could not make

No command asks for an image. The driver makes one for every pair of a subscription
and a publication, or of a subscription and an image over UDP, that match, after it
has answered the command that added either: an `add subscription`'s images follow its
`subscription ready`, a publication's follow its `publication ready` or its `replay
ready`, and a subscription's join of an image over UDP that the receiver already
holds follows its `subscription ready`. When the images registry holds its capacity
("Sizes"), or the counters file has no free record for the pair's
`subscription.position`, the driver makes no image for the pair. It adds one to
`driver.registry_full` and sends `error`, code 10, whose offending correlation id is
the subscription's registration id and whose message names what was full. This
`error` answers no command. The subscription and the publication both stand, the
subscription's other images go on, and the publisher sees one subscriber fewer. The
driver does not try the pair again unless one of the two is added again. A full images
registry at a UDP setup frame sends no `error`: the receiver refuses the image, and
the sender's next setup frame asks again (`spec/udp.md`). ADR 0190 lists the driver's
five places that send such an `error`. Every other `error` answers a command, under
that command's correlation id.

A client tells such an `error` from the answer to its `add subscription` by the order
the driver keeps, in which the answer comes first. An `error` whose offending
correlation id is the registration id of a subscription of the client's own, read
after that subscription's `subscription ready`, is a refusal of one of its images,
whatever its code. The client checks for it before it checks for the answer to the
command its user waits on, since that may still be the subscription's own `add
subscription`. The subscription's next poll reports it as a fault, `image-refused`,
that says how many images were refused since the poll before it, and the latest code.
The refusal names no session, so neither the client nor the subscriber can say which
publisher's messages the subscription will not read. The subscription and the client
go on. Refusals that arrive before that poll merge into the one fault, so a client
holds one for each subscription, whatever their number: a bound of one, never full
(ADR 0190). An `error` with that id read before the `subscription ready` is the answer
to the `add subscription`. The refusals of a subscription whose handle is gone, which
nothing polls, are dropped.

## Error codes

| Code | Name | When |
| --- | --- | --- |
| 1 | invalid channel | the channel is not `cavalry:ipc` or a `cavalry:udp` channel this version accepts: its grammar, a parameter this version does not name, its control address, its endpoint, its `fc`, its position keys incomplete or out of range, or a multicast address (`spec/udp.md`, "What a reader rejects"); or a channel that parses where the command does not take it: `control`, `control-mode`, `fc`, `ssc`, `term-length` or a position key on an `add subscription`, `ssc`, `term-length` or a position key on a `start replay` channel, an `add publication` that would join a live publication under a different `fc`, under another `ssc`, under another term length or under different position keys, a destination command on a publication whose channel names no control address, or a destination channel that is `cavalry:ipc` or a control channel, names `interface`, `fc`, `ssc`, `term-length` or a position key, or whose endpoint has no address the control address can send to; the message names the reason and the parameter |
| 2 | unknown subscription | remove subscription names a registration id the driver does not know, or another client's |
| 3 | unknown publication | remove publication, add destination or remove destination names a registration id the driver does not know, or another client's |
| 4 | channel endpoint error | a `cavalry:udp` endpoint's socket could not be opened, bound or connected, and the message carries the operating system's reason and the endpoint; or an `add subscription` waited the closing endpoint wait for its channel's previous receive endpoint to close, or for a closed publication's control socket on its endpoint's address to go, and the message names the endpoint and the wait; or an `add subscription`'s endpoint is the control address of an open publication on the driver, and the message names that publication's channel (ADR 0153); or an `add publication` waited the closing endpoint wait for a receive endpoint that holds its control address, or its control address is the endpoint of a subscription still open on the driver, whose channel the message names (ADR 0154) |
| 5 | unknown counter | remove counter names a registration id the driver does not know, or another client's |
| 6 | unknown command type | the record's type is not a command of this version |
| 7 | malformed command | the message failed a decoding check of "What the driver rejects" after its first 16 bytes were read, or start replay's length is below −1 |
| 9 | unknown host | a `cavalry:udp` channel's host does not resolve; the message names it |
| 10 | resource temporarily unavailable | a registry of "Sizes" is at capacity or the counters file has no free record; for an armed recording whose start found one so, a second answer under the arming command's correlation id; for an image the driver could not make, an `error` under the subscription's registration id that answers no command ("An image the driver could not make") |
| 11 | generic error | anything else; the message says what |
| 12 | storage space | the log file, or a recording's time index or segment file, could not be created or sized, a replay's or a truncate's segment file could not be opened or read, a retention command's file could not be removed, cut or extended, or a `sync recording`'s sync failed or found the recording's sync already failed; for an armed recording whose start found one so, a second answer under the arming command's correlation id |
| 20 | no publication to record | start recording names a stream id and channel no live publication has, nor, over UDP, any image or subscription; or an armed recording was dropped, its stream's last subscription gone, answered under the arming command's correlation id |
| 21 | unknown recording | stop recording, sync recording, start replay or a retention command names a recording id the catalog does not hold as a valid recording |
| 22 | already recording | start recording names a stream whose live publications, and over UDP images, are all being recorded, the message naming the recording id; or, over UDP, one on which a recording is armed, which the message says |
| 23 | position out of range | start replay names a position that is not a multiple of 32, below the recording's retained position or above its extent; truncate recording names one that is not a multiple of 32 from the retained position to the stop position or at which no frame begins; purge segments names one that is not a segment base above the retained position and at most the stop position; the message names the bounds |
| 24 | recording busy | truncate recording, purge segments, purge recording or start replay names a recording that is live or stopping, that a replay is reading, or that a retention command is working on; the message says which and what to do |

Codes 8 and 13 to 19 are reserved: 8, 13 and 14 for features outside this version, 15
to 19 for no feature yet. The codes of recording, replay and retention count up from
20. Every code stays below 100, because the C ABI carries them to a caller on their
values and keeps 100 and above for its own (`spec/c-abi.md`, "Error codes").

## Liveness and timeouts

| Timeout | Value | Measured by | Meaning |
| --- | --- | --- | --- |
| heartbeat interval | 1 s | the driver | how often it stores its epoch clock in the consumer heartbeat; it stores it at once after a step of the host's clock as well (below) |
| driver timeout | 10 s | a client | a consumer heartbeat that has not changed for this long is `driver-timeout`, and the client closes; to a reader that looks once, one that is older than this (below) |
| keepalive interval | 500 ms | a client | how often it sends `client keepalive` when it has sent nothing else |
| client liveness timeout | 10 s | the driver | a client whose last command is older than this, on both of the driver's clocks, is timed out once the driver has read what the command ring held then (below) |
| response timeout | 10 s | a client | an add or remove command unanswered for this long is reported to the caller as lost; the command may have been `unblocked` (`spec/command-ring.md`) or rejected before it was decoded |
| command ring unblock timeout | 10 s | the driver | the client liveness timeout, as `spec/command-ring.md` says |
| publication unblock timeout | 15 s | the driver | `spec/log-buffer.md`, "Unblocking" |
| publication linger | 5 s | the driver | `spec/log-buffer.md`, "Closing"; a control channel's ends sooner when an `add subscription` on the driver needs its control address (`spec/udp.md`, "The sender"; ADR 0153) |
| lock check interval | 100 ms | the driver | how often it tries the lock of a client that has gone and for which it still holds a record ("The records a client writes") |
| counter reuse timeout | 1 s | the driver | how long a freed counter's record stays reclaimed before it is allocated again, counted for a record a client wrote from the moment its writer let it go (`spec/counters-file.md`; "The records a client writes"); and how long after an `available image` the driver keeps the log and the position counter it names, unless the subscription is removed or the subscriber has moved the position ("Events"; ADR 0078) |
| recording sync interval | 1 s | the driver | how long after a recording's last sync, or its start, the recorder syncs it again when it has written bytes no sync covers; a `sync recording` syncs at once, and the interval then runs from that sync (ADR 0025, ADR 0069) |
| replay connect timeout | 5 s | the driver | a replay whose publication has had no subscriber, or over `cavalry:udp` has not been connected as `spec/udp.md`, "The sender", defines it, for this long ends with reason 2: measured from the replay's start, from the moment its last subscriber went, or over `cavalry:udp` from the moment the connection timeout passed |
| closing endpoint wait | 5 s | the driver | an `add subscription` that has waited this long for its channel's previous receive endpoint to close, or for a closed publication's control socket on its endpoint's address to go, and an `add publication` that has waited this long for a receive endpoint that holds its control address to close, measured from the moment the driver read it, is answered with code 4 and registers nothing ("Commands"); half the response timeout, so that the answer reaches the client before the client reports the add lost |

These are the values of this version. ADR 0049 has the closing endpoint wait.

A process reads two clocks (ADR 0109). Its **epoch clock** is the host's wall clock,
nanoseconds since the Unix epoch: the clock the driver stores in the consumer
heartbeat, and the clock of every timestamp another process or a later run reads, the
files' start timestamps and the timestamps of `spec/durable-log.md`. Its **nano clock**
counts nanoseconds from the process's first reading of it, never goes back, and is not
moved when the host's clock is set; a reading of it means nothing to another process.

Every timeout of the table is measured between two readings of the measuring
process's nano clock, with two exceptions, each because another process's clock is in
it:

- The driver timeout is measured on the epoch clock by a reader that looks once: a
  client that connects, `cavalry doctor`, and a starting driver that finds no `pid`
  ("The driver directory"). Each compares the readings of two processes, its own epoch
  clock less the consumer heartbeat. An open client, which looks again and again,
  measures it on its nano clock ("How an open client judges its driver", below).
- The client liveness timeout is measured on both of the driver's clocks. The driver
  notes both when it reads a client's command, and times the client out when its last
  command is older than the timeout on the nano clock and on the epoch clock. The nano
  clock is in it so that a clock set forward times out nobody. The epoch clock is in
  it for a client of an earlier release, which measured its keepalive interval on its
  epoch clock and so sends nothing for the length of a step back.

**The driver gives up no client that it may not have heard** (ADR 0240). It reads the
command ring in order, and stands at a claim that a client left uncommitted until it
unblocks it (`spec/command-ring.md`, "Unblocking"). What the other clients sent since lies
behind that claim. So when a client's time is out, the driver notes the ring's tail for
that client, and times the client out only once its head has reached it. A command of the
client that it reads before that begins the client's time again. Two cases need no wait,
since the ring holds nothing that the driver will still read:

- The unblock timeout has passed and every record word from the head to the tail is 0: a
  client moved the tail and ended before it stored its claim.
- The ring is corrupt.

So a client that ended is timed out at most 30 s after the driver read its last command:
the client liveness timeout, and two unblock timeouts for what the ring held by then. With
no claim left in the ring it is 10 s, as the table says.

The driver stores its epoch clock in the consumer heartbeat once per heartbeat
interval of its nano clock, and again on the first duty cycle that finds its epoch
clock a heartbeat interval or more from the value it last stored, forward or back. It
reads its epoch clock for this on every duty cycle.

**How an open client judges its driver** (ADR 0226). A driver that runs stores a new
value at least once per heartbeat interval, so a value that stands still is a driver
that stopped, whatever the clocks of the two processes say. The client's conductor
loads the heartbeat on every cycle and keeps two things: the value, and for how long it
has seen it, on its nano clock.

- A value other than the one it saw last, higher or lower, begins that time at 0.
- The same value adds the time since the look before, and one heartbeat interval at
  most. A process that was frozen together with its driver, as a container can be, finds
  the old value at its first look and a long time on its clock, and must not take its
  driver for one that stopped.
- The first value begins with its age at the connect, as the client measured it there.
- More than the driver timeout is `driver-timeout`. −1 is `driver-closed` at once.

A command uses the same two: the clock reading it hands to the claim on the command ring
(`spec/command-ring.md`, "Claim, commit and abort", step 1) is the heartbeat plus the
time the conductor has seen it, or the heartbeat itself when the conductor has not seen
that value yet. So no command is refused with `driver-timeout` while the client stays
open.

The conductor looks at least once a millisecond when it is idle, and about three times a
second where its system ends a park late (ADR 0177). So a driver that stopped is found
the driver timeout after its last heartbeat. A client whose looks are more than a
heartbeat interval apart finds it at the eleventh look after the one that first saw the
value, so after eleven times the gap. A client that was itself stopped while its driver
went finds it within the driver timeout of running again.

So a step of the host's clock, forward or back, by a time service or by hand, moves
no interval: it times out no client, withdraws no image, ends no linger early, delays
no recording's sync and allocates no freed counter's record early. A step back makes
one thing later, as it always has: a client that stopped sending is timed out the
length of the step later.

A step closes no open client either: after its connect, a client takes no age from the
epoch clock.

What a step does to a reader that looks once lasts until the driver's next duty cycle,
which stores the heartbeat again. In that time, after a step forward of F the heartbeat
reads F older than it is. With F above the driver timeout less the heartbeat's age, a
client that connects then is refused with `driver-timeout`, and `cavalry doctor`
reports a driver that stopped; a second try is right. A driver that starts then is not
misled, since it goes by the lock ("The driver directory"), except about a driver of an
earlier version, which holds none. After a step back of B the heartbeat reads B newer
than it is, so such a reader takes a driver that stopped before it stored the stepped
clock for one that runs, up to B later than the driver timeout. A client that connects
to it then finds it the driver timeout after its connect. Once the driver has stored
the stepped clock, a reader that took its
own epoch clock before the step and loads the heartbeat after that store reads the
heartbeat as B older than it is, and with B above the driver timeout it reports
`driver-timeout`. That window is the time between the reader's clock read and its
load of the heartbeat: nanoseconds, or as long as the reader is held between the two.

A host that is suspended is such a step forward, by the time it slept, where the nano
clock does not count that time, as on Linux and macOS: every interval then has as long
to run when the host wakes as it had when the host slept. Where the operating system's
clock counts the suspension, every interval runs on through it.

What a step does to a recording's timestamps is in `spec/durable-log.md`, "Time index".

## The records a client writes

Two kinds of counter are written by a client and not by the driver: an image's position,
which the driver allocates for a subscription and names in `available image`, and a
counter the client added with `add counter`. The driver frees such a record when the
image ends, when the subscription or the counter is removed, and when the client closes
or is timed out. A thread of the client may still be about to store into it then: a
subscriber's thread stores its position after each poll, and it learns that an image
ended, or that its client was timed out, from an event that another thread, the
client's conductor, reads. A process that was stopped, and a conductor that was not
run for a while, store later than any time the driver could wait.

So a record a client writes is **held** from the moment the driver frees it
(`spec/counters-file.md`, "Metadata record"): no reader takes it for a counter, and
the driver gives it to no other owner. The driver lets a held record go, and counts
the counter reuse timeout from that moment, in two cases and no other:

1. **Its writer has said so.** The record's release word reads 1.
2. **Its client is gone.** The client was closed or timed out, and the driver holds
   that client's lock.

**The release word** is stored by the one thread that holds the client's handle on the
record, as that thread's last store to the slot, when it gives the handle up. It is
stored once for a handle: giving a handle up and dropping it are one act, after which
there is no handle to store through, the word included. A second store of the word
would come after the driver may have given the record to another owner, and would
set that owner's word.

- A subscription gives up an image's handle when it takes the image out: on
  `unavailable image`, on a fault of the image, on its own close and when it finds its
  client closed. It does so on the thread that polls, between two polls, so that no
  poll of that image is under way or follows. The image's mapping may be dropped by
  another thread afterwards; its handle is not passed on with it.
- The owner of a counter the client added gives up its handle when it removes the
  counter.
- A handle that is dropped by anything else is given up by that: one still queued for
  a subscription that goes, one that goes with its client.
- For a record the client was told of and holds no handle on, the client's conductor
  stores the word, by the record's id. That is an image it does not add because its
  log buffer is `gone` ("Events"), and an image announced for a subscription the
  client has removed. An image whose log buffer is `corrupt` closes the client, and
  no word is stored for it: its record is held until the client has gone. The conductor stores it only into a record that holds no counter, which
  the driver has freed and holds for the client, or that is still that image's own;
  into a record that holds another counter it stores nothing. For an image of a
  removed subscription, a client keeps the subscription's registration id until it
  has read the driver's answer to its `remove subscription`, `operation success` or
  an error: the driver announces nothing for the subscription after that answer. An
  `add subscription` that the client stopped waiting for, at the response timeout, may
  still be registered by the driver. The client keeps its registration id until it reads
  the driver's answer to the add. An error ends it there. After `subscription ready` the
  client sends `remove subscription`, and from then on the subscription is a removed one
  (ADR 0236).

A client sends `remove subscription` and `remove counter` after the handles they
concern are given up. A client that is closed sends neither, nor `remove publication`:
the driver removed everything of it when it closed or was timed out, and drops a
command that names a client that has gone ("The driver directory"). A client that
finds itself closed between the look and the command sends a command that the driver
drops. It stores nothing into a record and lets no record go.

A `remove subscription` or a `remove publication` that finds no room on the command ring is
sent when there is room. An `add publication` or an `add exclusive publication` that the
client stopped waiting for, or whose log it could not open, is removed once the driver has
answered that it is ready (ADR 0236). Until the driver has read such a remove, the
publication does not end for its subscribers, and the subscription holds its publishers back
as one that reads nothing. A `remove counter` that finds no room is not sent again: the
counter stays until the client closes.

A handle on a record belongs to one thread at a time, and is not
copied. A caller of the C ABI that uses a handle from a second thread while the first
closes it has broken that, and the fault is the caller's (`spec/c-abi.md`). So has a
process that the client's process forked and that closes, drops or polls what it
inherited: the child must use nothing of the client, since what it gives up is the
parent's.

**The lock** is an exclusive advisory lock of the operating system on the file
`clients/<client id>.lock` in the driver's directory, as the driver's own is on the
directory ("The driver directory"). A client creates the file, empty, and takes the
lock after it has taken its client id and before its first command. Everything of
the client that can store into a counter keeps the one open file: the client, its
conductor, and every handle on a record. So the lock is let go when the last of them is
dropped, and no handle outlives it; and when the process ends, however it ends. A
process that is stopped still holds it, and so does a process that the client's
process forked, for as long as it lives.

The file `clients/<client id>.lock` in a driver's directory is the file of that
driver's client of that id, and of no other process. The name does not say so: client
ids begin again with each driver, and a path names the directory of whichever driver
holds it at that moment. A client that was stopped between taking its id and making
its file, while the driver was started again, would make a file by that path in the
next driver's `clients/`, under an id that driver gives out again. So a client makes
its file through a handle on `clients/` that it opened before it opened the ring its
id is from, and such a client can make no file in the next driver's directory ("The
driver directory").

A client does not remove its file: only the driver removes a file, after it has
taken its lock. The one exception is a client whose first command could not be
written, or whose lock the system refused on the file it had made: the driver never
learns of it, so it removes the file it made, through the handle it made it
through. A client that is killed between making its file and its first command
leaves an empty file that the driver never learns of; the driver that starts next
removes it with the directory.

When a client closes or is timed out, the driver renames its lock file to
`clients/<client id>.gone`, before it frees anything of the client's. The lock is on
the file and goes with it, and the name is how `cavalry doctor` tells a client that
has gone from one that runs. The driver then tries the lock on the renamed file,
without waiting, at most once every lock check interval: one try of every client
that has gone, so a client's first try comes within that interval of its going. When it
takes the lock, nothing of that client can store: it lets every record held for the
client go, removes the file and lets go of the lock. A record of that client's that
is freed after that, as a position over UDP is when the receiver says that its reader
has gone, is not held at all. The driver forgets the client when nothing of its is
still to be freed and the command ring is read past where its tail stood then, since a
command of the client's can lie there. Where a client left the ring's tail moved and no
claim, the ring is read on once another client claims, and the client stays in the
driver's list until then. Its records do not wait for that.

Two parties lock such a file, and each takes an exclusive lock: the client, for its
life, and the driver, in a try that does not wait and that it lets go of at once. The
driver lets a record go by the lock only when its own try has taken it, so no other
process can make that happen early: one that held the lock for a moment would delay
the driver by a lock check interval and no more. `cavalry doctor` locks nothing. It
reads the directory: a file named `.gone` is a client that has gone and still holds
its lock, and the time the file has had that name is how long.

A driver that starts removes `clients/` with everything else the driver before it
left ("The driver directory"), and makes it again, empty. A client of that earlier
driver that is stopped still holds a lock, on a file that no longer has a name, a
handle on a directory that is gone, and mappings of that driver's three files, which
have no name either: it can store into nothing of the driver that started, and it
makes and removes nothing there. Continued, it finds that its own ring's heartbeat no
longer changes, and closes within the driver timeout. `counters.held`,
`counters.retired` and `client.without_lock` are counters of the new file and begin
at 0.

**A client the driver cannot ask about.** The driver can learn that a client is gone
only by a lock that the client held. Three kinds of client give it nothing to try:

- A client of which the driver finds no lock file when it reads its first command,
  or whose lock the system fails to try. A client of this version sends no command
  without its lock, so this is a lock file that another hand removed.
  `client.without_lock` counts it, and `cavalry doctor` warns. It is forgotten when
  it goes, so a command of its that comes late registers a client again, and is
  counted again. A hand that puts another file of the name in its place, which
  nobody locks, makes the client look like one that has ended: its commands are
  dropped, and counted, until the ring is read past where it stood then, and its
  next command registers it as this kind.
- A client whose lock file could not be renamed when it went, or was removed by
  another hand afterwards. A file that is not there is no answer. A try that the
  system fails is none either, and is made again at the next interval.
- A client that goes while the driver's list of the clients that have gone is full.
  The list holds 256, the clients' registry's own bound, and a client leaves it when
  the driver has taken its lock.

Such a client's release words are read as any client's. What it leaves held when it
closes or is timed out, with no release word, is out of use until the driver starts
again, and `counters.retired` counts each record. Nothing is refused for it, and
nothing of it is given away.

**The bounds.** A held record is a record of the counters file, so the records held
are fewer than its capacity, and the driver's table of them has that capacity: it is
never full before the file is. An allocation that finds no record free fails as
`spec/counters-file.md`, "When the file is full", says, which is the bound an operator
meets. `counters.held` is how many are held. The driver looks at the release words of
64 held records in a duty cycle, in turn. Records are held for long by a subscription
whose thread no longer polls, which its client's queue of 64 image events closes; by a
client that closed and keeps an object of the client alive; and by a process that was
timed out and is stopped. `cavalry doctor` names the last two by their `.gone` file,
once it has had that name for 2 s.

**Crossing to this version.** A client of version 10 stores into a record with no
word and no lock, so a driver of this version could give nothing of its back out, and
a client of this version beside a driver of version 10 would be as exposed as it was.
The counters file's version keeps the two apart: a reader of either side rejects the
other's file with `version` when it attaches, and its message says which side is the
older and what to do. So on one host the driver and every client of it are stopped
together, and started from the newer build, the driver first. No order of the two
works across this version, where every version before it let a newer client run
beside an older driver for the length of an upgrade. Between hosts nothing changes:
no frame and no message of `spec/udp.md` or `spec/cluster.md` moves, so a cluster is
still upgraded one member at a time, each member with the driver and the service
beside it (`docs/how-to/upgrade-a-cluster.md`). `cavalry doctor` of the newer build
reads a driver of the older one, as that upgrade needs: it only reads, and is no
client (`spec/counters-file.md`, "What a reader rejects").

## Sizes

The driver creates its files with these sizes in this version:

| File | Size |
| --- | --- |
| counters file | capacity 16384 counters: 6,291,584 bytes, 128 + 16384 × 384 (`spec/counters-file.md`) |
| command ring | capacity 1048576 bytes, so the longest command is 131072 bytes |
| broadcast buffer | capacity 1048576 bytes |
| log buffer of a `cavalry:ipc` publication | term length 67108864 bytes, MTU length 1408, publication window term length ÷ 2 |
| log buffer of a `cavalry:udp` publication | term length 16777216 bytes, or the power of two from 65536 to 67108864 its channel's `term-length` names, MTU length 1408, publication window term length ÷ 2 (`spec/udp.md`, "Values") |
| log buffer of an image | the sender's term length and MTU length from its setup frame, a receiver window of the lesser of 131072 bytes and term length ÷ 2 |

Its registries have these capacities, and a command that would exceed one is answered
with error code 10 and registers nothing. An image is made by no command, and one that
would exceed the images registry is refused under its subscription's registration id
("An image the driver could not make"):

| Registry | Capacity | Counts |
| --- | --- | --- |
| clients | 256 | every client id the driver has not forgotten |
| publications | 1024 | every registration of a publication, shared or not, and every `add publication` waiting for a receive endpoint that holds its control address (ADR 0154) |
| subscriptions | 1024 | every registration of a subscription, and every `add subscription` waiting for a closing receive endpoint or a closed publication's control socket |
| images | 2048 | every pair of a subscription and a publication, or a subscription and an image over UDP, that match: an image over UDP shared by several subscriptions on its endpoint and stream counts once per subscription, with a `subscription.position` per pair, so that the counters bound below holds |
| recordings | 1024 | every recording that is starting or live, one per publication or image at most |
| replays | 64 | every replay that is starting or live |
| replay publications | 128 | every replay's publication, live or lingering after the replay ended, with the replays still starting |
| commands in progress | 64 | every truncate recording, purge segments or purge recording the driver is working on |
| send endpoints | 64 | every resolved `cavalry:udp` channel a publication sends on |
| receive endpoints | 64 | every resolved `cavalry:udp` channel a subscription receives on |
| destinations | 64 per send endpoint | every destination added to a control channel's send endpoint and not removed (`spec/udp.md`, "The sender") |
| client counters | 256 | every counter a client added with `add counter` and has not removed, whichever client |

The counters file is sized so that the registries fill before it does: the static
counters of `counters.toml`, 91 with the armed recording's four (ADR 0059) after the
sender's and the receiver's 46 (`spec/udp.md`, "Counters"), five per publication (5120: its position, its limit, the sender position,
the sender limit and the sender's flow control receivers), three per image (6144: the
subscriber's position, the rebuild position and the high-water mark), three per
recording (3072), one per replay (64), five per replay publication (640: its position
and its limit, and over `cavalry:udp` the sender position, the sender limit and the
flow control receivers beside them; ADR 0043, ADR 0053), six per endpoint (768) and one per client counter
(256; ADR 0062) come to 16,155, fewer than 16384.

## What the driver rejects

The driver decodes every command the ring delivers with these checks, in this order, and
the first that fails is the result; each adds one to `client_protocol.rejected_command`,
and each answer adds one to `client_protocol.errors`.

| Reason | Check | Answer |
| --- | --- | --- |
| `too-short` | the message is shorter than 16 bytes | none: no correlation id to answer |
| `type` | the type is not a command of this version | `error`, code 6 |
| `too-short` | the message is shorter than the command's fields | `error`, code 7 |
| `string` | a string's length is below 0, above 4096, or its bytes or padding run past the message; a bytes field's the same | `error`, code 7 |
| `counter` | an `add counter`'s key is longer than 112 bytes, or its label is longer than 124 bytes or is not UTF-8 | `error`, code 7 |
| `length` | the message is longer than the command's fields | `error`, code 7 |

The vectors cover these: they are checks on bytes. A command that decodes is then
checked by the driver against its state, which no vector holds; the checks and their
codes are the ones "Commands" and "Error codes" name: a channel that is neither
`cavalry:ipc` nor a `cavalry:udp` channel this version accepts is code 1 with the reason
`spec/udp.md` names, `grammar`, `key`, `control`, `endpoint`, `fc`, `ssc`, `term-length`,
`position` or
`multicast`, and adds one to `client_protocol.rejected_command`; a channel that parses where the
command does not take it, `control`, `control-mode`, `fc`, `ssc`, `term-length` or a
position key on an `add subscription`, `ssc`, `term-length` or a position key on a
`start replay` channel, an `add publication` that would join a live publication under
a different `fc`, under another `ssc`, under another term length or under
different position keys, a destination command on a publication whose channel names
no control address, or a destination channel that is `cavalry:ipc` or a control
channel, names `interface`, `fc`, `ssc`, `term-length` or a position key, or whose
endpoint has no address the control address can send to, is code 1
with the reason
`subscription`, `fc`, `ssc`, `term-length`, `position`, `control` or `destination` and adds one to
`client_protocol.rejected_command` too; a `cavalry:udp` host that does not resolve is
code 9; a `cavalry:udp` endpoint whose socket fails is code 4;
an unknown or another client's registration is code 2, 3 or 5; an `add counter` whose
type id `counters.toml` does not give a client is code 11 and adds one to
`client_protocol.rejected_command`; a registry or the counters
file at capacity is code 10 and adds one to `driver.registry_full`; a log that could not
be created or sized is code 12 and adds one to `driver.log_create_failed`; a stream id and
channel no live publication, image or subscription has is code 20; a stream whose live
publications and images are all being recorded, or on which a recording is armed, is
code 22; an armed recording's start that fails when its image arrives answers the
arming command a second time with code 10 or 12 and adds one to
`recording.armed_failed`, and one dropped with its stream's last subscription answers
it with code 20 and adds one to `recording.armed_dropped`; a recording id the catalog does not hold is code 21; the catalog's
slots used up is code 10 and adds one to `recording.catalog_full`; a recording's files
that could not be created is code 12 and adds one to `recording.start_failed`; a replay
length below −1 is code 7 and adds one to `client_protocol.rejected_command`; a replay
position out of range is code 23, and a replay's recording id the catalog does not hold
is code 21, and a replay of a recording a retention command is working on is code 24,
and a replay's segment file that could not be opened is code 12, each adding one to
`replay.start_failed`; a retention command's recording that is live, read by a
replay or under another command is code 24, its position outside its rule is code 23,
and a file the driver could not read, remove, cut or extend, or a catalog write of the
command's that failed, is code 12 and adds one to `recording.retention_failed`. Every
`error` event sent adds one to
`client_protocol.errors`.

A record the ring itself rejects (`spec/command-ring.md`, "Reading") never reaches these
checks and gets no answer: the client's response timeout reports it. A client runs the
same decoding checks, `too-short`, `type`, `string` and `length`, on every event, none
of which carries a field `counter` checks, and
reports the first that fails and closes, as the broadcast buffer page says of `record`.

## Counters

Static counters in `counters.toml` (`spec/counters-file.md`), written by the driver:
`client.timed_out`, `client_protocol.rejected_command`, `client_protocol.errors`,
`driver.registry_full`, `driver.log_create_failed`, `recording.started`,
`recording.stopped`, `recording.write_failed`, `recording.start_failed`,
`recording.catalog_full`, the armed recording's `recording.armed`,
`recording.armed_started`, `recording.armed_dropped` and `recording.armed_failed` (ADR
0059), and the recovery
pass's `recording.recovered`,
`recording.invalidated`, `recording.index_rewritten`, `recording.catalog_truncated`,
`recording.slot_dropped` and `recording.files_removed` (`spec/durable-log.md`, "The
driver"); the replay's `replay.started`, `replay.stopped`, `replay.ended`,
`replay.not_connected`, `replay.failed` and `replay.start_failed`; and retention's
`recording.truncated`, `recording.segments_purged`, `recording.deleted` and
`recording.retention_failed` (ADR 0031). Instance gauges `recording.position`,
`recording.synced_position` and `recording.bytes`, the segment files' bytes on disk kept
at each roll, three per recording: the key is
the recording id as an i64, little-endian, 8 bytes; the label is the counter's name, a
space, and the recording id, the session id and the stream id in decimal separated by
spaces. The driver stores both with release stores, and loads `recording.position` with
an acquire load before it cleans, as it loads a subscriber's position
(`spec/log-buffer.md`, "The driver"). Instance gauge `replay.position`, one per replay:
the key is the replay session id as an i64, little-endian, 8 bytes; the label is the
counter's name, a space, and the replay session id, the recording id, the replay
publication's session id and its stream id in decimal separated by spaces; the replayer
stores it with a release store after each block. A replay publication's
`publication.position` and `publication.limit` are keyed and labelled as a publication's,
with the replay session id where the correlation id goes. A counter a client adds with
`add counter` is a `client` counter of `counters.toml`, keyed and labelled by the
client that adds it and written by that client alone (ADR 0062). Static
`counters.held`, a gauge, and `counters.retired` are the records held for their
writers and the records put out of use until the driver starts again, and
`client.without_lock` the clients of which the driver found no lock file at their
first command ("The records a client writes"; ADR 0179).
`client_protocol.dropped_command` counts the commands dropped because their client
had gone ("The driver directory").

## Vectors

`spec/vectors/client-protocol.json`, written by `spec/vectors/client-protocol.py`, the
reference encoder. Each vector has a `region`, `command` or `event`, the record's `type`
id, the message `bytes`, and either the `fields` a conforming implementation decodes
or the `error` it reports, by the name of a decoding check in "What the driver
rejects". A valid vector whose bytes a writer would
not write, a string's padding that is not zero, also has `encoded`: the bytes its fields
encode to (ADR 0189). A conforming implementation decodes every valid vector to its
fields, encodes those fields to the same bytes, or to `encoded` where the vector has it,
and reports the named reason for every invalid one. A vector whose channel is not `cavalry:ipc` is valid: the
`channel` check is the driver's, after decoding, and the driver's tests cover it.
