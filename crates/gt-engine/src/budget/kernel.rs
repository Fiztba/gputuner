//! The work each thread of the calibration's load does ("The clamp, second
//! design: a standing cap": the load is made heavier): floating-point
//! multiply-adds over a small array of independent streams, with the widest
//! arithmetic the processor offers, chosen at run time.
//!
//! Three kernels share one body: one compiled for AVX-512 F, one for AVX2
//! with FMA, and a plain one with the build's baseline instructions. The
//! compiler turns the body's loop into vector instructions as wide as the
//! function it is compiled into allows. Each returns the sum of its
//! streams, so that its work is used and cannot be left out.
//!
//! Nothing here starts a thread or keeps a core busy by itself: the load
//! ([`super::load::ThreadLoad`]) runs a kernel on each of its threads.

use std::hint::black_box;

/// One of the load's kernels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kernel {
    /// 512-bit vectors with fused multiply-add (AVX-512 F and FMA).
    Avx512,
    /// 256-bit vectors with fused multiply-add (AVX2 and FMA).
    Avx2Fma,
    /// The build's baseline instructions.
    Plain,
}

impl Kernel {
    /// The widest kernel this processor runs.
    pub fn widest() -> Self {
        Self::available().into_iter().next().unwrap_or(Kernel::Plain)
    }

    /// Every kernel this processor runs, widest first, as the standard
    /// library detects the instruction sets at run time; `Plain` always.
    pub fn available() -> Vec<Self> {
        let mut kernels = Vec::new();
        if avx512() {
            kernels.push(Kernel::Avx512);
        }
        if avx2_fma() {
            kernels.push(Kernel::Avx2Fma);
        }
        kernels.push(Kernel::Plain);
        kernels
    }

    /// Runs `rounds` rounds of the kernel over `lanes` and returns the sum of
    /// the streams. A kernel the processor lacks runs as `Plain`.
    pub fn run(self, lanes: &mut Lanes, rounds: u32) -> f64 {
        #[cfg(target_arch = "x86_64")]
        {
            if self == Kernel::Avx512 && avx512() {
                // SAFETY: the processor has AVX-512 F and FMA, detected just
                // now, which is all `rounds_avx512` needs.
                return unsafe { rounds_avx512(lanes, rounds) };
            }
            if self == Kernel::Avx2Fma && avx2_fma() {
                // SAFETY: the processor has AVX2 and FMA, detected just now,
                // which is all `rounds_avx2` needs.
                return unsafe { rounds_avx2(lanes, rounds) };
            }
        }
        rounds_plain(lanes, rounds)
    }
}

fn avx512() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx512f") && std::arch::is_x86_feature_detected!("fma")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

fn avx2_fma() -> bool {
    #[cfg(target_arch = "x86_64")]
    {
        std::arch::is_x86_feature_detected!("avx2") && std::arch::is_x86_feature_detected!("fma")
    }
    #[cfg(not(target_arch = "x86_64"))]
    {
        false
    }
}

/// How many independent streams each thread keeps: several registers of the
/// widest vectors, so that the multiply-adds of one round do not wait for
/// each other, and few enough to stay in registers.
pub const LANES: usize = 64;

/// One thread's small array of streams.
#[derive(Debug, Clone)]
pub struct Lanes([f64; LANES]);

impl Lanes {
    /// Streams that start apart from each other, from `seed`.
    pub fn new(seed: u64) -> Self {
        let mut lanes = [0.0; LANES];
        for (index, lane) in lanes.iter_mut().enumerate() {
            // Small whole numbers, exact as f64.
            *lane = 1.0 + (seed as f64 + index as f64) * 1e-3;
        }
        Self(lanes)
    }
}

/// Each stream becomes `x * M + A`: it stays finite and settles near
/// `A / (1 - M)`, so no stream overflows or becomes subnormal.
const M: f64 = 0.999_999;
const A: f64 = 1e-6;

/// The body every kernel shares, inlined into each so that it is compiled
/// with that kernel's instruction set.
#[inline(always)]
fn rounds_body(lanes: &mut Lanes, rounds: u32) -> f64 {
    for _ in 0..rounds {
        for lane in lanes.0.iter_mut() {
            *lane = lane.mul_add(M, A);
        }
    }
    black_box(&mut lanes.0);
    lanes.0.iter().sum()
}

/// The kernel with 512-bit vectors.
///
/// # Safety
/// The processor must have AVX-512 F and FMA.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,fma")]
unsafe fn rounds_avx512(lanes: &mut Lanes, rounds: u32) -> f64 {
    rounds_body(lanes, rounds)
}

/// The kernel with 256-bit vectors.
///
/// # Safety
/// The processor must have AVX2 and FMA.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,fma")]
unsafe fn rounds_avx2(lanes: &mut Lanes, rounds: u32) -> f64 {
    rounds_body(lanes, rounds)
}

/// The kernel with the baseline instructions: a multiply and an add, since a
/// fused multiply-add without the instruction would be a slow library call.
fn rounds_plain(lanes: &mut Lanes, rounds: u32) -> f64 {
    for _ in 0..rounds {
        for lane in lanes.0.iter_mut() {
            *lane = *lane * M + A;
        }
    }
    black_box(&mut lanes.0);
    lanes.0.iter().sum()
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// Each kernel this machine has runs on this one thread for a few
    /// hundred rounds, far under 50 ms, and returns a finite sum, nearly the
    /// same for every kernel: the work is done and used.
    #[test]
    fn each_kernel_the_machine_has_runs_briefly_on_one_thread_and_agrees() {
        let started = Instant::now();
        let mut sums = Vec::new();
        for kernel in Kernel::available() {
            let mut lanes = Lanes::new(3);
            let sum = kernel.run(&mut lanes, 200);
            assert!(sum.is_finite() && sum > 0.0, "{kernel:?}: {sum}");
            sums.push(sum);
        }
        assert!(started.elapsed() < Duration::from_millis(50), "{:?}", started.elapsed());
        let first = sums[0];
        assert!(sums.iter().all(|sum| (sum - first).abs() < 1e-9 * first), "{sums:?}");
        assert_eq!(Kernel::available().last(), Some(&Kernel::Plain));
        assert_eq!(Kernel::available()[0], Kernel::widest());
    }
}
