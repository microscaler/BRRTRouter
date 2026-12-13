#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, unsafe_code)]
// The tests wait on their own OS thread, never on a `may` worker.
#![allow(clippy::disallowed_methods)]

//! Story 17.4.1: what a handler is given for a request's headers, cookies, query and path
//! parameters, pinned over a real connection before story 17.4 changes how those values are held
//! (ranges of one buffer per request instead of a `String` each).
//!
//! One service with one route whose handler answers with everything it was given. Each test sends
//! raw bytes and compares the whole of what the handler saw:
//!
//! - positive: ten headers and a `Cookie` header with two cookies (P1); a percent-encoded path
//!   and query, decoded for the handler while the raw query keeps its octets for the proxy (P2);
//!   17 headers and 9 query parameters, more than are held inline, still complete and in order,
//!   and counted in `brrtrouter_request_vec_spill_total` (P3); odd but legal cookie pairs (P4);
//!   nine path parameters, counted for the request and for a CORS preflight of it (P5);
//! - negative: a header line without a colon (N1) and a request-target over the limit (N2) are
//!   refused as before and never reach the handler; a header value that is not UTF-8 is
//!   answered without a panic, with the value the handler saw before (N3).

use brrtrouter::dispatcher::{Dispatcher, HandlerRequest, HandlerResponse};
use brrtrouter::router::Router;
use brrtrouter::server::request::{request_vec_spill_total, RequestVec};
use brrtrouter::server::{AppService, HttpServer, ServerHandle};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

mod common;

const SPEC: &str = r#"
openapi: 3.1.0
info: { title: parse pin, version: "1" }
paths:
  /seen/{id}:
    get:
      operationId: seen
      parameters:
        - { name: id, in: path, required: true, schema: { type: string } }
      responses:
        "200":
          description: what the handler was given
          content:
            application/json:
              schema: { type: object }
  /nine/{a}/{b}/{c}/{d}/{e}/{f}/{g}/{h}/{i}:
    get:
      operationId: nine
      parameters:
        - { name: a, in: path, required: true, schema: { type: string } }
        - { name: b, in: path, required: true, schema: { type: string } }
        - { name: c, in: path, required: true, schema: { type: string } }
        - { name: d, in: path, required: true, schema: { type: string } }
        - { name: e, in: path, required: true, schema: { type: string } }
        - { name: f, in: path, required: true, schema: { type: string } }
        - { name: g, in: path, required: true, schema: { type: string } }
        - { name: h, in: path, required: true, schema: { type: string } }
        - { name: i, in: path, required: true, schema: { type: string } }
      responses:
        "200":
          description: what the handler was given
          content:
            application/json:
              schema: { type: object }
"#;

fn pairs<'a, K: AsRef<str> + 'a, V: AsRef<str> + 'a>(
    v: impl IntoIterator<Item = &'a (K, V)>,
) -> Vec<Value> {
    v.into_iter()
        .map(|(k, v)| json!([k.as_ref(), v.as_ref()]))
        .collect()
}

/// The handler: everything a handler can read of the request head, by field and by accessor.
fn seen(req: HandlerRequest) {
    let body = json!({
        "handler": req.handler_name.as_str(),
        "path": req.path.as_str(),
        "path_params": pairs(&req.path_params),
        "query": pairs(&req.query_params),
        "raw_query": req.raw_query.as_deref(),
        "headers": pairs(&req.headers),
        "cookies": pairs(&req.cookies),
        "by_accessor": {
            "id": req.get_path_param("id"),
            "country": req.get_query_param("country"),
            "x-tenant-id": req.get_header("X-Tenant-Id"),
            "pw_locale": req.get_cookie("pw_locale"),
        },
    });
    req.reply(HandlerResponse::json(200, body));
}

struct Fixture {
    handle: Option<ServerHandle>,
    addr: SocketAddr,
}

