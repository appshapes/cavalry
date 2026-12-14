#!/usr/bin/env python3
"""The .NET client's package, built and restored as a user adds it, against a running
driver; `scripts/package.sh` starts the driver and calls this (work item 483; ADR 0166;
clients/dotnet/README.md, "The package").

It makes a directory outside the checkout and in it:

1. The package, `AppShapes.Cavalry`, packed by the .NET SDK's own `dotnet pack` from a
   copy of `clients/dotnet` without its build output and its example, with the library
   `cargo` built under `runtimes/<rid>/native/`. The runtime identifier is read from the
   library itself, its ELF or Mach-O header, never from the machine that packs it. The
   package must hold that library byte for byte, the client's assembly, the README, and
   the repository's THIRD-PARTY-NOTICES.txt byte for byte (ADR 0195),
   and its manifest must give the name, the workspace's version and the licence as an
   SPDX expression. A `nuget.config` that clears every source sits above the copy and
   the projects below, so nothing comes from a package registry, and the packages the
   restores take go to a new directory of their own, so none comes from a cache.
2. A new console project outside the checkout that references the package by name and
   version and restores it from the folder the package was written to. Its program is
   the client README's example, `clients/dotnet/example/Program.cs`, which
   `conformance/dotnet/Readme` holds to the README. It runs with `dotnet run`, with no
   `CAVALRY_FFI_LIBRARY`, so the client can find the library in one place alone, its
   package, and must print the line the README promises. A second program of the same
   kind prints the library the client loaded, with `CAVALRY_FFI_LIBRARY` naming a copy
   of the package's own library in a directory of its own, and it must be the
   package's, under the project's own `runtimes/<rid>/native/`: the package comes
   first.
3. The control: the same package with its libraries taken out, restored into a second new
   project, and the same example. It must fail, with the client's error that lists the
   paths it tried. If it passed, a library would be reachable by some other path, and
   step 2 would have proven nothing.
4. The control's project once more, with `CAVALRY_FFI_LIBRARY` naming a path under the
   work directory where there is no file. The package holds no library, so the client
   reaches the variable, and it must fail with its own error that names that path,
   rather than look further.

At the floor (ADR 0178; `scripts/floor.sh`), the .NET SDK is the runner's own, mounted
into the container, and the container has no ICU: the SDK and the programs run with
.NET's invariant globalization there, which the client does not depend on.

Step 1 also packs as the release does, from a natives directory (`scripts/natives.py`) of
this platform's library, with `CavalryNatives`, and the package must hold the same
library at the same place. It packs once more with none of `CavalryNativeLibrary`,
`CavalryRid` and `CavalryNatives`, and that package must hold nothing under
`runtimes/`, as the client's README says. Steps 3 and 4 use the package from step 1
with its libraries taken out. `check <nupkg>` is steps 2 to 4 on a package packed elsewhere, on the platform
this runs on: the release runs it on each platform on the package that `gather <natives>
<directory>` packed from a natives directory of both platforms' libraries (ADR 0198).

It exits 1 at the first step that does not hold, with what the step printed. Python 3.9
standard library only (ADR 0003).
"""

import importlib.util
import os
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SUFFIX = ".dylib" if sys.platform == "darwin" else ".so"
LIBRARY = os.path.join(ROOT, "target", "release", "libcavalry_ffi" + SUFFIX)
CLIENT = os.path.join(ROOT, "clients", "dotnet")
# The notices of the code the library is built from, which the package carries at its
# root (ADR 0195; scripts/notices.py writes it).
NOTICES = os.path.join(ROOT, "THIRD-PARTY-NOTICES.txt")
PACKAGE_ID = "AppShapes.Cavalry"
HELP = "see clients/dotnet/README.md#the-package"
STEP_SECONDS = 300

# The runtime identifiers of the platforms a library can be for, by the machine its
# header names: ELF's e_machine, Mach-O's cputype.
ELF_MACHINES = {62: "linux-x64", 183: "linux-arm64"}
MACHO_CPUS = {0x01000007: "osx-x64", 0x0100000C: "osx-arm64"}


class NotALibrary(Exception):
    """A file whose header names no platform this package is built for."""


