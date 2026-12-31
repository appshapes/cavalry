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

    def test_a_macos_library_that_holds_llvm_bitcode_is_refused_by_section(self):
        # A Mach-O section header names its section and its segment in 16 bytes each.
        for section, header in (("__LLVM,__bitcode", b"__bitcode" + bytes(7) + b"__LLVM" + bytes(10)),
                                ("__LLVM,__cmdline", b"__cmdline" + bytes(7) + b"__LLVM" + bytes(10))):
            with self.subTest(section=section):
                found = go.is_library(LIBRARY + header)
                self.assertEqual(len(found), 1)
                self.assertIn(f"a {section} section", found[0])
                self.assertIn("rust-objcopy", found[0])
        # The word alone, in a string the library holds, is no section.
        self.assertEqual(go.is_library(LIBRARY + b"__bitcode and __LLVM"), [])

    def test_a_library_as_cargo_builds_it_is_over_the_bound(self):
        # 19,884,744 bytes for darwin/arm64 with its debug information, and 25,480,418 for
        # linux/amd64 (work item 486; ADR 0193).
        self.assertLess(go.MOST_BYTES, 19_884_744)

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

    def test_the_check_links_on_linux_as_ubuntus_gcc_does(self):
        # --as-needed, which the floor's gcc does not pass: a link file that names -ldl
        # before the library fails at the floor's glibc then, as on Ubuntu 20.04 (work
        # item 486's review). The caller's own Go and cgo settings are left out.
        saved = {k: os.environ.get(k) for k in ("GOFLAGS", "CGO_LDFLAGS")}
        os.environ.update(GOFLAGS="-tags=cavalry_checkout", CGO_LDFLAGS="-L/elsewhere")
        try:
            linux = go.go_environment("/work", linux=True)
            darwin = go.go_environment("/work", linux=False)
        finally:
            for k, v in saved.items():
                if v is None:
                    os.environ.pop(k)
                else:
                    os.environ[k] = v
        self.assertEqual(go.AS_NEEDED, "-Wl,--as-needed")
        self.assertEqual(linux["CGO_LDFLAGS"], go.AS_NEEDED)
        self.assertNotIn("CGO_LDFLAGS", darwin)
        for env in (linux, darwin):
            self.assertEqual(env["GOFLAGS"], "-mod=mod -modcacherw")
            self.assertEqual(env["GOPROXY"], "file:///work/proxy")
            self.assertEqual(env["CGO_ENABLED"], "1")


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
                          + [f"{go.CLIENT}/library_{n}.h" for n in go.PLATFORMS]
                          + [f"{go.CLIENT}/{go.NOTICES}"])
        self.assertEqual(changed, expected)
        for name in go.PLATFORMS:
            blob = subprocess.run(["git", "show", f"{made}:{go.CLIENT}/lib/{name}/{go.LIBRARY}"], cwd=go.ROOT,
                                  check=True, capture_output=True).stdout
            self.assertEqual(blob, LIBRARY)
            header = git("show", f"{made}:{go.CLIENT}/library_{name}.h")
            self.assertNotIn("#error", header)
            self.assertIn(go.sha256(LIBRARY), header)
            self.assertIn(self.head, header)

    def test_the_commit_carries_the_releases_notices_byte_for_byte(self):
        libraries(self.directory, *go.PLATFORMS)
        made = self.made(partial=False)

        def show(revision, path):
            return subprocess.run(["git", "show", f"{revision}:{path}"], cwd=go.ROOT, check=True,
                                  capture_output=True).stdout
        carried = show(made, f"{go.CLIENT}/{go.NOTICES}")
        self.assertEqual(carried, show(self.head, go.NOTICES))
        self.assertIn(b"THIRD-PARTY NOTICES", carried.upper())
        self.assertIn(go.NOTICES, git("show", "--no-patch", "--format=%B", made))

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
                         [f"{go.CLIENT}/{go.NOTICES}", f"{go.CLIENT}/lib/darwin_arm64/{go.LIBRARY}",
                      f"{go.CLIENT}/library_darwin_arm64.h"])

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


