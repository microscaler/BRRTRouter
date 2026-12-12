use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use dashmap::DashMap;

use super::Middleware;
use crate::dispatcher::{HandlerRequest, HandlerResponse};

/// Histogram buckets for latency tracking (in seconds)
/// Buckets: 1ms, 5ms, 10ms, 50ms, 100ms, 500ms, 1s, 5s, 10s, +Inf
const HISTOGRAM_BUCKETS: &[f64] = &[0.001, 0.005, 0.01, 0.05, 0.1, 0.5, 1.0, 5.0, 10.0];

/// Default soft cap on distinct path keys in [`MetricsMiddleware::path_metrics`]
/// / [`status_metrics`]. Overridable via `BRRTR_METRICS_PATH_MAX`. (PRD Phase 0.3.)
///
/// In normal BRRTRouter use the key cardinality is already bounded by the
/// number of registered route patterns (Router gives the dispatcher the
/// `path_pattern`, not the raw URL). This cap is defense-in-depth against
/// misconfigured callers that record raw URLs.
const DEFAULT_PATH_METRICS_CAP: usize = 4096;

/// Overflow bucket label used once the path-metrics soft cap is exceeded.
/// Exposed on `/metrics` as `path="__other"` on the per-path series.
pub(crate) const PATH_OVERFLOW_LABEL: &str = "__other";

/// Histogram metric for tracking request duration distribution
struct HistogramMetric {
    /// Bucket counts (one per bucket + one for +Inf)
    buckets: Vec<AtomicU64>,
    /// Sum of all observed values
    sum: AtomicU64,
    /// Total count of observations
    count: AtomicU64,
}

impl HistogramMetric {
    fn new() -> Self {
        let mut buckets = Vec::with_capacity(HISTOGRAM_BUCKETS.len() + 1);
        for _ in 0..=HISTOGRAM_BUCKETS.len() {
            buckets.push(AtomicU64::new(0));
        }
        Self {
            buckets,
            sum: AtomicU64::new(0),
            count: AtomicU64::new(0),
        }
    }

    /// Record a duration observation (in seconds)
    fn observe(&self, duration_secs: f64) {
        // Find the appropriate bucket
        let bucket_idx = HISTOGRAM_BUCKETS
            .iter()
            .position(|&b| duration_secs <= b)
            .unwrap_or(HISTOGRAM_BUCKETS.len());

        // Increment all buckets from this one to +Inf (cumulative histogram)
        for i in bucket_idx..self.buckets.len() {
            self.buckets[i].fetch_add(1, Ordering::Relaxed);
        }

        // Update sum and count
        let duration_nanos = (duration_secs * 1_000_000_000.0) as u64;
        self.sum.fetch_add(duration_nanos, Ordering::Relaxed);
        self.count.fetch_add(1, Ordering::Relaxed);
    }

    /// Get bucket counts for Prometheus export
    fn get_buckets(&self) -> Vec<u64> {
        self.buckets
            .iter()
            .map(|b| b.load(Ordering::Relaxed))
            .collect()
    }

    /// Get sum in nanoseconds
    fn get_sum_ns(&self) -> u64 {
        self.sum.load(Ordering::Relaxed)
    }

    /// Get total count
    fn get_count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }
}

/// Per-path metrics tracking
#[derive(Default)]
struct PathMetrics {
    count: AtomicUsize,
    total_latency_ns: AtomicU64,
    max_latency_ns: AtomicU64,
    min_latency_ns: AtomicU64,
}

impl PathMetrics {
    fn new() -> Self {
        Self {
            count: AtomicUsize::new(0),
            total_latency_ns: AtomicU64::new(0),
            max_latency_ns: AtomicU64::new(0),
            min_latency_ns: AtomicU64::new(u64::MAX), // Start high for min
        }
    }

    fn record(&self, latency_ns: u64) {
        self.count.fetch_add(1, Ordering::Relaxed);
        self.total_latency_ns
            .fetch_add(latency_ns, Ordering::Relaxed);

        // Update max
        let mut current_max = self.max_latency_ns.load(Ordering::Relaxed);
        while latency_ns > current_max {
            match self.max_latency_ns.compare_exchange_weak(
                current_max,
                latency_ns,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(x) => current_max = x,
            }
        }

        // Update min
        let mut current_min = self.min_latency_ns.load(Ordering::Relaxed);
        while latency_ns < current_min {
            match self.min_latency_ns.compare_exchange_weak(
                current_min,
                latency_ns,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(x) => current_min = x,
            }
        }
    }
}

