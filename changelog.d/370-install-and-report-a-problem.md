- Two how-to pages for a user with a package and no checkout:
  [Install Cavalry](docs/how-to/install-cavalry.md) installs the driver and the client
  for each of the six languages and checks them together, and
  [Report a problem](docs/how-to/report-a-problem.md) says what to attach to an issue:
  the report of `cavalry doctor` and the driver's counters file. The README's status
  now says what 0.1.0 does not have: the transport is neither encrypted nor
  authenticated, a cluster's leader is replaced within a stated bound only when its
  process or host is lost, 0.1.0 makes no claim against Aeron's numbers, and what an
  Aeron user reaches for first and 0.1.0 lacks.
- [SECURITY.md](SECURITY.md) says how to report a vulnerability: privately, through
  the repository's "Report a vulnerability", never in an issue.
