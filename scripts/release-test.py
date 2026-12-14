#!/usr/bin/env python3
"""Tests of scripts/release.py (work item 491; ADR 0198): the tag's check, the manifest,
and each place's read, on answers recorded in the shapes the registries serve, with no
network. `just test-scripts` runs them. Python 3.9 standard library only (ADR 0003)."""

import base64
import contextlib
import email.message
import hashlib
import importlib.util
import io
import json
import os
import subprocess
import tempfile
import unittest
import urllib.parse
import urllib.request
import urllib.response
import zipfile
from unittest import mock

spec = importlib.util.spec_from_file_location(
    "release", os.path.join(os.path.dirname(os.path.abspath(__file__)), "release.py"))
release = importlib.util.module_from_spec(spec)
spec.loader.exec_module(release)

V = "0.1.0"
COMMIT = "0123456789abcdef0123456789abcdef01234567"


def nupkg(**extra):
    data = io.BytesIO()
    with zipfile.ZipFile(data, "w") as archive:
        archive.writestr("lib/net10.0/Cavalry.dll", b"assembly")
        archive.writestr("AppShapes.Cavalry.nuspec", b"<package/>")
        for name, body in extra.items():
            archive.writestr(name.replace("_", "."), body)
    return data.getvalue()


def write_release(directory):
    """A directory of the build and gather jobs' files, as the manifest reads it."""
    def put(path, data):
        full = os.path.join(directory, path)
        os.makedirs(os.path.dirname(full), exist_ok=True)
        with open(full, "wb") as f:
            f.write(data)

    for crate in release.CRATES:
        put(f"crates/{crate}-{V}.crate", crate.encode())
    put(f"wheels/cavalry_client-{V}-py3-none-manylinux_2_28_x86_64.whl", b"linux wheel")
    put(f"wheels/cavalry_client-{V}-py3-none-macosx_11_0_arm64.whl", b"macos wheel")
    put(f"npm/appshapes-cavalry-{V}.tgz", b"tarball")
    put(f"nuget/AppShapes.Cavalry.{V}.nupkg", nupkg())
    for suffix in (".jar", ".pom", "-sources.jar", "-javadoc.jar"):
        put(f"maven/cavalry-{V}{suffix}", suffix.encode())
    put(f"release/cavalry-{V}-x86_64-unknown-linux-gnu.tar.gz", b"driver")
    put("go/commit", (COMMIT + "\n").encode())


def replace(path, data):
    with open(path, "wb") as f:
        f.write(data)


def sha(data):
    return hashlib.sha256(data).hexdigest()


class Answers:
    """A fake GET from {url: (status, body)}; any other URL is a 404, and the URLs asked
    are kept."""

    def __init__(self, answers):
        self.answers, self.asked = answers, []

    def __call__(self, url, accept=None):
        self.asked.append(url)
        answer = self.answers.get(url, (404, b""))
        if isinstance(answer, Exception):
            raise answer
        status, body = answer
        return status, body if isinstance(body, bytes) else json.dumps(body).encode()


