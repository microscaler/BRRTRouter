use super::SecurityRequirement;
use http::Method;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;

/// Location where a parameter can be found in an HTTP request
///
/// Corresponds to the OpenAPI `in` field for parameters.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParameterLocation {
    /// Path parameter (e.g., `/users/{id}`)
    Path,
    /// Query string parameter (e.g., `?limit=10`)
    Query,
    /// HTTP header parameter
    Header,
    /// Cookie parameter
    Cookie,
}

/// Serialization style for parameters as defined by OpenAPI
///
/// Determines how arrays and objects are serialized in different parameter locations.
/// See: <https://spec.openapis.org/oas/v3.1.0#style-values>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParameterStyle {
    /// Path-style parameters (e.g., `;color=blue;color=green`)
    Matrix,
    /// Label-style parameters with dot prefix (e.g., `.blue.green`)
    Label,
    /// Form-style parameters (default for query, e.g., `color=blue&color=green`)
    Form,
    /// Simple-style parameters (default for path/header, e.g., `blue,green`)
    Simple,
    /// Space-delimited parameters (e.g., `blue green`)
    SpaceDelimited,
    /// Pipe-delimited parameters (e.g., `blue|green`)
    PipeDelimited,
    /// Deep object parameters for complex objects (e.g., `color[R]=100&color[G]=200`)
    DeepObject,
}

/// Convert from `oas3` crate's `ParameterStyle` to BRRTRouter's enum
///
/// Maps OpenAPI 3.x parameter style definitions from the `oas3` parser
/// to BRRTRouter's internal representation.
///
/// # OpenAPI Parameter Styles
///
/// Different encoding styles for parameter values:
/// - **Simple**: Comma-separated (default for path/header)
/// - **Form**: Ampersand-separated (default for query/cookie)
/// - **Matrix**: Semicolon-prefixed (path only)
/// - **Label**: Dot-prefixed (path only)
/// - **SpaceDelimited**: Space-separated arrays
/// - **PipeDelimited**: Pipe-separated arrays
/// - **DeepObject**: Nested objects as `key[subkey]=value`
impl From<oas3::spec::ParameterStyle> for ParameterStyle {
    /// Convert `oas3::spec::ParameterStyle` to `ParameterStyle`
    ///
    /// # Arguments
    ///
    /// * `style` - Parameter style from parsed OpenAPI spec
    ///
    /// # Returns
    ///
    /// Equivalent BRRTRouter `ParameterStyle` enum variant
    fn from(style: oas3::spec::ParameterStyle) -> Self {
        use oas3::spec::ParameterStyle as PS;
        match style {
            PS::Matrix => ParameterStyle::Matrix,
            PS::Label => ParameterStyle::Label,
            PS::Form => ParameterStyle::Form,
            PS::Simple => ParameterStyle::Simple,
            PS::SpaceDelimited => ParameterStyle::SpaceDelimited,
            PS::PipeDelimited => ParameterStyle::PipeDelimited,
            PS::DeepObject => ParameterStyle::DeepObject,
        }
    }
}

/// Display implementation for `ParameterStyle`
///
/// Formats the parameter style as a human-readable string for logging,
/// error messages, and debugging output.
///
/// # Output Format
///
/// Returns the enum variant name as-is: "Matrix", "Label", "Form", etc.
///
/// # Usage
///
/// ```rust
/// use brrtrouter::spec::ParameterStyle;
///
/// let style = ParameterStyle::Form;
/// println!("Style: {}", style); // "Style: Form"
/// ```
impl std::fmt::Display for ParameterStyle {
    /// Format the parameter style as a string
    ///
    /// # Arguments
    ///
    /// * `f` - Formatter to write the output
    ///
    /// # Returns
    ///
    /// `Ok(())` if formatting succeeds, `Err` otherwise
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            ParameterStyle::Matrix => "Matrix",
            ParameterStyle::Label => "Label",
            ParameterStyle::Form => "Form",
            ParameterStyle::Simple => "Simple",
            ParameterStyle::SpaceDelimited => "SpaceDelimited",
            ParameterStyle::PipeDelimited => "PipeDelimited",
            ParameterStyle::DeepObject => "DeepObject",
        };
        write!(f, "{s}")
    }
}

