// typed.rs
#[allow(unused_imports)]
use crate::dispatcher::{Dispatcher, HandlerRequest, HandlerResponse, HandlerSender, HeaderVec};
use crate::ids::RequestId;
use crate::shared_str::SharedStr;
use crate::typed::Params;
use anyhow::Result;
use http::Method;
use serde::Serialize;
use serde_json;
use std::convert::TryFrom;
use std::sync::Arc;
use tracing::error;

// ---------------------------------------------------------------------------
// Typed handler → HandlerResponse (REST status without panicking)
// ---------------------------------------------------------------------------

/// Converts a typed handler return value into [`HandlerResponse`].
///
/// - Any type that implements [`serde::Serialize`] maps to **HTTP 200** with a JSON body.
/// - Use [`HttpJson`] when you need a **non-200** success or error status with a JSON body.
pub trait HandlerResponseOutput: Send + 'static {
    /// Build the wire response (status line + JSON body).
    fn into_handler_response(self) -> Result<HandlerResponse, serde_json::Error>;
}

impl<T: Serialize + Send + 'static> HandlerResponseOutput for T {
    fn into_handler_response(self) -> Result<HandlerResponse, serde_json::Error> {
        let body = serde_json::to_value(self)?;
        Ok(HandlerResponse::json(200, body))
    }
}

/// Explicit HTTP status with a JSON-serializable body (REST).
///
/// Does **not** implement [`Serialize`] intentionally, so it does not collide with the blanket
/// [`HandlerResponseOutput`] impl for plain serializable types.
///
/// # Example
///
/// ```ignore
/// use brrtrouter::typed::HttpJson;
///
/// // Return 404 with a JSON body (e.g. `{ "error": "not found" }`) without panicking.
/// HttpJson::new(404, serde_json::json!({ "error": "Pet not found" }))
/// ```
#[derive(Debug)]
pub struct HttpJson<T> {
    /// HTTP status (e.g. 201, 404, 409).
    pub status: u16,
    /// Value serialized as the JSON response body (after status line).
    pub body: T,
}

impl<T> HttpJson<T> {
    #[must_use]
    pub fn new(status: u16, body: T) -> Self {
        Self { status, body }
    }

    #[must_use]
    pub fn ok(body: T) -> Self {
        Self { status: 200, body }
    }

    /// HTTP 201 Created with a JSON body.
    #[must_use]
    pub fn created(body: T) -> Self {
        Self { status: 201, body }
    }

    #[must_use]
    pub fn not_found(body: T) -> Self {
        Self { status: 404, body }
    }
}

/// HTTP 204 No Content — empty wire body (Story 12.7).
///
/// Prefer this over panicking or returning a DTO when the OpenAPI response is
/// `204` with no schema. Attempting to attach a JSON body is ignored on the wire
/// by [`crate::server::response::response_status_allows_body`].
#[derive(Debug, Default, Clone, Copy)]
pub struct HttpNoContent;

impl HandlerResponseOutput for HttpNoContent {
    fn into_handler_response(self) -> Result<HandlerResponse, serde_json::Error> {
        Ok(HandlerResponse::new(
            204,
            HeaderVec::new(),
            serde_json::Value::Null,
        ))
    }
}

/// Live Server-Sent Events response (Epic 13.7).
///
/// Does **not** implement [`Serialize`], so it does not collide with the blanket
/// [`HandlerResponseOutput`] impl. Prefer this over `Response(String)` +
/// [`crate::sse::SseReceiver::collect`] so frames flush as they are produced.
#[derive(Debug)]
pub struct HttpSse {
    receiver: crate::sse::SseReceiver,
}

impl HttpSse {
    #[must_use]
    pub fn new(receiver: crate::sse::SseReceiver) -> Self {
        Self { receiver }
    }
}

impl HandlerResponseOutput for HttpSse {
    fn into_handler_response(self) -> Result<HandlerResponse, serde_json::Error> {
        Ok(HandlerResponse::sse_live(self.receiver))
    }
}

impl<T: Serialize + Send + 'static> HandlerResponseOutput for HttpJson<T> {
    fn into_handler_response(self) -> Result<HandlerResponse, serde_json::Error> {
        let body = serde_json::to_value(self.body)?;
        Ok(HandlerResponse::json(self.status, body))
    }
}

/// HTTP redirect response (e.g. OAuth authorize URL).
///
/// Returns the given status (typically **302** or **303**) with a `Location` header
/// and an empty JSON object body.
#[derive(Debug)]
pub struct HttpRedirect {
    /// HTTP status (302 Found or 303 See Other).
    pub status: u16,
    /// Absolute URL for the `Location` header.
    pub location: String,
}

impl HttpRedirect {
    #[must_use]
    pub fn found(location: impl Into<String>) -> Self {
        Self {
            status: 302,
            location: location.into(),
        }
    }
}

impl HandlerResponseOutput for HttpRedirect {
    fn into_handler_response(self) -> Result<HandlerResponse, serde_json::Error> {
        let mut headers = HeaderVec::new();
        headers.push((Arc::from("location"), SharedStr::from(self.location)));
        Ok(HandlerResponse::new(
            self.status,
            headers,
            serde_json::json!({}),
        ))
    }
}

/// Content-Disposition style for [`HttpFile`] (Epic 13.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileDisposition {
    /// `Content-Disposition: attachment; filename="…"`
    Attachment,
    /// `Content-Disposition: inline; filename="…"` (filename optional).
    Inline,
}

