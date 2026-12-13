# Changelog

All notable changes to this project will be documented in this file.

## [Unreleased]

### Changed (breaking: shared request values) — story 17.4.2

- **Header, cookie and parameter values are `SharedStr`, not `String`** (`HeaderVec`, `ParamVec`), and so are
  `HandlerRequest::path`, `handler_name` and `raw_query`, `RouteMatch::handler_name`, and
  `TypedHandlerRequest::path` and `handler_name`. A `SharedStr` reads as a `&str`, compares with `&str` and
  `String`, clones without allocating and is the size of a `String`. Names stay `Arc<str>`.
- **`TypedHandlerRequest::path_params` and `query_params` are `brrtrouter::typed::Params`**, not
  `HashMap<String, String>`: the request's own parameters, read like the map (`get`, `contains_key`, `iter`,
  `len`). A name sent twice is there twice; `get` answers with the last, `get_all` with every one.
- `HandlerResponse::set_header` / `with_header` and `RequestHookContext::set_header` take
  `impl Into<SharedStr>` (a `String` or a `&str` compiles as before). `Dispatcher::dispatch_with_id` and
  `dispatch_with_request_id` take the raw query as `Option<SharedStr>`.
- Unchanged: `get_header`, `get_query_param`, `get_path_param`, `get_cookie`; `Middleware`,
  `SecurityProvider` and request-hook signatures; generated code (no template changed; a service builds
  without being regenerated); everything on the wire.
- What breaks is code that builds a request or a header list from `String`s (mostly tests) or takes a
  `String` out of a request by `clone()`. [`docs/MIGRATION_17_4_2_SHARED_VALUES.md`](docs/MIGRATION_17_4_2_SHARED_VALUES.md)
  lists each pattern with its replacement, and `python3 scripts/migrate_shared_values.py --write <dir>` makes the
  mechanical edits. The next release is a minor one (`bump=minor`).
- Added: `SharedStr::from_fmt` (format into a value with one allocation), `TypedHandlerRequest::new` and
  `with_path_params` / `with_query_params` / `with_jwt_claims`, `RouteMeta::content_type_str_for`.
- Per request (`get_pet`, telemetry off, Linux): 103 allocations to 74, 10,327 bytes to 10,019. The typed layer
  no longer builds two maps for every request; the values of a request's headers are one allocation instead of
  one each; a cookie's value is a range of its `cookie` header; the path pattern, the handler name and a CORS
  policy's lists are shared, not copied.

### Added (stream observer)

- **`brrtrouter::http::stream_observer`**: an application registers one `StreamObserver`
  (`set_stream_observer`) and hears about every stream `proxy_sse` relays. `opened` receives a `StreamOpen` (the
  handler name, the claims the router verified, read-only request headers and query parameters) and may return a
  `StreamLease`. The lease's `alive()` runs every `BRRTR_SSE_OBSERVER_ALIVE_SECS` (default 30) while the stream is
  open, and `closed(reason)` exactly once when it ends, on every path: client gone (also mid-stream on a silent
  downstream), downstream ended, idle timeout, slow client, or `error` (including a relay that panicked or never
  started). Panics in `opened` and `alive` are caught. With no observer registered a stream pays one atomic load.
- **The server notices a client that leaves a quiet event stream.** Between frames it peeks at the client socket
  every second. A reset, or end of input followed by a failed write of an SSE comment (a half-closed client that
  still reads keeps its stream), drops the receiver, so the producer (a proxy relay, an in-process stream) stops
  within about two seconds instead of at its next frame. `SseReceiver::recv_frame_timeout` and `RecvFrame`.

### Added (observability: relayed event streams)