/// Display implementation for `ParameterLocation`
///
/// Formats the parameter location as a human-readable string for logging,
/// error messages, and validation output.
///
/// # Output Format
///
/// Returns the enum variant name: "Path", "Query", "Header", "Cookie"
///
/// # Usage
///
/// ```rust
/// use brrtrouter::spec::ParameterLocation;
///
/// let loc = ParameterLocation::Query;
/// println!("Location: {}", loc); // "Location: Query"
/// ```
impl std::fmt::Display for ParameterLocation {
    /// Format the parameter location as a string
    ///
    /// # Arguments
    ///
    /// * `f` - Formatter to write the output
    ///
    /// # Returns
    ///
    /// `Ok(())` if formatting succeeds, `Err` otherwise
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ParameterLocation::Path => write!(f, "Path"),
            ParameterLocation::Query => write!(f, "Query"),
            ParameterLocation::Header => write!(f, "Header"),
            ParameterLocation::Cookie => write!(f, "Cookie"),
        }
    }
}

/// Convert from `oas3` crate's `ParameterIn` to BRRTRouter's enum
///
/// Maps OpenAPI 3.x parameter location definitions from the `oas3` parser
/// to BRRTRouter's internal representation.
///
/// # OpenAPI Parameter Locations
///
/// Parameters can appear in different parts of the request:
/// - **Path**: URL path segments (`/users/{id}`)
/// - **Query**: URL query string (`/users?id=123`)
/// - **Header**: HTTP headers (`Authorization: Bearer token`)
/// - **Cookie**: HTTP cookies (`session=abc123`)
///
/// # Usage
///
/// ```rust
/// use brrtrouter::spec::ParameterLocation;
///
/// let oas_param = oas3::spec::ParameterIn::Query;
/// let loc: ParameterLocation = oas_param.into();
/// ```
impl From<oas3::spec::ParameterIn> for ParameterLocation {
    /// Convert `oas3::spec::ParameterIn` to `ParameterLocation`
    ///
    /// # Arguments
    ///
    /// * `loc` - Parameter location from parsed OpenAPI spec
    ///
    /// # Returns
    ///
    /// Equivalent BRRTRouter `ParameterLocation` enum variant
    fn from(loc: oas3::spec::ParameterIn) -> Self {
        match loc {
            oas3::spec::ParameterIn::Path => ParameterLocation::Path,
            oas3::spec::ParameterIn::Query => ParameterLocation::Query,
            oas3::spec::ParameterIn::Header => ParameterLocation::Header,
            oas3::spec::ParameterIn::Cookie => ParameterLocation::Cookie,
        }
    }
}

/// Metadata for a single API route derived from an OpenAPI operation
///
/// Contains all information needed to generate handlers, validate requests/responses,
/// and register the route with the dispatcher.
///
/// # JSF Optimization (P0-2)
///
/// `path_pattern` and `handler_name` use `Arc<str>` instead of `String` because:
/// - These values are static (known at startup from the OpenAPI spec)
/// - `Arc::clone()` is O(1) atomic increment vs O(n) string copy
/// - They are frequently cloned in the request hot path
#[derive(Debug, Clone)]
pub struct RouteMeta {
    /// HTTP method (GET, POST, PUT, DELETE, etc.)
    pub method: Method,
    /// Path pattern with parameter placeholders (e.g., `/users/{id}`)
    /// Uses `Arc<str>` for O(1) cloning in the hot path (JSF P0-2)
    pub path_pattern: Arc<str>,
    /// Generated handler function name
    /// Uses `Arc<str>` for O(1) cloning in the hot path (JSF P0-2)
    pub handler_name: Arc<str>,
    /// Parameters extracted from path, query, headers, and cookies
    pub parameters: Vec<ParameterMeta>,
    /// JSON Schema for request body validation (parsed from `application/json` media type)
    pub request_schema: Option<Value>,
    /// Whether the request body is required
    pub request_body_required: bool,
    /// Content types declared in the operation's `requestBody.content` map
    /// (e.g. `["application/json", "multipart/form-data"]`). Used to enforce 415
    /// Unsupported Media Type when the request's `Content-Type` is not declared.
    /// Empty means no `requestBody` was declared on the operation.
    pub request_content_types: Vec<String>,
    /// JSON Schema for response body validation
    pub response_schema: Option<Value>,
    /// Example response data from OpenAPI spec
    pub example: Option<Value>,
    /// All possible responses by status code and content type
    pub responses: Responses,
    /// Security requirements for this route (API keys, JWT, OAuth2, etc.)
    pub security: Vec<SecurityRequirement>,
    /// Example name used in generated code
    pub example_name: String,
    /// Project slug for file naming
    pub project_slug: String,
    /// Output directory for generated files
    pub output_dir: PathBuf,
    /// Base path prefix for the API
    pub base_path: String,
    /// Whether this route uses Server-Sent Events
    pub sse: bool,
    /// Estimated request body size in bytes (derived from OpenAPI schema)
    /// Used as fallback when Content-Length header is not available
    pub estimated_request_body_bytes: Option<usize>,
    /// Vendor extension override for stack size (x-brrtrouter-stack-size)
    pub x_brrtrouter_stack_size: Option<usize>,
    /// Per-route handler wait deadline in ms (`x-brrtrouter-deadline-ms`, Epic 13.6).
    /// Combined with the global ceiling via [`crate::dispatcher::resolve_deadline`].
    pub x_brrtrouter_deadline_ms: Option<u64>,
    /// Route-specific CORS policy from OpenAPI `x-cors` extension
    /// Determines how CORS should be handled for this route:
    /// - `Inherit`: Use global CORS configuration (default)
    /// - `Disabled`: Disable CORS for this route (no CORS headers)
    /// - `Custom(config)`: Use route-specific CORS configuration
    pub cors_policy: crate::middleware::RouteCorsPolicy,
    /// Upstream microservice name derived from the x-service extension
    pub x_service: Option<String>,
    /// Upstream target path derived from the x-brrtrouter-downstream-path extension
    pub x_brrtrouter_downstream_path: Option<String>,
    /// Tri-state impl lifecycle marker from OpenAPI `x-brrtrouter-impl`.
    /// `Some(true)` ⇒ real impl controller required; `Some(false)` ⇒ gen stub only;
    /// `None` ⇒ legacy (warn if impl file exists on disk).
    pub x_brrtrouter_impl: Option<bool>,
    /// `x-brrtrouter-validate-response: true`: this operation's responses are always checked against
    /// their schema, whatever `BRRTR_RESPONSE_VALIDATION` says (ADR 006 §1). For contract-critical
    /// routes in an environment that samples.
    pub validate_proxied_response: bool,
}

