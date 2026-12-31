# 0209. Reword the decision records before the first tag, and hold what the edit may change

- **Status:** Accepted
- **Date:** 2026-12-31
- **Invariants affected:** 6
- **Supersedes:** none. It moves the second step of ADR 0203 to before the tag `v0.1.0`,
  and says what the gate's exception for that step holds. A change of its own removes
  that exception, and not the last pull request of the step. It also says when a record
  keeps a comparison. The rest of ADR 0203 stands

## Context

ADR 0203 takes the names of other products out of what Cavalry publishes, in two steps:
every other tracked file before the tag `v0.1.0`, and the text of the decision records
after it. It turned down "Everything before the tag", because the release would wait for
the records.

The question was put to the owner again on the same day, for what the tag would keep. The
book of a release stays at its own address (ADR 0197), so the book of 0.1.0 would show 99
records that name another product for as long as that address stands. The tag and the
source files that GitHub makes from it would keep them for good. The wait had also become
shorter: 70 of the 99 records were already written on branches.

ADR 0203 says that the first pull request of the second step adds an exception to
`just lint-docs`, which refuses a changed word in an Accepted record. It does not say what
the exception holds.

## Decision

**The records are reworded before the tag.** Release 0.1.0 is cut from a commit after the
last of them. The owner decided it on 2026-12-31: "Yes, reword the records before the
tag".

**The exception is a list of 99 records, and each is read against one text.** The text is
the record as commit 93666d0 has it, the last commit before the records' own change. In
those records:

- A passage that named no product stands word for word, in its place. Its lines may be
  wrapped again. A passage is a paragraph, a list item, a table row or a heading.
- A passage that named one may change its words, or go. It may not become another kind of
  passage or gain HTML. It may not gain a number that neither it nor a named passage next
  to it had. An item may not go when what stands under it stays, or when the page would
  then give the items after it other numbers.
- The record keeps its number, the labels at its top and every decision record it cites.
- No name is left.

A few passages name no product and still show which one is meant, by the name of a
function, say. They are on a second list, by their digests, and may change in the same
way. A change that needs to add one adds it, and says so in its pull request.

**A record may say "another product".** ADR 0203 says that a phrase which stands in for a
name is still a reference. That is a phrase that points at one product. "Another product"
points at none, and ADR 0203 uses it too. So:

- A record that decided, measured or turned down a comparison keeps it, in those words.
  ADR 0138, ADR 0139 and ADR 0187 do.
- A comparison that only explained something becomes a statement about Cavalry alone, or
  goes.
- A reason that was a statement about another product alone goes, and a count of reasons
  beside it is corrected. Where values then stand with no reason, the record says that it
  gives no further reason for them.

**The exception goes in a change of its own, after the last record.** ADR 0203 says that
the last pull request of the step removes it. That one can reword no record itself:
`just lint-docs` reads a change with the change's own rules, and without the list it
refuses every changed word. Until then a listed record can change again inside the
passages that named a product.

**Two checks stay for good.** `docs/SUMMARY.md` lists each record under the record's own
title. And a change to `spec/` needs a record that was not there before the change. Until
now any Accepted record in the change was enough. A reworded old record would have been
enough for a new rule of the wire protocol.

## Alternatives considered

- **Tag first, reword after it, and mend the book of 0.1.0 afterwards.** Lost: the owner
  chose the records first. The tag and its source files could not be mended.
- **Let the listed records change freely, and leave them to the reviewer.** Lost: the
  first twelve records lost two paragraphs of Cavalry's own evidence in the first draft.
  The session that read them found it. The gate finds it now.
- **Hold sentences and not passages.** Lost: a sentence that named a product often shares
  its reason with the one after it, and both have to change.

## Evidence

- The owner's ruling is decision `29a5b52a` on the Brigade Board, on the project Cavalry.
  It takes the place of `87814931`.
- `python3 scripts/lint-names.py` finds a name in 99 of the 201 records at 93666d0. The
  other 102 were searched twice, by two sessions, for such a product's source files, class
  names and addresses, and for a phrase that stands in for a name. The only finds are in
  the records on this subject itself.
- `scripts/lint-docs-range-test.py` has a test for each rule above. A second session and a
  separate reader looked for edits that pass and should not, and each kind they found that
  a rule can hold is a test.

## Consequences

Easier: the first version of the book, the tag and its source files name no other product
that Cavalry is compared with.

Harder: the release waits for the records. And no gate reads meaning: in a passage that
named a product, a sentence can come to say something else and pass. A second session
reads each record against its old text for that. The gate reads Accepted records alone, so
`scripts/reworded.py` reads the five of the 99 that are superseded.

## References

- Work item 811 on the Brigade Board carries the step, and work item 810 carried the first.
- [ADR 0203](0203-name-no-other-product-in-what-cavalry-publishes.md), the two steps.
- [ADR 0197](0197-publish-each-versions-book-at-a-url-and-name-its-pages-by-it-in-every-message.md),
  the book of each version at its own address.
- `scripts/lint-docs.py`, `reworded`; `scripts/reworded.py`; `scripts/lint-docs-range-test.py`.
