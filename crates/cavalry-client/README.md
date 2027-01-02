# cavalry-client

The client API implementation, re-exported by the `cavalry` crate. Data plane.

## What this does

- Attaches a process to the driver through shared memory and creates publications (a
  handle for writing one stream) and subscriptions (a handle for reading one stream,
  possibly from several publishers) on channels such as `cavalry:udp?endpoint=host:port`
  and `cavalry:ipc`. IPC and UDP are the same API.
- Waits for a driver that is still starting. `Cavalry::connect` on a directory whose
  command ring is there while one of the driver's three files is missing, empty or
  `not-ready` reads the directory again every 10 ms, for up to the driver timeout,
  10 s, so a client started right after its driver connects with no retry of its own.
  A driver that died while it created its files is `driver-gone` at that bound. The
  wait is for an unfinished file alone: a directory with no command ring is
  `not-found` at once, and one a stopped driver left is `driver-gone` at once (ADR
  0072).
- Publishes by claim and commit: claim a slice of the log buffer, write into it in
  place, commit it. Nothing is allocated per message, and a codec encodes straight into
  the claimed slice.
- Delivers to the subscriber's fragment handler as a view into mapped memory, one image
  per connected publisher. `Subscription::poll` reads every image in turn;
  `Subscription::bounded_poll` reads one image, the one of a session, and no frame
  that begins at or past a limit position, for a stream that may be read only as far
  as something else has got, as a cluster's service reads its log no further than the
  commit position (ADR 0066).
- Lets a handler leave a fragment unread: `Subscription::controlled_poll` hands each
  fragment to a handler that returns an `Action`. `Action::Continue` takes the fragment
  and goes on, `Action::Break` takes it and ends the read of that image, and
  `Action::Abort` leaves it at the image's position, so the next read hands the same
  fragment over again. A reader that must offer what it reads on a publication that
  is back-pressured aborts, and its own publisher is then held at its window: nothing
  is buffered between the two (ADR 0114).
- Returns back-pressure as a result code when the receiver window or the log buffer is
  full. The caller decides what to do; the driver never buffers more.
- Says when its client is gone. Once the client is closed, by `close` or because the
  driver went, every claim and offer on a publication is `Offer::Closed` before
  anything is reserved, so no frame lands past the stream's end, and every poll of a
  subscription is `Fault::Closed`. A publication past the driver's bound, 1,024 handles
  of every client together, is refused by the driver with error code 10, and closing a
  handle makes room for the next add. A subscription past the driver's bound, 1,024 of
  every client together, is refused by the driver with error code 10, and one dropped
  just before leaves its place to the next add at once. A subscription the client
  cannot hold, from a driver past that bound, is refused with `subscriptions-full`; it
  is never left open without its images.
- Stays open when an image comes and goes before its conductor has read the image's
  announcement. The driver keeps an announced image's log and position counter for
  1 s, so a publication added and removed at once, or a replay that fails at its
  first frame, reaches the subscription as an image that came and ended. A client
  that reads the announcement later than that does not add the image: the
  subscription's next poll returns `Fault::Image` with the reason `Fault::GONE` and
  `NULL_POSITION`, once, which says that frames published after the join, if any,
  were not delivered, and the subscription and the client go on (ADR 0078).
- Tells a subscription when an image goes before its stream was read to its end: a
  poll returns `Fault::Image` with the reason `Fault::UNREAD` or
  `Fault::END_NOT_SEEN`, and the position that was read to. An image that went with no
  fault was read whole once a poll has returned no fault, since each poll
  returns one. It is a report and no end: the program polls on (ADR 0220).
