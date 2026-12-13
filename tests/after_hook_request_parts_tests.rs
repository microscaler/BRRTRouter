#![allow(clippy::unwrap_used, clippy::expect_used, unsafe_code)]

//! Story 17.3: the `after` hooks get a copy of the request head that holds only what the
//! registered middleware say they read (`Middleware::after_request_parts`).
//!
//! `tests/after_hook_request_pin_tests.rs` pins what a middleware that says nothing sees (all of
//! it, as before). These tests cover the new declaration:
//!
//! - positive: a middleware that declares parts sees exactly those; two middleware see the
//!   union; a middleware that says nothing still sees everything next to ones that declare;
//!   each built-in middleware declares what its `after` reads (it works registered alone);
//! - negative: a part nobody declared is empty in `after`; the body and the claims are never
//!   there; with no middleware nothing of the head is copied but the handler name.

use brrtrouter::dispatcher::{Dispatcher, HandlerRequest, HandlerResponse, HeaderVec};
use brrtrouter::ids::RequestId;
use brrtrouter::middleware::{
    AfterHeaders, AfterRequestParts, CompressionConfig, CompressionMiddleware,
    CorsMiddlewareBuilder, JwksHeadersMiddleware, MemoryMiddleware, MetricsMiddleware, Middleware,
    TracingMiddleware,
};
use brrtrouter::router::{ParamVec, RouteMatch};
use brrtrouter::spec::RouteMeta;
use http::Method;
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What an `after` hook found in each part of the request.
#[derive(Debug, Clone, PartialEq, Default)]
struct Seen {
    method: String,
    handler_name: String,
    path: String,
    path_params: Vec<(String, String)>,
    query_params: Vec<(String, String)>,
    raw_query: Option<String>,
    headers: Vec<(String, String)>,
    cookies: Vec<(String, String)>,
    has_body: bool,
    has_claims: bool,
}

fn pairs<'a>(
    v: impl IntoIterator<Item = &'a (Arc<str>, brrtrouter::SharedStr)>,
) -> Vec<(String, String)> {
    v.into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

fn owned(items: &[(&str, &str)]) -> Vec<(String, String)> {
    items
        .iter()
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect()
}

/// A middleware that records what its `after` sees and declares `parts` (or nothing).
struct Declares {
    parts: Option<AfterRequestParts>,
    seen: Mutex<Vec<Seen>>,
}

impl Declares {
    fn new(parts: Option<AfterRequestParts>) -> Arc<Self> {
        Arc::new(Self {
            parts,
            seen: Mutex::new(Vec::new()),
        })
    }

    fn only(&self) -> Seen {
        let seen = self.seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "{seen:?}");
        seen[0].clone()
    }
}

impl Middleware for Declares {
    fn after(&self, req: &HandlerRequest, _res: &mut HandlerResponse, _latency: Duration) {
        self.seen.lock().unwrap().push(Seen {
            method: req.method.to_string(),
            handler_name: req.handler_name.to_string(),
            path: req.path.to_string(),
            path_params: pairs(&req.path_params),
            query_params: pairs(&req.query_params),
            raw_query: req.raw_query.as_ref().map(ToString::to_string),
            headers: pairs(&req.headers),
            cookies: pairs(&req.cookies),
            has_body: req.body.is_some(),
            has_claims: req.jwt_claims.is_some(),
        });
    }

    fn after_request_parts(&self) -> AfterRequestParts {
        self.parts.unwrap_or(AfterRequestParts::ALL)
    }
}

fn route_meta(handler: &str, path: &str) -> RouteMeta {
    RouteMeta {
        x_service: None,
        x_brrtrouter_downstream_path: None,
        x_brrtrouter_impl: None,
        validate_proxied_response: false,
        method: Method::POST,
        path_pattern: Arc::from(path),
        handler_name: Arc::from(handler),
        parameters: Vec::new(),
        request_schema: None,
        request_body_required: false,
        request_content_types: Vec::new(),
        response_schema: None,
        example: None,
        responses: HashMap::new(),
        security: Vec::new(),
        example_name: String::new(),
        project_slug: String::new(),
        output_dir: PathBuf::new(),
        base_path: String::new(),
        sse: false,
        estimated_request_body_bytes: None,
        x_brrtrouter_stack_size: None,
        x_brrtrouter_deadline_ms: None,
        cors_policy: brrtrouter::middleware::RouteCorsPolicy::Inherit,
    }
}