/// Binary/file download response for typed handlers (Epic 13.4).
///
/// Sets `Content-Type`, `Content-Disposition`, and encodes the payload as
/// base64 in the JSON body with an internal
/// [`crate::server::response::RAW_BODY_ENCODING_HEADER`] so
/// [`crate::server::response::write_handler_response`] writes raw octets
/// (not a JSON string). Response JSON Schema validation is skipped for these
/// responses.
///
/// # Example
///
/// ```ignore
/// use brrtrouter::typed::HttpFile;
///
/// HttpFile::attachment("report.pdf", "application/pdf", pdf_bytes)
/// ```
#[derive(Debug, Clone)]
pub struct HttpFile {
    pub status: u16,
    pub bytes: Vec<u8>,
    pub content_type: String,
    pub filename: Option<String>,
    pub disposition: FileDisposition,
}

impl HttpFile {
    /// HTTP 200 download with `Content-Disposition: attachment`.
    #[must_use]
    pub fn attachment(
        filename: impl Into<String>,
        content_type: impl Into<String>,
        bytes: Vec<u8>,
    ) -> Self {
        Self {
            status: 200,
            bytes,
            content_type: content_type.into(),
            filename: Some(filename.into()),
            disposition: FileDisposition::Attachment,
        }
    }

    /// HTTP 200 inline display (`Content-Disposition: inline`).
    #[must_use]
    pub fn inline(content_type: impl Into<String>, bytes: Vec<u8>) -> Self {
        Self {
            status: 200,
            bytes,
            content_type: content_type.into(),
            filename: None,
            disposition: FileDisposition::Inline,
        }
    }

    /// Builder-style filename for inline responses.
    #[must_use]
    pub fn with_filename(mut self, filename: impl Into<String>) -> Self {
        self.filename = Some(filename.into());
        self
    }

    #[must_use]
    pub fn with_status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }
}