/// Middleware for collecting Prometheus-compatible metrics
///
/// Tracks request counts, latency, stack usage, authentication failures, and (when linked from
/// [`CorsMiddleware::with_metrics_sink`](crate::middleware::CorsMiddleware::with_metrics_sink))
/// CORS denial counters.
/// Uses lock-free concurrent data structures (DashMap) for high-throughput scenarios.
///
/// Metrics collected:
/// - Total request count (with status code labels)
/// - Active requests (concurrent in-flight requests)
/// - Request duration histogram (for percentile calculations)
/// - Average latency (request processing time)
/// - Stack size and usage (for coroutine monitoring)
/// - Top-level request count (non-handler requests like /health, /metrics)
/// - Authentication failure count
/// - CORS: `brrtrouter_cors_origin_rejections_total`, `brrtrouter_cors_preflight_denials_total`,
///   `brrtrouter_cors_route_disabled_total`
///   (incremented by [`CorsMiddleware`](crate::middleware::CorsMiddleware) via [`inc_cors_origin_rejection`](MetricsMiddleware::inc_cors_origin_rejection),
///   [`inc_cors_preflight_denial`](MetricsMiddleware::inc_cors_preflight_denial), and [`inc_cors_route_disabled`](MetricsMiddleware::inc_cors_route_disabled))
/// - Per-path metrics (count, latency, min/max)
///
/// ## Performance Optimizations
///
/// This middleware uses sharded lock-free data structures (DashMap) instead of
/// traditional `RwLock<HashMap>` to reduce lock contention under high concurrency.
/// Each path's metrics are stored as atomic counters, allowing concurrent updates
/// without blocking. This design handles 5k+ requests per second efficiently.
pub struct MetricsMiddleware {
    request_count: AtomicUsize,
    total_latency_ns: AtomicU64,
    stack_size: AtomicUsize,
    used_stack: AtomicUsize,
    top_level_requests: AtomicUsize,
    auth_failures: AtomicUsize,
    /// Refused requests by reason (lock-free, per service).
    auth_failure_reasons: crate::security::telemetry::RefusalCounters,
    /// Active requests currently being processed (incremented on start, decremented on completion)
    active_requests: AtomicI64,
    /// Per-path metrics for detailed monitoring (lock-free concurrent map)
    path_metrics: Arc<DashMap<String, Arc<PathMetrics>>>,
    /// Per-(path, status) request counts for status code tracking (lock-free concurrent map)
    status_metrics: Arc<DashMap<(String, u16), AtomicUsize>>,
    /// Soft cap on distinct path keys across `path_metrics` and `status_metrics`
    /// (PRD Phase 0.3). Novel paths beyond this are folded into the
    /// [`PATH_OVERFLOW_LABEL`] bucket rather than inserting new keys. A value
    /// of `0` disables the cap.
    path_cap: usize,
    /// O(1) live counter of distinct `path_metrics` keys. Used for the cap
    /// check on the miss path — avoids `DashMap::len()` which scans all shards.
    /// Incremented only when we actually insert a new key.
    path_count: AtomicUsize,
    /// Same for `status_metrics`.
    status_path_count: AtomicUsize,
    /// Count of requests that landed in the overflow bucket (PRD Phase 0.3).
    /// Exposed on `/metrics` as `brrtrouter_metrics_path_overflow_total`.
    path_overflow_total: AtomicU64,
    /// Histogram for request duration (for percentile calculations)
    duration_histogram: Arc<HistogramMetric>,
    /// Connection close events (client disconnects, timeouts, etc.)
    connection_closes: AtomicUsize,
    /// Connection errors (broken pipe, reset, etc.)
    connection_errors: AtomicUsize,
    /// CORS: `Origin` failed validation (403 before handler)
    cors_origin_rejections: AtomicUsize,
    /// CORS: preflight denied (invalid method / header after origin OK)
    cors_preflight_denials: AtomicUsize,
    /// CORS: route has `x-cors: false` / [`RouteCorsPolicy::Disabled`](crate::middleware::RouteCorsPolicy::Disabled) — one increment per request (no CORS headers)
    cors_route_disabled: AtomicUsize,
    /// Rate-limit sheds (429) from [`RateLimitMiddleware`](crate::middleware::RateLimitMiddleware)
    rate_limit_sheds: AtomicUsize,
    /// Handler wait deadline timeouts (504) — Epic 13.6
    handler_deadline_timeouts: AtomicUsize,
    /// Responses gzip-compressed by CompressionMiddleware (Epic 13.8).
    compression_responses: AtomicUsize,
}

