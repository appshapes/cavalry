#!/usr/bin/env python3
"""The Python client's version round (spec/client-protocol.md, "Which driver a client
works with"; ADR 0194): a client meets a driver it cannot work with as an error.
`conformance/version-round.sh` starts a driver, writes another version into its counters
file and runs this program, once for a driver of an older build and once for a client of
an older build.

    version.py <the version written> <the counters file's own version>

The program attaches a `cavalry.Client` to the driver at CAVALRY_DIR. It expects
`cavalry.CavalryError` from `cavalry_init` with code `CAVALRY_ERR_COUNTERS`, 109, and
the core's words for the side that is older and for what to do, and prints the refusal.
A failed check prints what failed and exits 1. Python 3.9 standard library only (ADR
0003).
"""

import os
import sys

sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "clients", "python"))
import cavalry  # noqa: E402
from cavalry import _abi  # noqa: E402


def fail(what):
    print(f"conformance/python: version round: {what}", file=sys.stderr)
    sys.exit(1)


def expected_words(written, own):
    """The core's words for a counters file of version `written` read by a program of
    version `own` (cavalry-shm, `CountersError::Version`)."""
    first = f"version {written}, this program reads version {own}"
    if written < own:
        return [first, "the driver of this directory is of an older build of Cavalry than this program",
                "start them from this program's build, the driver first"]
    return [first, "this program is of an older build of Cavalry than the driver of this directory",
            "start them from the driver's build, the driver first"]


def main():
    if len(sys.argv) != 3 or not all(arg.isdigit() for arg in sys.argv[1:]):
        fail("usage: version.py <the version written> <the counters file's own version>")
    written, own = int(sys.argv[1]), int(sys.argv[2])
    if written == own:
        fail(f"the version written, {written}, is the file's own: nothing to refuse")
    try:
        client = cavalry.Client()
    except cavalry.CavalryError as error:
        if error.code != _abi.CAVALRY_ERR_COUNTERS:
            fail(f"{error.function} failed with error {error.code}: {error.message}; expected "
                 f"CAVALRY_ERR_COUNTERS, {_abi.CAVALRY_ERR_COUNTERS}")
        for words in expected_words(written, own):
            if words not in error.message:
                fail(f"{error.function}'s message does not say \"{words}\": {error.message}")
        print(f"conformance/python: version round: a counters file of version {written}: "
              f"{error.function} failed with error {error.code}: {error.message}")
        return
    client.close()
    fail(f"a client attached to a driver whose counters file is of version {written}; this "
         f"client reads version {own}")


if __name__ == "__main__":
    main()
