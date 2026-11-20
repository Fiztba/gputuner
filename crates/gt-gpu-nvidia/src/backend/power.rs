//! The power side of the NVIDIA backend: the platform controller's client,
//! and what decides the GPU's power limit, read from every source and put
//! together by the rules of `docs/ARCHITECTURE.md`, "Power policies" and
//! "The platform power budget". Everything here only reads.
//!
//! The power limit in force is the lowest of four sources that answer, as
//! [`PowerLimitCandidates::in_force`] decides: NVML's power management
//! limit, the platform controller's GPU target, the `total_board_power`
//! policy's own limit, and the limit NVML reports as enforced. The GPU obeys
//! the lowest of its limiters. A telemetry sample goes by the same rule
//! without the policy, because the policy table takes megabytes to read
//! ([`sample_limit`]); the enforced limit, which a sample does read, is
//! what shows a policy limit below the controller's target there.

use gt_core::backend::{ItemError, Partial};
use gt_core::capability::{CapabilityId, CapabilityState};
use gt_core::error::GpuError;
use gt_core::limits::PowerLimits;
use gt_core::power_policy::{
    PlatformPowerReading, PowerLimitCandidates, PowerPolicyEntry, PowerReading,
};
use gt_core::telemetry::{PlatformPowerBudget, TelemetrySample};

use super::lever::board_policy;
use super::policies::{policy_entries, MONITOR_INFO_ITEM, POLICY_INFO_ITEM, POLICY_LIMITS_ITEM};
use super::{via, Libs, NvidiaBackend};
use crate::nvapi::platform::{PlatformClient, PlatformPacket};
use crate::nvapi::{Nvapi, NvapiError, NvapiResult, PhysicalGpu};
use crate::nvml::Device;

/// Item name of a platform controller that should have answered and did not.
pub const PLATFORM_CONTROLLER_ITEM: &str = "platform_controller";
/// Item name of the limit NVML reports as enforced, when it could not be read.
pub const ENFORCED_LIMIT_ITEM: &str = "enforced_power_limit";
/// Item name of NVML's power management limit, when reading it failed.
pub const MANAGEMENT_LIMIT_ITEM: &str = "management_power_limit";
/// Reason given for the power-ceiling override capability.
pub const OVERRIDE_NOT_BUILT: &str = "not built yet";
/// Reason given for the power policies capability when the table is empty.
pub const NO_POWER_POLICIES: &str = "the driver reports no power policies";

/// Why the platform power controller's values are not read. Each reason
/// reads as a plain sentence; it is the reason the `platform_power_budget`
/// capability gives.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PlatformUnavailable {
    /// The machine has no platform controller: opening its client answered
    /// that there is no such device.
    #[error("this machine has no platform power controller")]
    NoController,
    /// The machine has this many NVIDIA GPUs. The controller's calls take
    /// no GPU handle, so with more than one they do not say which GPU they
    /// are about, and they are not used.
    #[error(
        "this machine has {0} NVIDIA GPUs, and the platform power controller does not say \
         which of them its values are about"
    )]
    SeveralGpus(usize),
    /// The driver has no such function ids.
    #[error("this graphics driver does not offer the platform power controller's calls")]
    NotOffered,
    /// NVAPI itself did not load or start, so nothing could be asked.
    #[error("nvapi64.dll did not load or start ({0}), so the platform power controller cannot be asked")]
    NvapiNotLoaded(NvapiError),
    /// Any other failure to open the controller's client.
    #[error("the platform power controller could not be opened ({0})")]
    OpenFailed(NvapiError),
    /// The client is open and a read of the packet failed.
    #[error("the platform power controller could not be read ({0})")]
    ReadFailed(NvapiError),
    /// The client was closed because the graphics adapter is restarting.
    /// What a closed backend answers.
    #[error("{}", super::ADAPTER_RESTARTING)]
    AdapterRestarting,
}

impl PlatformUnavailable {
    /// The failure to report, when this is one. `None` for a machine that
    /// simply has nothing to read: no platform controller, more than one
    /// NVIDIA GPU, or a driver without the calls.
    pub fn error(&self) -> Option<GpuError> {
        match self {
            Self::NoController | Self::SeveralGpus(_) | Self::NotOffered => None,
            Self::NvapiNotLoaded(e) | Self::OpenFailed(e) | Self::ReadFailed(e) => {
                Some(GpuError::from(e.clone()))
            }
            Self::AdapterRestarting => Some(super::restarting()),
        }
    }
}

