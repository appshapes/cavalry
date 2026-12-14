#!/usr/bin/env python3
"""The native files of a release, gathered from the platforms they are built on, so that
one package holds every platform's (work item 491; ADR 0198).

Three of the clients' packages hold a native file of each platform a release supports:
the JVM client's jar and the .NET client's NuGet package hold `cavalry-ffi`'s shared
library, and the Node client's npm package holds its addon, which links the static
library. Each file is built on its own platform: Linux at the glibc floor (ADR 0178) and
macOS on Apple silicon. So the release builds them on two runners and brings them
together in one directory, the natives directory:

    <natives>/linux-x64/libcavalry_ffi.so
    <natives>/linux-x64/cavalry_addon.node
    <natives>/osx-arm64/libcavalry_ffi.dylib
    <natives>/osx-arm64/cavalry_addon.node

A directory's name is the runtime identifier .NET gives the platform, which the JVM
client uses too, and which `scripts/package-dotnet.py` reads from a file's own ELF or
Mach-O header. `scripts/package-jvm.py`, `scripts/package-dotnet.py` and
`scripts/package-node.py` pack from it in `gather`, with both platforms required. In
`just package`, the JVM and .NET gates pack from a natives directory of their own platform
alone, and the Node gate packs its one built addon as it is.

Subcommands:

- `collect <natives>`: copies the library and the addon this checkout built,
  `target/release/libcavalry_ffi.so` (`.dylib` on macOS) and
  `clients/node/build/Release/cavalry_addon.node`, into `<natives>/<rid>/`, the runtime
  identifier read from each file's header. Both must be there, and for one platform. On
  Linux, run it as `just package` built them, at the floor: `scripts/floor.sh python3
  scripts/natives.py collect <natives>`, where `target/` is this checkout's
  `target/floor/`.
- `show <natives>`: reads the directory as `gather` does, with every platform of the
  release required, and prints each file with its size and SHA-256.

Every read checks every file of the directory, of both kinds, whichever kind it reads,
and refuses: a directory whose name is not a runtime identifier this release knows; a
link, or anything else that is not a regular file, under either name; a file whose header
names another platform than its directory; a file whose header says it is not that kind
of file (a Mach-O library is a dylib and the addon a bundle, and an ELF file of either is
a shared object); a file that is not one of the two; and, for a release, a platform
missing. Python 3.9 standard library only (ADR 0003).
"""

import hashlib
import importlib.util
import os
import platform
import shutil
import struct
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
HELP = "see docs/decisions/0198-release-from-a-tag-through-one-approval-and-read-every-registry-before-each-publish.md"
ADDON = "cavalry_addon.node"
# The platforms of a release, by runtime identifier: Linux on x86-64 at the glibc floor
# (ADR 0178) and macOS on Apple silicon from macOS 11. Every package of a release that
# holds a native file holds one for each (ADR 0198).
RELEASE = ("linux-x64", "osx-arm64")
# The file type each kind's header gives: ELF's e_type at byte 16, ET_DYN; Mach-O's
# filetype at byte 12, MH_DYLIB for the library and MH_BUNDLE for the addon, as the
# linker makes a Node addon on macOS.
ELF_TYPES = {"library": 3, "addon": 3}
MACHO_TYPES = {"library": 6, "addon": 8}
TYPE_NAMES = {3: "a shared object", 6: "a dylib", 8: "a bundle"}


class NativesError(Exception):
    """A natives directory that a package must not be packed from."""


def _dotnet():
    spec = importlib.util.spec_from_file_location("package_dotnet", os.path.join(ROOT, "scripts", "package-dotnet.py"))
    loaded = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(loaded)
    return loaded


def library(rid):
    """The file name of `cavalry-ffi`'s shared library on a platform."""
    return "libcavalry_ffi" + (".dylib" if rid.startswith("osx-") else ".so")


def host():
    """The runtime identifier of the platform this runs on, as a header would give it."""
    machine = {"x86_64": "x64", "amd64": "x64", "arm64": "arm64", "aarch64": "arm64"}.get(platform.machine().lower())
    system = {"darwin": "osx", "linux": "linux"}.get(sys.platform)
    if machine is None or system is None:
        raise NativesError(f"this runs on {sys.platform} {platform.machine()}, which no package of a release is for")
    return f"{system}-{machine}"


def name(kind, rid):
    """The file a natives directory holds for a platform: `kind` is "library" or "addon"."""
    return library(rid) if kind == "library" else ADDON


