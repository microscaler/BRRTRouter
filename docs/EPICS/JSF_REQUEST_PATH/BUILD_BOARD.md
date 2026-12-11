# JSF request path — Build Board

**Theme:** Epic 17  
**Testing:** [`TESTING_STANDARD.md`](TESTING_STANDARD.md)

## Budget ledger (`get_pet`)

Allocations per request for the three telemetry configurations; bytes, latency, throughput and RSS for telemetry off.

| After | Allocs off | OTLP | JSON log | Bytes/req | µs/req | req/s | Peak RSS | PR |
|-------|-----------:|-----:|---------:|----------:|-------:|------:|---------:|----|
| baseline `f42b6ba` | 129 | 181 | 264 | 11,370 | 17.1 to measure | 17.1 to measure | 17.1 to measure | — |

Each story appends a row.

## Story index

| ID | Title | Wave | Status | GitHub |
|----|--------|------|--------|--------|
| Epic 17 | Allocation-free request path | — | todo | [#590](https://github.com/microscaler/BRRTRouter/issues/590) |
| 17.1 | Allocation budget gate and trustworthy measurement | 0 | todo | [#591](https://github.com/microscaler/BRRTRouter/issues/591) |
| 17.2 | CORS response headers without per-request allocation | 1 | todo | [#592](https://github.com/microscaler/BRRTRouter/issues/592) |
| 17.3 | No request copy for the after hooks | 1 | todo | [#593](https://github.com/microscaler/BRRTRouter/issues/593) |
| 17.4 | Parse without owned strings per header | 2 | todo | [#594](https://github.com/microscaler/BRRTRouter/issues/594) |
| 17.5 | Dispatch: reuse the reply channel and the handler wrapper | 2 | todo | [#595](https://github.com/microscaler/BRRTRouter/issues/595) |
| 17.6 | Trace context, redaction, request id and Server-Timing on the stack | 2 | todo | [#596](https://github.com/microscaler/BRRTRouter/issues/596) |
| 17.7 | Typed response straight to bytes when it is not being checked | 3 | todo | [#597](https://github.com/microscaler/BRRTRouter/issues/597) |
| 17.8 | Telemetry: the log event and the span | 3 | todo | [#598](https://github.com/microscaler/BRRTRouter/issues/598) |
| 17.9 | Enforcement: lints, cargo rules and the path to zero | 4 | todo | [#599](https://github.com/microscaler/BRRTRouter/issues/599) |
