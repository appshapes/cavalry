#!/usr/bin/env python3
"""The light tests: `just test` without the heavy tests (ADR 0183; work item 553).

A heavy test starts cluster members, consensus modules on drivers, three of them in
most: three drivers' threads, their log buffers and their recordings on a disk. On a
hosted runner, whose memory and disk are not ours and differ from one run to the next,
such tests passed or failed with the runner. `heavy-tests.txt` at the root lists them,
by test program and, for a program that is heavy only in part, by test name.

    python3 scripts/test-light.py            run every test of `just test` but the heavy ones
    python3 scripts/test-light.py --print    print the cargo commands that run them, and run nothing
    python3 scripts/test-light.py --check    check heavy-tests.txt against the tree; `just lint` runs it

`just test-light` is the first form, after the scripts' own tests: what CI's hosted
runners run for every pull request and every commit on `master`. `just test` runs
every test, heavy and light, and is what a developer's machine runs before a commit
and what the host `kip` runs each night (.github/workflows/heavy.yml), so no test is
in neither.

The light tests are selected with cargo's own flags, a package at a time: `--lib` and
`--bins` for its unit tests, `--test <name>` for each test program that is not listed,
and `-- --skip <name>` for the listed tests of a program that is listed in part. The
documentation tests and the bench harness's own unit tests follow, as in `just test`.

The check holds four things. Every line names a package of the workspace and a test
program of it. No program is listed twice. Every test name a line gives is in the
program's source, so that a test renamed does not come back into the light tests
unseen. And the rule, as far as a reading of the source can hold it: test code that
calls `ConsensusModule::start` is listed.

- A test program under `tests/` that calls it, in its own file or in a file it
  includes, however deep, is listed whole. A line with names does not cover it:
  nothing here can tell which of its tests make the call.
- A library's unit tests that call it are in a module the list names, by a path that
  ends in `::`. One test's name does not cover its file, for the same reason.
- A binary's unit tests that call it, in its own file or in a module of it, are a
  finding: `--bins` takes no list, so such a test belongs in a test program.

Which files a target holds is read generously, since a file read too many gives a
finding and a file missed gives none. A file is a target's when the target's root
reaches it through `mod name;`, with any attributes before it and a `#[path]` among
them, inside a `mod name { }` or not, and through any string that names a `.rs` file
beside it or under the package's directory, or any file on a line with `include!`.
A file under `src/` that no root reaches is taken for the library's, or for the
binaries' in a package with no library. The test code of a library's or a binary's
file is the whole of a file that is declared under a `cfg` that names `test`, as
`#[cfg(test)]` and `#[cfg(all(test, unix))]` do, or that is a `tests.rs` or a
`tests/mod.rs`; in any other file it is what follows the first such `cfg`, or the
first `#[test]` when that comes before it.

The bench harness's own tests run with the light tests and take no list, so a test
of the harness that calls it is a finding too.

So the check errs to the side of a finding, and three are known: a string, or a
comment at a line's end, that names the call; library code that makes the call below
a file's first `#[cfg(test)]`; and a light program that includes a file whose helper
makes the call and which it never uses. Each is cured in the source: reword, move the
code above the tests, give the helper a file of its own.

What it cannot see is the author's to list: a test that starts members as processes
of the `cavalry` binary, as two of `cavalry`'s `cli` tests do; a call through a helper
of a library, through a macro or under another name; a call whose two words are on
two lines; a module declared by a raw name, `mod r#name;`; a file whose name a macro
puts together; a test below a file's tests' module that the list names; and a
documentation test.

Python 3.9 standard library (ADR 0003). `cargo metadata` is the only command it runs
besides the tests.
"""

import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
LIST = "heavy-tests.txt"
# `just test` leaves the bench harness out of its first command and runs the harness's
# own unit tests in a second; so do the light tests.
HARNESS = "cavalry-bench"
# What makes a test program heavy by rule: it starts a cluster member, a consensus
# module on a driver.
STARTS_A_MEMBER = "ConsensusModule::start"


class Fail(Exception):
    """A finding: the message says what to change."""


class Heavy:
    """One line of the list: a test program, and the names of its heavy tests when
    only a part of it is heavy."""

    def __init__(self, package, target, names, line):
        self.package, self.target, self.names, self.line = package, target, names, line

    def whole(self):
        return not self.names


class Package:
    """A package of the workspace as the light tests see it: its directory, whether it
    has a library and binaries with unit tests, and its test programs by name with
    each one's source file."""

    def __init__(self, name, directory, lib, bins, tests):
        # `bins` is the binaries' source files, empty when the package has none.
        self.name, self.directory, self.lib, self.bins, self.tests = name, directory, lib, bins, tests


