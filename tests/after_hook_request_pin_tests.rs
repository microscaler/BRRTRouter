#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, unsafe_code)]
// The tests wait on their own OS thread, never on a `may` worker.
#![allow(clippy::disallowed_methods)]

//! Story 17.3: what the middleware `after` hooks see of the request, and when they run, pinned
//! before the dispatcher stopped copying the whole request head for them.
//!
//! The dispatcher moves the request to the handler and keeps a copy for the `after` hooks. These
//! tests drive `Dispatcher::dispatch_with_id` directly with a recording middleware (a custom
//! middleware, as a consumer would write one), the metrics middleware and the CORS middleware,
//! and assert, on every path out of the dispatcher:
//!
//! - positive: a custom `after` reads method, path, handler name, parameters, query, headers
//!   and cookies (never the body or the JWT claims, which go to the handler); metrics records
//!   path and status; CORS reads `Origin` and writes its headers; hooks run in registration
//!   order; a `before` that answers still gets `after`, with the request as it arrived;
//! - negative: a handler that panics is a 500 that still passes through `after`; a handler that
//!   misses its deadline is a 504 that returns before the `after` hooks (as it did before this
//!   story); a full queue is a 503 before the hooks, with nothing left counted; a handler whose
//!   channel is closed and an unknown handler answer nothing and call no `after`.

use brrtrouter::dispatcher::{Dispatcher, HandlerRequest, HandlerResponse, HeaderVec};
use brrtrouter::ids::RequestId;
use brrtrouter::middleware::{CorsMiddlewareBuilder, MetricsMiddleware, Middleware};
use brrtrouter::router::{ParamVec, RouteMatch};
use brrtrouter::spec::RouteMeta;
use http::Method;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What one `after` call saw.
#[derive(Debug, Clone, PartialEq)]
struct Seen {
    hook: &'static str,
    request_id: String,
    method: String,
    path: String,
    handler_name: String,
    path_params: Vec<(String, String)>,
    query_params: Vec<(String, String)>,
    raw_query: Option<String>,
    headers: Vec<(String, String)>,
    cookies: Vec<(String, String)>,
    body: Option<Value>,
    jwt_claims: Option<Value>,
    status: u16,
}

fn pairs<'a>(
    v: impl IntoIterator<Item = &'a (Arc<str>, brrtrouter::SharedStr)>,
) -> Vec<(String, String)> {
    v.into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
}

/// A consumer's middleware: records everything its `after` can read, and optionally answers
/// in `before`.
struct Recorder {
    name: &'static str,
    log: Arc<Mutex<Vec<Seen>>>,
    answer_in_before: Option<u16>,
}

impl Recorder {
    fn new(name: &'static str, log: &Arc<Mutex<Vec<Seen>>>) -> Arc<Self> {
        Arc::new(Self {
            name,
            log: Arc::clone(log),
            answer_in_before: None,
        })
    }
}

impl Middleware for Recorder {
    fn before(&self, _req: &HandlerRequest) -> Option<HandlerResponse> {
        self.answer_in_before
            .map(|status| HandlerResponse::json(status, json!({"answered": "before"})))
    }

    fn after(&self, req: &HandlerRequest, res: &mut HandlerResponse, _latency: Duration) {
        self.log.lock().unwrap().push(Seen {
            hook: self.name,
            request_id: req.request_id.to_string(),
            method: req.method.to_string(),
            path: req.path.to_string(),
            handler_name: req.handler_name.to_string(),
            path_params: pairs(&req.path_params),
            query_params: pairs(&req.query_params),
            raw_query: req.raw_query.as_ref().map(ToString::to_string),
            headers: pairs(&req.headers),
            cookies: pairs(&req.cookies),
            body: req.body.clone(),
            jwt_claims: req.jwt_claims.clone(),
            status: res.status,
        });
        // A custom middleware reading a header in `after` and acting on it (P3).
        if let Some(tenant) = req.get_header("x-tenant-id") {
            res.set_header("x-seen-tenant", format!("{}:{tenant}", self.name));
        }
    }
}

fn route_meta(handler: &str, deadline_ms: Option<u64>) -> RouteMeta {
    RouteMeta {
        x_service: None,
        x_brrtrouter_downstream_path: None,
        x_brrtrouter_impl: None,
        validate_proxied_response: false,
        method: Method::POST,
        path_pattern: Arc::from("/items/{id}"),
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
        x_brrtrouter_deadline_ms: deadline_ms,
        cors_policy: brrtrouter::middleware::RouteCorsPolicy::Inherit,
    }
}

