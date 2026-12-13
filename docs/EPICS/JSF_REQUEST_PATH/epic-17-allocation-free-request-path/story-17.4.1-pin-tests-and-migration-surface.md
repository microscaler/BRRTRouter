# Story 17.4.1 — Parse pin tests, `SharedStr` and the migration surface

**GitHub issue:** [#608](https://github.com/microscaler/BRRTRouter/issues/608) (sub-issue of [#594](https://github.com/microscaler/BRRTRouter/issues/594))  
**Parent:** [Story 17.4](story-17.4-parse-owned-strings.md) · **Epic:** [Epic 17](README.md)  
**Wave:** 2  
**Effort:** M  
**Breaking:** no  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
Story 17.4 changes the types that hold a request's header, cookie and parameter values. Before any type changes, this sub-story pins what a handler is given today, adds the type the values will become, and gives consumers the calls that let them stop naming the types that are about to change.

## Delivery
- `tests/parse_wire_pin_tests.rs`: over a real connection, everything a handler reads of the request head (by field and by accessor), written against the code before the change.
- `brrtrouter::SharedStr` (`src/shared_str.rs`): a string that is a range of a shared `Arc<str>` buffer. 24 bytes on a 64-bit target (an `Arc<str>` and a `u32` start and length), the size of a `String`, so a header entry stays 40 bytes when its value type changes. No variant for `&'static str`: a constant value is built once and cloned. Derefs to `str`; cloning is a reference-count increment. Nothing on the request path uses it yet.
- The migration surface: `HandlerResponse::with_header`, `HandlerRequest::builder` (`HandlerRequestBuilder`, for tests and direct calls in place of a struct literal) and `SecurityRequest::new`. Code that uses them does not name the value types and keeps compiling through 17.4.2.
- `brrtrouter_request_vec_spill_total{vec="headers"|"cookies"|"query"|"path_params"}` on `/metrics`: requests with more entries than the vector holds inline (16, 16, 8, 8).
- No existing public signature, field or type changes. No template change.

## Gate for 17.4.2
Measured in this sub-story on a prototype of the whole of 17.4 (not merged): bytes per request must not rise with the 24-byte value, and latency and throughput must hold within the noise between rounds. If either fails, 17.4.2 does not start.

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
| P1 | Ten headers, one cookie header with two cookies | names lower-cased in wire order, values verbatim, both cookies; nothing spills |
| P2 | Percent-encoded path and query | decoded for the handler, a repeated name kept twice, a bad escape left as it is; raw query unchanged |
| P3 | 17 headers and 9 query parameters | complete and in order; counted once each in `brrtrouter_request_vec_spill_total` |
| P4 | Cookie pairs without a value, with blanks, with `=` in the value, empty | split and trimmed as today |
| P4b | Nine path parameters, as a GET and as a CORS preflight of it | all nine in order; counted once for each |
| P5 | `SharedStr`: layout, slices of one buffer, narrowing, conversions, map key, JSON | 24 bytes; `(Arc<str>, SharedStr)` 40 bytes; no copy on clone |
| P6 | `HandlerRequest::builder`, `HandlerResponse::with_header`, `SecurityRequest::new` | every part reaches the request; a consumer's middleware and security provider run against them |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | Header line without a colon | 400, handler not reached, service still answers |
| N2 | Request-target one octet over the limit | 414; at the limit 200 |
| N3 | Header value that is not UTF-8 | 200; each offending byte is U+FFFD, the rest intact |
| N4 | `SharedStr` range out of bounds, reversed, inside a character; narrowing to text from another buffer | refused (`None`) |
| N5 | Reply to a built request that has no receiver | dropped, no panic |

## Acceptance criteria
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] The generated pet store and the bench build untouched; budget unchanged; PR body carries all six before/after measures; ledger row added.
- [ ] The gate for 17.4.2 measured and reported.
- [ ] `llmwiki` page and `log.md` updated.
