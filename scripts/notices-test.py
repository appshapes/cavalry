#!/usr/bin/env python3
"""Tests of scripts/notices.py, which writes THIRD-PARTY-NOTICES.txt (ADR 0195). `just
test-scripts` runs them. No cargo runs here: each test gives the script a made-up
`cargo metadata` and crate sources in a temporary directory. Python 3.9 standard
library only (ADR 0003).
"""

import contextlib
import importlib.util
import io
import os
import re
import tempfile
import unittest

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, os.path.join(ROOT, path))
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


notices = load("notices", "scripts/notices.py")

REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"


class Tree:
    """A made-up `cargo metadata`: workspace packages, registry crates with a source
    directory each, and the edges between them."""

    def __init__(self, directory):
        self.directory = directory
        self.packages = []
        self.nodes = {}

    def workspace(self, name):
        ident = f"path+file:///w/{name}#0.1.0"
        self.packages.append({"id": ident, "name": name, "version": "0.1.0", "source": None,
                              "license": "Apache-2.0", "authors": [],
                              "manifest_path": f"/w/{name}/Cargo.toml"})
        self.nodes[ident] = []
        return ident

    def crate(self, name, version="1.0.0", licence="MIT OR Apache-2.0", files=None,
              authors=("A Person <a@example.invalid>",)):
        ident = f"{REGISTRY}#{name}@{version}"
        source = os.path.join(self.directory, f"{name}-{version}")
        os.makedirs(source, exist_ok=True)
        for file_name, text in (files if files is not None else {"LICENSE-MIT": f"MIT text of {name}\n"}).items():
            with open(os.path.join(source, file_name), "w", encoding="utf-8", newline="") as handle:
                handle.write(text)
        self.packages.append({"id": ident, "name": name, "version": version, "source": REGISTRY,
                              "license": licence, "authors": list(authors),
                              "manifest_path": os.path.join(source, "Cargo.toml")})
        self.nodes[ident] = []
        return ident

    def edge(self, source, target, kind=None):
        self.nodes[source].append({"pkg": target, "dep_kinds": [{"kind": kind, "target": None}]})

    def metadata(self):
        return {"packages": self.packages,
                "resolve": {"nodes": [{"id": ident, "deps": deps} for ident, deps in self.nodes.items()]}}


class CratesOf(unittest.TestCase):
    def test_takes_the_normal_graph_of_both_roots_and_no_more(self):
        with tempfile.TemporaryDirectory() as directory:
            tree = Tree(directory)
            ffi, binary, other = tree.workspace("cavalry-ffi"), tree.workspace("cavalry"), tree.workspace("cavalry-bench")
            libc, bitflags, syn, quote = tree.crate("libc"), tree.crate("bitflags"), tree.crate("syn"), tree.crate("quote")
            tested, built, benched = tree.crate("proptest"), tree.crate("cc"), tree.crate("hdrhistogram")
            tree.edge(ffi, libc)
            tree.edge(binary, ffi)
            tree.edge(binary, syn)
            tree.edge(syn, quote)
            tree.edge(ffi, tested, "dev")
            tree.edge(ffi, built, "build")
            tree.edge(other, benched)
            names = sorted(package["name"] for package in notices.crates_of(tree.metadata()).values())
            self.assertEqual(names, ["libc", "quote", "syn"])
            self.assertNotIn("bitflags", names)

    def test_refuses_metadata_without_both_roots(self):
        with tempfile.TemporaryDirectory() as directory:
            tree = Tree(directory)
            tree.workspace("cavalry-ffi")
            with self.assertRaisesRegex(notices.NoticesError, "found 1 of the workspace's packages"):
                notices.crates_of(tree.metadata())