def checked(dotnet, path, kind, rid):
    """Refuses a file at `<natives>/<rid>/` that is not a regular file of its kind for the
    platform `rid`."""
    if os.path.islink(path) or not os.path.isfile(path):
        raise NativesError(f"{path} is {'a link' if os.path.islink(path) else 'not a regular file'}, and a "
                           f"package takes a file")
    with open(path, "rb") as f:
        head = f.read(64)
    try:
        said = dotnet.rid_of(head)
    except dotnet.NotALibrary as error:
        raise NativesError(f"{path} is {error}") from None
    if said != rid:
        raise NativesError(f"{path}'s header says {said}, and its directory says {rid}: a package would put it "
                           f"where a platform it cannot run on loads it")

    if head[:4] == b"\x7fELF":
        kept, wanted = struct.unpack_from("<H", head, 16)[0], ELF_TYPES[kind]
    elif len(head) < 16:
        raise NativesError(f"{path} is a Mach-O file cut short before its file type")
    else:
        kept, wanted = struct.unpack_from("<I", head, 12)[0], MACHO_TYPES[kind]
    if kept != wanted:
        raise NativesError(f"{path}'s header says it is {TYPE_NAMES.get(kept, f'a file of type {kept}')}, and the "
                           f"{kind} is {TYPE_NAMES[wanted]}: the file under this name is another one")


def read(natives, kind, release):
    """{rid: path} of each `<natives>/<rid>/` file of one kind, "library" or "addon". Every
    file of the directory, of both kinds, is checked. With `release`, every platform of
    RELEASE must have one and no other platform; without it, at least one platform."""
    dotnet = _dotnet()
    known = set(dotnet.ELF_MACHINES.values()) | set(dotnet.MACHO_CPUS.values())
    if not os.path.isdir(natives):
        raise NativesError(f"{natives} is not a directory")
    found = {}
    for rid in sorted(os.listdir(natives)):
        directory = os.path.join(natives, rid)
        if rid not in known or os.path.islink(directory) or not os.path.isdir(directory):
            raise NativesError(f"{directory} is not a directory named by a runtime identifier, one of "
                               f"{', '.join(sorted(known))}")
        kinds = {name(each, rid): each for each in ("library", "addon")}
        for entry in sorted(os.listdir(directory)):
            if entry not in kinds:
                raise NativesError(f"{os.path.join(directory, entry)} is neither {library(rid)} nor {ADDON}")
            checked(dotnet, os.path.join(directory, entry), kinds[entry], rid)
        path = os.path.join(directory, name(kind, rid))
        if os.path.lexists(path):
            found[rid] = path
    if release:
        missing = [rid for rid in RELEASE if rid not in found]
        other = sorted(set(found) - set(RELEASE))
        if missing or other:
            raise NativesError(f"{natives} holds the {kind} for {', '.join(sorted(found)) or 'no platform'}, and a "
                               f"release holds it for "
                               f"{', '.join(RELEASE)} alone"
                               + (f"; missing: {', '.join(missing)}" if missing else "")
                               + (f"; not a release's: {', '.join(other)}" if other else ""))
    elif not found:
        raise NativesError(f"{natives} holds no {kind} for any platform")
    return found


def collect(natives):
    """Copies the library and the addon this checkout built into `<natives>/<rid>/`; their
    paths."""
    dotnet = _dotnet()
    suffix = ".dylib" if sys.platform == "darwin" else ".so"
    built = {"library": os.path.join(ROOT, "target", "release", "libcavalry_ffi" + suffix),
             "addon": os.path.join(ROOT, "clients", "node", "build", "Release", ADDON)}
    rids = {}
    for what, path in built.items():
        if not os.path.isfile(path):
            raise NativesError(f"the {what}, {path}, does not exist: `just package` builds it, at the floor on "
                               f"Linux, where this command runs as `scripts/floor.sh python3 scripts/natives.py "
                               f"collect <natives>`")
        with open(path, "rb") as f:
            head = f.read(64)
        try:
            rids[what] = dotnet.rid_of(head)
        except dotnet.NotALibrary as error:
            raise NativesError(f"{path} is {error}") from None
    if rids["library"] != rids["addon"]:
        raise NativesError(f"the library is for {rids['library']} and the addon for {rids['addon']}: they are "
                           f"built on one platform, so one of them is left from another build")
    rid = rids["library"]
    for kind in ("library", "addon"):
        checked(dotnet, built[kind], kind, rid)
    os.makedirs(os.path.join(natives, rid), exist_ok=True)
    placed = []
    for kind in ("library", "addon"):
        target = os.path.join(natives, rid, name(kind, rid))
        path = built[kind]
        shutil.copyfile(path, target)
        placed.append(target)
    return placed


def digest(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def main(argv):
    try:
        if len(argv) == 2 and argv[0] == "collect":
            for path in collect(argv[1]):
                print(f"natives: {path}, {os.path.getsize(path)} bytes, SHA-256 {digest(path)}")
            return 0
        if len(argv) == 2 and argv[0] == "show":
            for kind in ("library", "addon"):
                for rid, path in read(argv[1], kind, release=True).items():
                    print(f"natives: {rid}: {os.path.basename(path)}, {os.path.getsize(path)} bytes, "
                          f"SHA-256 {digest(path)}")
            return 0
    except NativesError as error:
        print(f"natives: {error}; {HELP}", file=sys.stderr)
        return 1
    print("usage: python3 scripts/natives.py collect <natives> | show <natives>", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