def fail(what):
    print(f"package: dotnet: {what}", file=sys.stderr)
    sys.exit(1)


def rid_of(head):
    """The runtime identifier of a shared library, from the first bytes of its file: a
    64-bit little-endian ELF file's machine, or a 64-bit Mach-O file's CPU type. Anything
    else is refused, since a package must not put a library under a directory the
    runtime would load it from on a platform it cannot run on."""
    if head[:4] == b"\x7fELF":
        if len(head) < 20:
            raise NotALibrary("an ELF file cut short in its header")
        if head[4] != 2 or head[5] != 1:
            raise NotALibrary("an ELF file that is not 64-bit little-endian")
        machine = struct.unpack_from("<H", head, 18)[0]
        if machine not in ELF_MACHINES:
            raise NotALibrary(f"an ELF file for machine {machine}, which is neither x86-64 (62) nor AArch64 (183)")
        return ELF_MACHINES[machine]
    if head[:4] == b"\xcf\xfa\xed\xfe":
        if len(head) < 8:
            raise NotALibrary("a Mach-O file cut short in its header")
        cpu = struct.unpack_from("<I", head, 4)[0]
        if cpu not in MACHO_CPUS:
            raise NotALibrary(f"a Mach-O file for CPU type {cpu:#x}, which is neither x86-64 nor arm64")
        return MACHO_CPUS[cpu]
    raise NotALibrary("neither a 64-bit ELF file nor a 64-bit Mach-O file, nor a universal one, which this "
                      "package does not take")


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


def version():
    """The workspace's version, which the generator writes into the project file."""
    spec = importlib.util.spec_from_file_location("generate_python_package",
                                                  os.path.join(ROOT, "clients", "generate_python_package.py"))
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    with open(os.path.join(ROOT, "Cargo.toml"), encoding="utf-8") as f:
        return loaded.workspace_version(f.read())


def expected_line():
    """The line the README says its example prints, after "You will see"."""
    with open(os.path.join(CLIENT, "README.md"), encoding="utf-8") as f:
        found = re.search(r"^You will see `([^`]+)`\.$", f.read(), flags=re.M)
    if found is None:
        fail(f"clients/dotnet/README.md has no line \"You will see `...`.\" after its example; {HELP}")
    return found.group(1)


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as f:
        f.write(text)


def sources(feed):
    """A nuget.config that clears every source and names `feed` alone, or none at all."""
    added = f'    <add key="package" value="{feed}" />\n' if feed else ""
    return ('<?xml version="1.0" encoding="utf-8"?>\n<configuration>\n  <packageSources>\n    <clear />\n'
            f"{added}  </packageSources>\n</configuration>\n")


def environment(packages):
    """The environment of every dotnet command here: no CAVALRY_FFI_LIBRARY, a package
    directory of its own, and at the floor, which has no ICU, invariant globalization."""
    names = {name: value for name, value in os.environ.items() if name != "CAVALRY_FFI_LIBRARY"}
    names.update(NUGET_PACKAGES=packages, DOTNET_CLI_TELEMETRY_OPTOUT="1", DOTNET_NOLOGO="1",
                 DOTNET_SKIP_FIRST_TIME_EXPERIENCE="1", DOTNET_GENERATE_ASPNET_CERTIFICATE="false")
    if os.environ.get("CAVALRY_AT_FLOOR"):
        names["DOTNET_SYSTEM_GLOBALIZATION_INVARIANT"] = "1"
    return names


def pack(work, name, library, rid, natives=None):
    """`dotnet pack` of a copy of the client into a folder of its own: with `library` for
    `rid`, as the README packs it; with `natives`, a natives directory (scripts/natives.py),
    as the release does; or with neither. The folder and the package's path."""
    copy = os.path.join(work, name, "src")
    shutil.copytree(CLIENT, copy, ignore=shutil.ignore_patterns("bin", "obj", "example"))
    write(os.path.join(work, name, "nuget.config"), sources(None))
    feed = os.path.join(work, name, "feed")
    arguments = ["dotnet", "pack", os.path.join(copy, "Cavalry.csproj"), "-c", "Release", "-o", feed,
                 f"-p:CavalryNotices={NOTICES}"]
    if library:
        arguments += [f"-p:CavalryNativeLibrary={library}", f"-p:CavalryRid={rid}"]
    if natives:
        arguments += [f"-p:CavalryNatives={os.path.abspath(natives)}"]
    run(arguments, f"the pack {'with the library' if library else 'from ' + natives if natives else 'without a library'}",
        cwd=os.path.join(work, name), env=environment(os.path.join(work, name, "packages")))
    packed = os.listdir(feed)
    if packed != [f"{PACKAGE_ID}.{version()}.nupkg"]:
        fail(f"dotnet pack wrote {packed} into {feed}, not the one package {PACKAGE_ID}.{version()}.nupkg")
    return feed, os.path.join(feed, packed[0])


