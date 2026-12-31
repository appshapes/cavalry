# 0203. Name no other product in what Cavalry publishes, in two steps around the first tag

- **Status:** Accepted
- **Date:** 2026-12-31
- **Invariants affected:** 6
- **Supersedes:** none. It allows two changes to Accepted records, which
  `.claude/rules/docs.md` otherwise forbids: a path that follows a renamed record, from
  now on, and one edit of the records' words, once.

## Context

Cavalry's repository and its book are public. Until this record they explained Cavalry by
comparison: the slogan, the README, the working rules, the glossary, the specification
and many decision records named another product, as the one whose behaviour a page
follows or whose name a type keeps. On 2026-12-31 about 230 files did, in about 1,700
lines. About 1,050 of those lines were in 103 decision records.

Release 0.1.0 is about to be tagged. crates.io never replaces a published version (ADR
0198), so a crate's description and its README stay there for good as the tag has them.
No comparison had been measured (ADR 0138).

The owner ruled on 2026-12-31: "we **do not** want to reference other products in our
public-facing documents, registrations, etc." The intent of the old slogan stays, in
the owner's words "that we have industry-leading metrics". Asked how far that reaches, the
owner chose all of it, in two steps.

## Decision

What Cavalry publishes names no product that it is compared with or modelled on.
"Publishes" is every tracked file, the book, a package's description on a registry, a
commit message, a pull request's title and body, and a branch's name.

**What a sentence becomes**

- A sentence that only says what another product calls a thing is deleted.
- A sentence that gives another product's behaviour as the reason gives the reason itself:
  what Cavalry does, and why.
- A comparison becomes a statement about Cavalry alone. A claim that cannot stand without
  the comparison is removed. A phrase that stands in for the name, such as "a well-known
  competitor", is still a reference.
- The words for concepts stay, because they are Cavalry's own vocabulary: publication,
  subscription, image, term, position, NAK, status message, flow control, stream id,
  session id and channel URI among them.
- The promise is "industry-leading latency without specialist expertise".

**What may be named** is a platform, tool, registry, library or standard that Cavalry
runs on or uses, where a reader needs the name.

**One exception: a licence's notice.** A notice that a licence asks for is not a
description of Cavalry. It stays where the licence wants it, whatever it names. Release
0.1.0 carries one for the functions that follow, step for step, functions of two
Apache-2.0 projects whose source was read when the buffers were designed. No text was
found that was taken from them. Whether the notice is owed is a lawyer's question, and the owner chose to
carry it either way: it costs some lines, and a published crate cannot be withdrawn. The
whole notice is the file `NOTICE` at the repository's root, which each crate that holds
such a function carries too, and `THIRD-PARTY-NOTICES.txt` repeats it. Each source file
that holds such a function begins with three lines that say so. `scripts/notices.py` has
those lines and the list of those files. Nothing else names the projects.

**The two steps**

1. **Before the tag `v0.1.0`** (work item 810): every tracked file outside
   `docs/decisions/`. In the same step, eight decision records whose file names carried
   the name get new file names, and every path to them follows: 0008, 0019, 0021, 0040,
   0051, 0058, 0062 and 0138. A crate's README links records by their paths, so the paths
   are published with it.
2. **After the tag** (work item 811): the text of the decision records. This is the one
   edit of their words that this record allows. It takes the names out of their text and
   titles and changes nothing that was decided, measured or turned down. `just lint-docs`
   refuses a changed word in an Accepted record, so the first pull request of that work
   item adds an exception to the gate, which lists the records it is for, and the last
   one removes it.

**No `spec/` version moves.** The pages change words and no field, layout, encoding or
rule. ADR 0195 ("What frozen means in a beta") lets such a change land without a new
version, by an ADR that says why the version stays. This is why: a reader and a writer
that hold a page's version before the change hold it after.

