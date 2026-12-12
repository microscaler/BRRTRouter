#![allow(clippy::unwrap_used, clippy::expect_used, unsafe_code)]

//! Story 17.2: the bytes a CORS decision puts on the wire, pinned before the CORS hooks stopped
//! allocating per request (header names shared, per-route values built once).
//!
//! Every test sends one raw HTTP request to the pet store behind the generated middleware order
//! (metrics, then CORS) and compares the status line, the response headers in the order they
//! are written, and the body bytes with literals recorded from the code before the change.
//! Headers that differ on every request (`date`, `server-timing`, `x-request-id`,
//! `content-length` is kept) are left out of the comparison; nothing CORS writes is.
//!
//! - positive: simple GET from an allowed origin; preflight; a response that already has
//!   `Vary`; a response that already exposes headers; credentials with configured exposed
//!   headers and max-age; wildcard; a route with its own `x-cors` object; Private Network Access;
//! - negative: disallowed origin (403, no CORS headers); a route with `x-cors: false`; credentials
//!   with a wildcard origin refused at start-up; no `Origin`; same origin; a malformed origin.

use brrtrouter::dispatcher::{Dispatcher, HandlerRequest, HandlerResponse};
use brrtrouter::middleware::{
    CorsMiddleware, CorsMiddlewareBuilder, MetricsMiddleware, Middleware, RouteCorsConfig,
    RouteCorsPolicy,
};
use brrtrouter::router::Router;
use brrtrouter::server::{AppService, HttpServer, ServerHandle};
use brrtrouter::spec::SecurityScheme;
use brrtrouter::{SecurityProvider, SecurityRequest};
use http::Method;
use std::collections::HashMap;
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

mod common;
use common::http::send_request;

/// Stands in for a handler (or a proxied backend) that set response headers itself: registered
/// before CORS, so its `after` runs first and CORS sees the headers already on the response.
struct HandlerSetHeaders(Vec<(&'static str, &'static str)>);

impl Middleware for HandlerSetHeaders {
    fn after(&self, _req: &HandlerRequest, res: &mut HandlerResponse, _latency: Duration) {
        for (name, value) in &self.0 {
            res.set_header(name, (*value).to_string());
        }
    }
}

struct ApiKey;
impl SecurityProvider for ApiKey {
    fn validate(&self, scheme: &SecurityScheme, _scopes: &[String], req: &SecurityRequest) -> bool {
        match scheme {
            SecurityScheme::ApiKey { name, location, .. } if location == "header" => req
                .get_header(&name.to_ascii_lowercase())
                .is_some_and(|v| v == "test123"),
            _ => false,
        }
    }
}

struct Fixture {
    handle: Option<ServerHandle>,
    addr: SocketAddr,
}

impl Fixture {
    fn new(cors: CorsMiddleware) -> Self {
        Self::with_handler_headers(cors, Vec::new())
    }

    fn with_handler_headers(
        cors: CorsMiddleware,
        handler_headers: Vec<(&'static str, &'static str)>,
    ) -> Self {
        // 2 MiB: the 256 KiB the other HTTP fixtures use is too small for a debug-build typed handler
        // on macOS (the request is never answered there).
        std::env::set_var("BRRTR_STACK_SIZE", "0x200000");
        let config = brrtrouter::runtime_config::RuntimeConfig::from_env();
        may::config().set_stack_size(config.stack_size);
        let (routes, schemes, _slug) = brrtrouter::load_spec_full("examples/openapi.yaml").unwrap();
        let router = Arc::new(arc_swap::ArcSwap::from_pointee(Router::new(routes.clone())));
        let mut dispatcher = Dispatcher::new();
        let metrics = Arc::new(MetricsMiddleware::new());
        dispatcher.add_middleware(Arc::clone(&metrics) as Arc<dyn Middleware>);
        if !handler_headers.is_empty() {
            dispatcher.add_middleware(Arc::new(HandlerSetHeaders(handler_headers)));
        }
        dispatcher.add_middleware(Arc::new(cors));
        unsafe {
            pet_store::registry::register_from_spec(&mut dispatcher, &routes);
        }
        let mut service = AppService::new(
            router,
            Arc::new(arc_swap::ArcSwap::from_pointee(dispatcher)),
            schemes,
            PathBuf::from("examples/openapi.yaml"),
            None,
            None,
        );
        service.set_metrics_middleware(metrics);
        for (name, scheme) in service.security_schemes.clone() {
            if matches!(scheme, SecurityScheme::ApiKey { .. }) {
                service.register_security_provider(&name, Arc::new(ApiKey));
            }
        }
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let handle = HttpServer(service).start(addr).unwrap();
        handle.wait_ready().unwrap();
        Self {
            handle: Some(handle),
            addr,
        }
    }