def project(work, name, feed, program):
    """A new console project at `work/name` that references the package from `feed`, with
    `program` as its Program.cs; its directory."""
    directory = os.path.join(work, name)
    with open(os.path.join(CLIENT, "example", "Example.csproj"), encoding="utf-8") as f:
        manifest = f.read()
    reference = '<ProjectReference Include="../Cavalry.csproj" />'
    if reference not in manifest:
        fail(f"clients/dotnet/example/Example.csproj has no `{reference}`, which this script replaces with a "
             f"reference to the package; teach scripts/package-dotnet.py the project's new shape")
    write(os.path.join(directory, "Example.csproj"),
          manifest.replace(reference, f'<PackageReference Include="{PACKAGE_ID}" Version="{version()}" />'))
    write(os.path.join(directory, "Program.cs"), program)
    write(os.path.join(directory, "nuget.config"), sources(feed))
    return directory


def run_project(directory, packages, library=None):
    """`dotnet run` of a project, as its user runs it: outside the checkout, without the
    variable that names a library, unless `library` is given for it."""
    names = environment(packages)
    if library:
        names["CAVALRY_FFI_LIBRARY"] = library
    try:
        return subprocess.run(["dotnet", "run", "-c", "Release", "--project", directory], capture_output=True,
                              text=True, timeout=STEP_SECONDS, cwd=directory, env=names)
    except subprocess.TimeoutExpired as timeout:
        fail(f"`dotnet run` of {directory} did not finish in {STEP_SECONDS} s; it printed {shown(timeout.stdout)}")


def natives_module():
    spec = importlib.util.spec_from_file_location("natives", os.path.join(ROOT, "scripts", "natives.py"))
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


def contents(package, libraries):
    """The package must hold each library of `libraries`, {rid: path}, byte for byte under
    `runtimes/<rid>/native/` and no other platform's, the client's assembly, the README,
    the notices and a manifest that names it."""
    natives = natives_module()
    name = os.path.basename(package)
    with zipfile.ZipFile(package) as archive:
        names = archive.namelist()
        held = sorted({member.split("/")[1] for member in names
                       if member.startswith("runtimes/") and member.count("/") == 3 and member[-1] != "/"})
        if held != sorted(libraries):
            fail(f"{name} holds libraries for {held}, and was packed with {sorted(libraries)}")
        for rid, library in libraries.items():
            member = f"runtimes/{rid}/native/{natives.library(rid)}"
            with open(library, "rb") as f:
                if member not in names or archive.read(member) != f.read():
                    fail(f"{name} does not hold {member} with the bytes of {library}; it holds {names}")
        for needed in ("lib/net10.0/Cavalry.dll", "README.md", f"{PACKAGE_ID}.nuspec"):
            if needed not in names:
                fail(f"{name} does not hold {needed}; it holds {names}")
        with open(NOTICES, "rb") as f:
            if "THIRD-PARTY-NOTICES.txt" not in names or archive.read("THIRD-PARTY-NOTICES.txt") != f.read():
                fail(f"{name} does not hold THIRD-PARTY-NOTICES.txt with the bytes of {NOTICES} (ADR 0195); it "
                     f"holds {names}")
        nuspec = archive.read(f"{PACKAGE_ID}.nuspec").decode("utf-8")
    for part in (f"<id>{PACKAGE_ID}</id>", f"<version>{version()}</version>",
                 '<license type="expression">Apache-2.0</license>', "<readme>README.md</readme>"):
        if part not in nuspec:
            fail(f"the package's manifest does not say {part}; it is\n{nuspec}")


