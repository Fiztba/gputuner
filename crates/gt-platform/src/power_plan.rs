//! The active power plan's cap on the processor's frequency.
//!
//! Windows keeps, in every power plan, a setting "Maximum processor
//! frequency" for each efficiency class of the processor's cores, with one
//! value for mains and one for battery, in megahertz; `0` means no cap. This
//! module reads them and **writes the mains values**: the CPU's lever of the
//! adapter power budget (`docs/ARCHITECTURE.md`, "The CPU's lever" and "The
//! cap as a control set by hand"). A written value stays in the plan across
//! a restart of Windows. Nothing here touches a battery value, another
//! setting or another plan than the one it is given, and no test writes:
//! the two calls that change something (`PowerWriteACValueIndex` and
//! `PowerSetActiveScheme`) are compiled out of a test build, as the restart
//! of a display adapter is ([`crate::adapter_restart`]).
//!
//! References (Microsoft Learn): `PowerGetActiveScheme`, `PowerEnumerate`
//! with `ACCESS_SCHEME`, `PowerReadACValueIndex`, `PowerReadDCValueIndex`,
//! `PowerWriteACValueIndex` and `PowerSetActiveScheme` (powersetting.h and
//! powrprof.h); "Processor power management options" for the subgroup and
//! the setting ids; `CallNtPowerInformation` with `ProcessorInformation`,
//! which fills one `PROCESSOR_POWER_INFORMATION` per logical processor.
//! Pages read for the reads: learn.microsoft.com/windows/win32/api/powrprof/
//! nf-powrprof-powerreadacvalueindex and nf-powrprof-powerreaddcvalueindex
//! ("Returns ERROR_SUCCESS (zero) if the call was successful, and a nonzero
//! value if the call failed"; the code for a setting that is not defined is
//! not named there, see [`SETTING_NOT_DEFINED`]).
//!
//! Not every Windows has the setting for all three efficiency classes
//! (listings of Windows 10's settings show classes 0 and 1 only). A class
//! Windows has no setting for is *absent*: it is read as `0`, marked in
//! [`FrequencyCaps::present`], and never written.

use gt_core::cpu_cap::{ClassCaps, ClassPresence, CPU_CAP_CLASSES};
use windows::core::GUID;
use windows::Win32::Foundation::{
    LocalFree, ERROR_NO_MORE_ITEMS, HLOCAL, STATUS_BUFFER_TOO_SMALL, WIN32_ERROR,
};
use windows::Win32::System::Power::{
    CallNtPowerInformation, PowerEnumerate, PowerGetActiveScheme, PowerReadACValueIndex,
    PowerReadDCValueIndex, ProcessorInformation, ACCESS_SCHEME, PROCESSOR_POWER_INFORMATION,
};
use windows::Win32::System::Threading::{GetActiveProcessorCount, ALL_PROCESSOR_GROUPS};
// The calls that change something exist only outside a test build.
#[cfg(not(test))]
use windows::Win32::System::Power::{PowerSetActiveScheme, PowerWriteACValueIndex};

use crate::devices::DeviceError;

#[cfg(test)]
mod tests;

/// The processor's subgroup of power settings
/// (`GUID_PROCESSOR_SETTINGS_SUBGROUP`, "Processor power management").
pub const PROCESSOR_SUBGROUP: GUID = GUID::from_u128(0x54533251_82be_4824_96c1_47b60b740d00);

/// "Maximum processor frequency", one setting per efficiency class of the
/// cores, in the order of the classes: class 0, class 1 and class 2. The
/// ids differ in their last digit only.
pub const FREQUENCY_MAXIMUM: [GUID; CPU_CAP_CLASSES] = [
    GUID::from_u128(0x75b0ae3f_bce0_45a7_8c89_c9611c25e100),
    GUID::from_u128(0x75b0ae3f_bce0_45a7_8c89_c9611c25e101),
    GUID::from_u128(0x75b0ae3f_bce0_45a7_8c89_c9611c25e102),
];

/// The most logical processors the nominal frequency is asked about for:
/// a sanity bound on the buffer, far above any machine this app runs on.
const MAX_PROCESSORS: usize = 4_096;

/// The caps of one power plan, per efficiency class, in megahertz (`0`: none).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrequencyCaps {
    /// The values that hold on mains.
    pub mains_mhz: ClassCaps,
    /// The values that hold on battery. Read only; never written.
    pub battery_mhz: ClassCaps,
    /// Which classes this Windows has the setting for; an absent class
    /// reads as `0` in both lists.
    pub present: ClassPresence,
}

