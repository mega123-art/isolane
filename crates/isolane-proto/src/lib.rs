//! Generated Phase 1 wire types for the `isolane.v1` package.
//!
//! This crate contains the Protobuf schema and generated Prost/Tonic code only.
//! It deliberately does not depend on `isolane-core`: wire types and domain
//! types are separate, and conversion happens in the inward adapter layer.

/// Generated messages, enums and the `Isolane` service.
pub mod v1 {
    include!(concat!(env!("OUT_DIR"), "/isolane.v1.rs"));
}

pub use v1::*;

/// Re-export the generated service's HTTP/2 status type so the conversion layer
/// can name an API code without adding a direct `tonic` dependency.
pub use tonic;

/// Re-export the well-known-type crate used by generated fields.
pub use prost_types;
