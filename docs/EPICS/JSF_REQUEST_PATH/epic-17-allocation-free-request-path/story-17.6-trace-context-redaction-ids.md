# Story 17.6 — Trace context, redaction, request id and Server-Timing on the stack

**GitHub issue:** [#596](https://github.com/microscaler/BRRTRouter/issues/596)  
**Epic:** [Epic 17](README.md)  
**Wave:** 2  
**Effort:** M  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
Reading `traceparent` through the OpenTelemetry propagator costs 7 (lowercasing, a `HashMap`, a context); header redaction 6; the request id 2; `Server-Timing` 3.

## Delivery
- Parse `traceparent`/`tracestate` directly into a `SpanContext`; no carrier map.
- Redact headers for the access log only when its event will be written for this request (sampled, slow or failed). The DEBUG `Request received` event is not under that condition: when DEBUG is enabled for it, it redacts and formats the headers itself, as today.
- Request id and `Server-Timing` values are formatted into stack buffers and written straight to the response.
- Target: these four together at most 3.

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
| P1 | Valid `traceparent` | same trace and parent ids on the span |
| P2 | Sampled-in request | headers redacted exactly as before |
| P3 | `Server-Timing` values | same format, three decimals |
| P4 | DEBUG enabled, access log `off`, fast 200 | `Request received` still carries the redacted headers |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | Malformed `traceparent` | ignored, new trace, no panic |
| N2 | Sampled-out request that turns out slow | logged with `sampled=false`, no headers (as today) |
| N3 | `BRRTR_SERVER_TIMING=off` | no header, no formatting |

## Acceptance criteria
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] Budget lowered; PR body carries all six before/after measures; ledger row added.
- [ ] `llmwiki` page and `log.md` updated.