- **Relayed event-stream metrics** (`src/http/sse_metrics.rs`), recorded by `proxy_sse` at open and close only (relaying
  a frame costs nothing): `brrtrouter_sse_streams{handler}` (open now: at a BFF, one per browser stream),
  `brrtrouter_sse_opened_total{handler}`, `brrtrouter_sse_closed_total{handler,reason}` (`client_closed`,
  `slow_client`, `downstream_ended`, `idle_timeout`, `error`), `brrtrouter_sse_duration_seconds{handler}` and
  `brrtrouter_sse_principals{handler}`, the distinct verified subjects holding a stream. Principals come only from
  the claims the router verified for the request (`jwt_claims`); a stream without one counts as a stream, not as a
  principal. A principal is kept as a hash of its `sub` with a count of its streams, never exported or used as a
  label. `handler` is the route's handler name as the router resolved it (its `operationId`, or an `x-handler`
  extension), as in `brrtrouter_worker_pool_*{handler}`; folded into `_other` past 128 values (`_unmatched` when empty).
- A client that leaves a silent stream is closed within a second (`client_closed`), not at the idle timeout: the
  relay reads on its own coroutine and is cancelled once the receiver is gone.
- `SseSender::send_frame_checked`: why a frame was not queued (`SendError::Full` or `SendError::Closed`).
- `SseSender::is_closed`: the receiving side has been dropped (the client has gone).

### Added (observability: access log and span toggles)

