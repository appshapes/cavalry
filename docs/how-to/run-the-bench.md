# Run the bench and compare it with the baseline

A how-to page: one task, measuring the data plane's latency and checking it against the
committed baseline, for a person at a laptop or for CI. The rules are in `CLAUDE.md`,
invariant 2 and the gates table; why the harness measures what it measures is
[ADR 0015](../decisions/0015-measure-in-process-with-per-runner-baselines.md), and why
the gate fails only on the dedicated bench hosts, `bench` and `grip`, and never on a
shared runner is
[ADR 0016](../decisions/0016-run-the-latency-gate-on-a-dedicated-host.md). The gate is
the comparison of step 3. It runs on the hosts each night for `master` and on demand
for a branch, as a coarse check, and no pull request waits on it; why is
[ADR 0139](../decisions/0139-run-the-latency-gate-each-night-as-a-coarse-check.md).

## Prerequisites

- A release build toolchain: `cargo` and `just`, as for every gate.
- An idle machine with at least three free cores, five for the UDP rows. The harness
  runs a publisher, a subscriber and a conductor thread, each spinning, and the UDP rows
  the driver's sender and receiver beside them; a browser or a build in the background
  moves p99.99 by more than 5 percent. The numbers the gate judges come from the two
  bench hosts, `bench` and `grip`, each with four cores isolated for this
  ([Set up a bench host](set-up-a-bench-host.md)). A host is idle when no job of the
  `bench` workflow holds it or waits for it. Never run a bench by hand on either host
  while one of its jobs may be running: `gh run list --workflow bench.yml` shows such
  a run as `in_progress`, `queued` or `pending`, and the schedule starts one at 07:17
  UTC each day (step 3).
