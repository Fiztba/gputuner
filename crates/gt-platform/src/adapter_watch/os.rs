//! The Windows side of the watch: the notification filters, the callback,
//! finding and opening an adapter's display interface, and the
//! registrations with their contexts.
//!
//! The rules followed here are those of `CM_Register_Notification` and
//! `CM_Unregister_Notification` on Microsoft Learn: a callback may close
//! the handle it was told about, and on *query remove* it must, before it
//! returns; it must not unregister (`CM_Unregister_Notification` waits for
//! callbacks in flight, so from inside its own callback it would wait on
//! itself), so every unregistration is the worker's; once
//! `CM_Unregister_Notification` has returned, no callback of that
//! registration is running or will be delivered.

use std::collections::HashMap;
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Arc;

use windows::core::{GUID, PCWSTR};
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW, CM_Register_Notification,
    CM_Unregister_Notification, CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_NOTIFY_ACTION,
    CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL, CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL,
    CM_NOTIFY_ACTION_DEVICEQUERYREMOVE, CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED,
    CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE, CM_NOTIFY_ACTION_DEVICEREMOVEPENDING,
    CM_NOTIFY_EVENT_DATA, CM_NOTIFY_EVENT_DATA_0_0, CM_NOTIFY_FILTER, CM_NOTIFY_FILTER_0_0,
    CM_NOTIFY_FILTER_0_1, CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE, CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
    CONFIGRET, CR_BUFFER_SMALL, CR_SUCCESS, HCMNOTIFICATION,
};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};

use super::shared::Shared;
use super::state::{ClassNotice, HandleNotice, RawHandle};

/// Device interface class of display adapters,
/// `{5B45201D-F2F2-4F3B-85BB-30FF1F953599}` (`GUID_DEVINTERFACE_DISPLAY_ADAPTER`).
pub(super) const DISPLAY_ADAPTER_INTERFACE: GUID =
    GUID::from_u128(0x5b45201d_f2f2_4f3b_85bb_30ff1f953599);

/// The filter for the display adapter interface class: *interface
/// arrival* and *interface removal*, for every display adapter.
pub(super) fn class_filter() -> CM_NOTIFY_FILTER {
    let mut filter = CM_NOTIFY_FILTER {
        cbSize: std::mem::size_of::<CM_NOTIFY_FILTER>() as u32,
        Flags: 0,
        FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE,
        Reserved: 0,
        ..Default::default()
    };
    filter.u.DeviceInterface = CM_NOTIFY_FILTER_0_0 { ClassGuid: DISPLAY_ADAPTER_INTERFACE };
    filter
}

/// The filter for one open interface handle: *query remove*, *query
/// remove failed*, *remove pending* and *remove complete*.
pub(super) fn handle_filter(handle: RawHandle) -> CM_NOTIFY_FILTER {
    let mut filter = CM_NOTIFY_FILTER {
        cbSize: std::mem::size_of::<CM_NOTIFY_FILTER>() as u32,
        Flags: 0,
        FilterType: CM_NOTIFY_FILTER_TYPE_DEVICEHANDLE,
        Reserved: 0,
        ..Default::default()
    };
    filter.u.DeviceHandle = CM_NOTIFY_FILTER_0_1 { hTarget: HANDLE(handle as *mut c_void) };
    filter
}

/// What an action through a handle registration means; `None` for the
/// actions a handle registration does not have to answer (custom events).
pub(super) fn handle_notice(action: CM_NOTIFY_ACTION) -> Option<HandleNotice> {
    match action {
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVE => Some(HandleNotice::QueryRemove),
        CM_NOTIFY_ACTION_DEVICEQUERYREMOVEFAILED => Some(HandleNotice::QueryRemoveFailed),
        CM_NOTIFY_ACTION_DEVICEREMOVEPENDING => Some(HandleNotice::RemovePending),
        CM_NOTIFY_ACTION_DEVICEREMOVECOMPLETE => Some(HandleNotice::RemoveComplete),
        _ => None,
    }
}

/// What an action through the class registration means, with the
/// interface path from the event data; `None` for other actions, or when
/// the data carries no path.
pub(super) fn class_notice(action: CM_NOTIFY_ACTION, path: Option<String>) -> Option<ClassNotice> {
    let path = path?;
    match action {
        CM_NOTIFY_ACTION_DEVICEINTERFACEARRIVAL => Some(ClassNotice::Arrival(path)),
        CM_NOTIFY_ACTION_DEVICEINTERFACEREMOVAL => Some(ClassNotice::Removal(path)),
        _ => None,
    }
}

