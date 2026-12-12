# Story 17.1 — Allocation budget gate and trustworthy measurement

**GitHub issue:** [#591](https://github.com/microscaler/BRRTRouter/issues/591)  
**Epic:** [Epic 17](README.md)  
**Wave:** 0  
**Effort:** M  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
Before anything is removed, make the count a test. Today the numbers live in a wiki table that went stale within a week (254 recorded on 6 Nov; 264 at `f42b6ba`).

## Delivery
- `tests/alloc_budget_tests.rs` (or a `--check` mode of `benches/request_path.rs`) serves the pet store in-process and asserts allocations per request for every non-BFF scenario against `benches/alloc_budget.toml`, for telemetry off, `BRRTR_BENCH_OTEL=prod` and the default JSON log layer.
- A count above budget fails. A count more than 2 below budget also fails, with a message to lower the budget in the same PR (the ratchet).
- Fix `BRRTR_BENCH_SITES=<n>` for n > 1: the sampler's own allocations advance the counter it samples on, so the shares alias (only ~18 of 129 positions were sampled at n=37). Count sampled allocations on a separate counter, and vary the distance between samples (n on average): a fixed distance still aliases when n divides the allocations per request (n = 43 with 129 looks at three positions only).
- The sampler's own allocations (the backtrace, the site table) are excluded from the measured totals too: a sampled run reports the same allocations and bytes per request as an unsampled one.
- `BRRTR_BENCH_SITES` output gains a `--by-stage` grouping (parse, route, security, validation, dispatch, handler, middleware, telemetry, write) so every story reports the same table.
- CI job `alloc-budget` runs the check on every PR.
- `scripts/perf-before-after.sh <base-ref>`: builds both refs, runs gates 1 to 6 of the testing standard interleaved, and prints the PR-body tables. Establishes the baseline latency, throughput and RSS row of the ledger.
- Refresh `llmwiki/topics/access-log-and-span-toggles.md` with the current counts.

## Non-functional requirements
| ID | Requirement |
|----|-------------|
| NFR-1 | No behaviour change on the wire unless the story says so. |
| NFR-2 | Before/after in the PR body per the testing standard: allocations, bytes, by-stage table, latency, throughput, RSS. Budget lowered in the same PR. |
| NFR-3 | No `unsafe` added without an ADR. |
| NFR-4 | Latency, throughput and memory under load not worse (gates 4 to 6 of the testing standard). |

## Unit tests
### Positive
| ID | Scenario | Assert |
|----|----------|--------|
| P1 | Budget equals measured count | pass |
| P2 | Scenario with body (`add_pet_json_body`) | counted and budgeted |
| P3 | `BRRTR_BENCH_SITES=37` vs `=1`, and a period that divides the count per request vs `=1` | shares agree within 2 points; allocations per request equal the unsampled count |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | Budget lowered by 5 without a code change | test fails, names scenario and counts |
| N2 | Budget left 5 above measured | test fails with ratchet message |
| N3 | Unknown scenario in budget file | test fails |

## Acceptance criteria
- [x] Delivery complete; tests above present and named per the standard. Except: the CI job `alloc-budget` is written but not in `.github/workflows/ci.yml` (the push needs a token with the `workflow` scope), so the check is a command until it is.
- [x] Budget file created at the measured counts (this story sets the baseline; there is nothing to lower yet); PR body carries all six before/after measures; ledger row added.
- [x] `llmwiki` page and `log.md` updated.