fn sanitize_content_disposition_filename(name: &str) -> String {
    name.chars()
        .map(|c| match c {
            '"' | '\\' | '\r' | '\n' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .take(200)
        .collect()
}

impl HandlerResponseOutput for HttpFile {
    fn into_handler_response(self) -> Result<HandlerResponse, serde_json::Error> {
        use base64::Engine;
        let mut headers = HeaderVec::new();
        headers.push((
            Arc::from("content-type"),
            SharedStr::from(self.content_type.as_str()),
        ));
        let disp = match (self.disposition, self.filename.as_deref()) {
            (FileDisposition::Attachment, Some(name)) => {
                let safe = sanitize_content_disposition_filename(name);
                SharedStr::from_fmt(format_args!("attachment; filename=\"{safe}\""))
            }
            (FileDisposition::Attachment, None) => SharedStr::from("attachment"),
            (FileDisposition::Inline, Some(name)) => {
                let safe = sanitize_content_disposition_filename(name);
                SharedStr::from_fmt(format_args!("inline; filename=\"{safe}\""))
            }
            (FileDisposition::Inline, None) => SharedStr::from("inline"),
        };
        headers.push((Arc::from("content-disposition"), disp));
        headers.push((
            Arc::from(crate::server::response::RAW_BODY_ENCODING_HEADER),
            SharedStr::from(crate::server::response::RAW_BODY_ENCODING_BASE64),
        ));
        let b64 = base64::engine::general_purpose::STANDARD.encode(&self.bytes);
        Ok(HandlerResponse::new(
            self.status,
            headers,
            serde_json::Value::String(b64),
        ))
    }
}

#[cfg(test)]
mod http_file_tests {
    use super::*;

    #[test]
    fn p3_attachment_disposition() {
        let hr = HttpFile::attachment("a.bin", "application/octet-stream", b"hi".to_vec())
            .into_handler_response()
            .unwrap();
        assert_eq!(hr.status, 200);
        let disp = hr.get_header("content-disposition").unwrap();
        assert!(disp.starts_with("attachment;"));
        assert!(disp.contains("a.bin"));
    }

    #[test]
    fn p6_content_type_matches() {
        let hr = HttpFile::inline("image/png", vec![1, 2, 3])
            .into_handler_response()
            .unwrap();
        assert_eq!(hr.get_header("content-type"), Some("image/png"));
        assert_eq!(
            hr.get_header(crate::server::response::RAW_BODY_ENCODING_HEADER),
            Some(crate::server::response::RAW_BODY_ENCODING_BASE64)
        );
    }
}

/// Shared STEP 4: map typed output to [`HandlerResponse`] with legacy null-body and serde-error behavior.
fn typed_handler_output_to_response(
    result: impl HandlerResponseOutput,
    request_id: Option<&RequestId>,
) -> HandlerResponse {
    match result.into_handler_response() {
        Ok(hr) => {
            // Null JSON body is a legacy mistake for statuses that carry content.
            // 204/1xx/304 legitimately have no body (Story 12.7 HttpNoContent).
            let status_allows_null =
                matches!(hr.status, 204 | 205 | 304) || (100..200).contains(&hr.status);
            // Epic 13.7: live SSE uses `hr.sse` with a null JSON body placeholder.
            let sse_live = hr.sse.is_some();
            if hr.body.is_null() && !status_allows_null && !sse_live {
                let mut err = serde_json::json!({
                    "error": "Failed to serialize response",
                    "details": "Handler response serialized to JSON null — add an explicit `-> YourResponse` return type on #[handler] functions",
                });
                if let Some(rid) = request_id {
                    err["request_id"] = serde_json::json!(rid.to_string());
                }
                HandlerResponse::json(500, err)
            } else {
                hr
            }
        }
        Err(e) => {
            let mut err = serde_json::json!({
                "error": "Failed to serialize response",
                "details": e.to_string(),
            });
            if let Some(rid) = request_id {
                err["request_id"] = serde_json::json!(rid.to_string());
            }
            HandlerResponse::json(500, err)
        }
    }
}

/// Get the stack size for a handler with environment variable overrides applied
///
/// Resolved by `crate::handler_stack::resolve`, most specific first:
/// 1. `BRRTR_STACK_SIZE__<HANDLER_NAME>` (per-handler override, uppercased)
/// 2. `x-brrtrouter-stack-size` on the operation, then at the spec root
/// 3. `crate::handler_stack::FALLBACK`, or `stack_size_bytes` (the generator's estimate) if larger
///
/// `BRRTR_STACK_SIZE` is not consulted: it sizes `may`'s connection coroutines.
///
/// The final value is clamped to the range defined by:
/// - `BRRTR_STACK_MIN_BYTES` (default 16 KiB)
/// - `BRRTR_STACK_MAX_BYTES` (default 256 KiB)
///
/// # Arguments
///
/// * `handler_name` - Name of the handler (e.g., "list_pets")
/// * `stack_size_bytes` - Computed default stack size
///
/// # Returns
///
/// Final stack size in bytes with all overrides and clamping applied
fn get_stack_size_with_overrides(handler_name: &str, stack_size_bytes: usize) -> usize {
    // Spec (`x-brrtrouter-stack-size`) and env overrides, most specific first: see `crate::handler_stack`.
    crate::handler_stack::resolve(handler_name, stack_size_bytes)
}

/// Trait implemented by typed coroutine handlers.
///
/// A handler receives a [`TypedHandlerRequest`] and returns a typed response.
/// This provides type-safe request/response handling with automatic validation.
///
/// The associated [`HandlerResponseOutput`] type is usually your JSON DTO (`Serialize` → HTTP 200),
/// or [`HttpJson`] for explicit status codes (REST).
pub trait Handler: Send + 'static {
    /// The typed request type (converted from HandlerRequest)
    type Request: TryFrom<HandlerRequest, Error = anyhow::Error> + Send + 'static;
    /// Success / error payload converted to [`HandlerResponse`] (see [`HandlerResponseOutput`]).
    type Response: HandlerResponseOutput;

    /// Handle a typed request and return a typed response
    ///
    /// # Arguments
    ///
    /// * `req` - Typed request with validated data
    ///
    /// # Returns
    ///
    /// A value convertible to JSON and an HTTP status (see [`HandlerResponseOutput`]).
    fn handle(&self, req: TypedHandlerRequest<Self::Request>) -> Self::Response;
}

/// Trait for converting HandlerRequest to TypedHandlerRequest
///
/// Implemented automatically for `TypedHandlerRequest<T>` where T can be converted from HandlerRequest.
pub trait TypedHandlerFor<T>: Sized {
    /// Convert a generic HandlerRequest to a typed request
    ///
    /// # Errors
    ///
    /// Returns an error if the request data cannot be converted to type T
    fn from_handler(req: HandlerRequest) -> anyhow::Result<TypedHandlerRequest<T>>;
}

/// The last path segment of `H`'s type name (`my_gen::controllers::get_pet::GetPetController` →
/// `GetPetController`): the coroutine and metric name when no handler name is given.
fn short_type_name<H>() -> String {
    let full = std::any::type_name::<H>();
    let base = full.split('<').next().unwrap_or(full);
    base.rsplit("::").next().unwrap_or(base).to_string()
}

/// Spawn a typed handler coroutine and return a sender to communicate with it.
///
/// # Safety
///
/// This function is unsafe because it spawns a coroutine that will run indefinitely
/// and handle requests. The caller must ensure that:
/// - The handler is safe to execute in a concurrent context
/// - The handler properly handles all requests without panicking
/// - The handler sends a response for every request to avoid resource leaks
/// - The May coroutine runtime is properly initialized
pub unsafe fn spawn_typed<H>(handler: H) -> HandlerSender
where
    H: Handler + Send + 'static,
{
    crate::runtime_config::ensure_coroutine_pool_capacity();
    crate::runtime_config::ensure_may_poll_timeout();
    let (tx, rx) = HandlerSender::channel();

    // Unnamed coroutines showed up as `None` in logs and could not be told apart in stack metrics: name them
    // after the handler type.
    let name = short_type_name::<H>();
    // Spec and per-handler env, 32 KiB otherwise: see `crate::handler_stack`.
    let stack_size = crate::handler_stack::resolve(&name, 0x8000);
    let spawn_result = may::coroutine::Builder::new()
        .stack_size(crate::handler_stack::words(stack_size))
        .name(name.clone())
        .spawn(move || {
            let handler = handler;
            let mut stack_probe =
                crate::stack_probe::StackProbe::for_current_sized(&name, Some(stack_size));
            // Main event loop: process requests until channel closes
            let mut handler_timing_slot = crate::timing::HandlerTimingSlot::default();
            for req in rx.iter() {
                let req = *req;
                crate::server::queue_metrics::dequeued(&req);
                let handler_timing = handler_timing_slot.for_request(&req);
                handler_timing.dequeued(&req);
                let _stack = stack_probe
                    .as_mut()
                    .map(crate::stack_probe::StackProbe::request);
                // Extract lightweight fields we need outside the panic-catching closure.
                // These are cheap clones (sender clones or small strings) and are ok to clone.
                let reply_tx_outer = req.reply_tx.clone();
                let handler_name_outer = req.handler_name.clone();

                // COMPLEX PANIC HANDLING: Wrap entire request processing in catch_unwind
                // This prevents a panicking handler from killing the entire coroutine
                // and allows us to send a 500 error response instead
                //
                // KEY OPTIMIZATION: Move the owned `req` into the closure to avoid cloning it.
                // Using a move closure ensures `req` is consumed instead of cloned for each request.
                let request_span = req.span.clone();
                let handler_timer = handler_timing.start();
                let result = may_tracing::with_span(request_span, || {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe({
                        // Capture the outer clones into the closure scope so the closure can be moved
                        // without pulling `req` by reference.
                        let reply_tx_outer = reply_tx_outer.clone();
                        let handler = &handler; // Borrow handler so it can be reused across iterations
                        move || {
                            // Clone reply sender for inner scope use (cheap)
                            let reply_tx_inner = reply_tx_outer.clone();

                            // Extract metadata fields before consuming req in try_from
                            let method = req.method.clone();
                            let path = req.path.clone();
                            let handler_name = req.handler_name.clone();
                            let request_id = req.request_id;
                            // The request's own vectors, shared: no map, no copy of a name or a value.
                            let path_params = Params::from(req.path_params.clone());
                            let query_params = Params::from(req.query_params.clone());
                            // Moved out, not deep-copied: claims belong on the typed request;
                            // the generated `TryFrom` reads parameters and body only.
                            let mut req = req;
                            let jwt_claims = req.jwt_claims.take();

                            // STEP 1: Type conversion - consume the HandlerRequest to produce handler data
                            // This intentionally consumes `req` (no req.clone()) to avoid heavy copies.
                            let data = match H::Request::try_from(req) {
                                Ok(v) => v,
                                Err(err) => {
                                    // Validation failed - send 400 Bad Request
                                    let _ = reply_tx_inner.send(Box::new(HandlerResponse::error(
                                        400,
                                        &format!("Invalid request data: {}", err),
                                    )));
                                    return; // Early return from closure
                                }
                            };

                            // STEP 2: Build typed request with validated data
                            let typed_req = TypedHandlerRequest {
                                method,
                                path,
                                handler_name,
                                path_params,
                                query_params,
                                data, // Strongly-typed request data
                                jwt_claims,
                            };

                            // STEP 3: Call the actual handler
                            let result = handler.handle(typed_req);

                            // STEP 4: Map typed output to HandlerResponse (supports HttpJson for non-200 REST)
                            let response =
                                typed_handler_output_to_response(result, Some(&request_id));
                            let _ = reply_tx_inner.send(Box::new(response));
                        }
                    }))
                });

                // PANIC RECOVERY: If handler panicked, send 500 error
                crate::timing::HandlerTiming::finish(handler_timer, result.is_err());
                if let Err(panic) = result {
                    let _ = reply_tx_outer.send(Box::new(HandlerResponse::error(
                        500,
                        &format!("Handler panicked: {:?}", panic),
                    )));
                    eprintln!("Handler '{handler_name_outer}' panicked: {panic:?}");
                }
            }
        });

    // Handle coroutine spawn failures - this is a critical error that prevents handler operation
    // JSF Rule 115: Document panic conditions clearly
    // JSF Compliance: Panics only during initialization, never on hot path
    // This occurs during handler registration (startup), not during request handling.
    #[allow(clippy::panic)]
    match spawn_result {
        Ok(_) => tx,
        Err(e) => {
            // Log the error before panicking for better observability
            // Note: spawn_typed doesn't have handler name - use spawn_typed_with_stack_size_and_name for named handlers
            error!(
                stack_size_bytes = stack_size,
                error = %e,
                "Critical: Failed to spawn typed handler coroutine - handler will be unavailable"
            );
            // This panic is intentional: if we can't spawn the handler coroutine, the service cannot function.
            // The handler will be unavailable, so panicking during initialization is appropriate.
            panic!(
                "Failed to spawn typed handler coroutine: {}. Stack size: {} bytes. \
                For handler stacks set x-brrtrouter-stack-size in the spec or BRRTR_STACK_SIZE__<HANDLER>; \
                BRRTR_STACK_MAX_BYTES caps either.",
                e, stack_size
            );
        }
    }
}

