# Story 17.4.3 — Parse into one request-head buffer

**GitHub issue:** [#610](https://github.com/microscaler/BRRTRouter/issues/610) (sub-issue of [#594](https://github.com/microscaler/BRRTRouter/issues/594))  
**Parent:** [Story 17.4](story-17.4-parse-owned-strings.md) · **Epic:** [Epic 17](README.md)  
**Wave:** 2  
**Effort:** M  
**Breaking:** no (internal)  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
`parse_request` and `parse_cookies` make 21 allocations for a ten-header request. With the types of 17.4.2 in place, every value can be a range of one buffer.

## Delivery
- Every header value, the request target and path, header names the interner does not know, cookie names and the decoded query names and values are written once into one buffer per request; each is a `SharedStr` range of it.
- The lossy UTF-8 conversion of a header value and the percent-decoding of a query value write their result into the same buffer. The raw query stays the original octets, so the proxy forwards what it received.
- Cookie values are sub-ranges of the `Cookie` header's value.
- One copy of the request head, inside BRRTRouter. No change to `may_minihttp`.
- Target: at most 2 allocations for parse on a request with no body. Prototype with values only: 21 to 10.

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
| P1 | The pin tests of 17.4.1 (P1 to P4) | pass unchanged |
| P2 | All values of one request | share one buffer |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | The pin tests of 17.4.1 (N1 to N3) | pass unchanged |
| N2 | A value that grows when converted (non-UTF-8 bytes) | still one buffer, correct text |

## Acceptance criteria
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] Budget lowered; PR body carries all six before/after measures; ledger row added.
- [ ] `llmwiki` page and `log.md` updated.
