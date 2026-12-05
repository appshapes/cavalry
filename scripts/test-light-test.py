#!/usr/bin/env python3
"""Tests of test-light.py (ADR 0183; work item 553): the list of the heavy tests as it
is read, the cargo commands that run every other test, and the check of the list
against a tree, each on a made-up workspace in a temporary directory. Then the
repository's own list against the repository: it passes the check, and every test
program of the workspace is either among the light commands or listed whole, so that
none is run by neither `just test-light` nor the heavy list's reader.

The last two read `cargo metadata --no-deps`, which resolves nothing and asks the
network for nothing. Standard library only; `just test-scripts` runs it.

    python3 scripts/test-light-test.py
"""
import importlib.util
import sys
import tempfile
import unittest
from pathlib import Path

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("test_light", HERE / "test-light.py")
test_light = importlib.util.module_from_spec(spec)
spec.loader.exec_module(test_light)

MEMBER = "    let module = ConsensusModule::start(&dir, &log, members, 0).unwrap();\n"


class Workspace:
    """A made-up workspace: three packages and the bench harness, as `cargo metadata`
    describes them, with their source files written under a temporary directory."""

    def __init__(self, root):
        self.root = Path(root)
        self.packages = []

    def package(self, name, lib=None, bins=False, tests=None, files=None):
        directory = self.root / "crates" / name
        targets = []
        if lib is not None:
            self.write(directory / "src" / "lib.rs", lib)
            targets.append({"name": name.replace("-", "_"), "kind": ["lib"], "test": True,
                            "src_path": str(directory / "src" / "lib.rs")})
        if bins:
            self.write(directory / "src" / "main.rs", "fn main() {}\n")
            targets.append({"name": name, "kind": ["bin"], "test": True,
                            "src_path": str(directory / "src" / "main.rs")})
        for test, text in (tests or {}).items():
            self.write(directory / "tests" / f"{test}.rs", text)
            targets.append({"name": test, "kind": ["test"], "test": True,
                            "src_path": str(directory / "tests" / f"{test}.rs")})
        for path, text in (files or {}).items():
            self.write(directory / path, text)
        self.packages.append({"name": name, "manifest_path": str(directory / "Cargo.toml"), "targets": targets})
        return self

    @staticmethod
    def write(path, text):
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def read(self):
        return test_light.read_packages({"packages": self.packages})


def made_up(root):
    return (Workspace(root)
            .package("cavalry", lib="", bins=True, tests={
                "cli": "#[test]\nfn usage() {}\n#[test]\nfn three_members_elect() {}\n",
                "feed": "#[test]\nfn shape() {}\n"})
            .package("cavalry-raft", lib="mod module;\n", tests={
                "election": "mod common;\n#[test]\nfn a_vote() {}\n",
                "cluster": "#[test]\nfn commits() {\n" + MEMBER + "}\n"},
                files={"src/module.rs": "#[cfg(test)]\nmod tests;\n",
                       "src/module/tests.rs": "#[test]\nfn starts() {\n" + MEMBER + "}\n",
                       "tests/common/mod.rs": "pub fn core() {}\n"})
            .package("cavalry-control", lib="")
            .package("cavalry-bench", bins=True))


LISTED = """\
# A comment, and a blank line after it.

cavalry-raft lib module::tests::   # the unit tests that start a member
cavalry-raft cluster
cavalry cli three_members_elect
"""


class Read(unittest.TestCase):
    def test_a_line_is_a_package_a_target_and_the_names_after_them(self):
        listed = test_light.read_heavy(LISTED)
        self.assertEqual([(heavy.package, heavy.target, heavy.names, heavy.line) for heavy in listed],
                         [("cavalry-raft", "lib", ["module::tests::"], 3),
                          ("cavalry-raft", "cluster", [], 4),
                          ("cavalry", "cli", ["three_members_elect"], 5)])
        self.assertEqual([heavy.whole() for heavy in listed], [False, True, False])

    def test_a_package_alone_on_a_line_is_refused_with_its_line(self):
        with self.assertRaises(test_light.Fail) as raised:
            test_light.read_heavy("cavalry-raft cluster\ncavalry-raft\n")
        self.assertIn("heavy-tests.txt:2:", str(raised.exception))


