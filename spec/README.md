# Specifications

`spec/` holds the wire protocol, the shared-memory layouts, the counters and the
on-disk log format: the bytes and the behaviour that every implementation of Cavalry,
in any language, must agree on. Read it before `crates/`. Behaviour this directory
does not state is a bug in the spec, not a freedom in the code (`CLAUDE.md`,
Protocol).

## Conventions

- One page per layout, protocol or ABI, and each page names its version in its title.
  Multi-byte integers are little-endian. Offsets and lengths are in bytes. Signed
  fields are two's complement. An ABI page gives names, types, signatures, values and
  the rules a caller holds by convention, and its artefact is a committed header.
- Every layout carries a version in its header, and a reader rejects a version it does
  not know. Changing a field is a new version, a new ADR and new vectors, in that
  order, before any code. `just lint-docs` refuses a change under `spec/` without an
  Accepted ADR in the same commit.
- Release 0.1.0 ships each page at the version that ADR 0195 lists. The table in
  "Pages" below follows `master`, which may move past it. A 0.1.x release moves the
  version of no `spec/` page, so of no wire format, shared-memory layout or on-disk
  format, nor the C ABI's. It breaks no public API of the `cavalry` crate or of a
  client. The nine crates and the five clients of a 0.1.x release are released
  together, at one version. A change that moves one of those versions, or breaks one
  of those APIs, is released as 0.2.0, with its upgrade rule in its own ADR
  (ADR 0195).
- A concept has one name, on every page. `docs/glossary.md` defines
  each term.
- A page says what a reader rejects, in the order the checks run, so that every
  implementation reports the same reason for the same bytes.
- Test vectors live in `spec/vectors/<page>.json`, one file per page, written by the
  Python script beside it. The script is the page's reference encoder, independent of
  the Rust code, so the two must agree. Each vector is a name, the bytes as hex, and
  either the fields a conforming reader decodes or the error a conforming reader
  reports. A valid vector whose bytes a conforming writer would not write also carries
  `encoded`, the bytes its fields encode to, where a page lets a reader pass over bytes
  it does not read (ADR 0189). A vector may carry `inputs` instead of bytes: an arithmetic vector, whose
  fields a conforming implementation computes from the inputs, for the position and
  claim arithmetic a layout defines. An ABI page's vectors are a third kind: the
  names, signatures, fields and values a conforming header declares, which a reader
  checks the committed header against. `just conformance` runs every implementation
  against every vector; `just test` runs the Rust one on every commit.
- The book's reference section includes these pages unchanged, from
  `docs/reference/`. Edit here, never there.

## Pages

| Page | Version | Decided in |
| --- | --- | --- |
| `frame.md`, the data frame header | 0 | ADR 0008, ADR 0232 |
| `counters-file.md`, the counters file | 1 | ADR 0012, ADR 0062, ADR 0179 |
| `log-buffer.md`, the log buffer | 1 | ADR 0013, ADR 0040, ADR 0048, ADR 0066, ADR 0097, ADR 0172, ADR 0175, ADR 0190, ADR 0220, ADR 0232, ADR 0237, ADR 0235 |
| `command-ring.md`, the command ring | 1 | ADR 0014, ADR 0018, ADR 0226, ADR 0240 |
| `broadcast-buffer.md`, the broadcast buffer | 0 | ADR 0014 |
| `client-protocol.md`, the client protocol | 11 | ADR 0019, ADR 0025, ADR 0030, ADR 0031, ADR 0040, ADR 0049, ADR 0053, ADR 0059, ADR 0062, ADR 0064, ADR 0065, ADR 0068, ADR 0069, ADR 0072, ADR 0097, ADR 0098, ADR 0099, ADR 0103, ADR 0153, ADR 0154, ADR 0179, ADR 0186, ADR 0188, ADR 0189, ADR 0190, ADR 0191, ADR 0194, ADR 0220, ADR 0226, ADR 0230, ADR 0235, ADR 0240 |
| `durable-log.md`, the durable log | 6 | ADR 0024, ADR 0031, ADR 0060, ADR 0064, ADR 0065, ADR 0108, ADR 0128, ADR 0130, ADR 0131, ADR 0133, ADR 0144, ADR 0145, ADR 0152, ADR 0161, ADR 0234 |
| `udp.md`, the UDP transport | 4 | ADR 0040, ADR 0045, ADR 0053, ADR 0059, ADR 0068, ADR 0097, ADR 0098, ADR 0099, ADR 0112, ADR 0145, ADR 0153, ADR 0154, ADR 0220, ADR 0230, ADR 0235 |
| `c-abi.md`, the C ABI | 9 | ADR 0051, ADR 0057, ADR 0070, ADR 0072, ADR 0078, ADR 0080, ADR 0103, ADR 0122, ADR 0123, ADR 0131, ADR 0135, ADR 0146, ADR 0150, ADR 0155, ADR 0159, ADR 0157, ADR 0168, ADR 0190, ADR 0194, ADR 0195, ADR 0220, ADR 0224, ADR 0230 |
| `cluster.md`, the cluster protocol | 3 | ADR 0058, ADR 0063, ADR 0066, ADR 0067, ADR 0069, ADR 0077, ADR 0081, ADR 0082, ADR 0083, ADR 0085, ADR 0086, ADR 0087, ADR 0088, ADR 0089, ADR 0092, ADR 0093, ADR 0096, ADR 0102, ADR 0103, ADR 0105, ADR 0106, ADR 0108, ADR 0129, ADR 0130, ADR 0131, ADR 0132, ADR 0134, ADR 0135, ADR 0136, ADR 0137, ADR 0143, ADR 0144, ADR 0145, ADR 0147, ADR 0151, ADR 0158, ADR 0159, ADR 0161, ADR 0163, ADR 0169, ADR 0168, ADR 0174, ADR 0186, ADR 0173, ADR 0220, ADR 0223, ADR 0225, ADR 0227, ADR 0229, ADR 0230 |
