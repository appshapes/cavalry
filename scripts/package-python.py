#!/usr/bin/env python3
"""The Python client's package, built and installed as a user installs it, against a
running driver; `scripts/package.sh` starts the driver and calls this (work item 469;
ADR 0166; clients/python/README.md, "The package").

It makes a directory outside the checkout and in it:

1. A new virtual environment, with the Python that runs this script. Its pip builds the
   wheel from `clients/python` through the package's own build backend, with nothing
   from a package index, and the wheel must hold the library `cargo` built, byte for
   byte, under the platform tag a second reader gives it: `objdump` for the glibc an ELF
   library needs, read by `scripts/glibc-floor.py` and never below the floor, glibc 2.28
   (ADR 0178), and `otool` for the least macOS of a Mach-O one. An ELF library must load
   no library but those every glibc system has, which is what its tag promises. The
   wheel must also hold the repository's THIRD-PARTY-NOTICES.txt, byte for byte (ADR
   0195). The backend run as a program, the README's first way to build, must write the
   same wheel, byte for byte.
2. The wheel installed into that environment, and the README's example run with the
   environment's Python: from a directory outside the checkout, with no `PYTHONPATH`
   and no `CAVALRY_FFI_LIBRARY`, so the client can find the library in one place alone,
   its package. The program must print the line the README promises, and the library
   the client names must be the one inside the environment.
3. The control: the same wheel with the library taken out, installed into a second new
   environment, and the same example. It must fail, with the client's error that lists
   the paths it tried. If it passed, a library would be reachable from the environment
   by some other path, and step 2 would have proven nothing.

`wheel <directory>` is step 1 alone, and keeps the wheel there: the release's build job
runs it on each platform. `check <wheel>` is steps 2 and 3 on a wheel built elsewhere,
on the platform this runs on: the release runs it on each platform on the wheel it will
publish (ADR 0198).

It exits 1 at the first step that does not hold, with what the step printed. Python 3.9
standard library only (ADR 0003).
"""

import hashlib
import importlib.util
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SUFFIX = ".dylib" if sys.platform == "darwin" else ".so"
LIBRARY = os.path.join(ROOT, "target", "release", "libcavalry_ffi" + SUFFIX)
HELP = "see clients/python/README.md#the-package"
STEP_SECONDS = 300


def fail(what):
    print(f"package: python: {what}", file=sys.stderr)
    sys.exit(1)


def shown(output):
    """What a command had printed when its time ran out: text, bytes or nothing."""
    if output is None:
        return "nothing"
    return repr(output.decode("utf-8", "replace") if isinstance(output, bytes) else output)


def run(arguments, what, **options):
    """Run one command of a step to its end, and fail with its output unless it exits 0."""
    try:
        result = subprocess.run(arguments, capture_output=True, text=True, timeout=STEP_SECONDS, **options)
    except subprocess.TimeoutExpired as timeout:
        fail(f"{what} did not finish in {STEP_SECONDS} s; it printed {shown(timeout.stdout)}")
    if result.returncode != 0:
        fail(f"{what} failed: `{' '.join(arguments)}` exited {result.returncode} and printed\n"
             f"{result.stdout}{result.stderr}")
    return result.stdout


def module(name, *path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(ROOT, *path))
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


def readme():
    """conformance/python/readme.py, the one reader of the README's example."""
    return module("cavalry_readme", "conformance", "python", "readme.py")


def glibc_floor():
    """scripts/glibc-floor.py: the floor, and the reading of what `objdump -p` prints."""
    return module("glibc_floor", "scripts", "glibc-floor.py")


def environment(directory):
    """A new virtual environment at `directory`, and its Python's path."""
    try:
        subprocess.run([sys.executable, "-m", "venv", directory], check=True, capture_output=True, text=True,
                       timeout=STEP_SECONDS)
    except (subprocess.CalledProcessError, subprocess.TimeoutExpired) as error:
        fail(f"`{sys.executable} -m venv` made no environment; it printed {shown(error.stdout)} and "
             f"{shown(error.stderr)}\n"
             f"On Debian and Ubuntu the module is the package python3-venv: install it and run this again; {HELP}")
    return os.path.join(directory, "bin", "python")


