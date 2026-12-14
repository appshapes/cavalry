#!/usr/bin/env python3
"""The Go module's release commit (work item 486; ADR 0193; clients/go/README.md, "The
module"). `go get github.com/appshapes/cavalry/clients/go@v0.1.0` fetches the tree of
`clients/go` at the tag `clients/go/v0.1.0` and nothing beside it, and Go runs no build step
of its own, so the static library cgo links has to be in that tree. It is, in the
release's tagged commit alone: master holds no binary. This script makes that commit and
checks it; the release (work item 491) runs it, and `just package` tries it each time.

Subcommands:

- `library <directory>`: builds `cavalry-ffi`'s static library for the platform this runs
  on, drops its debug information, and writes it to `<directory>/<goos>_<goarch>/`. On
  Linux it refuses to run anywhere but the glibc floor, 2.28 (ADR 0178): `scripts/floor.sh
  python3 scripts/go-module.py library <directory>`. On macOS it builds for macOS 11, as
  the other packages do. A library over MOST_BYTES is refused: what the tag holds is kept
  for good.
- `commit <release> <directory> [--partial]`: makes the tag's commit and prints its id.
  Its one parent is the release's commit. It adds `lib/<goos>_<goarch>/libcavalry_ffi.a`
  for each platform and replaces `library_<goos>_<goarch>.h`, the guard that stops a
  build on master, with a header that names the library and its SHA-256. It adds the
  release's `THIRD-PARTY-NOTICES.txt` as `clients/go/THIRD-PARTY-NOTICES.txt`, the
  notices of the crates the libraries are built from (ADR 0195). It refuses any
  change outside `clients/go/`. The commit message names the release's commit and each
  file's SHA-256. Without `--partial` every platform's library must be there; with it,
  at least one (the trial's, which builds one platform).
- `check <commit> [--repository <path>]`: checks the commit as Go's proxy would serve it,
  before its tag is pushed; a wrong tag cannot be replaced, since the proxy and the
  checksum database keep the first version they see. First its shape: one parent, the
  release's commit; changes under `clients/go/` alone; every platform's library, each
  within the bound and holding no bitcode; each platform's header naming its library's
  SHA-256; and not a trial's commit. Then it copies the commit's `clients/go`, alone, to
  a directory outside the checkout. A proxy of files there serves that copy as the
  module's zip, in the form of Go's module proxy protocol, and a new program that
  requires the module from it, in a module cache of its own, is the README's example.
  It is built with no build tag and none of the caller's Go settings. On Linux it is
  linked with `--as-needed`, as Debian's and Ubuntu's gcc links, and must need no glibc
  newer than 2.28. It is run against the driver CAVALRY_DIR names, which
  must be running, and must print the line the commit's README promises. Then the two
  controls: the copy without its library must fail to link for want of it, and the
  release's own `clients/go`, master's, must stop at its guard with the message that
  names the README. It builds for the platform it runs on alone: the release runs it on
  each platform before the push.
- `push <commit> <remote>`: checks the commit's shape, refuses a tag the remote already
  has, runs `check` on it here, then pushes the commit as the tag
  `clients/go/v<version>`, the release's version, to the remote: that one ref, and no
  other tag.
- `lint`: fails on a tracked file under `clients/go/lib/` that is not text, so master
  cannot take a library by mistake (`.gitignore` ignores the directory but for its README;
  `commit` adds the libraries to its own index alone). `just lint` runs it.
- `trial`: what `just package` runs. It builds this platform's library, makes the commit
  on HEAD with `--partial`, pushes it, checked as `push` checks, to a bare repository in
  a temporary directory, and checks it again as that repository holds it. It tries HEAD's
  committed tree: a change to `clients/go` is tried once it is committed. Nothing reaches origin, no
  ref of this checkout moves, and the commit's objects stay unreferenced.

Python 3.9 standard library, git, cargo, Go, the system's strip, and on macOS the
`rust-objcopy` that rustup installs with rustc (ADR 0003).
"""

from __future__ import annotations

