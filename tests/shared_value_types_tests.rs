#![allow(clippy::unwrap_used, clippy::expect_used, unsafe_code)]

//! Story 17.4.2: header, cookie and parameter values, a request's `path`, `handler_name` and
//! `raw_query`, and a typed request's parameters, are shared values (`SharedStr`, `Params`)
//! instead of a `String` or a map each.
//!
//! What must stay true (the wire and what a handler reads) is pinned by the tests that existed
//! before and pass unchanged: `parse_wire_pin_tests`, `cors_wire_pin_tests`,
//! `after_hook_request_pin_tests`, and `request_builder_tests` (consumer-style code written
//! against the 17.4.1 surface). These tests cover what is new:
//!
//! - positive: the entry of a header or parameter vector is no bigger than before; what the
//!   dispatcher fills from the route (path pattern, handler name) and what the typed layer
//!   hands on (its `Params`) is the route's or the request's own buffer, not a copy; cookie
//!   values are ranges of the `cookie` header; a CORS policy's values are one buffer for every
//!   response; a header can be set from a `&str`, a `String`, a `SharedStr` or formatted text;
//! - negative: a value copied out with `to_string()` does not hold its request's buffer; a
//!   cookie without `=` or with an empty value is the empty value; a repeated query name in a
//!   typed request keeps every value and answers `get` with the last.
//!
//! In-process: a `Dispatcher` with handler coroutines on the `may` runtime; no sockets, no I/O.

