use super::request::{parse_request, ParsedRequest};
use super::response::{
    response_status_allows_body, write_handler_response, write_handler_response_with_body_policy,
    write_json_error,
};
use crate::dispatcher::Dispatcher;
use crate::ids::RequestId;
use crate::middleware::MetricsMiddleware;
use crate::router::Router;
use crate::sanitize::default_sanitizer;
use crate::security::{SecurityProvider, SecurityRequest};
use crate::shared_str::SharedStr;
use crate::spec::SecurityScheme;
use crate::static_files::StaticFiles;
use crate::validator_cache::ValidatorCache;
use arc_swap::ArcSwap;
use http::Method;
use may_minihttp::{HttpService, Request, Response};
use serde_json::json;
use std::collections::HashMap;
use std::fmt::Write;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// Shared, lock-free-read router (PRD Phase 1).
///
/// Previously `Arc<RwLock<Router>>` — every request paid one atomic + potential
/// writer-queue latency for `read()`. With `ArcSwap`, a reader's hot path is a
/// single atomic load (no queuing), and hot-reload becomes a pointer-swap via
/// [`ArcSwap::store`].
pub type SharedRouter = Arc<ArcSwap<Router>>;

/// Shared, lock-free-read dispatcher (PRD Phase 1).
///
/// Same rationale as [`SharedRouter`]. Dispatcher state changes (handler
/// registration, hot-reload) should clone the inner `Dispatcher`, mutate the
/// clone, and `store` it — `Dispatcher: Clone`.
pub type SharedDispatcher = Arc<ArcSwap<Dispatcher>>;
use tracing::info;

/// Maximum JSON Schema validation errors collected per request/response (hot-path Phase 4).
/// Bounds CPU and allocations on pathological invalid bodies; the HTTP `details` array is truncated accordingly.
///
/// Valid instances call `jsonschema::Validator::is_valid` first (cheaper than `iter_errors` when there are no errors);
/// this limit applies only to the failure path when we build the `details` array.
const MAX_JSON_SCHEMA_ERRORS: usize = 64;

fn response_schema_is_binary_string(s: &serde_json::Value) -> bool {
    s.get("type").and_then(|t| t.as_str()) == Some("string")
        && s.get("format").and_then(|f| f.as_str()) == Some("binary")
}

/// JSON Schema used to validate a **JSON** response body for this status.
///
/// OpenAPI may list several `content` types for one status (e.g. `image/png` + `application/json`).
/// We must never validate a JSON object against a `type: string` + `format: binary` schema.
///
/// Prefer `application/json` on the status, then any non-binary schema (typically `type: object`),
/// then the route default `response_schema` for **2xx only** if it is not a binary-only schema.
pub(crate) fn response_body_schema_for_status(
    route: &crate::spec::RouteMeta,
    status: u16,
) -> Option<&serde_json::Value> {
    if let Some(status_map) = route.responses.get(&status) {
        if let Some(s) = status_map
            .get("application/json")
            .and_then(|r| r.schema.as_ref())
        {
            return Some(s);
        }
        for (_mt, spec) in status_map {
            let Some(s) = spec.schema.as_ref() else {
                continue;
            };
            if response_schema_is_binary_string(s) {
                continue;
            }
            if s.get("type").and_then(|t| t.as_str()) == Some("object")
                || s.get("properties").is_some()
            {
                return Some(s);
            }
        }
        for (_mt, spec) in status_map {
            let Some(s) = spec.schema.as_ref() else {
                continue;
            };
            if !response_schema_is_binary_string(s) {
                return Some(s);
            }
        }
    }
    // OpenAPI default success schema on the operation when `responses` omits this status.
    if (200..300).contains(&status) {
        route
            .response_schema
            .as_ref()
            .filter(|s| !response_schema_is_binary_string(s))
    } else {
        None
    }
}

/// Pre-resolved security requirement for a route.
///
/// Created at startup by resolving scheme names from [`crate::spec::SecurityRequirement`]
/// to concrete [`SecurityScheme`] + [`SecurityProvider`] references.
/// This eliminates per-request HashMap lookups on the hot path.
#[derive(Clone)]
pub struct ResolvedSecurityRequirement {
    /// Original scheme name from the OpenAPI spec
    pub scheme_name: String,
    /// The concrete security scheme definition
    pub scheme: Arc<SecurityScheme>,
    /// Scopes required for this scheme
    pub scopes: Vec<String>,
    /// The concrete security provider for this scheme
    pub provider: Arc<dyn SecurityProvider>,
}

/// Pre-resolved security requirements for a route.
///
/// `requirements` is a list of OR-groups: each inner `Vec` must ALL validate (AND),
/// but any group succeeding validates the request (OR). This mirrors the
/// OpenAPI `security` field semantics.
#[derive(Clone)]
pub struct ResolvedSecurity {
    /// OR groups of AND'd resolved security requirements
    pub requirements: Vec<Vec<ResolvedSecurityRequirement>>,
}

/// HTTP application service that handles all incoming requests
///
/// This is the core service that processes HTTP requests through the full pipeline:
/// routing, authentication, validation, dispatching, and response generation.
/// It integrates all major components (router, dispatcher, middleware, security, etc.).
pub struct AppService {
    /// Router for matching requests to handlers. Lock-free reads on the hot
    /// path via `ArcSwap` (PRD Phase 1). Hot reload stores a new `Router`.
    pub router: SharedRouter,
    /// Dispatcher for sending requests to handler coroutines. Lock-free reads
    /// via `ArcSwap`. Mutations clone-and-store (`Dispatcher: Clone`).
    pub dispatcher: SharedDispatcher,
    /// Security schemes defined in the OpenAPI spec
    pub security_schemes: HashMap<String, SecurityScheme>,
    /// Active security provider implementations (API keys, JWT, OAuth2)
    pub security_providers: HashMap<String, Arc<dyn SecurityProvider>>,
    /// Optional metrics collection middleware
    pub metrics: Option<Arc<crate::middleware::MetricsMiddleware>>,
    /// Optional extra Prometheus text (e.g. Lifeguard `lifeguard_*` appended to `/metrics`).
    pub extra_prometheus: Option<Arc<dyn Fn() -> String + Send + Sync>>,
    /// Optional dependency readiness check for `GET /ready`.
    pub readiness_check: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    /// Application hook run before routing and security ([`super::RequestHook`]).
    pub request_hook: Option<super::RequestHook>,
    /// Optional memory tracking middleware
    pub memory: Option<Arc<crate::middleware::MemoryMiddleware>>,
    /// Path to the OpenAPI specification file
    pub spec_path: PathBuf,
    /// Optional static file server for application files
    pub static_files: Option<StaticFiles>,
    /// Optional documentation file server (OpenAPI spec, HTML docs)
    pub doc_files: Option<StaticFiles>,
    /// Optional file watcher for hot reloading
    pub watcher: Option<notify::RecommendedWatcher>,
    /// Precomputed `Keep-Alive: …` header line, set once via [`set_keep_alive`].
    /// Cloned (O(1) `Arc`-free `String::clone`? — just a `Box<str>` copy) per
    /// response; no `Box::leak` needed since `may_minihttp::Response::header`
    /// now accepts owned values.
    pub keep_alive_header: Option<Box<str>>,
    /// JSON Schema validator cache for eliminating per-request compilation
    pub validator_cache: ValidatorCache,
    /// Pre-resolved security by handler name (populated after providers are registered).
    pub security_lookup: Arc<HashMap<String, Arc<ResolvedSecurity>>>,
}

/// Clone implementation for `AppService`
///
/// Creates a shallow clone of the service, sharing:
/// - Router (Arc-wrapped)
/// - Dispatcher (Arc-wrapped)
/// - Security schemes and providers (Arc-wrapped)
/// - Metrics middleware (Arc-wrapped)
/// - Static and doc file servers (Arc-wrapped)
///
/// **Important**: The `watcher` field is NOT cloned and is set to `None`.
/// This prevents multiple filesystem watchers from being active on clones.
/// Only the original service instance should manage hot reload.
///
/// # Use Cases
///
/// - Creating worker instances for multi-threaded servers
/// - Sharing service state across coroutines
/// - Testing with isolated service instances
impl Clone for AppService {
    /// Create a shallow clone of the service
    ///
    /// All shared state (Router, Dispatcher, etc.) is Arc-cloned (ref count bumped).
    /// The watcher is set to None to avoid duplicate filesystem watchers.
    ///
    /// # Returns
    ///
    /// A new `AppService` instance sharing the same underlying state
    fn clone(&self) -> Self {
        Self {
            router: self.router.clone(),
            dispatcher: self.dispatcher.clone(),
            security_schemes: self.security_schemes.clone(),
            security_providers: self.security_providers.clone(),
            metrics: self.metrics.clone(),
            extra_prometheus: self.extra_prometheus.clone(),
            readiness_check: self.readiness_check.clone(),
            request_hook: self.request_hook.clone(),
            memory: self.memory.clone(),
            spec_path: self.spec_path.clone(),
            static_files: self.static_files.clone(),
            doc_files: self.doc_files.clone(),
            watcher: None,
            keep_alive_header: self.keep_alive_header.clone(),
            validator_cache: self.validator_cache.clone(),
            security_lookup: self.security_lookup.clone(),
        }
    }
}

impl AppService {
    /// Create a new application service
    ///
    /// # Arguments
    ///
    /// * `router` - Router for matching requests to handlers
    /// * `dispatcher` - Dispatcher for sending requests to handler coroutines
    /// * `security_schemes` - Security schemes from OpenAPI spec
    /// * `spec_path` - Path to the OpenAPI specification file
    /// * `static_dir` - Optional directory for static files
    /// * `doc_dir` - Optional directory for documentation files
    ///
    /// # Returns
    ///
    /// A new `AppService` ready to handle requests
    pub fn new(
        router: SharedRouter,
        dispatcher: SharedDispatcher,
        security_schemes: HashMap<String, SecurityScheme>,
        spec_path: PathBuf,
        static_dir: Option<PathBuf>,
        doc_dir: Option<PathBuf>,
    ) -> Self {
        // Load runtime config to determine if caching is enabled
        let runtime_config = crate::runtime_config::RuntimeConfig::from_env();
        let validator_cache = ValidatorCache::new(runtime_config.schema_cache_enabled);

        Self {
            router,
            dispatcher,
            security_schemes,
            security_providers: HashMap::new(),
            metrics: None,
            extra_prometheus: None,
            readiness_check: None,
            request_hook: None,
            memory: None,
            spec_path,
            static_files: static_dir.map(StaticFiles::new),
            doc_files: doc_dir.map(StaticFiles::new),
            watcher: None,
            keep_alive_header: None,
            validator_cache,
            security_lookup: Arc::new(HashMap::new()),
        }
    }

    /// Register a security provider for authentication/authorization
    ///
    /// Security providers validate credentials (API keys, JWT tokens, OAuth2) and
    /// enforce access control based on the OpenAPI security schemes.
    ///
    /// # Arguments
    ///
    /// * `name` - Security scheme name from OpenAPI spec
    /// * `provider` - Implementation of the security provider
    pub fn register_security_provider(&mut self, name: &str, provider: Arc<dyn SecurityProvider>) {
        self.security_providers.insert(name.to_string(), provider);
    }

