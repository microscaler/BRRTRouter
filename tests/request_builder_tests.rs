#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

//! Story 17.4.1: the ways to build a request, a response's headers and a security view without
//! naming the types that hold header and parameter values (`HandlerRequest::builder`,
//! `HandlerResponse::with_header`, `SecurityRequest::new`). Code written against these keeps
//! compiling when story 17.4.2 changes those types; the tests read values only as `&str`.

use brrtrouter::dispatcher::{HandlerRequest, HandlerResponse, HeaderVec};
use brrtrouter::ids::RequestId;
use brrtrouter::middleware::Middleware;
use brrtrouter::router::ParamVec;
use brrtrouter::spec::SecurityScheme;
use brrtrouter::{SecurityProvider, SecurityRequest};
use http::Method;
use serde_json::json;
use std::time::Duration;

#[test]
fn request_builder_positive_every_part_reaches_the_request() {
    let id = RequestId::new();
    let (req, replies) = HandlerRequest::builder(Method::PUT, "/pets/{id}")
        .request_id(id)
        .handler_name("update_pet")
        .path_param("id", "42")
        .query_param("tag", "a")
        .query_param("tag", String::from("b"))
        .raw_query("tag=a&tag=b")
        .header("X-Tenant-Id", "t_01")
        .header("accept", String::from("application/json"))
        .cookie("session", "abc")
        .body(json!({"name": "Rex"}))
        .jwt_claims(json!({"sub": "u1"}))
        .build_with_reply();

    assert_eq!(req.request_id, id);
    assert_eq!(req.method, Method::PUT);
    assert_eq!(&*req.path, "/pets/{id}");
    assert_eq!(&*req.handler_name, "update_pet");
    assert_eq!(req.get_path_param("id"), Some("42"));
    // the last of a repeated name, as for a parsed request; both are in the list
    assert_eq!(req.get_query_param("tag"), Some("b"));
    assert_eq!(req.query_params.len(), 2);
    assert_eq!(req.raw_query.as_deref(), Some("tag=a&tag=b"));
    // names are stored lower-case, as the server stores them, and found whatever the case
    assert_eq!(req.get_header("x-tenant-id"), Some("t_01"));
    assert_eq!(req.get_header("X-TENANT-ID"), Some("t_01"));
    assert_eq!(&*req.headers[0].0, "x-tenant-id");
    assert_eq!(req.get_header("Accept"), Some("application/json"));
    assert_eq!(req.get_cookie("session"), Some("abc"));
    assert_eq!(req.body, Some(json!({"name": "Rex"})));
    assert_eq!(req.jwt_claims, Some(json!({"sub": "u1"})));
    assert!(req.queue_guard.is_none());

    req.reply(HandlerResponse::json(204, json!(null)));
    assert_eq!(replies.recv().unwrap().status, 204);
}

#[test]
fn request_builder_positive_defaults_and_fresh_ids() {
    let a = HandlerRequest::builder(Method::GET, "/health").build();
    let b = HandlerRequest::builder(Method::GET, "/health").build();
    assert_ne!(a.request_id, b.request_id, "each build gets its own id");
    assert_eq!(&*a.handler_name, "");
    assert!(a.headers.is_empty() && a.cookies.is_empty());
    assert!(a.path_params.is_empty() && a.query_params.is_empty());
    assert_eq!(a.raw_query.as_deref(), None);
    assert_eq!((a.body.clone(), a.jwt_claims.clone()), (None, None));
    assert_eq!(a.get_header("anything"), None);
}

#[test]
fn request_builder_negative_reply_without_a_receiver_is_dropped_quietly() {
    let req = HandlerRequest::builder(Method::GET, "/health").build();
    // `build()` keeps no receiver: a handler that replies must not panic.
    req.reply(HandlerResponse::json(200, json!({"ok": true})));
}

/// A consumer's middleware, driven directly with a built request.
struct TenantGate;
impl Middleware for TenantGate {
    fn before(&self, req: &HandlerRequest) -> Option<HandlerResponse> {
        match req.get_header("x-tenant-id") {
            Some(_) => None,
            None => Some(HandlerResponse::error(400, "tenant required")),
        }
    }
    fn after(&self, req: &HandlerRequest, res: &mut HandlerResponse, _latency: Duration) {
        if let Some(t) = req.get_header("x-tenant-id") {
            res.set_header("X-Tenant-Id", t.to_owned());
        }
    }
}

