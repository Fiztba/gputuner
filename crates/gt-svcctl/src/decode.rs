//! Decoding the buffers the service control manager fills.
//!
//! `QueryServiceConfigW` and `QueryServiceConfig2W` write a structure at the
//! start of the caller's buffer whose string and array pointers point further
//! into the same buffer. The decoders here never follow such a pointer: they
//! turn it into an offset, check that the offset lies inside the buffer, and
//! copy bytes out of the buffer's own words. A pointer that leaves the
//! buffer, or a string with no end inside it, is an error, not a read. So
//! the decoding is safe code throughout and can be tested with buffers built
//! by hand.
//!
//! The buffer is a slice of `u64`, which keeps it 8-byte aligned as the
//! structures (which hold pointers) need.
//!
//! References (Microsoft Learn):
//! - `QUERY_SERVICE_CONFIGW`; `QueryServiceConfigW` (buffer of at most 8 KiB,
//!   strings inside the buffer).
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/ns-winsvc-query_service_configw>
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-queryserviceconfigw>
//! - `SERVICE_STATUS_PROCESS`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/ns-winsvc-service_status_process>
//! - `SERVICE_FAILURE_ACTIONSW`, `SC_ACTION`, `SERVICE_DESCRIPTIONW`,
//!   `SERVICE_DELAYED_AUTO_START_INFO`, `SERVICE_FAILURE_ACTIONS_FLAG`,
//!   `SERVICE_TRIGGER_INFO` (the levels of `QueryServiceConfig2W`).
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-queryserviceconfig2w>

use std::mem::{offset_of, size_of};

use windows::Win32::System::Services::{
    QUERY_SERVICE_CONFIGW, SC_ACTION, SERVICE_DELAYED_AUTO_START_INFO, SERVICE_DESCRIPTIONW,
    SERVICE_FAILURE_ACTIONSW, SERVICE_FAILURE_ACTIONS_FLAG, SERVICE_STATUS_PROCESS,
    SERVICE_TRIGGER_INFO,
};

use crate::model::{is_own_process, FailureAction, FailureActions, StartType, State, Status};

/// Size of one `SERVICE_STATUS_PROCESS`: nine 32-bit values.
pub(crate) const STATUS_BYTES: usize = size_of::<SERVICE_STATUS_PROCESS>();

/// A buffer did not hold what Windows documents: too short, a pointer that
/// leaves it, or a string without an end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Malformed;

/// What `QueryServiceConfigW` returns, as owned values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Config {
    pub service_type: u32,
    pub own_process: bool,
    pub start_type: StartType,
    pub error_control: u32,
    pub binary_path: String,
    pub load_order_group: String,
    pub dependencies: Vec<String>,
    pub account: String,
    pub display_name: String,
}

/// A read-only view of a buffer Windows filled, addressed by byte offset.
#[derive(Clone, Copy)]
struct Buffer<'a> {
    words: &'a [u64],
}

impl<'a> Buffer<'a> {
    fn new(words: &'a [u64]) -> Self {
        Self { words }
    }

    fn byte_len(&self) -> usize {
        self.words.len() * size_of::<u64>()
    }

    /// The `N` bytes at `offset`, or an error when they are not all inside
    /// the buffer.
    fn bytes_at<const N: usize>(&self, offset: usize) -> Result<[u8; N], Malformed> {
        let end = offset.checked_add(N).ok_or(Malformed)?;
        if end > self.byte_len() {
            return Err(Malformed);
        }
        let mut out = [0u8; N];
        for (index, byte) in out.iter_mut().enumerate() {
            let at = offset + index;
            // In memory order, so this is right whatever the byte order.
            *byte = self.words[at / 8].to_ne_bytes()[at % 8];
        }
        Ok(out)
    }

    fn u16_at(&self, offset: usize) -> Result<u16, Malformed> {
        self.bytes_at(offset).map(u16::from_ne_bytes)
    }

    fn u32_at(&self, offset: usize) -> Result<u32, Malformed> {
        self.bytes_at(offset).map(u32::from_ne_bytes)
    }

    /// The pointer-sized value stored at `offset`: an address, never
    /// dereferenced.
    fn address_at(&self, offset: usize) -> Result<usize, Malformed> {
        self.bytes_at(offset).map(usize::from_ne_bytes)
    }