    /// One request; the response as it is compared: status line, the stable headers in wire
    /// order, a blank line, the body.
    fn wire(&self, method: &str, target: &str, headers: &[(&str, &str)]) -> String {
        let mut req = format!("{method} {target} HTTP/1.1\r\nHost: api.example.test\r\n");
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("Connection: close\r\n\r\n");
        stable(&send_request(&self.addr, &req))
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            h.stop();
        }
    }
}

/// Drops the headers whose value differs on every request and nothing else.
fn stable(response: &str) -> String {
    let (head, body) = response.split_once("\r\n\r\n").unwrap_or((response, ""));
    let mut out = String::new();
    for line in head.split("\r\n") {
        let name = line.split(':').next().unwrap_or("").to_ascii_lowercase();
        if matches!(name.as_str(), "date" | "server-timing" | "x-request-id") {
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.push('\n');
    out.push_str(body);
    out
}

const ALLOWED: &str = "https://app.example";
const KEY: (&str, &str) = ("X-API-Key", "test123");

fn cors_default() -> CorsMiddleware {
    CorsMiddlewareBuilder::new()
        .allowed_origins(&[ALLOWED])
        .build()
        .expect("cors")
}

#[test]
fn cors_wire_positive_p1_simple_get_from_allowed_origin() {
    let f = Fixture::new(cors_default());
    let got = f.wire("GET", "/pets/12345", &[("Origin", ALLOWED), KEY]);
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 108\n\
         access-control-allow-origin: https://app.example\n\
         access-control-allow-methods: GET, POST, PUT, DELETE, OPTIONS, QUERY\n\
         access-control-allow-headers: Content-Type, Authorization\n\
         access-control-expose-headers: server-timing\n\
         timing-allow-origin: https://app.example\n\
         vary: Origin\n\
         content-type: application/json\n\
         \n\
         {\"age\":3,\"breed\":\"Golden Retriever\",\"id\":12345,\"name\":\"Max\",\"tags\":[\"friendly\",\"trained\"],\"vaccinated\":true}"
    );
}

#[test]
fn cors_wire_positive_p2_preflight() {
    let f = Fixture::new(cors_default());
    let got = f.wire(
        "OPTIONS",
        "/pets",
        &[
            ("Origin", ALLOWED),
            ("Access-Control-Request-Method", "GET"),
            (
                "Access-Control-Request-Headers",
                "content-type, authorization",
            ),
            KEY,
        ],
    );
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 2\n\
         Content-Type: application/json\n\
         access-control-allow-origin: https://app.example\n\
         access-control-allow-methods: GET, POST, PUT, DELETE, OPTIONS, QUERY\n\
         access-control-allow-headers: Content-Type, Authorization\n\
         access-control-expose-headers: server-timing\n\
         timing-allow-origin: https://app.example\n\
         vary: Origin\n\
         \n\
         {}"
    );
}

#[test]
fn cors_wire_positive_p3_existing_vary_is_merged_once() {
    let f = Fixture::with_handler_headers(cors_default(), vec![("Vary", "Accept-Encoding")]);
    let got = f.wire("GET", "/pets/12345", &[("Origin", ALLOWED), KEY]);
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 108\n\
         access-control-allow-origin: https://app.example\n\
         access-control-allow-methods: GET, POST, PUT, DELETE, OPTIONS, QUERY\n\
         access-control-allow-headers: Content-Type, Authorization\n\
         access-control-expose-headers: server-timing\n\
         timing-allow-origin: https://app.example\n\
         vary: Accept-Encoding, Origin\n\
         content-type: application/json\n\
         \n\
         {\"age\":3,\"breed\":\"Golden Retriever\",\"id\":12345,\"name\":\"Max\",\"tags\":[\"friendly\",\"trained\"],\"vaccinated\":true}"
    );
    // Already varying on Origin (any case), with another token: nothing is added twice.
    let f = Fixture::with_handler_headers(cors_default(), vec![("vary", "origin, Accept")]);
    let got = f.wire("GET", "/pets/12345", &[("Origin", ALLOWED), KEY]);
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 108\n\
         access-control-allow-origin: https://app.example\n\
         access-control-allow-methods: GET, POST, PUT, DELETE, OPTIONS, QUERY\n\
         access-control-allow-headers: Content-Type, Authorization\n\
         access-control-expose-headers: server-timing\n\
         timing-allow-origin: https://app.example\n\
         vary: origin, Accept\n\
         content-type: application/json\n\
         \n\
         {\"age\":3,\"breed\":\"Golden Retriever\",\"id\":12345,\"name\":\"Max\",\"tags\":[\"friendly\",\"trained\"],\"vaccinated\":true}"
    );
}

#[test]
fn cors_wire_positive_p4_handler_exposed_headers_are_kept_and_merged() {
    let cors = CorsMiddlewareBuilder::new()
        .allowed_origins(&[ALLOWED])
        .expose_headers(&["X-Request-Id", "x-total-count"])
        .build()
        .expect("cors");
    let f = Fixture::with_handler_headers(
        cors,
        vec![("Access-Control-Expose-Headers", "X-Total-Count")],
    );
    let got = f.wire("GET", "/pets/12345", &[("Origin", ALLOWED), KEY]);
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 108\n\
         access-control-allow-origin: https://app.example\n\
         access-control-allow-methods: GET, POST, PUT, DELETE, OPTIONS, QUERY\n\
         access-control-allow-headers: Content-Type, Authorization\n\
         access-control-expose-headers: X-Total-Count, X-Request-Id, server-timing\n\
         timing-allow-origin: https://app.example\n\
         vary: Origin\n\
         content-type: application/json\n\
         \n\
         {\"age\":3,\"breed\":\"Golden Retriever\",\"id\":12345,\"name\":\"Max\",\"tags\":[\"friendly\",\"trained\"],\"vaccinated\":true}"
    );
}

#[test]
fn cors_wire_positive_credentials_exposed_headers_and_max_age() {
    let cors = || {
        CorsMiddlewareBuilder::new()
            .allowed_origins(&[ALLOWED, "https://other.example"])
            .allowed_methods(&[Method::GET, Method::POST, Method::OPTIONS])
            .allowed_headers(&["Content-Type", "X-API-Key"])
            .allow_credentials(true)
            .expose_headers(&["X-Total-Count", "ETag"])
            .max_age(600)
            .build()
            .expect("cors")
    };
    let f = Fixture::new(cors());
    let got = f.wire(
        "GET",
        "/pets/12345",
        &[("Origin", "https://other.example"), KEY],
    );
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 108\n\
         access-control-allow-origin: https://other.example\n\
         access-control-allow-methods: GET, POST, OPTIONS\n\
         access-control-allow-headers: Content-Type, X-API-Key\n\
         access-control-allow-credentials: true\n\
         access-control-expose-headers: X-Total-Count, ETag, server-timing\n\
         timing-allow-origin: https://other.example\n\
         vary: Origin\n\
         content-type: application/json\n\
         \n\
         {\"age\":3,\"breed\":\"Golden Retriever\",\"id\":12345,\"name\":\"Max\",\"tags\":[\"friendly\",\"trained\"],\"vaccinated\":true}"
    );
    let got = f.wire(
        "OPTIONS",
        "/pets",
        &[
            ("Origin", ALLOWED),
            ("Access-Control-Request-Method", "POST"),
            ("Access-Control-Request-Headers", "x-api-key"),
            KEY,
        ],
    );
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 2\n\
         Content-Type: application/json\n\
         access-control-max-age: 600\n\
         access-control-allow-origin: https://app.example\n\
         access-control-allow-methods: GET, POST, OPTIONS\n\
         access-control-allow-headers: Content-Type, X-API-Key\n\
         access-control-allow-credentials: true\n\
         access-control-expose-headers: X-Total-Count, ETag, server-timing\n\
         timing-allow-origin: https://app.example\n\
         vary: Origin\n\
         \n\
         {}"
    );
}

