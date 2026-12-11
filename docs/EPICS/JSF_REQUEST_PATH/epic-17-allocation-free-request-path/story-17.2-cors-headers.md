# Story 17.2 — CORS response headers without per-request allocation

**GitHub issue:** [#592](https://github.com/microscaler/BRRTRouter/issues/592)  
**Epic:** [Epic 17](README.md)  
**Wave:** 1  
**Effort:** M  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
CORS is 19 of 129: `HandlerResponse::set_header` from `CorsMiddleware::after` (6), the hook itself (7), `vary_merge` (4), `validate_origin` (2).

## Delivery
- Header names are `&'static str`; per-route values (`Access-Control-Allow-Methods`, `-Headers`, `-Expose-Headers`, `Max-Age`) are built once when the route policy is built and shared (`Arc<str>`).
- `Access-Control-Expose-Headers` keeps its per-response merge: only the configured part (and `server-timing`) is prebuilt. When the handler or a proxied backend already set the header, its names are kept and merged as today (`exposed_header_list`); the prebuilt value is used as is only when the response has none.
- `Vary` merge does not allocate when the response has no `Vary` yet.
- Origin validation compares without lowercasing into a new `String`.
- Target: CORS at most 2 allocations per request (the echoed origin).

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
| P1 | Allowed origin, simple GET | same headers as before, byte for byte |
| P2 | Preflight | unchanged response |
| P3 | Response already has `Vary: Accept-Encoding` | merged once, no duplicate |
| P4 | Handler set `Access-Control-Expose-Headers: X-Total-Count` | its names kept, configured names added once, as before |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | Disallowed origin | no CORS headers, unchanged status |
| N2 | `x-cors: false` route | no CORS headers |
| N3 | Credentials with wildcard origin | still rejected at start-up |

## Acceptance criteria
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] Budget lowered; PR body carries all six before/after measures; ledger row added.
- [ ] `llmwiki` page and `log.md` updated.