def read_heavy(text):
    """The list's lines, in order. A `#` starts a comment; a blank line is nothing."""
    listed = []
    for number, raw in enumerate(text.splitlines(), 1):
        words = raw.split("#", 1)[0].split()
        if not words:
            continue
        if len(words) < 2:
            raise Fail(f"{LIST}:{number}: `{raw.strip()}` names a package and no test program; write the package, "
                       f"then `lib` or the name of a file under its tests/")
        listed.append(Heavy(words[0], words[1], words[2:], number))
    return listed


def read_packages(metadata):
    """The workspace's packages from `cargo metadata --no-deps`, in its order."""
    packages = []
    for package in metadata["packages"]:
        lib, bins, tests = None, [], {}
        for target in package["targets"]:
            if not target.get("test", True):
                continue
            kinds = target["kind"]
            if "test" in kinds:
                tests[target["name"]] = Path(target["src_path"])
            elif "bin" in kinds:
                bins.append(Path(target["src_path"]))
            elif any(kind in kinds for kind in ("lib", "rlib", "cdylib", "staticlib", "dylib", "proc-macro")):
                lib = Path(target["src_path"])
        packages.append(Package(package["name"], Path(package["manifest_path"]).parent, lib, bins, tests))
    return packages


def placed(packages, listed):
    """The list by program, `(package, target)` to its line, after the checks that need
    no source: a package of the workspace, a test program of it, and no program twice."""
    by_name = {package.name: package for package in packages}
    found = {}
    for heavy in listed:
        package = by_name.get(heavy.package)
        if package is None or package.name == HARNESS:
            raise Fail(f"{LIST}:{heavy.line}: `{heavy.package}` is not a package whose tests `just test` runs; the "
                       f"packages are {', '.join(sorted(name for name in by_name if name != HARNESS))}")
        if heavy.target == "lib":
            if package.lib is None:
                raise Fail(f"{LIST}:{heavy.line}: `{heavy.package}` has no library, so no `lib` unit tests to list")
        elif heavy.target not in package.tests:
            raise Fail(f"{LIST}:{heavy.line}: `{heavy.package}` has no test program `{heavy.target}`: no file "
                       f"tests/{heavy.target}.rs and no [[test]] of that name. A program that was renamed or "
                       f"removed is renamed or removed here too")
        key = (heavy.package, heavy.target)
        if key in found:
            raise Fail(f"{LIST}:{heavy.line}: `{heavy.package} {heavy.target}` is listed twice, here and on line "
                       f"{found[key].line}; give the program one line with every heavy test's name on it")
        found[key] = heavy
    return found


def commands(packages, listed):
    """The cargo commands that run the light tests, in order."""
    found = placed(packages, listed)
    run = []
    for package in packages:
        if package.name == HARNESS:
            continue
        whole = []
        parts = []
        targets = ([("lib", ["--lib"])] if package.lib is not None else []) + \
                  [(name, ["--test", name]) for name in sorted(package.tests)]
        for target, flags in targets:
            heavy = found.get((package.name, target))
            if heavy is None:
                whole += flags
            elif not heavy.whole():
                skips = [word for name in heavy.names for word in ("--skip", name)]
                parts.append(["cargo", "test", "-p", package.name] + flags + ["--"] + skips)
        if package.bins:
            whole += ["--bins"]
        if whole:
            run.append(["cargo", "test", "-p", package.name] + whole)
        run += parts
    run.append(["cargo", "test", "--workspace", "--exclude", HARNESS, "--doc"])
    run.append(["cargo", "test", "-p", HARNESS])
    return run


def code_of(path):
    """A source file's lines that are not comments: a comment may name what a test
    does not do."""
    return "\n".join(line for line in path.read_text(encoding="utf-8").splitlines()
                     if not line.lstrip().startswith("//"))


MOD = re.compile(r"\bmod\s+(\w+)\s*([;{])")
ATTRIBUTES = re.compile(r"((?:#\[[^\]]*\]\s*)*)(?:pub(?:\([^)]*\))?\s+)?$")
NAMED = re.compile(r'#\[path\s*=\s*"([^"]+)"\]')
CFG = re.compile(r"#!?\[cfg\(([^\]]*)\)\]")
A_TEST = re.compile(r"#\[(?:\w+::)*test\b[^\]]*\]")
STRING = re.compile(r'"([^"\n]+)"')
FIRST_MOD = r"\s*(?:#\[[^\]]*\]\s*)*(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\b"


