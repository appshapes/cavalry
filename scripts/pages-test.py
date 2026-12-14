#!/usr/bin/env python3
"""Tests of scripts/pages.py, the site of every release's book (ADR 0197).
`just test-scripts` runs it. No test reads the network: `check`'s reads, or `urlopen`
under them, are replaced."""

from __future__ import annotations

import http.client
import importlib.util
import io
import re
import sys
import tarfile
import tempfile
import unittest
import urllib.error
from pathlib import Path
from unittest import mock

sys.dont_write_bytecode = True
HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("pages", HERE / "pages.py")
pages = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pages)


def book_file(directory: Path, version: str, extra: dict[str, bytes] | None = None) -> Path:
    """A book file as `scripts/book-file.py` writes it, with an index and a 404 page."""
    path = directory / f"cavalry-book-{version}.tar.gz"
    top = f"cavalry-book-{version}"
    files = {f"{top}/index.html": f"<h1>{version}</h1>".encode(), f"{top}/404.html": b"<p>404</p>",
             f"{top}/reference/client-protocol.html": b'<h2 id="the-driver-directory">x</h2>'}
    files.update(extra or {})
    with tarfile.open(path, "w:gz") as tar:
        info = tarfile.TarInfo(top)
        info.type = tarfile.DIRTYPE
        tar.addfile(info)
        for name, data in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return path


class Versions(unittest.TestCase):
    def test_numbers_order_as_numbers_and_a_release_above_its_pre_releases(self):
        versions = ["0.2.0", "0.10.0", "0.10.0-rc.1", "1.0.0", "0.9.9"]
        self.assertEqual(sorted(versions, key=pages.version_key, reverse=True),
                         ["1.0.0", "0.10.0", "0.10.0-rc.1", "0.9.9", "0.2.0"])


class Site(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())
        self.books = self.tmp / "books"
        self.books.mkdir()

    def test_each_book_is_under_its_version_and_the_root_sends_to_the_newest(self):
        book_file(self.books, "0.1.0")
        book_file(self.books, "0.2.0")
        versions = pages.site(self.books, self.tmp / "site", None)
        self.assertEqual(versions, ["0.2.0", "0.1.0"])
        site = self.tmp / "site"
        self.assertEqual((site / "0.1.0" / "index.html").read_text(), "<h1>0.1.0</h1>")
        self.assertTrue((site / "0.2.0" / "reference" / "client-protocol.html").is_file())
        root = (site / "index.html").read_text()
        self.assertIn('<meta http-equiv="refresh" content="0; url=0.2.0/">', root)
        self.assertLess(root.index('href="0.2.0/"'), root.index('href="0.1.0/"'))
        self.assertEqual((site / "404.html").read_text(), "<p>404</p>")
        self.assertTrue((site / ".nojekyll").is_file())

    def test_a_preview_is_under_preview_and_named_as_no_release(self):
        built = self.tmp / "built"
        built.mkdir()
        (built / "index.html").write_text("<h1>preview</h1>")
        versions = pages.site(self.books, self.tmp / "site", (built, "370-a-branch"))
        self.assertEqual(versions, [])
        root = (self.tmp / "site" / "index.html").read_text()
        self.assertIn("No release of Cavalry has a book here yet.", root)
        self.assertIn('<a href="preview/">A preview at 370-a-branch</a>, which is no release', root)
        self.assertNotIn("http-equiv", root)
        self.assertEqual((self.tmp / "site" / "preview" / "index.html").read_text(), "<h1>preview</h1>")

    def test_a_file_of_another_name_or_a_member_outside_its_directory_is_refused(self):
        (self.books / "cavalry-0.1.0-x86_64.tar.gz").write_bytes(b"")
        with self.assertRaisesRegex(pages.Fail, "is not cavalry-book-<version>.tar.gz"):
            pages.site(self.books, self.tmp / "site", None)
        (self.books / "cavalry-0.1.0-x86_64.tar.gz").unlink()
        book_file(self.books, "0.1.0", {"cavalry-book-0.1.0/../../escape.html": b"x"})
        with self.assertRaisesRegex(pages.Fail, "outside cavalry-book-0.1.0/"):
            pages.site(self.books, self.tmp / "site2", None)
        self.assertFalse((self.tmp / "escape.html").exists())

    def test_the_site_is_written_into_a_new_directory(self):
        (self.tmp / "site").mkdir()
        with self.assertRaisesRegex(pages.Fail, "exists"):
            pages.site(self.books, self.tmp / "site", None)

    def test_the_root_page_carries_the_runs_id_in_a_run_and_nothing_outside_one(self):
        book_file(self.books, "0.1.0")
        pages.site(self.books, self.tmp / "site", None, "42")
        self.assertIn('<meta name="cavalry-run" content="42">', (self.tmp / "site" / "index.html").read_text())
        pages.site(self.books, self.tmp / "site2", None)
        self.assertNotIn("cavalry-run", (self.tmp / "site2" / "index.html").read_text())

    def test_main_stamps_the_root_page_with_github_run_id_and_refuses_one_that_is_no_id(self):
        book_file(self.books, "0.1.0")
        with mock.patch.dict(pages.os.environ, {"GITHUB_RUN_ID": "42"}), \
                mock.patch.object(sys, "stdout", io.StringIO()):
            self.assertEqual(pages.main(["pages.py", "site", str(self.books), str(self.tmp / "site")]), 0)
        self.assertIn('<meta name="cavalry-run" content="42">', (self.tmp / "site" / "index.html").read_text())
        with mock.patch.dict(pages.os.environ, {"GITHUB_RUN_ID": '42">'}), \
                mock.patch.object(sys, "stderr", io.StringIO()) as err:
            self.assertEqual(pages.main(["pages.py", "site", str(self.books), str(self.tmp / "site2")]), 1)
        self.assertIn("GITHUB_RUN_ID is '42\">', which is no run's id", err.getvalue())
        self.assertFalse((self.tmp / "site2").exists())