def expected_platform():
    """The platform tag a second reader gives the library: the wheel's must be this one."""
    machine = platform.machine()
    if sys.platform == "darwin":
        listing = run(["otool", "-l", LIBRARY], "otool's reading of the library's load commands")
        least = re.search(r"cmd LC_BUILD_VERSION\n(?:.*\n)*? *minos (\d+)\.(\d+)(?:\.(\d+))?", listing)
        if least is None:
            fail(f"otool shows no LC_BUILD_VERSION with a minos in {LIBRARY}; {HELP}")
        major, minor, patch = int(least.group(1)), int(least.group(2)), int(least.group(3) or 0)
        # The same rule as the backend's, read from the other reader's numbers: a tag says
        # `<major>_0` alone from macOS 11 on, no tag has a third number, and macOS on
        # arm64 begins at 11.0.
        if machine == "arm64" and major < 11:
            major, minor, patch = 11, 0, 0
        if major >= 11:
            major, minor = (major, 0) if (minor, patch) == (0, 0) else (major + 1, 0)
        elif patch:
            minor += 1
        return f"macosx_{major}_{minor}_{machine}"
    if shutil.which("objdump") is None:
        fail("objdump is not installed, and it is the second reader of the glibc version the library needs; "
             f"install binutils and run this again; {HELP}")
    # The version names the library asks of the libraries it loads, and those libraries.
    # A name with a third number, 2.3.4, is the next a tag can say, 2_4, as in the
    # backend; `GLIBC_ABI_DT_RELR` stands for 2.36; and no tag is below the floor.
    floor = glibc_floor()
    libraries, versions = floor.read(run(["objdump", "-p", LIBRARY], "objdump's reading of the library's "
                                                                     "dynamic section and version references"))
    try:
        newest = floor.newest(versions)
    except floor.FloorError as error:
        fail(f"{LIBRARY}: {error}")
    if newest is None:
        fail(f"objdump shows no GLIBC version among those {LIBRARY} asks for; {HELP}")
    other = sorted(set(libraries) - floor.LIBRARIES)
    if other:
        fail(f"{LIBRARY} loads {', '.join(other)}, and a `manylinux` tag promises a library that loads glibc's "
             f"own libraries and libgcc_s alone: a system may not have that one. Link it statically into "
             f"cavalry-ffi, or carry it in the package beside the library and say so in ADR 0166's successor; "
             f"{HELP}")
    newest = max(newest, floor.FLOOR)
    return f"manylinux_{newest[0]}_{newest[1]}_{machine}"


def without_library(wheel, directory):
    """A copy of the wheel under the same name with the library and its RECORD line
    taken out: the control's package."""
    os.makedirs(directory)
    copy = os.path.join(directory, os.path.basename(wheel))
    member = "cavalry/libcavalry_ffi" + SUFFIX
    with zipfile.ZipFile(wheel) as source, zipfile.ZipFile(copy, "w", zipfile.ZIP_DEFLATED) as target:
        for entry in source.infolist():
            content = source.read(entry)
            if entry.filename == member:
                continue
            if entry.filename.endswith(".dist-info/RECORD"):
                content = b"".join(line for line in content.splitlines(keepends=True)
                                   if not line.startswith(member.encode() + b","))
            target.writestr(entry, content)
    return copy


def run_example(python, directory, program):
    """The README's program with an environment's Python, as a user of the installed
    package runs it: outside the checkout, with neither variable that names one."""
    names = {name: value for name, value in os.environ.items()
             if name not in ("PYTHONPATH", "PYTHONHOME", "CAVALRY_FFI_LIBRARY")}
    wait = readme().WAIT_SECONDS
    try:
        return subprocess.run([python, "-"], input=program, capture_output=True, text=True, timeout=wait,
                              cwd=directory, env=names)
    except subprocess.TimeoutExpired as timeout:
        fail(f"the README's example did not finish in {wait} s against the installed package; it printed "
             f"{shown(timeout.stdout)}")


