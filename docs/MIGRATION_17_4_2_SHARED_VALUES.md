# Migrating to shared request values (story 17.4.2)

Story 17.4.2 is the one breaking change of [story 17.4](EPICS/JSF_REQUEST_PATH/epic-17-allocation-free-request-path/story-17.4-parse-owned-strings.md).
It changes what holds a request's and a response's text, not what the text is: nothing changes on the wire.

**Version:** this is a breaking change to the public API. The release that contains it is a minor
release while the version is 0.x (`gh workflow run release.yml -f bump=minor`, see
[RELEASING.md](../RELEASING.md)); a service pinned to an earlier tag is not affected until it moves its pin.

## What changed

| Item | Before | After |
|------|--------|-------|
| Value in `HeaderVec` and `ParamVec` (headers, cookies, path and query parameters) | `String` | [`SharedStr`](../src/shared_str.rs) |
| Name in `HeaderVec` and `ParamVec` | `Arc<str>` | `Arc<str>` (unchanged) |
| `HandlerRequest::path`, `handler_name` | `String` | `SharedStr` |
| `HandlerRequest::raw_query` | `Option<String>` | `Option<SharedStr>` |
| `RouteMatch::handler_name` | `String` | `SharedStr` |
| `TypedHandlerRequest::path`, `handler_name` | `String` | `SharedStr` |
| `TypedHandlerRequest::path_params`, `query_params` | `HashMap<String, String>` | [`Params`](../src/typed/params.rs) |
| `HandlerResponse::set_header`, `with_header`, `RequestHookContext::set_header` | take `String` / `impl Into<String>` | take `impl Into<SharedStr>` (a `String` or a `&str` still compiles) |
| `Dispatcher::dispatch_with_id`, `dispatch_with_request_id`: the `raw_query` argument | `Option<String>` | `Option<SharedStr>` |

A `SharedStr` is a string that shares its buffer: it reads as a `&str` (`Deref<Target = str>`), compares
with `&str` and `String`, clones without allocating and is the size of a `String`. A `Params` reads like the
map it replaces (`get`, `contains_key`, `iter`, `len`, `is_empty`, `keys`, `values`).

## What does not change

Code that reads compiles as it is:

```rust
req.get_header("authorization");          req.get_path_param("id");
req.get_query_param("limit");             req.get_cookie("session");
if req.path == "/pets" { .. }             let p: &str = &req.path;
format!("{} {}", req.method, req.path);   tracing::info!(handler = %req.handler_name);
if let Some(v) = req.path_params.get("account_id") { v.parse::<Uuid>()?; }   // typed request
res.set_header("cache-control", "no-store".to_string());
```

So do `Middleware`, `SecurityProvider` and request-hook implementations, `SecurityRequest`'s accessors, and
all generated code: no template changed, and a generated service builds without being regenerated.

## What breaks, and the replacement

Almost all of it is in tests, which build requests by hand. `scripts/migrate_shared_values.py` makes the
edits marked **script**; the rest the compiler points at. Measured on Sesame-IDAM (public, 6 services): the
script changed 508 places in 57 files, and 11 lines in 5 files were left for the compiler (four `tracing`
fields, four `clone()`s into a `String`, two typed parameters taken from a `HashMap` variable, one function
signature); after that the workspace and its tests build. In this repository's own tests: 364 places by the
script, 27 by hand.

```sh
python3 scripts/migrate_shared_values.py path/to/service            # report
python3 scripts/migrate_shared_values.py --write path/to/service    # apply
cargo check --all-targets
```

The script rewrites request literals, and pairs the file shows to be header or parameter pairs: pushed
onto a request's or response's `headers`, `cookies`, `path_params` or `query_params`, or onto a name its
function declares as a `HeaderVec` or `ParamVec`, or written in a statement that names `HeaderVec`, `ParamVec`
or `smallvec![`. `--all-pairs` rewrites every `(Arc::from(..), value)` tuple, for a list whose type is
only inferred; a tuple that is not a header or parameter pair may then need its `.into()` taken out
again. Text in string literals and comments is left alone.

### 1. A pair built from a `String` (script)

```rust
// before
headers.push((Arc::from("x-tenant-id"), tenant.to_string()));
headers.push(("authorization".into(), format!("Bearer {token}")));
// after
headers.push((Arc::from("x-tenant-id"), tenant.to_string().into()));     // or: tenant.into()
headers.push(("authorization".into(), format!("Bearer {token}").into()));
```

For a response, `set_header` / `with_header` need no pair at all:

```rust
let res = HandlerResponse::json(200, body).with_header("location", location);
```

### 2. A `HandlerRequest { .. }` literal (script)

```rust
// before
HandlerRequest { path: "/pets/{id}".to_string(), handler_name: name.to_string(), raw_query: None, .. }
// after
HandlerRequest { path: "/pets/{id}".into(), handler_name: name.to_string().into(), raw_query: None, .. }
```

