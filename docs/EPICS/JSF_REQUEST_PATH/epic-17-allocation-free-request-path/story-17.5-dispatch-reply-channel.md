# Story 17.5 — Dispatch: reuse the reply channel and the handler wrapper

**GitHub issue:** [#595](https://github.com/microscaler/BRRTRouter/issues/595)  
**Epic:** [Epic 17](README.md)  
**Wave:** 2  
**Effort:** M  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
Dispatch makes 10 allocations (a reply channel per request 3, parking 4, the dispatcher 2, send 1) and the typed handler's wrapper another 7.

## Delivery
- One reply slot per connection coroutine, reused across requests on that connection; a late reply after a 504 must not be delivered to the next request (generation counter).
- The boxed `HandlerRequest`/`HandlerResponse` are recycled or sent unboxed if the channel allows.
- The typed wrapper (`spawn_typed_with_stack_size_and_name`) does not build a `HashMap` per request.
- Target: dispatch plus wrapper at most 4.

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
| P1 | 1,000 requests on one connection | one reply slot allocated |
| P2 | Two connections interleaved | replies never cross |
| P3 | Deadline hit then next request | next request gets its own reply |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | Late reply after 504 | dropped, not seen by the next request |
| N2 | Handler panic | 500, slot reusable |
| N3 | Client disconnect mid-request | slot released |

## Acceptance criteria
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] Budget lowered; PR body carries all six before/after measures; ledger row added.
- [ ] `llmwiki` page and `log.md` updated.