def build(work):
    """Step 1: the wheel, built by pip through the package's backend and checked; its path."""
    # 1. Build, through the package's manifest and its backend. The library is named
    # to the backend, not found by it: a pip before 21.3 builds from a copy of
    # clients/python, from which the checkout's target/ cannot be reached.
    python = environment(os.path.join(work, "builder"))
    wheels = os.path.join(work, "wheel")
    run([python, "-m", "pip", "wheel", "--no-deps", "--no-index", "--wheel-dir", wheels,
         os.path.join(ROOT, "clients", "python")], "the wheel's build",
        env=dict(os.environ, CAVALRY_FFI_LIBRARY=LIBRARY), cwd=work)
    built = os.listdir(wheels)
    name = re.fullmatch(r"cavalry_client-\d+\.\d+\.\d+-py3-none-(\w+)\.whl", built[0]) if len(built) == 1 else None
    if name is None:
        fail(f"the build wrote {built}, not one wheel named cavalry_client-<version>-py3-none-<platform>.whl")
    wheel = os.path.join(wheels, built[0])
    second = expected_platform()
    if name.group(1) != second:
        fail(f"the wheel's platform tag is {name.group(1)}, and {'otool' if sys.platform == 'darwin' else 'objdump'} "
             f"reads {second} from the library; one of the two readings is wrong, and a wrong tag installs "
             f"the package where its library cannot load; {HELP}")
    with zipfile.ZipFile(wheel) as archive, open(LIBRARY, "rb") as library:
        member = "cavalry/libcavalry_ffi" + SUFFIX
        if member not in archive.namelist() or archive.read(member) != library.read():
            fail(f"{built[0]} does not hold {member} with the bytes of {LIBRARY}; it holds {archive.namelist()}")
        # The notices of the code the library is built from, the repository's own (ADR 0195).
        notices = f"cavalry_client-{name.group(0).split('-')[1]}.dist-info/THIRD-PARTY-NOTICES.txt"
        with open(os.path.join(ROOT, "THIRD-PARTY-NOTICES.txt"), "rb") as held:
            if notices not in archive.namelist() or archive.read(notices) != held.read():
                fail(f"{built[0]} does not hold {notices} with the bytes of the repository's "
                     f"THIRD-PARTY-NOTICES.txt (ADR 0195); run `python3 scripts/notices.py` and "
                     f"`python3 clients/generate.py python`; {HELP}")
    # The README's other way to build, the backend run as a program from the checkout's
    # root, which finds the checkout's library by itself: the same wheel, byte for byte.
    program_wheels = os.path.join(work, "wheel-by-program")
    run([sys.executable, os.path.join("clients", "python", "cavalry_package.py"), program_wheels],
        "the wheel's build by the backend run as a program", cwd=ROOT,
        env={name: value for name, value in os.environ.items() if name != "CAVALRY_FFI_LIBRARY"})
    by_program = os.path.join(program_wheels, built[0])
    if os.listdir(program_wheels) != built:
        fail(f"the backend run as a program wrote {os.listdir(program_wheels)}, and pip wrote {built}")
    with open(wheel, "rb") as one, open(by_program, "rb") as two:
        if one.read() != two.read():
            fail(f"`python3 clients/python/cavalry_package.py <directory>` and pip wrote wheels named "
                 f"{built[0]} that differ, and the README says the two builds are the same bytes; {HELP}")
    print(f"package: python: built {built[0]}, {os.path.getsize(wheel)} bytes, with {member} inside, the "
          f"library cargo built, and the repository's THIRD-PARTY-NOTICES.txt; the backend run as a program "
          f"writes the same bytes")

    return wheel