class Release(unittest.TestCase):
    """The refusals of `verify`, `check`, `push` and `lint`, each before any build."""

    def setUp(self):
        self.work = tempfile.TemporaryDirectory(prefix="cavalry-go-module-test-")
        self.directory = self.work.name
        self.repository = git("rev-parse", "--absolute-git-dir")
        libraries(self.directory, *go.PLATFORMS)
        with contextlib.redirect_stdout(io.StringIO()):
            self.made = go.commit("HEAD", self.directory)

    def tearDown(self):
        self.work.cleanup()

    def tree_with(self, base, path, data):
        """A tree: `base`'s, with `path` holding `data`, made through an index of its own."""
        env = dict(os.environ, GIT_INDEX_FILE=os.path.join(self.directory, "index"))
        subprocess.run(["git", "read-tree", base], cwd=go.ROOT, env=env, check=True)
        blob = subprocess.run(["git", "hash-object", "-w", "--stdin"], cwd=go.ROOT, input=data, check=True,
                              capture_output=True).stdout.decode().strip()
        subprocess.run(["git", "update-index", "--add", "--cacheinfo", f"100644,{blob},{path}"], cwd=go.ROOT,
                       env=env, check=True)
        return subprocess.run(["git", "write-tree"], cwd=go.ROOT, env=env, check=True,
                              capture_output=True).stdout.decode().strip()

    def commit_tree(self, tree, *parents):
        arguments = ["git", "commit-tree", tree]
        for parent in parents:
            arguments += ["-p", parent]
        return subprocess.run(arguments, cwd=go.ROOT, input=b"made by a test\n", check=True, capture_output=True,
                              env=dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@example.com",
                                       GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@example.com")
                              ).stdout.decode().strip()

    def test_the_version_is_the_release_commits(self):
        with open(os.path.join(go.ROOT, "Cargo.toml"), encoding="utf-8") as f:
            self.assertIn(f'version = "{go.version("HEAD")}"', f.read())
        self.assertEqual(go.tag_name(self.made), f"clients/go/v{go.version('HEAD')}")

    def test_a_release_commit_passes_verify(self):
        release, held, tag = go.verify(self.made, self.repository)
        self.assertEqual(release, git("rev-parse", "HEAD"))
        self.assertEqual(held, sorted(go.PLATFORMS))
        self.assertEqual(tag, go.tag_name())

    def test_two_parents_are_refused(self):
        tree = git("rev-parse", f"{self.made}^{{tree}}")
        # The second parent is made here, with no parent of its own: a checkout of one commit
        # (heavy.yml's) has no HEAD~1.
        merged = self.commit_tree(tree, "HEAD", self.commit_tree(tree))
        refused(self, lambda: go.verify(merged, self.repository), "2 parents")

    def test_a_change_outside_clients_go_is_refused(self):
        tree = self.tree_with(self.made, "README.md", b"changed\n")
        outside = self.commit_tree(tree, "HEAD")
        refused(self, lambda: go.verify(outside, self.repository), "outside clients/go/", "README.md")

    def test_a_library_over_the_bound_in_the_commit_is_refused(self):
        tree = self.tree_with(self.made, f"{go.CLIENT}/lib/linux_amd64/{go.LIBRARY}",
                              b"!<arch>\n" + b"x" * go.MOST_BYTES)
        refused(self, lambda: go.verify(self.commit_tree(tree, "HEAD"), self.repository), "over the bound")

    def test_a_commit_without_the_notices_or_with_others_is_refused(self):
        for data in (b"other notices\n", None):
            if data is None:
                env = dict(os.environ, GIT_INDEX_FILE=os.path.join(self.directory, "index"))
                subprocess.run(["git", "read-tree", self.made], cwd=go.ROOT, env=env, check=True)
                subprocess.run(["git", "rm", "--cached", "-q", f"{go.CLIENT}/{go.NOTICES}"], cwd=go.ROOT, env=env,
                               check=True)
                tree = subprocess.run(["git", "write-tree"], cwd=go.ROOT, env=env, check=True,
                                      capture_output=True).stdout.decode().strip()
            else:
                tree = self.tree_with(self.made, f"{go.CLIENT}/{go.NOTICES}", data)
            refused(self, lambda: go.verify(self.commit_tree(tree, "HEAD"), self.repository),
                    f"does not carry its release's {go.NOTICES} as {go.CLIENT}/{go.NOTICES}, byte for byte")

    def test_a_trials_commit_is_never_a_releases(self):
        with tempfile.TemporaryDirectory() as one:
            libraries(one, "darwin_arm64")
            with contextlib.redirect_stdout(io.StringIO()):
                partial = go.commit("HEAD", one, partial=True)
        refused(self, lambda: go.verify(partial, self.repository), "linux_amd64")
        go.verify(partial, self.repository, partial=True)
        # The same tree with a message that does not say it is a trial's passes.
        go.verify(self.commit_tree(git("rev-parse", f"{self.made}^{{tree}}"), "HEAD"), self.repository)

    def test_check_needs_a_driver(self):
        saved = os.environ.pop("CAVALRY_DIR", None)
        try:
            refused(self, lambda: go.check(self.made), "CAVALRY_DIR")
        finally:
            if saved is not None:
                os.environ["CAVALRY_DIR"] = saved

    def test_push_refuses_a_tag_the_remote_has(self):
        remote = os.path.join(self.directory, "remote.git")
        subprocess.run(["git", "init", "--quiet", "--bare", remote], check=True)
        empty = subprocess.run(["git", f"--git-dir={remote}", "mktree"], input=b"", check=True,
                               capture_output=True).stdout.decode().strip()
        held = subprocess.run(["git", f"--git-dir={remote}", "commit-tree", empty], input=b"held\n", check=True,
                              capture_output=True, env=dict(os.environ, GIT_AUTHOR_NAME="t",
                                                            GIT_AUTHOR_EMAIL="t@example.com", GIT_COMMITTER_NAME="t",
                                                            GIT_COMMITTER_EMAIL="t@example.com")
                              ).stdout.decode().strip()
        subprocess.run(["git", f"--git-dir={remote}", "update-ref", f"refs/tags/{go.tag_name()}", held], check=True)
        refused(self, lambda: go.push(self.made, remote), "already has the tag", held)

    def test_lint_fails_on_a_tracked_library(self):
        tree = self.tree_with("HEAD", f"{go.CLIENT}/lib/linux_amd64/{go.LIBRARY}", LIBRARY + b"\0")
        index = os.path.join(self.directory, "lint-index")
        subprocess.run(["git", "read-tree", tree], cwd=go.ROOT, check=True, env=dict(os.environ, GIT_INDEX_FILE=index))
        saved = os.environ.get("GIT_INDEX_FILE")
        os.environ["GIT_INDEX_FILE"] = index
        try:
            refused(self, go.lint, f"{go.CLIENT}/lib/linux_amd64/{go.LIBRARY} is tracked and is not text")
        finally:
            if saved is None:
                os.environ.pop("GIT_INDEX_FILE")
            else:
                os.environ["GIT_INDEX_FILE"] = saved

    def test_lint_passes_on_masters_index(self):
        with contextlib.redirect_stdout(io.StringIO()) as out:
            go.lint()
        self.assertIn("all text", out.getvalue())


class Usage(unittest.TestCase):
    def test_wrong_arguments_print_the_usage(self):
        for argv in ([], ["library"], ["commit", "HEAD"], ["commit", "HEAD", "d", "--all"], ["check", "x", "y"],
                     ["push", "x"], ["lint", "x"], ["nothing"]):
            refused(self, lambda: go.main(argv), "usage: go-module.py")

    def test_the_tag_is_the_modules_version_under_its_directory(self):
        self.assertRegex(go.tag_name(), r"^clients/go/v\d+\.\d+\.\d+$")


if __name__ == "__main__":
    unittest.main()