/// Default initialization for metrics middleware
///
/// Creates a new instance with all atomic counters set to zero.
/// Equivalent to `MetricsMiddleware::new()`.
impl Default for MetricsMiddleware {
    /// Create a metrics middleware with zeroed counters
    ///
    /// All metrics start at zero and increment as requests are processed.
    fn default() -> Self {
        let path_cap = std::env::var("BRRTR_METRICS_PATH_MAX")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(DEFAULT_PATH_METRICS_CAP);
        Self {
            request_count: AtomicUsize::new(0),
            total_latency_ns: AtomicU64::new(0),
            stack_size: AtomicUsize::new(0),
            used_stack: AtomicUsize::new(0),
            top_level_requests: AtomicUsize::new(0),
            auth_failures: AtomicUsize::new(0),
            auth_failure_reasons: crate::security::telemetry::RefusalCounters::default(),
            active_requests: AtomicI64::new(0),
            path_metrics: Arc::new(DashMap::new()),
            status_metrics: Arc::new(DashMap::new()),
            path_cap,
            path_count: AtomicUsize::new(0),
            status_path_count: AtomicUsize::new(0),
            path_overflow_total: AtomicU64::new(0),
            duration_histogram: Arc::new(HistogramMetric::new()),
            connection_closes: AtomicUsize::new(0),
            connection_errors: AtomicUsize::new(0),
            cors_origin_rejections: AtomicUsize::new(0),
            cors_preflight_denials: AtomicUsize::new(0),
            cors_route_disabled: AtomicUsize::new(0),
            rate_limit_sheds: AtomicUsize::new(0),
            handler_deadline_timeouts: AtomicUsize::new(0),
            compression_responses: AtomicUsize::new(0),
        }
    }
}

impl MetricsMiddleware {
    /// Create a new metrics middleware with all counters initialized to zero
    pub fn new() -> Self {
        Self::default()
    }

    /// Get the total number of requests processed
    pub fn request_count(&self) -> usize {
        self.request_count.load(Ordering::Relaxed)
    }

    /// Calculate the average request latency
    ///
    /// Returns the mean processing time across all requests.
    /// Returns zero duration if no requests have been processed yet.
    pub fn average_latency(&self) -> Duration {
        let count = self.request_count.load(Ordering::Relaxed) as u64;
        if count == 0 {
            Duration::from_nanos(0)
        } else {
            Duration::from_nanos(self.total_latency_ns.load(Ordering::Relaxed) / count)
        }
    }

    /// Get coroutine stack size and peak usage
    ///
    /// # Returns
    ///
    /// A tuple of `(total_stack_size, peak_used_stack)`
    pub fn stack_usage(&self) -> (usize, usize) {
        (
            self.stack_size.load(Ordering::Relaxed),
            self.used_stack.load(Ordering::Relaxed),
        )
    }

    /// Increment the top-level request counter
    ///
    /// Call this for infrastructure endpoints like `/health`, `/metrics`, `/docs`
    /// that don't go through the handler dispatch system.
    pub fn inc_top_level_request(&self) {
        self.top_level_requests.fetch_add(1, Ordering::Relaxed);
    }

    /// Get the total number of top-level requests
    ///
    /// Top-level requests are those that bypass the handler system
    /// (e.g., health checks, metrics endpoints, static files).
    pub fn top_level_request_count(&self) -> usize {
        self.top_level_requests.load(Ordering::Relaxed)
    }

    /// Increment the authentication failure counter
    pub fn inc_auth_failure(&self) {
        self.auth_failures.fetch_add(1, Ordering::Relaxed);
    }

    /// Count one refused request under its reason (see `security::telemetry::REASONS`).
    pub fn inc_auth_failure_reason(&self, reason: &str) {
        self.auth_failure_reasons.count(reason);
    }

    /// Refused requests by reason.
    #[must_use]
    pub fn auth_failure_reasons(&self) -> &crate::security::telemetry::RefusalCounters {
        &self.auth_failure_reasons
    }

    /// Get the total number of authentication failures
    pub fn auth_failures(&self) -> usize {
        self.auth_failures.load(Ordering::Relaxed)
    }

    /// Increment the connection close counter
    pub fn inc_connection_close(&self) {
        self.connection_closes.fetch_add(1, Ordering::Relaxed);
    }

    /// Get the total number of connection closes
    pub fn connection_closes(&self) -> usize {
        self.connection_closes.load(Ordering::Relaxed)
    }

    /// Increment the connection error counter
    pub fn inc_connection_error(&self) {
        self.connection_errors.fetch_add(1, Ordering::Relaxed);
    }

    /// Get the total number of connection errors
    pub fn connection_errors(&self) -> usize {
        self.connection_errors.load(Ordering::Relaxed)
    }

    /// Increment the CORS origin rejection counter (Prometheus: `brrtrouter_cors_origin_rejections_total`).
    ///
    /// Called from [`CorsMiddleware`](crate::middleware::CorsMiddleware) when a request has an
    /// `Origin` that fails validation (`403` before the handler).
    pub fn inc_cors_origin_rejection(&self) {
        self.cors_origin_rejections.fetch_add(1, Ordering::Relaxed);
    }

    /// Current total for `brrtrouter_cors_origin_rejections_total`.
    #[must_use]
    pub fn cors_origin_rejections(&self) -> usize {
        self.cors_origin_rejections.load(Ordering::Relaxed)
    }