/// Byte offset of `SymbolicLink` in a `CM_NOTIFY_EVENT_DATA` of an
/// interface event.
pub(super) const SYMBOLIC_LINK_OFFSET: usize = std::mem::offset_of!(CM_NOTIFY_EVENT_DATA, u)
    + std::mem::offset_of!(CM_NOTIFY_EVENT_DATA_0_0, SymbolicLink);

/// The interface path in the bytes of an interface event's
/// `CM_NOTIFY_EVENT_DATA` (as many as Windows said it passed), read up to
/// its NUL and never past the end. `None` for another filter type or when
/// there is no path.
pub(super) fn symbolic_link(event: &[u8]) -> Option<String> {
    let filter_type = i32::from_le_bytes(event.get(..4)?.try_into().ok()?);
    if filter_type != CM_NOTIFY_FILTER_TYPE_DEVICEINTERFACE.0 {
        return None;
    }
    let wide: Vec<u16> = event
        .get(SYMBOLIC_LINK_OFFSET..)?
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&c| c != 0)
        .collect();
    Some(String::from_utf16_lossy(&wide)).filter(|p| !p.is_empty())
}

/// Which registration a callback comes through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Source {
    Class,
    Handle { adapter: usize, token: u64 },
}

/// The context Windows passes back to [`on_notify`]. One per registration.
pub(super) struct Ctx {
    pub(super) shared: Arc<Shared>,
    pub(super) source: Source,
}

/// One registration with Windows and its context, owned by the thread that
/// made it until it is handed to the worker.
pub(super) struct Registration {
    notify: HCMNOTIFICATION,
    /// From `Box::into_raw`; freed only after the registration is released.
    ctx: *mut Ctx,
}

// SAFETY: the notification handle is a plain value Windows accepts from any
// thread; the context is reached through this pointer only in `release`,
// after Windows has stopped using it, and it holds only `Send + Sync` data
// (`Arc<Shared>` and plain numbers).
unsafe impl Send for Registration {}

impl Registration {
    /// Unregisters and frees the context. Must not be called from inside a
    /// callback of Windows (only the worker and the thread in `start` call
    /// it).
    pub(super) fn release(self) {
        // SAFETY: `notify` came from a successful CM_Register_Notification and
        // is unregistered exactly once (`self` is consumed). The call waits for
        // callbacks of this registration that are in flight; it is never made
        // from one of them, and those callbacks never wait on this thread.
        let cr = unsafe { CM_Unregister_Notification(self.notify) };
        if cr == CR_SUCCESS {
            // SAFETY: the pointer came from `Box::into_raw` in `register`, and
            // Windows delivers no callback of this registration any more, so
            // nothing else can reach the context: it is freed exactly once.
            drop(unsafe { Box::from_raw(self.ctx) });
        }
        // Otherwise the registration may still be live: the context is left
        // allocated, so that a callback Windows still delivers finds it valid.
    }
}

/// Every registration a watch holds, by token.
#[derive(Default)]
pub(super) struct Registry(pub(super) HashMap<u64, Registration>);

impl Drop for Registry {
    fn drop(&mut self) {
        for (_, registration) in self.0.drain() {
            registration.release();
        }
    }
}

/// Registers for `filter`, with a context that names `source`. On failure
/// the context is freed again and the CONFIGRET is returned.
pub(super) fn register(filter: &CM_NOTIFY_FILTER, shared: &Arc<Shared>, source: Source) -> Result<Registration, CONFIGRET> {
    let ctx = Box::into_raw(Box::new(Ctx { shared: Arc::clone(shared), source }));
    let mut notify = HCMNOTIFICATION::default();
    // SAFETY: `filter` is a complete CM_NOTIFY_FILTER with `cbSize` set, valid
    // for the call. The context pointer stays valid for as long as Windows can
    // deliver a callback of this registration: it is freed only in
    // `Registration::release`, after CM_Unregister_Notification has returned
    // (or right below, when no registration was made). The callback is a
    // plain function. `notify` is a writable out-parameter.
    let cr = unsafe {
        CM_Register_Notification(filter, Some(ctx as *const c_void), Some(on_notify), &mut notify)
    };
    if cr != CR_SUCCESS {
        // SAFETY: the registration failed, so Windows holds no copy of the
        // pointer; it came from `Box::into_raw` above and is freed once.
        drop(unsafe { Box::from_raw(ctx) });
        return Err(cr);
    }
    Ok(Registration { notify, ctx })
}

