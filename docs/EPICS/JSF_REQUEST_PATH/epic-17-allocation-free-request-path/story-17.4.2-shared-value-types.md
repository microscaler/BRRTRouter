# Story 17.4.2 — Shared values in `HeaderVec` and `ParamVec`: the one breaking change

**GitHub issue:** [#609](https://github.com/microscaler/BRRTRouter/issues/609) (sub-issue of [#594](https://github.com/microscaler/BRRTRouter/issues/594))  
**Parent:** [Story 17.4](story-17.4-parse-owned-strings.md) · **Epic:** [Epic 17](README.md)  
**Wave:** 2  
**Effort:** L  
**Breaking:** **yes** (the only breaking sub-story)  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
The public type change of the epic, on its own and with no behaviour change: what holds the values changes, how they are produced does not. Everything after it is internal.

## Delivery
- `HeaderVec` and `ParamVec` keep their shape (a `SmallVec` of pairs, 16 and 8 inline); the value type, and the name type, becomes `SharedStr`.
- `HandlerRequest::path`, `handler_name` and `raw_query`, and `TypedHandlerRequest::path` and `handler_name`, become `SharedStr`.
- `HandlerResponse::set_header` and `with_header` take `impl Into<SharedStr>`: a caller passing a `String` or a `&str` compiles unchanged.
- `Middleware`, `SecurityProvider`, `SecurityRequest`'s accessors and `RequestHookContext` keep their signatures.
- Generator templates: no change expected; the generated code reads through `get_header`, `get_query_param`, `get_path_param` and `get_cookie`. The generated pet store must build untouched.
- Migration note (PR body and `docs/`): building a pair from a `String` (`headers.push((name, value))` becomes `value.into()`, or the calls from 17.4.1), and a `String` field read by value (`req.path.clone()` becomes `req.path.to_string()`).
- Allocations must not rise: a value that is formatted and then stored must not cost a second allocation (`From<String>` copies into a new buffer).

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
| P1 | The pin tests of 17.4.1 | pass unchanged |
| P2 | A consumer-style handler, middleware and security provider written against the 17.4.1 surface | compile and pass unchanged |
| P3 | Header entry size | 40 bytes for `(Arc<str>, SharedStr)` or 48 for `(SharedStr, SharedStr)`, as decided in the PR |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | Wire behaviour of every existing pin test (CORS, after hooks, parse) | byte for byte unchanged |
| N2 | A value kept after its request | documented: store it as a `String` |

## Acceptance criteria
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] Allocations and bytes per request do not rise in any scenario or configuration; PR body carries all six before/after measures; ledger row added.
- [ ] Migration note published; `llmwiki` page and `log.md` updated.