def names_test(attributes):
    """Whether a run of attributes holds a `cfg` that names `test`: `#[cfg(test)]` and
    `#[cfg(all(test, unix))]` do, and `#[cfg(not(test))]` does not."""
    return any(re.search(r"\btest\b", inner.replace("not(test)", "")) for inner in CFG.findall(attributes))


def tests_begin(text):
    """Where a file's test code begins: after its first `cfg` that names `test`,
    `#![cfg(test)]` for the whole file among them, or at its first `#[test]` when that
    comes first; at the text's end when it has neither."""
    begins = [found.end() for found in CFG.finditer(text) if names_test(found.group(0))][:1]
    bare = A_TEST.search(text)
    if bare is not None:
        begins.append(bare.start())
    return min(begins, default=len(text))


def beside(directory, relative):
    """A path beside a file as the compiler reads it, with no link followed, so that
    one file has one name here."""
    return Path(os.path.normpath(directory / relative))


def is_file(path):
    """Whether a path is a file. A string that is no path, one too long to be a file's
    name among them, is not."""
    try:
        return path.is_file()
    except OSError:
        return False


def included(text, directory, base):
    """The files a source text names in its strings, each with where the string
    stands: a string that ends in `.rs`, and any string on a line with `include!`,
    read as a path beside the file and as a path under the package's directory, which
    is how `concat!(env!("CARGO_MANIFEST_DIR"), "/tests/shared.rs")` names one."""
    found = []
    for line in re.finditer(r"[^\n]+", text):
        for string in STRING.finditer(line.group(0)):
            name = string.group(1)
            if name.endswith(".rs") or "include!" in line.group(0):
                for path in (beside(directory, name), beside(base, name.lstrip("/"))):
                    if is_file(path):
                        found.append((path, line.start() + string.start()))
    return found


def reach(root, pool, base):
    """The files of one target, each with its module's path, which ends in `::`, and
    whether the whole of it is test code: the root, and every file it reaches.

    `mod name;` reaches `name.rs` or `name/mod.rs` in the file's own directory, or the
    file a `#[path = "..."]` among its attributes names. A file's own directory is
    `<file>/` beside it; for a root, a `mod.rs` and a file that a `#[path]` named it
    is the directory the file is in; for an included file it is the including file's.
    When neither file is there, as for a `mod name;` inside a `mod outer { }`, it
    reaches every file of that name in `pool`, below the file's own directory first.
    A string that names a file reaches it (`included`). A file is test code when its
    `mod` stands under a `cfg` that names `test`, or in the test code of the file
    that declares it. `base` is the package's directory."""
    found = {}
    waiting = [(root, "", False, root.parent)]
    while waiting:
        file, module, tests, own = waiting.pop()
        if not is_file(file):
            continue
        if file in found:
            if found[file][1] or not tests:
                continue
            module = found[file][0]
        found[file] = (module, tests)
        text = code_of(file)
        begin = 0 if tests else tests_begin(text)
        if own is None:
            own = file.parent if file.name in ("mod.rs", "lib.rs", "main.rs") else file.parent / file.stem
        named_files = set()
        for declared in MOD.finditer(text):
            name, end = declared.groups()
            if end == "{":
                continue
            attributes = ATTRIBUTES.search(text, max(0, declared.start() - 2000), declared.start()).group(1)
            inside = declared.start() >= begin or names_test(attributes)
            named = NAMED.search(attributes)
            if named:
                there = [beside(file.parent, named.group(1))]
                named_files.add(there[0])
                waiting.append((there[0], f"{module}{name}::", inside, there[0].parent))
                continue
            there = [path for path in (own / f"{name}.rs", own / name / "mod.rs") if is_file(path)]
            if not there:
                same = [path for path in pool
                        if path.stem == name or (path.name == "mod.rs" and path.parent.name == name)]
                there = [path for path in same if path.is_relative_to(own)] or same
            waiting += [(path, f"{module}{name}::", inside, None) for path in there]
        for path, at in included(text, file.parent, base):
            if path != file and path not in named_files:
                waiting.append((path, module, at >= begin, own))
    return found


def sources(package, target):
    """A test program's files: its own, and every file under the package's `tests/`
    or beside it that it reaches."""
    tests = package.directory / "tests"
    roots = set(package.tests.values())
    pool = [path for path in sorted(tests.rglob("*.rs")) if path not in roots and is_file(path)] \
        if tests.is_dir() else []
    return sorted(reach(package.tests[target], pool, package.directory))