/// Whether the platform controller may be asked at all: only on a machine
/// with exactly one NVIDIA GPU, counted both ways. `adapters` is how many
/// NVIDIA GPUs this backend serves, `handles` how many NVAPI enumerates.
/// Pure.
fn only_one_gpu(adapters: usize, handles: NvapiResult<usize>) -> Result<(), PlatformUnavailable> {
    use PlatformUnavailable::{OpenFailed, SeveralGpus};
    if adapters > 1 {
        return Err(SeveralGpus(adapters));
    }
    match handles {
        Ok(1) if adapters == 1 => Ok(()),
        Ok(several) if several > 1 => Err(SeveralGpus(several)),
        // NVAPI sees no GPU where Windows lists one: there is nothing these
        // calls could be about.
        Ok(_) => Err(OpenFailed(NvapiError::DeviceNotFound)),
        Err(error) => Err(OpenFailed(error)),
    }
}

/// What a failed open of the controller's client means. Pure.
fn why_not_opened(error: NvapiError) -> PlatformUnavailable {
    match error {
        // Initialising the client answers "device not found" on a machine
        // that has no platform controller.
        NvapiError::DeviceNotFound => PlatformUnavailable::NoController,
        NvapiError::FunctionUnavailable(_) => PlatformUnavailable::NotOffered,
        other => PlatformUnavailable::OpenFailed(other),
    }
}

/// Opens the platform controller's client for a new set of libraries, or
/// says why there is none. `adapters` is the number of NVIDIA GPUs this
/// backend serves. Nothing is opened unless the machine has exactly one.
pub(super) fn open_platform(
    nvapi: &Result<Nvapi, NvapiError>,
    adapters: usize,
) -> Result<PlatformClient, PlatformUnavailable> {
    let api = nvapi.as_ref().map_err(|e| PlatformUnavailable::NvapiNotLoaded(e.clone()))?;
    only_one_gpu(adapters, api.physical_gpus().map(|gpus| gpus.len()))?;
    PlatformClient::open(api).map_err(why_not_opened)
}

/// Reads the platform controller's packet, or says why it cannot be read.
pub(super) fn read_platform(libs: &Libs) -> Result<PlatformPacket, PlatformUnavailable> {
    match &libs.platform {
        Ok(client) => client.read().map_err(PlatformUnavailable::ReadFailed),
        Err(why) => Err(why.clone()),
    }
}

/// The packet's values as a power reading carries them.
fn platform_reading(packet: PlatformPacket) -> PlatformPowerReading {
    PlatformPowerReading {
        envelope_mw: packet.envelope_mw,
        target_mw: packet.target_mw,
        target_low_mw: packet.target_low_mw,
        target_high_mw: packet.target_high_mw,
    }
}

/// The packet's envelope and GPU target as a telemetry sample carries them.
fn platform_budget(packet: PlatformPacket) -> PlatformPowerBudget {
    PlatformPowerBudget { envelope_mw: packet.envelope_mw, target_mw: packet.target_mw }
}

/// True for a read the hardware or driver answered with "this does not
/// exist here". That is an answer, not a failure.
pub(super) fn is_not_supported(error: &GpuError) -> bool {
    matches!(error, GpuError::NotSupported { .. })
}

/// What every source of the power side answered, before it is put together.
#[derive(Debug, Clone)]
pub struct PowerInputs {
    /// The driver's policies with their roles, and what went wrong reading
    /// them.
    pub policies: Partial<Vec<PowerPolicyEntry>>,
    /// NVML's power management limit, in milliwatts.
    pub management: Result<u32, GpuError>,
    /// The limit NVML reports as enforced, in milliwatts.
    pub enforced: Result<u32, GpuError>,
    /// The platform controller's packet, or why there is none.
    pub platform: Result<PlatformPacket, PlatformUnavailable>,
}

impl PowerInputs {
    /// The policy that holds the role `total_board_power`, if one does.
    fn board_policy(&self) -> Option<&PowerPolicyEntry> {
        board_policy(&self.policies.value)
    }

    /// What each source gave for the power limit in force.
    pub fn candidates(&self) -> PowerLimitCandidates {
        PowerLimitCandidates {
            management_mw: self.management.as_ref().ok().copied(),
            platform_target_mw: self.platform.as_ref().ok().and_then(|packet| packet.target_mw),
            policy_mw: self.board_policy().and_then(PowerPolicyEntry::current_power_mw),
            enforced_mw: self.enforced.as_ref().ok().copied(),
        }
    }

