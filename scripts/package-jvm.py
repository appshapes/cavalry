#!/usr/bin/env python3
"""The JVM client's jar, `com.appshapes:cavalry`, built with the JDK alone and run as a
user runs it, against a running driver (work item 484; ADR 0166; clients/jvm/README.md,
"The package").

    python3 scripts/package-jvm.py build <directory>             # writes the jar there, prints its path
    python3 scripts/package-jvm.py gather <natives> <directory>  # the release's jar, of both platforms
    python3 scripts/package-jvm.py check <jar>                   # steps 2 to 4 on a jar, on this platform
    python3 scripts/package-jvm.py maven <directory>             # the pom, sources jar and javadoc jar beside the jar
    python3 scripts/package-jvm.py                               # the gate; scripts/package.sh runs it

`build` compiles `clients/jvm/src` with `javac --release 25`, every lint a warning and every
warning an error. It packs from a natives directory (`scripts/natives.py`), which holds
the library of each platform under `<rid>/`, the runtime identifier read from the
library's own ELF or Mach-O header (`scripts/package-dotnet.py`), never from the machine,
and puts each at `com/appshapes/cavalry/native/<rid>/` beside the classes. `build` and the
gate give it a natives directory of the library `cargo` built alone; `gather`, which the
release runs (ADR 0198), gives it the release's, and requires both of its platforms. It puts the repository's licence at `META-INF/LICENSE`, the notices of the code
the library is built from at `META-INF/THIRD-PARTY-NOTICES.txt` (ADR 0195), and the generated
`clients/jvm/pom.xml` at `META-INF/maven/com.appshapes/cavalry/`. Then the JDK's `jar`
writes `cavalry-<version>.jar`. No build tool, nothing from a repository of packages.

The gate makes a directory outside the checkout and in it:

1. The jar, by `build`. It must hold the library byte for byte, every class, the pom and
   the licence.
2. The client README's example, `clients/jvm/example/Example.java`, run by `java` with
   the jar alone on the class path, from that directory and without
   `CAVALRY_FFI_LIBRARY`. It must print the line the README promises.
3. A second program, run with `CAVALRY_FFI_LIBRARY` naming a copy of the jar's library, prints
   the library the client loaded, then what a second call of `Abi.findLibrary` returns.
   The first must be the copy of the jar's, in a directory `cavalry-ffi-<pid>-*` under
   the `java.io.tmpdir` it was given, and the second the same path: a process makes one
   copy. That directory must be gone when the program has ended, and no other made: the
   copy is removed once it is loaded, and the second call copies nothing.
4. The control: the same jar with its libraries taken out, and the same example. It must
   fail, with the client's error that lists what it tried. If it passed, a library would
   be reachable by some other path, and step 2 would have proven nothing. Run again with
   `CAVALRY_FFI_LIBRARY` naming a path that holds no file, it must fail with the
   client's error that says so. `check` is steps 2 to 4, and the release runs it on each
   platform on the jar `gather` packed.
5. On Linux, where `/dev/shm` is mounted `noexec`, as Docker mounts a container's: the
   example with `java.io.tmpdir` there must fail with the client's error, which says
   to give a directory that allows execution, and leave nothing there.
6. The control's jar, with `CAVALRY_FFI_LIBRARY` the bare name
   `libcavalry_ffi.so` (`.dylib` on macOS), with no directory in it, twice:
   (a) Run from a directory of its own that holds a copy of the library, the example
       must print the README's line: a name that is a file in the working directory
       opens as that file. On Linux the system loader does not look in the working
       directory, so this run fails if the client hands the name to the loader.
   (b) Run from the gate's directory, which holds no library, with the system loader's
       search path, `LD_LIBRARY_PATH` (`DYLD_LIBRARY_PATH` on macOS), naming the
       directory of (a), the example must print the line too: a bare name that is no
       file goes to the system loader. On macOS a `java` that the system restricts,
       `/usr/bin/java` or a hardened runtime that does not allow the variable, loses it
       from its environment; there (b) is not tried, and a line says so.

It exits 1 at the first step that does not hold, with what the step printed. Python 3.9
standard library only (ADR 0003).
"""