fn hv(items: &[(&str, &str)]) -> HeaderVec {
    items
        .iter()
        .map(|(k, v)| (Arc::from(*k), (*v).into()))
        .collect()
}

fn pv(items: &[(&str, &str)]) -> ParamVec {
    items
        .iter()
        .map(|(k, v)| (Arc::from(*k), (*v).into()))
        .collect()
}

const HEADERS: [(&str, &str); 5] = [
    ("host", "api.example.test"),
    ("origin", "https://app.example"),
    ("x-tenant-id", "t_01"),
    ("accept-encoding", "gzip"),
    ("authorization", "Bearer abc"),
];
const COOKIES: [(&str, &str); 2] = [("theme", "dark"), ("locale", "en-GB")];

/// Dispatches one request with every part of the head filled in, a body and JWT claims.
fn dispatch(
    dispatcher: &Dispatcher,
    handler: &str,
    deadline_ms: Option<u64>,
) -> (RequestId, Option<HandlerResponse>) {
    let id = RequestId::new();
    let route_match = RouteMatch {
        route: Arc::new(route_meta(handler, deadline_ms)),
        path_params: pv(&[("id", "42")]),
        handler_name: handler.to_string().into(),
        query_params: pv(&[("expand", "tags"), ("limit", "5")]),
    };
    let response = dispatcher.dispatch_with_id(
        route_match,
        Some(json!({"name": "Bella"})),
        hv(&HEADERS),
        hv(&COOKIES),
        id,
        Some(json!({"sub": "user_01"})),
        Some("expand=tags&limit=5".into()),
    );
    (id, response)
}

/// The head a custom `after` must see for the request `dispatch` sends.
fn expected(hook: &'static str, id: RequestId, handler: &str, status: u16) -> Seen {
    let owned = |items: &[(&str, &str)]| -> Vec<(String, String)> {
        items
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    };
    Seen {
        hook,
        request_id: id.to_string(),
        method: "POST".to_string(),
        path: "/items/{id}".to_string(),
        handler_name: handler.to_string(),
        path_params: owned(&[("id", "42")]),
        query_params: owned(&[("expand", "tags"), ("limit", "5")]),
        raw_query: Some("expand=tags&limit=5".to_string()),
        headers: owned(&HEADERS),
        cookies: owned(&COOKIES),
        // The body and the claims are moved to the handler, never copied for the hooks.
        body: None,
        jwt_claims: None,
        status,
    }
}

fn runtime() {
    // Handlers are coroutines: they need worker threads while the test thread waits.
    may::config().set_workers(2);
}

/// A dispatcher with one handler that echoes what *it* received, so a test can also check the
/// handler still gets the whole request.
fn dispatcher_with_echo(name: &str) -> Dispatcher {
    runtime();
    let mut dispatcher = Dispatcher::new();
    unsafe {
        dispatcher.register_handler(name, |req: HandlerRequest| {
            let body = json!({
                "body": req.body,
                "claims": req.jwt_claims,
                "tenant": req.get_header("x-tenant-id"),
                "id": req.get_path_param("id"),
                "theme": req.get_cookie("theme"),
            });
            req.reply(HandlerResponse::json(200, body));
        });
    }
    dispatcher
}

#[test]
fn after_hook_positive_p3_custom_middleware_reads_the_request_head() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut dispatcher = dispatcher_with_echo("echo_p3");
    dispatcher.add_middleware(Recorder::new("custom", &log));
    let (id, response) = dispatch(&dispatcher, "echo_p3", None);
    let response = response.expect("response");
    assert_eq!(response.status, 200);
    // The handler got the whole request, body and claims included.
    assert_eq!(
        response.body,
        json!({"body": {"name": "Bella"}, "claims": {"sub": "user_01"}, "tenant": "t_01", "id": "42", "theme": "dark"})
    );
    // The hook read a header in `after` and acted on it.
    assert_eq!(response.get_header("x-seen-tenant"), Some("custom:t_01"));
    assert_eq!(
        *log.lock().unwrap(),
        vec![expected("custom", id, "echo_p3", 200)]
    );
}

