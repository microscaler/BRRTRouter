# Story 17.4.3 — Parse into one request-head buffer

**GitHub issue:** [#610](https://github.com/microscaler/BRRTRouter/issues/610) (sub-issue of [#594](https://github.com/microscaler/BRRTRouter/issues/594))  
**Parent:** [Story 17.4](story-17.4-parse-owned-strings.md) · **Epic:** [Epic 17](README.md)  
**Wave:** 2  
**Effort:** M  
**Breaking:** no (internal)  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
`parse_request` and `parse_cookies` made 21 allocations for a ten-header request. 17.4.2 put the header values in one buffer and made cookie values ranges of the `cookie` header (21 to 9). This story does the rest.

## Delivery
- The request target and path and the decoded query values join the header values in the one buffer per request (`shared_header_values` of 17.4.2 becomes the head buffer); each is a `SharedStr` range of it. Names stay `Arc<str>` (17.4.2 measured a wider entry at 528 bytes more per request): a query or cookie name a route declares is interned at start-up, like the common header names; an undeclared one is still copied.
- The buffer is gathered on the stack today (1 KiB inline, then the heap). Decide here whether it moves to a scratch kept by the connection, and measure both.
- The lossy UTF-8 conversion of a header value and the percent-decoding of a query value write their result into the same buffer. The raw query stays the original octets, so the proxy forwards what it received.
- One copy of the request head, inside BRRTRouter. No change to `may_minihttp`.
- Target: at most 2 allocations for parse on a request with no body and no undeclared names (9 after 17.4.2).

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