**The glossary defines Cavalry's terms and maps them to nothing.** Its column of another
product's terms goes, and so does the rule that a page says once what a thing is called
elsewhere. The vocabulary in `CLAUDE.md` is a list that stands alone.

**No page maps another product's concepts, tools or parameters to Cavalry's.** ADR 0138
and ADR 0187 promise one, and the requirement R35 on the project's page asked for it. The
owner dropped the requirement, and this record withdraws the promise. What the two
records say of an absent feature stands: a user finds it named as absent, in Cavalry's
own words.

**A check in `just lint` holds it,** which the next change of work item 810 adds. It reads
every tracked file and fails on such a name. It holds the names as digests, so that its
own file names none. It leaves out `docs/decisions/` until the second step has landed.
For good it passes over the licences' own texts alone: the files `NOTICE`,
`THIRD-PARTY-NOTICES.txt` and `LICENSE` and their copies, the three lines in
`scripts/notices.py`, and those lines at the top of a file on that script's list.

## Alternatives considered

- **A trademark notice, with the name kept.** Lost: the owner wants no reference, not a
  licensed one.
- **The slogan alone, or the descriptions alone, with the records left as they are.**
  Lost: the records are public pages of the book, and a reader meets the name there.
- **Everything before the tag.** Lost: the records are most of the lines. The release
  would wait for them, and a record is in no package that a registry keeps.
- **One new record that supersedes the 103, with the old ones removed.** Lost: each holds
  its own evidence and the alternatives that lost, which is what a reader opens it for.
- **The check's names in plain words, in a file it skips.** Lost: that file is public too.
- **No licence's notice until a lawyer has answered, or no tag until then.** Lost: the
  first leaves a release that can lack a notice it owes, and the second holds the release
  for an answer that the notice makes unnecessary.

## Evidence

- The rulings are decisions `c6d2cb70` and `87814931`, and for the licence's notice
  `151fea08`, on the Brigade Board, on the project Cavalry, and for the page that maps
  concepts `59472511`, on its requirement R35. Each has the question that was asked and
  the options turned down.
- The comparison of Cavalry's source with the two projects' was made on 2026-12-31. It
  found such functions in some source files of some crates. `NOTICE` names them, and the
  list in `scripts/notices.py` is what the check reads. Both can change after this record.
- The files and lines were counted on 2026-12-31 for the second question.
- `just lint-docs` reads each of the eight renamed records against its own text before
  the rename. In any Accepted record it passes a path that had a record's old file name
  and has the same record's new one, and nothing else. `scripts/lint-docs-range-test.py`
  holds both, with a changed word, another record's number and a name that is no
  record's file, which all fail.

## Consequences

- A reader who knows another transport no longer finds a table that maps its words to
  Cavalry's. The glossary's definitions have to be enough, and a definition that is not
  is a fault to fix.
- A rule that said "copy what the other product does" now says what to do. Where a page
  gave no reason but the comparison, the reason has to be written or the sentence goes.
- Between the two steps the records still carry names that the rest of the tree does not.
- The history of the repository keeps the old words. Nothing rewrites it.
- The explanation page that judged another project's design is removed with the first
  step. Five records name its path as the place of the comparison, 0010, 0011, 0013, 0014
  and 0015. What it changed is in 0010 and 0011, and the page is in the history.
- A link from outside to one of the eight pages of the book breaks. No version of the
  book had been released, so none was promised.
- A new product to leave unnamed is one more digest in the check.
- Revisit this when a comparison has been measured on the same hardware (ADR 0138) and
  the owner wants it published.

## References

- Work item 810, the first step, and work item 811, the second.
- ADR 0119 and `.claude/rules/docs.md`, on what an Accepted record is.
- ADR 0138, which left every comparison until one is measured.
- [ADR 0195](0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md),
  what a frozen page may still change.
- [ADR 0198](0198-release-from-a-tag-through-one-approval-and-read-every-registry-before-each-publish.md),
  what a publish cannot take back.