import importlib.util
import os
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SUFFIX = ".dylib" if sys.platform == "darwin" else ".so"
LIBRARY = os.path.join(ROOT, "target", "release", "libcavalry_ffi" + SUFFIX)
CLIENT = os.path.join(ROOT, "clients", "jvm")
PACKAGE = "com/appshapes/cavalry"
HELP = "see clients/jvm/README.md#the-package"
STEP_SECONDS = 300
NATIVE_ACCESS = "--enable-native-access=ALL-UNNAMED"
# The system loader's search path, which it reads for a bare name (step 6, (b)).
LOADER_PATH = "DYLD_LIBRARY_PATH" if sys.platform == "darwin" else "LD_LIBRARY_PATH"


def fail(what):
    print(f"package: jvm: {what}", file=sys.stderr)
    sys.exit(1)


def module(name, *path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(ROOT, *path))
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


NATIVES = module("natives", "scripts", "natives.py")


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
    """The workspace's version, which the generator writes into the pom."""
    with open(os.path.join(ROOT, "Cargo.toml"), encoding="utf-8") as f:
        return module("generate_python_package", "clients", "generate_python_package.py").workspace_version(f.read())


def rid():
    """The runtime identifier of the built library, read from its header."""
    dotnet = module("package_dotnet", "scripts", "package-dotnet.py")
    with open(LIBRARY, "rb") as f:
        head = f.read(64)
    try:
        return dotnet.rid_of(head)
    except dotnet.NotALibrary as error:
        fail(f"{LIBRARY} is {error}; {HELP}")


def at_the_floor(library):
    """On Linux, a Linux library must need no glibc newer than the floor, 2.28, which the
    README's table promises for the jar (ADR 0178): read as scripts/package-python.py reads
    it, with objdump and scripts/glibc-floor.py. On macOS it is not read: the macOS runner
    reads its own library's, and the release gathers on Linux."""
    if not sys.platform.startswith("linux"):
        return
    if shutil.which("objdump") is None:
        fail(f"objdump is not installed, and it reads the glibc version the library needs; install binutils, or "
             f"build at the floor with scripts/floor.sh, whose image has it; {HELP}")
    floor = module("glibc_floor", "scripts", "glibc-floor.py")
    _, versions = floor.read(run(["objdump", "-p", library], "objdump's reading of the library's version references"))
    try:
        newest = floor.newest(versions)
    except floor.FloorError as error:
        fail(f"{library}: {error}")
    if newest is not None and newest > floor.FLOOR:
        fail(f"{library} needs glibc {newest[0]}.{newest[1]}, and the jar promises {floor.FLOOR[0]}.{floor.FLOOR[1]}: "
             f"build the library and the jar at the floor, `scripts/floor.sh cargo build --release -p cavalry-ffi "
             f"--lib` and then `scripts/floor.sh python3 scripts/package-jvm.py build target/package`, which write "
             f"under target/floor/; see docs/how-to/build-a-native-artefact-at-the-floor.md")


def natives_of(work):
    """A natives directory (scripts/natives.py) that holds the library cargo built, alone:
    what `just package` and `build` pack from."""
    if not os.path.isfile(LIBRARY):
        fail(f"{LIBRARY} does not exist; build it with `cargo build --release -p cavalry-ffi --lib`; {HELP}")
    natives = os.path.join(work, "natives")
    os.makedirs(os.path.join(natives, rid()))
    shutil.copyfile(LIBRARY, os.path.join(natives, rid(), os.path.basename(LIBRARY)))
    return natives


