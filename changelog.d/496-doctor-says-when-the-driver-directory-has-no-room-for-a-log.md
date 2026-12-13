- `cavalry doctor` warns on Linux, before the driver refuses anything and before a
  driver has run, when the filesystem under the driver directory has less room than the
  log of one `cavalry:ipc` publication, 192 MiB and 4 KiB, as the 64 MiB that Docker
  gives a container's `/dev/shm` has (`driver-directory-room`). For a driver directory
  in memory it warns when the memory limit of the driver's control group is below that
  (`driver-memory-limit`). Each says what to change. The driver's refusal of a log
  for want of room now names `driver-directory-room` and links the entry that says what
  to do, where it named `driver-directory-backing`, which is silent on a tmpfs. Doctor
  reads a filesystem's room in its own process and no longer runs `df`
  ([ADR 0185](docs/decisions/0185-have-doctor-say-when-the-driver-directory-or-its-memory-limit-has-no-room-for-a-log.md),
  [Run a driver and read doctor](docs/how-to/run-the-driver.md#when-it-does-not-work)).