SECTION = f"{pages.BOOK}0.2.0/reference/client-protocol.html#the-driver-directory"


class Check(unittest.TestCase):
    def test_the_newest_versions_section_answers_after_the_site_did_not_at_first(self):
        reads = iter([None, "<p>old</p>", '<h2 id="the-driver-directory">'])
        root = pages.root_page(["0.2.0", "0.1.0"], None)
        with mock.patch.object(pages, "answer", side_effect=lambda url: root if url == pages.BOOK else next(reads)):
            self.assertEqual(pages.check(None, tries=3, wait=0), SECTION)

    def test_the_version_is_the_one_the_root_page_of_this_runs_deploy_names(self):
        # Pages serves earlier deploys first: no answer, a preview's root with no release,
        # a root that sends to 0.1.0 with no run's id, and another run's. Each answers
        # with its section, as the live site would; only this run's root may choose.
        roots = iter([None, pages.root_page([], "master"), pages.root_page(["0.1.0"], None),
                      pages.root_page(["0.1.0"], None, "41"), pages.root_page(["0.2.0", "0.1.0"], None, "42")])
        sections = []

        def answer(url):
            if url == pages.BOOK:
                return next(roots)
            sections.append(url)
            return '<h2 id="the-driver-directory">'
        with mock.patch.object(pages, "answer", side_effect=answer):
            self.assertEqual(pages.check(None, "42", tries=5, wait=0), SECTION)
        self.assertEqual(sections, [SECTION.partition("#")[0]])

    def test_a_root_page_of_this_run_that_never_comes_fails_after_the_bounded_reads(self):
        with mock.patch.object(pages, "answer", return_value=pages.root_page(["0.1.0"], None, "41")) as answer:
            with self.assertRaisesRegex(pages.Fail, r"did not answer with this run's root page, stamped 42, "
                                                    r"in 4 reads .* re-run this job alone"):
                pages.check(None, "42", tries=4, wait=0)
        self.assertEqual(answer.call_count, 4)
        self.assertEqual({c.args[0] for c in answer.call_args_list}, {pages.BOOK})

    def test_a_site_that_never_answers_fails_after_the_bounded_reads(self):
        with mock.patch.object(pages, "answer", return_value=None) as answer:
            with self.assertRaisesRegex(pages.Fail, "did not answer .* in 4 reads"):
                pages.check("0.1.0", tries=4, wait=0)
        self.assertEqual(answer.call_count, 4)

    def test_it_reads_at_most_once_more_than_its_rounds(self):
        # The round that finds this run's root page reads the section too; every other
        # round reads once. pages.py's bound on the check's time counts these reads.
        root = pages.root_page(["0.2.0"], None, "42")
        with mock.patch.object(pages, "answer", side_effect=lambda url: root if url == pages.BOOK else None) as answer:
            with self.assertRaisesRegex(pages.Fail, "in 4 reads"):
                pages.check(None, "42", tries=4, wait=0)
        self.assertEqual(answer.call_count, 4 + 1)

    def test_with_no_release_the_root_page_is_read(self):
        with mock.patch.object(pages, "answer", return_value="<h1>Cavalry</h1>"):
            self.assertEqual(pages.check(None, tries=1, wait=0), pages.BOOK)

    def test_with_no_release_the_root_page_of_this_runs_deploy_is_the_site(self):
        roots = iter([None, pages.root_page([], None), pages.root_page([], "master", "42")])
        with mock.patch.object(pages, "answer", side_effect=lambda url: next(roots)) as answer:
            self.assertEqual(pages.check(None, "42", tries=3, wait=0), pages.BOOK)
        self.assertEqual(answer.call_count, 3)