def build(directory, natives, release=False):
    """The jar, written into `directory`, with each library of the natives directory
    `natives` under its platform's runtime identifier; its path. With `release`, the
    directory must hold every platform of a release (scripts/natives.py)."""
    for tool in ("javac", "jar"):
        if shutil.which(tool) is None:
            fail(f"{tool} is not on the path: install a JDK of release 25 or later, which `just conformance` needs "
                 f"too, and run this again; at the floor, scripts/floor.sh mounts the host's own; {HELP}")
    try:
        libraries = NATIVES.read(natives, "library", release)
    except NATIVES.NativesError as error:
        fail(f"{error}; {HELP}")
    with tempfile.TemporaryDirectory(prefix="cavalry-jar-") as work:
        classes = os.path.join(work, "classes")
        sources = sorted(os.path.join(CLIENT, "src", PACKAGE, name)
                         for name in os.listdir(os.path.join(CLIENT, "src", PACKAGE)) if name.endswith(".java"))
        run(["javac", "--release", "25", "-Xlint:all", "-Werror", "-d", classes] + sources, "the client's compile")
        for platform, library in libraries.items():
            if platform.startswith("linux-"):
                at_the_floor(library)
            native = os.path.join(classes, PACKAGE, "native", platform)
            os.makedirs(native)
            shutil.copyfile(library, os.path.join(native, NATIVES.library(platform)))
        meta = os.path.join(classes, "META-INF")
        maven = os.path.join(meta, "maven", "com.appshapes", "cavalry")
        os.makedirs(maven)
        for carried in ("LICENSE", "THIRD-PARTY-NOTICES.txt"):
            if not os.path.isfile(os.path.join(ROOT, carried)):
                fail(f"{carried} is not at the repository's root, and the jar carries it; "
                     f"{'`python3 scripts/notices.py` writes it (ADR 0195)' if carried != 'LICENSE' else 'restore it from git'}")
            shutil.copyfile(os.path.join(ROOT, carried), os.path.join(meta, carried))
        shutil.copyfile(os.path.join(CLIENT, "pom.xml"), os.path.join(maven, "pom.xml"))
        with open(os.path.join(maven, "pom.properties"), "w", encoding="utf-8") as f:
            f.write(f"groupId=com.appshapes\nartifactId=cavalry\nversion={version()}\n")
        manifest = os.path.join(work, "MANIFEST.MF")
        with open(manifest, "w", encoding="utf-8") as f:
            f.write(f"Automatic-Module-Name: com.appshapes.cavalry\nImplementation-Title: Cavalry\n"
                    f"Implementation-Version: {version()}\n")
        os.makedirs(directory, exist_ok=True)
        jar = os.path.join(os.path.abspath(directory), f"cavalry-{version()}.jar")
        if os.path.exists(jar):
            os.remove(jar)
        run(["jar", "--create", "--file", jar, "--manifest", manifest, "-C", classes, "."], "the jar's build")
    contents(jar, libraries)
    return jar


def contents(jar, libraries):
    """The jar must hold each library of `libraries`, {rid: path}, byte for byte under its
    platform and no other platform's, every class, the licence, the notices and the pom."""
    name = os.path.basename(jar)
    with zipfile.ZipFile(jar) as archive:
        names = archive.namelist()
        held = sorted({member.split("/")[4] for member in names
                       if member.startswith(f"{PACKAGE}/native/") and member.count("/") >= 5 and member[-1] != "/"})
        if held != sorted(libraries):
            fail(f"{name} holds libraries for {held}, and was packed from {sorted(libraries)}")
        for platform, library in libraries.items():
            member = f"{PACKAGE}/native/{platform}/{NATIVES.library(platform)}"
            with open(library, "rb") as f:
                if member not in names or archive.read(member) != f.read():
                    fail(f"{name} does not hold {member} with the bytes of {library}; it holds {names}")
        for needed in (f"{PACKAGE}/Abi.class", f"{PACKAGE}/Client.class", "META-INF/LICENSE",
                       "META-INF/THIRD-PARTY-NOTICES.txt", "META-INF/maven/com.appshapes/cavalry/pom.xml"):
            if needed not in names:
                fail(f"{name} does not hold {needed}; it holds {names}")
        with open(os.path.join(ROOT, "THIRD-PARTY-NOTICES.txt"), "rb") as notices:
            if archive.read("META-INF/THIRD-PARTY-NOTICES.txt") != notices.read():
                fail(f"{name}'s META-INF/THIRD-PARTY-NOTICES.txt is not the repository's (ADR 0195); run "
                     f"`python3 scripts/notices.py` and build it again")
        pom = archive.read("META-INF/maven/com.appshapes/cavalry/pom.xml").decode("utf-8")
    for part in ("<groupId>com.appshapes</groupId>", "<artifactId>cavalry</artifactId>",
                 f"<version>{version()}</version>", "<name>Apache-2.0</name>"):
        if part not in pom:
            fail(f"the jar's pom does not say {part}")


