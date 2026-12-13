//! Dispatcher core module - hot path for request dispatch.
//!
//! # JSF Compliance (Rule 206)
//!
//! This module is part of the request hot path. The following clippy lints
//! are denied to enforce "no heap allocations after initialization":
//!
//! - `clippy::inefficient_to_string` - Catches unnecessary allocations
//! - `clippy::format_push_string` - Prevents format! string building
//! - `clippy::unnecessary_to_owned` - Prevents .to_owned() on borrowed data

// JSF Rule 206: Deny heap allocations in the hot path
// NOTE: Some allocations are required for error handling; these are off the fast path
#![deny(clippy::inefficient_to_string)]
#![deny(clippy::format_push_string)]
#![deny(clippy::unnecessary_to_owned)]

#[allow(unused_imports)]
use crate::echo::echo_handler;
use crate::ids::RequestId;
use crate::router::{ParamVec, RouteMatch};
use crate::shared_str::SharedStr;
use crate::spec::RouteMeta;
use crate::worker_pool::{WorkerPool, WorkerPoolConfig};
use http::Method;
use may::coroutine;
use may::sync::mpsc;
use serde::Serialize;
use serde_json::Value;
use smallvec::SmallVec;
use std::collections::HashMap;
#[allow(unused_imports)]
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{debug, error, info, warn};

use crate::middleware::Middleware;

/// Maximum inline headers/cookies before heap allocation
/// Most requests have ≤16 headers (JSF: no heap in hot path)
pub const MAX_INLINE_HEADERS: usize = 16;

/// Stack-allocated header/cookie storage for the hot path
///
/// # JSF Optimization (P2)
///
/// Header names use `Arc<str>` instead of `String` because:
/// - Header names are often repeated (Content-Type, Authorization, etc.)
/// - `Arc::clone()` is O(1) atomic increment vs O(n) string copy
/// - Matches the optimization pattern used in ParamVec (P0-1)
///
/// Values are [`SharedStr`] (story 17.4.2): a range of a shared buffer that reads as a `&str`
/// and clones without allocating. The values of a request's headers are ranges of one buffer,
/// and a cookie's value is a range of its `cookie` header. An entry is 40 bytes, as it was
/// with a `String` value. Push a value with `.into()` (`(Arc::from("x"), "v".into())`); see
/// `docs/MIGRATION_17_4_2_SHARED_VALUES.md`.
pub type HeaderVec = SmallVec<[(Arc<str>, SharedStr); MAX_INLINE_HEADERS]>;

/// Generate a unique request ID for tracing (ULID string)
#[must_use]
pub fn generate_request_id() -> String {
    RequestId::new().to_string()
}

/// Request data passed to a handler coroutine
///
/// Contains all extracted HTTP request information including path/query parameters,
/// headers, cookies, and body. Also includes a reply channel for sending the response.
///
/// # JSF Compliance
///
/// Uses `SmallVec` for path_params, query_params, headers, and cookies to avoid
/// heap allocation in the common case. This follows JSF Rule 206: "No heap
/// allocations after initialization" for the hot path.
#[derive(Debug, Clone)]
pub struct HandlerRequest {
    /// Unique request ID for tracing and correlation
    pub request_id: RequestId,
    /// HTTP method (GET, POST, etc.)
    pub method: Method,
    /// Request path
    pub path: SharedStr,
    /// Name of the handler that should process this request
    pub handler_name: SharedStr,
    /// Path parameters extracted from the URL (stack-allocated for ≤8 params)
    pub path_params: ParamVec,
    /// Query string parameters (stack-allocated for ≤8 params)
    pub query_params: ParamVec,
    /// Original query octets (no leading `?`) when available for proxy passthrough (Story 10.5).
    pub raw_query: Option<SharedStr>,
    /// HTTP headers (stack-allocated for ≤16 headers)
    pub headers: HeaderVec,
    /// Cookies parsed from the Cookie header (stack-allocated for ≤16 cookies)
    pub cookies: HeaderVec,
    /// Request body parsed as JSON (if present)
    pub body: Option<Value>,
    /// Decoded JWT claims (if request was authenticated with JWT)
    ///
    /// This field is populated when a JWT token is successfully validated.
    /// Contains the decoded claims from the JWT payload (e.g., `sub`, `email`, `scope`, etc.).
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use brrtrouter::dispatcher::HandlerRequest;
    ///
    /// fn handler(req: HandlerRequest) {
    ///     if let Some(claims) = &req.jwt_claims {
    ///         let user_id = claims.get("sub").and_then(|v| v.as_str());
    ///         let email = claims.get("email").and_then(|v| v.as_str());
    ///         // Use claims for business logic or forwarding to downstream services
    ///     }
    /// }
    /// ```
    pub jwt_claims: Option<Value>,
    /// Channel for sending the response back to the dispatcher.
    ///
    /// Boxed: `may`'s queue allocates a 64-slot block per channel, and the dispatcher opens one
    /// channel per request; with bare ~720-byte `HandlerResponse` slots that block was 46 KB per
    /// request, boxed it is 1 KB. Send with `reply_tx.send(Box::new(response))` or
    /// [`HandlerRequest::reply`].
    pub reply_tx: mpsc::Sender<Box<HandlerResponse>>,
    /// Guard for tracking queue depth and applying backpressure (decrements on Drop)
    pub queue_guard: Option<Arc<QueueDepthGuard>>,
    /// The request span (`http_request`), captured from the dispatching coroutine's context.
    /// Handler coroutines run each request under it via `may_tracing::with_span`, so
    /// `may_tracing::current()` inside a handler is the request span and spans created
    /// with `may_tracing::child_span!` (lifeguard queries, business events) nest under it.
    /// Never entered on a thread (ADR-0001). `Span::none()` when there is no request context.
    pub span: tracing::Span,
}

/// Builds a [`HandlerRequest`] without a struct literal ([`HandlerRequest::builder`]).
///
/// A literal names every field and its type, so it stops compiling whenever the request gains a
/// field or a field changes type (story 17.4.2 changes the header, cookie and parameter value
/// types). A test that builds its requests here keeps compiling: the builder takes names and
/// values as `&str`, and fills what it is not told (a fresh request id, no body, no claims, no
/// span, no queue guard).
///
/// ```
/// use brrtrouter::dispatcher::{HandlerRequest, HandlerResponse};
/// use http::Method;
/// use serde_json::json;
///
/// let (req, replies) = HandlerRequest::builder(Method::POST, "/pets/{id}")
///     .handler_name("update_pet")
///     .path_param("id", "42")
///     .query_param("dry_run", "true")
///     .header("Authorization", "Bearer token")
///     .cookie("session", "abc")
///     .body(json!({"name": "Rex"}))
///     .build_with_reply();
/// assert_eq!(req.get_path_param("id"), Some("42"));
/// assert_eq!(req.get_header("authorization"), Some("Bearer token"));
/// assert_eq!(req.get_cookie("session"), Some("abc"));
///
/// // what a handler does with it
/// req.reply(HandlerResponse::json(200, json!({"ok": true})));
/// assert_eq!(replies.recv().unwrap().status, 200);
/// ```
#[derive(Debug)]
#[must_use = "call build() or build_with_reply()"]
pub struct HandlerRequestBuilder {
    request_id: Option<RequestId>,
    method: Method,
    path: SharedStr,
    handler_name: SharedStr,
    path_params: ParamVec,
    query_params: ParamVec,
    raw_query: Option<SharedStr>,
    headers: HeaderVec,
    cookies: HeaderVec,
    body: Option<Value>,
    jwt_claims: Option<Value>,
    span: tracing::Span,
}

