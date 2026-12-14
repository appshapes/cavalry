- Every error message and every `cavalry doctor` finding names the section that
  explains it by its URL in the book of its own version,
  `https://appshapes.github.io/cavalry/<version>/<page>.html#<section>`, where it
  named a path in a checkout. Each release's book is held by its GitHub Release and
  put on that site by a workflow
  ([ADR 0197](docs/decisions/0197-publish-each-versions-book-at-a-url-and-name-its-pages-by-it-in-every-message.md);
  [Publish the book](docs/how-to/publish-the-book.md)).
- The book's first page names the page to start at for each kind of page, and the
  links of the reference pages that hold a spec page reach the glossary.
