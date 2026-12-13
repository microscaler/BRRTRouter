//! Cross-origin resource sharing (CORS) for the HTTP pipeline.
//!
//! Provides preflight handling (`OPTIONS`), `Access-Control-*` response headers, and origin
//! validation (exact list, wildcard without credentials, regex, or custom predicate). OpenAPI
//! per-operation policy lives under the `x-cors` extension; see [`extract_route_cors_config`] and
//! [`merge_route_policies_with_global_origins`].
//!
//! # Primary types
//!
//! - [`CorsMiddleware`] — [`Middleware`](crate::middleware::Middleware) implementation.
//! - [`CorsMiddlewareBuilder`] — fluent builder; use [`CorsMiddlewareBuilder::build_with_routes`]
//!   when loading [`crate::spec::RouteMeta`] from an OpenAPI spec.
//! - [`OriginValidation`] — internal strategy for [`CorsMiddleware`] (exposed for advanced setups).
//!
//! # Metrics
//!
//! Call [`CorsMiddleware::with_metrics_sink`] with the same [`MetricsMiddleware`](crate::middleware::MetricsMiddleware)
//! `Arc` used on the dispatcher so CORS denials increment Prometheus counters (`brrtrouter_cors_*`)
//! exposed by [`metrics_endpoint`](crate::server::service::metrics_endpoint) on `GET /metrics`.
//!
//! # `Vary` merging
//!
//! [`CorsMiddleware::after`](CorsMiddleware::after) **merges** any existing handler `Vary` with CORS
//! tokens via [`merge_vary_field_value`](merge_vary_field_value). For gateways or non-CORS code paths,
//! call [`merge_vary_field_value`](merge_vary_field_value) yourself when combining values manually.
//!
//! # Documentation
//!
//! Deployment-focused notes (ingress/`Host`, RFC 7239 `Forwarded`, `X-Forwarded-*`, Private Network
//! Access, `Vary`, middleware ordering) live in `docs/CORS_OPERATIONS.md`. The architectural audit is
//! `docs/CORS_IMPLEMENTATION_AUDIT.md`.

mod builder;
mod error;
mod forwarded;
mod route_config;
mod vary_merge;

pub use builder::CorsMiddlewareBuilder;
pub use error::CorsConfigError;
pub use route_config::{
    build_route_cors_map, extract_route_cors_config, merge_route_policies_with_global_origins,
    RouteCorsConfig, RouteCorsPolicy,
};
pub use vary_merge::merge_vary_field_value;

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, OnceLock};
use std::time::Duration;

use http::Method;
use regex::Regex;
use tracing::{debug, warn};

use crate::dispatcher::{HandlerRequest, HandlerResponse, HeaderVec};
use crate::middleware::{AfterRequestParts, MetricsMiddleware, Middleware};
use crate::shared_str::SharedStr;

/// Default CORS `Access-Control-Allow-Methods` list (Epic 11 / Story 11.1).
///
/// Includes RFC 10008 `QUERY` so browser preflights succeed when apps load the
/// Askama-generated `config.yaml` (which replaces builder defaults via
/// `cors_setup`). Single source of truth for [`CorsMiddleware::default`],
/// [`CorsMiddleware::permissive`], [`CorsMiddlewareBuilder::new`], and
/// [`RouteCorsConfig::default`].
#[must_use]
pub fn default_cors_allowed_methods() -> Vec<Method> {
    vec![
        Method::GET,
        Method::POST,
        Method::PUT,
        Method::DELETE,
        Method::OPTIONS,
        crate::http::method_query(),
    ]
}

/// First comma-separated value from `X-Forwarded-*` headers (typical reverse-proxy chains).
fn first_forwarded_token(s: &str) -> &str {
    s.split(',').next().unwrap_or("").trim()
}

/// Whether `host` already includes an explicit `:port` (handles bracketed IPv6).
fn host_has_explicit_port(host: &str) -> bool {
    if host.starts_with('[') {
        host.contains("]:")
    } else {
        host.rfind(':')
            .is_some_and(|i| host[i + 1..].parse::<u16>().is_ok())
    }
}

/// Effective `Host` authority (`host[:port]`) for same-origin checks.
///
/// When [`CorsMiddleware`] is configured with [`CorsMiddleware::with_trust_forwarded_host`],
/// uses (in order) RFC 7239 **`Forwarded`** (`host` / `proto`), then **`X-Forwarded-Host`** and
/// optional **`X-Forwarded-Port`**, when the request is from a trusted edge (configure only when
/// proxies strip or validate these headers).
fn effective_server_authority(req: &HandlerRequest, trust_forwarded: bool) -> Option<Cow<'_, str>> {
    if trust_forwarded {
        let forwarded_vals: Vec<&str> = req
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("forwarded"))
            .map(|(_, v)| v.as_str())
            .collect();
        if let Some(auth) = forwarded::authority_from_forwarded_field_values(&forwarded_vals) {
            return Some(Cow::Owned(auth));
        }
        if let Some(fh_raw) = req.get_header("x-forwarded-host") {
            let host = first_forwarded_token(fh_raw);
            if !host.is_empty() {
                if !host_has_explicit_port(host) {
                    if let Some(fp_raw) = req.get_header("x-forwarded-port") {
                        let port = first_forwarded_token(fp_raw);
                        if port.parse::<u16>().is_ok() {
                            return Some(Cow::Owned(format!("{host}:{port}")));
                        }
                    }
                }
                return Some(Cow::Borrowed(host));
            }
        }
    }
    req.get_header("host").map(Cow::Borrowed)
}

/// The response header names the `after` hook sets, each allocated once for the process. Setting
/// a header then clones an `Arc` instead of allocating the name again on every request.
struct HeaderNames {
    allow_origin: Arc<str>,
    allow_methods: Arc<str>,
    allow_headers: Arc<str>,
    allow_credentials: Arc<str>,
    expose_headers: Arc<str>,
    timing_allow_origin: Arc<str>,
    allow_private_network: Arc<str>,
    vary: Arc<str>,
}

static HEADER_NAMES: LazyLock<HeaderNames> = LazyLock::new(|| HeaderNames {
    allow_origin: Arc::from("access-control-allow-origin"),
    allow_methods: Arc::from("access-control-allow-methods"),
    allow_headers: Arc::from("access-control-allow-headers"),
    allow_credentials: Arc::from("access-control-allow-credentials"),
    expose_headers: Arc::from("access-control-expose-headers"),
    timing_allow_origin: Arc::from("timing-allow-origin"),
    allow_private_network: Arc::from("access-control-allow-private-network"),
    vary: Arc::from("vary"),
});

/// The request headers the `after` hook reads: `Origin`, and what the same-origin check reads
/// (`Host`, or the forwarded headers when they are trusted; see [`effective_server_authority`]).
const AFTER_HEADERS: &[&str] = &[
    "origin",
    "host",
    "forwarded",
    "x-forwarded-host",
    "x-forwarded-port",
];

/// The policy for a route without an `x-cors` extension.
static INHERIT: RouteCorsPolicy = RouteCorsPolicy::Inherit;

/// Response header values that depend only on one policy's configuration (the global policy or
/// a route's `x-cors` object), joined once instead of on every request. Each is one buffer that
/// every response shares: setting the header is a reference-count increment.
struct PolicyValues {
    /// `Access-Control-Allow-Methods`.
    allow_methods: SharedStr,
    /// `Access-Control-Allow-Headers`.
    allow_headers: SharedStr,
    /// `Access-Control-Expose-Headers` for a response that does not carry the header yet: the
    /// configured names, then `server-timing` while that header is on. `None`: nothing to expose.
    expose_headers: Option<SharedStr>,
}

impl PolicyValues {
    fn new(methods: &[Method], headers: &[String], expose: &[String]) -> Self {
        Self {
            allow_methods: SharedStr::from(
                methods
                    .iter()
                    .map(Method::as_str)
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
            allow_headers: SharedStr::from(headers.join(", ")),
            expose_headers: exposed_header_list(
                None,
                expose,
                crate::server::server_timing::enabled(),
            )
            .map(SharedStr::from),
        }
    }
}

/// Everything the `after` hook writes that does not depend on the request, built on first use
/// (see [`CorsMiddleware::prebuilt`]).
struct Prebuilt {
    global: PolicyValues,
    /// Routes with their own `x-cors` object, by handler name.
    routes: HashMap<String, PolicyValues>,
    /// `Vary` for a response that has none yet.
    vary: SharedStr,
}

/// Tokens CORS adds to `Vary` (stable order for [`vary_merge::merge_vary_field_value`]).
fn cors_vary_tokens(allow_private_network: bool) -> &'static [&'static str] {
    if allow_private_network {
        &["Origin", "Access-Control-Request-Private-Network"]
    } else {
        &["Origin"]
    }
}