impl HandlerRequestBuilder {
    /// A request for `method` on `path` (the route's path pattern, as the dispatcher sets it),
    /// with nothing else.
    pub fn new(method: Method, path: impl Into<SharedStr>) -> Self {
        Self {
            request_id: None,
            method,
            path: path.into(),
            handler_name: SharedStr::default(),
            path_params: ParamVec::new(),
            query_params: ParamVec::new(),
            raw_query: None,
            headers: HeaderVec::new(),
            cookies: HeaderVec::new(),
            body: None,
            jwt_claims: None,
            span: tracing::Span::none(),
        }
    }

    /// The request id (a fresh one otherwise).
    pub fn request_id(mut self, id: RequestId) -> Self {
        self.request_id = Some(id);
        self
    }

    /// The handler the request is for (the operation id).
    pub fn handler_name(mut self, name: impl Into<SharedStr>) -> Self {
        self.handler_name = name.into();
        self
    }

    /// Adds a path parameter.
    pub fn path_param(mut self, name: &str, value: impl Into<SharedStr>) -> Self {
        self.path_params.push((Arc::from(name), value.into()));
        self
    }

    /// Adds a query parameter (decoded, as a handler sees it). A name given twice is there twice.
    pub fn query_param(mut self, name: &str, value: impl Into<SharedStr>) -> Self {
        self.query_params.push((Arc::from(name), value.into()));
        self
    }

    /// The query as it was on the wire, without the `?` (what the proxy forwards).
    pub fn raw_query(mut self, raw: impl Into<SharedStr>) -> Self {
        self.raw_query = Some(raw.into());
        self
    }

    /// Adds a header. The name is lower-cased, as the server stores names.
    pub fn header(mut self, name: &str, value: impl Into<SharedStr>) -> Self {
        self.headers
            .push((Arc::from(name.to_ascii_lowercase()), value.into()));
        self
    }

    /// Adds a cookie. (It does not add a `cookie` header: add that with [`Self::header`] if the
    /// code under test reads the header itself.)
    pub fn cookie(mut self, name: &str, value: impl Into<SharedStr>) -> Self {
        self.cookies.push((Arc::from(name), value.into()));
        self
    }

    /// The parsed body.
    pub fn body(mut self, body: Value) -> Self {
        self.body = Some(body);
        self
    }

    /// The decoded JWT claims, as the security stage leaves them.
    pub fn jwt_claims(mut self, claims: Value) -> Self {
        self.jwt_claims = Some(claims);
        self
    }

    /// The request span.
    pub fn span(mut self, span: tracing::Span) -> Self {
        self.span = span;
        self
    }

    /// The request, and the receiving end of its reply channel: what [`HandlerRequest::reply`]
    /// sends arrives there.
    #[must_use]
    pub fn build_with_reply(self) -> (HandlerRequest, mpsc::Receiver<Box<HandlerResponse>>) {
        let (reply_tx, replies) = mpsc::channel();
        let request = HandlerRequest {
            request_id: self.request_id.unwrap_or_default(),
            method: self.method,
            path: self.path,
            handler_name: self.handler_name,
            path_params: self.path_params,
            query_params: self.query_params,
            raw_query: self.raw_query,
            headers: self.headers,
            cookies: self.cookies,
            body: self.body,
            jwt_claims: self.jwt_claims,
            reply_tx,
            queue_guard: None,
            span: self.span,
        };
        (request, replies)
    }

    /// The request alone, for code that only reads it (a middleware hook, a security check). A
    /// reply sent to it goes nowhere.
    #[must_use]
    pub fn build(self) -> HandlerRequest {
        self.build_with_reply().0
    }
}

/// Carried by a queued request: decreases the handler's queue-depth counter when the request is done
/// and it drops, and notes when the request was queued (`brrtrouter_request_queue_seconds`).
#[derive(Debug)]
pub struct QueueDepthGuard {
    depth: Option<std::sync::Arc<std::sync::atomic::AtomicUsize>>,
    enqueued_at: Instant,
}

impl QueueDepthGuard {
    /// Count the request in `depth` (already incremented by the caller) until the guard drops.
    #[must_use]
    pub fn new(depth: std::sync::Arc<std::sync::atomic::AtomicUsize>) -> Self {
        Self {
            depth: Some(depth),
            enqueued_at: Instant::now(),
        }
    }

    /// Only note when the request was queued, for a queue that keeps its own count (worker pools).
    #[must_use]
    pub fn timing_only() -> Self {
        Self {
            depth: None,
            enqueued_at: Instant::now(),
        }
    }

    /// How long since the request was queued.
    #[must_use]
    pub fn queued_for(&self) -> Duration {
        self.enqueued_at.elapsed()
    }
}