/// Spawn a typed handler coroutine with a specific stack size and return a sender to communicate with it.
///
/// This function is similar to `spawn_typed`, but allows specifying a custom stack size
/// per handler. The stack size can be further overridden at runtime using the
/// `BRRTR_STACK_SIZE__<HANDLER_NAME>` environment variable.
///
/// Creates a coroutine that processes incoming requests with automatic type conversion
/// and validation. Panics in handlers are caught and converted to 500 error responses.
///
/// # Safety
///
/// This function is marked unsafe because it calls `may::coroutine::Builder::spawn()`,
/// which is unsafe in the `may` runtime. The unsafety comes from the coroutine runtime's
/// requirements, not from this function's logic.
///
/// The caller must ensure the May coroutine runtime is properly initialized.
///
/// # Arguments
///
/// * `handler` - The handler to spawn
/// * `stack_size_bytes` - Recommended stack size in bytes (can be overridden by environment)
///
/// # Handler Requirements
///
/// The handler must:
/// - Implement the `Handler` trait with typed request/response types
/// - Be safe to execute in a concurrent context
/// - Avoid long-running synchronous operations that could block the coroutine
///
/// # Panics
///
/// Handler panics are automatically caught and converted to 500 error responses.
/// The coroutine will continue processing subsequent requests.
pub unsafe fn spawn_typed_with_stack_size<H>(handler: H, stack_size_bytes: usize) -> HandlerSender
where
    H: Handler + Send + 'static,
{
    spawn_typed_with_stack_size_and_name(handler, stack_size_bytes, None)
}