def module_of(src, path):
    """A file's module path under `src/`, ending in `::`: `module/tests.rs` is
    `module::tests::`, and `lib.rs` is the crate's root, the empty path."""
    parts = list(path.relative_to(src).with_suffix("").parts)
    if parts and parts[-1] in ("mod", "lib", "main"):
        parts.pop()
    return "".join(f"{part}::" for part in parts)


class UnitTests:
    """A file of a library or of a binary whose test code calls the rule's function:
    its module's path, the test code, and whether that is the whole file."""

    def __init__(self, path, module, code, whole):
        self.path, self.module, self.code, self.whole = path, module, code, whole

    def covered_by(self, name):
        """Whether a name of the list leaves this file's tests out of the light
        tests. A module's path that the file is in does. So does the path of the
        file's one tests' module, one segment below the file's own: when the file's
        test code begins with that `mod`, and it is the only `mod name { }` there."""
        if not name.endswith("::"):
            return False
        if self.module.startswith(name):
            return True
        return name == self.tests_module()

    def tests_module(self):
        """The path of the file's tests' module when its test code is one `mod name
        { }` and nothing this can see beside it; `None` otherwise."""
        if self.whole:
            return None
        first = re.match(FIRST_MOD, self.code)
        inline = set(re.findall(r"\bmod\s+(\w+)\s*\{", self.code))
        if first is None or inline != {first.group(1)}:
            return None
        return f"{self.module}{first.group(1)}::"

    def to_list(self):
        """The name to give the list for this file's tests, or `None` when only the
        whole library's line would cover them."""
        return self.tests_module() or self.module or None


def unit_tests(package):
    """The files of a package's library, and of its binaries, whose test code calls
    the rule's function. A file that both reach is in both. A file under `src/` that
    neither reaches is the library's, or the binaries' in a package with no library."""
    src = package.directory / "src"
    pool = [path for path in sorted(src.rglob("*.rs")) if is_file(path)] if src.is_dir() else []
    lib = reach(package.lib, pool, package.directory) if package.lib is not None else {}
    bins = {}
    for root in package.bins:
        for path, placed_at in reach(root, pool, package.directory).items():
            if path not in bins or placed_at[1]:
                bins[path] = placed_at
    for path in pool:
        if path not in lib and path not in bins:
            (lib if package.lib is not None else bins)[path] = (module_of(src, path), False)

    def calling(files):
        found = []
        for path, (module, tests) in sorted(files.items()):
            text = code_of(path)
            whole = tests or path.name == "tests.rs" or (path.name == "mod.rs" and path.parent.name == "tests")
            code = text if whole else text[tests_begin(text):]
            if STARTS_A_MEMBER in code:
                found.append(UnitTests(path, module, code, whole))
        return found

    return calling(lib), calling(bins)


def names_missing(package, heavy):
    """The names of a line that its program's source does not hold. A test's name is a
    `fn` of the program; a module's path ends in `::` and is a file under `src/`, or a
    `mod` of one."""
    if heavy.target == "lib":
        texts = None
    else:
        texts = "\n".join(code_of(path) for path in sources(package, heavy.target))
    missing = []
    for name in heavy.names:
        segments = [segment for segment in name.split("::") if segment]
        if not segments:
            missing.append(name)
        elif texts is not None:
            if not re.search(rf"\bfn {re.escape(segments[-1])}\(", texts):
                missing.append(name)
        elif not in_library(package.directory / "src", package.lib, segments, name.endswith("::")):
            missing.append(name)
    return missing


def in_library(src, root, segments, module):
    """Whether a library's source holds the path: the longest run of its first segments
    that is a file, `a/b.rs` or `a/b/mod.rs`, or the library's root when none is, and
    every segment after it a `mod` of that file, the last a `fn` when the path names a
    test."""
    files = [(path, cut) for cut in range(len(segments), 0, -1)
             for path in (src.joinpath(*segments[:cut]).with_suffix(".rs"), src.joinpath(*segments[:cut], "mod.rs"))]
    for path, cut in files + [(root, 0)]:
        if not is_file(path):
            continue
        text = code_of(path)
        rest = segments[cut:]
        mods = rest if module else rest[:-1]
        return all(re.search(rf"\bmod {re.escape(segment)}\b", text) for segment in mods) and \
            (module or not rest or re.search(rf"\bfn {re.escape(rest[-1])}\(", text) is not None)
    return False