    /// Increment the CORS preflight denial counter (Prometheus: `brrtrouter_cors_preflight_denials_total`).
    ///
    /// Called when `OPTIONS` preflight is recognized but the requested method or header is not
    /// permitted (`403` after the origin was accepted).
    pub fn inc_cors_preflight_denial(&self) {
        self.cors_preflight_denials.fetch_add(1, Ordering::Relaxed);
    }

    /// Current total for `brrtrouter_cors_preflight_denials_total`.
    #[must_use]
    pub fn cors_preflight_denials(&self) -> usize {
        self.cors_preflight_denials.load(Ordering::Relaxed)
    }

    /// Increment the CORS per-route disabled counter (Prometheus: `brrtrouter_cors_route_disabled_total`).
    ///
    /// Called when a request matches a route with CORS turned off (`x-cors: false`); the response
    /// deliberately omits CORS headers (not a denial).
    pub fn inc_cors_route_disabled(&self) {
        self.cors_route_disabled.fetch_add(1, Ordering::Relaxed);
    }

    /// Current total for `brrtrouter_cors_route_disabled_total`.
    #[must_use]
    pub fn cors_route_disabled(&self) -> usize {
        self.cors_route_disabled.load(Ordering::Relaxed)
    }

    /// Increment rate-limit shed counter (called by [`RateLimitMiddleware`](crate::middleware::RateLimitMiddleware)).
    pub fn inc_rate_limit_shed(&self) {
        self.rate_limit_sheds.fetch_add(1, Ordering::Relaxed);
    }

    /// Total rate-limit sheds (429 before handler).
    #[must_use]
    pub fn rate_limit_sheds(&self) -> usize {
        self.rate_limit_sheds.load(Ordering::Relaxed)
    }

    /// Increment handler-deadline timeout counter (504).
    pub fn inc_handler_deadline_timeout(&self) {
        self.handler_deadline_timeouts
            .fetch_add(1, Ordering::Relaxed);
    }

    /// Total handler deadline timeouts.
    #[must_use]
    pub fn handler_deadline_timeouts(&self) -> usize {
        self.handler_deadline_timeouts.load(Ordering::Relaxed)
    }

    /// Increment gzip compression counter (Epic 13.8).
    pub fn inc_compression_response(&self) {
        self.compression_responses.fetch_add(1, Ordering::Relaxed);
    }

    /// Total responses compressed with gzip.
    #[must_use]
    pub fn compression_responses(&self) -> usize {
        self.compression_responses.load(Ordering::Relaxed)
    }

    /// Get connection health ratio (successful requests vs connection issues)
    pub fn connection_health_ratio(&self) -> f64 {
        let total_requests = self.request_count() as f64;
        let total_issues = (self.connection_closes() + self.connection_errors()) as f64;
        if total_requests + total_issues > 0.0 {
            total_requests / (total_requests + total_issues)
        } else {
            1.0 // No data yet, assume healthy
        }
    }

    /// Record metrics for a specific path.
    ///
    /// Hot-path design (PRD Phase 0.3):
    /// * **Hit (99 %+ of real traffic)** — `DashMap::get()` returns a `Ref`
    ///   holding only a **read** lock on the relevant shard. Multi-reader
    ///   concurrency; no contention with other readers.
    /// * **Miss** — the path is not yet registered. Consult the cheap
    ///   `AtomicUsize` `path_count` against `path_cap`; if over, route to
    ///   the [`PATH_OVERFLOW_LABEL`] bucket. Otherwise take the write lock
    ///   on the shard to insert exactly once (idempotent via `entry()`).
    ///
    /// Previously this did a single `entry()` call, which takes a **write**
    /// lock unconditionally — even on the steady-state hit path. That
    /// serialized concurrent dispatchers on the hot path and caused a
    /// measured −62 % throughput regression at 2000 concurrent users.
    pub(crate) fn record_path_metrics(&self, path: &str, latency_ns: u64) {
        // Fast path: read-locked lookup.
        if let Some(m) = self.path_metrics.get(path) {
            m.record(latency_ns);
            return;
        }
        // Slow path: path not registered yet. Consult the soft cap.
        if self.path_cap > 0 && self.path_count.load(Ordering::Relaxed) >= self.path_cap {
            self.path_overflow_total.fetch_add(1, Ordering::Relaxed);
            let over = self
                .path_metrics
                .entry(PATH_OVERFLOW_LABEL.to_string())
                .or_insert_with(|| Arc::new(PathMetrics::new()))
                .clone();
            over.record(latency_ns);
            return;
        }
        // Idempotent insert. `entry` auto-handles a race with another thread
        // that inserted the same key between our `get()` and `entry()`.
        let mut inserted = false;
        let m = self
            .path_metrics
            .entry(path.to_string())
            .or_insert_with(|| {
                inserted = true;
                Arc::new(PathMetrics::new())
            })
            .clone();
        if inserted {
            self.path_count.fetch_add(1, Ordering::Relaxed);
        }
        m.record(latency_ns);
    }

