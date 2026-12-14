# 0197. Publish each version's book at a URL, and name its pages by it in every message

- **Status:** Accepted
- **Date:** 2026-12-14
- **Invariants affected:** 6, 4
- **Supersedes:** none

## Context

Every error message and every `doctor` finding names the page and section that
explains it (`CLAUDE.md`, Documentation; `spec/client-protocol.md`, "Events": an error
message ends "with the page and section that explains it"). Today it names them as a
path in a checkout, `see docs/reference/client-protocol.md#the-driver-directory`.
On `master` at 97c8366, 247 lines of Rust in the nine crates name a page that way:
172 under `src/`, 16 of them generated from `counters.toml` and `config.toml`, 69
under `tests/` and 6 under `examples/`. They name 86 places in 24 pages: 70 sections,
and 16 pages named whole. The reader of 0.1.0 installs a
package (ADR 0195) and has no checkout, so the path names a file they do not have.

The book that holds those pages is built by `just docs` into `target/book`, with
mdBook 0.5.4 (ADR 0006), and published nowhere. A path also says nothing of the
version: a message of 0.1.0 read beside the book of a later version can name a
section that moved or changed.

Where the book is published is the owner's decision, `d-20261214-5de0f0`. He ruled on
2026-12-14: "Default address, a worker enables Pages", GitHub Pages at the
repository's own address, `https://appshapes.github.io/cavalry` (work item 370). Pages deploys from a workflow
through an environment, `github-pages`, whose rule for branches and tags "is matched
against the `GITHUB_REF` of the workflow run" (GitHub's documentation, "Deployments
and environments"). GitHub does not document the rule it gives that environment by
default. A run at the default branch passes a rule that names the default branch,
and a run started by a tag may not.

## Decision

**Each release's book is built once, at its release, and kept beside it.**
`just book-file` builds the book at the version of the tree and writes
`target/package/cavalry-book-<version>.tar.gz`. The file unpacks to
`cavalry-book-<version>/`, the book's own files. It goes on the GitHub Release with
the release files (ADR 0196). Work item 491 builds the workflow `release`, which
uploads the release files: that workflow runs `just book-file` at the release's tag
and uploads the book file with them. Until it does, the person who publishes a
release runs `just book-file` at its tag and uploads the file with `gh release
upload` (`docs/how-to/publish-the-book.md`). A version's book is never built again.

**Pages holds every release's book, each under its version.**
`.github/workflows/pages.yml` gathers the book file of every published release,
unpacks each into `<version>/`, and deploys the whole site to GitHub Pages.
`https://appshapes.github.io/cavalry/<version>/` is that version's book. The site's
root page lists the versions and sends the reader to the newest. The workflow runs
at `master`, never at a tag:

- on `workflow_run` of `release`, work item 491's workflow, when its run for a tag
  `v<version>` completes and its job `github`, which publishes the Release (ADR
  0198), succeeded. The run's later job, `verify`, reads the registries once the
  release is out, and what it finds does not hold back the book. A tag with
  `-preflight` in its name is that workflow's rehearsal of a release, which
  publishes no book, and starts nothing here;
- on `workflow_dispatch`, which a person starts with no input as soon as a release's
  job `github` is green, since the run completes only after `verify`'s waits, or to
  deploy the site again. With a ref, it adds that ref's book, built then, under
  `preview/`, which the root page names as no release.

A run without `preview` makes the site from the published Releases alone, so two such
runs with the same Releases deploy the same books, and the second changes nothing but
the run's id on the root page (below). A preview stays until the next run without one.
Runs go one at a time.

After the deploy the workflow reads one page and one section of the newest version's
book at its URL, and fails when either does not answer. The newest is the version that
the root page of the run's own deploy names. Pages serves a deploy a minute or two
after it, and until then it serves an earlier root page, which names an older version
or none. So the root page carries the run's id, `GITHUB_RUN_ID`, which every job of
the run reads and a re-run of one job keeps. The check reads the root page until it
carries its own run's id, then that version's section, within one bound of 20 reads
15 s apart. Each read waits at most 10 s, so even when every read hangs the check
ends inside its job's time limit and says what to do next.

**Every message names its page by its URL in the book of its own version.**
`cavalry_proto::doc_url!("reference/client-protocol", "the-driver-directory")` is
`https://appshapes.github.io/cavalry/0.1.0/reference/client-protocol.html#the-driver-directory`
in a crate of version 0.1.0. It is a `concat!` of literals and
`env!("CARGO_PKG_VERSION")`, so it is a `&'static str` made at compile time, and a
message that formats it does no work that it did not do before. A page alone is
`doc_url!("reference/c-abi")`, and `doc_url!()` is the book of the version.
`cavalry_proto::BOOK` is the address under which every version's book is, and a test
holds it equal to the macro's. A message takes one of three forms:

- The crates' code names `doc_url!`: the 172 lines under `src/`, and 65 of the 69
  under `tests/`. The other four are a test's own failure message, which keeps its
  path (below). `gen-counters.py` and `gen-config.py` turn a path in the text of a
  counter or a key into it. `counters.toml` and `config.toml` keep
  their paths, which the reference pages show as links.
- The generated clients, whose messages were paths too, write the URL out, at the
  workspace's version, the one every client is released at. A template writes
  `@BOOK@`, and its writer makes it the book's address and version
  (`clients/book.py`), as it fills its other marks.
- An example of `crates/*/examples`, which a reader copies into a program of their
  own, writes the URL out too: the 6 lines there. There `doc_url!` would name the
  version of the reader's own program.

A test's own failure message, and the bench harness's messages, keep their paths:
their reader runs them in a checkout, where the path opens at their commit.

**Two gates hold the form.** `just docs` builds the book, then reads every
`doc_url!` under `crates/*/src`, generated files included, and every URL of the book
written out in a page, a README, a client or an example. It fails when the page is
not in the built book, the section is not the id mdBook gave one of that page's
headings, a section is joined to a page's constant at run time or to a constant that
names a section already, a URL is longer than the 122 bytes the C ABI keeps whole at
a message's end, or a URL written out names a version other than the tree's
(`scripts/lint-docs.py urls`). The same check reads every link of the built book, as
a reader clicks it, and fails on one that names no file of the book or no id of its
page. `just lint-docs` fails on a string in the Rust under `crates/*/src` or
`crates/*/examples`, or in a client's code or its generator, that names a page as a
path, `docs/<kind>/<page>.md`. A new version makes the URLs written out stale, and the
version's change writes them again. A decision's URLs are not read: an Accepted
decision is not edited, and its URLs name the version it was written at.

**A client reads a message in either form.** A client checks that a driver's
message ends with its section, so that it can show it as it came. It accepts the URL
and the path both, because a client may attach to a driver of an older version that
still writes the path (`crates/cavalry-client/src/error.rs`, `ends_with_its_section`).

**A link out of `docs/` points at GitHub.** A link of a page in `docs/` to a file
outside it, `../../README.md#without-rust` or `../../spec/udp.md`, resolves in a
checkout and on GitHub, and is a 404 in a published book. The preprocessor
`scripts/book-links.py` rewrites each such link, as mdBook builds the book, to
`https://github.com/appshapes/cavalry/blob/<ref>/<path>`, the ref being `v<version>`
for a release's book, the preview's ref for a preview, and `master` for any other. The pages in the repository keep
their relative links.

A reference page that is a spec page, `\{{#include ../../spec/<page>.md}}` alone, holds
links written from `spec/`, as `../docs/glossary.md`, which mdBook reads from
`docs/reference/` and so names no page. The preprocessor reads such a page's links
from `spec/`: one into `docs/` is written from the reference page's directory, and
one to a spec page that the book holds goes to its reference page.

**The book's first page is a page of contents.** mdBook writes the first chapter a
second time as the book's root, `index.html`, with the links it has in its own
directory. With the tutorial first, eight of its links, written from `tutorials/`,
named no page at the root, which is the page each version's address shows. The first
chapter is `docs/README.md`, at the root of `docs/`: the title, one line on what
Cavalry is, the page to start at for each kind and the list of the decisions, with
no step, command or code (`.claude/rules/docs.md`).

## Alternatives considered

- **A `gh-pages` branch** that each release adds its book to. It needs a workflow
  that pushes to the repository, and a branch of generated files that grows with
  every version. The release's own file and Pages' artefact do the same with neither.
- **Build every tag's book again at each deploy.** One deploy would check out every
  tag and run mdBook on each. A later mdBook, preprocessor or Python could build an
  old version's book differently, or not at all. A file built once, at the release,
  is the book that was released.
- **Keep paths in the messages, and make a URL of them where a message is shown,**
  in `cavalry doctor` and in each client. Six clients and the command line would
  each hold the rule, the C ABI's message would still be a path, and a message
  logged by a program would keep the path. A URL in the message is one rule in one
  crate.
- **One unversioned book, `https://appshapes.github.io/cavalry/`.** A 0.1.0 message
  would name a section of the newest book, which may have moved.
