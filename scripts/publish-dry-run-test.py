#!/usr/bin/env python3
"""Tests of `scripts/publish-dry-run.py` (work item 488; ADR 0192): the checks of what
crates.io refuses and cargo does not, on made-up manifests as `cargo metadata` gives
them; the order read from cargo's output; the version of cargo it needs; the cargo
home and target directory of its own that the verify build starts from (work item
573). The dry run itself is `just package`'s.

Run by `just test` through `test-scripts`. Python 3.9 standard library (ADR 0003).
"""

import contextlib
import copy
import importlib.util
import io
import os
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load():
    spec = importlib.util.spec_from_file_location("publish_dry_run", HERE / "publish-dry-run.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


P = load()


class Manifests(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        root = Path(self.directory.name)
        self.packages = []
        for name in P.FAMILY:
            crate = root / name
            crate.mkdir()
            (crate / "README.md").write_text("# " + name + "\n", encoding="utf-8")
            self.packages.append({
                "name": name, "version": "0.1.0", "publish": ["crates-io"],
                "description": "A crate of the family", "license": "Apache-2.0",
                "repository": "https://github.com/appshapes/cavalry",
                "documentation": f"https://docs.rs/{name}", "readme": "README.md",
                "manifest_path": str(crate / "Cargo.toml"),
                "keywords": ["messaging", "cavalry"], "categories": ["network-programming"],
                "metadata": {"docs": {"rs": {"targets": list(P.DOCS_RS_TARGETS)}}},
                "dependencies": [],
            })
        self.packages.append({"name": "bench", "version": "0.1.0", "publish": [],
                              "manifest_path": str(root / "bench" / "Cargo.toml"), "dependencies": []})
        self.by_name = {p["name"]: p for p in self.packages}
        self.by_name["cavalry"]["dependencies"] = [
            {"name": "cavalry-client", "req": "=0.1.0", "kind": None},
            {"name": "serde", "req": "^1", "kind": None},
        ]
        self.by_name["cavalry-client"]["dependencies"] = [
            {"name": "cavalry-driver", "req": "*", "kind": "dev"},
        ]

    def tearDown(self):
        self.directory.cleanup()

    def findings(self):
        return P.check_manifests(self.packages, "0.1.0")

    def one(self, part):
        found = self.findings()
        self.assertEqual(len(found), 1, found)
        self.assertIn(part, found[0])

    def test_the_family_as_it_should_be_has_no_finding(self):
        self.assertEqual(self.findings(), [])

    def test_a_crate_without_a_description_or_a_licence_is_refused(self):
        self.by_name["cavalry-log"]["description"] = " "
        self.one("no `description`")
        self.by_name["cavalry-log"]["description"] = "A crate"
        self.by_name["cavalry-log"]["license"] = None
        self.one("no `license`")

    def test_more_than_five_keywords_or_a_malformed_one_is_refused(self):
        self.by_name["cavalry-shm"]["keywords"] = ["a", "b", "c", "d", "e", "f"]
        self.one("6 keywords")
        for bad in ("shared memory", "-ipc", "a" * 21, "ipc!"):
            self.by_name["cavalry-shm"]["keywords"] = [bad]
            self.one(f"keyword {bad!r}")
        for good in ("c-abi", "low-latency", "c++", "a" * 20, "x86_64"):
            self.by_name["cavalry-shm"]["keywords"] = [good]
            self.assertEqual(self.findings(), [], good)

    def test_a_category_crates_io_does_not_have_is_named(self):
        self.by_name["cavalry-raft"]["categories"] = ["networking"]
        self.one("category 'networking'")

    def test_a_dependency_between_the_family_without_the_exact_version_is_named(self):
        self.by_name["cavalry"]["dependencies"][0]["req"] = "^0.1.0"
        self.one("requires '^0.1.0'")

    def test_a_dev_dependency_between_the_family_with_a_version_is_named(self):
        self.by_name["cavalry-client"]["dependencies"][0]["req"] = "=0.1.0"
        self.one("dev-dependency on cavalry-driver")

    def test_bench_publishable_or_a_crate_published_anywhere_is_named(self):
        self.by_name["bench"]["publish"] = None
        self.one("bench is publishable")
        self.by_name["bench"]["publish"] = []
        self.by_name["cavalry-ffi"]["publish"] = None
        self.one("`publish` is None")

    def test_a_missing_readme_documentation_or_docs_rs_targets_is_named(self):
        self.by_name["cavalry-control"]["readme"] = "MISSING.md"
        self.one("`readme` is 'MISSING.md'")
        self.by_name["cavalry-control"]["readme"] = "README.md"
        self.by_name["cavalry-control"]["documentation"] = None
        self.one("`documentation` is None")
        self.by_name["cavalry-control"]["documentation"] = "https://docs.rs/cavalry-control"
        self.by_name["cavalry-control"]["metadata"] = {}
        self.one("[package.metadata.docs.rs] targets is None")

    def test_a_version_other_than_the_workspaces_and_a_missing_member_are_named(self):
        self.by_name["cavalry-proto"]["version"] = "0.1.1"
        self.one("version 0.1.1 is not the workspace's")
        self.by_name["cavalry-proto"]["version"] = "0.1.0"
        kept = copy.deepcopy(self.packages)
        self.packages[:] = [p for p in kept if p["name"] != "cavalry-ffi"]
        self.one("cavalry-ffi is not a member")


class Output(unittest.TestCase):
    def test_the_order_is_read_from_the_upload_lines(self):
        output = ("   Packaging cavalry-proto v0.1.0 (/x)\n   Verifying cavalry-proto v0.1.0 (/x)\n"
                  "   Uploading cavalry-proto v0.1.0 (/x)\nwarning: aborting upload due to dry run\n"
                  "   Uploading cavalry-log v0.1.0 (/x)\n")
        self.assertEqual(P.upload_order(output), ["cavalry-proto", "cavalry-log"])

    def test_the_dry_run_is_asked_for_no_colour(self):
        """CI sets CARGO_TERM_COLOR=always, and a coloured status line begins with an
        escape, which the order's pattern does not read."""
        self.assertEqual(P.upload_order("\x1b[1m\x1b[92m   Uploading\x1b[0m cavalry-proto v0.1.0 (/x)\n"), [])
        self.assertIn('"--color", "never"', (HERE / "publish-dry-run.py").read_text(encoding="utf-8"))

    def test_cargo_older_than_1_90_is_told_apart(self):
        self.assertEqual(P.cargo_version("cargo 1.89.0 (c24e10642 2025-06-23)"), (1, 89))
        self.assertLess(P.cargo_version("cargo 1.89.0 (c24e10642 2025-06-23)"), P.LEAST_CARGO)
        self.assertGreaterEqual(P.cargo_version("cargo 1.99.0 (5f94df478 2026-08-27)"), P.LEAST_CARGO)
        self.assertIsNone(P.cargo_version("not cargo"))


class Carried(unittest.TestCase):
    """The licence and the notice in a packaged crate."""

    def findings(self, held, link=False):
        with tempfile.TemporaryDirectory() as directory:
            crate = Path(directory) / "cavalry-shm-0.1.0.crate"
            with tarfile.open(crate, "w:gz") as archive:
                for name, content in held.items():
                    member = tarfile.TarInfo(f"cavalry-shm-0.1.0/{name}")
                    if link:
                        member.type, member.linkname = tarfile.SYMTYPE, f"../../{name}"
                        archive.addfile(member)
                    else:
                        member.size = len(content)
                        archive.addfile(member, io.BytesIO(content))
            return P.check_carried(crate, "cavalry-shm", "0.1.0", {"LICENSE": b"licence", "NOTICE": b"notice"})

    def test_a_package_with_both_files_has_no_finding(self):
        self.assertEqual(self.findings({"LICENSE": b"licence", "NOTICE": b"notice"}), [])

    def test_a_missing_file_another_text_and_a_link_are_each_named(self):
        missing = self.findings({"LICENSE": b"licence"})
        self.assertEqual(len(missing), 1, missing)
        self.assertIn("cavalry-shm's package holds no NOTICE", missing[0])
        other = self.findings({"LICENSE": b"licence", "NOTICE": b"edited"})
        self.assertEqual(len(other), 1, other)
        self.assertIn("a NOTICE that is not the repository's", other[0])
        self.assertEqual(len(self.findings({"LICENSE": b"", "NOTICE": b""}, link=True)), 2)

    def test_the_crates_asked_for_the_notice_are_the_ones_it_names(self):
        files = P.carried(HERE.parent)
        self.assertEqual(sorted(files), sorted(P.FAMILY))
        self.assertTrue(all("LICENSE" in held for held in files.values()))
        self.assertEqual(sorted(name for name, held in files.items() if "NOTICE" in held),
                         ["cavalry-driver", "cavalry-log", "cavalry-proto", "cavalry-raft", "cavalry-shm"])


class FromNothing(unittest.TestCase):
    """The verify build's own cargo home and target directory (work item 573)."""

    def test_the_runs_home_shares_downloads_and_configuration_and_nothing_unpacked(self):
        with tempfile.TemporaryDirectory() as tmp:
            real, home = Path(tmp) / "real", Path(tmp) / "home"
            for d in ("registry/index/index.crates.io-x", "registry/cache/index.crates.io-x",
                      "registry/src/-c4856160ee0a12ef/cavalry-client-0.1.0", "git/db", "bin"):
                (real / d).mkdir(parents=True)
            (real / "config.toml").write_text("[net]\n")
            (real / "credentials.toml").write_text("[registry]\n")
            (real / "credentials").write_text("[registry]\n")
            P.fresh_home(real, home)
            for shared in ("registry/index", "registry/cache", "git", "config.toml"):
                self.assertTrue((home / shared).is_symlink(), shared)
                self.assertEqual((home / shared).resolve(), (real / shared).resolve())
            for kept_out in ("registry/src", "credentials.toml", "credentials", "bin", "config"):
                self.assertFalse(os.path.lexists(home / kept_out), kept_out)

    def test_no_credentials_file_is_ever_shared(self):
        # The leader's condition on work item 573: a gate every pull request runs has
        # no token in reach. Hold the list itself, so a later addition is seen.
        self.assertFalse([s for s in P.SHARED if "credential" in s])

    def test_a_home_with_nothing_downloaded_gives_an_empty_one(self):
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "real").mkdir()
            P.fresh_home(Path(tmp) / "real", Path(tmp) / "home")
            self.assertFalse(os.path.lexists(Path(tmp) / "home"))

    def test_the_real_home_is_cargo_home_or_dot_cargo(self):
        saved = os.environ.pop("CARGO_HOME", None)
        try:
            self.assertEqual(P.cargo_home(), Path.home() / ".cargo")
            os.environ["CARGO_HOME"] = "/somewhere/cargo"
            self.assertEqual(P.cargo_home(), Path("/somewhere/cargo"))
        finally:
            os.environ.pop("CARGO_HOME", None)
            if saved is not None:
                os.environ["CARGO_HOME"] = saved

    def test_the_dry_run_builds_in_the_runs_own_target_directory_and_home(self):
        seen = []

        def run(args, **kwargs):
            seen.append((args, kwargs.get("env") or {}))
            return subprocess.CompletedProcess(args, 101, "", "error: refused\n")

        real_run, P.subprocess.run = P.subprocess.run, run
        try:
            with self.assertRaises(SystemExit), contextlib.redirect_stderr(io.StringIO()):
                P.dry_run("0.1.0", [], Path("/w/cargo-home"), Path("/w/target"))
        finally:
            P.subprocess.run = real_run
        args, env = seen[0]
        self.assertEqual(args[:3], ["cargo", "publish", "--workspace"])
        self.assertEqual(args[args.index("--target-dir") + 1], "/w/target")
        self.assertEqual(env["CARGO_HOME"], "/w/cargo-home")


if __name__ == "__main__":
    unittest.main()
