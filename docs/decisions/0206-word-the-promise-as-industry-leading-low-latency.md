# 0206. Word the promise as industry-leading low latency

- **Status:** Accepted
- **Date:** 2026-12-31
- **Invariants affected:** 6
- **Supersedes:** one line of ADR 0203, the one that gives the promise's wording. The rest of ADR 0203 stands.

## Context

The promise is the first line a reader sees, in the README and in the description of the
crate `cavalry`. A crate's description stays on crates.io with its version, so 0.1.0's
cannot be changed after the release.

ADR 0203 gave the promise without another product's name, as "industry-leading latency
without specialist expertise". 0.1.0 publishes no measurement of its latency beside another
transport's. So the owner was asked on 2026-12-31 whether the line keeps "industry-leading"
or claims only what was measured. The answer was: "I know you can word that better, at the
very least "Industry-leading low latency"".

## Decision

The promise is "industry-leading low latency, without the specialist expertise it usually
takes". The owner kept "industry-leading", gave "low latency" as the least the line says,
and left the wording to the session that leads work item 810. The words after "low latency"
are that session's.

Every place that gives the promise uses these words: the README, the description of the
crate `cavalry`, `CLAUDE.md` and `docs/explanation/why-cavalry.md`.

## Alternatives considered

- **"Industry-leading latency without specialist expertise".** The wording of ADR 0203. The
  owner asked for a better one. The session's reading of that: "industry-leading latency"
  does not say that the latency is low.
- **"Low latency without specialist expertise".** It claims only what was measured. The
  owner turned it down and kept "industry-leading".

## Evidence

- The owner's ruling, decision `6e7211df` on work item 810.
- The README's list of limits says that 0.1.0 publishes no latency comparison. A reader of
  the README finds that on the same page as the promise.

## Consequences

- The line is a promise and not a measurement. A performance claim still needs its
  histogram (`CLAUDE.md`, "Commands").
- Revisit when Cavalry publishes a measurement beside another transport's.

## References

- Work item 810.
- [ADR 0203](0203-name-no-other-product-in-what-cavalry-publishes.md).
- [Why Cavalry?](../explanation/why-cavalry.md)
