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

## Design (approved 13 Dec 2026)
The fields keep their shape; the values become shared. `HeaderVec` and `ParamVec` stay `SmallVec`s of pairs, and the value type becomes [`SharedStr`](../../../../src/shared_str.rs): a range of a shared buffer that derefs to `str`, clones without allocating and is the size of a `String`. Per request, every value is a range of one buffer; a response value that is the same for every request is one buffer shared by every response; the `after` hooks' view of the request is reference-count increments.

Not chosen: private fields behind an `Arc<RequestHead>` with accessors only. It saves the per-value reference counts but breaks every direct field read and every struct literal in every consumer, where this design breaks one pattern (building a pair from a `String`). A prototype of the chosen design took `get_pet` from 103 to 79 with telemetry off (155 to 131 OTLP, 238 to 214 JSON log), with the generated pet store and the bench building untouched and no `unsafe`.

## Sub-stories
Delivered as serial pull requests off `main`, one at a time, each merged before the next starts, each leaving `main` releasable and measured on its own.

| ID | Title | Breaking | `get_pet` after (off / OTLP / JSON log) | Issue |
|----|-------|----------|------------------------------------------|-------|
| [17.4.1](story-17.4.1-pin-tests-and-migration-surface.md) | Parse pin tests, `SharedStr` and the migration surface | no | 103 / 155 / 238 (unchanged) | [#608](https://github.com/microscaler/BRRTRouter/issues/608) |
| [17.4.2](story-17.4.2-shared-value-types.md) | Shared values in `HeaderVec` and `ParamVec`; header values in one buffer | **yes, the only one** | 74 / 126 / 209 (measured) | [#609](https://github.com/microscaler/BRRTRouter/issues/609) |
| [17.4.3](story-17.4.3-parse-one-head-buffer.md) | The rest of parse in the head buffer (target, path, names, query values) | no | parse 9 to 2: about 67 / 119 / 202 | [#610](https://github.com/microscaler/BRRTRouter/issues/610) |
| [17.4.4](story-17.4.4-response-values-shared.md) | The remaining response header values shared | no | the origin, the content type, `Server-Timing`: about 63 / 115 / 198 | [#611](https://github.com/microscaler/BRRTRouter/issues/611) |
| [17.4.5](story-17.4.5-after-hooks-share-the-head.md) | The after hooks share the request head | no | whatever the copy still allocates, to 0 (measure first: most of it went with 17.4.2) | [#612](https://github.com/microscaler/BRRTRouter/issues/612) |

The figures after 17.4.2 are projections by reading the code; each sub-story replaces its row with what it measures. 17.4.2 went further than planned (103 to 74, where "must not rise" was the bar): the typed layer stopped building two maps per request, and holding the bytes line needed the header values in one buffer already (see its story file).

Why this order: the pins and the migration surface come first, so consumers can move before anything changes. The break comes second because every gain needs the types, but it carries no behaviour change, which keeps it small and reviewable; it starts only if 17.4.1's gate is met. The three after it are internal and each lowers the budget. Consumers change code for 17.4.2 only.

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
Met through the sub-stories above; this story closes with 17.4.5.
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] Budget lowered; PR body carries all six before/after measures; ledger row added.
- [ ] `llmwiki` page and `log.md` updated.