    /// Set the metrics collection middleware
    ///
    /// Enables Prometheus metrics collection for requests, responses, and handler performance.
    /// Automatically pre-registers all path patterns from the router to avoid runtime allocation
    /// and reduce contention during high-throughput request handling.
    ///
    /// # Arguments
    ///
    /// * `metrics` - Metrics middleware instance
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let metrics = Arc::new(MetricsMiddleware::new());
    /// service.set_metrics_middleware(metrics);
    /// // All paths from OpenAPI spec are now pre-registered
    /// ```
    /// Append OpenMetrics text from another subsystem (e.g. database pool metrics).
    pub fn set_extra_prometheus(&mut self, scrape: Option<Arc<dyn Fn() -> String + Send + Sync>>) {
        self.extra_prometheus = scrape;
    }

    /// Set optional readiness callback used by `GET /ready` (k8s readinessProbe).
    pub fn set_readiness_check(
        &mut self,
        check: Option<Arc<dyn Fn() -> Result<(), String> + Send + Sync>>,
    ) {
        self.readiness_check = check;
    }

    /// Install an application hook that sees every request before routing and
    /// security, and may change its headers or answer it ([`super::RequestHook`]).
    pub fn set_request_hook(&mut self, hook: Option<super::RequestHook>) {
        self.request_hook = hook;
    }

    pub fn set_metrics_middleware(&mut self, metrics: Arc<MetricsMiddleware>) {
        // Pre-register all known paths from the router. ArcSwap::load returns a
        // `Guard<Arc<Router>>` which auto-derefs to `Router`.
        let router = self.router.load();
        let paths = router.get_all_path_patterns();
        if !paths.is_empty() {
            info!(
                count = paths.len(),
                "Pre-registering paths in metrics middleware"
            );
            metrics.pre_register_paths(&paths);
        }

        self.metrics = Some(metrics);
    }

    /// Set the memory tracking middleware
    ///
    /// Enables memory usage tracking and export to OpenTelemetry/Prometheus.
    ///
    /// # Arguments
    ///
    /// * `memory` - Memory middleware instance
    pub fn set_memory_middleware(&mut self, memory: Arc<crate::middleware::MemoryMiddleware>) {
        self.memory = Some(memory);
    }

    /// Configure HTTP/1.1 keep-alive headers to be sent on responses.
    /// If `enable` is false, keep-alive headers are not sent.
    ///
    /// Note: may_minihttp requires header values with 'static lifetime; we therefore
    /// allocate once and leak a single header string here to avoid per-request leaks.
    pub fn set_keep_alive(&mut self, enable: bool, timeout_secs: u64, max_requests: u64) {
        if enable {
            self.keep_alive_header = Some(
                format!("Keep-Alive: timeout={timeout_secs}, max={max_requests}").into_boxed_str(),
            );
        } else {
            self.keep_alive_header = None;
        }
    }

    /// Pre-compile and cache all JSON schemas from routes at startup
    ///
    /// This method should be called immediately after creating the service to compile
    /// all request and response schemas and cache them. This eliminates the compilation
    /// overhead on the first requests and ensures all schemas are valid at startup.
    ///
    /// # Arguments
    ///
    /// * `routes` - List of route metadata from the OpenAPI spec
    ///
    /// # Returns
    ///
    /// Number of schemas successfully compiled and cached
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// let mut service = AppService::new(router, dispatcher, schemes, spec_path, None, None);
    /// let compiled = service.precompile_schemas(&routes);
    /// println!("Pre-compiled {} schemas", compiled);
    /// ```
    pub fn precompile_schemas(&self, routes: &[crate::spec::RouteMeta]) -> usize {
        self.validator_cache.precompile_schemas(routes)
    }

    /// Pre-resolve all security requirements for routes at startup.
    ///
    /// This replaces per-request HashMap lookups (`security_schemes.get()`,
    /// `security_providers.get()`) with pre-computed concrete references.
    /// Call this after [`register_default_security_providers_from_env`].
    ///
    /// # Safety
    ///
    /// Panics if a route references a security scheme name that has no
    /// corresponding scheme or provider registered. This is a server
    /// configuration error.
    pub fn resolve_security(&mut self, routes: &[crate::spec::RouteMeta]) {
        let mut lookup = HashMap::with_capacity(routes.len() * 2);

        for route in routes {
            if route.security.is_empty() {
                continue;
            }

            let requirements: Vec<Vec<ResolvedSecurityRequirement>> = route
                .security
                .iter()
                .map(|req| {
                    req.0.iter()
                        .map(|(scheme_name, scopes)| {
                            let scheme = self.security_schemes.get(scheme_name)
                                .unwrap_or_else(|| panic!(
                                    "Security scheme '{}' registered for route '{}' not found in security_schemes",
                                    scheme_name, route.handler_name
                                ));
                            let provider = self.security_providers.get(scheme_name)
                                .unwrap_or_else(|| panic!(
                                    "Security provider '{}' registered for route '{}' not found in security_providers",
                                    scheme_name, route.handler_name
                                ));

                            ResolvedSecurityRequirement {
                                scheme_name: scheme_name.clone(),
                                scheme: Arc::new(scheme.clone()),
                                scopes: scopes.clone(),
                                provider: Arc::clone(provider),
                            }
                        })
                        .collect()
                })
                .collect();

            if !requirements.is_empty() {
                lookup.insert(
                    route.handler_name.to_string(),
                    Arc::new(ResolvedSecurity { requirements }),
                );
            }
        }

        let count = lookup.len();
        self.security_lookup = Arc::new(lookup);
        info!(
            resolved_routes = count,
            "Pre-resolved security requirements at startup"
        );
    }

    /// Register default security providers based on loaded OpenAPI security schemes.
    ///
    /// This wires ApiKey, Bearer, and OAuth2 providers using environment variables or a
    /// provided test key for development. For ApiKey schemes, the following configuration
    /// is used (in order): per-scheme env `BRRTR_API_KEY__<SCHEME_NAME>`, global env
    /// `BRRTR_API_KEY`, then `test_api_key` argument, then fallback `"test123"`.
    pub fn register_default_security_providers_from_env(&mut self, test_api_key: Option<String>) {
        use std::sync::Arc as SyncArc;

        struct ApiKeyProvider {
            key: String,
        }
        impl SecurityProvider for ApiKeyProvider {
            fn validate(
                &self,
                scheme: &SecurityScheme,
                _scopes: &[String],
                req: &SecurityRequest,
            ) -> bool {
                match scheme {
                    SecurityScheme::ApiKey { name, location, .. } => match location.as_str() {
                        "header" => {
                            // Accept either the named header or Authorization: Bearer <key> for migration convenience
                            let header_ok = req
                                .get_header(&name.to_ascii_lowercase())
                                .map(|v| v == self.key)
                                .unwrap_or(false);
                            let auth_ok = req
                                .get_header("authorization")
                                .and_then(|h| h.strip_prefix("Bearer "))
                                .map(|v| v == self.key)
                                .unwrap_or(false);
                            header_ok || auth_ok
                        }
                        "query" => req.get_query(name).map(|v| v == self.key).unwrap_or(false),
                        "cookie" => req.get_cookie(name).map(|v| v == self.key).unwrap_or(false),
                        _ => false,
                    },
                    _ => false,
                }
            }
        }

        for (scheme_name, scheme) in self.security_schemes.clone() {
            match scheme {
                SecurityScheme::ApiKey { .. } => {
                    // Per-scheme env: BRRTR_API_KEY__<SCHEME_NAME>
                    let env_key_name = format!(
                        "BRRTR_API_KEY__{}",
                        scheme_name
                            .chars()
                            .map(|c| if c.is_ascii_alphanumeric() {
                                c.to_ascii_uppercase()
                            } else {
                                '_'
                            })
                            .collect::<String>()
                    );
                    let key = std::env::var(&env_key_name)
                        .ok()
                        .or_else(|| std::env::var("BRRTR_API_KEY").ok())
                        .or_else(|| test_api_key.clone())
                        .unwrap_or_else(|| "test123".to_string());
                    self.register_security_provider(
                        &scheme_name,
                        SyncArc::new(ApiKeyProvider { key }),
                    );
                }
                SecurityScheme::Http { ref scheme, .. }
                    if scheme.eq_ignore_ascii_case("bearer") =>
                {
                    // Simple development bearer provider; real validation can be plugged in by user
                    let provider = crate::security::BearerJwtProvider::new(
                        std::env::var("BRRTR_BEARER_SIGNATURE").unwrap_or_else(|_| "sig".into()),
                    );
                    self.register_security_provider(&scheme_name, SyncArc::new(provider));
                }
                SecurityScheme::OAuth2 { .. } => {
                    let provider = crate::security::OAuth2Provider::new(
                        std::env::var("BRRTR_OAUTH2_SIGNATURE").unwrap_or_else(|_| "sig".into()),
                    );
                    self.register_security_provider(&scheme_name, SyncArc::new(provider));
                }
                _ => {}
            }
        }
    }
}

/// Liveness: `{ "status": "ok" }`, or 503 `{ "status": "starved", ... }` while the
/// [`crate::runtime_watchdog`] finds `may` workers blocked in OS calls - a pod in that state
/// answers this endpoint from its remaining workers while everything else on the blocked ones
/// (database I/O included) has stopped, so it must be restarted rather than reported alive.
/// The first call starts the watchdog.
pub fn health_endpoint(res: &mut Response) -> io::Result<()> {
    health_endpoint_status(res);
    Ok(())
}

/// [`health_endpoint`], returning the status it wrote: 200, or 503 while the runtime watchdog finds may
/// workers starved (the access log records the real status).
pub fn health_endpoint_status(res: &mut Response) -> u16 {
    use crate::dispatcher::HeaderVec;
    if let Some(w) = crate::runtime_watchdog::global() {
        let v = w.verdict();
        if !v.healthy {
            write_handler_response(
                res,
                503,
                serde_json::json!({
                    "status": "starved",
                    "detail": "may worker threads are blocked in OS calls; coroutines and sockets on them have stopped",
                    "stalledProbes": v.stalled,
                    "judgedProbes": v.judged,
                    "mayWorkers": v.workers,
                    "stalledWorkersEstimate": v.stalled_workers_estimate(),
                }),
                false,
                &HeaderVec::new(),
            );
            return 503;
        }
    }
    write_handler_response(
        res,
        200,
        serde_json::json!({ "status": "ok" }),
        false,
        &HeaderVec::new(),
    );
    200
}

fn header_value<'a>(headers: &'a crate::dispatcher::HeaderVec, name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

/// The response names a Content-Type that is not an event stream.
fn declares_other_content_type(headers: &crate::dispatcher::HeaderVec) -> bool {
    header_value(headers, "content-type").is_some_and(|v| {
        !v.trim_start()
            .to_ascii_lowercase()
            .starts_with("text/event-stream")
    })
}