class Commands(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.packages = made_up(self.directory.name).read()

    def commands(self, text):
        return [" ".join(command) for command in test_light.commands(self.packages, test_light.read_heavy(text))]

    def test_with_nothing_listed_every_program_of_every_package_runs(self):
        self.assertEqual(self.commands(""), [
            "cargo test -p cavalry --lib --test cli --test feed --bins",
            "cargo test -p cavalry-raft --lib --test cluster --test election",
            "cargo test -p cavalry-control --lib",
            "cargo test --workspace --exclude cavalry-bench --doc",
            "cargo test -p cavalry-bench",
        ])

    def test_a_whole_program_is_left_out_and_a_part_is_skipped_by_name(self):
        self.assertEqual(self.commands(LISTED), [
            "cargo test -p cavalry --lib --test feed --bins",
            "cargo test -p cavalry --test cli -- --skip three_members_elect",
            "cargo test -p cavalry-raft --test election",
            "cargo test -p cavalry-raft --lib -- --skip module::tests::",
            "cargo test -p cavalry-control --lib",
            "cargo test --workspace --exclude cavalry-bench --doc",
            "cargo test -p cavalry-bench",
        ])

    def test_a_package_whose_every_program_is_heavy_has_no_command(self):
        self.assertNotIn("-p cavalry-control", " ".join(self.commands("cavalry-control lib\n")))

    def test_a_package_that_is_not_there_is_refused(self):
        for text in ("cavalry-shm lib\n", "cavalry-bench lib\n"):
            with self.assertRaises(test_light.Fail) as raised:
                self.commands(text)
            self.assertIn("is not a package whose tests `just test` runs", str(raised.exception))

    def test_a_test_program_that_is_not_there_is_refused(self):
        with self.assertRaises(test_light.Fail) as raised:
            self.commands("cavalry-raft snapshot\n")
        self.assertIn("has no test program `snapshot`", str(raised.exception))

    def test_a_library_that_is_not_there_is_refused(self):
        packages = Workspace(self.directory.name + "/other").package("only-tests", tests={"a": ""}).read()
        with self.assertRaises(test_light.Fail) as raised:
            test_light.commands(packages, test_light.read_heavy("only-tests lib\n"))
        self.assertIn("has no library", str(raised.exception))

    def test_a_program_listed_twice_is_refused(self):
        with self.assertRaises(test_light.Fail) as raised:
            self.commands("cavalry cli usage\ncavalry cli three_members_elect\n")
        self.assertIn("is listed twice, here and on line 1", str(raised.exception))


class Check(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.workspace = made_up(self.directory.name)

    def findings(self, text):
        return test_light.check(self.workspace.read(), test_light.read_heavy(text))

    def test_the_made_up_list_passes(self):
        self.assertEqual(self.findings(LISTED), [])

    def test_a_program_that_starts_a_member_and_is_not_listed_is_found(self):
        found = self.findings("cavalry-raft lib module::tests::\ncavalry cli three_members_elect\n")
        self.assertEqual(len(found), 1, found)
        self.assertIn("tests/cluster.rs: calls `ConsensusModule::start`", found[0])
        self.assertIn("give heavy-tests.txt the line `cavalry-raft cluster` with no name after it", found[0])

    def test_a_program_that_starts_a_member_is_not_covered_by_a_line_with_names(self):
        # Nothing here can tell which of a program's tests make the call, so a line
        # that lists some of them by name leaves the program a finding.
        found = self.findings(LISTED.replace("cavalry-raft cluster\n", "cavalry-raft cluster commits\n"))
        self.assertEqual(len(found), 1, found)
        self.assertIn("tests/cluster.rs: calls `ConsensusModule::start`", found[0])
        self.assertIn("divided into two files", found[0])

    def test_unit_tests_in_a_file_of_their_own_that_start_a_member_are_found(self):
        found = self.findings("cavalry-raft cluster\ncavalry cli three_members_elect\n")
        self.assertEqual(len(found), 1, found)
        self.assertIn("src/module/tests.rs: its unit tests call `ConsensusModule::start`", found[0])
        self.assertIn("add `module::tests::` to the line `cavalry-raft lib`", found[0])

    def test_unit_tests_in_another_module_of_a_library_listed_in_part_are_found(self):
        # A line with names covers the modules it names and no other: a new module's
        # tests that start a member do not join the light tests behind it.
        self.workspace.write(self.workspace.root / "crates/cavalry-raft/src/snapshot/tests.rs",
                             "#[test]\nfn takes() {\n" + MEMBER + "}\n")
        found = self.findings(LISTED)
        self.assertEqual(len(found), 1, found)
        self.assertIn("src/snapshot/tests.rs: its unit tests call", found[0])
        self.assertIn("add `snapshot::tests::`", found[0])
        self.assertEqual(self.findings(LISTED.replace("module::tests::", "module::tests:: snapshot::tests::")), [])

    def test_unit_tests_inside_a_file_of_the_library_are_read_after_its_cfg_test(self):
        # The code above `#[cfg(test)]` is the library's own, which may make the call;
        # the code below it is the file's tests.
        timers = self.workspace.root / "crates/cavalry-raft/src/timers.rs"
        self.workspace.write(timers, "pub fn run() {\n" + MEMBER + "}\n#[cfg(test)]\nmod tests {\n    #[test]\n"
                                     "    fn fires() {}\n}\n")
        self.assertEqual(self.findings(LISTED), [])
        self.workspace.write(timers, "pub fn run() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn fires() {\n"
                             + MEMBER + "    }\n}\n")
        found = self.findings(LISTED)
        self.assertEqual(len(found), 1, found)
        self.assertIn("src/timers.rs: its unit tests call", found[0])
        self.assertEqual(self.findings(LISTED.replace("module::tests::", "module::tests:: timers::tests::")), [])

    def test_a_binarys_unit_tests_that_start_a_member_are_found(self):
        main = self.workspace.root / "crates/cavalry/src/main.rs"
        self.workspace.write(main, "fn main() {\n" + MEMBER + "}\n#[cfg(test)]\nmod tests {}\n")
        self.assertEqual(self.findings(LISTED), [])
        self.workspace.write(main, "fn main() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn runs() {\n"
                             + MEMBER + "    }\n}\n")
        found = self.findings(LISTED)
        self.assertEqual(len(found), 1, found)
        self.assertIn("src/main.rs: a binary's unit tests call", found[0])

    def test_names_after_a_program_with_a_main_of_its_own_are_found(self):
        self.workspace.write(self.workspace.root / "crates/cavalry/tests/cli.rs",
                             "fn three_members_elect() {}\nfn main() {\n    three_members_elect();\n}\n")
        found = self.findings(LISTED)
        self.assertEqual(len(found), 1, found)
        self.assertIn("heavy-tests.txt:5: `cavalry cli` has no `#[test]`", found[0])

    def test_a_member_started_in_a_module_the_program_includes_is_found(self):
        self.workspace.write(self.workspace.root / "crates/cavalry-raft/tests/common/mod.rs",
                             "pub fn member() {\n" + MEMBER + "}\n")
        found = self.findings(LISTED)
        self.assertEqual(len(found), 1, found)
        self.assertIn("tests/common/mod.rs: calls `ConsensusModule::start`", found[0])
        self.assertIn("`cavalry-raft election`", found[0])

    def test_a_member_started_in_a_module_of_a_module_or_at_a_named_path_is_found(self):
        root = self.workspace.root / "crates/cavalry-raft/tests"
        self.workspace.write(root / "common/mod.rs", "pub(crate) mod process;\npub fn core() {}\n")
        self.workspace.write(root / "common/process.rs", "pub fn member() {\n" + MEMBER + "}\n")
        found = self.findings(LISTED)
        self.assertEqual(len(found), 1, found)
        self.assertIn("tests/common/process.rs: calls `ConsensusModule::start`", found[0])
        self.workspace.write(root / "common/mod.rs", "pub fn core() {}\n")
        self.workspace.write(root / "election.rs",
                             "#[path = \"shared/members.rs\"]\nmod members;\n#[test]\nfn a_vote() {}\n")
        self.workspace.write(root / "shared/members.rs", "pub fn member() {\n" + MEMBER + "}\n")
        found = self.findings(LISTED)
        self.assertEqual(len(found), 1, found)
        self.assertIn("tests/shared/members.rs: calls `ConsensusModule::start`", found[0])

    def test_a_comment_that_names_the_start_makes_no_program_heavy(self):
        self.workspace.write(self.workspace.root / "crates/cavalry/tests/feed.rs",
                             "// Not a member: no ConsensusModule::start here.\n#[test]\nfn shape() {}\n")
        self.assertEqual(self.findings(LISTED), [])

    def test_a_test_name_that_is_not_in_the_program_is_found(self):
        found = self.findings(LISTED.replace("three_members_elect", "three_members_elect a_test_renamed_since"))
        self.assertEqual(len(found), 1, found)
        self.assertIn("heavy-tests.txt:5: `a_test_renamed_since` is not in the source of `cavalry cli`", found[0])

    def test_a_module_path_that_is_not_in_the_library_is_found(self):
        for path in ("module::gone::", "nowhere::tests::", "module::tests::no_such_test"):
            found = self.findings(LISTED.replace("module::tests::", path))
            self.assertIn(f"`{path}` is not in the source of `cavalry-raft lib`", found[0])
            # A path that names another module also leaves the tests that start a
            # member unlisted, which is a second finding; a test's name that is not
            # there is in the right module, and is the one finding.
            self.assertEqual(len(found), 1 if path.startswith("module::tests::") else 2, (path, found))

    def test_a_unit_test_named_by_its_whole_path_is_in_the_library(self):
        self.assertEqual(self.findings(LISTED.replace("module::tests::", "module::tests::starts")), [])


class Repository(unittest.TestCase):
    """The repository's own list, against the repository."""

    @classmethod
    def setUpClass(cls):
        cls.packages = test_light.read_packages(test_light.metadata())
        cls.listed = test_light.read_heavy((test_light.ROOT / test_light.LIST).read_text(encoding="utf-8"))

    def test_the_list_passes_the_check(self):
        self.assertEqual(test_light.check(self.packages, self.listed), [])

    def test_every_test_program_is_among_the_light_commands_or_listed_whole(self):
        commands = test_light.commands(self.packages, self.listed)
        whole = {(heavy.package, heavy.target) for heavy in self.listed if heavy.whole()}
        for package in self.packages:
            if package.name == test_light.HARNESS:
                continue
            of_package = [command for command in commands if command[:4] == ["cargo", "test", "-p", package.name]]
            targets = [("lib", "--lib")] if package.lib is not None else []
            targets += [(name, name) for name in package.tests]
            for target, word in targets:
                run = sum(1 for command in of_package if word in command[4:command.index("--") if "--" in command else None])
                self.assertEqual(run, 0 if (package.name, target) in whole else 1,
                                 f"{package.name} {target} is in {run} light commands")

    def test_the_harness_and_the_documentation_tests_follow_as_in_just_test(self):
        commands = [" ".join(command) for command in test_light.commands(self.packages, self.listed)]
        self.assertEqual(commands[-2:], ["cargo test --workspace --exclude cavalry-bench --doc",
                                         "cargo test -p cavalry-bench"])


if __name__ == "__main__":
    unittest.main()