def response(read) -> mock.MagicMock:
    """What `urlopen` returns, whose `read` returns or raises `read`."""
    opened = mock.MagicMock()
    opened.__enter__.return_value.read.side_effect = read if isinstance(read, Exception) else [read]
    return opened


class Answer(unittest.TestCase):
    """`answer` with `urlopen` replaced: a failure of the connection or the response is
    a site that does not answer yet, which `check` reads again, never a traceback."""

    def test_a_reset_connection_and_a_short_read_are_read_again(self):
        opens = [http.client.RemoteDisconnected("Remote end closed connection without response"),
                 response(http.client.IncompleteRead(b"<h2")),
                 ConnectionResetError(104, "Connection reset by peer"),
                 response(b'<h2 id="the-driver-directory">')]
        with mock.patch.object(pages.urllib.request, "urlopen", side_effect=opens) as urlopen:
            self.assertEqual(pages.check("0.2.0", tries=4, wait=0), SECTION)
        self.assertEqual(urlopen.call_count, 4)

    def test_a_read_waits_no_longer_than_read_seconds(self):
        with mock.patch.object(pages.urllib.request, "urlopen", return_value=response(b"<p>x</p>")) as urlopen:
            self.assertEqual(pages.answer(pages.BOOK), "<p>x</p>")
        self.assertEqual(urlopen.call_args.kwargs["timeout"], pages.READ_SECONDS)

    def test_a_site_that_answers_with_an_error_or_not_at_all_is_none(self):
        for failure in (urllib.error.HTTPError(pages.BOOK, 404, "Not Found", None, None),
                        urllib.error.URLError("Name or service not known"), TimeoutError("timed out"),
                        http.client.BadStatusLine("")):
            with mock.patch.object(pages.urllib.request, "urlopen", side_effect=failure):
                self.assertIsNone(pages.answer(pages.BOOK), failure)



