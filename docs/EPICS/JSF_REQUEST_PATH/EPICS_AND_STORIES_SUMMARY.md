# JSF request path — epics and stories

| ID | Title | Wave | Effort |
|----|-------|------|--------|
| 17.1 | Allocation budget gate and trustworthy measurement | 0 | M |
| 17.2 | CORS response headers without per-request allocation | 1 | M |
| 17.3 | No request copy for the after hooks | 1 | S |
| 17.4 | Parse without owned strings per header | 2 | L |
| 17.4.1 | Parse pin tests, `SharedStr` and the migration surface | 2 | M |
| 17.4.2 | Shared values in `HeaderVec` and `ParamVec` (the one breaking change) | 2 | L |
| 17.4.3 | Parse into one request-head buffer | 2 | M |
| 17.4.4 | Response header values shared (CORS, `Server-Timing`) | 2 | S |
| 17.4.5 | The after hooks share the request head | 2 | S |
| 17.5 | Dispatch: reuse the reply channel and the handler wrapper | 2 | M |
| 17.6 | Trace context, redaction, request id and Server-Timing on the stack | 2 | M |
| 17.7 | Typed response straight to bytes when it is not being checked | 3 | L |
| 17.8 | Telemetry: the log event and the span | 3 | L |
| 17.9 | Enforcement: lints, cargo rules and the path to zero | 4 | L |