    /// Puts the power reading together. Pure.
    ///
    /// Errors, after those of the policies: `platform_controller` when the
    /// controller should have answered and did not, `enforced_power_limit`,
    /// and `management_power_limit`. Something the machine does not have is
    /// not an error: a management limit NVML answers "not supported" for, no
    /// platform controller, more than one NVIDIA GPU, or a driver without
    /// the platform controller's calls.
    pub fn into_reading(self) -> Partial<PowerReading> {
        let candidates = self.candidates();
        let Self { policies, management, enforced, platform } = self;
        let Partial { value: policies, mut errors } = policies;
        let mut failed = |item: &str, error: GpuError| errors.push(ItemError::new(item, error));
        let platform = match platform {
            Ok(packet) => Some(platform_reading(packet)),
            Err(why) => {
                if let Some(error) = why.error() {
                    failed(PLATFORM_CONTROLLER_ITEM, error);
                }
                None
            }
        };
        if let Err(error) = enforced {
            failed(ENFORCED_LIMIT_ITEM, error);
        }
        if let Err(error) = management {
            if !is_not_supported(&error) {
                failed(MANAGEMENT_LIMIT_ITEM, error);
            }
        }
        let mut reading = PowerReading {
            policies,
            platform,
            limit_mw: None,
            limit_source: None,
            enforced_limit_mw: candidates.enforced_mw,
        };
        reading.set_limit_in_force(&candidates);
        Partial::with_errors(reading, errors)
    }
}

/// The power limit's range and the limit in force, for the limits a backend
/// reports. Pure.
///
/// The range is NVML's (`range` is its minimum and maximum, `default` its
/// default). Where NVML gives no minimum, default or maximum, the value is
/// the `total_board_power` policy's. The limit in force is chosen exactly
/// as in the power reading. An error is recorded, under `power_limit`, only
/// for a value that is still missing after every source was tried: the
/// errors are those of the sources that failed for it.
pub fn power_limits(
    range: Result<(u32, u32), GpuError>,
    default: Result<u32, GpuError>,
    inputs: &PowerInputs,
) -> Partial<PowerLimits> {
    let board = inputs.board_policy();
    let limits = PowerLimits {
        min_power_mw: range.as_ref().ok().map(|r| r.0).or(board.and_then(|p| p.min_raw)),
        default_power_mw: default.as_ref().ok().copied().or(board.and_then(|p| p.default_raw)),
        max_power_mw: range.as_ref().ok().map(|r| r.1).or(board.and_then(|p| p.max_raw)),
        current_power_mw: inputs.candidates().in_force().map(|(limit_mw, _)| limit_mw),
    };
    let mut tried: Vec<GpuError> = Vec::new();
    let mut note = |error: Option<GpuError>| {
        tried.extend(error.filter(|error| !tried.contains(error)));
    };
    let policy_read = |item: &str| inputs.policies.error_for(item).cloned();
    let no_range = limits.min_power_mw.is_none() || limits.max_power_mw.is_none();
    let no_default = limits.default_power_mw.is_none();
    if no_range {
        note(range.err());
    }
    if no_default {
        note(default.err());
    }
    if no_range || no_default {
        // The policy table was the other source of the range. A table that
        // was read and names no such policy has nothing to add.
        note(policy_read(POLICY_INFO_ITEM));
        note(policy_read(MONITOR_INFO_ITEM));
    }
    if limits.current_power_mw.is_none() {
        note(inputs.management.as_ref().err().cloned());
        note(inputs.platform.as_ref().err().and_then(PlatformUnavailable::error));
        note(policy_read(POLICY_INFO_ITEM));
        note(policy_read(MONITOR_INFO_ITEM));
        note(policy_read(POLICY_LIMITS_ITEM));
        note(inputs.enforced.as_ref().err().cloned());
    }
    let item = CapabilityId::PowerLimit.as_str();
    Partial::with_errors(limits, tried.into_iter().map(|e| ItemError::new(item, e)).collect())
}

/// The power limit in force for a telemetry sample, by the same rule as
/// everywhere else: the lowest of the sources a sample can afford, which
/// are the management limit, the platform controller's GPU target, and the
/// enforced limit. All three are always asked. The policy table is never
/// read for a sample; the enforced limit counts every limiter, the policy's
/// own limit among them.
///
/// A source that failed does not fail the sample while another answers.
/// When none answers, the errors of the two NVML reads come back instead,
/// each once. (Why the packet could not be read is said for the platform
/// power budget.)
pub fn sample_limit(
    management: Result<u32, GpuError>,
    platform_target_mw: Option<u32>,
    enforced: Result<u32, GpuError>,
) -> Result<u32, Vec<GpuError>> {
    let candidates = PowerLimitCandidates {
        management_mw: management.as_ref().ok().copied(),
        platform_target_mw,
        policy_mw: None,
        enforced_mw: enforced.as_ref().ok().copied(),
    };
    if let Some((limit_mw, _)) = candidates.in_force() {
        return Ok(limit_mw);
    }
    let mut tried: Vec<GpuError> = management.err().into_iter().collect();
    tried.extend(enforced.err().filter(|error| !tried.contains(error)));
    Err(tried)
}

