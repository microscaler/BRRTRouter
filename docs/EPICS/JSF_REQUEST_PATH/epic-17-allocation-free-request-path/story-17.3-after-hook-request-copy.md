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

## Outcome
The copy went from 16 allocations per request to 4 (`get_pet`: 115 to 103 with telemetry off; 11 to 14 fewer in the other scenarios, which carry more or fewer parameters and headers). `Middleware::after_request_parts()` is a new provided method: a middleware says which parts of the request its `after` hook reads, and the dispatcher copies the union instead of the whole head. The default is everything, so a middleware that does not override it sees exactly what it saw before, and the trait stays source-compatible. The built-in middleware declare what they read; with metrics and CORS registered (what a generated service installs) the copy is the route path, the handler name and the `Origin` and `Host` values.

**The target of 0 is not reachable without a public type change.** `after` takes `&HandlerRequest`, whose fields are owned (`String`, `(Arc<str>, String)` pairs), and the request itself has been moved to the handler by the time the hooks run, so whatever a hook reads has to be a second copy. Zero needs the head to be shared between the handler's request and the hooks' view (an `Arc` of the head, or values that are slices of one shared buffer), which changes the types of `HandlerRequest`'s public fields for every consumer and for the generated code. Story 17.4 makes that change for header, cookie and query values; with it the remaining 4 become reference-count increments. A consumer's own middleware keeps paying the full copy until it overrides `after_request_parts`.

Generator templates: not affected. They register middleware (`templates/main.rs.txt`) and implement none.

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
| N1 | Handler times out (504) | response and hook calls exactly as before the change: today the 504 returns before the `after` hooks run (`dispatch_with_id`), and this story does not change that |
| N2 | Handler panics | status and `after` hook calls exactly as before the change |
| N3 | Queue full (503) | no leak of the shared head |

Each negative case is pinned by a test written against the code before the change. Running the `after` hooks on a 504 would let every hook alter that response (each gets `&mut` to it); that is a behaviour change with its own compatibility note and is not part of this story.

## Acceptance criteria
- [x] Delivery complete; tests above present and named per the standard. Except the target: 4, not 0 (see Outcome).
- [x] Budget lowered; PR body carries all six before/after measures; ledger row added.
- [x] `llmwiki` page and `log.md` updated.