impl RouteMeta {
    /// Get the content type for a specific HTTP status code response
    ///
    /// Returns the first content type defined for the given status code
    /// (typically `application/json`).
    pub fn content_type_for(&self, status: u16) -> Option<String> {
        self.content_type_str_for(status).map(str::to_owned)
    }

    /// [`Self::content_type_for`] without the copy: the content type as the route holds it.
    pub fn content_type_str_for(&self, status: u16) -> Option<&str> {
        self.responses
            .get(&status)
            .and_then(|m| m.keys().next())
            .map(String::as_str)
    }

    /// True when codegen should emit `HttpJson<Response>` for this operation.
    ///
    /// Triggered when the OpenAPI operation declares at least one **non-2xx**
    /// response with an `application/json` body schema (BR-3). Runtime validation
    /// already compiles those schemas; typed handlers need `HttpJson` to return
    /// matching status codes without panicking.
    pub fn needs_http_json_return_type(&self) -> bool {
        if self.sse {
            return false;
        }
        self.responses.iter().any(|(status, content_types)| {
            !(200..300).contains(status)
                && content_types
                    .get("application/json")
                    .and_then(|spec| spec.schema.as_ref())
                    .is_some()
        })
    }

    /// 2xx statuses that declare an `application/json` schema (sorted).
    ///
    /// Epic 13.9 — used to decide multi-status success enums.
    #[must_use]
    pub fn json_success_statuses(&self) -> Vec<u16> {
        let mut out: Vec<u16> = self
            .responses
            .iter()
            .filter(|(status, content_types)| {
                let status = **status;
                (200..300).contains(&status)
                    && status != 204
                    && content_types
                        .get("application/json")
                        .and_then(|spec| spec.schema.as_ref())
                        .is_some()
            })
            .map(|(s, _)| *s)
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// True when ≥2 JSON success statuses exist (e.g. 200+201) — emit `ApiResponse` enum.
    #[must_use]
    pub fn needs_multi_status_success_enum(&self) -> bool {
        !self.sse && self.json_success_statuses().len() >= 2
    }

    /// Primary success is HTTP 204 (no JSON body) — codegen returns [`crate::typed::HttpNoContent`].
    #[must_use]
    pub fn is_no_content_primary(&self) -> bool {
        if self.sse {
            return false;
        }
        self.responses.contains_key(&204)
            && !self
                .responses
                .keys()
                .any(|s| (200..300).contains(s) && *s != 204)
    }
}

#[cfg(test)]
mod multi_status_codegen_tests {
    use super::*;
    use http::Method;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::Arc;

