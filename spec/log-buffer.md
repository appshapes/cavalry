# Log buffer, version 1

The log buffer is the shared-memory file that carries one publication's stream between
processes on one host: three term buffers that publishers fill with frames and
subscribers read in place, and a metadata page that says where the stream is. The
driver creates it and keeps it healthy; publishers write it; subscribers read it
(ADR 0013; `docs/glossary.md`). Every field below names its writer, its readers
and the bound a reader checks (ADR 0010), and every field that one party writes and
another reads in its hot loop has a 128-byte slot of its own (ADR 0011). The frames
inside a term are `spec/frame.md`. Version 1 adds a third type, the image, whose terms
the driver's receiver fills from the wire (`spec/udp.md`, "The receiver"), and the
receiver window length in the header (ADR 0040); every version 0 byte is unchanged, and
a reader of version 1 reads a version 0 file as a version 1 file whose receiver window
length is 0.

## File

The file is named `publications/<correlation id>.logbuffer` in the driver's directory,
or `images/<correlation id>.logbuffer` for an image, where the correlation id is the
decimal value of the header field below. It has four
regions, in this order:

| Region | Offset | Length | Holds |
| --- | --- | --- | --- |
| term 0 | 0 | term length | the terms whose term count is 0 modulo 3 |
| term 1 | term length | term length | the terms whose term count is 1 modulo 3 |
| term 2 | 2 × term length | term length | the terms whose term count is 2 modulo 3 |
| metadata | 3 × term length | 4096 | the tables below |

The file length is exactly 3 × term length + 4096 bytes, and the term length is a
power of two from 65536 to 1073741824, so each term begins at a multiple of its own
length and a reader finds the metadata page from the file's size. Integers are
little-endian (`spec/README.md`). Offsets in the metadata tables are from the start of
the metadata page.

