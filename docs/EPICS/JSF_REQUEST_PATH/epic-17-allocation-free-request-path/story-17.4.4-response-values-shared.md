# Story 17.4.4 — Response header values shared (CORS, `Server-Timing`)

**GitHub issue:** [#611](https://github.com/microscaler/BRRTRouter/issues/611) (sub-issue of [#594](https://github.com/microscaler/BRRTRouter/issues/594))  
**Parent:** [Story 17.4](story-17.4-parse-owned-strings.md) · **Epic:** [Epic 17](README.md)  
**Wave:** 2  
**Effort:** S  
**Breaking:** no (internal)  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
The target story 17.2 could not reach: CORS cost 6 allocations per request because a response owned its header values as `String`s. 17.4.2 shared the policy's joined lists and `Vary` (6 to 2, the target). This story shares what is left on a response.

## Delivery
- The echoed origin shares the request's own `Origin` value (allowed methods, allowed headers, exposed headers and `Vary` are shared since 17.4.2); `"true"` for `Access-Control-Allow-Credentials` is one shared value.
- `Server-Timing`: appending an entry does not rebuild a shared value more than once per response.
- Other framework-set headers whose value is constant or already held (the route's content type) are shared, not copied.
- Target: CORS 0 allocations per request (2 after 17.4.2: the origin, copied for `Access-Control-Allow-Origin` and for `Timing-Allow-Origin`).
- The CORS preflight response and the merge paths (`Vary` or `Access-Control-Expose-Headers` already on the response) build a `String` and copy it: format them into the value's buffer (`SharedStr::from_fmt`) or share the prebuilt value.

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