import hashlib
import importlib.util
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import zipfile
import zlib

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
CLIENT = "clients/go"
MODULE = "github.com/appshapes/cavalry/clients/go"
LIBRARY = "libcavalry_ffi.a"
# The licence notices of the crates the library is built from, at the repository's root,
# which the tag's commit carries under clients/go/ beside the libraries (ADR 0195).
NOTICES = "THIRD-PARTY-NOTICES.txt"
HELP = "see clients/go/README.md#the-module"
# The platforms a release's tag holds a library for, as Go names them, and the uname
# names of the machine that builds each (clients/generate_go.py's PLATFORMS).
PLATFORMS = {"linux_amd64": ("Linux", "x86_64"), "darwin_arm64": ("Darwin", "arm64")}
# The most bytes a library may have. Stripped of its debug information and its LLVM
# bitcode, the library was 3,361,224 bytes for darwin/arm64 on an author's Mac with
# Command Line Tools 27, 3,610,144 on GitHub's macos-15 runner with Xcode 16.4 (run
# 49314625009), and 5,923,858 for linux/amd64 (the same run; work item 486, pull request
# 439). As cargo builds it, it is about 20 MB and 25,480,418, and
# such a file is refused: what the tag holds stays in the repository's history for good
# (ADR 0193).
MOST_BYTES = 8 * 1024 * 1024
MACOS_TARGET = "11.0"
STEP_SECONDS = 600
# How the check links on Linux: as Debian's and Ubuntu's gcc does by default, and the
# floor's does not. Under --as-needed GNU ld keeps a shared library only for a reference
# from an object before it on the line, and before glibc 2.34 the library's `dlsym`, which
# Rust's std calls when it starts a thread, is libdl's and not libc's. A link file that
# named `-ldl` before the archive linked at the floor and would have failed on Ubuntu
# 20.04 (work item 486's review); linked this way, it fails here.
AS_NEEDED = "-Wl,--as-needed"


def fail(what):
    print(f"go-module: {what}", file=sys.stderr)
    sys.exit(1)


def say(what):
    print(f"go-module: {what}")


def module(name, *path):
    """A script of the repository by its path, with its directory on the import path, as
    when it runs: a writer of clients/ imports its siblings (`book`, ADR 0197)."""
    directory = os.path.dirname(os.path.join(ROOT, *path))
    if directory not in sys.path:
        sys.path.insert(0, directory)
    spec = importlib.util.spec_from_file_location(name, os.path.join(ROOT, *path))
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


def run(arguments, what, cwd=ROOT, env=None, data=None, check=True):
    try:
        result = subprocess.run(arguments, cwd=cwd, env=env, input=data, capture_output=True,
                                timeout=STEP_SECONDS)
    except subprocess.TimeoutExpired:
        fail(f"{what} did not finish in {STEP_SECONDS} s: `{' '.join(arguments)}`")
    except FileNotFoundError:
        fail(f"{what} needs `{arguments[0]}`, which is not on the PATH: install it, and run this again; {HELP}")
    if check and result.returncode != 0:
        fail(f"{what} failed, exit {result.returncode}: `{' '.join(arguments)}` printed "
             f"{(result.stdout + result.stderr).decode('utf-8', 'replace').strip()!r}")
    return result


def git(*arguments, env=None, data=None, repository=None):
    base = ["git", f"--git-dir={repository}"] if repository else ["git"]
    return run(base + list(arguments), f"git {arguments[0]}", env=env, data=data).stdout.decode().strip()


def version(revision="HEAD", repository=None):
    """The workspace's version at `revision`: the release's own, whatever the working
    tree holds."""
    manifest = git("show", f"{revision}:Cargo.toml", repository=repository)
    return module("generate_python_package", "clients", "generate_python_package.py").workspace_version(manifest)


def tag_name(revision="HEAD", repository=None):
    return f"{CLIENT}/v{version(revision, repository)}"


def host_platform():
    here = (platform.system(), platform.machine())
    for name, machine in PLATFORMS.items():
        if machine == here:
            return name
    fail(f"this machine is {here[0]} on {here[1]}, and a release holds a library for "
         f"{', '.join(p.replace('_', '/') for p in PLATFORMS)} alone; {HELP}")


def sha256(data):
    return hashlib.sha256(data).hexdigest()


# The sections in which rustc embeds LLVM bitcode in a Mach-O object, by segment and
# section name: the bitcode, and the command line that made it. The standard library
# rustup installs holds them too, so no flag of this build leaves them out (work item 486).
MACHO_BITCODE = ("__LLVM,__bitcode", "__LLVM,__cmdline")