- **`BRRTR_ACCESS_LOG=full|sample:<rate>|off`** (default `full`, unchanged behaviour): which requests the INFO
  `"Request completed"` access log records in full, with redacted headers. `sample:<rate>` takes evenly spread
  requests at the rate, decided when the request arrives; the others skip both header redaction/formatting passes.
  5xx, 429 and requests slower than **`BRRTR_ACCESS_LOG_SLOW_MS`** (default 100) are always logged, without headers
  when they were not sampled (`sampled = false`). On the request-path bench, `off` or `sample:0.1` saves about 10
  allocations, 0.9 KB and 5.5 µs per request (about 14% of a simple route's server time).
- **`BRRTR_REQUEST_SPAN=full|lean`** (default `full`): `lean` drops the `http_request` span fields another field or the
  access log already carries (`method`, `path`, `header_count`, `stack_used_kb`) and keeps the OpenTelemetry HTTP
  fields, `tenant_id`, `status`, `duration_ms` and the `brrtrouter.*` reasons. Span sampling stays the trace
  exporter's sampler's job. Under the bench's `fmt` subscriber `lean` saves about 40 allocations and 5 KB per
  request; `off` and `lean` together cut a simple route's allocations by 20% and its server time by about 29%.
  See `llmwiki/topics/access-log-and-span-toggles.md`.

### Changed (handler concurrency default)

- **Untyped handlers get two coroutines by default** (`DEFAULT_HANDLER_CONCURRENCY`, was 1). The generator's proxied
  routes are untyped, so one slow backend call no longer queues the next request for the same route behind it. Set
  `BRRTR_HANDLER_CONCURRENCY=1` (every handler) or `BRRTR_HANDLER_CONCURRENCY__<HANDLER>=1` (one handler) to serve
  requests one at a time again, e.g. for a handler that relies on that. Each extra coroutine maps one more handler stack
  (lazily: only touched pages are resident). Typed handlers are unchanged.

### Added (observability: queueing)

- **`brrtrouter_request_queue_seconds{handler}`** (histogram): how long a request waited between the dispatcher
  queueing it and its handler coroutine (or worker pool) taking it. Rises when a handler's coroutine is busy or its
  workers are all occupied. `QueueDepthGuard` now records when the request was queued (`QueueDepthGuard::new`,
  `QueueDepthGuard::timing_only` for worker pools, `queued_for()`); it is re-exported from `brrtrouter::dispatcher`.
- **`brrtrouter_scheduler_lag_seconds`** (histogram): a probe coroutine sleeps `BRRTR_SCHEDULER_PROBE_MS` (default
  100 ms; `0` turns it off) and records how much later than asked it woke. Lateness is time every coroutine waited,
  including connection coroutines that have not yet handed a request to the router (where the queue histogram cannot
  see it): workers held by blocking code, CPU throttling, or more ready coroutines than workers. The probe starts with
  the server.

### Fixed (tooling: OpenAPI 3.0 sub-service specs in a 3.1 BFF)

- **`nullable` from a 3.0 sub-service spec is rewritten when merged into the 3.1 BFF spec.** 3.1 (JSON Schema
  2020-12) ignores `nullable`, so a null from such a service failed the BFF's response validation, and
  `brrtrouter-gen lint` flags the generated BFF. `type: T` becomes `type: [T, "null"]` (with `null` added to an
  `enum`); a schema without `type` (`$ref`, `allOf`) becomes `anyOf: [<it>, {type: "null"}]`; `nullable: false` is
  dropped. Instance data (`example`, `examples`, `enum`, `default`, `const`) and `x-*` extensions are left alone. 3.1 sub-service specs are left as written (the lint reports them). Found in rerp: the 3.0.3 `invoice`
  spec's `tax` in the accounting BFF.

### Fixed (proxy 502s: bodyless requests, rollouts)

- **A proxied request without a body went out chunked.** `proxy_untyped` sent a bodyless `POST`/`DELETE` with
  `Transfer-Encoding: chunked` and wrote the terminating chunk only after the downstream had already answered and
  closed; the BFF then failed reading the answer (`502 reason: request`) for a call the downstream logged as a 200.
  In pp (19–26 Oct 2026) that was every one of 78 502s on `POST /billing/test-subscriptions/reset` through
  trader-bff (~40 % of calls). It is now sent with `Content-Length: 0`. Reproduced in
  `tests/proxy_bodyless_tests.rs` (65 of 400 calls failed before the fix; none after).
- **Connect failures during a rollout.** A connect to a freshly resolved address that fails is retried once after
  `PROXY_CONNECT_RETRY_MS` (default 100 ms; `0` turns it off). Nothing has been sent, so this is safe for any
  method. pp: the BFF 502s on orderbook, orders, alerts, portfolio, social and team routes (24 and 26 Oct) were
  `connect` errors in rollout windows.
- **A GET or HEAD cut off after it was sent** (`502 reason: request`: the peer closed or reset before answering) is
  sent once more. Other methods are not resent, and timeouts are not retried.

### Added (contract checks for hand-built responses; nullable type lists in the generator)

- **`brrtrouter::contract::ResponseContract`**: load a spec once, then `check(operation, status, &value)` /
  `assert_valid(..)` a value against that operation's response schema, chosen as the server's response validation
  chooses it. For unit tests of controllers that build JSON by hand (`HttpJson<Value>`), which no generated type
  keeps in line with the spec. `undeclared_fields(..)` / `assert_strict(..)` also report keys the schema does not
  declare (a schema without `additionalProperties: false` accepts them, so a renamed field passes `check`).
- **Generator: `type: [T, "null"]`** (the OpenAPI 3.1 way to say nullable) now maps to `Option<T>` instead of
  `serde_json::Value`. A field that is required and nullable is `Option<T>` written even when `None` (as `null`,
  no `skip_serializing_if`), as is a required `oneOf` with a `null` variant; leaving it out would fail `required`.
  Consumers regenerating get typed fields where they had `Value`.

### Fixed (log redaction; response sampling per operation)

- **Hyphenated secret headers were logged in clear.** Redaction patterns are written with `_` (`api_key`), so
  `X-API-Key` (and `x.api.key`) never matched. Name matching now ignores ASCII case and treats `-`, `.` and space as
  `_`, with no allocation per header. Also redacted now: `private_key`, `session_id`/`sessionid` (e.g.
  `X-Session-Id`). `authorization`, `proxy-authorization`, `cookie`/`set-cookie` and any `*-token` header were and
  stay redacted.
- **`sample:<rate>` samples each operation.** One process-wide counter could check every response of one route and
  none of another under a steady interleaving (Codex review on #510); the count is now kept per handler.
- **Tooling: `metadata.extensions` in a BFF suite config** puts root `x-*` keys (e.g. `x-brrtrouter-stack-size`)
  into the generated BFF spec, right after `openapi`. Root extensions had no source, so they were hand-added to
  generated copies and lost on the next generation.

### Added (spec lint: OpenAPI 3.0 keywords in 3.1 documents) — ADR 006 §4

- `brrtrouter-gen lint` reports, as errors, `nullable: true` in an OpenAPI 3.1 document (3.1 schemas are JSON
  Schema 2020-12, which ignores it, so a `null` fails response validation: PriceWhisperer `ab1d7059`) and boolean
  `exclusiveMinimum`/`exclusiveMaximum`. Read from the document as written (the typed model drops `nullable`);
  examples, enums, defaults and properties named `nullable` are not flagged. Locations are JSON pointers.
  First run over the consumers (26 Oct 2026): PriceWhisperer trader `market` (3), `orders` (1, request) and the
  trader BFF spec (4), and every Sesame-IDAM service spec, still declare nulls this way.
- Tooling: the BFF generator's fallback `Error` schema declared `details` with `nullable: true`; it is now
  `type: [object, 'null']`, so a regenerated 3.1 BFF spec passes this lint.

### Changed (response validation modes; pass-through is opt-in) — ADR 006

- **`BRRTR_RESPONSE_VALIDATION=full|sample:<rate>|off`**, default `full` (unchanged behaviour: a mismatch is a 500).
  `sample:<rate>` checks every `1/rate`-th response and logs + counts a mismatch without failing the request; `off`
  checks nothing. New counters on `/metrics`: `brrtrouter_response_validation_total{handler,result="ok"|"mismatch"}`
  and `brrtrouter_response_validation_skipped_total{handler}`. `x-brrtrouter-validate-response: true` forces `full`
  for an operation.
- **Proxied JSON pass-through is now opt-in** (`BRRTR_PROXY_PASSTHROUGH=on`, default off). The previous entry made it
  the default and skipped validation of proxied bodies; with the defaults, proxied responses are parsed, validated and
  re-serialised as before. With it on, bodies are validated per the mode (parsed for the check only).
- `docs/ADRS/006-validation-modes-proxy-passthrough-trusted-hop.md`: trust model, the modes' guarantees, how drift is
  caught per build; streaming, raw request bytes and trusted-hop validation are later phases.

### Changed (BFF proxy: JSON passes through)

- **A proxied 2xx JSON body is passed through as the downstream wrote it.** `proxy_untyped` parsed every
  downstream body into a `serde_json::Value`, the BFF validated it against the response schema and serialised it
  again: on `benches/request_path.rs` a 200 KB body cost 22,285 allocations and 1.83 ms per request. It is now
  written as received (252 allocations, 0.19 ms). The downstream validated it against the same schema. An
  operation that wants the BFF to check it sets `x-brrtrouter-validate-response: true` (the text is then parsed
  for the check and still written unchanged). Non-2xx bodies, non-JSON content types and invalid UTF-8 keep the
  parsed path. The proxied body buffer is sized from `Content-Length`.
- `RouteMeta` has a new field, `validate_proxied_response` (struct literals need it).

### Changed (idle CPU)

- **Idle `may` workers poll every 50 ms instead of 10 ms.** Each of a service's 32+ workers woke from `epoll_wait`
  every 10 ms to look for work, i.e. 3,200+ wake-ups a second in an idle pod. In pp that came to about 75 mcores per pod
  doing nothing. `BRRTR_MAY_POLL_TIMEOUT_MS` (default 50) sets it. `RuntimeConfig::from_env` applies it (a service that
  set `may::config().set_timeout_ns` itself keeps its value unless `BRRTR_MAY_POLL_TIMEOUT_MS` is set explicitly). Idle CPU on ms02, 50 workers: 19 → 5 mcores.
  Latency under load is unchanged (`benches/idle_cpu.rs`). I/O timeouts are not affected.
- `RuntimeConfig` has a new field, `may_poll_timeout_ms`.

### Changed (BFF proxy)

- **Downstream addresses are resolved once, not per proxied request.** `proxy_untyped`/`proxy_sse` called
  `getaddrinfo` (blocking the coroutine's worker thread) for every request, and `<svc>.<ns>.svc.cluster.local` sits
  under the pod resolver's `ndots:5`, so each lookup first walked the search domains. Addresses are now cached per
  host for `BRRTR_PROXY_DNS_TTL_SECS` (default 30; `0` resolves every request) and Service FQDNs are looked up with a
  trailing dot. A connect failure on a cached address re-resolves and retries once.

### Changed (breaking: reply channel type)

- **`HandlerRequest::reply_tx` is `may::sync::mpsc::Sender<Box<HandlerResponse>>`.** The dispatcher opens a
  reply channel per request and `may`'s queue allocates a 64-slot block up front: with bare `HandlerResponse`
  slots that was 46 KB per request (~40 % of all bytes the request path allocated), boxed it is 1 KB. Send with
  `req.reply(response)` (new) or `reply_tx.send(Box::new(response))`; name the channel
  `mpsc::channel::<Box<HandlerResponse>>()`. `reply_tx: may::sync::mpsc::channel().0` literals compile unchanged.

### Changed (performance: fewer copies on the request path)

Measured with the new `benches/request_path.rs` (allocations, bytes and µs per request through the whole HTTP
path); findings, numbers and what is still open: `docs/perf/copy-and-borrow-audit.md`.

- **JWKS bearer validation**: the claims cache is keyed by the token (a hit parses no header, formats no key and
  copies no claims: they are held as `Arc<Value>`); the key-rotation check no longer clones the key; the DEBUG
  span's token-version lookup runs only when that span is enabled; the "allowed" audit line is admitted (INFO
  enabled, rate limit) before its fields are extracted. Same checks, same log output.
- **Schema validators** are found per route by address (`ValidatorCache::get_or_compile_for_route`) instead of
  serializing and hashing the schema on every request and response.
- **Dispatcher** moves the request to the handler instead of deep-copying it twice; middleware `after` hooks
  receive `HandlerRequest::without_payload()` (method, path, handler, params, headers, cookies — **no body or
  JWT claims**). No built-in or known consumer middleware reads those in `after`; read them in `before`.
- **Typed handlers** move the JWT claims to `TypedHandlerRequest::jwt_claims` before converting the request, so a
  hand-written `TryFrom<HandlerRequest>` no longer sees `jwt_claims` (the generated one never read it). The worker
  pool path and `TypedHandlerFor::from_handler` convert by value instead of `try_from(req.clone())`.
- **Generated handlers** build each parameter's schema once (`static LazyLock<Value>`), not per request.
  Regenerate services to pick it up.
- `AppService::call` moves headers, cookies, query parameters, the route match and the response headers instead of
  cloning them; DEBUG-only values are computed only when DEBUG is on; access-log header JSON is written in one
  buffer (same output). New `Dispatcher::dispatch_with_id` takes a `RequestId` (no format-then-parse per request).
- `MemoryMiddleware::before` no longer takes a discarded `/proc` sample.

### Added

- **BFF client metrics.** Every call the BFF proxy makes to a downstream service (`proxy_untyped`, `proxy_sse`) is
  recorded as `http_client_request_duration_seconds{server_address,http_request_method,http_response_status_code,error_type}`
  (OpenTelemetry HTTP client semantic convention, the server histogram's buckets) and rendered on `/metrics`.
  `server_address` is the downstream Service; a call the downstream never answered has no status code and an
  `error_type` naming why (`connect`, `timeout`, `dns`, ...). Joins a slow BFF route to the service behind it.

### Fixed (memory; behaviour change for `BRRTR_STACK_SIZE`)

- **`BRRTR_STACK_SIZE` is bytes**, as documented (`262144`, `0x40000`, `256KiB`, `2MiB`). It used to reach
  `may::config().set_stack_size` unconverted, and `may` takes machine words, so `0x40000` ran 2 MiB stacks.
  `RuntimeConfig::stack_size` still holds the value `may` takes (now converted to words); `stack_size_bytes()` gives
  bytes. The unset default is unchanged (256 KiB). Deployments that set the variable should set the byte value they
  were running: `0x40000` → `2MiB`, `0x200000` → `16MiB`.
- **Coroutine pool capacity 100 by default, without each service setting it.** `may` allocates its whole pool
  (1,000 coroutines by default) when its scheduler starts. Services with their own `main` never called
  `set_pool_capacity`, so they kept 1,000 pooled stacks (1,042 stack mappings per Sesame pod). BRRTRouter now applies
  `BRRTR_COROUTINE_POOL_CAPACITY` (default 100) before its first coroutine (`RuntimeConfig::from_env`,
  `Dispatcher::new`, the handler spawners, `HttpServer::start`) unless the service chose a capacity itself.
  `RuntimeConfig::apply()` sets stack size, workers and pool capacity in one call.
- `brrtrouter_coroutine_stack_bytes` and the request span's stack size report bytes (they reported `may` words).
- microscaler-observability 2b7e35c (previous release): the Cloud Profiler agent clears the symbol cache after each
  profile and pprof's sample table exists only while a CPU profile runs.

### Changed (breaking: metric names)

- **`/metrics` uses the industry-standard names** (OpenTelemetry HTTP semantic conventions, Prometheus process collector).
  - Request metrics are now `http_server_request_duration_seconds{http_request_method,http_route,http_response_status_code,error_type}`, with the semantic-convention buckets, and `http_server_active_requests`. Every request is recorded, including those refused before routing.
  - Process metrics are now `process_cpu_seconds_total`, `process_resident_memory_bytes`, `process_virtual_memory_bytes`, `process_start_time_seconds`, `process_open_fds` and `process_max_fds`.
  - Removed: `brrtrouter_requests_total`, `brrtrouter_request_duration_seconds`, `brrtrouter_active_requests`, `brrtrouter_top_level_requests_total`, `brrtrouter_request_latency_seconds`, `brrtrouter_path_*` and `brrtrouter_metrics_path_overflow_total`.
  - Renamed: BRRTRouter's own memory views moved from `process_memory_*` to `brrtrouter_memory_*`.
  - The bundled Grafana dashboards and CI are updated.
  - Mapping: `docs/METRICS.md`.

### Added
- **Typed handlers — REST status without panicking:** `HandlerResponseOutput` and `HttpJson<T>` in `brrtrouter::typed`. Plain `Serialize` return types still produce HTTP 200; use `HttpJson::new(status, body)` (or `not_found`, `ok`) for other status codes. Response mapping is unified across `spawn_typed*`, `register_typed_with_pool`. Tests: `typed::core::tests`, `tests/typed_tests.rs` (`test_spawn_typed_http_json_status_without_panic`).
- Docs: `docs/MIGRATION_TYPED_HANDLER_HTTP_STATUS.md` — consumer migration from `panic!` to `HttpJson` on typed handlers.
- Observability: Introduced typed `RequestId` (ULID-backed) with end-to-end correlation.
  - Server now accepts inbound `X-Request-ID` (validated) or generates a ULID.
  - Server always echoes `X-Request-ID` on responses.
  - `HandlerRequest.request_id` migrated to a typed `RequestId` newtype.
  - Dispatcher gained `dispatch_with_request_id(...)` to pass correlation IDs explicitly.
  - `RequestLogger` now captures `request_id` at start; completion logs include it reliably.
- Tests updated to construct `RequestId` without parsing dummy strings.
- Docs: Updated `docs/LogAnalysis.md` and `docs/wip/LOGGING_PRD.md` for ULID `request_id` and header propagation; clarified that `request_id` must not be used as a Prometheus label.
- **Performance**: Lock-free metrics middleware using DashMap for high-throughput scenarios.
  - Replaced `RwLock<HashMap>` with `DashMap` for path and status metrics to eliminate contention at 5k+ RPS.
  - Added `MetricsMiddleware::pre_register_paths()` for startup path registration.
  - Added comprehensive concurrency tests and metrics contention benchmarks.
  - All per-path metrics now use atomic operations with minimal locking.

### Changed
- **Typed `Handler` trait:** `type Response` is now bounded by `HandlerResponseOutput` instead of `Serialize`. Any type that implements `Serialize` still qualifies via a blanket impl (existing handlers unchanged).
- Metrics test aligned to labeled series format for `brrtrouter_requests_total`.
- **Breaking**: `path_metrics` and `status_metrics` now use `DashMap` instead of `RwLock<HashMap>`.
  Internal API remains backward compatible for external consumers.

### Notes
- This change is backward compatible for log consumers: the `request_id` field remains, now populated with a ULID string.
- Prometheus dashboards are unaffected (no new labels introduced).
- Metrics collection now scales linearly with concurrent requests without lock contention.