impl Drop for QueueDepthGuard {
    fn drop(&mut self) {
        if let Some(depth) = &self.depth {
            depth.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
}

impl HandlerRequest {
    /// Send `response` back to the dispatcher that is waiting for this request.
    ///
    /// The reply channel carries `Box<HandlerResponse>` (see [`HandlerRequest::reply_tx`]); this
    /// boxes the response for you. Use it from untyped handlers and custom coroutines instead of
    /// sending on `reply_tx` directly. Typed handlers return their response and never call it.
    ///
    /// # Arguments
    ///
    /// * `response` - The response to hand back. A request is answered once; a second reply is
    ///   never read.
    ///
    /// # Behaviour
    ///
    /// Never blocks and never fails: if the dispatcher has stopped waiting (handler deadline,
    /// client gone) its receiver is dropped and the response is discarded.
    ///
    /// # Example
    ///
    /// ```rust,ignore
    /// use brrtrouter::dispatcher::{HandlerRequest, HandlerResponse};
    ///
    /// fn echo_handler(req: HandlerRequest) {
    ///     let body = serde_json::json!({ "path": req.path });
    ///     req.reply(HandlerResponse::json(200, body));
    /// }
    /// ```
    pub fn reply(&self, response: HandlerResponse) {
        let _ = self.reply_tx.send(Box::new(response));
    }

    /// A request built field by field, for tests and for code that calls a handler or a middleware
    /// directly: see [`HandlerRequestBuilder`].
    #[must_use]
    pub fn builder(method: Method, path: impl Into<SharedStr>) -> HandlerRequestBuilder {
        HandlerRequestBuilder::new(method, path)
    }

    /// A copy of this request without its body and JWT claims (and without the queue guard).
    ///
    /// The whole head: method, path, handler name, parameters, headers and cookies, but not the
    /// body or claims, which are moved to the handler, not deep-copied (`Value` clones allocate
    /// per node). The dispatcher gives the middleware `after` hooks this much only when one of
    /// them has not said what it reads; otherwise a copy of just those parts.
    #[must_use]
    pub fn without_payload(&self) -> HandlerRequest {
        HandlerRequest {
            request_id: self.request_id,
            method: self.method.clone(),
            path: self.path.clone(),
            handler_name: self.handler_name.clone(),
            path_params: self.path_params.clone(),
            query_params: self.query_params.clone(),
            raw_query: self.raw_query.clone(),
            headers: self.headers.clone(),
            cookies: self.cookies.clone(),
            body: None,
            jwt_claims: None,
            reply_tx: self.reply_tx.clone(),
            queue_guard: None,
            span: self.span.clone(),
        }
    }

    /// The copy of this request the middleware `after` hooks are given: its head without the body
    /// and the JWT claims, holding only the parts those middleware say their `after` reads
    /// ([`Middleware::after_request_parts`]). Request id, method, handler name and span are
    /// always there; a part nobody asked for is empty and costs no allocation.
    ///
    /// With a middleware that does not say what it reads (the default is everything) this is
    /// [`Self::without_payload`].
    pub(crate) fn after_view(&self, middlewares: &[Arc<dyn Middleware>]) -> HandlerRequest {
        use crate::middleware::AfterHeaders;
        // Inline for the usual handful of middleware: asking them allocates nothing.
        let parts: SmallVec<[crate::middleware::AfterRequestParts; 8]> = middlewares
            .iter()
            .map(|mw| mw.after_request_parts())
            .collect();
        let headers = if parts.iter().any(|p| p.headers == AfterHeaders::All) {
            self.headers.clone()
        } else if parts.iter().all(|p| p.headers == AfterHeaders::None) {
            HeaderVec::new()
        } else {
            self.headers
                .iter()
                .filter(|(name, _)| parts.iter().any(|p| p.wants_header(name)))
                .cloned()
                .collect()
        };
        let query = parts.iter().any(|p| p.query);
        HandlerRequest {
            request_id: self.request_id,
            method: self.method.clone(),
            path: if parts.iter().any(|p| p.path) {
                self.path.clone()
            } else {
                SharedStr::default()
            },
            // The dispatcher's own logs and lookups use it after the hand-off.
            handler_name: self.handler_name.clone(),
            path_params: if parts.iter().any(|p| p.path_params) {
                self.path_params.clone()
            } else {
                ParamVec::new()
            },
            query_params: if query {
                self.query_params.clone()
            } else {
                ParamVec::new()
            },
            raw_query: if query { self.raw_query.clone() } else { None },
            headers,
            cookies: if parts.iter().any(|p| p.cookies) {
                self.cookies.clone()
            } else {
                HeaderVec::new()
            },
            body: None,
            jwt_claims: None,
            reply_tx: self.reply_tx.clone(),
            queue_guard: None,
            span: self.span.clone(),
        }
    }

    /// Get a path parameter by name
    ///
    /// Uses "last write wins" semantics: if duplicate parameter names exist
    /// at different path depths (e.g., `/org/{id}/team/{team_id}/user/{id}`),
    /// returns the last occurrence (the user id, not the org id).
    #[inline]
    #[must_use]
    pub fn get_path_param(&self, name: &str) -> Option<&str> {
        self.path_params
            .iter()
            .rfind(|(k, _)| k.as_ref() == name)
            .map(|(_, v)| v.as_str())
    }

    /// Get a query parameter by name
    ///
    /// Uses "last write wins" semantics: if duplicate query parameter names exist
    /// (e.g., `?limit=10&limit=20`), returns the last occurrence.
    #[inline]
    #[must_use]
    pub fn get_query_param(&self, name: &str) -> Option<&str> {
        self.query_params
            .iter()
            .rfind(|(k, _)| k.as_ref() == name)
            .map(|(_, v)| v.as_str())
    }

    /// Get a header by name (case-insensitive per RFC 7230)
    #[inline]
    #[must_use]
    pub fn get_header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Get a cookie by name
    #[inline]
    #[must_use]
    pub fn get_cookie(&self, name: &str) -> Option<&str> {
        self.cookies
            .iter()
            .find(|(k, _)| k.as_ref() == name)
            .map(|(_, v)| v.as_str())
    }

    /// Convert path_params to HashMap for compatibility
    /// Note: This allocates - use get_path_param() in hot paths
    #[must_use]
    pub fn path_params_map(&self) -> HashMap<String, String> {
        self.path_params
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// Convert query_params to HashMap for compatibility
    /// Note: This allocates - use get_query_param() in hot paths
    #[must_use]
    pub fn query_params_map(&self) -> HashMap<String, String> {
        self.query_params
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    /// Convert headers to HashMap for compatibility
    /// Note: This allocates - use get_header() in hot paths
    #[must_use]
    pub fn headers_map(&self) -> HashMap<String, String> {
        self.headers
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }
}

/// Response data sent back from a handler coroutine
///
/// Contains the HTTP status code, headers, and JSON body to be sent to the client.
///
/// # JSF Compliance
///
/// Uses `SmallVec` for headers to avoid heap allocation in the common case.
#[derive(Debug, Serialize)]
pub struct HandlerResponse {
    /// HTTP status code (200, 404, 500, etc.)
    pub status: u16,
    /// HTTP response headers (stack-allocated for ≤16 headers)
    #[serde(skip_serializing)]
    pub headers: HeaderVec,
    /// Response body as JSON
    pub body: Value,
    /// Live SSE stream (Epic 13.7). When set, the HTTP layer flushes events
    /// incrementally and ignores [`Self::body`] for the entity payload.
    #[serde(skip)]
    pub sse: Option<crate::sse::SseReceiver>,
}

impl Clone for HandlerResponse {
    fn clone(&self) -> Self {
        Self {
            status: self.status,
            headers: self.headers.clone(),
            body: self.body.clone(),
            // Live receivers are not cloneable — clones are identity/buffered only.
            sse: None,
        }
    }
}

impl HandlerResponse {
    /// Create a new response with the given status, headers, and body
    #[must_use]
    pub fn new(status: u16, headers: HeaderVec, body: Value) -> Self {
        Self {
            status,
            headers,
            body,
            sse: None,
        }
    }

    /// Create a JSON response with default headers
    #[must_use]
    pub fn json(status: u16, body: Value) -> Self {
        // No content-type header here: this constructor's JSON type is an
        // implicit default, not a deliberate handler choice. Leaving the slot
        // empty lets the service select the OpenAPI-declared response content
        // type (`RouteMeta::content_type_for`); the response writer still falls
        // back to `application/json` for JSON bodies when neither is present,
        // so plain JSON handlers keep identical wire behavior.
        Self {
            status,
            headers: HeaderVec::new(),
            body,
            sse: None,
        }
    }

    /// This response with one more header, replacing a header of the same name
    /// ([`Self::set_header`], chained).
    ///
    /// The way to build a response's headers without naming the type that holds them: story
    /// 17.4.2 changes the value type of [`HeaderVec`], and code that pushes `(name, String)`
    /// pairs onto one has to change with it; code that uses this does not.
    ///
    /// ```
    /// use brrtrouter::dispatcher::HandlerResponse;
    /// use serde_json::json;
    ///
    /// let res = HandlerResponse::json(429, json!({"error": "slow down"}))
    ///     .with_header("Retry-After", 30.to_string())
    ///     .with_header("Cache-Control", "no-store");
    /// assert_eq!(res.get_header("retry-after"), Some("30"));
    /// assert_eq!(res.get_header("cache-control"), Some("no-store"));
    /// ```
    #[must_use]
    pub fn with_header(mut self, name: &str, value: impl Into<SharedStr>) -> Self {
        self.set_header(name, value);
        self
    }

    /// Live SSE response (Epic 13.7) — frames flushed as produced.
    #[must_use]
    pub fn sse_live(receiver: crate::sse::SseReceiver) -> Self {
        let mut headers = HeaderVec::new();
        headers.push((
            std::sync::Arc::from("content-type"),
            SharedStr::from("text/event-stream"),
        ));
        headers.push((
            std::sync::Arc::from("cache-control"),
            SharedStr::from("no-cache"),
        ));
        Self {
            status: 200,
            headers,
            body: Value::Null,
            sse: Some(receiver),
        }
    }

    /// Create a framework error response (RFC 7807 Problem Details by default).
    ///
    /// Pins `Content-Type: application/problem+json` (or `application/json` when
    /// `BRRTR_LEGACY_ERROR_JSON=1`). Terminal middleware/policy errors are never
    /// subject to OpenAPI response content-type negotiation.
    #[must_use]
    pub fn error(status: u16, message: &str) -> Self {
        crate::http::problem::Problem::from_status_detail(status, message).into_handler_response()
    }

    /// Get a header by name
    #[inline]
    #[must_use]
    pub fn get_header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    /// Add or update a header
    // JSF P2: Accept &str and convert to Arc<str> (O(1) for static strings)
    pub fn set_header(&mut self, name: &str, value: impl Into<SharedStr>) {
        // Remove existing header with same name (case-insensitive)
        self.headers.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
        self.headers.push((Arc::from(name), value.into()));
    }

    /// [`Self::set_header`] for a name the caller keeps as an `Arc<str>`: the name is shared
    /// (a reference-count increment) instead of being allocated again for this response.
    pub(crate) fn set_header_shared(&mut self, name: &Arc<str>, value: impl Into<SharedStr>) {
        self.headers.retain(|(k, _)| !k.eq_ignore_ascii_case(name));
        self.headers.push((Arc::clone(name), value.into()));
    }
}

/// Sends requests to a handler coroutine.
///
/// BRRTRouter's own handler coroutines use a channel of `Box<HandlerRequest>`: `may`'s queue allocates 64-slot
/// blocks up front and a `HandlerRequest` is ~3 KiB inline (its header/cookie/param `SmallVec`s), so a channel of
/// bare requests cost ~200-400 KiB per handler before the first request (38 MB across trader-bff's handlers,
/// 24 Oct 2026). Boxed, a slot is a pointer and a send moves 8 bytes instead of copying the request.
///
/// `send` keeps the `mpsc::Sender<HandlerRequest>` signature, and a plain `mpsc::Sender<HandlerRequest>` converts
/// with `.into()` (as [`Dispatcher::add_route`] does), so code that wires its own channel keeps working.
#[derive(Clone)]
pub struct HandlerSender(SenderInner);

#[derive(Clone)]
enum SenderInner {
    Boxed(mpsc::Sender<Box<HandlerRequest>>),
    Plain(mpsc::Sender<HandlerRequest>),
    /// Several coroutines serve the handler and take requests from one queue
    /// ([`handler_concurrency`]).
    Shared(may::sync::mpmc::Sender<Box<HandlerRequest>>),
}

impl HandlerSender {
    /// A sender and the receiver its handler coroutine drains (boxed requests).
    pub fn channel() -> (Self, mpsc::Receiver<Box<HandlerRequest>>) {
        let (tx, rx) = mpsc::channel::<Box<HandlerRequest>>();
        (HandlerSender(SenderInner::Boxed(tx)), rx)
    }

    /// Queue a request for the handler; gives it back if the handler coroutine has gone.
    ///
    /// # Errors
    /// The request, when the receiving coroutine has exited.
    pub fn send(
        &self,
        req: HandlerRequest,
    ) -> Result<(), std::sync::mpsc::SendError<HandlerRequest>> {
        match &self.0 {
            SenderInner::Boxed(tx) => tx
                .send(Box::new(req))
                .map_err(|e| std::sync::mpsc::SendError(*e.0)),
            SenderInner::Plain(tx) => tx.send(req),
            SenderInner::Shared(tx) => tx
                .send(Box::new(req))
                .map_err(|e| std::sync::mpsc::SendError(*e.0)),
        }
    }
}

impl From<mpsc::Sender<HandlerRequest>> for HandlerSender {
    fn from(tx: mpsc::Sender<HandlerRequest>) -> Self {
        HandlerSender(SenderInner::Plain(tx))
    }
}

impl std::fmt::Debug for HandlerSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("HandlerSender")
    }
}

/// Environment variable naming how many coroutines serve every untyped handler
/// (default [`DEFAULT_HANDLER_CONCURRENCY`]).
pub const HANDLER_CONCURRENCY_ENV: &str = "BRRTR_HANDLER_CONCURRENCY";

/// Coroutines per untyped handler when neither variable is set. Two, so one slow call (a proxied
/// route waiting on its backend) no longer holds up the next request for the same handler; set
/// `BRRTR_HANDLER_CONCURRENCY=1` (or `__<HANDLER>=1`) to serve requests one at a time again.
pub const DEFAULT_HANDLER_CONCURRENCY: usize = 2;

/// Most coroutines one untyped handler may get.
pub const MAX_HANDLER_CONCURRENCY: usize = 256;

/// How many coroutines serve the untyped handler `handler`, most specific setting first:
///
/// 1. `BRRTR_HANDLER_CONCURRENCY__<HANDLER>` (this handler; name upper-cased)
/// 2. `BRRTR_HANDLER_CONCURRENCY` (every untyped handler)
/// 3. [`DEFAULT_HANDLER_CONCURRENCY`] (2). `1` (either variable) opts out: one coroutine takes the
///    handler's requests in turn, as before this setting existed.
///
/// With one coroutine a request waits while the handler serves the ones before it
/// (`op_duration_seconds{component="brrtrouter.queue"}`): a handler that waits on another
/// service (a BFF's proxied routes, a query forwarded to a backend) is then as slow as the sum of
/// the calls queued ahead of it. With `n`, up to `n` of its requests run at once. The value is
/// clamped to 1 ..= [`MAX_HANDLER_CONCURRENCY`]; a value that does not parse is ignored.
///
/// Only untyped handlers ([`spawn_untyped_with_stack_size_and_name`], which the generator uses for
/// proxied routes) read it: their handler is `Clone`, so each coroutine gets its own copy. A
/// handler must not rely on its requests being served one at a time to use this.
#[must_use]
pub fn handler_concurrency(handler: &str) -> usize {
    let parse = |key: &str| {
        std::env::var(key)
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
    };
    parse(&format!(
        "{HANDLER_CONCURRENCY_ENV}__{}",
        handler.to_ascii_uppercase()
    ))
    .or_else(|| parse(HANDLER_CONCURRENCY_ENV))
    .unwrap_or(DEFAULT_HANDLER_CONCURRENCY)
    .clamp(1, MAX_HANDLER_CONCURRENCY)
}

/// Serve one request on an untyped handler's coroutine: queue and handler timings, the stack
/// probe, the reply, and a 500 when the handler panics.
fn serve_untyped<F>(
    req: HandlerRequest,
    handler_fn: &F,
    handler_timing_slot: &mut crate::timing::HandlerTimingSlot,
    stack_probe: &mut Option<crate::stack_probe::StackProbe>,
) where
    F: Fn(HandlerRequest) -> HandlerResponse,
{
    crate::server::queue_metrics::dequeued(&req);
    let handler_timing = handler_timing_slot.for_request(&req);
    handler_timing.dequeued(&req);
    let _stack = stack_probe
        .as_mut()
        .map(crate::stack_probe::StackProbe::request);
    let reply_tx = req.reply_tx.clone();
    let h_name = req.handler_name.clone();
    let request_id = req.request_id;

    // Per-request — demoted to debug (PRD 2.2).
    debug!(
        request_id = %request_id,
        handler_name = %h_name,
        "Untyped handler execution start"
    );

    let execution_start = std::time::Instant::now();

    let request_span = req.span.clone();
    let handler_timer = handler_timing.start();
    let ran = may_tracing::with_span(request_span, || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let response = handler_fn(req);
            let _ = reply_tx.send(Box::new(response));
        }))
    });
    crate::timing::HandlerTiming::finish(handler_timer, ran.is_err());
    if let Err(panic) = ran {
        let panic_message = format!("{panic:?}");
        error!(
            request_id = %request_id,
            handler_name = %h_name,
            panic_message = %panic_message,
            "Untyped handler panicked - CRITICAL"
        );
        let error_response =
            HandlerResponse::error(500, &format!("Handler panicked: {}", panic_message));
        let _ = reply_tx.send(Box::new(error_response));
    } else {
        // Per-request — demoted to debug (PRD 2.2).
        let execution_time_ms = execution_start.elapsed().as_millis() as u64;
        debug!(
            request_id = %request_id,
            handler_name = %h_name,
            execution_time_ms = execution_time_ms,
            "Untyped handler execution complete"
        );
    }
}