/// Write a live `text/event-stream` response (Epic 13.7): status and headers,
/// then one chunk per event until the sender closes or the client goes away.
/// `Err` only when the stream could not start (nothing has been written then).
fn stream_sse(
    res: &mut Response,
    conn_stream: &mut may::net::TcpStream,
    status: u16,
    headers: &crate::dispatcher::HeaderVec,
    sse_rx: crate::sse::SseReceiver,
) -> io::Result<()> {
    res.status_code(status as usize, "OK");
    res.header("Content-Type: text/event-stream");
    res.header("Cache-Control: no-cache");
    for (k, v) in headers {
        if k.eq_ignore_ascii_case("content-type")
            || k.eq_ignore_ascii_case("cache-control")
            || k.eq_ignore_ascii_case("content-length")
            || k.eq_ignore_ascii_case("transfer-encoding")
        {
            continue;
        }
        res.header_kv(k, v);
    }
    // A client that leaves while nothing is being sent is noticed by probing its socket between frames, not only by
    // the next write failing: the receiver is dropped at once, so its producer (a proxy relay) stops too. End of input
    // alone is not a disconnect: TCP lets a client close its sending side and keep reading. Then the write direction
    // is tested with an SSE comment (ignored by clients), which fails once the peer has really gone.
    let probe = conn_stream.try_clone().ok();
    let mut writer = res.begin_chunked_stream(conn_stream)?;
    loop {
        match sse_rx.recv_frame_timeout(SSE_CLIENT_PROBE) {
            crate::sse::RecvFrame::Frame(frame) => {
                if writer.write_chunk(frame.as_bytes()).is_err() {
                    // N1: client disconnect — stop cleanly, no panic.
                    break;
                }
            }
            crate::sse::RecvFrame::Idle => match probe.as_ref().map(sse_client_probe) {
                Some(ClientProbe::Gone) => break,
                Some(ClientProbe::InputClosed) => {
                    if writer.write_chunk(b":\n\n").is_err() {
                        break;
                    }
                }
                Some(ClientProbe::Open) | None => {}
            },
            crate::sse::RecvFrame::Closed => break,
        }
    }
    drop(sse_rx);
    let _ = writer.finish();
    Ok(())
}

/// How often a quiet event stream checks that its client is still connected.
const SSE_CLIENT_PROBE: std::time::Duration = std::time::Duration::from_secs(1);

/// What a non-blocking peek at an event-stream client's socket says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ClientProbe {
    /// Nothing to read, or bytes the client sent (left unread): still there.
    Open,
    /// End of input: the client closed its sending side. It may have gone, or it may have half-closed and still be
    /// reading; only a write tells the two apart.
    InputClosed,
    /// The connection failed (reset): gone.
    Gone,
}

/// Peek at the client's socket without consuming anything. The socket is non-blocking (may), so this never waits.
fn sse_client_probe(conn: &may::net::TcpStream) -> ClientProbe {
    let mut byte = [0u8; 1];
    match conn.inner().peek(&mut byte) {
        Ok(0) => ClientProbe::InputClosed,
        Ok(_) => ClientProbe::Open,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
            ) =>
        {
            ClientProbe::Open
        }
        Err(_) => ClientProbe::Gone,
    }
}

/// Dependency-aware readiness for Kubernetes probes (`GET /ready`).
///
/// When `check` is `None`, returns 200 (process accepts traffic). When present,
/// `Ok(())` → 200 / `{"status":"ready"}`; `Err(msg)` → 503 / `{"status":"not_ready","error":msg}`.
pub fn ready_endpoint(
    res: &mut Response,
    check: Option<&(dyn Fn() -> Result<(), String> + Send + Sync)>,
) -> io::Result<()> {
    use crate::dispatcher::HeaderVec;
    match check {
        None => write_handler_response(
            res,
            200,
            serde_json::json!({ "status": "ready" }),
            false,
            &HeaderVec::new(),
        ),
        Some(cb) => match cb() {
            Ok(()) => write_handler_response(
                res,
                200,
                serde_json::json!({ "status": "ready" }),
                false,
                &HeaderVec::new(),
            ),
            Err(msg) => write_handler_response(
                res,
                503,
                serde_json::json!({ "status": "not_ready", "error": msg }),
                false,
                &HeaderVec::new(),
            ),
        },
    }
    Ok(())
}