    /// Where in the buffer the address stored at `field_offset` points:
    /// `None` for a null pointer, an error for one outside the buffer.
    fn target_of(&self, field_offset: usize) -> Result<Option<usize>, Malformed> {
        let address = self.address_at(field_offset)?;
        if address == 0 {
            return Ok(None);
        }
        let base = self.words.as_ptr() as usize;
        let offset = address.checked_sub(base).ok_or(Malformed)?;
        if offset >= self.byte_len() {
            return Err(Malformed);
        }
        Ok(Some(offset))
    }

    /// The UTF-16 units from `offset` up to, not including, the next NUL.
    fn units_at(&self, offset: usize) -> Result<Vec<u16>, Malformed> {
        let mut units = Vec::new();
        let mut at = offset;
        loop {
            match self.u16_at(at)? {
                0 => return Ok(units),
                unit => units.push(unit),
            }
            at += size_of::<u16>();
        }
    }

    /// The string the pointer at `field_offset` points at. A null pointer
    /// reads as the empty string, as Windows documents for absent values.
    fn string_of(&self, field_offset: usize) -> Result<String, Malformed> {
        match self.target_of(field_offset)? {
            None => Ok(String::new()),
            Some(offset) => Ok(String::from_utf16_lossy(&self.units_at(offset)?)),
        }
    }

    /// The list of strings the pointer at `field_offset` points at: each
    /// ends with a NUL and an empty string ends the list.
    fn string_list_of(&self, field_offset: usize) -> Result<Vec<String>, Malformed> {
        let Some(mut offset) = self.target_of(field_offset)? else {
            return Ok(Vec::new());
        };
        let mut list = Vec::new();
        loop {
            let units = self.units_at(offset)?;
            if units.is_empty() {
                return Ok(list);
            }
            offset += (units.len() + 1) * size_of::<u16>();
            list.push(String::from_utf16_lossy(&units));
        }
    }
}

/// Decodes the `SERVICE_STATUS_PROCESS` that `QueryServiceStatusEx` wrote.
/// The process id is taken only in a state where Windows promises it.
pub(crate) fn decode_status(bytes: &[u8; STATUS_BYTES]) -> Status {
    let field = |offset: usize| {
        u32::from_ne_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]])
    };
    let state = State::from_raw(field(offset_of!(SERVICE_STATUS_PROCESS, dwCurrentState)));
    let process_id = Some(field(offset_of!(SERVICE_STATUS_PROCESS, dwProcessId)))
        .filter(|id| *id != 0);
    let pending = matches!(state, State::StartPending | State::StopPending);
    Status {
        state,
        process_id: process_id.filter(|_| state.process_id_is_valid()),
        pending_process_id: process_id.filter(|_| pending),
        win32_exit_code: field(offset_of!(SERVICE_STATUS_PROCESS, dwWin32ExitCode)),
        service_exit_code: field(offset_of!(SERVICE_STATUS_PROCESS, dwServiceSpecificExitCode)),
        checkpoint: field(offset_of!(SERVICE_STATUS_PROCESS, dwCheckPoint)),
        wait_hint_ms: field(offset_of!(SERVICE_STATUS_PROCESS, dwWaitHint)),
    }
}

/// Decodes the `QUERY_SERVICE_CONFIGW` at the start of `words`, as
/// `QueryServiceConfigW` wrote it, with its strings in the same buffer.
pub(crate) fn decode_config(words: &[u64]) -> Result<Config, Malformed> {
    let buffer = Buffer::new(words);
    if buffer.byte_len() < size_of::<QUERY_SERVICE_CONFIGW>() {
        return Err(Malformed);
    }
    let service_type = buffer.u32_at(offset_of!(QUERY_SERVICE_CONFIGW, dwServiceType))?;
    let start_type = buffer.u32_at(offset_of!(QUERY_SERVICE_CONFIGW, dwStartType))?;
    Ok(Config {
        service_type,
        own_process: is_own_process(service_type),
        start_type: StartType::from_raw(start_type),
        error_control: buffer.u32_at(offset_of!(QUERY_SERVICE_CONFIGW, dwErrorControl))?,
        binary_path: buffer.string_of(offset_of!(QUERY_SERVICE_CONFIGW, lpBinaryPathName))?,
        load_order_group: buffer
            .string_of(offset_of!(QUERY_SERVICE_CONFIGW, lpLoadOrderGroup))?,
        dependencies: buffer.string_list_of(offset_of!(QUERY_SERVICE_CONFIGW, lpDependencies))?,
        account: buffer.string_of(offset_of!(QUERY_SERVICE_CONFIGW, lpServiceStartName))?,
        display_name: buffer.string_of(offset_of!(QUERY_SERVICE_CONFIGW, lpDisplayName))?,
    })
}