def without_natives(jar, directory):
    """A copy of the jar under the same name with every library taken out: the control's
    package, made from the package itself."""
    os.makedirs(directory)
    copy = os.path.join(directory, os.path.basename(jar))
    with zipfile.ZipFile(jar) as source, zipfile.ZipFile(copy, "w", zipfile.ZIP_DEFLATED) as target:
        for entry in source.infolist():
            if not entry.filename.startswith(f"{PACKAGE}/native/"):
                target.writestr(entry, source.read(entry))
    return copy


def java(arguments, directory, temp, library=None, env=None):
    """`java` with the native access the client needs and `java.io.tmpdir` at `temp`, run
    from `directory`, without CAVALRY_FFI_LIBRARY unless `library` names one, and with the
    names of `env` set over this process's environment."""
    names = {name: value for name, value in os.environ.items() if name != "CAVALRY_FFI_LIBRARY"}
    if library:
        names["CAVALRY_FFI_LIBRARY"] = library
    names.update(env or {})
    try:
        return subprocess.run(["java", NATIVE_ACCESS, f"-Djava.io.tmpdir={temp}"] + arguments, capture_output=True,
                              text=True, timeout=STEP_SECONDS, cwd=directory, env=names)
    except subprocess.TimeoutExpired as timeout:
        fail(f"`java {' '.join(arguments)}` did not finish in {STEP_SECONDS} s; it printed {shown(timeout.stdout)}")


def copies(temp):
    return sorted(name for name in os.listdir(temp) if name.startswith("cavalry-ffi-"))


def reached(directory, temp, env):
    """The value of LOADER_PATH that `java`, started with `env`, finds in its own
    environment, or None. On macOS the loader removes DYLD_LIBRARY_PATH from the
    environment of a program the system restricts, `/usr/bin/java` or a hardened runtime
    without the entitlement that allows it, and then does not search it either."""
    probe = os.path.join(directory, "Reached.java")
    with open(probe, "w", encoding="utf-8") as f:
        f.write("public class Reached {\n    public static void main(String[] arguments) {\n"
                "        System.out.println(System.getenv(arguments[0]));\n    }\n}\n")
    result = java([probe, LOADER_PATH], directory, temp, env=env)
    return result.stdout.strip() if result.returncode == 0 else None


def noexec_directory():
    """A directory this process may write on a filesystem mounted noexec, `/dev/shm` on
    Linux in a container, or None where there is none."""
    try:
        with open("/proc/self/mounts", encoding="utf-8") as f:
            mounts = [line.split() for line in f]
    except OSError:
        return None
    for fields in mounts:
        if len(fields) >= 4 and fields[1] == "/dev/shm" and "noexec" in fields[3].split(",") \
                and os.access("/dev/shm", os.W_OK):
            return "/dev/shm"
    return None


def expected_line():
    """The line the README says its example prints, after "You will see"."""
    with open(os.path.join(CLIENT, "README.md"), encoding="utf-8") as f:
        found = re.search(r"^You will see `([^`]+)`\.$", f.read(), flags=re.M)
    if found is None:
        fail(f"clients/jvm/README.md has no line \"You will see `...`.\" after its example; {HELP}")
    return found.group(1)