/// Metrics endpoint returning Prometheus text format statistics.
///
/// Exposes metrics compatible with Grafana dashboards:
/// - Active requests gauge
/// - Request counts with status code labels (for error rate)
/// - Request duration histogram (for p50/p95/p99 percentiles)
/// - Worker pool metrics (queue depth, shed count)
/// - Memory usage metrics (RSS, heap, growth)
/// Helper function to escape Prometheus label values
#[inline]
fn escape_prometheus_label(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// `microscaler_profiler_archive_total{outcome}`: profiles the Cloud Profiler agent wrote to its archive bucket
/// (`outcome="ok"`) and writes that failed (`outcome="failed"`). Rendered only once the agent has tried a write, so a
/// process that does not archive (no `PROFILER_ARCHIVE_BUCKET`) adds no series.
fn render_profiler_archive(body: &mut String, archived: u64, archive_failed: u64) {
    if archived == 0 && archive_failed == 0 {
        return;
    }
    body.push_str(
        "# HELP microscaler_profiler_archive_total Cloud Profiler agent profiles written to the archive bucket, by outcome\n",
    );
    body.push_str("# TYPE microscaler_profiler_archive_total counter\n");
    let _ = writeln!(
        body,
        "microscaler_profiler_archive_total{{outcome=\"ok\"}} {archived}"
    );
    let _ = writeln!(
        body,
        "microscaler_profiler_archive_total{{outcome=\"failed\"}} {archive_failed}"
    );
}

/// - Legacy per-path metrics (backward compatible)
pub fn metrics_endpoint(
    res: &mut Response,
    metrics: &MetricsMiddleware,
    memory: Option<&crate::middleware::MemoryMiddleware>,
    dispatcher: Option<&Dispatcher>,
    extra_prometheus: Option<&(dyn Fn() -> String + Send + Sync)>,
) -> io::Result<()> {
    let (stack_size, used_stack) = metrics.stack_usage();
    let mut body = String::with_capacity(16384);

    // Industry-standard names first (OpenTelemetry HTTP semantic conventions, Prometheus process collector): what
    // Google Cloud Managed Service for Prometheus, Application Monitoring and stock dashboards read.
    super::http_metrics::render_http(&mut body);
    super::http_metrics::render_process(&mut body);

    // BRRTRouter-specific operational detail (no standard equivalent).

    body.push_str(
        "# HELP brrtrouter_auth_failures_total Total number of authentication failures\n",
    );
    body.push_str("# TYPE brrtrouter_auth_failures_total counter\n");
    let _ = writeln!(
        body,
        "brrtrouter_auth_failures_total {}",
        metrics.auth_failures()
    );
    metrics.auth_failure_reasons().render_prometheus(&mut body);
    crate::security::telemetry::render_jwks_prometheus(&mut body);
    // A BFF's calls to its downstream services (nothing until the first proxied call).
    crate::http::client_metrics::render_prometheus(&mut body);
    crate::http::sse_metrics::render_prometheus(&mut body);
    // Responses checked against their schema, by result, and those the validation mode skipped.
    super::response_validation::render_prometheus(&mut body);
    // Schema lookups that found no validator because the schema does not compile.
    crate::validator_cache::render_prometheus(&mut body);

    body.push_str(
        "# HELP brrtrouter_cors_origin_rejections_total CORS rejections: Origin not allowed (403)\n",
    );
    body.push_str("# TYPE brrtrouter_cors_origin_rejections_total counter\n");
    let _ = writeln!(
        body,
        "brrtrouter_cors_origin_rejections_total {}",
        metrics.cors_origin_rejections()
    );

    body.push_str(
        "# HELP brrtrouter_cors_preflight_denials_total CORS preflight denied: method or header not allowed (403)\n",
    );
    body.push_str("# TYPE brrtrouter_cors_preflight_denials_total counter\n");
    let _ = writeln!(
        body,
        "brrtrouter_cors_preflight_denials_total {}",
        metrics.cors_preflight_denials()
    );

    body.push_str(
        "# HELP brrtrouter_cors_route_disabled_total CORS: per-route policy disabled (x-cors false); no CORS headers\n",
    );
    body.push_str("# TYPE brrtrouter_cors_route_disabled_total counter\n");
    let _ = writeln!(
        body,
        "brrtrouter_cors_route_disabled_total {}",
        metrics.cors_route_disabled()
    );

    body.push_str(
        "# HELP brrtrouter_rate_limit_sheds_total Requests shed by rate-limit middleware (HTTP 429)\n",
    );
    body.push_str("# TYPE brrtrouter_rate_limit_sheds_total counter\n");
    let _ = writeln!(
        body,
        "brrtrouter_rate_limit_sheds_total {}",
        metrics.rate_limit_sheds()
    );

    body.push_str(
        "# HELP brrtrouter_handler_deadline_timeouts_total Handler wait deadlines exceeded (HTTP 504)\n",
    );
    body.push_str("# TYPE brrtrouter_handler_deadline_timeouts_total counter\n");
    let _ = writeln!(
        body,
        "brrtrouter_handler_deadline_timeouts_total {}",
        metrics.handler_deadline_timeouts()
    );

    body.push_str(
        "# HELP brrtrouter_compression_responses_total Responses gzip-compressed (Epic 13.8)\n",
    );
    body.push_str("# TYPE brrtrouter_compression_responses_total counter\n");
    let _ = writeln!(
        body,
        "brrtrouter_compression_responses_total {}",
        metrics.compression_responses()
    );

    // Connection metrics
    body.push_str("# HELP brrtrouter_connection_closes_total Total number of connection close events (client disconnects)\n");
    body.push_str("# TYPE brrtrouter_connection_closes_total counter\n");
    let _ = writeln!(
        body,
        "brrtrouter_connection_closes_total {}",
        metrics.connection_closes()
    );

    body.push_str("# HELP brrtrouter_connection_errors_total Total number of connection errors (broken pipe, reset, etc.)\n");
    body.push_str("# TYPE brrtrouter_connection_errors_total counter\n");
    let _ = writeln!(
        body,
        "brrtrouter_connection_errors_total {}",
        metrics.connection_errors()
    );

    body.push_str("# HELP brrtrouter_connection_health_ratio Ratio of successful requests to total connection events\n");
    body.push_str("# TYPE brrtrouter_connection_health_ratio gauge\n");
    let _ = writeln!(
        body,
        "brrtrouter_connection_health_ratio {:.4}",
        metrics.connection_health_ratio()
    );

    body.push_str("# HELP brrtrouter_coroutine_stack_bytes Configured coroutine stack size\n");
    body.push_str("# TYPE brrtrouter_coroutine_stack_bytes gauge\n");
    let _ = writeln!(body, "brrtrouter_coroutine_stack_bytes {stack_size}");

    // Deepest stack use any handler has reached (the per-handler breakdown follows); was a stub reading 0.
    let _ = used_stack;
    body.push_str(
        "# HELP brrtrouter_coroutine_stack_used_bytes Deepest handler stack use observed (bytes, page granularity)\n",
    );
    body.push_str("# TYPE brrtrouter_coroutine_stack_used_bytes gauge\n");
    let _ = writeln!(
        body,
        "brrtrouter_coroutine_stack_used_bytes {}",
        crate::stack_probe::max_peak()
    );
    crate::stack_probe::render_prometheus(&mut body);
    super::queue_metrics::render_prometheus(&mut body);
    // op_duration_seconds: every timed operation in the process (crate::timing and the service's own).
    microscaler_timing::render_prometheus(&mut body);
    crate::net::render_prometheus(&mut body);
    super::request::render_prometheus(&mut body);
    // The Cloud Profiler agent's archive copies (microscaler-observability, PROFILER_ARCHIVE_BUCKET).
    let (archived, archive_failed) = microscaler_observability::profiler_archive_counts();
    render_profiler_archive(&mut body, archived, archive_failed);

    // Worker pool metrics (NEW - for backpressure monitoring)
    if let Some(disp) = dispatcher {
        let worker_metrics = disp.worker_pool_metrics();
        if !worker_metrics.is_empty() {
            body.push_str("\n# Worker Pool Metrics\n");

            body.push_str("# HELP brrtrouter_worker_pool_queue_depth Current queue depth for worker pool handlers\n");
            body.push_str("# TYPE brrtrouter_worker_pool_queue_depth gauge\n");
            for (handler, (queue_depth, _, _, _)) in &worker_metrics {
                let escaped_handler = escape_prometheus_label(handler);
                let _ = writeln!(
                    body,
                    "brrtrouter_worker_pool_queue_depth{{handler=\"{escaped_handler}\"}} {queue_depth}",
                );
            }

            body.push_str("# HELP brrtrouter_worker_pool_shed_total Total requests shed due to backpressure\n");
            body.push_str("# TYPE brrtrouter_worker_pool_shed_total counter\n");
            for (handler, (_, shed_count, _, _)) in &worker_metrics {
                let escaped_handler = escape_prometheus_label(handler);
                let _ = writeln!(
                    body,
                    "brrtrouter_worker_pool_shed_total{{handler=\"{escaped_handler}\"}} {shed_count}",
                );
            }

            body.push_str("# HELP brrtrouter_worker_pool_dispatched_total Total requests dispatched to worker pool\n");
            body.push_str("# TYPE brrtrouter_worker_pool_dispatched_total counter\n");
            for (handler, (_, _, dispatched, _)) in &worker_metrics {
                let escaped_handler = escape_prometheus_label(handler);
                let _ = writeln!(
                    body,
                    "brrtrouter_worker_pool_dispatched_total{{handler=\"{escaped_handler}\"}} {dispatched}",
                );
            }

            body.push_str("# HELP brrtrouter_worker_pool_completed_total Total requests completed by worker pool\n");
            body.push_str("# TYPE brrtrouter_worker_pool_completed_total counter\n");
            for (handler, (_, _, _, completed)) in &worker_metrics {
                let escaped_handler = escape_prometheus_label(handler);
                let _ = writeln!(
                    body,
                    "brrtrouter_worker_pool_completed_total{{handler=\"{escaped_handler}\"}} {completed}",
                );
            }
        }
    }

    // Add memory metrics if middleware is available
    if let Some(memory_mw) = memory {
        body.push_str("\n# Memory Metrics\n");
        body.push_str(&memory_mw.export_metrics());
    }

    if let Some(extra) = extra_prometheus {
        body.push_str("\n");
        body.push_str(&extra());
    }

    use crate::dispatcher::HeaderVec;
    write_handler_response(
        res,
        200,
        serde_json::Value::String(body),
        false,
        &HeaderVec::new(),
    );
    Ok(())
}

/// Streams the OpenAPI specification file as `text/yaml`.
pub fn openapi_endpoint(res: &mut Response, spec_path: &Path) -> io::Result<()> {
    match std::fs::read(spec_path) {
        Ok(bytes) => {
            res.status_code(200, "OK");
            res.header("Content-Type: text/yaml");
            res.body_vec(bytes);
        }
        Err(_) => {
            write_json_error(res, 404, serde_json::json!({ "error": "Spec not found" }));
        }
    }
    Ok(())
}

/// Serves the Swagger UI `index.html` from the configured docs directory.
pub fn swagger_ui_endpoint(res: &mut Response, docs: &StaticFiles) -> io::Result<()> {
    match docs.load("index.html", Some(&json!({ "spec_url": "/openapi.yaml" }))) {
        Ok((bytes, _)) => {
            res.status_code(200, "OK");
            res.header("Content-Type: text/html");
            res.body_vec(bytes);
        }
        Err(_) => {
            write_json_error(res, 404, serde_json::json!({ "error": "Docs not found" }));
        }
    }
    Ok(())
}

/// HTTP service implementation for `AppService`
///
/// Main request processing pipeline that handles all incoming HTTP requests.
/// This is the entry point for the `may_minihttp` HTTP server.
///
/// # Request Processing Flow
///
/// 1. **Parse Request**: Extract method, path, headers, cookies, query params, body
/// 2. **Apply Keep-Alive**: Set connection persistence headers (if configured)
/// 3. **Metrics**: Increment top-level request counter
/// 4. **Infrastructure Endpoints** (short-circuit):
///    - `GET /health` → Liveness (200 OK; 503 while may workers are starved - see `runtime_watchdog`)
///    - `GET /metrics` → Prometheus metrics
///    - `GET /openapi.yaml` → OpenAPI specification
///    - `GET /docs` → Swagger UI
/// 5. **Static Files**: Serve from `static_files` if configured (GET requests only)
/// 6. **Routing**: Match request against OpenAPI routes
/// 7. **Security Validation**: Check authentication/authorization
/// 8. **Dispatch**: Send to handler via coroutine channel
/// 9. **Response**: Write handler result to HTTP response
///
/// # Short-Circuit Paths (No Dispatch)
///
/// These endpoints bypass the dispatcher for performance:
/// - `/health` - 200 immediately, or 503 while the runtime watchdog finds may workers blocked
/// - `/metrics` - Reads atomic counters and returns Prometheus text
/// - `/openapi.yaml` - Serves spec file directly
/// - `/docs` - Renders Swagger UI template
/// - Static files - Serves from filesystem cache
///
/// # Security Enforcement
///
/// If route has `security` requirements:
/// 1. Extract credentials from request (headers/cookies)
/// 2. Call all registered `SecurityProvider` instances
/// 3. Check if ANY requirement is satisfied (OR logic)
/// 4. Return 401 if all fail, or 403 if scopes insufficient
///
/// # Error Responses
///
/// - **401 Unauthorized**: No valid credentials
/// - **403 Forbidden**: Valid credentials but insufficient scopes
/// - **404 Not Found**: No matching route
/// - **500 Internal Server Error**: Handler panic or dispatch failure
///
/// # Performance
///
/// - Infrastructure endpoints: ~50µs
/// - Static files: ~100µs (cached)
/// - Dispatched requests: ~500µs + handler time
/// - Security validation: ~50µs (simple) to ~500ms (remote)
impl HttpService for AppService {
    /// Handle one request ([`AppService::serve`]). Every response that is not streamed also carries
    /// `Server-Timing: total;dur=<ms>`, the service's whole time on it, so responses that never reach a handler
    /// (health, static files, a routing 404, an auth or validation refusal) are timed too.
    fn call(&mut self, req: Request, res: &mut Response) -> io::Result<()> {
        let started = std::time::Instant::now();
        let out = self.serve(req, res);
        if super::server_timing::enabled() && !res.is_streamed() {
            res.header_kv(
                super::server_timing::HEADER,
                &super::server_timing::entry("total", started.elapsed()),
            );
        }
        out
    }
}

impl AppService {
    /// Handle an incoming HTTP request and write the response
    ///
    /// This is the main entry point called by `may_minihttp` for every request.
    /// The method is mutable to allow updating the watcher state during hot reload.
    ///
    /// # Arguments
    ///
    /// * `req` - Incoming HTTP request from `may_minihttp`
    /// * `res` - Mutable response builder to write the result
    ///
    /// # Returns
    ///
    /// - `Ok(())` - Request processed successfully (even if response is 4xx/5xx)
    /// - `Err(io::Error)` - I/O error writing response (connection closed, etc.)
    ///
    /// # Thread Safety
    ///
    /// This method is called from multiple coroutines concurrently.
    /// All shared state (Router, Dispatcher, etc.) uses Arc + Mutex/RwLock.
    fn serve(&mut self, req: Request, res: &mut Response) -> io::Result<()> {
        use tracing::{debug, error, info, info_span, warn, Span};

        /// Helper struct that logs request completion when dropped
        /// This ensures we log timing even if we return early
        struct RequestLogger {
            request_id: Option<RequestId>,
            method: Method,
            path: String,
            start: std::time::Instant,
            total_size_bytes: usize,
            http_status: Option<u16>,
            /// Redacted request headers as JSON object string for OpenSearch.
            request_headers: String,
            /// Redacted response headers as JSON object string (set on respond_*).
            response_headers: Option<String>,
            /// Whether this request is logged in full, headers included (`BRRTR_ACCESS_LOG`);
            /// otherwise its headers are never formatted and it is logged only when forced.
            sampled: bool,
            /// `BRRTR_REQUEST_SPAN=lean`: the span has no raw `path`, so the endpoint is recorded on drop.
            lean: bool,
            span: Span,
            /// Matched route template (`/orders/{id}`), once routed.
            route: Option<String>,
            /// Counts this request in `http_server_active_requests` until it completes.
            _active: super::http_metrics::ActiveRequest,
        }

        impl RequestLogger {
            fn record_http_status(&mut self, status: u16) {
                self.http_status = Some(status);
                self.span.record("status", status);
                self.span.record("http.response.status_code", status);
            }

            /// Why a 4xx/5xx happened, from its JSON body: on the span, and at WARN once a
            /// minute per (method, route, status, reason). 5xx also marks the span an error.
            fn record_failure(&self, status: u16, body: &serde_json::Value) {
                if status < 400 {
                    return;
                }
                let reason = super::observability::error_reason(body);
                if let Some(reason) = reason.as_deref() {
                    self.span.record("brrtrouter.error.reason", reason);
                }
                if status >= 500 {
                    self.span.record("error.type", status.to_string().as_str());
                    self.span.record(
                        "otel.status_description",
                        reason.as_deref().unwrap_or("server error"),
                    );
                }
                let route = self.route.as_deref().unwrap_or(self.path.as_str());
                let key = format!(
                    "{} {} {} {}",
                    self.method,
                    route,
                    status,
                    reason.as_deref().unwrap_or("")
                );
                if super::observability::first_in_window(&key) {
                    warn!(
                        method = %self.method,
                        route = %route,
                        status = status,
                        reason = reason.as_deref().unwrap_or(""),
                        "Request refused or failed (logged once a minute per route, status and reason)"
                    );
                }
            }

            fn record_response_headers(&mut self, headers: &crate::dispatcher::HeaderVec) {
                if self.sampled {
                    self.response_headers = Some(default_sanitizer().headers_for_log(headers));
                }
            }

            fn respond_json_error(
                &mut self,
                res: &mut Response,
                status: u16,
                body: serde_json::Value,
            ) {
                self.record_http_status(status);
                self.record_failure(status, &body);
                // JSON errors use default Content-Type only; still record empty map
                // so Discover always shows the field on completed requests.
                if self.sampled && self.response_headers.is_none() {
                    self.response_headers = Some(
                        default_sanitizer().headers_for_log(&crate::dispatcher::HeaderVec::new()),
                    );
                }
                write_json_error(res, status, body);
            }

            fn respond_handler(
                &mut self,
                res: &mut Response,
                status: u16,
                body: serde_json::Value,
                is_sse: bool,
                headers: &crate::dispatcher::HeaderVec,
                omit_body: bool,
            ) {
                self.record_http_status(status);
                self.record_failure(status, &body);
                self.record_response_headers(headers);
                write_handler_response_with_body_policy(
                    res, status, body, is_sse, headers, omit_body,
                );
            }
        }

        impl Drop for RequestLogger {
            fn drop(&mut self) {
                let elapsed = self.start.elapsed();
                if let Some(status) = self.http_status {
                    super::http_metrics::observe(
                        self.method.as_str(),
                        self.route.as_deref(),
                        status,
                        elapsed,
                    );
                }
                let duration_ms = elapsed.as_millis() as u64;

                // Get current coroutine stack usage if available
                // Note: May coroutines don't expose actual stack usage, only size
                let stack_used_kb = if may::coroutine::is_coroutine() {
                    let co = may::coroutine::current();
                    let size = co.stack_size() * std::mem::size_of::<usize>(); // may reports words
                    (size / 1024) as u64
                } else {
                    0
                };

                // Record in span
                self.span.record("duration_ms", duration_ms);
                self.span.record("stack_used_kb", stack_used_kb);

                if self.lean {
                    // A lean span has no raw `path`: name the endpoint that answered. Built-in endpoints have their
                    // own route; static files, hook answers and unmatched requests have none, so they get `url.path`.
                    match &self.route {
                        Some(route) => self.span.record("http.route", route.as_str()),
                        None => self.span.record("url.path", self.path.as_str()),
                    };
                }
                if !self.sampled {
                    // Not sampled (`BRRTR_ACCESS_LOG`): logged only when it failed (5xx), was pushed
                    // back (429) or was slow, and without headers, which were never captured.
                    if super::access_log::must_log(
                        self.http_status,
                        duration_ms,
                        super::access_log::slow_ms(),
                    ) {
                        let request_id = self.request_id.as_ref().map(ToString::to_string);
                        info!(
                            request_id = request_id.as_deref().unwrap_or(""),
                            method = %self.method,
                            path = %self.path,
                            status = self.http_status,
                            duration_ms = duration_ms,
                            stack_used_kb = stack_used_kb,
                            total_size_bytes = self.total_size_bytes,
                            sampled = false,
                            "Request completed"
                        );
                    }
                    return;
                }
                let response_headers = self.response_headers.as_deref().unwrap_or("{}");

                // Access log at INFO so OpenSearch Discover detail shows method /
                // path / status / duration / redacted headers without RUST_LOG=debug
                // (collector also drops most DEBUG). Span still carries the same
                // fields for tracing.
                if let Some(ref request_id) = self.request_id {
                    info!(
                        request_id = %request_id,
                        method = %self.method,
                        path = %self.path,
                        status = self.http_status,
                        duration_ms = duration_ms,
                        stack_used_kb = stack_used_kb,
                        total_size_bytes = self.total_size_bytes,
                        request_headers = %self.request_headers,
                        response_headers = %response_headers,
                        "Request completed"
                    );
                } else {
                    info!(
                        method = %self.method,
                        path = %self.path,
                        status = self.http_status,
                        duration_ms = duration_ms,
                        stack_used_kb = stack_used_kb,
                        total_size_bytes = self.total_size_bytes,
                        request_headers = %self.request_headers,
                        response_headers = %response_headers,
                        "Request completed"
                    );
                }
            }
        }

        // Start timing immediately
        let request_start = std::time::Instant::now();

        // Parse request and validate HTTP method
        let (
            ParsedRequest {
                method,
                path,
                request_target,
                headers,
                cookies,
                query_params,
                body,
                body_octets,
            },
            conn_stream,
        ) = match parse_request(req) {
            Ok(parsed) => parsed,
            Err(err) => {
                let status = if let Some(413) = super::body_limit::body_limit_error_status(&err) {
                    write_json_error(
                        res,
                        413,
                        super::body_limit::body_too_large_json(
                            "Request body exceeds configured maximum size",
                        ),
                    );
                    413
                } else if let Some(status) = super::multipart::multipart_error_status(&err) {
                    write_json_error(res, status, super::multipart::multipart_error_json(&err));
                    status
                } else {
                    let status = super::request_target::parse_request_error_status(&err);
                    if status == 414 {
                        write_json_error(
                            res,
                            414,
                            serde_json::json!({
                                "error": "URI Too Long",
                                "message": "Request-target exceeds configured maximum length"
                            }),
                        );
                        414
                    } else {
                        // Reject invalid HTTP methods with 400 Bad Request
                        write_json_error(
                            res,
                            400,
                            serde_json::json!({
                                "error": "Bad Request",
                                "message": format!("Invalid HTTP method: {}", err)
                            }),
                        );
                        400
                    }
                };
                // Unparsed requests count too (method unknown or unread: `_OTHER`, no route).
                super::http_metrics::observe("_OTHER", None, status, request_start.elapsed());
                return Ok(());
            }
        };
        let raw_query = super::request_target::raw_query(&request_target).map(SharedStr::from);

        let tenant_id = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("x-tenant-id"))
            .map(|(_, v)| v.as_str())
            .unwrap_or("");

        // Create a span for this request with key fields
        // Span fields follow the OpenTelemetry HTTP server conventions; `otel.name` becomes
        // "{method} {route}" once the request is routed. The `brrtrouter.*` fields say why a
        // request was refused or failed (see `super::observability`).
        // `BRRTR_REQUEST_SPAN=lean` drops the fields another field or the access log already
        // carries (see `super::access_log`); recording a field the span lacks is a no-op.
        let lean = super::access_log::RequestSpan::global() == super::access_log::RequestSpan::Lean;
        let span = if lean {
            info_span!(
                "http_request",
                otel.name = %method,
                tenant_id = %tenant_id,
                status = tracing::field::Empty,
                duration_ms = tracing::field::Empty,
                "http.request.method" = %method,
                "http.route" = tracing::field::Empty,
                "url.path" = tracing::field::Empty,
                "http.response.status_code" = tracing::field::Empty,
                "error.type" = tracing::field::Empty,
                otel.status_description = tracing::field::Empty,
                "brrtrouter.error.reason" = tracing::field::Empty,
                "brrtrouter.auth.result" = tracing::field::Empty,
                "brrtrouter.auth.schemes" = tracing::field::Empty,
                "brrtrouter.auth.reason" = tracing::field::Empty,
                "brrtrouter.validation.error" = tracing::field::Empty,
                "brrtrouter.hook" = tracing::field::Empty,
            )
        } else {
            info_span!(
                "http_request",
                otel.name = %method,
                method = %method,
                path = %path,
                tenant_id = %tenant_id,
                header_count = headers.len(),
                status = tracing::field::Empty,
                duration_ms = tracing::field::Empty,
                stack_used_kb = tracing::field::Empty,
                "http.request.method" = %method,
                "http.route" = tracing::field::Empty,
                "http.response.status_code" = tracing::field::Empty,
                "error.type" = tracing::field::Empty,
                otel.status_description = tracing::field::Empty,
                "brrtrouter.error.reason" = tracing::field::Empty,
                "brrtrouter.auth.result" = tracing::field::Empty,
                "brrtrouter.auth.schemes" = tracing::field::Empty,
                "brrtrouter.auth.reason" = tracing::field::Empty,
                "brrtrouter.validation.error" = tracing::field::Empty,
                "brrtrouter.hook" = tracing::field::Empty,
            )
        };
        // ADR-0001: never entered. The span is the coroutine's context (may_tracing) for the
        // rest of this connection turn; the dispatcher hands it to the handler coroutine on
        // the HandlerRequest, and RequestLogger records status/duration on drop.
        // Join the caller's trace (W3C traceparent): a BFF hop and the service it calls are one trace.
        if let Some(parent) = super::observability::remote_parent(
            header_value(&headers, "traceparent"),
            header_value(&headers, "tracestate"),
        ) {
            use tracing_opentelemetry::OpenTelemetrySpanExt;
            let _ = span.set_parent(parent);
        }
        let _ctx = may_tracing::set_current(span.clone());

        // Calculate header size (always accurate)
        let header_size_bytes: usize = headers.iter().map(|(k, v)| k.len() + v.len()).sum();

        // Calculate body size using Content-Length header if available
        // This avoids expensive JSON serialization in the hot path
        let body_size_bytes = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.parse::<usize>().ok())
            .unwrap_or(0);

        let total_size_bytes = header_size_bytes + body_size_bytes;

        let sanitizer = default_sanitizer();
        // `BRRTR_ACCESS_LOG`: decided as the request arrives, so an unsampled request never
        // redacts or formats its headers for the log.
        let sampled = super::access_log::AccessLog::global().sample_next(path.as_str());
        let request_headers_log = if sampled {
            sanitizer.headers_for_log(&headers)
        } else {
            String::new()
        };

        // Log incoming request with redacted headers (TooManyHeaders / triage).
        // Secrets (Authorization, Cookie, …) are masked before export to OpenSearch.
        // Field values are evaluated only when DEBUG is enabled for this callsite.
        debug!(
            method = %method,
            path = %path,
            header_count = headers.len(),
            headers = %if sampled {
                std::borrow::Cow::Borrowed(request_headers_log.as_str())
            } else {
                std::borrow::Cow::Owned(sanitizer.headers_for_log(&headers))
            },
            query_params = ?sanitizer.sanitize_params(&query_params),
            cookies = %sanitizer.headers_for_log(&cookies),
            body_size = body.as_ref().map(|v| v.as_object().map(|o| o.len())),
            "Request received"
        );

        // Create request logger that will log completion on drop (RAII pattern)
        // Note: request_id will be set to None initially, updated when dispatch occurs
        // Note: total_size_bytes will be updated after routing if estimate is available
        let mut _request_logger = RequestLogger {
            request_id: None,
            method: method.clone(),
            path: path.clone(),
            start: request_start,
            total_size_bytes,
            http_status: None,
            request_headers: request_headers_log,
            response_headers: None,
            sampled,
            lean,
            span: span.clone(),
            route: None,
            _active: super::http_metrics::ActiveRequest::start(method.as_str()),
        };

        // Apply keep-alive headers early so all responses inherit them.
        // Owned `Box<str>` clone per response — freed with the response, no leak.
        if let Some(ka) = &self.keep_alive_header {
            res.header("Connection: keep-alive");
            res.header(ka.clone());
        }

        // Count every incoming request at top-level (even those short-circuited before dispatch)
        if let Some(metrics) = &self.metrics {
            metrics.inc_top_level_request();
        }

        if method == Method::GET
            && matches!(
                path.as_str(),
                "/health" | "/ready" | "/metrics" | "/openapi.yaml" | "/docs"
            )
        {
            _request_logger.route = Some(path.to_string());
        }
        if method == Method::GET && path == "/health" {
            let status = health_endpoint_status(res);
            _request_logger.record_http_status(status);
            return Ok(());
        }
        if method == Method::GET && path == "/ready" {
            use crate::dispatcher::HeaderVec;
            let outcome = match self.readiness_check.as_ref() {
                None => Ok(()),
                Some(cb) => cb(),
            };
            let (status, body) = match outcome {
                Ok(()) => (200u16, serde_json::json!({ "status": "ready" })),
                Err(msg) => (
                    503u16,
                    serde_json::json!({ "status": "not_ready", "error": msg }),
                ),
            };
            _request_logger.record_http_status(status);
            write_handler_response(res, status, body, false, &HeaderVec::new());
            return Ok(());
        }
        if method == Method::GET && path == "/metrics" {
            if let Some(metrics) = &self.metrics {
                // Get dispatcher for worker pool metrics. ArcSwap is never
                // poisoned — `load` is infallible and lock-free.
                let dispatcher_guard = self.dispatcher.load();
                let dispatcher_ref = Some(&**dispatcher_guard);
                let extra = self
                    .extra_prometheus
                    .as_ref()
                    .map(|arc| arc.as_ref() as &(dyn Fn() -> String + Send + Sync));
                _request_logger.record_http_status(200);
                return metrics_endpoint(
                    res,
                    metrics,
                    self.memory.as_deref(),
                    dispatcher_ref,
                    extra,
                );
            } else {
                _request_logger.respond_json_error(
                    res,
                    404,
                    serde_json::json!({"error": "Not Found", "method": method.to_string(), "path": path}),
                );
                return Ok(());
            }
        }
        if method == Method::GET && path == "/openapi.yaml" {
            let status = if self.spec_path.exists() { 200 } else { 404 };
            _request_logger.record_http_status(status);
            return openapi_endpoint(res, &self.spec_path);
        }
        if method == Method::GET && path == "/docs" {
            if let Some(docs) = &self.doc_files {
                let status = if docs
                    .load("index.html", Some(&json!({ "spec_url": "/openapi.yaml" })))
                    .is_ok()
                {
                    200
                } else {
                    404
                };
                _request_logger.record_http_status(status);
                return swagger_ui_endpoint(res, docs);
            } else {
                _request_logger.respond_json_error(
                    res,
                    404,
                    serde_json::json!({ "error": "Docs not configured" }),
                );
                return Ok(());
            }
        }

        // Application hook (for example a BFF turning its session cookie into the
        // bearer the route's security and the proxied backends expect). It runs
        // after the built-in endpoints and before static files, routing and
        // security, and may answer the request itself.
        let mut headers = headers;
        let mut cookies = cookies;
        let mut query_params = query_params;
        if let Some(hook) = &self.request_hook {
            let cookie_before = header_value(&headers, "cookie").map(str::to_string);
            let had_authorization = header_value(&headers, "authorization").is_some();
            let answer = {
                let mut ctx = super::RequestHookContext {
                    method: &method,
                    path: &path,
                    headers: &mut headers,
                    cookies: &cookies,
                    query: &query_params,
                };
                hook(&mut ctx)
            };
            // Security and handlers read parsed cookies: keep them in step with a
            // Cookie header the hook removed or replaced.
            if header_value(&headers, "cookie") != cookie_before.as_deref() {
                cookies = super::request::parse_cookies(&headers);
            }
            let has_authorization = header_value(&headers, "authorization").is_some();
            let hook_outcome = match (&answer, had_authorization, has_authorization) {
                (Some(answer), _, _) => format!("answered {}", answer.status),
                (None, false, true) => "authorization set".to_string(),
                (None, true, false) => "authorization removed".to_string(),
                (None, _, _) => "continued".to_string(),
            };
            _request_logger
                .span
                .record("brrtrouter.hook", hook_outcome.as_str());
            if let Some(answer) = answer {
                // HEAD gets headers only: a stream answer's receiver is dropped unread (its
                // producer sees the client gone) and the answer is written without a body.
                if let Some(sse_rx) = answer.sse.filter(|_| method != Method::HEAD) {
                    _request_logger.record_http_status(answer.status);
                    _request_logger.record_response_headers(&answer.headers);
                    if let Err(e) =
                        stream_sse(res, conn_stream, answer.status, &answer.headers, sse_rx)
                    {
                        error!(error = %e, "Failed to begin SSE chunked stream");
                        _request_logger.respond_json_error(
                            res,
                            500,
                            json!({"error": "Failed to start event stream"}),
                        );
                    }
                } else {
                    _request_logger.respond_handler(
                        res,
                        answer.status,
                        answer.body,
                        false,
                        &answer.headers,
                        method == Method::HEAD,
                    );
                }
                return Ok(());
            }
        }

        if method == Method::GET {
            if let Some(sf) = &self.static_files {
                let p = path.trim_start_matches('/');
                let p = if p.is_empty() { "index.html" } else { p };
                if let Ok((bytes, ct)) = sf.load(p, None) {
                    res.status_code(200, "OK");
                    // JSF P1: Pre-intern common Content-Type headers to avoid format! allocation
                    if matches!(
                        ct,
                        "text/html"
                            | "text/css"
                            | "application/javascript"
                            | "application/json"
                            | "text/plain"
                            | "application/octet-stream"
                    ) {
                        // Use static string for common types
                        let header = match ct {
                            "text/html" => "Content-Type: text/html",
                            "text/css" => "Content-Type: text/css",
                            "application/javascript" => "Content-Type: application/javascript",
                            "application/json" => "Content-Type: application/json",
                            "text/plain" => "Content-Type: text/plain",
                            "application/octet-stream" => "Content-Type: application/octet-stream",
                            _ => unreachable!(),
                        };
                        res.header(header);
                    } else {
                        // Uncommon MIME — owned header, freed with the response.
                        res.header(format!("Content-Type: {ct}"));
                    }
                    res.body_vec(bytes);
                    _request_logger.record_http_status(200);
                    return Ok(());
                }
            }
        }

        // Determine/accept request id from headers; fallback to generated
        let inbound_req_id = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("x-request-id"))
            .map(|(_, v)| v.as_str())
            .filter(|s| !s.trim().is_empty());
        let canonical_req_id = RequestId::from_header_or_new(inbound_req_id);

        // Router lookup: lock-free ArcSwap load on the request path (PRD Phase 1).
        // No `RwLock::read()` → no reader queuing behind writers, no poison
        // surface. `load()` returns a `Guard<Arc<Router>>` that we auto-deref.
        let route_opt = self.router.load().route(method.clone(), &path);

        // CORS preflight (Fetch standard): an OPTIONS carrying Origin and
        // Access-Control-Request-Method asks whether the actual request may be
        // sent. Specs rarely declare `options` operations, so this used to be a
        // routing miss (404) and every cross-origin request needing a preflight
        // (PUT/PATCH/DELETE, Authorization, a JSON body) failed before it was
        // sent. Answer it from the CORS policy of the route the actual request
        // would hit. Security is not applied - browsers never send credentials on
        // a preflight - and no handler runs. A declared `options` operation still
        // takes the normal path above.
        if route_opt.is_none() && method == Method::OPTIONS {
            let header = |name: &str| {
                headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v.trim().to_string())
            };
            if let (Some(_), Some(acrm)) =
                (header("origin"), header("access-control-request-method"))
            {
                let target = Method::from_bytes(acrm.as_bytes())
                    .ok()
                    .filter(|m| *m != Method::OPTIONS)
                    .and_then(|m| self.router.load().route(m, &path));
                if let Some(mut target) = target {
                    // A preflight matches the route too: its path parameters count like a request's.
                    super::request::note_request_vec(
                        super::request::RequestVec::PathParams,
                        target.path_params.spilled(),
                    );
                    target.query_params = std::mem::take(&mut query_params);
                    // Recorded under the route being pre-flighted.
                    _request_logger.route = Some(target.route.path_pattern.to_string());
                    let req_id = _request_logger
                        .request_id
                        .unwrap_or(canonical_req_id)
                        .to_string();
                    let hr = self
                        .dispatcher
                        .load()
                        .preflight(target, headers, cookies, req_id);
                    write_handler_response(res, hr.status, hr.body, false, &hr.headers);
                    _request_logger.record_http_status(hr.status);
                    return Ok(());
                }
            }
        }
        if let Some(mut route_match) = route_opt {
            super::request::note_request_vec(
                super::request::RequestVec::PathParams,
                route_match.path_params.spilled(),
            );
            // Moved, not cloned: from here on the route match owns the query parameters.
            route_match.query_params = std::mem::take(&mut query_params);
            let query_params = &route_match.query_params;
            {
                let route = route_match.route.path_pattern.to_string();
                _request_logger
                    .span
                    .record("otel.name", format!("{method} {route}").as_str());
                _request_logger.span.record("http.route", route.as_str());
                _request_logger.route = Some(route);
            }

            // Story 12.2: per-route hard cap (schema estimate / x-brrtrouter-body-size-bytes).
            let route_limit = super::body_limit::effective_inbound_body_limit(
                route_match.route.estimated_request_body_bytes,
            );
            let measured_body = body_size_bytes.max(body_octets);
            if super::body_limit::body_exceeds_limit(measured_body, route_limit) {
                write_json_error(
                    res,
                    413,
                    super::body_limit::body_too_large_json(
                        "Request body exceeds route maximum size",
                    ),
                );
                _request_logger.record_http_status(413);
                return Ok(());
            }

            // Update total_size_bytes with estimated body size if Content-Length was not available
            if body_size_bytes == 0 && body.is_some() {
                if let Some(estimated) = route_match.route.estimated_request_body_bytes {
                    _request_logger.total_size_bytes = header_size_bytes + estimated;
                }
            }

            // Perform security validation first
            // JSF P2: Use pre-resolved security (security_lookup) to eliminate per-request
            // HashMap lookups. Falls back to original per-request HashMap lookup if the
            // pre-resolution table wasn't populated (backward-compatible with tests that
            // don't call resolve_security at startup).
            let use_preresolved = self
                .security_lookup
                .get(route_match.handler_name.as_str())
                .map(Arc::clone)
                .filter(|rs| !rs.requirements.is_empty());

            let mut authorized = route_match.route.security.is_empty();
            let mut insufficient_scope = false;
            // Why BRRTRouter could not evaluate a requirement; a provider records its own
            // reason (e.g. token_expired) on the request span while validating.
            let mut auth_reason: Option<String> = None;
            // A reason left by an earlier request on this coroutine must not be taken for this one.
            let _ = crate::security::telemetry::take_refusal_reason();

            // Helper to perform the actual auth check for both pre-resolved and raw paths
            fn validate_requirements(
                requirements: &[Vec<ResolvedSecurityRequirement>],
                sec_req: &SecurityRequest,
                insufficient_scope: &mut bool,
            ) -> bool {
                for req_group in requirements {
                    let mut ok = true;
                    for resolved in req_group {
                        // Each alternative records its own reason: a reason left by an earlier, failed alternative must not
                        // be blamed for this provider's refusal.
                        let _ = crate::security::telemetry::take_refusal_reason();
                        let auth_result = resolved.provider.validate(
                            resolved.scheme.as_ref(),
                            &resolved.scopes,
                            sec_req,
                        );

                        if !auth_result {
                            // Detect insufficient scope for Bearer/OAuth2: token valid but scopes missing
                            match resolved.scheme.as_ref() {
                                SecurityScheme::Http {
                                    scheme: http_scheme,
                                    ..
                                } if http_scheme.eq_ignore_ascii_case("bearer") => {
                                    if resolved.provider.validate(
                                        resolved.scheme.as_ref(),
                                        &[],
                                        sec_req,
                                    ) {
                                        *insufficient_scope = true;
                                    }
                                }
                                SecurityScheme::OAuth2 { .. } => {
                                    if resolved.provider.validate(
                                        resolved.scheme.as_ref(),
                                        &[],
                                        sec_req,
                                    ) {
                                        *insufficient_scope = true;
                                    }
                                }
                                _ => {}
                            }
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        return true;
                    }
                }
                false
            }

            if !route_match.route.security.is_empty() {
                // S1: Security check start
                debug!(
                    handler = %route_match.handler_name,
                    "Security check start"
                );

                let sec_req = SecurityRequest {
                    headers: &headers,
                    query: query_params,
                    cookies: &cookies,
                };

                if let Some(resolved) = use_preresolved {
                    // JSF P2: Pre-resolved path — zero HashMap lookups, already have scheme/provider
                    debug!(
                        handler = %route_match.handler_name,
                        scheme_type = "pre-resolved",
                        "Using pre-resolved security"
                    );

                    if validate_requirements(
                        &resolved.requirements,
                        &sec_req,
                        &mut insufficient_scope,
                    ) {
                        authorized = true;
                    }
                } else {
                    // Fallback: per-request HashMap lookup (original behavior for backward compat)
                    for req in &route_match.route.security {
                        if req.0.is_empty() {
                            continue;
                        }
                        // Each alternative stands alone: neither what an earlier one could not resolve (an undefined
                        // scheme, a missing provider) nor an earlier provider's reason may be reported for this one's
                        // refusal, including when this one fails at lookup before any provider runs.
                        auth_reason = None;
                        let _ = crate::security::telemetry::take_refusal_reason();
                        let mut ok = true;
                        for (scheme_name, scopes) in &req.0 {
                            // S2: Security scheme lookup
                            debug!(
                                scheme_name = %scheme_name,
                                scheme_type = "lookup",
                                "Security scheme lookup"
                            );

                            let scheme = match self.security_schemes.get(scheme_name.as_str()) {
                                Some(s) => s,
                                None => {
                                    warn!(
                                        handler = %route_match.handler_name,
                                        scheme_name = %scheme_name,
                                        "Security scheme not found"
                                    );
                                    auth_reason = Some(format!("scheme_undefined: {scheme_name}"));
                                    ok = false;
                                    break;
                                }
                            };

                            // S3: Provider lookup
                            let provider = match self.security_providers.get(scheme_name.as_str()) {
                                Some(p) => p,
                                None => {
                                    warn!(
                                        handler = %route_match.handler_name,
                                        scheme_name = %scheme_name,
                                        "Security provider not found"
                                    );
                                    auth_reason = Some(format!("provider_missing: {scheme_name}"));
                                    ok = false;
                                    break;
                                }
                            };

                            // S4: Provider validation start
                            debug!(
                                provider_type = %scheme_name,
                                scopes = ?scopes,
                                "Provider validation start"
                            );

                            // Measure authentication/authorization performance
                            let auth_start = std::time::Instant::now();
                            // Each alternative records its own reason: a reason left by an earlier, failed alternative must not
                            // be blamed for this provider's refusal.
                            let _ = crate::security::telemetry::take_refusal_reason();
                            let auth_result = provider.validate(scheme, scopes, &sec_req);
                            let auth_duration = auth_start.elapsed();

                            // Log slow authentication
                            if auth_duration > Duration::from_millis(100) {
                                warn!(
                                    provider_type = %scheme_name,
                                    duration_ms = auth_duration.as_millis(),
                                    success = auth_result,
                                    "Slow authentication detected"
                                );
                            } else {
                                // Per-auth-request; demoted to debug (PRD 2.2).
                                debug!(
                                    provider_type = %scheme_name,
                                    duration_us = auth_duration.as_micros(),
                                    success = auth_result,
                                    "Authentication completed"
                                );
                            }

                            if !auth_result {
                                // Detect insufficient scope for Bearer/OAuth2
                                match scheme {
                                    SecurityScheme::Http {
                                        scheme: http_scheme,
                                        ..
                                    } if http_scheme.eq_ignore_ascii_case("bearer") => {
                                        if provider.validate(scheme, &[], &sec_req) {
                                            insufficient_scope = true;
                                        }
                                    }
                                    SecurityScheme::OAuth2 { .. } => {
                                        if provider.validate(scheme, &[], &sec_req) {
                                            insufficient_scope = true;
                                        }
                                    }
                                    _ => {}
                                }
                                ok = false;
                                break;
                            }
                        }
                        if ok {
                            authorized = true;
                            break;
                        }
                    }
                }
            }

            if !route_match.route.security.is_empty() {
                let mut schemes: Vec<&str> = route_match
                    .route
                    .security
                    .iter()
                    .flat_map(|req| req.0.keys().map(String::as_str))
                    .collect();
                schemes.sort_unstable();
                schemes.dedup();
                let span = &_request_logger.span;
                span.record("brrtrouter.auth.schemes", schemes.join(",").as_str());
                span.record(
                    "brrtrouter.auth.result",
                    if authorized {
                        "allowed"
                    } else if insufficient_scope {
                        "insufficient_scope"
                    } else {
                        "denied"
                    },
                );
                if let Some(reason) = auth_reason.as_deref() {
                    span.record("brrtrouter.auth.reason", reason);
                }
            }
            if !authorized {
                // Why, as one fixed token: the provider's own reason when it gave one (token_expired,
                // key_not_found, invalid_audience, ...), else what the router itself found.
                let provider_reason = crate::security::telemetry::take_refusal_reason();
                let refusal: &'static str = if insufficient_scope {
                    "insufficient_scope"
                } else if let Some(reason) = provider_reason {
                    reason
                } else {
                    match auth_reason.as_deref() {
                        Some(r) if r.starts_with("scheme_undefined") => "scheme_undefined",
                        Some(r) if r.starts_with("provider_missing") => "provider_missing",
                        _ => "invalid_credentials",
                    }
                };
                if let Some(metrics) = &self.metrics {
                    metrics.inc_auth_failure();
                    metrics.inc_auth_failure_reason(refusal);
                }

                let status = if insufficient_scope { 403 } else { 401 };
                let title = if status == 403 {
                    "Forbidden"
                } else {
                    "Unauthorized"
                };
                let detail = if status == 403 {
                    "Insufficient scope or permissions"
                } else {
                    "Missing or invalid credentials"
                };

                // S7: Validation failed (401) or S8: Insufficient scope (403)
                if status == 403 {
                    // S8: Insufficient scope (403)
                    warn!(
                        method = %method,
                        path = %path,
                        handler = %route_match.handler_name,
                        status = 403,
                        reason = "insufficient_scope",
                        "Insufficient scope (403 forbidden)"
                    );
                } else {
                    // S7: Validation failed (401)
                    warn!(
                        method = %method,
                        path = %path,
                        handler = %route_match.handler_name,
                        status = 401,
                        reason = refusal,
                        "Authentication failed (401 unauthorized)"
                    );
                }

                let debug = std::env::var("BRRTR_DEBUG_VALIDATION")
                    .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                    .unwrap_or(false);

                if status == 401 {
                    res.header("WWW-Authenticate: Bearer error=\"invalid_token\"");
                } else {
                    res.header("WWW-Authenticate: Bearer error=\"insufficient_scope\"");
                }
                let mut body = serde_json::json!({
                    "type": "about:blank",
                    "title": title,
                    "status": status,
                    "detail": detail
                });
                if debug {
                    if let Some(map) = body.as_object_mut() {
                        map.insert("method".to_string(), json!(method.to_string()));
                        map.insert("path".to_string(), json!(path));
                        map.insert(
                            "handler".to_string(),
                            // Convert Arc<str> to &str for JSON serialization
                            json!(route_match.route.handler_name.as_ref()),
                        );
                    }
                }
                _request_logger.respond_json_error(res, status as u16, body);
                return Ok(());
            } else {
                // S6: Validation success — per-request, demoted to debug (PRD 2.2).
                debug!(
                    method = %method,
                    path = %path,
                    handler = %route_match.handler_name,
                    "Authentication success"
                );
            }

            // Story 12.4: required query/header/path params after auth (P6), before handler.
            if let Err(fields) = super::param_validation::validate_route_parameters(
                &route_match.route.parameters,
                &route_match.path_params,
                &route_match.query_params,
                &headers,
                &cookies,
            ) {
                warn!(
                    method = %method,
                    path = %path,
                    handler = %route_match.handler_name,
                    field_count = fields.len(),
                    "Parameter validation failed"
                );
                _request_logger.respond_json_error(
                    res,
                    400,
                    super::param_validation::param_validation_error_json(&fields),
                );
                return Ok(());
            }

            // V1a: Content-Type enforcement (415 Unsupported Media Type)
            //
            // If the request carries a body, the client's Content-Type must be
            // one of the content types the operation declared in
            // `requestBody.content` (e.g. `application/json`). An operation that
            // declares only `application/json` will reject `multipart/form-data`
            // here before any further processing, closing the multipart
            // fabrication bypass that previously produced empty `{}` bodies.
            //
            // Empty bodies (body_size_bytes == 0) skip this check — they are
            // handled by the "V2: Required body missing" step below.
            //
            // Operations with no `requestBody` declared
            // (`request_content_types.is_empty()`) are not affected, to preserve
            // backward-compatible behavior for GET / DELETE with accidental bodies.
            if body_size_bytes > 0 && !route_match.route.request_content_types.is_empty() {
                let client_content_type = headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-type"))
                    .map(|(_, v)| {
                        crate::server::request::primary_content_type(v.as_str())
                            .to_ascii_lowercase()
                    })
                    .unwrap_or_default();
                if !client_content_type.is_empty() {
                    let declared = &route_match.route.request_content_types;
                    let accepted = declared.iter().any(|d| {
                        crate::server::request::primary_content_type(d)
                            .eq_ignore_ascii_case(client_content_type.as_str())
                    });
                    if !accepted {
                        warn!(
                            method = %method,
                            path = %path,
                            handler = %route_match.handler_name,
                            client_content_type = %client_content_type,
                            declared = ?declared,
                            "Unsupported Media Type"
                        );
                        // Advertise the accepted types via the `Accept-Post` header
                        // (RFC 7231 §6.5.13 uses Accept-Post to indicate media types
                        // accepted by the resource for POST — we include it on all
                        // methods as a diagnostic aid for clients).
                        let accept_post = declared.join(", ");
                        res.header(format!("Accept-Post: {accept_post}"));
                        _request_logger.respond_json_error(
                            res,
                            415,
                            json!({
                                "error": "Unsupported Media Type",
                                "message": format!(
                                    "Content-Type '{client_content_type}' not declared by this operation; accepted: {accept_post}"
                                ),
                                "accepted": declared,
                            }),
                        );
                        return Ok(());
                    }
                }
            }

            // V2: Required body missing
            if route_match.route.request_body_required && body.is_none() {
                let expected_content_type = "application/json";
                warn!(
                    method = %method,
                    path = %path,
                    handler = %route_match.handler_name,
                    expected_content_type = %expected_content_type,
                    "Required body missing"
                );
                _request_logger.respond_json_error(
                    res,
                    400,
                    json!({"error": "Request body required"}),
                );
                return Ok(());
            }

            // V1 & V3: Request validation start and failure
            if let (Some(schema), Some(body_val)) = (&route_match.route.request_schema, &body) {
                // V1: Request validation start (schema is operation requestBody, not necessarily #/components/schemas/*)
                let schema_path = "(operation requestBody)";
                // Avoid allocating `Vec<String>` for `required` on every request — log the raw JSON slice only at DEBUG.
                debug!(
                    handler = %route_match.handler_name,
                    schema_present = true,
                    required = ?schema.get("required"),
                    "Request validation start"
                );

                // Use cached validator instead of compiling on every request
                let compiled = match self.validator_cache.get_or_compile_for_route(
                    &route_match.route,
                    "request",
                    None,
                    schema,
                ) {
                    Some(v) => v,
                    None => {
                        // Schema compilation failed - a server configuration error. The validator
                        // cache logs it once per schema and counts every lookup
                        // (brrtrouter_schema_compile_failures_total), so not at ERROR per request.
                        debug!(handler = %route_match.handler_name, "Request schema does not compile; answering 500");
                        _request_logger.respond_json_error(
                            res,
                            500,
                            serde_json::json!({
                                "error": "Internal Server Error",
                                "message": "Request schema configuration error"
                            }),
                        );
                        return Ok(());
                    }
                };
                // Valid bodies: `is_valid` avoids constructing error iterators/objects (jsonschema docs).
                // Invalid: collect up to MAX_JSON_SCHEMA_ERRORS — pathological bodies cannot burn unbounded CPU.
                if !compiled.is_valid(body_val) {
                    // V3: Schema validation failed
                    let error_details: Vec<String> = compiled
                        .iter_errors(body_val)
                        .take(MAX_JSON_SCHEMA_ERRORS)
                        .map(|e| e.to_string())
                        .collect();
                    let invalid_fields: Vec<String> = error_details
                        .iter()
                        .filter_map(|e| {
                            // Extract field names from error messages
                            e.split('\'').nth(1).map(String::from)
                        })
                        .collect();

                    warn!(
                        method = %method,
                        path = %path,
                        handler = %route_match.handler_name,
                        errors = ?error_details,
                        schema_path = %schema_path,
                        invalid_fields = ?invalid_fields,
                        "Request schema validation failed"
                    );
                    _request_logger.span.record(
                        "brrtrouter.validation.error",
                        super::observability::truncate(error_details.join("; ")).as_str(),
                    );

                    _request_logger.respond_json_error(
                        res,
                        400,
                        json!({"error": "Request validation failed", "details": error_details}),
                    );
                    return Ok(());
                }
            }
            let is_sse = route_match.route.sse;
            // The route match (and the request's headers, cookies and body) move to the
            // dispatcher; the response checks below need only the route.
            let route = Arc::clone(&route_match.route);
            // Ensure RequestLogger has the request_id for completion logs
            if _request_logger.request_id.is_none() {
                _request_logger.request_id = Some(canonical_req_id);
            }

            let dispatch_started = std::time::Instant::now();
            let handler_response = {
                // Lock-free dispatcher load (PRD Phase 1).
                let dispatcher = self.dispatcher.load();
                // Determine or generate request id to pass into dispatcher
                let req_id = _request_logger.request_id.unwrap_or(canonical_req_id);
                // Extract JWT claims if available (moved here to ensure it's in scope)
                let jwt_claims = if !route_match.route.security.is_empty() {
                    let sec_req = SecurityRequest {
                        headers: &headers,
                        query: &route_match.query_params,
                        cookies: &cookies,
                    };
                    route_match.route.security.iter().find_map(|requirement| {
                        requirement.0.iter().find_map(|(scheme_name, _)| {
                            if let Some(provider) = self.security_providers.get(scheme_name) {
                                if let Some(scheme) = self.security_schemes.get(scheme_name) {
                                    provider.extract_claims(scheme, &sec_req)
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        })
                    })
                } else {
                    None
                };

                dispatcher.dispatch_with_id(
                    route_match,
                    body,
                    headers,
                    cookies,
                    req_id,
                    jwt_claims,
                    raw_query,
                )
            };
            match handler_response {
                Some(hr) => {
                    let mut headers = hr.headers;
                    // Server-Timing `app`: the handler's own time (see server_timing).
                    super::server_timing::record(&mut headers, "app", dispatch_started.elapsed());
                    // Always echo X-Request-ID on the response if we have one
                    // JSF P2: Use Arc::from for header names (O(1) clone, no allocation)
                    if let Some(ref rid) = _request_logger.request_id {
                        headers.push((
                            Arc::from("x-request-id"),
                            SharedStr::from_fmt(format_args!("{rid}")),
                        ));
                    }
                    let has_content_type = headers
                        .iter()
                        .any(|(k, _)| k.eq_ignore_ascii_case("content-type"));
                    if response_status_allows_body(hr.status) && !has_content_type {
                        if let Some(ct) = route.content_type_str_for(hr.status) {
                            // JSF P2: Use Arc::from for header names (O(1) clone, no allocation)
                            headers.push((Arc::from("content-type"), SharedStr::from(ct)));
                        }
                    }
                    // Epic 13.4: HttpFile / format:binary — do not JSON-schema-validate raw bodies.
                    // Epic 13.7: live SSE carries events on `hr.sse`, not JSON `hr.body`.
                    // A proxied downstream JSON body (`proxy_untyped` with pass-through on) is text written
                    // as it came; when it is checked, it is parsed for the check only.
                    let raw_json = super::response::has_raw_body_encoding(
                        &headers,
                        super::response::RAW_BODY_ENCODING_JSON,
                    );
                    let skip_response_schema = hr.sse.is_some()
                        || is_sse
                        || super::response::has_raw_body_encoding(
                            &headers,
                            super::response::RAW_BODY_ENCODING_BASE64,
                        )
                        || headers.iter().any(|(k, v)| {
                            k.eq_ignore_ascii_case("content-type")
                                && !v.to_ascii_lowercase().contains("json")
                                && headers
                                    .iter()
                                    .any(|(dk, _)| dk.eq_ignore_ascii_case("content-disposition"))
                        });
                    if let Some(schema) =
                        if response_status_allows_body(hr.status) && !skip_response_schema {
                            response_body_schema_for_status(&route, hr.status)
                        } else {
                            None
                        }
                    {
                        // ADR 006: full (default), sample:<rate> or off; an operation can force full.
                        let mode = if route.validate_proxied_response {
                            super::response_validation::ResponseValidation::Full
                        } else {
                            super::response_validation::ResponseValidation::global()
                        };
                        if !mode.should_check(&route.handler_name) {
                            super::response_validation::record_skipped(&route.handler_name);
                        } else if let Some(compiled) = self
                            .validator_cache
                            .get_or_compile_for_route(&route, "response", Some(hr.status), schema)
                        {
                            // V6: Response validation start
                            debug!(
                                handler = %route.handler_name,
                                status = hr.status,
                                schema_present = true,
                                "Response validation start"
                            );
                            let parsed;
                            let checked: Result<&serde_json::Value, ()> = if raw_json {
                                match hr.body.as_str().map(serde_json::from_str) {
                                    Some(Ok(v)) => {
                                        parsed = v;
                                        Ok(&parsed)
                                    }
                                    _ => Err(()),
                                }
                            } else {
                                Ok(&hr.body)
                            };
                            let error_details: Option<Vec<String>> = match checked {
                                Err(()) => {
                                    Some(vec!["the downstream body is not JSON".to_string()])
                                }
                                Ok(v) if compiled.is_valid(v) => None,
                                Ok(v) => Some(
                                    compiled
                                        .iter_errors(v)
                                        .take(MAX_JSON_SCHEMA_ERRORS)
                                        .map(|e| e.to_string())
                                        .collect(),
                                ),
                            };
                            match error_details {
                                None => super::response_validation::record_ok(&route.handler_name),
                                Some(error_details) => {
                                    // V7: Response validation failed
                                    super::response_validation::record_mismatch(
                                        &route.handler_name,
                                    );
                                    if mode.enforces() {
                                        error!(
                                            handler = %route.handler_name,
                                            status = hr.status,
                                            errors = ?error_details,
                                            schema_path = "(operation response schema)",
                                            "Response validation failed"
                                        );
                                        _request_logger.respond_json_error(
                                            res,
                                            500,
                                            json!({"error": "Response validation failed", "details": error_details}),
                                        );
                                        return Ok(());
                                    }
                                    // Sampled: the response goes out; the mismatch is counted, and logged once
                                    // per route and status per window.
                                    if super::observability::first_in_window(&format!(
                                        "response-validation {} {}",
                                        route.handler_name, hr.status
                                    )) {
                                        warn!(
                                            handler = %route.handler_name,
                                            status = hr.status,
                                            errors = ?error_details,
                                            "Response validation mismatch (sampled; response sent)"
                                        );
                                    }
                                }
                            }
                        }
                    }
                    let omit_body = method == Method::HEAD;
                    // HEAD gets headers only: a live stream's receiver is dropped unread.
                    if let Some(sse_rx) = hr.sse.filter(|_| !omit_body) {
                        // Epic 13.7: live flush text/event-stream via chunked encoding.
                        _request_logger.record_http_status(hr.status);
                        _request_logger.record_response_headers(&headers);
                        if let Err(e) = stream_sse(res, conn_stream, hr.status, &headers, sse_rx) {
                            error!(error = %e, "Failed to begin SSE chunked stream");
                            _request_logger.respond_json_error(
                                res,
                                500,
                                json!({"error": "Failed to start event stream"}),
                            );
                        }
                    } else {
                        // An x-sse route can answer without a stream (a proxied downstream error, a
                        // refusal): a Content-Type of its own other than text/event-stream wins over
                        // the route's event-stream framing. Buffered event bodies keep it.
                        let is_sse = is_sse && !declares_other_content_type(&headers);
                        _request_logger
                            .respond_handler(res, hr.status, hr.body, is_sse, &headers, omit_body);
                        // Keep conn_stream borrow scoped; unused for buffered responses.
                        let _ = conn_stream;
                    }
                }
                None => {
                    _request_logger.respond_json_error(
                        res,
                        500,
                        serde_json::json!({
                            "error": "Handler failed or not registered",
                            "method": method.to_string(),
                            "path": path
                        }),
                    );
                }
            }
        } else {
            _request_logger.respond_json_error(
                res,
                404,
                serde_json::json!({"error": "Not Found", "method": method.to_string(), "path": path}),
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod profiler_archive_tests {
    use super::render_profiler_archive;

    #[test]
    fn omitted_before_any_attempt() {
        let mut body = String::new();
        render_profiler_archive(&mut body, 0, 0);
        assert!(body.is_empty());
    }

    #[test]
    fn renders_both_outcomes_once_attempted() {
        let mut body = String::new();
        render_profiler_archive(&mut body, 0, 3);
        assert_eq!(
            body,
            "# HELP microscaler_profiler_archive_total Cloud Profiler agent profiles written to the archive bucket, by outcome\n\
             # TYPE microscaler_profiler_archive_total counter\n\
             microscaler_profiler_archive_total{outcome=\"ok\"} 0\n\
             microscaler_profiler_archive_total{outcome=\"failed\"} 3\n"
        );
        let mut body = String::new();
        render_profiler_archive(&mut body, 7, 0);
        assert!(body.contains("microscaler_profiler_archive_total{outcome=\"ok\"} 7\n"));
        assert!(body.contains("microscaler_profiler_archive_total{outcome=\"failed\"} 0\n"));
    }
}
