//! What the run needs of a GPU, and nothing of how it is reached. The real
//! one is [`crate::gpu::Gpu`]; the tests of the run have one that answers
//! wrongly, falls silent or disappears when it is told to.

use thiserror::Error;

use crate::sizing::Shape;

/// Bytes one group of the memory work covers (`shaders/memory.hlsl`).
pub const GROUP_BYTES: u64 = 16 * 1024;

/// A shader of the load.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kernel {
    /// `integers.hlsl`
    Integers,
    /// `floats.hlsl`
    Floats,
    /// `floats.hlsl` again, on a few units only.
    Narrow,
    /// `memory.hlsl`, `write`
    MemoryWrite,
    /// `memory.hlsl`, `check`
    MemoryCheck,
}

/// One submission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ask {
    /// The shader.
    pub kernel: Kernel,
    /// Makes its work different from the last one's.
    pub seed: u32,
    /// How long each group works.
    pub rounds: u32,
    /// The answer every group has to come to; not used by the memory work.
    pub expected: u32,
    /// Its groups.
    pub shape: Shape,
    /// Memory: which buffer.
    pub buffer: usize,
    /// Memory: the first group's place in the buffer.
    pub first: u32,
    /// Memory: zero, or all ones for the opposite pattern.
    pub flip: u32,
}

/// What came back from one submission.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Found {
    /// How many answers were wrong.
    pub wrong: u32,
    /// How many groups did their work.
    pub done: u32,
    /// Where the first wrong answer was: a group, or a byte offset.
    pub place: u32,
    /// What the first wrong answer was.
    pub got: u32,
    /// What it should have been.
    pub should: u32,
    /// How long the GPU worked on it, by the GPU's own clock.
    pub took_ms: f64,
}

/// Why the GPU can no longer be used.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Trouble {
    /// The device is gone: Windows reset the driver, or the GPU left.
    #[error("the GPU stopped responding and its driver was reset, or the GPU was removed ({reason})")]
    Lost {
        /// `GetDeviceRemovedReason`, by name.
        reason: String,
    },
    /// A submission did not come back, and Windows did not step in.
    #[error("the GPU has not answered for {seconds} seconds")]
    Silent {
        /// How long it was waited for.
        seconds: u64,
    },
    /// A call failed with the device still there.
    #[error("{call} failed with {code:#010X}")]
    Call {
        /// The call.
        call: &'static str,
        /// Its result.
        code: u32,
    },
}

/// A GPU that takes submissions and answers them in order.
pub trait Device {
    /// How many groups of the memory work each buffer holds.
    fn buffers(&self) -> &[u32];

    /// Hands a submission to the GPU. At most [`Device::depth`] may be under
    /// way.
    fn submit(&mut self, ask: &Ask) -> Result<(), Trouble>;

    /// Waits for the oldest submission under way and reads what it found.
    fn collect(&mut self) -> Result<Found, Trouble>;

    /// How many submissions may be under way at once.
    fn depth(&self) -> usize;
}
