# 0207. Correct two statements of ADR 0204, and describe four functions in plain words

- **Status:** Accepted
- **Date:** 2026-12-31
- **Invariants affected:** 6
- **Supersedes:** none. It corrects two statements of ADR 0204, whose decision stands,
  and carries that decision out in one more sentence of `spec/c-abi.md`

## Context

ADR 0204 took the names of other products out of `spec/` and moved no page's version. A
second session read that change after it landed. It found two statements of ADR 0204 that
are not exact. An Accepted record is not edited (`.claude/rules/docs.md`, Decisions), so
the correction is a record of its own.

A later read found four function names in `spec/c-abi.md`, "Out of this version", that
belong to another product's API. Cavalry's code has none of them, so a reader who does
not know that product learns nothing from them.

## Decision

ADR 0204's decision stands. Two of its statements are corrected here:

- **Where four reserved fields are.** ADR 0204, Decision, calls them "four fields of the
  cluster's snapshots". Three are: `next service session id`, `log service session id` and
  `pending message capacity`, in the consensus module's snapshot. The fourth, `ack id`, is
  in the service ack, template 33, a message that a service sends to its member. All four
  are written 0 and ignored by a reader, as ADR 0204 says (`spec/cluster.md`).
- **Whose the removed numbers were.** ADR 0204, Evidence, says that every number the
  change removed from a page was the other product's. One was Cavalry's: the 12 in
  `spec/c-abi.md`, "Every frame type `spec/` gives is below 12". The sentence compared the
  type of a field with the other product's, and it left with the comparison. No rule left
  with it: `spec/udp.md` has the table of frame types. ADR 0204 says the same of
  the names in code type. Among those were some of a language or a system, such as
  `Long.MAX_VALUE`, `int16_t` and `EINVAL`, and Cavalry's own `type` and `spec/`, each in
  a sentence on the other product.

`spec/c-abi.md` says in plain words what the four functions would do: end a publication at
once, without the linger of a close; pad it on request; give the local addresses that a
publication or a subscription is bound to; and print the counters. The page stays
at version 8, for ADR 0204's reason. The ABI has none of these before the change and none
after it, and no function, type, code or rule changes.

## Alternatives considered

- **Edit ADR 0204.** Lost: ADR 0203 allows one edit of the words of Accepted records, which
  takes out the names of other products. This is not that edit.
- **Leave the two statements.** Lost: ADR 0204 is the account of what changed in a
  published specification. A reader who looks for `ack id` in a snapshot does not find it.
- **Take the four functions out of the list.** Lost: the list says which calls a reader
  may look for and not find. What they do is worth saying, and their names are not.

## Evidence

- `spec/cluster.md`, the tables of the consensus module's snapshot and of the service ack,
  hold the four fields as said above.
- The change that ADR 0204 describes is commit 93666d0. Its diff of `spec/c-abi.md` has
  the sentence with the 12.
- A search of every tracked file for the four names finds them in `spec/c-abi.md` before
  this change, and in ADR 0051, which work item 811 rewords after the first tag.
- `spec/vectors/c-abi.json` does not change: the vectors hold what the header declares,
  and the header declares none of the four.

## Consequences

Easier: a reader of the C ABI's page knows what is left out without knowing another
product.

Harder: nothing.

Revisit: when a client needs one of the four, which then gets a name of Cavalry's own in a
new version of the page.

## References

- Work items 810 and 811 on the Brigade Board
- ADR 0051, "Out of this ADR"; ADR 0195; ADR 0203; ADR 0204
- `spec/c-abi.md`, "Out of this version"; `spec/cluster.md`; `spec/udp.md`
