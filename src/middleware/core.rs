use std::time::Duration;

use crate::dispatcher::{HandlerRequest, HandlerResponse};

/// Which request headers a middleware's `after` hook reads (see [`AfterRequestParts`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterHeaders {
    /// None of them.
    None,
    /// The headers with these names (lower case, as the server stores request header names).
    Named(&'static [&'static str]),
    /// All of them.
    All,
}

/// What a middleware's `after` hook reads from the request it is given.
///
/// The dispatcher moves the request to the handler and keeps a copy of its head for the `after`
/// hooks. The copy holds only what the registered middleware say they read: a part nobody asked
/// for is left empty instead of being copied on every request. The request id, the method, the
/// handler name and the span are always there (they cost nothing or the dispatcher needs them
/// itself); the body and the JWT claims are not (they go to the handler).
///
/// One copy serves every hook, and it holds the union of what the registered middleware ask
/// for. A middleware may therefore find a part it did not declare, because another one did;
/// it must not rely on that. Only what it declares itself is guaranteed.
///
/// When a `before` hook answers the request, nothing is handed to a handler and no copy is
/// made: the `after` hooks are given the request itself, whole, body and claims included,
/// whatever was declared.
///
/// A middleware that does not say ([`Middleware::after_request_parts`] not overridden) gets
/// [`AfterRequestParts::ALL`], which is what every `after` hook saw before this type existed.
///
/// ```rust
/// use brrtrouter::middleware::AfterRequestParts;
///
/// // An `after` hook that reads the route path and two headers.
/// let parts = AfterRequestParts::NONE
///     .with_path()
///     .with_headers(&["origin", "x-tenant-id"]);
/// assert!(parts.wants_header("Origin"));
/// assert!(!parts.wants_header("cookie"));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct AfterRequestParts {
    /// `HandlerRequest::path` (the route's path pattern).
    pub path: bool,
    /// `HandlerRequest::path_params`.
    pub path_params: bool,
    /// `HandlerRequest::query_params` and `HandlerRequest::raw_query`.
    pub query: bool,
    /// `HandlerRequest::headers`.
    pub headers: AfterHeaders,
    /// `HandlerRequest::cookies`.
    pub cookies: bool,
}

impl AfterRequestParts {
    /// Everything but the body and the claims: the default, and what `after` always saw.
    pub const ALL: Self = Self {
        path: true,
        path_params: true,
        query: true,
        headers: AfterHeaders::All,
        cookies: true,
    };

    /// Only what is always there: request id, method, handler name and span.
    pub const NONE: Self = Self {
        path: false,
        path_params: false,
        query: false,
        headers: AfterHeaders::None,
        cookies: false,
    };

    /// Also the route path.
    #[must_use]
    pub const fn with_path(mut self) -> Self {
        self.path = true;
        self
    }

    /// Also the path parameters.
    #[must_use]
    pub const fn with_path_params(mut self) -> Self {
        self.path_params = true;
        self
    }

    /// Also the query parameters and the raw query string.
    #[must_use]
    pub const fn with_query(mut self) -> Self {
        self.query = true;
        self
    }

    /// Also the cookies.
    #[must_use]
    pub const fn with_cookies(mut self) -> Self {
        self.cookies = true;
        self
    }

    /// Also the headers with these names (lower case).
    #[must_use]
    pub const fn with_headers(mut self, names: &'static [&'static str]) -> Self {
        self.headers = AfterHeaders::Named(names);
        self
    }

    /// Also every header.
    #[must_use]
    pub const fn with_all_headers(mut self) -> Self {
        self.headers = AfterHeaders::All;
        self
    }

    /// Whether the header `name` is among the headers asked for (names compare without case).
    #[must_use]
    pub fn wants_header(&self, name: &str) -> bool {
        match self.headers {
            AfterHeaders::None => false,
            AfterHeaders::All => true,
            AfterHeaders::Named(names) => names.iter().any(|n| n.eq_ignore_ascii_case(name)),
        }
    }
}

/// Middleware trait for intercepting requests and responses
///
/// Middleware can inspect and modify requests before they reach handlers (via `before`)
/// and responses before they're sent to clients (via `after`). Middleware is executed
/// in registration order.
///
/// # Example
///
/// ```rust,ignore
/// use brrtrouter::middleware::Middleware;
///
/// struct LoggingMiddleware;
///
/// impl Middleware for LoggingMiddleware {
///     fn before(&self, req: &HandlerRequest) -> Option<HandlerResponse> {
///         println!("Request: {} {}", req.method, req.path);
///         None  // Continue to handler
///     }
///
///     fn after(&self, _req: &HandlerRequest, res: &mut HandlerResponse, latency: Duration) {
///         println!("Response: {} in {:?}", res.status, latency);
///     }
/// }
/// ```
pub trait Middleware: Send + Sync {
    /// Called before the request is sent to the handler
    ///
    /// # Arguments
    ///
    /// * `_req` - The incoming request
    ///
    /// # Returns
    ///
    /// * `Some(HandlerResponse)` - Short-circuit and return this response immediately
    /// * `None` - Continue to the next middleware or handler
    fn before(&self, _req: &HandlerRequest) -> Option<HandlerResponse> {
        None
    }

    /// Called after the handler returns a response
    ///
    /// Can modify the response before it's sent to the client.
    ///
    /// # Arguments
    ///
    /// * `_req` - The original request
    /// * `_res` - The handler's response (mutable - can be modified)
    /// * `_latency` - Time taken to process the request
    ///
    /// When a handler ran, `_req` is a copy of the request's head: without the body and the
    /// JWT claims (the handler has those), with the parts [`Self::after_request_parts`] asks
    /// for, and possibly with parts another middleware asked for. When a `before` hook
    /// answered instead, `_req` is the request itself, body and claims included.
    fn after(&self, _req: &HandlerRequest, _res: &mut HandlerResponse, _latency: Duration) {}

    /// Which parts of the request this middleware's [`after`](Self::after) reads.
    ///
    /// The default is everything, so a middleware written before this method existed sees
    /// what it always saw. Override it to say less: the dispatcher copies, per request, only
    /// what the registered middleware ask for between them, and a middleware whose `after`
    /// reads nothing from the request costs no copy at all.
    ///
    /// Return the same value every time, and never less than `after` reads: a part that no
    /// registered middleware asked for is empty in `after` (an empty path, no headers), not an
    /// error. Whether another middleware asks for it is not something to rely on.
    fn after_request_parts(&self) -> AfterRequestParts {
        AfterRequestParts::ALL
    }
}