/// Spawn an untyped handler coroutine with a specific stack size and handler name.
///
/// This directly returns a sender channel for dispatcher registration, similarly
/// to `brrtrouter::typed::spawn_typed_with_stack_size_and_name`, but avoids any
/// JSON strongly-typed request/response validation overhead.
///
/// One coroutine serves the handler unless [`handler_concurrency`] asks for more: then that many
/// coroutines, each with a clone of `handler_fn`, take requests from one shared queue.
///
/// Returns [`std::io::Error`] if the underlying coroutine runtime cannot spawn the handler
/// (for example invalid stack configuration).
///
/// # Safety
///
/// See `register_handler` safety constraints.
pub unsafe fn spawn_untyped_with_stack_size_and_name<F>(
    handler_fn: F,
    stack_size_bytes: usize,
    handler_name: Option<&str>,
) -> std::io::Result<HandlerSender>
where
    F: Fn(HandlerRequest) -> HandlerResponse + Send + 'static + Clone,
{
    crate::runtime_config::ensure_coroutine_pool_capacity();
    crate::runtime_config::ensure_may_poll_timeout();
    let effective_name = handler_name.unwrap_or("untyped").to_string();

    // Spec (`x-brrtrouter-stack-size`) and env overrides, most specific first: see `crate::handler_stack`.
    let stack_size = crate::handler_stack::resolve(&effective_name, stack_size_bytes);
    let concurrency = handler_concurrency(&effective_name);

    let spawn_one = |next: Box<dyn FnMut() -> Option<Box<HandlerRequest>> + Send>,
                     handler_fn: F| {
        let name = effective_name.clone();
        let mut next = next;
        may::coroutine::Builder::new()
            .stack_size(crate::handler_stack::words(stack_size))
            .name(effective_name.clone())
            .spawn(move || {
                debug!(
                    handler_name = %name,
                    stack_size = stack_size,
                    concurrency = concurrency,
                    "Untyped handler coroutine start"
                );
                let mut stack_probe =
                    crate::stack_probe::StackProbe::for_current_sized(&name, Some(stack_size));
                let mut handler_timing_slot = crate::timing::HandlerTimingSlot::default();
                while let Some(req) = next() {
                    serve_untyped(
                        *req,
                        &handler_fn,
                        &mut handler_timing_slot,
                        &mut stack_probe,
                    );
                }
            })
            .map(drop)
    };

    let spawned = if concurrency <= 1 {
        let (tx, rx) = HandlerSender::channel();
        spawn_one(Box::new(move || rx.recv().ok()), handler_fn).map(|()| tx)
    } else {
        let (tx, rx) = may::sync::mpmc::channel::<Box<HandlerRequest>>();
        let rx = Arc::new(rx);
        // A failed spawn drops `tx` on return: the coroutines already started see the queue close and exit.
        (0..concurrency)
            .try_for_each(|_| {
                let rx = Arc::clone(&rx);
                spawn_one(Box::new(move || rx.recv().ok()), handler_fn.clone())
            })
            .map(|()| HandlerSender(SenderInner::Shared(tx)))
    };

    spawned.map_err(|e| {
        error!(
            handler = %effective_name,
            stack_size_bytes = stack_size,
            concurrency = concurrency,
            error = %e,
            "Critical: Failed to spawn untyped handler coroutine"
        );
        e
    })
}