/// CORS ([Cross-Origin Resource Sharing](https://fetch.spec.whatwg.org/#http-cors-protocol)) middleware.
///
/// Handles browser preflight (`OPTIONS` with `Origin` + `Access-Control-Request-Method`), adds
/// `Access-Control-*` headers on cross-origin responses, and can return **403** when the origin or
/// preflight negotiation fails (rejections are also logged via `tracing`).
///
/// OpenAPI route overrides are keyed by handler name; use [`merge_route_policies_with_global_origins`]
/// or [`CorsMiddlewareBuilder::build_with_routes`] so `x-cors: { ... }` routes receive deployment
/// origins (the spec object never lists origins).
///
/// # Security
///
/// - Validates Origin header against allowed_origins whitelist
/// - Only adds CORS headers for valid cross-origin requests
/// - Skips CORS headers for same-origin requests
/// - Returns 403 Forbidden for invalid origins
/// - Supports credentials, exposed headers, and preflight caching
///
/// # Credentials
///
/// When `allow_credentials` is `true`, the `Access-Control-Allow-Credentials` header
/// is set to `true`. **Important**: When credentials are allowed, wildcard origin (`*`)
/// is not permitted by the CORS specification. The middleware will panic if this
/// invalid combination is detected.
///
/// # Usage
///
/// ## Builder Pattern (Recommended)
///
/// ```rust,ignore
/// use brrtrouter::middleware::CorsMiddlewareBuilder;
/// use http::Method;
///
/// let cors = CorsMiddlewareBuilder::new()
///     .allowed_origins(&["https://example.com"])
///     .allowed_methods(&[Method::GET, Method::POST])
///     .allow_credentials(true)
///     .build()
///     .expect("Invalid CORS configuration");
/// ```
///
/// ## Direct Construction
///
/// ```rust,ignore
/// use brrtrouter::middleware::CorsMiddleware;
/// use http::Method;
///
/// let cors = CorsMiddleware::new(
///     vec!["https://example.com".to_string()],
///     vec!["Content-Type".to_string()],
///     vec![Method::GET, Method::POST],
///     true,  // allow credentials
///     vec!["X-Total-Count".to_string()],  // expose headers
///     Some(3600),  // cache preflight for 1 hour
/// );
/// ```
/// How allowed [`Origin`](https://developer.mozilla.org/en-US/docs/Web/HTTP/Headers/Origin) values are matched.
#[derive(Clone)]
pub enum OriginValidation {
    /// Exact string matching
    Exact(Vec<String>),
    /// Wildcard (allow all origins)
    Wildcard,
    /// Regex pattern matching
    Regex(Vec<Regex>),
    /// Custom validation function
    Custom(Arc<dyn Fn(&str) -> bool + Send + Sync>),
}

impl std::fmt::Debug for OriginValidation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OriginValidation::Exact(origins) => f.debug_tuple("Exact").field(origins).finish(),
            OriginValidation::Wildcard => write!(f, "Wildcard"),
            OriginValidation::Regex(patterns) => f
                .debug_tuple("Regex")
                .field(&patterns.iter().map(|re| re.as_str()).collect::<Vec<_>>())
                .finish(),
            OriginValidation::Custom(_) => write!(f, "Custom(<function>)"),
        }
    }
}

impl OriginValidation {
    /// Check if an origin is allowed
    fn is_allowed(&self, origin: &str) -> bool {
        match self {
            OriginValidation::Exact(origins) => origins.iter().any(|o| o == origin),
            OriginValidation::Wildcard => true,
            OriginValidation::Regex(patterns) => patterns.iter().any(|re| re.is_match(origin)),
            OriginValidation::Custom(validator) => validator(origin),
        }
    }

    /// Check if wildcard is enabled (for credentials validation)
    fn is_wildcard(&self) -> bool {
        matches!(self, OriginValidation::Wildcard)
    }
}

/// Internal: classify OPTIONS after `Origin` is allowed — preflight success, not a preflight, or denied.
enum CorsPreflightOutcome {
    Success(HandlerResponse),
    /// No `Access-Control-Request-Method` — not a CORS preflight; let the route handler run.
    NotPreflight,
    /// Preflight attempted but policy rejects method/headers — respond 403 without CORS success headers.
    Denied,
}

pub struct CorsMiddleware {
    pub(crate) origin_validation: OriginValidation,
    pub(crate) allowed_headers: Vec<String>,
    pub(crate) allowed_methods: Vec<Method>,
    pub(crate) allow_credentials: bool,
    pub(crate) expose_headers: Vec<String>,
    pub(crate) max_age: Option<u32>,
    /// Route-specific CORS policies keyed by handler name
    /// If a route has an `x-cors` extension in OpenAPI, it determines CORS behavior:
    /// - `Inherit`: Use global CORS configuration (not stored, default behavior)
    /// - `Disabled`: Disable CORS for this route (no CORS headers)
    /// - `Custom(config)`: Use route-specific CORS configuration
    pub(crate) route_policies: std::collections::HashMap<String, RouteCorsPolicy>,
    /// When set, CORS denials increment [`MetricsMiddleware`] counters for `/metrics`.
    pub(crate) metrics_sink: Option<Arc<MetricsMiddleware>>,
    /// Use [`effective_server_authority`] (`X-Forwarded-Host` / `X-Forwarded-Port`) for same-origin detection.
    pub(crate) trust_forwarded_host: bool,
    /// [Private Network Access](https://wicg.github.io/private-network-access/): emit
    /// `Access-Control-Allow-Private-Network` when enabled and the request participates in PNA.
    pub(crate) allow_private_network_access: bool,
    /// Header values built from the fields above on the first request; see [`Self::prebuilt`].
    prebuilt: OnceLock<Prebuilt>,
}

impl CorsMiddleware {
    /// The request-independent header values of this configuration.
    ///
    /// Built on the first request rather than in the constructors: the `with_*` methods and the
    /// crate's own set-up code change the configuration after construction, and a middleware is
    /// only shared (and so immutable) once it is registered. Methods that change a field these
    /// values are built from clear them again.
    fn prebuilt(&self) -> &Prebuilt {
        self.prebuilt.get_or_init(|| Prebuilt {
            global: PolicyValues::new(
                &self.allowed_methods,
                &self.allowed_headers,
                &self.expose_headers,
            ),
            routes: self
                .route_policies
                .iter()
                .filter_map(|(handler, policy)| match policy {
                    RouteCorsPolicy::Custom(config) => Some((
                        handler.clone(),
                        PolicyValues::new(
                            &config.allowed_methods,
                            &config.allowed_headers,
                            &config.expose_headers,
                        ),
                    )),
                    RouteCorsPolicy::Inherit | RouteCorsPolicy::Disabled => None,
                })
                .collect(),
            vary: SharedStr::from(vary_merge::merge_vary_field_value(
                None,
                cors_vary_tokens(self.allow_private_network_access),
            )),
        })
    }

    /// Global origin validation for this middleware (exact list, wildcard, regex, or custom).
    #[must_use]
    pub fn global_origin_validation(&self) -> &OriginValidation {
        &self.origin_validation
    }

    /// Link this middleware to [`MetricsMiddleware`] so CORS events update Prometheus counters
    /// (`brrtrouter_cors_origin_rejections_total`, `brrtrouter_cors_preflight_denials_total`,
    /// `brrtrouter_cors_route_disabled_total`) on
    /// [`GET /metrics`](crate::server::service::metrics_endpoint). Pass the **same** `Arc` used when
    /// registering [`MetricsMiddleware`] on the [`Dispatcher`](crate::dispatcher::Dispatcher).
    #[must_use]
    pub fn with_metrics_sink(mut self, m: Arc<MetricsMiddleware>) -> Self {
        self.metrics_sink = Some(m);
        self
    }

    /// When `true`, same-origin detection uses [`effective_server_authority`]: RFC 7239 **`Forwarded`**
    /// (`host` / `proto`), then **`X-Forwarded-Host`** / **`X-Forwarded-Port`**, so Envoy/nginx can
    /// match browser `Origin` to the public authority.
    ///
    /// **Security:** enable only when your edge overwrites or strips these headers from untrusted clients.
    #[must_use]
    pub fn with_trust_forwarded_host(mut self, trust: bool) -> Self {
        self.trust_forwarded_host = trust;
        self
    }