/// Decodes the `SERVICE_FAILURE_ACTIONSW` at the start of `words`. The
/// result's `on_error_stop` is `None`: that setting is a separate query.
pub(crate) fn decode_failure_actions(words: &[u64]) -> Result<FailureActions, Malformed> {
    let buffer = Buffer::new(words);
    if buffer.byte_len() < size_of::<SERVICE_FAILURE_ACTIONSW>() {
        return Err(Malformed);
    }
    let count = buffer.u32_at(offset_of!(SERVICE_FAILURE_ACTIONSW, cActions))? as usize;
    let mut actions = Vec::new();
    if count > 0 {
        let first =
            buffer.target_of(offset_of!(SERVICE_FAILURE_ACTIONSW, lpsaActions))?.ok_or(Malformed)?;
        for index in 0..count {
            let at = index
                .checked_mul(size_of::<SC_ACTION>())
                .and_then(|skip| first.checked_add(skip))
                .ok_or(Malformed)?;
            let kind = buffer.u32_at(at + offset_of!(SC_ACTION, Type))?;
            let delay_ms = buffer.u32_at(at + offset_of!(SC_ACTION, Delay))?;
            actions.push(match kind {
                0 => FailureAction::None,
                1 => FailureAction::Restart { delay_ms },
                2 => FailureAction::Reboot { delay_ms },
                3 => FailureAction::RunCommand { delay_ms },
                kind => FailureAction::Other { kind, delay_ms },
            });
        }
    }
    let non_empty = |text: String| (!text.is_empty()).then_some(text);
    Ok(FailureActions {
        reset_period_s: buffer.u32_at(offset_of!(SERVICE_FAILURE_ACTIONSW, dwResetPeriod))?,
        actions,
        command: non_empty(buffer.string_of(offset_of!(SERVICE_FAILURE_ACTIONSW, lpCommand))?),
        reboot_message: non_empty(
            buffer.string_of(offset_of!(SERVICE_FAILURE_ACTIONSW, lpRebootMsg))?,
        ),
        on_error_stop: None,
    })
}

/// Decodes the `SERVICE_DESCRIPTIONW` at the start of `words`: `None` when
/// the service has no description.
pub(crate) fn decode_description(words: &[u64]) -> Result<Option<String>, Malformed> {
    let buffer = Buffer::new(words);
    let text = buffer.string_of(offset_of!(SERVICE_DESCRIPTIONW, lpDescription))?;
    Ok((!text.is_empty()).then_some(text))
}

/// Decodes the `SERVICE_DELAYED_AUTO_START_INFO` at the start of `words`.
pub(crate) fn decode_delayed_start(words: &[u64]) -> Result<bool, Malformed> {
    let flag = offset_of!(SERVICE_DELAYED_AUTO_START_INFO, fDelayedAutostart);
    Buffer::new(words).u32_at(flag).map(|value| value != 0)
}

/// Decodes the `SERVICE_FAILURE_ACTIONS_FLAG` at the start of `words`.
pub(crate) fn decode_failure_flag(words: &[u64]) -> Result<bool, Malformed> {
    let flag = offset_of!(SERVICE_FAILURE_ACTIONS_FLAG, fFailureActionsOnNonCrashFailures);
    Buffer::new(words).u32_at(flag).map(|value| value != 0)
}

/// The number of triggers in the `SERVICE_TRIGGER_INFO` at the start of
/// `words`. The triggers themselves are not decoded.
pub(crate) fn decode_trigger_count(words: &[u64]) -> Result<u32, Malformed> {
    Buffer::new(words).u32_at(offset_of!(SERVICE_TRIGGER_INFO, cTriggers))
}

#[cfg(test)]
mod tests;
