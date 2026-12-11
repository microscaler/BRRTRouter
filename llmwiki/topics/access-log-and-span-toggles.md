# Access log and request span toggles

**Status:** verified (code + tests + bench, 2026-11-06; costs re-measured 2026-12-11)
**Source docs:** [`docs/PRD_OBSERVABILITY_AND_TRACING.md`](../../docs/PRD_OBSERVABILITY_AND_TRACING.md) (the request span
and its events), [`docs/ADRS/006-validation-modes-proxy-passthrough-trusted-hop.md`](../../docs/ADRS/006-validation-modes-proxy-passthrough-trusted-hop.md)
(the `full|sample:<rate>|off` grammar this reuses)
**Code anchors:** `src/server/access_log.rs` (`AccessLog`, `AccessLog::sample_next`, `must_log`, `slow_ms`,
`RequestSpan`); `src/server/service.rs` (`RequestLogger`, its `Drop`, the `http_request` span, `health_endpoint_status`);
`tests/access_log_forced_tests.rs`, `tests/access_log_sampled_tests.rs`, `tests/access_log_util/mod.rs`

## What and why

Every request leaves two records: the INFO access-log event `"Request completed"` (method, path, status, duration,
sizes, and the redacted request and response headers as JSON) and the `http_request` span. The access log is the
costlier part: both header passes (redaction plus JSON formatting) and the event itself run on every request. A
service with a high request rate can trade that record for throughput; the defaults keep it whole.

## Settings (read once per process)

| Variable | Values | Default |
|---|---|---|
| `BRRTR_ACCESS_LOG` | `full`, `sample:<rate>` (0 < rate ≤ 1), `off` | `full` |
| `BRRTR_ACCESS_LOG_SLOW_MS` | milliseconds | `100` |
| `BRRTR_REQUEST_SPAN` | `full`, `lean` | `full` |

- **`sample:<rate>`** decides when the request arrives: evenly spread requests at the rate, counted per path in one
  of 64 fixed buckets (no RNG), so `sample:0.1` is one request in ten for each path and a steady interleaving of
  routes cannot leave one out. The others never redact or format their headers.
- **Always logged**, whatever the mode: a 5xx, a 429 (the service's own back-pressure), and any request that took at
  least `BRRTR_ACCESS_LOG_SLOW_MS`. Failures and slow requests never disappear from the log. When such a request was
  not sampled its headers were never captured, so the event has `sampled = false` and no header fields. Other 4xx are
  not forced: scanners' 401s and 404s would swamp it.
- **`lean` span** drops the fields another field or the access log already carries: `method` and `path`
  (`http.request.method`, `http.route`), `header_count`, `stack_used_kb`. It keeps the OpenTelemetry HTTP fields,
  `tenant_id` (with a sampled access log the span is the only per-request record left, and traces are filtered by
  tenant first), `status`, `duration_ms` and the `brrtrouter.*` failure reasons. Built-in endpoints record their
  `http.route`; a request that matched no route (static files, hook answers, 404s) records `url.path` instead.
- **Span sampling is not a router setting.** The router always creates the span; whether it is exported is the trace
  exporter's sampler's decision (the OpenTelemetry SDK's `Sampler`, configured where the exporter is installed).
- The DEBUG `"Request received"` event is unchanged: it formats the headers itself, and only when DEBUG is enabled for
  it.

## Cost (`benches/request_path.rs`, per request)

Measured 2026-12-11 at `1f37fed` with the bench's default subscriber (the `fmt` layer at INFO; no OpenTelemetry
exporter), 5,000 requests x 5 rounds per scenario, one connection, on an 18-core Apple-silicon Mac with nothing else
building. Allocations and bytes are exact (and the same on Linux x86-64 for this configuration); µs are wall time,
read them as roughly ±3%.

| `BRRTR_ACCESS_LOG` / `BRRTR_REQUEST_SPAN` | `get_pet` allocs | bytes | µs | `bff_proxy_20k` allocs | µs |
|---|---:|---:|---:|---:|---:|
| `full` / `full` (default) | 264 | 25,084 | 44.6 | 2,544 | 163 |
| `sample:0.1` / `full` | 255 | 24,136 | 37.7 | 2,537 | 158 |
| `off` / `full` | 254 | 24,031 | 37.3 | 2,536 | 158 |
| `full` / `lean` | 237 | 21,188 | 41.3 | 2,526 | 163 |
| `off` / `lean` | 227 | 20,135 | 34.0 | 2,518 | 157 |

- The access log costs 10 allocations, 1.1 KB and about 7 µs per request; `sample:0.1` recovers nearly all of it.
- The span's dropped fields cost 27 allocations and 3.9 KB per request under the `fmt` layer, which formats every
  span field into a string it keeps on the span (40 allocations when first measured on 6 Nov; the span has changed
  since). With a different subscriber stack the saving differs; it was not measured with an OTLP exporter.
- Together, `off` / `lean` is 14% fewer allocations and about 24% less server time on a simple route. On a proxied
  20 KB call the same absolute saving is a few percent: the body dominates.
- The default row is now a failing test, not this table: `benches/alloc_budget.toml` holds the count for every
  non-BFF scenario under telemetry off, OTLP and the JSON log layer, and CI job `alloc-budget` checks it
  (`cargo bench --bench request_path -- --check`). The first measurement of this table (6 Nov) read 254 for the
  default; it had drifted to 264 by `f42b6ba` without anyone choosing that. See
  [`request-path-copies.md`](./request-path-copies.md#the-allocation-budget).
- The other scenarios (`list_pets_query`, `get_post_2_params`, `add_pet_json_body`, `secure_jwt`) move by the same
  amounts.

## Gaps / drift

- `docs/PRD_OBSERVABILITY_AND_TRACING.md` describes the request span's fields as fixed; with `lean` they depend on
  `BRRTR_REQUEST_SPAN`. The PRD is not updated by this change.
- The bench measures the `fmt` subscriber only; the saving under an OTLP exporter is not measured.
- Before this change `/health` recorded 200 in the access log and metrics even when it answered 503; it now records the
  status it wrote.

## Tests

- `server::access_log` unit tests: parsing, the sampling cadence (exact counts, evenly spread, first request taken),
  which requests are forced, span modes.
- `tests/access_log_forced_tests.rs`: `off` with a 0 ms threshold logs every request with `sampled = false` and no
  headers; the `lean` span lacks the dropped fields and keeps `tenant_id` and the OpenTelemetry fields.
- `tests/access_log_sampled_tests.rs`: `sample:0.5` logs exactly two of four consecutive requests, with headers, and
  the others not at all; the default span has every field.

Each test binary sets its own variables before the first request, since the modes are read once per process.