    /// Enable [Private Network Access](https://wicg.github.io/private-network-access/) response headers
    /// (`Access-Control-Allow-Private-Network: true`) for eligible preflight and cross-origin responses.
    #[must_use]
    pub fn with_allow_private_network_access(mut self, allow: bool) -> Self {
        self.allow_private_network_access = allow;
        // `Vary` depends on it.
        self.prebuilt = OnceLock::new();
        self
    }

    fn record_cors_origin_rejection(&self) {
        if let Some(m) = &self.metrics_sink {
            m.inc_cors_origin_rejection();
        }
    }

    fn record_cors_preflight_denial(&self) {
        if let Some(m) = &self.metrics_sink {
            m.inc_cors_preflight_denial();
        }
    }

    fn record_cors_route_disabled(&self) {
        if let Some(m) = &self.metrics_sink {
            m.inc_cors_route_disabled();
        }
    }

    /// Create a new CORS middleware with specific configuration
    ///
    /// # Arguments
    ///
    /// * `allowed_origins` - List of allowed origins (e.g., `["https://example.com"]`)
    ///   - Use `["*"]` to allow all origins (insecure, not recommended for production)
    ///   - Only one origin is returned per response (CORS spec requirement)
    ///   - **Cannot use wildcard (`*`) with credentials** - will panic if both are set
    /// * `allowed_headers` - List of allowed headers (e.g., `["Content-Type", "Authorization"]`)
    /// * `allowed_methods` - List of allowed HTTP methods
    /// * `allow_credentials` - If `true`, sets `Access-Control-Allow-Credentials: true`
    ///   - Cannot be used with wildcard origin (`*`)
    /// * `expose_headers` - List of headers to expose to JavaScript (e.g., `["X-Total-Count"]`)
    /// * `max_age` - Preflight cache duration in seconds (e.g., `Some(3600)` for 1 hour)
    ///
    /// # Panics
    ///
    /// Panics if `allow_credentials` is `true` and `allowed_origins` contains `"*"`.
    /// This violates the CORS specification and is a security risk.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use brrtrouter::middleware::CorsMiddleware;
    /// use http::Method;
    ///
    /// let cors = CorsMiddleware::new(
    ///     vec!["https://example.com".to_string()],
    ///     vec!["Content-Type".to_string()],
    ///     vec![Method::GET, Method::POST],
    ///     true,  // allow credentials
    ///     vec!["X-Total-Count".to_string()],  // expose headers
    ///     Some(3600),  // cache preflight for 1 hour
    /// );
    /// ```
    ///
    /// JSF Compliance: Panics only during initialization, never on hot path
    /// This method is only called during startup in templates/main.rs.txt
    #[allow(clippy::panic)]
    pub fn new(
        allowed_origins: Vec<String>,
        allowed_headers: Vec<String>,
        allowed_methods: Vec<Method>,
        allow_credentials: bool,
        expose_headers: Vec<String>,
        max_age: Option<u32>,
    ) -> Self {
        // Determine origin validation strategy
        let origin_validation = if allowed_origins.iter().any(|o| o == "*") {
            OriginValidation::Wildcard
        } else {
            OriginValidation::Exact(allowed_origins)
        };

        // Validate: cannot use wildcard with credentials (CORS spec requirement)
        // This panic is intentional: invalid configuration should fail fast at startup
        if allow_credentials && origin_validation.is_wildcard() {
            panic!(
                "CORS configuration error: Cannot use wildcard origin (*) with credentials. \
                When allow_credentials is true, you must specify exact origins."
            );
        }

        Self {
            origin_validation,
            allowed_headers,
            allowed_methods,
            allow_credentials,
            expose_headers,
            max_age,
            route_policies: std::collections::HashMap::new(),
            metrics_sink: None,
            trust_forwarded_host: false,
            allow_private_network_access: false,
            prebuilt: OnceLock::new(),
        }
    }

    /// Create a route-aware CORS middleware with OpenAPI route policies
    ///
    /// This constructor allows you to provide route-specific CORS policies
    /// extracted from OpenAPI `x-cors` extensions. Routes with `x-cors` will
    /// use their specific policy, others will use the global config.
    ///
    /// # Arguments
    ///
    /// * `global_config` - Global CORS configuration (used as fallback)
    /// * `route_policies` - Map of handler names to route-specific CORS policies
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use brrtrouter::middleware::{CorsMiddleware, RouteCorsPolicy};
    /// use brrtrouter::spec::load_spec;
    /// use std::collections::HashMap;
    ///
    /// let (routes, _) = load_spec("openapi.yaml")?;
    /// let route_policies = build_route_cors_map(&routes);
    ///
    /// let global_cors = CorsMiddlewareBuilder::new()
    ///     .allowed_origins(&["https://example.com"])
    ///     .build()?;
    ///
    /// let cors = CorsMiddleware::with_route_policies(global_cors, route_policies);
    /// ```
    pub fn with_route_policies(
        global_config: CorsMiddleware,
        route_policies: std::collections::HashMap<String, RouteCorsPolicy>,
    ) -> Self {
        Self {
            origin_validation: global_config.origin_validation,
            allowed_headers: global_config.allowed_headers,
            allowed_methods: global_config.allowed_methods,
            allow_credentials: global_config.allow_credentials,
            expose_headers: global_config.expose_headers,
            max_age: global_config.max_age,
            route_policies,
            metrics_sink: global_config.metrics_sink,
            trust_forwarded_host: global_config.trust_forwarded_host,
            allow_private_network_access: global_config.allow_private_network_access,
            prebuilt: OnceLock::new(),
        }
    }

    /// Create a new CORS middleware with regex pattern matching
    ///
    /// Allows origins that match any of the provided regex patterns.
    ///
    /// # Arguments
    ///
    /// * `origin_patterns` - Vector of regex patterns (e.g., `vec![r"^https://.*\.example\.com$"]`)
    /// * `allowed_headers` - List of allowed headers
    /// * `allowed_methods` - List of allowed HTTP methods
    /// * `allow_credentials` - If `true`, sets `Access-Control-Allow-Credentials: true`
    /// * `expose_headers` - List of headers to expose to JavaScript
    /// * `max_age` - Preflight cache duration in seconds
    ///
    /// # Panics
    ///
    /// Panics if any regex pattern is invalid or if `allow_credentials` is `true` with wildcard patterns.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use brrtrouter::middleware::CorsMiddleware;
    /// use http::Method;
    ///
    /// let cors = CorsMiddleware::with_regex_patterns(
    ///     vec![r"^https://.*\.example\.com$".to_string()],
    ///     vec!["Content-Type".to_string()],
    ///     vec![Method::GET, Method::POST],
    ///     false,
    ///     vec![],
    ///     None,
    /// );
    /// ```
    ///
    /// JSF Compliance: Panics only during initialization, never on hot path
    /// This method is only called during startup in templates/main.rs.txt
    #[allow(clippy::panic)]
    pub fn with_regex_patterns(
        origin_patterns: Vec<String>,
        allowed_headers: Vec<String>,
        allowed_methods: Vec<Method>,
        allow_credentials: bool,
        expose_headers: Vec<String>,
        max_age: Option<u32>,
    ) -> Self {
        // Compile regex patterns
        let patterns: Result<Vec<Regex>, _> =
            origin_patterns.iter().map(|p| Regex::new(p)).collect();

        // This panic is intentional: invalid configuration should fail fast at startup
        let patterns = patterns.unwrap_or_else(|e| {
            panic!("CORS configuration error: Invalid regex pattern: {}", e);
        });

        let origin_validation = OriginValidation::Regex(patterns);

        // Validate: cannot use wildcard with credentials
        // This panic is intentional: invalid configuration should fail fast at startup
        if allow_credentials && origin_validation.is_wildcard() {
            panic!(
                "CORS configuration error: Cannot use wildcard patterns with credentials. \
                When allow_credentials is true, you must use exact origins or specific regex patterns."
            );
        }

        Self {
            origin_validation,
            allowed_headers,
            allowed_methods,
            allow_credentials,
            expose_headers,
            max_age,
            route_policies: std::collections::HashMap::new(),
            metrics_sink: None,
            trust_forwarded_host: false,
            allow_private_network_access: false,
            prebuilt: OnceLock::new(),
        }
    }

