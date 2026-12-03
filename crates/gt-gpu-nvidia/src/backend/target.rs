//! The platform controller's GPU target: the checks before it is written,
//! and the write behind [`gt_core::backend::GpuBackend::write_platform_target`].
//!
//! The engine writes the target in three cases only ("The rule for a raised
//! power limit on a machine with a platform controller" in
//! `docs/ARCHITECTURE.md`): an apply of the power limit above the factory
//! maximum, the put-back of one, and the hold. The target is never written
//! above the envelope (the packet's own rule, see
//! [`crate::nvapi::platform::target_packet_to_send`]) or above the maximum
//! the `total_board_power` policy reports at that moment (checked here).
//! Whether it lies above the value applied is the engine's to judge.

use std::sync::MutexGuard;
use std::thread::sleep;
use std::time::Duration;

use gt_core::backend::Partial;
use gt_core::control::ControlUnit;
use gt_core::error::GpuError;
use gt_core::power_policy::{PowerPolicyEntry, PowerPolicyUnit};

use super::controls::{failed_write, writable_client};
use super::lever::{board_policy, table_failure};
use super::power::{read_policies, PlatformUnavailable};
use super::{restarting, Libs, NvidiaBackend};
use crate::nvapi::power::PolicyMask;
use crate::nvapi::{KeptGpu, PhysicalGpu};

/// What the target is called when a write of it fails.
pub(super) const TARGET: &str = "the platform controller's GPU target";
/// Why the target is not written where the driver reports no policy for the
/// total power of the board.
pub(super) const NO_BOARD_POLICY_FOR_TARGET: &str = "the platform controller's GPU target is \
     never set without the maximum of the graphics driver's power policy for the total power of \
     the board, and the driver reports no such policy";
/// Why the target is not written where that policy reports no maximum in
/// milliwatts.
pub(super) const NO_BOARD_MAXIMUM: &str = "the platform controller's GPU target is never set \
     without the maximum of the graphics driver's power policy for the total power of the \
     board, and that policy reports no maximum in milliwatts";

/// The maximum, in milliwatts, that the `total_board_power` policy reports
/// in the policies read at that moment, or why there is none. Pure.
///
/// No such policy: the failed read of the table that kept it from being
/// found, or else [`GpuError::NotSupported`] with
/// [`NO_BOARD_POLICY_FOR_TARGET`]. A policy that is not in milliwatts, holds
/// placeholder values, or reports no maximum: [`GpuError::NotSupported`]
/// with [`NO_BOARD_MAXIMUM`].
pub(super) fn board_maximum_mw(policies: &Partial<Vec<PowerPolicyEntry>>) -> Result<u32, GpuError> {
    let Some(policy) = board_policy(&policies.value) else {
        let reason = || GpuError::not_supported(NO_BOARD_POLICY_FOR_TARGET);
        return Err(table_failure(policies).unwrap_or_else(reason));
    };
    let in_milliwatts = policy.unit == PowerPolicyUnit::Milliwatt && !policy.placeholder;
    match policy.max_raw {
        Some(max_mw) if in_milliwatts => Ok(max_mw),
        _ => Err(GpuError::not_supported(NO_BOARD_MAXIMUM)),
    }
}

/// The checks before a write of the GPU target `target_mw`, without any
/// set call. Pure; it is generic so that it can be tried without a client.
/// Returns the client to write through. In this order:
///
/// - the client must be open and offer the set call
///   ([`writable_client`]: [`GpuError::NotSupported`] with the reason there
///   is no client, or with the sentence the envelope's write gives for a
///   driver without the set call). `offers_set` says whether a client can
///   write;
/// - the `total_board_power` policy must report a maximum
///   ([`board_maximum_mw`]). `policies` reads the policies; it is called
///   only once there is a client to write through;
/// - the target must not lie above that maximum
///   ([`GpuError::InvalidArgument`], with both values). A target equal to
///   it is taken.
pub(super) fn check_target_write<C>(
    platform: Result<C, &PlatformUnavailable>,
    offers_set: impl FnOnce(&C) -> bool,
    policies: impl FnOnce() -> Partial<Vec<PowerPolicyEntry>>,
    target_mw: u32,
) -> Result<C, GpuError> {
    let client = writable_client(platform, offers_set)?;
    let max_mw = board_maximum_mw(&policies())?;
    if target_mw > max_mw {
        let watts = |mw: u32| ControlUnit::Milliwatts.format(i64::from(mw));
        let what = format!(
            "a GPU target of {} for the platform power controller is above the {} maximum that \
             the graphics driver's power policy for the total power of the board reports now",
            watts(target_mw),
            watts(max_mw)
        );
        return Err(GpuError::InvalidArgument { what });
    }
    Ok(client)
}