def without_runtimes(package, directory):
    """A copy of the package under the same name with every library taken out: the
    control's package, made from the package itself."""
    os.makedirs(directory)
    copy = os.path.join(directory, os.path.basename(package))
    with zipfile.ZipFile(package) as source, zipfile.ZipFile(copy, "w", zipfile.ZIP_DEFLATED) as target:
        for entry in source.infolist():
            if not entry.filename.startswith("runtimes/"):
                target.writestr(entry, source.read(entry))
    return copy


def sdk():
    """The .NET SDK on the path, which must run; its version is printed."""
    dotnet = shutil.which("dotnet")
    if dotnet is None:
        fail("dotnet is not on the path: install the .NET 10 SDK, which `just conformance` needs too, and run "
             f"this again; at the floor, scripts/floor.sh mounts the host's own; {HELP}")
    # The SDK on the path must run, with the environment every dotnet command here has:
    # at the floor, which has no ICU, that is invariant globalization, without which the
    # SDK aborts. Its version is printed from here, and not by scripts/package.sh, so
    # that the line says what this run's SDK is, and a failure says it does not run.
    try:
        tried = subprocess.run(["dotnet", "--version"], capture_output=True, text=True, timeout=STEP_SECONDS,
                               env=environment(os.path.join(tempfile.gettempdir(), "cavalry-dotnet-probe")))
    except subprocess.TimeoutExpired:
        tried = None
    if tried is None or tried.returncode != 0:
        printed = (f": `dotnet --version` exited {tried.returncode} and printed "
                   f"{(tried.stdout + tried.stderr).strip()!r}" if tried else
                   f": `dotnet --version` did not finish in {STEP_SECONDS} s")
        if os.environ.get("CAVALRY_AT_FLOOR"):
            # At the floor the SDK is the host's, and only a build of Microsoft's runs on
            # glibc 2.28: a distribution's own is linked against the host's newer glibc.
            fail(f"the host's .NET SDK, {dotnet}, is on the path but does not run at the floor, glibc 2.28{printed}"
                 ". A distribution's own SDK is built for the host's glibc; install Microsoft's build, with "
                 "Microsoft's dotnet-install script or from packages.microsoft.com, and run this again; see "
                 "docs/how-to/build-a-native-artefact-at-the-floor.md#prerequisites")
        fail(f"the .NET SDK, {dotnet}, is on the path but does not run{printed}. Run `dotnet --info` to see why, "
             f"install the .NET 10 SDK if it is missing, and run this again; {HELP}")
    print(f"package: dotnet: .NET SDK {tried.stdout.strip()}, {dotnet}"
          + (", with invariant globalization at the floor" if os.environ.get("CAVALRY_AT_FLOOR") else ""))


