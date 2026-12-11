# Story 17.4 — Parse without owned strings per header

**GitHub issue:** [#594](https://github.com/microscaler/BRRTRouter/issues/594)  
**Epic:** [Epic 17](README.md)  
**Wave:** 2  
**Effort:** L  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
`parse_request` and `parse_cookies` make 21 allocations for a ten-header request: an owned name and value per header, per cookie and per query pair.

## Delivery
- Header names are interned: known names resolve to `&'static str`, others to a small per-connection interner.
- Header, cookie and query values are slices into one request-head buffer that is copied once and moved with the request (`Bytes`/`Arc<[u8]>` plus ranges), since the request crosses to the handler coroutine.
- A value that is not a verbatim slice of the head is written once into a second, per-request scratch buffer that moves with the request, and sliced from there: a percent-decoded query or path value (`country=South%20Africa` is `South Africa` to the handler), and a header value that needed the lossy UTF-8 conversion. The raw query stays a slice of the head, so the proxy still forwards the original octets. The scratch buffer is allocated only when the first such value appears.
- `HeaderVec`/`ParamVec` keep their inline capacity (16 and 8); spilling is counted (`brrtrouter_request_vec_spill_total`).
- Target: at most 2 allocations for parse on a request with no body (3 when a value needs decoding).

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
| P1 | Ten headers, one cookie header with two cookies | same parsed values |
| P2 | Percent-encoded query | decoded identically; raw query for the proxy unchanged |
| P3 | 17 headers | spills, still correct, counted |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | Malformed header line | 400 as before |
| N2 | Over-long request target | 414 as before |
| N3 | Non-UTF-8 header value | same behaviour as before, no panic |

## Acceptance criteria
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] Budget lowered; PR body carries all six before/after measures; ledger row added.
- [ ] `llmwiki` page and `log.md` updated.