    /// Create a new CORS middleware with custom validation function
    ///
    /// Allows origins based on a custom validation function.
    ///
    /// # Arguments
    ///
    /// * `validator` - Function that takes an origin string and returns `true` if allowed
    /// * `allowed_headers` - List of allowed headers
    /// * `allowed_methods` - List of allowed HTTP methods
    /// * `allow_credentials` - If `true`, sets `Access-Control-Allow-Credentials: true`
    /// * `expose_headers` - List of headers to expose to JavaScript
    /// * `max_age` - Preflight cache duration in seconds
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use brrtrouter::middleware::CorsMiddleware;
    /// use http::Method;
    ///
    /// let cors = CorsMiddleware::with_custom_validator(
    ///     |origin: &str| origin.ends_with(".example.com"),
    ///     vec!["Content-Type".to_string()],
    ///     vec![Method::GET, Method::POST],
    ///     false,
    ///     vec![],
    ///     None,
    /// );
    /// ```
    pub fn with_custom_validator<F>(
        validator: F,
        allowed_headers: Vec<String>,
        allowed_methods: Vec<Method>,
        allow_credentials: bool,
        expose_headers: Vec<String>,
        max_age: Option<u32>,
    ) -> Self
    where
        F: Fn(&str) -> bool + Send + Sync + 'static,
    {
        let origin_validation = OriginValidation::Custom(Arc::new(validator));

        Self {
            origin_validation,
            allowed_headers,
            allowed_methods,
            allow_credentials,
            expose_headers,
            max_age,
            route_policies: std::collections::HashMap::new(),
            metrics_sink: None,
            trust_forwarded_host: false,
            allow_private_network_access: false,
            prebuilt: OnceLock::new(),
        }
    }

    /// Get route-specific CORS policy for a handler
    ///
    /// # Arguments
    ///
    /// * `handler_name` - The handler name to look up
    ///
    /// # Returns
    ///
    /// Route-specific policy if found, otherwise `Inherit` (use global config)
    fn get_route_policy(&self, handler_name: &str) -> &RouteCorsPolicy {
        // Borrowed: cloning a `Custom` policy copied its header and method lists per request.
        self.route_policies.get(handler_name).unwrap_or(&INHERIT)
    }

    /// Create a new CORS middleware with legacy configuration (backward compatibility)
    ///
    /// This method maintains backward compatibility with the old API.
    /// For new code, prefer using `CorsMiddlewareBuilder` for a more ergonomic API.
    ///
    /// # Arguments
    ///
    /// * `allowed_origins` - List of allowed origins
    /// * `allowed_headers` - List of allowed headers
    /// * `allowed_methods` - List of allowed HTTP methods
    ///
    /// # Defaults
    ///
    /// - `allow_credentials`: `false`
    /// - `expose_headers`: empty
    /// - `max_age`: `None` (no preflight caching)
    pub fn new_legacy(
        allowed_origins: Vec<String>,
        allowed_headers: Vec<String>,
        allowed_methods: Vec<Method>,
    ) -> Self {
        Self::new(
            allowed_origins,
            allowed_headers,
            allowed_methods,
            false,  // no credentials by default
            vec![], // no exposed headers
            None,   // no preflight caching
        )
    }

