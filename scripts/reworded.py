#!/usr/bin/env python3
"""List each sentence that the rewording of a decision record took out and that named no
product (ADR 0203, "The two steps"; work item 811).

    python3 scripts/reworded.py 0046 0051      the records, by number
    python3 scripts/reworded.py                every record of `REWORDED` that changed

`scripts/lint-docs.py` holds a passage that named no product as it stood. In a passage
that did name one, a sentence of Cavalry's own can go with the others, and no check can
say whether it had to. This script shows those sentences to whoever writes the edit and to
the second reader. It decides nothing, and it is no gate: it ends with 0 when it lists some.

A sentence is listed when less than 6 in 10 of its runs of four words are in the record
now. Each record is read against its text at `UNWORDED`, as the gate reads it. The last
share of work item 811 takes this script away with `REWORDED`.

Python 3.9 standard library and `git` (ADR 0003).
"""

from __future__ import annotations

import importlib.util
import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
WORD = re.compile(r"[\w./:-]+")
SENTENCE_END = re.compile(r"(?<=[.;:])\s+(?=[A-Z`*a-z])")
KEPT = 0.6


def load():
    spec = importlib.util.spec_from_file_location("lint_docs", HERE / "lint-docs.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def gone(before: list[str], after: str, named) -> list[str]:
    """The sentences of the blocks `before` that named no product and are not in `after`."""
    words = lambda text: WORD.findall(text)
    now = " " + " ".join(words(after)) + " "
    out = []
    for block in before:
        for sentence in SENTENCE_END.split(block.strip()):
            have = words(sentence)
            if not have or named(sentence):
                continue
            runs = [" ".join(have[i:i + 4]) for i in range(max(1, len(have) - 3))]
            if sum(f" {run} " in now for run in runs) < KEPT * len(runs):
                out.append(sentence)
    return out


def main(argv: list[str]) -> int:
    lint = load()
    names = lint.script("lint-names")
    find = names.finder(names.NAMES)
    named = lambda text: bool(names.read("", text, find))
    numbers = argv or sorted(lint.REWORDED)
    count = 0
    for number in numbers:
        path = next((p for p in lint.DECISIONS.glob(f"{number}-*.md")), None)
        before = path and lint.record_at(lint.UNWORDED, lint.rel(path))
        if not before:
            print(f"reworded: there is no record {number}, here or at {lint.UNWORDED}: name a record by its "
                  "four digits, and fetch the whole history", file=sys.stderr)
            return 2
        for sentence in gone(lint.blocks(before), path.read_text(encoding="utf-8"), named):
            print(f"{number}: {sentence}")
            count += 1
    print(f"reworded: {count} sentence(s) that named no product are gone from {len(numbers)} record(s): "
          "each must have been about the other product")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