impl Fixture {
    fn new() -> Self {
        common::runtime::init();
        let spec_path = common::temp_files::create_temp_yaml(SPEC);
        let (routes, schemes, _slug) =
            brrtrouter::load_spec_full(spec_path.to_str().unwrap()).unwrap();
        let router = Arc::new(arc_swap::ArcSwap::from_pointee(Router::new(routes)));
        let mut dispatcher = Dispatcher::new();
        // SAFETY: `register_handler` spawns the handler's coroutine, which needs the `may`
        // runtime configured first: `common::runtime::init()` above does that. Its other
        // requirement is one reply for every request: `seen` ends in `req.reply(..)` on its only
        // path and holds nothing across it.
        unsafe {
            dispatcher.register_handler("seen", seen);
            dispatcher.register_handler("nine", seen);
        }
        let service = AppService::new(
            router,
            Arc::new(arc_swap::ArcSwap::from_pointee(dispatcher)),
            schemes,
            spec_path,
            None,
            None,
        );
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

    /// Sends `request` as it is and returns the status and the body.
    fn send(&self, request: &[u8]) -> (u16, String) {
        let mut stream = TcpStream::connect(self.addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream.write_all(request).unwrap();
        let mut raw = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match stream.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => raw.extend_from_slice(&buf[..n]),
            }
            if complete(&raw) {
                break;
            }
        }
        let text = String::from_utf8_lossy(&raw).into_owned();
        let status = text
            .split(' ')
            .nth(1)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let body = text
            .split_once("\r\n\r\n")
            .map(|(_, b)| b.to_owned())
            .unwrap_or_default();
        (status, body)
    }

    /// What the handler saw for `request` (which must be answered 200).
    fn seen(&self, request: &[u8]) -> Value {
        let (status, body) = self.send(request);
        assert_eq!(status, 200, "{body}");
        serde_json::from_str(&body).unwrap_or_else(|e| panic!("{e}: {body}"))
    }
}

/// A response whose head has arrived and whose body is as long as its `Content-Length`.
fn complete(raw: &[u8]) -> bool {
    let Some(head_end) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
        return false;
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).to_ascii_lowercase();
    let len = head
        .lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0);
    raw.len() >= head_end + 4 + len
}

impl Drop for Fixture {
    fn drop(&mut self) {
        if let Some(h) = self.handle.take() {
            h.stop();
        }
    }
}

fn request(target: &str, headers: &[(&str, &str)]) -> Vec<u8> {
    let mut r = format!("GET {target} HTTP/1.1\r\n");
    for (k, v) in headers {
        r.push_str(&format!("{k}: {v}\r\n"));
    }
    r.push_str("\r\n");
    r.into_bytes()
}

/// The spill counters are process-wide: the tests run one at a time so each can compare them
/// before and after its own requests.
static SERIAL: Mutex<()> = Mutex::new(());

fn spills() -> [u64; 4] {
    RequestVec::ALL.map(request_vec_spill_total)
}

const TEN_HEADERS: [(&str, &str); 10] = [
    ("Host", "pet-store.example:8080"),
    ("User-Agent", "pin/1.0 (test; rv:1)"),
    ("Accept", "application/json, text/plain, */*"),
    ("Accept-Encoding", "gzip, deflate, br"),
    ("Accept-Language", "en-GB,en;q=0.9"),
    ("Origin", "https://app.example"),
    (
        "Traceparent",
        "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
    ),
    ("X-Request-Id", "01JPINREQUEST0000000000000"),
    // surrounding blanks are not part of a field value
    ("X-Tenant-Id", "  t_01  "),
    ("Cookie", "pw_theme=dark; pw_locale=en-GB"),
];