#[test]
fn after_hook_positive_p1_metrics_after_records_path_and_status() {
    let mut dispatcher = dispatcher_with_echo("echo_p1");
    let metrics = Arc::new(MetricsMiddleware::new());
    dispatcher.add_middleware(Arc::clone(&metrics) as Arc<dyn Middleware>);
    for _ in 0..3 {
        let (_, response) = dispatch(&dispatcher, "echo_p1", None);
        assert_eq!(response.map(|r| r.status), Some(200));
    }
    let paths = metrics.path_stats();
    assert_eq!(paths.len(), 1, "{paths:?}");
    assert_eq!(paths.get("/items/{id}").map(|s| s.0), Some(3), "{paths:?}");
    let statuses = metrics.status_stats();
    assert_eq!(statuses.len(), 1, "{statuses:?}");
    assert_eq!(statuses.get(&("/items/{id}".to_string(), 200)), Some(&3));
    assert_eq!(metrics.request_count(), 3);
}

#[test]
fn after_hook_positive_p2_cors_after_reads_origin_and_writes_its_headers() {
    let mut dispatcher = dispatcher_with_echo("echo_p2");
    let cors = CorsMiddlewareBuilder::new()
        .allowed_origins(&["https://app.example"])
        .build()
        .expect("cors");
    dispatcher.add_middleware(Arc::new(cors));
    let (_, response) = dispatch(&dispatcher, "echo_p2", None);
    let response = response.expect("response");
    assert_eq!(response.status, 200);
    let cors_headers: Vec<(&str, &str)> = response
        .headers
        .iter()
        .map(|(k, v)| (k.as_ref(), v.as_str()))
        .filter(|(k, _)| *k != "server-timing")
        .collect();
    assert_eq!(
        cors_headers,
        vec![
            ("access-control-allow-origin", "https://app.example"),
            (
                "access-control-allow-methods",
                "GET, POST, PUT, DELETE, OPTIONS, QUERY"
            ),
            (
                "access-control-allow-headers",
                "Content-Type, Authorization"
            ),
            ("access-control-expose-headers", "server-timing"),
            ("timing-allow-origin", "https://app.example"),
            ("vary", "Origin"),
        ]
    );
}

#[test]
fn after_hook_positive_hooks_run_in_registration_order_with_the_same_head() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut dispatcher = dispatcher_with_echo("echo_order");
    let metrics = Arc::new(MetricsMiddleware::new());
    dispatcher.add_middleware(Recorder::new("first", &log));
    dispatcher.add_middleware(Arc::clone(&metrics) as Arc<dyn Middleware>);
    dispatcher.add_middleware(Arc::new(
        CorsMiddlewareBuilder::new()
            .allowed_origins(&["https://app.example"])
            .build()
            .expect("cors"),
    ));
    dispatcher.add_middleware(Recorder::new("last", &log));
    let (id, response) = dispatch(&dispatcher, "echo_order", None);
    let response = response.expect("response");
    assert_eq!(
        *log.lock().unwrap(),
        vec![
            expected("first", id, "echo_order", 200),
            expected("last", id, "echo_order", 200),
        ]
    );
    // Both recorders set the header; the last one registered wins, after CORS has run.
    assert_eq!(response.get_header("x-seen-tenant"), Some("last:t_01"));
    assert_eq!(
        response.get_header("access-control-allow-origin"),
        Some("https://app.example")
    );
    assert_eq!(
        metrics.path_stats().get("/items/{id}").map(|s| s.0),
        Some(1)
    );
}

#[test]
fn after_hook_positive_a_before_that_answers_still_gets_after_with_the_request_as_it_arrived() {
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut dispatcher = dispatcher_with_echo("echo_before");
    dispatcher.add_middleware(Arc::new(Recorder {
        name: "gate",
        log: Arc::clone(&log),
        answer_in_before: Some(429),
    }));
    dispatcher.add_middleware(Recorder::new("later", &log));
    let (id, response) = dispatch(&dispatcher, "echo_before", None);
    let response = response.expect("response");
    assert_eq!(response.status, 429);
    assert_eq!(response.body, json!({"answered": "before"}));
    // The handler never ran, so nothing was handed over: the hooks see the request itself,
    // body and claims included.
    let mut gate = expected("gate", id, "echo_before", 429);
    gate.body = Some(json!({"name": "Bella"}));
    gate.jwt_claims = Some(json!({"sub": "user_01"}));
    let mut later = gate.clone();
    later.hook = "later";
    assert_eq!(*log.lock().unwrap(), vec![gate, later]);
}