/// A GUID as Windows writes a power plan's id: lower case, without braces,
/// `381b4222-f694-41f0-9685-ff5bb260df2e`. Pure.
pub fn plan_text(guid: &GUID) -> String {
    let d = guid.data4;
    format!(
        "{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        guid.data1, guid.data2, guid.data3, d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]
    )
}

/// The GUID a power plan's id names: 32 hexadecimal digits in the groups
/// 8-4-4-4-12, in either letter case, with or without one pair of braces
/// around them. `None` for anything else. Pure.
pub fn parse_plan(text: &str) -> Option<GUID> {
    let inner = match text.strip_prefix('{') {
        Some(rest) => rest.strip_suffix('}')?,
        None => text,
    };
    let groups: Vec<&str> = inner.split('-').collect();
    let lengths = groups.iter().map(|group| group.len()).collect::<Vec<_>>();
    if lengths != [8, 4, 4, 4, 12] {
        return None;
    }
    if !groups.iter().all(|group| group.bytes().all(|b| b.is_ascii_hexdigit())) {
        return None;
    }
    let digits: String = groups.concat();
    u128::from_str_radix(&digits, 16).ok().map(GUID::from_u128)
}

/// Turns the answer of a power-setting call into a result.
fn checked(call: &'static str, code: WIN32_ERROR) -> Result<(), DeviceError> {
    if code.0 == 0 {
        Ok(())
    } else {
        Err(DeviceError::Api { call, code: code.0 })
    }
}

/// The id of the active power plan, as Windows writes it: a GUID in lower
/// case without braces. Only reads.
pub fn active_plan() -> Result<String, DeviceError> {
    active_guid().map(|guid| plan_text(&guid))
}

/// The active power plan's GUID. Only reads.
fn active_guid() -> Result<GUID, DeviceError> {
    let mut found: *mut GUID = std::ptr::null_mut();
    // SAFETY: no root key (the system's own), and `found` is a writable
    // pointer the call sets to a GUID it allocates with LocalAlloc.
    let code = unsafe { PowerGetActiveScheme(None, &mut found) };
    checked("PowerGetActiveScheme", code)?;
    if found.is_null() {
        return Err(DeviceError::Api { call: "PowerGetActiveScheme", code: 0 });
    }
    // SAFETY: the call succeeded, so `found` points to a GUID it allocated.
    let guid = unsafe { *found };
    // SAFETY: `found` was allocated by the call with LocalAlloc, is not used
    // after this and is freed once, here.
    let _ = unsafe { LocalFree(Some(HLOCAL(found.cast()))) };
    Ok(guid)
}

/// The ids of every power plan on the machine, as Windows lists them. Only
/// reads.
pub fn plans() -> Result<Vec<String>, DeviceError> {
    plan_guids().map(|guids| guids.iter().map(plan_text).collect())
}

/// The GUIDs of every power plan on the machine. Only reads.
fn plan_guids() -> Result<Vec<GUID>, DeviceError> {
    let mut found = Vec::new();
    for index in 0u32.. {
        let mut guid = GUID::zeroed();
        let mut size = std::mem::size_of::<GUID>() as u32;
        // SAFETY: no root key, no scheme and no subgroup (the plans
        // themselves are listed); `guid` is a writable buffer of `size`
        // bytes, which is what one plan's id takes.
        let code = unsafe {
            PowerEnumerate(
                None,
                None,
                None,
                ACCESS_SCHEME,
                index,
                Some((&mut guid as *mut GUID).cast()),
                &mut size,
            )
        };
        if code == ERROR_NO_MORE_ITEMS {
            break;
        }
        checked("PowerEnumerate", code)?;
        found.push(guid);
    }
    Ok(found)
}

/// Checks, reading only, that `plan` is a GUID and the id of one of the
/// machine's power plans: the check [`write_mains_frequency_caps`] makes
/// before anything else. Returns the plan's GUID. A text that is no GUID,
/// and a GUID no plan has, are refused with a sentence that names it
/// ([`DeviceError::Refused`]).
pub fn check_plan(plan: &str) -> Result<GUID, DeviceError> {
    let Some(guid) = parse_plan(plan) else {
        return Err(DeviceError::Refused(format!(
            "No power setting was written: {plan:?} is not the id of a power plan (a GUID)."
        )));
    };
    if !plan_guids()?.contains(&guid) {
        return Err(DeviceError::Refused(format!(
            "No power setting was written: there is no power plan {} on this machine.",
            plan_text(&guid)
        )));
    }
    Ok(guid)
}