/// Spawn a typed handler coroutine with a specific stack size and handler name.
///
/// This function supports per-handler environment variable overrides via
/// `BRRTR_STACK_SIZE__<HANDLER_NAME>` when a handler name is provided.
/// The stack size can be further overridden at runtime using environment variables.
///
/// # Safety
///
/// Same safety requirements as `spawn_typed_with_stack_size`.
pub unsafe fn spawn_typed_with_stack_size_and_name<H>(
    handler: H,
    stack_size_bytes: usize,
    handler_name: Option<&str>,
) -> HandlerSender
where
    H: Handler + Send + 'static,
{
    crate::runtime_config::ensure_coroutine_pool_capacity();
    crate::runtime_config::ensure_may_poll_timeout();
    let (tx, rx) = HandlerSender::channel();

    // Apply environment variable overrides and clamping
    // Always use get_stack_size_with_overrides to ensure consistent clamping behavior
    // When no handler name is provided, use "unknown" as a placeholder (per-handler override won't match)
    let type_name = short_type_name::<H>();
    let effective_name = handler_name.unwrap_or(&type_name);
    let stack_size = get_stack_size_with_overrides(effective_name, stack_size_bytes);

    let probe_name = effective_name.to_string();
    let spawn_result = may::coroutine::Builder::new()
        .stack_size(crate::handler_stack::words(stack_size))
        .name(effective_name.to_string())
        .spawn(move || {
            let handler = handler;
            let mut stack_probe =
                crate::stack_probe::StackProbe::for_current_sized(&probe_name, Some(stack_size));
            // Main event loop: process requests until channel closes
            let mut handler_timing_slot = crate::timing::HandlerTimingSlot::default();
            for req in rx.iter() {
                let req = *req;
                crate::server::queue_metrics::dequeued(&req);
                let handler_timing = handler_timing_slot.for_request(&req);
                handler_timing.dequeued(&req);
                let _stack = stack_probe
                    .as_mut()
                    .map(crate::stack_probe::StackProbe::request);
                // Extract lightweight fields we need outside the panic-catching closure.
                // These are cheap clones (sender clones or small strings) and are ok to clone.
                let reply_tx_outer = req.reply_tx.clone();
                let handler_name_outer = req.handler_name.clone();
                let request_id = req.request_id;

                // COMPLEX PANIC HANDLING: Wrap entire request processing in catch_unwind
                // This prevents a panicking handler from killing the entire coroutine
                // and allows us to send a 500 error response instead
                //
                // KEY OPTIMIZATION: Move the owned `req` into the closure to avoid cloning it.
                // Using a move closure ensures `req` is consumed instead of cloned for each request.
                let request_span = req.span.clone();
                let handler_timer = handler_timing.start();
                let result = may_tracing::with_span(request_span, || {
                    std::panic::catch_unwind(std::panic::AssertUnwindSafe({
                        // Capture the outer clones into the closure scope so the closure can be moved
                        // without pulling `req` by reference.
                        let reply_tx_outer = reply_tx_outer.clone();
                        let handler = &handler; // Borrow handler so it can be reused across iterations
                        move || {
                            // Clone reply sender for inner scope use (cheap)
                            let reply_tx_inner = reply_tx_outer.clone();

                            // Extract metadata fields before consuming req in try_from
                            let method = req.method.clone();
                            let path = req.path.clone();
                            let handler_name = req.handler_name.clone();
                            // The typed request takes the parameter vectors as they are
                            // The request's own vectors, shared: no map, no copy of a name or a value.
                            let path_params = Params::from(req.path_params.clone());
                            let query_params = Params::from(req.query_params.clone());
                            // Moved out, not deep-copied: claims belong on the typed request;
                            // the generated `TryFrom` reads parameters and body only.
                            let mut req = req;
                            let jwt_claims = req.jwt_claims.take();

                            // STEP 1: Type conversion - consume the HandlerRequest to produce handler data
                            // This intentionally consumes `req` (no req.clone()) to avoid heavy copies.
                            let data = match H::Request::try_from(req) {
                                Ok(v) => v,
                                Err(err) => {
                                    // Validation failed - send 400 Bad Request
                                    let _ = reply_tx_inner.send(Box::new(HandlerResponse::error(
                                        400,
                                        &format!("Invalid request data: {}", err),
                                    )));
                                    return; // Early return from closure
                                }
                            };

                            // STEP 2: Build typed request with validated data
                            let typed_req = TypedHandlerRequest {
                                method,
                                path,
                                handler_name,
                                path_params,
                                query_params,
                                data, // Strongly-typed request data
                                jwt_claims,
                            };

                            // STEP 3: Call the actual handler
                            let result = handler.handle(typed_req);

                            // STEP 4: Map typed output to HandlerResponse (supports HttpJson for non-200 REST)
                            let response =
                                typed_handler_output_to_response(result, Some(&request_id));
                            let _ = reply_tx_inner.send(Box::new(response));
                        }
                    }))
                });

                // PANIC RECOVERY: If handler panicked, send 500 error
                crate::timing::HandlerTiming::finish(handler_timer, result.is_err());
                if let Err(panic) = result {
                    let _ = reply_tx_outer.send(Box::new(HandlerResponse {
                        status: 500,
                        headers: HeaderVec::new(),
                        body: serde_json::json!({
                            "error": "Handler panicked",
                            "details": format!("{:?}", panic),
                            "request_id": request_id.to_string(),
                        }),
                        sse: None,
                    }));
                    eprintln!("Handler '{handler_name_outer}' panicked: {panic:?}");
                }
            }
        });

    // Handle coroutine spawn failures - this is a critical error that prevents handler operation
    // JSF Rule 115: Document panic conditions clearly
    // JSF Compliance: Panics only during initialization, never on hot path
    // This occurs during handler registration (startup), not during request handling.
    #[allow(clippy::panic)]
    match spawn_result {
        Ok(_) => tx,
        Err(e) => {
            // Log the error before panicking for better observability
            error!(
                handler = %effective_name,
                stack_size_bytes = stack_size,
                error = %e,
                "Critical: Failed to spawn typed handler coroutine - handler will be unavailable"
            );
            // This panic is intentional: if we can't spawn the handler coroutine, the service cannot function.
            // The handler will be unavailable, so panicking during initialization is appropriate.
            panic!(
                "Failed to spawn typed handler coroutine for '{}': {}. Stack size: {} bytes. \
                For handler stacks set x-brrtrouter-stack-size in the spec or BRRTR_STACK_SIZE__<HANDLER>; \
                BRRTR_STACK_MAX_BYTES caps either.",
                effective_name, e, stack_size
            );
        }
    }
}

