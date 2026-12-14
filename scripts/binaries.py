#!/usr/bin/env python3
"""The driver's binaries for a user with no Rust toolchain (work item 489; ADR 0196):
one release file for each platform, a gzip-compressed tar file built from the `cavalry`
binary that `cargo build --release -p cavalry --bin cavalry` writes, and checked as a
user who downloaded it would use it. It is a "release file" here, never an "archive",
which in Cavalry, as in Aeron, names the driver's recordings.

  pack <binary> <directory>
      Packs <binary> into <directory>/cavalry-<version>-<target>.tar.gz, with a
      <name>.sha256 beside it in the form `sha256sum -c` and `shasum -a 256 -c` read.
      The target is read from the binary's own bytes: an ELF file for x86-64 is
      x86_64-unknown-linux-gnu, and a Mach-O file for arm64 is aarch64-apple-darwin.
      Any other is refused. The version is the workspace's, Cargo.toml's
      [workspace.package]. The file holds one directory, cavalry-<version>-<target>/,
      and in it `cavalry`, `LICENSE` and `THIRD-PARTY-NOTICES.txt`, the repository's
      own two files (ADR 0195), and a README.md this script writes. The same binary
      and files give the same bytes: the entries are sorted, owned by 0, and dated by
      HEAD's commit, and gzip's own date is 0. Prints the file's path last.

  check <release file>
      Checks the release file as a user gets it, on the platform it is for, since it
      runs the binary: its .sha256 names it and matches; it holds
      the five entries above and nothing else, with no link and no path outside its
      directory; its LICENSE and notices are the checkout's; unpacked in a temporary
      directory outside the checkout, the binary needs glibc 2.28 at most on Linux
      (scripts/glibc-floor.py, ADR 0178) or macOS 11 at most on macOS, and its
      `--help` exits 0. Then it starts the binary as a driver on a directory of its
      own, waits up to 10 s for `cavalry doctor` to say it is running, requires
      `doctor` to report no failed check, stops the driver with SIGTERM, requires it
      to exit 0 within 10 s, and requires `doctor` to exit 1 on the closed driver.

`just package` runs both on the binary it has just built, at the floor on Linux, so CI
builds and checks the Linux release file for every change, and the Mac's in its weekly run
and before a release (`just pre-release`). Work item 491's workflow uploads the two
release files and their .sha256 files to the release's GitHub Release. Nothing here
publishes. `scripts/quickstart.sh` packs one too, as the stand-in for a download, for
the README's path with no cargo.

The binary is not stripped further than cargo leaves it: the release profile drops the
debug information, and the symbols that remain name the functions of a backtrace, for
0.42 MB on macOS (ADR 0196, Evidence).

Python 3.9 standard library only (ADR 0003).
"""

import gzip
import hashlib
import importlib.util
import io
import os
import re
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
HELP = "see docs/how-to/check-the-drivers-binaries.md"
NOTICES = "THIRD-PARTY-NOTICES.txt"
# The binary's own bound: 3.2 MB on macOS today (ADR 0196, Evidence). One four times
# that size has taken something it should not have.
MOST_BYTES = 12 * 1024 * 1024
WAIT_SECONDS = 10
MACOS_FLOOR = (11, 0)
# ELF's e_machine for x86-64, and Mach-O's cputype for arm64.
ELF_X86_64 = 0x3E
MACH_O_ARM64 = 0x0100000C
TARGETS = ("x86_64-unknown-linux-gnu", "aarch64-apple-darwin")


def fail(what):
    print(f"binaries: {what}; {HELP}", file=sys.stderr)
    sys.exit(1)


def say(what):
    print(f"binaries: {what}", flush=True)


def module(name, *path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(ROOT, *path))
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


def own(name):
    """The repository's own file of that name, which the release file carries."""
    return os.path.join(ROOT, name)


def version():
    with open(os.path.join(ROOT, "Cargo.toml"), encoding="utf-8") as f:
        manifest = f.read()
    try:
        return module("generate_python_package", "clients", "generate_python_package.py").workspace_version(manifest)
    except ValueError as error:
        fail(str(error))


def target(data):
    """The target a binary was built for, from its own header; None for any other."""
    if data[:4] == b"\x7fELF" and len(data) > 20 and data[4] == 2 and data[5] == 1:
        if int.from_bytes(data[18:20], "little") == ELF_X86_64:
            return "x86_64-unknown-linux-gnu"
    if data[:4] == b"\xcf\xfa\xed\xfe" and int.from_bytes(data[4:8], "little") == MACH_O_ARM64:
        return "aarch64-apple-darwin"
    return None


