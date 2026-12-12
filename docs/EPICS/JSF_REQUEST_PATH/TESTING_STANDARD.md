# JSF request path — Testing Standard

Same hard rules as [`../FRAMEWORK_MATURITY/TESTING_STANDARD.md`](../FRAMEWORK_MATURITY/TESTING_STANDARD.md), plus a
measured before/after on every PR. All of it runs on one dev machine, quiet, same binary layout before and after, and goes in the PR
body as one table per configuration (telemetry off, OTLP, JSON log).

| # | Measure | How | Gate |
|---|---------|-----|------|
| 1 | Allocations per request | `benches/request_path.rs`, every non-BFF scenario | must fall for the story's stage; `benches/alloc_budget.toml` lowered to the measured count in the same PR. Story 17.1 sets the baseline instead: it creates the file at the measured counts and passes with no reduction |
| 2 | Bytes allocated per request | same run | must not rise |
| 3 | By-stage allocation table | `BRRTR_BENCH_LOG=off BRRTR_BENCH_SITES=1 BRRTR_BENCH_N=300`; a story that changes telemetry (17.8) adds the same table under `BRRTR_BENCH_OTEL=prod` and under the default JSON log layer (`PERF_STAGE_CONFIGS="off otlp json_log"` for `scripts/perf-before-after.sh`) | before and after shown |
| 4 | Latency | `request_path` µs per request, interleaved before/after, n = 5,000 x 5, two rounds; p50 and p99 from the load run | must not get worse (outside ±3 % noise) |
| 5 | Throughput | the repo's load test (`just` goose recipe against the release pet store), same duration and users before and after: requests per second, failures | must not fall |
| 6 | Memory under load | peak and steady RSS of the pet store during run 5 (`process_resident_memory_bytes`), plus `>=64KiB` allocations per request from run 1 | must not rise |

Rules:

1. Wire behaviour is pinned by a test before the change (headers, status, body bytes), so the diff is provably allocation-only.
2. A story that removes allocations but worsens latency, throughput or memory does not merge as is: the PR says so and proposes the alternative.
3. Results are appended to the budget ledger in [`BUILD_BOARD.md`](BUILD_BOARD.md) and to `docs/perf/copy-and-borrow-audit.md`.

## Workflow rules

1. **Strictly serial, off main.** One story, one PR, one at a time. Every PR is branched from `main` with base `main`. No stacked PRs, no git worktrees, no second clone, no parallel work. The next story starts only when the previous PR is merged.
2. **Review comments are part of the work.** For every PR: read the comments, the review threads and the CI checks. Each one is either fixed in a new commit on that PR's branch (never force-pushed) or answered with the reason it is not being changed. Reply on the thread with what changed and in which commit, then resolve it. A thread is never resolved unanswered. A failing check counts as a comment.
3. **Gate for the next story:** the previous PR is merged and has no unresolved threads.
4. **Checkout hygiene.** Work in the main checkout only; it is clean and on `main` whenever work pauses.
