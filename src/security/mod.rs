//! # Security Module
//!
//! The security module provides authentication and authorization providers for BRRTRouter,
//! implementing various security schemes defined in OpenAPI specifications.
//!
//! ## Overview
//!
//! This module implements the [`SecurityProvider`] trait for common authentication methods:
//! - **API Keys** - Header, query parameter, or cookie-based API keys
//! - **Bearer JWT** - JSON Web Token validation with signature verification
//! - **OAuth2** - OAuth2 token validation with scope checking
//!
//! Security providers are registered with the application and automatically enforced based on
//! the `security` requirements defined in your OpenAPI specification.
//!
//! ## Architecture
//!
//! Security validation follows this flow:
//!
//! 1. Request arrives with credentials (header, cookie, query param)
//! 2. Router determines which security scheme(s) are required for the route
//! 3. Appropriate [`SecurityProvider`] is invoked to validate credentials
//! 4. If validation succeeds, request proceeds to handler
//! 5. If validation fails, 401/403 response is returned
//!
//! ## Security Providers
//!
//! ### API Key Provider
//!
//! Validates simple API keys from headers, query parameters, or cookies:
//!
//! ```rust
//! use brrtrouter::security::{SecurityProvider, SecurityRequest};
//! use brrtrouter::spec::SecurityScheme;
//!
//! // Simple static API key validation
//! struct ApiKeyProvider { key: String }
//!
//! impl SecurityProvider for ApiKeyProvider {
//!     fn validate(&self, scheme: &SecurityScheme, scopes: &[String], req: &SecurityRequest) -> bool {
//!         req.get_header("x-api-key")
//!             .map(|k| k == self.key)
//!             .unwrap_or(false)
//!     }
//! }
//! ```
//!
//! ### Bearer JWT Provider
//!
//! The [`BearerJwtProvider`] validates JWTs with:
//! - Signature verification
//! - Scope checking
//! - Cookie or header extraction
//!
//! ```rust
//! use brrtrouter::security::BearerJwtProvider;
//!
//! let provider = BearerJwtProvider::new("my-secret-signature")
//!     .cookie_name("auth_token");
//! ```
//!
//! ### JWKS Bearer Provider
//!
//! The [`JwksBearerProvider`] validates JWTs using JSON Web Key Sets (JWKS).
//! This is a **standalone provider** for JWKS-based JWT validation (no SPIFFE required).
//! Use this for standard JWT validation with external identity providers (Auth0, Okta, etc.).
//!
//! ```rust
//! use brrtrouter::security::JwksBearerProvider;
//!
//! let provider = JwksBearerProvider::new("https://auth.example.com/.well-known/jwks.json")
//!     .issuer("https://auth.example.com")
//!     .audience("my-api");
//! ```
//!
//! ### SPIFFE Provider
//!
//! The [`SpiffeProvider`] validates SPIFFE JWT SVIDs (SPIFFE Verifiable Identity Documents).
//! **Requires JWKS URL** for signature verification. Use this for SPIFFE-based service identity.
//!
//! ```rust
//! use brrtrouter::security::SpiffeProvider;
//!
//! let provider = SpiffeProvider::new()
//!     .trust_domains(&["example.com"])
//!     .audiences(&["api.example.com"])
//!     .jwks_url("https://spiffe.example.com/.well-known/jwks.json"); // REQUIRED
//! ```
//!
//! **Note**: `JwksBearerProvider` and `SpiffeProvider` are independent:
//! - Use `JwksBearerProvider` for standard JWKS-based JWT validation (no SPIFFE)
//! - Use `SpiffeProvider` for SPIFFE SVID validation (requires JWKS for signature verification)
//!
//! ## System Dependencies
//!
//! The security systems work together with CORS middleware:
//!
//! ```text
//! CORS Middleware (Always Required)
//!         |
//!         | (handles preflight, adds headers)
//!         v
//! Request Processing
//!         |
//!         +------------------+
//!         |                  |
//!         v                  v
//! JWKS Bearer Provider   SPIFFE Provider
//! (standalone)           (requires JWKS)
//!         |                  |
//!         |                  | (uses JWKS for signature verification)
//!         |                  |
//!         +------------------+
//!                  |
//!                  v
//!           Security Validation
//! ```
//!
//! **Dependency Rules**:
//! 1. **CORS** → No dependencies (always required, even if relaxed)
//! 2. **JWKS** → No dependencies (can be used independently)
//! 3. **SPIFFE** → Requires JWKS (enforced at runtime and via `.build()`)
//!
//! ## Test Setup Requirements
//!
//! ### For JWKS-Only Tests
//! - `JwksBearerProvider` with JWKS URL
//! - Mock JWKS server (for tests)
//! - Signed JWT tokens
//!
//! ### For SPIFFE Tests
//! - `SpiffeProvider` with:
//!   - Trust domains configured
//!   - Audiences configured
//!   - **JWKS URL configured** (mandatory)
//! - Mock JWKS server (for tests)
//! - Signed SPIFFE JWT SVIDs
//!
//! ### For Integration Tests
//! - CORS middleware (always)
//! - Security provider (JWKS or SPIFFE)
//! - Mock JWKS server (if using JWKS/SPIFFE)
//! - Signed tokens
//!
//! ### OAuth2 Provider
//!
//! The [`OAuth2Provider`] validates OAuth2 tokens with scope checking:
//!
//! ```rust
//! use brrtrouter::security::OAuth2Provider;
//!
//! let provider = OAuth2Provider::new("oauth-signature");
//! ```
//!
//! ## Caching
//!
//! Security providers support optional caching to reduce validation overhead:
//! - Positive results can be cached to avoid repeated database/API lookups
//! - Negative results can be cached to prevent brute force attacks
//! - TTL-based expiration ensures credentials are re-validated periodically
//!
//! ## JWT Claims Extraction (BFF Pattern)
//!
//! For Backend-for-Frontend (BFF) architectures where a BFF service needs to forward
//! user context to downstream microservices, BRRTRouter provides JWT claims extraction.
//!
//! When a JWT token is successfully validated, the decoded claims are automatically
//! made available to handlers via `HandlerRequest::jwt_claims`. This enables:
//!
//! 1. **Accessing user information** in handlers (e.g., user ID, email, roles)
//! 2. **Forwarding claims to downstream services** as headers or in request bodies
//! 3. **Making authorization decisions** based on claims
//! 4. **Logging user context** for observability
//!
//! ### Example: Accessing Claims in Handlers
//!
//! ```rust,no_run
//! use brrtrouter::dispatcher::HandlerRequest;
//!
//! fn handler(req: HandlerRequest) {
//!     if let Some(claims) = &req.jwt_claims {
//!         let user_id = claims.get("sub").and_then(|v| v.as_str());
//!         let email = claims.get("email").and_then(|v| v.as_str());
//!         let org_id = claims.get("org_id").and_then(|v| v.as_str());
//!
//!         // Use claims for business logic
//!         println!("User {} ({}) from org {}",
//!                  user_id.unwrap_or("unknown"),
//!                  email.unwrap_or("unknown"),
//!                  org_id.unwrap_or("unknown"));
//!     }
//! }
//! ```
//!
//! ### Example: Forwarding Claims to Downstream Services
//!
//! ```rust,no_run
//! use brrtrouter::dispatcher::HandlerRequest;
//! use brrtrouter::http::{fetch_get, HttpFetchOptions};
//!
//! fn bff_handler(req: HandlerRequest) -> Result<(), Box<dyn std::error::Error>> {
//!     let mut options = HttpFetchOptions::default();
//!
//!     // Forward JWT token (Option 1: Forward original token)
//!     if let Some(token) = req.get_header("authorization") {
//!         options.extra_headers.push(("Authorization".into(), token.into()));
//!     }
//!
//!     // Forward claims as headers (Option 2: Extract and forward claims)
//!     if let Some(claims) = &req.jwt_claims {
//!         if let Some(user_id) = claims.get("sub").and_then(|v| v.as_str()) {
//!             options.extra_headers.push(("X-User-ID".into(), user_id.into()));
//!         }
//!         if let Some(email) = claims.get("email").and_then(|v| v.as_str()) {
//!             options.extra_headers.push(("X-User-Email".into(), email.into()));
//!         }
//!     }
//!
//!     let _response = fetch_get("http://downstream-service/api/data", &options)?;
//!     // ... handle response
//!     Ok(())
//! }
//! ```
//!
//! ### Claims Cache Performance
//!
//! JWT claims are cached after validation to avoid repeated decoding. The cache:
//! - Uses LRU eviction when capacity is reached
//! - Respects token expiration (with leeway)
//! - Invalidates on key rotation (via `kid` in cache key)
//! - Provides cache statistics via `JwksBearerProvider::cache_stats()`
//!
//! ## Example
//!
//! ```rust,ignore
//! // Example: Register a security provider (requires full server setup)
//! use brrtrouter::server::AppService;
//! use brrtrouter::security::BearerJwtProvider;
//! use std::sync::Arc;
//!
//! let jwt_provider = BearerJwtProvider::new("secret");
//! service.register_security_provider("bearerAuth", Arc::new(jwt_provider));
//! ```