def check(wheel, work, program, expected):
    """Steps 2 and 3 of the gate, on a wheel built here or by the release's build job on
    this platform: installed into a new environment, the README's example run, the
    library loaded the package's own, and the control, the same wheel without its
    library. The example runs against the driver CAVALRY_DIR names."""
    # 2. Install, and run the README's example as written.
    python = environment(os.path.join(work, "installed"))
    run([python, "-m", "pip", "install", "--no-deps", "--no-index", wheel], "the wheel's install", cwd=work)
    result = run_example(python, work, program)
    if result.returncode != 0:
        fail(f"the README's example exited {result.returncode} against the installed package; it printed "
             f"{result.stdout!r} and {result.stderr!r}")
    if expected not in result.stdout.splitlines():
        fail(f"the README's example printed {result.stdout!r} against the installed package, not the line "
             f"the README says the reader will see, {expected!r}")
    names = {name: value for name, value in os.environ.items()
             if name not in ("PYTHONPATH", "PYTHONHOME", "CAVALRY_FFI_LIBRARY")}
    loaded = run([python, "-c", "import cavalry; print(cavalry.find_library())"],
                 "the installed client's search for its library", cwd=work, env=names).strip()
    if not os.path.realpath(loaded).startswith(os.path.join(work, "installed") + os.sep):
        fail(f"the installed client loads {loaded}, which is not inside its environment, "
             f"{os.path.join(work, 'installed')}: the package's own library must come first; {HELP}")
    print(f"package: python: installed into a new environment outside the checkout; the README's example "
          f"printed `{expected}`; the library is the package's, {os.path.relpath(loaded, work)}")

    # 3. The control: no library in the package, so no library anywhere the client looks.
    control = environment(os.path.join(work, "control"))
    run([control, "-m", "pip", "install", "--no-deps", "--no-index",
         without_library(wheel, os.path.join(work, "without-library"))],
        "the install of the wheel without its library", cwd=work)
    result = run_example(control, work, program)
    if result.returncode == 0:
        fail(f"the README's example passed against a package with no library inside, so it found one by "
             f"another path and this environment is not a clean one; it printed {result.stdout!r}")
    said = result.stderr.strip().splitlines()[-1] if result.stderr.strip() else ""
    for part in ("was not found", os.path.join("site-packages", "cavalry", "libcavalry_ffi" + SUFFIX),
                 "clients/python/README.md#the-package"):
        if part not in said:
            fail(f"against a package with no library inside, the example failed without the client's error "
                 f"that lists what it tried: {part!r} is not in its last line, {said!r}")
    print("package: python: the same wheel without its library fails as it must, with the client's error "
          "that lists the paths it tried")


def outside(work):
    work = os.path.realpath(work)
    if os.path.commonpath([work, os.path.realpath(ROOT)]) == os.path.realpath(ROOT):
        fail(f"the temporary directory, {work}, is inside the checkout, where the client's search for a "
             f"checkout's library would find one; set TMPDIR to a directory outside it and run this again")
    return work


def main():
    arguments = sys.argv[1:]
    if len(arguments) == 2 and arguments[0] == "check":
        if not os.environ.get("CAVALRY_DIR"):
            fail(f"CAVALRY_DIR is not set: the example runs against a running driver; {HELP}")
        program, expected = readme().example()
        with tempfile.TemporaryDirectory(prefix="cavalry-package-") as work:
            check(os.path.abspath(arguments[1]), outside(work), program, expected)
        return 0
    if arguments and not (len(arguments) == 2 and arguments[0] == "wheel"):
        fail("usage: python3 scripts/package-python.py [wheel <directory> | check <wheel>]")
    if not os.path.isfile(LIBRARY):
        fail(f"{LIBRARY} does not exist; build it with `cargo build --release -p cavalry-ffi --lib`, which "
             f"scripts/package.sh does before it calls this; {HELP}")
    if arguments:
        with tempfile.TemporaryDirectory(prefix="cavalry-package-") as work:
            wheel = build(outside(work))
            os.makedirs(arguments[1], exist_ok=True)
            kept = os.path.join(arguments[1], os.path.basename(wheel))
            shutil.copyfile(wheel, kept)
        with open(kept, "rb") as f:
            print(f"package: python: kept {kept}, {os.path.getsize(kept)} bytes; SHA-256 "
                  f"{hashlib.sha256(f.read()).hexdigest()}")
        return 0
    program, expected = readme().example()
    with tempfile.TemporaryDirectory(prefix="cavalry-package-") as work:
        work = outside(work)
        wheel = build(work)
        check(wheel, work, program, expected)
    return 0

if __name__ == "__main__":
    sys.exit(main())
