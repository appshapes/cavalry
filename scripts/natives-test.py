#!/usr/bin/env python3
"""Tests of scripts/natives.py, the native files a release gathers from its platforms
(work item 491; ADR 0198), on made-up headers. `just test-scripts` runs them. Python 3.9
standard library only (ADR 0003)."""

import importlib.util
import os
import struct
import tempfile
import unittest

spec = importlib.util.spec_from_file_location(
    "natives", os.path.join(os.path.dirname(os.path.abspath(__file__)), "natives.py"))
natives = importlib.util.module_from_spec(spec)
spec.loader.exec_module(natives)

ELF_X64 = b"\x7fELF" + bytes([2, 1, 1]) + bytes(9) + struct.pack("<HH", 3, 62) + bytes(44)
MACHO_ARM64 = b"\xcf\xfa\xed\xfe" + struct.pack("<II", 0x0100000C, 0) + bytes(52)


def layout(root, files):
    """Writes {relative path: bytes} under root."""
    for path, data in files.items():
        os.makedirs(os.path.dirname(os.path.join(root, path)), exist_ok=True)
        with open(os.path.join(root, path), "wb") as f:
            f.write(data)


RELEASE = {"linux-x64/libcavalry_ffi.so": ELF_X64, "linux-x64/cavalry_addon.node": ELF_X64,
           "osx-arm64/libcavalry_ffi.dylib": MACHO_ARM64, "osx-arm64/cavalry_addon.node": MACHO_ARM64}


class Read(unittest.TestCase):
    def test_a_release_holds_both_platforms_of_each_kind(self):
        with tempfile.TemporaryDirectory() as root:
            layout(root, RELEASE)
            libraries = natives.read(root, "library", release=True)
            addons = natives.read(root, "addon", release=True)
        self.assertEqual(sorted(libraries), ["linux-x64", "osx-arm64"])
        self.assertTrue(libraries["osx-arm64"].endswith("osx-arm64/libcavalry_ffi.dylib"))
        self.assertTrue(addons["linux-x64"].endswith("linux-x64/cavalry_addon.node"))

    def test_one_platform_is_enough_outside_a_release_and_refused_in_one(self):
        with tempfile.TemporaryDirectory() as root:
            layout(root, {"osx-arm64/libcavalry_ffi.dylib": MACHO_ARM64})
            self.assertEqual(sorted(natives.read(root, "library", release=False)), ["osx-arm64"])
            with self.assertRaises(natives.NativesError) as refused:
                natives.read(root, "library", release=True)
            self.assertIn("missing: linux-x64", str(refused.exception))
            with self.assertRaises(natives.NativesError) as refused:
                natives.read(root, "addon", release=False)
            self.assertIn("no addon", str(refused.exception))

    def test_a_platform_that_is_no_release_is_refused_in_a_release(self):
        with tempfile.TemporaryDirectory() as root:
            layout(root, dict(RELEASE, **{"linux-arm64/libcavalry_ffi.so":
                                          ELF_X64[:18] + struct.pack("<H", 183) + ELF_X64[20:]}))
            with self.assertRaises(natives.NativesError) as refused:
                natives.read(root, "library", release=True)
            self.assertIn("not a release's: linux-arm64", str(refused.exception))

    def test_each_fault_is_refused_with_what_it_is(self):
        faults = {
            "a header of another platform": ({"linux-x64/libcavalry_ffi.so": MACHO_ARM64}, "header says osx-arm64"),
            "a directory no runtime identifier names": ({"linux/libcavalry_ffi.so": ELF_X64}, "not a directory named"),
            "a file of neither kind": ({"linux-x64/libcavalry_ffi.so.sha256": b"x"}, "neither libcavalry_ffi.so"),
            "a file that is no library": ({"linux-x64/libcavalry_ffi.so": b"text"}, "neither a 64-bit ELF"),
        }
        for said, (files, part) in faults.items():
            with self.subTest(said=said), tempfile.TemporaryDirectory() as root:
                layout(root, files)
                with self.assertRaises(natives.NativesError) as refused:
                    natives.read(root, "library", release=False)
                self.assertIn(part, str(refused.exception))

    def test_a_link_is_refused(self):
        with tempfile.TemporaryDirectory() as root, tempfile.TemporaryDirectory() as elsewhere:
            layout(elsewhere, {"libcavalry_ffi.so": ELF_X64})
            os.makedirs(os.path.join(root, "linux-x64"))
            os.symlink(os.path.join(elsewhere, "libcavalry_ffi.so"), os.path.join(root, "linux-x64", "libcavalry_ffi.so"))
            with self.assertRaises(natives.NativesError) as refused:
                natives.read(root, "library", release=False)
            self.assertIn("is a link", str(refused.exception))

    def test_no_directory_is_refused(self):
        with self.assertRaises(natives.NativesError):
            natives.read("/nonexistent-natives-directory", "library", release=False)


class Names(unittest.TestCase):
    def test_each_platform_names_its_library(self):
        self.assertEqual(natives.library("linux-x64"), "libcavalry_ffi.so")
        self.assertEqual(natives.library("osx-arm64"), "libcavalry_ffi.dylib")
        self.assertEqual(natives.name("addon", "osx-arm64"), "cavalry_addon.node")

    def test_this_platform_has_a_runtime_identifier(self):
        self.assertIn(natives.host(), {"linux-x64", "linux-arm64", "osx-x64", "osx-arm64"})


if __name__ == "__main__":
    unittest.main()