/// Fills in what a telemetry sample carries about power limits: the limit
/// in force ([`sample_limit`]) and the platform power budget. Cheap reads
/// only: two NVML values and the platform controller's packet.
pub(super) fn sample_power(
    libs: &Libs,
    dev: &Result<Device<'_>, GpuError>,
    sample: &mut TelemetrySample,
    errors: &mut Vec<ItemError>,
) {
    let platform = read_platform(libs);
    let target_mw = platform.as_ref().ok().and_then(|packet| packet.target_mw);
    let management = via(dev, |d| d.power_limit_mw());
    let enforced = via(dev, |d| d.enforced_power_limit_mw());
    match sample_limit(management, target_mw, enforced) {
        Ok(limit_mw) => sample.power_limit_mw = Some(limit_mw),
        Err(tried) => {
            let item = CapabilityId::PowerLimit.as_str();
            errors.extend(tried.into_iter().map(|error| ItemError::new(item, error)));
        }
    }
    match platform {
        Ok(packet) => sample.platform_power_budget = Some(platform_budget(packet)),
        Err(why) => {
            let item = CapabilityId::PlatformPowerBudget.as_str();
            errors.extend(why.error().map(|error| ItemError::new(item, error)));
        }
    }
}

/// Reads the driver's power policies and gives them their roles: policy
/// info, then monitor info, then the limits of every policy that policy
/// info reported, in one call. Get calls only. The map of a firmware image
/// is compared with the same policies (see `super::ceiling`).
pub(super) fn read_policies(gpu: &Result<PhysicalGpu<'_>, GpuError>) -> Partial<Vec<PowerPolicyEntry>> {
    let info = match via(gpu, |g| g.power_policy_info()) {
        Ok(info) => info,
        Err(error) => return Partial::failed(POLICY_INFO_ITEM, error),
    };
    let monitor = via(gpu, |g| g.power_monitor_info());
    // With no policy there is no limit to ask for.
    let asked = !info.policies.is_empty();
    let limits = asked.then(|| via(gpu, |g| g.power_policy_limits(&info.mask)));
    policy_entries(&info, monitor, limits)
}

/// Reads every source of the power side. The caller holds the library lock.
pub(super) fn power_inputs(
    libs: &Libs,
    dev: &Result<Device<'_>, GpuError>,
    gpu: &Result<PhysicalGpu<'_>, GpuError>,
) -> PowerInputs {
    PowerInputs {
        policies: read_policies(gpu),
        management: via(dev, |d| d.power_limit_mw()),
        enforced: via(dev, |d| d.enforced_power_limit_mw()),
        platform: read_platform(libs),
    }
}

/// The state of the `platform_power_budget` capability: readable when the
/// controller's client is open and a read works, otherwise unavailable with
/// the reason in plain words. Pure.
pub fn platform_capability(read: Result<(), PlatformUnavailable>) -> CapabilityState {
    match read {
        Ok(()) => CapabilityState::ReadOnly,
        Err(why) => CapabilityState::unavailable(why.to_string()),
    }
}

/// The state of the `power_policies` capability from a read of policy info
/// (how many policies it holds): readable when it could be read and holds a
/// policy, otherwise unavailable with the reason. Pure.
pub fn policies_capability(read: Result<usize, GpuError>) -> CapabilityState {
    match read {
        Ok(0) => CapabilityState::unavailable(NO_POWER_POLICIES),
        Ok(_) => CapabilityState::ReadOnly,
        Err(error) => CapabilityState::unavailable(error.to_string()),
    }
}

impl NvidiaBackend {
    /// Reads what decides this GPU's power limit: the policies with their
    /// roles and limits, the platform controller's values, the limit in
    /// force with its source, and the enforced limit. Read-only.
    pub(super) fn read_power_reading(&self) -> Partial<PowerReading> {
        let libs = self.lock();
        let dev = self.nvml_device(&libs);
        let gpu = self.nvapi_gpu(&libs);
        power_inputs(&libs, &dev, &gpu).into_reading()
    }

    /// Whether the platform controller's packet can be read right now.
    pub(super) fn read_platform_capability(&self) -> CapabilityState {
        let libs = self.lock();
        platform_capability(read_platform(&libs).map(|_| ()))
    }

    /// Whether the driver's policy table can be read and holds a policy.
    pub(super) fn read_policies_capability(&self) -> CapabilityState {
        let libs = self.lock();
        let gpu = self.nvapi_gpu(&libs);
        policies_capability(via(&gpu, |g| g.power_policy_info()).map(|info| info.policies.len()))
    }
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_backend;
#[cfg(test)]
mod tests_machine;