- Hands a subscriber no message of a later term as the next one. A process that was
  stopped for longer than the client liveness timeout, 10 s, may poll before it learns
  that the driver went on without it. Such a poll returns `Fault::Image` with the reason
  `Fault::TERM`, and nothing of the later messages. When the process was stopped inside
  its handler the reason is `Fault::OVERWRITTEN`: what that poll delivered of the image,
  from the fault's position on, may not be what was published, and the program has to
  check what it did with it. The client is closed next; connect a new one. Reads that
  fail are counted in `client.rejected_frames`, which the client adds at the first one,
  for a client that was not timed out (ADR 0232).
- Tells a subscription of every image the driver could not make for it, its images
  registry of 2,048 or its counters file full: the subscription's next poll returns
  `Fault::ImageRefused`, `image-refused`, with how many were refused since the poll
  before and the driver's latest code, and the subscription, its other images and the
  client go on. A committed log holds such a refusal until its replay's image joins,
  when the refusal was another session's, or until the replay ends or 5 s have passed
  since the open with the image not joined: the log then ends on the refusal
  (ADR 0190).
- Lets a `cavalry:udp` publication choose the term length of its log:
  `|term-length=<length>` on its channel, a power of two from 65536 to 67108864 written
  in bytes or with `k`, `m` or `g`, as `|term-length=1m`. The log is three terms,
  resident from its creation, so a channel that names none holds 48 MiB and one that
  names `64k` holds 196 KiB; `Publication::max_message_length` is the term ÷ 8 and the
  publication window is half the term. Name a term that holds what the publisher
  writes in 16 milliseconds at its fastest: 64 KiB for 4 MiB a second, 1 MiB for 64 MiB
  a second. A subscription's channel names none, since an image takes its sender's
  (ADR 0099).
- Gives a publication on a control channel,
  `cavalry:udp?control=<host>:<port>|control-mode=manual`, its destinations:
  `Cavalry::add_destination(publication.registration_id(), "cavalry:udp?endpoint=<host>:<port>")`
  and `remove_destination` with the same string, each answered by the driver, so that
  the sender sends every datagram to each destination, multi-destination cast (ADR
  0053); `|fc=min` on the control channel lets the slowest destination's receiver pace
  the sender.
- Appends to a recorded `cavalry:udp` stream that nobody receives yet, when the
  publication's channel names `|ssc=true`: a live recording of the publication then
  connects it, so `offer` and `try_claim` succeed with no receiver, and are back
  pressured by the recorder alone. A receiver that joins later is given the stream
  from where the sender stands, and what came before is in the recording, for
  `Cavalry::start_replay`. Without the key a `cavalry:udp` publication is connected by
  a receiver, recorded or not (ADR 0098).
- Records a stream to the durable log: `Cavalry::start_recording(channel, stream_id)`
  asks the driver to record the stream's live publication and returns a `Recording`
  whose `position()` and `synced_position()` read the recorder's two counters;
  `Cavalry::stop_recording(id)`, or `Recording::stop(&mut client)`, stops it from any
  client. `Cavalry::sync_recording(id)`, or `Recording::sync(&mut client)`, has the
  recorder sync what it has written of the recording at once, where its own sync runs
  once a second, and returns when the sync has: a program that acknowledges what it
  recorded waits for one sync, not for the next second, and acknowledges up to
  `synced_position()`, which a failed sync leaves below what was written.
  `Recording::request_sync(&mut client)` asks for the same sync and does not wait for
  the answer, for a caller that must not block; it allocates nothing (ADR 0069). The
  recording is the driver's:
  it outlives the client, and dropping the handle stops nothing (ADR 0025).
  The client follows the stop of each recording it started, whoever stopped it:
  `Recording::stop_position()` is `None` while the recording is live and its stop
  position after the driver's `recording stopped`, and from then on both positions are
  that position. A sync that returned success covered it: the catalog's stop, or,
  when the stop's own writes or syncs failed or a sync of the recording failed
  before it, the position last synced (ADR 0064, ADR 0065). The
  driver frees a stopped recording's counters and gives their
  records to other counters a second later, so each read checks that the record is
  still the recording's, and a position is never another counter's value. A client
  follows 1,024 recordings at most, the driver's own bound.
