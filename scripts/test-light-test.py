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
            # Each also leaves the tests that start a member unlisted, which is a
            # second finding.
            self.assertEqual(len(found), 2, (path, found))

    def test_one_tests_name_is_in_the_library_and_does_not_cover_its_file(self):
        # The name is there, so it is no finding of its own. Nothing here can tell
        # which test of the file makes the call, so the file stays a finding until a
        # module's path names it.
        found = self.findings(LISTED.replace("module::tests::", "module::tests::starts"))
        self.assertEqual(len(found), 1, found)
        self.assertIn("src/module/tests.rs: its unit tests call", found[0])
        self.assertIn("one test's name does not", found[0])
        self.assertEqual(self.findings(LISTED.replace("module::tests::", "module::")), [])

    # The ways a second read found past the check (work item 553), one test each.

    def raft(self, path, text):
        self.workspace.write(self.workspace.root / "crates/cavalry-raft" / path, text)

    def one(self, text, holds):
        found = self.findings(text)
        self.assertEqual(len(found), 1, found)
        self.assertIn(holds, found[0])
        return found[0]

    def test_unit_tests_in_a_file_declared_under_cfg_test_are_test_code_whole(self):
        # No `#[cfg(test)]` is in the file itself: its `mod` stands under one.
        self.raft("src/module.rs", "#[cfg(test)]\nmod tests;\n#[cfg(test)]\nmod checks;\n")
        self.raft("src/module/checks.rs", "#[test]\nfn holds() {\n" + MEMBER + "}\n")
        self.one(LISTED, "src/module/checks.rs: its unit tests call")
        self.assertEqual(self.findings(LISTED.replace("module::tests::", "module::tests:: module::checks::")), [])
        self.raft("src/module/checks.rs", "#[test]\nfn holds() {}\n")
        self.raft("src/lib.rs", "mod module;\n#[cfg(test)]\nmod tests;\n")
        self.raft("src/tests/mod.rs", "#[test]\nfn all() {\n" + MEMBER + "}\n")
        self.one(LISTED, "src/tests/mod.rs: its unit tests call")

    def test_a_cfg_that_names_test_among_other_things_begins_the_test_code(self):
        self.raft("src/timers.rs", "pub fn run() {}\n#[cfg(all(test, unix))]\nmod tests {\n    #[test]\n"
                                   "    fn fires() {\n" + MEMBER + "    }\n}\n")
        self.one(LISTED, "src/timers.rs: its unit tests call")
        # `not(test)` names the library's own code.
        self.raft("src/timers.rs", "#[cfg(not(test))]\npub fn run() {\n" + MEMBER + "}\n")
        self.assertEqual(self.findings(LISTED), [])

    def test_a_module_declared_inside_a_module_of_a_test_program_is_found(self):
        self.raft("tests/election.rs", "mod outer {\n    mod inner;\n}\n#[test]\nfn a_vote() {}\n")
        self.raft("tests/outer/inner.rs", "pub fn member() {\n" + MEMBER + "}\n")
        self.one(LISTED, "tests/outer/inner.rs: calls `ConsensusModule::start`")

    def test_a_file_a_test_program_includes_by_name_is_found(self):
        self.raft("tests/election.rs", "include!(\"members.rs\");\n#[test]\nfn a_vote() {}\n")
        self.raft("tests/members.rs", "pub fn member() {\n" + MEMBER + "}\n")
        self.one(LISTED, "tests/members.rs: calls `ConsensusModule::start`")

    def test_a_named_path_with_another_attribute_after_it_is_found(self):
        self.raft("tests/election.rs", "#[path = \"shared/members.rs\"]\n#[allow(dead_code)]\nmod members;\n"
                                       "#[test]\nfn a_vote() {}\n")
        self.raft("tests/shared/members.rs", "pub fn member() {\n" + MEMBER + "}\n")
        self.one(LISTED, "tests/shared/members.rs: calls `ConsensusModule::start`")

    def test_a_path_below_a_files_module_covers_it_only_when_its_tests_are_that_one_module(self):
        tests = "#[cfg(test)]\nmod tests {\n    #[test]\n    fn fires() {}\n}\n"
        more = "#[cfg(test)]\nmod more {\n    #[test]\n    fn starts() {\n" + MEMBER + "    }\n}\n"
        self.raft("src/timers.rs", "pub fn run() {}\n" + tests + more)
        listed = LISTED.replace("module::tests::", "module::tests:: timers::tests::")
        self.one(listed, "src/timers.rs: its unit tests call")
        self.assertEqual(self.findings(listed.replace("timers::tests::", "timers::")), [])

    def test_a_module_of_a_binary_is_the_binarys(self):
        # In a package with no library, and beside a library that does not hold it.
        root = self.workspace.root / "crates"
        self.workspace.package("cavalry-tool", bins=True)
        self.workspace.write(root / "cavalry-tool/src/main.rs", "mod run;\nfn main() {}\n")
        self.workspace.write(root / "cavalry-tool/src/run.rs",
                             "#[cfg(test)]\nmod tests {\n    #[test]\n    fn runs() {\n" + MEMBER + "    }\n}\n")
        self.one(LISTED, "cavalry-tool/src/run.rs: a binary's unit tests call")
        self.workspace.write(root / "cavalry-tool/src/run.rs", "")
        self.workspace.write(root / "cavalry/src/main.rs", "mod run;\nfn main() {}\n")
        self.workspace.write(root / "cavalry/src/run.rs",
                             "#[cfg(test)]\nmod tests {\n    #[test]\n    fn runs() {\n" + MEMBER + "    }\n}\n")
        self.one(LISTED, "cavalry/src/run.rs: a binary's unit tests call")
        # A name on the library's line does not reach it: `--bins` takes no `--skip`.
        found = self.findings(LISTED + "cavalry lib run::\n")
        self.assertTrue(any("cavalry/src/run.rs: a binary's unit tests call" in finding for finding in found), found)

    def test_a_file_that_a_library_and_a_binary_both_hold_is_held_to_both_rules(self):
        root = self.workspace.root / "crates/cavalry"
        self.workspace.write(root / "src/lib.rs", "mod run;\n")
        self.workspace.write(root / "src/main.rs", "mod run;\nfn main() {}\n")
        self.workspace.write(root / "src/run.rs",
                             "#[cfg(test)]\nmod tests {\n    #[test]\n    fn runs() {\n" + MEMBER + "    }\n}\n")
        found = self.findings(LISTED)
        self.assertEqual(len(found), 2, found)
        self.assertIn("src/run.rs: its unit tests call", found[0])
        self.assertIn("src/run.rs: a binary's unit tests call", found[1])

    # The ways a third read found (work item 553).

    def test_a_test_under_no_cfg_test_is_test_code(self):
        self.raft("src/timers.rs", "pub fn run() {}\n#[test]\nfn fires() {\n" + MEMBER + "}\n")
        self.one(LISTED, "src/timers.rs: its unit tests call")
        self.raft("src/timers.rs", "#![cfg(test)]\nuse super::*;\nfn fires() {\n" + MEMBER + "}\n")
        self.one(LISTED, "src/timers.rs: its unit tests call")
        # The library's own code above the first test is still the library's.
        self.raft("src/timers.rs", "pub fn run() {\n" + MEMBER + "}\n#[test]\nfn fires() {}\n")
        self.assertEqual(self.findings(LISTED), [])

    def test_a_path_below_a_files_tests_module_does_not_cover_the_file(self):
        self.raft("src/timers.rs", "pub fn run() {}\n#[cfg(test)]\nmod tests {\n    mod deep {\n        #[test]\n"
                                   "        fn fires() {}\n    }\n    mod heavy {\n        #[test]\n"
                                   "        fn starts() {\n" + MEMBER + "        }\n    }\n}\n")
        for name in ("timers::tests::deep::", "timers::tests::"):
            found = self.findings(LISTED.replace("module::tests::", f"module::tests:: {name}"))
            self.assertEqual(len(found), 1, (name, found))
            self.assertIn("add `timers::` to the line", found[0])
        self.assertEqual(self.findings(LISTED.replace("module::tests::", "module::tests:: timers::")), [])

    def test_unit_tests_in_the_librarys_root_are_named_as_its_tests_module(self):
        self.raft("src/lib.rs", "mod module;\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn starts() {\n"
                                + MEMBER + "    }\n}\n")
        found = self.one(LISTED, "src/lib.rs: its unit tests call")
        self.assertIn("add `tests::` to the line", found)
        self.assertEqual(self.findings(LISTED.replace("module::tests::", "module::tests:: tests::")), [])

    def test_a_test_of_the_bench_harness_that_starts_a_member_is_found(self):
        root = self.workspace.root / "crates/cavalry-bench"
        self.workspace.write(root / "src/main.rs", "fn main() {\n" + MEMBER + "}\n")
        self.assertEqual(self.findings(LISTED), [])
        self.workspace.write(root / "src/main.rs", "fn main() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n"
                                                   "    fn rows() {\n" + MEMBER + "    }\n}\n")
        found = self.one(LISTED, "cavalry-bench/src/main.rs: a test of the bench harness calls")
        self.assertIn("takes no line of the harness's", found)

    def test_a_module_of_a_file_at_a_named_path_is_sought_beside_it(self):
        self.raft("tests/election.rs", "#[path = \"../support/cluster.rs\"]\nmod cluster;\n#[test]\n"
                                       "fn a_vote() {}\n")
        self.raft("support/cluster.rs", "mod members;\n")
        self.raft("support/members.rs", "pub fn member() {\n" + MEMBER + "}\n")
        self.one(LISTED, "support/members.rs: calls `ConsensusModule::start`")

    def test_a_file_included_from_the_packages_directory_or_under_another_name_is_found(self):
        self.raft("tests/election.rs", "include!(concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/support/members.rs\"));\n"
                                       "#[test]\nfn a_vote() {}\n")
        self.raft("support/members.rs", "pub fn member() {\n" + MEMBER + "}\n")
        self.one(LISTED, "support/members.rs: calls `ConsensusModule::start`")
        self.raft("support/members.rs", "")
        self.raft("tests/election.rs", "include!(\"members.inc\");\n#[test]\nfn a_vote() {}\n")
        self.raft("tests/members.inc", "pub fn member() {\n" + MEMBER + "}\n")
        self.one(LISTED, "tests/members.inc: calls `ConsensusModule::start`")

    def test_a_string_that_is_no_path_and_a_directory_named_as_a_file_stop_nothing(self):
        self.raft("tests/election.rs", "const LONG: &str = \"" + "a" * 300 + ".rs\";\n#[test]\nfn a_vote() {}\n")
        (self.workspace.root / "crates/cavalry-raft/src/odd.rs").mkdir()
        self.assertEqual(self.findings(LISTED), [])

    def test_the_check_errs_to_a_finding_where_it_cannot_tell(self):
        # A string that names the call counts as the call: the cure is in the source.
        self.workspace.write(self.workspace.root / "crates/cavalry/tests/feed.rs",
                             "#[test]\nfn shape() {\n    assert_eq!(\"ConsensusModule::start\".len(), 22);\n}\n")
        self.one(LISTED, "crates/cavalry/tests/feed.rs: calls `ConsensusModule::start`")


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