class Gather(unittest.TestCase):
    """`gather` with `gh` replaced: a release with no book file is left out, and any
    other failure of a download stops the deploy, which would lose that version's book."""

    def run_gather(self, download_err: str) -> list[str]:
        def gh(args, **_):
            if args[1:3] == ["release", "list"]:
                return mock.Mock(returncode=0, stdout='[{"tagName":"v0.1.0","isDraft":false},'
                                                      '{"tagName":"v0.2.0","isDraft":true}]')
            return mock.Mock(returncode=1 if download_err else 0, stderr=download_err)
        with mock.patch.object(pages.subprocess, "run", side_effect=gh) as run:
            got = pages.gather(Path(tempfile.mkdtemp()) / "books")
        self.assertEqual(run.call_count, 2)  # the list, and v0.1.0's download: no draft's
        return got

    def test_a_release_with_its_book_file_is_gathered(self):
        self.assertEqual(self.run_gather(""), ["v0.1.0"])

    def test_a_release_with_no_book_file_is_left_out(self):
        self.assertEqual(self.run_gather("no assets match the file pattern"), [])
        self.assertEqual(self.run_gather("no assets to download"), [])

    def test_any_other_failure_of_a_download_stops_the_deploy(self):
        with self.assertRaisesRegex(pages.Fail, "gh release download v0.1.0 failed: HTTP 502"):
            self.run_gather("HTTP 502: Bad Gateway")



class Published(unittest.TestCase):
    """`published` with `gh` replaced: the run published its Release when its job
    `github` succeeded, whatever `verify` found (ADR 0198)."""

    def run_published(self, jobs: str, returncode: int = 0) -> bool:
        out = mock.Mock(returncode=returncode, stdout=jobs, stderr="HTTP 502" if returncode else "")
        with mock.patch.object(pages.subprocess, "run", return_value=out) as run, \
                mock.patch.object(sys, "stderr", io.StringIO()):
            got = pages.published("42")
        self.assertIn("repos/{owner}/{repo}/actions/runs/42/jobs", run.call_args[0][0])
        return got

    def test_a_run_whose_github_job_succeeded_published_whatever_verify_found(self):
        self.assertTrue(self.run_published("build\tsuccess\npublish\tsuccess\ngithub\tsuccess\n"
                                           "verify (linux)\tfailure\n"))

    def test_a_run_whose_github_job_did_not_succeed_published_nothing(self):
        self.assertFalse(self.run_published("build\tsuccess\ngithub\tfailure\n"))
        self.assertFalse(self.run_published("build\tfailure\ngithub\tskipped\n"))

    def test_a_run_that_lists_no_github_job_fails_since_the_name_drifted(self):
        with self.assertRaisesRegex(pages.Fail, "lists no job named github, .* its jobs: build, publish"):
            self.run_published("build\tsuccess\npublish\tsuccess\n")

    def test_jobs_that_cannot_be_read_fail_the_job(self):
        with self.assertRaisesRegex(pages.Fail, "could not read the jobs of run 42: HTTP 502"):
            self.run_published("", returncode=1)

    def test_it_prints_a_line_for_github_output(self):
        for jobs, line in (("github\tsuccess\n", "published=true"), ("github\tfailure\n", "published=false")):
            with mock.patch.object(pages.subprocess, "run", return_value=mock.Mock(returncode=0, stdout=jobs)), \
                    mock.patch.object(sys, "stderr", io.StringIO()), \
                    mock.patch.object(sys, "stdout", io.StringIO()) as out:
                self.assertEqual(pages.main(["pages.py", "published", "42"]), 0)
            self.assertEqual(out.getvalue(), line + "\n")


WORKFLOW = HERE.parent / ".github" / "workflows" / "pages.yml"


def code_of(path: Path) -> str:
    """A workflow's lines that are not comments, read as text: the standard library
    reads no YAML."""
    return "\n".join(line for line in path.read_text(encoding="utf-8").splitlines()
                     if not line.lstrip().startswith("#")) + "\n"


def job(code: str, name: str) -> str:
    found = re.search(rf"^  {name}:\n(?:(?:    .*)?\n)*", code, re.M)
    if found is None:
        raise AssertionError(f"pages.yml has no job {name}")
    return found.group(0)