- Reads a member's committed log on a stream the caller names:
  `Cavalry::committed_log_on(stream_id, position)` is `committed_log` below on another
  `cavalry:ipc` stream. A cluster member's consensus module reads its own log so, on
  the log replay stream, `LOG_REPLAY_STREAM_ID`, 103, so that its replay and a
  service's never reach each other's subscription (ADR 0116).
- Reads a cluster's committed log for a service: `Cavalry::committed_log(position)`
  returns a `CommittedLog` once the driver hosts a cluster member that has a recording
  of its log, and `CommittedLog::poll` hands over every entry a quorum of members
  holds, in order, each once, with its position. The log is read from the member's
  own recording through a replay that follows it, on the leader and on a follower
  alike, and no further than the member's commit position, which is taken only while
  the member's counter still names the live recording it named when the log was
  opened (ADR 0066, ADR 0103). A member's
  log is one recording or several in a row, which the member lists in a file in its
  driver directory: a handle replays the one that holds the position it was opened
  at, is ended at that recording's stop, and the log opened again at
  `CommittedLog::position()` is the next, so a service reads every entry once, in
  order, across them. With no file the call loads the member's counter again, and
  opens the live recording only when the counter still names it: a member that
  writes no file is of an earlier version, and one that has closed has stored −1
  there before it removed its file (ADR 0103). A service may
  start before its member, with it or after it, at position 0 or where it stopped.
  It reads until `CommittedLog::is_ended()`, and then three calls say whether it was
  given every entry below its bound: it was when all three return `None`. If the
  driver's replay of the recording failed, `CommittedLog::failed_at()` gives the
  position it failed at, and the entries from there on were not delivered. If the
  driver removed the replay's image, 5 s after the replay ended, before the service
  read it, `CommittedLog::withdrawn_at()` gives the position where the undelivered
  entries begin. If the client's own read of the replay's image stopped on a fault,
  the poll that met it returned the fault, and `CommittedLog::faulted()` gives it
  from then on, for as long as the handle is held (ADR 0080).