const HEADERS: [(&str, &str); 6] = [
    ("host", "api.example.test"),
    ("origin", "https://app.example"),
    ("x-tenant-id", "t_01"),
    ("accept-encoding", "gzip"),
    ("x-forwarded-host", "app.example"),
    ("authorization", "Bearer abc"),
];
const COOKIES: [(&str, &str); 2] = [("theme", "dark"), ("locale", "en-GB")];

fn dispatch_to(dispatcher: &Dispatcher, handler: &str, path: &str) -> HandlerResponse {
    let to_vec = |items: &[(&str, &str)]| -> HeaderVec {
        items
            .iter()
            .map(|(k, v)| (Arc::from(*k), (*v).into()))
            .collect()
    };
    let params = |items: &[(&str, &str)]| -> ParamVec {
        items
            .iter()
            .map(|(k, v)| (Arc::from(*k), (*v).into()))
            .collect()
    };
    dispatcher
        .dispatch_with_id(
            RouteMatch {
                route: Arc::new(route_meta(handler, path)),
                path_params: params(&[("id", "42")]),
                handler_name: handler.to_string().into(),
                query_params: params(&[("expand", "tags")]),
            },
            Some(json!({"name": "Bella"})),
            to_vec(&HEADERS),
            to_vec(&COOKIES),
            RequestId::new(),
            Some(json!({"sub": "user_01"})),
            Some("expand=tags".into()),
        )
        .expect("response")
}

fn dispatch(dispatcher: &Dispatcher, handler: &str) -> HandlerResponse {
    dispatch_to(dispatcher, handler, "/items/{id}")
}

/// A dispatcher with one handler answering 200 with a body of `body_len` bytes of text.
fn dispatcher(handler: &str, body_len: usize) -> Dispatcher {
    may::config().set_workers(2);
    let mut dispatcher = Dispatcher::new();
    unsafe {
        dispatcher.register_handler(handler, move |req: HandlerRequest| {
            // The handler always has the whole request.
            assert!(req.body.is_some() && req.jwt_claims.is_some());
            assert_eq!(req.headers.len(), HEADERS.len());
            assert_eq!(req.cookies.len(), COOKIES.len());
            req.reply(HandlerResponse::json(
                200,
                json!({"text": "x".repeat(body_len)}),
            ));
        });
    }
    dispatcher
}

/// Fills in what a declaration adds to [`always`].
type Fill = Box<dyn Fn(&mut Seen)>;

/// What is always in the copy, whatever was declared.
fn always(handler: &str) -> Seen {
    Seen {
        method: "POST".to_string(),
        handler_name: handler.to_string(),
        ..Seen::default()
    }
}

#[test]
fn after_parts_positive_a_middleware_sees_exactly_the_parts_it_declares() {
    let cases: [(AfterRequestParts, Fill); 6] = [
        (AfterRequestParts::NONE, Box::new(|_| {})),
        (
            AfterRequestParts::NONE.with_path(),
            Box::new(|s| s.path = "/items/{id}".to_string()),
        ),
        (
            AfterRequestParts::NONE.with_path_params(),
            Box::new(|s| s.path_params = owned(&[("id", "42")])),
        ),
        (
            AfterRequestParts::NONE.with_query(),
            Box::new(|s| {
                s.query_params = owned(&[("expand", "tags")]);
                s.raw_query = Some("expand=tags".to_string());
            }),
        ),
        (
            AfterRequestParts::NONE.with_cookies(),
            Box::new(|s| s.cookies = owned(&COOKIES)),
        ),
        (
            // Names compare without case; the copy keeps the request's order.
            AfterRequestParts::NONE.with_headers(&["X-Tenant-Id", "origin", "not-sent"]),
            Box::new(|s| {
                s.headers = owned(&[("origin", "https://app.example"), ("x-tenant-id", "t_01")]);
            }),
        ),
    ];
    for (i, (parts, fill)) in cases.into_iter().enumerate() {
        let handler = format!("declared_{i}");
        let mut d = dispatcher(&handler, 4);
        let mw = Declares::new(Some(parts));
        d.add_middleware(Arc::clone(&mw) as Arc<dyn Middleware>);
        assert_eq!(dispatch(&d, &handler).status, 200);
        let mut want = always(&handler);
        fill(&mut want);
        assert_eq!(mw.only(), want, "{parts:?}");
    }
}

