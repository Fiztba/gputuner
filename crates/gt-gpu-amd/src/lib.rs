//! AMD GPU backend: the generic backend with what AMD's ADLX library adds to
//! it ("AMD GPUs" in `docs/ARCHITECTURE.md`).
//!
//! Read-only: none of the library's functions that change anything is
//! called. Not tried on hardware.

pub mod adlx;
pub mod backend;
pub mod readings;

pub use backend::{open_all, AmdBackend};