class Release(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        write_release(self.temp.name)
        self.made = release.manifest(self.temp.name, V)

    def tearDown(self):
        self.temp.cleanup()

    def verdict(self, name, answers, go_tag=None):
        return release.read(self.made, name, get=Answers(answers), go_tag=lambda version: go_tag)


class Load(unittest.TestCase):
    def test_a_manifest_moved_with_its_files_is_read_where_it_lands_and_a_changed_file_is_refused(self):
        with tempfile.TemporaryDirectory() as here, tempfile.TemporaryDirectory() as there:
            write_release(os.path.join(here, "release"))
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(release.main(["manifest", os.path.join(here, "release"), V,
                                               os.path.join(here, "manifest.json")]), 0)
            os.rename(os.path.join(here, "release"), os.path.join(there, "release"))
            os.rename(os.path.join(here, "manifest.json"), os.path.join(there, "manifest.json"))
            made = release.load(os.path.join(there, "manifest.json"))
            self.assertEqual(made["directory"], os.path.join(there, "release"))
            wheel = sorted(made["names"][release.PYPI_KEY])[0]
            replace(os.path.join(there, "release", wheel), b"another wheel")
            with self.assertRaises(release.ReleaseError) as refused:
                release.load(os.path.join(there, "manifest.json"))
            self.assertIn(wheel, str(refused.exception))


class Names(unittest.TestCase):
    def test_fifteen_names_and_the_crates_in_the_order_of_adr_0192(self):
        self.assertEqual(len(release.names()), 15)
        self.assertEqual(len(set(release.names())), 15)
        family = importlib.util.spec_from_file_location(
            "publish_dry_run", os.path.join(os.path.dirname(os.path.abspath(__file__)), "publish-dry-run.py"))
        loaded = importlib.util.module_from_spec(family)
        family.loader.exec_module(loaded)
        self.assertEqual(set(release.CRATES), set(loaded.FAMILY))
        self.assertEqual(release.CRATES[0], "cavalry-proto")
        self.assertEqual(release.CRATES[-1], "cavalry")


class Tag(unittest.TestCase):
    def test_a_release_and_a_preflight(self):
        version = release.versions()["Cargo.toml [workspace.package]"]
        self.assertEqual(release.tag(f"v{version}", True), ("release", version))
        self.assertEqual(release.tag(f"v{version}-preflight.3", True), ("preflight", version))

    def test_every_package_states_the_workspaces_version(self):
        said = release.versions()
        self.assertEqual(len(set(said.values())), 1, said)
        self.assertGreaterEqual(len(said), 6)

    def test_each_fault_is_refused_with_what_it_is(self):
        version = release.versions()["Cargo.toml [workspace.package]"]
        for text, on_master, part in (
                (version, True, "neither v<version>"),
                (f"v{version}-rc.1", True, "neither v<version>"),
                (f"v{version}-preflight", True, "neither v<version>"),
                ("v99.0.0", True, "says " + version),
                (f"v{version}", False, "not on origin/master"),
                (f"v{version}-preflight.1", False, "not on origin/master")):
            with self.subTest(tag=text, on_master=on_master):
                with self.assertRaises(release.ReleaseError) as refused:
                    release.tag(text, on_master)
                self.assertIn(part, str(refused.exception))

    def test_head_on_master_and_a_checkout_without_origin_master(self):
        with tempfile.TemporaryDirectory() as checkout:
            def git(*arguments):
                subprocess.run(["git", "-c", "user.name=release-test", "-c", "user.email=release-test@invalid",
                                "-c", "commit.gpgsign=false", *arguments], cwd=checkout, check=True,
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

            git("init", "-q")
            git("commit", "-q", "--allow-empty", "-m", "first")
            with self.assertRaises(release.ReleaseError) as refused:
                release.head_on_master(checkout)
            self.assertIn("git fetch origin master", str(refused.exception))
            git("update-ref", "refs/remotes/origin/master", "HEAD")
            self.assertTrue(release.head_on_master(checkout))
            git("commit", "-q", "--allow-empty", "-m", "second")
            self.assertFalse(release.head_on_master(checkout))


class Manifest(Release):
    def test_every_name_holds_its_files(self):
        self.assertEqual(sorted(self.made["names"]), sorted(release.names()))
        self.assertEqual(len(self.made["names"][release.PYPI_KEY]), 2)
        self.assertEqual(len(self.made["names"][release.MAVEN_KEY]), 4)
        self.assertEqual(self.made["commit"], COMMIT)
        self.assertEqual(self.made["names"]["crates.io:cavalry-client"], {f"crates/cavalry-client-{V}.crate":
                                                                          sha(b"cavalry-client")})

    def test_a_missing_file_a_stray_file_one_wheel_and_a_bad_commit_are_refused(self):
        for change, part in (
                (lambda d: os.remove(os.path.join(d, "maven", f"cavalry-{V}-javadoc.jar")), "holds no maven/"),
                (lambda d: open(os.path.join(d, "npm", "extra.tgz"), "wb").close(), "does not publish"),
                (lambda d: os.remove(os.path.join(d, "wheels", f"cavalry_client-{V}-py3-none-macosx_11_0_arm64.whl")),
                 "1 wheels"),
                (lambda d: replace(os.path.join(d, "go", "commit"), b"main\n"), "40 hex digits")):
            with self.subTest(part=part), tempfile.TemporaryDirectory() as directory:
                write_release(directory)
                change(directory)
                with self.assertRaises(release.ReleaseError) as refused:
                    release.manifest(directory, V)
                self.assertIn(part, str(refused.exception))


INDEX = "https://index.crates.io/ca/va/cavalry-proto"


class Crates(Release):
    def test_absent_same_and_other(self):
        ours = sha(b"cavalry-proto")
        held = lambda cksum: (200, (json.dumps({"name": "cavalry-proto", "vers": "0.0.0", "cksum": "0" * 64}) + "\n"
                                    + json.dumps({"name": "cavalry-proto", "vers": V, "cksum": cksum})).encode())
        only_held_name = (200, json.dumps({"name": "cavalry-proto", "vers": "0.0.0", "cksum": "0" * 64}).encode())
        for answers, verdict in (({}, "publish"), ({INDEX: only_held_name}, "publish"),
                                 ({INDEX: held(ours)}, "skip"), ({INDEX: held("f" * 64)}, "stop")):
            with self.subTest(verdict=verdict, answers=list(answers)):
                self.assertEqual(self.verdict("crates.io:cavalry-proto", answers)[0], verdict)

    def test_a_registry_that_cannot_say_stops(self):
        for answer in ((500, b""), (403, b""), release.CannotSay("no answer"), (200, b"not json")):
            with self.subTest(answer=answer):
                verdict, said = self.verdict("crates.io:cavalry-proto", {INDEX: answer})
                self.assertEqual(verdict, "stop")
                self.assertIn("cannot say", said)

    def test_the_index_path_of_each_crate(self):
        self.assertEqual(release.index_path("cavalry-proto"), "ca/va/cavalry-proto")
        self.assertEqual(release.index_path("cavalry"), "ca/va/cavalry")


PYPI = f"https://pypi.org/pypi/cavalry-client/{V}/json"


class Pypi(Release):
    def files(self, *which):
        wheels = {f"cavalry_client-{V}-py3-none-manylinux_2_28_x86_64.whl": sha(b"linux wheel"),
                  f"cavalry_client-{V}-py3-none-macosx_11_0_arm64.whl": sha(b"macos wheel")}
        return (200, {"info": {"version": V}, "urls": [{"filename": name, "digests": {"sha256": digest}}
                                                      for name, digest in wheels.items() if name.split("-")[-1]
                                                      .split("_")[0] in which]})

    def test_absent_part_same_and_other(self):
        other = (200, {"urls": [{"filename": f"cavalry_client-{V}-py3-none-macosx_11_0_arm64.whl",
                                 "digests": {"sha256": "e" * 64}}]})
        for answer, verdict in (((404, b""), "publish"), (self.files("macosx"), "publish"),
                                (self.files("macosx", "manylinux"), "skip"), (other, "stop")):
            with self.subTest(verdict=verdict):
                self.assertEqual(self.verdict(release.PYPI_KEY, {PYPI: answer})[0], verdict)


NPM = "https://registry.npmjs.org/@appshapes%2fcavalry"


class Npm(Release):
    def test_absent_held_name_same_and_other(self):
        ours = "sha512-" + base64.b64encode(hashlib.sha512(b"tarball").digest()).decode()
        held = lambda integrity: (200, {"name": "@appshapes/cavalry",
                                        "versions": {"0.0.1": {"dist": {"integrity": "sha512-x"}},
                                                     V: {"dist": {"integrity": integrity}}}})
        name_alone = (200, {"name": "@appshapes/cavalry", "versions": {"0.0.1": {"dist": {}}}})
        for answer, verdict in (((404, b""), "publish"), (name_alone, "publish"), (held(ours), "skip"),
                                (held("sha512-other"), "stop")):
            with self.subTest(verdict=verdict):
                self.assertEqual(self.verdict(release.NPM_KEY, {NPM: answer})[0], verdict)

    def test_a_tarball_that_is_not_the_manifests_file_cannot_say(self):
        replace(os.path.join(self.temp.name, "npm", f"appshapes-cavalry-{V}.tgz"), b"another tarball")
        held = "sha512-" + base64.b64encode(hashlib.sha512(b"another tarball").digest()).decode()
        verdict, said = self.verdict(release.NPM_KEY, {NPM: (200, {"versions": {V: {"dist": {"integrity": held}}}})})
        self.assertEqual(verdict, "stop")
        self.assertIn("the manifest holds", said)


NUGET_INDEX = "https://api.nuget.org/v3-flatcontainer/appshapes.cavalry/index.json"
NUGET_PACKAGE = f"https://api.nuget.org/v3-flatcontainer/appshapes.cavalry/{V}/appshapes.cavalry.{V}.nupkg"


class Nuget(Release):
    def test_absent_signed_same_and_other(self):
        listed = (200, {"versions": [V]})
        for answers, verdict in (({}, "publish"), ({NUGET_INDEX: (200, {"versions": ["0.0.1"]})}, "publish"),
                                 ({NUGET_INDEX: listed, NUGET_PACKAGE: (200, nupkg(_signature_p7s=b"sig"))}, "skip"),
                                 ({NUGET_INDEX: listed, NUGET_PACKAGE: (200, nupkg(extra=b"x"))}, "stop")):
            with self.subTest(verdict=verdict):
                self.assertEqual(self.verdict(release.NUGET_KEY, answers)[0], verdict)

    def test_listed_but_not_served_cannot_say(self):
        verdict, said = self.verdict(release.NUGET_KEY, {NUGET_INDEX: (200, {"versions": [V]})})
        self.assertEqual(verdict, "stop")
        self.assertIn("cannot say", said)

    def test_a_package_that_is_not_the_manifests_file_cannot_say(self):
        replace(os.path.join(self.temp.name, "nuget", f"AppShapes.Cavalry.{V}.nupkg"), nupkg(extra=b"changed"))
        verdict, said = self.verdict(release.NUGET_KEY, {NUGET_INDEX: (200, {"versions": [V]}),
                                                         NUGET_PACKAGE: (200, nupkg(extra=b"changed"))})
        self.assertEqual(verdict, "stop")
        self.assertIn("the manifest holds", said)

    def test_an_index_without_versions_cannot_say(self):
        for index in ({}, {"versions": None}, {"versions": V}):
            with self.subTest(index=index):
                verdict, said = self.verdict(release.NUGET_KEY, {NUGET_INDEX: (200, index)})
                self.assertEqual(verdict, "stop", said)
                self.assertIn("cannot say", said)


class NugetSigned(unittest.TestCase):
    """`nuget-signed` with a fake of openssl and `dotnet nuget sign`; `just nuget-signed`
    runs the real two on a gathered package."""

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.package = os.path.join(self.temp.name, f"AppShapes.Cavalry.{V}.nupkg")
        replace(self.package, nupkg())

    def tearDown(self):
        self.temp.cleanup()

    def signing(self, signed=lambda data: data, status=0, sign=True):
        """A fake run: openssl succeeds, and `dotnet nuget sign` writes `signed` of the
        copy it was given into its --output directory, with `.signature.p7s` added when
        `sign`. The steps are kept."""
        self.steps = []

        def run(step, cwd, env, capture_output, text):
            self.steps.append(step)
            if step[0] == "dotnet" and status == 0:
                with open(step[3], "rb") as f:
                    data = signed(f.read())
                written = os.path.join(step[step.index("--output") + 1], os.path.basename(step[3]))
                replace(written, data)
                if sign:
                    with zipfile.ZipFile(written, "a") as archive:
                        archive.writestr(".signature.p7s", b"signature")
                return subprocess.CompletedProcess(step, 0, "warn : NU3002: not timestamped\nwarn : -----BEGIN", "")
            return subprocess.CompletedProcess(step, status if step[0] == "dotnet" else 0, "", "refused")
        return run

    def test_a_signature_alone_passes_and_the_package_is_left_as_it_was(self):
        with open(self.package, "rb") as f:
            before = f.read()
        findings, said = release.nuget_signed(self.package, run=self.signing())
        self.assertEqual(findings, [])
        self.assertIn("entries() the same: yes", said)
        self.assertIn("NU3002", said)
        self.assertNotIn("BEGIN", said)
        with open(self.package, "rb") as f:
            self.assertEqual(f.read(), before)
        sign = self.steps[-1]
        self.assertEqual(sign[:3], ["dotnet", "nuget", "sign"])
        self.assertNotEqual(sign[3], self.package)
        self.assertNotIn("--certificate-password", sign)
        self.assertIn("--output", sign)

    def test_a_changed_entry_is_named(self):
        def changed(data):
            out = io.BytesIO()
            with zipfile.ZipFile(io.BytesIO(data)) as source, zipfile.ZipFile(out, "w") as archive:
                for name in source.namelist():
                    archive.writestr(name, b"<package>other</package>" if name.endswith(".nuspec")
                                     else source.read(name))
            return out.getvalue()
        findings, said = release.nuget_signed(self.package, run=self.signing(changed))
        self.assertEqual(len(findings), 1)
        self.assertIn("AppShapes.Cavalry.nuspec", findings[0])
        self.assertIn("entries() the same: no", said)

    def test_no_signature_and_a_signed_package_are_no_test(self):
        findings, _ = release.nuget_signed(self.package, run=self.signing(sign=False))
        self.assertEqual(len(findings), 1)
        self.assertIn("holds no .signature.p7s", findings[0])
        replace(self.package, nupkg(_signature_p7s=b"signature"))
        findings, _ = release.nuget_signed(self.package, run=self.signing(sign=False))
        self.assertEqual(len(findings), 1)
        self.assertIn("holds .signature.p7s already", findings[0])

    def test_a_step_that_fails_or_cannot_start_is_said(self):
        findings, _ = release.nuget_signed(self.package, run=self.signing(status=1))
        self.assertEqual(len(findings), 1)
        self.assertIn("`dotnet nuget sign` failed with exit status 1: refused", findings[0])

        def absent(step, **_):
            raise FileNotFoundError(2, "No such file or directory", step[0])
        findings, _ = release.nuget_signed(self.package, run=absent)
        self.assertIn("openssl could not start", findings[0])

    def test_a_file_that_is_no_zip_is_no_package(self):
        replace(self.package, b"not a package")
        findings, _ = release.nuget_signed(self.package, run=self.signing())
        self.assertEqual(len(findings), 1)
        self.assertIn("is no zip file", findings[0])
        self.assertEqual(self.steps, [])


MAVEN = f"https://repo1.maven.org/maven2/com/appshapes/cavalry/{V}/cavalry-{V}"


class Maven(Release):
    def test_absent_same_part_and_other(self):
        every = {f"{MAVEN}{suffix}": (200, suffix.encode()) for suffix in (".jar", ".pom", "-sources.jar",
                                                                          "-javadoc.jar")}
        part = dict(list(every.items())[:2])
        other = dict(every, **{f"{MAVEN}.jar": (200, b"other")})
        for answers, verdict in (({}, "publish"), (every, "skip"), (part, "stop"), (other, "stop")):
            with self.subTest(verdict=verdict, held=len(answers)):
                self.assertEqual(self.verdict(release.MAVEN_KEY, answers)[0], verdict)


RELEASES = "https://api.github.com/repos/appshapes/cavalry/releases?per_page=100&page="
BY_TAG = f"https://api.github.com/repos/appshapes/cavalry/releases/tags/v{V}"
ASSET = f"cavalry-{V}-x86_64-unknown-linux-gnu.tar.gz"


@contextlib.contextmanager
def token(value):
    """The environment with GITHUB_TOKEN set to `value`, or without it for None."""
    with mock.patch.dict(os.environ):
        os.environ.pop("GITHUB_TOKEN", None)
        if value is not None:
            os.environ["GITHUB_TOKEN"] = value
        yield


def a_release(tag, draft, assets, id_=1):
    """One Release as the API's list of Releases gives it."""
    return {"id": id_, "tag_name": tag, "name": tag, "draft": draft, "prerelease": False,
            "assets": [{"name": name, "digest": f"sha256:{digest}", "browser_download_url":
                        f"https://github.com/appshapes/cavalry/releases/download/{tag}/{name}"}
                       for name, digest in assets.items()]}


# A published Release of another version, which every list below holds beside the one read.
EARLIER = a_release("v0.0.9", False, {"cavalry-0.0.9-x86_64-unknown-linux-gnu.tar.gz": "a" * 64}, id_=9)


class GithubRelease(Release):
    def read_release(self, pages, held_token=None):
        """The verdict, the text and the URLs asked, with the list of Releases served as
        `pages` and GITHUB_TOKEN set to `held_token`."""
        answers = Answers({f"{RELEASES}{number}": (200, page) for number, page in enumerate(pages, 1)})
        with token(held_token):
            verdict, said = release.read(self.made, release.RELEASE_KEY, get=answers, go_tag=lambda version: None)
        return verdict, said, answers.asked

    def test_absent_draft_same_other_and_short_from_the_list_of_releases(self):
        ours = {ASSET: sha(b"driver")}
        for listed, verdict in (([], "publish"), ([EARLIER], "publish"),
                                ([a_release(f"v{V}", True, {}), EARLIER], "publish"),
                                ([a_release(f"v{V}", True, ours), EARLIER], "publish"),
                                ([a_release(f"v{V}", True, {ASSET: "d" * 64}), EARLIER], "stop"),
                                ([a_release(f"v{V}", False, ours), EARLIER], "skip"),
                                ([a_release(f"v{V}", False, {ASSET: "d" * 64}), EARLIER], "stop"),
                                ([a_release(f"v{V}", False, {}), EARLIER], "stop")):
            with self.subTest(verdict=verdict, listed=[(r["tag_name"], r["draft"], len(r["assets"])) for r in listed]):
                got, said, asked = self.read_release([listed], held_token="t0ken")
                self.assertEqual(got, verdict, said)
                self.assertEqual(asked[0], f"{RELEASES}1")
                self.assertNotIn(BY_TAG, asked)

    def test_a_draft_is_finished_and_says_so(self):
        verdict, said, _ = self.read_release([[a_release(f"v{V}", True, {ASSET: sha(b"driver")})]], held_token="t")
        self.assertEqual(verdict, "publish")
        self.assertIn("is a draft", said)

    def test_no_release_seen_never_says_the_repository_has_none(self):
        for held_token, part in ((None, "no published Release at v0.1.0; a draft cannot be seen from here"),
                                 ("t0ken", "no Release at v0.1.0 that this token can see")):
            with self.subTest(token=held_token is not None):
                verdict, said, _ = self.read_release([[EARLIER]], held_token=held_token)
                self.assertEqual(verdict, "publish")
                self.assertIn(part, said)

    def test_two_releases_at_the_tag_stop(self):
        verdict, said, _ = self.read_release([[a_release(f"v{V}", True, {}, id_=2),
                                               a_release(f"v{V}", True, {ASSET: sha(b"driver")}, id_=3)]], "t")
        self.assertEqual(verdict, "stop")
        self.assertIn("2 Releases at v0.1.0", said)

    def test_every_page_is_read_to_a_short_one_and_to_a_bound(self):
        full = [a_release(f"v0.0.{n}", False, {}, id_=n) for n in range(release.RELEASES_PAGE)]
        verdict, _, asked = self.read_release([full, [a_release(f"v{V}", False, {ASSET: sha(b"driver")})]], "t")
        self.assertEqual(verdict, "skip")
        self.assertEqual(asked, [f"{RELEASES}1", f"{RELEASES}2"])
        verdict, said, asked = self.read_release([full] * release.RELEASES_PAGES, "t")
        self.assertEqual(verdict, "stop")
        self.assertIn("cannot say", said)
        self.assertEqual(len(asked), release.RELEASES_PAGES)

    def test_a_list_that_cannot_be_read_cannot_say(self):
        for answer in ((404, b""), (403, b"{}"), (500, b""), (200, {"tag_name": f"v{V}"}), (200, b"not json")):
            with self.subTest(answer=answer):
                with token(None):
                    verdict, said = self.verdict(release.RELEASE_KEY, {f"{RELEASES}1": answer})
                self.assertEqual(verdict, "stop")
                self.assertIn("cannot say", said)

    def test_a_draft_is_ready_with_every_asset_and_not_before(self):
        def listed(draft, assets):
            return {f"{RELEASES}1": (200, [a_release(f"v{V}", draft, assets)])}
        for answers, ready in ((listed(True, {ASSET: sha(b"driver")}), True),
                               (listed(False, {ASSET: sha(b"driver")}), True),
                               (listed(True, {}), False), (listed(True, {ASSET: "d" * 64}), False),
                               ({f"{RELEASES}1": (200, [])}, False)):
            with self.subTest(answers=answers), token("a token that can push"):
                lacking = release.release_ready(self.made, get=Answers(answers))
                self.assertEqual(lacking is None, ready, lacking)

    def test_an_asset_with_no_digest_is_read_by_its_bytes(self):
        url = f"https://github.com/appshapes/cavalry/releases/download/v{V}/{ASSET}"
        listed = [{"id": 1, "tag_name": f"v{V}", "draft": False, "assets": [{"name": ASSET, "digest": None,
                                                                              "browser_download_url": url}]}]
        with token(None):
            verdict, _ = self.verdict(release.RELEASE_KEY, {f"{RELEASES}1": (200, listed), url: (200, b"driver")})
        self.assertEqual(verdict, "skip")


class Answered:
    """What urlopen gives: a 200 with an empty list."""

    status = 200

    def __enter__(self):
        return self

    def __exit__(self, *_):
        return False

    def read(self):
        return b"[]"


class Token(unittest.TestCase):
    def test_the_token_goes_to_api_github_com_alone_and_not_through_a_redirect(self):
        sent = []

        def answering(request, timeout):
            sent.append(request)
            return Answered()

        saved = release.urllib.request.urlopen
        release.urllib.request.urlopen = answering
        try:
            with token("t0ken"):
                release.fetch(f"{RELEASES}1", "application/vnd.github+json")
                release.fetch("https://index.crates.io/ca/va/cavalry-proto")
                release.fetch(f"https://github.com/appshapes/cavalry/releases/download/v{V}/{ASSET}")
                release.fetch("http://api.github.com/repos/appshapes/cavalry/releases")
            with token(None):
                release.fetch(f"{RELEASES}1", "application/vnd.github+json")
        finally:
            release.urllib.request.urlopen = saved
        self.assertEqual(sent[0].unredirected_hdrs.get("Authorization"), "Bearer t0ken")
        self.assertNotIn("Authorization", sent[0].headers)
        for request in sent[1:]:
            with self.subTest(url=request.full_url):
                self.assertIsNone(request.get_header("Authorization"))


class Redirected(unittest.TestCase):
    """What `send` carries is a credential for one host, so it follows no redirect: a
    3xx comes back as the answer, and the step that sent it fails on it."""

    def setUp(self):
        # Every opener's HTTPS handler, `send`'s among them, answers here: each host in
        # `moving` redirects to elsewhere.invalid with `self.code`, and any other host
        # answers 200 with GitHub's token service's answer.
        self.asked, self.moving, self.code = [], set(), 302

        def answering(handler, request):
            # The URL's host, not `request.host`, which a proxy in the environment replaces.
            host = urllib.parse.urlsplit(request.full_url).hostname
            self.asked.append((host, request.get_header("Authorization")))
            headers, status, body = email.message.Message(), 200, json.dumps({"value": "oidc"}).encode()
            if host in self.moving:
                headers["Location"] = "https://elsewhere.invalid/took"
                status, body = self.code, b"moved"
            answer = urllib.response.addinfourl(io.BytesIO(body), headers, request.full_url, status)
            answer.msg = "answer"
            return answer

        patched = mock.patch.object(urllib.request.HTTPSHandler, "https_open", answering)
        patched.start()
        self.addCleanup(patched.stop)

    def refused(self, step):
        with self.assertRaises(release.ReleaseError) as refused:
            step()
        self.assertIn(f"HTTP {self.code}", str(refused.exception))

    def test_urllib_alone_carries_the_header_to_the_host_a_redirect_names(self):
        # Why `send` has an opener of its own: urllib's own follows the redirect, with
        # the header.
        self.moving = {"central.sonatype.com"}
        request = urllib.request.Request(f"{release.PORTAL}/status?id=d", headers={"Authorization": "Bearer x"})
        urllib.request.build_opener().open(request, timeout=1).close()
        self.assertEqual(self.asked, [("central.sonatype.com", "Bearer x"), ("elsewhere.invalid", "Bearer x")])

    def test_no_sign_in_and_no_portal_call_follows_a_redirect(self):
        self.moving = {"central.sonatype.com", "pypi.org", "registry.npmjs.org"}
        bundle = tempfile.NamedTemporaryFile(suffix=".zip")
        self.addCleanup(bundle.close)
        for code in (301, 302, 303, 307, 308):
            self.code = code
            with self.subTest(code=code):
                for method in ("GET", "POST", "DELETE"):
                    self.assertEqual(release.send(method, f"{release.PORTAL}/status?id=d",
                                                  release.portal_headers(PORTAL_ENV)), (code, b"moved"))
                self.refused(lambda: release.maven_upload(bundle.name, "cavalry", environ=PORTAL_ENV))
                self.refused(lambda: release.maven_act("d", "POST", environ=PORTAL_ENV))
                self.refused(lambda: release.maven_act("d", "DELETE", environ=PORTAL_ENV))
                # The exchange at the registry, after GitHub's token service answered.
                self.refused(lambda: release.prove("pypi", environ=OIDC))
                self.refused(lambda: release.prove("npm", environ=OIDC))
        # The ask at GitHub's token service.
        self.moving = {"token.invalid"}
        self.refused(lambda: release.prove("npm", environ=OIDC))
        hosts = {host for host, _ in self.asked}
        self.assertNotIn("elsewhere.invalid", hosts)
        self.assertEqual(hosts, {"central.sonatype.com", "pypi.org", "registry.npmjs.org", "token.invalid"})


class Unanswered(unittest.TestCase):
    def test_an_answer_cut_short_and_a_git_that_hangs_cannot_say(self):
        import http.client
        tried = []

        def cut_short(request, timeout):
            tried.append(request)
            raise http.client.IncompleteRead(b"", 10)

        with mock.patch.object(release.urllib.request, "urlopen", cut_short), \
                mock.patch.object(release.SENDER, "open", cut_short), \
                mock.patch.object(release.time, "sleep", lambda seconds: None):
            with self.assertRaises(release.CannotSay):
                release.fetch("https://index.crates.io/ca/va/cavalry-proto")
            with self.assertRaises(release.CannotSay):
                release.send("POST", "https://pypi.org/_/oidc/mint-token")
        self.assertEqual(len(tried), release.TRIES + 1)

        def hangs(*arguments, **options):
            raise subprocess.TimeoutExpired(arguments[0], options.get("timeout"))

        with mock.patch.object(release.subprocess, "run", hangs), self.assertRaises(release.CannotSay):
            release.remote_go_tag(V)


GO = f"https://proxy.golang.org/github.com/appshapes/cavalry/clients/go/@v/v{V}.info"


class Go(Release):
    def test_absent_same_and_other_on_either_side(self):
        info = lambda commit: (200, {"Version": f"v{V}", "Origin": {"VCS": "git", "Hash": commit,
                                                                    "Ref": f"refs/tags/clients/go/v{V}"}})
        for answers, tag, verdict in (({}, None, "publish"), ({GO: (410, b"")}, None, "publish"),
                                      ({}, COMMIT, "skip"), ({GO: info(COMMIT)}, COMMIT, "skip"),
                                      ({}, "f" * 40, "stop"), ({GO: info("f" * 40)}, None, "stop"),
                                      ({GO: info("f" * 40)}, COMMIT, "stop")):
            with self.subTest(verdict=verdict, tag=tag, proxy=bool(answers)):
                self.assertEqual(self.verdict(release.GO_KEY, answers, go_tag=tag)[0], verdict)

    def test_a_proxy_that_holds_the_version_and_gives_no_commit_cannot_say(self):
        # The GOPROXY protocol's .info: `Version` and `Time`, and nothing else required.
        bare = (200, {"Version": f"v{V}", "Time": "2026-12-14T00:00:00Z"})
        for answer in (bare, (200, {"Version": f"v{V}", "Origin": None}),
                       (200, {"Version": f"v{V}", "Origin": {"VCS": "git"}}),
                       (200, {"Version": f"v{V}", "Origin": {"Hash": ""}})):
            for tag in (None, COMMIT):
                with self.subTest(answer=answer[1], tag=tag):
                    verdict, said = self.verdict(release.GO_KEY, {GO: answer}, go_tag=tag)
                    self.assertEqual(verdict, "stop", said)
                    self.assertIn("cannot say", said)
                    self.assertIn("no commit in Origin.Hash", said)


class AnotherShape(Release):
    """A 200 that lacks the field a read needs, or holds it as `null` or of another
    type, cannot say: a missing field is never read as nothing held."""

    def test_each_read_stops_on_a_200_of_another_shape(self):
        shapes = {
            "crates.io:cavalry-proto": (INDEX, [None, [], "x", {}, {"name": "cavalry-proto"}, {"vers": V}]),
            release.PYPI_KEY: (PYPI, [None, [], {}, {"urls": {"a": 1}}, {"urls": [{"filename": "x"}]}]),
            release.NPM_KEY: (NPM, [None, [], {}, {"name": "@appshapes/cavalry"}, {"versions": None},
                                    {"versions": [V]}, {"versions": {V: {}}}]),
            release.NUGET_KEY: (NUGET_INDEX, [None, [], {}, {"versions": None}, {"versions": V}]),
            release.RELEASE_KEY: (f"{RELEASES}1", [None, {}, [None], ["x"], [{}], [{"tag_name": f"v{V}"}]]),
            release.GO_KEY: (GO, [None, [], {}, {"Version": f"v{V}"}, {"Origin": None}, {"Origin": []}]),
        }
        for name, (url, bodies) in shapes.items():
            for body in bodies:
                with self.subTest(name=name, body=body), token(None):
                    verdict, said = self.verdict(name, {url: (200, json.dumps(body).encode())})
                    self.assertEqual(verdict, "stop", said)
                    self.assertIn("cannot say", said)


class Read(Release):
    def test_an_unknown_name_is_refused(self):
        with self.assertRaises(release.ReleaseError):
            release.read(self.made, "cavalry-proto", get=Answers({}), go_tag=lambda version: None)

    def test_a_request_is_retried_and_then_cannot_say(self):
        calls = []

        def failing(request, timeout):
            calls.append(timeout)
            raise release.urllib.error.URLError("refused")

        saved = (release.urllib.request.urlopen, release.PAUSE)
        release.urllib.request.urlopen, release.PAUSE = failing, 0
        try:
            with self.assertRaises(release.CannotSay):
                release.fetch("https://example.invalid/")
        finally:
            release.urllib.request.urlopen, release.PAUSE = saved
        self.assertEqual(calls, [release.SECONDS] * release.TRIES)


class CratesStep(Release):
    def packing(self, bytes_of):
        def run(arguments, cwd, capture_output, text):
            target = arguments[arguments.index("--target-dir") + 1]
            self.assertIn("--no-verify", arguments)
            self.assertIn("--locked", arguments)
            os.makedirs(os.path.join(target, "package"))
            for crate in release.CRATES:
                with open(os.path.join(target, "package", f"{crate}-{V}.crate"), "wb") as f:
                    f.write(bytes_of(crate))
            return subprocess.CompletedProcess(arguments, 0, "", "")
        return run

    def test_the_same_crates_pass_and_one_other_is_named(self):
        self.assertEqual(release.crates(self.made, run=self.packing(lambda crate: crate.encode())), [])
        findings = release.crates(self.made, run=self.packing(
            lambda crate: b"other" if crate == "cavalry-shm" else crate.encode()))
        self.assertEqual(len(findings), 1)
        self.assertIn("cavalry-shm", findings[0])


class Requests:
    """A fake request from a list of (status, body) answers, in order; the requests are
    kept."""

    def __init__(self, *answers):
        self.answers, self.sent = list(answers), []

    def __call__(self, method, url, headers=None, body=None):
        self.sent.append((method, url, headers or {}, body))
        if isinstance(self.answers[0], Exception):
            raise self.answers.pop(0)
        status, answer = self.answers.pop(0)
        return status, answer if isinstance(answer, bytes) else json.dumps(answer).encode()


OIDC = {"ACTIONS_ID_TOKEN_REQUEST_URL": "https://token.invalid/?x=1", "ACTIONS_ID_TOKEN_REQUEST_TOKEN": "bearer"}
PORTAL_ENV = {"MAVEN_CENTRAL_TOKEN_USERNAME": "user", "MAVEN_CENTRAL_TOKEN_PASSWORD": "pass"}


class Prove(unittest.TestCase):
    def test_each_exchange_asks_its_audience_and_returns_no_token(self):
        for registry, audience, granted in (("pypi", "pypi", (200, {"token": "pypi-secret"})),
                                            ("npm", "npm%3Aregistry.npmjs.org",
                                             (201, {"token": "npm-secret", "expires": "2026-12-14T19:00:00Z"}))):
            with self.subTest(registry=registry):
                requests = Requests((200, {"value": "oidc"}), granted)
                said = release.prove(registry, environ=OIDC, request=requests)
                self.assertNotIn("secret", said)
                self.assertTrue(requests.sent[0][1].endswith(f"&audience={audience}"))
                self.assertEqual(requests.sent[1][0], "POST")

    def test_a_refusal_and_a_job_with_no_token_are_refused(self):
        with self.assertRaises(release.ReleaseError) as refused:
            release.prove("npm", environ=OIDC, request=Requests((200, {"value": "oidc"}), (404, b"not found")))
        self.assertIn("trusted publisher", str(refused.exception))
        with self.assertRaises(release.ReleaseError) as refused:
            release.prove("pypi", environ={}, request=Requests())
        self.assertIn("id-token: write", str(refused.exception))

    def test_a_200_of_another_shape_cannot_say_and_is_never_printed(self):
        # GitHub's token service: a CannotSay, not a traceback, and not its answer.
        for answer in (b"not json", b"[]", {}, {"value": None}, {"value": ""}, {"token": "secret"}):
            with self.subTest(github=answer):
                with self.assertRaises(release.CannotSay) as unread:
                    release.prove("npm", environ=OIDC, request=Requests((200, answer)))
                self.assertIn("no OIDC token in `value`", str(unread.exception))
                self.assertNotIn("secret", str(unread.exception))
        # The registry's exchange: a refusal, without a 2xx's answer, which may hold a token.
        for answer in (b"not json", b"[]", {"token": ""}, {"access_token": "secret"}):
            with self.subTest(registry=answer):
                with self.assertRaises(release.ReleaseError) as refused:
                    release.prove("pypi", environ=OIDC, request=Requests((200, {"value": "oidc"}), (200, answer)))
                self.assertIn("HTTP 200: an answer with no token", str(refused.exception))
                self.assertNotIn("secret", str(refused.exception))


class Portal(Release):
    def sign(self):
        for path in self.made["names"][release.MAVEN_KEY]:
            replace(os.path.join(self.temp.name, path + ".asc"), b"signature")

    def test_the_bundle_holds_each_file_signed_and_summed(self):
        self.sign()
        bundle = os.path.join(self.temp.name, "bundle.zip")
        written = release.maven_bundle(self.made, bundle)
        with zipfile.ZipFile(bundle) as archive:
            names = archive.namelist()
            jar = f"com/appshapes/cavalry/{V}/cavalry-{V}.jar"
            self.assertEqual(archive.read(jar + ".sha1").decode(), hashlib.sha1(b".jar").hexdigest())
            self.assertEqual(archive.read(jar + ".md5").decode(), hashlib.md5(b".jar").hexdigest())
        self.assertEqual(sorted(names), sorted(written))
        self.assertEqual(len(names), 16)

    def test_an_unsigned_or_changed_file_is_refused(self):
        bundle = os.path.join(self.temp.name, "bundle.zip")
        with self.assertRaises(release.ReleaseError) as refused:
            release.maven_bundle(self.made, bundle)
        self.assertIn(".asc does not exist", str(refused.exception))
        self.sign()
        replace(os.path.join(self.temp.name, "maven", f"cavalry-{V}.pom"), b"other")
        with self.assertRaises(release.ReleaseError) as refused:
            release.maven_bundle(self.made, bundle)
        self.assertIn("not the file the manifest names", str(refused.exception))

    def test_the_upload_is_user_managed_and_signed_in(self):
        bundle = os.path.join(self.temp.name, "bundle.zip")
        replace(bundle, b"zip")
        requests = Requests((201, b"28570f16-da32-4c14-bd2e-c1acc0782365\n"))
        self.assertEqual(release.maven_upload(bundle, "cavalry", request=requests, environ=PORTAL_ENV),
                         "28570f16-da32-4c14-bd2e-c1acc0782365")
        method, url, headers, body = requests.sent[0]
        self.assertIn("publishingType=USER_MANAGED", url)
        self.assertEqual(headers["Authorization"], "Bearer " + base64.b64encode(b"user:pass").decode())
        self.assertIn(b'name="bundle"', body)
        with self.assertRaises(release.ReleaseError):
            release.maven_upload(bundle, "cavalry", request=Requests(), environ={})
        # The Portal answers an upload with 201 alone.
        with self.assertRaises(release.ReleaseError):
            release.maven_upload(bundle, "cavalry", request=Requests((200, b"28570f16-da32-4c14-bd2e-c1acc0782365")),
                                 environ=PORTAL_ENV)
        for answer in (b"", b"\n", b"two words", b"\xff\xfe", b'{"id": "x"}'):
            with self.subTest(answer=answer), self.assertRaises(release.ReleaseError) as refused:
                release.maven_upload(bundle, "cavalry", request=Requests((201, answer)), environ=PORTAL_ENV)
            self.assertIn("no deployment id", str(refused.exception))

    def test_the_wait_ends_at_its_state_at_failed_and_at_its_bound(self):
        state = lambda name, **more: (200, dict({"deploymentId": "d", "deploymentState": name}, **more))
        clock = iter(range(0, 1000, 10))
        wait = lambda *answers, seconds=100: release.maven_wait("d", "VALIDATED", seconds, request=Requests(*answers),
                                                                environ=PORTAL_ENV, sleep=lambda s: None,
                                                                clock=lambda: next(clock))
        self.assertEqual(wait(state("PENDING"), (503, b""), state("VALIDATING"), state("VALIDATED")), "VALIDATED")
        self.assertEqual(wait(state("PUBLISHED")), "PUBLISHED")
        with self.assertRaises(release.ReleaseError) as refused:
            wait(state("VALIDATING"), state("FAILED", errors={"pom": ["missing license"]}))
        self.assertIn("missing license", str(refused.exception))
        with self.assertRaises(release.ReleaseError) as refused:
            wait(*[state("VALIDATING")] * 5, seconds=30)
        self.assertIn("is VALIDATING after 30 seconds", str(refused.exception))
        # A bound reached on answers that give no state names why the last one gave none.
        with self.assertRaises(release.ReleaseError) as refused:
            wait(*[(503, b"")] * 5, seconds=30)
        self.assertIn("state is unknown after 30 seconds", str(refused.exception))
        self.assertIn("HTTP 503", str(refused.exception))
        with self.assertRaises(release.ReleaseError) as refused:
            wait(state("VALIDATING"), *[(401, b"Unauthorized")] * 4, seconds=30)
        self.assertIn("HTTP 401: Unauthorized", str(refused.exception))
        self.assertIn("the last the Portal gave was VALIDATING", str(refused.exception))
        self.assertIn("MAVEN_CENTRAL_TOKEN_USERNAME", str(refused.exception))
        with self.assertRaises(release.ReleaseError) as refused:
            wait(*[release.CannotSay("POST status gave no answer in 30 seconds: timed out")] * 5, seconds=30)
        self.assertIn("gave no answer in 30 seconds: timed out", str(refused.exception))

    def test_a_status_of_another_shape_cannot_say(self):
        for answer in (b"not json", b"[]", b"\xff", {"deploymentState": "LOST"}, {}):
            with self.subTest(answer=answer):
                with self.assertRaises(release.CannotSay):
                    release.maven_state("d", request=Requests((200, answer)), environ=PORTAL_ENV)
        # And the wait goes on through it, and names it at the bound.
        ticks = iter(range(0, 100, 10))
        with self.assertRaises(release.ReleaseError) as refused:
            release.maven_wait("d", "VALIDATED", 20, request=Requests(*[(200, b"<html>")] * 3), environ=PORTAL_ENV,
                               sleep=lambda s: None, clock=lambda: next(ticks))
        self.assertIn("no JSON object: b'<html>'", str(refused.exception))

    def test_publish_and_drop(self):
        requests = Requests((204, b""), (204, b""), (400, b"not validated"))
        release.maven_act("d", "POST", request=requests, environ=PORTAL_ENV)
        release.maven_act("d", "DELETE", request=requests, environ=PORTAL_ENV)
        self.assertEqual([sent[0] for sent in requests.sent], ["POST", "DELETE"])
        with self.assertRaises(release.ReleaseError):
            release.maven_act("d", "POST", request=requests, environ=PORTAL_ENV)
        # The Portal answers 204 alone: another 2xx is not the answer it documents.
        for method in ("POST", "DELETE"):
            with self.subTest(method=method), self.assertRaises(release.ReleaseError):
                release.maven_act("d", method, request=Requests((200, b"")), environ=PORTAL_ENV)


if __name__ == "__main__":
    unittest.main()
