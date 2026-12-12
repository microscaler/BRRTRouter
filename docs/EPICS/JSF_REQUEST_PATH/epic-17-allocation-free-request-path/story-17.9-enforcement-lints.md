# Story 17.9 — Enforcement: lints, cargo rules and the path to zero

**GitHub issue:** [#599](https://github.com/microscaler/BRRTRouter/issues/599)  
**Epic:** [Epic 17](README.md)  
**Wave:** 4  
**Effort:** L  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
The objective of the epic: make the rule mechanical so it cannot erode again.

## Delivery
- `clippy.toml` `disallowed-methods`/`disallowed-types` for the request-path modules (`server::request`, `server::service` hot section, `router`, `dispatcher`, `middleware`, `typed`): `String::from`, `str::to_string`, `str::to_owned`, `str::to_lowercase`, `Vec::new`/`with_capacity`, `Box::new`, `HashMap::new`, `Arc::new`, each with the allowed alternative in the reason. Macros are configured separately: `disallowed-macros` for `format!` (and `vec!`), with `clippy::disallowed_macros` denied in the same modules and in the CI step. Start-up and error paths opt out with `#[allow]` plus a reason.
- Module-level `#![deny(...)]` lists extended to every request-path module (today: router and dispatcher only).
- CI: the `alloc-budget` job from 17.1 is required; a dylint or `cargo xtask alloc-audit` that fails on a new allocation site attributed to a request-path module.
- ADR: per-connection arena or buffers to reach zero on the steady-state path, with what `may_minihttp` must expose.
- Budget after 17.2 to 17.8: at most 45 with telemetry off.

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
| P1 | Clean tree | lint job passes |
| P2 | Allowed start-up allocation with reason | passes |
| P3 | Budget file matches measured | passes |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | `format!` added in `server::request` | lint job fails |
| N2 | `#[allow]` without a reason | fails |
| N3 | New allocation site in dispatch | audit fails and names the site |

## Acceptance criteria
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] Budget lowered; PR body carries all six before/after measures; ledger row added.
- [ ] `llmwiki` page and `log.md` updated.
