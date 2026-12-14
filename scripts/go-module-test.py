#!/usr/bin/env python3
"""Tests of scripts/go-module.py, the Go module's release commit (work item 486; ADR 0193):
its checks of a library's bytes, the commit it makes on this repository's HEAD with
made-up libraries, and its refusals. They build nothing and run no Go: `just package`
runs the whole trial. The commits made here are left unreferenced in the object store,
as the trial's are, and no ref moves. `just test-scripts` runs them. Python 3.9 standard
library only (ADR 0003)."""

import contextlib
import importlib.util
import io
import os
import subprocess
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("go_module", os.path.join(HERE, "go-module.py"))
go = importlib.util.module_from_spec(spec)
spec.loader.exec_module(go)
generate_go = go.module("generate_go", "clients", "generate_go.py")

LIBRARY = b"!<arch>\n" + b"x" * 1000


def git(*arguments):
    return subprocess.run(["git"] + list(arguments), cwd=go.ROOT, check=True, capture_output=True,
                          text=True).stdout.strip()


def refused(test, call, *said):
    """Runs `call`, which must stop the script, and checks what it printed."""
    out = io.StringIO()
    with contextlib.redirect_stderr(out), test.assertRaises(SystemExit) as stopped:
        call()
    test.assertEqual(stopped.exception.code, 1)
    for part in said:
        test.assertIn(part, out.getvalue())
    return out.getvalue()


def libraries(directory, *names, data=LIBRARY):
    for name in names:
        os.makedirs(os.path.join(directory, name))
        with open(os.path.join(directory, name, go.LIBRARY), "wb") as f:
            f.write(data)


class Library(unittest.TestCase):
    def test_a_small_archive_passes(self):
        self.assertEqual(go.is_library(LIBRARY), [])

    def test_a_file_that_is_not_an_archive_is_named(self):
        self.assertIn("not an ar archive", go.is_library(b"\x7fELF" + b"x" * 100)[0])

    def test_a_library_over_the_bound_is_refused(self):
        found = go.is_library(b"!<arch>\n" + b"x" * go.MOST_BYTES)
        self.assertEqual(len(found), 1)
        self.assertIn(f"over the bound of {go.MOST_BYTES}", found[0])

    def test_a_library_that_holds_llvm_bitcode_is_refused(self):
        found = go.is_library(LIBRARY + b"\0.llvmbc\0")
        self.assertEqual(len(found), 1)
        self.assertIn("LLVM bitcode", found[0])

    def test_a_library_as_cargo_builds_it_is_over_the_bound(self):
        # 19,879,432 bytes for darwin/arm64 with its debug information (work item 486).
        self.assertLess(go.MOST_BYTES, 19_879_432)

    def test_text_is_utf_8_with_no_nul(self):
        self.assertTrue(go.is_text(b"# clients/go/lib\n"))
        self.assertFalse(go.is_text(LIBRARY + b"\0"))
        self.assertFalse(go.is_text(b"\xff\xfe"))


class Platforms(unittest.TestCase):
    def test_the_script_and_the_generator_name_the_same_platforms(self):
        self.assertEqual(tuple(go.PLATFORMS), generate_go.PLATFORMS)

    def test_masters_guard_for_each_platform_stops_a_build_and_names_the_readme(self):
        for name in go.PLATFORMS:
            with open(os.path.join(go.ROOT, go.CLIENT, f"library_{name}.h"), encoding="utf-8") as f:
                text = f.read()
            self.assertIn("#error", text)
            self.assertIn(f"holds no Cavalry library for {name.replace('_', '/')}", text)
            self.assertIn("-tags cavalry_checkout", text)
            self.assertIn("clients/go/README.md#the-module", text)

    def test_the_readme_has_the_line_the_check_compares(self):
        self.assertTrue(go.readme_line().startswith("1000 messages over cavalry:ipc"))