/// Typed request data passed to a Handler
///
/// Contains the HTTP metadata (method, path, params) along with the typed
/// request data that has been validated and converted from the raw HandlerRequest.
#[derive(Debug, Clone)]
pub struct TypedHandlerRequest<T> {
    /// HTTP method
    pub method: Method,
    /// Request path
    pub path: SharedStr,
    /// Handler name
    pub handler_name: SharedStr,
    /// Path parameters extracted from URL
    pub path_params: Params,
    /// Query string parameters
    pub query_params: Params,
    /// Typed request data (validated and converted)
    pub data: T,
    /// Decoded JWT claims when the route required authentication (BR-2).
    pub jwt_claims: Option<serde_json::Value>,
}

impl<T> TypedHandlerRequest<T> {
    /// A typed request with no parameters and no claims: what a test hands a handler.
    ///
    /// A struct literal names every field and its type, so it stops compiling when a field is
    /// added or changes type; a request built here, and filled with the `with_` methods, does not.
    ///
    /// ```
    /// use brrtrouter::typed::TypedHandlerRequest;
    /// use http::Method;
    ///
    /// struct GetPet {
    ///     id: u64,
    /// }
    ///
    /// let req = TypedHandlerRequest::new(Method::GET, "/pets/{id}", "get_pet", GetPet { id: 42 })
    ///     .with_path_params([("id", "42")])
    ///     .with_query_params([("verbose", "true")]);
    /// assert_eq!(req.path, "/pets/{id}");
    /// assert_eq!(req.path_params.get("id").map(|v| v.as_str()), Some("42"));
    /// assert_eq!(req.data.id, 42);
    /// assert!(req.jwt_claims.is_none());
    /// ```
    pub fn new(
        method: Method,
        path: impl Into<SharedStr>,
        handler_name: impl Into<SharedStr>,
        data: T,
    ) -> Self {
        Self {
            method,
            path: path.into(),
            handler_name: handler_name.into(),
            path_params: Params::new(),
            query_params: Params::new(),
            data,
            jwt_claims: None,
        }
    }

    /// The path parameters: a [`Params`], a `HashMap<String, String>`, or an array of pairs.
    #[must_use]
    pub fn with_path_params(mut self, params: impl Into<Params>) -> Self {
        self.path_params = params.into();
        self
    }

    /// The query parameters: a [`Params`], a `HashMap<String, String>`, or an array of pairs.
    #[must_use]
    pub fn with_query_params(mut self, params: impl Into<Params>) -> Self {
        self.query_params = params.into();
        self
    }

    /// The decoded JWT claims, as the security stage leaves them.
    #[must_use]
    pub fn with_jwt_claims(mut self, claims: serde_json::Value) -> Self {
        self.jwt_claims = Some(claims);
        self
    }
}

impl<T> TypedHandlerFor<T> for TypedHandlerRequest<T>
where
    T: TryFrom<HandlerRequest, Error = anyhow::Error>,
{
    fn from_handler(mut req: HandlerRequest) -> Result<TypedHandlerRequest<T>> {
        // Metadata first, then the request itself converts by value (no deep copy).
        let jwt_claims = req.jwt_claims.take();
        let method = req.method.clone();
        let path = req.path.clone();
        let handler_name = req.handler_name.clone();
        // The request's own vectors, shared: no map, no copy of a name or a value.
        let path_params = Params::from(req.path_params.clone());
        let query_params = Params::from(req.query_params.clone());
        let data = T::try_from(req)?;

        Ok(TypedHandlerRequest {
            method,
            path,
            handler_name,
            path_params,
            query_params,
            data,
            jwt_claims,
        })
    }
}

impl Dispatcher {
    /// Register a typed handler that converts [`HandlerRequest`] into the handler's
    /// associated request type using `TryFrom`.
    ///
    /// This spawns a coroutine that automatically validates incoming requests against
    /// the handler's expected type and converts them. Invalid requests receive a 400
    /// Bad Request response automatically.
    ///
    /// # Safety
    ///
    /// This function is marked unsafe because it internally calls `spawn_typed()` which
    /// uses `may::coroutine::Builder::spawn()`. The unsafety comes from the coroutine
    /// runtime's requirements.
    ///
    /// The caller must ensure the May coroutine runtime is properly initialized.
    ///
    /// # Handler Requirements
    ///
    /// The handler must:
    /// - Implement the `Handler` trait with typed request/response types
    /// - Be safe to execute in a concurrent context
    /// - Avoid long-running synchronous operations
    pub unsafe fn register_typed<H>(&mut self, name: &str, handler: H)
    where
        H: Handler + Send + 'static,
    {
        let name = name.to_string();

        // Check if we're replacing an existing handler
        if let Some(old_sender) = self.handlers.remove(&name) {
            // Drop the old sender to close its channel and stop the old coroutine
            drop(old_sender);
            eprintln!(
                "Warning: Replacing existing typed handler '{}' - old coroutine will exit",
                name
            );
        }

        // Also clean up any existing worker pool for this handler to prevent resource leaks
        if let Some(old_pool) = self.worker_pools.remove(&name) {
            drop(old_pool);
        }

        // Named (logs, per-handler BRRTR_STACK_SIZE__<NAME>, stack metrics), same default size as spawn_typed.
        let tx = spawn_typed_with_stack_size_and_name(handler, 0x8000, Some(&name));
        self.handlers.insert(name, tx);
    }