A log that the driver cannot create leaves no file. The driver creates the file,
sizes it, maps it and makes every page of it resident (ADR 0027) before it publishes
the header. Where one of those fails after the file exists, as where the directory's
filesystem has no room for the log, the driver removes the file before it answers:
with error code 12 for a publication or a replay (`spec/client-protocol.md`,
"Commands"), or with the refusal of an image to its receiver (`spec/udp.md`, "The
receiver"), and one more in `driver.log_create_failed` either way. So the room the
file had taken is the filesystem's again, and nothing is left behind however often
the log is asked for, each ask under a correlation id of its own, a client's for a
publication or a replay and the conductor's for an image, and so under a file name
of its own (ADR 0172). Two files stay. One that is already at the path fails the
creation, is not the driver's to remove, and is whose it was: a replay's
correlation id that is a live publication's leaves that publication its log. And
one that the driver cannot remove either, as in a directory made read-only after
the file was created, stays until the driver's next start in that directory, which
removes whatever the directory held. On Linux the step that fails where a
filesystem has no room is the first after the file's creation: the driver asks the
filesystem for the room of the whole file before it maps it. On a tmpfs, which
the default driver directory is on wherever `/dev/shm` exists, no page of a mapping
is then touched that the filesystem cannot back. That is so on a kernel with the populate advice and on one
before 5.14 without it, where a touch of such a page was a bus error and the end of
the driver (ADR 0175).

## Header

The first 128 bytes of the metadata page. The creator writes every field, then the
magic last with a release store; a reader loads the magic with an acquire load before it
reads anything else, and eight zero bytes mean `not-ready`. The header never changes
after the magic is written, and a reader re-reads it through its final mapping and
treats a difference as `changed` (ADR 0010).

| Offset | Size | Field | Type | Writer | Readers | Bound |
| --- | --- | --- | --- | --- | --- | --- |
| 0 | 8 | magic | bytes | the creator, last, with a release store | everyone, first, with an acquire load | the bytes `43 56 4C 59 4C 4F 47 42` (`CVLYLOGB`) |
| 8 | 4 | version | i32 | the creator | everyone | 0 or 1; a writer of this version writes 1 |
| 12 | 4 | type | i32 | the creator | everyone, `doctor` | 0, a concurrent publication, whose tail any number of publishers advance with fetch-and-add; 1, an exclusive publication, whose one publisher advances the tail with release stores; 2, an image, whose terms the driver's receiver writes by term offset and whose tails nobody advances or reads |
| 16 | 8 | correlation id | i64 | the creator | everyone | any; the publication's registration with the driver, or the image's own, and the file's name |
| 24 | 4 | initial term id | i32 | the creator | everyone | any; term count 0 is this term id |
| 28 | 4 | term length | i32 | the creator | everyone | a power of two from 65536 to 1073741824 |
| 32 | 4 | MTU length | i32 | the creator | publishers | a multiple of 32 from 64 to 65504; the longest frame a message is split into |
| 36 | 4 | publication window length | i32 | the creator | the driver | 1 to term length ÷ 2; how far the publisher may run ahead of the slowest subscriber; in an image, written as term length ÷ 2 and read by nobody |
| 40 | 4 | receiver window length | i32 | the creator | the receiver, `doctor` | in an image, 1 to term length ÷ 2: how far past the slowest reader's position, a subscription's or a recording's, the sender may send (`spec/udp.md`, "The receiver"); 0 in a publication's log, and in every version 0 file |
| 44 | 20 | reserved | bytes | the creator | nobody | written as 0, never read |
| 64 | 32 | default frame header | bytes | the creator | publishers, the driver | a data frame header (`spec/frame.md`) with frame length 0, version 0, flags `C0`, type 1, term offset 0, the publication's session id and stream id, term id equal to the initial term id, and reserved value 0 |
| 96 | 32 | reserved | bytes | the creator | nobody | written as 0, never read |

## Metadata page

The rest of the page. A field written after creation has a 128-byte slot of its own
(ADR 0011). Reserved bytes are written as 0 by the creator and never read.

| Offset | Size | Field | Type | Writer | Readers | Bound |
| --- | --- | --- | --- | --- | --- | --- |
| 0 | 128 | header | bytes | the creator | everyone | the table above |
| 128 | 8 | tail counter 0 | i64 | publishers, when they claim; a publisher or the driver, when they rotate | publishers, the driver, with acquire loads | term id in the high 32 bits, term offset in the low 32 bits, as "Tail counters" says |
| 256 | 8 | tail counter 1 | i64 | as tail counter 0 | as tail counter 0 | as tail counter 0 |
| 384 | 8 | tail counter 2 | i64 | as tail counter 0 | as tail counter 0 | as tail counter 0 |
| 512 | 4 | active term count | i32 | a publisher or the driver, at rotation, with a compare-and-swap | publishers, the driver, with acquire loads | 0 to 2^31 − 1; the tail counter of partition (count modulo 3) holds term id initial term id + count |
| 640 | 8 | end of stream position | i64 | the driver, with a release store | subscribers, with acquire loads | 2^63 − 1 while the publication is open; its final position once it is closed, or 2^63 − 1 still where its tail is damaged, or a frame's length is impossible, and nobody knows it ("The driver", "Checks") |
| 704 | 4 | is connected | i32 | the driver, with a release store | publishers | 0 or 1: whether at least one subscriber has a position on this log |
| 708 | 3388 | reserved | bytes | the creator | nobody | written as 0, never read |

To create a log the driver sizes the file to its full length, writes zero everywhere,
sets tail counter 0 to (initial term id, 0) and tail counter i, for i of 1 and 2, to
(initial term id + i − 3, 0), sets the active term count to 0, the end of stream
position to 2^63 − 1, is connected to 0, fills the header fields after the magic, and
writes the magic last with a release store. Nothing else in the file is written until a
publisher claims. A replay's log (`spec/client-protocol.md`, "Commands"; ADR 0030) is
created at a position instead, so that its positions are the recording's: with c the
position's term count and t its term id, initial term id + c, the active term count is
c, the tail counter of partition c modulo 3 is (t, the position's term offset), and the
tail counters of partitions c + 1 and c + 2 modulo 3 are (t − 2, 0) and (t − 1, 0), the
terms three back from the two terms that follow, as rotation expects them; every other
field is as above.

## Positions

A position is a byte count from the start of the stream. With position bits the base-2
logarithm of the term length: the term count of a term id is term id − initial term id,
computed in 32-bit two's complement so that a term id that wrapped past 2^31 − 1 still
counts upward; a position is term count × term length + term offset; the partition of a
position is (position ≫ position bits) modulo 3, its term offset is position modulo term
length, and its term id is initial term id + (position ≫ position bits). The largest
position is term length × 2^31; a claim that would reach it fails with `max position
exceeded`, and the publication is closed and recreated. A position given to a reader
is a multiple of 32, at least the reader's current position and at most the end of the
current term; otherwise the reader rejects it with `position`.

## Tail counters

A tail counter packs a term id into its high 32 bits and a term offset into its low
32 bits. The term offset read from a tail is the low 32 bits, or the term length when
they exceed it: a claim that ran past the end leaves a larger value behind, and that
means "the term is full". The active partition is the active term count modulo 3; the
term id in its tail must be the initial term id + active term count, and a publisher
that finds otherwise has raced a rotation and retries (`admin action`), while the
driver, which finds otherwise on its duty cycle, reports `tail`. The producer position
is the position of the active tail.

## Claim, commit and abort

A publisher writes a frame in place:

1. It loads the active term count with an acquire load, the tail of the active
   partition with an acquire load, checks the tail's term id as above, and computes the
   producer position. If the position is not below the publisher limit, the counter
   the driver maintains (`publication.limit` in `counters.toml`), the claim fails: with
   `max position exceeded` when position + aligned length would reach the largest
   position, else with `back pressured` when is connected is 1, else with `not
   connected`. Nothing is written.
2. It reserves the frame's aligned length, the frame length rounded up to a multiple of
   32. In a concurrent publication (type 0) it adds the aligned length to the tail with
   a fetch-and-add, and the value before the add is its term id and term offset. In an
   exclusive publication (type 1) it keeps the term id and offset itself, having read
   them once when it attached or rotated, and after the claim stores the new tail with a
   release store.
3. If term offset + aligned length is greater than the term length, the frame does not
   fit. If the term offset is below the term length, the publisher writes a padding
   frame from the term offset to the end of the term, by the protocol of step 4 with
   type 0 and the padding's length. If the resulting position would reach the largest
   position, the result is `max position exceeded`. Otherwise it rotates (below) and the
   result is `admin action`: the caller retries, and the retry lands in the next term.
4. Otherwise it writes the claim header: the frame's first eight bytes, frame length
   as the negative of the frame length together with the version, flags and type bytes
   of the default frame header, in one 8-byte release store; then term offset and
   session id as one 8-byte store, stream id and term id as one 8-byte store. The
   reserved value keeps the 0 the driver cleaned it to unless the publisher sets it.
   The body follows the header. A reader that loads a negative frame length knows a
   claim is in progress and stops; the driver knows the same when it unblocks.
5. Commit: the publisher stores the positive frame length with a release store. Abort:
   it stores type 0 (padding) and then the positive frame length with a release store,
   and a reader skips the frame.

A publisher that copies a message in (offer) runs the same steps with the body written
before the release store of step 5. A message longer than the maximum payload, MTU
length − 32, is fragmented: one reservation of the framed length, the sum of the
aligned lengths of every fragment, then each fragment in order, with the BEGIN flag on
the first, the END flag on the last, and each fragment's length released as it is
written; the fragments of one message are consecutive within one term. The longest
message is the smaller of term length ÷ 8 and 16777216 bytes; a longer one is refused
by the caller's API before anything is reserved.

## Rotation

With term count c and term id t the active term, rotation moves the stream to partition
(c + 1) modulo 3: load that partition's tail with an acquire load; if its term id is not
t + 1 − 3, another party has already rotated it, and this step is done; otherwise
compare-and-swap the tail from the value loaded to (t + 1, 0), and repeat on failure;
then compare-and-swap the active term count from c to c + 1. Any publisher that finds
the term full may rotate, and so may the driver when it unblocks; the compare-and-swaps
make the rotation happen once.

Rotation is safe only because the partition rotated into has been cleaned. The
publisher never runs more than the publication window length ahead of the slowest
subscriber, the window is at most half a term, and the driver cleans everything the
slowest subscriber has consumed before it raises the limit (below), so when the stream
enters term c + 1 every byte of term c − 2, which shared the partition, is zero.

## Reading

A subscriber reads from its position: the partition and term offset as "Positions"
says. At the offset it loads the frame length with an acquire load. A length of 0 or
less means nothing more is committed, and the read stops. Otherwise the frame is checked
as `spec/frame.md` says, with the bytes from the offset to the end of the term as the
bytes given and with the position, so that a frame of another term than the position's
fails as well ("A reader the driver no longer counts", below); a frame that fails is
reported to the program with the reason, and nothing from it on is delivered. A data
frame is delivered as its body, the bytes after the 32-byte header, with its header; a
padding frame delivers nothing. The read advances by the aligned length and stops at the
end of the term. After a batch the subscriber stores its new position in its position
counter (`subscription.position` in `counters.toml`) with a release store, so that the
driver's acquire load of that position orders the subscriber's reads before any
cleaning. A subscriber whose position is at or past the end of stream position has seen
everything the publication wrote.

The driver may withdraw a log that a subscriber has not read to its end
("Closing"; `spec/udp.md`, "The receiver"). The subscriber then decides, before it lets
the log go, whether it read the whole stream. It may still read the log: removing it
unlinks the file, which the subscriber has mapped, and the driver stores the end of
stream position, when it knows one, before it sends `unavailable image`.

1. It passes each padding frame that is committed at its position.
2. When a data frame, or a frame that fails its check, is committed at its position, the
   image went `unread`.
3. Otherwise, when its position is at or past the end of stream position, it read the
   whole stream, and nothing is reported.
4. Otherwise, when no end of stream position is stored, the end was not seen:
   `end-not-seen`. It read everything up to its position, and the publisher may have sent
   more. A frame that arrived behind a gap is not delivered, and is not looked for.
5. Otherwise the image went `unread`.

It looks at the frame before it compares the positions, so that a message that was there
and not read is told as `unread` also where the driver stored no end of stream position, as
for a publication whose tail is outside its bound ("The driver", "Checks"; ADR 0235). What
the subscriber reports is in `spec/client-protocol.md`, "An image that goes" (ADR 0220).

A read may be bounded by a limit position: it stops, as at a length of 0, before the
first frame that begins at or past the limit, whether that frame is committed or not. A
frame that begins below the limit is delivered whole, wherever it ends. A limit at or
below the subscriber's position reads nothing, and the position is stored as it was; a
limit never moves the position back. The cluster's
service reads its log so, bounded by the commit position (`spec/cluster.md`, "The
service"; ADR 0066).

A read may be controlled by its handler, which answers for each data frame it is
given: continue, break or abort. After continue the read goes on. After break the
frame is taken and the read ends, with the position after the frame. After abort the
frame is not taken: the read ends with the position at the frame's first byte, and
the next read gives the same frame to its handler, so a handler acts on a frame only
once it has decided to take it. A padding frame below a frame that is not taken is
passed, and a limit position bounds a controlled read as it bounds any other. The
position is stored after the read, as after a batch, and never moves back. A
subscriber that reads several images ends the read of one image at a break or an
abort and goes on to the next. No action stores the position before the read
ends. The leader of a cluster reads its ingress stream so, and leaves a session message it
cannot append yet unread, so that the log's back pressure reaches the client
(`spec/cluster.md`, "Sessions"; ADR 0114).

### A reader the driver no longer counts

The driver cleans a term below every reader's position. It stops counting a reader whose
client it timed out, because the client sent nothing for the client liveness timeout
(`spec/client-protocol.md`, "Liveness and timeouts"), or whose position it rejected. The
process may only have been stopped: a paused container, a suspended laptop, a debugger.
When it is continued, its conductor reads `client timeout` and closes the client. Until
then it can poll, and the partition at its position may have been cleaned, and written
again with a later term. So a reader looks twice (ADR 0232).

**Before the handler.** The reader compares the frame's term id with the term id of its
position, the initial term id + the position's term count, and the frame's term offset
with the offset it read at. This is the `term` check of `spec/frame.md`, and it comes
after that page's other checks. Every frame it passes has it, a padding frame too, and a
frame that fails it is rejected with `term`. All reads have this check: a batch, a read
with a limit, a controlled read and a block.

**After the handlers.** When a read has given its handler at least one frame, and however
the read ended, the reader looks once more at the frame its read began at, before it
stores its position. It issues an acquire fence, loads that frame's length, and then the
frame's term id. When the length is 0 or less, or the term id is not the position's, the
term was cleaned or written again while the handlers ran. The read fails with
`overwritten`, in place of any other failure, and the reader's position is where the read
began.

Either failure ends the image, as any frame that fails does. With `term` nothing of a
later term was delivered. With `overwritten` the messages from the position on were
already given to the handler, may not be what was published, and cannot be taken back: a
program that acted on them has to check what it did from that position. Messages from the
position on that this reader did not get are lost to it, and a recording of the stream,
if there is one, has them.

Two things stay open. A reader whose position falls where the later term has no frame, or
inside a message's body that is zero there, reads that nothing more is committed, and
waits until its client closes: nothing wrong is delivered, and the close is the report.
And when the read began at a frame that is not the first of the range the driver is
cleaning at that moment, a look that falls inside that one cleaning can pass, though a
later message of the read had lost bytes already. In a publication's log such a read is the
exception. In an image it is the usual one, since the driver cleans an image a term behind
its readers.

## The receiver

An image, type 2, is the log the driver's receiver rebuilds from a stream that arrives
over UDP (`spec/udp.md`, "The receiver"; ADR 0040). The driver creates it at the position
the sender's setup frame names, as a replay's log is created at a position, under
`images/`, with the sender's term length, MTU length and initial term id and the
image's own correlation id. The receiver writes each frame at its term offset: the
bytes after the frame's first eight with plain stores, then the first eight with a
release store, and only where the frame length there is 0, so that a frame that
arrives twice is written once. Nobody claims in an image, the tail counters and the
active term count keep their creation values and nobody reads them, and unblocking does
not apply. A subscriber reads an image as "Reading" says and stops at the first frame
length of 0, which is a gap the wire has not filled yet; the receiver's rebuild position
and high-water mark are counters in the counters file, `image.rebuild_position` and
`image.hwm_position`. The receiver cleans the image's terms as the driver cleans a
publication's, from the clean position to the slowest reader's position less the term
length, a reader being one of the image's subscriptions or a recording of it
(`spec/udp.md`, "The receiver", step 4), before the status message's position rises, so
that no recorded byte is cleaned before the recorder has written it (ADR 0042); it
stores the end of stream position when the stream ends, and is connected is 1 while the
image is live. A recorded image's log is removed only once its recording has stopped,
as "Closing" says of a publication's, and no image's log is removed, nor a
`subscription.position` on it freed, less than the counter reuse timeout after an
`available image` named it while that position stands where the subscription
joined, unless the subscription has been removed, as "Closing" says too (ADR 0078).

## The driver

The driver creates the log, and on its duty cycle keeps it as below; an image's duties
are the receiver's, above. A recorded
publication (`spec/client-protocol.md`, "Commands") has one more reader, the driver's
recorder, whose position is `recording.position` (`counters.toml`); below, the *consumer
position* is the minimum subscriber position, or, for a recorded publication, the lesser
of that and the recording's position, which is the recording's position alone when there
is no subscriber. Over `cavalry:udp` the sender position stands where the subscribers'
positions stand here, the publication is connected, unblocked and cleaned by the
sender's rules, and a recording's position is counted with the sender position for the
limit and the cleaning in the same way (`spec/udp.md`, "The sender"; ADR 0041, ADR
0097).

- **Positions.** It stores the producer position in `publication.position`, and the
  publisher limit, the consumer position + the publication window length, in
  `publication.limit`, each with a release store. For this store and for unblocking it
  loads the producer position at most once every two milliseconds per publication, by its
  own clock, so that the publisher's cache line is not read on every cycle;
  `publication.position` is at most two milliseconds behind the publisher. Closing and a
  subscription's join load it afresh: a join below the clean position would read
  cleaned bytes (ADR 0022). It raises the limit only when the new value is at least
  window ÷ 8 beyond the last, so that the publisher's cache line is not written on
  every cycle, and only after cleaning. With neither a subscriber nor a recording the
  limit is the largest position any subscriber reached, so the publisher is told `not
  connected`; a recording alone connects the publication. It sets is connected to 1 while
  a subscriber has a position or a recording is live, and to 0 otherwise, in the same
  duty cycle as the limit: a 1 after the limit's raise and never before it, held while
  the subscriber or the recording stays, and a 0 as the last subscriber or recording
  goes, before the limit's lowering and never after it. So a claim reads `back
  pressured` only while a subscriber has a position or a recording is live, as of its
  load of is connected, and a publisher that reads the lowered limit reads 0 with it.
  A publisher that loads is connected before the limit and reads 1, as one that waits
  for is connected to read 1 and then claims does, reads a limit raised for that
  subscriber or recording. `back pressured` then means the consumer position is a
  window behind, with two exceptions. In a cycle whose cleaning holds the raise back,
  the subscriber is at the limit. And a claim loads the limit before is connected
  (step 1 of "Claim, commit and abort"), so a claim whose two loads straddle a raise
  can read the old limit with the 1 and return `back pressured` once. A subscriber
  that joins while cleaning holds the raise back is read as `not connected` until the
  raise, a cycle or two (ADR 0048).
- **Cleaning.** Before it raises the limit to L, it zeroes every byte from the clean
  position, the end of the last cleaning, up to L − window, the consumer position, one
  term at a time, so that no recorded byte is cleaned before the recorder has written
  it. It stores 0 in the first eight bytes of the range and issues a release fence, so
  that a reader it no longer counts finds the range's first frame gone once any other
  byte of the range has changed ("A reader the driver no longer counts"). It zeroes the
  other bytes with plain stores, and then stores 0 in the first eight bytes again with a
  release store, so a reader that loads a frame length of 0 never sees a half-cleaned
  frame. The clean position becomes the end of the range.

  It cleans no claim that is open. The consumer position can pass one: a subscriber joins
  at the producer position, as a recording does that is the publication's first reader,
  and is then the slowest, or the only one. The claim's publisher can write into its place
  until it commits. So before it cleans, the driver goes from frame to frame, from the end
  of the last frame it found committed. It loads each frame length with an acquire load,
  and cleans nothing from the first place on that is below the consumer position and whose
  length is negative or 0. A length of 0 there is a claim whose header is not written yet,
  and not a place that nobody claimed: the consumer position is at or below a tail that the
  driver or a reader has loaded, and every place below a tail has been claimed. For the
  limit the claim then counts as one more reader that stands at it: the other publishers
  can go on for a window past it, and are then told `back pressured`, as if the earlier
  subscriber still stood there. A claim at which the cleaning has stood for one second
  adds one to `publication.cleaning_held`, once. A length that no frame can have at its
  place adds one to `log_buffer.rejected_frame`, and the driver closes the publication as
  for a tail outside its bound, with the same end ("Checks"; ADR 0237).
- **Unblocking.** A publisher that claimed and died, or never committed, leaves a frame
  length that is negative or 0 at the consumer position while the producer position is
  beyond it or the active term count is beyond the consumer position's term count. When
  the consumer position has not moved for the unblock timeout, the driver unblocks at
  that offset: a negative length becomes a padding frame of its magnitude, written as
  the default frame header with type 0, the term offset and term id, and the length
  with a release store; a length of 0 is scanned forward in 32-byte steps to the tail's
  offset, and if a nonzero length is found with only zeros before it, a padding frame
  covers the gap, while if the end of the term is reached with only zeros, a padding
  frame covers the rest of the term and the driver rotates. If the consumer position is
  the first byte of the term after the active one, the driver only rotates. Each unblock
  adds one to `publication.unblocked`.

  An open claim that the cleaning stands at is unblocked by the same rule, at its own
  offset, when the cleaning has stood there for the unblock timeout. It comes before the
  consumer position, which is past it. The publishers can be two terms further on, and the
  tail of the claim's partition then names a later term. The claim's own term is full, so a
  length of 0 is scanned to the end of the term (ADR 0237).
- **Closing.** When the publication is closed it loads the producer position afresh
  and stores it in the end of stream position with a release store, and removes the
  file once every subscriber has reached that position or the publication's linger has
  passed, and, for a recorded publication, once its recording has stopped: the recorder
  has written up to the end of stream position and the catalog holds the stop
  (`spec/client-protocol.md`, "Commands"). It removes no file, and frees no
  `subscription.position`, that an `available image` named less than the counter reuse
  timeout ago while that position stands where the image joined, unless the image's
  subscription has been removed. A position that has moved is the subscriber's own
  store, which shows that its client has the file and the counter. So the file of a
  publication that is closed with a subscriber still at its join position, as one
  closed with nothing published is, stays for what is left of that time, and a
  client whose conductor reads its events within the counter reuse timeout finds the
  file and the counter each `available image` names. `unavailable image` does not
  wait: it is sent when every subscriber has reached the end of stream or the linger
  has passed (`spec/client-protocol.md`, "Events"; ADR 0078).
- **Checks.** Before it uses a value a client wrote, a subscriber position or a tail, it
  checks the bound the tables name (ADR 0010). A subscriber position outside it adds
  one to `log_buffer.rejected_position`, and the driver evicts the client that wrote
  it: it removes the client's publications, subscriptions and counters as `client
  close` would, and sends `client timeout` with the client's id, the one event that
  tells a client its registrations are gone (`spec/client-protocol.md`, "Events";
  ADR 0190). A tail is outside it also when it gives a position below one that the driver
  has loaded before, or that the publication's sender has reached, and at a close when a
  committed frame stands at it and a second load is not past that frame: a sound tail never
  goes back. A tail outside it adds one to `log_buffer.rejected_tail`, once for the
  publication however often the driver meets it, and the driver closes the publication
  and evicts no client. It no longer knows where the stream ends, so it stores no end of
  stream position and gives a sender none (`spec/udp.md`, "The sender"), and no reader is
  told that it read the stream to its end ("Reading"). So a subscriber on this host that
  has read every message is told `end-not-seen` as well, once the linger has passed. That
  is meant: nobody knows whether there was more. In the linger the log stays, and a
  subscriber reads on what was committed. A recording of the publication takes what was
  committed, and the driver stops it once it has stood still for the linger with no
  committed frame at its position. A close that
  finds such a tail does the same. A tail found damaged once stays so for the driver,
  whatever is stored over it after (ADR 0235). A frame that the driver's own readers
  reject, the sender, a recording and a replay, adds one to `log_buffer.rejected_frame`. A
  read that a subscriber's client ends with a failure is counted by that client, in a
  counter of its own, `client.rejected_frames` ("Counters").

The unblock timeout and the linger are the driver's to specify: 15 s and 5 s
(`spec/client-protocol.md`, "Liveness and timeouts").

## Counters

The log buffer's positions live in the counters file (`spec/counters-file.md`), as
instance counters of `counters.toml`: `publication.position` and `publication.limit`,
written by the driver, and `subscription.position`, written by the subscriber that owns
it. The key of each is the publication's correlation id (i64), session id (i32) and
stream id (i32), little-endian, 16 bytes; the label is the counter's name, a space, and
the three values in decimal separated by spaces. A position is stored with a release
store and loaded with an acquire load by whoever branches on it, the driver on a
subscriber's position and the publisher on its limit, the one exception to the counters
file's relaxed rule (ADR 0013). A recording's `recording.position` and
`recording.synced_position` are the client protocol page's, keyed by the recording id;
the driver loads `recording.position` with an acquire load before it cleans, as it loads a
subscriber's position. `publication.unblocked`, `publication.cleaning_held` and the three
`log_buffer.rejected_*`
counters are static.

`client.rejected_frames` counts the reads of one client's subscriptions that failed, for
any reason of `spec/frame.md` or `overwritten`. The client adds it with `add counter` at
the first such read and not before (`spec/client-protocol.md`, "Commands"; ADR 0232), so
most clients have none. A client that the driver timed out has no counters and can add
none, so what its reads reject is counted nowhere: the fault its program gets is the one
report, and `client.timed_out` counts the client.

## What a reader rejects

A reader runs these checks in this order when it attaches and reports the first that
fails, by the name in the first column.

| Reason | Check |
| --- | --- |
| `gone` | The file is not there, or, for an image, the `subscription.position` its `available image` named is not allocated or is another image's by its key: the driver removed the log before this reader attached (`spec/client-protocol.md`, "Events"; ADR 0078). |
| `too-short` | The file is shorter than 4096 bytes, or fewer than 128 header bytes were given. |
| `not-ready` | Magic is eight zero bytes: the creator has not finished. Wait and read again. |
| `magic` | Magic is any other value than `CVLYLOGB`. |
| `version` | Version is not 0 or 1. |
| `type` | Type is not 0, 1 or 2. |
| `term-length` | Term length is not a power of two from 65536 to 1073741824. |
| `mtu` | MTU length is not a multiple of 32 from 64 to 65504. |
| `window` | Publication window length is not 1 to term length ÷ 2; or, version 1, an image's receiver window length is not 1 to term length ÷ 2, or a publication's is not 0. |
| `frame-header` | The default frame header is not a version 0 data frame header with frame length 0, flags `C0`, term offset 0, term id equal to the initial term id and reserved value 0. |
| `length` | The file length is not 3 × term length + 4096. |
| `changed` | The header read through the final mapping differs from the first read. |

In use: `position` when a position given to a reader is not a multiple of 32, is below
the reader's position or is beyond the end of its term, or a position a log is created
at is not a multiple of 32 from 0 to below the largest position; `tail` when the active
tail's term id is not initial term id + active term count, which a publisher retries and
the driver reports; `overwritten` when the term at which a read began was cleaned or
written again while its handlers ran ("A reader the driver no longer counts"); and a
frame's reasons are `spec/frame.md`'s, `term` among them, with `frame` as well for
a recorded frame a replay writes whose header does not carry its position's term id and
term offset or its recording's session id and stream id (`spec/durable-log.md`, "Segment
files").

## Vectors

`spec/vectors/log-buffer.json`, written by `spec/vectors/log-buffer.py`, the reference
encoder. Each vector has a `region`:

- `header`: the first 128 bytes of the metadata page as `bytes`, the `file_length` the
  reader sees, and the `fields` a conforming reader decodes or the `error` it reports;
  version 0 headers and version 1 headers of every type, since a reader of version 1
  reads both.
- `tail`: eight `bytes`, a tail counter, with the `term_length`, and the `fields` term id
  and term offset.
- `position`: an arithmetic vector with `inputs` and no bytes: initial term id and term
  length with either a term id and term offset or a position, and the `fields` term
  count, term id, term offset, position and partition that follow.
- `claim`: an arithmetic vector: the tail and active term count before a claim of a
  frame length against a limit, and the `fields` the claim produces: the result, the
  tail after, the padding frame written if any, and the tails and active term count
  after a rotation if one happened.
- `claim-header`: the 32 `bytes` a publisher writes at step 4 of the claim for the
  given `inputs`, and the `fields` `committed` and `aborted`, the same 32 bytes after
  step 5 either way.
- `read`: a frame's 32 header `bytes` and the `inputs` of the reader that finds them: the
  initial term id, the term length and the reader's position. Either the `fields`, the
  position after the frame, or the `error` the reader reports.

A conforming implementation decodes every valid vector to its fields, encodes those
fields to the same bytes, computes every arithmetic vector's fields from its inputs, and
reports the named reason for every invalid one.