use brrtrouter::dispatcher::{Dispatcher, HandlerRequest, HandlerResponse, HeaderVec};
use brrtrouter::ids::RequestId;
use brrtrouter::middleware::{CorsMiddlewareBuilder, Middleware};
use brrtrouter::router::{ParamVec, RouteMatch};
use brrtrouter::server::request::parse_cookies;
use brrtrouter::spec::RouteMeta;
use brrtrouter::typed::{Params, TypedHandlerFor, TypedHandlerRequest};
use brrtrouter::SharedStr;
use http::Method;
use serde_json::json;
use smallvec::SmallVec;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn route_meta(handler: &str, path: &str) -> RouteMeta {
    RouteMeta {
        x_service: None,
        x_brrtrouter_downstream_path: None,
        x_brrtrouter_impl: None,
        validate_proxied_response: false,
        method: Method::GET,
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

#[test]
fn shared_values_positive_p1_entries_are_no_bigger_than_the_strings_they_replace() {
    use std::mem::size_of;
    // On every target: a buffer (pointer and length) and two 32-bit offsets, and nothing for
    // the `Option`.
    assert_eq!(size_of::<SharedStr>(), size_of::<Arc<str>>() + 8);
    assert_eq!(size_of::<Option<SharedStr>>(), size_of::<SharedStr>());
    // On a 64-bit target that is the size of the `String` it replaces, so the vectors, and
    // the request that holds four of them, did not grow. (With 32-bit pointers a `String` is
    // 12 bytes and a `SharedStr` 16.)
    #[cfg(target_pointer_width = "64")]
    {
        assert_eq!(size_of::<SharedStr>(), size_of::<String>());
        assert_eq!(size_of::<(Arc<str>, SharedStr)>(), 40);
        assert_eq!(
            size_of::<(Arc<str>, SharedStr)>(),
            size_of::<(Arc<str>, String)>()
        );
        assert_eq!(
            size_of::<HeaderVec>(),
            size_of::<SmallVec<[(Arc<str>, String); 16]>>()
        );
        assert_eq!(
            size_of::<ParamVec>(),
            size_of::<SmallVec<[(Arc<str>, String); 8]>>()
        );
        assert_eq!(size_of::<Option<SharedStr>>(), size_of::<Option<String>>());
    }
}

#[test]
fn shared_values_positive_p2_path_and_handler_name_are_the_routes_own_buffers() {
    may::config().set_workers(2);
    let seen: Arc<Mutex<Option<HandlerRequest>>> = Arc::new(Mutex::new(None));
    let seen_in_handler = Arc::clone(&seen);
    let mut dispatcher = Dispatcher::new();
    // SAFETY: `register_handler` spawns the handler's coroutine, which needs the `may` runtime
    // configured first: `may::config()` above does that. Its other requirement is one reply for
    // every request: the handler ends in `req.reply(..)` on its only path, and the lock it takes
    // is released before that.
    unsafe {
        dispatcher.register_handler("get_item", move |req: HandlerRequest| {
            *seen_in_handler.lock().unwrap() = Some(req.without_payload());
            req.reply(HandlerResponse::json(200, json!({"ok": true})));
        });
    }
    let route = Arc::new(route_meta("get_item", "/items/{id}"));
    let mut path_params = ParamVec::new();
    path_params.push((Arc::from("id"), "42".into()));
    let res = dispatcher
        .dispatch_with_id(
            RouteMatch {
                route: Arc::clone(&route),
                path_params,
                handler_name: SharedStr::from(&route.handler_name),
                query_params: ParamVec::new(),
            },
            None,
            HeaderVec::new(),
            HeaderVec::new(),
            RequestId::new(),
            None,
            Some("verbose=1".into()),
        )
        .expect("response");
    assert_eq!(res.status, 200);

    let req = seen.lock().unwrap().take().expect("the handler ran");
    assert_eq!(req.path, "/items/{id}");
    assert_eq!(req.handler_name, "get_item");
    assert_eq!(req.raw_query.as_deref(), Some("verbose=1"));
    // Not copies: the route's own `Arc<str>`s.
    assert!(req
        .path
        .shares_buffer_with(&SharedStr::from(&route.path_pattern)));
    assert!(req
        .handler_name
        .shares_buffer_with(&SharedStr::from(&route.handler_name)));
}

#[derive(Debug)]
struct ItemRequest {
    id: u64,
}

impl TryFrom<HandlerRequest> for ItemRequest {
    type Error = anyhow::Error;
    fn try_from(req: HandlerRequest) -> Result<Self, Self::Error> {
        let id = req
            .get_path_param("id")
            .ok_or_else(|| anyhow::anyhow!("missing id"))?
            .parse()?;
        Ok(Self { id })
    }
}

#[test]
fn shared_values_positive_p3_typed_request_params_are_the_requests_own_values() {
    let (req, _replies) = HandlerRequest::builder(Method::GET, "/items/{id}")
        .handler_name("get_item")
        .path_param("id", "42")
        .query_param("tag", "a")
        .query_param("limit", "10")
        .query_param("tag", "b")
        .build_with_reply();
    let id_value = req.path_params[0].1.clone();
    let path = req.path.clone();
    let handler_name = req.handler_name.clone();

    let typed = TypedHandlerRequest::<ItemRequest>::from_handler(req).expect("converts");

    assert_eq!(typed.data.id, 42);
    // What a handler written against the map still does.
    if let Some(v) = typed.path_params.get("id") {
        assert_eq!(v.parse::<u64>().unwrap(), 42);
    } else {
        panic!("id is there");
    }
    assert!(typed.path_params.contains_key("id"));
    assert_eq!(typed.path_params.len(), 1);
    // The request's own buffers, shared.
    assert!(typed
        .path_params
        .get("id")
        .unwrap()
        .shares_buffer_with(&id_value));
    assert!(typed.path.shares_buffer_with(&path));
    assert!(typed.handler_name.shares_buffer_with(&handler_name));
    // A repeated query name: every value is kept, `get` answers with the last (as the map did).
    assert_eq!(typed.query_params.len(), 3);
    assert_eq!(
        typed.query_params.get("tag").map(SharedStr::as_str),
        Some("b")
    );
    assert_eq!(
        typed
            .query_params
            .get_all("tag")
            .map(SharedStr::as_str)
            .collect::<Vec<_>>(),
        ["a", "b"]
    );
}

#[test]
fn shared_values_positive_p4_typed_request_built_without_a_literal() {
    // What a consumer's test does instead of a `TypedHandlerRequest { .. }` literal.
    let req = TypedHandlerRequest::new(
        Method::GET,
        "/items/{id}",
        "get_item",
        ItemRequest { id: 7 },
    )
    .with_path_params([("id", "7")])
    .with_query_params(HashMap::from([("q".to_string(), "x".to_string())]))
    .with_jwt_claims(json!({"sub": "u1"}));
    assert_eq!(req.method, Method::GET);
    assert_eq!(req.path, "/items/{id}");
    assert_eq!(req.handler_name, "get_item");
    assert_eq!(req.path_params, Params::from([("id", "7")]));
    assert_eq!(req.query_params.get("q").map(SharedStr::as_str), Some("x"));
    assert_eq!(req.jwt_claims, Some(json!({"sub": "u1"})));
    assert_eq!(req.data.id, 7);
    // A path made with `format!` and a name held as a `String` go in the same way.
    let owned = TypedHandlerRequest::new(
        Method::GET,
        format!("/items/{}", 7),
        String::from("get_item"),
        (),
    );
    assert_eq!(owned.path, "/items/7");
    assert!(owned.path_params.is_empty() && owned.query_params.is_empty());
}

#[test]
fn shared_values_positive_p5_cookie_values_are_ranges_of_the_cookie_header() {
    let mut headers = HeaderVec::new();
    headers.push((Arc::from("accept"), "*/*".into()));
    headers.push((
        Arc::from("cookie"),
        "theme=dark; locale = en-GB ;sid=a=b".into(),
    ));
    let cookie_header = headers[1].1.clone();

    let cookies = parse_cookies(&headers);

    let pairs: Vec<(&str, &str)> = cookies.iter().map(|(k, v)| (&**k, v.as_str())).collect();
    assert_eq!(
        pairs,
        [("theme", "dark"), ("locale", "en-GB"), ("sid", "a=b")]
    );
    for (name, value) in &cookies {
        assert!(
            value.shares_buffer_with(&cookie_header),
            "{name} was copied out of the header"
        );
    }
}

#[test]
fn shared_values_positive_p6_cors_policy_values_are_one_buffer_for_every_response() {
    let cors = CorsMiddlewareBuilder::new()
        .allowed_origins(&["https://app.example"])
        .allowed_methods(&[Method::GET, Method::POST])
        .allowed_headers(&["Content-Type", "Authorization"])
        .build()
        .expect("valid CORS configuration");
    let respond = || {
        let (req, _replies) = HandlerRequest::builder(Method::GET, "/items/{id}")
            .handler_name("get_item")
            .header("origin", "https://app.example")
            .header("host", "api.example")
            .build_with_reply();
        let mut res = HandlerResponse::json(200, json!({}));
        cors.after(&req, &mut res, Duration::from_millis(1));
        res
    };
    let (first, second) = (respond(), respond());
    assert_eq!(
        first.get_header("access-control-allow-methods"),
        Some("GET, POST")
    );
    assert_eq!(
        first.get_header("access-control-allow-headers"),
        Some("Content-Type, Authorization")
    );
    assert_eq!(first.get_header("vary"), Some("Origin"));
    let value = |res: &HandlerResponse, name: &str| -> SharedStr {
        res.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| panic!("{name} is set"))
    };
    for name in [
        "access-control-allow-methods",
        "access-control-allow-headers",
        "vary",
    ] {
        assert!(
            value(&first, name).shares_buffer_with(&value(&second, name)),
            "{name} was copied for each response"
        );
    }
    // The origin depends on the request: each response has its own.
    assert_eq!(
        first.get_header("access-control-allow-origin"),
        Some("https://app.example")
    );
}

#[test]
fn shared_values_positive_p7_a_header_is_set_from_any_text() {
    let mut res = HandlerResponse::json(200, json!({}));
    res.set_header("cache-control", "no-store");
    res.set_header("x-owned", String::from("owned"));
    res.set_header("retry-after", SharedStr::from_fmt(format_args!("{}", 30)));
    let shared = SharedStr::from("shared");
    res.set_header("x-shared", shared.clone());
    let borrowed = String::from("borrowed");
    let res = res.with_header("x-borrowed", &borrowed);

    assert_eq!(res.get_header("cache-control"), Some("no-store"));
    assert_eq!(res.get_header("x-owned"), Some("owned"));
    assert_eq!(res.get_header("retry-after"), Some("30"));
    assert_eq!(res.get_header("x-borrowed"), Some("borrowed"));
    let stored = &res
        .headers
        .iter()
        .find(|(k, _)| &**k == "x-shared")
        .unwrap()
        .1;
    assert!(
        stored.shares_buffer_with(&shared),
        "a SharedStr is stored as it is"
    );
    // Replacing a header keeps one entry, whatever the case of the name.
    let res = res.with_header("Cache-Control", "max-age=60");
    assert_eq!(res.get_header("cache-control"), Some("max-age=60"));
    assert_eq!(
        res.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("cache-control"))
            .count(),
        1
    );
}