    /// Validate an origin against the allowed origins list
    ///
    /// Returns the validated origin string if valid, None otherwise.
    /// Supports exact matching, wildcard, regex patterns, and custom validators.
    /// Uses route-specific config if available, otherwise falls back to global config.
    ///
    /// **JSF Compliance**: All configuration is pre-processed at startup.
    /// This method only performs O(1) HashMap lookups and string comparisons and does not
    /// allocate: the value it returns borrows the request's `Origin` (or is `"*"`).
    ///
    /// # Arguments
    ///
    /// * `origin` - The Origin header value from the request
    /// * `handler_name` - The handler name (for route-specific config lookup)
    ///
    /// # Returns
    ///
    /// * `Some(origin)` - If origin is allowed (the value to use in headers: the origin, or `*`)
    /// * `None` - If origin is not allowed or CORS is disabled for this route
    fn validate_origin<'a>(&self, origin: &'a str, handler_name: &str) -> Option<&'a str> {
        // Check route-specific policy first
        let validation = match self.get_route_policy(handler_name) {
            RouteCorsPolicy::Disabled => {
                // CORS is disabled for this route - return None to prevent CORS headers
                return None;
            }
            // Use global config
            RouteCorsPolicy::Inherit => &self.origin_validation,
            // Use route-specific config
            RouteCorsPolicy::Custom(route_config) => &route_config.origin_validation,
        };

        if validation.is_allowed(origin) {
            // For wildcard, return "*", otherwise return the origin itself
            if validation.is_wildcard() {
                Some("*")
            } else {
                Some(origin)
            }
        } else {
            None
        }
    }

    /// Check if a request is same-origin (no CORS headers needed)
    ///
    /// Same-origin requests don't need CORS headers. This function extracts
    /// the server origin from the request and compares it to the request origin.
    ///
    /// # Arguments
    ///
    /// * `req` - The incoming request
    /// * `origin` - The Origin header value
    ///
    /// # Returns
    ///
    /// * `true` - Request is same-origin (skip CORS headers)
    /// * `false` - Request is cross-origin (add CORS headers)
    ///
    /// # Port Handling
    ///
    /// This function properly handles port comparison:
    /// - Default ports: 80 for http, 443 for https
    /// - Host header without port uses default port based on Origin scheme
    /// - Both hostname and port must match for same-origin
    fn is_same_origin(&self, req: &HandlerRequest, origin: &str) -> bool {
        let host_header = match effective_server_authority(req, self.trust_forwarded_host) {
            Some(c) => c,
            None => return false, // No Host / forwarded authority, assume cross-origin
        };
        let host_header: &str = host_header.as_ref();

        // Parse origin to extract scheme, hostname, and port
        // Origin format: scheme://hostname:port or scheme://hostname
        // Exactly one "://": anything else is not an origin (no allocation to find out).
        let Some((origin_scheme, origin_authority)) = origin.split_once("://") else {
            return false; // Invalid origin format
        };
        if origin_authority.contains("://") {
            return false; // Invalid origin format
        }

        // Determine default port based on scheme
        let default_port = match origin_scheme {
            "https" => 443,
            "http" => 80,
            _ => return false, // Unknown scheme
        };

        // Extract hostname and port from origin
        // Handle IPv6 addresses: [::1]:8080 format
        let (origin_hostname, origin_port) = if origin_authority.starts_with('[') {
            // IPv6 address: look for ]: as port delimiter
            if let Some(close_bracket) = origin_authority.find(']') {
                let hostname = &origin_authority[..=close_bracket];
                if let Some(port_start) = origin_authority[close_bracket + 1..].find(':') {
                    let port_str = &origin_authority[close_bracket + 1 + port_start + 1..];
                    // Parse port, treating parse failures as distinct from valid port 0
                    let port = port_str.parse::<u16>().ok();
                    (hostname, port)
                } else {
                    (hostname, None)
                }
            } else {
                // Malformed IPv6 (no closing bracket) - treat as invalid
                return false;
            }
        } else if let Some(colon_pos) = origin_authority.find(':') {
            // IPv4 or hostname:port format
            let hostname = &origin_authority[..colon_pos];
            let port_str = &origin_authority[colon_pos + 1..];
            // Parse port, treating parse failures as distinct from valid port 0
            let port = port_str.parse::<u16>().ok();
            (hostname, port)
        } else {
            (origin_authority, None)
        };

        // Parse Host header: hostname:port or hostname
        // Handle IPv6 addresses: [::1]:8080 format
        let (host_hostname, host_port) = if host_header.starts_with('[') {
            // IPv6 address: look for ]: as port delimiter
            if let Some(close_bracket) = host_header.find(']') {
                let hostname = &host_header[..=close_bracket];
                if let Some(port_start) = host_header[close_bracket + 1..].find(':') {
                    let port_str = &host_header[close_bracket + 1 + port_start + 1..];
                    // Parse port, treating parse failures as distinct from valid port 0
                    let port = port_str.parse::<u16>().ok();
                    (hostname, port)
                } else {
                    (hostname, None)
                }
            } else {
                // Malformed IPv6 (no closing bracket) - treat as invalid
                return false;
            }
        } else if let Some(colon_pos) = host_header.find(':') {
            // IPv4 or hostname:port format
            let hostname = &host_header[..colon_pos];
            let port_str = &host_header[colon_pos + 1..];
            // Parse port, treating parse failures as distinct from valid port 0
            let port = port_str.parse::<u16>().ok();
            (hostname, port)
        } else {
            (host_header, None)
        };

        // Compare hostnames first (case-insensitive per RFC)
        if !host_hostname.eq_ignore_ascii_case(origin_hostname) {
            return false; // Different hostnames = different origins
        }

        // Compare ports with proper handling of explicit vs implicit ports
        // Per browser same-origin policy: ports must match exactly
        // - If Origin has explicit port and Host has no port: only match if Origin port is default
        // - If Origin has no port and Host has no port: match (both use default)
        // - If Origin has no port and Host has explicit port: only match if Host port is default
        // - If both have ports: compare directly
        match (origin_port, host_port) {
            (Some(origin_p), Some(host_p)) => {
                // Both have explicit ports - must match exactly
                origin_p == host_p
            }
            (Some(origin_p), None) => {
                // Origin has explicit port, Host has no port
                // Only match if Origin port is the default port
                origin_p == default_port
            }
            (None, Some(host_p)) => {
                // Origin has no port, Host has explicit port
                // Only match if Host port is the default port
                host_p == default_port
            }
            (None, None) => {
                // Neither has explicit port - both use default, so they match
                true
            }
        }
    }

    /// Validate a preflight request
    ///
    /// Checks that the requested method and headers are in the allowed lists.
    /// Uses route-specific config if available.
    ///
    /// # Arguments
    ///
    /// * `req` - The OPTIONS request
    /// * `origin` - The validated origin
    ///
    /// # Returns
    ///
    /// * [`CorsPreflightOutcome::Success`] — Valid preflight with CORS headers
    /// * [`CorsPreflightOutcome::NotPreflight`] — Missing `Access-Control-Request-Method` (regular OPTIONS)
    /// * [`CorsPreflightOutcome::Denied`] — Preflight attempted but method/headers invalid or disallowed
    fn handle_preflight(&self, req: &HandlerRequest, origin: &str) -> CorsPreflightOutcome {
        // Get route-specific policy first
        let policy = self.get_route_policy(&req.handler_name);
        let (allowed_methods, allowed_headers, allow_credentials, max_age) = match *policy {
            RouteCorsPolicy::Disabled => {
                // CORS is disabled — caller should have short-circuited; treat as non-preflight.
                return CorsPreflightOutcome::NotPreflight;
            }
            RouteCorsPolicy::Inherit => {
                // Use global config
                (
                    &self.allowed_methods,
                    &self.allowed_headers,
                    self.allow_credentials,
                    self.max_age,
                )
            }
            RouteCorsPolicy::Custom(ref route_config) => {
                // Use route-specific config (use ref to avoid move)
                (
                    &route_config.allowed_methods,
                    &route_config.allowed_headers,
                    route_config.allow_credentials,
                    route_config.max_age,
                )
            }
        };
        // Missing Access-Control-Request-Method => not a CORS preflight (regular OPTIONS).
        let acrm = match req.get_header("access-control-request-method") {
            Some(m) => m,
            None => return CorsPreflightOutcome::NotPreflight,
        };

        let requested_method = match acrm.parse::<Method>() {
            Ok(m) => m,
            Err(_) => {
                warn!(
                    "CORS preflight: invalid Access-Control-Request-Method: {}",
                    acrm
                );
                return CorsPreflightOutcome::Denied;
            }
        };

        // Validate method
        if !allowed_methods.contains(&requested_method) {
            warn!(
                "CORS preflight: method {} not in allowed methods",
                requested_method.as_str()
            );
            return CorsPreflightOutcome::Denied;
        }

        // Extract and validate requested headers
        let requested_headers = req.get_header("access-control-request-headers");
        if let Some(headers_str) = requested_headers {
            let requested_headers_list: Vec<&str> =
                headers_str.split(',').map(|h| h.trim()).collect();

            // Check if all requested headers are allowed
            // If allowed_headers contains "*", allow all
            let allow_all_headers = allowed_headers.iter().any(|h| h == "*");
            if !allow_all_headers {
                for header in &requested_headers_list {
                    if !allowed_headers
                        .iter()
                        .any(|h| h.eq_ignore_ascii_case(header))
                    {
                        warn!("CORS preflight: header '{}' not in allowed headers", header);
                        return CorsPreflightOutcome::Denied;
                    }
                }
            }
        }

        // Build preflight response with CORS headers
        let mut headers = HeaderVec::new();
        headers.push((
            std::sync::Arc::from("access-control-allow-origin"),
            SharedStr::from(origin),
        ));
        headers.push((
            std::sync::Arc::from("access-control-allow-methods"),
            SharedStr::from(
                allowed_methods
                    .iter()
                    .map(|m| m.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
            ),
        ));
        headers.push((
            std::sync::Arc::from("access-control-allow-headers"),
            SharedStr::from(allowed_headers.join(", ")),
        ));

        // Add credentials header if enabled
        if allow_credentials {
            headers.push((
                std::sync::Arc::from("access-control-allow-credentials"),
                SharedStr::from("true"),
            ));
        }

        // Add preflight cache duration if configured
        if let Some(age) = max_age {
            headers.push((
                std::sync::Arc::from("access-control-max-age"),
                SharedStr::from_fmt(format_args!("{age}")),
            ));
        }

        let pna_requested = req
            .get_header("access-control-request-private-network")
            .is_some_and(|v| v.is_empty() || v.eq_ignore_ascii_case("true"));
        if self.allow_private_network_access && pna_requested {
            headers.push((
                std::sync::Arc::from("access-control-allow-private-network"),
                SharedStr::from("true"),
            ));
        }

        // Vary for caches — merge with any prior tokens (preflight responses are usually fresh)
        let vary_merged = vary_merge::merge_vary_field_value(
            None,
            cors_vary_tokens(self.allow_private_network_access),
        );
        headers.push((std::sync::Arc::from("vary"), SharedStr::from(vary_merged)));

        // Empty JSON object — not `null` — so OpenAPI response validation (`type: object`) passes
        // when middleware short-circuits OPTIONS (e.g. `options_user` documents `200` + JSON schema).
        CorsPreflightOutcome::Success(HandlerResponse::new(200, headers, serde_json::json!({})))
    }

    /// Create a permissive CORS middleware for development/testing
    ///
    /// This configuration allows all origins and is suitable for development
    /// and testing environments. **Do not use in production.**
    ///
    /// Configuration:
    /// - `allowed_origins`: `["*"]` (all origins)
    /// - `allowed_headers`: `["Content-Type", "Authorization"]`
    /// - `allowed_methods`: `GET, POST, PUT, DELETE, OPTIONS, QUERY`
    /// - `allow_credentials`: `false` (cannot be true with wildcard)
    /// - `expose_headers`: `[]` (empty)
    /// - `max_age`: `None` (no preflight caching)
    ///
    /// # Example
    ///
    /// ```rust
    /// use brrtrouter::middleware::CorsMiddleware;
    ///
    /// let cors = CorsMiddleware::permissive();
    /// // Allows all origins - suitable for development only
    /// ```
    pub fn permissive() -> Self {
        Self {
            origin_validation: OriginValidation::Wildcard,
            allowed_headers: vec!["Content-Type".into(), "Authorization".into()],
            allowed_methods: default_cors_allowed_methods(),
            allow_credentials: false, // Cannot be true with wildcard
            expose_headers: vec![],
            max_age: None,
            route_policies: std::collections::HashMap::new(),
            metrics_sink: None,
            trust_forwarded_host: false,
            allow_private_network_access: false,
            prebuilt: OnceLock::new(),
        }
    }
}

