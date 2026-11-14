//! Decoding of NVML's clocks-event-reasons mask into the vendor-neutral
//! limiter reasons.

use gt_core::limiter::{LimiterReason, LimiterReasons};

/// Decodes the NVML clocks-event-reasons mask, using the bit meanings NVIDIA
/// publishes in the NVML API reference. Bits without a published meaning are
/// reported as [`LimiterReason::Other`]; the raw mask is always kept.
///
/// The values are the `nvmlClocksEventReason*` definitions in NVIDIA's
/// published `nvml.h` (as shipped in NVIDIA's go-nvml repository), which
/// includes the two newer reasons: `nvmlClocksEventReasonBoardLimit` = 0x200
/// ("board limit policy is limiting clocks") and
/// `nvmlClocksEventReasonReliability` = 0x400 ("reliability policy is
/// limiting clocks"). 0x400 was also checked on an RTX 4090 Laptop GPU
/// (driver 621.14): `nvidia-smi` reported `clocks_event_reasons.reliability`
/// active, and nothing else, for an active mask of exactly 0x400.
///
/// Hardware slowdown (0x008) is an umbrella: `nvidia-smi` lists hardware
/// thermal slowdown (0x040) and hardware power-brake slowdown (0x080) beneath
/// it. When one of those names the cause, the umbrella adds nothing; on its
/// own it has no more specific neutral meaning and is reported as `Other`.
pub fn decode_limiter_mask(mask: u64) -> LimiterReasons {
    const HW_SLOWDOWN: u64 = 0x008;
    const HW_SLOWDOWN_CAUSES: u64 = 0x040 | 0x080;
    const PUBLISHED: [(u64, LimiterReason); 10] = [
        (0x001, LimiterReason::Idle),             // GPU idle
        (0x002, LimiterReason::LockedClocks),     // applications clocks setting
        (0x004, LimiterReason::Power),            // software power cap
        (0x010, LimiterReason::Sync),             // sync boost
        (0x020, LimiterReason::Thermal),          // software thermal slowdown
        (0x040, LimiterReason::ThermalHardware),  // hardware thermal slowdown
        (0x080, LimiterReason::PowerBrake),       // hardware power-brake slowdown
        (0x100, LimiterReason::DisplayClock),     // display clock setting
        (0x200, LimiterReason::BoardLimit),       // board limit policy
        (0x400, LimiterReason::VoltageReliability), // reliability policy
    ];
    let mut reasons = Vec::new();
    let mut known = HW_SLOWDOWN;
    for (bit, reason) in PUBLISHED {
        known |= bit;
        if mask & bit != 0 {
            reasons.push(reason);
        }
    }
    if mask & HW_SLOWDOWN != 0 && mask & HW_SLOWDOWN_CAUSES == 0 {
        reasons.push(LimiterReason::Other);
    }
    if mask & !known != 0 {
        reasons.push(LimiterReason::Other);
    }
    if reasons.is_empty() {
        reasons.push(LimiterReason::None);
    }
    LimiterReasons::new(reasons, mask)
}