def macho_section(section):
    """A Mach-O section header's first 32 bytes, its section and segment names, each
    padded with NUL to 16 bytes: how the name of `section`, "segment,section", sits in a
    file that holds it."""
    segment, name = section.split(",")
    return name.encode().ljust(16, b"\0") + segment.encode().ljust(16, b"\0")


def rust_objcopy():
    """The llvm-objcopy that rustup's rustc component puts in each toolchain's sysroot as
    rust-objcopy, and
    the environment it runs in. It loads LLVM's library from the sysroot's `lib`, which
    rustc names to it when it runs it, so the loader is told the same here."""
    sysroot = run(["rustc", "--print", "sysroot"], "rustc --print sysroot").stdout.decode().strip()
    host = [line.split(":", 1)[1].strip() for line in run(["rustc", "-vV"], "rustc -vV").stdout.decode().splitlines()
            if line.startswith("host:")]
    path = os.path.join(sysroot, "lib", "rustlib", host[0] if host else "?", "bin", "rust-objcopy")
    if not os.path.isfile(path):
        fail(f"{path} does not exist, and it removes the LLVM bitcode from the library: rustup installs it with "
             f"the rustc component of each toolchain, and a Rust installed another way may not have it. Install "
             f"Rust with rustup (https://rustup.rs) and run this again; {HELP}")
    env = dict(os.environ)
    loader = os.path.join(sysroot, "lib")
    env["DYLD_LIBRARY_PATH"] = loader + (os.pathsep + env["DYLD_LIBRARY_PATH"] if env.get("DYLD_LIBRARY_PATH") else "")
    return path, env


def is_library(data):
    """The findings on a library's bytes, if any."""
    findings = []
    if not data.startswith(b"!<arch>\n"):
        findings.append("it is not an ar archive, which a static library is")
    if b".llvmbc" in data:
        findings.append("it holds LLVM bitcode, a .llvmbc section, which no link of the module reads: "
                        "scripts/go-module.py library removes it")
    for section in MACHO_BITCODE:
        if macho_section(section) in data:
            findings.append(f"it holds LLVM bitcode, a {section} section, which no link of the module reads: "
                            f"scripts/go-module.py library removes it with rust-objcopy, and Apple's strip -S "
                            f"keeps it on some versions (Xcode 16.4's does)")
    if len(data) > MOST_BYTES:
        findings.append(f"it is {len(data)} bytes, over the bound of {MOST_BYTES}: a library with its debug "
                        f"information, which scripts/go-module.py library drops, is refused, since what the tag "
                        f"holds is kept for good")
    return findings


def is_text(data):
    """Whether a file's bytes are text: UTF-8 with no NUL byte."""
    try:
        data.decode("utf-8")
    except UnicodeDecodeError:
        return False
    return b"\0" not in data


def guard(name, data, release):
    """The header that replaces a platform's guard in the release's commit."""
    return (f"/* The Cavalry library for {name.replace('_', '/')} in this module, lib/{name}/{LIBRARY}: "
            f"{len(data)} bytes,\n * SHA-256 {sha256(data)}, built from commit {release} of\n"
            f" * github.com/appshapes/cavalry by scripts/go-module.py (ADR 0193). A build of the module\n"
            f" * for {name.replace('_', '/')} links it; this header declares nothing. */\n")


TRIAL = "A trial's commit"


def message(release, libraries, partial):
    lines = [f"clients/go v{version(release)}: the Cavalry library for each platform (ADR 0193)", "",
             f"Built from commit {release} of github.com/appshapes/cavalry by scripts/go-module.py,",
             f"for the module's tag {tag_name(release)}. This commit changes clients/go/ alone: it adds the",
             "static library for each platform, replaces each platform's guard header, and adds the",
             f"release's {NOTICES}, the notices of the crates the libraries are built from.", ""]
    for name, data in libraries.items():
        lines.append(f"{CLIENT}/lib/{name}/{LIBRARY}: {len(data)} bytes, SHA-256 {sha256(data)}")
    if partial:
        lines += ["", f"{TRIAL}, with the libraries of the platforms above alone (--partial): never a "
                      "release's."]
    return "\n".join(lines) + "\n"


def changed_outside(paths):
    return [p for p in paths if not p.startswith(CLIENT + "/")]