#[test]
fn after_parts_positive_two_middleware_see_the_union_of_what_they_declare() {
    let mut d = dispatcher("union", 4);
    let a = Declares::new(Some(AfterRequestParts::NONE.with_headers(&["origin"])));
    let b = Declares::new(Some(
        AfterRequestParts::NONE
            .with_headers(&["host", "x-tenant-id"])
            .with_path(),
    ));
    d.add_middleware(Arc::clone(&a) as Arc<dyn Middleware>);
    d.add_middleware(Arc::clone(&b) as Arc<dyn Middleware>);
    assert_eq!(dispatch(&d, "union").status, 200);
    let mut want = always("union");
    want.path = "/items/{id}".to_string();
    want.headers = owned(&[
        ("host", "api.example.test"),
        ("origin", "https://app.example"),
        ("x-tenant-id", "t_01"),
    ]);
    // One copy serves every hook: each sees what any of them asked for.
    assert_eq!(a.only(), want);
    assert_eq!(b.only(), want);
}

#[test]
fn after_parts_positive_a_middleware_that_says_nothing_sees_everything_next_to_ones_that_declare() {
    let mut d = dispatcher("mixed", 4);
    let silent = Declares::new(None);
    let narrow = Declares::new(Some(AfterRequestParts::NONE));
    d.add_middleware(Arc::new(MetricsMiddleware::new()));
    d.add_middleware(Arc::clone(&narrow) as Arc<dyn Middleware>);
    d.add_middleware(Arc::clone(&silent) as Arc<dyn Middleware>);
    assert_eq!(dispatch(&d, "mixed").status, 200);
    let want = Seen {
        path: "/items/{id}".to_string(),
        path_params: owned(&[("id", "42")]),
        query_params: owned(&[("expand", "tags")]),
        raw_query: Some("expand=tags".to_string()),
        headers: owned(&HEADERS),
        cookies: owned(&COOKIES),
        ..always("mixed")
    };
    assert_eq!(silent.only(), want);
    // The default is everything.
    struct Plain;
    impl Middleware for Plain {}
    assert_eq!(Plain.after_request_parts(), AfterRequestParts::ALL);
    assert_eq!(AfterRequestParts::ALL.headers, AfterHeaders::All);
    assert!(AfterRequestParts::ALL.wants_header("anything"));
}

#[test]
fn after_parts_positive_p1_metrics_alone_records_path_and_status() {
    let mut d = dispatcher("metrics_alone", 4);
    let metrics = Arc::new(MetricsMiddleware::new());
    d.add_middleware(Arc::clone(&metrics) as Arc<dyn Middleware>);
    assert_eq!(dispatch(&d, "metrics_alone").status, 200);
    assert_eq!(
        metrics.path_stats().get("/items/{id}").map(|s| s.0),
        Some(1)
    );
    assert_eq!(
        metrics
            .status_stats()
            .get(&("/items/{id}".to_string(), 200)),
        Some(&1)
    );
    assert_eq!(
        metrics.after_request_parts(),
        AfterRequestParts::NONE.with_path()
    );
}

#[test]
fn after_parts_positive_p2_cors_alone_reads_origin_host_and_forwarded_headers() {
    // Cross-origin: `Origin` and `Host` reach the hook.
    let mut d = dispatcher("cors_alone", 4);
    d.add_middleware(Arc::new(
        CorsMiddlewareBuilder::new()
            .allowed_origins(&["https://app.example"])
            .build()
            .expect("cors"),
    ));
    let res = dispatch(&d, "cors_alone");
    assert_eq!(
        res.get_header("access-control-allow-origin"),
        Some("https://app.example")
    );
    assert_eq!(res.get_header("vary"), Some("Origin"));

    // Same origin through a trusted `X-Forwarded-Host`: the forwarded header reaches the hook
    // too, so it adds nothing.
    let mut d = dispatcher("cors_forwarded", 4);
    d.add_middleware(Arc::new(
        CorsMiddlewareBuilder::new()
            .allowed_origins(&["https://app.example"])
            .trust_forwarded_host(true)
            .build()
            .expect("cors"),
    ));
    let res = dispatch(&d, "cors_forwarded");
    assert_eq!(res.status, 200);
    assert!(res.get_header("access-control-allow-origin").is_none());
    assert!(res.get_header("vary").is_none());
}

