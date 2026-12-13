# Copy and borrow audit (running log)

Started 25 Oct 2026. Goal: Rust code that does not copy or allocate where a borrow, a move or a
build-once would do — measured first, changed only where it costs CPU or allocations on a hot
path. Order: BRRTRouter (generated code matters most: every service inherits it), then each
service codebase (Sesame-IDAM, PriceWhisperer BFFs → services → ingestors/workers, RERP,
Lifeguard, microscaler-observability). This file is the log that survives across sessions:
findings ranked by measured cost, what changed, before/after, and what is still open.

## How it is measured

- **`benches/request_path.rs`** (`cargo bench --bench request_path`): the pet_store example
  served in-process with the middleware a generated service installs (metrics, CORS), an
  API-key provider and a JWKS bearer provider (claims-cache hit, the steady state), driven
  over keep-alive connections with prebuilt browser-like requests (10 headers + auth). A
  counting global allocator gives **allocations and bytes per request**; wall time gives
  **µs per request** (one connection, so latency, not throughput). INFO-level events are
  formatted as JSON into a sink (production logs at INFO); `BRRTR_BENCH_LOG=off` measures
  without. Diagnostics: `BRRTR_BENCH_SITES=<n>` samples every n-th allocation and prints the
  top call sites; `BRRTR_BENCH_TRACE=<bytes>[,<count>]` prints backtraces of large ones.
  Runs on ms02 (24 cores), same binary layout before/after.
- pp: Cloud Profiler CPU/heap for release images carries **no stacks** (only the thread
  name: `clone`/`Unknown`), so it cannot rank functions; use `-debug` images for that. The
  PW goose suite (`microservices/loadtest`, ClickHouse `loadtest`) is the end-to-end check
  per release.

## BRRTRouter — pass 1 (25 Oct 2026)

### Findings, ranked by measured cost (per request, request_path bench)