use crate::dispatcher::HeaderVec;
use crate::router::ParamVec;
use crate::spec::SecurityScheme;
use serde_json::Value;
use std::time::Duration;

/// JWT algorithm type used by [`JwksBearerProvider`] configuration.
pub use jsonwebtoken::Algorithm as JwtAlgorithm;

/// Environment variable overriding [`DEFAULT_JWKS_FETCH_TIMEOUT`], in whole milliseconds.
///
/// Follows the crate's `BRRTR_*` runtime-configuration convention (see
/// [`crate::runtime_config`]). Read once per provider construction, i.e. at startup.
pub const JWKS_FETCH_TIMEOUT_ENV: &str = "BRRTR_JWKS_FETCH_TIMEOUT_MS";

/// Default per-attempt timeout for a JWKS HTTP fetch.
///
/// # Why this is not 200ms any more
///
/// Both [`JwksBearerProvider`] and [`SpiffeProvider`] used to hard-code `Duration::from_millis(200)`.
/// That budget was sized when JWKS URLs were plaintext `http://…svc.cluster.local` — one hop
/// across the pod network, no handshake, no name resolution worth measuring.
///
/// Consumers now point at `https://` on a real hostname behind a TLS-terminating edge. A single
/// fetch there has to pay, in series: DNS resolution, TCP connect, a full TLS handshake (two round
/// trips on TLS 1.3, more on 1.2), certificate chain verification against the system trust store,
/// and only then the HTTP request/response. 200ms cannot cover that, so *every* refresh timed out,
/// no keyset was ever cached, and every token was rejected — while the fetch error was logged at
/// `debug!` and thrown away.
///
/// Three seconds is deliberately generous. A JWKS refresh is a startup and background cost, not a
/// per-request one; the debounce and cache in front of it mean a slow refresh costs far less than
/// a failed one. Tighten it per deployment with [`JWKS_FETCH_TIMEOUT_ENV`] or the providers'
/// `fetch_timeout` builders if your issuer is known to be local and fast.
pub const DEFAULT_JWKS_FETCH_TIMEOUT: Duration = Duration::from_millis(3000);

