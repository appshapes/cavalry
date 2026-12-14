#!/usr/bin/env python3
"""Tests of scripts/release.py (work item 491; ADR 0198): the tag's check, the manifest,
and each place's read, on answers recorded in the shapes the registries serve, with no
network. `just test-scripts` runs them. Python 3.9 standard library only (ADR 0003)."""

import base64
import contextlib
import hashlib
import importlib.util
import io
import json
import os
import subprocess
import tempfile
import unittest
import zipfile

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


GITHUB = f"https://api.github.com/repos/appshapes/cavalry/releases/tags/v{V}"
ASSET = f"cavalry-{V}-x86_64-unknown-linux-gnu.tar.gz"


class GithubRelease(Release):
    def test_absent_draft_same_other_and_short(self):
        def held(draft, assets):
            return (200, {"draft": draft, "assets": [{"name": name, "digest": f"sha256:{digest}",
                                                      "browser_download_url": f"https://example.invalid/{name}"}
                                                     for name, digest in assets.items()]})
        for answer, verdict in (((404, b""), "publish"), (held(True, {}), "publish"),
                                (held(True, {ASSET: sha(b"driver")}), "publish"),
                                (held(False, {ASSET: sha(b"driver")}), "skip"),
                                (held(False, {ASSET: "d" * 64}), "stop"),
                                (held(False, {}), "stop")):
            with self.subTest(verdict=verdict, answer=answer[1] if isinstance(answer[1], dict) else None):
                self.assertEqual(self.verdict(release.RELEASE_KEY, {GITHUB: answer})[0], verdict)

    def test_a_draft_is_ready_with_every_asset_and_not_before(self):
        def held(draft, assets):
            return (200, {"draft": draft, "assets": [{"name": name, "digest": f"sha256:{digest}"}
                                                     for name, digest in assets.items()]})
        for answer, ready in ((held(True, {ASSET: sha(b"driver")}), True), (held(False, {ASSET: sha(b"driver")}), True),
                              (held(True, {}), False), (held(True, {ASSET: "d" * 64}), False), ((404, b""), False)):
            with self.subTest(answer=answer):
                lacking = release.release_ready(self.made, get=Answers({GITHUB: answer}))
                self.assertEqual(lacking is None, ready, lacking)

    def test_an_asset_with_no_digest_is_read_by_its_bytes(self):
        url = f"https://example.invalid/{ASSET}"
        answer = (200, {"draft": False, "assets": [{"name": ASSET, "browser_download_url": url}]})
        self.assertEqual(self.verdict(release.RELEASE_KEY, {GITHUB: answer, url: (200, b"driver")})[0], "skip")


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
        self.assertIn("after 30 seconds", str(refused.exception))

    def test_an_earlier_attempts_deployment_is_dropped_or_stops(self):
        state = lambda name: (200, {"deploymentId": "d", "deploymentState": name})
        requests = Requests(state("VALIDATED"), (204, b""), state("FAILED"), (204, b""), state("PENDING"))
        self.assertEqual(release.maven_earlier(["a", "b", "z", "c"], dropped={"z"}, request=requests,
                                               environ=PORTAL_ENV),
                         {"a": "VALIDATED", "b": "FAILED", "c": "PENDING"})
        self.assertEqual([sent[0] for sent in requests.sent], ["POST", "DELETE", "POST", "DELETE", "POST"])
        for name in ("PUBLISHING", "PUBLISHED"):
            with self.subTest(state=name), self.assertRaises(release.ReleaseError) as refused:
                release.maven_earlier(["a"], request=Requests(state(name)), environ=PORTAL_ENV)
            self.assertIn("repo1.maven.org", str(refused.exception))

    def test_publish_and_drop(self):
        requests = Requests((204, b""), (204, b""), (400, b"not validated"))
        release.maven_act("d", "POST", request=requests, environ=PORTAL_ENV)
        release.maven_act("d", "DELETE", request=requests, environ=PORTAL_ENV)
        self.assertEqual([sent[0] for sent in requests.sent], ["POST", "DELETE"])
        with self.assertRaises(release.ReleaseError):
            release.maven_act("d", "POST", request=requests, environ=PORTAL_ENV)


if __name__ == "__main__":
    unittest.main()
