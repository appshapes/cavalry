#!/usr/bin/env python3
"""Tests of scripts/package-dotnet.py's reading of a library's runtime identifier, on
made-up headers (work item 483). `just test-scripts` runs them; the whole gate is
`just package`. Python 3.9 standard library only (ADR 0003)."""

import importlib.util
import os
import struct
import tempfile
import unittest
import zipfile

spec = importlib.util.spec_from_file_location(
    "package_dotnet", os.path.join(os.path.dirname(os.path.abspath(__file__)), "package-dotnet.py"))
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


def elf(machine, bits=2, order=1):
    return b"\x7fELF" + bytes([bits, order, 1]) + bytes(9) + struct.pack("<HH", 3, machine) + bytes(44)


def macho(cpu):
    return b"\xcf\xfa\xed\xfe" + struct.pack("<II", cpu, 0) + bytes(52)


class RidOf(unittest.TestCase):
    def test_a_linux_library_is_named_by_its_machine(self):
        self.assertEqual(package.rid_of(elf(62)), "linux-x64")
        self.assertEqual(package.rid_of(elf(183)), "linux-arm64")

    def test_a_macos_library_is_named_by_its_cpu_type(self):
        self.assertEqual(package.rid_of(macho(0x0100000C)), "osx-arm64")
        self.assertEqual(package.rid_of(macho(0x01000007)), "osx-x64")

    def test_a_library_of_another_machine_or_shape_is_refused(self):
        for head, said in ((elf(40), "machine 40"), (elf(62, bits=1), "not 64-bit"), (elf(62, order=2), "not 64-bit"),
                           (macho(0x0000000C), "CPU type 0xc"), (b"\xca\xfe\xba\xbe" + bytes(60), "universal"),
                           (b"\x7fELF" + bytes(4), "cut short"), (b"\xcf\xfa\xed\xfe", "cut short"), (b"", "neither")):
            with self.subTest(said=said), self.assertRaises(package.NotALibrary) as refused:
                package.rid_of(head)
            self.assertIn(said, str(refused.exception))

    def test_the_built_library_has_a_runtime_identifier_where_it_is_built(self):
        if not os.path.isfile(package.LIBRARY):
            print("package-dotnet-test: no built library; just package reads it")
            return
        with open(package.LIBRARY, "rb") as f:
            self.assertIn(package.rid_of(f.read(64)), set(package.ELF_MACHINES.values()) | set(package.MACHO_CPUS.values()))


class Control(unittest.TestCase):
    def test_the_control_is_the_package_without_its_libraries(self):
        with tempfile.TemporaryDirectory() as work:
            nupkg = os.path.join(work, "AppShapes.Cavalry.0.1.0.nupkg")
            with zipfile.ZipFile(nupkg, "w") as archive:
                for name in ("runtimes/linux-x64/native/libcavalry_ffi.so", "runtimes/osx-arm64/native/libcavalry_ffi.dylib",
                             "lib/net10.0/Cavalry.dll", "AppShapes.Cavalry.nuspec", "README.md"):
                    archive.writestr(name, name)
            control = package.without_runtimes(nupkg, os.path.join(work, "control"))
            self.assertEqual(os.path.basename(control), os.path.basename(nupkg))
            with zipfile.ZipFile(control) as archive:
                self.assertEqual(sorted(archive.namelist()),
                                 ["AppShapes.Cavalry.nuspec", "README.md", "lib/net10.0/Cavalry.dll"])
                self.assertEqual(archive.read("README.md"), b"README.md")


if __name__ == "__main__":
    unittest.main()