/// Resolve the default JWKS fetch timeout from the environment.
///
/// Returns [`DEFAULT_JWKS_FETCH_TIMEOUT`] when [`JWKS_FETCH_TIMEOUT_ENV`] is unset, unparseable or
/// zero. A bad value is reported at `WARN` rather than silently ignored — silently ignoring
/// configuration is the same class of bug as silently ignoring a fetch failure.
#[must_use]
pub fn jwks_fetch_timeout_from_env() -> Duration {
    match std::env::var(JWKS_FETCH_TIMEOUT_ENV) {
        Ok(raw) => match raw.trim().parse::<u64>() {
            Ok(ms) if ms > 0 => Duration::from_millis(ms),
            _ => {
                tracing::warn!(
                    env = JWKS_FETCH_TIMEOUT_ENV,
                    value = %raw,
                    default_ms = DEFAULT_JWKS_FETCH_TIMEOUT.as_millis() as u64,
                    "invalid JWKS fetch timeout in environment; falling back to the default"
                );
                DEFAULT_JWKS_FETCH_TIMEOUT
            }
        },
        Err(_) => DEFAULT_JWKS_FETCH_TIMEOUT,
    }
}

/// Number of HTTP attempts made per JWKS refresh (initial attempt plus one retry).
pub const JWKS_FETCH_ATTEMPTS: u32 = 2;