#[test]
fn shared_values_negative_n1_a_value_kept_as_a_string_does_not_hold_the_request() {
    let (req, _replies) = HandlerRequest::builder(Method::GET, "/items/{id}")
        .header("cookie", "sid=abc123")
        .build_with_reply();
    let cookies = parse_cookies(&req.headers);
    let in_request = cookies[0].1.clone();
    assert!(in_request.shares_buffer_with(&req.headers[0].1));
    // What a cache or a session store keeps: its own text, not a range of the request's header.
    let kept: String = in_request.to_string();
    assert_eq!(kept, "abc123");
    let kept_shared = SharedStr::from(kept.as_str());
    assert!(!kept_shared.shares_buffer_with(&req.headers[0].1));
    assert_eq!(kept_shared, in_request);
}

#[test]
fn shared_values_negative_n2_cookies_without_a_value() {
    let mut headers = HeaderVec::new();
    headers.push((Arc::from("cookie"), "flag; empty=; =v; ;".into()));
    let cookies = parse_cookies(&headers);
    let pairs: Vec<(&str, &str)> = cookies.iter().map(|(k, v)| (&**k, v.as_str())).collect();
    assert_eq!(
        pairs,
        [("flag", ""), ("empty", ""), ("", "v"), ("", ""), ("", "")]
    );
    // No `cookie` header: no cookies, and nothing allocated.
    let mut none = HeaderVec::new();
    none.push((Arc::from("accept"), "*/*".into()));
    assert!(parse_cookies(&none).is_empty());
}

#[test]
fn shared_values_negative_n3_typed_conversion_failure_reports_the_error() {
    let (req, _replies) = HandlerRequest::builder(Method::GET, "/items/{id}")
        .path_param("id", "not-a-number")
        .build_with_reply();
    let err = TypedHandlerRequest::<ItemRequest>::from_handler(req).expect_err("id is not a u64");
    assert!(err.to_string().contains("invalid digit"), "{err}");
    let (missing, _replies) =
        HandlerRequest::builder(Method::GET, "/items/{id}").build_with_reply();
    let err = TypedHandlerRequest::<ItemRequest>::from_handler(missing).expect_err("no id");
    assert_eq!(err.to_string(), "missing id");
}
