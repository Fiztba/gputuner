//! The method that gives a program's frame times ("Milestone 5: the
//! overlay" in `docs/ARCHITECTURE.md`).
//!
//! A client asks for one program, a few times a second, for as long as it
//! wants to know: the service measures while it is asked and stops soon
//! after. Each answer holds the frames since the one before.

use serde::{Deserialize, Serialize};

use super::{Method, MethodSpec};

method_spec!(/** `get_frames`. */ GetFrames, "get_frames", GetFramesParams, GetFramesResult);

/// Parameters of `get_frames`. Open to every client, for programs of the
/// client's own Windows session.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetFramesParams {
    /// The program's process id.
    pub pid: u32,
    /// `series` of the answer before; 0, or absent, at first.
    #[serde(default)]
    pub series: u32,
    /// `next` of the answer before; 0, or absent, at first.
    #[serde(default)]
    pub after: u64,
}

/// Result of `get_frames`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GetFramesResult {
    /// Which of the program's pictures the frames are of; 0 while none has
    /// been seen. When it changes, the client begins afresh.
    pub series: u32,
    /// What to send as `after` with the next question.
    pub next: u64,
    /// The frame times, oldest first, in microseconds.
    pub frames_us: Vec<u32>,
    /// How many of Windows' events were lost since the measuring began: with
    /// any, a frame time may be of two frames.
    pub lost: u64,
}
