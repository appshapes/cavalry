#!/usr/bin/env python3
"""Tests of conformance/committed-log-round.sh (work item 566): the function
committed_log_round, against a stub round and made-up files of three members' log's
recordings, read by the real conformance/log-member.sh. No driver, no client, no
network.

What is held: a round that passes runs once; a round that finds its member's log
moved to another recording, the member's file rewritten to name it, runs again beside
the new choice, to another member's recording or to the same member's next one, and
no more than three rounds in all; a refusal of another of the member's recordings
whose member's file did not move fails after that round, since the new choice is the
refused one, and so does a later round's refusal when the file stays as the round
before left it; a refusal that names another member, and any other failure, fail
after one round. Each failure prints what the members said.

Standard library only; `just test-scripts` runs it.
"""
import os
import struct
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# The stub round: what committed_log_round runs with the member's driver directory, its id
# and the recording's id. It appends "<member> <recording>" to the file STUB_CALLS names
# and does what the mode for that call says, the modes in STUB_MODES, one per call, the
# last repeated: pass; moved, which rewrites the member's file to name the next recording
# from 0 and refuses as the round does; moved-away, which gives the member's file a
# recording below its live one, so that log-member.sh chooses another member, and
# refuses; stayed, which refuses the same way with the file as it is; other-member, which
# refuses naming another member; and fail, a failure of another kind.
STUB = r'''
import os, struct, sys
directory, member, recording = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
with open(os.environ["STUB_CALLS"], "a", encoding="utf-8") as calls:
    calls.write(f"{member} {recording}\n")
n = sum(1 for _ in open(os.environ["STUB_CALLS"], encoding="utf-8"))
modes = os.environ["STUB_MODES"].split()
mode = modes[min(n, len(modes)) - 1]
print(f"stub: round {n} beside member {member}, recording {recording}, {mode}", flush=True)

def write(live, start, entries):
    path = os.path.join(directory, f"log-recordings-{member}")
    with open(path + ".tmp", "wb") as out:
        out.write(b"CVLYLREC" + struct.pack("<iiqqi4x", 0, member, live, start, len(entries)))
        for entry in entries:
            out.write(struct.pack("<qqq", *entry))
    os.replace(path + ".tmp", path)

def refuse(other_member, other_recording):
    sys.exit(f"the log is member {other_member}'s recording {other_recording}, "
             f"not member {member}'s recording {recording}")

if mode == "pass":
    sys.exit(0)
if mode == "moved":
    write(recording + 1, 0, [])
    refuse(member, recording + 1)
if mode == "moved-away":
    write(recording + 2, 4096, [(recording + 1, 0, 8192)])
    refuse(member, recording + 1)
if mode == "stayed":
    refuse(member, recording + 1)
if mode == "other-member":
    refuse((member + 1) % 3, recording)
sys.exit("a log opened at 0 began at 32 with bound 0")
'''


class CommittedLogRound(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        tmp = Path(self.tmp.name).resolve()
        self.cluster = tmp / "cluster"
        for member in range(3):
            directory = self.cluster / f"member-{member}"
            directory.mkdir(parents=True)
            header = b"CVLYLREC" + struct.pack("<iiqqi4x", 0, member, 0, 0, 0)
            (directory / f"log-recordings-{member}").write_bytes(header)
            (self.cluster / f"member-{member}.out").write_text(
                f"member {member} said this\n", encoding="utf-8")
        self.stub = tmp / "stub.py"
        self.stub.write_text(STUB, encoding="utf-8")
        self.calls = tmp / "calls"

    def run_round(self, *modes):
        """Runs committed_log_round over the stub from the repository's root, as a runner
        does; returns its status, standard output and standard error, and the rounds the
        stub ran, each as "<member> <recording>"."""
        env = {**os.environ, "STUB_CALLS": str(self.calls), "STUB_MODES": " ".join(modes)}
        run = subprocess.run(
            ["bash", "-c", '. conformance/committed-log-round.sh; committed_log_round stub StubRound "$@"',
             "bash", str(self.cluster), sys.executable, "-I", str(self.stub)],
            cwd=ROOT, env=env, capture_output=True, text=True, timeout=120)
        calls = self.calls.read_text(encoding="utf-8").split("\n")[:-1] if self.calls.exists() else []
        return run.returncode, run.stdout, run.stderr, calls

    def assert_members_said(self, err):
        for member in range(3):
            self.assertIn(f"member {member} said this", err)

    def test_a_round_that_passes_runs_once(self):
        status, out, err, calls = self.run_round("pass")
        self.assertEqual((status, calls), (0, ["1 0"]), err)
        self.assertIn("run StubRound beside member 1, recording 0 (round 1 of at most 3)", out)
        self.assertIn("stub: round 1 beside member 1, recording 0, pass", out)

    def test_a_log_moved_once_runs_again_beside_the_new_recording(self):
        status, out, err, calls = self.run_round("moved", "pass")
        self.assertEqual((status, calls), (0, ["1 0", "1 1"]), err)
        self.assertIn("the log is member 1's recording 1, not member 1's recording 0", err)
        self.assertIn("choosing again", err)
        self.assertIn("(round 2 of at most 3)", out)

    def test_a_log_moved_below_another_recording_runs_again_beside_another_member(self):
        status, out, err, calls = self.run_round("moved-away", "pass")
        self.assertEqual((status, calls), (0, ["1 0", "0 0"]), err)

    def test_a_log_moved_every_time_fails_after_three_rounds(self):
        status, out, err, calls = self.run_round("moved")
        self.assertEqual((status, calls), (1, ["1 0", "1 1", "1 2"]), err)
        self.assertIn("three rounds out of three", err)
        self.assert_members_said(err)

    def test_a_refusal_whose_member_file_did_not_move_fails_after_one_round(self):
        status, out, err, calls = self.run_round("stayed")
        self.assertEqual((status, calls), (1, ["1 0"]), err)
        self.assertIn("StubRound refused member 1's recording 0, and the member's file of its log's "
                      "recordings still names that recording as its log at 0", err)
        self.assertIn("the client's error or the core's", err)
        self.assert_members_said(err)

    def test_a_later_refusal_whose_member_file_did_not_move_fails_after_that_round(self):
        status, out, err, calls = self.run_round("moved", "stayed")
        self.assertEqual((status, calls), (1, ["1 0", "1 1"]), err)
        self.assertIn("StubRound refused member 1's recording 1, and the member's file", err)
        self.assert_members_said(err)

    def test_a_refusal_that_names_another_member_fails_after_one_round(self):
        status, out, err, calls = self.run_round("other-member")
        self.assertEqual((status, calls), (1, ["1 0"]), err)
        self.assertIn("StubRound failed beside member 1", err)
        self.assertNotIn("choosing again", err)
        self.assert_members_said(err)

    def test_another_failure_fails_after_one_round(self):
        status, out, err, calls = self.run_round("fail")
        self.assertEqual((status, calls), (1, ["1 0"]), err)
        self.assertIn("a log opened at 0 began at 32 with bound 0", err)
        self.assertIn("StubRound failed beside member 1", err)
        self.assert_members_said(err)


if __name__ == "__main__":
    unittest.main()
