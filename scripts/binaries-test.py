#!/usr/bin/env python3
"""Tests of scripts/binaries.py (work item 489; ADR 0196): the target read from a
binary's header, the release file's entries, its bytes for the same inputs, its .sha256, its
README's command lines, and each refusal of `check` before it runs anything. `just package` runs `check` on the real
binary, with the driver; these tests run none.

Run by `just test` through `test-scripts`. Python 3.9 standard library (ADR 0003).
"""

import contextlib
import hashlib
import importlib.util
import io
import os
import tarfile
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("binaries", os.path.join(HERE, "binaries.py"))
B = importlib.util.module_from_spec(spec)
spec.loader.exec_module(B)

ELF = b"\x7fELF\x02\x01\x01" + bytes(11) + (0x3E).to_bytes(2, "little") + bytes(100)
ELF_ARM = b"\x7fELF\x02\x01\x01" + bytes(11) + (0xB7).to_bytes(2, "little") + bytes(100)
MACH_O = b"\xcf\xfa\xed\xfe" + (0x0100000C).to_bytes(4, "little") + bytes(100)
MACH_O_X86 = b"\xcf\xfa\xed\xfe" + (0x01000007).to_bytes(4, "little") + bytes(100)


def refused(call, *arguments):
    """The message a call fails with, or None when it does not fail."""
    err = io.StringIO()
    try:
        with contextlib.redirect_stderr(err), contextlib.redirect_stdout(io.StringIO()):
            call(*arguments)
    except SystemExit:
        return err.getvalue()
    return None


class Target(unittest.TestCase):
    def test_the_two_targets_are_read_from_the_header(self):
        self.assertEqual(B.target(ELF), "x86_64-unknown-linux-gnu")
        self.assertEqual(B.target(MACH_O), "aarch64-apple-darwin")

    def test_any_other_binary_is_no_target(self):
        for data in (ELF_ARM, MACH_O_X86, b"#!/bin/sh\n", b""):
            self.assertIsNone(B.target(data))


class Pack(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = self.tmp.name
        self.binary = os.path.join(self.dir, "cavalry")
        with open(self.binary, "wb") as f:
            f.write(ELF)
        # The repository's two files, LICENSE and the notices, from a directory of the
        # test's own: nothing is written in the checkout.
        self.files = os.path.join(self.dir, "repository")
        os.makedirs(self.files)
        for name in ("LICENSE", B.NOTICES):
            with open(os.path.join(self.files, name), "w") as f:
                f.write(f"{name}\n")
        self.own, B.own = B.own, lambda name: os.path.join(self.files, name)

    def tearDown(self):
        B.own = self.own
        self.tmp.cleanup()

    def make(self, into):
        with contextlib.redirect_stdout(io.StringIO()):
            return B.pack(self.binary, os.path.join(self.dir, into))

    def test_the_release_file_holds_one_directory_and_four_files(self):
        path = self.make("a")
        top = f"cavalry-{B.version()}-x86_64-unknown-linux-gnu"
        self.assertEqual(os.path.basename(path), f"{top}.tar.gz")
        with tarfile.open(path) as tar:
            entries = {m.name: m for m in tar.getmembers()}
        self.assertEqual(sorted(entries), sorted([top] + [f"{top}/{n}" for n in
                                                          ("LICENSE", "README.md", B.NOTICES, "cavalry")]))
        self.assertEqual(entries[f"{top}/cavalry"].mode, 0o755)
        self.assertTrue(all(m.uid == 0 and m.gid == 0 for m in entries.values()))

    def test_the_same_binary_gives_the_same_bytes_and_its_sum_reads_with_sha256sum(self):
        first, second = self.make("a"), self.make("b")
        with open(first, "rb") as f, open(second, "rb") as g:
            data = f.read()
            self.assertEqual(data, g.read())
        with open(first + ".sha256") as f:
            self.assertEqual(f.read(), f"{hashlib.sha256(data).hexdigest()}  {os.path.basename(first)}\n")

    def test_a_binary_for_another_target_or_over_the_bound_is_refused(self):
        with open(self.binary, "wb") as f:
            f.write(ELF_ARM)
        self.assertIn("neither an ELF file for x86-64 nor a Mach-O file for arm64", refused(self.make, "a"))
        with open(self.binary, "wb") as f:
            f.write(ELF + bytes(B.MOST_BYTES))
        self.assertIn("over the bound", refused(self.make, "a"))

    def test_check_refuses_a_wrong_sum_an_extra_entry_and_a_link_before_running_anything(self):
        path = self.make("a")
        with open(path + ".sha256", "w") as f:
            f.write("0" * 64 + "  " + os.path.basename(path) + "\n")
        self.assertIn(".sha256 reads", refused(B.check, path))

        top = os.path.basename(path)[:-len(".tar.gz")]
        for extra in (tarfile.TarInfo(f"{top}/more"), tarfile.TarInfo(f"{top}/../escape")):
            raw = io.BytesIO()
            with tarfile.open(path) as old, tarfile.open(fileobj=raw, mode="w:gz") as new:
                for member in old.getmembers():
                    new.addfile(member, old.extractfile(member) if member.isfile() else None)
                new.addfile(extra, io.BytesIO(b""))
            with open(path, "wb") as f:
                f.write(raw.getvalue())
            with open(path + ".sha256", "w") as f:
                f.write(f"{hashlib.sha256(raw.getvalue()).hexdigest()}  {os.path.basename(path)}\n")
            self.assertIn("holds", refused(B.check, path))

        link = tarfile.TarInfo(f"{top}/cavalry")
        link.type, link.linkname = tarfile.SYMTYPE, "/bin/sh"
        raw = io.BytesIO()
        with tarfile.open(fileobj=raw, mode="w:gz") as new:
            new.addfile(link)
        with open(path, "wb") as f:
            f.write(raw.getvalue())
        with open(path + ".sha256", "w") as f:
            f.write(f"{hashlib.sha256(raw.getvalue()).hexdigest()}  {os.path.basename(path)}\n")
        self.assertIn("no link", refused(B.check, path))

    def test_check_refuses_the_release_file_of_another_platform(self):
        # The other platform's binary: a Mac checks a Linux file, and Linux a Mac's.
        with open(self.binary, "wb") as f:
            f.write(ELF if os.uname().sysname == "Darwin" else MACH_O)
        self.assertIn("checks the release file of the platform it runs on alone", refused(B.check, self.make("a")))

    def test_the_release_file_needs_the_notices(self):
        os.remove(os.path.join(self.files, B.NOTICES))
        self.assertIn(B.NOTICES, refused(self.make, "a"))


class Readme(unittest.TestCase):
    def test_no_command_line_of_the_readme_has_anything_after_its_command(self):
        # Interactive zsh, macOS's default shell, runs with interactivecomments off: a
        # `#` after a command is an argument, and a `;` after it runs the rest:
        # `./cavalry doctor  # explains ...; exit 0` would close the reader's shell.
        for triple in B.TARGETS:
            text = B.readme("0.1.0", triple)
            commands = [line for line in text.splitlines() if line.startswith("    ")]
            self.assertEqual([line.strip() for line in commands],
                             ["./cavalry run &", "./cavalry doctor", "./cavalry --help"])
            for line in commands:
                self.assertNotIn("#", line, f"the README's command line {line!r} has a comment after its command")


class Usage(unittest.TestCase):
    def test_a_wrong_command_prints_the_usage(self):
        self.assertIn("usage: binaries.py", refused(B.main, ["archive"]))


if __name__ == "__main__":
    unittest.main()
