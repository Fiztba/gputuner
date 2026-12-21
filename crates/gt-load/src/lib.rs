//! The load a test of a tune runs on the GPU (`docs/ARCHITECTURE.md`,
//! "Milestone 3: validation").
//!
//! It keeps the GPU busy with work whose answers are known, and says when
//! one is wrong. It is a program of its own because it runs inside the
//! graphics driver's libraries while a tune is tried on them: a fault there
//! must not take the service or the window down. It changes no setting of
//! the GPU, needs no rights and draws nothing.

#![warn(missing_docs)]

pub mod answer;
pub mod args;
pub mod device;
pub mod gpu;
pub mod plan;
pub mod run;
pub mod sizing;