def jdk():
    """The JDK on the path, which must run; its version is printed."""
    found = shutil.which("java")
    if found is None:
        fail(f"java is not on the path: install a JDK of release 25 or later and run this again; {HELP}")
    # The JDK on the path must run: at the floor it is the host's, and only a build linked
    # for an older glibc than 2.28, as Eclipse Temurin's is, runs there. Its version is
    # printed from here, not by scripts/package.sh, so that a failure says it does not run.
    try:
        tried = subprocess.run(["java", "-version"], capture_output=True, text=True, timeout=STEP_SECONDS)
    except subprocess.TimeoutExpired:
        tried = None
    if tried is None or tried.returncode != 0:
        printed = (f": `java -version` exited {tried.returncode} and printed {(tried.stdout + tried.stderr).strip()!r}"
                   if tried else f": `java -version` did not finish in {STEP_SECONDS} s")
        at_floor = (", at the floor, glibc 2.28: a JDK built for the host's newer glibc does not run there; install "
                    "Eclipse Temurin's build, which does" if os.environ.get("CAVALRY_AT_FLOOR") else "")
        fail(f"the JDK, {found}, is on the path but does not run{at_floor}{printed}; {HELP}")
    first = (tried.stderr or tried.stdout).strip().splitlines()[0] if (tried.stderr or tried.stdout).strip() else "?"
    print(f"package: jvm: {first}, {found}")