| # | Finding | Cost before | Change |
|---|---------|-------------|--------|
| 1 | `JwksBearerProvider`: every authorized request decoded the JWT header 3× (validate, the DEBUG span's token-version lookup, `extract_claims`), built `format!("{token}\|{kid}")` cache keys 3×, deep-cloned the cached claims `Value` 2×, cloned the `DecodingKey` and opened a span for the key-rotation check, and built `JwtLogFields` plus 30 lowercase copies (PII check) and a `serde_json::Map` for the "allowed" log line | JWT route minus API-key route: **+176 allocs/req** before, **+12** after (log on); +168 → +7 (log off) | Claims cache keyed by the token (`&str` lookup, no key alloc; the token determines its header, and only fully verified tokens are cached), claims held as `Arc<Value>` (one deep copy left: into `HandlerRequest`, which the API requires), `has_key` for the rotation check, the span lookup only when the DEBUG span is on, the "allowed" log admitted (enabled + rate limit) before its fields are built and serialized from borrowed fields |
| 2 | `ValidatorCache::get_or_compile` on every request **and** every response: `serde_json::to_vec(schema)` + SHA-256 + 8 `format!`s to find the cache key, plus 2 more key `format!`s and a `SpecVersion` clone | proportional to schema size; 7 % of allocs on the bench's small schemas | `get_or_compile_for_route`: memo keyed by (schema address, status), valid while the entry's `Weak<RouteMeta>` is the caller's route (a `Weak` pins the allocation, so the address cannot be reused). Hit = one map lookup on two integers |
| 3 | Dispatcher deep-cloned the whole `HandlerRequest` (body `Value`, claims `Value`, headers, cookies, params) twice per request: once to set `queue_guard`, once to send it to the handler | ~60 allocs + body/claims size | The request is moved to the handler; the dispatcher keeps `HandlerRequest::without_payload()` (no body/claims) for the `after` hooks and logs. The queue-depth guard `Arc` is shared by both, as before |
| 4 | `AppService::call` cloned what it then dropped: query params into the route match, `route_match` into the dispatcher, request headers, `raw_query`, response headers, the request-header log string, plus sanitized cookie/query copies built only for a DEBUG event | ~40 allocs | Moves instead of clones; DEBUG-only values computed inside the `debug!` (tracing evaluates fields only for enabled callsites); the request id passed as `RequestId` (`dispatch_with_id`) instead of formatted and re-parsed |
| 5 | Access log: `Sanitizer::headers_for_log` (twice per request) cloned every header into a `HeaderVec`, then into a `serde_json::Map` (key + value copies), then serialized; `should_redact` lowercased every header name into a new `String` | ~4 allocs per header | Written straight into one buffer with serde_json's escaping; identical output (sorted keys, last duplicate wins — tested against the old map); ASCII case-insensitive matching without copies |
| 6 | Typed handlers: `jwt_claims` deep-cloned before `TryFrom`; the worker-pool path and `TypedHandlerFor::from_handler` called `try_from(req.clone())` (a full request copy) | claims size; whole request on pool routes | Claims moved (`take`) to the typed request; `try_from(req)` by value everywhere |
| 7 | Generated `TryFrom<HandlerRequest>` built each parameter's schema with `serde_json::json!(…)` on every request (a `Value` tree per path/query/header parameter) | ~6 allocs per parameter | Template: `static SCHEMA: LazyLock<Value>` per parameter. Every regenerated service inherits it |
| 8 | `parse_request` formatted the HTTP version and collected header/cookie name vectors for DEBUG events on every request | 3 allocs | Computed inside the `debug!` |
| 9 | `MemoryMiddleware` as a dispatcher middleware read `/proc/self/smaps` three times per request (one result discarded) | 3 MB allocated and ~1.4 ms per request with ~100 coroutine stacks mapped | Generated services do **not** install it as middleware (only for `/metrics` + the 10 s monitor), so no production impact; the discarded read is removed and the per-call handler-name copy avoided. Don't add it to the chain |

### Open (measured, not changed in pass 1)

- ~~**Reply channel block: 46 KB allocated per request.**~~ Done in pass 1b (below).
- **Claims copy into every request** (~11 % of allocs on JWT routes): `HandlerRequest.jwt_claims:
  Option<Value>` and `SecurityProvider::extract_claims -> Option<Value>`; `Arc<Value>` would make
  it free. Public API change; same PR as the reply channel if consumers agree.
- **Tracing span records** (~45 % of allocs with the JSON subscriber): ~8 `span.record` calls
  per request (status twice, route twice, `otel.name` via `format!`, auth fields,
  `stack_used_kb` — which records the configured size, not usage). Logging/telemetry policy is
  Charles's call; numbers with `BRRTR_BENCH_LOG=off` below show the ceiling.
- **CORS `after`** (~4 % of allocs on cross-origin requests): joins the allowed
  methods/headers/expose lists into new `String`s per request from immutable config;
  `set_header` allocates `Arc<str>` names. Precompute the joined values per policy.
- ~~**Response header writing**~~: `format!("{k}: {v}")` per header. Done in pass 7:
  `Response::header_kv` in the may_minihttp fork, used by `write_handler_response`.
- **BFF proxy (PW trader-bff/platform-bff)**: `proxy_untyped` parses every downstream JSON body
  into a `Value`, the BFF then validates it against its own spec (105 of 113 trader-bff routes
  declare a 200 schema) and re-serializes it — parse + validate + serialize of a body the
  downstream service already validated. It also opened a new TCP connection per proxied request
  (pooled since pass 7).
  DNS per request is fixed (pass 1c below). Raw pass-through (and a pooled client) is the
  biggest BFF item; it changes what a BFF validates, so it is a decision for Charles — to be
  measured in the PW pass.
- `MetricsMiddleware::record_status` allocates a `(String, u16)` key per request for the
  lookup (small).

### Before / after (request_path bench, ms02)

Allocations per request are deterministic (the same on every run); µs/req is one connection on a shared
24-core box and moves ±20 % between runs, so read it as direction, not a figure.

INFO subscriber on (production logs at INFO). µs: median of three interleaved base/after runs.

| scenario | allocs before | allocs after | Δ | bytes before | bytes after | µs before | µs after | Δ |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| get_pet (1 path param) | 434.2 | 273.2 | −37 % | 123,590 | 114,999 | 44.3 | 38.2 | −14 % |
| list_pets_query (2 query params) | 478.2 | 299.2 | −37 % | 125,166 | 115,835 | 48.1 | 38.4 | −20 % |
| get_post_2_params | 440.2 | 276.2 | −37 % | 124,029 | 115,782 | 42.0 | 39.0 | −7 % |
| add_pet_json_body (request + response validation) | 465.2 | 263.2 | −43 % | 124,584 | 114,766 | 44.0 | 38.6 | −12 % |
| secure_jwt (JWKS bearer, cache hit) | 602.9 | 284.2 | −53 % | 139,716 | 117,307 | 52.0 | 40.6 | −22 % |

`BRRTR_BENCH_LOG=off` (no subscriber: BRRTRouter's own work only):

| scenario | allocs before | allocs after | Δ | µs before | µs after |
|---|---:|---:|---:|---:|---:|
| get_pet | 299.2 | 138.2 | −54 % | 42.7 | 29.5 |
| list_pets_query | 345.2 | 166.2 | −52 % | 38.4 | 37.7 |
| get_post_2_params | 304.2 | 140.2 | −54 % | 41.9 | 38.3 |
| add_pet_json_body | 331.2 | 129.2 | −61 % | 45.4 | 38.4 |
| secure_jwt | 466.7 | 145.2 | −69 % | 47.2 | 34.1 |

Bytes per request barely move: 46 KB of the remaining ~101–115 KB is the reply channel's block
(open item 1); the rest is still to be attributed (`BRRTR_BENCH_TRACE=8192`).

## BRRTRouter — pass 1c: BFF proxy DNS (25 Oct 2026)

Evidence (pp, v0.1.132 release-profile load test, 18:54–18:59 UTC): trader-bff used 0.0988
cores against a 0.0759 idle floor for 1,142 proxied requests: **~6 ms of CPU per proxied
request** for a hop that only forwards. Per request it ran a blocking `getaddrinfo` on the
coroutine's worker thread for `<svc>.<ns>.svc.cluster.local` — four dots, under the pod
resolver's `ndots:5`, so each lookup first walked the search domains (an NXDOMAIN round trip
per domain, A and AAAA) — then connected.

Change: the resolved address is cached per host (`BRRTR_PROXY_DNS_TTL_SECS`, default 30,
`0` = off) and Service FQDNs are looked up with a trailing dot (one query). A connect failure
on a cached address drops it, re-resolves and retries once (nothing has been sent yet). To
verify in pp: trader-bff CPU per proxied request and the BFF-only latency of fast routes
(`list_plans`, `get_payment_method`, ~6 ms p50 at v0.1.132).

## BRRTRouter — pass 1b: boxed reply channel (25 Oct 2026)

`may::sync::mpsc::channel::<HandlerResponse>()` allocates a 64-slot block (`may_queue::mpsc`,
`BLOCK_SIZE = 64`) of ~720-byte `HandlerResponse` slots, and the dispatcher opens one channel per
request: **46,144 bytes allocated (and freed) per request**, ~40 % of all bytes the request path
allocated. `HandlerRequest::reply_tx` is now `mpsc::Sender<Box<HandlerResponse>>` (a 1 KB block),
as `HandlerSender` already does for requests; `HandlerRequest::reply(response)` sends one.

| scenario (INFO log on) | bytes/req pass 1 | bytes/req 1b | allocs/req |
|---|---:|---:|---:|
| get_pet | 114,999 | 25,599 | 273 → 274 |
| list_pets_query | 115,835 | 26,435 | 299 → 300 |
| get_post_2_params | 115,782 | 26,382 | 276 → 277 |
| add_pet_json_body | 114,766 | 25,366 | 263 → 264 |
| secure_jwt | 117,307 | 27,882 | 284 → 285 |

Bytes per request −78 % (one extra small allocation: the box). Breaking for code that names the
channel type (`mpsc::channel::<HandlerResponse>()`, `Sender<HandlerResponse>`) or sends on
`reply_tx` directly; `reply_tx: may::sync::mpsc::channel().0` literals still compile.

## BRRTRouter — pass 2: BFF proxied JSON passes through (26 Oct 2026)

Evidence: the performance agent found every BFF parses, validates and re-serialises each proxied
response (scratch measurements on ms02, per body: 20 KB 94 / 24 / 24 µs, 200 KB 953 / 233 / 257 µs
for parse / validate / serialise). `proxy_untyped` read the body, parsed it into a `Value`
(`response_body_value`), the service validated that `Value` against the operation's response schema
and `write_handler_response` serialised it again. The downstream is a BRRTRouter service that already
validated the same body against the same schema (the BFF spec is merged from the service specs).

Change: a 2xx body with a JSON Content-Type is kept as text (`Value::String` plus the internal
`x-brrtrouter-raw-encoding: json` marker) and written as received. ~~Response validation skips it unless
the operation sets `x-brrtrouter-validate-response: true`.~~ **Superseded by ADR 006:** pass-through is
`BRRTR_PROXY_PASSTHROUGH` (default off) and response validation is a mode (`full` default); see pass 4.
Errors (non-2xx) still parse, because their reason is read for logs and metrics. The read buffer is sized
from Content-Length (no doubling reallocations).

`benches/request_path.rs` gained `bff_proxy_20k` / `bff_proxy_200k`: a BFF-shaped service (metrics +
CORS, untyped proxy handlers) in front of an in-process downstream answering a 200- / 2,000-row JSON
array (one TCP connection per proxied call, as in production). INFO log on, ms02, n = 3,000 × 5:

| scenario | allocs/req | bytes/req | µs/req |
|---|---:|---:|---:|
| bff_proxy_20k before | 2,476 | 351,143 | 290 |
| bff_proxy_20k after | 252 | 62,449 | 95 |
| bff_proxy_200k before | 22,285 | 2,857,571 | 1,830 |
| bff_proxy_200k after | 252 | 263,750 | 189 |

Allocations per proxied call no longer depend on the body size (−90 % at 20 KB, −99 % at 200 KB);
latency −67 % / −90 %. Of the remaining 264 KB at 200 KB, the body is held once (the read buffer
becomes the response body) plus may_minihttp's write buffer. The new TCP connection per proxied
call is gone in pass 7 (keep-alive pool to the downstream).

## BRRTRouter — pass 4: validation modes and pass-through as configuration (26 Oct 2026)

ADR 006 (`docs/ADRS/006-…`) restores today's guarantee as the default. #508 skipped response
validation for proxied bodies by default; now `BRRTR_RESPONSE_VALIDATION=full|sample:<rate>|off`
(default `full`) decides, with `brrtrouter_response_validation_total{handler,result}` and
`…_skipped_total{handler}` counters, and pass-through is `BRRTR_PROXY_PASSTHROUGH` (default off).

`bff_proxy_*` (ms02, INFO log, n = 3,000 × 5), allocs / bytes / µs per request:

| configuration | 20 KB | 200 KB |
|---|---|---|
| defaults (pass-through off, `full`) | 2,466 / 308 KB / 279 | 22,272 / 2.56 MB / 1,656 |
| pass-through on, `full` | 2,460 / 243 KB / 246 | 22,263 / 2.03 MB / 1,799 |
| pass-through on, `sample:0.1` | 474 / 80 KB / 102 | 2,456 / 441 KB / 304 |
| pass-through on, `off` | 253 / 62 KB / 93 | 254 / 264 KB / 154 |

The cost is parse + validate, not serialise: with `full`, pass-through saves ~20 % of bytes and
nothing measurable in time. The 5–10× saving needs `sample` or `off`, which the ADR keeps for an
environment Charles approves, with build-time contract checks in place first.

## BRRTRouter — pass 3: idle CPU (26 Oct 2026)

Evidence: every BRRTRouter service in pp idles at ~74–80 mcores, including services that get no traffic
(feedback, areas, backtests), which is ~1.5 cores across pp. The release images have no shell and their
profiles carry thread names only, so this was reproduced off-cluster with the new `benches/idle_cpu.rs`. It starts
the pet_store service as a generated main does, sends nothing, and reads `/proc/self/stat`.

Cause: `may` (default feature `io_timeout`) gives each worker's `epoll_wait` a 10 ms timeout. An idle worker then
wakes, collects its global queue, tries to steal from three others and waits again. `BRRTR_MAY_WORKERS` defaults
to `max(32, cpus + DB_POOL_MAX + 16)`, which is 3,200+ wake-ups a second per pod. Idle CPU scales with
workers × 1/timeout (ms02, 20 s idle):

| workers | 10 ms (may default) | 50 ms | 100 ms | 1 s |
|---:|---:|---:|---:|---:|
| 8 | 7.0 | 2.0 | 1.0 | 0.0 |
| 32 | 18.5 | 5.0 | 3.0 | 1.0 |
| 50 | 19.0 | 5.0 | — | — |

(mcores; ms02 is bare metal, while GKE nodes pay more per wake-up, which explains the ~75 mcores seen in pp.)

Change: `BRRTR_MAY_POLL_TIMEOUT_MS`, default 50 ms, applied by `RuntimeConfig::from_env` before the scheduler
starts. Load latency is the same (`idle_cpu` load mode, 50 workers, `GET /pets/12345` answering 200;
three runs each for saturated, two for paced):

| poll | saturated, 64 conns: rps, p50 / p99 µs | paced, 16 conns × 0.5 ms gap: rps, p50 / p99 / p999 µs |
|---|---|---|
| 10 ms | 307–316 k, 172–173 / 922–979 | 23.2–23.6 k, 33–35 / 892–908 / 1,268–1,496 |
| 50 ms | 303–307 k, 176–179 / 940–1,005 | 23.0–24.0 k, 34–36 / 866–944 / 1,389–1,550 |

(A first version of these numbers measured 401 answers: the bench had no API-key provider. Review on #509.)

I/O deadlines are unaffected: `select` waits until the next I/O timer when one is sooner, and the timer
thread wakes the worker it schedules onto.

pp, after the consumer round (BRRTRouter 13d7ec7; median idle mcores per pod, same pods before and after):
PriceWhisperer 74.5 → 15.5 (all PW pods together 1,307 → 396), Sesame-IDAM 69 → 14.4, rerp 68 → 13; about
1.85 → 0.51 cores across the three.

## BRRTRouter — pass 5: every 5xx in pp, 19–26 Oct 2026

Source: Managed Prometheus `http_server_request_duration_seconds_count{http_response_status_code=~"5.."}` by job
and route over 7 days (hourly), the BRRTRouter "Request refused or failed" log events (route, status, reason) and
the services' own logs around each hour. Load-test runs on v0.1.138 had no 5xx.

| Where | Count | Cause | Fix |
|---|---:|---|---|
| trader-bff `POST /billing/test-subscriptions/reset` 502 | 78 (spread) | `proxy_untyped` sent a bodyless POST chunked; billing answered 200 and closed, and the BFF failed reading the answer (`reason: request`) | `Content-Length: 0` for bodyless requests (this PR); 65/400 → 0/400 in `tests/proxy_bodyless_tests.rs` |
| trader-bff orderbook, orders/risk, orders/stream, alerts/stream, portfolio/summary 502; platform-bff social sessions 502 | 49 | `connect` / `request` errors, all in rollout windows (24 Oct 08:00, 26 Oct 08:00–09:00) | connect retry after 100 ms; GET/HEAD resent once after a cut-off (this PR) |
| portfolio `/equity-curve` 500 (+ trader-bff 75) | 71 | response validation: `nullable: true` ignored by 3.1 | PriceWhisperer `ab1d7059` (25 Oct); the spec lint (#512) now flags it |
| trader-bff, every downstream route, 504 | 26 | 22 Oct 18:32–18:34: the node running the only trader-bff pod (and market) lost DNS (`node-local-dns` reload, ClickHouse "Temporary failure in name resolution", lifeguard slots wedged); downstreams logged no errors | none in BRRTRouter; the BFF runs one replica, so one node event fails every route. Recommendation: 2 replicas with a topology spread |
| platform-bff `/social/sessions*` 504/502 | 80 | 19 Oct 20:00–20:31: social's coroutines overflowed their stacks every 30–60 s until the 20:31 release | stack sizing (BRRTRouter 9bcb2db, `x-brrtrouter-stack-size`); none since |
| platform-bff `/archive/coverage(/summary)` 504 | 34 | 19 Oct 11:00–15:00: archive's coverage query ran past the BFF's 30 s timeout | fixed in archive that day; p99 now 0.44 s, all 200 |
| platform-bff `/team/members` 502 | 3 | 19 Oct 13:33: Sesame `/admin/users/query` answered 501 (not yet implemented) | implemented in Sesame; none since |
| trader-bff `/auth/start`, `/auth/callback` 503 `session_unavailable` | 10 (19, 20, 22, 25 Oct) | "session store: unexpected end of file": the BFF's kept Redis connection had been closed while idle, and the first command after the idle period failed | sesame-idam-client `RedisStore` retries once on a fresh connection when a reused one fails |

Not 5xx but seen while looking: platform-bff → billing 403 (×259, platform users without the operator role).

## BRRTRouter — pass 6: spec lint fixed in the consumers, and contract tests (26 Oct 2026)

**Lint.** Every `nullable: true` in a 3.1 spec is now a type list: PriceWhisperer market ×3 and orders ×1 (plus the
regenerated trader BFF), Sesame-IDAM ×111 across nine specs, and rerp in every 3.1 spec. The 3.0.3 specs (rerp invoice,
general-ledger) keep `nullable`; the BFF merge rewrites it (this PR). `brrtrouter-gen lint --fail-on-error` is now a
failing CI job in PriceWhisperer and Sesame-IDAM (`scripts/check-spec-lint.sh`). rerp's draft suites still have 1,596
`missing_schema_ref` and 225 `money_type_without_decimal_format` errors; its live specs (crm pipeline and accounts,
documents render) lint clean.

**Generator.** `type: [T, "null"]` now maps to `Option<T>` (#521), where it used to map to `serde_json::Value`. The
regenerated crates changed handler types in PriceWhisperer (billing, market, orders) and Sesame (api-keys, authz-core).
Each change was followed through the handlers, and the wire output is unchanged.

**Contract tests** (`brrtrouter::contract`, #521) on controllers that build JSON by hand:

| Where | Checked | Found |
|---|---|---|
| Sesame identity-session `/identity/me` | `profile_json` in four shapes; the 401 and 500 bodies | Types match. The body sends `phone`, `is_active` and `created_at`, none of which `UserProfile` declares (the spec has `phone_number`). The schema has no `required` and allows extra keys, so validation could not see this. Only `undeclared_fields` reports it. |
| PriceWhisperer billing | `list_plans`, `get_entitlements` (every plan, and none), checked strictly; `ApiError` against every declared error schema | **Bug:** `POST /plan-changes` 409 was declared as a fresh `Quote`, but `apply()` answers `{error, message}` (`quote_expired`, `subscription_changed`, `not_applicable`), which is what the UI reads. Under `full` validation every such 409 would have been a 500. The spec now declares the error. Only 1 of billing's error statuses has a schema at all. |
| rerp crm pipeline | `list_stages` checked strictly; the auth gate's 401/403 against 10 declared schemas | Nothing. |

What `check` alone misses: a hand-built body passes it whenever the schema leaves keys open and nothing is `required`,
which is the case in all three consumers. `assert_strict` (`check` plus no undeclared keys) is the test that pins field
names.

## BRRTRouter — pass 7: keep-alive pools and response header pairs (27 Oct 2026)

**Fork changes it builds on** (may_minihttp `integration/microscaler-fork`): request smuggling and
header-limit hardening, a liveness check on idle pooled connections before reuse, fewer client
allocations (header maps moved instead of cloned, buffered bodies read into one `Vec`, no
redundant `setsockopt` per request), and `Response::header_kv(name, value)`, which writes a
header pair into a reused buffer instead of a `format!`ed line.

**What changed here.**

- `fetch_*` and `proxy_untyped` send through process-wide pooled `Client`s (per origin: LIFO idle
  list, per-host cap, idle timeout, lifetime bound so kube-proxy can rebalance). SSE relays keep
  the one-connection path. Escape hatches: `BRRTR_HTTP_POOL=off` and `BRRTR_PROXY_POOL=off`
  restore the old path; the limits are `BRRTR_{HTTP,PROXY}_POOL_{MAX,MAX_PER_HOST,IDLE_SECS,LIFETIME_SECS}`
  (fetch 256 / 32 / 30 s / 120 s, proxy 1024 / 256 / 30 s / 60 s).
- A pooled connection the peer has already closed is dropped at checkout (a non-blocking peek),
  so the request, POST included, goes out on a fresh connection. A request cut off mid-flight on
  a reused connection is retried once only for GET/HEAD; a POST is answered 502 and not resent.
- `/metrics`: `brrtrouter_http_client_pool_{hits,misses,waits,stale_retries}_total{pool}` and
  `brrtrouter_http_client_pool_evictions_total{pool,reason="expired"|"discarded"}`.
- Response headers go through `header_kv`.
- The bench's downstream now keeps connections alive (it used to answer `Connection: close`,
  which made pool reuse impossible to measure).

**Numbers** (request_path bench, ms02, `BRRTR_BENCH_LOG=off`; allocations are deterministic,
µs/req is the median of three rounds on a shared host, load 18–57):

| scenario | allocs/req before | after |
|---|---:|---:|
| get_pet | 276.2 | 254.2 |
| list_pets_query | 302.2 | 280.2 |
| get_post_2_params | 279.2 | 257.2 |
| add_pet_json_body | 266.2 | 244.2 |
| secure_jwt | 287.1 | 268.1 |

Both columns use the same fork revision, so the −22 per request is this change: `header_kv`
(no `String` per response header).

| scenario | main | pool on | pool off |
|---|---:|---:|---:|
| bff_proxy_20k allocs/req | 2,469.3 | 2,461.3 | 2,449.3 |
| bff_proxy_20k µs/req (median) | 529 | 379 | 353 |
| bff_proxy_200k allocs/req | 22,276.8 | 22,267.4 | 22,256.0 |
| bff_proxy_200k µs/req (median) | 2,927 | 3,170 | 2,489 |

(These rows use the default validated proxy mode, not pass-through, hence the larger counts than
pass 2.) On loopback a TCP connect costs little, so the pool's latency gain here is within the
noise of a loaded host. What the pool saves in a cluster is the connect and kube-proxy/conntrack
work per call, and TIME_WAIT churn. In the fork's own client bench (16 coroutines, loopback),
fresh-connection vs pooled is 29.6k vs 151k req/s, p99 4.19 vs 0.30 ms.

**Rollout notes.** Idle timeouts must stay below the server side's keep-alive (Envoy/Contour
upstream idle timeout, Sesame's server keep-alive), or a pooled connection can be closed by the
peer just as it is reused. The liveness check catches a close that has already arrived; the
GET/HEAD retry covers the race. Per-host caps bound how many sockets one slow downstream can hold.

## BRRTRouter — pass 8: client spans (27 Oct 2026)

Outbound calls through the pools are OpenTelemetry client spans (`http::traced_client`), with may_minihttp's
`tracing` feature adding connect/write/wait/body spans under them. The cost, on `bff_proxy_20k`
(`BRRTR_BENCH_LOG=off`, medians of seven interleaved runs, ms02):

| configuration | allocs/call | µs/call | CPU s/run |
|---|---:|---:|---:|
| pass 7, no subscriber | 2362.3 | 253.9 | 4.55 |
| pass 8, no subscriber | 2360.3 | 260.7 | 4.58 |
| pass 7, OpenTelemetry layer | 2401.3 | 258.3 | 4.80 |
| pass 8, OpenTelemetry layer | 2422.3 | 261.7 | 4.85 |

With tracing disabled, no allocation is added, and the metrics lookup saves two. With the OpenTelemetry layer,
the client span costs 1–2% CPU on this loopback call and 21 allocations: `tracing-opentelemetry` stores each
attribute as an owned `String`.

## BRRTRouter — pass 9: where request time goes; handler concurrency (4–5 Nov 2026)

**Per-stage CPU** (`perf record -e cpu-clock -g`, frame pointers, `request_path` get_pet, no subscriber,
202,000 requests; the process includes the bench client): 27 CPU-µs per request in all, of which:

| stage | CPU µs/req |
|---|---:|
| `AppService::call` (connection coroutine), all of it | 11.1 |
| — access-log header JSON (`headers_for_log`, mostly `should_redact`) | 3.8 |
| — `dispatch_with_id` (channels, middleware `before`/`after` 1.4) | 3.2 |
| — `parse_request` (httparse 0.6) | 0.9 |
| — `write_handler_response` | 0.6 |
| — validators 0.3, security 0.1, metrics 0.1, request id 0.1, `op_duration` 0.03 | ~0.6 |
| — `Router::route` (radix match) | < 0.1 (not visible) |
| typed handler coroutine (`TryFrom`, controller, `to_value`) | 2.1 |
| kernel send/recv, both ends, incl. loopback netfilter | ~11 |
| bench client | 5.4 |

The OpenTelemetry span layer adds ~2.8 CPU-µs. The router is not where the time goes: a lookup costs
100–170 ns (`benches/throughput.rs`).

**Changes and interleaved before/after** (quiet ms02, n = 5,000 × 5, two rounds, µs per request):

| change | effect |
|---|---|
| #545 `should_redact` folds the name once | log off: get_pet 22.2 → 21.5, secure_jwt 22.3 → 21.4; INFO: 38.9 → 38.1 (0.4–0.9 µs) |
| #547 / #549 router reads the clock only with DEBUG on | `route_match` −5–6 % (~10 ns per lookup) |
| #548 `BRRTR_BENCH_OTEL=prod` | measures what a service with OTLP pays: get_pet 119 → 170 allocs, 11.0 → 17.8 KB, 21.8 → 28.0 µs |
| #546 `BRRTR_HANDLER_CONCURRENCY[__<HANDLER>]` | coroutines per untyped handler (default 2 since the follow-up; `1` opts out); see below |

**Queue wait** (`op_duration_seconds{component="brrtrouter.queue"}`) is time a request waits for its
handler's single coroutine. In a production BFF (1 h, 4 Nov): forwarded metrics queries waited 0.73 s
(p50) and over 2.5 s (p95) behind ~0.4 s handlers, because a dashboard refresh sends ~60 queries at once.
Proxied routes waited up to 425 ms (p95) behind ~60–90 ms calls. Scheduler lag stayed under 1 ms, so the
workers were not blocked: one coroutine per handler served the requests in turn. Setting
`BRRTR_HANDLER_CONCURRENCY__<HANDLER>=n` for those untyped handlers lets n requests run at once.
Typed handlers are still one coroutine each; the generated controllers are `Copy`, so they could take the
same setting (open).

**Dashboards:** `op_duration_seconds` starts at 1 ms (`microscaler-timing` `BUCKET_BOUNDS_NANOS`), so
framework stages (read/parse, write, JWT, queue) all show the floor. `may_minihttp.server`
`request_total`/`service` and `http_server_request_duration_seconds` include SSE streams for their whole
lifetime: every request over 2.5 s in the BFF over that hour was a stream.

## BRRTRouter — pass 10: the count becomes a test (11 Dec 2026)

Nothing enforced the numbers above, so they drifted: `get_pet` with the JSON log layer read 254
allocations on 6 Nov and 264 at `f42b6ba`. From this pass on the counts are a budget
(`benches/alloc_budget.toml`) checked by `cargo bench --bench request_path -- --check`: above budget
fails, more than 2 below fails until the budget is lowered in the same PR (both on the count rounded to
a whole allocation). The `alloc-budget` job of `.github/workflows/ci.yml` runs the check on every pull
request (since #603; until then it was a command run by hand).

Baseline at `1f37fed` (library unchanged since `f42b6ba`), allocations per request, Linux x86-64
(macOS: one more per request under OTLP):

| scenario | telemetry off | OTLP (`BRRTR_BENCH_OTEL=prod`) | JSON log layer |
|---|---:|---:|---:|
| `get_pet` | 129 | 181 | 264 |
| `list_pets_query` | 157 | 211 | 290 |
| `get_post_2_params` | 131 | 183 | 267 |
| `add_pet_json_body` | 120 | 174 | 254 |
| `secure_jwt` | 134 | 200 | 278 |

`get_pet` by stage with telemetry off (18-core Apple-silicon Mac; inlining decides what a frame is
called, so the split differs on Linux): parse 21, route 2, security 1, dispatch 26, handler 27,
middleware 21, telemetry 12, write 5, inlined into `AppService::serve` 12, other 2.

Same machine, quiet, `get_pet`: 11,354 bytes and 28.9 µs per request with telemetry off, 18,521 bytes
and 32.3 µs with OTLP, 25,084 bytes and 44.6 µs with the JSON log layer. Goose
(`examples/api_load_test.rs`, 500 users, 30 s) against the release pet store: about 133,000 requests
per second with no failures, p50 3 ms, p99 3 to 4 ms, RSS 102 to 103 MiB (116 MiB with OTLP). The three
telemetry configurations give the same throughput, so on one machine the load generator is the limit:
that figure can show a large regression, not a small gain.

Two measuring defects fixed in the same pass: `BRRTR_BENCH_SITES=<n>` sampled on the counter its own
allocations advanced (only n = 1 was trustworthy), and counts of `secure_jwt` with telemetry fell with
the request rate because the JWT decision log drops events past 10,000 a second. Details and the
before/after script: [`llmwiki/topics/request-path-copies.md`](../../llmwiki/topics/request-path-copies.md#the-allocation-budget).

## BRRTRouter — pass 11: CORS hooks (12 Dec 2026, story 17.2)

The CORS middleware made 20 of `get_pet`'s 129 allocations: a name per header set (`Arc::from` in
`set_header`), the method and header lists joined per request, the exposed-header list rebuilt, `Vary`
merged through a `Vec<String>` and a `HashSet`, an owned origin from `validate_origin` in both hooks,
and a `Vec` in the same-origin check. Names are now shared, the lists are built once per policy, and
the rest borrows: 6 remain, the six header values the response owns as `String`s.

| `get_pet` | before | after |
|---|---:|---:|
| allocations, telemetry off / OTLP / JSON log (Linux) | 129 / 181 / 264 | 115 / 167 / 250 |
| bytes, telemetry off (Linux) | 11,370 | 10,647 |
| µs per request, telemetry off (18-core Mac) | 28.9 | 28.9 |

Every scenario and configuration loses the same 14. Reaching the story's target of 2 needs the
response's header values to be shareable, which is a public type change (`HeaderVec`); it is carried to
story 17.4. The bytes on the wire are pinned by `tests/cors_wire_pin_tests.rs`, written against the code
before the change.

## BRRTRouter — pass 12: the request copy for the after hooks (12 Dec 2026, story 17.3)

`dispatch_with_id` moved the request to the handler and kept `without_payload()` for the middleware
`after` hooks: path, handler name, parameters, every header and cookie value, 16 allocations for
`get_pet`, whether or not a hook read them. A middleware now says what its `after` reads
(`Middleware::after_request_parts`, default everything) and the dispatcher copies the union. Metrics
reads the path, CORS `Origin` and `Host`; with the handler name that is 4.

| `get_pet` | before | after |
|---|---:|---:|
| allocations, telemetry off / OTLP / JSON log (Linux) | 115 / 167 / 250 | 103 / 155 / 238 |
| bytes, telemetry off (Linux) | 10,647 | 10,327 |
| µs per request, telemetry off (18-core Mac, median of five rounds) | 29.0 | 29.1 |

The other scenarios lose 11 to 14. Zero needs the head shared between the handler's request and the
hooks' view, which changes the types of `HandlerRequest`'s public fields; it goes with story 17.4.
What the hooks see on every path out of the dispatcher (200, a `before` that answers, 500, 504, 503)
is pinned by `tests/after_hook_request_pin_tests.rs`, written against the code before the change.

## BRRTRouter — pass 13: pins and the shared string for story 17.4 (13 Dec 2026, story 17.4.1)

No count moves in this pass: `get_pet` stays 103 / 155 / 238 and 10,327 bytes. It adds what the
next four need: `SharedStr` (a range of a shared buffer, the size of a `String`), the calls that
let consumers stop naming the value types, the spill counter, and
`tests/parse_wire_pin_tests.rs`, which pins what a handler is given of the request head.

What the prototype of the whole story measured, against main on the 18-core Mac (not merged):

| | Before | Prototype |
|---|---:|---:|
| `get_pet` allocations, off / OTLP / JSON log | 103 / 156 / 238 | 77 / 130 / 212 |
| `get_pet` bytes, off | 10,319 | 10,161 |
| parse | 21 | 9 (values only; names, cookies, target and path still to go) |
| CORS (middleware stage) | 7 | 1 |
| dispatch | 14.1 | 9.1 |
| typed wrapper (handler stage) | 27 | 24 |

## BRRTRouter — pass 14: shared values (13 Dec 2026, story 17.4.2)

The one breaking change of story 17.4: a header, cookie or parameter value, and a request's `path`,
`handler_name` and `raw_query`, are `SharedStr`; a typed request's parameters are `Params`, the
request's own vectors. `get_pet` goes from 103 / 155 / 238 to 74 / 126 / 209 and from 10,327 bytes to
10,019 (Linux; macOS 103 / 156 / 238 to 74 / 127 / 209, 10,319 to 10,019).

| Stage (`get_pet`, telemetry off) | Before | After | What went |
|---|---:|---:|---|
| parse | 21 | 9 | ten header values in one buffer instead of one each; two cookie values as ranges of the `cookie` header |
| route | 2 | 1 | the handler name is the route's `Arc<str>`, not a copy |
| dispatch | 14.1 | 9.1 | the path pattern is the route's; the after hooks' view clones values by reference count |
| handler | 27 | 21 | the typed layer no longer builds two `HashMap<String, String>`s, nor copies `path` and `handler_name` |
| middleware | 7 | 3 | a CORS policy's joined lists and `Vary` are one buffer for every response; what is left is the origin, copied twice |
| telemetry | 12 | 10 | (attribution: the sampler names frames, and frames moved) |
| write | 5 | 3 | `x-request-id` and `Server-Timing` are formatted into the value's buffer; the route's content type is not copied twice |
| service (unattributed) | 12 | 15 | what was inlined into `serve` |
| **total** | **103.2** | **74.2** | |

Three things measured on the way:

- **Changing the type alone raises bytes.** An `Arc<str>` is 16 bytes more than the `String` it
  replaces. With every value still copied as before, `get_pet` fell to 90 allocations and rose to
  10,435 bytes. Bytes fall only where a value is shared, which is why the header values moved into one
  buffer in this pass and not the next.
- **A wider entry raises bytes more.** With names as `SharedStr` too an entry is 48 bytes, and the
  request, which is copied into the handler's channel, is 528 bytes bigger (10,019 to 10,547). Names
  stay `Arc<str>`.
- **A value that is formatted and then stored costs two allocations.** `SharedStr::from_fmt` formats
  on the stack and allocates once.

Load (18-core Mac, Goose, 500 users, 30 s a round, no failures in 78 rounds), two runs:

| Run | Configuration | Req/s before | after | Δ median | Rounds where the branch was lower |
|---|---|---:|---:|---:|---:|
| 5 rounds | off | 134,563 | 133,832 | -0.5 % | 5 of 5 |
| 5 rounds | OTLP | 133,597 | 133,162 | -0.3 % | 3 of 5 |
| 5 rounds | JSON log | 134,353 | 133,054 | -1.0 % | 4 of 5 |
| 8 rounds | off | 134,524 | 134,426 | -0.1 % | 4 of 8 |
| 8 rounds | OTLP | 130,032 | 129,417 | -0.5 % | 5 of 8 |
| 8 rounds | JSON log | 130,953 | 131,083 | +0.1 % | 4 of 8 |

The first run had the branch lower in 12 of 15 rounds, which is why the second was made; there it is
13 of 24. Medians differ by -1.0 to +0.1 %, inside the spread between rounds of one build (1 to 3 %).
The values of one request share one reference count, touched by the connection's coroutine and the
handler's; if that costs throughput, it is below what this load test resolves. Peak RSS is 7 % lower
(95.5 MiB against 102.9 with telemetry off, 109.5 against 116.0 under OTLP). Latency per request moved
by -1.7 to +1.6 % at the median with telemetry off, and fell by 0.6 to 1.9 % under OTLP and by 0.0 to
0.7 % with the JSON log.

## For the PriceWhisperer pass

- benzinga-analyst-ingestor startup pass clones the whole JSON response 3–4× per 50-ticker
  batch (`microservices/ingestors/benzinga… main.rs` ~360–369) — its 94 Mi peak (from the
  memory agent). The `pw_alloc` crate (jemalloc + `/debug/heap` on every worker's metrics
  port) can measure allocation changes in workers.