impl NvidiaBackend {
    /// Writes the platform controller's GPU target, in milliwatts.
    /// **Writes to the platform controller.** Only the trait's
    /// `write_platform_target` calls this, for the engine.
    ///
    /// Every check of [`check_target_write`] comes first, with get calls
    /// only (the policy table is read at this moment); then the client's
    /// write reads the packet again and refuses a target of zero, a packet
    /// it does not know, one that holds no envelope or no target, and a
    /// target above the envelope, before its set call. The library lock is
    /// held from the read of the policies to the set call. A failed write
    /// is reported as the envelope's is, naming [`TARGET`]. Nothing is read
    /// back here: that is the engine's job.
    ///
    /// After the set call this waits for the controller to finish with it
    /// ([`wait_for_the_clear`]): the controller clears the board power
    /// policy's own limit a moment after it took a target, and a limit the
    /// engine wrote before that moment would be cleared with it. That was
    /// seen on the development laptop on 2026-11-19: a limit written right
    /// after the target read back, and was gone a fraction of a second later.
    /// The lock is not held through that wait ([`NvidiaBackend::after_the_set`]);
    /// libraries closed during it end it, with the answer of a closed backend.
    pub(super) fn write_target(&self, target_mw: u32) -> Result<(), GpuError> {
        let libs = self.lock();
        let gpu = self.nvapi_gpu(&libs);
        let policies = read_policies(&gpu);
        let board = board_policy(&policies.value).map(|policy| (policy.index, policy.current_raw));
        let client = check_target_write(
            libs.platform.as_ref(),
            |client| client.can_write(),
            || policies,
            target_mw,
        )?;
        client.write_target(target_mw).map_err(|error| failed_write(TARGET, error))?;
        let held = match board {
            Some((index, Some(_))) => Some(index),
            _ => None,
        };
        let kept = gpu.as_ref().ok().map(PhysicalGpu::keep);
        self.after_the_set(libs, kept, held, sleep)
    }

    /// The wait after the set call ([`wait_for_the_clear`]). `libs` is the
    /// lock the write held, `held` the index of the board power policy when
    /// it held a limit of its own before the write, `kept` the GPU's handle
    /// the write used.
    ///
    /// The lock is let go of here, and taken again for each look only: the
    /// sampler, the clients and a close are not kept waiting through the
    /// wait (brief P47-C, finding 1). A look that finds the libraries closed
    /// ends the wait at once, and the write answers as a closed backend
    /// reads: the graphics adapter is restarting. The handle is used again
    /// only on the library it came from, while that is not closed.
    fn after_the_set(
        &self,
        libs: MutexGuard<'_, Libs>,
        kept: Option<KeptGpu>,
        held: Option<u32>,
        pause: impl FnMut(Duration),
    ) -> Result<(), GpuError> {
        drop(libs);
        let look = || {
            let libs = self.lock();
            if libs.is_closed() {
                return Look::Closed;
            }
            let Some(index) = held else { return Look::Limit(None) };
            let gpu = kept.and_then(|kept| libs.nvapi.as_ref().ok()?.gpu_again(kept));
            let asked = PolicyMask::naming([index]);
            let holds = || {
                let limits = gpu?.power_policy_limits(&asked).ok()?;
                Some(limits.limit_of(index)?.limit.is_some())
            };
            Look::Limit(holds())
        };
        wait_for_the_clear(held.is_some(), look, pause).map_err(|Closed| restarting())
    }
}

/// What one look during the wait after the set call found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    /// The libraries have been closed meanwhile: the wait ends at once.
    Closed,
    /// Whether the board power policy still holds a limit of its own;
    /// `None` when that could not be read, or is not looked at.
    Limit(Option<bool>),
}

/// The wait ended because the libraries were closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Closed;

/// The longest the controller is waited for after it took a target, while
/// the board power policy still holds the limit it held before.
const CLEAR_WAIT: Duration = Duration::from_millis(2_000);
/// How often the policy's limit is looked at in that time.
const CLEAR_POLL: Duration = Duration::from_millis(50);
/// How long is waited when the clearing cannot be seen: the policy held no
/// limit of its own before the write, so nothing changes when it is cleared.
const UNSEEN_CLEAR_WAIT: Duration = Duration::from_millis(1_000);

/// Waits until the platform controller has cleared the board power policy's
/// own limit, which it does a moment after it took a target. Reads only.
///
/// When the policy held a limit before the write (`held_a_limit`), the
/// limit is looked at every [`CLEAR_POLL`] until it is gone, for at most
/// [`CLEAR_WAIT`]; a look that cannot read counts as "still there". When it
/// held none, the clearing cannot be seen, and [`UNSEEN_CLEAR_WAIT`] is
/// waited instead, in steps of [`CLEAR_POLL`] with a look before each that
/// reads nothing. A controller that clears nothing only costs the wait,
/// and the engine's read-back and watch judge the rest. The one answer
/// besides "done" is [`Closed`]: a look found the libraries closed, and the
/// wait ended there. `look` and `pause` are passed in so that this is
/// tested without a driver and without waiting.
fn wait_for_the_clear(
    held_a_limit: bool,
    mut look: impl FnMut() -> Look,
    mut pause: impl FnMut(Duration),
) -> Result<(), Closed> {
    let limit = if held_a_limit { CLEAR_WAIT } else { UNSEEN_CLEAR_WAIT };
    let mut waited = Duration::ZERO;
    while waited < limit {
        match look() {
            Look::Closed => return Err(Closed),
            Look::Limit(Some(false)) if held_a_limit => return Ok(()),
            Look::Limit(_) => {}
        }
        pause(CLEAR_POLL);
        waited += CLEAR_POLL;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