    fn route_with_responses(responses: Responses) -> RouteMeta {
        RouteMeta {
            x_service: None,
            x_brrtrouter_downstream_path: None,
            x_brrtrouter_impl: None,
            validate_proxied_response: false,
            method: Method::GET,
            path_pattern: Arc::from("/x"),
            handler_name: Arc::from("x"),
            parameters: Vec::new(),
            request_schema: None,
            request_body_required: false,
            request_content_types: Vec::new(),
            response_schema: None,
            example: None,
            responses,
            security: Vec::new(),
            example_name: String::new(),
            project_slug: String::new(),
            output_dir: PathBuf::new(),
            base_path: String::new(),
            sse: false,
            estimated_request_body_bytes: None,
            x_brrtrouter_stack_size: None,
            x_brrtrouter_deadline_ms: None,
            cors_policy: crate::middleware::RouteCorsPolicy::Inherit,
        }
    }

    fn json_schema_resp() -> ResponseSpec {
        ResponseSpec {
            schema: Some(serde_json::json!({"type": "object"})),
            example: None,
        }
    }

    #[test]
    fn p1_200_plus_201_needs_multi_status_enum() {
        let mut responses = HashMap::new();
        let mut m200 = HashMap::new();
        m200.insert("application/json".into(), json_schema_resp());
        let mut m201 = HashMap::new();
        m201.insert("application/json".into(), json_schema_resp());
        responses.insert(200, m200);
        responses.insert(201, m201);
        let r = route_with_responses(responses);
        assert_eq!(r.json_success_statuses(), vec![200, 201]);
        assert!(r.needs_multi_status_success_enum());
        assert!(!r.is_no_content_primary());
    }

    #[test]
    fn p3_204_only_is_no_content_primary() {
        let mut responses = HashMap::new();
        responses.insert(204, HashMap::new());
        let r = route_with_responses(responses);
        assert!(r.is_no_content_primary());
        assert!(!r.needs_multi_status_success_enum());
    }

    #[test]
    fn p4_single_200_stays_simple() {
        let mut responses = HashMap::new();
        let mut m200 = HashMap::new();
        m200.insert("application/json".into(), json_schema_resp());
        responses.insert(200, m200);
        let r = route_with_responses(responses);
        assert_eq!(r.json_success_statuses(), vec![200]);
        assert!(!r.needs_multi_status_success_enum());
    }

    #[test]
    fn n2_empty_responses_no_panic() {
        let r = route_with_responses(HashMap::new());
        assert!(r.json_success_statuses().is_empty());
        assert!(!r.needs_multi_status_success_enum());
        assert!(!r.is_no_content_primary());
    }
}

/// Metadata for a single parameter in an API route
///
/// Extracted from OpenAPI parameter definitions and used for validation
/// and type generation.
#[derive(Debug, Clone)]
pub struct ParameterMeta {
    /// Parameter name
    pub name: String,
    /// Where the parameter appears in the request
    pub location: ParameterLocation,
    /// Whether the parameter is required
    pub required: bool,
    /// JSON Schema for parameter validation
    pub schema: Option<Value>,
    /// Serialization style (how arrays/objects are encoded)
    pub style: Option<ParameterStyle>,
    /// Whether to use exploded format for arrays/objects
    pub explode: Option<bool>,
}

/// Specification for a single response variant
///
/// Contains schema and example data for a specific HTTP status code and content type.
#[derive(Debug, Clone, PartialEq)]
pub struct ResponseSpec {
    /// JSON Schema for response body validation
    pub schema: Option<Value>,
    /// Example response data from OpenAPI spec
    pub example: Option<Value>,
}

/// Map of HTTP status codes to content types to response specifications
///
/// Example: `{ 200: { "application/json": ResponseSpec { ... } } }`
pub type Responses =
    std::collections::HashMap<u16, std::collections::HashMap<String, ResponseSpec>>;

#[cfg(test)]
mod pet_store_no_content_tests {
    #[test]
    fn delete_user_is_no_content_primary() {
        let (routes, _) = crate::spec::load_spec(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/examples/openapi.yaml"
        ))
        .unwrap();
        let r = routes
            .iter()
            .find(|x| x.handler_name.as_ref() == "delete_user")
            .expect("delete_user route");
        assert!(
            r.responses.contains_key(&204),
            "empty-content 204 must be retained in RouteMeta.responses"
        );
        assert!(r.is_no_content_primary());
        assert!(!r.needs_multi_status_success_enum());
    }
}