    /// Register a typed handler with a custom stack size that converts [`HandlerRequest`] into
    /// the handler's associated request type using `TryFrom`.
    ///
    /// This spawns a coroutine with the specified stack size that automatically validates
    /// incoming requests against the handler's expected type and converts them. Invalid
    /// requests receive a 400 Bad Request response automatically.
    ///
    /// # Safety
    ///
    /// This function is marked unsafe because it internally calls `spawn_typed_with_stack_size()`
    /// which uses `may::coroutine::Builder::spawn()`. The unsafety comes from the coroutine
    /// runtime's requirements.
    ///
    /// The caller must ensure the May coroutine runtime is properly initialized.
    ///
    /// # Arguments
    ///
    /// * `name` - Handler name for registration
    /// * `handler` - The handler implementation
    /// * `stack_size_bytes` - Recommended stack size in bytes
    ///
    /// # Handler Requirements
    ///
    /// The handler must:
    /// - Implement the `Handler` trait with typed request/response types
    /// - Be safe to execute in a concurrent context
    /// - Avoid long-running synchronous operations
    pub unsafe fn register_typed_with_stack_size<H>(
        &mut self,
        name: &str,
        handler: H,
        stack_size_bytes: usize,
    ) where
        H: Handler + Send + 'static,
    {
        let name = name.to_string();

        // Check if we're replacing an existing handler
        if let Some(old_sender) = self.handlers.remove(&name) {
            // Drop the old sender to close its channel and stop the old coroutine
            drop(old_sender);
            eprintln!(
                "Warning: Replacing existing typed handler '{}' - old coroutine will exit",
                name
            );
        }

        // Also clean up any existing worker pool for this handler to prevent resource leaks
        if let Some(old_pool) = self.worker_pools.remove(&name) {
            drop(old_pool);
        }

        // Use the internal function with handler name for per-handler env var support
        let tx = spawn_typed_with_stack_size_and_name(handler, stack_size_bytes, Some(&name));
        self.handlers.insert(name, tx);
    }

