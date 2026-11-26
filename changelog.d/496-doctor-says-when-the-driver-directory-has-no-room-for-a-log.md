- `cavalry doctor` warns on Linux, before the driver refuses anything, when the
  filesystem under the driver directory has less room than the log of one `cavalry:ipc`
  publication, 192 MiB and 4 KiB, as a container's default `/dev/shm` of 64 MiB has
  (`driver-directory-room`), and when the memory limit of the driver's control group is
  below that (`driver-memory-limit`). Each says what to change
  ([ADR 0181](docs/decisions/0181-have-doctor-say-when-the-driver-directory-or-its-memory-limit-has-no-room-for-a-log.md),
  [Run a driver and read doctor](docs/how-to/run-the-driver.md#when-it-does-not-work)).