- Holds a session with a cluster: `Cavalry::connect_cluster(members,
  response_channel)` takes the members string the cluster was started with and a
  channel of this client's host, `cavalry:udp?endpoint=<host:port>`, for the cluster's
  answers, one that no other open session uses (ADR 0230). A member the string marks `standby` is asked as any other is, and
  redirects as a follower does (ADR 0134). It asks one member after another, follows a redirect to the leader, and
  returns a `ClusterSession` once the leader has opened the session, or a
  `ClusterError` that says what to do: the leader's refusal with its reason, a
  cluster of another protocol version, a members string that fails a check, or no
  answer in 20 s. The connect takes no session message from the response channel: a
  reply that a service sent the session before the leader's answer arrived stays
  there, and the session's polls hand it over (ADR 0118).
  `ClusterSession::offer(message)` sends the leader a message of one
  frame, 1,344 bytes at most on the default MTU, with back pressure returned as
  `Offer`. `ClusterSession::poll(handler, fragment_limit)` hands over the cluster's
  replies, each with a `ReplyHeader`, the leadership term of the entry it answers
  and the cluster's time, in the order one service sent them. The terms of the
  replies handed over never fall: a stale reply, one of a term below that of a
  reply the session has handed over, is passed over and counted, in
  `cluster.replies_stale` on this client's driver and in
  `ClusterSession::stale_replies()`. It reaches a client only around a change of
  leader. Once a program has read a reply of a term, it reads no reply to an entry
  of an earlier term: where its service answers each message at the message's own
  entry, a message it offered in an earlier term that has no answer yet has none
  coming, and it sends the message again (ADR 0121).

  A missing answer does not say that the message is not in the log. A message sent
  again can be there twice, and a service then applies it twice. So a program and
  its service see to this themselves:

  - The message has an id that no other message of any client has, and goes with
    the same id each time it is sent. The id is part of the message's own bytes,
    and of the answer's: no call takes one.
  - When an id comes again, the service gives its answer again and does not apply
    the message again. A service that is silent instead leaves the client without
    an answer for ever.
  - What the service keeps for this is part of its state, its snapshot included,
    and has a bound. No bound may let it forget in a way that applies a message
    twice. When it cannot tell, it says so, and does not apply the message.

  One way that holds this: the id is a name that no other client has and a number
  that rises with each message. The name is the program's own and not the
  session's id, since a program that connects again has another session. The
  number goes on rising when the program starts again. Otherwise a new message is
  taken for an old one: it gets the old answer and is not applied.

  A program that sends a message again after it has started again has stored the
  message and its number before it first sent it. A message sent under a second
  number is a new message, and can be applied twice: after the answer that the
  service cannot tell, too.

  The service keeps, for each client, a fixed number of ids, each with its answer,
  and the highest number it has let go. It lets go of the lowest number first. A
  message whose id is not kept is new when its number is above the highest let go,
  also when a higher number was applied before it: an earlier message can be lost
  and a later one committed. When its number is not above it, the service cannot
  tell. The number of clients is fixed as well, and the service refuses a name
  beyond it: to forget a client is to apply its repeated message twice. Both fixed
  numbers are the same beside every member. Otherwise one member's service applies
  a message that another's cannot tell, and their states differ.

  The client sees to it that the numbers from its lowest unanswered one to its
  newest are no more than the ids the service keeps for it. With 8 kept and number
  5 unanswered, it sends up to 12 and waits. Otherwise the service can let go of a
  number that the client still sends again.

  No example does this yet: work item 863 brings one.

  `poll` is the session's duty cycle too: it sends a
  keepalive when 500 ms have passed since the session last sent anything, turns the
  session to a new leader when the cluster elects one, and closes it when the cluster
  says so, after which `closed()` gives the reason. A session whose leader is lost,
  which it knows by the leader's image going from its response channel, waits 20 s
  for the member that leads next to say so, and then closes itself with the reason
  `NO LEADER`. A program calls `poll` at least
  every 500 ms: the leader closes a session it has heard nothing from for 10 s. The
  session holds a publication to every member from the connect on, so nothing in
  `offer` or `poll` allocates or sends the driver a command. `offer` reads no clock:
  the next `poll` counts the message as sent, for the keepalive, and a poll reads the
  clock once. A message `offer` accepted is on its way, not committed: a program that
  must know asks its service to reply (ADR 0117).
- Runs a cluster's service: `Cavalry::cluster_service()` returns a `ClusterService`
  beside the cluster member on this client's driver, and
  `ClusterService::poll(client, handler, fragment_limit)` reads the member's
  committed log from its start and hands over each entry as an `Entry`, a session's
  message, a session's open or close, or a term's first entry, with its position, its
  term and the cluster's time, which is the one clock a service reads. The handler
  answers a session with `Replies::reply(session_id, payload)`, one frame, 1,344
  bytes at most: any session that is open at the entry, which a session is from its
  own open event to its own close event, both included. Every member's service runs the same handler on the same entries
  and one of them sends: the service beside the member that led the entry's term,
  which the log names, and only while that member's counters say it leads the term
  still. A member that holds an election, follows another or leads a later term
  has a service that sends nothing for the earlier term's entries, so no reply of
  a term comes minutes after the next leader's service has answered; the replies
  to the entries a leader's service had not read at the change are lost, and a
  client sends again. A session's replies are in order from one service, and there
  is no order between the services of two terms' leaders (ADR 0118); the client's
  session hands over none that goes back a term (ADR 0121). The others
  are answered `Reply::NotAnswering`, and so is a
  service for the entries its member held before the service first read its log, so
  that a service that starts again answers no client twice. A reply the client's
  channel does not take is `Reply::Retry`: the handler returns `Action::Abort` and
  is handed the entry again, so it replies before it changes its state. An entry
  handed over again makes its replies again, in the same order, and the service
  offers each to its session once: what an earlier handling sent or dropped it
  does not offer again, so no client reads a reply twice. A reply over 1,344 bytes
  is `Reply::TooLong` at every handling and takes no place among those. A service
  waits so for one client no longer than 500 ms, the keepalive interval. After that
  the reply is `Reply::Dropped`, counted in `cluster.replies_dropped`, and each
  reply to that client is dropped at once until its channel takes one. Nothing in
  `poll` allocates for an entry or a reply, and its commands to the driver are at a
  session's opening, at a change of the term's leader and at a recording's end
  (ADR 0118). A service ends when its client closes, as when its member's driver
  stops: a poll of a closed client is one error,
  `ClusterError::Client(ClientError::Closed(reason))`, whatever the service held and
  whatever the poll was doing when it met the close, so a program's loop ends on
  that error and needs no other look at its client, as
  `crates/cavalry/examples/adder-service.rs` does, and `ClusterService::close` at
  that client is `Ok`: a driver that is gone cannot be told (ADR 0155).