/// What `PowerReadACValueIndex` and `PowerReadDCValueIndex` answer for a
/// setting this Windows does not define: `ERROR_FILE_NOT_FOUND` (2).
/// Microsoft's pages for the two calls say only that they answer a nonzero
/// error code on failure; the code was found by reading, from the active
/// plan, a setting id in the processor subgroup that no Windows defines, and
/// is pinned by a test that only reads
/// (`a_setting_windows_does_not_define_reads_as_file_not_found`). A plan that
/// is not there answers the same code, so [`read_class`] takes it for "this
/// class is absent" only when the plan is among the machine's plans.
pub const SETTING_NOT_DEFINED: u32 = 2;

/// One class's value of the frequency cap in `plan`: mains when `mains`,
/// else battery. Only reads.
fn read_index(plan: &GUID, setting: &GUID, mains: bool) -> Result<u32, DeviceError> {
    let mut value = 0u32;
    let (plan, subgroup, setting): (*const GUID, *const GUID, *const GUID) =
        (plan, &PROCESSOR_SUBGROUP, setting);
    // SAFETY: no root key; the three GUIDs live through the call and
    // `value` is a writable u32. Reading changes nothing.
    let code = unsafe {
        if mains {
            PowerReadACValueIndex(None, Some(plan), Some(subgroup), Some(setting), &mut value)
        } else {
            WIN32_ERROR(PowerReadDCValueIndex(
                None,
                Some(plan),
                Some(subgroup),
                Some(setting),
                &mut value,
            ))
        }
    };
    let call = if mains { "PowerReadACValueIndex" } else { "PowerReadDCValueIndex" };
    checked(call, code)?;
    Ok(value)
}

/// Whether a read answered what Windows answers for a setting it does not
/// define ([`SETTING_NOT_DEFINED`]).
fn not_defined(result: &Result<u32, DeviceError>) -> bool {
    matches!(result, Err(DeviceError::Api { code, .. }) if *code == SETTING_NOT_DEFINED)
}

/// One class's setting in `plan`, mains and battery; `None` when this
/// Windows has no such setting: both reads answer [`SETTING_NOT_DEFINED`]
/// and the plan is among the machine's plans. Every other failure is an
/// error, as is the same answer for a plan that is not there. Only reads.
fn read_class(plan: &GUID, setting: &GUID) -> Result<Option<(u32, u32)>, DeviceError> {
    let mains = read_index(plan, setting, true);
    let battery = read_index(plan, setting, false);
    if not_defined(&mains) && not_defined(&battery) {
        if plan_guids()?.contains(plan) {
            return Ok(None);
        }
        return Err(DeviceError::Refused(format!(
            "there is no power plan {} on this machine",
            plan_text(plan)
        )));
    }
    Ok(Some((mains?, battery?)))
}

/// The frequency caps the plan `plan` holds. Only reads. A class this
/// Windows has no setting for is absent (`present` says so) and reads as `0`
/// on mains and on battery. An error says why they cannot be read: the plan
/// is not there, or a read failed for another reason than an absent setting.
pub fn read_frequency_caps(plan: &str) -> Result<FrequencyCaps, DeviceError> {
    let Some(guid) = parse_plan(plan) else {
        return Err(DeviceError::Refused(format!(
            "{plan:?} is not the id of a power plan (a GUID)"
        )));
    };
    let none = [0; CPU_CAP_CLASSES];
    let mut caps =
        FrequencyCaps { mains_mhz: none, battery_mhz: none, present: [false; CPU_CAP_CLASSES] };
    for (class, setting) in FREQUENCY_MAXIMUM.iter().enumerate() {
        if let Some((mains, battery)) = read_class(&guid, setting)? {
            caps.mains_mhz[class] = mains;
            caps.battery_mhz[class] = battery;
            caps.present[class] = true;
        }
    }
    Ok(caps)
}

/// What [`write_mains_frequency_caps`] writes for `mhz`: for each class in
/// `present`, in turn, the subgroup, the class's setting and its value. A
/// class that is absent is not written. Pure.
pub fn mains_writes(mhz: &ClassCaps, present: &ClassPresence) -> Vec<(GUID, GUID, u32)> {
    (0..CPU_CAP_CLASSES)
        .filter(|&class| present[class])
        .map(|class| (PROCESSOR_SUBGROUP, FREQUENCY_MAXIMUM[class], mhz[class]))
        .collect()
}

