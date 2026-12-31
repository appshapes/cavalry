# 0204. Change the words of the spec pages, and no page's version

- **Status:** Accepted
- **Date:** 2026-12-31
- **Invariants affected:** 6
- **Supersedes:** none. It is the ADR that ADR 0195 asks for when a page's text changes
  within its version

## Context

The owner ruled on 2026-12-31 that what Cavalry publishes names no other product (ADR
0203). ADR 0203 says that no `spec/` version moves by it, and this record carries that
out, page by page. The pages of `spec/` are public, and about 120 lines of them and of
their vectors named one. Most of
those lines said what the other product calls the same thing. Some gave its behaviour as
the reason for a rule here, some gave its value where the value here is meant, and some
said that a range of type ids or a code is reserved because the other product numbers it.

ADR 0195 lets a page's text change within a version by its own ADR, which says why the
version stays. 0.1.0 publishes these pages, so the change comes before its tag.

## Decision

Every page of `spec/`, its `README.md` and the scripts that write its vectors say what
Cavalry does and why, and name no other product. No page's version moves, because no
field, offset, size, type, encoding, code, limit, timeout or check changes: a program
written to a page as it was is correct by the page as it is.

- A sentence that only gave the other product's name for a thing is gone.
- A reason that was the other product's behaviour is the reason itself, from the ADR that
  the sentence already named.
- A value that was given as the other product's is given as the driver's: the unblock
  timeouts of 10 s and 15 s and the publication linger of 5 s, which `spec/client-protocol.md`,
  "Liveness and timeouts", already held.
- A reserved type id, code, flag or field is still reserved, with the same numbers. The
  client protocol's two ranges of type ids for commands, and its two for events, are
  called the first and the second. An id of a first range is the one that the feature's
  ADR names, since the number is no longer another product's to give.
- Four fields of the cluster's snapshots that were written 0 and ignored by a reader are
  now called reserved, with the same rule.
- One vector has a new name, `unknown-type-first-range-reserved`. Its bytes and the error
  it expects are the same.

## Alternatives considered

- **A new version of each page.** Lost: a version tells a reader that the bytes or the
  rules differ. These do not, and a driver and a client that compare versions would refuse
  each other for a change of words.
- **Leave the reserved ranges and codes with a note of whose numbers they are.** Lost: the
  note is the reference that ADR 0203 removes. What a reader must do with a reserved id is
  on the page, and the ADR of a feature that takes one says which it takes.
- **Change the pages after 0.1.0.** Lost: the release publishes them, and a published
  version's book stays at its address (ADR 0197).

## Evidence

- The vectors, written again by their scripts after the change, differ from those before
  it in the one name above and in nothing else: `git diff` of `spec/vectors/*.json` shows
  one line.
- Every number and every name in code type that the change removed from a page was the
  other product's: its schema's id and version, and its classes, functions, files,
  types, parameters and error names. The parameters that Cavalry has too are still
  defined on their pages. One repeated citation of ADR 0014 went as well. A count of
  both, before and after, found no other.
- `just test-light` and `just conformance` pass with no change to any crate or client, so
  every implementation still agrees with every vector.

## Consequences

Easier: a reader needs no knowledge of another product to read a page, and each rule has
its reason beside it.

Harder: a reader who knows the other product finds no map from its names on these pages.
Whoever gives a reserved type id or code to a feature reads the ADRs, not the page, for
why the range was left free.

Revisit: when a feature takes a reserved id, for whether its page says enough to choose
one.

## References

- Work item 810 on the Brigade Board, part 5
- ADR 0195, ADR 0197, ADR 0203
- `spec/README.md`; every page of `spec/`; `spec/vectors/`