- Takes a snapshot of a service's state: the leader asks every member for a
  snapshot with an entry of the log, which a service hands its program as
  `Entry::Snapshot`. The poll that hands it over ends after it, so the program's
  state is then its state at that position, the same beside every member, and
  `ClusterService::snapshot_due()` gives the position.
  `ClusterService::snapshot(client, state)` takes the program's state as bytes,
  1 GiB at most, before the next poll. It writes them, with the sessions that are
  open at that position, to a recording of its own through the member's driver,
  stops the recording, checks that it stopped at the end of what was written, and
  tells the member, which lists the snapshot. The call waits for the driver: 31 ms
  at the median on a laptop and 74.2 ms at the most, a service's first snapshot,
  which then added its counters and its two publications; for a state of 64 MiB,
  51 ms at the median and 60.1 ms at the most. Since ADR 0168 a first snapshot
  adds one publication, the one its snapshots are recordings of, and that
  longest call has not been measured again. `Ok(false)` says that
  the member already lists a snapshot of that position, and nothing was written. A
  step of the snapshot's own that makes no progress for a second ends the snapshot
  with `ClusterError::SnapshotFailed`, which names the step and what to check,
  counted in `cluster.service_snapshots_failed`; nothing committed is lost, and the
  service reads on. An add or a command that the driver does not answer waits the
  response timeout, 10 s, and not that second. A command the driver refuses or
  does not answer, the publication of its snapshots at its first snapshot among
  them, is `ClusterError::Client` and is counted there too. The service's counters
  were added when it first opened its member's log; a snapshot adds first any that
  the driver refused then, and a failed add of one is the one failure that is not
  counted. A
  program that takes no snapshots reads on at an `Entry::Snapshot` as
  it does at an `Entry::Other`, and one that matches every entry by name gives
  `Entry::Snapshot` an arm that does nothing, as
  `crates/cavalry/examples/adder-service.rs` does. A service written through the C
  ABI takes and restores its snapshots too (ADRs 0146 and 0149).
