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
- `HeaderVec` and `ParamVec` keep their shape (a `SmallVec` of pairs, 16 and 8 inline); the value type becomes `SharedStr`. An entry stays 40 bytes.
- `HandlerRequest::path`, `handler_name` and `raw_query`, `RouteMatch::handler_name`, and `TypedHandlerRequest::path` and `handler_name`, become `SharedStr`.
- `TypedHandlerRequest::path_params` and `query_params` become [`Params`](../../../../src/typed/params.rs): the request's own parameter vectors, read like the map they replace (`get`, `contains_key`, `iter`, `len`). The typed layer no longer builds two `HashMap<String, String>`s for every request.
- `HandlerResponse::set_header` and `with_header`, and `RequestHookContext::set_header`, take `impl Into<SharedStr>`: a caller passing a `String` or a `&str` compiles unchanged.
- `Middleware`, `SecurityProvider`, `SecurityRequest`'s accessors and `RequestHookContext` keep their signatures.
- Generator templates: no change. The generated pet store and the bench build untouched.
- New, for code that builds values: `SharedStr::from_fmt` (format into the value's buffer: one allocation, where `format!` then `into()` costs two), `TypedHandlerRequest::new` with `with_path_params` / `with_query_params` / `with_jwt_claims`, `RouteMeta::content_type_str_for`.
- Migration: [`docs/MIGRATION_17_4_2_SHARED_VALUES.md`](../../../MIGRATION_17_4_2_SHARED_VALUES.md) lists every pattern that breaks with its replacement; `scripts/migrate_shared_values.py` makes the mechanical edits (368 of the places in this repository's own tests; the compiler pointed at 23 more).

### Decided in the pull request
- **Names stay `Arc<str>`.** A `(SharedStr, SharedStr)` entry is 48 bytes; a request carries 48 inline entries, and it is copied into the handler's channel, so 8 bytes more an entry is 528 bytes more per request (measured with the value padded to 32 bytes: `get_pet` 10,019 to 10,547, above the 10,327 before this story). Names that are not interned (query and cookie names) are better served by interning the names a route declares than by a wider entry.
- **What is shared now, and why it is in this pull request.** A `SharedStr` made from a `&str` is an `Arc<str>`: 16 bytes more than the `String` it replaces. With the types changed, the route's own path pattern and handler name shared and the typed layer's maps gone, but every header, cookie and CORS value still copied as before, allocations fell (103 to 90 for `get_pet`) and bytes rose (10,327 to 10,435). So the pull request also shares a CORS policy's joined lists and `Vary` (built once, as in 17.2, now one buffer for every response) and a cookie's value as a range of its `cookie` header: clones of a value that already exists (84 allocations; bytes down in three scenarios, still up in `add_pet_json_body`, +156, and `secure_jwt`, +83). The last step makes the values of a request's headers ranges of one buffer instead of one allocation each (74; bytes down in every scenario and configuration). That is the header-value part of 17.4.3, brought forward to hold the bytes line; it is one function (`shared_header_values`), covered by the parse pin tests of 17.4.1.
- **`Params` has no `params["id"]`**: indexing panics on a name that was not sent. `get` returns the last value of a repeated name, as the map did; `get_all` returns every one.

### Where a value still costs an allocation more than before
A `String` that is built and then stored is copied into the value's buffer (`From<String>`); the `String` is freed at once. On the request path of the bench there is none. Elsewhere: a redirect's `location` (`HttpRedirect`), a redacted header value in a sanitised copy of the headers (`Sanitizer::sanitize_headers`; the access log's `headers_for_log` does not build one), the joined lists and `Vary` of a CORS preflight response, a merged `Vary` or `Access-Control-Expose-Headers` when the response already carries one, and the compression middleware's `content-type` and `vary`. A path parameter with a `%` in it is decoded on the stack first and costs one allocation, as before.

## Measured (Linux x86-64, the budget's platform)
| Scenario | off | OTLP | JSON log | bytes per request, off |
|----------|-----|------|----------|------------------------|
| `get_pet` | 103 to 74 | 155 to 126 | 238 to 209 | 10,327 to 10,019 |
| `list_pets_query` | 129 to 98 | 183 to 152 | 262 to 231 | 11,930 to 11,670 |
| `get_post_2_params` | 104 to 73 | 156 to 125 | 240 to 209 | 10,382 to 10,007 |
| `add_pet_json_body` | 93 to 65 | 147 to 119 | 227 to 199 | 10,582 to 10,498 |
| `secure_jwt` | 109 to 83 | 175 to 149 | 253 to 227 | 12,365 to 12,240 |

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
| P3 | Header entry size | 40 bytes for `(Arc<str>, SharedStr)`, the size it had with a `String` |
| P4 | Path pattern, handler name, typed parameters, cookie values, CORS policy values | the buffer that already existed, not a copy |
| P5 | `Params` | reads like the map; a repeated name keeps every value and `get` answers with the last |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | Wire behaviour of every existing pin test (CORS, after hooks, parse) | byte for byte unchanged |
| N2 | A value kept after its request | documented: store it as a `String`; a `to_string()` copy does not share the request's buffer |
| N3 | The one-allocation path decoder | same result as `decode_path_segment` for every string of up to 5 symbols of a `%`/hex/UTF-8 alphabet |

## Acceptance criteria
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] Allocations and bytes per request do not rise in any scenario or configuration; PR body carries all six before/after measures; ledger row added.
- [ ] Migration note published; `llmwiki` page and `log.md` updated.