/// Default CORS policy - secure by default
///
/// The default configuration is secure and requires explicit origin configuration.
/// For development/testing, use `CorsMiddleware::permissive()` instead.
impl Default for CorsMiddleware {
    /// Create a default CORS middleware (secure configuration)
    ///
    /// Default configuration:
    /// - `allowed_origins`: `[]` (empty - no origins allowed, requires explicit configuration)
    /// - `allowed_headers`: `["Content-Type", "Authorization"]`
    /// - `allowed_methods`: `GET, POST, PUT, DELETE, OPTIONS, QUERY`
    /// - `allow_credentials`: `false`
    /// - `expose_headers`: `[]` (empty)
    /// - `max_age`: `None` (no preflight caching)
    ///
    /// # Security
    ///
    /// This default is secure - it allows no origins by default, requiring explicit
    /// configuration. For development/testing, use `CorsMiddleware::permissive()`.
    ///
    /// # Example
    ///
    /// ```rust
    /// use brrtrouter::middleware::CorsMiddleware;
    ///
    /// // Secure default - no origins allowed
    /// let cors = CorsMiddleware::default();
    ///
    /// // For development, use permissive
    /// let cors_dev = CorsMiddleware::permissive();
    /// ```
    fn default() -> Self {
        Self {
            origin_validation: OriginValidation::Exact(vec![]), // Empty - secure by default
            allowed_headers: vec!["Content-Type".into(), "Authorization".into()],
            allowed_methods: default_cors_allowed_methods(),
            allow_credentials: false,
            expose_headers: vec![],
            max_age: None,
            route_policies: std::collections::HashMap::new(),
            metrics_sink: None,
            trust_forwarded_host: false,
            allow_private_network_access: false,
            prebuilt: OnceLock::new(),
        }
    }
}

impl Middleware for CorsMiddleware {
    /// `after` reads `Origin`, and `Host` or the forwarded headers for the same-origin check.
    fn after_request_parts(&self) -> AfterRequestParts {
        AfterRequestParts::NONE.with_headers(AFTER_HEADERS)
    }

    /// Handle CORS preflight requests (OPTIONS)
    ///
    /// Validates the Origin header and requested method/headers, then returns
    /// a preflight response with appropriate CORS headers. Invalid preflight
    /// requests return 403 Forbidden.
    ///
    /// # Arguments
    ///
    /// * `req` - The incoming request
    ///
    /// # Returns
    ///
    /// - `Some(response)` - For OPTIONS requests (preflight with CORS headers or 403)
    /// - `None` - For all other requests (proceed to handler)
    fn before(&self, req: &HandlerRequest) -> Option<HandlerResponse> {
        // Check if CORS is disabled for this route
        if matches!(
            self.get_route_policy(&req.handler_name),
            RouteCorsPolicy::Disabled
        ) {
            self.record_cors_route_disabled();
            // CORS is disabled - for OPTIONS requests, return 200 OK without CORS headers
            if req.method == Method::OPTIONS {
                return Some(HandlerResponse::new(
                    200,
                    HeaderVec::new(),
                    serde_json::json!({}),
                ));
            }
            // For non-OPTIONS requests, proceed normally (no CORS headers will be added in after())
            return None;
        }

        // Handle preflight (OPTIONS) requests
        if req.method == Method::OPTIONS {
            // Extract and validate Origin header
            let origin = match req.get_header("origin") {
                Some(o) => o,
                None => {
                    // No Origin header - not a CORS request, but still handle OPTIONS
                    // Return 200 OK without CORS headers
                    return Some(HandlerResponse::new(
                        200,
                        HeaderVec::new(),
                        serde_json::json!({}),
                    ));
                }
            };

            // Get handler name for route-specific config lookup
            let handler_name = req.handler_name.as_str();

            // Validate origin (uses route-specific config if available)
            let validated_origin = match self.validate_origin(origin, handler_name) {
                Some(o) => o,
                None => {
                    warn!("CORS preflight: invalid origin '{}'", origin);
                    self.record_cors_origin_rejection();
                    // Return 403 Forbidden for invalid origin (no CORS headers)
                    return Some(HandlerResponse::error(
                        403,
                        "Origin not allowed by CORS policy",
                    ));
                }
            };

            // Handle preflight validation
            // BUG FIX: Distinguish between "not a preflight" (None) and "invalid preflight" (Some(403))
            // Per CORS spec: Missing Access-Control-Request-Method means it's a regular OPTIONS request,
            // not a preflight. Regular OPTIONS requests should proceed to handler or return 200/204.
            match self.handle_preflight(req, validated_origin) {
                CorsPreflightOutcome::Success(response) => Some(response),
                CorsPreflightOutcome::NotPreflight => None, // Regular OPTIONS — handler may respond
                CorsPreflightOutcome::Denied => {
                    self.record_cors_preflight_denial();
                    Some(HandlerResponse::error(403, "CORS preflight request denied"))
                }
            }
        } else {
            // Non-OPTIONS request - validate origin but don't short-circuit
            // We'll add CORS headers in after() if origin is valid
            if let Some(origin) = req.get_header("origin") {
                if self.validate_origin(origin, &req.handler_name).is_none() {
                    warn!("CORS: invalid origin '{}'", origin);
                    self.record_cors_origin_rejection();
                    // Return 403 Forbidden for invalid origin
                    return Some(HandlerResponse::error(
                        403,
                        "Origin not allowed by CORS policy",
                    ));
                }
            }
            None
        }
    }

    /// Add CORS headers to the response after handler execution
    ///
    /// Called for all non-OPTIONS requests. Validates the Origin header and adds
    /// CORS headers only for valid cross-origin requests. Same-origin requests
    /// skip CORS headers.
    ///
    /// # Arguments
    ///
    /// * `req` - The original request (used to extract Origin header)
    /// * `res` - The response to modify (headers added in-place)
    /// * `_latency` - Request processing duration (unused)
    ///
    /// # Headers Added
    ///
    /// - `Access-Control-Allow-Origin`: Single validated origin (never comma-separated)
    /// - `Access-Control-Allow-Methods`: Comma-separated list of allowed methods
    /// - `Access-Control-Allow-Headers`: Comma-separated list of allowed headers
    /// - `Vary: Origin`: Indicates response varies based on Origin header
    fn after(&self, req: &HandlerRequest, res: &mut HandlerResponse, _latency: Duration) {
        // Extract Origin header
        let origin = match req.get_header("origin") {
            Some(o) => o,
            None => {
                // No Origin header - not a CORS request, skip CORS headers
                return;
            }
        };

        // Check if same-origin (skip CORS headers for same-origin requests)
        if self.is_same_origin(req, origin) {
            debug!("CORS: same-origin request, skipping CORS headers");
            return;
        }

        // Get route-specific policy first
        let policy = self.get_route_policy(&req.handler_name);

        // Check if CORS is disabled for this route
        if matches!(policy, RouteCorsPolicy::Disabled) {
            debug!(
                "CORS: disabled for route '{}', skipping CORS headers",
                req.handler_name
            );
            return;
        }

        // The route's own configuration if it has one, else the global one, each with the header
        // values that were joined once for it.
        let prebuilt = self.prebuilt();
        let (allow_credentials, expose_headers, values) = match policy {
            RouteCorsPolicy::Custom(route_config) => (
                route_config.allow_credentials,
                &route_config.expose_headers,
                prebuilt
                    .routes
                    .get(req.handler_name.as_str())
                    .unwrap_or(&prebuilt.global),
            ),
            RouteCorsPolicy::Inherit | RouteCorsPolicy::Disabled => (
                self.allow_credentials,
                &self.expose_headers,
                &prebuilt.global,
            ),
        };

        // Validate origin (uses route-specific config if available)
        let validated_origin = match self.validate_origin(origin, &req.handler_name) {
            Some(o) => o,
            None => {
                // Invalid origin - should have been caught in before(), but log and skip
                warn!(
                    "CORS: invalid origin '{}' in after() - should have been caught in before()",
                    origin
                );
                return;
            }
        };

        // The names and the policy's joined lists are shared (a reference-count increment each);
        // a value that depends on the request (the origin) is copied into the response.
        let names = &*HEADER_NAMES;

        // Set CORS headers (only one origin per response - CORS spec requirement)
        res.set_header_shared(&names.allow_origin, validated_origin);

        // Set allowed methods and headers
        res.set_header_shared(&names.allow_methods, values.allow_methods.clone());
        res.set_header_shared(&names.allow_headers, values.allow_headers.clone());

        // Add credentials header if enabled
        if allow_credentials {
            res.set_header_shared(&names.allow_credentials, "true");
        }

        // Add exposed headers if configured; Server-Timing is always exposed while it is on.
        // A response that already exposes headers (a handler's or a proxied backend's value)
        // keeps them: its names first, then the configured ones, each once.
        match res
            .get_header("access-control-expose-headers")
            .map(str::to_owned)
        {
            None => {
                if let Some(exposed) = &values.expose_headers {
                    res.set_header_shared(&names.expose_headers, exposed.clone());
                }
            }
            Some(already) => {
                if let Some(exposed) = exposed_header_list(
                    Some(&already),
                    expose_headers,
                    crate::server::server_timing::enabled(),
                ) {
                    res.set_header_shared(&names.expose_headers, exposed);
                }
            }
        }
        // Resource Timing exposes a cross-origin response's timing phases only with Timing-Allow-Origin
        if crate::server::server_timing::enabled() {
            res.set_header_shared(&names.timing_allow_origin, validated_origin);
        }

        if self.allow_private_network_access {
            res.set_header_shared(&names.allow_private_network, "true");
        }

        // `Vary`: the prebuilt value when the response has none, else merged with what is there.
        let vary = match res.get_header("vary") {
            None => prebuilt.vary.clone(),
            existing => SharedStr::from(vary_merge::merge_vary_field_value(
                existing,
                cors_vary_tokens(self.allow_private_network_access),
            )),
        };
        res.set_header_shared(&names.vary, vary);
    }
}