/// Cache statistics for JWT claims cache
#[derive(Debug, Clone, Copy)]
pub struct CacheStats {
    /// Number of cache hits (successful lookups)
    pub hits: u64,
    /// Number of cache misses (lookups that required decode)
    pub misses: u64,
    /// Number of entries evicted due to LRU capacity
    pub evictions: u64,
    /// Current number of entries in cache
    pub size: usize,
    /// Maximum capacity of cache
    pub capacity: usize,
}

impl CacheStats {
    /// Calculate cache hit rate as a percentage
    #[must_use]
    pub fn hit_rate(&self) -> f64 {
        let total = self.hits + self.misses;
        if total == 0 {
            0.0
        } else {
            (self.hits as f64 / total as f64) * 100.0
        }
    }
}

/// Request context for security validation.
///
/// Contains extracted credentials from various sources (headers, query, cookies)
/// that security providers can use to validate the request.
///
/// # JSF Compliance
///
/// Uses SmallVec (HeaderVec/ParamVec) references to avoid copying request data.
pub struct SecurityRequest<'a> {
    /// HTTP headers from the request (SmallVec for stack allocation)
    pub headers: &'a HeaderVec,
    /// Query parameters from the request URL (SmallVec for stack allocation)
    pub query: &'a ParamVec,
    /// Cookies from the request (SmallVec for stack allocation)
    pub cookies: &'a HeaderVec,
}

impl<'a> SecurityRequest<'a> {
    /// The view a [`SecurityProvider`] is given, over a request's headers, query parameters and
    /// cookies. For tests and callers that run a provider themselves, in place of a struct
    /// literal (which names the field types; story 17.4.2 changes the value types).
    ///
    /// ```
    /// use brrtrouter::dispatcher::HeaderVec;
    /// use brrtrouter::router::ParamVec;
    /// use brrtrouter::SecurityRequest;
    ///
    /// let (headers, query, cookies) = (HeaderVec::new(), ParamVec::new(), HeaderVec::new());
    /// let req = SecurityRequest::new(&headers, &query, &cookies);
    /// assert_eq!(req.get_header("authorization"), None);
    /// ```
    #[must_use]
    pub fn new(headers: &'a HeaderVec, query: &'a ParamVec, cookies: &'a HeaderVec) -> Self {
        Self {
            headers,
            query,
            cookies,
        }
    }

    /// Get a header by name (case-insensitive)
    #[inline]
    pub fn get_header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Get a query parameter by name
    #[inline]
    pub fn get_query(&self, name: &str) -> Option<&str> {
        self.query
            .iter()
            .find(|(k, _)| k.as_ref() == name)
            .map(|(_, v)| v.as_str())
    }

    /// Get a cookie by name
    #[inline]
    pub fn get_cookie(&self, name: &str) -> Option<&str> {
        self.cookies
            .iter()
            .find(|(k, _)| k.as_ref() == name)
            .map(|(_, v)| v.as_str())
    }
}

/// Trait for implementing security validation providers.
///
/// Implement this trait to create custom authentication/authorization logic
/// for your OpenAPI security schemes.
pub trait SecurityProvider: Send + Sync {
    /// Validate a request against a security scheme.
    ///
    /// # Arguments
    ///
    /// * `scheme` - The OpenAPI security scheme definition
    /// * `scopes` - Required scopes for this operation (for OAuth2/OpenID)
    /// * `req` - The security request context with credentials
    ///
    /// # Returns
    ///
    /// `true` if the request is authenticated and authorized, `false` otherwise
    fn validate(&self, scheme: &SecurityScheme, scopes: &[String], req: &SecurityRequest) -> bool;