    /// Read the current overflow counter (PRD Phase 0.3).
    pub fn path_overflow_total(&self) -> u64 {
        self.path_overflow_total.load(Ordering::Relaxed)
    }

    /// Get all per-path metrics for Prometheus export
    ///
    /// Returns a snapshot of metrics for all paths that have been accessed.
    /// The returned HashMap maps path -> (count, avg_latency_ns, min_ns, max_ns).
    pub fn path_stats(&self) -> HashMap<String, (usize, u64, u64, u64)> {
        self.path_metrics
            .iter()
            .map(|entry| {
                let path = entry.key().clone();
                let pm = entry.value();
                let count = pm.count.load(Ordering::Relaxed);
                let total = pm.total_latency_ns.load(Ordering::Relaxed);
                let min = pm.min_latency_ns.load(Ordering::Relaxed);
                let max = pm.max_latency_ns.load(Ordering::Relaxed);
                let avg = if count > 0 { total / count as u64 } else { 0 };
                (path, (count, avg, min, max))
            })
            .collect()
    }

    /// Get the current number of active (in-flight) requests
    pub fn active_requests(&self) -> i64 {
        self.active_requests.load(Ordering::Relaxed)
    }

    /// Get all status code metrics for Prometheus export
    ///
    /// Returns a HashMap mapping (path, status_code) -> count
    pub fn status_stats(&self) -> HashMap<(String, u16), usize> {
        self.status_metrics
            .iter()
            .map(|entry| {
                let (path, status) = entry.key().clone();
                let count = entry.value().load(Ordering::Relaxed);
                ((path, status), count)
            })
            .collect()
    }

    /// Get histogram data for Prometheus export
    ///
    /// Returns (buckets, sum_ns, count) where buckets is a Vec of cumulative counts
    pub fn histogram_data(&self) -> (Vec<u64>, u64, u64) {
        let buckets = self.duration_histogram.get_buckets();
        let sum = self.duration_histogram.get_sum_ns();
        let count = self.duration_histogram.get_count();
        (buckets, sum, count)
    }

