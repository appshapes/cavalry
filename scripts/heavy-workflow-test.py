#!/usr/bin/env python3
"""Tests of where the heavy tests run (ADR 0183; work item 553): `ci.yml`'s gates job
runs `just test-light` and not `just test`, and `heavy.yml`
runs `just test` on the self-hosted runner `kip`, each night and by hand, at a commit
that a hosted job read from a branch's name. `kip` is a machine of our own on a public
repository. Two settings of GitHub's keep a stranger's code off it, the approval a
fork's pull request waits for and the runner group's list of workflows, and no test
here can read them (ADR 0183, Decision 7). The tests hold the file's own part: no pull
request and no push starts the workflow, the token reads and nothing else and is not
left in the checkout, an input reaches a command through the environment alone, and
every action is pinned to a commit.

The workflows are read as text, since Python's standard library reads no YAML.

Run by `just test` through `test-scripts`. Python 3.9 standard library (ADR 0003).
"""

import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CI = ROOT / ".github" / "workflows" / "ci.yml"
HEAVY = ROOT / ".github" / "workflows" / "heavy.yml"
JUSTFILE = ROOT / "justfile"
PAGES = (ROOT / "docs" / "how-to" / "read-the-nightly-run-of-the-heavy-tests.md",
         ROOT / ".claude" / "skills" / "next-task" / "SKILL.md")


def code_of(path):
    """A workflow's lines that are not comments: a comment says what the job does not
    do, in the very words a test looks for."""
    return "\n".join(line for line in path.read_text(encoding="utf-8").splitlines()
                     if not line.lstrip().startswith("#")) + "\n"


def block(code, key):
    """A top-level key of a workflow with everything under it, as it stands."""
    found = re.search(rf"^{key}:.*\n(?:[ \t]+.*\n|\n)*", code, re.M)
    if found is None:
        raise AssertionError(f"the workflow has no top-level key `{key}`")
    return found.group(0).rstrip("\n") + "\n"


def job(code, name):
    """One job of a workflow with everything under it."""
    found = re.search(rf"^  {name}:\n(?:(?:    .*|)\n)*", block(code, "jobs"), re.M)
    if found is None:
        raise AssertionError(f"the workflow has no job `{name}`")
    return found.group(0)


def commands(code):
    """Every command a workflow runs: the `run:` lines, and the lines of each `run: |`
    block."""
    lines = []
    block_indent = None
    for line in code.splitlines():
        indent = len(line) - len(line.lstrip())
        if block_indent is not None:
            if line.strip() and indent <= block_indent:
                block_indent = None
            else:
                lines.append(line.strip())
                continue
        found = re.match(r"\s*(?:- )?run: (.*)$", line)
        if found:
            if found.group(1).strip() == "|":
                block_indent = indent
            else:
                lines.append(found.group(1).strip())
    return [line for line in lines if line]


class Ci(unittest.TestCase):
    def setUp(self):
        self.commands = commands(code_of(CI))

    def test_the_hosted_job_runs_the_light_tests_and_not_every_test(self):
        self.assertIn("just test-light", self.commands)
        every = [line for line in self.commands if re.match(r"just test(\s|$)", line)]
        self.assertEqual(every, [], "`just test` runs the heavy tests, which run on kip and not on a hosted "
                                    "runner (ADR 0183)")

    def test_the_hosted_job_runs_the_harness_as_its_count_of_allocations(self):
        """The harness fails on an allocation in a measured loop, a C ABI's row among
        them: with the C ABI's allocation test a heavy test, it is the count through
        the C ABI that a pull request has (ADR 0183, Decision 2). Nothing compares its
        numbers there, so no `bench-compare` runs."""
        self.assertEqual([line for line in self.commands if line.startswith("just bench")],
                         ["just bench --messages 5000000"])

    def test_the_gates_that_stay_are_each_a_step(self):
        for gate in ("just lint", "just conformance", "just loom", "just miri", "just docs", "just lint-docs",
                     "just quickstart", "just package", "just replay-check"):
            self.assertIn(gate, self.commands)

    def test_the_throttle_by_a_cgroup_stays_on_the_one_runner_that_has_one(self):
        """`kip` and a Mac throttle a member by stopping its process; the hosted Linux
        runner is where the kernel does it, so the step stays there, and its recipe
        fails when no cgroup was used."""
        self.assertIn("just throttle-cgroup", self.commands)
        recipe = re.search(r"^throttle-cgroup:\n(?:    .*\n)+", JUSTFILE.read_text(encoding="utf-8"), re.M).group(0)
        self.assertIn("cargo test -p cavalry-raft --test throttle", recipe)
        self.assertIn('grep -q -F "was throttled by its cgroup"', recipe)


