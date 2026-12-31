# 0208. Treat a phrase that stands in for a product as its name

- **Status:** Accepted
- **Date:** 2026-12-31
- **Invariants affected:** 6
- **Supersedes:** none. It carries out ADR 0203 in places that its first step left

## Context

ADR 0203 says that a phrase that stands in for a product's name is still a reference to
it, and `.claude/rules/docs.md` forbids one. The check in `just lint` finds names, and
it cannot find a phrase. The first step of ADR 0203 took the names out of `spec/` and
`crates/`, but for the licence's notices. Three sentences on the command ring still gave
something outside Cavalry as their support, without saying what it was. Two are in
`spec/command-ring.md`, a page of the book. One is in a comment of the crate
`cavalry-shm`, which a registry keeps for good once it is published.

A reader cannot follow such a pointer. It says that a reason exists somewhere else and
does not say where, which is worse than no reason (invariant 6).

## Decision

A phrase that points at another product, or at its design, without naming it is treated as
the name is: it goes, and the sentence says what Cavalry does and why. ADR 0203 says what
the sentence becomes. The places that change with this record:

- `spec/command-ring.md`, "Unblocking", step 3: when the scan ends at the tail's index the
  driver writes nothing, because the next claim will bound the gap.
- `spec/command-ring.md`, "When the ring is full": when the ring has room in all, a record
  that fits neither before its end nor at its start leaves only the padding record to the
  end, so that the next claim begins at index 0. The citation of ADR 0014 there goes too:
  it stood behind the clause, and that record does not describe this case.
- `crates/cavalry-shm/src/command_ring/file.rs`, a comment on the message slice of a claim:
  a live producer that stalls for longer than the unblock timeout breaks the assumption
  that the page states.

`spec/command-ring.md` stays at its version. The page loses two clauses and no field,
layout, order or rule, so a reader and a writer that hold the version before the change
hold it after. That is ADR 0203's reason, and ADR 0195 allows it.

## Alternatives considered

- **Leave the phrases, since they name nothing.** Lost: ADR 0203 already calls them
  references, and one of them ships in a crate whose version cannot be changed after it is
  published.
- **Add the phrases to the check in `just lint`.** Lost: they are ordinary words, such as
  "copies" and "the design", and a check on them would refuse honest sentences. The review
  of a change is what finds one.
- **Change the pages and write no record.** Lost: a change to `spec/` needs one
  (`CLAUDE.md`, Gates), and a reader of the page's history finds the reason here.

## Evidence

None measured. Words changed, and no code, vector or test.

## Consequences

Easier: each of the sentences stands on its own words, and sends the reader nowhere that
they cannot go.

Harder: nothing holds the rule but a reader. Whoever reviews a change looks for such a
phrase as for a name.

Revisit: when a phrase of the kind is found again in a page or a crate that has been
published.

## References

- Work items 810 and 811 on the Brigade Board
- ADR 0014 and ADR 0018, the command ring; ADR 0195; ADR 0203; ADR 0204
- `spec/command-ring.md`, "Unblocking" and "When the ring is full"; `.claude/rules/docs.md`
