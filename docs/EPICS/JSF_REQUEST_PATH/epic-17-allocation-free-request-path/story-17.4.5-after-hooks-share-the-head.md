# Story 17.4.5 — The after hooks share the request head

**GitHub issue:** [#612](https://github.com/microscaler/BRRTRouter/issues/612) (sub-issue of [#594](https://github.com/microscaler/BRRTRouter/issues/594))  
**Parent:** [Story 17.4](story-17.4-parse-owned-strings.md) · **Epic:** [Epic 17](README.md)  
**Wave:** 2  
**Effort:** S  
**Breaking:** no (internal; one deprecation)  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
The target story 17.3 could not reach: the copy of the request for the `after` hooks still costs 4 allocations (route path, handler name, `Origin`, `Host`).

## Delivery
- The request the `after` hooks are given shares the handler's request head: the path and the handler name come from the route, header, cookie and parameter values are reference-count increments.
- `Middleware::after_request_parts` and `AfterRequestParts` no longer change what is copied (nothing is). They stay, deprecated, so existing middleware compiles.
- Target: 0 allocations for the copy. Prototype: dispatch 14 to 9, the typed wrapper 27 to 24.
- Closes out story 17.4: the parent story's outcome and ladder are completed here.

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
| P1 | `tests/after_hook_request_pin_tests.rs` | passes unchanged |
| P2 | A middleware that does not override `after_request_parts` | sees the whole head, at no allocation |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | 504, panic and 503 paths | as pinned in 17.3 |

## Acceptance criteria
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] Budget lowered; PR body carries all six before/after measures; ledger row added.
- [ ] Parent story closed out; `llmwiki` page and `log.md` updated.