#[test]
fn cors_wire_positive_wildcard_origin_answers_star() {
    let f = Fixture::new(CorsMiddleware::permissive());
    let got = f.wire(
        "GET",
        "/pets/12345",
        &[("Origin", "https://anything.example"), KEY],
    );
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 108\n\
         access-control-allow-origin: *\n\
         access-control-allow-methods: GET, POST, PUT, DELETE, OPTIONS, QUERY\n\
         access-control-allow-headers: Content-Type, Authorization\n\
         access-control-expose-headers: server-timing\n\
         timing-allow-origin: *\n\
         vary: Origin\n\
         content-type: application/json\n\
         \n\
         {\"age\":3,\"breed\":\"Golden Retriever\",\"id\":12345,\"name\":\"Max\",\"tags\":[\"friendly\",\"trained\"],\"vaccinated\":true}"
    );
}

#[test]
fn cors_wire_positive_route_with_its_own_x_cors_object() {
    let global = cors_default();
    let mut route = RouteCorsConfig::default();
    route.allowed_headers = vec!["X-Custom".into()];
    route.allowed_methods = vec![Method::GET];
    route.allow_credentials = true;
    route.expose_headers = vec!["X-Pet-Version".into()];
    route.max_age = Some(30);
    let route = route.with_origins(&[ALLOWED]);
    let mut policies = HashMap::new();
    policies.insert("get_pet".to_string(), RouteCorsPolicy::Custom(route));
    let f = Fixture::new(CorsMiddleware::with_route_policies(global, policies));
    // The route with the object, then a route that inherits the global policy.
    let got = f.wire("GET", "/pets/12345", &[("Origin", ALLOWED), KEY]);
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 108\n\
         access-control-allow-origin: https://app.example\n\
         access-control-allow-methods: GET\n\
         access-control-allow-headers: X-Custom\n\
         access-control-allow-credentials: true\n\
         access-control-expose-headers: X-Pet-Version, server-timing\n\
         timing-allow-origin: https://app.example\n\
         vary: Origin\n\
         content-type: application/json\n\
         \n\
         {\"age\":3,\"breed\":\"Golden Retriever\",\"id\":12345,\"name\":\"Max\",\"tags\":[\"friendly\",\"trained\"],\"vaccinated\":true}"
    );
    let got = f.wire("GET", "/pets?limit=1", &[("Origin", ALLOWED), KEY]);
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 210\n\
         access-control-allow-origin: https://app.example\n\
         access-control-allow-methods: GET, POST, PUT, DELETE, OPTIONS, QUERY\n\
         access-control-allow-headers: Content-Type, Authorization\n\
         access-control-expose-headers: server-timing\n\
         timing-allow-origin: https://app.example\n\
         vary: Origin\n\
         content-type: application/json\n\
         \n\
         [{\"age\":3,\"breed\":\"Golden Retriever\",\"id\":12345,\"name\":\"Max\",\"tags\":[\"friendly\",\"trained\"],\"vaccinated\":true},{\"age\":2,\"breed\":\"Labrador\",\"id\":67890,\"name\":\"Bella\",\"tags\":[\"puppy\",\"playful\"],\"vaccinated\":true}]"
    );
}

#[test]
fn cors_wire_positive_private_network_access() {
    let cors = CorsMiddlewareBuilder::new()
        .allowed_origins(&[ALLOWED])
        .allow_private_network_access(true)
        .build()
        .expect("cors");
    let f = Fixture::with_handler_headers(cors, vec![("Vary", "Accept-Encoding")]);
    let got = f.wire("GET", "/pets/12345", &[("Origin", ALLOWED), KEY]);
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 108\n\
         access-control-allow-origin: https://app.example\n\
         access-control-allow-methods: GET, POST, PUT, DELETE, OPTIONS, QUERY\n\
         access-control-allow-headers: Content-Type, Authorization\n\
         access-control-expose-headers: server-timing\n\
         timing-allow-origin: https://app.example\n\
         access-control-allow-private-network: true\n\
         vary: Accept-Encoding, Origin, Access-Control-Request-Private-Network\n\
         content-type: application/json\n\
         \n\
         {\"age\":3,\"breed\":\"Golden Retriever\",\"id\":12345,\"name\":\"Max\",\"tags\":[\"friendly\",\"trained\"],\"vaccinated\":true}"
    );
}

#[test]
fn cors_wire_negative_n1_disallowed_origin_is_403_without_cors_headers() {
    let f = Fixture::new(cors_default());
    let got = f.wire(
        "GET",
        "/pets/12345",
        &[("Origin", "https://evil.example"), KEY],
    );
    assert_eq!(
        got,
        "HTTP/1.1 403 Forbidden\n\
         Server: M\n\
         Content-Length: 221\n\
         content-type: application/problem+json\n\
         \n\
         {\"detail\":\"Origin not allowed by CORS policy\",\"error\":\"Origin not allowed by CORS policy\",\"message\":\"Origin not allowed by CORS policy\",\"status\":403,\"title\":\"Forbidden\",\"type\":\"https://microscaler.dev/problems/forbidden\"}"
    );
    assert!(
        !got.to_ascii_lowercase().contains("access-control-"),
        "{got}"
    );
    // Case matters: an origin is compared as sent.
    let got = f.wire(
        "GET",
        "/pets/12345",
        &[("Origin", "https://APP.example"), KEY],
    );
    assert_eq!(
        got,
        "HTTP/1.1 403 Forbidden\n\
         Server: M\n\
         Content-Length: 221\n\
         content-type: application/problem+json\n\
         \n\
         {\"detail\":\"Origin not allowed by CORS policy\",\"error\":\"Origin not allowed by CORS policy\",\"message\":\"Origin not allowed by CORS policy\",\"status\":403,\"title\":\"Forbidden\",\"type\":\"https://microscaler.dev/problems/forbidden\"}"
    );
    let got = f.wire(
        "OPTIONS",
        "/pets",
        &[
            ("Origin", "https://evil.example"),
            ("Access-Control-Request-Method", "GET"),
            KEY,
        ],
    );
    assert_eq!(
        got,
        "HTTP/1.1 403 Forbidden\n\
         Server: M\n\
         Content-Length: 221\n\
         content-type: application/problem+json\n\
         \n\
         {\"detail\":\"Origin not allowed by CORS policy\",\"error\":\"Origin not allowed by CORS policy\",\"message\":\"Origin not allowed by CORS policy\",\"status\":403,\"title\":\"Forbidden\",\"type\":\"https://microscaler.dev/problems/forbidden\"}"
    );
}

#[test]
fn cors_wire_negative_n2_route_with_x_cors_false_gets_no_cors_headers() {
    let mut policies = HashMap::new();
    policies.insert("get_pet".to_string(), RouteCorsPolicy::Disabled);
    let f = Fixture::new(CorsMiddleware::with_route_policies(
        cors_default(),
        policies,
    ));
    let got = f.wire("GET", "/pets/12345", &[("Origin", ALLOWED), KEY]);
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 108\n\
         content-type: application/json\n\
         \n\
         {\"age\":3,\"breed\":\"Golden Retriever\",\"id\":12345,\"name\":\"Max\",\"tags\":[\"friendly\",\"trained\"],\"vaccinated\":true}"
    );
    let lower = got.to_ascii_lowercase();
    assert!(
        !lower.contains("access-control-") && !lower.contains("vary"),
        "{got}"
    );
    // Even an origin the global policy refuses is not answered 403 there: CORS is off.
    let got = f.wire(
        "GET",
        "/pets/12345",
        &[("Origin", "https://evil.example"), KEY],
    );
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 108\n\
         content-type: application/json\n\
         \n\
         {\"age\":3,\"breed\":\"Golden Retriever\",\"id\":12345,\"name\":\"Max\",\"tags\":[\"friendly\",\"trained\"],\"vaccinated\":true}"
    );
}

#[test]
fn cors_wire_negative_n3_credentials_with_wildcard_origin_refused_at_start_up() {
    let built = CorsMiddlewareBuilder::new()
        .allowed_origins(&["*"])
        .allow_credentials(true)
        .build();
    assert!(
        built.is_err(),
        "builder accepted credentials with a wildcard"
    );
    let panicked = std::panic::catch_unwind(|| {
        CorsMiddleware::new(
            vec!["*".into()],
            vec!["Content-Type".into()],
            vec![Method::GET],
            true,
            vec![],
            None,
        )
    });
    assert!(panicked.is_err(), "CorsMiddleware::new accepted it");
    let panicked = std::panic::catch_unwind(|| {
        let mut route = RouteCorsConfig::default();
        route.allow_credentials = true;
        route.with_origins(&["*"])
    });
    assert!(panicked.is_err(), "a route's x-cors accepted it");
}

#[test]
fn cors_wire_negative_no_origin_and_same_origin_get_no_cors_headers() {
    let f = Fixture::new(cors_default());
    let got = f.wire("GET", "/pets/12345", &[KEY]);
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 108\n\
         content-type: application/json\n\
         \n\
         {\"age\":3,\"breed\":\"Golden Retriever\",\"id\":12345,\"name\":\"Max\",\"tags\":[\"friendly\",\"trained\"],\"vaccinated\":true}"
    );
    // Same origin (the Origin's host is the request's Host, default https port) but not on the
    // allow-list: the origin check comes first, so this is 403 like any other refused origin.
    let got = f.wire(
        "GET",
        "/pets/12345",
        &[("Origin", "https://api.example.test"), KEY],
    );
    assert_eq!(
        got,
        "HTTP/1.1 403 Forbidden\n\
         Server: M\n\
         Content-Length: 221\n\
         content-type: application/problem+json\n\
         \n\
         {\"detail\":\"Origin not allowed by CORS policy\",\"error\":\"Origin not allowed by CORS policy\",\"message\":\"Origin not allowed by CORS policy\",\"status\":403,\"title\":\"Forbidden\",\"type\":\"https://microscaler.dev/problems/forbidden\"}"
    );
    // With a policy that allows the origin, a same-origin request gets no CORS headers at all.
    let f = Fixture::new(CorsMiddleware::permissive());
    let got = f.wire(
        "GET",
        "/pets/12345",
        &[("Origin", "https://api.example.test"), KEY],
    );
    assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 108\n\
         content-type: application/json\n\
         \n\
         {\"age\":3,\"breed\":\"Golden Retriever\",\"id\":12345,\"name\":\"Max\",\"tags\":[\"friendly\",\"trained\"],\"vaccinated\":true}"
    );
    let lower = got.to_ascii_lowercase();
    assert!(
        !lower.contains("access-control-") && !lower.contains("vary"),
        "{got}"
    );
}

#[test]
fn cors_wire_negative_malformed_origin_is_not_same_origin() {
    // Not `scheme://authority`: never the same origin, so the origin policy decides. With a
    // wildcard policy the headers are written; with an exact list it is 403.
    let f = Fixture::new(CorsMiddleware::permissive());
    for origin in [
        "api.example.test",
        "https://api.example.test://x",
        "ftp://api.example.test",
    ] {
        let got = f.wire("GET", "/pets/12345", &[("Origin", origin), KEY]);
        assert_eq!(
        got,
        "HTTP/1.1 200 Ok\n\
         Server: M\n\
         Content-Length: 108\n\
         access-control-allow-origin: *\n\
         access-control-allow-methods: GET, POST, PUT, DELETE, OPTIONS, QUERY\n\
         access-control-allow-headers: Content-Type, Authorization\n\
         access-control-expose-headers: server-timing\n\
         timing-allow-origin: *\n\
         vary: Origin\n\
         content-type: application/json\n\
         \n\
         {\"age\":3,\"breed\":\"Golden Retriever\",\"id\":12345,\"name\":\"Max\",\"tags\":[\"friendly\",\"trained\"],\"vaccinated\":true}", "{origin}"
    );
    }
    let f = Fixture::new(cors_default());
    let got = f.wire(
        "GET",
        "/pets/12345",
        &[("Origin", "https://api.example.test://x"), KEY],
    );
    assert_eq!(
        got,
        "HTTP/1.1 403 Forbidden\n\
         Server: M\n\
         Content-Length: 221\n\
         content-type: application/problem+json\n\
         \n\
         {\"detail\":\"Origin not allowed by CORS policy\",\"error\":\"Origin not allowed by CORS policy\",\"message\":\"Origin not allowed by CORS policy\",\"status\":403,\"title\":\"Forbidden\",\"type\":\"https://microscaler.dev/problems/forbidden\"}"
    );
}