/// The callback for every registration of every watch.
///
/// The context is valid here for every callback Windows can deliver: each
/// registration's context is allocated before the registration is made and
/// freed only after `CM_Unregister_Notification` has returned for it, also
/// while a watch is being dropped (the worker frees them, after the
/// unregistration). Nothing may unwind out of this function into Windows,
/// so all of it runs inside `catch_unwind`; it always answers
/// `ERROR_SUCCESS`, which never refuses a removal.
unsafe extern "system" fn on_notify(
    _notify: HCMNOTIFICATION,
    context: *const c_void,
    action: CM_NOTIFY_ACTION,
    data: *const CM_NOTIFY_EVENT_DATA,
    size: u32,
) -> u32 {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if context.is_null() {
            return;
        }
        // SAFETY: the context is the `Ctx` this registration was made with and
        // is still allocated (see the function's comment); it is only read.
        let ctx = unsafe { &*(context as *const Ctx) };
        match ctx.source {
            Source::Class => {
                let bytes: &[u8] = if data.is_null() {
                    &[]
                } else {
                    // SAFETY: Windows passes `size` bytes of event data at
                    // `data`, valid for the duration of the callback; they are
                    // read as bytes, so alignment does not matter.
                    unsafe { std::slice::from_raw_parts(data as *const u8, size as usize) }
                };
                if let Some(notice) = class_notice(action, symbolic_link(bytes)) {
                    ctx.shared.on_class(notice);
                }
            }
            Source::Handle { adapter, token } => {
                if let Some(notice) = handle_notice(action) {
                    ctx.shared.on_handle(adapter, token, notice);
                }
            }
        }
    }));
    ERROR_SUCCESS.0
}

/// The path of the display adapter interface of one device instance.
/// The error is the reason, as a sentence.
pub(super) fn interface_path(instance_id: &str) -> Result<String, String> {
    let id: Vec<u16> = instance_id.encode_utf16().chain(Some(0)).collect();
    for _ in 0..3 {
        let mut len = 0u32;
        // SAFETY: `len` is a writable out-parameter, the GUID is a constant and
        // `id` is a NUL-terminated wide string that lives through the call.
        let cr = unsafe {
            CM_Get_Device_Interface_List_SizeW(
                &mut len,
                &DISPLAY_ADAPTER_INTERFACE,
                PCWSTR(id.as_ptr()),
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if cr != CR_SUCCESS {
            return Err(format!(
                "Windows could not list this adapter's display interface (CM_Get_Device_Interface_List_SizeW, code {:#x}).",
                cr.0
            ));
        }
        if len < 2 {
            return Err("this adapter has no display interface that is present.".to_owned());
        }
        let mut buf = vec![0u16; len as usize];
        // SAFETY: as above; the buffer's length is passed with the slice.
        let cr = unsafe {
            CM_Get_Device_Interface_ListW(
                &DISPLAY_ADAPTER_INTERFACE,
                PCWSTR(id.as_ptr()),
                &mut buf,
                CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
            )
        };
        if cr == CR_BUFFER_SMALL {
            continue; // the list grew between the two calls
        }
        if cr != CR_SUCCESS {
            return Err(format!(
                "Windows could not list this adapter's display interface (CM_Get_Device_Interface_ListW, code {:#x}).",
                cr.0
            ));
        }
        let path = crate::devices::wide_to_string(&buf);
        if path.is_empty() {
            return Err("this adapter has no display interface that is present.".to_owned());
        }
        return Ok(path);
    }
    Err("the adapter's list of display interfaces kept changing while it was read.".to_owned())
}

/// Opens an interface with no access rights at all, sharing read and
/// write. Nothing can be read or written through such a handle; it is held
/// only to be asked before the device stops. The error is the reason.
pub(super) fn open_interface(path: &str) -> Result<RawHandle, String> {
    let wide: Vec<u16> = path.encode_utf16().chain(Some(0)).collect();
    // SAFETY: `wide` is a NUL-terminated path that lives through the call; no
    // security attributes and no template; OPEN_EXISTING never creates.
    let opened = unsafe {
        CreateFileW(
            PCWSTR(wide.as_ptr()),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    };
    match opened {
        Ok(handle) if !handle.is_invalid() => Ok(handle.0 as RawHandle),
        Ok(_) => Err("its display interface could not be opened.".to_owned()),
        Err(e) if e.code().0 as u32 == 0x8007_0005 => Err(
            "its display interface could not be opened: access is denied (an administrator or the service can open it), so this process hears of a stop only after the adapter has gone."
                .to_owned(),
        ),
        Err(e) => Err(format!(
            "its display interface could not be opened (code {:#010x}), so this process hears of a stop only after the adapter has gone.",
            e.code().0 as u32
        )),
    }
}

/// Closes a handle from [`open_interface`].
pub(super) fn close_handle(handle: RawHandle) {
    // SAFETY: the handle came from `open_interface` and the watch's state hands
    // it out to be closed exactly once (it is taken out of the state first).
    let _ = unsafe { CloseHandle(HANDLE(handle as *mut c_void)) };
}
