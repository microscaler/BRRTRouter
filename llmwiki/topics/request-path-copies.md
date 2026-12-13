# Request-path copies and allocations

- **Status**: `active`
- **Code anchors**: `src/server/service.rs` (`AppService::call`), `src/dispatcher/core.rs`
  (`dispatch_with_id`, `HandlerRequest::without_payload`, `HandlerRequest::reply`),
  `src/security/jwks_bearer/validation.rs` (`cached_claims`), `src/validator_cache.rs`
  (`get_or_compile_for_route`), `src/sanitize.rs` (`headers_for_log`), `templates/handler.rs.txt`,
  `benches/request_path.rs`, `benches/support/alloc_budget.rs`, `benches/alloc_budget.toml`,
  `tests/alloc_budget_tests.rs`, `scripts/perf-before-after.sh`
- **Log / numbers**: [`docs/perf/copy-and-borrow-audit.md`](../../docs/perf/copy-and-borrow-audit.md)
- **Last updated**: 2026-12-11

## Measuring

`cargo bench --bench request_path` serves pet_store in-process with the generated middleware chain
(metrics, CORS), an API-key and a JWKS bearer provider, and drives browser-like keep-alive requests.
A counting allocator reports **allocations, bytes and µs per request**; `BRRTR_BENCH_LOG=off` drops
the INFO subscriber, `BRRTR_BENCH_SITES=<n>` samples allocation call sites, `BRRTR_BENCH_TRACE=<bytes>`
prints backtraces of large allocations. Allocation counts are deterministic; compare those first.
`BRRTR_BENCH_OTEL=prod` installs what a service with `OTEL_EXPORTER_OTLP_ENDPOINT` installs (span layer +
log bridge, no stdout); it refuses `BRRTR_BENCH_LOG`, and allocations on OpenTelemetry's export threads
are not counted. For a CPU split use `perf record -e cpu-clock` (ms02 is hybrid: the default `cycles`
event is split per core type and inferno keeps only one) on a frame-pointer build; see pass 9 of the audit.

Release images carry no stacks for Cloud Profiler (thread names only); use `-debug` images or this
bench to rank functions.

## The allocation budget

