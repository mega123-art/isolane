//! Isolane core domain model.
//!
//! Validated domain types for sandboxes, workloads and the committed lifecycle
//! transition relation. Every public type is built through a validating
//! constructor, so invalid values cannot be represented.
//!
//! This crate has no dependencies. It must not gain backend, transport,
//! storage or async-runtime dependencies; `scripts/check-architecture.py`
//! enforces that boundary. The type rules are recorded in
//! `docs/domain-model.md` and the lifecycle in `docs/sandbox-state-machine.md`.

pub mod domain;

pub use domain::*;

#[cfg(test)]
mod tests;
