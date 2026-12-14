- A driver refuses to start, with `driver refused (log-in-driver-directory)`, when its
  log directory is the driver directory or lies under a name the driver removes at
  each start, such as `--log-dir <dir>/publications/log`. Each start used to remove
  such a log's recordings. The refusal makes nothing in either directory, and two
  paths to one place, through `.`, `..` or a link, count as one. A driver's
  `publications/`, `images/` or `clients/` now counts as the driver's only when it
  holds what a driver makes there, so a person's `images/` beside a `pid` of another
  program's is refused instead of removed
  ([ADR 0191](docs/decisions/0191-refuse-a-log-directory-a-drivers-start-would-remove.md);
  [Run the driver](docs/how-to/run-the-driver.md)).
