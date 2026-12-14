# Install Cavalry

A how-to page: one task, install the driver and the client for your language on one
host, and see the two work together. The driver is the one process per host that
clients attach to through shared memory. Cavalry's native library is in the package of
each of the five clients over it, the Go module's release among them, and the Rust
crate builds from crates.io, so none of the six needs a checkout. Only the Rust one needs a
Rust toolchain.

No release is published yet. The commands below work once 0.1.0 is published (work
item 491); until then, [the ten-minute path](../../README.md#the-ten-minute-path)
runs the driver and a client from a checkout. `just package` runs step 5 for the
Python, Node.js, .NET, Java and Go packages, with packages and a driver it builds
itself, each program outside the checkout, on Linux for every pull request and on macOS
each week. The crates' publish is a dry run
([ADR 0192](../decisions/0192-make-the-nine-crates-publishable-and-dry-run-their-publish-in-ci.md)).

## Prerequisites

- A host that Cavalry is built for:
  - Linux on x86-64 with glibc 2.28 or later. glibc is the C library of most Linux
    systems, and `ldd --version` prints a host's. RHEL 8, Debian 10, Ubuntu 20.04 and
    every later release of the three have it
    ([ADR 0178](../decisions/0178-build-every-native-artefact-for-glibc-2-28-in-an-image-of-it-and-run-it-there.md)).
  - macOS 11 or later on Apple silicon.
- On Linux, `/dev/shm` mounted, which it is on every common distribution, with room
  for the example's logs. The driver's directory goes there. One publication's log on
  `cavalry:ipc` takes 192 MiB and 4 KiB, and the Rust example's logs take about
  288 MiB at their peak. Docker gives a container a `/dev/shm` of 64 MiB, which holds
  none: start the container with `docker run --shm-size=1g`, or give the driver and
  every client another directory with `CAVALRY_DIR`.
- For Python on Debian and Ubuntu, the `python3-venv` package, which `python3 -m venv`
  needs.

## Steps

1. Install the driver, `cavalry`, one of two ways:

   - With Rust 1.89 or later:

     ```sh
     cargo install cavalry
     ```

   - Without Rust: download the release file for your platform, check it against its
     `.sha256` and unpack it, as the first lines of
     [the README's block](../../README.md#without-rust) do, through its `tar -xzf`.
     They need `curl`, `tar`, and `sha256sum` or `shasum`. The file unpacks to
     `cavalry-0.1.0-<target>/`, where `<target>` is `x86_64-unknown-linux-gnu` on
     Linux and `aarch64-apple-darwin` on macOS. From the directory you unpacked it
     in, put that directory on your `PATH`, so that the steps below find `cavalry`:

     ```sh
     t=x86_64-unknown-linux-gnu    # aarch64-apple-darwin on macOS
     export PATH="$PWD/cavalry-0.1.0-$t:$PATH"
     ```

     The `export` holds for this shell alone. Run both lines again in each terminal
     the steps below use, from the same directory, or add the directory's full path
     to `PATH` in your shell's profile file.

   You will see `cavalry 0.1.0` from `cavalry --version`.

2. Start the driver. It needs no arguments and no configuration:

   ```sh
   cavalry run
   ```

   You will see one line on stderr that begins `cavalry run: driver started on` and
   names the driver directory: `/dev/shm/cavalry-$USER` on Linux, and
   `${TMPDIR}cavalry-$USER` on macOS. [Run a driver and read doctor](run-the-driver.md)
   says what else the line holds, and how to give the driver another directory.

3. In another terminal, check the driver:

   ```sh
   cavalry doctor
   ```

   You will see a report whose first line is `cavalry doctor: <directory>, checks run:
   <n>`, and whose `driver-heartbeat` line says the driver is running. `cavalry doctor`
   exits 0 when no check failed. Read every `WARN` line too: `driver-directory-room`
   means the publication of step 5 will be refused.

4. Make a project of your own, outside any checkout, and add the client to it. Each
   package is released at the same version as the driver:

   | Language | Package | Needs |
   | --- | --- | --- |
   | Rust | `cavalry` on crates.io | Rust 1.89 |
   | Python | `cavalry-client` on PyPI; the import is `cavalry` | Python 3.9 and pip 20.3 |
   | Node.js | `@appshapes/cavalry` on npm | Node 20 |
   | .NET | `AppShapes.Cavalry` on NuGet | .NET 10 |
   | Java | `com.appshapes:cavalry` on Maven Central | Java 25 |
   | Go | the module `github.com/appshapes/cavalry/clients/go` | Go 1.24 and a C compiler |

   For your language:

   - Rust:

     ```sh
     cargo new cavalry-try && cd cavalry-try && cargo add cavalry
     ```

   - Python:

     ```sh
     python3 -m venv --upgrade-deps cavalry-try && cavalry-try/bin/pip install cavalry-client
     ```

   - Node.js:

     ```sh
     mkdir cavalry-try && cd cavalry-try && npm init -y && npm install @appshapes/cavalry
     ```

   - .NET:

     ```sh
     dotnet new console -o cavalry-try && cd cavalry-try && dotnet add package AppShapes.Cavalry --version 0.1.0
     ```

   - Java: the jar alone, which has no dependency of its own, from Maven Central:

     ```sh
     mkdir cavalry-try && cd cavalry-try && curl -fLO https://repo1.maven.org/maven2/com/appshapes/cavalry/0.1.0/cavalry-0.1.0.jar
     ```

     A Maven project depends on it as `com.appshapes:cavalry:0.1.0`, as [the client's
     README](../../clients/jvm/README.md#how-a-program-depends-on-it-and-how-that-is-checked)
     shows.

   - Go:

     ```sh
     mkdir cavalry-try && cd cavalry-try && go mod init example.com/try && go get github.com/appshapes/cavalry/clients/go@v0.1.0
     ```

   Each client's README says what its package holds and where it runs:
   [Rust](../../crates/cavalry/README.md),
   [Python](../../clients/python/README.md#the-package),
   [Node.js](../../clients/node/README.md#the-package),
   [.NET](../../clients/dotnet/README.md#the-package),
   [Java](../../clients/jvm/README.md#the-package) and
   [Go](../../clients/go/README.md#the-module).

5. While the driver runs, run the example in that project. Each of the five clients
   over the native library publishes 1,000 messages on `cavalry:ipc`, receives each
   once and in order, and prints one line: `1000 messages over cavalry:ipc, position
   64000`. The program is the one in the client's README, under "Example", with the
   change below. The shell commands there are for a checkout; leave them out.

   - Rust: the program of the ten-minute path,
     [`crates/cavalry/examples/quickstart.rs`](../../crates/cavalry/examples/quickstart.rs),
     as `src/main.rs`, then `cargo run --release`. It prints more lines than one;
     [Run the program](../tutorials/publish-and-subscribe.md#3-run-the-program) says
     which.
   - Python: the program in a file, run with `cavalry-try/bin/python <file>`.
   - Node.js: the program in a file of the project, with `require("./clients/node")`
     made `require("@appshapes/cavalry")`, run with `node`.
   - .NET: the program as the project's `Program.cs`, then `dotnet run`.
   - Java: the program as `Example.java`, then `java --enable-native-access=ALL-UNNAMED
     -cp cavalry-0.1.0.jar Example.java`. Without that flag the JVM prints a warning at
     the client's first native call.
   - Go: the program as the project's `main.go`, then `go run .`, with no build tag.

## How to verify it worked

- `cavalry doctor` exits 0, and its `driver-heartbeat` line says the driver is
  running.
- The example prints `1000 messages over cavalry:ipc, position 64000`, or, in Rust, the
  lines the tutorial shows.

## When it does not work

[Run a driver and read doctor](run-the-driver.md#when-it-does-not-work) explains each
`doctor` line and each refusal. If that does not explain it, [report the
problem](report-a-problem.md), with what `cavalry doctor` printed.
