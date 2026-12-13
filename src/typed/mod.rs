//! # Typed Module
//!
//! The typed module provides type-safe request and response handling for BRRTRouter handlers.
//! It enables automatic deserialization of request data into strongly-typed Rust structs
//! and serialization of responses.
//!
//! ## Overview
//!
//! Instead of working with raw `HandlerRequest` and `HandlerResponse` types, handlers can
//! use typed structs that automatically convert to/from the wire format. This provides:
//!
//! - **Type Safety** - Compile-time checking of request/response structures
//! - **Automatic Conversion** - Derive macros handle serialization/deserialization
//! - **Better IDE Support** - Full autocomplete and type checking in handlers
//! - **Validation** - Type constraints enforce valid data at the type level
//!
//! ## Usage
//!
//! Define typed request and response structs:
//!
//! ```rust
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Deserialize)]
//! struct GetPetRequest {
//!     pet_id: String,
//! }
//!
//! #[derive(Serialize)]
//! struct GetPetResponse {
//!     id: String,
//!     name: String,
//!     species: String,
//! }
//! ```
//!
//! Use them in handlers with automatic conversion:
//!
//! ```rust,ignore
//! fn get_pet(req: GetPetRequest) -> GetPetResponse {
//!     GetPetResponse {
//!         id: req.pet_id.clone(),
//!         name: "Fluffy".to_string(),
//!         species: "Cat".to_string(),
//!     }
//! }
//! ```
//!
//! ## Code Generation
//!
//! The BRRTRouter generator automatically creates typed request/response structs
//! from your OpenAPI schemas, so you get type-safe handlers without manual struct definitions.
//!
//! ## Benefits
//!
//! Typed handlers provide several advantages over raw handlers:
//!
//! - No manual JSON parsing or serialization
//! - Compile-time verification of field names and types
//! - Automatic parameter extraction from path/query/body
//! - Built-in validation through type constraints
//! - Cleaner, more readable handler code
//!
//! ## REST status codes (non-200)
//!
//! Handler return types implement [`HandlerResponseOutput`]. Types that implement [`serde::Serialize`]
//! are sent as **HTTP 200** with a JSON body. Use [`HttpJson`] for an explicit status (e.g. **201**, **404**),
//! [`HttpNoContent`] for **204**, or [`HttpFile`] for binary downloads (Epic 13.4) — without panicking.
//! See `docs/PRD_TYPED_HANDLER_HTTP_STATUS.md` and `docs/multipart.md`.

mod core;
mod params;

pub use core::*;
pub use params::Params;