#[test]
fn request_builder_positive_drives_a_middleware() {
    let with = HandlerRequest::builder(Method::GET, "/pets")
        .header("X-Tenant-Id", "t_01")
        .build();
    let without = HandlerRequest::builder(Method::GET, "/pets").build();
    assert!(TenantGate.before(&with).is_none());
    assert_eq!(TenantGate.before(&without).map(|r| r.status), Some(400));
    let mut res = HandlerResponse::json(200, json!([]));
    TenantGate.after(&with, &mut res, Duration::ZERO);
    assert_eq!(res.get_header("x-tenant-id"), Some("t_01"));
}

#[test]
fn response_with_header_positive_adds_and_replaces() {
    let res = HandlerResponse::json(302, json!({}))
        .with_header("Location", "https://idp.example/login")
        .with_header("Retry-After", 30.to_string())
        .with_header("Cache-Control", "no-store");
    assert_eq!(res.status, 302);
    assert_eq!(res.headers.len(), 3);
    assert_eq!(
        res.get_header("location"),
        Some("https://idp.example/login")
    );
    assert_eq!(res.get_header("retry-after"), Some("30"));
    // the same name again, in another case, replaces the value
    let res = res.with_header("cache-control", "private");
    assert_eq!(res.headers.len(), 3);
    assert_eq!(res.get_header("Cache-Control"), Some("private"));
    // and matches what set_header does
    let mut by_set = HandlerResponse::json(302, json!({}));
    by_set.set_header("Location", "https://idp.example/login".to_string());
    assert_eq!(by_set.get_header("location"), res.get_header("location"));
}

#[test]
fn response_with_header_negative_absent_header_is_none() {
    let res = HandlerResponse::error(404, "nope").with_header("X-A", "1");
    assert_eq!(res.get_header("x-b"), None);
    assert_eq!(res.get_header("x-a"), Some("1"));
}

/// A consumer's provider, run against a view built with `SecurityRequest::new`.
struct StaticKey;
impl SecurityProvider for StaticKey {
    fn validate(&self, scheme: &SecurityScheme, _scopes: &[String], req: &SecurityRequest) -> bool {
        match scheme {
            SecurityScheme::ApiKey { name, location, .. } => match location.as_str() {
                "header" => req.get_header(name) == Some("k"),
                "query" => req.get_query(name) == Some("k"),
                "cookie" => req.get_cookie(name) == Some("k"),
                _ => false,
            },
            _ => false,
        }
    }
}

fn api_key(location: &str) -> SecurityScheme {
    serde_json::from_value(json!({"type": "apiKey", "name": "X-API-Key", "in": location}))
        .expect("scheme")
}

#[test]
fn security_request_new_positive_reads_headers_query_and_cookies() {
    let built = HandlerRequest::builder(Method::GET, "/pets")
        .header("X-API-Key", "k")
        .query_param("X-API-Key", "k")
        .cookie("X-API-Key", "k")
        .build();
    let view = SecurityRequest::new(&built.headers, &built.query_params, &built.cookies);
    assert_eq!(view.get_header("x-api-key"), Some("k"));
    assert_eq!(view.get_query("X-API-Key"), Some("k"));
    assert_eq!(view.get_cookie("X-API-Key"), Some("k"));
    for location in ["header", "query", "cookie"] {
        assert!(
            StaticKey.validate(&api_key(location), &[], &view),
            "{location}"
        );
    }
}

#[test]
fn security_request_new_negative_empty_view_is_refused() {
    let (headers, query, cookies) = (HeaderVec::new(), ParamVec::new(), HeaderVec::new());
    let view = SecurityRequest::new(&headers, &query, &cookies);
    assert_eq!(view.get_header("x-api-key"), None);
    for location in ["header", "query", "cookie"] {
        assert!(
            !StaticKey.validate(&api_key(location), &[], &view),
            "{location}"
        );
    }
}