class LicenceFiles(unittest.TestCase):
    def test_reads_licence_notice_and_copyright_files_sorted_with_unix_line_ends(self):
        with tempfile.TemporaryDirectory() as directory:
            tree = Tree(directory)
            tree.crate("zerocopy", files={"LICENSE-MIT": "mit\r\nline\r\n", "LICENSE-APACHE": "apache\n",
                                          "NOTICE": "notice\n\n\n", "COPYRIGHT.md": "c\n", "README.md": "no\n",
                                          "license-bsd": "bsd\n"})
            package = tree.packages[-1]
            files = notices.licence_files(package)
            self.assertEqual([name for name, _ in files],
                             ["COPYRIGHT.md", "LICENSE-APACHE", "LICENSE-MIT", "NOTICE", "license-bsd"])
            self.assertEqual(dict(files)["LICENSE-MIT"], "mit\nline\n")
            self.assertEqual(dict(files)["NOTICE"], "notice\n")

    def test_names_a_file_that_is_not_utf8(self):
        with tempfile.TemporaryDirectory() as directory:
            tree = Tree(directory)
            tree.crate("old", files={})
            package = tree.packages[-1]
            with open(os.path.join(os.path.dirname(package["manifest_path"]), "LICENSE"), "wb") as handle:
                handle.write(b"Copyright \xa9 1999\n")
            with self.assertRaisesRegex(notices.NoticesError, "old 1.0.0's LICENSE is not UTF-8 text"):
                notices.licence_files(package)


class StandardText(unittest.TestCase):
    def package(self, licence, authors=("Mads Marquart <mads@example.invalid>", "Mary <m@example.invalid>")):
        return {"name": "objc2", "version": "0.6.5", "license": licence, "authors": list(authors)}

    def test_gives_mit_with_the_authors_by_name_and_no_address(self):
        licence, text = notices.standard_text(self.package("Zlib OR Apache-2.0 OR MIT"))
        self.assertEqual(licence, "MIT")
        self.assertIn("Copyright (c) Mads Marquart, Mary\n", text)
        self.assertNotIn("example.invalid", text)
        self.assertIn("Permission is hereby granted", text)

    def test_names_the_crate_when_its_licence_has_no_standard_text(self):
        with self.assertRaisesRegex(notices.NoticesError, "objc2 0.6.5 holds no licence file.*Zlib"):
            notices.standard_text(self.package("Zlib"))

    def test_refuses_an_expression_with_and_and_says_why(self):
        with self.assertRaisesRegex(notices.NoticesError, "objc2 0.6.5 holds no licence file, and its licence, "
                                                          "MIT AND Unicode-3.0, joins licences with AND, so every "
                                                          "one of them applies"):
            notices.standard_text(self.package("MIT AND Unicode-3.0"))

    def test_says_who_holds_it_when_no_author_is_listed(self):
        _, text = notices.standard_text(self.package("MIT", authors=()))
        self.assertIn("Copyright (c) the authors of objc2\n", text)


class Render(unittest.TestCase):
    def metas(self, directory):
        linux, mac = Tree(directory), Tree(directory)
        for tree in (linux, mac):
            ffi, binary = tree.workspace("cavalry-ffi"), tree.workspace("cavalry")
            libc = tree.crate("libc", files={"LICENSE-MIT": "the MIT text\n", "LICENSE-APACHE": "the Apache text\n"})
            cfg = tree.crate("cfg-if", files={"LICENSE-MIT": "the MIT text\n"})
            tree.edge(ffi, libc)
            tree.edge(binary, cfg)
        objc = mac.crate("objc2", licence="MIT", files={}, authors=("Mads Marquart <m@example.invalid>",))
        mac.edge(mac.packages[0]["id"], objc)
        return {"x86_64-unknown-linux-gnu": linux.metadata(), "aarch64-apple-darwin": mac.metadata()}

    def test_lists_each_crate_once_with_its_targets_and_writes_a_text_once(self):
        with tempfile.TemporaryDirectory() as directory:
            text = notices.render(self.metas(directory))
        self.assertIn("- libc 1.0.0: MIT OR Apache-2.0; both targets\n", text)
        self.assertIn("- objc2 1.0.0: MIT; aarch64-apple-darwin\n", text)
        self.assertEqual(text.count("the MIT text"), 1)
        self.assertIn("[LICENSE-MIT]\nThe same text as cfg-if 1.0.0's LICENSE-MIT, above.\n", text)
        self.assertIn("[MIT, the licence's standard text: the crate's source holds no licence file]\n"
                      "MIT License\n\nCopyright (c) Mads Marquart\n", text)
        self.assertEqual(text.count(notices.RULE), 3 + 3)
        self.assertIn("and its Node client's addon", text)

    def test_keeps_the_three_fixed_entries_first(self):
        with tempfile.TemporaryDirectory() as directory:
            text = notices.render(self.metas(directory))
        rust = text.index(f"{notices.RULE}\nRust's standard library\n")
        node = text.index(f"{notices.RULE}\nNode.js's N-API headers\n")
        first_crate = text.index(f"{notices.RULE}\ncfg-if 1.0.0\n")
        source = text.index(f"{notices.RULE}\nWorks whose algorithms parts of Cavalry's source follow\n")
        self.assertLess(rust, node)
        self.assertLess(node, source)
        self.assertLess(source, first_crate)

    def test_holds_the_whole_of_notice_and_of_the_licence_it_names(self):
        with tempfile.TemporaryDirectory() as directory:
            text = notices.render(self.metas(directory))
        for name in ("NOTICE", "LICENSE"):
            with open(os.path.join(ROOT, name), encoding="utf-8") as handle:
                self.assertIn(handle.read().strip("\n"), text)

    def test_notice_and_the_list_of_source_files_name_the_same_files(self):
        with open(os.path.join(ROOT, "NOTICE"), encoding="utf-8") as handle:
            notice = " ".join(handle.read().split())
        named = [f"crates/{crate}/src/{file}" for crate, files in re.findall(r"(cavalry-[a-z]+) \(([^)]*)\)", notice)
                 for file in files.split(", ")]
        self.assertEqual(sorted(named), sorted(notices.SOURCE_NOTICE_FILES))

    def test_stops_and_names_the_file_when_notice_is_gone(self):
        saved = notices.ROOT
        with tempfile.TemporaryDirectory() as directory:
            notices.ROOT = directory
            try:
                with self.assertRaisesRegex(notices.NoticesError, "^NOTICE is not at the repository's root"):
                    notices.source_entry()
            finally:
                notices.ROOT = saved

    def test_writes_the_same_bytes_each_time(self):
        with tempfile.TemporaryDirectory() as directory:
            metas = self.metas(directory)
            self.assertEqual(notices.render(metas), notices.render(metas))