#[test]
fn after_hook_negative_n2_handler_panic_is_a_500_that_passes_through_after() {
    runtime();
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut dispatcher = Dispatcher::new();
    unsafe {
        dispatcher.register_handler("panics", |_req: HandlerRequest| {
            panic!("boom");
        });
    }
    let metrics = Arc::new(MetricsMiddleware::new());
    dispatcher.add_middleware(Arc::clone(&metrics) as Arc<dyn Middleware>);
    dispatcher.add_middleware(Recorder::new("custom", &log));
    let (id, response) = dispatch(&dispatcher, "panics", None);
    let response = response.expect("response");
    assert_eq!(response.status, 500);
    assert_eq!(
        *log.lock().unwrap(),
        vec![expected("custom", id, "panics", 500)]
    );
    assert_eq!(
        metrics
            .status_stats()
            .get(&("/items/{id}".to_string(), 500)),
        Some(&1)
    );
}

#[test]
fn after_hook_negative_n1_deadline_504_returns_before_the_after_hooks() {
    runtime();
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut dispatcher = Dispatcher::new();
    unsafe {
        dispatcher.register_handler("slow", |req: HandlerRequest| {
            may::coroutine::sleep(Duration::from_millis(300));
            // A late reply: the dispatcher has gone, nobody receives it.
            req.reply(HandlerResponse::json(200, json!({"late": true})));
        });
    }
    let metrics = Arc::new(MetricsMiddleware::new());
    dispatcher.add_middleware(Arc::clone(&metrics) as Arc<dyn Middleware>);
    dispatcher.add_middleware(Recorder::new("custom", &log));
    let (_, response) = dispatch(&dispatcher, "slow", Some(40));
    let response = response.expect("response");
    assert_eq!(response.status, 504);
    // No `after` hook ran: not the custom one, not metrics (no path or status recorded).
    assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
    assert!(metrics.path_stats().is_empty());
    assert!(metrics.status_stats().is_empty());
    assert!(response.get_header("x-seen-tenant").is_none());
    // The late reply changes nothing either.
    std::thread::sleep(Duration::from_millis(400));
    assert!(log.lock().unwrap().is_empty());
}

#[test]
fn after_hook_negative_n3_queue_full_503_returns_before_the_hooks_and_leaves_nothing_counted() {
    runtime();
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut dispatcher = Dispatcher::new();
    // A handler with a counted queue (what `add_route` sets up for a route's handler).
    unsafe {
        dispatcher.register_handler("queued", |req: HandlerRequest| {
            req.reply(HandlerResponse::json(200, json!({"ok": true})));
        });
    }
    let depth = Arc::new(AtomicUsize::new(0));
    dispatcher
        .queue_depths
        .insert("queued".to_string(), Arc::clone(&depth));
    dispatcher.add_middleware(Recorder::new("custom", &log));

    // Bound 0: the queue is full before the first request.
    dispatcher.queue_bound = 0;
    let (_, response) = dispatch(&dispatcher, "queued", None);
    let response = response.expect("response");
    assert_eq!(response.status, 503);
    assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
    assert_eq!(
        depth.load(Ordering::Relaxed),
        0,
        "the shed request is not counted"
    );

    // With room again the next request is served, its hooks see its own head, and the depth
    // returns to zero once both the handler's request and the dispatcher's copy are gone.
    dispatcher.queue_bound = 8;
    let (id, response) = dispatch(&dispatcher, "queued", None);
    assert_eq!(response.map(|r| r.status), Some(200));
    assert_eq!(
        *log.lock().unwrap(),
        vec![expected("custom", id, "queued", 200)]
    );
    for _ in 0..50 {
        if depth.load(Ordering::Relaxed) == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        depth.load(Ordering::Relaxed),
        0,
        "nothing keeps the request counted"
    );
}

#[test]
fn after_hook_negative_closed_handler_channel_and_unknown_handler_call_no_after() {
    runtime();
    let log = Arc::new(Mutex::new(Vec::new()));
    let mut dispatcher = Dispatcher::new();
    let (tx, rx) = may::sync::mpsc::channel::<HandlerRequest>();
    drop(rx);
    dispatcher.add_route(route_meta("gone", None), tx);
    dispatcher.add_middleware(Recorder::new("custom", &log));
    let depth = Arc::clone(dispatcher.queue_depths.get("gone").expect("queue depth"));

    let (_, response) = dispatch(&dispatcher, "gone", None);
    assert!(response.is_none(), "{:?}", response.map(|r| r.status));
    let (_, response) = dispatch(&dispatcher, "never_registered", None);
    assert!(response.is_none(), "{:?}", response.map(|r| r.status));
    assert!(log.lock().unwrap().is_empty(), "{:?}", log.lock().unwrap());
    assert_eq!(depth.load(Ordering::Relaxed), 0);
}
