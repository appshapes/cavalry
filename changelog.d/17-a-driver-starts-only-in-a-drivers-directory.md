- A driver starts only in a directory that is empty or a driver's. Any other is refused
  with `driver refused (not-driver-directory)`, which names the directory and what is in
  it, and nothing there changes. A mistyped `--dir` or `CAVALRY_DIR` used to remove
  everything in the directory it named. In a driver's directory the starter now removes
  only the names a driver or its clients make, so a log directory kept inside the driver
  directory keeps its recordings across a restart
  ([ADR 0188](docs/decisions/0188-start-a-driver-only-in-an-empty-directory-or-a-drivers.md);
  [Run the driver](docs/how-to/run-the-driver.md)).