/// Dispatcher that routes requests to registered handler coroutines
///
/// Maintains a registry of handler names to their corresponding channel senders,
/// and manages middleware that processes requests/responses.
///
/// Supports both single-coroutine handlers and worker pool handlers with bounded queues
/// and backpressure handling.
#[derive(Clone)]
pub struct Dispatcher {
    /// Map of handler names to their channel senders
    pub handlers: HashMap<String, HandlerSender>,
    /// Map of handler names to their worker pools (for handlers using worker pools)
    pub worker_pools: HashMap<String, Arc<WorkerPool>>,
    /// Ordered list of middleware to apply to requests/responses
    pub middlewares: Vec<Arc<dyn Middleware>>,
    /// Map of handler names to active queue limit tracker
    pub queue_depths: HashMap<String, std::sync::Arc<std::sync::atomic::AtomicUsize>>,
    /// Global backpressure bound for standard queues
    pub queue_bound: usize,
    /// Global handler wait deadline in milliseconds (`None` / `0` = disabled).
    /// See [`super::deadline`].
    pub handler_deadline_ms: Option<u64>,
    /// Optional callback when a handler wait times out (Epic 13.6 metrics hook).
    pub on_deadline_timeout: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Default for Dispatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl Dispatcher {
    /// Create a new empty dispatcher
    ///
    /// Handlers must be registered using `register_handler` or `add_route`.
    #[must_use]
    pub fn new() -> Self {
        // Before any handler coroutine: may allocates its whole coroutine pool when its scheduler starts.
        crate::runtime_config::ensure_coroutine_pool_capacity();
        crate::runtime_config::ensure_may_poll_timeout();
        let queue_bound = std::env::var("BRRTR_HANDLER_QUEUE_BOUND")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(1024);

        Dispatcher {
            handlers: HashMap::new(),
            worker_pools: HashMap::new(),
            middlewares: Vec::new(),
            queue_depths: HashMap::new(),
            queue_bound,
            handler_deadline_ms: super::deadline::handler_deadline_from_env(),
            on_deadline_timeout: None,
        }
    }

    /// Set the global handler deadline (milliseconds). `0` or `None` disables.
    pub fn set_handler_deadline_ms(&mut self, ms: Option<u64>) {
        self.handler_deadline_ms = match ms {
            Some(0) | None => None,
            Some(n) => Some(n),
        };
    }

    /// Attach a callback invoked when a handler wait times out (e.g. metrics).
    pub fn set_on_deadline_timeout(&mut self, cb: Option<Arc<dyn Fn() + Send + Sync>>) {
        self.on_deadline_timeout = cb;
    }

    /// Add a handler sender for the given route metadata. This allows handlers
    /// to be registered after the dispatcher has been created.
    ///
    /// **IMPORTANT**: If a handler with the same name already exists, it will be
    /// replaced. The old sender will be dropped, which closes its channel and
    /// causes the old handler coroutine to exit when it tries to receive.
    pub fn add_route(&mut self, route: RouteMeta, sender: impl Into<HandlerSender>) {
        let sender = sender.into();
        // JSF P0-2: Convert Arc<str> to String for HashMap key
        let handler_name = route.handler_name.to_string();

        // Check if we're replacing an existing handler
        if let Some(old_sender) = self.handlers.remove(&handler_name) {
            // Drop the old sender explicitly to ensure the channel closes
            drop(old_sender);
            warn!(
                handler_name = %handler_name,
                total_handlers = self.handlers.len(),
                "Replaced existing handler - old coroutine will exit"
            );
        }

        info!(
            handler_name = %handler_name,
            total_handlers = self.handlers.len() + 1,
            "Handler registered successfully"
        );

        self.handlers.insert(handler_name.clone(), sender);
        self.queue_depths.insert(
            handler_name,
            std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        );
    }

    /// Add middleware to the processing pipeline
    ///
    /// Middleware is executed in the order it's added. Each middleware can
    /// modify requests before they reach handlers and responses before they're sent.
    ///
    /// # Arguments
    ///
    /// * `mw` - Middleware implementation to add
    pub fn add_middleware(&mut self, mw: Arc<dyn Middleware>) {
        self.middlewares.push(mw);
    }

    /// Registers a handler function that will process incoming requests with the given name.
    ///
    /// Spawns a coroutine that processes requests from a channel. The handler is automatically
    /// wrapped with panic recovery to prevent one failing handler from crashing the server.
    ///
    /// # Safety
    ///
    /// This function is marked unsafe because it calls `may::coroutine::Builder::spawn()`,
    /// which is unsafe in the `may` runtime. The unsafety comes from the coroutine runtime's
    /// requirements, not from this function's logic.
    ///
    /// The caller must ensure:
    /// - The May coroutine runtime is properly initialized before calling this
    /// - The handler sends a response through the reply channel for every request (to avoid resource leaks)
    ///
    /// # Handler Requirements
    ///
    /// The handler function should:
    /// - Be safe to execute in a concurrent context
    /// - Avoid long-running synchronous operations that could block the coroutine
    /// - Send exactly one response per request
    ///
    /// # Panics
    ///
    /// Handler panics are caught and converted to 500 error responses automatically.
    ///
    pub unsafe fn register_handler<F>(&mut self, name: &str, handler_fn: F)
    where
        F: Fn(HandlerRequest) + Send + 'static + Clone,
    {
        let (tx, rx) = HandlerSender::channel();
        let name = name.to_string();
        let handler_name_for_logging = name.clone();

        // Spec (`x-brrtrouter-stack-size`) and env overrides, most specific first: see `crate::handler_stack`.
        let stack_size = crate::handler_stack::resolve(&name, 0x8000);

        // SAFETY: may::coroutine::Builder::spawn() is marked unsafe by the may runtime.
        // The unsafety comes from the coroutine runtime's requirements, not from this function's logic.
        // We ensure safety by:
        // - Only calling this during initialization when the May runtime is properly set up
        // - The handler function is Send + 'static, ensuring no dangling references
        // - Error handling is done via the reply channel, not panics
        let spawn_result = unsafe {
            coroutine::Builder::new()
                .stack_size(crate::handler_stack::words(stack_size))
                // Without a name these coroutines logged as `None` and could not be labelled.
                .name(name.clone())
                .spawn(move || {
                    // H1: Handler coroutine start
                    debug!(
                        handler_name = %handler_name_for_logging,
                        stack_size = stack_size,
                        "Handler coroutine start"
                    );
                    let mut stack_probe = crate::stack_probe::StackProbe::for_current_sized(
                        &handler_name_for_logging,
                        Some(stack_size),
                    );

                    let mut handler_timing_slot = crate::timing::HandlerTimingSlot::default();

                    for req in rx.iter() {
                        let req = *req;
                        crate::server::queue_metrics::dequeued(&req);
                        let handler_timing = handler_timing_slot.for_request(&req);
                        handler_timing.dequeued(&req);
                        let _stack = stack_probe
                            .as_mut()
                            .map(crate::stack_probe::StackProbe::request);
                        // Extract what we need for error handling
                        let reply_tx = req.reply_tx.clone();
                        let handler_name = req.handler_name.clone();
                        let request_id = req.request_id;

                        // H2: Handler execution start — per-request, demoted to debug (PRD 2.2).
                        debug!(
                            request_id = %request_id,
                            handler_name = %handler_name,
                            path_params = ?req.path_params,
                            query_params = ?req.query_params,
                            "Handler execution start"
                        );

                        let execution_start = Instant::now();

                        let request_span = req.span.clone();
                        let handler_timer = handler_timing.start();
                        let ran = may_tracing::with_span(request_span, || {
                            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                handler_fn(req);
                            }))
                        });
                        crate::timing::HandlerTiming::finish(handler_timer, ran.is_err());
                        if let Err(panic) = ran {
                            // H3: Handler panic caught - CRITICAL ERROR
                            let panic_message = format!("{panic:?}");
                            let backtrace = std::backtrace::Backtrace::capture();

                            error!(
                                request_id = %request_id,
                                handler_name = %handler_name,
                                panic_message = %panic_message,
                                backtrace = %backtrace,
                                "Handler panicked - CRITICAL"
                            );

                            // Send an error response if the handler panicked
                            let error_response = HandlerResponse::error(
                                500,
                                &format!("Handler panicked: {}", panic_message),
                            );
                            let _ = reply_tx.send(Box::new(error_response));
                        } else {
                            // H4: Handler execution complete — per-request, demoted to debug (PRD 2.2).
                            let execution_time_ms = execution_start.elapsed().as_millis() as u64;
                            debug!(
                                request_id = %request_id,
                                handler_name = %handler_name,
                                execution_time_ms = execution_time_ms,
                                "Handler execution complete"
                            );
                        }
                    }
                })
        };

        // Handle coroutine spawn failures gracefully
        if let Err(e) = spawn_result {
            error!(
                handler_name = %name,
                error = %e,
                stack_size = stack_size,
                "Failed to spawn handler coroutine - CRITICAL"
            );
            // Return early without registering the handler
            // This prevents crashes when resources are exhausted
            return;
        }

        self.handlers.insert(name, tx);
    }

    /// Register a handler with a worker pool for parallel request processing
    ///
    /// This creates a pool of N worker coroutines (configured via environment variables)
    /// with a bounded queue. When the queue is full, backpressure is applied according
    /// to the configured mode (block or shed).
    ///
    /// # Safety
    ///
    /// This function is marked unsafe because it spawns coroutines using `may::coroutine::Builder::spawn()`,
    /// which is unsafe in the `may` runtime. The caller must ensure the May coroutine runtime is properly initialized.
    ///
    /// # Arguments
    ///
    /// * `name` - Handler name
    /// * `handler_fn` - Function to handle requests
    ///
    /// # Configuration
    ///
    /// The worker pool behavior is configured via environment variables:
    /// - `BRRTR_HANDLER_WORKERS`: Number of worker coroutines (default: 4)
    /// - `BRRTR_HANDLER_QUEUE_BOUND`: Maximum queue depth (default: 1024)
    /// - `BRRTR_BACKPRESSURE_MODE`: "block" or "shed" (default: "block")
    /// - `BRRTR_BACKPRESSURE_TIMEOUT_MS`: Timeout for block mode (default: 50ms)
    pub unsafe fn register_handler_with_pool<F>(&mut self, name: &str, handler_fn: F)
    where
        F: Fn(HandlerRequest) + Send + 'static + Clone,
    {
        let config = WorkerPoolConfig::from_env();
        self.register_handler_with_pool_config(name, handler_fn, config);
    }

    /// Register a handler with a worker pool using custom configuration
    ///
    /// # Safety
    ///
    /// This function is marked unsafe because it spawns coroutines using `may::coroutine::Builder::spawn()`,
    /// which is unsafe in the `may` runtime. The caller must ensure the May coroutine runtime is properly initialized.
    pub unsafe fn register_handler_with_pool_config<F>(
        &mut self,
        name: &str,
        handler_fn: F,
        config: WorkerPoolConfig,
    ) where
        F: Fn(HandlerRequest) + Send + 'static + Clone,
    {
        let name = name.to_string();

        // Check if we're replacing an existing handler
        if let Some(old_sender) = self.handlers.remove(&name) {
            drop(old_sender);
            warn!(
                handler_name = %name,
                "Replaced existing handler with worker pool - old coroutine will exit"
            );
        }

        // Remove any existing worker pool
        if let Some(old_pool) = self.worker_pools.remove(&name) {
            drop(old_pool);
        }

        // Create worker pool
        let pool = WorkerPool::new(name.clone(), config, handler_fn);

        // Store only the pool - dispatch goes through the pool directly, not the handlers map
        // The handlers map entry (if any) will be removed since we use the pool for dispatch
        self.handlers.remove(&name);
        self.worker_pools.insert(name, Arc::new(pool));
    }

    /// Dispatch a request to the appropriate handler
    ///
    /// Sends the request to the handler's coroutine via channel and waits for the response.
    /// Returns `None` if no handler is registered for the route.
    ///
    /// # Arguments
    ///
    /// * `route_match` - Matched route with path parameters
    /// * `body` - Optional JSON request body
    /// * `headers` - HTTP headers (stack-allocated SmallVec)
    /// * `cookies` - Parsed cookies (stack-allocated SmallVec)
    ///
    /// # Returns
    ///
    /// * `Some(HandlerResponse)` - Response from the handler
    /// * `None` - If no handler is registered for this route
    ///
    /// # Timeout
    ///
    /// When a handler deadline is configured ([`Self::handler_deadline_ms`] or
    /// per-route `x-brrtrouter-deadline-ms`), waits at most that long via
    /// `recv_timeout` and returns **504** on expiry. Otherwise waits indefinitely
    /// (legacy behavior).
    ///
    /// # JSF Compliance
    ///
    /// Uses HeaderVec (SmallVec) for headers/cookies to avoid heap allocation.
    #[must_use]
    pub fn dispatch(
        &self,
        route_match: RouteMatch,
        body: Option<Value>,
        headers: HeaderVec,
        cookies: HeaderVec,
    ) -> Option<HandlerResponse> {
        // Backwards-compatible wrapper: generate a request_id and call dispatch_with_request_id
        let request_id = generate_request_id();
        self.dispatch_with_request_id(route_match, body, headers, cookies, request_id, None, None)
    }

    /// Answer a CORS preflight for `route_match`, the route the *actual* request
    /// would hit, from the middleware chain alone.
    ///
    /// No handler runs: a preflight asks the server whether the browser may send
    /// the real request; it carries no credentials and must not execute the
    /// operation. The request reaches middleware as `OPTIONS` under the target
    /// route's handler name, so per-route CORS policy (`x-cors`) applies.
    /// `before` hooks run in order and stop at the first one that answers (CORS);
    /// `after` then runs for exactly the middleware that were entered, so metrics
    /// registered ahead of CORS close out the request they opened, while middleware
    /// behind CORS (rate limiting) never sees the preflight and spends no budget on
    /// it. When no middleware answers (no CORS configured) every middleware was
    /// entered and the response is the routing 404.
    #[must_use]
    pub fn preflight(
        &self,
        route_match: RouteMatch,
        headers: HeaderVec,
        cookies: HeaderVec,
        request_id: String,
    ) -> HandlerResponse {
        let start = Instant::now();
        let (reply_tx, _reply_rx) = mpsc::channel();
        let request = HandlerRequest {
            request_id: request_id.parse().unwrap_or_else(|_| RequestId::new()),
            method: Method::OPTIONS,
            path: SharedStr::from(&route_match.route.path_pattern),
            handler_name: route_match.handler_name,
            path_params: route_match.path_params,
            query_params: route_match.query_params,
            raw_query: None,
            headers,
            cookies,
            body: None,
            jwt_claims: None,
            reply_tx,
            queue_guard: None,
            span: may_tracing::current(),
        };
        let mut entered = 0usize;
        let mut early_resp: Option<HandlerResponse> = None;
        for mw in &self.middlewares {
            entered += 1;
            if let Some(r) = mw.before(&request) {
                early_resp = Some(r);
                break;
            }
        }
        let mut resp = early_resp.unwrap_or_else(|| {
            HandlerResponse::json(
                404,
                serde_json::json!({
                    "error": "Not Found",
                    "method": "OPTIONS",
                    "path": request.path.clone()
                }),
            )
        });
        let latency = start.elapsed();
        for mw in self.middlewares.iter().take(entered) {
            mw.after(&request, &mut resp, latency);
        }
        resp
    }

    /// Dispatch a request with a pre-determined request_id (for correlation)
    pub fn dispatch_with_request_id(
        &self,
        route_match: RouteMatch,
        body: Option<Value>,
        headers: HeaderVec,
        cookies: HeaderVec,
        request_id: String,
        jwt_claims: Option<Value>,
        raw_query: Option<SharedStr>,
    ) -> Option<HandlerResponse> {
        let request_id = request_id.parse().unwrap_or_else(|_| RequestId::new());
        self.dispatch_with_id(
            route_match,
            body,
            headers,
            cookies,
            request_id,
            jwt_claims,
            raw_query,
        )
    }

    /// [`Self::dispatch_with_request_id`] with the id already parsed (the server's path: no
    /// format-then-parse of the id on every request).
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch_with_id(
        &self,
        route_match: RouteMatch,
        body: Option<Value>,
        headers: HeaderVec,
        cookies: HeaderVec,
        request_id: RequestId,
        jwt_claims: Option<Value>,
        raw_query: Option<SharedStr>,
    ) -> Option<HandlerResponse> {
        let (reply_tx, reply_rx) = mpsc::channel();
        let route_deadline_ms = route_match.route.x_brrtrouter_deadline_ms;

        // D1: Handler lookup
        debug!(
            handler_name = %route_match.handler_name,
            available_handlers = self.handlers.len(),
            "Handler lookup"
        );

        let tx = match self.handlers.get(route_match.handler_name.as_str()) {
            Some(tx) => tx,
            None => {
                // D2: Handler not found - CRITICAL ERROR
                let available_handlers: Vec<&String> = self.handlers.keys().collect();
                error!(
                    handler_name = %route_match.handler_name,
                    available_handlers = ?available_handlers,
                    "Handler not found - CRITICAL"
                );
                return None;
            }
        };

        let mut request = HandlerRequest {
            request_id,
            method: route_match.route.method.clone(),
            // The route's own pattern, shared (a reference-count increment).
            path: SharedStr::from(&route_match.route.path_pattern),
            handler_name: route_match.handler_name,
            path_params: route_match.path_params,
            query_params: route_match.query_params,
            raw_query,
            headers,
            cookies,
            body,
            jwt_claims,
            reply_tx,
            queue_guard: None,
            span: may_tracing::current(),
        };

        // D4: Middleware before execution
        let middleware_count = self.middlewares.len();
        debug!(
            request_id = %request_id,
            middleware_count = middleware_count,
            "Middleware before execution"
        );

        let mut early_resp: Option<HandlerResponse> = None;
        for (idx, mw) in self.middlewares.iter().enumerate() {
            if early_resp.is_none() {
                early_resp = mw.before(&request);
                if early_resp.is_some() {
                    debug!(
                        request_id = %request_id,
                        middleware_idx = idx,
                        middleware_name = std::any::type_name_of_val(mw.as_ref()),
                        "Middleware returned early response"
                    );
                }
            } else {
                mw.before(&request);
            }
        }

        let (mut resp, latency) = if let Some(r) = early_resp {
            (r, Duration::from_millis(0))
        } else {
            // D3: Request dispatched to handler — per-request, demoted to debug (PRD 2.2).
            debug!(
                request_id = %request_id,
                handler_name = %request.handler_name,
                method = %request.method,
                path = %request.path,
                "Request dispatched to handler"
            );

            let start = Instant::now();

            // The handler takes the request by value: its body and claims are moved, not
            // deep-copied. `request` keeps a copy of the head for the `after` hooks and the logs
            // below, holding only what those hooks say they read (see `HandlerRequest::after_view`).
            let view = request.after_view(&self.middlewares);
            let mut to_handler = std::mem::replace(&mut request, view);

            // Check if this handler has a worker pool with backpressure
            if let Some(pool) = self.worker_pools.get(request.handler_name.as_str()) {
                // Use worker pool dispatch with backpressure handling
                match pool.dispatch(to_handler) {
                    Ok(()) => {
                        // Request dispatched successfully, wait for response
                    }
                    Err(backpressure_response) => {
                        // Backpressure applied - return immediate response (429 or 503)
                        info!(
                            request_id = %request_id,
                            handler_name = %request.handler_name,
                            status = backpressure_response.status,
                            "Backpressure applied - returning early response"
                        );
                        return Some(backpressure_response);
                    }
                }
            } else {
                // No worker pool - send directly to handler coroutine

                // C1: Apply backpressure limit
                if let Some(depth) = self.queue_depths.get(request.handler_name.as_str()) {
                    if depth.load(std::sync::atomic::Ordering::Relaxed) >= self.queue_bound {
                        error!(
                            request_id = %request_id,
                            handler_name = %request.handler_name,
                            queue_depth = depth.load(std::sync::atomic::Ordering::Relaxed),
                            queue_bound = self.queue_bound,
                            "Handler queue full - shedding load natively"
                        );
                        return Some(HandlerResponse::error(
                            503,
                            "Service Unavailable: Handler Queue Full - Request Shed",
                        ));
                    }
                    depth.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    // Attach Drop boundary: shared by the handler's request and the dispatcher's
                    // copy, so the depth drops once both are done (as when both were full clones).
                    let guard = std::sync::Arc::new(QueueDepthGuard::new(depth.clone()));
                    request.queue_guard = Some(std::sync::Arc::clone(&guard));
                    to_handler.queue_guard = Some(guard);
                }

                if let Err(e) = tx.send(to_handler) {
                    error!(
                        request_id = %request_id,
                        handler_name = %request.handler_name,
                        error = %e,
                        "Failed to send request to handler"
                    );
                    return None;
                }
            }

            // D6: Waiting for handler response
            debug!(
                request_id = %request_id,
                handler_name = %request.handler_name,
                "Waiting for handler response"
            );

            // Resolve deadline: global ceiling + optional per-route override (Epic 13.6).
            let deadline =
                super::deadline::resolve_deadline(self.handler_deadline_ms, route_deadline_ms);

            let r = match deadline {
                None => match reply_rx.recv() {
                    Ok(response) => {
                        let response = *response;
                        let elapsed = start.elapsed();
                        debug!(
                            request_id = %request_id,
                            handler_name = %request.handler_name,
                            latency_ms = elapsed.as_millis() as u64,
                            status = response.status,
                            "Handler response received"
                        );
                        response
                    }
                    Err(e) => {
                        let elapsed = start.elapsed();
                        error!(
                            request_id = %request_id,
                            handler_name = %request.handler_name,
                            elapsed_ms = elapsed.as_millis() as u64,
                            error = %e,
                            "Handler channel closed - handler may have crashed"
                        );
                        return Some(HandlerResponse::error(
                            503,
                            &format!(
                                "Handler '{}' is not responding - possible crash or resource exhaustion",
                                request.handler_name
                            ),
                        ));
                    }
                },
                Some(limit) => match reply_rx.recv_timeout(limit) {
                    Ok(response) => {
                        let response = *response;
                        let elapsed = start.elapsed();
                        debug!(
                            request_id = %request_id,
                            handler_name = %request.handler_name,
                            latency_ms = elapsed.as_millis() as u64,
                            status = response.status,
                            "Handler response received"
                        );
                        response
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        warn!(
                            request_id = %request_id,
                            handler_name = %request.handler_name,
                            deadline_ms = limit.as_millis() as u64,
                            "Handler deadline exceeded — returning 504"
                        );
                        if let Some(cb) = &self.on_deadline_timeout {
                            cb();
                        }
                        // Dropping reply_rx closes the oneshot; a late handler send is ignored.
                        return Some(super::deadline::deadline_exceeded_response());
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                        let elapsed = start.elapsed();
                        error!(
                            request_id = %request_id,
                            handler_name = %request.handler_name,
                            elapsed_ms = elapsed.as_millis() as u64,
                            "Handler channel closed during deadline wait"
                        );
                        return Some(HandlerResponse::error(
                            503,
                            &format!(
                                "Handler '{}' is not responding - possible crash or resource exhaustion",
                                request.handler_name
                            ),
                        ));
                    }
                },
            };
            (r, start.elapsed())
        };

        // D5: Middleware after execution
        debug!(
            request_id = %request_id,
            middleware_count = middleware_count,
            response_status = resp.status,
            latency_ms = latency.as_millis() as u64,
            "Middleware after execution"
        );

        for mw in &self.middlewares {
            mw.after(&request, &mut resp, latency);
        }

        Some(resp)
    }

    /// Get metrics for all worker pools
    ///
    /// Returns a map of handler names to their worker pool metrics.
    /// This is useful for monitoring queue depth and shed count.
    #[must_use]
    pub fn worker_pool_metrics(&self) -> HashMap<String, (usize, u64, u64, u64)> {
        let mut metrics = HashMap::new();
        for (name, pool) in &self.worker_pools {
            let pool_metrics = pool.metrics();
            metrics.insert(
                name.clone(),
                (
                    pool_metrics.get_queue_depth(),
                    pool_metrics.get_shed_count(),
                    pool_metrics.get_dispatched_count(),
                    pool_metrics.get_completed_count(),
                ),
            );
        }
        metrics
    }
}

#[cfg(test)]
mod handler_response_tests {
    use super::HandlerResponse;
    use serde_json::Value;

    #[test]
    fn error_response_is_json_object_not_null() {
        let r = HandlerResponse::error(403, "Origin not allowed by CORS policy");
        assert_eq!(r.status, 403);
        assert_ne!(
            r.body,
            Value::Null,
            "403 errors must not serialize to bare JSON null"
        );
        assert_eq!(
            r.body.get("error").and_then(Value::as_str),
            Some("Origin not allowed by CORS policy")
        );
    }
}