def check(package, work, expected, example):
    """Steps 2 to 4 of the gate, on a package packed here or by the release's `gather`, on
    the platform this runs on: the README's example in a new project that restores it from
    a folder, the library loaded the package's own, and the control, the same package
    without its libraries, alone and with CAVALRY_FFI_LIBRARY naming no file. The example
    runs against the driver CAVALRY_DIR names."""
    natives = natives_module()
    try:
        rid = natives.host()
    except natives.NativesError as error:
        fail(f"{error}; {HELP}")
    member = f"runtimes/{rid}/native/{natives.library(rid)}"
    with zipfile.ZipFile(package) as archive:
        if member not in archive.namelist():
            fail(f"{os.path.basename(package)} holds no {member}, the library of the platform this runs on; it "
                 f"holds {archive.namelist()}")
        decoy = os.path.join(work, "decoy", natives.library(rid))
        os.makedirs(os.path.dirname(decoy))
        with open(decoy, "wb") as f:
            f.write(archive.read(member))
    with open(decoy, "rb") as f:
        try:
            said = rid_of(f.read(64))
        except NotALibrary as error:
            fail(f"{os.path.basename(package)}'s {member} is {error}")
    if said != rid:
        fail(f"{os.path.basename(package)}'s {member} has a header for {said}, not {rid}")
    feed = os.path.join(work, "installed", "feed")
    os.makedirs(feed)
    shutil.copyfile(package, os.path.join(feed, os.path.basename(package)))

    # 2. A new project outside the checkout, restored from the folder, and the README's example.
    packages = os.path.join(work, "installed", "packages")
    app = project(work, os.path.join("installed", "example"), feed, example)
    result = run_project(app, packages)
    if result.returncode != 0:
        fail(f"the README's example exited {result.returncode} against the package; it printed "
             f"{result.stdout!r} and {result.stderr!r}")
    if expected not in result.stdout.splitlines():
        fail(f"the README's example printed {result.stdout!r} against the package, not the line the README "
             f"says the reader will see, {expected!r}")
    where = project(work, os.path.join("installed", "where"), feed,
                    "System.Console.WriteLine(Cavalry.Abi.LibraryPath);\n")
    # With CAVALRY_FFI_LIBRARY naming another copy of the library, as a shell left from work
    # in a checkout would: the package's own library still comes first (ADR 0166).
    result = run_project(where, packages, decoy)
    loaded = result.stdout.strip().splitlines()[-1] if result.returncode == 0 and result.stdout.strip() else ""
    native = os.path.join(where, "bin", "Release", "net10.0", "runtimes", rid, "native") + os.sep
    if not os.path.realpath(loaded).startswith(os.path.realpath(native)):
        fail(f"the client in a project that references the package loads {loaded!r}, which is not under the "
             f"project's {native}, where the runtime puts the package's library: the package's own library "
             f"must come first; it printed {result.stdout!r} and {result.stderr!r}; {HELP}")
    print(f"package: dotnet: restored into a new project outside the checkout from a folder; the README's "
          f"example printed `{expected}`; the library is the package's, {os.path.relpath(loaded, where)}")

    # 3. The control: the package with its libraries taken out, so no library anywhere the client looks.
    feed = os.path.dirname(without_runtimes(package, os.path.join(work, "control", "feed")))
    control = project(work, os.path.join("control", "example"), feed, example)
    result = run_project(control, os.path.join(work, "control", "packages"))
    if result.returncode == 0:
        fail(f"the README's example passed against a package with no library inside, so it found one by "
             f"another path and this project is not a clean one; it printed {result.stdout!r}")
    for part in (f"{natives.library(rid)} was not found", "the runtime's directories for native libraries",
                 "CAVALRY_FFI_LIBRARY, which is not set", "clients/dotnet/README.md#the-package"):
        if part not in result.stderr + result.stdout:
            fail(f"against a package with no library inside, the example failed without the client's error "
                 f"that lists what it tried: {part!r} is not in what it printed, {result.stderr!r}")
    print("package: dotnet: the same package without its library fails as it must, with the client's error "
          "that lists the paths it tried")
    # 4. The same project with CAVALRY_FFI_LIBRARY naming a path with no file. The
    #    package holds no library, so the client reaches the variable, and a path with no
    #    file there is its own error, not a reason to look in the checkout (ADR 0166).
    missing = os.path.join(work, "control", "no-library-here", natives.library(rid))
    result = run_project(control, os.path.join(work, "control", "packages"), missing)
    if result.returncode == 0:
        fail(f"the README's example passed with CAVALRY_FFI_LIBRARY set to {missing}, where there is no file, "
             f"against a package with no library inside; it printed {result.stdout!r}")
    for part in (f"CAVALRY_FFI_LIBRARY is set to {missing}, and no file is there",
                 "clients/dotnet/README.md#the-package"):
        if part not in result.stderr + result.stdout:
            fail(f"with CAVALRY_FFI_LIBRARY set to a path with no file, the example failed without the client's "
                 f"error for it: {part!r} is not in what it printed, {result.stderr!r}")
    print("package: dotnet: with CAVALRY_FFI_LIBRARY naming a path with no file, the client fails as it must, "
          "with its error that names the path")


def prepared():
    """The SDK, the driver's directory, the notices, the README's line and its example,
    before any step."""
    sdk()
    if not os.environ.get("CAVALRY_DIR"):
        fail(f"CAVALRY_DIR is not set: the example runs against a running driver, which scripts/package.sh "
             f"starts for the gate, and the release's check job for `check`; {HELP}")
    if not os.path.isfile(NOTICES):
        fail(f"{NOTICES} does not exist, and the package carries it (ADR 0195); `python3 scripts/notices.py` "
             f"writes it; {HELP}")
    with open(os.path.join(CLIENT, "example", "Program.cs"), encoding="utf-8") as f:
        return expected_line(), f.read()


