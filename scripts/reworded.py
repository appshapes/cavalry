#!/usr/bin/env python3
"""Read the rewording of a decision record in the working tree: what it broke, and each
sentence that it took out and that named no product (ADR 0203, "The two steps"; work item
811).

    python3 scripts/reworded.py 0046 0051      the records, by number
    python3 scripts/reworded.py                every record of `REWORDED` that changed

Each line begins with the record's number. One that goes on with `BROKEN` is a finding that
the gate, `reworded` in scripts/lint-docs.py, has too: a passage that named no product
changed or went, say. The gate reads an Accepted record alone, and this script reads one
of any status. It ends with 1 when there is one, and with 2 when a record cannot be read.

The other lines are for whoever writes the edit and for the second reader, and they do not
fail the script. In a passage that named a product, a sentence of Cavalry's own can go
with the others, and no check can say whether it had to. So the script prints

    fewer      where a run of passages that named a product has fewer passages now: how
               many there were and are, and how each that there was begins
    numbers    the numbers of such a run that are not in its place now
    list       a passage before a list or a table that named a product, when the first
               item stands: read whether the list is still of what the passage says
    gone       a sentence that named no product and is gone

A decision whose own sentence named the product, "Wait 5 s, as X does.", shows in the
first two alone, and in neither when it has no number and another passage took its place.

A sentence is listed when less than 6 in 10 of its runs of four words are in the record
now. Each record is read against its text at `UNWORDED`, as the gate reads it. The
change that takes `REWORDED` away takes this script with it (work item 811).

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


def left(pairs: list[tuple], lint) -> list[str]:
    """For each run of blocks that named a product and what stands in its place: that it has
    fewer blocks, the numbers that left it, each once and in the order they stood, and that
    it leads to a list or a table that stands."""
    out, number, mark = [], lint.NUMBER, lambda block: lint.kind(block)[1]
    for was, now, then in pairs:
        if was and then and not mark(was[-1]) and mark(then)[:1] in tuple("-*+|0123456789"):
            out.append(f"list: {was[-1].strip()[-70:]!r} is now {now[-1].strip()[-70:] if now else ''!r}, before "
                       f"{then.strip()[:50]!r}")
        if len(now) < len(was):
            out.append(f"fewer: {len(was)} passage(s), now {len(now)}: "
                       + " / ".join(repr(block.strip()[:70]) for block in was))
        have = set(number.findall(" ".join(now)))
        went = [n for n in dict.fromkeys(number.findall(" ".join(was))) if n not in have]
        if went:
            out.append(f"numbers: {' '.join(went)}: from {was[0].strip()[:70]!r}")
    return out


def main(argv: list[str]) -> int:
    lint = load()
    names = lint.script("lint-names")
    find = names.finder(names.NAMES)
    named = lambda text: bool(names.read("", text, find))
    numbers = argv or sorted(lint.REWORDED)
    count = broken = 0
    for number in numbers:
        path = next((p for p in lint.DECISIONS.glob(f"{number}-*.md")), None)
        before = path and lint.record_at(lint.UNWORDED, lint.rel(path))
        if not before:
            print(f"reworded: there is no record {number}, here or at {lint.UNWORDED}: name a record by its "
                  "four digits, and fetch the whole history", file=sys.stderr)
            return 2
        after = path.read_text(encoding="utf-8")
        if after == before:
            continue
        for broke in lint.reworded_since(lint.rel(path), after, lint.record_names(None)):
            print(f"{number}: BROKEN: {broke}")
            broken += 1
        then = lint.record_names(lint.UNWORDED)
        pairs, _ = lint.stretches(lint.rel(path), lint.by_number(before, then),
                                  lint.by_number(after, lint.record_names(None)), named)
        for line in left(pairs, lint):
            print(f"{number}: {line}")
        for sentence in gone(lint.blocks(before), after, named):
            print(f"{number}: gone: {sentence}")
            count += 1
    print(f"reworded: {len(numbers)} record(s), {broken} broken rule(s), {count} sentence(s) gone that named no "
          "product: each must have been about the other product")
    return 1 if broken else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
