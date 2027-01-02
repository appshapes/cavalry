- `cavalry record` and `cavalry replay` read an instant, and `start`, in the log directory
  that the running driver records into, and need no `--log-dir` for it. They refuse another
  one. Before, `--truncate` and `--purge` by an instant read the default directory or the one
  named, and where the driver recorded elsewhere they could remove recorded data that was to
  stay, and say that it went well. The driver names its directory in the counter
  `log.directory`, and `cavalry doctor` prints it and warns when it was given another
  ([ADR 0234](docs/decisions/0234-have-the-driver-name-its-log-directory-in-a-counter.md)).
