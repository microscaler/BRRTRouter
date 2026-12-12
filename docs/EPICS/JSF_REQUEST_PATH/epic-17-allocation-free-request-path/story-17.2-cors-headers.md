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

## Outcome
CORS went from 20 allocations per request to 6 (`get_pet`: 129 to 115 with telemetry off; the same 14 in every scenario and configuration). The hooks no longer allocate anything of their own: no header name, no joined list, no `Vary` or exposed-header merge when the response has neither, no owned origin in `before`, no cloned route policy.

The 6 that remain are the values of the six headers the hook sets (`Access-Control-Allow-Origin`, `-Allow-Methods`, `-Allow-Headers`, `-Expose-Headers`, `Timing-Allow-Origin`, `Vary`): a response owns its header values as `String`s (`HeaderVec` is `(Arc<str>, String)`), so a prebuilt value still has to be copied into one. **The target of 2 is not reachable without changing that type**, which is public API for every consumer and for the generated code. Story 17.4 changes how header values are held for the request side; the response side belongs with it, and the target of 2 for CORS moves there (4 of the 6 values are the same for every request of a route).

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
- [x] Delivery complete; tests above present and named per the standard. Except the target: 6, not 2 (see Outcome).
- [x] Budget lowered; PR body carries all six before/after measures; ledger row added.
- [x] `llmwiki` page and `log.md` updated.
