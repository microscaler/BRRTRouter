//! # Middleware Module
//!
//! The middleware module provides a composable middleware system for BRRTRouter, enabling
//! cross-cutting concerns like authentication, CORS, metrics, and tracing.
//!
//! ## Overview
//!
//! Middleware in BRRTRouter wraps the request/response cycle, allowing you to:
//! - Inspect and modify incoming requests
//! - Enforce security policies
//! - Collect metrics and traces
//! - Handle CORS preflight requests
//! - Add custom headers
//! - Short-circuit request processing (e.g., auth failures)
//!
//! ## Architecture
//!
//! Middleware uses a chain-of-responsibility pattern:
//!
//! ```text
//! Request → Middleware1 → Middleware2 → ... → Handler → ... → Middleware2 → Middleware1 → Response
//! ```
//!
//! Each middleware can:
//! - Execute code before the handler (pre-processing)
//! - Execute code after the handler (post-processing)
//! - Short-circuit the chain and return early
//!
//! ## Built-in Middleware
//!
//! - **[`AuthMiddleware`]** - Enforces authentication and authorization
//! - **[`CorsMiddleware`]** - Handles CORS headers and preflight requests
//! - **[`MetricsMiddleware`]** - Collects Prometheus metrics
//! - **[`RateLimitMiddleware`]** - Token-bucket rate limiting (429 + `Retry-After`)
//! - **[`CompressionMiddleware`]** - Opt-in gzip response compression (Epic 13.8)
//! - **[`TracingMiddleware`]** - Adds distributed tracing spans
//!
//! ## Creating Custom Middleware
//!
//! Implement the [`Middleware`] trait:
//!
//! ```rust,ignore
//! use brrtrouter::middleware::Middleware;
//! use may_minihttp::{Request, Response};
//!
//! struct CustomMiddleware;
//!
//! impl Middleware for CustomMiddleware {
//!     fn handle(&self, req: &mut Request, res: &mut Response) -> bool {
//!         // Add custom header
//!         res.headers_mut().insert("X-Custom", "value".to_string());
//!         
//!         // Return true to continue to next middleware
//!         // Return false to short-circuit
//!         true
//!     }
//! }
//! ```
//!
//! ## Middleware ordering
//!
//! Middleware runs in **registration order** (`Dispatcher::add_middleware`): `before` hooks run
//! first-to-last, then the handler, then `after` hooks last-to-first.
//!
//! There is no single mandatory order; choose based on policy:
//! - **CORS** should run **before** auth if unauthenticated browser prefights must receive CORS
//!   headers or a CORS `403` without requiring credentials.
//! - **[`MetricsMiddleware`]** is often registered early so it observes the full handler latency;
//!   the `examples/pet_store` crate registers metrics before CORS on the dispatcher.
//! - **Auth** after tracing is common so spans include auth failures.
//!
//! See the repository file `docs/CORS_OPERATIONS.md` for ingress and `OPTIONS` considerations.
//!
//! ## Example
//!
//! ```rust,ignore
//! use brrtrouter::middleware::{AuthMiddleware, CorsMiddleware, MetricsMiddleware};
//! use brrtrouter::server::AppService;
//!
//! # fn main() -> Result<(), Box<dyn std::error::Error>> {
//! # let spec = brrtrouter::spec::load_spec("examples/openapi.yaml")?;
//! # let router = brrtrouter::router::Router::from_spec(&spec);
//! let mut service = AppService::new(router, spec);
//!
//! // Register middleware in order
//! service.add_middleware(CorsMiddleware::new());
//! service.add_middleware(AuthMiddleware::new());
//! service.add_middleware(MetricsMiddleware::new());
//! # Ok(())
//! # }
//! ```

mod auth;
mod compression;
mod core;
mod cors;
pub mod jwks;
pub mod memory;
mod metrics;
mod rate_limit;
mod tracing;

pub use auth::AuthMiddleware;
pub use compression::{CompressionConfig, CompressionMiddleware, DEFAULT_MIN_BYTES};
pub use core::{AfterHeaders, AfterRequestParts, Middleware};
pub use cors::{
    build_route_cors_map, default_cors_allowed_methods, extract_route_cors_config,
    merge_route_policies_with_global_origins, merge_vary_field_value, CorsConfigError,
    CorsMiddleware, CorsMiddlewareBuilder, OriginValidation, RouteCorsConfig, RouteCorsPolicy,
};
pub use jwks::JwksHeadersMiddleware;
pub use memory::MemoryMiddleware;
pub use metrics::MetricsMiddleware;
pub use rate_limit::{
    ManualClock, RateLimitClock, RateLimitConfig, RateLimitKeyMode, RateLimitMiddleware,
    SystemClock, RATE_LIMIT_ERROR,
};
pub use tracing::TracingMiddleware;
