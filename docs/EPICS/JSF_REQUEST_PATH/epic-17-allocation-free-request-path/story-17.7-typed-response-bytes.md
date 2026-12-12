# Story 17.7 — Typed response straight to bytes when it is not being checked

**GitHub issue:** [#597](https://github.com/microscaler/BRRTRouter/issues/597)  
**Epic:** [Epic 17](README.md)  
**Wave:** 3  
**Effort:** L  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
A typed response becomes a `serde_json::Value` (12 allocations for the pet), is checked, then serialised. When response validation is `off` or this response is sampled out, the value is pure cost.

## Delivery
- When the response will not be validated, serialise the typed response directly into the write buffer.
- The direct path writes the bytes today's path writes for every body shape. A typed `String` is written as its text without JSON quotes (and `text/plain` unless the route's content type says JSON), not as `"…"`; `null` and empty bodies keep their current treatment. Where a shape cannot be reproduced without the intermediate value, that shape stays on today's path.
- When it will be validated, keep today's path. Record the decision in ADR 006.
- The generator template change is reviewed against every consumer (templates affect all of them); regenerate `examples/pet_store` in the same PR (it is currently stale: `Pet.id` is `i32`, the generator emits `i64`).
- Target: 0 allocations for the response body when unchecked.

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
| P1 | `BRRTR_RESPONSE_VALIDATION=off` | identical bytes on the wire |
| P2 | `sample:0.5` | checked responses validated, others direct |
| P3 | `x-brrtrouter-validate-response: true` | always the checked path |
| P4 | Typed `String` response, validation `off` | `hi` on the wire, not `"hi"`; same `Content-Type` as before |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | `full` with a mismatching response | 500 as before |
| N2 | Serialisation error | 500 problem, no partial write |
| N3 | Proxy (untyped) handler | unchanged path |

## Acceptance criteria
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] Budget lowered; PR body carries all six before/after measures; ledger row added.
- [ ] `llmwiki` page and `log.md` updated.
