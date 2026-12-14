# Publish the book

A how-to page: one task, put the book of every release on its site,
`https://appshapes.github.io/cavalry/<version>/`, after a release or by hand, and
preview a branch's book there. Every error message and `cavalry doctor` finding of a
version names its section in that version's book, so a version's book on the site is
what makes its messages' links answer
([ADR 0197](../decisions/0197-publish-each-versions-book-at-a-url-and-name-its-pages-by-it-in-every-message.md)).

## Prerequisites

- GitHub Pages enabled for the repository, with "GitHub Actions" as its source
  (Settings, Pages, "Build and deployment"). Only a repository's admin can set it.
- The `gh` command, signed in with the right to run the repository's workflows.
- mdBook 0.5.4 on the path, as `just docs` needs it, to write a book file.

## Steps

1. Check that the release holds its book file, `cavalry-book-<version>.tar.gz`, with
   the release's tag in place of `v<version>`:

   ```sh
   gh release view v<version> --json assets --jq '.assets[].name'
   ```

   You will see `cavalry-book-<version>.tar.gz` among the names. When it is not
   there, write it at the tag and upload it:

   ```sh
   git switch --detach v<version>
   just book-file
   gh release upload v<version> target/package/cavalry-book-<version>.tar.gz
   git switch master
   ```

   `just book-file` prints the file's path and size, about 6 MB. The workflow
   `release` writes the file and uploads it with the release's other files
   ([Cut a release](cut-a-release.md)), so a release it published holds it already;
   this step is for a release that does not.

2. Deploy the site. When a run of the workflow `release` for a tag `v<version>`
   completes, `.github/workflows/pages.yml` runs by itself, and deploys when that
   run's job `github` succeeded. That job published the Release; the run's later job,
   `verify`, does not hold back the book. A tag with `-preflight` in its name is that workflow's
   rehearsal of a release, and starts no deploy. The run completes only after
   `verify`'s waits on the registries, so start the deploy by hand as soon as the job
   `github` is green: `gh workflow run pages.yml`. The run that follows by itself
   deploys the same books again. Find the runs:

   ```sh
   gh run list --workflow pages.yml --limit 3
   ```

   You will see a run whose event is `workflow_dispatch` or `workflow_run`. Its jobs
   are `site`, `deploy` and `check`, after `released` for a `workflow_run`, which
   reads whether the job `github` succeeded. After a book file you uploaded in step
   1, or to deploy the site again, run it by hand, at `master`:

   ```sh
   gh workflow run pages.yml
   ```

   It gathers every release's book file and deploys them all, since a deploy
   replaces what the site served.

3. To preview a branch's book on the site, name the branch:

   ```sh
   gh workflow run pages.yml -f preview=<branch>
   ```

   The run builds that branch's book and adds it under
   `https://appshapes.github.io/cavalry/preview/`. The site's root page names it as a
   preview, which is no release. The next deploy without `preview` removes it.

4. To see a site before anything is deployed, build it on your machine. Write the
   book file of your tree, then make the site of the files in one directory:

   ```sh
   just book-file
   mkdir -p target/pages/books && cp target/package/cavalry-book-*.tar.gz target/pages/books/
   python3 scripts/pages.py site target/pages/books target/pages/site
   ```

   You will see `pages: the site in target/pages/site holds the book of 0.1.0`, or of
   the version your tree is at. Open `target/pages/site/index.html` in a browser. The
   site's directory must not exist yet: delete it before you make it again.

## How to verify it worked

- The run's `check` job is green. It read one section of the newest version's book at
  its URL. The newest is the version that the root page of the run's own deploy names:
  that page carries the run's id, as `<meta name="cavalry-run" content="<run id>">`.
- From any machine:

  ```sh
  python3 scripts/pages.py check
  ```

  You will see `pages:
  https://appshapes.github.io/cavalry/<version>/reference/client-protocol.html#the-driver-directory
  answers`, with the newest version.

## When it does not work

- **The `deploy` job fails, and the site never answered.** Pages is not enabled for
  the repository, or its source is a branch and not GitHub Actions. An admin sets the
  source as the prerequisites say. Then run step 2.
- **The `deploy` job is refused by the environment's rules.** The environment
  `github-pages` deploys only the branches and tags its rules name, which Settings,
  Environments, `github-pages` shows. A run of `workflow_run`, and one by hand at
  `master`, run at the default branch. Run it at `master`, and name a branch you want
  to see with `-f preview=`, not with `--ref`.
- **The `site` job prints `pages: release v<version> has no book file`.** That
  release's book was not uploaded, so the site has no book of it. Upload it as step 1
  says, then run `gh workflow run pages.yml`.
- **The `site` job fails with `gh release download v<version> failed`.** Nothing was
  deployed, since a site made without that book would take it off the site. Most
  often GitHub did not answer the download: run `gh workflow run pages.yml` again once
  [GitHub's status page](https://www.githubstatus.com) shows Actions and the API
  working. If the message says the release has no file of the pattern, in words other
  than the two of `NO_BOOK` in `scripts/pages.py`, a newer `gh` reworded them: add its
  words to `NO_BOOK`.
- **The `released` job fails with `could not read the jobs of run`.** GitHub did not
  answer, and nothing was deployed. Once it does, re-run the run's failed jobs, or
  run `gh workflow run pages.yml`.
- **The `released` job fails with `lists no job named github`.** The workflow
  `release` no longer has a job of that name, so nothing here can tell whether the
  Release was published. Find the job that publishes it in
  `.github/workflows/release.yml`, set `PUBLISHING_JOB` in `scripts/pages.py` to its
  name, and run `gh workflow run pages.yml`.
- **The `check` job fails with `did not answer with this run's root page, stamped
  <run id>, in 20 reads 15 s apart`.** Pages did not serve the run's deploy within
  five minutes. Read the `deploy` job's log, and the repository's Pages settings. Once
  they are right, re-run the `check` job alone: it keeps the run's id.
- **The `check` job fails with `did not answer with id="the-driver-directory"`.** Pages
  served the run's root page, but not that section of the version it names. Read the
  `deploy` job's log. Then unpack that version's book file as step 4 does, and look for
  `reference/client-protocol.html` and its `id="the-driver-directory"` in it.
- **`just docs` fails with `urls: ... which is no id of that page; mdBook wrote
  <id>`.** A message names a section by an id that mdBook does not give that heading.
  Name the id mdBook wrote in the message's `doc_url!`. A heading that changed its
  words changed its id, so every message that names it changes with it.
- **`just docs` fails with `urls: ... joins a section to DOC at run time` or `...
  which names a section already`.** A message puts a section chosen at run time, which
  no check can read, after a page's constant, or puts a section after a constant that
  holds one already. Name the
  page and the section in one `cavalry_proto::doc_url!("<kind>/<page>", "<section>")`.
- **`just docs` fails with `urls: ... bytes: the C ABI keeps a message's section whole
  up to 122 bytes of URL`.** A C caller reads a message through a buffer of 512
  bytes, at most 511 of message, which keeps the end of a long message only up to that
  length
  ([C ABI, "The message"](../reference/c-abi.md#the-message)). Name a section whose id
  is shorter.
- **`just docs` fails with `urls: the built book's ... which is no file of the book` or
  `... whose page has no id`.** A link of the built book is dead. The finding names the built
  page and the link. Fix the link in the page's source, `docs/<page>.md`, or in the
  `spec/` page it includes.
- **`just lint-docs` fails with `paths: ... names docs/<kind>/<page>.md as a path`.**
  A message names its page as a path in a checkout. Name it by its URL:
  `cavalry_proto::doc_url!("<kind>/<page>", "<section>")`.