    /// Register a typed handler with a worker pool for parallel request processing
    ///
    /// This creates a pool of N worker coroutines (configured via environment variables)
    /// with a bounded queue. When the queue is full, backpressure is applied according
    /// to the configured mode (block or shed).
    ///
    /// # Safety
    ///
    /// This function is marked unsafe because it spawns coroutines. The caller must ensure
    /// the May coroutine runtime is properly initialized.
    ///
    /// # Configuration
    ///
    /// The worker pool behavior is configured via environment variables:
    /// - `BRRTR_HANDLER_WORKERS`: Number of worker coroutines (default: 4)
    /// - `BRRTR_HANDLER_QUEUE_BOUND`: Maximum queue depth (default: 1024)
    /// - `BRRTR_BACKPRESSURE_MODE`: "block" or "shed" (default: "block")
    /// - `BRRTR_BACKPRESSURE_TIMEOUT_MS`: Timeout for block mode (default: 50ms)
    pub unsafe fn register_typed_with_pool<H>(&mut self, name: &str, handler: H)
    where
        H: Handler + Send + 'static + Clone,
    {
        use crate::worker_pool::WorkerPoolConfig;

        let config = WorkerPoolConfig::from_env();

        // Create a closure that wraps the typed handler
        let handler_fn = move |req: HandlerRequest| {
            let handler = handler.clone();
            let reply_tx = req.reply_tx.clone();
            let request_id = req.request_id;

            // Take what the typed request needs, then convert the request itself (by value:
            // no copy of its body, headers or claims).
            let mut req = req;
            let jwt_claims = req.jwt_claims.take();
            let method = req.method.clone();
            let path = req.path.clone();
            let handler_name = req.handler_name.clone();
            // The request's own vectors, shared: no map, no copy of a name or a value.
            let path_params = Params::from(req.path_params.clone());
            let query_params = Params::from(req.query_params.clone());
            let data = match H::Request::try_from(req) {
                Ok(v) => v,
                Err(err) => {
                    let _ = reply_tx.send(Box::new(HandlerResponse::error(
                        400,
                        &format!("Invalid request data: {}", err),
                    )));
                    return;
                }
            };

            let typed_req = TypedHandlerRequest {
                method,
                path,
                handler_name,
                path_params,
                query_params,
                data,
                jwt_claims,
            };

            // Call the handler
            let result = handler.handle(typed_req);

            let response = typed_handler_output_to_response(result, Some(&request_id));
            let _ = reply_tx.send(Box::new(response));
        };

        self.register_handler_with_pool_config(name, handler_fn, config);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // These tests manipulate process-global environment variables, so they must be serialized.
    // Use a mutex to ensure only one env-var-manipulating test runs at a time.
    use crate::handler_stack::STACK_ENV_LOCK as ENV_MUTEX;

    /// Helper to clean all stack size env vars
    fn clean_stack_env_vars(handler_name: &str) {
        let env_var_name = format!("BRRTR_STACK_SIZE__{}", handler_name.to_uppercase());
        std::env::remove_var(&env_var_name);
        std::env::remove_var("BRRTR_STACK_SIZE");
        std::env::remove_var("BRRTR_STACK_MIN_BYTES");
        std::env::remove_var("BRRTR_STACK_MAX_BYTES");
    }

    #[test]
    fn test_get_stack_size_with_per_handler_override() {
        let _guard = ENV_MUTEX.lock().unwrap();
        let handler = "per_handler_test";
        clean_stack_env_vars(handler);

        // Set per-handler override
        std::env::set_var("BRRTR_STACK_SIZE__PER_HANDLER_TEST", "32768");

        let stack_size = get_stack_size_with_overrides(handler, 16384);
        assert_eq!(stack_size, 32768);

        clean_stack_env_vars(handler);
    }

    #[test]
    fn test_get_stack_size_ignores_runtime_stack_env() {
        let _guard = ENV_MUTEX.lock().unwrap();
        let handler = "global_override_test";
        clean_stack_env_vars(handler);

        // BRRTR_STACK_SIZE sizes may's own coroutines, not handlers (crate::handler_stack)
        std::env::set_var("BRRTR_STACK_SIZE", "49152");

        let stack_size = get_stack_size_with_overrides(handler, 16384);
        assert_eq!(stack_size, crate::handler_stack::FALLBACK);

        clean_stack_env_vars(handler);
    }

    #[test]
    fn test_get_stack_size_per_handler_takes_precedence() {
        let _guard = ENV_MUTEX.lock().unwrap();
        let handler = "precedence_test";
        clean_stack_env_vars(handler);

        // Set both overrides
        std::env::set_var("BRRTR_STACK_SIZE__PRECEDENCE_TEST", "32768");
        std::env::set_var("BRRTR_STACK_SIZE", "49152");

        let stack_size = get_stack_size_with_overrides(handler, 16384);
        // Per-handler should take precedence
        assert_eq!(stack_size, 32768);

        clean_stack_env_vars(handler);
    }

    #[test]
    fn test_get_stack_size_with_hex_format() {
        let _guard = ENV_MUTEX.lock().unwrap();
        let handler = "hex_format_test";
        clean_stack_env_vars(handler);

        // Test hex format
        std::env::set_var("BRRTR_STACK_SIZE__HEX_FORMAT_TEST", "0x10000");

        let stack_size = get_stack_size_with_overrides(handler, 16384);
        assert_eq!(stack_size, 65536);

        clean_stack_env_vars(handler);
    }

    #[test]
    fn test_get_stack_size_clamping() {
        let _guard = ENV_MUTEX.lock().unwrap();
        let handler = "clamping_test";
        clean_stack_env_vars(handler);

        // Set custom min/max
        std::env::set_var("BRRTR_STACK_MIN_BYTES", "32768");
        std::env::set_var("BRRTR_STACK_MAX_BYTES", "65536");

        // Test clamping to min
        std::env::set_var("BRRTR_STACK_SIZE__CLAMPING_TEST", "16384");
        let stack_size = get_stack_size_with_overrides(handler, 16384);
        assert_eq!(stack_size, 32768);

        // Test clamping to max
        std::env::set_var("BRRTR_STACK_SIZE__CLAMPING_TEST", "131072");
        let stack_size = get_stack_size_with_overrides(handler, 131072);
        assert_eq!(stack_size, 65536);

        clean_stack_env_vars(handler);
    }

    #[test]
    fn test_get_stack_size_no_override() {
        let _guard = ENV_MUTEX.lock().unwrap();
        let handler = "no_override_test";
        clean_stack_env_vars(handler);

        // No explicit size: the fallback (crate::handler_stack::FALLBACK), or a larger estimate
        let stack_size = get_stack_size_with_overrides(handler, 16384);
        assert_eq!(stack_size, crate::handler_stack::FALLBACK);

        clean_stack_env_vars(handler);
    }

    #[test]
    fn test_typed_handler_output_serializable_default_200() {
        #[derive(serde::Serialize)]
        struct Dto {
            n: i32,
        }
        let hr = typed_handler_output_to_response(Dto { n: 7 }, None);
        assert_eq!(hr.status, 200);
        assert_eq!(hr.body["n"], 7);
    }

    #[test]
    fn test_http_json_preserves_non_200_status() {
        #[derive(serde::Serialize)]
        struct E {
            msg: &'static str,
        }
        let hr = typed_handler_output_to_response(HttpJson::new(404, E { msg: "gone" }), None);
        assert_eq!(hr.status, 404);
        assert_eq!(hr.body["msg"], "gone");
    }

    #[test]
    fn test_http_redirect_sets_location_header() {
        let hr = typed_handler_output_to_response(
            HttpRedirect::found("https://accounts.google.com/o/oauth2/v2/auth?state=abc"),
            None,
        );
        assert_eq!(hr.status, 302);
        assert_eq!(
            hr.get_header("location"),
            Some("https://accounts.google.com/o/oauth2/v2/auth?state=abc")
        );
    }

    #[test]
    fn test_http_json_201_json_value_body() {
        let hr = typed_handler_output_to_response(
            HttpJson::created(serde_json::json!({"id": "new"})),
            None,
        );
        assert_eq!(hr.status, 201);
        assert_eq!(hr.body["id"], "new");
    }

    /// P3 — typed 204 No Content.
    #[test]
    fn test_http_no_content_204() {
        let hr = typed_handler_output_to_response(HttpNoContent, None);
        assert_eq!(hr.status, 204);
        assert!(hr.body.is_null());
    }

    /// P2 — alternate statuses via HttpJson (201 + 404).
    #[test]
    fn test_http_json_alternate_statuses_p2() {
        let created = typed_handler_output_to_response(
            HttpJson::created(serde_json::json!({"id": "1"})),
            None,
        );
        assert_eq!(created.status, 201);
        let missing = typed_handler_output_to_response(
            HttpJson::not_found(serde_json::json!({"error": "missing"})),
            None,
        );
        assert_eq!(missing.status, 404);
    }
}
