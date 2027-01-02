# Run a driver and read doctor

A how-to page: one task, start a driver on this host, see that it is running, and stop
it. The driver is the one daemon per host that clients attach to through shared memory;
what it keeps in its directory is [`spec/client-protocol.md`](../reference/client-protocol.md).

## Prerequisites

- A checkout of this repository and the Rust toolchain; `cargo build -p cavalry`
  passes. This page runs the binary from the checkout. [Install
  Cavalry](install-cavalry.md) puts a release's `cavalry` on a host without one.
- On Linux, `/dev/shm` mounted, which it is on every common distribution. The driver's
  directory goes there; elsewhere it goes under the temporary directory, where
  write-back can stall a publisher, and `doctor` says so.
- No other driver on this host for the same user, or a directory of your own for this
  one: `--dir <path>`. A second driver on the same directory is refused with
  `driver-active`, which names the directory and the pid, however close together the
  two were started: the first holds a lock on the directory until it stops. A
  directory of your own is one that is empty or not there yet: a directory that holds
  anything but a driver's files is refused with `not-driver-directory`, and nothing in
  it changes. A log directory (`--log-dir`) inside the driver directory goes under a
  name the driver does not use, such as `log`. The driver directory itself, or a path
  through any name in the table of [`spec/client-protocol.md`, "The driver
  directory"](../reference/client-protocol.md#the-driver-directory), such as
  `publications`, `images`, `clients` or `pid`, is refused with
  `log-in-driver-directory`.

## Steps

1. Start the driver. It needs no arguments and no configuration:

   ```sh
   cargo run --release -p cavalry -- run
   ```

   You will see one line on stderr: `cavalry run: driver started on
   /dev/shm/cavalry-<user> (pid <pid>), recording into
   ~/.local/share/cavalry/log, conductor idle strategy backoff; Ctrl-C or
   SIGTERM stops it`. The directory now holds `counters`, `command-ring` and
   `broadcast-buffer`, and a `publications/` directory appears with the first
   publication.

   To run it elsewhere, give the directory with `--dir <path>`, or set `CAVALRY_DIR`; the
   flag wins. A second driver beside the first needs a directory and a log directory of
   its own, because one driver holds a log directory at a time. On Linux:

   ```sh
   cargo run --release -p cavalry -- run --dir /dev/shm/cavalry-two \
       --log-dir ~/.local/share/cavalry/log-two
   ```

   Elsewhere, give `--dir` a path under the temporary directory, such as
   `/tmp/cavalry-two`. Without `--log-dir` the second driver is refused with `log directory
   locked` while the first one runs. When the first one has stopped, the second starts, and
   records into the first one's log directory.

   The log directory, where recordings go on disk, is `~/.local/share/cavalry/log` by
   default; `--log-dir <path>` or `CAVALRY_LOG_DIR`
   chooses another, and `doctor` checks what it is on (`log-directory-backing`) and
   prints the one a running driver records into (`log-directory-of-driver`). On a
   host with isolated CPUs, run the driver on one of them with
   `CAVALRY_CONDUCTOR_IDLE_STRATEGY=busy-spin`. Two more keys, set together, make the
   driver a member of a cluster: `CAVALRY_CLUSTER_MEMBERS` and
   `CAVALRY_CLUSTER_MEMBER_ID` ([`cluster.members`](../reference/config.md#clustermembers));
   [Run a cluster of three members](run-a-cluster.md) is the page for that, and for
   the `cluster-*` and `cluster.*` lines `doctor` prints on such a driver.
   [The configuration reference](../reference/config.md) lists every key, what it does
   and why its default is not always right. Recording a stream is
   [its own page](record-a-stream.md).

2. In another terminal, read `doctor`:

   ```sh
   just doctor
   ```

   You will see a report whose first line is `cavalry doctor: <directory>, checks run:
   <n>` and whose `driver-heartbeat` line is a `note` saying the driver is running, with
   its pid and uptime. The last line counts failures and warnings; `just doctor` exits 0
   when nothing failed. On Linux the host checks follow: a governor that is not
   `performance` and transparent huge pages set to `always` are warnings, and isolated
   CPUs are a note recommending the busy-spin idle strategy there. A driver on another
   directory is read with `cargo run --release -p cavalry -- doctor --dir <path>`, or
   with `CAVALRY_DIR` set as it was for `run`.

3. Stop the driver with Ctrl-C in its terminal, or `kill -TERM <pid>`. You will see
   `cavalry run: stopping` and then `cavalry run: closed; <directory> stays for doctor,
   and the next driver remakes it`. The directory stays, with −1 in the command ring's
   heartbeat, so that `doctor` can still read the counters of the driver that has gone.

## How to verify it worked

`just doctor` after the stop exits 1 and its first line after the header is `FAIL
driver-heartbeat`, saying the driver closed and what to do: start it again, with the
command that it prints. Starting one again removes the old directory and makes it anew;
`doctor` then reports it running with a new pid.

## Start a driver again

Start it on the two directories that it had, and name both:

```sh
cargo run --release -p cavalry -- run --dir <driver directory> --log-dir <log directory>
```

`cavalry doctor --dir <driver directory>` prints this command with both directories filled
in. Type it as it is printed. Without the two flags, `cavalry run` takes the directories of
the shell that you type it in, and they can be others.

**For a cluster member this matters most.** The command starts the member only in a shell
that sets the member's `CAVALRY_CLUSTER_MEMBERS` and `CAVALRY_CLUSTER_MEMBER_ID`; without
them it starts a driver with no member. In that shell a `cavalry run` with no directory
starts the member on the shell's default log directory. That one is empty, or it is another
driver's. Never start a member on another log directory than it had, but as
[Run a cluster of three members](run-a-cluster.md#prerequisites) says.

Where a message prints `<its log directory>`, it cannot print the path. Find it so:

- **The driver directory is gone, as after each reboot of a Linux host.** Take the path
  from the line that `cavalry run` printed when it started, after `recording into`, or from
  the service or script that started it.
- **The driver directory is still there.** Run `cavalry doctor --dir <driver directory>`.
  Its `log-directory-of-driver` line names the path, or says that it is too long. Then find
  it as in the first case. Put a path with a space or another character that your shell
  reads as its own in single quotes.
- **The log directory was moved.** Give the path where it is now.
- **No driver ran there before.** Leave `--log-dir` out, and the driver takes the default.
  Never do that for a cluster member that has run before.

**If a cluster member has already run on a second log directory,** do not start it on the
first one again. The first one can lack entries that the member acknowledged on the second.
With it the cluster can elect a leader without a committed entry, and that entry is then
lost. `cavalry doctor` cannot tell you that this happened: no counter shows it.

1. Leave the member on the directory that it ran on last. Only when that directory is gone,
   start it on a new, empty one, as the
   [prerequisites of a cluster](run-a-cluster.md#prerequisites) say.
2. Delete neither directory before every member of the cluster runs and has caught up.

If the member has gone back to the first directory already, nothing on this page mends it.
Delete no log directory of any member: the one that it left can hold the only copy of an
entry. [Report the problem](report-a-problem.md).

The rule is in [`spec/cluster.md`, "A member's
start"](../reference/cluster.md#roles-and-the-election).

## When it does not work

- **`driver refused (driver-active)`.** Another driver holds the directory, running or
  starting there, and the message names its pid. Stop that one, or leave it: one
  driver per host is the shape. A driver whose process is stopped, by a debugger or
  `SIGSTOP`, still holds the directory, and the refusal still names it; a driver that
  was killed holds nothing, and the next `cavalry run` takes the directory over.
- **`driver refused (not-driver-directory)`.** The directory is not empty and holds no
  driver's files, so the driver removed nothing there and did not start. The message
  names the directory, how many entries it holds and up to three of their names, the
  entries that are not the driver's first. It is most often a mistyped `--dir` or
  `CAVALRY_DIR`. Give the driver a directory that is empty or not there yet, or the
  default, which needs neither. A directory that a driver used before is taken, even
  after a crash. Only the driver's own names are removed from it, the names in the
  table of [`spec/client-protocol.md`, "The driver
  directory"](../reference/client-protocol.md#the-driver-directory). A log directory
  you keep inside it with `--log-dir`, under a name that is not in the table, such as
  `log`, stays and is never counted. One case is refused: a crash early in a start,
  before the driver made its files, in a directory where you put entries of your own
  beside them. The message names yours first, up to three of them. A file of yours
  under a driver's name, such as a `counters` that is not a driver's, is among them,
  and so is a driver's `publications/`, `images/` or `clients/` that holds a file the
  driver does not make there, such as a `.DS_Store` that Finder wrote. Move out what
  the message names before the driver's names, every entry whose name is not in the
  table, and every file in those three directories that the table does not name, and
  start again.
- **`driver refused (log-in-driver-directory)`.** The driver made nothing, in either
  directory, and did not start. There are two cases, and the message says which:
  - The log directory is the driver directory. A crash while the driver recovers its
    log would leave the log's files beside the driver's, and no later start could tell
    them from files of yours.
  - The path to the log directory goes through a name the driver makes in its
    directory, such as `publications` or `images`. Each start removes that name, and
    the log's recordings with it.

  Give the log a directory of its own with `--log-dir` or `CAVALRY_LOG_DIR`, or the
  default, which needs neither; or keep it inside the driver directory under a name
  the driver does not use, such as `log`. A link there that leads to a log on another
  disk works under such a name too. Two paths to one place count as one: `./d` and
  `d/images`, or a link to the driver directory, are refused the same way.
- **`FAIL driver-heartbeat ... stopped without closing`.** A driver's heartbeat is
  older than ten seconds and is not −1. Either its process was killed with SIGKILL or
  crashed: its counters are still readable, and the next `cavalry run` takes the
  directory over at once and makes its files anew. Or its process is alive and
  stopped or stalled: `cavalry run` then answers `driver-active` with its pid, as the
  first entry says. Or nothing is wrong, and the host's clock was set forward by more
  than ten seconds just then, or the host woke from a suspend that long: the heartbeat
  looks that old until the driver's next cycle, about a millisecond. Run `cavalry doctor`
  again, and the second look is right. A client that connects in that moment is refused
  with `driver-timeout` for the same reason, and its second try is right too. A client
  that is open already stays open. No counter shows such a step yet (work item 285).
  A process or a container that was frozen for more than ten seconds together with its
  driver, and runs on, looks the same to `cavalry doctor`, and the second look is right
  there too. But then the driver can drop a client that is open, when it reads its
  clients' last commands before the client has sent its next one. `client.timed_out`
  counts it, and the program has to connect again (work item 946).
- **A warning per counter.** Every static counter with a non-empty `doctor` text in
  `counters.toml` is reported when it is above 0, with that text, which says what the
  operator does next; [the counters reference](../reference/counters.md) lists them.
- **`WARN driver-directory-backing`.** The directory is on a filesystem that writes back
  to a device, so a publisher's writes to a log buffer can stall on write-back. Set
  `CAVALRY_DIR` to a directory on a tmpfs, `/dev/shm` on most Linux hosts, for the
  driver and every client, or mount one there. On macOS this line is a `note`: there is
  no tmpfs by default, and the default directory is the best there is.
- **`WARN driver-directory-room`.** On Linux. The filesystem under the driver
  directory has less free than the log of one `cavalry:ipc` publication takes: 192 MiB
  and 4 KiB, three terms of 64 MiB and a page of metadata. The driver refuses such a
  publication with error code 12 and counts it in `driver.log_create_failed`, and a
  cluster member's service asks for one when it starts. Doctor says so before a driver
  has run too: where the directory is not there yet it reads the directory above it.
  Docker gives a container a `/dev/shm` of 64 MiB unless it is told otherwise, which
  holds none: start the container with a larger one, `docker run --shm-size=1g`. Or
  set `CAVALRY_DIR` to a directory on a filesystem with room, for the driver and
  every client. Where the filesystem could hold one and is full of others, close the
  publications that are not used: a log's file goes when its publication is closed
  and its linger is over. A filesystem that reports no size, a tmpfs mounted with
  none, has no line.
- **`WARN driver-memory-limit`.** On Linux, for a driver directory in memory. The
  control group of the driver's process, which is how a container's memory limit is
  set, has a limit below those 192 MiB and 4 KiB. The pages of a log in memory count
  against that limit, and where it is passed the kernel can kill a process of the
  group: the driver refuses nothing first. Raise the limit, `docker run --memory`,
  above what the driver's logs take together with the group's processes. Doctor reads
  the limit only where the process that holds the driver directory is listed in its
  own `/proc/locks`, so run it in the driver's container. No line is not a statement
  that there is no limit.
- **`WARN conductor-idle-strategy`.** The conductor busy-spins and no CPU is isolated,
  so it takes a whole core from the clients. Set `CAVALRY_CONDUCTOR_IDLE_STRATEGY` to
  `backoff`, or isolate a core and pin the driver there. The same check notes isolated
  CPUs a backoff conductor is not using.
- **`WARN udp-publication-not-connected`.** A `cavalry:udp` publication whose setup
  frames no receiver has answered: its sender limit is 0, and the publisher reads not
  connected. Check that a subscription on the stream exists on the endpoint's host,
  that its driver receives on that port, and that both drivers run the same version
  ([the sender](../reference/udp.md#the-sender)).
- **`WARN udp-socket-buffers`, the send buffer.** A send endpoint's socket holds a send
  buffer below one datagram of the MTU, 1408 bytes, or on Linux below a burst, the
  sixteen datagrams one `sendmmsg` hands the socket, 22528 bytes. The driver sets no
  send buffer, so this is the operating system's default for a new UDP socket, which
  the host lowered. Raise that default: `net.core.wmem_default` with `sysctl` on Linux,
  `net.inet.udp.maxdgram` on macOS, whose default of 9216 bytes holds a datagram and
  is not a cap. `net.core.wmem_max` caps a buffer a socket asks for, and this socket
  asks for none, so raising it changes nothing here. Then remove every publication on
  the channel, wait the 5 s linger, and add them again: the endpoint's socket is opened
  by the first publication on the channel and closed when the last one's linger ends,
  and a raised default reaches a new socket alone
  ([values](../reference/udp.md#values)).
- **`WARN udp-socket-buffers`, the receive buffer.** The socket's receive buffer reads
  back less than a host that granted the 131072 bytes asked reads back: 262144 on
  Linux, whose `getsockopt` returns twice what `setsockopt` set, and 131072 elsewhere.
  The host capped the ask: raise `net.core.rmem_max` with `sysctl` on Linux,
  `kern.ipc.maxsockbuf` on macOS, then remove the channel's publications, wait the
  linger and add them again, as for the send buffer; on a receive endpoint, whose
  socket a subscription opens, remove the channel's subscriptions and add them again
  instead. `note udp-endpoint` lists every send or receive endpoint with its status,
  its publications or its images, and its two buffers.
- **`WARN udp-interface-mtu`.** On Linux, an endpoint whose address routes over an
  interface with an MTU below 1436 bytes, the stream's datagram of 1408 bytes with its
  IPv4 and UDP headers: the kernel fragments a datagram longer than the interface's
  MTU, and one lost fragment loses the whole datagram, or drops it where fragmentation
  is off, so a stream over a tunnel or a link at 1280 loses frames the receiver then
  NAKs for ever. The finding names the interface and its MTU, read from the main
  routing table and the interface's `mtu` file: the interface that holds the channel's
  `interface=` address when it names one, and the one the endpoint's address routes
  over otherwise. It covers active endpoints with an IPv4 address of their own; an
  IPv6 endpoint and a receive endpoint bound to every address are not checked in this
  version. Raise the interface's MTU to 1436 or more, or route the endpoint over an
  interface that carries the stream; the stream's MTU has no key in this version
  ([values](../reference/udp.md#values);
  [Publish between two hosts](publish-between-two-hosts.md)).
- **`WARN udp-image-loss`.** An image whose `image.hwm_position` is past its
  `image.rebuild_position`. The high-water mark is the furthest byte a datagram or a
  heartbeat has named; the rebuild position is the end of the frames that are all
  there behind it; the bytes between the two, which the finding counts, are a gap on
  the wire, and the image's subscribers stop at it. The receiver sends a NAK for the
  gap every 100 µs until the sender mends it: `receiver.gaps_detected` and
  `receiver.naks_sent` rise on this host, `sender.retransmits_sent` on the sending
  one, and the finding goes once the rebuild position reaches the high-water mark. A
  rebuild position that stands still while the NAKs go on is a gap the sender no
  longer holds, outside its resend window: `sender.naks_ignored` rises there, and the
  image times out after 10 s without an accepted datagram or heartbeat
  (`image.timed_out`). Look at the link and at the socket buffers on both hosts, the
  `udp-socket-buffers` entries above
  ([the receiver](../reference/udp.md#the-receiver)).
- **`WARN udp-subscription-no-image`.** An active receive endpoint with no image, so
  the subscriptions on it read nothing. Either no sender's setup frame has reached the
  port for a stream a subscription wants, or the stream it had ended and its image
  went while the subscription stayed. The finding prints `image.created` and
  `image.ended`, which are driver-wide: they count every receive endpoint's images
  since the driver started, and the counters file holds no count per endpoint.
  `image.created` 0 is a stream that has reached no receive endpoint on this driver.
  `image.created` above 0 with `image.ended` at it is a stream that came and ended on
  a receive endpoint here, the next stream from its sender creating a new image by
  itself; which endpoint it was, the file does not say. So with more than one receive
  endpoint, or a stream that ended before, the checks for a stream that never came
  still apply to this endpoint: that the sender's channel names this host and port
  and its stream id matches the subscription's, that the port is open between the
  hosts, and that both drivers run the same version; a rising
  `receiver.setups_unwanted` is a sender on another stream id, and a rising
  `receiver.dropped_frames` is a peer of another version
  ([the receiver](../reference/udp.md#the-receiver)). `note udp-endpoint` calls an
  endpoint that is closing with nothing on it an endpoint, since it could have been
  either kind.
- **The directory vanished under a running driver.** `doctor` reports `FAIL
  driver-directory ... no driver directory` while the driver and its clients run on,
  since their mappings outlive the unlink, and a new client is refused with `no driver
  at <dir>`. On Linux the usual cause is logind: when a user's last session ends and
  the user does not linger, it removes every POSIX shared-memory object the user owns
  (`RemoveIPC=yes` in `logind.conf`, the default), which is the driver's files under
  `/dev/shm`. A driver run as a service under a normal user needs `sudo loginctl
  enable-linger <user>`, as [Set up a soak host](set-up-a-soak-host.md) does, or
  `RemoveIPC=no`. Stop and start the driver afterwards: recovery rebuilds the stop of a
  recording that was live.
- **`configuration refused (invalid)`, exit 2.** A key was set to a value it does not
  take, `CAVALRY_CONDUCTOR_IDLE_STRATEGY=spin` for example; the message names the
  values the key takes and the default. Nothing started, and no directory was touched.
