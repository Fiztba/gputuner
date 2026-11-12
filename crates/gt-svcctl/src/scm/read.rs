//! The calls that only read: a service's status and its registration.
//!
//! References (Microsoft Learn):
//! - `QueryServiceStatusEx` with `SC_STATUS_PROCESS_INFO`: the buffer is one
//!   `SERVICE_STATUS_PROCESS`. Needs `SERVICE_QUERY_STATUS`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-queryservicestatusex>
//! - `QueryServiceConfigW`: at most 8 KiB; error 122 with the needed size
//!   when the buffer is too small. Needs `SERVICE_QUERY_CONFIG`.
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-queryserviceconfigw>
//! - `QueryServiceConfig2W` and its levels (description, failure actions,
//!   delayed start, failure-actions flag, triggers).
//!   <https://learn.microsoft.com/en-us/windows/win32/api/winsvc/nf-winsvc-queryserviceconfig2w>

use windows::Win32::Foundation::ERROR_INSUFFICIENT_BUFFER;
use windows::Win32::System::Services::{
    QueryServiceConfig2W, QueryServiceConfigW, QueryServiceStatusEx, QUERY_SERVICE_CONFIGW,
    SC_HANDLE, SC_STATUS_PROCESS_INFO, SERVICE_CONFIG, SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
    SERVICE_CONFIG_DESCRIPTION, SERVICE_CONFIG_FAILURE_ACTIONS,
    SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, SERVICE_CONFIG_TRIGGER_INFO,
};

use crate::decode::{self, Config, Malformed, STATUS_BYTES};
use crate::error::{from_windows, win32_code, SvcError};
use crate::model::{FailureActions, Registration, Status};

/// The size Windows documents as the most a configuration query returns.
const FIRST_BUFFER_BYTES: usize = 8192;
/// Nothing a service's configuration holds comes near this; a larger
/// "needed size" is treated as a failure instead of being allocated.
const MAX_BUFFER_BYTES: usize = 1024 * 1024;
/// `ERROR_INVALID_DATA`: reported when a buffer Windows filled does not
/// hold what it documents.
const INVALID_DATA: u32 = 13;

/// A zeroed, 8-byte-aligned buffer for Windows to fill. The structures it
/// receives hold pointers, so byte alignment would not do.
struct AlignedBuffer {
    words: Vec<u64>,
}

impl AlignedBuffer {
    /// A buffer of at least `bytes` bytes.
    fn with_bytes(bytes: usize) -> Self {
        Self { words: vec![0u64; bytes.div_ceil(size_of::<u64>())] }
    }

    fn byte_len(&self) -> usize {
        self.words.len() * size_of::<u64>()
    }

    fn words(&self) -> &[u64] {
        &self.words
    }

    /// The buffer as bytes, for the calls that take a byte slice.
    fn bytes_mut(&mut self) -> &mut [u8] {
        let len = self.byte_len();
        // SAFETY: the pointer and length cover exactly the vector's
        // initialised words; `u8` has no alignment or validity
        // requirement, any byte written leaves a valid `u64`, and the
        // borrow of `self` keeps the vector from moving or being used
        // meanwhile.
        unsafe { std::slice::from_raw_parts_mut(self.words.as_mut_ptr().cast::<u8>(), len) }
    }
}

/// Runs a query that fills a buffer and says how much it needs when the
/// buffer is too small: first with 8 KiB, then once more with the size
/// Windows asked for.
fn fill(
    call: &'static str,
    mut query: impl FnMut(&mut AlignedBuffer, &mut u32) -> windows::core::Result<()>,
) -> Result<AlignedBuffer, SvcError> {
    let mut buffer = AlignedBuffer::with_bytes(FIRST_BUFFER_BYTES);
    for _ in 0..2 {
        let mut needed = 0u32;
        match query(&mut buffer, &mut needed) {
            Ok(()) => return Ok(buffer),
            Err(error) => {
                let needed = needed as usize;
                let too_small = win32_code(&error) == ERROR_INSUFFICIENT_BUFFER.0;
                if !too_small || needed <= buffer.byte_len() || needed > MAX_BUFFER_BYTES {
                    return Err(from_windows(call, &error));
                }
                buffer = AlignedBuffer::with_bytes(needed);
            }
        }
    }
    Err(SvcError::Other { call, code: ERROR_INSUFFICIENT_BUFFER.0 })
}