Better, once: build it with the builder, which names no field type and keeps compiling when a field is added.

```rust
let (req, replies) = HandlerRequest::builder(Method::GET, "/pets/{id}")
    .handler_name("get_pet")
    .path_param("id", "42")
    .header("authorization", format!("Bearer {token}"))
    .build_with_reply();
```

### 3. A `TypedHandlerRequest { .. }` literal (script)

```rust
// before
TypedHandlerRequest {
    method: Method::GET,
    path: "/pets/{id}".to_string(),
    handler_name: "get_pet".to_string(),
    path_params: std::collections::HashMap::new(),
    query_params: HashMap::from([("q".to_string(), q.to_string())]),
    data,
    jwt_claims: None,
}
// after
TypedHandlerRequest {
    method: Method::GET,
    path: "/pets/{id}".into(),
    handler_name: "get_pet".into(),
    path_params: Default::default(),
    query_params: HashMap::from([("q".to_string(), q.to_string())]).into(),
    data,
    jwt_claims: None,
}
```

Or without a literal:

```rust
let req = TypedHandlerRequest::new(Method::GET, "/pets/{id}", "get_pet", data)
    .with_query_params([("q", q)]);
```

### 4. A `String` taken out of a request

```rust
// before                                   // after
let path: String = req.path.clone();        let path: String = req.path.to_string();
let raw: Option<String> = req.raw_query.clone();
                                            let raw: Option<String> = req.raw_query.as_deref().map(str::to_owned);
headers.iter().map(|(k, v)| (k.to_string(), v.clone()))     // into a HashMap<String, String>
                                            headers.iter().map(|(k, v)| (k.to_string(), v.to_string()))
```

`req.path.clone()` still compiles where a `SharedStr` will do, and costs no allocation. Keep a `SharedStr`
for the length of the request; store a `String` in anything that outlives it (a cache, a session), because a
`SharedStr` keeps the buffer it came from alive, and for a header value that buffer holds every header
value of the request.

### 5. A list of pairs built in one expression

```rust
// before
let headers: HeaderVec = smallvec![(Arc::from("authorization"), "Bearer t".to_string())];
let params: ParamVec = pairs.iter().map(|(k, v)| (Arc::from(*k), v.to_string())).collect();
// after
let headers: HeaderVec = smallvec![(Arc::from("authorization"), "Bearer t".into())];
let params: ParamVec = pairs.iter().map(|(k, v)| (Arc::from(*k), (*v).into())).collect();
```

### 6. A map keyed by `String` looked up with the handler name

```rust
// before                                   // after
limits.get(&req.handler_name)               limits.get(req.handler_name.as_str())
stats.entry(req.handler_name.clone())       stats.entry(req.handler_name.to_string())
```

### 7. A typed request's parameters used as a `HashMap`

| Before | After |
|--------|-------|
| `req.path_params.get("id")` | unchanged (`Option<&SharedStr>`, reads as `&str`) |
| `req.path_params.get("id").cloned()` as `Option<String>` | `.map(ToString::to_string)` |
| `req.path_params["id"]` | `req.path_params.get("id")` (no indexing: it would panic on a missing name) |
| `&req.query_params` passed as `&HashMap<String, String>` | `&req.query_params.to_map()` |
| `req.query_params.insert(k, v)` | `let mut m = req.query_params.to_map(); m.insert(k, v); req.query_params = m.into();` (a `Params` is not changed in place) |

A name sent twice (`?tag=a&tag=b`) is now there twice: `get` answers with the last, as the map did,
`get_all` gives every value, and `len` counts both.

### 8. A request field given to `tracing` by value

`tracing` accepts a `String` as a field value; it does not accept a `SharedStr` (its `Value` trait cannot be
implemented outside the crate). Record it by `Display`:

```rust
// before                                   // after
tracing::debug!(route = req.path, "..");    tracing::debug!(route = %req.path, "..");
```

### 9. Less common

- A header value changed in place (`value.push_str(..)`): build the new text and assign it
  (`*value = SharedStr::from_fmt(format_args!("{value}, {more}"))`).
- `RouteMatch { handler_name: name.to_string(), .. }`: `SharedStr::from(&route.handler_name)` shares the
  route's own name.
- A function that takes `&String`, or `&[(Arc<str>, String)]`: take `&str`, or `&HeaderVec`.
- A typed request built from maps held in variables (`path_params,` in the literal): `path_params: path_params.into()`.
- `dispatch_with_id(.., raw_query)`: pass `raw_query.map(Into::into)`.

## Setting a header without an extra allocation

`set_header("x", some_string)` copies the `String` into the header's buffer: two allocations where there was
one. On a path that matters, do not format and then store:

```rust
res.set_header("retry-after", SharedStr::from_fmt(format_args!("{secs}")));   // one allocation
res.set_header("cache-control", "no-store");                                  // one allocation, no String
res.set_header("x-policy", policy_value.clone());                             // none: a SharedStr kept from start-up
```