def name(version, triple):
    return f"cavalry-{version}-{triple}"


def readme(version, triple):
    """The release file's README.md: what the files are, how to run the driver, and
    where to read on. Plain text that reads as Markdown.

    A command line, indented four spaces, holds the command and nothing after it, as
    the repository README's path without Rust does: interactive zsh, macOS's default
    shell, runs with `interactivecomments` off, so a `#` after a command is one more
    argument, and a `;` in the words after it ends the command and runs the rest.
    binaries-test.py holds every command line to this."""
    return f"""# cavalry {version} for {triple}

The driver of Cavalry, a brokerless message transport with a durable log: one per host.
Every client, in any language, connects to it through shared memory.

Start the driver in the background. From the same shell, `kill -TERM $!` stops it with
SIGTERM:

    ./cavalry run &

`cavalry doctor` explains the driver from its counters. It exits 0 while the driver
runs and no check fails, and 1 when a check failed:

    ./cavalry doctor

Every command and its flags:

    ./cavalry --help

A client of {version} works with this driver of {version}. The clients and their packages:
https://github.com/appshapes/cavalry/tree/v{version}/clients

The ten-minute path: https://github.com/appshapes/cavalry/blob/v{version}/README.md#the-ten-minute-path

LICENSE is Cavalry's licence. THIRD-PARTY-NOTICES.txt holds the notices of the crates
the binary is built from, and of Rust's standard library, which it links.
"""


def commit_time():
    """HEAD's commit time, the date of every entry, so one commit gives one release file."""
    # safe.directory: in the floor's container the checkout belongs to another user.
    result = subprocess.run(["git", "-c", f"safe.directory={ROOT}", "-C", ROOT, "log", "-1", "--format=%ct"],
                            capture_output=True, text=True)
    return int(result.stdout.strip()) if result.returncode == 0 and result.stdout.strip().isdigit() else 0


def read(path, what, remedy=""):
    try:
        with open(path, "rb") as f:
            return f.read()
    except OSError as error:
        fail(f"{what}, {path}, cannot be read: {error.strerror}{'; ' + remedy if remedy else ''}")


def pack(binary, directory):
    data = read(binary, "the binary")
    triple = target(data)
    if triple is None:
        fail(f"{binary} is neither an ELF file for x86-64 nor a Mach-O file for arm64, and the release's binaries "
             f"are for {' and '.join(TARGETS)} alone")
    if len(data) > MOST_BYTES:
        fail(f"{binary} is {len(data)} bytes, over the bound of {MOST_BYTES}: build it with cargo's release "
             f"profile, `cargo build --release -p cavalry --bin cavalry`, which leaves out the debug information")
    licence = read(own("LICENSE"), "the repository's LICENSE")
    notices = read(own(NOTICES), f"the repository's {NOTICES}",
                   "every artefact carries it (ADR 0195), and `python3 scripts/notices.py` writes it")
    release = version()
    top = name(release, triple)
    when = commit_time()
    files = [("LICENSE", licence, 0o644), ("README.md", readme(release, triple).encode(), 0o644),
             (NOTICES, notices, 0o644), ("cavalry", data, 0o755)]
    raw = io.BytesIO()
    with gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=0, compresslevel=9) as zipped:
        with tarfile.open(fileobj=zipped, mode="w", format=tarfile.PAX_FORMAT) as tar:
            folder = tarfile.TarInfo(top)
            folder.type, folder.mode, folder.mtime = tarfile.DIRTYPE, 0o755, when
            tar.addfile(folder)
            for entry, content, mode in sorted(files):
                info = tarfile.TarInfo(f"{top}/{entry}")
                info.size, info.mode, info.mtime = len(content), mode, when
                tar.addfile(info, io.BytesIO(content))
    os.makedirs(directory, exist_ok=True)
    path = os.path.join(directory, f"{top}.tar.gz")
    with open(path, "wb") as f:
        f.write(raw.getvalue())
    digest = hashlib.sha256(raw.getvalue()).hexdigest()
    with open(path + ".sha256", "w", encoding="utf-8") as f:
        f.write(f"{digest}  {top}.tar.gz\n")
    say(f"packed {top}.tar.gz, {len(raw.getvalue())} bytes, from {binary}, {len(data)} bytes, with LICENSE, "
        f"{NOTICES} and README.md; SHA-256 {digest}")
    print(path)
    return path