#[test]
fn parse_wire_positive_p1_ten_headers_and_two_cookies() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let before = spills();
    let got = f.seen(&request("/seen/42", &TEN_HEADERS));
    assert_eq!(
        got,
        json!({
            "handler": "seen",
            "path": "/seen/{id}",
            "path_params": [["id", "42"]],
            "query": [],
            "raw_query": null,
            // names lower-cased, wire order, values verbatim
            "headers": [
                ["host", "pet-store.example:8080"],
                ["user-agent", "pin/1.0 (test; rv:1)"],
                ["accept", "application/json, text/plain, */*"],
                ["accept-encoding", "gzip, deflate, br"],
                ["accept-language", "en-GB,en;q=0.9"],
                ["origin", "https://app.example"],
                ["traceparent", "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01"],
                ["x-request-id", "01JPINREQUEST0000000000000"],
                ["x-tenant-id", "t_01"],
                ["cookie", "pw_theme=dark; pw_locale=en-GB"],
            ],
            "cookies": [["pw_theme", "dark"], ["pw_locale", "en-GB"]],
            "by_accessor": {
                "id": "42",
                "country": null,
                "x-tenant-id": "t_01",
                "pw_locale": "en-GB",
            },
        })
    );
    assert_eq!(spills(), before, "ten headers and two cookies fit inline");
}

#[test]
fn parse_wire_positive_p2_percent_encoded_path_and_query() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let got = f.seen(&request(
        "/seen/a%20b%2Fc?country=South%20Africa&tag=a+b&tag=c%26d&empty=&flag&bad=%zz&tr=%",
        &[("Host", "h")],
    ));
    // decoded for the handler; a name given twice is there twice; a bad or cut-off escape is
    // left as it is
    assert_eq!(got["path_params"], json!([["id", "a b/c"]]));
    assert_eq!(
        got["query"],
        json!([
            ["country", "South Africa"],
            ["tag", "a b"],
            ["tag", "c&d"],
            ["empty", ""],
            ["flag", ""],
            ["bad", "%zz"],
            ["tr", "%"],
        ])
    );
    // the octets as they came, for the proxy
    assert_eq!(
        got["raw_query"],
        json!("country=South%20Africa&tag=a+b&tag=c%26d&empty=&flag&bad=%zz&tr=%")
    );
    assert_eq!(
        got["by_accessor"],
        json!({"id": "a b/c", "country": "South Africa", "x-tenant-id": null, "pw_locale": null})
    );
}

#[test]
fn parse_wire_positive_p3_more_than_inline_spills_and_is_counted() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let mut headers: Vec<(String, String)> = vec![("Host".into(), "h".into())];
    for i in 1..=16 {
        headers.push((format!("X-Pin-{i:02}"), format!("v{i}")));
    }
    let headers: Vec<(&str, &str)> = headers
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    let before = spills();
    // 17 headers (16 are held inline) and 9 query parameters (8 inline)
    let got = f.seen(&request(
        "/seen/1?a=1&b=2&c=3&d=4&e=5&f=6&g=7&h=8&i=9",
        &headers,
    ));
    let mut want_headers = vec![json!(["host", "h"])];
    for i in 1..=16 {
        want_headers.push(json!([format!("x-pin-{i:02}"), format!("v{i}")]));
    }
    assert_eq!(got["headers"], Value::Array(want_headers));
    let want_query: Vec<Value> = "abcdefghi"
        .chars()
        .enumerate()
        .map(|(i, c)| json!([c.to_string(), (i + 1).to_string()]))
        .collect();
    assert_eq!(got["query"], Value::Array(want_query));
    let after = spills();
    // headers, cookies, query, path parameters
    assert_eq!(
        [
            after[0] - before[0],
            after[1] - before[1],
            after[2] - before[2],
            after[3] - before[3]
        ],
        [1, 0, 1, 0]
    );
    let mut text = String::new();
    brrtrouter::server::request::render_prometheus(&mut text);
    assert!(text.contains("# TYPE brrtrouter_request_vec_spill_total counter"));
    assert!(text.contains(&format!(
        "brrtrouter_request_vec_spill_total{{vec=\"headers\"}} {}\n",
        after[0]
    )));
    assert!(text.contains("brrtrouter_request_vec_spill_total{vec=\"path_params\"} "));
}

