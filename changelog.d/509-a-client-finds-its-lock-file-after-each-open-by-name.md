- A client stopped across a driver's restart no longer writes into, or reads as its
  own, the next driver's log of another stream that has its log's registration id.
  After each open of a log or file by its name, the client looks for its own lock
  file through its handle on `clients/`. It closes with `client-timeout` when that
  file is gone, before anything it opened reaches it. A cluster member does the same
  look before it renames or removes its file of its log's recordings.
  [ADR 0186](docs/decisions/0186-look-for-the-clients-lock-file-after-each-open-by-name.md)