def outside(work):
    work = os.path.realpath(work)
    if os.path.commonpath([work, os.path.realpath(ROOT)]) == os.path.realpath(ROOT):
        fail(f"the temporary directory, {work}, is inside the checkout, where the client's search for a "
             f"checkout's library would find one; set TMPDIR to a directory outside it and run this again")
    return work


def main():
    arguments = sys.argv[1:]
    natives = natives_module()
    if len(arguments) == 3 and arguments[0] == "gather":
        sdk()
        try:
            libraries = natives.read(arguments[1], "library", release=True)
        except natives.NativesError as error:
            fail(f"{error}; {HELP}")
        with tempfile.TemporaryDirectory(prefix="cavalry-package-dotnet-") as work:
            _, package = pack(outside(work), "gathered", None, None, arguments[1])
            contents(package, libraries)
            os.makedirs(arguments[2], exist_ok=True)
            gathered = os.path.join(arguments[2], os.path.basename(package))
            shutil.copyfile(package, gathered)
        print(f"package: dotnet: gathered {gathered}, {os.path.getsize(gathered)} bytes, with the library of "
              f"{', '.join(natives.RELEASE)}; SHA-256 {natives.digest(gathered)}")
        return 0
    if len(arguments) == 2 and arguments[0] == "check":
        expected, example = prepared()
        with tempfile.TemporaryDirectory(prefix="cavalry-package-dotnet-") as work:
            check(os.path.abspath(arguments[1]), outside(work), expected, example)
        return 0
    if arguments:
        fail("usage: python3 scripts/package-dotnet.py [gather <natives> <directory> | check <nupkg>]")
    if not os.path.isfile(LIBRARY):
        fail(f"{LIBRARY} does not exist; build it with `cargo build --release -p cavalry-ffi --lib`, which "
             f"scripts/package.sh does before it calls this; {HELP}")
    expected, example = prepared()
    with open(LIBRARY, "rb") as f:
        try:
            rid = rid_of(f.read(64))
        except NotALibrary as error:
            fail(f"{LIBRARY} is {error}; {HELP}")
    with tempfile.TemporaryDirectory(prefix="cavalry-package-dotnet-") as work:
        work = outside(work)

        # 1. The package, packed as the README packs it, with the library. And packed as the
        # release packs it, from a natives directory, here of this platform's library alone:
        # the two must hold the same library at the same place. And packed with none of the
        # three properties, which must hold no library.
        _, package = pack(work, "packed", LIBRARY, rid)
        contents(package, {rid: LIBRARY})
        directory = os.path.join(work, "natives", rid)
        os.makedirs(directory)
        shutil.copyfile(LIBRARY, os.path.join(directory, natives.library(rid)))
        _, from_natives = pack(work, "from-natives", None, None, os.path.dirname(directory))
        contents(from_natives, {rid: LIBRARY})
        # Packed with none of the three properties, it holds no library at all, as the README
        # says.
        _, bare = pack(work, "bare", None, None)
        contents(bare, {})
        with zipfile.ZipFile(bare) as archive:
            stray = [name for name in archive.namelist() if name.startswith("runtimes/")]
        if stray:
            fail(f"packed without CavalryNativeLibrary, CavalryRid or CavalryNatives, the package holds {stray}, and "
                 f"clients/dotnet/README.md says it holds no library: Cavalry.csproj packs a file it was not given")
        member = f"runtimes/{rid}/native/{natives.library(rid)}"
        print(f"package: dotnet: packed {os.path.basename(package)}, {os.path.getsize(package)} bytes, with "
              f"{member} inside, the library cargo built, for the runtime identifier its header names, and the "
              f"repository's THIRD-PARTY-NOTICES.txt at its root; packed from a natives directory, as the release "
              f"packs, it holds the same library at the same place; packed with none of the three properties, it "
              f"holds no library")

        # 2 to 4. What `check` runs.
        check(package, work, expected, example)
    return 0

if __name__ == "__main__":
    sys.exit(main())