#[test]
fn parse_wire_positive_p5_nine_path_parameters_spill_for_a_request_and_for_its_preflight() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let target = "/nine/1/2/3/4/5/6/7/8/9";
    let before = spills();
    let got = f.seen(&request(target, &[("Host", "h")]));
    let want: Vec<Value> = "abcdefghi"
        .chars()
        .enumerate()
        .map(|(i, c)| json!([c.to_string(), (i + 1).to_string()]))
        .collect();
    assert_eq!(got["path_params"], Value::Array(want));
    assert_eq!(got["handler"], "nine");
    let after_get = spills();
    assert_eq!(
        after_get[3] - before[3],
        1,
        "nine path parameters, eight inline"
    );
    // The route has no OPTIONS operation: a preflight for its GET matches the GET route and is
    // answered without a handler. It carries the same nine parameters and is counted too.
    let mut preflight = format!("OPTIONS {target} HTTP/1.1\r\n").into_bytes();
    preflight.extend_from_slice(
        b"Host: h\r\nOrigin: https://app.example\r\nAccess-Control-Request-Method: GET\r\n\r\n",
    );
    let (status, body) = f.send(&preflight);
    assert_ne!(status, 0, "the preflight was answered");
    assert!(!body.contains("\"handler\""), "no handler ran for it");
    assert_eq!(
        spills()[3] - after_get[3],
        1,
        "the preflight's path parameters"
    );
}

#[test]
fn parse_wire_positive_p4_cookie_pairs_as_they_are_split() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let got = f.seen(&request(
        "/seen/1",
        &[
            ("Host", "h"),
            ("Cookie", "a=1; b; c = 3 ;d=x=y;; =z;e=\"q\""),
        ],
    ));
    // split on ';', then on the first '='; both sides trimmed; nothing unquoted or dropped
    assert_eq!(
        got["cookies"],
        json!([
            ["a", "1"],
            ["b", ""],
            ["c", "3"],
            ["d", "x=y"],
            ["", ""],
            ["", "z"],
            ["e", "\"q\""],
        ])
    );
    assert_eq!(
        got["headers"][1],
        json!(["cookie", "a=1; b; c = 3 ;d=x=y;; =z;e=\"q\""])
    );
}

#[test]
fn parse_wire_negative_n1_header_line_without_a_colon_is_400() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    let (status, body) = f.send(b"GET /seen/1 HTTP/1.1\r\nHost: h\r\nNo colon here\r\n\r\n");
    assert_eq!((status, body.as_str()), (400, ""));
    // the service still answers
    assert_eq!(
        f.seen(&request("/seen/1", &[("Host", "h")]))["handler"],
        "seen"
    );
}

#[test]
fn parse_wire_negative_n2_request_target_over_the_limit_is_414() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    // the default limit is 8,192 octets
    let at_limit = format!("/seen/1?q={}", "x".repeat(8_192 - "/seen/1?q=".len()));
    assert_eq!(f.send(&request(&at_limit, &[("Host", "h")])).0, 200);
    let over = format!("{at_limit}x");
    let (status, body) = f.send(&request(&over, &[("Host", "h")]));
    assert_eq!(status, 414, "{body}");
    assert!(!body.contains("\"handler\""), "the handler was not reached");
}

#[test]
fn parse_wire_negative_n3_header_value_that_is_not_utf8() {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let f = Fixture::new();
    // Latin-1 e-acute, then two bytes that are no encoding of anything
    let got =
        f.seen(b"GET /seen/1 HTTP/1.1\r\nHost: h\r\nX-Tenant-Id: caf\xe9 \xff\xfe ok\r\n\r\n");
    // each offending byte becomes U+FFFD; the rest of the value and the request are intact
    assert_eq!(
        got["headers"],
        json!([
            ["host", "h"],
            ["x-tenant-id", "caf\u{fffd} \u{fffd}\u{fffd} ok"]
        ])
    );
    assert_eq!(
        got["by_accessor"]["x-tenant-id"],
        json!("caf\u{fffd} \u{fffd}\u{fffd} ok")
    );
}
