# Report a problem

A how-to page: one task, report a problem with Cavalry so that someone who reads it
later, in another time zone, can find its cause without asking you anything. Two files
carry most of what they need: the report of `cavalry doctor`, and the driver's counters
file, where the driver publishes every counter it keeps (invariant 4). Both are read
after the fact, so a problem can be reported after the driver has stopped.

## Prerequisites

- A GitHub account. A problem is reported as an issue at
  <https://github.com/appshapes/cavalry/issues>, which anyone can read. A
  vulnerability is not: report it privately, as [SECURITY.md](../../SECURITY.md)
  says.
- The driver directory of the driver that had the problem, as it was left. The
  directory is `/dev/shm/cavalry-$USER` on Linux and `${TMPDIR}cavalry-$USER` on macOS,
  unless `--dir` or `CAVALRY_DIR` named another. A driver that stops, or whose process
  dies, leaves its directory in place for `doctor`. Three things take it away, so save
  the files first:
  - the next driver started on the same directory, which remakes it;
  - on Linux, a reboot, which clears `/dev/shm`;
  - on Linux, the end of the user's last login session, when logind removes the user's
    files in `/dev/shm`, as [Run a driver and read
    doctor](run-the-driver.md#when-it-does-not-work) says under "The directory vanished
    under a running driver".

## Steps

1. Write down the versions:

   ```sh
   cavalry --version
   uname -srm
   ```

   You will see `cavalry 0.1.0`, then the system's name, release and machine. On Linux,
   `ldd --version` prints the glibc version on its first line. Then the client's
   version and its runtime's, from the client's project:

   | Client | The client's version | The runtime's version |
   | --- | --- | --- |
   | Rust | `cargo tree -p cavalry --depth 0` | `rustc --version` |
   | Python | `cavalry-try/bin/pip show cavalry-client`, with your venv's path | `python3 --version` |
   | Node.js | `npm ls @appshapes/cavalry` | `node --version` |
   | .NET | `dotnet list package` | `dotnet --version` |
   | Java | the version in the jar's name, `cavalry-0.1.0.jar` | `java -version` |
   | Go | `go list -m github.com/appshapes/cavalry/clients/go` | `go version` |

2. Save `doctor`'s report:

   ```sh
   cavalry doctor > doctor.txt
   ```

   Add `--dir <path>` if the driver ran on another directory, and `--log-dir <path>`
   if it recorded to another log directory. `cavalry doctor` exits 1 when a check
   failed, and writes the whole report either way. The report's first line names the
   directory it read.

3. Save the counters file. It is the file `counters` in the driver directory. On
   Linux:

   ```sh
   tar -czf counters.tar.gz -C /dev/shm/cavalry-$USER counters
   ```

   On macOS:

   ```sh
   tar -czf counters.tar.gz -C "${TMPDIR}cavalry-$USER" counters
   ```

   For another directory, give that directory after `-C`. The file is 6,291,584 bytes,
   mostly zeros: an idle driver's compresses to about 9 KB. It holds the type id, key, label and
   value of every counter. A label begins with the counter's name and names its key,
   most often an id. An endpoint's label is its resolved channel, with a host and port,
   and a client's own counters carry the labels the client gave them. The file holds
   none of a message's bytes. [The counters reference](../reference/counters.md) lists
   every counter it can hold.

4. Read both files before you attach them, because the issue is public. `doctor.txt`
   names the driver directory and the log directory, with your user name in them, and
   each endpoint's channel, with its host and port. The counters file's labels name the
   channels too. List the counters file's text with:

   ```sh
   strings /dev/shm/cavalry-$USER/counters | sort -u
   ```

   On macOS, read `"${TMPDIR}cavalry-$USER/counters"`; `strings` comes with Xcode's
   command line tools, and on Linux with the `binutils` package. Replace in `doctor.txt`
   what you may not publish, and say in the issue what you replaced. The counters file
   cannot be edited: when one of its labels may not be published, leave the file out and
   say so in the issue.

5. Open an issue at <https://github.com/appshapes/cavalry/issues/new>. Give it:

   - What you ran, what you expected, and what happened instead.
   - Every error message whole. Most end with the page that explains them, and that
     page is the first thing the reader opens.
   - The versions from step 1.
   - `doctor.txt` and `counters.tar.gz`, dragged into the issue's text box to attach
     them. GitHub takes a `.txt` and a `.gz` file of up to 25 MB.

## How to verify it worked

The issue shows `doctor.txt` and `counters.tar.gz` as links, and opening each link
downloads the file you attached.

## When it does not work

- **No driver directory.** `tar` exits non-zero, 1 on macOS and 2 on Linux, and says
  it could not open or change to the directory, and `doctor.txt` has a `FAIL
  driver-directory` line. One of the three things in the prerequisites took the
  directory away. Do not attach the `counters.tar.gz` that `tar` left. Attach
  `doctor.txt` alone, and say in the issue that the counters file was gone.
- **Another directory.** The line `cavalry run` printed when it started names the
  directory it ran on, after `driver started on`. Give that directory to `doctor
  --dir` and to `tar -C`.
