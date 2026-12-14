- `spec/client-protocol.md` now says which driver a client works with. A client
  attaches to a driver only when each of the driver's three files is of the version
  the client reads; it reads them as it attaches, before it sends a command, and
  refuses a driver whose files are of another version with an error. The counters
  file's error says which side is the older build and what to do. The pairs Cavalry
  supports are a release's clients and that release's driver: for 0.1.0, the driver
  of 0.1.0. Every client's conformance runner now shows the refusal in its own error
  form, `cavalry_init`'s `CAVALRY_ERR_COUNTERS`, for a driver of an older build and for
  one of a newer build. Nothing a client does changes. The Python client's README and
  its ABI-version error now say that a process keeps the first library that loads,
  and that a library refused for its ABI version is not kept
  ([ADR 0194](docs/decisions/0194-state-which-driver-a-client-works-with-and-show-its-refusal-in-every-client.md)).
