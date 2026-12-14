#!/usr/bin/env python3
"""Tests of scripts/package-node.py's checks of the Node client's package, on the committed
manifest and README and on made-up faults (work item 485). `just test-scripts` runs them;
the whole gate is `just package`. Python 3.9 standard library only (ADR 0003)."""

import importlib.util
import io
import json
import os
import tarfile
import tempfile
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("package_node", os.path.join(HERE, "package-node.py"))
package = importlib.util.module_from_spec(spec)
spec.loader.exec_module(package)

with open(os.path.join(package.CLIENT, "package.json"), encoding="utf-8") as f:
    COMMITTED = json.load(f)
with open(os.path.join(package.ROOT, "Cargo.toml"), encoding="utf-8") as f:
    VERSION = package.module("generate_python_package", "clients", "generate_python_package.py").workspace_version(f.read())


def changed(**fields):
    manifest = json.loads(json.dumps(COMMITTED))
    for key, value in fields.items():
        if value is None:
            manifest.pop(key, None)
        else:
            manifest[key] = value
    return manifest


class Manifest(unittest.TestCase):
    def test_the_committed_manifest_passes(self):
        self.assertEqual(package.check_manifest(COMMITTED, VERSION), [])

    def test_its_files_are_the_ones_the_gate_packs(self):
        self.assertEqual(COMMITTED["files"], ["index.js", "index.d.ts", "THIRD-PARTY-NOTICES.txt", "prebuilds/"])
        self.assertEqual(COMMITTED["main"], "index.js")
        self.assertEqual(COMMITTED["os"], ["linux", "darwin"])
        self.assertEqual(COMMITTED["cpu"], ["x64", "arm64"])
        self.assertNotIn("author", COMMITTED)
        self.assertNotIn("dependencies", COMMITTED)

    def test_each_fault_is_named(self):
        for manifest, said in (
                (changed(name="@cavalry/client"), "not '@appshapes/cavalry'"),
                (changed(version="0.0.1"), "not the workspace's"),
                (changed(private=True), "private"),
                (changed(scripts={"install": "node-gyp rebuild"}), "an install script"),
                (changed(scripts={"postinstall": "node x.js"}), "a postinstall script"),
                (changed(scripts={"preinstall": "node x.js"}), "a preinstall script"),
                (changed(gypfile=None), "gypfile is not false"),
                (changed(gypfile=True), "gypfile is not false"),
                (changed(publishConfig=None), "publishConfig.access"),
                (changed(publishConfig={"access": "restricted"}), "publishConfig.access")):
            with self.subTest(said=said):
                findings = package.check_manifest(manifest, VERSION)
                self.assertEqual(len(findings), 1, findings)
                self.assertIn(said, findings[0])

    def test_every_fault_is_named_at_once(self):
        manifest = changed(name="x", private=True, scripts={"install": "y"})
        self.assertEqual(len(package.check_manifest(manifest, VERSION)), 3)


class Example(unittest.TestCase):
    def test_the_readmes_example_requires_the_package(self):
        program, line = package.example(package.readme())
        self.assertIn('require("@appshapes/cavalry")', program)
        self.assertNotIn('require("./clients/node")', program)
        self.assertEqual(line, "1000 messages over cavalry:ipc, position 64000")

    def test_an_example_without_the_require_is_refused(self):
        text = "node - <<'JS'\nconsole.log(1);\nJS\n\nYou will see `1`.\n"
        with self.assertRaises(SystemExit):
            package.example(text)


class Minos(unittest.TestCase):
    def test_the_build_versions_minos_is_read(self):
        listing = "Load command 9\n      cmd LC_BUILD_VERSION\n  cmdsize 32\n platform 1\n    minos 11.0\n      sdk 26.0\n"
        self.assertEqual(package.minos(listing), (11, 0))
        self.assertEqual(package.minos(listing.replace("11.0", "13.5")), (13, 5))
        self.assertGreater(package.minos(listing.replace("11.0", "13.5")), package.MACOS_FLOOR)

    def test_a_listing_with_no_minos_gives_none(self):
        self.assertIsNone(package.minos("Load command 0\n      cmd LC_SEGMENT_64\n"))


class Members(unittest.TestCase):
    def test_the_tarball_holds_the_addon_and_the_committed_files(self):
        self.assertEqual(package.members_wanted(["linux-x64"]), {
            "package/package.json", "package/index.js", "package/index.d.ts", "package/README.md",
            "package/LICENSE", "package/THIRD-PARTY-NOTICES.txt", "package/prebuilds/linux-x64/cavalry_addon.node"})

    def test_the_release_tarball_holds_each_platforms_addon(self):
        wanted = package.members_wanted(["linux-x64", "darwin-arm64"])
        self.assertIn("package/prebuilds/linux-x64/cavalry_addon.node", wanted)
        self.assertIn("package/prebuilds/darwin-arm64/cavalry_addon.node", wanted)

    def test_the_control_is_the_tarball_without_its_addons(self):
        with tempfile.TemporaryDirectory() as work:
            tarball = os.path.join(work, "appshapes-cavalry-0.1.0.tgz")
            with tarfile.open(tarball, "w:gz") as archive:
                for name in sorted(package.members_wanted(["linux-x64", "darwin-arm64"])):
                    data = name.encode()
                    entry = tarfile.TarInfo(name)
                    entry.size = len(data)
                    archive.addfile(entry, io.BytesIO(data))
            control = package.without_prebuilds(tarball, os.path.join(work, "control"))
            self.assertEqual(os.path.basename(control), os.path.basename(tarball))
            with tarfile.open(control) as archive:
                names = set(archive.getnames())
                self.assertEqual(names, package.members_wanted([]))
                self.assertEqual(archive.extractfile("package/index.js").read(), b"package/index.js")

    def test_node_names_each_platform_a_header_gives(self):
        self.assertEqual(package.NODE_PLATFORM["linux-x64"], "linux-x64")
        self.assertEqual(package.NODE_PLATFORM["osx-arm64"], "darwin-arm64")


if __name__ == "__main__":
    unittest.main()