/// `Access-Control-Expose-Headers` value: what the response already exposes (a handler's or a proxied backend's
/// value), then the configured list, then `server-timing` when that header is on; each name once, whatever its
/// case. `None` when there is nothing to expose.
fn exposed_header_list(
    existing: Option<&str>,
    configured: &[String],
    server_timing: bool,
) -> Option<String> {
    let mut list: Vec<&str> = Vec::new();
    let candidates = existing
        .into_iter()
        .flat_map(|v| v.split(','))
        .chain(configured.iter().map(String::as_str))
        .chain(server_timing.then_some(crate::server::server_timing::HEADER));
    for name in candidates.map(str::trim).filter(|n| !n.is_empty()) {
        if !list.iter().any(|h| h.eq_ignore_ascii_case(name)) {
            list.push(name);
        }
    }
    (!list.is_empty()).then(|| list.join(", "))
}

#[cfg(test)]
mod exposed_header_tests {
    use super::exposed_header_list;

    #[test]
    fn existing_exposed_headers_are_kept() {
        assert_eq!(
            exposed_header_list(Some("X-Request-Id, x-total-count"), &[], true).as_deref(),
            Some("X-Request-Id, x-total-count, server-timing")
        );
        assert_eq!(
            exposed_header_list(
                Some("x-request-id"),
                &["X-Request-Id".to_string(), "etag".to_string()],
                false
            )
            .as_deref(),
            Some("x-request-id, etag")
        );
        assert_eq!(
            exposed_header_list(Some("Server-Timing"), &[], true).as_deref(),
            Some("Server-Timing")
        );
        assert_eq!(exposed_header_list(Some(" , "), &[], false), None);
    }

    #[test]
    fn server_timing_is_exposed_once_when_on() {
        assert_eq!(
            exposed_header_list(None, &[], true).as_deref(),
            Some("server-timing")
        );
        assert_eq!(exposed_header_list(None, &[], false), None);
        let configured = vec!["X-Total-Count".to_string()];
        assert_eq!(
            exposed_header_list(None, &configured, true).as_deref(),
            Some("X-Total-Count, server-timing")
        );
        assert_eq!(
            exposed_header_list(None, &configured, false).as_deref(),
            Some("X-Total-Count")
        );
        let already = vec!["Server-Timing".to_string()];
        assert_eq!(
            exposed_header_list(None, &already, true).as_deref(),
            Some("Server-Timing")
        );
    }
}

/// Story 17.2: what the `after` hook shares between requests instead of allocating, and that the
/// shared values are the ones it used to build per request. The bytes on the wire are pinned in
/// `tests/cors_wire_pin_tests.rs`; the allocation count in `benches/alloc_budget.toml`.
#[cfg(test)]
mod shared_value_tests {
    use super::*;
    use crate::ids::RequestId;
    use crate::router::ParamVec;
    use may::sync::mpsc;

    const ORIGIN: &str = "https://app.example";

    fn request(handler_name: &str, headers: &[(&str, &str)]) -> HandlerRequest {
        let (reply_tx, _) = mpsc::channel();
        HandlerRequest {
            request_id: RequestId::new(),
            method: Method::GET,
            path: "/pets/{id}".into(),
            handler_name: handler_name.to_string().into(),
            path_params: ParamVec::new(),
            query_params: ParamVec::new(),
            raw_query: None,
            headers: headers
                .iter()
                .map(|(k, v)| (Arc::from(*k), (*v).into()))
                .collect(),
            cookies: HeaderVec::new(),
            body: None,
            jwt_claims: None,
            reply_tx,
            queue_guard: None,
            span: tracing::Span::none(),
        }
    }

    fn cors() -> CorsMiddleware {
        CorsMiddleware::new(
            vec![ORIGIN.to_string()],
            vec!["Content-Type".to_string(), "Authorization".to_string()],
            vec![Method::GET, Method::POST],
            false,
            vec!["X-Total-Count".to_string()],
            None,
        )
    }

    fn after(cors: &CorsMiddleware, req: &HandlerRequest) -> HandlerResponse {
        let mut res = HandlerResponse::new(200, HeaderVec::new(), serde_json::json!({}));
        cors.after(req, &mut res, Duration::ZERO);
        res
    }

    fn pairs(res: &HandlerResponse) -> Vec<(&str, &str)> {
        res.headers
            .iter()
            .map(|(k, v)| (k.as_ref(), v.as_str()))
            .collect()
    }

    #[test]
    fn cors_17_2_positive_header_names_are_shared_between_responses() {
        let cors = cors();
        let req = request("get_pet", &[("origin", ORIGIN), ("host", "api.example")]);
        let (first, second) = (after(&cors, &req), after(&cors, &req));
        assert!(!first.headers.is_empty());
        assert_eq!(pairs(&first), pairs(&second));
        for ((a, _), (b, _)) in first.headers.iter().zip(second.headers.iter()) {
            assert!(Arc::ptr_eq(a, b), "{a} was allocated again");
        }
    }

    #[test]
    fn cors_17_2_positive_prebuilt_values_are_what_was_joined_per_request() {
        let cors = cors();
        let values = &cors.prebuilt().global;
        assert_eq!(values.allow_methods, "GET, POST");
        assert_eq!(values.allow_headers, "Content-Type, Authorization");
        assert_eq!(
            values.expose_headers.as_ref().map(SharedStr::as_str),
            exposed_header_list(
                None,
                &cors.expose_headers,
                crate::server::server_timing::enabled()
            )
            .as_deref()
        );
        assert_eq!(cors.prebuilt().vary, "Origin");
        let res = after(
            &cors,
            &request("get_pet", &[("origin", ORIGIN), ("host", "api.example")]),
        );
        assert_eq!(
            res.get_header("access-control-allow-methods"),
            Some("GET, POST")
        );
        assert_eq!(
            res.get_header("access-control-allow-headers"),
            Some("Content-Type, Authorization")
        );
        assert_eq!(res.get_header("access-control-allow-origin"), Some(ORIGIN));
        assert_eq!(res.get_header("vary"), Some("Origin"));
    }

    #[test]
    fn cors_17_2_positive_route_with_its_own_policy_uses_its_own_values() {
        let mut route = RouteCorsConfig::default().with_origins(&[ORIGIN]);
        route.allowed_methods = vec![Method::DELETE];
        route.allowed_headers = vec!["X-Custom".to_string()];
        route.expose_headers = vec!["X-Pet-Version".to_string()];
        let mut policies = HashMap::new();
        policies.insert("delete_pet".to_string(), RouteCorsPolicy::Custom(route));
        let cors = CorsMiddleware::with_route_policies(cors(), policies);
        let headers = [("origin", ORIGIN), ("host", "api.example")];
        let own = after(&cors, &request("delete_pet", &headers));
        assert_eq!(
            own.get_header("access-control-allow-methods"),
            Some("DELETE")
        );
        assert_eq!(
            own.get_header("access-control-allow-headers"),
            Some("X-Custom")
        );
        assert!(own
            .get_header("access-control-expose-headers")
            .is_some_and(|v| v.starts_with("X-Pet-Version")));
        let inherited = after(&cors, &request("get_pet", &headers));
        assert_eq!(
            inherited.get_header("access-control-allow-methods"),
            Some("GET, POST")
        );
        assert!(inherited
            .get_header("access-control-expose-headers")
            .is_some_and(|v| v.starts_with("X-Total-Count")));
    }