    /// Extract claims from a validated request (optional).
    ///
    /// This method is called after `validate()` returns `true` to extract any
    /// claims or user information from the validated credentials. For JWT-based
    /// providers, this returns the decoded JWT claims. For other providers, this
    /// may return `None` or provider-specific information.
    ///
    /// # Arguments
    ///
    /// * `scheme` - The OpenAPI security scheme definition
    /// * `req` - The security request context with credentials
    ///
    /// # Returns
    ///
    /// * `Some(Value)` - The extracted claims/information as JSON
    /// * `None` - No claims available or provider doesn't support claims extraction
    ///
    /// # Security
    ///
    /// This method does not establish authorization by itself. Callers must invoke it only after
    /// [`SecurityProvider::validate`] succeeds for the same provider, scheme, and request. The
    /// server runtime enforces that ordering before dispatching claims to a handler.
    ///
    /// # Default Implementation
    ///
    /// Returns `None` by default. Providers that support claims extraction should
    /// override this method.
    fn extract_claims(&self, scheme: &SecurityScheme, req: &SecurityRequest) -> Option<Value> {
        let _ = (scheme, req);
        None
    }
}

// Re-export all providers
pub use bearer_jwt::BearerJwtProvider;
pub use jwks_bearer::{JwksBearerProvider, JwksHealth, JwtTokenStatus, JwtTokenStatusChecker};
pub use oauth2::OAuth2Provider;
pub use remote_api_key::RemoteApiKeyProvider;
pub use set_cookie::{SameSite, SetCookieBuilder};
pub use spiffe::{
    InMemoryRevocationChecker, NoOpRevocationChecker, RevocationChecker, SpiffeConfigError,
    SpiffeProvider,
};
pub use static_api_key::{api_key_from_env, constant_time_eq, StaticApiKeyProvider};

// Decision types (Story 9.4 — shadow decision observability)
pub mod decision;
pub mod shadow;
pub mod telemetry;

// JWT common-path middleware types (Story 4.2 — hybrid authz model)
pub mod jwt_auth;

// Provider modules
mod bearer_jwt;
mod jwks_bearer;
mod oauth2;
mod remote_api_key;
pub mod set_cookie;
mod spiffe;
mod static_api_key;

#[cfg(test)]
mod jwks_timeout_config_tests {
    use super::*;
    use std::sync::Mutex;

    /// `set_var` is process-global; serialize the cases that touch it.
    static ENV_GUARD: Mutex<()> = Mutex::new(());

    #[test]
    fn default_timeout_covers_a_tls_handshake_not_just_a_plaintext_hop() {
        // Regression guard for the value this task exists to change. Anything at or below the old
        // 200ms literal cannot cover DNS + TCP + TLS + HTTP to an edge-terminated host.
        assert!(
            DEFAULT_JWKS_FETCH_TIMEOUT >= Duration::from_secs(1),
            "default JWKS fetch timeout must leave room for a TLS handshake"
        );
    }

    #[test]
    fn timeout_is_read_from_the_environment() {
        let _guard = ENV_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let previous = std::env::var(JWKS_FETCH_TIMEOUT_ENV).ok();

        std::env::set_var(JWKS_FETCH_TIMEOUT_ENV, "1234");
        assert_eq!(
            jwks_fetch_timeout_from_env(),
            Duration::from_millis(1234),
            "configured value must win over the compiled-in default"
        );

        match previous {
            Some(value) => std::env::set_var(JWKS_FETCH_TIMEOUT_ENV, value),
            None => std::env::remove_var(JWKS_FETCH_TIMEOUT_ENV),
        }
    }

    #[test]
    fn invalid_or_zero_timeout_falls_back_to_the_default() {
        let _guard = ENV_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let previous = std::env::var(JWKS_FETCH_TIMEOUT_ENV).ok();

        for bad in ["", "0", "not-a-number", "-5"] {
            std::env::set_var(JWKS_FETCH_TIMEOUT_ENV, bad);
            assert_eq!(
                jwks_fetch_timeout_from_env(),
                DEFAULT_JWKS_FETCH_TIMEOUT,
                "{bad:?} must fall back rather than produce a zero or nonsense timeout"
            );
        }

        match previous {
            Some(value) => std::env::set_var(JWKS_FETCH_TIMEOUT_ENV, value),
            None => std::env::remove_var(JWKS_FETCH_TIMEOUT_ENV),
        }
    }
}
