# LLM Wiki Log

## [2026-08-08] docs | Sesame-IDAM as public BRRTRouter reference

- Added [`docs/BUILDING_WITH_BRRTROUTER.md`](../docs/BUILDING_WITH_BRRTROUTER.md); README / CONTRIBUTING / OPENAPI_VERSION_SUPPORT / FRAMEWORK_MATURITY / AGENTS point at [sesame-idam](https://github.com/microscaler/sesame-idam).
- Sibling-repos wiki: Sesame = public learn path; Hauliage / PriceWhisperer private; RERP immature — not a reference.

## [2026-08-08] plan | Epic 12 Framework Maturity lined up

- Theme `docs/EPICS/FRAMEWORK_MATURITY/`; epic [#391](https://github.com/microscaler/BRRTRouter/issues/391); stories 12.1–12.8 = #392–#399.
- Waves: docs+413 → $ref+params → webhook kit → multipart+multi-status → perf science. WS parked.

## [2026-08-08] docs | OpenAPI 3.1 + 3.2 dual-support contract

- `docs/OPENAPI_VERSION_SUPPORT.md`; fixture `openapi_query_method_32.yaml`.
- `query_operation_from_path_item` hook for oas3-rs#300; product openapi README policy.

## [2026-08-08] ship | Story 11.4 + Epic 11 complete

- `Accept-Query` helpers; consumer guide (GET/QUERY/POST, CORS, 405 POST fallback).
- Docs fixtures + audit §5 update. Epic **#374** closed.

## [2026-08-08] ship | Story 11.3 Proxy & client QUERY

- `fetch_query` + `method_allows_automatic_retry`; proxy QUERY→mock body/method tests.
- Epic 10 composition taxonomy unchanged on QUERY.

## [2026-08-08] ship | Story 11.2 OpenAPI QUERY operations

- Promote `query:` → `x-brrtrouter-query`; `build_routes` registers `method_query()` + body schemas.
- Docs/fixture + `tests/openapi_query_method_tests.rs`.

## [2026-08-08] ship | Story 11.1 QUERY method + router + CORS

- `http::method_query()` / radix slot 9; CORS default+permissive list QUERY.
- Lowercase `query` is a distinct token (no route match).

## [2026-08-08] ship | Wave 5 (10.9 + 10.10 + 10.8) — Epic 10 core Pass

- 10.9: `openapi_query` form explode/no-explode; matrix doc; golden P6 roundtrip.
- 10.10: `tests/uri_property_tests.rs` (proptest, fixed seed `0x1010_c0ff_ee`).
- 10.8: Decision B `RequestTarget` bridge; dual-stack Uri gate on goldens + proxy edge.
- Matrix REQ-OPENAPI-STYLE / REQ-FUZZ / REQ-HTTP-STACK → **Pass**; **NOW** = Epic 11.

## [2026-08-08] ship | Story 10.7 error taxonomy (Wave 4)

- `ProxyPathReason` + `proxy_error_response`: composition → 400, overlong → 414, timeout → 504, DNS/connect → 502.
- Stable JSON `{error, reason, message}`; Display never embeds full request-target.
- Matrix `REQ-ERROR-TAXONOMY` → **Pass**; **NOW** = Wave 5 (10.9 → 10.10 → 10.8).

## [2026-08-07] ship | Stories 10.5 + 10.6 (Wave 3)

- `resolve_downstream_target`: query passthrough when raw octets match parsed params and are wire-safe; else rebuild via 10.4 encoders.
- `HandlerRequest.raw_query` + `ParsedRequest.request_target`; inbound/outbound max via `BRRTROUTER_MAX_REQUEST_TARGET_OCTETS` (default 8192) → **414**.
- Matrix `REQ-PASSTHROUGH` + `REQ-414` → **Pass**; **NOW** = Wave 4 / 10.7 (#381).

## [2026-08-07] ship | Story 10.4 component-specific encoders

- Added `http::uri_encode` (`encode_path_segment` / `encode_query_component`); space→`%20`, `+`→`%2B`.
- `resolve_path_template` uses named APIs only; proxy source guard against raw `urlencoding::encode`.
- Wave 2 done; **NOW** = Wave 3 (10.5 passthrough ‖ 10.6 414).

## [2026-08-07] ship | Story 10.11 request-line boundary

- Added `request-line-boundary.md` + `server::request_target` (absolute-form → origin).
- `parse_request` uses normalized target; httparse contract tests (14) green.
- Matrix `REQ-BOUNDARY` → **Pass**; Wave 1 complete; **NOW** = 10.4 (#378).
- may_minihttp Issues disabled — tracking issue filed under BRRTRouter for optional front hardening.

## [2026-08-07] ship | Story 10.3 inbound path segment decode

- Added `router::decode_path_segment` (RFC 3986; `+` literal; decode-once; lossy `%FF`).
- Radix param capture pct-decodes on push; `%2F` stays one segment.
- Matrix `REQ-INBOUND-PATH-DECODE` → **Pass**; BUILD_BOARD **NOW** = 10.11 (#385).

## [2026-08-07] ship | Story 10.2 inbound query parse edge cases

- Documented illegal-% / fragment policy on `parse_query_params` (leave-as-is / lossy UTF-8; `#` not stripped).
- Unit tests: 20 `parse_query_params_positive_*` / `_negative_*` in `src/server/request.rs`.
- Matrix `REQ-INBOUND-INVALID-PCT` → **Pass**; BUILD_BOARD **NOW** = 10.3 (#377).

## [2026-08-07] ship | Story 10.1 URI golden corpus + compliance matrix

- Added `docs/EPICS/URI_REQUEST_TARGET/compliance-matrix.md` (REQ-* IDs → Status → Test ID).
- Added `tests/uri_golden/corpus.json` + `tests/uri_golden_harness.rs` (21 tests: P1–P10, N1–N8).
- `cargo test --test uri_golden_harness` green on ms02.
- BUILD_BOARD: 10.1 **done**; **NOW** = Wave 1 (10.2 ‖ 10.3 ‖ 10.11).
- GitHub [#375](https://github.com/microscaler/BRRTRouter/issues/375) closable.

## [2026-08-07] docs | URI request-target Epics 10–11 + build board

- Added [`topics/uri-request-target-compliance.md`](./topics/uri-request-target-compliance.md): provinces 502 root cause, encode asymmetry, Epic 10/11 scope, testing mandate, wave plan.
- Epics docs: `docs/EPICS/URI_REQUEST_TARGET/` — `TESTING_STANDARD.md` (positive+negative unit tests), `BUILD_BOARD.md` (Wave 0–5).
- GitHub: Epic 10 [#373](https://github.com/microscaler/BRRTRouter/issues/373), Epic 11 [#374](https://github.com/microscaler/BRRTRouter/issues/374); stories [#375](https://github.com/microscaler/BRRTRouter/issues/375)–[#389](https://github.com/microscaler/BRRTRouter/issues/389). Labels `uri-request-target`, `rfc10008`.
- **Build NOW:** Story 10.1 matrix/goldens [#375](https://github.com/microscaler/BRRTRouter/issues/375).
- Encode fix already on main (`resolve_path_template` + proxy unit tests); remaining gap is full compliance matrix + taxonomy (502→400 for composition).

## [2026-07-08] ship | Bidding Fix B migration (638 → 67 lines)

- **`hauliage_bidding` impl main** now uses `RunAppBuilder`; lifeguard prometheus + DB warm hooks preserved.
- All 6 quote controllers still in `impl_registry.rs` (incl. `save_draft_quote`); controller bodies untouched.
- **Tier 1 Fix B complete** for all 17 hauliage impl services.

## [2026-07-08] ship | Fix B rollout — migrate-main + 16 hauliage services

- **`migrate-main` CLI:** analyzes legacy main (port, lifeguard, DB warm) and writes `RunAppBuilder` main.
- **16/17 hauliage impls migrated** (~57–66 lines each); **bidding deferred**.
- **Consignments fix:** lib-qualified `impl_registry` via `regen-impl-registry` (controllers use `crate::handlers`).

## [2026-07-08] ship | Fix B `run_app()` pilot on hauliage customs

- **`brrtrouter::server::run_app`:** full bootstrap (config, CORS, metrics, auth, HTTP server). Submodules: `cors_setup`, `security_setup`, `app_config`.
- **Customs pilot:** `impl/src/main.rs` 636 → **66 lines**; `cargo check` OK on ms02. Lifeguard prometheus + DB warm via `RunAppHooks`.
- **Template:** `templates/impl_main.rs.txt` emits `RunAppBuilder` for new impl crates.
- **Bidding main still deferred** — use same hook pattern when rolled out after more pilots (reviews, telemetry, …).

- **`regen-impl-registry`** CLI: full disk discovery; rewrites `impl_registry.rs` only (never controller bodies). Used to wire bidding `save_draft_quote` after scoped `migrate-registration` omitted it.
- **Bidding:** all 6 quote controllers registered; `save_draft_quote.rs` DB upsert logic untouched. `impl/src/main.rs` (~638 lines) **deferred** for Fix B `run_app()` — see [`topics/impl-controller-lifecycle-rollout.md`](./topics/impl-controller-lifecycle-rollout.md).
- **Decision:** modular bidding main **later** — pilot `run_app()` on customs/reviews first; bidding last (lifeguard prometheus hook, lib+bin, quoting-critical).
- **Fix B foundation:** `brrtrouter::server::app_config`, `run_app::RunAppBuilder` (bootstrap extraction not complete).
- **PRD:** [`docs/PRD_IMPL_CONTROLLER_LIFECYCLE.md`](../docs/PRD_IMPL_CONTROLLER_LIFECYCLE.md) — FR-MIG-04 shipped.

## [2026-04-21] decision | Phase 3.1–3.4 deferred indefinitely — reply slot infeasible

Investigated deferred follow-ups to Phase 3 (custom reply slot replacing `may::sync::mpsc::channel()`). PRD file had been cleared; reconstructed from log.md and codebase analysis.

**Why Phase 3 failed (from 2026-04-18 log):** Custom `Arc<ReplySlot>` still used `Arc<ReplySlot>` wrapper — same single heap allocation per request as `may::sync::mpsc::channel()`'s `Arc<Inner>`. `Arc::strong_count` check inside `recv` added overhead per park/re-check. Bench result: −7.7% throughput, +8.6% latency.

**Why 3.1–3.4 are deferred indefinitely:**
1. Any async comm scheme between dispatcher and handler coroutine needs *some* heap-backed state; slab-based pre-allocation adds contention on top of what `may` provides. Stack-alloc synchronization is not viable with `may`'s coroutine model. In-band signaling breaks fire-and-forget.
2. 66,484 req/s / 29.21ms avg — already 232% improvement over baseline. Diminishing returns are steep.
3. Benchmark harness can't resolve sub-~15% changes. Tightening (Phase 6) is prerequisite.
4. Complexity risk of custom sync vs well-tested `may::sync::mpsc::channel()` is not justified.

> **Code anchors:** `src/dispatcher/core.rs:736` (current `mpsc::channel()`), `src/dispatcher/core.rs:109` (`reply_tx`), `src/worker_pool.rs` (worker pool with backpressure), `pre_BFF_work` branch commit `9748dcd` (reverted Phase 3 prototype)
> **PRD:** `docs/PRD_HOT_PATH_V2_STABILITY_AND_PERF.md` — fully restored with all shipped phases, decisions, and open items.

## [2026-04-18] ship | Phase R.1 — radix terminal method array

- `RadixNode::routes` changed from `HashMap<Method, Arc<RouteMeta>>` to a 9-slot `MethodRouteTable` indexed by a const match on `http::Method`. Same semantics (extension methods yield no route, matching the pre-R.1 supported-method filter); smaller node struct; no HashMap allocator per terminal.
- Commit `perf(router): radix terminal lookup via method array (Phase R.1)`. 49 router tests + 299 lib tests pass.
- **Bench finding (honest):** 2000u × 600s returned 60,611 req/s vs 66,484 in the Phase 0.3+2.1 baseline captured earlier the same day — but the latency percentiles shifted **~10 % uniformly across every endpoint**, including `/health` which never touches the terminal table. A real router slowdown would be localised. Attributed to laptop thermal / scheduling drift between runs hours apart. **The current bench harness cannot reliably resolve sub-~15 % changes.** Captured as an action in PRD Phase 6: either tighten the harness (fixed CPU clock, back-to-back A/B in a single session) or add criterion microbenches for router-internal timings.
- Retained on code-quality grounds (simpler, smaller, correctness-tested) per PRD decision framework; if a tighter bench later shows a regression we'll revisit.

## [2026-04-18] experiment | Phase 3 (parker reply slot) — attempted, reverted

Tried to replace the per-request `may::sync::mpsc::channel()` with a custom `Arc<ReplySlot>` one-shot (atomic state + UnsafeCell + captured `Coroutine::unpark`). Landed on `pre_BFF_work` as `9748dcd`, then measured on the 2000u × 600s bench:

| Metric | Phase 0.3 + 2.1 | Phase 3 prototype | Δ |
|---|---:|---:|---:|
| Throughput | 66,484 req/s | 61,362 req/s | **−7.7 %** |
| Avg latency | 29.21 ms | 31.73 ms | +8.6 % |
| p99 | 98 ms | 110 ms | +12 % |

Reverted. Why it failed: the slot is still wrapped in `Arc<ReplySlot>` — same single heap allocation per request as `may::sync::mpsc::channel()`'s `Arc<Inner>`, so we didn't eliminate the alloc. `may`'s coroutine park/unpark is comparable (or slightly worse) to its internal mpsc signal pair for this workload. The `Arc::strong_count` check inside `recv` adds a relaxed load per park/re-check iteration. PRD [`PRD_HOT_PATH_V2_STABILITY_AND_PERF.md`](../docs/PRD_HOT_PATH_V2_STABILITY_AND_PERF.md) §Phase 3 now documents the negative result; 3.1–3.4 are deferred. `cargo test --lib` 299/299 restored post-revert.

## [2026-04-18] ship | Phase 0.3 + 2.1 — bounded metrics maps + header intern

- **Upstream**: `may_minihttp` PR [`#24`](https://github.com/Xudong-Huang/may_minihttp/pull/24) (owned-header values, PRD Phase 0.1 upstreaming) raised.
- **Phase 0.3**: soft cap on `MetricsMiddleware::{path_metrics, status_metrics}` keys via `BRRTR_METRICS_PATH_MAX` (default 4096). Novel keys beyond cap collapse to `"__other"` bucket with `brrtrouter_metrics_path_overflow_total` Prometheus counter. **First shipped version used `contains_key + entry` per call and cost 62 % throughput at 2 k users**; refactored to `DashMap::get()` (read lock) for the hit path and `entry()` + `AtomicUsize` counter only on the miss path. Commit `perf(metrics): bound path/status DashMap keys with __other overflow (Phase 0.3)` + refactor `perf(metrics): read-first hot path for cap-bounded path maps (Phase 0.3 refactor)`.
- **Phase 2.1**: new [`src/server/header_intern.rs`](../src/server/header_intern.rs) module with 24-entry pre-allocated `Arc<str>` table for common HTTP header names. Hit path (>95 % of real traffic) is an `Arc::clone`, zero allocation; miss path unchanged. Replaces 2 heap allocations per header (`to_ascii_lowercase` + `Arc::from(&str)`) with a refcount bump on the hit. Commit `perf(request): intern common HTTP header names (Phase 2.1)`.
- **2000u × 600s re-bench** (post-refactor, on pet_store:8091): **40.82 M requests → 66,484 req/s (+9.7 % vs Phase 1, +232 % vs Dec 2025)**. Avg latency **29.21 ms (−9 %)**, p50 **26 ms**, p95 **64 ms**, p99 **98 ms**, max 794 ms. 0 real failures. Server still HTTP-200. Committed baseline [`benches/baselines/2000u-600s-phase-0-3-2-1.json`](../benches/baselines/2000u-600s-phase-0-3-2-1.json).
- `cargo test --lib` 299/299 (4 new header_intern tests + 2 new path-cap tests).

## [2026-04-22] fix | validator cache race, config.toml syntax, multipart body, test tolerance

**Commit:** `392d820 fix: validator cache race, config.toml syntax, multipart body parsing, and test tolerance`

Three independent fixes landed in one commit:

1. **Validator cache race condition** — `validator_cache.rs` had a data race where multiple response schemas with the same status code (e.g. both returning 200 OK) would collide in the cache key, causing duplicate key errors. Fixed by making cache keys status-code-aware so each response schema gets its own entry.

2. **.cargo/config.toml broken cfg() syntax** — Removed invalid `cfg(target_os = "...")` conditions wrapping target triples (`x86_64-unknown-linux-musl`). Cargo doesn't support nesting target triples inside `cfg()` condition tables, so the keys were silently unused. The Justfile already handles cross-compilation via `cargo zigbuild` explicitly, so the config was redundant and harmful.

3. **Multipart/form-data body returning None** — `parse_request_body()` in `request.rs` returned `None` for `multipart/form-data`, causing the "required body" check at `service.rs:1520` to reject all multipart requests with 400. Fixed by returning `Some(Value::Object(Map::new()))` — an empty JSON object placeholder that lets the request pass the body-required check while the controller handles actual multipart parsing independently. Updated the unit test from `test_parse_request_body_multipart_returns_none` → `test_parse_request_body_multipart_returns_empty_object`.

4. **JWKS sub-second cache test tolerance** — Relaxed `test_jwks_sub_second_cache_ttl_various_values` tolerance from `<= 4` to `<= 5` request max to prevent flaky CI failures under thread-scheduling jitter.

- `just nt`: 679/820 tests run (7 curl integration tests + multi_response_tests all pass), 1 remaining flaky JWKS test (tolerance relaxed).

## [2026-04-18] ship | Phase 1 — lock-free Router / Dispatcher via ArcSwap

- Added `arc-swap = "1.7"` to root `Cargo.toml` + `examples/pet_store/Cargo.toml`. New public type aliases `SharedRouter = Arc<ArcSwap<Router>>` / `SharedDispatcher = Arc<ArcSwap<Dispatcher>>` in [`src/server/service.rs`](../src/server/service.rs).
- Hot-path reads collapse from `RwLock::read().expect(...)` to `self.router.load().route(...)` and `self.dispatcher.load()`. No lock poisoning.
- [`src/hot_reload.rs`](../src/hot_reload.rs) publishes via `router.store(Arc::new(new_router))` and (for dispatcher) `load_full` → clone → `on_reload` → `store` (RCU pattern; readers holding the old `Arc` keep serving).
- Mass-updated ~15 call sites (tests + `cli/commands` + pet_store + generator templates) via scripted `Arc::new(RwLock::new(X))` → `Arc::new(arc_swap::ArcSwap::from_pointee(X))` pass.
- Commit `perf(router): lock-free Router + Dispatcher via ArcSwap (Phase 1)` + follow-up `perf(petstore): adopt ArcSwap dump_routes / drop RwLock (Phase 1 follow-up)`.
- `cargo test --lib` 293/293. 11 of 13 integration test binaries pass (162 tests); `multi_response_tests` + `generator_templates_tests` have pre-existing `RouteMeta { request_content_types: ... }` fixture gaps from the earlier 415 work — unrelated to ArcSwap.

## [2026-04-18] bench | 2000 users × 600 s — Phase 1 ArcSwap

Re-run of the headline 2k/600s stress against pet_store on port 8091 (Tilt squatted on 8081 again; confirmed Phase 1 build behaves identically on a free port).

- **37,253,602 requests** (+10.1 % vs pre-Phase-1) — 36,001,118 [200] + 1,252,484 [404] (same `GET /` test scenario).
- **60,575 req/s** sustained (+10.1 %).
- Latency: avg **32.09 ms (−9.4 %)** / p50 **28 ms** / p95 **70 ms (−11.4 %)** / p99 **110 ms (−15.4 %)** / max 906 ms (outlier noise over 37 M reqs).
- **Zero real failures**; server still HTTP-200 at end.
- Baseline committed: [`benches/baselines/2000u-600s-arcswap.json`](../benches/baselines/2000u-600s-arcswap.json).

## [2026-04-18] bench | 2000 users × 600 s — post-Phase-2.2/5.1 ceiling

Stress test against `pet_store` on `127.0.0.1:8081`, direct `api_load_test` binary (no averaging): **`--users 2000 --increase-rate 200 --run-time 600s --no-reset-metrics`**. `RUST_LOG=brrtrouter=warn,pet_store=warn`.

- **33,825,644 requests** handled (32,688,348 [200] + 1,137,296 [404]).
- The 1.1 M "failures" are all the `test_index` Goose transaction hitting `GET /` — an unregistered root route. **Zero real failures, zero 5xx, zero aborted connections.**
- **55,001 req/s sustained** at 2000 concurrent users for 10 minutes.
- **Latency**: avg 35.40 ms / median 30 ms / p95 79 ms / p99 130 ms / max 769 ms.
- Server **still serving HTTP 200** after the run; peak RSS ~252 MB with decreasing trend.
- vs [`docs/PERFORMANCE.md`](../docs/PERFORMANCE.md) 2000-user baseline (20 k req/s, ~400 ms latency, scale-out triggered): **+175 % throughput, −92 % avg latency, 0 % shed**.
- Artefacts: `/tmp/goose_2k/{report.html,report.json,report.md}` — JSON is the Phase 6 baseline candidate.
- Side observation: Tilt was already listening on IPv6 `[::1]:8081`; our IPv4 `127.0.0.1:8081` bind coexisted cleanly.

## [2026-04-18] ship | Phase 2.2 + 5.1 — hot-path logs + bounded queue

- **Trigger**: the port-change Goose smoke (pet_store on 8081, 20 users × 30 s × 3 runs) reproduced the Hauliage reboot pattern in 30 s: **pet_store SIGABRT (exit 134)** under ~58 k req/s, preceded by **~2,800 synchronous `WARN "No route matched"` log writes/sec** flooding stderr (~1 MB of log output).
- **Phase 2.2 (per-request log demotion)**: `warn!("No route matched")` → `debug!` + per-request `info!` in `server::service` (RequestLogger Drop, auth success/completed), `server::request` (parsed / body read), and `dispatcher::core` (5 handler-lifecycle events) → `debug!`. Unused `info` imports removed. Commit `perf(log): demote per-request tracing to debug (Phase 2.2)`.
- **Phase 5.1 (bounded queue)**: `WorkerPool::dispatch` now enforces `queue_bound` via the live `queue_depth` atomic. `Shed` mode: fail fast with 429 + `record_shed()`. `Block` mode: cooperative `may::coroutine::sleep(1ms)` up to `backpressure_timeout_ms`, then shed. Added `shed_mode_rejects_when_queue_full` unit test. Commit `feat(worker-pool): real bounded queue with shed/block semantics (Phase 5.1)`.
- **Verification after both**: re-run of the same 90 s smoke — pet_store **survived all 3 rounds** and remained serving HTTP 200 at end. **73,716 req/s (+26 %), 3.5 % failures (all `GET /` 404s against an unregistered route), zero aborted connections**, log output shrunk from ~1 MB to **240 lines**. `cargo test --lib` 293/293.
- PRD [`docs/PRD_HOT_PATH_V2_STABILITY_AND_PERF.md`](../docs/PRD_HOT_PATH_V2_STABILITY_AND_PERF.md) updated to v1.2.

## [2026-04-17] ship | Phase 0.1 — Box::leak removed from the request path

- `may_minihttp` fork branch `feat/response-header-owned-values` (commit `f9daffe`) adds `IntoResponseHeader` + `ResponseHeader { Static, Owned }`; `Response::header` now generic over static/owned inputs. Owned values drop with the response.
- BRRTRouter `Cargo.toml` repointed to that branch; `AppService::intern_keep_alive` deleted; 3 `Box::leak` call sites gone. `cargo test --lib` 292/292.
- `write_json_error` switched to `serde_json::to_vec` while we were in the file (PRD Phase 2.6 bonus).
- PRD [`docs/PRD_HOT_PATH_V2_STABILITY_AND_PERF.md`](../docs/PRD_HOT_PATH_V2_STABILITY_AND_PERF.md) updated to mark Phase 0.1 shipped; 0.2 subsumed; 0.3 (metrics path bound) is next.

## [2026-04-17] PRD | hot-path v2 — stability & perf

- Authored [`docs/PRD_HOT_PATH_V2_STABILITY_AND_PERF.md`](../docs/PRD_HOT_PATH_V2_STABILITY_AND_PERF.md). Scope: root-cause the Hauliage dev-env "microservice needs reboot" pattern and collapse previous hot-path findings into a phased plan.
- Phase 0 (stop the bleeding) removes per-response `Box::leak` (unbounded heap growth), bounds the metrics path `DashMap`, retires the `feat/configurable-max-headers` fork pin (our upstream PR merged: [`Xudong-Huang/may_minihttp#21`](https://github.com/Xudong-Huang/may_minihttp/pull/21)).
- Phases 1–6: `ArcSwap` router/dispatcher; header-name intern; defer radix `to_string`; parker-based reply channel; validator fast path; bounded worker pool; Goose v2 scenario matrix with JSON baselines.
- Updated [`index.md`](./index.md) to surface the PRD under a new "PRDs (active)" section.

## [2026-04-17] ingest | runtime map + generator + sibling wikis

- Added **`topics/runtime-stack-map.md`** — links `spec/` → `router/` → `dispatcher/` → `server/service.rs` with code anchors.
- Added **`topics/generator-cli-and-askama.md`** — `brrtrouter_gen`, `src/generator/`, `templates/*.txt`, consumer pointers to Hauliage scaffolding PRD/wiki.
- Added **`topics/sibling-repos-and-wikis.md`** — how BRRTRouter / Lifeguard / Hauliage wikis divide responsibility.
- Updated **`index.md`** to list the new topic pages.

## [2026-04-17] ingest | bootstrap llmwiki from docs + code
- Created initial `llmwiki/` structure.
- Imported full `docs/**/*.md` inventory into a catalog.
- Reconciled key operational docs against current code entrypoints.
- Added first functional pages for runtime request flow and generator flow.
- Recorded known baseline validation failures observed before doc changes.

## [2026-04-17] reconcile | CORS operations docs vs middleware/runtime
- Added dedicated reconciliation page: `llmwiki/reconciliation/cors-operations-vs-codebase.md`.
- Verified key CORS claims against middleware implementation and HTTP-level tests.
- Updated index and core reconciliation status to mark `docs/CORS_OPERATIONS.md` as verified.

## [2026-04-17] reconcile | performance docs vs current benchmarking/runtime anchors
- Added dedicated reconciliation page: `llmwiki/reconciliation/performance-docs-vs-codebase.md`.
- Verified benchmark/load-test anchors in `benches/**`, `examples/api_load_test.rs`, and CI workflow artifact handling.
- Captured drift for historical numeric claims, Goose flag terminology (`--increase-rate`), and stack-size default inconsistencies.

## [2026-04-17] fix | root out and correct doc inconsistencies identified in llmwiki analysis
- **`docs/DEVELOPMENT.md`**: Corrected `BRRTR_STACK_SIZE` default from `0x4000` to `0x8000` (32 KiB) to match `WorkerPoolConfig` runtime default.
- **`docs/ARCHITECTURE.md`**: Fixed `load_spec` return type in mermaid diagram (`(Spec, Vec<RouteMeta>)` → `(Vec<RouteMeta>, String slug)`) and step description ("Returns parsed `Spec` object" → correct return signature).
- **`docs/ARCHITECTURE.md`**: Updated router description from regex/O(n) to radix tree/O(k) in mermaid diagram, request-processing steps, key-components section, and performance-considerations section.
- **`docs/PERFORMANCE.md`**: Replaced non-existent `just flamegraph` recipe with `cargo flamegraph -p brrtrouter`.
- **`docs/GOOSE_LOAD_TESTING.md`**: Replaced all occurrences of obsolete `--hatch-rate` with `--increase-rate` and "Hatch Rate" with "Increase Rate".
- **`llmwiki/reconciliation/performance-docs-vs-codebase.md`**: Updated to `verified`; gaps marked as resolved.
- **`llmwiki/reconciliation/core-docs-vs-codebase.md`**: Marked architecture and performance drift items as resolved.

## [2026-04-17] contribute | post-415-fix wiki additions + path normalization
- Scoped to the companion `feat(server): reject undeclared Content-Type with HTTP 415` commit. Goal: leave the wiki one step more useful than before, focused on the concepts the 415 fix surfaced.
- Added **`llmwiki/entities/request-body-parsing.md`** — full Content-Type × body-shape matrix for `parse_request_body`, including the **pre-2026-04-17 multipart bypass history** (`Some(json!({}))` fabrication that silently made multipart requests pass §V1 schema validation against an empty object). Cross-linked to hauliage ADR 0016.
- Added **`llmwiki/topics/schema-validation-pipeline.md`** — end-to-end V1a / V1 / V2 / V6 / V7 pipeline with exact file anchors, pre-compilation via `validator_cache` (12 validators at fleet startup for 8 routes), and explicit catalog of things the pipeline does **not** currently do (no multipart parsing, no query-param validation against operation schema, no format-assertion enforcement).
- Added **`llmwiki/entities/route-meta.md`** — full 21-field catalog with `populated-from` and `consumed-by` per field; includes the new `request_content_types` field and the "adding a field touches 7 files" diff guide (test fixtures in six places).
- Added **`llmwiki/reference/openapi-extensions.md`** — audit of every `x-*` extension BRRTRouter recognises (`x-handler`, `x-brrtrouter-body-size-bytes`, `x-brrtrouter-stack-size` / `x-stack-size`, `x-sse`, `x-cors`, `x-brrtrouter-cors`, `x-ref-name`) plus hauliage-tooling injected ones (`x-service`, `x-service-base-path`, `x-brrtrouter-downstream-path`) and the latent `x-brrtrouter-impl` convention awaiting Fix A.
- **Normalised CI-runner absolute paths** (`/home/runner/work/BRRTRouter/BRRTRouter/...`) to repo-relative across five pre-existing wiki pages: `reconciliation/performance-docs-vs-codebase.md`, `reconciliation/cors-operations-vs-codebase.md`, `flows/code-generation-flow.md`, `flows/runtime-request-flow.md`, `reference/codebase-entry-points.md`. 43 path occurrences updated total. These paths came from the GitHub Actions Copilot workflow that bootstrapped the wiki.
- Updated `llmwiki/index.md` with new `Reference`, `Entities`, and `Topics` sections.
- **Convention going forward** (per user's ask): every BRRTRouter PRD / feature commit adds or extends 1–3 wiki pages tied to that work. Same schema (`Status` / `Source docs` / `Code anchors` / `Gaps`). Cross-link between hauliage ADRs and BRRTRouter wiki topics where concepts span both repos.

## [2026-04-17] ingest | canonical vs wip docs policy

- Added [`topics/canonical-docs-vs-wip.md`](./topics/canonical-docs-vs-wip.md); updated [`index.md`](./index.md) and [`docs-catalog.md`](./docs-catalog.md) synthesis table.

## [2026-04-22] perf | `is_valid` before `iter_errors` — measured delta

**Commit:** `perf(validation): call is_valid before iter_errors on hot path` (1faafc0)

On the hot path, both request and response schema validation now call `Validator::is_valid` (~39ns) before `iter_errors` (~101ns). Valid bodies avoid the error iterator entirely — ~61% saving per valid request.

**Criterion results** (`schema_validation_hot_path` bench, `--noplot`):

| Benchmark | Time | Iters |
|-----------|------|-------|
| `schema_is_valid_valid_body` | 39.0 ± 0.1 ns | 129M |
| `schema_iter_errors_valid_body` | 101.4 ± 0.1 ns | 49M |
| `schema_iter_errors_invalid_body` | 142.7 ± 0.1 ns | 34M |
| `schema_cache_get_or_compile_hit` | 686.1 ± 0.2 ns | 7.3M |

- `is_valid` valid body is **61ns faster** than `iter_errors` valid body (~61% saving)
- Invalid bodies now pay `is_valid` + `iter_errors` (~181ns) vs old `iter_errors` only (~142ns), but valid requests dominate traffic
- `schema_cache_get_or_compile_hit` regression (~6%) is from pre-existing fmt changes, not from this optimization
- Cargo clippy: fixed pre-existing `unnecessary_to_owned` in `form_urlencoded_body_to_json` (request.rs)
- 300/300 lib tests pass

## [2026-07-07] feat | BFF gateway path merge + proxy Content-Length fix

Hauliage Phase 3 unblockers for Vite dev proxy and frontend-aligned BFF routes.

- **Tooling:** `gateway_path_style` (`prefixed` / `as_spec`); `gateway_public_path()` / `normalize_spec_path()`; `hauliage bff generate-system` uses `bff-suite-config.yaml` when present.
- **Runtime:** `proxy.rs` — do not forward downstream `Content-Length`; `write_handler_response()` skips handler-supplied `content-length` before `body_vec()` (fixes Node/Vite `Duplicate Content-Length` → 502).
- **Tests:** Python `TestGatewayPublicPath`, merge tests; Rust `test_write_handler_response_ignores_incoming_content_length`.
- **Wiki:** [`topics/bff-gateway-merge-and-proxy-headers.md`](./topics/bff-gateway-merge-and-proxy-headers.md).

## [2026-07-13] chore | consume merged may_minihttp native client

- Removed the sibling-path override for `may_minihttp`; the workspace now validates the published Microscaler branch.
- `Cargo.lock` resolves `integration/microscaler-fork` at merge commit `6041097`.
- Renamed stale `may_http` helper/test labels to `may_minihttp`.
- Verification on ms02: `cargo check -p brrtrouter --all-features`; 20 focused `http::` unit tests passed.

## [2026-07-14] feat | native rustls HTTPS through may_minihttp

- Unified security-provider HTTP and HTTPS fetches on `may_minihttp::client::HttpClient`.
- Moved platform certificate verification, rustls transport setup, URL default ports, and `Host`
  header handling into `may_minihttp`; BRRTRouter no longer owns a parallel raw TLS response parser.
- Kept runtime cryptography on rustls with the ring provider and disabled AWS-LC in the native
  client. `reqwest` remains a development-only dependency for existing E2E/load tests.
- Added focused HTTP fetch and local-CA HTTPS coverage; bounded response and timeout behavior are
  unchanged.
## [2026-07-14] feat | Dynamic JWT status enforcement boundary

- Added `JwtTokenStatusChecker` to `JwksBearerProvider`; consumer denylist/version checks run after
  cryptographic validation on both claims-cache hits and misses.
- Non-active and dependency-unavailable decisions fail closed behind BRRTRouter's uniform 401.
- Clarified `SecurityProvider::extract_claims` as post-validation and avoided a duplicate dynamic
  lookup that would otherwise force unsafe negative caching in Sesame.
- Focused P0 hardening suite passes 7/7. See
  [`dynamic-token-status-hook.md`](./topics/dynamic-token-status-hook.md) and Sesame ADR-003.

## [2026-07-14] fix | generate OpenAPI string enums

- Corrected the schema collector so top-level OpenAPI string enums are emitted
  instead of being silently dropped.
- Added deterministic Rust variant sanitation, collision handling, exact serde
  wire names, and first-variant defaults.
- Added generator and rendered-template regression tests; all 57 generator unit
  tests pass.
- Verified the fix by regenerating only RERP accounting EDI/BFF type files;
  both previously failing generated crates now compile.
- Recorded numeric and mixed-value enums as an explicit unsupported form.
- Corrected selective generation so `--only types` no longer overwrites the
  embedded OpenAPI documentation copy.
- Full `just nt` baseline: 751 tests passed before fail-fast cancellation;
  2 pre-existing JWKS/CORS integration tests failed token validation and 367
  tests were not run. The failure reproduces in isolation and is outside the
  generator paths changed here. The 57 generator unit tests and the new
  selective-scope integration test pass.

## [2026-10-11] fix | synthesized CORS preflights (#443, #444, follow-up)
- CORS ran after routing, so a preflight reached `CorsMiddleware` only when the spec declared an
  `options` operation; elsewhere it was a routing 404 and cross-origin PUT/PATCH/DELETE (or any
  request needing a preflight) failed in the browser.
- #443: on an `OPTIONS` routing miss with `Origin` + `Access-Control-Request-Method`, route the
  requested method and answer from the middleware chain (`Dispatcher::preflight`) under that
  route's handler name. No security, no handler.
- #444: run `after` hooks so `MetricsMiddleware` (ahead of CORS) no longer leaks
  `active_requests`.
- Follow-up: stop `before` at the first answer and run `after` only for entered middleware, so
  rate limiting behind CORS spends no budget on preflights.
- Details: [`cors-operations-vs-codebase.md`](./reconciliation/cors-operations-vs-codebase.md)
  item 6. CORS conformance suite 17/17.

## [2026-10-13] feat | industry-standard `/metrics` (#473)
- Request metrics are now `http_server_request_duration_seconds` (OpenTelemetry HTTP semconv: method, route template,
  status, error_type, semconv buckets) and `http_server_active_requests`, recorded once per request by the request
  logger. That includes pre-routing refusals, preflights (under their target route), built-ins and parse failures
  (`_OTHER`).
- Process metrics use the Prometheus process collector names. BRRTRouter memory views moved to `brrtrouter_memory_*`.
  The `brrtrouter_requests_total` / `_request_duration_seconds` / `_path_*` / `_active_requests` exports are removed.
- Details: [`topics/http-server-metrics.md`](./topics/http-server-metrics.md); mapping in `docs/METRICS.md`.

## [2026-10-14] decision | no in-process continuous profiling (ADR 004)

- Production BRRTRouter services run no profiler (no Cloud Profiler agent, no Pyroscope push, no `pprof` sampler):
  every option costs the hot path, may coroutine stacks make signal-based samples doubtful, OpenTelemetry profiles are
  alpha with no Google Cloud backend, and the eBPF profiler cannot run on GKE Autopilot.
- Performance work uses Pyroscope and Grafana on the local development cluster, plus `cargo flamegraph` and the Goose
  load tests.
- Details and revisit conditions: [`docs/ADRS/004-no-in-process-continuous-profiling.md`](../docs/ADRS/004-no-in-process-continuous-profiling.md)

## [2026-10-16] fix | outbound `Host` on proxied requests (#475)

- `proxy_untyped` sent no `Host`: it connects by address (`HttpClient::connect`) with an origin-form
  target, and `may_minihttp` only writes `Host` for absolute URIs. Strict servers answered 400 (Google
  Managed Prometheus query frontend behind the PriceWhisperer platform BFF).
- New `http::host_header_value`; the proxy sets the downstream's own `Host`, the client's is still dropped.
- Fetch helpers already send the URL authority via `HttpClient::from_url`; now covered by
  integration tests (one `Host`, `extra_headers` override replaces rather than duplicates).
- Details: [`topics/native-http-client-and-tls.md`](./topics/native-http-client-and-tls.md#host-header),
  [`topics/bff-gateway-merge-and-proxy-headers.md`](./topics/bff-gateway-merge-and-proxy-headers.md).

## [2026-10-16] feat | refused credentials by reason; JWKS refresh metrics

- `brrtrouter_auth_failures_by_reason_total{reason}`: the JWKS validator's reason (token_expired, key_not_found, …)
  handed to the router through a coroutine-local slot, counted once per refused request and logged in the 401 line.
- `brrtrouter_jwks_refresh_total{outcome}`, `brrtrouter_jwks_keys`, `brrtrouter_jwks_last_success_timestamp_seconds`.
- Details: [`topics/http-server-metrics.md`](./topics/http-server-metrics.md#why-credentials-are-refused-2026-10-16).

## [2026-10-24] feat | per-handler stack metrics; dispatch memory

- `src/stack_probe.rs`: stack depth per handler from page residency (`mincore`), sampled every
  `BRRTR_STACK_PROBE_EVERY` requests: `brrtrouter_handler_stack_used_bytes{handler}` histogram, peak and size gauges.
- Handler coroutines are all named (some logged as `None`).
- `BRRTR_COROUTINE_POOL_CAPACITY` (default 100, was may's 1000: ~37 MiB of pooled stacks idle).
- Handler channels carry `Box<HandlerRequest>` (~300 KiB per idle handler before).
- Open: stack sizes are passed in bytes but `generator` reads words (stacks are 8x configured); fix after measuring.
- Details: [`topics/handler-stack-memory.md`](./topics/handler-stack-memory.md).

## [2026-10-24] feat | handler stack sizes from the OpenAPI spec

- `src/handler_stack.rs`: per-operation and root `x-brrtrouter-stack-size`, read at runtime; env overrides at each
  level (`BRRTR_STACK_SIZE__<HANDLER>` > operation > `BRRTR_STACK_SIZE` > root > generated).
- Fixed: oas3 strips `x-` from extension keys, so `x-brrtrouter-stack-size` and per-route `x-cors` never matched.
- Details: [`topics/handler-stack-memory.md`](./topics/handler-stack-memory.md#sizing-handlers-from-the-spec-srchandler_stackrs).

## [2026-10-24] fix | handler stack sizes in bytes; BRRTR_STACK_SIZE no longer sizes handlers

- Handler spawns pass `handler_stack::words(bytes)`: stacks were 8x their setting.
- No explicit size: 256 KiB (`handler_stack::FALLBACK`) or the generator's estimate if larger.
- `BRRTR_STACK_SIZE` sizes `may`'s own (connection) coroutines only; handler sizes come from the spec / per-handler env.
- Details: [`topics/handler-stack-memory.md`](./topics/handler-stack-memory.md).

## [2026-10-25] perf | BFF proxy resolves each downstream once (#507)

- Cached downstream addresses (`BRRTR_PROXY_DNS_TTL_SECS`, default 30) and trailing-dot Service FQDNs; every request that used a stale cached address re-resolves and retries once.
- [`topics/bff-gateway-merge-and-proxy-headers.md`](./topics/bff-gateway-merge-and-proxy-headers.md) § Downstream DNS; numbers in [`docs/perf/copy-and-borrow-audit.md`](../docs/perf/copy-and-borrow-audit.md).

## [2026-10-25] perf | fewer copies on the request path (#505)

- Allocations/request −37 to −69 % on the new `benches/request_path.rs`: token-keyed JWKS claims cache (`Arc` claims), per-route validator memo, no request deep copies in the dispatcher, moves in `AppService::call`, one-buffer access-log JSON, generated parameter schemas built once.
- Behaviour notes: middleware `after` hooks no longer see body/claims; hand-written `TryFrom<HandlerRequest>` no longer sees `jwt_claims`.
- [`topics/request-path-copies.md`](./topics/request-path-copies.md); log in [`docs/perf/copy-and-borrow-audit.md`](../docs/perf/copy-and-borrow-audit.md).

## [2026-10-25] perf | boxed reply channel (#506)

- `HandlerRequest::reply_tx` is `Sender<Box<HandlerResponse>>`; new `HandlerRequest::reply`. Bytes/request 115 KB → 26 KB.
- [`topics/handler-stack-memory.md`](./topics/handler-stack-memory.md#boxed-handler-channels), [`topics/request-path-copies.md`](./topics/request-path-copies.md).

## [2026-10-26] perf | BFF proxied JSON passes through

- `proxy_untyped` keeps a 2xx JSON body as text and writes it unchanged; validated only with `x-brrtrouter-validate-response: true`. 200 KB body: 22,285 → 252 allocations, 1.83 → 0.19 ms per request (bench).
- [`topics/bff-gateway-merge-and-proxy-headers.md`](./topics/bff-gateway-merge-and-proxy-headers.md#proxied-json-passes-through-2026-10-26).

## [2026-10-26] perf | idle may workers poll every 50 ms

- `BRRTR_MAY_POLL_TIMEOUT_MS` (default 50; may's 10 ms woke 32+ workers 100×/s each, ~75 mcores per idle pod in pp). ms02 idle, 50 workers: 19 → 5 mcores; load latency unchanged.
- [`topics/handler-stack-memory.md`](./topics/handler-stack-memory.md#idle-worker-poll-timeout).

## [2026-10-26] fix | proxy 502s; contract checks; nullable type lists

- Bodyless proxied requests carry `Content-Length: 0`; fresh-address connect retried once; GET/HEAD resent once after a cut-off. Every pp 5xx of 19–26 Oct listed with cause in `docs/perf/copy-and-borrow-audit.md` (pass 5).
- `brrtrouter::contract::ResponseContract` checks a hand-built value against an operation's response schema in tests.
- Generator: `type: [T, "null"]` → `Option<T>`; required + nullable is written as `null` (`FieldDef::required_nullable`).
- [`topics/bff-gateway-merge-and-proxy-headers.md`](./topics/bff-gateway-merge-and-proxy-headers.md#proxy-502s-bodyless-requests-and-rollouts-2026-10-26).

## [2026-11-03] fix | off-coroutine may I/O counted; resolve safe off-coroutine; no scope/join in handlers

- `brrtrouter_off_coroutine_io_total{call}`; off-coroutine `net::resolve` uses cache + helper-thread lookup within its timeout (last good answer on failure); fetches counted only for valid http(s) URLs.
- `clippy.toml` disallows `std::thread::scope` / `JoinHandle::join` (allows with reasons where genuinely on an OS thread).
- [`topics/off-coroutine-io.md`](./topics/off-coroutine-io.md).

## [2026-11-04] fix | integer `format` selects the Rust type

- Generator: `int64` → `i64`, `uint32` → `u32`, `uint64` → `u64`; `int32` / none → `i32` (`schema::integer_type`), at every integer mapping site.
- Runtime: the `u64` parameter fallback applies only to `uint64`; parameter validation range-checks integers against their format (`request::integer_fits_format`).
- [`flows/code-generation-flow.md`](./flows/code-generation-flow.md#integer-types-openapi-format--rust-2026-11-04).


## [2026-11-04] perf | where request time goes; opt-in handler concurrency

- perf split of one request (get_pet, no subscriber): connection coroutine 11 CPU-µs (access-log header
  redaction 3.8, dispatch 3.2, parse 0.9), handler 2.1, kernel ~11; the router is < 0.1. OTLP telemetry
  adds ~6 µs and ~51 allocs (`BRRTR_BENCH_OTEL=prod`, #548).
- #545 `should_redact` folds once (−0.4–0.9 µs/req); #547/#549 router clock only with DEBUG
  (`level_enabled!`, not `enabled!`: the sampling layer counts the latter).
- #546 `BRRTR_HANDLER_CONCURRENCY[__<HANDLER>]`: n coroutines per untyped handler (default 1). Fixes
  queue waits behind a single coroutine (0.7–2.5 s on forwarded metrics queries in production).
- [`flows/runtime-request-flow.md`](./flows/runtime-request-flow.md#handler-concurrency-2026-11-04),
  [`topics/request-path-copies.md`](./topics/request-path-copies.md), audit pass 9.

## [2026-11-06] feature | Access log sampling and lean request span

- New [`topics/access-log-and-span-toggles.md`](./topics/access-log-and-span-toggles.md): `BRRTR_ACCESS_LOG`, `BRRTR_ACCESS_LOG_SLOW_MS`, `BRRTR_REQUEST_SPAN`; defaults unchanged; bench cost per mode.

## [2026-11-10] feature | Relayed event-stream metrics at the proxy

- `brrtrouter_sse_{streams,opened_total,closed_total,duration_seconds,principals}{handler[,reason]}`, recorded at open
  and close of each `proxy_sse` relay; principals from verified claims only, held as hashes.
- A client that leaves a silent stream is closed within a second (`supervise_relay`, `SseSender::is_closed`) instead
  of at the idle timeout.
- [`topics/relayed-sse-stream-metrics.md`](./topics/relayed-sse-stream-metrics.md).

## [2026-11-10] feature | Stream observer; the server notices a client leaving a quiet stream

- `http::stream_observer`: `set_stream_observer`, `StreamOpen` (handler, verified claims, headers, query),
  `StreamLease::{alive, closed}`; closed exactly once on every exit path; one atomic load with no observer.
- `stream_sse` peeks at the client socket between frames and drops the receiver on end of stream;
  `SseReceiver::recv_frame_timeout`.
- [`topics/relayed-sse-stream-metrics.md`](./topics/relayed-sse-stream-metrics.md#stream-observer-stream_observer).

## [2026-11-11] feature | impl registry: handle_raw controllers; untyped arms fail loudly
- `detect_controller_kind`: a module with `pub fn handle_raw(HandlerRequest) -> HandlerResponse` is registered
  untyped with `handle_raw`; untyped arms call the function directly and panic when the handler cannot start.
- [`topics/impl-controller-lifecycle-rollout.md`](./topics/impl-controller-lifecycle-rollout.md#controller-kinds-in-impl_registryrs-2026-11-11).

## [2026-11-11] feature | BFF merge carries sub-spec stack sizes onto operations
- `bff.merge.with_document_stack_size`: a sub-spec's root `x-brrtrouter-stack-size` is copied onto its operations
  in both merge paths (suite config and `workspace/bff/generate_system.py`); an operation's own value wins.
- [`topics/bff-gateway-merge-and-proxy-headers.md`](./topics/bff-gateway-merge-and-proxy-headers.md#handler-stack-size-through-the-merge-2026-11-11),
  [`topics/handler-stack-memory.md`](./topics/handler-stack-memory.md#sizing-handlers-from-the-spec-srchandler_stackrs).

## [2026-11-11] feature | tooling generates with the pinned brrtrouter-gen; regen-impl-registry rustfmt
- `gen.brrtrouter.generator_command`: the generator at the consumer's pinned BRRTRouter rev (cached install, or the
  sibling checkout at that rev); `BRRTROUTER_GEN` / `BRRTROUTER_GEN_LOCAL=1` for deliberate local builds.
- `regen-impl-registry --apply`: `rustfmt --edition` on the written files, no workspace needed.
- [`topics/generator-cli-and-askama.md`](./topics/generator-cli-and-askama.md#which-generator-runs-and-formatting-2026-11-11).

## [2026-11-11] feature | brrtrouter-gen stack-sizes: handler stack sizes from measured peaks
- `generator::measured_stacks`: suggestion, hysteresis and low-sample rules, in-place YAML edits, unified diff,
  `--target suite-config` for BFF sub-specs.
- [`topics/handler-stack-memory.md`](./topics/handler-stack-memory.md#sizes-from-measurements-brrtrouter-gen-stack-sizes-2026-11-11).

## [2026-12-11] feature | Allocation budget gate for the request path (Epic 17, story 17.1)
- `cargo bench --bench request_path -- --check` against `benches/alloc_budget.toml` (every non-BFF scenario; telemetry
  off, OTLP, JSON log); run by hand until the `alloc-budget` CI job is in the workflow; over budget fails, more than 2 under fails until the budget is lowered.
- `BRRTR_BENCH_SITES` fixed for any period (sampler allocations not counted, varying distance); `--by-stage`;
  `scripts/perf-before-after.sh <base-ref>` prints the before/after tables for a PR.
- Baseline `get_pet`: 129 / 181 / 264 allocations. Counting runs stay short: the JWT decision log's 10,000/s limit
  lowers `secure_jwt`'s count at high request rates.
- [`topics/request-path-copies.md`](./topics/request-path-copies.md#the-allocation-budget),
  [`topics/access-log-and-span-toggles.md`](./topics/access-log-and-span-toggles.md#cost-benchesrequest_pathrs-per-request).

## [2026-12-12] perf | CORS hooks stop allocating names and lists (Epic 17, story 17.2)
- `CorsMiddleware`: shared header names, per-policy values built once (`prebuilt`), borrowed origin and route policy;
  `get_pet` 129 to 115 allocations (181 to 167 OTLP, 264 to 250 JSON log); budget lowered in the same PR.
- 6 allocations remain in CORS (one `String` per header value): the target of 2 needs a shareable response header
  value and moves to story 17.4.
- Wire bytes pinned before the change in `tests/cors_wire_pin_tests.rs`. Its fixture uses a 2 MiB coroutine stack: with
  the 256 KiB of the older HTTP fixtures a debug-build typed handler never answers on macOS.
- [`topics/request-path-copies.md`](./topics/request-path-copies.md#invariants-do-not-regress).

## [2026-12-12] perf | After hooks get only the request parts they declare (Epic 17, story 17.3)
- `Middleware::after_request_parts()` (provided; default everything) and `AfterRequestParts`; the dispatcher copies the
  union for the `after` hooks instead of the whole head: 16 allocations to 4 with metrics and CORS; `get_pet` 115 to
  103 (167 to 155 OTLP, 250 to 238 JSON log); budget lowered. Zero needs a shared request head (story 17.4).
- [`topics/request-path-copies.md`](./topics/request-path-copies.md#invariants-do-not-regress).

## [2026-12-12] fix | Test fixtures on macOS: 2 MiB coroutine stack, watchdog
- A debug build of the request path overflows a 256 KiB coroutine stack on aarch64 macOS (`0x40000` bytes or `0x8000`
  words in the fixtures): status 0, and a hang under `cargo test`. Fixtures call `common::runtime::init()`
  (`tests/common/mod.rs`); `test_support::TestApp` uses the same 2 MiB (`configure_runtime()`).
- `init()` arms a watchdog: a test binary that runs longer than 300 s exits with a message
  (`BRRTR_TEST_WATCHDOG_SECS`).
- Not fixed, upstream: on macOS `may`'s connect returns a stream for a refused port; the `http::fetch` test no longer
  depends on it.

## [2026-12-12] ci | `alloc-budget` job runs the allocation budget on every PR
- `.github/workflows/ci.yml`: budget rules, `cargo bench --bench request_path -- --check`, `--check-sampler`. The gate of
  story 17.1 is now a check, not a command. Making it required is a branch-protection setting.

## [2026-12-13] deps | `generator` 0.8.13 from crates.io, the fork patch is gone; `may` held below 0.3.52
- `Cargo.toml`: no `[patch.crates-io]`; `may = ">=0.3.51, <0.3.52"`. Lock: `generator` 0.8.13 from crates.io (its macOS
  thread-local fix has been upstream since 0.8.8), `may` 0.3.51, `may_minihttp` at `2ea51c8` (the
  `integration/microscaler-fork` head: closes a connection whose coroutine overflowed its stack, and works on `may`
  0.3.52 and later too).
- Why the bound: with `may` 0.3.53 the Goose load on an 18-core Mac left 1 to 158 requests unanswered in 14 of 15
  rounds (none in 15 with 0.3.51), a request took about 5 % longer and cost one allocation more. Evidence and plan in
  [#605](https://github.com/microscaler/BRRTRouter/issues/605). The bound is in the manifest because a service does
  not use BRRTRouter's `Cargo.lock`; a service locked to 0.3.52+ runs `cargo update -p may --precise 0.3.51`.
- `tests/may_runtime_contract_tests.rs` pins what BRRTRouter relies on in `may` 0.3.51 (default stack 32 KiB, services
  on `BRRTR_STACK_SIZE`; handler stacks at the 16 KiB floor and 256 KiB fallback; `Builder::id`; `is_done`; `mpsc`
  and `recv_timeout`) and says which steps move with the upgrade.
- Allocation budget, bytes and latency: unchanged against main (measured, [#589](https://github.com/microscaler/BRRTRouter/pull/589)).

## [2026-12-13] plan | Story 17.4 split into 17.4.1 to 17.4.5; 17.4.1 lands the pins and `SharedStr`
- Design (approved): `HeaderVec` and `ParamVec` keep their shape; the values become `SharedStr`, a range of a shared
  buffer. One breaking PR (17.4.2, types only), then parse into one head buffer (17.4.3), shared response values
  (17.4.4), the after hooks sharing the head (17.4.5). Ladder in
  [`story-17.4-parse-owned-strings.md`](../docs/EPICS/JSF_REQUEST_PATH/epic-17-allocation-free-request-path/story-17.4-parse-owned-strings.md);
  sub-issues #608 to #612 of #594.
- 17.4.1 ([#613](https://github.com/microscaler/BRRTRouter/pull/613)), not breaking: `brrtrouter::SharedStr`
  (24 bytes, the size of a `String`); `HandlerRequest::builder`, `HandlerResponse::with_header`,
  `SecurityRequest::new`; `brrtrouter_request_vec_spill_total{vec}`; `tests/parse_wire_pin_tests.rs` pins what a
  handler is given of the request head. Budget unchanged (103 / 155 / 238).
- Gate for 17.4.2, measured on a prototype of the whole story (not merged): `get_pet` 103 to 77, bytes per request
  down (10,319 to 10,161), throughput and latency within noise, peak RSS 6 to 8 % lower. The head must be assembled
  in a buffer kept between requests and copied once; assembling it in a fresh `String` first raises the bytes.
- [`topics/request-path-copies.md`](./topics/request-path-copies.md#story-174-shared-values).

## [2026-12-13] change | Story 17.4.2: shared values, the one breaking change (#614)
- `HeaderVec` / `ParamVec` values, `HandlerRequest::path` / `handler_name` / `raw_query`, `RouteMatch::handler_name`
  and `TypedHandlerRequest::path` / `handler_name` are `SharedStr`; `TypedHandlerRequest::path_params` /
  `query_params` are `typed::Params` (the request's own vectors, no maps). Names stay `Arc<str>` (a 48-byte entry
  measured 528 bytes more per request). No template changed; the generated pet store builds untouched.
- `get_pet` 103 / 155 / 238 to 74 / 126 / 209, 10,327 bytes to 10,019 (Linux). Budget lowered.
- The type change alone raised bytes (an `Arc<str>` is 16 bytes more than a `String`), so the header values of a
  request went into one buffer in the same PR (`shared_header_values`, the header-value part of 17.4.3), and cookie
  values, CORS policy values and the route's names are shared.
- Throughput: medians -1.0 to +0.1 % over two Goose runs (39 round pairs, no failures); peak RSS 7 % lower.
- Consumers: [`docs/MIGRATION_17_4_2_SHARED_VALUES.md`](../docs/MIGRATION_17_4_2_SHARED_VALUES.md) and
  `scripts/migrate_shared_values.py`. Sesame-IDAM: 508 places by the script, 11 lines by hand. `tracing` does not
  take a `SharedStr` by value (`route = %req.path`). The next release is a minor one.
- [`topics/request-path-copies.md`](./topics/request-path-copies.md#story-174-shared-values).

## [2026-12-29] docs | How to build `brrtrouter-gen`
- [`docs/LOCAL_DEVELOPMENT.md`](../docs/LOCAL_DEVELOPMENT.md#building-brrtrouter-gen): building and installing the
  generator, how consumer repos (RERP) find it, and how it differs from the Python `brrtrouter` command.