class Workflow(unittest.TestCase):
    code = code_of(WORKFLOW)

    def test_it_runs_after_release_and_by_hand_and_for_nothing_else(self):
        on = re.search(r"^on:\n((?:  .*\n)+)", self.code, re.M).group(1)
        self.assertEqual(re.findall(r"^  ([a-z_]+):", on, re.M), ["workflow_run", "workflow_dispatch"])
        self.assertIn("workflows: [release]", on)
        self.assertIn("types: [completed]", on)

    def test_the_site_is_made_when_the_runs_github_job_published_and_never_for_a_preflight(self):
        released = job(self.code, "released")
        for condition in ("github.event_name == 'workflow_run'",
                          "startsWith(github.event.workflow_run.head_branch, 'v')",
                          "!contains(github.event.workflow_run.head_branch, '-preflight')"):
            self.assertIn(condition, released)
        self.assertIn('python3 scripts/pages.py published "$RUN_ID" >> "$GITHUB_OUTPUT"', released)
        self.assertIn("actions: read", released)
        # Not the whole run's conclusion: `verify` may fail after the release is out.
        self.assertNotIn("workflow_run.conclusion", self.code)
        site = job(self.code, "site")
        self.assertIn("needs: released", site)
        for condition in ("!cancelled()", "github.event_name == 'workflow_dispatch'",
                          "needs.released.outputs.published == 'true'"):
            self.assertIn(condition, site)

    def test_a_job_after_site_names_its_own_condition(self):
        self.assertIn("if: ${{ !cancelled() && needs.site.result == 'success' }}", job(self.code, "deploy"))
        self.assertIn("if: ${{ !cancelled() && needs.deploy.result == 'success' }}", job(self.code, "check"))

    def test_no_checkout_leaves_its_token_on_disk(self):
        checkouts = re.findall(r"uses: actions/checkout@.*\n((?:\s{8,}.*\n)*)", self.code)
        self.assertEqual(len(checkouts), 4)
        for after in checkouts:
            self.assertIn("persist-credentials: false", after)

    def test_only_the_deploy_job_may_write_pages_and_it_deploys_through_the_environment(self):
        self.assertRegex(self.code, r"(?m)^permissions: \{\}$")
        deploy = job(self.code, "deploy")
        self.assertIn("pages: write", deploy)
        self.assertIn("id-token: write", deploy)
        self.assertIn("name: github-pages", deploy)
        for other in ("released", "site", "check"):
            self.assertNotIn("pages: write", job(self.code, other))
            self.assertNotIn("id-token", job(self.code, other))

    def test_the_jobs_run_in_order_and_the_last_reads_the_site(self):
        self.assertIn("needs: site", job(self.code, "deploy"))
        self.assertIn("needs: deploy", job(self.code, "check"))
        self.assertIn("python3 scripts/pages.py check", job(self.code, "check"))

    def test_the_check_job_outlasts_the_checks_every_read_hanging(self):
        # Its worst case is the bound pages.py names, with a minute for the checkout:
        # cancelled first, the job would not print what to do next.
        minutes = re.search(r"^    timeout-minutes: (\d+)$", job(self.code, "check"), re.M)
        self.assertIsNotNone(minutes)
        worst = ((pages.TRIES - 1) * pages.WAIT_SECONDS
                 + (pages.TRIES + 1) * pages.READ_SECONDS)
        self.assertEqual(worst, 495)
        self.assertGreaterEqual(int(minutes.group(1)) * 60, worst + 60)

    def test_every_action_is_pinned_to_a_commit_and_names_its_version(self):
        uses = re.findall(r"uses: (.+)", self.code)
        self.assertTrue(uses)
        for use in uses:
            self.assertRegex(use, r"^\S+@[0-9a-f]{40} # v\d+\.\d+\.\d+$")

    def test_no_script_reads_an_input_but_through_its_environment(self):
        for script in re.findall(r"run: (?:\|\n(?:\s{10,}.*\n)+|.*)", self.code):
            self.assertNotIn("${{", script)


if __name__ == "__main__":
    unittest.main()
