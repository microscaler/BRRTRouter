# Story 17.8 — Telemetry: the log event and the span

**GitHub issue:** [#598](https://github.com/microscaler/BRRTRouter/issues/598)  
**Epic:** [Epic 17](README.md)  
**Wave:** 3  
**Effort:** L  
**Testing:** [TESTING_STANDARD.md](../TESTING_STANDARD.md)

## Overview
Telemetry costs more than the framework: the JSON log layer adds 135 allocations per request and the OTLP path 52.

## Delivery
- Sample allocation sites for both configurations and publish the by-stage table.
- Span fields are recorded as typed values, not pre-formatted strings; header JSON is written into a reused buffer.
- Work that belongs in `microscaler-observability` or `may_tracing` is raised there and linked; this story lands what is in BRRTRouter.
- Target: JSON log layer adds at most 40, OTLP at most 20.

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
| P1 | Access-log event fields | unchanged names and values |
| P2 | OTLP span attributes | unchanged |
| P3 | `lean` span | still drops the documented fields |
### Negative
| ID | Scenario | Assert |
|----|----------|--------|
| N1 | Header value with a quote or newline | escaped correctly |
| N2 | Exporter down | request path cost unchanged |
| N3 | 5xx with access log `off` | still logged |

## Acceptance criteria
- [ ] Delivery complete; tests above present and named per the standard.
- [ ] Budget lowered; PR body carries all six before/after measures; ledger row added.
- [ ] `llmwiki` page and `log.md` updated.