class Main(unittest.TestCase):
    def run_main(self, argv, held, metas):
        with tempfile.TemporaryDirectory() as directory:
            output = os.path.join(directory, notices.NAME)
            if held is not None:
                with open(output, "w", encoding="utf-8") as handle:
                    handle.write(held)
            saved = notices.OUTPUT, notices.metadata
            notices.OUTPUT, notices.metadata = output, lambda target: metas[target]
            out, err = io.StringIO(), io.StringIO()
            try:
                with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
                    code = notices.main(argv)
            finally:
                notices.OUTPUT, notices.metadata = saved
            written = None
            if os.path.exists(output):
                with open(output, encoding="utf-8") as handle:
                    written = handle.read()
            return code, out.getvalue(), err.getvalue(), written

    def test_check_passes_on_the_file_it_writes_and_fails_on_any_other(self):
        with tempfile.TemporaryDirectory() as directory:
            metas = Render().metas(directory)
            code, out, _, written = self.run_main([], None, metas)
            self.assertEqual(code, 0)
            self.assertIn("wrote THIRD-PARTY-NOTICES.txt, 6 entries", out)
            self.assertEqual(self.run_main(["--check"], written, metas)[0], 0)
            code, _, err, _ = self.run_main(["--check"], written + "edited\n", metas)
            self.assertEqual(code, 1)
            self.assertIn("is not what Cargo.lock gives; run `python3 scripts/notices.py`, then "
                          "`python3 clients/generate.py python`", err)
            moved = written.replace("- libc 1.0.0: MIT OR Apache-2.0", "- libc 0.9.0: MIT OR Apache-2.0")
            code, _, err, _ = self.run_main(["--check"], moved, metas)
            self.assertEqual(code, 1)
            self.assertIn("it lists 'libc 0.9.0: MIT OR Apache-2.0; both targets', which Cargo.lock does not give; "
                          "Cargo.lock gives 'libc 1.0.0: MIT OR Apache-2.0; both targets'", err)
            code, _, err, _ = self.run_main(["--check"], None, metas)
            self.assertEqual(code, 1)
            self.assertIn("THIRD-PARTY-NOTICES.txt does not exist; run `python3 scripts/notices.py`", err)

    def test_refuses_an_unknown_argument(self):
        self.assertEqual(self.run_main(["--write"], None, {})[0], 2)


if __name__ == "__main__":
    unittest.main()