def members(path):
    """The release file's entries, checked: one directory and four files in it, no link, no
    path that leaves it. Gives (top, {name: TarInfo})."""
    try:
        with tarfile.open(path, "r:gz") as tar:
            entries = tar.getmembers()
    except (OSError, tarfile.TarError) as error:
        fail(f"{path} is not a gzip-compressed tar file: {error}")
    base = os.path.basename(path)
    if not base.endswith(".tar.gz"):
        fail(f"{path}'s name does not end in .tar.gz")
    top = base[:-len(".tar.gz")]
    found = {}
    for entry in entries:
        if entry.name == top and entry.isdir():
            continue
        inside = entry.name[len(top) + 1:] if entry.name.startswith(top + "/") else None
        if inside is None or "/" in inside or inside in ("", ".", "..") or not entry.isfile():
            fail(f"{path} holds {entry.name!r}, and the release file holds the directory {top}/ and four files in it "
                 f"alone, with no link and no other directory")
        found[inside] = entry
    wanted = {"cavalry", "LICENSE", NOTICES, "README.md"}
    if set(found) != wanted:
        fail(f"{path} holds {sorted(found)} in {top}/, not {sorted(wanted)}")
    if not found["cavalry"].mode & 0o111:
        fail(f"{path}'s cavalry is not executable: its mode is {oct(found['cavalry'].mode)}")
    return top, found


def minos(binary):
    """The oldest macOS a Mach-O file loads on, from `otool -l`."""
    try:
        result = subprocess.run(["otool", "-l", binary], capture_output=True, text=True, timeout=60)
    except (OSError, subprocess.TimeoutExpired) as error:
        result = None
        problem = str(error)
    else:
        problem = f"it exited {result.returncode} and printed {result.stderr.strip()[:200]!r}"
    if result is None or result.returncode != 0:
        fail(f"`otool -l {binary}` did not run: {problem}; it comes with Apple's command line tools, "
             f"`xcode-select --install`")
    listing = result.stdout
    found = re.search(r"^\s*minos (\d+)\.(\d+)", listing, flags=re.M)
    return (int(found.group(1)), int(found.group(2))) if found else None


def run_quietly(arguments, env, wait=WAIT_SECONDS):
    try:
        return subprocess.run(arguments, capture_output=True, text=True, env=env, timeout=wait)
    except subprocess.TimeoutExpired:
        fail(f"`{' '.join(arguments)}` did not finish in {wait} s")


def driver(binary, work):
    """Starts the binary as a driver on a directory of its own, checks it with doctor,
    and stops it with SIGTERM."""
    base = "/dev/shm" if os.path.isdir("/dev/shm") else work
    directory = tempfile.mkdtemp(prefix="cavalry-binaries-", dir=base)
    env = dict(os.environ, CAVALRY_DIR=os.path.join(directory, "driver"),
               CAVALRY_LOG_DIR=os.path.join(directory, "log"), XDG_DATA_HOME=os.path.join(directory, "data"))
    process = subprocess.Popen([binary, "run"], stdout=subprocess.PIPE, stderr=subprocess.STDOUT, env=env)
    try:
        deadline = time.monotonic() + WAIT_SECONDS
        report = ""
        while time.monotonic() < deadline:
            if process.poll() is not None:
                fail(f"the driver exited {process.returncode} at its start and printed "
                     f"{process.stdout.read().decode('utf-8', 'replace')!r}")
            report = run_quietly([binary, "doctor"], env).stdout
            if "is running" in report:
                break
            time.sleep(0.1)
        else:
            fail(f"`cavalry doctor` did not say the driver is running within {WAIT_SECONDS} s; it printed {report!r}")
        doctor = run_quietly([binary, "doctor"], env)
        if doctor.returncode != 0 or not re.search(r"\b0 failed\b", doctor.stdout):
            fail(f"`cavalry doctor` exited {doctor.returncode} on the running driver and printed {doctor.stdout!r}")
        process.send_signal(signal.SIGTERM)
        try:
            code = process.wait(timeout=WAIT_SECONDS)
        except subprocess.TimeoutExpired:
            fail(f"the driver did not exit within {WAIT_SECONDS} s of SIGTERM")
        if code != 0:
            fail(f"the driver exited {code} on SIGTERM and printed {process.stdout.read().decode('utf-8', 'replace')!r}")
        closed = run_quietly([binary, "doctor"], env)
        if closed.returncode != 1:
            fail(f"`cavalry doctor` exited {closed.returncode} on the closed driver, and it exits 1 there")
        return re.search(r"\b0 failed, \d+ warnings?", doctor.stdout)
    finally:
        if process.poll() is None:
            process.kill()
            process.wait()
        if process.stdout is not None:
            process.stdout.close()
        shutil.rmtree(directory, ignore_errors=True)