    /// Get histogram bucket boundaries (in seconds)
    pub fn histogram_buckets() -> &'static [f64] {
        HISTOGRAM_BUCKETS
    }

    /// Pre-register paths at service startup
    ///
    /// This method allows pre-registering known paths to avoid on-the-fly
    /// metric path creation during request handling in the steady state.
    /// This further reduces contention by ensuring metric structures exist
    /// before high-throughput request processing begins.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use brrtrouter::middleware::MetricsMiddleware;
    /// let metrics = MetricsMiddleware::new();
    /// metrics.pre_register_paths(&[
    ///     "/api/users",
    ///     "/api/posts",
    ///     "/health",
    /// ]);
    /// ```
    pub fn pre_register_paths<S: AsRef<str>>(&self, paths: &[S]) {
        for path in paths {
            let path_str = path.as_ref();
            self.path_metrics
                .entry(path_str.to_string())
                .or_insert_with(|| Arc::new(PathMetrics::new()));
        }
    }

    /// Record status code for a request.
    ///
    /// Same read-first hot-path pattern as [`record_path_metrics`] (PRD
    /// Phase 0.3). `DashMap::get()` holds only a read lock on the relevant
    /// shard, so concurrent dispatchers observing the same `(path, status)`
    /// combination do not serialize against each other.
    fn record_status(&self, path: &str, status: u16) {
        // Fast path.
        if let Some(count) = self.status_metrics.get(&(path.to_string(), status)) {
            count.fetch_add(1, Ordering::Relaxed);
            return;
        }
        // Miss: consult cap via O(1) atomic counter.
        if self.path_cap > 0 && self.status_path_count.load(Ordering::Relaxed) >= self.path_cap {
            self.path_overflow_total.fetch_add(1, Ordering::Relaxed);
            self.status_metrics
                .entry((PATH_OVERFLOW_LABEL.to_string(), status))
                .or_insert_with(|| AtomicUsize::new(0))
                .fetch_add(1, Ordering::Relaxed);
            return;
        }
        let mut inserted = false;
        self.status_metrics
            .entry((path.to_string(), status))
            .or_insert_with(|| {
                inserted = true;
                AtomicUsize::new(0)
            })
            .fetch_add(1, Ordering::Relaxed);
        if inserted {
            self.status_path_count.fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// Metrics collection middleware implementation
///
/// Automatically tracks request statistics using atomic operations for thread-safety.
/// This middleware is passive - it never blocks requests, only observes and records.
///
/// # Metrics Collected
///
/// - **Request count**: Total requests processed (with status code labels)
/// - **Active requests**: Current number of in-flight requests
/// - **Duration histogram**: Request duration distribution for percentile calculations
/// - **Latency**: Average processing time (calculated from `after()`)
/// - **Stack usage**: Coroutine stack size and peak usage
/// - **Top-level requests**: Infrastructure endpoints (health, metrics, docs)
/// - **Auth failures**: Failed authentication attempts
/// - **CORS**: Origin rejections and preflight denials (when `CorsMiddleware` uses `with_metrics_sink`)
///
/// # Performance
///
/// Uses `Ordering::Relaxed` for atomic operations to minimize overhead.
/// Metrics are eventually consistent but extremely low-cost to collect.
impl Middleware for MetricsMiddleware {
    /// `after` records the route path and the status.
    fn after_request_parts(&self) -> crate::middleware::AfterRequestParts {
        crate::middleware::AfterRequestParts::NONE.with_path()
    }

    /// Increment request counters before processing
    ///
    /// Called for every request that reaches the dispatcher.
    /// Increments the total request count and active requests atomically.
    ///
    /// # Arguments
    ///
    /// * `_req` - The incoming request (unused)
    ///
    /// # Returns
    ///
    /// Always returns `None` (never blocks requests)
    fn before(&self, _req: &HandlerRequest) -> Option<HandlerResponse> {
        self.request_count.fetch_add(1, Ordering::Relaxed);
        self.active_requests.fetch_add(1, Ordering::Relaxed);
        None
    }

    /// Record latency, status, histogram, and stack metrics after processing
    ///
    /// Called after the handler completes. Updates:
    /// 1. Active requests (decrement)
    /// 2. Total latency (for average calculation)
    /// 3. Per-path latency and counters
    /// 4. Status code counters (for error rate tracking)
    /// 5. Duration histogram (for percentile calculations)
    /// 6. Stack size and usage (if running in a coroutine)
    ///
    /// # Arguments
    ///
    /// * `req` - The original request (used for path tracking)
    /// * `res` - The response (used for status code tracking)
    /// * `latency` - Time taken to process the request
    ///
    /// # Stack Tracking
    ///
    /// - If in coroutine context: Records actual stack size from coroutine
    /// - If not in coroutine: Records global stack size from May config
    /// - Used stack is always 0 (May doesn't expose actual usage)
    fn after(&self, req: &HandlerRequest, res: &mut HandlerResponse, latency: Duration) {
        // Decrement active requests
        self.active_requests.fetch_sub(1, Ordering::Relaxed);

        let latency_ns = latency.as_nanos() as u64;
        let latency_secs = latency.as_secs_f64();

        self.total_latency_ns
            .fetch_add(latency_ns, Ordering::Relaxed);

        // Record per-path metrics
        self.record_path_metrics(&req.path, latency_ns);

        // Record status code metrics
        self.record_status(&req.path, res.status);

        // Record duration histogram (for percentiles)
        self.duration_histogram.observe(latency_secs);

        // record stack metrics for the current coroutine when available
        if may::coroutine::is_coroutine() {
            let co = may::coroutine::current();
            // may reports words; the gauge is bytes
            let size = co.stack_size() * std::mem::size_of::<usize>();
            self.stack_size.store(size, Ordering::Relaxed);
            let used = 0; // Stack usage tracking not available in May coroutines
            self.used_stack.store(used, Ordering::Relaxed);
        } else {
            self.stack_size.store(
                may::config().get_stack_size() * std::mem::size_of::<usize>(),
                Ordering::Relaxed,
            );
            self.used_stack.store(0, Ordering::Relaxed);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_record_path_metrics_same_path() {
        let metrics = MetricsMiddleware::new();
        let path = "/users/{id}";

        // Record metrics for the same path multiple times
        metrics.record_path_metrics(path, 1000);
        metrics.record_path_metrics(path, 2000);
        metrics.record_path_metrics(path, 3000);

        let stats = metrics.path_stats();
        assert_eq!(stats.len(), 1);
        assert!(stats.contains_key(path));

        let (count, avg, min, max) = stats.get(path).unwrap();
        assert_eq!(*count, 3);
        assert_eq!(*avg, 2000); // (1000 + 2000 + 3000) / 3
        assert_eq!(*min, 1000);
        assert_eq!(*max, 3000);
    }

    /// PRD Phase 0.3: novel paths beyond `path_cap` must collapse to the
    /// `__other` bucket and bump the overflow counter, so a 404-storm against
    /// random URLs can't grow the DashMap unboundedly.
    #[test]
    fn record_path_metrics_respects_path_cap() {
        let mut metrics = MetricsMiddleware::new();
        metrics.path_cap = 2;

        metrics.record_path_metrics("/a", 100);
        metrics.record_path_metrics("/b", 200);
        assert_eq!(metrics.path_overflow_total(), 0);

        // Third distinct path overflows.
        metrics.record_path_metrics("/c", 300);
        metrics.record_path_metrics("/d", 400);
        // Existing keys still accepted at their full fidelity.
        metrics.record_path_metrics("/a", 500);

        let stats = metrics.path_stats();
        assert!(stats.contains_key("/a"));
        assert!(stats.contains_key("/b"));
        assert!(stats.contains_key(PATH_OVERFLOW_LABEL));
        assert!(!stats.contains_key("/c"));
        assert!(!stats.contains_key("/d"));
        assert_eq!(metrics.path_overflow_total(), 2);
    }

    /// Disabling the cap (cap = 0) preserves the pre-Phase-0.3 behavior.
    #[test]
    fn record_path_metrics_cap_zero_disables_overflow() {
        let mut metrics = MetricsMiddleware::new();
        metrics.path_cap = 0;
        for i in 0..10 {
            let p = format!("/p{i}");
            metrics.record_path_metrics(&p, 100);
        }
        assert_eq!(metrics.path_overflow_total(), 0);
        assert_eq!(metrics.path_stats().len(), 10);
    }

    #[test]
    fn test_record_path_metrics_different_paths() {
        let metrics = MetricsMiddleware::new();

        // Record metrics for different paths
        metrics.record_path_metrics("/users/{id}", 1000);
        metrics.record_path_metrics("/pets", 2000);
        metrics.record_path_metrics("/users/{id}", 1500);

        let stats = metrics.path_stats();
        assert_eq!(stats.len(), 2);
        assert!(stats.contains_key("/users/{id}"));
        assert!(stats.contains_key("/pets"));

        let (count, avg, min, max) = stats.get("/users/{id}").unwrap();
        assert_eq!(*count, 2);
        assert_eq!(*avg, 1250); // (1000 + 1500) / 2
        assert_eq!(*min, 1000);
        assert_eq!(*max, 1500);

        let (count, avg, min, max) = stats.get("/pets").unwrap();
        assert_eq!(*count, 1);
        assert_eq!(*avg, 2000);
        assert_eq!(*min, 2000);
        assert_eq!(*max, 2000);
    }

    #[test]
    fn test_record_status_same_path_status() {
        let metrics = MetricsMiddleware::new();
        let path = "/users/{id}";

        // Record same status for same path multiple times
        metrics.record_status(path, 200);
        metrics.record_status(path, 200);
        metrics.record_status(path, 200);

        let stats = metrics.status_stats();
        assert_eq!(stats.len(), 1);
        assert_eq!(*stats.get(&(path.to_string(), 200)).unwrap(), 3);
    }

    #[test]
    fn test_record_status_different_statuses() {
        let metrics = MetricsMiddleware::new();
        let path = "/users/{id}";

        // Record different statuses for same path
        metrics.record_status(path, 200);
        metrics.record_status(path, 200);
        metrics.record_status(path, 404);
        metrics.record_status(path, 500);
        metrics.record_status(path, 500);
        metrics.record_status(path, 500);

        let stats = metrics.status_stats();
        assert_eq!(stats.len(), 3);
        assert_eq!(*stats.get(&(path.to_string(), 200)).unwrap(), 2);
        assert_eq!(*stats.get(&(path.to_string(), 404)).unwrap(), 1);
        assert_eq!(*stats.get(&(path.to_string(), 500)).unwrap(), 3);
    }

    #[test]
    fn test_record_status_different_paths() {
        let metrics = MetricsMiddleware::new();

        // Record statuses for different paths
        metrics.record_status("/users/{id}", 200);
        metrics.record_status("/pets", 200);
        metrics.record_status("/users/{id}", 404);

        let stats = metrics.status_stats();
        assert_eq!(stats.len(), 3);
        assert_eq!(*stats.get(&("/users/{id}".to_string(), 200)).unwrap(), 1);
        assert_eq!(*stats.get(&("/users/{id}".to_string(), 404)).unwrap(), 1);
        assert_eq!(*stats.get(&("/pets".to_string(), 200)).unwrap(), 1);
    }

    #[test]
    fn test_pre_register_paths() {
        let metrics = MetricsMiddleware::new();

        // Pre-register paths
        metrics.pre_register_paths(&["/users/{id}", "/pets", "/health"]);

        // Verify paths were registered (they exist in the map)
        let stats = metrics.path_stats();
        assert_eq!(stats.len(), 3);
        assert!(stats.contains_key("/users/{id}"));
        assert!(stats.contains_key("/pets"));
        assert!(stats.contains_key("/health"));

        // All should have zero counts initially
        for (_, (count, _, _, _)) in stats.iter() {
            assert_eq!(*count, 0);
        }
    }

    #[test]
    fn test_concurrent_path_metrics() {
        use std::sync::Arc;
        use std::thread;

        let metrics = Arc::new(MetricsMiddleware::new());
        let mut handles = vec![];

        // Spawn 10 threads, each recording 1000 metrics
        for thread_id in 0..10 {
            let metrics_clone = Arc::clone(&metrics);
            let handle = thread::spawn(move || {
                for i in 0..1000 {
                    let path = format!("/path{}", thread_id % 3); // 3 different paths
                    let latency = 1000 + (i % 100) as u64;
                    metrics_clone.record_path_metrics(&path, latency);
                }
            });
            handles.push(handle);
        }

        // Wait for all threads to complete
        for handle in handles {
            handle.join().unwrap();
        }

        // Verify the counts
        let stats = metrics.path_stats();
        assert_eq!(stats.len(), 3);

        // Each path should have been hit by 10/3 = 3-4 threads, 1000 times each
        let total_count: usize = stats.values().map(|(count, _, _, _)| count).sum();
        assert_eq!(total_count, 10000); // 10 threads * 1000 iterations
    }

    #[test]
    fn test_concurrent_status_metrics() {
        use std::sync::Arc;
        use std::thread;

        let metrics = Arc::new(MetricsMiddleware::new());
        let mut handles = vec![];

        // Spawn 10 threads, each recording 1000 status codes
        for thread_id in 0..10 {
            let metrics_clone = Arc::clone(&metrics);
            let handle = thread::spawn(move || {
                for i in 0..1000 {
                    let path = format!("/path{}", thread_id % 2); // 2 different paths
                    let status = if i % 3 == 0 {
                        200
                    } else if i % 3 == 1 {
                        404
                    } else {
                        500
                    };
                    metrics_clone.record_status(&path, status);
                }
            });
            handles.push(handle);
        }

        // Wait for all threads to complete
        for handle in handles {
            handle.join().unwrap();
        }

        // Verify the counts
        let stats = metrics.status_stats();

        // Should have 2 paths * 3 status codes = 6 entries
        assert_eq!(stats.len(), 6);

        let total_count: usize = stats.values().sum();
        assert_eq!(total_count, 10000); // 10 threads * 1000 iterations
    }

    #[test]
    fn test_high_contention_same_path() {
        use std::sync::Arc;
        use std::thread;

        let metrics = Arc::new(MetricsMiddleware::new());
        let mut handles = vec![];
        let path = "/hot/path"; // All threads hitting the same path

        // Spawn 20 threads, all recording to the same path
        for _ in 0..20 {
            let metrics_clone = Arc::clone(&metrics);
            let handle = thread::spawn(move || {
                for i in 0..500 {
                    let latency = 1000 + (i % 100) as u64;
                    metrics_clone.record_path_metrics(path, latency);
                    metrics_clone.record_status(path, 200);
                }
            });
            handles.push(handle);
        }

        // Wait for all threads to complete
        for handle in handles {
            handle.join().unwrap();
        }

        // Verify the counts
        let path_stats = metrics.path_stats();
        assert_eq!(path_stats.len(), 1);
        let (count, _, _, _) = path_stats.get(path).unwrap();
        assert_eq!(*count, 10000); // 20 threads * 500 iterations

        let status_stats = metrics.status_stats();
        assert_eq!(status_stats.len(), 1);
        assert_eq!(*status_stats.get(&(path.to_string(), 200)).unwrap(), 10000);
    }

    #[test]
    fn test_concurrent_pre_registration_and_recording() {
        use std::sync::Arc;
        use std::thread;

        let metrics = Arc::new(MetricsMiddleware::new());

        // Pre-register some paths
        metrics.pre_register_paths(&["/api/users", "/api/posts"]);

        let mut handles = vec![];

        // Spawn threads that record to both pre-registered and new paths
        for _ in 0..10 {
            let metrics_clone = Arc::clone(&metrics);
            let handle = thread::spawn(move || {
                for i in 0..500 {
                    // Mix of pre-registered and new paths
                    let path = if i % 3 == 0 {
                        "/api/users"
                    } else if i % 3 == 1 {
                        "/api/posts"
                    } else {
                        "/api/comments" // Not pre-registered
                    };

                    let latency = 1000 + (i % 100) as u64;
                    metrics_clone.record_path_metrics(path, latency);
                    metrics_clone.record_status(path, 200);
                }
            });
            handles.push(handle);
        }

        // Wait for all threads to complete
        for handle in handles {
            handle.join().unwrap();
        }

        // Verify all paths were recorded correctly
        let stats = metrics.path_stats();
        assert_eq!(stats.len(), 3);

        let total_count: usize = stats.values().map(|(count, _, _, _)| count).sum();
        assert_eq!(total_count, 5000); // 10 threads * 500 iterations
    }
}
