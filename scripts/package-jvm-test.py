#!/usr/bin/env python3
"""Tests of scripts/package-jvm.py's control, the jar without its libraries (work item
491; ADR 0198). `just test-scripts` runs them; the whole gate is `just package`. Python
3.9 standard library only (ADR 0003)."""

import importlib.util
import os
import tempfile
import unittest
import zipfile

spec = importlib.util.spec_from_file_location(
    "package_jvm", os.path.join(os.path.dirname(os.path.abspath(__file__)), "package-jvm.py"))
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)


class Control(unittest.TestCase):
    def test_the_control_is_the_jar_without_its_libraries(self):
        native = "com/appshapes/cavalry/native/"
        with tempfile.TemporaryDirectory() as work:
            jar = os.path.join(work, "cavalry-0.1.0.jar")
            with zipfile.ZipFile(jar, "w") as archive:
                for name in (native, native + "linux-x64/libcavalry_ffi.so", native + "osx-arm64/libcavalry_ffi.dylib",
                             "com/appshapes/cavalry/Abi.class", "META-INF/MANIFEST.MF", "META-INF/LICENSE"):
                    archive.writestr(name, name)
            control = package.without_natives(jar, os.path.join(work, "control"))
            self.assertEqual(os.path.basename(control), os.path.basename(jar))
            with zipfile.ZipFile(control) as archive:
                self.assertEqual(sorted(archive.namelist()),
                                 ["META-INF/LICENSE", "META-INF/MANIFEST.MF", "com/appshapes/cavalry/Abi.class"])
                self.assertEqual(archive.read("META-INF/LICENSE"), b"META-INF/LICENSE")


if __name__ == "__main__":
    unittest.main()
