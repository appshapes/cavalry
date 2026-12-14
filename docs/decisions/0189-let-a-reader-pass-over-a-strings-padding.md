# 0189. Let a reader pass over a string's padding, whatever its bytes

- **Status:** Accepted
- **Date:** 2026-12-14
- **Invariants affected:** 1, 3, 6
- **Supersedes:** none. Amends `spec/client-protocol.md`, "Encoding" and "Vectors",
  within version 11, and `spec/README.md`, "Conventions".

## Context

`spec/client-protocol.md`, "Encoding", describes a string field as an i32 length, the
string's bytes in UTF-8, and zero bytes to the next multiple of 4. A bytes field is
encoded and checked the same way. The checks in "What the driver rejects" cover a
string's length, and bytes or padding that run past the message. No check covers the
padding's value. So the page does not say what a reader does with padding that is not
zero, and under `CLAUDE.md`, Protocol, unspecified behaviour is a bug in the spec. The
reviewer of pull request 13 found the gap, and it was filed as GitHub issue 14.

`cavalry-proto` already reads such a message one way. `Cursor::string`
(`crates/cavalry-proto/src/client_protocol.rs`) checks the length, then takes the
string's bytes and passes over the padding without reading it. `Writer::string`
writes zero padding. A message whose padding is not zero therefore decodes, and its
fields encode back to the same message with zero padding, in other bytes.
`tests/client_protocol_no_panic.rs` already says so in its header: "the bytes
themselves need not round-trip". The vectors ("Vectors") do not cover the case,
because a valid vector must encode back to its own bytes.

Commands and events travel between a client and its driver through shared memory:
the command ring and the broadcast buffer. Neither is recorded in a log. A command's
bytes are never replayed, so invariant 1's byte-for-byte replay is a property of the
log and not of these bytes. ADR 0010 has a reader treat every field its peer can write as
untrusted input, and bound it before it uses it; padding is never used, so it has no
bound to hold.

Aeron's flyweights read a string by its length and do not look at the bytes after it.
Most of Aeron's command strings come last in their message and have no padding. Where
a field follows one, the field's offset is aligned past the string:
`CounterMessageFlyweight.labelLengthOffset()` is the key's offset plus the key's length
aligned to 4, and `ImageBuffersReadyFlyweight.sourceIdentityOffset()` aligns the same
way. `CounterMessageFlyweight.keyBuffer(...)` writes no padding, so Aeron's padding is
whatever the buffer held, and its readers pass over it.

## Decision

A reader of a command or an event passes over a string's padding, and a bytes
field's, whatever its bytes. Padding that is not zero is neither rejected nor read,
and the field's value is the same as with zero padding. A writer still writes zero
padding. The page says this in "Encoding". "What the driver rejects" is unchanged,
and so is the page's version, 11: no reader's or writer's behaviour changes.

The vectors gain an optional key, `encoded`: the bytes a valid vector's fields encode
to, given only where they differ from the vector's `bytes`. Four new vectors carry
it: an `add publication` command whose channel's padding is `0xff`, an `add counter`
command whose key's padding is `0xff`, an `error` event whose message's padding is
`0xff`, and an `error` event whose message's three padding bytes are all `0xff`. The
first three have one padding byte each, so the fourth is the one a reader rejects when
it checks the second or the third padding byte. A conforming
reader decodes each to the fields of the zero-padded message, and encodes those fields
to `encoded`. "Vectors" and `spec/README.md`, "Conventions", say
what the key means.

## Alternatives considered

- **Reject padding that is not zero, as `string`.** Every byte of a message would then
  be checked, and every valid message would round-trip byte for byte. This lost for
  three reasons:
  - It makes a version 11 reader stricter. A message that a driver of this version
    takes would be refused by the next one. That is a wire change: a version bump, and
    a mixed-version upgrade that must account for it (invariant 3). It would also have
    to be weighed against Aeron's flyweights, which accept the message.
  - Nothing is gained for delivery. Padding carries no value, the bytes are not
    recorded, and the only writer that sets padding is one that does not conform. Its
    commands still mean what their fields say.
  - The check adds one comparison for each string a reader reads, on the command path
    of every client and driver, to catch a fault that harms nothing.
- **Say nothing, and leave the behaviour to the implementation.** This lost because
  it is the gap the issue names. Two conforming implementations could then answer one
  message differently: one rejects, the other takes. The conformance suite could not
  tell which was right.
- **Pin the case in a Rust test alone, without a vector.** This lost because the
  vectors are what every implementation runs (`just conformance`). A rule a reader
  must follow belongs where every reader is checked against it.

## Evidence

- `Cursor::string` passes over the padding without reading it, and `Writer::string`
  writes zeros: `crates/cavalry-proto/src/client_protocol.rs`. The behaviour this ADR
  states is the behaviour that already ships. The change to the code is the
  conformance test, which compares a vector's encoding with `encoded` where the vector
  has one.
- The four new vectors pass against `cavalry-proto`, with
  `cargo test -p cavalry-proto --test client_protocol_conformance`. The test also
  checks that a vector's `encoded` differs from its `bytes`, as the page says it does.
- Each half was taken out in turn, and each time the conformance test failed at the
  first of the four, `string-padding-not-zero`. The test stops at the first failing
  vector, and the other three read their strings through the same `Cursor::string`:
  - A reader changed to reject padding that is not zero, as `string`, reported
    "rejected: message rejected (string)" where fields were expected.
  - A conformance test that still compared with `bytes` reported "the fields encode to
    different bytes".
- A third stand-in was a reader that checked only the padding after its first byte. It
  passed the first three vectors, each with one padding byte, and was rejected at the
  fourth, `event-string-padding-not-zero-in-every-byte`.
- All three stand-ins were then removed.

## Consequences

- An implementation of the protocol in another language knows what to do with padding
  that is not zero, and the vectors check that it does so.
- A message's bytes do not round-trip when its padding is not zero. A tool that
  compares commands by their bytes, rather than by their fields, would see two
  messages where a reader sees one. None exists today. The vectors' `encoded` key says
  which bytes are canonical.
- A field that gives padding a meaning, such as a checksum, would need a new version of
  the page and would supersede this ADR. So would a command or an event that is
  recorded in a log, where its bytes would then count for replay.

## References

- GitHub issue 14, raised by the reviewer of pull request 13.
- `spec/client-protocol.md`, "Encoding", "What the driver rejects" and "Vectors".
- `spec/README.md`, "Conventions".
- `spec/vectors/client-protocol.py` and `spec/vectors/client-protocol.json`.
- `crates/cavalry-proto/tests/client_protocol_conformance.rs` and
  `crates/cavalry-proto/tests/client_protocol_no_panic.rs`.
- ADR 0010, which bounds every field a peer writes; ADR 0019, which adopted Aeron's
  control protocol as the client protocol.
- Aeron's `CounterMessageFlyweight` and `ImageBuffersReadyFlyweight`, in
  `aeron-client`'s `io.aeron.command` package.
