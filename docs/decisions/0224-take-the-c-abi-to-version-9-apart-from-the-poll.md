# 0224. Take the C ABI to version 9 apart from the poll

- **Status:** Accepted
- **Date:** 2027-01-01
- **Invariants affected:** 1, 6
- **Supersedes:** none. It says in which order ADR 0220 reaches `master`, and what the C
  ABI answers between its steps. The version and its two codes are ADR 0220's.

## Context

ADR 0220 changes what a poll returns, and takes the C ABI to version 9. The C ABI calls
the same poll. So from the commit that changes the poll, a program in C or in one of the
five languages meets the two new faults, whatever version the header says.

The two changes ask for different reviews. The poll is a few hundred lines of Rust on the
data plane. The version is a page, its vectors, the header, five generated clients and five
conformance runners, which have to move together because each is checked against the
others.

## Decision

**The poll lands first, and version 9 of the C ABI behind it in a change of its own.**
`spec/c-abi.md` and its vectors change in the second, with the header.

**Between the two, the C ABI is at version 8 and gives both new faults code 120,**
`CAVALRY_ERR_FAULT_IMAGE`, with the image's session, the reader's position and the same
message that version 9 gives, which names the reason. So nothing is silent. What is
missing is a code that tells the two apart, and tells them from an image whose check
failed, which is 120 too.

**No release is cut between the two.** Only somebody who builds `master` at a commit
between them meets that state. Nobody who takes a release does.

## Alternatives considered

- **Both in one change.** About thirty files more, many of them generated, beside the one
  change that needs the close reading.
- **Version 9 first.** The header would declare two codes that nothing returns, and no test
  could show them.
- **Hold the two faults back at version 8.** The C ABI would hide a report that its client
  has. That breaks invariant 1 for the sake of an order.

## Evidence

- **Code 120 between the two was run, and no test there holds it.** On the commit that
  changes the poll, the C ABI's test of an unread image,
  `an_image_that_goes_unread_has_its_code_its_position_and_its_message`, was run with 120
  in the place of 124, on a Mac on 2027-01-01. The code, the session, the position and the
  message were as this record says. For `end-not-seen` it is by reading: the C ABI chose 120
  for every `Fault::Image`, whatever its reason.
- `just conformance` passed for the five clients at that commit.

## Consequences

- Some commits of the history say version 8 and report an image that went. This record is
  why.
- A program built against one of them is refused by a version 9 library when it checks the
  version, and is built again.
- 0.1.0 waits for the second change.

## References

Work item 886. ADR 0220, the two faults and their codes. ADR 0195, what a release freezes.
`spec/c-abi.md`, "Error codes" and "Versions and what a reader rejects".
