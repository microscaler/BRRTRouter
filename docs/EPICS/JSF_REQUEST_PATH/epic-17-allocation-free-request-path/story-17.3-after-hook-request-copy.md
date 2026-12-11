# Story 17.3 — No request copy for the after hooks

**GitHub issue:** [#593](https://github.com/microscaler/BRRTRouter/issues/593)  
**Epic:** [Epic 17](README.md)  
**Wave:** 1  
**Effort:** S  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
`HandlerRequest::without_payload` clones the request's metadata for the `after` hooks: 16 allocations on every request, whether or not a hook reads them.

## Delivery
- The fields the hooks read (method, path, handler name, headers, request id, tenant) are shared, not cloned: `Arc` the immutable request head once at dispatch, or pass a borrowed view built before the move.
- Middleware trait stays source-compatible for consumers, or the change ships with a migration note and a generator template check.
- Target: 0 allocations for the copy.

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
| P1 | Metrics `after` sees method, route, status | unchanged series |
| P2 | CORS `after` sees `Origin` | unchanged headers |
| P3 | Custom middleware reading a header in `after` | still works |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | Handler times out (504) | `after` still runs with the request head |
| N2 | Handler panics (500) | `after` still runs |
| N3 | Queue full (503) | no leak of the shared head |

## Acceptance criteria
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] Budget lowered; PR body carries all six before/after measures; ledger row added.
- [ ] `llmwiki` page and `log.md` updated.