def check(jar, work, temp, expected):
    """Steps 2 to 4 of the gate, on a jar packed here or by the release's `gather`, on the
    platform this runs on: the README's example with the jar alone, the library loaded
    the jar's own, and the control, the same jar without its libraries. The example
    runs against the driver CAVALRY_DIR names. The control's path."""
    try:
        platform = NATIVES.host()
    except NATIVES.NativesError as error:
        fail(f"{error}; {HELP}")
    member = f"{PACKAGE}/native/{platform}/{NATIVES.library(platform)}"
    dotnet = module("package_dotnet", "scripts", "package-dotnet.py")
    with zipfile.ZipFile(jar) as archive:
        if member not in archive.namelist():
            fail(f"{os.path.basename(jar)} holds no {member}, the library of the platform this runs on; it holds "
                 f"{archive.namelist()}")
        decoy = os.path.join(work, "decoy", NATIVES.library(platform))
        os.makedirs(os.path.dirname(decoy))
        with open(decoy, "wb") as f:
            f.write(archive.read(member))
    with open(decoy, "rb") as f:
        try:
            said = dotnet.rid_of(f.read(64))
        except dotnet.NotALibrary as error:
            fail(f"{os.path.basename(jar)}'s {member} is {error}")
    if said != platform:
        fail(f"{os.path.basename(jar)}'s {member} has a header for {said}, not {platform}")
    example = os.path.join(work, "Example.java")
    shutil.copyfile(os.path.join(CLIENT, "example", "Example.java"), example)

    # 2. The README's example, with the jar alone on the class path.
    result = java(["-cp", jar, example], work, temp)
    if result.returncode != 0:
        fail(f"the README's example exited {result.returncode} with the jar; it printed {result.stdout!r} and "
             f"{result.stderr!r}")
    if expected not in result.stdout.splitlines():
        fail(f"the README's example printed {result.stdout!r} with the jar, not the line the README says the "
             f"reader will see, {expected!r}")

    # 3. The library loaded is the jar's copy, even with the variable set; a second call
    # of findLibrary returns the same path and copies nothing; and the copy is gone after.
    where = os.path.join(work, "Where.java")
    with open(where, "w", encoding="utf-8") as f:
        f.write("public class Where {\n    public static void main(String[] arguments) {\n"
                "        System.out.println(com.appshapes.cavalry.Abi.library());\n"
                "        System.out.println(com.appshapes.cavalry.Abi.findLibrary());\n    }\n}\n")
    result = java(["-cp", jar, where], work, temp, decoy)
    lines = result.stdout.strip().splitlines() if result.returncode == 0 else []
    loaded, again = (lines[-2], lines[-1]) if len(lines) >= 2 else ("", "")
    directory = os.path.dirname(loaded)
    if os.path.dirname(directory) != temp or not os.path.basename(directory).startswith("cavalry-ffi-"):
        fail(f"the client with the jar on its class path loaded {loaded!r}, which is not a copy in a directory "
             f"cavalry-ffi-<pid>-* under {temp}: the jar's own library must come first, even with "
             f"CAVALRY_FFI_LIBRARY set; it printed {result.stdout!r} and {result.stderr!r}; {HELP}")
    if again != loaded:
        fail(f"a second call of Abi.findLibrary returned {again!r}, and the library was loaded from {loaded!r}: "
             f"a process makes one copy of the jar's library, and a later call returns its path; {HELP}")
    left = copies(temp)
    if left:
        fail(f"after the programs ended, {temp} still holds {left}: a copy must be removed once it is loaded, "
             f"and a second call of findLibrary must make none")
    print(f"package: jvm: ran from a directory outside the checkout with the jar alone; the README's example "
          f"printed `{expected}`; the library is the jar's, copied out once, the same path at a second call "
          f"of findLibrary, and removed once it was loaded")

    # 4. The control: the jar with its libraries taken out, so no library anywhere the client looks.
    control = without_natives(jar, os.path.join(work, "control"))
    result = java(["-cp", control, example], work, temp)
    if result.returncode == 0:
        fail(f"the README's example passed with a jar that holds no library, so it found one by another path "
             f"and this directory is not a clean one; it printed {result.stdout!r}")
    for part in (f"{NATIVES.library(platform)} was not found", f"{PACKAGE}/native/{platform}/{NATIVES.library(platform)}",
                 "CAVALRY_FFI_LIBRARY, which is not set", "clients/jvm/README.md#the-package"):
        if part not in result.stderr:
            fail(f"with a jar that holds no library the example failed without the client's error that lists "
                 f"what it tried: {part!r} is not in {result.stderr!r}")
    # With the variable naming a path that holds no file: the client's own error, not the loader's.
    missing = os.path.join(work, "missing", NATIVES.library(platform))
    result = java(["-cp", control, example], work, temp, missing)
    for part in (f"CAVALRY_FFI_LIBRARY is set to {missing}, and no file is there",
                 "clients/jvm/README.md#the-package"):
        if result.returncode == 0 or part not in result.stderr:
            fail(f"with a jar that holds no library and CAVALRY_FFI_LIBRARY naming a path with no file, the "
                 f"example did not fail with the client's error: {part!r} is not in {result.stderr!r}")
    print("package: jvm: the same jar without its library fails as it must, with the client's error that lists "
          "the places it tried, and with CAVALRY_FFI_LIBRARY naming no file, with the error that says so")

    return control


def environment_checked():
    """The JDK, the driver's directory and the README's line, before any step."""
    jdk()
    if not os.environ.get("CAVALRY_DIR"):
        fail(f"CAVALRY_DIR is not set: the example runs against a running driver, which scripts/package.sh "
             f"starts for the gate, and the release's check job for `check`; {HELP}")
    return expected_line()


def workspace(work):
    work = os.path.realpath(work)
    if os.path.commonpath([work, os.path.realpath(ROOT)]) == os.path.realpath(ROOT):
        fail(f"the temporary directory, {work}, is inside the checkout, where the client's search for a "
             f"checkout's library would find one; set TMPDIR to a directory outside it and run this again")
    temp = os.path.join(work, "tmp")
    os.makedirs(temp)
    return work, temp