#[test]
fn after_parts_positive_compression_alone_reads_accept_encoding() {
    let mut d = dispatcher("gzip_alone", 4096);
    let gzip = Arc::new(CompressionMiddleware::new(CompressionConfig {
        enabled: true,
        ..CompressionConfig::default()
    }));
    d.add_middleware(Arc::clone(&gzip) as Arc<dyn Middleware>);
    let res = dispatch(&d, "gzip_alone");
    assert_eq!(res.get_header("content-encoding"), Some("gzip"));
    assert_eq!(gzip.compressed_responses(), 1);
}

#[test]
fn after_parts_positive_jwks_tracing_and_memory_alone_still_work() {
    // JWKS headers depend on the path.
    let mut d = dispatcher("jwks_alone", 4);
    d.add_middleware(Arc::new(JwksHeadersMiddleware));
    let res = dispatch_to(&d, "jwks_alone", "/.well-known/jwks.json");
    assert_eq!(res.get_header("x-content-type-options"), Some("nosniff"));
    let res = dispatch(&d, "jwks_alone");
    assert!(res.get_header("x-content-type-options").is_none());

    // Memory counts by handler name, which is always in the copy; tracing only logs.
    let mut d = dispatcher("memory_alone", 4);
    let memory = Arc::new(MemoryMiddleware::new());
    d.add_middleware(Arc::clone(&memory) as Arc<dyn Middleware>);
    d.add_middleware(Arc::new(TracingMiddleware));
    assert_eq!(dispatch(&d, "memory_alone").status, 200);
    assert_eq!(memory.after_request_parts(), AfterRequestParts::NONE);
    assert_eq!(
        TracingMiddleware.after_request_parts(),
        AfterRequestParts::NONE.with_path()
    );
}

#[test]
fn after_parts_negative_a_part_nobody_declared_is_empty_and_payload_is_never_there() {
    let mut d = dispatcher("undeclared", 4);
    let mw = Declares::new(Some(AfterRequestParts::NONE.with_path()));
    d.add_middleware(Arc::clone(&mw) as Arc<dyn Middleware>);
    assert_eq!(dispatch(&d, "undeclared").status, 200);
    let seen = mw.only();
    assert!(seen.headers.is_empty() && seen.cookies.is_empty());
    assert!(seen.path_params.is_empty() && seen.query_params.is_empty());
    assert_eq!(seen.raw_query, None);
    assert!(!seen.has_body && !seen.has_claims);

    // Asking for everything does not bring the body or the claims either.
    let mut d = dispatcher("everything", 4);
    let mw = Declares::new(Some(AfterRequestParts::ALL));
    d.add_middleware(Arc::clone(&mw) as Arc<dyn Middleware>);
    assert_eq!(dispatch(&d, "everything").status, 200);
    let seen = mw.only();
    assert_eq!(seen.headers.len(), HEADERS.len());
    assert!(!seen.has_body && !seen.has_claims);
}

#[test]
fn after_parts_negative_header_selection_edge_cases() {
    assert!(!AfterRequestParts::NONE.wants_header("origin"));
    let named = AfterRequestParts::NONE.with_headers(&[]);
    assert!(!named.wants_header("origin"));
    assert!(!AfterRequestParts::NONE
        .with_headers(&["origin"])
        .wants_header("origins"));
    assert!(!AfterRequestParts::NONE
        .with_headers(&["origin"])
        .wants_header(""));
    // A later call replaces the names; `with_all_headers` wins over names.
    let replaced = AfterRequestParts::NONE
        .with_headers(&["origin"])
        .with_headers(&["host"]);
    assert!(replaced.wants_header("HOST") && !replaced.wants_header("origin"));
    assert!(AfterRequestParts::NONE
        .with_headers(&["origin"])
        .with_all_headers()
        .wants_header("host"));
}