- Gives a service's program timers (`spec/cluster.md`, "The service", "Timers";
  ADR 0151). While it handles an entry the program calls
  `Replies::schedule_timer(correlation_id, deadline)`, with any id it chooses and a
  deadline in the cluster's time, the clock of `Committed::timestamp`, and
  `Replies::cancel_timer(correlation_id)`. When the deadline has come the leader
  appends a timer event, and the program is handed `Entry::Timer` with that id:
  once, at one position beside every member, never before its deadline and never
  after its cancel, whatever timer events the log holds. The service decides that
  from the log alone, so a replay hands over the same timers at the same entries.
  A handler that answers `Action::Abort` is handed its entry again with every
  timer as it was before that handling. A service holds at most 1,024 pending
  timers, and a schedule of another id beyond them is refused with `TimersFull`,
  beside every member alike: a program with more deadlines than that keeps them in
  its own state and schedules one timer for the earliest. A timer that repeats is
  scheduled again by the handling of its own `Entry::Timer`. The calls send
  nothing and wait for nothing. After a poll's entries the service tells the
  member on its driver what they changed, on the consensus module stream, for as
  long as the stream takes its messages, and every pending timer again each
  second, so that a member that started again, or one that leads next, holds
  them: 2,048 messages in a poll at the most, the poll after a refresh of a full
  table. The service adds that publication, after its five counters, in the poll
  that first opens its member's log, before that poll's entries, so telling the
  member of a timer sends the driver no command, a program's first timer included
  (ADR 0168). A driver that refuses the publication is that poll's error, and the
  service asks again at its first poll a second later (ADR 0159, ADR 0168). The
  pending
  timers are in the service's snapshot and come back with `restore`. A program
  that schedules none pays a few compares for each entry and for each poll, and
  no copy, no clock's reading and no message. `cluster.service_timers`,
  `cluster.service_timer_events_passed_over` and
  `cluster.service_timer_cancels_dropped` count it. A program schedules its first
  timer only once every member of its cluster, with the service beside it, runs
  version 2 of the cluster protocol or a later one, and from that entry on no member is stepped
  back: a service of version 1 hands its program no timer, so the two would
  compute two states from one log (`spec/cluster.md`, "Versions and the upgrade"). A service
  written through the C ABI has the same timers at version 7 of the ABI
  (`cavalry_cluster_service_schedule_timer`; ADR 0157), and so has the service of
  each of the five clients (each client's README, "A service's timers").
- Starts a service from its snapshot: `ClusterService::restore(client)`, called
  before the first poll, asks the member for the newest snapshot of a service that
  it lists, plays its recording back through the member's driver, and answers
  `Restored::State(state)`, the program's state as the program gave it. The service
  then holds the sessions that were open at the snapshot's position, and its polls
  read the log from that position and no entry below it. `Restored::FromStart` says
  that the polls read from position 0: the member lists no snapshot of a service,
  or the service could not take the one it lists, which
  `cluster.service_snapshots_passed_over` counts. `Restored::NoMember` says that
  the driver hosts no member with a log yet, and the program asks again. Any
  refusal of the driver's but one for the snapshot's recording, error code 21 or
  23, is the call's error, a registry at its bound, code 10, among them: the
  service has not started, and the program asks again. A program that never calls
  `restore` reads its member's log from position 0, as before; through the C ABI
  the call is `cavalry_cluster_service_restore` (`spec/c-abi.md`, "A service's
  snapshot and its start"; ADR 0146). Such a program needs its member's whole log:
  the member's `cluster.log_purge_position` rises once the service takes
  snapshots, also beside a program that never calls `restore`. For the entries of
  the term its snapshot was taken in, a service that started from one answers on
  its member's counters alone: a member that says it leads a term is the member
  that term's first entry names (ADR 0132).
- Holds a recording the driver arms: `Cavalry::arm_recording(channel, stream_id)`, on a
  `cavalry:udp` stream with a subscription and no publication or image yet, returns
  an `ArmedRecording`, and `ArmedRecording::poll()` returns the `Recording` once the
  driver has started it with the stream's next image, at the image's join position, so
  that every frame of the image is recorded (ADR 0059). This is the order a cluster
  follower needs: subscribe, arm, then the leader's first frame. The driver drops an
  armed recording when the stream's last subscription goes, and `poll()` then returns
  its error, code 20. `Cavalry::start_recording` on such a stream returns
  `ClientError::RecordingArmed`, reason `recording-armed`, and holds nothing, while
  the driver keeps the armed recording.
  `Cavalry::truncate_recording(id, position)`, `purge_segments(id, segment_base)` and
  `purge_recording(id)` cut, purge and delete a stopped recording; a live one, one a
  replay reads or one under another of the three is refused with code 24 (ADR 0031).
- Plays a recording back: `Cavalry::start_replay(recording_id, position, length,
  stream_id, channel)` asks the driver for a replay onto a stream a subscription of this
  or any client reads as any stream, its image's positions the recording's, and returns
  a `Replay` whose `position()` reads the replayer's counter and whose `ended()` says
  where and why it ended once `replay stopped` has arrived. Between the end and that
  event `position()` is the last one read, and never the value of the counter that the
  driver gave the record to. `Cavalry::stop_replay(id)`,
  or `Replay::stop(&mut client)`, ends it from any client, and dropping the handle stops
  nothing (ADR 0030). `Image::position_of(&header)` is a frame's position in the
  recording, and `Image::positions()` the same arithmetic as a value a handler holds; a
  padding frame moves the position and is handed to no handler. The client follows the
  end of every replay it started while the handle lives, as many as the driver allows
  live at once; one more is refused with `replays-full` and stopped again, and a start
  while 16 starts wait for the client's own conductor is refused with
  `replay-queue-full` before anything reaches the driver.
- Adds a counter the client owns: `Cavalry::add_counter(type_id, key, label)` has the
  driver allocate a record of its counters file, of a type `counters.toml` gives the
  scope `client`, and returns a `Counter` that alone writes the value, with a release
  store for a position another process loads. `cavalry doctor` and every reader of
  the file see it. The driver frees it when the `Counter` is closed or dropped and
  when the client closes or is timed out, and a `Counter` stores nothing once its
  client is closed, since the record may be another counter's by then
  (`spec/client-protocol.md`, "Commands"; ADR 0062).
- Keeps its conductor working on a machine that loses a timer's wake-up. A client
  has one thread of its own, its conductor, which idles in a park of at most 1 ms. On
  macOS a client starts a second thread, its watch, which parks a tenth of a second
  at a time, and each of the two unparks the other when its park is more than 200 ms
  overdue: on one Mac the system loses about one timer wake-up in 40 million, and a
  conductor that was held sent no keepalive until its driver timed the client out.
  A park so ended is counted in a counter the client adds for itself at the first
  one, `client.conductor_parks_overdue`, keyed by the client's id, which `cavalry
  doctor` explains. On other systems a client has no watch (ADR 0177).

- Says when it has stopped writing a counter, so that the driver never gives a record
  to another owner while a thread here may still store into it. A subscriber stores
  its image's position after each poll, and learns that the image ended, or that its
  client was timed out, from an event another thread reads; a process that was
  stopped stores when it is continued. So every handle on a record this client writes
  is one type, `Owned`, which stores the record's release word, the last store to
  the slot, when its owner gives it up: a subscription on the thread that polls, when
  it takes an image out; a counter when it is closed; any handle when it is dropped.
  The client also holds a lock for its life on a file of its own in the driver's
  directory, `clients/<client id>.lock`, by which the driver learns that nothing of
  a client that closed or was timed out is left. It makes that file through a handle
  on `clients/` that it opened before it mapped the driver's files, so the file, the
  client's id and everything the client has mapped are one driver's, whatever driver
  has started in the directory since. A client that cannot make and lock its file
  does not attach, and says which file. A program has nothing to do for
  either. One thing follows for it: a client that was closed gives its counters'
  records back when everything made from it is dropped, so drop a closed client's
  subscriptions and counters with it (`spec/client-protocol.md`, "The records a
  client writes"; ADR 0179).

## What it must never do

- Lie about delivery (invariant 1). A stream is ordered; a message is delivered once, or
  its absence is reported to the subscriber.
- Store into a counter's record after it has stored that record's release word, or
  through a second handle on it. A handle on a record this client writes is not
  `Clone`.
- Allocate, lock, make a syscall, await or panic per message (invariant 2). The path
  from claim to the fragment handler is judged at p99.99 and max, never at the mean.
- Allocate for another client's image. The driver announces every image to every
  client of its directory, and a client's conductor copies nothing from an `available
  image` whose subscription is not its own, so one program's subscriptions cost its
  neighbours no allocation (`tests/foreign_image_allocations.rs`).
- Absorb back-pressure. It is explicit and returned to the caller, never hidden behind a
  growing buffer (invariant 3).
- Rename a concept. Publication, subscription, image, session, position and back-
  pressure keep the names in the glossary.

## Example

One process publishes and subscribes through the driver on this host: this is the
ten-minute path's program without its recording and its UDP step, and the crate's
doctest. `cavalry run` in another terminal is the usual driver; the doctest embeds one.

```rust
use cavalry_client::{Cavalry, Offer};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // A driver of our own for the doctest; `cavalry run` is the usual shape.
    let dir = std::env::temp_dir().join(format!("cavalry-client-readme-{}", std::process::id()));
    let log_dir = dir.with_extension("log");
    let driver = cavalry_driver::Driver::start(&dir, &log_dir)?;

    // `Cavalry::connect()` reads CAVALRY_DIR or the default directory; this names one.
    let mut client = Cavalry::connect_to(&dir)?;
    let mut subscription = client.add_subscription("cavalry:ipc", 1001)?;
    let mut publication = client.add_publication("cavalry:ipc", 1001)?;

    // Publish by claim and commit: write in place, nothing copied, nothing allocated.
    // Until the driver has made the subscription's image, it answers `not-connected`.
    // The subscription takes the image on a later poll, so a poll right after the first
    // accepted claim can deliver nothing; nothing is lost, and the loop below polls
    // until the message arrives. `Subscription::poll` says how to wait for the image.
    loop {
        match publication.try_claim(5) {
            Ok(mut claim) => {
                claim.body().copy_from_slice(b"hello");
                claim.commit();
                break;
            }
            Err(Offer::NotConnected | Offer::BackPressured | Offer::AdminAction) => {
                subscription.poll(|_, _| {}, 1)?;
            }
            Err(other) => return Err(other.into()),
        }
    }

    // Subscribe by polling: each fragment is a view into the log, with its header.
    let mut received = None;
    while received.is_none() {
        subscription.poll(|body, header| received = Some((body.to_vec(), header.session_id())), 10)?;
    }
    let (body, session) = received.unwrap();
    println!("received {:?} from session {session}", std::str::from_utf8(&body)?);

    publication.close()?;
    subscription.close()?;
    client.close()?;
    driver.close()?;
    std::fs::remove_dir_all(&dir).ok();
    std::fs::remove_dir_all(&log_dir).ok();
    Ok(())
}
```

Running it prints one line, such as `received "hello" from session -1716223105`. A
directory with no driver is refused with what to do:

```text
client refused (not-found): no driver at /tmp/nowhere; set CAVALRY_DIR to the directory of the driver to use, or start one with `cavalry run --dir /tmp/nowhere --log-dir <its log directory>`. A first driver needs no --log-dir; never start a cluster member on another log directory than it had; see https://appshapes.github.io/cavalry/0.1.0/how-to/run-the-driver.html#start-a-driver-again
```

## What to read next

- [`spec/client-protocol.md`](../../spec/client-protocol.md): how a client attaches, the
  commands it sends, the events it reads, and the timeouts its conductor keeps; and
  [ADR 0021](../../docs/decisions/0021-shape-the-client-api-with-a-conductor-thread-and-no-lock.md), the shape
  of this API and why its two threads share no lock.
- [`spec/log-buffer.md`](../../spec/log-buffer.md), "Claim, commit and abort" and
  "Reading": what a publication and a subscription do with a log.
- [Configuration](../../docs/reference/config.md): `CAVALRY_DIR`, the one key a client
  reads; and [`cavalry-driver`](../cavalry-driver/README.md), the driver it attaches to.