def maven(directory):
    """Maven Central's other three files beside a jar, written into `directory`: the pom,
    the sources jar and the javadoc jar, each named as Central wants,
    cavalry-<version>.pom, -sources.jar and -javadoc.jar. Central requires all three
    beside the jar (ADR 0198). The sources jar holds the client's Java sources and the
    licence; the javadoc jar, the JDK's javadoc of them. Their paths."""
    for tool in ("javadoc", "jar"):
        if shutil.which(tool) is None:
            fail(f"{tool} is not on the path: install a JDK of release 25 or later, and run this again; {HELP}")
    stem = os.path.join(os.path.abspath(directory), f"cavalry-{version()}")
    os.makedirs(directory, exist_ok=True)
    shutil.copyfile(os.path.join(CLIENT, "pom.xml"), stem + ".pom")
    sources = sorted(os.path.join(PACKAGE, name) for name in os.listdir(os.path.join(CLIENT, "src", PACKAGE))
                     if name.endswith(".java"))
    with tempfile.TemporaryDirectory(prefix="cavalry-maven-") as work:
        tree = os.path.join(work, "sources")
        for source in sources:
            os.makedirs(os.path.dirname(os.path.join(tree, source)), exist_ok=True)
            shutil.copyfile(os.path.join(CLIENT, "src", source), os.path.join(tree, source))
        os.makedirs(os.path.join(tree, "META-INF"))
        shutil.copyfile(os.path.join(ROOT, "LICENSE"), os.path.join(tree, "META-INF", "LICENSE"))
        run(["jar", "--create", "--file", stem + "-sources.jar", "-C", tree, "."], "the sources jar")
        docs = os.path.join(work, "javadoc")
        run(["javadoc", "--release", "25", "-quiet", "-d", docs, "-sourcepath", os.path.join(CLIENT, "src"),
             PACKAGE.replace("/", ".")], "the client's javadoc")
        run(["jar", "--create", "--file", stem + "-javadoc.jar", "-C", docs, "."], "the javadoc jar")
    return [stem + ".pom", stem + "-sources.jar", stem + "-javadoc.jar"]