class Commit(unittest.TestCase):
    def setUp(self):
        self.work = tempfile.TemporaryDirectory(prefix="cavalry-go-module-test-")
        self.directory = self.work.name
        self.head = git("rev-parse", "HEAD")
        self.refs = git("for-each-ref", "--format=%(objectname) %(refname)")

    def tearDown(self):
        self.assertEqual(git("for-each-ref", "--format=%(objectname) %(refname)"), self.refs, "a ref moved")
        self.work.cleanup()

    def made(self, partial):
        with contextlib.redirect_stdout(io.StringIO()):
            return go.commit("HEAD", self.directory, partial=partial)

    def test_the_commit_has_head_as_its_one_parent_and_changes_clients_go_alone(self):
        libraries(self.directory, *go.PLATFORMS)
        made = self.made(partial=False)
        self.assertEqual(git("rev-list", "--parents", "-n", "1", made).split(), [made, self.head])
        changed = sorted(git("diff-tree", "-r", "--name-only", self.head, made).splitlines())
        expected = sorted([f"{go.CLIENT}/lib/{n}/{go.LIBRARY}" for n in go.PLATFORMS]
                          + [f"{go.CLIENT}/library_{n}.h" for n in go.PLATFORMS])
        self.assertEqual(changed, expected)
        for name in go.PLATFORMS:
            blob = subprocess.run(["git", "show", f"{made}:{go.CLIENT}/lib/{name}/{go.LIBRARY}"], cwd=go.ROOT,
                                  check=True, capture_output=True).stdout
            self.assertEqual(blob, LIBRARY)
            header = git("show", f"{made}:{go.CLIENT}/library_{name}.h")
            self.assertNotIn("#error", header)
            self.assertIn(go.sha256(LIBRARY), header)
            self.assertIn(self.head, header)

    def test_the_message_names_the_release_and_each_files_sha_256(self):
        libraries(self.directory, *go.PLATFORMS)
        made = self.made(partial=False)
        message = git("show", "--no-patch", "--format=%B", made)
        self.assertIn(f"Built from commit {self.head}", message)
        self.assertIn(go.tag_name(), message)
        for name in go.PLATFORMS:
            self.assertIn(f"{go.CLIENT}/lib/{name}/{go.LIBRARY}: {len(LIBRARY)} bytes, SHA-256 {go.sha256(LIBRARY)}",
                          message)
        self.assertNotIn("trial", message)

    def test_a_partial_commit_says_it_is_a_trials(self):
        libraries(self.directory, "darwin_arm64")
        made = self.made(partial=True)
        self.assertIn("A trial's commit", git("show", "--no-patch", "--format=%B", made))
        self.assertEqual(git("diff-tree", "-r", "--name-only", self.head, made).splitlines(),
                         [f"{go.CLIENT}/lib/darwin_arm64/{go.LIBRARY}", f"{go.CLIENT}/library_darwin_arm64.h"])

    def test_a_release_without_every_platform_is_refused(self):
        libraries(self.directory, "darwin_arm64")
        refused(self, lambda: self.made(partial=False), "linux_amd64", "is not there")

    def test_no_library_at_all_is_refused_even_for_a_trial(self):
        refused(self, lambda: self.made(partial=True), "holds no library")

    def test_a_library_over_the_bound_is_refused(self):
        libraries(self.directory, *go.PLATFORMS, data=b"!<arch>\n" + b"x" * go.MOST_BYTES)
        refused(self, lambda: self.made(partial=False), "over the bound")

    def test_a_release_commit_is_not_made_on_a_release_commit(self):
        libraries(self.directory, *go.PLATFORMS)
        made = self.made(partial=False)
        with contextlib.redirect_stdout(io.StringIO()):
            refused(self, lambda: go.commit(made, self.directory), "is not master's guard")


class Usage(unittest.TestCase):
    def test_wrong_arguments_print_the_usage(self):
        for argv in ([], ["library"], ["commit", "HEAD"], ["commit", "HEAD", "d", "--all"], ["check", "x", "y"],
                     ["push", "x"], ["lint", "x"], ["nothing"]):
            refused(self, lambda: go.main(argv), "usage: go-module.py")

    def test_the_tag_is_the_modules_version_under_its_directory(self):
        self.assertRegex(go.tag_name(), r"^clients/go/v\d+\.\d+\.\d+$")


if __name__ == "__main__":
    unittest.main()
