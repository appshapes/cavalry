# 0010. Validate every peer-written field of a shared-memory layout before using it

- **Status:** Accepted
- **Date:** 2026-10-11
- **Invariants affected:** 1, 2, 3, 4
- **Supersedes:** none

## Context

The driver and every client on a host map the same files: the log buffers, the
counters file, and the command and event buffers between a client and the driver
conductor. In each layout some fields are written by one side and read by the
other: a publisher writes a term's tail, a subscriber writes its position, the
driver writes limits and counters, the creator writes the header. `cavalry-shm` is
one of the two crates where `unsafe` is permitted, and a pointer or an index derived
from a value another process wrote is undefined behaviour the moment that value is
out of range. The driver runs for months and outlives every client; a client may be
a buggy binding, a process of another user with access to the file, or an attacker.
`docs/explanation/why-cavalry.md` sells memory safety as a compliance feature.

A layout can be read by a model that trusts its peers. That model checks the term length
and the page size when a log is mapped, caps an unpacked term offset at the term length,
and stops reading at a non-positive frame length, and otherwise assumes the client and
the driver were deployed by the same team.

A forged field shows the failure class. With a reader position forged in the last seven
bytes of a term and a frame length near the maximum, a subtraction wraps to about 4 GiB
and the consumer is handed a slice reaching about 2 GiB past the mapping. The discipline
that closes it validates the header when attaching, checks the object's size before
mapping it, re-reads the header through the final mapping, and validates both positions
before every pointer derivation. The failure path can still be a flaw: when a corrupt
header makes a poll return zero frames, that is the answer an empty channel gives, with
no error and no counter.

## Decision

Every shared-memory layout in `spec/` carries a table with one row per field: who
writes it, who reads it, and the bound the reader checks before using it. A reader
treats every field its peer can write as untrusted input. The checks are: the
header's magic and version before anything else, read through the final mapping;
each length a power of two within the spec's minimum and maximum; the object's size
from `fstat` at least the size the lengths imply, before the mapping is made; a
header re-read through the final mapping that must equal the probe; positions in
order, within the layout's span, and frame-aligned, before each claim and each poll;
and a frame length within the bytes left in its term before a slice is formed. A
check that fails increments a counter named for the layout and the field, returns an
error code to the caller that says which field failed, and never returns "no data".
The conductor acts on the counter by marking the client's image unavailable or
evicting the client, and `cavalry doctor` explains the counter and names this page.
The creator of a layout writes its header last with a release store, and a reader
acquires the magic before reading the rest. The checks are integer compares with no
syscall, no allocation and no lock on the per-message path; `fstat` runs once at
attach. Debug builds add assertions on the same bounds. The spec names the bounds;
the code copies them from the spec, never the other way round.

## Alternatives considered

- **Trust peers.** Lost: Cavalry's driver is a shared service that outlives its clients
  and is marketed on memory safety; a client bug must not be a driver crash or an
  out-of-bounds read of another client's stream.
- **Validate in debug builds only.** Lost: the cost is a handful of compares, and
  the forged value arrives in production.
- **Validate at attach only.** Lost: positions and lengths change on every message; the
  forged field above is a position, not a header field.
- **Report corruption as "no data".** Lost: a reader would spin forever with nothing in
  the counters file to explain it, against invariants 1 and 4.
- **Abort the driver on the first bad value.** Lost: invariant 3 says the driver
  degrades and does not fall over; the conductor evicts the client instead.
- **Checksums over the header.** Lost as a substitute: a checksum detects
  corruption but not a hostile peer that recomputes it, and it costs more than the
  compares; it can be added to a layout's header later without changing this
  decision.

## Evidence

- Measured on 2026-10-11 with `just bench` against `just bench-unchecked` (ADR 0015),
  the same harness with the tail check and the frame checks built out, on both CI
  runners at commit a2fe613, run 38170750453, 1,000,000 messages after 100,000 warm-up,
  32-byte bodies, 4 MiB terms, checked against unchecked:

  | runner | benchmark | p50 ns | p99 ns | p99.99 ns | max ns |
  | --- | --- | --- | --- | --- | --- |
  | Linux x86_64, 4 vCPU | claim_commit_32_exclusive | 50 vs 40 | 90 vs 80 | 2,725 vs 2,495 | 26,703 vs 28,815 |
  | Linux x86_64, 4 vCPU | one_way_32_exclusive | 260 vs 250 | 992 vs 370 | 16,399 vs 17,327 | 26,911 vs 29,023 |
  | macOS aarch64, 6 vCPU | claim_commit_32_exclusive | 83 vs 84 | 167 vs 208 | 9,255 vs 11,375 | 2,014,207 vs 412,927 |
  | macOS aarch64, 6 vCPU | one_way_32_exclusive | 125 vs 167 | 4,295 vs 2,667 | 139,775 vs 128,063 | 2,015,231 vs 413,695 |

  The spread between two checked runs on the same runner is wider than any of these
  differences: Linux claim_commit_32_exclusive was p50 30 ns and p99.99 2,215 ns in run
  38170347896 (commit 984cb71) and p50 50 ns and p99.99 2,725 ns in run 38170750453. The
  unchecked build is not consistently faster at any percentile on either runner, and
  the macOS unchecked exclusive run saw 174,260 back-pressure retries where the checked
  run saw 16, the runner's own scheduling noise. The checks are integer compares and
  cost nothing the harness can see at p50 or p99.99 on either runner. Accepted on that;
  `just bench-unchecked` keeps running in CI so the number stays watched.

## Consequences

Easier: a client cannot crash the driver or read past a mapping by writing into
shared memory; every such attempt is a counter `doctor` can name; the spec's table
tells a stranger which process owns each field.

Harder: every shared layout's spec section gains a table and every reader a
validation step; a new field in a layout is a spec change with a row, a check, a
counter and a test; the checks are code on the per-message path and must stay
compares only.

Revisit: when a layout is read only by the process that writes it, where the checks
can be debug-only; if the measured cost at p99.99 is above noise, which would mean
the checks are not compares only; when `spec/` gains a layout with a field no bound
can express.

## References

- `CLAUDE.md`: invariants 1 to 4; Unsafe; Data plane
- `.claude/rules/data-plane.md`: Memory and layout; Unsafe
- `docs/explanation/why-cavalry.md`, Build
- ADR 0007 (the log buffer feature that applies this decision)
- ADR 0008 and `spec/frame.md`: the data frame header the log buffer's terms
  hold, whose reader checks run in the same order this decision asks of every
  layout
- AppShapes Trello card 78