- Python 3 for `just bench-compare`.
- The GitHub CLI, `gh`, signed in with write access to this repository, for the two
  sections that start or read a run on the hosts:
  [Measure a branch](#measure-a-branch) and
  [When the nightly run is red](#when-the-nightly-run-is-red).

## Steps

1. Run the harness:

   ```sh
   just bench
   ```

   It builds `cavalry-bench` in release, removes what bench processes that were killed
   left behind, creates a log buffer and a counters file under
   `/dev/shm` on Linux and the system's temporary directory elsewhere, and runs the
   benchmarks for one million messages each after a warm-up; CI runs five million. A
   shared-memory message benchmark runs its messages twice in one loop, first with its
   subscriber at the publisher's tail and then with it held behind the publisher; step
   2 says which row is read in which part. The
   warm-up is one rotation through all three terms, 196,608 messages for the default
   body and term, so that every page of the log is mapped before a sample is taken: a
   first touch of a page costs microseconds, and 1,500 of them in a 5,000,000-message
   run were the whole p99.99 on the bench host. It prints one table and writes one
   file, `bench/results/<profile>-<unix time>.json`. The profile is
   `$CAVALRY_BENCH_PROFILE` when set, as CI sets `bench-linux`, `grip-linux`, `linux`
   or `macos`, and `local-<os>-<arch>` otherwise. The commit the file names, its `git`,
   is `$CAVALRY_BENCH_GIT` when set, as the `bench` workflow sets it to the commit it
   checked out, then `$GITHUB_SHA`, then the checkout's own head. Pass arguments after
   the recipe:
   `just bench --messages 5000000` runs longer and makes p99.99 steadier (at most
   100,000,000: a message row's subscriber has room for its samples, 8 bytes a
   message and 16 in the link rows, until its loop is over),
   `just bench --pin 8,10,12,14` binds the publisher, the subscriber and the driver's
   conductor to the first three CPUs, on Linux only, with the driver's recorder and
   replayer and the client's conductor on the lowest CPU outside them, so each pinned
   CPU runs one thread; the UDP rows put the sender on the third CPU and the receiver
   on the fourth, and the driver's conductor with the housekeeping threads, and three
   CPUs refuse them. `just bench --repeat 21` runs every benchmark
   twenty-one times and reports each one's median run by p99.99, with every run's
   p99.99 in the last column and in the result file. The p50, p99 and max beside it
   are the median run's; no other run's are kept, so the table and the result file
   cannot show whether a slow run's p50 or p99 moved. The bench hosts run it with all
   three: on an isolated core, one run's 0.01 percent tail of a few hundred nanoseconds
   lands anywhere in a band 50 percent wide, while the median of twenty-one runs holds
   within 3 percent, so the median is what the gate reads and the twenty-one are what
   a reader checks. `just bench --only claim_commit_32_exclusive` runs only the
   benchmarks with a row whose name contains that, here the exclusive log benchmark
   and both of its rows, for a profile of one row, and writes the result under the
   profile with `-only` appended, so `just bench-compare` then prints `no baseline` for
   it and never judges it as a full run; when no message row ran it judges the
   allocations by their count, which the result carries as `allocations` beside the
   ratio, and passes on 0. A name that no row contains is an error that lists the rows.
   `just bench --purging` runs the recorded rows a second time as
   `claim_commit_<body>_recorded_purging` and `one_way_<body>_recorded_purging`, while
   one `purge segments` of a stopped recording's segment files runs on the driver's
   replayer, one file per duty cycle, from before the warm-up until past the measured
   loop (card 177; what
   [ADR 0031](../decisions/0031-truncate-purge-and-delete-a-stopped-recording.md)'s
   Evidence names). The recording is a pile the harness builds in the log directory
   before the driver opens it: sparse files, as many as the bench directory's file
   system removes in about 2.5 s, which the harness measures before each run by
   creating and removing 4,096 of them, 8,192 files at least and 1,000,000 at most.
   The rate is the file system's and differs by more than twenty times between the
   two kinds the harness runs on: through the replayer a laptop's disk removed about
   22,000 files a second and a Linux host's `/dev/shm` about 590,000, so the laptop's
   pile was 87,885 files and the Linux host's the 1,000,000. One command removes the
   whole pile, so its reply must come inside the client's 10 s response timeout, and
   on `/dev/shm` each file is an inode held in memory, about 1 GiB for the largest
   pile while it lives. The line under the table says how many files went during the
   loop and whether the purge outlasted it. Under `--repeat` it gives the fewest files
   any run removed during its loop, with that run's own pile, since each run measures
   the rate and sizes its pile anew, and says whether the purge outlasted the loop in
   every run. The result carries the same three figures under the benchmark's name in
   `segments_purged`, as `during_least`, `pile_of_that_run` and
   `outlasted_every_run`. The rows are reported until a baseline holds them.

2. Read the table. Every row is one benchmark with its count and its p50, p99, p99.99
   and max in nanoseconds, then its rate. No row is a mean: the data plane is judged at
   p99.99 and max (`CLAUDE.md`, invariant 2). The rows are:

   | Benchmark | What one sample is |
   | --- | --- |
   | `timer` | Two readings of the harness's clock back to back, the time stamp counter calibrated once ([ADR 0028](../decisions/0028-stamp-bench-samples-with-the-time-stamp-counter.md)): the harness's own overhead, present in every other row, about 20 ns on the bench host and 0 or 42 ns on Apple silicon, whose counter ticks at 24 MHz. |
   | `claim_commit_<body>` | The publisher's `try_claim`, writing the body, and `commit`, for a body of that many bytes, read in the second part of the benchmark's loop, with the subscriber held behind the publisher (below the table). |
   | `one_way_<body>` | From the publisher's timestamp before its claim to the subscriber's handler receiving the frame, across two threads, read in the first part of the loop, with the subscriber at the publisher's tail. |
   | `claim_commit_<body>_at_tail` | The claim row beside it, read in the first part of the loop, with the subscriber at the publisher's tail. Every shared-memory message benchmark has one, named for it: `claim_commit_<body>_client_at_tail`, and the same for `exclusive`, `concurrent`, `recorded`, `recorded_purging` and `ffi`. Reported and never gated ([ADR 0127](../decisions/0127-measure-a-claim-row-with-its-subscriber-held-behind-the-publisher.md)). |
   | `claim_commit_<body>_client` | The same claim, write and commit through the public API: `Publication::try_claim` against a real driver in the harness's process, whose conductor loads the publisher's tail at most once every two milliseconds on its duty cycle (ADR 0022, ADR 0032), as a user's does. |
   | `one_way_<body>_client` | From the publisher's timestamp to `Subscription::poll`'s handler, through a real driver and the client's conductor hand-off; the path a user's message takes (ADR 0021). |
   | `claim_commit_<body>_recorded` | The client row's claim, write and commit while the driver's recorder writes the same stream to the durable log beside the bench directory (ADR 0025): what recording costs the publisher, whose limit respects the recorder's position. The run fails unless the recording reached the publisher's final position. |
   | `one_way_<body>_recorded` | The client row's publish to delivery with the recorder on: one more reader of the log, on the driver's recorder thread, which runs on a housekeeping CPU under `--pin` (the CPUs left to everything but the pinned threads, [the host's set](set-up-a-bench-host.md#steps)) (until card 136 it shared the conductor's CPU, where ADR 0025's cost of 80 ns at p99.99 was measured). |
   | `claim_commit_<body>_recorded_purging` | With `--purging`: the recorded row's claim, write and commit while one `purge segments` removes a stopped recording's segment files on the driver's replayer, one file per duty cycle, from before the warm-up until past the measured loop (card 177; ADR 0031's Evidence). The recording is a pile the harness builds before the driver opens the log directory; the lines under the table say how many of its files went during the loop and whether the purge outlasted it. Reported until a baseline holds the row. |
   | `one_way_<body>_recorded_purging` | The recorded row's publish to delivery with that purge running: the recorder's reads and the replayer's file work share the housekeeping CPUs under `--pin`, and the conductor carries the command's hops, so the row is what the file work costs a live recording's delivery. |
   | `claim_commit_<body>_udp` | The client row's claim, write and commit on a `cavalry:udp` publication whose endpoint is a port of `127.0.0.1`, with one message in flight: the publisher claims the next message once the subscriber's handler has had the last, so the window is never full and the row is the claim path, with the wait for a connection that dropped in it as in the other rows ([ADR 0044](../decisions/0044-gate-udp-on-the-two-bench-hosts.md)). Gated as the other message rows once the host's baseline holds it, `no baseline` until then. A tenth of `--messages` per run, after a warm-up of 10,000 messages rather than a rotation, since the driver pre-touches both logs when it makes them. |
   | `one_way_<body>_udp` | From the publisher's timestamp to `Subscription::poll`'s handler through the driver's sender, the loopback and the driver's receiver, one message in flight, so a sample is the path's latency and not the depth of the sender's window, which a publisher that runs ahead fills to 8 MiB. Under `--pin` the sender has the third CPU and the receiver the fourth, and the driver's threads busy-spin; unpinned they back off, as a driver on a laptop does. |
   | `claim_commit_<body>_udp_mdc` | The UDP row's claim, write and commit on a publication whose channel is a control channel, `cavalry:udp?control=127.0.0.1:<port>\|control-mode=manual\|fc=min`, with two destinations, a subscription of the driver on each of two loopback ports, one message in flight; under `--link-here` and `--link-peer` the second destination is the peer's endpoint across the cable, so the row runs over the cable and this host at once ([ADR 0053](../decisions/0053-add-multi-destination-cast-to-cavalry-udp.md)). Reported and never gated: every isolated core of both bench hosts is taken, and the row joins the gate with a host change that gives it cores ([ADR 0052](../decisions/0052-build-raft-on-the-durable-log-fifth.md), feature 1). |
   | `one_way_<body>_udp_mdc` | From the publisher's timestamp to the first destination's `Subscription::poll` handler through the sender's two sends per datagram, the loopback and the receiver, under `fc=min`, so the slower of the two destinations' readers paces the sender; the second destination is drained on a thread of its own in the loopback pass, and read by the peer's `--echo` in the link pass, which echoes none of it (step 5). In the link pass the two rows run once per process, after the `--repeat` runs of the link rows, over a tenth of `--messages`: 10,000 samples in CI, where the p99.99 is the second-slowest sample. Under `--pin` the drain runs on the housekeeping CPU with the driver's conductor, never on a measured thread's CPU, and sleeps 100 µs after a poll that found nothing: its image's receiver window of 128 KiB lasts about 20 ms of 64-byte frames at the row's pace, so the drain does not pace the sender. |
   | `claim_commit_<body>_ffi` | The client row's claim, write and commit made through the C ABI: `cavalry_publication_try_claim`, the body written through the `cavalry_buffer_claim_t` it fills, and `cavalry_buffer_claim_commit`, called in the bench's own binary through `cavalry-ffi`'s `harness` module, so the row needs no C compiler and the allocation gate counts the ABI's path as it counts the client's ([ADR 0051](../decisions/0051-expose-the-client-api-as-a-c-abi-with-aerons-names.md)). The driver, the pins, the warm-up and the counting window are the client row's, so the two rows differ by the boundary alone. Gated as the other message rows once the host's baseline holds it, `no baseline` until then. |
   | `one_way_<body>_ffi` | From the publisher's timestamp to the C fragment handler that `cavalry_subscription_poll` calls, which hands the body to the harness's Rust closure: the client row's path with the ABI on both sides. Gated as the other message rows once the host's baseline holds it, `no baseline` until then. |
   | `udp_round_trip_<body>` | The link rows, run alone with `--link-here` and `--link-peer` (step 5): from the publisher's timestamp on `bench` to its subscriber's handler after the peer on `grip` has echoed the message across the direct cable, one message in flight, measured on one clock and gated against `bench-linux-link`. |
   | `udp_one_way_<body>` | Beside it: from the publisher's wall-clock stamp on `bench` to the peer's handler's on `grip`, which carries the offset between the two hosts' clocks: `bench` serves chrony's cooked time, its system clock plus the residual it has still to apply against its internet sources, and `grip` follows that, so the row is the path plus the "System time" line of `chronyc tracking` on `bench` when the line reads "slow of NTP time" and the path minus it when the line reads "fast of NTP time", hundreds of microseconds that move with the pools, which the `bench (udp)` job prints after the run, while the peer job's print on `grip` shows the link's own error, nanoseconds (the clock step of [Set up a bench host](set-up-a-bench-host.md#further-hosts-the-roles-the-direct-link-and-the-clock) says which way each wording goes); reported with that line and never gated; a sample below zero, which a "fast" line larger than the path gives, is recorded as 0 and counted under the table. |
   | `slot_padding_<spacing>_load` | A load of one word while another thread stores to a word that many bytes away: 0 shares the cache line, 64 shares the 128-byte pair, 128 shares nothing (ADR 0011). |
   | `slot_padding_<spacing>_store` | The other side of the same pair: one store while the other thread loads. |
   | `record_block_<body>` | The recorder's block path: one scan of a 1 MiB block of committed frames (`TermReader::block`) and its one positional write into a segment file under the bench directory (`RecordingWriter::write`), per block, under the counting allocator (ADR 0025). It runs last, so its writes reach no other row. Its change against the baseline is reported, not gated: it is not a row a message passes through (ADR 0017). The bench host's baseline for it was first recorded at 7f62673 (card 109). |

   A shared-memory message benchmark is every message benchmark but the UDP ones: the
   two log types, `client`, `recorded`, `recorded_purging` and `ffi`. After its warm-up
   it runs `--messages` twice in one loop
   ([ADR 0127](../decisions/0127-measure-a-claim-row-with-its-subscriber-held-behind-the-publisher.md)).
   In the first part its subscriber polls at the publisher's tail, the position the
   publisher writes next. The `one_way` row is read there, since a delivery is timed
   from its claim, and so is the `_at_tail` claim row. In the second part the
   subscriber is held behind the publisher: after a poll that returned fewer than
   1,024 fragments it stays away from the log for as long as the publisher has been
   taking to claim 64 messages, by its own count of what it drained and its own
   clock. The `claim_commit` row is read there. A subscriber at the tail reads the
   cache line the publisher writes next, and the publisher then waits to have that
   line back. At the tail the subscriber polls several times for each claim, and how
   many claims pay that wait follows how the two threads are timed against each
   other. A build's layout, a process's address space or a step inside one process
   moved that share across the gate's percentiles with no instruction changed: on
   `grip` two trees with the same instructions on the claim path read
   `claim_commit_32_client` at 117 to 139 ns at p99.99 by the build and the process
   (work item 316). A held subscriber comes to the tail once for each stay, the same
   way each time, so about one claim in 80 meets it, on any host: the publisher also
   claims while the subscriber drains. That is over a hundred times the gate's one in
   ten thousand, so a `claim_commit` row's p99.99 is a claim that met the reader, in
   every run. The `_at_tail` row keeps the claim with a reader at the
   tail in the table. The `short polls of the held subscriber` line under the table
   gives, for each such benchmark, the fewest and the most meetings in any run, and
   the result carries them as `held_polls`: about `--messages` ÷ 80, which was 59,000
   to 70,000 for CI's 5,000,000 on the two bench hosts. A `claim_commit` row's `per second` is the second
   part's rate, and the `one_way` and `_at_tail` rows' is the first part's.

   The last column, present with `--repeat`, lists every run's p99.99 for the row. The
   `producer position loads` line under the table counts the loads of the producer
   position by the harness's own conductor in the run that loaded most, for the two
   log rows only, since the client rows run the driver's conductor: about one per
   two milliseconds of the run, the driver's cadence (ADR 0022, ADR 0032), written to the
   result as
   `producer_position_loads`, so each host's cadence is on record (card 161). The
   `allocations by benchmark` line gives each benchmark's count, summed over the
   runs, under the name the retries use and `record` for the recorder's block row,
   written to the result as `allocations_by_benchmark`, so a count above 0 names the
   loop to look at. The
   last line says how many allocations the measured loops made per message. It is 0
   or the run has failed: the gate requires zero allocations per message, and the
   failure line repeats the benchmarks that allocated. When no
   message row ran, under `--only`, the line says so in place of the ratio and the
   result's `allocations_per_message` is `null`, the count is in the result as
   `allocations`, and any allocation still fails the run.

   `just bench-unchecked` runs the same harness with the data-plane checks built out,
   under its own profile, `<profile>-unchecked`, and its own baseline: the difference
   between the two is what the checks cost (ADR 0010). Nothing else is ever built with
   that flag.

   The `publisher retries` line under the table counts, for each message row, the most
   times in any run the publisher's claim was refused and tried again: back pressure or
   a rotation on the log rows, and on the UDP rows a `not connected` before the first
   message as well.

3. Compare with the baseline:

   ```sh
   just bench-compare
   ```

   It takes the newest file under `bench/results/`, finds the profile in
   `bench/baseline.json` and prints each benchmark's p99.99 against the baseline's,
   with the lowest and highest run beside it when the result has several. A p99.99
   more than 50 percent above the baseline, and more than one step of the harness's
   clock above it, is a regression and the recipe exits 1; when the baseline was
   recorded with `--repeat`, the baseline's slowest run is the number compared, so a
   result fails when its median tail is slower than anything the baseline measured, by
   more than 50 percent and by more than one clock step. The size is coarse on
   purpose: the gate runs each night, and no change waits on it. The size was 5
   percent until
   [ADR 0139](../decisions/0139-run-the-latency-gate-each-night-as-a-coarse-check.md),
   and it is 5 percent again when the gate is armed again. That ADR's Revisit leaves
   the arming, which sets the size back, to the slice after the beta release, version
   0.1.0; a slice is a set of features that one ADR orders. The size is `TOLERANCE` in
   `scripts/bench-compare.py`, and the recipe judges the same on a laptop as on a
   host. A bench host's baseline holds
   the runs of every process the host has run at the baseline's tree, three at least,
   so "anything the baseline measured" spans processes as well as runs: on kip a row's
   median moves by a tenth, and by half on the exclusive claim row, from one process
   of the same tree to the next, and the first line then says `baseline from N
   processes`
   ([ADR 0033](../decisions/0033-record-a-bench-baseline-from-every-process-at-one-tree.md)).
   The harness measures its
   clock's step at start, prints it in its first line in nanoseconds and in the
   counter's own ticks (`clock step 10 ns (37 ticks)` on `bench`, whose counter
   moves by 37 ticks every 10 ns, `clock step 1 ns (2 ticks)` on `kip`, where one
   step is below 5 percent of every gated row and the percent rule decides alone,
   and `clock step 41 ns (41 ticks)` on an Apple silicon laptop, whose counter moves
   less often than the harness reads it and whose step is therefore the jump it makes,
   [ADR 0037](../decisions/0037-read-a-coarse-counters-step-from-its-jump.md))
   and writes it into the result as `clock_step_ns`; a
   row over 50 percent but within one step is printed `within a step` and passes
   ([ADR 0029](../decisions/0029-fail-a-gated-row-only-beyond-one-clock-step.md)). At
   50 percent that takes a row whose baseline is under two steps, and no gated row on
   the two hosts is that small. At 5 percent it takes a row under twenty steps, which
   is 200 ns on `bench`. The
   baseline's entry carries the step its recording measured, and the floor is the
   smaller of the two steps, so a change to the harness that over-read its step cannot
   widen the gate by itself; when they differ, the first line says which it took. A
   result from before the field is printed `clock step unknown` and judged by the 50
   percent rule alone. On the bench host the rule holds on every row.
   Until ADR 0022 one row escaped it: `claim_commit_32_exclusive` landed anywhere
   between 270 and 430 ns at p99.99 from one process to the next, which was the
   harness's own conductor loading the publisher's tail on every spin; with that load at
   the driver's cadence
   ([ADR 0022](../decisions/0022-load-the-producer-position-once-per-millisecond.md))
   the row's 21 runs sit between 210 and 250 ns inside one process and its median holds
   within 2.5 percent across processes, and the baseline is recorded from that harness.
   The rule stays with the slowest run rather than the median because at these numbers
   every row's 21 runs spread 10 to 20 percent inside one process, which a 5 percent
   rule on medians would fail on an unchanged commit; at 5 percent the slowest run
   leaves about 20 percent between a row's median and its failing number, and at 50
   percent the failing number is one and a half times the slowest run. Only the rows a
   message passes
   through, `claim_commit_*`, `one_way_*` and `udp_round_trip_*`, can fail; the `timer`
   and `slot_padding_*` rows run no Cavalry code and sit where one 10 ns step of the
   clock is 15 to 33 percent, so their change is printed and marked `reported`
   ([ADR 0017](../decisions/0017-gate-the-message-rows-and-report-the-host-probes.md)).
   Some message rows are `reported` and never fail as well: `udp_one_way_*`,
   which carries the two hosts' clock offset (step 5), and the multi-destination cast
   rows, `claim_commit_*_udp_mdc` and `one_way_*_udp_mdc`, since every isolated core of
   both bench hosts is taken and they join the gate with the host change that gives
   them cores
   ([ADR 0052](../decisions/0052-build-raft-on-the-durable-log-fifth.md), feature 1).
   Max is shown but does not fail the gate. A profile with no baseline is reported and
   passes: a laptop has none unless you record one, and the shared CI runners have
   none on purpose, because their own noise moved p99.99 by 40 to 100 percent between
   two runs of the same commit; the gate compares on the bench hosts only, `bench` in
   the `bench (linux)` job and `grip` in the `bench (grip)` job
   ([ADR 0034](../decisions/0034-run-the-gate-on-grip-and-the-soak-on-kip.md)), each
   against its own profile's baseline (ADR 0016).

   **When the bench jobs run.** No pull request and no push to `master` takes a bench
   host
   ([ADR 0139](../decisions/0139-run-the-latency-gate-each-night-as-a-coarse-check.md)).
   The gate runs in a workflow of its own, `.github/workflows/bench.yml`, whose name
   is `bench`. Its schedule starts it at 07:17 UTC each day for `master`, and this
   page calls that run the nightly run; GitHub can start a scheduled run some minutes
   late. The workflow also runs on demand, for a branch of this repository
   ([Measure a branch](#measure-a-branch)). It has five jobs:

   - `tree` reads the head of the branch once, so that the four jobs after it measure
     one commit though the branch moves meanwhile. Its log names that commit.
   - `bench (linux)` on the host `bench` and `bench (grip)` on the host `grip` each run
     `bench/host/check.sh`, then the harness and `just bench-compare`, then
     `just bench-unchecked` and `just bench-compare` for it (step 2).
   - `bench (udp)` on `bench` and `bench (udp peer)` on `grip` are one pair. They
     measure the link once both jobs before them have passed (step 5).

   Each job that measures uploads its result files as an artifact named
   `bench-results-<profile>`: `bench-results-bench-linux` and
   `bench-results-grip-linux`, each with its host's checked and unchecked results, and
   `bench-results-bench-linux-link`. One run holds the hosts at a time, and a second
   run waits for it (`concurrency` in `bench.yml`).

   The run's result is no required check and no check of a pull request. A red night,
   which is a scheduled run that failed, turns no pull request and no run of the `ci`
   workflow red, and no change waits on it. It shows on the commit that was `master`'s
   head when the run started.
   [When the nightly run is red](#when-the-nightly-run-is-red) says what a red night
   asks. A run that a person started is a report: it prints its comparisons and does
   not fail on them ([Measure a branch](#measure-a-branch)).

   `.github/workflows/ci.yml` has no bench job, and branch protection on `master`
   requires `gates (linux)` alone. A pull request therefore waits on that job. What holds
   invariant 2 for every pull request needs no quiet host and runs in that job: the
   allocation tests of `just test-light` and the lints of `just lint`. The job runs no
   bench harness: its numbers on a hosted runner were a report that nothing compared
   ([ADR 0183](../decisions/0183-run-the-heavy-tests-on-kip-each-night-and-the-light-tests-on-the-hosted-runners.md)).
   An allocation in a measured loop fails the night's jobs on the bench hosts
   (step 2), and the allocation tests beside a cluster run with the heavy tests, on
   the host `kip` each night
   ([Read the nightly run of the heavy tests](read-the-nightly-run-of-the-heavy-tests.md)).

   A commit message and a pull request body carry no histogram and no bench table. A
   change under a data-plane crate that adds work per message says in one sentence
   what it adds and why. A claim that a change is faster still needs
   `just bench-compare`'s output before and after: `CLAUDE.md` says "A performance
   claim without a histogram is not a claim". The one other message that holds
   numbers is that of a commit which records a baseline (step 4).

4. To record a baseline for a machine, run `just bench` on it when it is idle and then
   `python3 scripts/bench-compare.py --update`, which writes the newest result's git,
   date, percentiles and clock step into `bench/baseline.json` for that profile, as one
   process. Commit it with the histograms in the message. A bench host's baselines are
   recorded from every process the host has run at one tree, three at least
   ([ADR 0033](../decisions/0033-record-a-bench-baseline-from-every-process-at-one-tree.md)).
   A tree is a commit and every later commit between which
   `git diff --stat <first> <later> -- crates/ bench/src bench/host bench/Cargo.toml
   Cargo.toml Cargo.lock justfile` prints nothing, so a dependency bump, a change to
   the recipes that build the harness or to the host check ends a tree as a code
   change does. A run of the `bench` workflow at a commit of the tree is a process of
   the tree, one for each profile the run measured: the nightly run, a run started by
   hand for `master`, and a run for a branch whose head is at the tree. A run for a
   branch that changes the tree's paths is at a tree of its own.
   [Measure a branch](#measure-a-branch) says how to start a run, how many runs can
   wait, and which commit a result file names. To take the next process at the same
   commit, start the workflow again for a branch that has not moved. A job's re-run is
   a process as well:
   `gh run rerun <run id> --job <job id>`, or the job's re-run button on the run's
   page, gives the next at the same commit whether the first passed or failed; for the
   link rows, whose two jobs re-run together only with the whole run, it is
   `gh run rerun <run id>` (step 5). A new run has artifacts of its own, one of each
   name, and `gh run download <run id>` takes them. A re-run puts its artifact in the
   same run, so download each attempt's artifact before the next
   re-run, `bench-results-bench-linux` from `bench (linux)` for `bench`,
   `bench-results-grip-linux` from `bench (grip)` for `grip` or
   `bench-results-bench-linux-link` from `bench (udp)` for the link. After a re-run of
   one job, the run's artifacts endpoint lists two artifacts of that name, one per
   attempt (runs 42104363740 and 42105029604 on 2026-11-05, and run 41853288029 in
   ADR 0050's Evidence), and `gh run download <run id> --name <artifact>` fetches one
   of them, not always the newest. So list them, tell the attempts apart (an artifact's
   `expires_at` less seven days is its attempt's `run_started_at`, to within 3 seconds
   on those runs), and take each attempt's artifact by its id into a new directory each:

   ```sh
   # ignore: needs gh signed in; the run id, the attempt number and the artifact name are the job's
   gh api repos/appshapes/cavalry/actions/runs/<run id>/artifacts --jq '.artifacts[] | select(.name == "<artifact>") | "\(.id) \(.expires_at)"'
   gh api repos/appshapes/cavalry/actions/runs/<run id>/attempts/<n> --jq .run_started_at
   gh api repos/appshapes/cavalry/actions/artifacts/<id>/zip > <id>.zip && unzip -d <a new directory> <id>.zip
   ```

   After a re-run of every job, which a link row's whole-run re-run is
   (step 5), the run's page and the artifacts endpoint keep the newest attempt's
   alone, so an attempt whose artifact was not saved first is a lost process (attempts
   1 and 2 of run 41196273792 went that way on 2026-10-31). Every artifact expires
   seven days after its attempt began.
   Pass one profile's
   files to one `--update`, the `bench-linux` results in one call and the
   `bench-linux-unchecked` results in another, or the `grip-linux` and
   `grip-linux-unchecked` results for `grip`; it refuses files of two profiles or of two
   harness settings, and two processes. The entry then holds, for each percentile, the
   largest value over the processes, the processes' runs in order in `p99_99_ns_runs`,
   each `repeat` long, and `processes: N`. Take every run that reached the profile, never a choice
   among them: a run that failed the gate is one of them, and the artifact is uploaded
   whether or not the run passed, so a run that failed after a change to the host is
   one to record from ([Set up a bench host](set-up-a-bench-host.md#updating-the-host)).

   When a later run at the baseline's tree reads a row above the baseline's slowest
   run, it has measured a part of the host's band the baseline did not hold, since
   nothing the gate measures changed:
   download its artifact and add the process with
   `python3 scripts/bench-compare.py --join <that profile's result file>`, which
   appends its runs to the entry and raises the slowest run where it read higher, in a
   commit whose message names the run and the row. A run at another tree never joins:
   a row that it reads above the baseline is a change's, and
   [When the nightly run is red](#when-the-nightly-run-is-red) says what a red row
   asks there. Nor does a run whose row moved as a whole: when the row's p50 and p99
   moved
   with its p99.99 and its rate fell against the other processes at the tree, the
   host was disturbed during the run (the troubleshooting list below); re-run the job,
   or for a link row the whole run (step 5), and name the disturbance where the host's
   journal shows it. The two hosts' entries were recorded on 2026-11-15 at the tree of
   6e4cc7b, and `master` has left that tree, so no nightly run joins them.

   Until the gate is armed again, a change in the repository re-records a bench host's
   baseline in one case
   ([ADR 0139](../decisions/0139-run-the-latency-gate-each-night-as-a-coarse-check.md),
   Decision 5). Two nightly runs in a row were red on one row, and the change that
   added the cost added it on purpose and has its ADR
   ([When the nightly run is red](#when-the-nightly-run-is-red)). Each profile in which
   the row was red is then re-recorded once, at the tree `master` is at, from every
   process the host has run at that tree, three at least. The commit lists every gated
   row's slowest run before and after and names the cause of every row that loosens by
   more than 5 percent, or the work item that will find it. Three runs for `master`
   hold the hosts for 48 minutes or more. A commit on the tree's paths that lands on
   `master` meanwhile ends the tree, so agree the time with the sessions that land
   changes.

   The cases that re-recorded a baseline until ADR 0139 are gone: `master`'s own run
   failing or brushing the gate at a new tree, a red on a pull request at `master`'s
   tree
   ([ADR 0050](../decisions/0050-re-record-at-a-tree-where-pull-requests-read-red.md)),
   and a change to the harness whose ADR asked for a re-record. The baselines no
   longer follow the tree: the nightly run compares `master` with the entries as they
   stand. What follows a change to a host itself, an update of its packages or its
   kernel or a change under `bench/host/`, is in
   [Set up a bench host](set-up-a-bench-host.md#updating-the-host).

   The re-record is made by a person or by a person's session, a Claude Code session
   that works a work item for that person, on a branch of its own through the review
   loop. A session tells the repository's owner before it starts: the row, the change
   and its ADR, the tree, and how long it holds the hosts. It does not wait for an
   answer
   ([ADR 0110](../decisions/0110-let-a-persons-session-re-record-a-bench-baseline-after-telling-the-person.md)).
   The writer and the fixer of the agent's review loop
   ([Ask the agent to make a change](ask-the-agent.md)) change no
   `bench/baseline.json`: their runs are denied the write.
   A re-record in any other case is the owner's to rule, on a work item tagged
   `decision`.
   [ADR 0125](../decisions/0125-re-record-grips-checked-profile-at-pull-request-280s-tree-on-the-owners-ruling-and-again-when-work-item-316-reports.md)
   is one from before ADR 0139: a red that held at a pull request's own tree,
   re-recorded in that pull request from eight processes at its head, with the work
   item that will find the cause named as the condition for recording the profile
   again.

   A new row joins a baseline that already exists by adding its entry from the tree's
   processes that have it and leaving the other rows as they were recorded, in a
   commit that names the row and the runs; `--update` rewrites the whole profile,
   which is for a host whose numbers moved, never for one new row. Such a row holds
   each percentile as the largest over those processes and `p99_99_ns` as the slowest
   of their runs, with no `p99_99_ns_runs` list: the entry's other rows list their
   runs per process, and a list this row cannot line up with them would be read as
   theirs. A later `--join` carries the row through as it is: each percentile the
   larger of the row's and the new process's, `p99_99_ns` the slowest run of both,
   still with no list, so the gate goes on comparing with `p99_99_ns`.

5. Measure the link between the two bench hosts, which the `bench (udp)` job does in
   every run of the `bench` workflow (step 3) with its peer job
   `bench (udp peer)`
   ([ADR 0044](../decisions/0044-gate-udp-on-the-two-bench-hosts.md)). To measure it
   by hand, first see that no job of the workflow holds either host or waits for one
   (Prerequisites). On `grip`, the
   peer, in one terminal:

   ```sh
   # ignore: run on grip, the host that echoes
   just bench --echo --link-here grip-link:40183 --link-peer bench-link:40182 --pin 4,5,6,7
   ```

   On `bench`, in another:

   ```sh
   # ignore: run on bench, the host that measures
   just bench --link-here bench-link:40182 --link-peer grip-link:40183 --messages 100000 --repeat 21 --pin 8,10,12,14
   just bench-compare
   ```

   `bench-link` and `grip-link` are the cable's two ends in both hosts' `/etc/hosts`
   ([Set up a bench host](set-up-a-bench-host.md#further-hosts-the-roles-the-direct-link-and-the-clock)).
   Each side subscribes on its own end and publishes to the other's, and waits up to
   ten minutes for the other to connect, so the order does not matter.

   In the workflow each job of the pair first runs `scripts/wait-for-partner-job.sh`,
   which waits until the
   run's other job is in progress, reading the run's jobs every 20 s for up to 45
   minutes. Each host's runner takes jobs from its own queue, so without the wait the
   two ends of one run started minutes apart: the harness's ten minutes ended one of
   them, and the other could meet the end of another run, built from another tree.
   With the wait, an end passes only while its own partner holds the other host, which
   holds while `bench-linux` and `grip-linux` each name one runner. The log prints
   `wait-for-partner-job: bench (udp peer) is in progress after <s> s` when the pair
   meets. The wait fails with a message that names the reason and the command to run
   next: the partner completed before this job reached it, or before this job was
   created, which is an attempt that re-ran this end alone; the partner did not start
   within the 45 minutes; the partner is not one of the run's jobs after a minute, which
   is a wrong name; an API that refuses the job's token or goes unanswered three times
   in a row. Each waiting job holds its host. When pushes and pull requests started
   pairs, two runs' pairs could hold one host each and wait on each other. So while
   the partner
   is queued, the wait looks every three
   minutes at the job that holds the partner's host, and prints it. When that job is
   the end of another run's pair whose own partner is queued behind this job, the end
   in the newer run fails at once and names the older run, whose pair then meets. One
   run of the `bench` workflow holds the hosts at a time (step 3), so today no other
   run's pair is there to meet, and the look stays as a guard.
   `scripts/wait-for-partner-job.py` lists the runs that showed each hazard (card 212).

   A red nightly run needs no re-run
   ([When the nightly run is red](#when-the-nightly-run-is-red)). Re-run a pair when
   you need its measurement, for a branch's number or for a baseline's process, or
   start a new run for the branch instead ([Measure a branch](#measure-a-branch)).
   To re-run the pair, re-run both of its jobs in one attempt. GitHub re-runs one job
   (`gh run rerun <run id> --job <job id>`, or the job's re-run button), the failed
   jobs (`gh run rerun <run id> --failed`, or "Re-run failed jobs") or the whole run
   (`gh run rerun <run id>`), each once the run has ended, and never two chosen jobs; a
   job that an attempt does not re-run keeps its earlier result. The attempt lists that
   job as a copy, with a new id and the attempt's number but the earlier times and
   conclusion. Attempt 3 of run 42001521540 re-ran `bench (udp peer)` alone and lists
   `bench (udp)` as completed at 09:58:08, before the attempt created the peer at
   09:58:17; attempt 3 of run 41896534567, which re-ran `gates (linux)` alone, lists
   every other job the same way. So `--job` on one end of the pair cannot work: that
   end's wait finds its partner completed before this job was created, and fails at once
   with `the attempt re-ran this end alone`.
   - **Both ends failed.** The wait or the harness's ten minutes ended one end, and the
     other then failed too. `gh run rerun <run id> --failed` re-runs both, with any
     other job of the run that failed.
   - **One end passed.** This is the likeliest red once the pair meets: `bench-compare`
     fails a link row on `bench (udp)`, and `bench (udp peer)` passes. `--failed`
     re-runs `bench (udp)` alone, and its wait fails as `--job` does. Only the whole run
     re-runs both ends. It re-runs `bench (linux)` and `bench (grip)` too and replaces
     every artifact of the run, so first download the attempt's artifacts as step 4
     says, `bench-results-bench-linux-link` from `bench (udp)` among them. Then run
     `gh run rerun <run id>`.

   A re-run of the whole run runs `tree` again, and `tree` reads the head of the
   branch as it stands then: for `master` that is a later commit once a change has
   landed. A re-run of some jobs keeps the outputs of the jobs it does not re-run, so
   it measures the commit that the first attempt's `tree` found.

   So the link baseline's next process at a tree (step 4) is a whole run, a new one or
   a re-run of every job, and each is one process of `bench-linux-link` and one each of
   `bench-linux` and `grip-linux`.

   The peer prints
   `the stream from <address> is connected, echoing`, then, when `bench`'s run ends the
   stream, `echoed N messages from <address> back to <host:port> in <s> s, R claim(s)
   refused, K of the multi-destination cast rows' image read and not echoed`, and exits
   0; it exits 1 when the stream goes without its end. After the link rows, `bench`
   runs the multi-destination cast rows with the peer's endpoint as the second
   destination (step 2's table), which makes a second image of the same stream on the
   peer. The peer echoes only the first image, the link stream's, by its session id,
   and reads the second to its end without echoing it: under `fc=min` its image must
   keep up, and an echo of it would fill `bench`'s link subscription, which nothing
   polls then. So K is the mdc rows' messages and warm-up, 20,000 in CI, and both hosts
   run the harness of one commit, as the pair's jobs do; a peer from before this
   behaviour echoes the second image, and `bench`'s mdc run then slows to about a
   message a second ([When it does not work](#when-it-does-not-work)). The measuring side prints the two
   link rows under the profile with `-link` appended, `bench-linux-link` in CI,
   which `just bench-compare` holds to its own baseline once one is recorded from three
   of the job's processes at one tree, as the host's are, and the two `_udp_mdc` rows,
   reported and never gated; it writes no other row. Those two rows run once a
   process, so `--update` writes them into the entry with no runs list, each
   percentile the largest over the processes, as it writes a row added by hand.
   `--messages` is the count per run as given, since every message waits for its echo:
   100,000 at about 100 µs is ten seconds a run, after the UDP rows' warm-up of 10,000.
   The one-way row needs the offset
   between the two clocks to be read, and it is `bench`'s: chronyd serves its cooked
   time, the system clock plus the residual it has still to apply, and `grip` follows
   that, so the row is the path plus the "System time" line of `chronyc tracking` on
   `bench` when the line reads "slow of NTP time" and the path minus it when it reads
   "fast of NTP time", which the `bench (udp)` job prints after the run; `grip`'s
   `chronyc sourcestats -v`, which the peer job prints after the echo, gives the link's
   own error on the `bench-link` line, nanoseconds, and not the offset the row carries
   ([Set up a bench host](set-up-a-bench-host.md#further-hosts-the-roles-the-direct-link-and-the-clock),
   whose clock step says which way each wording goes).
   Under `--pin` the echo runs on the first CPU, the sender on the third and the
   receiver on the fourth.

## How to verify it worked

- `ls bench/results/` shows a new `.json` file whose `profile` field is the one you
  expected.
- The table's last line reads `allocations per message: 0`.
- `just bench-compare` ends with `bench-compare: ok`.
- For a run on the hosts ([Measure a branch](#measure-a-branch)): `gh run view <run id>`
  lists the five jobs as passed, and every `just bench-compare` step in the log ends
  with `bench-compare: ok`.
- On a Linux host, every Cavalry mapping is resident and no measured thread took a
  page fault in one. While a benchmark runs, every mapping under its directory,
  `/dev/shm/cavalry-bench-<pid>-<benchmark>`, has `Rss` equal to `Size` in the
  process's `smaps`, because every mapping is pre-touched when it is made
  ([ADR 0027](../decisions/0027-pre-touch-shared-mappings-at-map-time.md)); this needs
  no root:

  ```text
  pid=$(pgrep -x cavalry-bench)
  awk '/cavalry-bench-/ {m=$0} /^Size:/ {s=$2} /^Rss:/ && m {print s, $2, m; m=""}' /proc/$pid/smaps
  ```

  With the kernel's tracepoints enabled as root for one run, read-only apart from the
  trace buffer, no `exceptions:page_fault_user` event on a pinned CPU has an `address=`
  inside one of those mappings, whose ranges are the first column of the process's
  `maps` taken during the same benchmark; a fault there is a bug, not a cost. The faults
  that remain on a pinned CPU are the harness's own, and each is a burst at a row's
  setup, before its measured loop: the pages of the buffer a message row's
  subscriber keeps its late samples in, with room for eight bytes a message
  ([ADR 0090](../decisions/0090-keep-a-subscribers-samples-out-of-the-histogram-until-its-loop-is-over.md)),
  and the 54 pages of a histogram's counts, for the publisher's samples and for the
  timer, slot and record rows, each
  written once when it is made, so that no sample first-touches one inside the
  loop. A fault spread through a loop is a bug. `sched:sched_waking` to the pinned CPUs
  names no Cavalry thread as the wakee, apart from the driver's conductor waking from
  idle on its own CPU: the driver's recorder and replayer and the client's conductor
  run on the lowest CPU outside the pins, so nothing shares a pinned CPU with a measured thread
  (`ps -L -o tid,psr,comm` during a run shows one Cavalry thread per pinned CPU).

  ```text
  T=/sys/kernel/tracing
  echo "target_cpu == 8 || target_cpu == 10 || target_cpu == 12" > $T/events/sched/sched_waking/filter
  echo 1 > $T/events/sched/sched_waking/enable
  echo 1 > $T/events/exceptions/page_fault_user/enable
  echo 1 > $T/tracing_on
  # run the harness with --pin 8,10,12; while a benchmark runs, keep its mappings' ranges:
  cat /proc/$(pgrep -x cavalry-bench)/maps > maps.txt
  # when the harness has finished:
  echo 0 > $T/tracing_on
  grep page_fault_user $T/trace > faults.txt
  ```

## Measure a branch

The `bench` workflow measures a branch of this repository on the two bench hosts, on
demand. Use it when the decision of a change needs a number: the number goes into the
ADR of that change. Use it as well for the search in
[When the nightly run is red](#when-the-nightly-run-is-red). No pull request needs it,
since no change waits on a bench host (step 3 of [Steps](#steps)).

1. Push the branch to this repository. Then look at the workflow's runs:

   ```sh
   # ignore: needs gh signed in
   gh run list --workflow bench.yml --limit 5
   ```

   One run holds the hosts at a time. One more run can wait for it, and the list shows
   that run as `pending`. A run that is started while another waits takes its place,
   and GitHub cancels the run that waited. So start yours when the list shows no run
   waiting. The nightly run starts at 07:17 UTC.

2. Start the workflow with the name of the branch:

   ```sh
   # ignore: needs gh signed in with write access; the name is the branch's
   gh workflow run bench.yml -f branch=<name>
   ```

   The workflow file is the one on `master`, and the hosts check out the branch that
   you name. With no `-f`, the branch is `master`. The list of the step before now
   shows the run and its id, with the event `workflow_dispatch`.

3. Watch the run until it ends:

   ```sh
   # ignore: needs gh signed in; the run id is from the list
   gh run watch <run id> --exit-status
   ```

   It shows the workflow's five jobs (Steps, step 3). A run that a person started
   does not fail on a comparison, so its status says that the hosts measured, not that
   the rows held: read the tables (step 4). The first job, `tree`, prints
   `bench: measuring <name> at <commit>`. That commit is the head of the branch at
   that moment, and every later job checks it out. A push to the branch after that
   line is not measured. A run whose jobs all
   pass holds the hosts for 16 minutes at the least: 11.3 minutes of `bench (linux)`
   beside 5.2 minutes of `bench (grip)`, then 4.9 minutes of the pair (ADR 0073's
   figures of 2026-11-11).

4. Read `bench-compare`'s tables in the log, once the run has ended:

   ```sh
   # ignore: needs gh signed in; the run id is from the list
   gh run view <run id> --log
   ```

   Each `just bench-compare` step of a job prints one table (Steps, step 3).
   `bench (linux)` prints two, for the profiles `bench-linux` and
   `bench-linux-unchecked`. `bench (grip)` prints two, for `grip-linux` and
   `grip-linux-unchecked`. `bench (udp)` prints one, for `bench-linux-link`. The line
   above a table names its profile, as in
   `bench-compare: bench-linux, 5000000 messages, git <commit>, clock step 10 ns`, and
   the table ends with `bench-compare: ok` or with its findings. The hosts check out
   the commit whole, so its own harness, its own `bench/baseline.json` and its own
   `scripts/bench-compare.py` judge it: a branch cut before ADR 0139 compares at 5
   percent.

   The commit measured is the one in the `tree` job's line, and the `git` in the line
   above a table, and in a result file, is that commit: the workflow names it to the
   harness in `CAVALRY_BENCH_GIT`. A branch cut before ADR 0139 has a harness that does
   not read that name, and its result names `master`'s head instead: trust the `tree`
   job's line.

5. Download the result files:

   ```sh
   # ignore: needs gh signed in; the directory is a new one
   gh run download <run id> --dir <a new directory>
   ```

   It writes one directory for each artifact, `bench-results-bench-linux`,
   `bench-results-grip-linux` and `bench-results-bench-linux-link`, with the result
   files that the harness wrote in each (Steps, step 1). An artifact expires seven days
   after its run began.

6. Put the numbers into the ADR of the change that needed them, in its Evidence: each
   row with its p50, p99, p99.99 and max in nanoseconds, the profile, the commit
   measured and the id of the run.

The input of the workflow is the name of a branch of this repository and nothing else.
The `tree` job looks the name up among the branches here. When there is none, the job
fails with `bench: this repository has no branch named '<name>'`, and no host starts.
So the workflow refuses a pull request's ref, such as `refs/pull/123/head`, a tag and a
commit id. The hosts are self-hosted runners on a public repository, and such a runner
must not run a stranger's code. A pull request's ref or a commit id can name the code
of a fork, and a stranger can make no branch here.

To measure a commit that has no branch, push a branch at it, measure the branch, and
delete the branch when the run has ended:

```sh
# ignore: needs gh signed in with write access; the commit is in your clone, and no branch has the name yet
git push origin <sha>:refs/heads/<name>
gh workflow run bench.yml -f branch=<name>
# when the run has ended:
git push origin --delete <name>
```

## When the nightly run is red

The nightly run is no required check and no check of a pull request, so no pull
request shows its result. List the last nightly runs, the newest first:

```sh
# ignore: needs gh signed in
gh run list --workflow bench.yml --event schedule --limit 3
```

The `/next-task` skill reads the same three lines before it names a task. `--event
schedule` lists the nightly runs alone: a run that a person started has the event
`workflow_dispatch`, is a report, and counts as no night. For a run that failed, read the failed steps:

```sh
# ignore: needs gh signed in; the run id is the failed run's
gh run view <run id> --log-failed
```

A failed `just bench-compare` step holds its table, and a gated row that failed reads
`REGRESSION` in the last column of the table (step 3 of [Steps](#steps)). What a red
night asks depends on what failed, and on the night before:

- **One red night asks nothing.** Read the log and continue with your work. Start no
  re-run, open no work item and change no baseline. The next night measures `master`
  again.
- **Two nights in a row that are red on the same row are a task ahead of the
  features.** `REGRESSION` is on that row in `bench-compare`'s lines of both runs.
  `/next-task` then names the task before the next feature. It becomes one work item
  on the Brigade Board ([Implement a feature](implement-a-feature.md), Prerequisites),
  with the row in its title. Two red nights on two different rows are two single
  nights.
- **A job that failed at `bench/host/check.sh` is the host's tuning, not a row.** The
  host lost a setting, and the job stopped before it measured.
  [Set up a bench host](set-up-a-bench-host.md#when-it-does-not-work) has each
  finding.
- **Any other failure** has its message in Steps, step 5, for the wait of the pair, or
  under [When it does not work](#when-it-does-not-work).

The task finds the change and removes its cost:

1. Find the commit of the last green night and the commit of the first red night. A
   green run is one that passed. List the nightly runs alone, and read the `tree` job
   of each of the two runs:

   ```sh
   # ignore: needs gh signed in; run the second command once for each of the two run ids
   gh run list --workflow bench.yml --event schedule --limit 10
   gh run view <run id> --log | grep -E 'bench: measuring master at [0-9a-f]{40}'
   ```

   The second command prints the line that holds the commit which the run measured.

2. List the commits between the two that can move the bench. They are the commits on
   the paths that make a tree (Steps, step 4):

   ```sh
   # ignore: needs master fetched; the two commits are the ones that the step before printed
   git log --oneline <green commit>..<red commit> -- crates/ bench/src bench/host bench/Cargo.toml Cargo.toml Cargo.lock justfile
   ```

   The change is among the commits that it prints, the newest first. If it prints
   nothing, no commit between the two nights can have moved the row. The cause is then
   the host or the compiler, since the jobs install the current `stable` toolchain;
   the `REGRESSION` entries under [When it does not work](#when-it-does-not-work) say
   how to read a host that was disturbed.

3. Measure chosen commits, each as [Measure a branch](#measure-a-branch) says for a
   commit that has no branch. Start with the commit in the middle of the list. When
   the row reads there as it read on the green night, the change is among the newer
   commits. When it reads as it read on the red night, the change is that commit or an
   older one. Halve the list in this way until one commit is left: seven commits take
   three runs, and each run holds the hosts for 16 minutes at the least. Delete each
   branch when its run has ended.

4. Remove the cost. Change the code so that the row reads as it did, and land the
   change as any change lands ([Implement a feature](implement-a-feature.md)). The
   nightly run after the landing shows the row with no `REGRESSION`.

When the change added the cost on purpose, and the change has its ADR, the cost stays
and the baseline is raised to hold it. That is the one case left in which a change
re-records a baseline
([ADR 0139](../decisions/0139-run-the-latency-gate-each-night-as-a-coarse-check.md),
Decision 5): each profile in which the row was red, once, by a person or by a person's
session after it has told the owner of the repository
([ADR 0110](../decisions/0110-let-a-persons-session-re-record-a-bench-baseline-after-telling-the-person.md)).
Steps, step 4, has the way to record it, from every process that the host has run at
the tree, three at least
([ADR 0033](../decisions/0033-record-a-bench-baseline-from-every-process-at-one-tree.md)).
No other red row re-records a baseline, and no red row holds a pull request.

## When it does not work

A step number in this list is a step of [Steps](#steps).

- `allocations per message` is not 0: a measured loop allocated. The gate has done its
  job; the `allocations by benchmark` line above it names the benchmark whose run
  allocated, with its count summed over the runs, and the failure line repeats it,
  `the measured loops allocated 1 times, by benchmark udp 1`; the result keeps it as
  `allocations_by_benchmark`. A reallocation counts as an allocation: a `Vec` or
  `String` grown past a capacity it already had counts once per grow, as one grown
  from empty does. Before
  [ADR 0047](../decisions/0047-keep-the-first-allocations-backtrace-in-the-bench.md)
  the count left reallocations out, so a loop that grows a vector which already has a
  capacity fails the gate now where it passed before; size the vector at setup. The
  crates' allocation tests count the same thing: each reads the `reallocations` of
  `stats_alloc` beside its `allocations` and fails on either, `just lint` refuses a
  test that reads one without the other, and
  `crates/cavalry-client/tests/reallocation_counted.rs` shows a vector pushed past
  its capacity counted (card 211). The
  harness's loops allocate on no path but their error returns, so the allocation is
  in the crates the row runs: `cavalry-shm` for a log row, `cavalry-client` and the
  driver's conductor for a client row, and the driver's sender and receiver as well
  for a UDP or link row. A count far below the run's messages is a rare event, not
  one per message. The frames under the failure line say where it is (the next
  entry). Find it and remove it: nothing on the per-message path may allocate
  (`.claude/rules/data-plane.md`). One frame is not on that path: a command's
  function above `<cavalry_driver::conductor::Conductor>::handle`, such as
  `<cavalry_driver::conductor::Conductor>::drop_subscription`, is the driver's
  conductor answering a client's command, which it runs once per subscription or
  publication and not once per message. It means a harness thread closed or dropped
  a `Subscription` or a `Publication` while the publisher's counting window was
  still open. Do not change the driver; fix the harness. Hand the handle back to the
  publisher's thread and close it there after `Counting::close`, as `run_client` and
  `spawn_subscriber` do (card 176).
- Frames under the failure line, after `the first allocation a measured loop saw`:
  the backtrace of the first allocation any measured loop counted, captured once per
  process inside the allocator's hook. It has the function names the release build
  keeps and no line numbers. This is the capture of a `format!` added for one run to
  the exclusive row's publisher loop, on the main thread, on Linux:

  ```text
     0: <cavalry_bench::CountingTracker as tracking_allocator::AllocationTracker>::allocated
     1: <tracking_allocator::allocator::Allocator<std::alloc::System> as core::alloc::global::GlobalAlloc>::alloc
     2: alloc::fmt::format::format_inner
     3: cavalry_bench::run_pass
     4: cavalry_bench::main
     5: std::sys::backtrace::__rust_begin_short_backtrace::<fn() -> std::process::ExitCode, std::process::ExitCode>
     6: std::rt::lang_start::<std::process::ExitCode>::{closure#0}
     7: std::rt::lang_start_internal
     8: main
     9: <unknown>
    10: __libc_start_main
    11: _start
  ```

  Read it from the top:

  - Frames 0 and 1 are the harness's hook and the allocator, in every capture.
  - Frame 2 is the allocation: `alloc::fmt::format::format_inner` for a `format!`,
    or `<alloc::raw_vec::RawVecInner>::finish_grow` over
    `<alloc::raw_vec::RawVec<u64>>::grow_one` for a push past a vector's capacity.
  - The first frame of a Cavalry crate under it is the function that allocated, or
    the function the release build inlined it into. The `format!` above was in
    `run_log`'s loop, which the build inlined into `cavalry_bench::run_pass`.
  - The frame `std::sys::backtrace::__rust_begin_short_backtrace` names the thread.
    On the main thread its type is `fn() -> std::process::ExitCode`, and the frame
    above it, `cavalry_bench::main`, is the thread. On a spawned thread its two type
    parameters are the closure the thread was spawned with and what the thread
    returns: `cavalry_bench::run_log::{closure#9}` and
    `Result<cavalry_bench::Samples, String>` are the log rows' subscriber, and
    `<cavalry_driver::Driver>::start_with_threads<…>::{closure#7}` and `()` are the
    driver's conductor. `{closure#9}` is the tenth closure in `run_log`'s source,
    counted from 0, the `map_err` closures included. The frame above it is the
    thread's loop when the build did not inline it, such as
    `<cavalry_driver::conductor::Conductor>::run`.
  - The frames under it are the standard library's thread start and the C library's.
    They are the same on every thread of a system, `<unknown>` where the C library
    has no symbols, and may read differently on macOS.

  [ADR 0047](../decisions/0047-keep-the-first-allocations-backtrace-in-the-bench.md)
  has the captures from a spawned thread and from the driver's conductor.
- `no backtrace was captured for the first allocation` under the failure line, in
  place of the frames: the count and the benchmark in the failure line are right,
  but the first allocation's capture was not there when the harness read it, after
  the last row and for up to five seconds after. Every row joins the threads it
  starts, and a thread finishes the capture before its allocation returns, so this
  means a thread outlived its row or a capture stalled for five seconds. Run the same
  `just bench` command again: each process captures afresh. If the line prints
  again, look in the row the failure line names for a thread it starts and does not
  join.
- `reported` beside a `timer` or `slot_padding` row that moved: expected; those rows
  flip between two adjacent clock steps from run to run and never fail the gate.
- `reported` beside a `claim_commit_<body>_<name>_at_tail` row that moved: expected. The
  row is a claim with the harness's subscriber at the publisher's tail, and its tail
  moves by a tenth or more with a build's layout and a process's address space (step
  2). The gate reads the `claim_commit` row beside it, where the subscriber is held
  behind
  ([ADR 0127](../decisions/0127-measure-a-claim-row-with-its-subscriber-held-behind-the-publisher.md)).
- A benchmark's `short polls of the held subscriber` far from `--messages` ÷ 80: the
  share of that `claim_commit` row's samples that met the reader has moved, and with
  it what the row's p99.99 is. A count several times too low is a subscriber that
  stayed away longer than 64 messages: the publisher stopped for a part of the loop
  while the subscriber kept its stays, so look at `publisher retries` for back
  pressure and at the host's journal for the bench's window. A count several times
  too high is a held subscriber that leaves the publisher fewer than 64 messages: it
  leaves a quarter of the publication window at the most, which is under 64 only
  when `--term-length` and `--body` put fewer than 256 frames in half a term. Run the
  default term.
- `within a step` beside a gated row: the row is over 50 percent above the baseline's
  slowest run but by no more than one step of the clock; the gate cannot tell that
  from an unchanged commit and passes
  it ([ADR 0029](../decisions/0029-fail-a-gated-row-only-beyond-one-clock-step.md)).
  At 50 percent the line takes a row whose baseline is under two steps: under 82 ns
  on a laptop whose step is 41 ns, and no gated row on the two hosts, where the step
  of `bench` is 10 ns and no gated row's baseline is under 160 ns. At 5 percent it was
  10 ns of a 160 ns row on `bench`, and two steps failed. On `kip` the step is 1 ns,
  so the line never appears there.
- `clock step 41 ns (41 ticks)` or another step of tens of nanoseconds on a laptop:
  the machine's counter moves less often than the harness reads it, and the step is
  the jump it makes when it moves, not a divisor of its readings
  ([ADR 0037](../decisions/0037-read-a-coarse-counters-step-from-its-jump.md)). The
  percentiles there resolve to that step, and a row's move below it is not a move. Such
  a machine is a report, not a gate; it has no baseline unless you record one.
- `clock step unknown` in `bench-compare`'s first line: the result was written by a
  harness from before the step was measured, so the 50 percent rule alone applies,
  whatever step the baseline carries; the failure line says so in place of a step, and
  `--update` writes no step from it. Run `just bench` again; every result the harness
  writes now carries the step.
- `the smaller of the result's 20 and the baseline's 10` in that line: the harness read
  a different step from the one the baseline was recorded with, and the smaller one is
  the floor, so a harness that over-reads its step gains nothing. If the host's clock
  changed, re-record the baseline (step 4 above); if the harness's measurement changed,
  that change is the one to look at.
- `REGRESSION` on a p99.99: the row is more than 50 percent, and more than one clock
  step, above the slowest run that its baseline holds. Measure again on an idle
  machine before you believe either number. A red row holds no pull request and raises
  no baseline. When the nightly run reads it,
  [When the nightly run is red](#when-the-nightly-run-is-red) says what one red night
  asks and what two ask. On a bench host a
  row's p99.99 moves between processes of one tree with no change behind it. On `kip`
  the concurrent and client claim rows' medians move by a tenth and the exclusive
  row's by half, 102 to 148 ns over the eight processes at the tree of 4a09b6e (card
  168). On `bench` a row's median moves by up to three 10 ns steps: over the twelve
  processes at the same tree the checked `one_way_32_exclusive` row read 210 to 230
  with its p50 at 140 in every one, and the unchecked `claim_commit_32_exclusive` row
  read 120 to 150. So a `REGRESSION` on a bench host is one of four things. On a
  changed tree it is a change, which at 50 percent is the usual case: the reds that
  were recorded with no change behind them reached a fifth
  ([ADR 0139](../decisions/0139-run-the-latency-gate-each-night-as-a-coarse-check.md)).
  On the baseline's tree, with the row's p50 and its rate
  where the other processes read them, it is a part of the host's band the baseline
  did not hold, and the process joins the baseline with step 4's `--join` on either
  host. A row whose p50 and p99 moved with its p99.99 is the next
  bullet, and a red after a change to `bench/` alone is the bullet after it. Check the
  host first with `bench/host/check.sh`, which the job also runs.
- `REGRESSION` on a row whose p50 and p99 moved with its p99.99, and whose rate fell
  against the host's other processes at the tree: the host was disturbed during that
  row, not the band and not a change. A band leaves p50 and the rate where they were;
  on `bench` on 2026-10-30 the unchecked `claim_commit_32_concurrent` row read p50 90,
  p99 120 and p99.99 170 at 8.17 million claims a second in one process, where the
  six other processes of the same tree read 80, 90 to 100 and 150 at 9.35 to 9.45
  million, and the next run read 80, 100 and 150 again. A change that adds work per
  message moves the whole row as well, so a second process at the same commit
  decides. When the row reads there as it read before the red run, the host was
  disturbed. When it reads high again, the change moved it. Re-run the job with
  `gh run rerun <run id> --job <job id>`, or for a link row the whole run with
  `gh run rerun <run id>` (step 5), read the host's journal for the bench's
  window (`journalctl --since <start> --until <end>` on the host) and, when the red
  belongs to a task, name what the journal shows on the task's work item; such a
  process joins no baseline
  ([ADR 0033](../decisions/0033-record-a-bench-baseline-from-every-process-at-one-tree.md)).
- `REGRESSION` after a change to `bench/` only, with no data-plane crate changed: the
  tail moved with the harness, not with the log. What a spinning harness thread does on
  every spin reaches the other two threads: a clock read on every spin of the conductor
  cost the raw rows about 100 ns at p99.99 on the bench host, in each of the processes
  measured, while the `_client` rows, whose driver reads its clock once per duty cycle,
  did not move. Before believing one run, run the same binary in several
  processes on the host and compare their medians, since one process lands in one mode
  ([ADR 0016](../decisions/0016-run-the-latency-gate-on-a-dedicated-host.md)). A
  change to the harness re-records no baseline for that reason alone. Until ADR 0139
  it did, when its own ADR asked for the re-record. Step 4 has the one case that is
  left, and says who makes the re-record, a person or a person's session. A change to
  the
  harness's code can also move the raw rows through the compiler alone: 60 ns at p99.99
  and 20 ns at p50 on the `one_way` rows, blamed on a 16 KiB heap allocation at startup,
  was `TermReader::poll` compiled out of line in one binary and inlined into the
  subscriber's loop in the other, flipped by the size of the closure around it (card
  144). `poll` is `#[inline(always)]` since then. When the raw rows move with a change
  that touched no data-plane crate, compare the two binaries' symbols before the heap or
  the host: `nm -C target/release/cavalry-bench | grep 'TermReader>::poll'` prints the
  symbol only when it is out of line, and the publisher's `try_claim` and `commit` are
  out of line in every build.
- `bench: this repository has no branch named '<name>'` in the `tree` job: the input of
  the run was not the name of a branch that is pushed to this repository. Push the
  branch, or push one at the commit, and start the workflow again
  ([Measure a branch](#measure-a-branch)).
- A run of the `bench` workflow reads `cancelled` and lists no job: another run was
  started while yours waited, and it took the waiting place. Nothing failed. Start
  yours again when `gh run list --workflow bench.yml` shows no run waiting.
- `bench (udp)` and `bench (udp peer)` read `skipped`: one of `bench (linux)` and
  `bench (grip)` failed, and the pair runs only once both have passed. Read the job
  that failed.
- A fault in `faults.txt` whose address lies in a Cavalry mapping, or a mapping whose
  `Rss` is below its `Size`: a mapping was not pre-touched, which is a bug in
  `cavalry-shm`, where every `create` and `open` pre-touches before it hands the
  mapping out and `tests/pre_touch.rs` reads the residency back
  ([ADR 0027](../decisions/0027-pre-touch-shared-mappings-at-map-time.md)). A fault in
  the harness's own memory inside a measured loop, rather than in the burst at the
  row's setup: the samples' buffer or the histogram was not written through before
  the loop, which `Samples::with_capacity` and `histogram()` in `bench/src/main.rs`
  do. A wake-up of a Cavalry thread on a pinned
  CPU from another CPU: a thread shares that CPU with a measured one; `ps -L -o
  tid,psr,comm` during the run shows where each thread sits, and under `--pin` the
  driver's recorder and replayer and the client's conductor belong on the lowest CPU
  outside the pins, with the driver's conductor there too during the UDP rows. A p99.99 that a second host reads far above `bench`'s with the same p50 and
  none of the above is the host's own tail, and its profile's baseline is where it is
  held. The second bench host's 1.6 µs against `bench`'s 0.6 µs, with no fault and no
  wake-up in its loops, was the clock, the next bullet and
  [ADR 0028](../decisions/0028-stamp-bench-samples-with-the-time-stamp-counter.md).
- A p99.99 far above the p99 whose slow samples come one or two messages at a time,
  spaced exactly 1 ms apart: the host's timekeeper, not the log. The harness's clock is
  the time stamp counter ([ADR 0028](../decisions/0028-stamp-bench-samples-with-the-time-stamp-counter.md)),
  which reads no shared data; a host whose counter is not invariant falls back to the
  monotonic clock, and every `clock_gettime` after the housekeeping CPU's tick then pays
  for the timekeeper's write. `grep -o -E 'constant_tsc|nonstop_tsc' /proc/cpuinfo | sort -u`
  says which the host has.
- `no baseline for profile`: expected on a laptop and on a shared runner. On the bench
  host it means the baseline was not recorded yet; record one as step 4 says.
- `--pin: could not bind the thread to CPU N`, or `could not bind the driver's conductor`
  (or `recorder`) `to CPU N`: the CPU is offline or outside the process's allowed set;
  `cat /sys/devices/system/cpu/online` says which CPUs exist. The harness's own threads
  fail as they pin, before a row runs. A driver thread pins itself from the hook
  `Driver::start_with_threads` runs first on that thread, so the harness checks the
  conductor's pin once the driver has answered its first command, and both driver
  threads' pins again once the driver has closed at the end of the row, which is where
  the recorder's is first known. A failed pin fails the run either way, and the row's
  numbers are never written.
- `--pin: no CPU outside P,S,C,R in the process's allowed set`: the harness was started
  from a shell or a cgroup whose allowed set lies inside the pins, and the driver's
  recorder and replayer and the client's conductor need one CPU outside them. `taskset -cp
  $$` prints the shell's allowed set. Run the harness from a shell that holds a
  housekeeping CPU too: `taskset -c 0-7 just bench --pin 8,10,12,14` runs it with CPUs 0
  to 7 in the set, and the pins themselves need not be in it, since a thread may bind
  itself to any online CPU its cgroup allows, as the bench host's runner does from a set
  of housekeeping CPUs alone.
- `--pin 8,10,12: the UDP rows need a fourth CPU for the receiver`: `--pin` named three
  CPUs and a UDP row is to run. Pass four, `--pin 8,10,12,14` on `bench` and
  `--pin 4,5,6,7` on `grip`, or `--only` a row without `udp` in its name; a receiver
  sharing a measured thread's CPU, or running with the housekeeping threads, gives a
  number the baseline cannot be compared with.
- `the udp benchmark failed: the stream did not connect in 10 s`, or the link rows' or
  the echo peer's `did not connect in 600 s`: the publication's setup frames were not
  answered, or no setup frame reached the subscription's endpoint, and the message says
  which. On the loopback that is a port another process took between the harness's
  check and the driver's bind, so run again; across the link it is the other host's
  harness not running, or running with the ends swapped, so that each host publishes
  to a port nobody receives on: `--link-here` is this host's end and `--link-peer` the
  other's, on both hosts, and `cavalry doctor` on either host says
  `udp-publication-not-connected` or `udp-subscription-no-image` while the harness
  waits ([Publish between two hosts](publish-between-two-hosts.md)).
- `the udp_mdc benchmark failed: the control channel's stream did not connect in 10 s`,
  or after the link rows `the link rows failed: the control channel's stream did not
  connect in 600 s`: the multi-destination cast rows' publication had no status message
  from either destination, which is what connects a publication on a control channel
  (`spec/udp.md`, "The sender"), or a subscription of this driver had no image. The
  line says `connected` or `not connected` for the publication and `has its image` or
  `has no image` for the measured subscription and, on the loopback, for the second
  destination's subscription.
  - On the loopback, both destinations are ports of `127.0.0.1` that the harness found
    free a moment before. A port that another process took in between fails earlier,
    at the subscription's add, with `Address already in use`, so here the ports were
    bound and the driver did not carry the stream. Run again. If it fails again, run
    `cavalry doctor --dir /dev/shm/cavalry-bench-<pid>-udp-mdc` while the harness waits,
    with the harness's process id (the directory is under the system's temporary
    directory on macOS), which says `udp-publication-not-connected` or
    `udp-subscription-no-image`, and read `channel.destinations` for the control
    channel's endpoint, which is 2 once both `add_destination` calls have landed.
  - Across the link, the control channel and the measured subscription are on the
    host part of this host's `--link-here`, and the wait does not need the peer's
    answer, so the line is about this host alone; the link rows connected just before
    on the same address. Check that the address is this host's with `ip -brief
    address`, and that nothing on the host filters UDP between two of its own ports.
- `message N of M did not reach the subscriber in 10 s`: with one message in flight the
  stream stopped. Across the link the peer stopped echoing, or the cable lost a datagram
  the sender no longer holds; on the loopback the driver's sender or receiver stalled.
  `cavalry doctor` on the host names the image's loss from its counters. On the
  `_udp_mdc` rows, the sender's `fc=min` waits for the slower of the two destinations'
  images, so the stall can be the destination that is not measured: on the loopback the
  line says `at either destination`, and the drain's own error comes first when the
  drain failed; across the link it says `the peer stopped reading the second
  destination's image`. A peer built from a commit before the echo skipped that image
  echoes it, and once the echo has filled its publication's window of 8 MiB and
  `bench`'s receiver window of 128 KiB, since nothing on `bench` polls the link
  subscription then, each claim waits a second before the peer drops the message: the run then crawls at about a message a second instead of
  stopping, which at `--body 448` and `--messages 100000` outlasted ten minutes on a
  CI runner's loopback. Run the same commit's harness on both hosts.
- The peer's `the stream from <address> went after N messages without its end`: the
  measuring side's harness stopped before it closed its publication, or the image timed
  out on the peer after 10 s without a datagram; the measuring side's own error says
  which, and the line's `image.ended` and `image.timed_out` counts say which the peer
  saw. A peer that ends this way exits 1, so the pair's run is red on both sides.
- The peer's `no message for 600 s after N echoed`: the measuring side stopped sending
  without ending the stream and its driver kept the image alive with heartbeats, a
  harness stalled on the other host; its own log says where.
- `a send endpoint still carried a publication 3 s past the publication linger`: the
  driver did not remove the closed publication once its linger ended, five seconds
  after the close at most; `cavalry doctor` on the host lists the endpoint with its
  count, and the driver's sender is the thread to look at.
- `the client benchmark failed: the client subscriber failed: ...`: the subscriber of the
  client rows got an error from `Subscription::poll`, and the rest of the line is that
  error, which says what to do. The publisher stops as soon as its subscriber has
  returned, instead of retrying a full log for ever.
- `the client benchmark failed: the publisher was back-pressured for over 10 s`: the
  client rows' subscriber is alive but has not read for 10 seconds. Look for a stopped
  or starved subscriber CPU under `--pin`, then run the harness again.
- The harness refuses to start: it needs to create files under `/dev/shm` or the
  system's temporary directory and at least two cores; the error names what it could
  not do.
- `cavalry-bench: removed N entries under /dev/shm that bench processes no longer
  running left`, before the table: not a failure. Each row keeps its files in
  `/dev/shm/cavalry-bench-<pid>-<benchmark>`, with a `.log` and a `.probe` directory
  beside it for some rows, and removes them when it ends, passed or failed. A process
  that is killed first, a CI job that was cancelled or stopped at its timeout,
  or a run stopped with Ctrl-C, leaves them, and on `/dev/shm` they are memory. So
  every run begins by removing its own user's entries whose process no longer runs.
  An entry of a running process is never removed, so two runs on one host do not
  disturb each other. A process counts as running when this run can see it: a bench
  in a container with its own process ids that shares this `/dev/shm` is not seen,
  so give such a container a `/dev/shm` of its own.
- The same line with `N entries under /dev/shm that such processes left belong to
  another user and were not touched`: the entries belong to a process that has ended
  and to a user this run is not, the CI runner's when the run is by hand. The next run
  as that user removes them. To remove them now, as that user, for a process id that
  `ps -p <pid>` no longer finds: `rm -r /dev/shm/cavalry-bench-<pid>-*`.
  `bench/host/check.sh` prints how full `/dev/shm` is.
- The same line with `N entries that such processes left could not be removed, the
  first: <path>: <error>`: an entry of this user's would not go, and the error says
  why. An entry is renamed `cavalry-bench-<pid>-swept-<n>`, under this run's process
  id, before it is removed, so that is the name it has now when the removal failed.
  The next run tries it again; remove it by hand once the error's cause is gone.
- The same line with `N entries under /dev/shm are named for other bench processes
  and none was removed`, and then the reason. `which of them have ended cannot be
  told here`: the run found neither a `/proc` with its own process in it nor a
  `ps -p` that finds its own process, so it could not tell a killed bench from a
  running one. `this process's user could not be read`: `/proc/self/status` had no
  `Uid:` line, or `ps -o uid=` printed none, so the run could not tell its own
  entries from another user's. Either way it removed nothing: remove what a killed
  bench left by hand, as above.
- `the recorded_purging benchmark failed: the purge removed no file of the pile in 60 s`:
  the replayer admitted the purge but removed nothing in a minute. Listing the largest
  pile takes the replayer a few seconds and no more; a replayer that removes nothing in
  sixty is stuck, which is a driver bug under invariant 3: keep the run's first line
  and report it. A purge the driver refused, or a purger that could not connect, is
  not this line: the benchmark fails with the refusal's own message.
- `the purge did not outlast the loop in every run` under the table: in at least one
  run the pile ran out before the measured loop ended, so part of that run's samples
  had no file work beside them. The row prints and is reported either way. The pile is
  sized to last about 2.5 s, so a row whose warm-up and loop take longer than that
  outruns it: run it with fewer `--messages`. On a file system so fast that 1,000,000
  files last less than the row, the bound is `PILE_MOST` in `bench/src/main.rs`, a
  change to the harness and never a knob. When the pile runs out inside the loop the
  purge's reply is handled inside the counting window, so such a run can also fail
  with `allocations per message` above 0, the conductor's answer to the command and
  not the path's.
- `the recorded_purging benchmark failed: purging the pile: command lost
  (response-timeout): no answer to purge segments within 10 s`: the replayer needed
  longer than the client's response timeout to remove the pile. The pile is what a
  probe removed in about 2.5 s just before the run, so the replayer removed files more
  than four times slower than the probe did: something else was writing to the bench
  directory's file system, or the replayer's CPU was busy. The message's advice is the
  client's for any command and does not fit here: the driver is not stalled. Run the
  row again with nothing else on that file system. If it repeats on an idle host, keep
  the run's first line and report it.