    #[test]
    fn cors_17_2_positive_p3_existing_vary_merged_once() {
        let cors = cors();
        let req = request("get_pet", &[("origin", ORIGIN), ("host", "api.example")]);
        let mut res = HandlerResponse::new(200, HeaderVec::new(), serde_json::json!({}));
        res.set_header("Vary", "Accept-Encoding");
        cors.after(&req, &mut res, Duration::ZERO);
        assert_eq!(res.get_header("vary"), Some("Accept-Encoding, Origin"));
        cors.after(&req, &mut res, Duration::ZERO);
        assert_eq!(res.get_header("vary"), Some("Accept-Encoding, Origin"));
        assert_eq!(
            res.headers
                .iter()
                .filter(|(k, _)| k.eq_ignore_ascii_case("vary"))
                .count(),
            1
        );
    }

    #[test]
    fn cors_17_2_positive_p4_handler_exposed_headers_kept_and_merged() {
        let cors = cors();
        let req = request("get_pet", &[("origin", ORIGIN), ("host", "api.example")]);
        let mut res = HandlerResponse::new(200, HeaderVec::new(), serde_json::json!({}));
        res.set_header(
            "Access-Control-Expose-Headers",
            "X-Request-Id, x-total-count",
        );
        cors.after(&req, &mut res, Duration::ZERO);
        let exposed = res
            .get_header("access-control-expose-headers")
            .unwrap_or("");
        // The handler's names first and as it wrote them; the configured name is not repeated.
        assert!(
            exposed.starts_with("X-Request-Id, x-total-count"),
            "{exposed}"
        );
        assert_eq!(
            exposed
                .to_ascii_lowercase()
                .matches("x-total-count")
                .count(),
            1
        );
    }

    #[test]
    fn cors_17_2_negative_changing_private_network_access_rebuilds_vary() {
        let cors = cors();
        assert_eq!(cors.prebuilt().vary, "Origin");
        // A value built before the setting changed must not survive it.
        let cors = cors.with_allow_private_network_access(true);
        assert_eq!(
            cors.prebuilt().vary,
            "Origin, Access-Control-Request-Private-Network"
        );
    }

    #[test]
    fn cors_17_2_negative_n1_disallowed_origin_adds_nothing() {
        let cors = cors();
        let req = request(
            "get_pet",
            &[("origin", "https://evil.example"), ("host", "api.example")],
        );
        assert_eq!(cors.before(&req).map(|r| r.status), Some(403));
        assert!(after(&cors, &req).headers.is_empty());
        assert_eq!(cors.validate_origin("https://APP.example", "get_pet"), None);
        assert_eq!(cors.validate_origin(ORIGIN, "get_pet"), Some(ORIGIN));
        assert_eq!(
            CorsMiddleware::permissive().validate_origin("https://any.example", "get_pet"),
            Some("*")
        );
    }

    #[test]
    fn cors_17_2_negative_n2_disabled_route_adds_nothing() {
        let mut policies = HashMap::new();
        policies.insert("get_pet".to_string(), RouteCorsPolicy::Disabled);
        let cors = CorsMiddleware::with_route_policies(cors(), policies);
        let req = request("get_pet", &[("origin", ORIGIN), ("host", "api.example")]);
        assert!(cors.before(&req).is_none());
        assert!(after(&cors, &req).headers.is_empty());
        assert_eq!(cors.validate_origin(ORIGIN, "get_pet"), None);
    }

    #[test]
    fn cors_17_2_negative_no_origin_same_origin_and_malformed_origin() {
        let cors = CorsMiddleware::permissive();
        assert!(
            after(&cors, &request("get_pet", &[("host", "api.example")]))
                .headers
                .is_empty()
        );
        let same = request(
            "get_pet",
            &[("origin", "https://api.example"), ("host", "api.example")],
        );
        assert!(cors.is_same_origin(&same, "https://api.example"));
        assert!(after(&cors, &same).headers.is_empty());
        // Not `scheme://authority` exactly once, or not http(s): never the same origin.
        for origin in [
            "api.example",
            "https://api.example://x",
            "https://://api.example",
            "ftp://api.example",
            "://api.example",
            "",
        ] {
            let req = request("get_pet", &[("origin", origin), ("host", "api.example")]);
            assert!(!cors.is_same_origin(&req, origin), "{origin:?}");
        }
    }
}

#[cfg(test)]
mod cors_middleware_tests {
    use super::*;
    use crate::ids::RequestId;
    use crate::router::ParamVec;
    use may::sync::mpsc;
    use std::sync::Arc;

    fn test_request(
        method: Method,
        path: &str,
        handler_name: &str,
        headers: Vec<(&str, &str)>,
    ) -> HandlerRequest {
        let (reply_tx, _) = mpsc::channel();
        let mut hv = HeaderVec::new();
        for (k, v) in headers {
            hv.push((Arc::from(k), v.to_string().into()));
        }
        HandlerRequest {
            request_id: RequestId::new(),
            method,
            path: path.to_string().into(),
            handler_name: handler_name.to_string().into(),
            path_params: ParamVec::new(),
            query_params: ParamVec::new(),
            raw_query: None,
            headers: hv,
            cookies: HeaderVec::new(),
            body: None,
            jwt_claims: None,
            reply_tx,
            queue_guard: None,
            span: tracing::Span::none(),
        }
    }

    fn cors_localhost_only() -> CorsMiddleware {
        CorsMiddleware::new(
            vec!["http://localhost:3000".to_string()],
            vec!["Content-Type".to_string()],
            vec![
                Method::GET,
                Method::POST,
                Method::PUT,
                Method::DELETE,
                Method::OPTIONS,
            ],
            false,
            vec![],
            None,
        )
    }

    /// Regression: browser POST with `application/x-www-form-urlencoded` and a disallowed
    /// `Origin` must short-circuit with JSON `{"error":...}`, not bare `null`, and must not use
    /// the default "OK" reason phrase for 403.
    #[test]
    fn post_form_urlencoded_invalid_origin_403_json_error_not_null() {
        let cors = cors_localhost_only();
        let req = test_request(
            Method::POST,
            "/form",
            "submit_form",
            vec![
                ("Origin", "https://evil.example"),
                ("Content-Type", "application/x-www-form-urlencoded"),
            ],
        );
        let early = cors
            .before(&req)
            .expect("invalid origin should short-circuit");
        assert_eq!(early.status, 403);
        assert!(
            !early.body.is_null(),
            "403 CORS rejection must not use Value::Null body (UI showed 4-byte null)"
        );
        assert_eq!(
            early.body.get("error").and_then(|v| v.as_str()),
            Some("Origin not allowed by CORS policy")
        );
    }

    #[test]
    fn options_preflight_invalid_origin_403_json_error_not_null() {
        let cors = cors_localhost_only();
        let req = test_request(
            Method::OPTIONS,
            "/form",
            "submit_form",
            vec![
                ("Origin", "https://evil.example"),
                ("Access-Control-Request-Method", "POST"),
            ],
        );
        let early = cors
            .before(&req)
            .expect("invalid origin should short-circuit");
        assert_eq!(early.status, 403);
        assert!(!early.body.is_null());
        assert_eq!(
            early.body.get("error").and_then(|v| v.as_str()),
            Some("Origin not allowed by CORS policy")
        );
    }

    #[test]
    fn post_form_urlencoded_allowed_origin_does_not_short_circuit() {
        let cors = cors_localhost_only();
        let req = test_request(
            Method::POST,
            "/form",
            "submit_form",
            vec![
                ("Origin", "http://localhost:3000"),
                ("Content-Type", "application/x-www-form-urlencoded"),
            ],
        );
        assert!(cors.before(&req).is_none());
    }

    /// Pet store `POST /webhooks` (`register_webhook`) from the API explorer with a bad `Origin`
    /// must return the same JSON error shape as other CORS rejections — not `null` / `403 OK`.
    #[test]
    fn post_json_webhooks_invalid_origin_403_json_error_not_null() {
        let cors = cors_localhost_only();
        let req = test_request(
            Method::POST,
            "/webhooks",
            "register_webhook",
            vec![
                ("Origin", "https://evil.example"),
                ("Content-Type", "application/json"),
            ],
        );
        let early = cors
            .before(&req)
            .expect("invalid origin should short-circuit");
        assert_eq!(early.status, 403);
        assert!(!early.body.is_null());
        assert_eq!(
            early.body.get("error").and_then(|v| v.as_str()),
            Some("Origin not allowed by CORS policy")
        );
        assert!(
            early.get_header("content-type").is_some(),
            "HandlerResponse::json must set Content-Type for API clients"
        );
    }
}
