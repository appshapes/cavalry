# 0199. Keep the release to come on the board, with the landed work that waits for it

- **Status:** Accepted
- **Date:** 2026-12-31
- **Invariants affected:** 6
- **Supersedes:** none

## Context

The Brigade Board is the team's board of work items (ADR 0113). Since 2026-12-26 it also
has a page for the project Cavalry, with its requirements and its releases. The page says
which release is out and which is next, and what each one carries. It is right only when
somebody enters the next release and puts the landed work into it.

No rule asked for that. On 2026-12-27 the owner could not tell from the board which
version of another project was getting ready, and ruled that every repository of the team that is
maintained keeps its releases ahead. On 2026-12-31 the board had Cavalry's release `0.1.0`
as one to come, with no work item in it, while the work for it was on `master`.

A release of Cavalry is not one moment. The tag is pushed, the owner approves, fifteen
names are published, and `verify` then waits up to 45 minutes for the registries (ADR
0198). Other work can land on `master` in that time.

## Decision

The release to come stands on the board's project `Cavalry` before it is cut, and each
landing puts its work item into it once the work item is in Done. The landing comment
names the release.

- **What goes in** is a work item that changes something a user of the release gets: a
  crate, the C header, a client's package, or a page written for users. A work item that
  changes a test, a gate, a workflow, a rule or a decision alone goes into none. No
  session puts an unfinished work item into a release. The owner may plan one for it.
- **The next release is added as soon as the tag is pushed**, before the tagged one is
  published on the board.
- **The release to come is the lowest version that is not out and whose tag
  `v<version>` is not pushed.** `brigade release Cavalry` lists the releases that are
  not out, and `git ls-remote origin refs/tags/v<version>` prints nothing while a
  release's tag is not pushed. From a tag to its publish on the board, two releases are
  not out: the tagged one takes no more work, and a landing goes into the next. When a
  fault stops a tag before the approval, the release is renamed to the next patch
  version before its new tag. The renamed one is then the lowest without a tag, and it
  takes the work that its new tag will carry.
- **A release is published on the board after `verify` is read**, because only then has
  somebody seen what the registries serve. Before the publish, the work in this release
  and in the next is compared with the tag, both ways. What the tag carries goes into
  this release, and what it does not carry goes into the next.
- **The next number** is the one the next release is expected to take. After 0.1.0 that
  is 0.2.0, unless a 0.1.x is to be cut first (ADR 0195). A cut that takes another number
  renames the release to come, which keeps the work in it.
- **No script and no workflow writes on the board.** A person or a session runs each
  command, and what `brigade release publish` asks goes to the owner.

`CLAUDE.md` has the rule, and
[Cut a release](../how-to/cut-a-release.md) has the steps.

## Alternatives considered

- **Add the next release after this one is published on the board.** This was the rule as
  first proposed. Lost: work that lands between the tag and the publish would find only
  the tagged release to go into, and the board would say that the release carried it.
- **The newest release that is not out, as the release to come.** Lost: after a failed
  0.1.0 is renamed 0.1.1, both 0.1.1 and 0.2.0 are without a tag. Work that lands then
  would go into 0.2.0, though the tag of 0.1.1 carries it.
- **No rule; the session that leads the team does it by hand.** Lost: the page is then
  current only while such a session is at work. The owner turned it down.
- **A step of `release.yml`, or a script, that writes on the board.** Lost: the workflow
  would hold a credential for the board beside those that publish. `publish` also asks
  two questions that only the owner answers: where unfinished work goes, and which
  requirements hold.
- **Put every finished work item into the release.** Lost: a reader who asks what 0.1.0
  carries would have to pick the changes they get out of the changes to gates and
  workflows.

## Evidence

- `brigade release show Cavalry 0.1.0` on 2026-12-31 printed `not out` and no work item.
- Another repository of the team landed the same rule on 2026-12-28 (work item 694). Its
  review found the fault in the proposed order, and it adds the next release at the tag.
- A third repository landed it too (work item 696). Its QA ran the commands: a rename
  keeps the work in the release, `brigade work-item release` adds a release and does not
  replace one, and `brigade release publish` does not notice a work item whose commit is
  not in the tag. So the release page compares the two by hand.

## Consequences

- The board answers which version is next and what waits for it, at any time.
- A landing has one more command, after a read of the releases and their tags, and a cut
  has three: add, read and publish.
- No gate holds the rule, since CI does not read the board. The read in step 7 of the
  release page corrects both directions against the tag. It puts into the release a
  work item that a landing forgot, or that went into the next release while the tag
  carries it. It moves into the next release a work item that the tag does not carry.
- Work that lands after the commit to release and before its tag is put into the wrong
  release. The same step finds it.
- So is work that lands after a failed tag and before the release is renamed to the next
  patch version. It goes into the next release, and the new tag may carry it. The same
  step moves it back.
- Revisit this when Cavalry releases from more than one line at a time, for example a
  0.1.x beside 0.2.0. The rule picks one release to come for each landing, the lowest
  without a tag, and that one would then take work that lands on the newer line alone.

## References

- Work item 695 on the Brigade Board, and the owner's decision `d1e1e307` of 2026-12-27
  on the board's project Brigade.
- Work items 694 and 696, the same rule in two other repositories of the team.
- [ADR 0113](0113-track-cavalrys-work-on-the-brigade-board-and-map-the-trello-cards-it-carried.md),
  the board.
- [ADR 0195](0195-freeze-0-1-0s-surfaces-state-what-0-1-x-promises-and-carry-the-linked-crates-notices.md),
  what a 0.1.x may change.
- [ADR 0198](0198-release-from-a-tag-through-one-approval-and-read-every-registry-before-each-publish.md),
  the release's workflow.
