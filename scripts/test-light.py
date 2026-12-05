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

- A test program under `tests/` that calls it, in its own file or in a module of the
  tests' that it includes, however deep, is listed whole. A line with names does not
  cover it: nothing here can tell which of its tests make the call.
- A library's unit tests that call it are in a module the list names: the file's own
  path under `src/` is the module's, and the test code of a file is the whole of a
  `tests.rs` and, in any other file, what follows its first `#[cfg(test)]`.
- A binary's unit tests that call it are a finding: `--bins` cannot be listed, so
  such a test belongs in a test program.

What it cannot see is the author's to list: a test that starts members as processes
of the `cavalry` binary, as two of `cavalry`'s `cli` tests do; a call through a helper
of a library or under another name; and a documentation test.

Python 3.9 standard library (ADR 0003). `cargo metadata` is the only command it runs
besides the tests.
"""

import json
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


MODULE = re.compile(r'''^[ \t]*(?:\#\[path\s*=\s*"([^"]+)"\]\s*)?(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;''', re.M)


def sources(path):
    """A test program's source: its file, and every module of the tests' own that it
    includes with `mod name;`, and that those include: `name.rs` or `name/mod.rs`
    beside the file, under `<file>/` for a file that is not a `mod.rs`, or the file a
    `#[path = "..."]` names."""
    files, waiting = [], [path]
    while waiting:
        file = waiting.pop()
        if file in files or not file.is_file():
            continue
        files.append(file)
        own = file.parent if file.name in ("mod.rs", "lib.rs", "main.rs") or file == path else file.parent / file.stem
        for named, name in MODULE.findall(code_of(file)):
            if named:
                waiting.append((file.parent / named).resolve())
            else:
                waiting += [own / f"{name}.rs", own / name / "mod.rs"]
    return files


def test_code(path):
    """The test code of a file under a package's `src/`: the whole of a `tests.rs`,
    and in any other file what follows its first `#[cfg(test)]`."""
    text = code_of(path)
    if path.name == "tests.rs":
        return text
    return text.partition("#[cfg(test)]")[2]


def module_of(src, path):
    """A file's module path under `src/`, ending in `::`: `module/tests.rs` is
    `module::tests::`, and `lib.rs` is the crate's root, the empty path."""
    parts = list(path.relative_to(src).with_suffix("").parts)
    if parts and parts[-1] in ("mod", "lib", "main"):
        parts.pop()
    return "".join(f"{part}::" for part in parts)


def unit_test_files(package):
    """The files under a package's `src/` whose test code calls the rule's function,
    apart from its binaries' own files."""
    src = package.directory / "src"
    return [path for path in sorted(src.rglob("*.rs"))
            if path not in package.bins and STARTS_A_MEMBER in test_code(path)]


def names_missing(package, heavy):
    """The names of a line that its program's source does not hold. A test's name is a
    `fn` of the program; a module's path ends in `::` and is a file under `src/`, or a
    `mod` of one."""
    if heavy.target == "lib":
        texts = None
    else:
        texts = "\n".join(code_of(path) for path in sources(package.tests[heavy.target]))
    missing = []
    for name in heavy.names:
        segments = [segment for segment in name.split("::") if segment]
        if not segments:
            missing.append(name)
        elif texts is not None:
            if not re.search(rf"\bfn {re.escape(segments[-1])}\(", texts):
                missing.append(name)
        elif not in_library(package.directory / "src", segments, name.endswith("::")):
            missing.append(name)
    return missing


def in_library(src, segments, module):
    """Whether a library's source holds the path: the longest run of its first segments
    that is a file, `a/b.rs` or `a/b/mod.rs`, and every segment after it a `mod` of
    that file, the last a `fn` when the path names a test."""
    for cut in range(len(segments), 0, -1):
        for path in (src.joinpath(*segments[:cut]).with_suffix(".rs"), src.joinpath(*segments[:cut], "mod.rs")):
            if not path.is_file():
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
        if package.name == HARNESS:
            continue

        def shown(path):
            return path.relative_to(ROOT) if path.is_relative_to(ROOT) else path

        for target, start in sorted(package.tests.items()):
            heavy = found.get((package.name, target))
            files = sources(start)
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
        src = package.directory / "src"
        for path in unit_test_files(package) if package.lib is not None else []:
            module = module_of(src, path)
            if heavy is not None and (heavy.whole() or any(
                    name.startswith(module) or (name.endswith("::") and module.startswith(name))
                    for name in heavy.names)):
                continue
            findings.append(
                f"{shown(path)}: its unit tests call `{STARTS_A_MEMBER}`, so they start a cluster member on a "
                f"driver and are heavy tests: add `{module or 'the tests\' module, as tests::'}` to the line "
                f"`{package.name} lib` of {LIST}, or add that line (ADR 0183)")
        for path in package.bins:
            if STARTS_A_MEMBER in test_code(path):
                findings.append(
                    f"{shown(path)}: a binary's unit tests call `{STARTS_A_MEMBER}`. {LIST} cannot list a "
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