- **Deploy from the release's tag run,** as one of its jobs. Its `GITHUB_REF` is the
  tag, which a rule that names the default branch refuses (Context). A run at
  `master` needs no rule changed and nothing more of the owner.
- **Hand the newest version from the job that makes the site to the check,** as an
  output of that job. The check would wait for that version's section. But a root
  page with no release, or a deploy of the versions the site served already, answers
  as well before the run's deploy is served as after it. The run's id on the root
  page tells the run's own deploy from every other.
- **Check the anchors with `lint-docs`' own rule for headings,** `canon`, which drops
  every character but letters and digits so that GitHub's and mdBook's ids compare
  equal. A message then names an id that `canon` accepts and mdBook did not write,
  and the link lands at the top of the page. The built book's `id`s are the ids
  that will be served.

## Evidence

- The built book's links, read by the new check in three builds of this change's
  tree at 0d33dcb, each a copy of it in which one thing differs. That commit is one of
  the pull request of work item 370's part 2, which keeps it after the squash merge. With the tutorial
  first and without the spec rule: 10,312 links, 16 of them dead. Four were the spec
  pages' `../docs/glossary.md`, three in the durable log and one in the cluster
  protocol, which the book wrote from `reference/`, and four their copies in the
  page that prints the whole book. Eight were the tutorial's, at the root. With the
  spec rule: 10,312 links, the tutorial's eight dead. With the first page as well:
  10,309 links, none dead.
- The counts in Context are of `master` at 97c8366, by a script over every `.rs`
  file of `crates/` that skips comment lines.
- A `doc_url!` nested in `concat!` compiles and gives one literal: rustc 1.99,
  edition 2024, `concat!("; see ", doc_url!("reference/c-abi", "result-codes"))` is
  `; see https://appshapes.github.io/cavalry/0.1.0/reference/c-abi.html#result-codes`.
- A message's tail survives the C ABI's buffer of 512 bytes, which keeps a long
  message's tail from `; see ` (`crates/cavalry-ffi/src/error.rs`, `BUFFER`); its
  tests run on the URLs.
- The book of 0.1.0, built by `scripts/book-file.py` from this change's tree at
  0d33dcb: a file of 6,479,516 bytes, 293 files of 24,449,551 bytes unpacked, whose 404 page names `/cavalry/0.1.0/` and whose
  links out of `docs/` name `v0.1.0`. `scripts/pages.py site` made a site of it with
  its root page and `0.1.0/reference/client-protocol.html#the-driver-directory`.
- GitHub's documentation, read on 2026-12-14: "Using custom workflows with GitHub
  Pages" (a deploying job needs `pages: write` and `id-token: write`) and
  "Deployments and environments" (a rule is matched against `GITHUB_REF`).

## Consequences

- A stranger with a package follows a message to the section that explains it, in
  the book of the version they run.
- A message is about 40 bytes longer.
- A section whose heading changes after a release keeps its old id in that release's
  book, so a released message never loses its section. On `master`, `just docs`
  fails until every `doc_url!` names the new id.
- Each release adds a book file of about 6 MB to its GitHub Release, and the site
  about 24 MB. GitHub limits a Pages site to 1 GB, about 40 versions at this size.
  `scripts/pages.py` has no bound of its own: past 1 GB the deploy fails, and every
  book stays in its release.
- Nothing is published before Pages is enabled for the repository, with GitHub
  Actions as its source, which the owner's ruling gives a worker to do once this
  change lands. Until then `pages.yml` fails at its deploy, and the messages name a
  URL that does not answer.
- Revisit when the book moves to another address, or the site nears 1 GB, which is
  when the site must hold fewer versions than every release. The
  address is `BOOK` and the macro's literal in `cavalry-proto`, and the release files
  keep the books.

## References

- Work item 370, part 2; the owner's decision `d-20261214-5de0f0`.
- ADR 0006, the book; ADR 0165, the decisions' pages; ADR 0195, the packages of 0.1.0;
  ADR 0196, the release files; work item 491, the workflow `release`, and ADR 0198,
  its job `github`, which publishes the Release.
- `spec/client-protocol.md`, "Events", error message.
- `crates/cavalry-proto/src/lib.rs`, `doc_url!` and `BOOK`; `clients/book.py`;
  `scripts/lint-docs.py`, `paths` and `urls`; `scripts/book-file.py`, `just
  book-file`; `scripts/book-links.py`; `scripts/pages.py`;
  `.github/workflows/pages.yml`.