class Heavy(unittest.TestCase):
    def setUp(self):
        self.code = code_of(HEAVY)

    def test_it_runs_each_night_and_by_hand_and_for_nothing_else(self):
        """No pull request and no push: either would run a branch's code on `kip`
        without a person of the repository having named the branch."""
        self.assertEqual(re.findall(r"^  (\w+):", block(self.code, "on"), re.M), ["schedule", "workflow_dispatch"])
        self.assertNotIn("pull_request", self.code)

    def test_it_has_one_schedule_once_a_day(self):
        found = re.findall(r"- cron: '(\d+) (\d+) \* \* \*'", self.code)
        self.assertEqual(len(found), 1, "heavy.yml has one schedule, at one minute of one hour of every day")
        self.assertEqual(len(re.findall(r"cron:", self.code)), 1)

    def test_the_pages_give_the_time_the_schedule_gives(self):
        minute, hour = re.search(r"- cron: '(\d+) (\d+) \* \* \*'", self.code).groups()
        when = f"{int(hour):02d}:{int(minute):02d} UTC"
        for path in PAGES:
            self.assertIn(when, path.read_text(encoding="utf-8"),
                          f"{path.name} says when the night's run starts, and the schedule says {when}")

    def test_it_holds_a_token_that_reads_and_no_secret(self):
        self.assertEqual(block(self.code, "permissions"), "permissions:\n  contents: read\n")
        self.assertNotIn("secrets", self.code)
        self.assertEqual(re.findall(r"^ +permissions:(.*)$", self.code, re.M), [" {}"],
                         "one job narrows the token to nothing, and none widens it")
        self.assertIn("    permissions: {}\n", job(self.code, "tree"))
        self.assertIn("          persist-credentials: false\n", job(self.code, "heavy"),
                      "the checkout on kip leaves no token where a test could read it")

    def test_its_jobs_are_the_read_of_the_branch_and_the_tests_on_kip(self):
        jobs = block(self.code, "jobs")
        self.assertEqual(re.findall(r"^  ([\w-]+):\n", jobs, re.M), ["tree", "heavy"])
        self.assertIn("    runs-on: ubuntu-24.04\n", job(self.code, "tree"))
        heavy = job(self.code, "heavy")
        self.assertIn("    runs-on: [self-hosted, kip-linux]\n", heavy)
        self.assertIn("    needs: tree\n", heavy)
        self.assertEqual(re.findall(r"^    name: (.+)$", jobs, re.M), ["tree", "heavy (kip)"],
                         "no job here carries the name of a check that `ci` reports")

    def test_kip_checks_out_the_commit_the_hosted_job_found_and_no_other(self):
        heavy = job(self.code, "heavy")
        self.assertEqual(re.findall(r"^\s+ref: (.+)$", heavy, re.M), ["${{ needs.tree.outputs.sha }}"])
        tree = job(self.code, "tree")
        self.assertIn("          BRANCH: ${{ inputs.branch || 'master' }}\n", tree)
        self.assertIn("''|*[!A-Za-z0-9._/-]*)", tree, "a name with a pattern's characters is refused")
        self.assertIn('git ls-remote --heads "$REPOSITORY" "refs/heads/$BRANCH"', tree)

    def test_no_input_is_part_of_a_commands_text(self):
        """An expression inside a `run` is pasted into the script before the shell
        reads it: an input there would be a command. Inputs come by the environment."""
        for line in commands(self.code):
            self.assertNotIn("${{", line, f"`{line}` holds an expression; pass it through `env:`")

    def test_the_night_runs_every_test(self):
        ran = commands(job(self.code, "heavy"))
        self.assertEqual([line for line in ran if "just " in line], ["nice -n 10 just test --no-fail-fast"])
        self.assertIn('nice -n 10 scripts/test-times.sh "$TIMES" $ARGUMENTS', ran)
        self.assertIn("set -f", ran, "file name expansion is off before the arguments are split")

    def test_the_night_and_a_hold_run_four_tests_at_a_time(self):
        """One setting for both steps, so that a test is held to twenty runs as the
        night runs it, and neither command names a number of its own."""
        heavy = job(self.code, "heavy")
        self.assertIn("    env:\n", heavy)
        self.assertEqual(re.findall(r"^      RUST_TEST_THREADS: (\S+)$", heavy, re.M), ["4"])
        self.assertNotIn("--test-threads", self.code)

    def test_a_runs_name_says_what_it_ran(self):
        name = block(self.code, "run-name")
        self.assertRegex(name, r'^run-name: "\$\{\{ [^"]+ \}\}"\n$',
                         "in double quotes: its colon and space would end a value that is not quoted")
        self.assertIn("format('every test at {0}', inputs.branch || 'master')", name)
        self.assertIn("inputs.arguments && format('{0} times at {1}: {2}', inputs.times, inputs.branch, "
                      "inputs.arguments)", name)

    def test_one_of_the_two_steps_runs_and_never_both(self):
        self.assertEqual(re.findall(r"^        if: (.+)$", job(self.code, "heavy"), re.M),
                         ["${{ inputs.arguments == '' }}", "${{ inputs.arguments != '' }}"])

    def test_every_action_is_pinned_to_a_commit(self):
        uses = re.findall(r"uses: (\S+)", self.code)
        self.assertEqual(len(uses), 3)
        for action in uses:
            self.assertRegex(action, r"^[\w./-]+@[0-9a-f]{40}$")

    def test_one_run_at_a_time_and_a_waiting_run_is_not_cancelled(self):
        """The group carries the ref of the workflow's copy: a branch's copy, which
        the runner group gives no runner, waits a day in a group of its own and holds
        no place that a night's run needs."""
        self.assertEqual(block(self.code, "concurrency"),
                         "concurrency:\n  group: heavy-${{ github.ref }}\n  cancel-in-progress: false\n")


class Justfile(unittest.TestCase):
    def setUp(self):
        self.text = JUSTFILE.read_text(encoding="utf-8")

    def test_the_light_tests_are_the_scripts_selection_after_the_scripts_own_tests(self):
        self.assertIn("\ntest-light: test-scripts\n    python3 scripts/test-light.py\n", self.text)

    def test_lint_checks_the_list_of_the_heavy_tests(self):
        self.assertIn("\nlint-tests:\n    python3 scripts/test-light.py --check\n", self.text)
        lint = re.search(r"^lint: (.+)$", self.text, re.M).group(1).split()
        self.assertIn("lint-tests", lint)

    def test_every_test_is_still_one_command_of_the_whole_workspace(self):
        self.assertIn("\ntest *ARGS: test-scripts\n    cargo test --workspace --exclude cavalry-bench "
                      "--exclude cavalry-conformance {{ARGS}}\n    cargo test -p cavalry-bench {{ARGS}}\n", self.text)


if __name__ == "__main__":
    unittest.main()
