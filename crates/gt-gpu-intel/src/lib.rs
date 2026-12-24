//! Intel GPU backend: the generic backend with what Intel's control library
//! adds to it ("Intel GPUs" in `docs/ARCHITECTURE.md`).
//!
//! Read-only: nothing is set through the library, and none of its functions
//! that set anything is looked up.

pub mod backend;
pub mod igcl;
pub mod readings;

pub use backend::{open_all, IntelBackend};
