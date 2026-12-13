# Epic 17 — Allocation-free request path (JSF)

**GitHub issue:** [#590](https://github.com/microscaler/BRRTRouter/issues/590)  
**Theme labels:** `jsf-request-path`, `epic`  
**Testing:** [`../TESTING_STANDARD.md`](../TESTING_STANDARD.md)  
**Board:** [`../BUILD_BOARD.md`](../BUILD_BOARD.md)

## Overview
"No heap allocation on the request path after start-up" is a core rule of the JSF-derived design. It holds
for the route match and the validators. It does not hold for the request as a whole: one `GET /pets/{id}`
through `benches/request_path.rs` allocates **129 times with telemetry off, 181 with OTLP export and 264
with the JSON log layer** (commit `f42b6ba`, Linux x86-64, `BRRTR_BENCH_N=20000`).

Nothing enforces the rule, so it eroded: the count rose by 10 between 6 and 12 November without anyone
choosing that.

## Baseline (telemetry off, `get_pet`, `BRRTR_BENCH_SITES=1`)
| Where | Allocations |
|---|---:|
| Parsing the request line, headers and cookies | 21 |
| CORS (`before` and `after`) | 19 |
| Copy of the request for the `after` hooks | 16 |
| Typed response to a JSON value | 12 |
| Dispatch (reply channel, hand-offs) | 10 |
| Typed handler wrapper | 7 |
| Trace context from headers | 7 |
| Header redaction for the access log | 6 |
| Controller (example response) | 5 |
| Typed request 3, `Server-Timing` 3, router 2, request id 2, security 1, metrics 1, write 1 | 13 |
| Not attributed (inlined into `AppService::serve`) | 13 |
| **Total** | **129** |

Telemetry on top: `BRRTR_BENCH_OTEL=prod` +52; default JSON log layer +135 (access log `off` -10, `lean` span -27).

## Success criteria (epic-level)
- [x] The count is a failing test, not a wiki table (17.1): `alloc-budget` in CI.
- [ ] Telemetry-off budget at most 45 for `get_pet`; every scenario budgeted.
- [ ] JSON log layer adds at most 40; OTLP at most 20.
- [ ] Request-path modules are under allocation lints with reasons on every exception (17.9).
- [ ] ADR for the remaining allocations and the per-connection buffer design.

## Does not include
Changing the two-coroutine model; typed-handler concurrency (tracked separately); proxy/BFF body paths
beyond what the shared stages give them.

## Wave plan
```text
Wave 0 ──► 17.1 budget gate
Wave 1 ──► 17.2 CORS ‖ 17.3 after-hook copy
Wave 2 ──► 17.4 parse ‖ 17.5 dispatch ‖ 17.6 trace/redaction/ids
Wave 3 ──► 17.7 typed response ‖ 17.8 telemetry
Wave 4 ──► 17.9 lints, cargo rules, ADR
```
Work is serialised (one agent, one PR at a time); "‖" marks stories with no dependency on each other.

## Stories
| ID | Title | Wave | Status | GitHub |
|----|--------|------|--------|--------|
| 17.1 | Allocation budget gate and trustworthy measurement | 0 | done | [#591](https://github.com/microscaler/BRRTRouter/issues/591) |
| 17.2 | CORS response headers without per-request allocation | 1 | done: CORS 20 to 6; the target of 2 moves to 17.4 | [#592](https://github.com/microscaler/BRRTRouter/issues/592) |
| 17.3 | No request copy for the after hooks | 1 | done: copy 16 to 4; 0 needs a shared request head (17.4) | [#593](https://github.com/microscaler/BRRTRouter/issues/593) |
| 17.4 | Parse without owned strings per header (parent of 17.4.1 to 17.4.5) | 2 | in progress | [#594](https://github.com/microscaler/BRRTRouter/issues/594) |
| 17.4.1 | Parse pin tests, `SharedStr` and the migration surface | 2 | done: no count moved | [#608](https://github.com/microscaler/BRRTRouter/issues/608) |
| 17.4.2 | Shared values in `HeaderVec` and `ParamVec` (the one breaking change) | 2 | in review: 103 to 74 | [#609](https://github.com/microscaler/BRRTRouter/issues/609) |
| 17.4.3 | The rest of parse in the head buffer (header values went with 17.4.2) | 2 | todo | [#610](https://github.com/microscaler/BRRTRouter/issues/610) |
| 17.4.4 | The remaining response header values shared (CORS lists went with 17.4.2) | 2 | todo | [#611](https://github.com/microscaler/BRRTRouter/issues/611) |
| 17.4.5 | The after hooks share the request head | 2 | todo | [#612](https://github.com/microscaler/BRRTRouter/issues/612) |
| 17.5 | Dispatch: reuse the reply channel and the handler wrapper | 2 | todo | [#595](https://github.com/microscaler/BRRTRouter/issues/595) |
| 17.6 | Trace context, redaction, request id and Server-Timing on the stack | 2 | todo | [#596](https://github.com/microscaler/BRRTRouter/issues/596) |
| 17.7 | Typed response straight to bytes when it is not being checked | 3 | todo | [#597](https://github.com/microscaler/BRRTRouter/issues/597) |
| 17.8 | Telemetry: the log event and the span | 3 | todo | [#598](https://github.com/microscaler/BRRTRouter/issues/598) |
| 17.9 | Enforcement: lints, cargo rules and the path to zero | 4 | todo | [#599](https://github.com/microscaler/BRRTRouter/issues/599) |
