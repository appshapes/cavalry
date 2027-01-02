#!/usr/bin/env python3
"""Tests of scripts/agent-work.py, the look for an app's work in a tree before its run on
`kip` (ADR 0228), on repositories made for each test.

Run by `just test` through `test-scripts`. Python 3.9 standard library (ADR 0003).
"""

import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent / "agent-work.py"
AGENT = ("claude[bot]", "41898282+claude[bot]@users.noreply.github.com")
PERSON = ("A Person", "person@example.com")
NO_SETTINGS = {"GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_SYSTEM": os.devnull}
WRITTEN = "let clock = Clock::build(&dir, 3)?;"


class AgentWork(unittest.TestCase):
    """Each test has an origin with `master` and a checkout of it."""

    def setUp(self):
        made = tempfile.TemporaryDirectory()
        self.addCleanup(made.cleanup)
        self.origin = Path(made.name) / "origin.git"
        self.here = Path(made.name) / "here"
        subprocess.run(["git", "init", "-q", "--bare", str(self.origin)], check=True)
        subprocess.run(["git", "init", "-q", "-b", "master", str(self.here)], check=True)
        self.git("remote", "add", "origin", str(self.origin))
        self.commit(PERSON, "src/main.rs", "fn main() {}\n", "1: Begin")
        self.git("push", "-q", "origin", "master")

    def git(self, *arguments, author=PERSON):
        """Runs git in the checkout as an author, with no configuration of the machine's."""
        names = {"GIT_AUTHOR_NAME": author[0], "GIT_AUTHOR_EMAIL": author[1],
                 "GIT_COMMITTER_NAME": author[0], "GIT_COMMITTER_EMAIL": author[1]}
        subprocess.run(["git", *arguments], cwd=self.here, check=True,
                       capture_output=True, env={**os.environ, **NO_SETTINGS, **names})

    def carry_over(self, path="tests/moved.rs"):
        """A session's commit, on a branch of its own, with the agent's line in it."""
        self.git("switch", "-q", "-c", "another", "master")
        self.commit(PERSON, path, f"{WRITTEN}\n", "2: Take the clock along")

    def commit(self, author, path, text, subject):
        """Writes a file and commits it as its author."""
        file = self.here / path
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(text, encoding="utf-8")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", subject, author=author)

    def pull_request(self, number, author, text):
        """A pull request with one commit, and the checkout back on `master`."""
        self.git("switch", "-q", "-c", f"pull-{number}", "master")
        self.commit(author, "tests/clock.rs", text, f"{number}: Show the clock")
        self.git("push", "-q", "origin", f"HEAD:refs/pull/{number}/head")
        self.git("switch", "-q", "master")

    def look(self, *arguments, folder="."):
        """The script's exit code and everything it said."""
        done = subprocess.run([sys.executable, str(SCRIPT), *arguments],
                              cwd=self.here / folder, capture_output=True, text=True,
                              env={**os.environ, **NO_SETTINGS})
        return done.returncode, done.stdout + done.stderr

    def test_work_that_a_session_carried_over_under_its_own_name_is_found(self):
        """The case of 2027-01-02: the agent's fix of one pull request, in a commit of a
        session's on another branch."""
        self.pull_request(1, AGENT, f"use clock;\n    {WRITTEN}\n")
        self.carry_over()
        code, said = self.look()
        self.assertEqual(code, 1, said)
        self.assertIn("1: Show the clock", said)
        self.assertIn("tests/clock.rs: 1 lines", said)
        self.assertIn(WRITTEN, said)

    def test_it_looks_at_the_whole_tree_from_a_folder_below_the_top(self):
        self.pull_request(1, AGENT, f"{WRITTEN}\n")
        self.carry_over()
        code, said = self.look(folder="src")
        self.assertEqual(code, 1, said)

    def test_no_setting_of_the_users_makes_it_silent(self):
        """Each of these changes what `git grep` or `git log` prints."""
        self.pull_request(1, AGENT, f"{WRITTEN}\n")
        self.carry_over()
        for name, value in (("grep.lineNumber", "true"), ("grep.column", "true"),
                            ("grep.patternType", "fixed"), ("color.ui", "always"),
                            ("diff.noprefix", "true"), ("diff.mnemonicPrefix", "true"),
                            ("log.showSignature", "true"), ("log.diffMerges", "off")):
            with self.subTest(name):
                self.git("config", name, value)
                code, said = self.look()
                self.git("config", "--unset", name)
                self.assertEqual(code, 1, said)
                self.assertIn("  tests/clock.rs: 1 lines", said)

    def test_a_setting_that_looks_below_one_folder_alone_makes_it_silent_nowhere(self):
        self.pull_request(1, AGENT, f"{WRITTEN}\n")
        self.carry_over()
        self.git("config", "diff.relative", "true")
        code, said = self.look(folder="src")
        self.assertEqual(code, 1, said)

    def test_a_file_that_an_attribute_calls_binary_is_looked_at(self):
        self.pull_request(1, AGENT, f"{WRITTEN}\n")
        self.carry_over()
        self.commit(PERSON, ".gitattributes", "*.rs binary\n", "2: Hide the sources")
        code, said = self.look()
        self.assertEqual(code, 1, said)

    def test_the_agents_work_that_is_on_a_branch_alone_is_found(self):
        self.pull_request(1, PERSON, "let nothing = of_the_agents();\n")
        self.git("switch", "-q", "-c", "agents", "master")
        self.commit(AGENT, "tests/clock.rs", f"{WRITTEN}\n", "3: Show the clock")
        self.git("push", "-q", "origin", "agents")
        self.carry_over()
        code, said = self.look()
        self.assertEqual(code, 1, said)

    def test_a_persons_commit_that_the_agent_amended_is_found(self):
        self.pull_request(1, PERSON, "let nothing = of_the_agents();\n")
        self.git("switch", "-q", "-c", "another", "master")
        self.commit(PERSON, "tests/clock.rs", "let clock = none_yet();\n", "2: Begin")
        (self.here / "tests" / "clock.rs").write_text(f"{WRITTEN}\n", encoding="utf-8")
        self.git("commit", "-q", "-a", "--amend", "--no-edit", author=AGENT)
        code, said = self.look()
        self.assertEqual(code, 1, said)

    def test_work_that_landed_and_was_replaced_on_master_since_is_not_named(self):
        """A branch that was cut while the lines stood on `master` still has them."""
        self.pull_request(1, AGENT, f"{WRITTEN}\n")
        self.commit(PERSON, "tests/clock.rs", f"{WRITTEN}\n", "1: Show the clock (#1)")
        self.git("branch", "another")
        self.commit(PERSON, "tests/clock.rs", "let clock = a_better_one();\n", "3: Mend it")
        self.git("push", "-q", "origin", "master")
        code, said = self.look("another")
        self.assertEqual(code, 0, said)

    def test_the_agents_own_commit_on_a_branch_is_found_before_it_has_a_pull_request(self):
        self.pull_request(1, PERSON, "let nothing = of_the_agents();\n")
        self.git("switch", "-q", "-c", "another")
        self.commit(AGENT, "tests/clock.rs", f"{WRITTEN}\n", "2: Fix the clock")
        code, said = self.look("another")
        self.assertEqual(code, 1, said)

    def test_what_the_agent_resolved_in_a_merge_is_found(self):
        self.pull_request(1, PERSON, "let nothing = of_the_agents();\n")
        self.git("switch", "-q", "-c", "another")
        self.commit(PERSON, "src/other.rs", "mod other_things;\n", "2: Add a file")
        self.git("switch", "-q", "-c", "side", "master")
        self.commit(PERSON, "src/side.rs", "mod side_things;\n", "3: Add another")
        self.git("merge", "-q", "--no-commit", "--no-ff", "another")
        (self.here / "src" / "main.rs").write_text(f"{WRITTEN}\n", encoding="utf-8")
        self.git("add", "-A")
        self.git("commit", "-q", "-m", "Merge another", author=AGENT)
        code, said = self.look()
        self.assertEqual(code, 1, said)

    def test_a_persons_work_is_not_named(self):
        self.pull_request(1, PERSON, f"{WRITTEN}\n")
        self.git("switch", "-q", "-c", "another", "pull-1")
        code, said = self.look()
        self.assertEqual(code, 0, said)
        self.assertIn("holds no line", said)

    def test_work_that_is_on_master_is_not_named(self):
        self.pull_request(1, AGENT, f"{WRITTEN}\n")
        self.commit(PERSON, "tests/clock.rs", f"{WRITTEN}\n", "1: Show the clock (#1)")
        self.git("push", "-q", "origin", "master")
        code, said = self.look()
        self.assertEqual(code, 0, said)

    def test_work_that_is_not_in_the_tree_is_not_named(self):
        self.pull_request(1, AGENT, f"{WRITTEN}\n")
        code, said = self.look()
        self.assertEqual(code, 0, said)

    def test_a_remote_with_no_pull_request_is_no_answer(self):
        """A clone of a clone has no pull request in its origin. Silence there would read
        as "none found"."""
        code, said = self.look()
        self.assertEqual(code, 2, said)
        self.assertIn("gave no pull request", said)

    def test_a_commit_that_is_not_there_is_no_answer(self):
        code, said = self.look("no-such-branch")
        self.assertEqual(code, 2, said)


if __name__ == "__main__":
    unittest.main()