def main():
    arguments = sys.argv[1:]
    if len(arguments) == 2 and arguments[0] == "maven":
        for path in maven(arguments[1]):
            print(f"package: jvm: wrote {path}, {os.path.getsize(path)} bytes; SHA-256 {NATIVES.digest(path)}")
        return 0
    if len(arguments) == 2 and arguments[0] == "build":
        with tempfile.TemporaryDirectory(prefix="cavalry-jar-natives-") as work:
            print(build(arguments[1], natives_of(work)))
        return 0
    if len(arguments) == 3 and arguments[0] == "gather":
        jar = build(arguments[2], arguments[1], release=True)
        print(f"package: jvm: gathered {jar}, {os.path.getsize(jar)} bytes, with the library of "
              f"{', '.join(NATIVES.RELEASE)}; SHA-256 {NATIVES.digest(jar)}")
        return 0
    if len(arguments) == 2 and arguments[0] == "check":
        expected = environment_checked()
        with tempfile.TemporaryDirectory(prefix="cavalry-package-jvm-") as work:
            work, temp = workspace(work)
            check(os.path.abspath(arguments[1]), work, temp, expected)
        return 0
    if arguments:
        fail("usage: python3 scripts/package-jvm.py [build <directory> | gather <natives> <directory> | check <jar> | "
             "maven <directory>]")
    expected = environment_checked()
    with tempfile.TemporaryDirectory(prefix="cavalry-package-jvm-") as work:
        work, temp = workspace(work)

        # 1. The jar, packed from a natives directory of the library cargo built, alone.
        jar = build(os.path.join(work, "installed"), natives_of(work))
        platform = rid()
        member = f"{PACKAGE}/native/{platform}/libcavalry_ffi{SUFFIX}"
        print(f"package: jvm: built {os.path.basename(jar)}, {os.path.getsize(jar)} bytes, with {member} inside, "
              f"the library cargo built, for the runtime identifier its header names, and the repository's "
              f"THIRD-PARTY-NOTICES.txt under META-INF; the JDK's javac and jar alone")

        # 2 to 4. What `check` runs.
        control = check(jar, work, temp, expected)
        example = os.path.join(work, "Example.java")

        # 5. A temporary directory that forbids execution.
        noexec = noexec_directory()
        if noexec is None:
            print("package: jvm: no filesystem mounted noexec here, so the refusal of one is not tried; it is on "
                  "Linux, where a container's /dev/shm is one")
        else:
            refused = tempfile.mkdtemp(prefix="cavalry-package-jvm-", dir=noexec)
            try:
                result = java(["-cp", jar, example], work, refused)
                if result.returncode == 0:
                    fail(f"the example ran with java.io.tmpdir at {refused}, on a filesystem mounted noexec, so the "
                         f"refusal of such a directory is not shown; it printed {result.stdout!r}")
                for part in ("could not be loaded", "mounted noexec", "-Djava.io.tmpdir=", HELP.split(" ")[-1]):
                    if part not in result.stderr:
                        fail(f"with java.io.tmpdir on a filesystem mounted noexec the example failed without the "
                             f"client's error that says what to do: {part!r} is not in {result.stderr!r}")
                if copies(refused):
                    fail(f"the refused copy was left in {refused}: {copies(refused)}")
            finally:
                shutil.rmtree(refused, ignore_errors=True)
            print(f"package: jvm: with java.io.tmpdir on {noexec}, mounted noexec, the client refuses with the error "
                  f"that says to give a directory that allows execution, and leaves nothing there")

        # 6. The variable a bare name, with the jar that holds no library, so the variable is reached.
        # (a) A bare name that is a file in the working directory: that file is opened. On
        # Linux the system loader does not look in the working directory, so this run fails
        # if the client hands the name to the loader.
        bare = "libcavalry_ffi" + SUFFIX
        named = os.path.join(work, "named")
        os.makedirs(named)
        shutil.copyfile(LIBRARY, os.path.join(named, bare))
        result = java(["-cp", control, example], named, temp, bare)
        if result.returncode != 0 or expected not in result.stdout.splitlines():
            fail(f"with a jar that holds no library and CAVALRY_FFI_LIBRARY={bare}, run from {named}, which holds "
                 f"that file, the example did not print {expected!r}: a bare name that is a file in the working "
                 f"directory must open as that file; it exited {result.returncode} and printed {result.stdout!r} "
                 f"and {result.stderr!r}; {HELP}")
        print(f"package: jvm: with CAVALRY_FFI_LIBRARY={bare}, a bare name, run from a directory that holds that "
              f"file, the README's example printed `{expected}`: the client opens the file")
        # (b) The same bare name, run from `work`, which holds no library: the system loader's
        # to find, on its search path, which names the directory of (a).
        before = os.environ.get(LOADER_PATH)
        search = {LOADER_PATH: named + (os.pathsep + before if before else "")}
        if sys.platform == "darwin" and reached(work, temp, search) != search[LOADER_PATH]:
            print(f"package: jvm: a bare name found by the system loader is not tried here: {LOADER_PATH} does not "
                  f"reach this java, which macOS restricts, so its loader would not search it; it is on Linux")
        else:
            result = java(["-cp", control, example], work, temp, bare, search)
            if result.returncode != 0 or expected not in result.stdout.splitlines():
                fail(f"with a jar that holds no library, CAVALRY_FFI_LIBRARY={bare} and {LOADER_PATH} naming {named}, "
                     f"run from {work}, which holds no library, the example did not print {expected!r}: a bare name "
                     f"that is no file in the working directory must go to the system loader; it exited "
                     f"{result.returncode} and printed {result.stdout!r} and {result.stderr!r}; {HELP}")
            print(f"package: jvm: with CAVALRY_FFI_LIBRARY={bare}, run from a directory that does not hold that file, "
                  f"and {LOADER_PATH} naming one that does, the README's example printed `{expected}`: the system "
                  f"loader finds the name")
    return 0

if __name__ == "__main__":
    sys.exit(main())
