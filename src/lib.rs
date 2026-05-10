//! Library entry point for `cargo-dry`.
//!
//! The binary at `src/main.rs` is the user-facing entry point; this
//! library exists so integration tests (and, later, other consumers)
//! can reuse the scanning and candidate-collection primitives without
//! shelling out to the compiled binary.

pub mod cluster;
pub mod collect;
pub mod debt;
pub mod fingerprint;
pub mod normalize;
pub mod report;
pub mod scan;
pub mod similarity;