fn malformed(call: &'static str) -> impl Fn(Malformed) -> SvcError {
    move |_| SvcError::Other { call, code: INVALID_DATA }
}

/// The status of the service behind `service`, which must have been opened
/// with `SERVICE_QUERY_STATUS`.
pub(super) fn status(service: SC_HANDLE) -> Result<Status, SvcError> {
    let mut bytes = [0u8; STATUS_BYTES];
    let mut needed = 0u32;
    // SAFETY: `service` is an open service handle; the buffer is a writable
    // array of exactly the size the information level documents, and
    // `needed` is a writable local.
    unsafe { QueryServiceStatusEx(service, SC_STATUS_PROCESS_INFO, Some(&mut bytes), &mut needed) }
        .map_err(|error| from_windows("QueryServiceStatusEx", &error))?;
    Ok(decode::decode_status(&bytes))
}

/// The main configuration of the service behind `service`, which must have
/// been opened with `SERVICE_QUERY_CONFIG`.
pub(super) fn config(service: SC_HANDLE) -> Result<Config, SvcError> {
    const CALL: &str = "QueryServiceConfigW";
    let buffer = fill(CALL, |buffer, needed| {
        let size = u32::try_from(buffer.byte_len()).unwrap_or(u32::MAX);
        let target = buffer.words.as_mut_ptr().cast::<QUERY_SERVICE_CONFIGW>();
        // SAFETY: `service` is an open service handle; `target` points at
        // `size` writable bytes (the vector may be larger, never smaller)
        // that are 8-byte aligned, which is what the structure needs; and
        // `needed` is a writable local.
        unsafe { QueryServiceConfigW(service, Some(target), size, needed) }
    })?;
    decode::decode_config(buffer.words()).map_err(malformed(CALL))
}

/// One level of the extended configuration of the service behind `service`.
fn config2(service: SC_HANDLE, level: SERVICE_CONFIG) -> Result<AlignedBuffer, SvcError> {
    fill("QueryServiceConfig2W", |buffer, needed| {
        // SAFETY: `service` is an open service handle; the slice is a
        // writable, 8-byte-aligned buffer whose length the wrapper passes
        // along; and `needed` is a writable local.
        unsafe { QueryServiceConfig2W(service, level, Some(buffer.bytes_mut()), needed) }
    })
}

/// One level of the extended configuration, decoded. `None` when Windows
/// would not give it or gave something that does not decode: the field
/// then stays "unknown" instead of failing the whole query.
fn optional<T>(
    service: SC_HANDLE,
    level: SERVICE_CONFIG,
    decode: impl Fn(&[u64]) -> Result<T, Malformed>,
) -> Option<T> {
    let buffer = config2(service, level).ok()?;
    decode(buffer.words()).ok()
}

/// The failure actions with the setting for error stops, which Windows
/// keeps as a separate level.
fn failure_actions(service: SC_HANDLE) -> Option<FailureActions> {
    let mut actions =
        optional(service, SERVICE_CONFIG_FAILURE_ACTIONS, decode::decode_failure_actions)?;
    actions.on_error_stop =
        optional(service, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, decode::decode_failure_flag);
    Some(actions)
}

/// How many triggers the service behind `service` has, or `None` when
/// Windows would not say. Needs `SERVICE_QUERY_CONFIG`.
pub(super) fn trigger_count(service: SC_HANDLE) -> Option<u32> {
    optional(service, SERVICE_CONFIG_TRIGGER_INFO, decode::decode_trigger_count)
}

/// The whole registration of the service behind `service`, which must have
/// been opened with `SERVICE_QUERY_CONFIG`. The main configuration must be
/// readable; each extended setting that is not becomes `None`.
pub(super) fn registration(service: SC_HANDLE) -> Result<Registration, SvcError> {
    let config = config(service)?;
    Ok(Registration {
        service_type: config.service_type,
        own_process: config.own_process,
        start_type: config.start_type,
        delayed_start: optional(
            service,
            SERVICE_CONFIG_DELAYED_AUTO_START_INFO,
            decode::decode_delayed_start,
        ),
        error_control: config.error_control,
        binary_path: config.binary_path,
        account: config.account,
        display_name: config.display_name,
        description: optional(service, SERVICE_CONFIG_DESCRIPTION, decode::decode_description)
            .flatten(),
        dependencies: config.dependencies,
        load_order_group: config.load_order_group,
        trigger_count: trigger_count(service),
        failure_actions: failure_actions(service),
    })
}