def check(packages, listed):
    """Every finding of the list against the tree, as messages. None is a pass."""
    found = placed(packages, listed)
    findings = []
    for package in packages:
        for (name, target), heavy in found.items():
            if name == package.name:
                for missing in names_missing(package, heavy):
                    findings.append(
                        f"{LIST}:{heavy.line}: `{missing}` is not in the source of `{name} {target}`: no test and "
                        f"no module of that name. A test that was renamed is renamed here too, or it runs with the "
                        f"light tests")

        def shown(path):
            return path.relative_to(ROOT) if path.is_relative_to(ROOT) else path

        if package.name == HARNESS:
            # `cargo test -p cavalry-bench` is a light command, and the list takes no
            # line of the harness's.
            of_library, of_binaries = unit_tests(package)
            calling = [tests.path for tests in of_library + of_binaries]
            for target in sorted(package.tests):
                calling += [path for path in sources(package, target) if STARTS_A_MEMBER in code_of(path)]
            for path in sorted(set(calling)):
                findings.append(
                    f"{shown(path)}: a test of the bench harness calls `{STARTS_A_MEMBER}`. The harness's own "
                    f"tests run with the light tests, as `cargo test -p {HARNESS}`, and {LIST} takes no line of "
                    f"the harness's: move the test to a test program of another package and list that (ADR 0183)")
            continue

        for target in sorted(package.tests):
            heavy = found.get((package.name, target))
            files = sources(package, target)
            if heavy is not None and heavy.names and not any("#[test]" in code_of(path) for path in files):
                findings.append(
                    f"{LIST}:{heavy.line}: `{package.name} {target}` has no `#[test]`: it is a program with a "
                    f"`main` of its own, which takes no `--skip`, so the names after it leave nothing out. "
                    f"List the program whole")
            if heavy is not None and heavy.whole():
                continue
            for path in files:
                if STARTS_A_MEMBER in code_of(path):
                    findings.append(
                        f"{shown(path)}: calls `{STARTS_A_MEMBER}`, so the test program `{package.name} {target}` "
                        f"starts a cluster member on a driver and is a heavy test: give {LIST} the line "
                        f"`{package.name} {target}` with no name after it. A program of which only some tests "
                        f"make the call is divided into two files (ADR 0183)")
                    break
        heavy = found.get((package.name, "lib"))
        of_library, of_binaries = unit_tests(package)
        for tests in of_library:
            if heavy is not None and (heavy.whole() or any(tests.covered_by(name) for name in heavy.names)):
                continue
            name = tests.to_list()
            cure = f"add `{name}` to the line `{package.name} lib` of {LIST}, or add that line" if name else \
                f"move them to a file of their own, `tests.rs`, and add `tests::` to the line `{package.name} lib` " \
                f"of {LIST}"
            findings.append(
                f"{shown(tests.path)}: its unit tests call `{STARTS_A_MEMBER}`, so they start a cluster member on "
                f"a driver and are heavy tests: {cure}. A module's path, which ends in `::`, covers a file; one "
                f"test's name does not, and neither does a path below the file's tests' module (ADR 0183)")
        for tests in of_binaries:
            findings.append(
                f"{shown(tests.path)}: a binary's unit tests call `{STARTS_A_MEMBER}`. {LIST} cannot list a "
                f"binary's unit tests, so they would run with the light tests: move the test to a test "
                f"program under tests/ and list that (ADR 0183)")
    return findings


def metadata():
    result = subprocess.run(["cargo", "metadata", "--no-deps", "--format-version", "1"], cwd=ROOT,
                            capture_output=True, text=True, check=False)
    if result.returncode != 0:
        raise Fail(f"test-light: cargo metadata failed: {result.stderr.strip()}")
    return json.loads(result.stdout)


def main(argv):
    if len(argv) > 1 or (argv and argv[0] not in ("--print", "--check")):
        sys.exit(__doc__)
    try:
        packages = read_packages(metadata())
        listed = read_heavy((ROOT / LIST).read_text(encoding="utf-8"))
        if argv == ["--check"]:
            findings = check(packages, listed)
            if findings:
                for finding in findings:
                    print(f"test-light: {finding}", file=sys.stderr)
                return 1
            whole = sum(1 for heavy in listed if heavy.whole())
            print(f"test-light: {LIST} lists {len(listed)} test programs, {whole} of them whole, and every test "
                  f"program that calls {STARTS_A_MEMBER} is among them")
            return 0
        run = commands(packages, listed)
    except Fail as fail:
        print(f"test-light: {fail}" if not str(fail).startswith("test-light") else str(fail), file=sys.stderr)
        return 1
    for command in run:
        print(" ".join(command), flush=True)
        if argv == ["--print"]:
            continue
        code = subprocess.run(command, cwd=ROOT, check=False).returncode
        if code != 0:
            return code
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
