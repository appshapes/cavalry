- `cavalry doctor`, the client's errors and `cavalry snapshot` name both directories in the
  `cavalry run` that they print: the driver directory, and the log directory that the driver
  had. Before, they printed `cavalry run` alone. Typed in a shell that names a cluster
  member, that started the member on another log directory, an empty one, and nothing
  warned. Where the log directory is not known, the text says so, and that a cluster member
  is never started on another one
  ([Start a driver again](docs/how-to/run-the-driver.md#start-a-driver-again)).