/// **Writes the mains value of the frequency cap** for each efficiency class
/// in `write` in the plan `plan`, one class at a time, and, when that plan is
/// the active one, has Windows take the changed values. It changes nothing
/// else: no battery value, no class outside `write`, no other setting, no
/// other plan. Needs an administrator or the service's account. The caller
/// names only classes this Windows has the setting for and that have cores
/// (a class without cores is never written).
///
/// Before anything it refuses a `write` that names no class, a plan id that
/// is not a GUID and one that is not among the machine's power plans
/// ([`check_plan`]). A plan that is not active is written and not made
/// active: that is how a cap is put back in a plan the user has left. A
/// write that fails part way says how many classes were written; the caller
/// reads the plan back either way.
pub fn write_mains_frequency_caps(
    plan: &str,
    mhz: &ClassCaps,
    write: &ClassPresence,
) -> Result<(), DeviceError> {
    if !write.iter().any(|&class| class) {
        return Err(DeviceError::Refused(
            "No power setting was written: no efficiency class was named.".to_owned(),
        ));
    }
    let present = write;
    let guid = check_plan(plan)?;
    let writes = mains_writes(mhz, present);
    for (done, (subgroup, setting, value)) in writes.iter().enumerate() {
        write_mains_index(&guid, subgroup, setting, *value).map_err(|error| {
            DeviceError::Failed(format!(
                "The power plan {}'s mains cap on the processor's frequency was written for {} of \
                 the {} efficiency classes asked for; the next one failed: {error}.",
                plan_text(&guid),
                done,
                writes.len()
            ))
        })?;
    }
    // Only the active plan is made active again, which is how Windows takes
    // a changed value; a plan the user has left stays left.
    let active = active_guid().map_err(|error| {
        DeviceError::Failed(format!(
            "The power plan {}'s mains cap on the processor's frequency was written, but whether \
             the plan is the active one could not be read ({error}), so Windows was not asked to \
             take the values.",
            plan_text(&guid)
        ))
    })?;
    if active == guid {
        activate(&guid)?;
    }
    Ok(())
}

/// **Writes one mains value index.** Never compiled into a test build.
#[cfg(not(test))]
fn write_mains_index(
    plan: &GUID,
    subgroup: &GUID,
    setting: &GUID,
    value: u32,
) -> Result<(), DeviceError> {
    let (subgroup, setting): (*const GUID, *const GUID) = (subgroup, setting);
    // SAFETY: no root key; the three GUIDs live through the call. It writes
    // the one mains value of one setting in one plan.
    let code = unsafe { PowerWriteACValueIndex(None, plan, Some(subgroup), Some(setting), value) };
    checked("PowerWriteACValueIndex", code)
}

/// **Makes `plan` active again**, so that Windows takes its changed values.
/// Never compiled into a test build.
#[cfg(not(test))]
fn activate(plan: &GUID) -> Result<(), DeviceError> {
    // SAFETY: no root key; the GUID lives through the call.
    let code = unsafe { PowerSetActiveScheme(None, Some(std::ptr::from_ref(plan))) };
    checked("PowerSetActiveScheme", code)
}

/// The test build's stand-in: no test ever writes a power setting.
#[cfg(test)]
fn write_mains_index(_: &GUID, _: &GUID, _: &GUID, _: u32) -> Result<(), DeviceError> {
    Err(DeviceError::Refused("a test build never writes a power setting".to_owned()))
}

/// The test build's stand-in: no test ever makes a plan active.
#[cfg(test)]
fn activate(_: &GUID) -> Result<(), DeviceError> {
    Err(DeviceError::Refused("a test build never makes a power plan active".to_owned()))
}

/// The highest `MaxMhz` among `processors`; `None` when there is none or
/// every one says 0. Pure.
pub fn highest_max_mhz(processors: &[PROCESSOR_POWER_INFORMATION]) -> Option<u32> {
    processors.iter().map(|info| info.MaxMhz).filter(|&mhz| mhz != 0).max()
}

/// The processor's nominal frequency in megahertz, as Windows reports it for
/// its fastest core. `None` when Windows does not say. Only reads.
pub fn nominal_mhz() -> Option<u32> {
    // SAFETY: takes a number and returns one; nothing is passed by pointer.
    let count = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) } as usize;
    let mut slots = count.clamp(1, MAX_PROCESSORS);
    loop {
        let mut info = vec![PROCESSOR_POWER_INFORMATION::default(); slots];
        let bytes = u32::try_from(std::mem::size_of_val(info.as_slice())).ok()?;
        // SAFETY: no input; the output is a writable buffer of `bytes`
        // bytes that lives through the call. The call only reads.
        let status = unsafe {
            CallNtPowerInformation(
                ProcessorInformation,
                None,
                0,
                Some(info.as_mut_ptr().cast()),
                bytes,
            )
        };
        if status == STATUS_BUFFER_TOO_SMALL && slots < MAX_PROCESSORS {
            slots = (slots * 2).min(MAX_PROCESSORS);
            continue;
        }
        if status.0 != 0 {
            return None;
        }
        return highest_max_mhz(&info);
    }
}