# ---------------------------------------------------------------------------------------


def library(directory):
    name = host_platform()
    env = dict(os.environ)
    if name.startswith("linux_"):
        libc = os.confstr("CS_GNU_LIBC_VERSION") if hasattr(os, "confstr") else ""
        if libc != "glibc 2.28":
            fail(f"this Linux has {libc or 'no glibc'}, and the library is built at the floor, glibc 2.28, so that "
                 f"a program that links it runs on every system the README names: run `scripts/floor.sh python3 "
                 f"scripts/go-module.py library {directory}`; see docs/how-to/build-a-native-artefact-at-the-floor.md")
        # Its debug information, and the LLVM bitcode rustc embeds in each object for a
        # later link-time optimization, which cgo's link never reads: 10 MB of a 16 MB
        # library (work item 486).
        strip = ["strip", "--strip-debug", "--remove-section=.llvmbc", "--remove-section=.llvmcmd"]
    else:
        env["MACOSX_DEPLOYMENT_TARGET"] = MACOS_TARGET
        strip = ["strip", "-S"]
    # One codegen unit per crate, in a target directory of its own. With several, LLVM
    # gives a crate's local symbols that two units share a `.llvm.<number>` suffix, and
    # Apple's strip drops the suffix, so the stripped library holds the same name twice
    # and does not link (work item 486). The release profile is otherwise the
    # workspace's own.
    metadata = json.loads(run(["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
                              "cargo metadata").stdout)
    target = os.path.join(metadata["target_directory"], "go-module")
    env.update(CARGO_PROFILE_RELEASE_CODEGEN_UNITS="1", CARGO_TARGET_DIR=target)
    run(["cargo", "build", "--release", "--locked", "-p", "cavalry-ffi", "--lib"], "cargo build of cavalry-ffi",
        env=env)
    built = os.path.join(target, "release", LIBRARY)
    out = os.path.join(directory, name)
    os.makedirs(out, exist_ok=True)
    path = os.path.join(out, LIBRARY)
    shutil.copyfile(built, path)
    run(strip + [path], "strip of the library's debug information")
    if name.startswith("darwin_"):
        # Apple's strip -S keeps the LLVM bitcode in some versions and drops it in others,
        # so it is removed by name, as the Linux branch does (work item 486).
        objcopy, objcopy_env = rust_objcopy()
        run([objcopy] + [f"--remove-section={section}" for section in MACHO_BITCODE] + [path],
            "rust-objcopy's removal of the library's LLVM bitcode", env=objcopy_env)
    with open(path, "rb") as f:
        data = f.read()
    findings = is_library(data)
    if findings:
        fail(f"{path}: {'; '.join(findings)}")
    say(f"built {LIBRARY} for {name.replace('_', '/')}, {os.path.getsize(built)} bytes as cargo built it, "
        f"{len(data)} without its debug information, {len(zlib.compress(data))} as git stores it, "
        f"SHA-256 {sha256(data)}"
        + (f", for macOS {MACOS_TARGET}" if name.startswith("darwin_") else ", at the glibc floor, 2.28"))
    return path


def commit(release, directory, partial=False):
    release = git("rev-parse", "--verify", f"{release}^{{commit}}")
    libraries = {}
    for name in PLATFORMS:
        path = os.path.join(directory, name, LIBRARY)
        if os.path.isfile(path):
            with open(path, "rb") as f:
                libraries[name] = f.read()
        elif not partial:
            fail(f"{path} is not there: a release's commit holds the library for every platform, "
                 f"{', '.join(PLATFORMS)}; build each with `python3 scripts/go-module.py library {directory}` on "
                 f"its platform; {HELP}")
    if not libraries:
        fail(f"{directory} holds no library under any of {', '.join(PLATFORMS)}; {HELP}")
    for name, data in libraries.items():
        findings = is_library(data)
        if findings:
            fail(f"{directory}/{name}/{LIBRARY}: {'; '.join(findings)}")
        held = git("show", f"{release}:{CLIENT}/library_{name}.h")
        if "#error" not in held:
            fail(f"{release}'s {CLIENT}/library_{name}.h is not master's guard: the commit given is already a "
                 f"release's commit, or its clients/go was not generated; give the release's commit on master")
    notices = run(["git", "cat-file", "blob", f"{release}:{NOTICES}"], f"git cat-file of {NOTICES}", check=False)
    if notices.returncode != 0:
        fail(f"{release} holds no {NOTICES} at the repository's root, and the module's commit carries it as "
             f"{CLIENT}/{NOTICES} (ADR 0195): `python3 scripts/notices.py` writes it; {HELP}")
    with tempfile.TemporaryDirectory(prefix="cavalry-go-module-index-") as work:
        env = dict(os.environ, GIT_INDEX_FILE=os.path.join(work, "index"))
        git("read-tree", release, env=env)
        for name, data in libraries.items():
            blob = git("hash-object", "-w", "--stdin", data=data)
            git("update-index", "--add", "--cacheinfo", f"100644,{blob},{CLIENT}/lib/{name}/{LIBRARY}", env=env)
            header = git("hash-object", "-w", "--stdin", data=guard(name, data, release).encode())
            git("update-index", "--add", "--cacheinfo", f"100644,{header},{CLIENT}/library_{name}.h", env=env)
        carried = git("hash-object", "-w", "--stdin", data=notices.stdout)
        git("update-index", "--add", "--cacheinfo", f"100644,{carried},{CLIENT}/{NOTICES}", env=env)
        tree = git("write-tree", env=env)
    paths = git("diff-tree", "-r", "--no-renames", "--name-only", release, tree).splitlines()
    outside = changed_outside(paths)
    if outside:
        fail(f"the commit would change {outside}, outside {CLIENT}/; it changes {CLIENT}/ alone")
    # The caller's identity; a host with none, as a CI runner, gives the script's own
    # name and GitHub's address for commits made by no person.
    identity = dict(os.environ)
    if run(["git", "config", "user.email"], "git config", check=False).returncode != 0:
        identity.update(GIT_AUTHOR_NAME="scripts/go-module.py", GIT_AUTHOR_EMAIL="noreply@github.com",
                        GIT_COMMITTER_NAME="scripts/go-module.py", GIT_COMMITTER_EMAIL="noreply@github.com")
    made = git("commit-tree", tree, "-p", release, "-F", "-", env=identity,
               data=message(release, libraries, partial).encode())
    say(f"made {made}: the tag {tag_name(release)}'s commit, on {release}, with "
        + ", ".join(f"lib/{n}/{LIBRARY} ({len(d)} bytes, SHA-256 {sha256(d)[:16]}...)" for n, d in libraries.items())
        + "; no ref was moved and nothing was pushed")
    return made


def readme_line(revision="HEAD", repository=None):
    """The line the README's example prints, as the README at `revision` says."""
    text = git("show", f"{revision}:{CLIENT}/README.md", repository=repository)
    found = re.search(r"^You will see `([^`]+)`\.$", text, flags=re.M)
    if found is None:
        fail(f"{CLIENT}/README.md has no line \"You will see `...`.\" after its example; {HELP}")
    return found.group(1)


def extract(repository, revision, into):
    """The revision's clients/go, alone, written to `into`."""
    archive = run(["git", f"--git-dir={repository}", "archive", "--format=tar", revision, CLIENT], "git archive").stdout
    os.makedirs(into)
    run(["tar", "-x", "-f", "-", "-C", into], "tar", data=archive)
    return os.path.join(into, CLIENT)


def serve(copy, proxy, tag):
    """Serves `copy` as the module's version from a proxy of files at `proxy`, in the
    form Go's module proxy protocol gives it: a list, the version's info, its go.mod and
    its zip, every file under `<module>@<version>/` (`go help goproxy`). Go checks the
    zip's paths and sizes as it extracts it, as it does a zip from proxy.golang.org."""
    at = os.path.join(proxy, *MODULE.split("/"), "@v")
    os.makedirs(at)
    with open(os.path.join(at, "list"), "w", encoding="utf-8") as f:
        f.write(tag + "\n")
    with open(os.path.join(at, f"{tag}.info"), "w", encoding="utf-8") as f:
        json.dump({"Version": tag, "Time": "2026-01-01T00:00:00Z"}, f)
    shutil.copyfile(os.path.join(copy, "go.mod"), os.path.join(at, f"{tag}.mod"))
    with zipfile.ZipFile(os.path.join(at, f"{tag}.zip"), "w", zipfile.ZIP_DEFLATED) as z:
        for directory, _, files in sorted(os.walk(copy)):
            for name in sorted(files):
                path = os.path.join(directory, name)
                z.write(path, f"{MODULE}@{tag}/{os.path.relpath(path, copy).replace(os.sep, '/')}")


def go_environment(root, linux):
    """The environment of a build in `root`: none of the caller's Go settings, a module
    cache and a proxy of its own, and on Linux the link of Debian's and Ubuntu's gcc,
    AS_NEEDED."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("GO") and k not in ("CGO_CFLAGS", "CGO_LDFLAGS")}
    # -modcacherw: the module cache Go writes is read-only otherwise, and the temporary
    # directory could not be removed. GOENV=off: nor the settings `go env -w` wrote.
    env.update(GOENV="off", GOCACHE=os.path.join(root, "go-cache"), GOPATH=os.path.join(root, "go-path"),
               GOPROXY="file://" + os.path.join(root, "proxy"), GOSUMDB="off", GOWORK="off",
               GOFLAGS="-mod=mod -modcacherw", GOTOOLCHAIN="local", CGO_ENABLED="1")
    if linux:
        # CGO_LDFLAGS comes first on the link line, before every library the module's
        # link files name, so --as-needed holds for each of them.
        env["CGO_LDFLAGS"] = AS_NEEDED
    return env


def build(work, copy, name, tag):
    """Builds the README's example as a new program that requires the module at its
    version, fetched from a proxy that serves `copy` alone, into a module cache of its
    own, with no build tag, no workspace and none of the caller's Go settings: as a user
    who ran `go get` builds it, on Linux with Ubuntu's link. Gives Go's exit code, what it
    printed, and the program."""
    root = os.path.join(work, name)
    copied = os.path.join(root, "copy")
    shutil.copytree(copy, copied)
    serve(copied, os.path.join(root, "proxy"), tag)
    app = os.path.join(root, "app")
    os.makedirs(app)
    with open(os.path.join(app, "go.mod"), "w", encoding="utf-8") as f:
        f.write(f"module example.com/{name}\n\ngo 1.24\n\nrequire {MODULE} {tag}\n")
    shutil.copyfile(os.path.join(copy, "example", "main.go"), os.path.join(app, "main.go"))
    env = go_environment(root, host_platform().startswith("linux_"))
    binary = os.path.join(root, "example.bin")
    built = run(["go", "build", "-o", binary, "."], f"the build of {name}", cwd=app, env=env, check=False)
    return built.returncode, (built.stdout + built.stderr).decode("utf-8", "replace"), binary


def blob(repository, revision, path):
    return run(["git", f"--git-dir={repository}", "cat-file", "blob", f"{revision}:{path}"],
               f"git cat-file of {path}").stdout


def verify(made, repository, partial=False):
    """Checks the shape of a release's commit, which nothing pushed may lack: one parent,
    the release's commit; changes under clients/go/ alone; every platform's library, each
    within the bound and free of bitcode, and each platform's header naming that
    library's SHA-256 in the place of master's guard; the release's THIRD-PARTY-NOTICES.txt
    under clients/go/, byte for byte; and, unless `partial`, no trial's commit. Gives the
    release's commit, the platforms held and the tag."""
    parents = git("rev-list", "--parents", "-n", "1", made, repository=repository).split()[1:]
    if len(parents) != 1:
        fail(f"{made} has {len(parents)} parents; the tag's commit has the release's commit as its one parent")
    release = parents[0]
    paths = git("diff-tree", "-r", "--no-renames", "--name-only", release, made, repository=repository).splitlines()
    outside = changed_outside(paths)
    if outside:
        fail(f"{made} changes {outside}, outside {CLIENT}/; a release's commit changes {CLIENT}/ alone")
    held = sorted(p.split("/")[3] for p in paths if p.startswith(f"{CLIENT}/lib/") and p.endswith("/" + LIBRARY))
    if not held:
        fail(f"{made} adds no library under {CLIENT}/lib/")
    missing = [p for p in PLATFORMS if p not in held]
    if missing and not partial:
        fail(f"{made} holds no library for {', '.join(missing)}: a release's commit holds every platform's; {HELP}")
    if not partial and TRIAL in git("show", "--no-patch", "--format=%B", made, repository=repository):
        fail(f"{made} is a trial's commit, made with --partial, and never a release's")
    for name in held:
        data = blob(repository, made, f"{CLIENT}/lib/{name}/{LIBRARY}")
        findings = is_library(data)
        if findings:
            fail(f"{made}'s {CLIENT}/lib/{name}/{LIBRARY}: {'; '.join(findings)}")
        header = blob(repository, made, f"{CLIENT}/library_{name}.h").decode("utf-8", "replace")
        if "#error" in header or sha256(data) not in header:
            fail(f"{made}'s {CLIENT}/library_{name}.h does not name its library's SHA-256 in the place of master's "
                 f"guard")
    base = ["git", f"--git-dir={repository}"] if repository else ["git"]
    carried = run(base + ["cat-file", "blob", f"{made}:{CLIENT}/{NOTICES}"], f"git cat-file of {NOTICES}",
                  check=False)
    root = run(base + ["cat-file", "blob", f"{release}:{NOTICES}"], f"git cat-file of {NOTICES}", check=False)
    if carried.returncode != 0 or root.returncode != 0 or carried.stdout != root.stdout:
        fail(f"{made} does not carry its release's {NOTICES} as {CLIENT}/{NOTICES}, byte for byte: the module's "
             f"tag carries the notices of the crates its libraries are built from (ADR 0195); {HELP}")
    return release, held, tag_name(release, repository)


def check(revision, repository=None, partial=False):
    repository = repository or git("rev-parse", "--absolute-git-dir")
    made = git("rev-parse", "--verify", f"{revision}^{{commit}}", repository=repository)
    release, held, tag = verify(made, repository, partial)
    version_tag = tag.rsplit("/", 1)[1]
    if not os.environ.get("CAVALRY_DIR"):
        fail("set CAVALRY_DIR to the directory of a running driver: the check runs the README's example against "
             "it, as `just package` does; `cavalry run` starts one")
    name = host_platform()
    expected = readme_line(made, repository)
    with tempfile.TemporaryDirectory(prefix="cavalry-go-module-") as work:
        work = os.path.realpath(work)
        if os.path.commonpath([work, os.path.realpath(ROOT)]) == os.path.realpath(ROOT):
            fail(f"the temporary directory, {work}, is inside the checkout; set TMPDIR to a directory outside it")
        copy = extract(repository, made, os.path.join(work, "tagged"))
        code, said, binary = build(work, copy, "example", version_tag)
        if name not in held:
            if code == 0 or "holds no Cavalry library for" not in said:
                fail(f"{made} holds no library for {name}, and the build here did not stop at the guard: {said!r}")
            say(f"{made} holds {', '.join(held)} alone, and the build here, {name}, stopped at the guard as it must")
            return made
        if code != 0:
            fail(f"the README's example did not build from the tagged {CLIENT} alone, with no build tag: {said!r}")
        if "newer" in said and "macOS" in said:
            fail(f"the link warned that an object was built for a newer macOS than the program: {said!r}; build the "
                 f"library with MACOSX_DEPLOYMENT_TARGET={MACOS_TARGET}, as `library` does")
        if name.startswith("linux_"):
            floor = module("glibc_floor", "scripts", "glibc-floor.py")
            try:
                say(floor.check(binary, floor.objdump(binary, "-p"), floor.objdump(binary, "-T")))
            except floor.FloorError as error:
                fail(f"the README's example, linked with the tagged library: {error}")
        result = run([binary], "the README's example", cwd=work, env=dict(os.environ), check=False)
        out = result.stdout.decode("utf-8", "replace").strip()
        if result.returncode != 0 or out != expected:
            fail(f"the README's example, built from the tagged {CLIENT} alone, exited {result.returncode} and "
                 f"printed {out!r} and {result.stderr.decode('utf-8', 'replace')!r}, not {expected!r}")
        say(f"the README's example built from {made}'s {CLIENT} alone, served as the module's zip from a proxy, "
            f"outside the checkout, with no build tag, linking lib/{name}/{LIBRARY}; it printed `{expected}`")

        # The controls. A link that fails for want of the file names it, and says it is
        # not found, in GNU ld's words or Apple's.
        os.remove(os.path.join(copy, "lib", name, LIBRARY))
        code, said, _ = build(work, copy, "without-library", version_tag)
        if code == 0 or LIBRARY not in said or not any(w in said for w in ("No such file", "no such file",
                                                                             "not found", "cannot find")):
            fail(f"the tagged {CLIENT} without its library did not fail to link for want of {LIBRARY}: exit {code}, "
                 f"{said!r}")
        say(f"the same module without lib/{name}/{LIBRARY} fails to link for want of it, as it must")
        master = extract(repository, release, os.path.join(work, "master"))
        code, said, _ = build(work, master, "at-master", version_tag)
        for part in (f"holds no Cavalry library for {name.replace('_', '/')}", "-tags cavalry_checkout",
                     "clients/go/README.md#the-module"):
            if code == 0 or part not in said:
                fail(f"the release's own {CLIENT}, master's, did not stop at its guard with {part!r}: exit {code}, "
                     f"{said!r}")
        say(f"the release's own {CLIENT}, master's, stops at compile time with the guard's message, which names "
            f"the README")
    return made


def push(revision, remote, partial=False):
    """Pushes a release's commit as its tag, after `check` has built and run it here.
    It pushes that one ref and no other tag."""
    made = git("rev-parse", "--verify", f"{revision}^{{commit}}")
    _, _, tag = verify(made, git("rev-parse", "--absolute-git-dir"), partial)
    held = run(["git", "ls-remote", "--tags", remote, f"refs/tags/{tag}"], "git ls-remote").stdout.decode().strip()
    if held:
        fail(f"{remote} already has the tag {tag}, at {held.split()[0]}: a module's version is never moved, since "
             f"Go's proxy and checksum database keep the first one they see")
    check(made, partial=partial)
    run(["git", "push", "--no-follow-tags", remote, f"{made}:refs/tags/{tag}"], "git push of the tag")
    say(f"pushed {made} to {remote} as the tag {tag}")
    return tag


def lint():
    """Reads what the index tracks under clients/go/lib/, not the working tree's files."""
    listed = run(["git", "ls-files", "-z", "--stage", f"{CLIENT}/lib"], "git ls-files").stdout.split(b"\0")
    entries = [entry.decode().split("\t", 1) for entry in listed if entry]
    findings = []
    for meta, path in entries:
        if not is_text(run(["git", "cat-file", "blob", meta.split()[1]], f"git cat-file of {path}").stdout):
            findings.append(path)
    if findings:
        fail(f"{', '.join(findings)} is tracked and is not text: a library belongs in a release's tagged commit "
             f"alone, never on master (ADR 0193); `git rm --cached` it; {HELP}")
    say(f"{CLIENT}/lib/ tracks {len(entries)} files, all text")


def trial():
    with tempfile.TemporaryDirectory(prefix="cavalry-go-module-trial-") as work:
        directory = os.path.join(work, "libraries")
        library(directory)
        made = commit("HEAD", directory, partial=True)
        remote = os.path.join(work, "remote.git")
        run(["git", "init", "--quiet", "--bare", remote], "git init of the trial's remote")
        tag = push(made, remote, partial=True)
        at = git("rev-parse", f"refs/tags/{tag}", repository=remote)
        if at != made:
            fail(f"the trial's remote holds {tag} at {at}, not {made}")
        check(f"refs/tags/{tag}", repository=remote, partial=True)
        say(f"the trial's commit, pushed to a bare repository in a temporary directory, checks as it holds it; "
            f"nothing reached origin")


def main(argv):
    usage = ("usage: go-module.py library <directory> | commit <release> <directory> [--partial] | "
             "check <commit> [--repository <path>] | push <commit> <remote> | lint | trial")
    if not argv:
        fail(usage)
    command, rest = argv[0], argv[1:]
    if command == "library" and len(rest) == 1:
        library(rest[0])
    elif command == "commit" and len(rest) in (2, 3) and rest[2:] in ([], ["--partial"]):
        print(commit(rest[0], rest[1], partial=rest[2:] == ["--partial"]))
    elif command == "check" and len(rest) in (1, 3) and (len(rest) == 1 or rest[1] == "--repository"):
        check(rest[0], rest[2] if len(rest) == 3 else None)
    elif command == "push" and len(rest) == 2:
        push(rest[0], rest[1])
    elif command == "lint" and not rest:
        lint()
    elif command == "trial" and not rest:
        trial()
    else:
        fail(usage)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