def check(path):
    data = read(path, "the release file")
    listed = read(path + ".sha256", "the release file's .sha256").decode("utf-8", "replace")
    digest = hashlib.sha256(data).hexdigest()
    if listed != f"{digest}  {os.path.basename(path)}\n":
        fail(f"{path}.sha256 reads {listed!r}, and the file's SHA-256 is {digest}: the line must be "
             f"`{digest}  {os.path.basename(path)}`, as `sha256sum -c` reads it")
    top, found = members(path)
    release = version()
    triple = next((t for t in TARGETS if top == name(release, t)), None)
    if triple is None:
        fail(f"{path} is named {top}, and the release's are {' and '.join(name(release, t) for t in TARGETS)}")
    here = {("Linux", "x86_64"): TARGETS[0], ("Darwin", "arm64"): TARGETS[1]}.get((os.uname().sysname,
                                                                                os.uname().machine))
    if here != triple:
        fail(f"{path} is for {triple}, and this is {os.uname().sysname} on {os.uname().machine}: check runs the "
             f"binary, so it checks the release file of the platform it runs on alone")
    with tempfile.TemporaryDirectory(prefix="cavalry-binaries-") as work:
        work = os.path.realpath(work)
        if os.path.commonpath([work, os.path.realpath(ROOT)]) == os.path.realpath(ROOT):
            fail(f"the temporary directory, {work}, is inside the checkout; set TMPDIR to a directory outside it")
        with tarfile.open(path, "r:gz") as tar:
            # Only the entries members() checked; Python 3.12 and later also filter
            # each as data, which refuses what members() already refused.
            names = {top} | {f"{top}/{entry}" for entry in found}
            safe = {"filter": "data"} if hasattr(tarfile, "data_filter") else {}
            tar.extractall(work, members=[m for m in tar.getmembers() if m.name in names], **safe)
        unpacked = os.path.join(work, top)
        for entry, mine in (("LICENSE", "LICENSE"), (NOTICES, NOTICES)):
            if read(os.path.join(unpacked, entry), entry) != read(own(mine), mine):
                fail(f"{path}'s {entry} is not the checkout's {mine}")
        binary = os.path.join(unpacked, "cavalry")
        made_for = target(read(binary, "the unpacked binary"))
        if made_for != triple:
            fail(f"{path} is named for {triple}, and its cavalry is built for {made_for or 'neither target'}")
        if triple.endswith("-linux-gnu"):
            floor = module("glibc_floor", "scripts", "glibc-floor.py")
            try:
                held = floor.check(binary, floor.objdump(binary, "-p"), floor.objdump(binary, "-T"))
            except floor.FloorError as error:
                fail(str(error))
            except OSError as error:
                fail(f"`objdump` did not run: {error}; the package binutils holds it")
        else:
            oldest = minos(binary)
            if oldest is None or oldest > MACOS_FLOOR:
                fail(f"{binary} loads on macOS {'.'.join(map(str, oldest)) if oldest else '(no minos found)'} and "
                     f"later, and the release promises macOS {MACOS_FLOOR[0]}")
            held = f"{binary} loads on macOS {oldest[0]}.{oldest[1]} and later"
        helped = run_quietly([binary, "--help"], dict(os.environ))
        if helped.returncode != 0 or "cavalry <command>" not in helped.stdout:
            fail(f"`cavalry --help` from the release file exited {helped.returncode} and printed {helped.stdout[:200]!r}")
        passed = driver(binary, work)
    say(f"{os.path.basename(path)}: its SHA-256 matches its .sha256; it holds cavalry, LICENSE, {NOTICES} and "
        f"README.md alone, the two the checkout's; {held.replace(work, '<unpacked>')}")
    say(f"the unpacked cavalry ran as a driver: `cavalry doctor` said it was running and "
        f"`{passed.group(0) if passed else '0 failed'}`; it exited 0 on SIGTERM, and `doctor` then exited 1")
    return path


def main(argv):
    usage = "usage: binaries.py pack <binary> <directory> | check <release file>"
    if argv[:1] == ["pack"] and len(argv) == 3:
        pack(argv[1], argv[2])
    elif argv[:1] == ["check"] and len(argv) == 2:
        check(argv[1])
    else:
        fail(usage)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