`benches/alloc_budget.toml` holds the allocations per request allowed for every non-BFF scenario under
three telemetry configurations: `off` (`BRRTR_BENCH_LOG=off`), `otlp` (`BRRTR_BENCH_OTEL=prod`) and
`json_log` (the default). `cargo bench --bench request_path -- --check` measures them (a child process
per configuration, without the caller's `BRRTR_*`, `OTEL_*` and `RUST_LOG`) and fails when

- a count is above its budget;
- a count is more than 2 below its budget: lower the number in the same PR, so it only goes down;
  (both compare the measured count rounded to a whole allocation: counts carry an amortised
  fraction, 129.24 for `get_pet`, so 129.4 passes a budget of 129 and 129.5 does not)
- the file names a scenario the bench does not have, or the bench has one the file does not.

CI job `alloc-budget` (`.github/workflows/ci.yml`) runs it on every pull request, with
`tests/alloc_budget_tests.rs` (the rules, without measuring) and `--check-sampler`; run the same
three locally before pushing a request-path change. The job fails the PR's checks; whether it is a
*required* check is a branch-protection setting. The top-level tables are Linux x86-64; `[macos.<config>]` replaces
single rows on macOS (the OTLP path allocates once more per request there).

Two things that are easy to get wrong:

- **Keep counting runs short.** The JWT decision log is limited to 10,000 INFO events a second
  (`InfoLogLevelRateLimiter`); past that, events are dropped and a dropped event allocates less, so
  `secure_jwt` under `otlp`/`json_log` reads lower the faster the machine (201 down to 189 under OTLP
  at n = 5,000 on an 18-core Mac). The check uses n = 1,000 (7,000 requests per scenario).
- **Sampled sites.** `BRRTR_BENCH_SITES=<every>` used to sample on the same counter its own
  allocations advanced, so a period above 1 looked at a few positions of each request only. The
  sampler's allocations are now neither counted nor sampled and the distance between samples varies,
  so a period no longer biases the shares. They are still estimates: their error falls with the
  number of samples (requests x allocations / period), so raise `BRRTR_BENCH_N` with the period.
  At about 50,000 samples periods 37 and 43 agree with 1 within 0.3 points; a handful of samples
  says nothing. `--by-stage` groups the samples (parse, route, security,
  validation, dispatch, handler, middleware, telemetry, write; what a release build inlined into
  `AppService::serve` is "service (unattributed)"). Inlining differs by platform, so compare by-stage
  tables from one machine only.

`scripts/perf-before-after.sh <base-ref>` exports the base and the working tree to a work directory
(no worktree; outside any ancestor `.cargo/config.toml` `[patch]`), builds both with the working
tree's bench and load generator, and prints the before/after tables a request-path PR carries:
allocations and bytes per scenario, by stage, µs per request interleaved, and the Goose load test
with requests per second, failures, p50/p99 and the pet store's peak and steady RSS.

## Invariants (do not regress)

- **No deep copy of the request between server and handler.** The dispatcher moves the
  `HandlerRequest` to the handler; middleware `after` hooks get a copy of the head (`after_view`)
  with **no body, no JWT claims** (read those in `before`) and only the parts the registered
  middleware say their `after` reads: `Middleware::after_request_parts()`, default everything
  (`without_payload()`, 16 allocations for a ten-header GET). Request id, method, handler name and span
  are always there. The copy is one, shared by every hook, and holds the union of the declarations:
  a part is empty only when no registered middleware asked for it, so a middleware can see a part
  another one declared and must not rely on it. A new built-in middleware must declare what its
  `after` reads, and no more. The exception to "no body, no claims": when a `before` hook answers,
  no handler runs, no copy is made, and `after` gets the request itself, whole. With metrics and CORS
  the copy is 4
  allocations (path, handler name, `Origin`, `Host`). Pinned in
  `tests/after_hook_request_pin_tests.rs` and `tests/after_hook_request_parts_tests.rs`.
- **Typed handlers take the claims, not a copy**: `TryFrom<HandlerRequest>` does not see
  `jwt_claims`; they are on `TypedHandlerRequest::jwt_claims`.
- **JWKS claims cache is keyed by the token.** A token determines its header; only fully verified
  tokens are cached; provider policy is fixed once built. A hit parses no header, formats no key and
  clones an `Arc<Value>`; it still checks the key is in the JWKS, expiry, dynamic status and scopes.
  `extract_claims` makes the one deep copy the `HandlerRequest` API needs.
- **Validators are found per route by address** (`get_or_compile_for_route`), guarded by a
  `Weak<RouteMeta>` that pins the allocation. Never serialize or hash a schema per request.
- **Generated handlers build parameter schemas once** (`static LazyLock<Value>` per parameter).
- **DEBUG-only values are computed inside the `debug!`** (tracing evaluates fields only when the
  callsite is enabled), never in a `let` before it.
- **The CORS hooks allocate only the values they hand to the response.** Header names are `Arc<str>`
  made once (`HEADER_NAMES`), the joined method/header/exposed lists and `Vary` are built once per
  policy on first use (`CorsMiddleware::prebuilt`), `validate_origin` and the route policy are
  borrowed. What is left is one `String` per header value (six for a cross-origin GET), because
  `HeaderVec` owns its values; do not add a `format!`, a `join` or a `collect` back into `before` or
  `after`. A response that already has `Vary` or `Access-Control-Expose-Headers` is still merged per
  response. Wire bytes are pinned in `tests/cors_wire_pin_tests.rs`.
- **Reply channel is boxed** (`Sender<Box<HandlerResponse>>`): `may_queue` blocks are 64 slots.
- `Sanitizer::should_redact` folds the name once into a stack buffer and compares pre-folded
  patterns (tested against the plain per-pattern scan); it runs for every request and response header.
- `Router::route` reads the clock only when `level_enabled!(DEBUG)`; never use `enabled!` for such a
  guard, because the sampling layer counts it as a sampling decision.
- The access-log header JSON is written in one buffer, byte-identical to a sorted `serde_json::Map`
  (tested); keep it that way if the redaction rules change.

## Story 17.4: shared values

- The request's and the response's header, cookie and parameter values become `SharedStr`
  (`src/shared_str.rs`): a range of a shared `Arc<str>`, 24 bytes, cloned by reference count. The
  vectors keep their shape and their inline capacity, so a header entry stays 40 bytes.
- Since 17.4.2 the types are in place: values in `HeaderVec` / `ParamVec`, `path`, `handler_name`,
  `raw_query` and `RouteMatch::handler_name` are `SharedStr`; a typed request's `path_params` /
  `query_params` are `typed::Params` (the request's own vectors, no maps). Names stay `Arc<str>`:
  a 48-byte entry costs 528 bytes more per request (the request is copied into the handler's
  channel), measured.
- An `Arc<str>` is 16 bytes more than the `String` it replaces, so changing the type alone raises
  bytes per request. Bytes fall only where a value is *shared*: the route's path pattern and
  handler name, CORS policy values, cookie values (ranges of the `cookie` header), header values
  (ranges of one buffer, `shared_header_values` in `src/server/request.rs`).
- Do not format and then store: `set_header(name, format!(..))` is two allocations. Use
  `SharedStr::from_fmt(format_args!(..))`, a `&str`, or a `SharedStr` kept from start-up.
- `tracing` does not take a `SharedStr` by value: `route = %req.path`, not `route = req.path`.
- Consumers migrate with `scripts/migrate_shared_values.py`; patterns in
  `docs/MIGRATION_17_4_2_SHARED_VALUES.md`.
- Delivered as 17.4.1 to 17.4.5 (one PR each, serial). Only 17.4.2 breaks consumers, and only for
  code that builds a pair from a `String` or reads a `String` field by value. Code that uses
  `get_header` / `get_query_param` / `get_path_param` / `get_cookie`, `set_header`, `with_header`,
  `HandlerRequest::builder` and `SecurityRequest::new` does not change; generated code uses only
  the first group.
- `tests/parse_wire_pin_tests.rs` is the pin for every later step: what a handler is given, over a
  real connection. A step that changes one of its expectations has changed behaviour.
- A `SharedStr` keeps its whole buffer alive: store a value that outlives the request as a
  `String`.
- Measured on the prototype: assemble the head in a buffer that is kept between requests and copy
  it once into the shared one. A fresh `String` per request, then `Arc::from`, allocates the bytes
  twice and fails the bytes gate.
- `brrtrouter_request_vec_spill_total{vec}` counts requests whose headers, cookies, query or path
  parameters did not fit inline.

## Open

> **Open:** claims copy into every `HandlerRequest` (`Option<Value>` in a public API used ~350 times
> by consumers), CORS `after` string joins, `format!` per response header (needs a name/value API in
> the may_minihttp fork) and a connection per proxied request. Details and evidence in the audit
> log. (BFF parse → validate → re-serialise of proxied JSON is gone: the body passes through, see
> [bff-gateway-merge-and-proxy-headers](./bff-gateway-merge-and-proxy-headers.md#proxied-json-passes-through-2026-10-26).)
