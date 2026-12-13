# Story 17.4.4 — Response header values shared (CORS, `Server-Timing`)

**GitHub issue:** [#611](https://github.com/microscaler/BRRTRouter/issues/611) (sub-issue of [#594](https://github.com/microscaler/BRRTRouter/issues/594))  
**Parent:** [Story 17.4](story-17.4-parse-owned-strings.md) · **Epic:** [Epic 17](README.md)  
**Wave:** 2  
**Effort:** S  
**Breaking:** no (internal)  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
The target story 17.2 could not reach: CORS still costs 6 allocations per request because a response owned its header values as `String`s. With 17.4.2 a value can be shared.

## Delivery
- CORS values that are the same for every request of a route (allowed methods, allowed headers, exposed headers, `Vary`) are built once and shared; the echoed origin shares the request's own `Origin` value.
- `Server-Timing`: appending an entry does not rebuild a shared value more than once per response.
- Other framework-set headers whose value is constant or already held (the route's content type) are shared, not copied.
- Target: CORS at most 2 allocations per request. Prototype: 6 to 0.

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
| P1 | `tests/cors_wire_pin_tests.rs` | passes unchanged |
| P2 | Two responses of one route | their CORS values share a buffer |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | A handler's own `Vary` or exposed headers | merged as before |
| N2 | Disallowed origin, `x-cors: false` | no CORS headers, as before |

## Acceptance criteria
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] Budget lowered; PR body carries all six before/after measures; ledger row added.
- [ ] `llmwiki` page and `log.md` updated.
