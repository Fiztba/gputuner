//! The GPU through Direct3D 12: a compute queue, four shaders, the memory
//! under test, and a few submissions under way at a time.
//!
//! Everything here follows Microsoft's documentation of Direct3D 12. It
//! draws nothing, sets nothing and asks for no rights: it is what any
//! program that computes on a GPU does.

mod adapters;
mod slot;

use std::collections::VecDeque;
use std::ffi::c_void;

use windows::core::Error;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D12CreateDevice, ID3D12CommandQueue, ID3D12Device, ID3D12Fence, ID3D12PipelineState,
    ID3D12Resource, ID3D12RootSignature, D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_COMMAND_QUEUE_DESC,
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_FENCE_FLAG_NONE, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATES, D3D12_RESOURCE_STATE_COMMON, D3D12_SHADER_BYTECODE,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_DRIVER_INTERNAL_ERROR, DXGI_ERROR_INVALID_CALL,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

pub use adapters::{list, software, with_ids, with_luid, Adapter};

use crate::device::{Ask, Device, Found, Kernel, Trouble, GROUP_BYTES};
use slot::Slot;

/// Submissions under way at once: one works while the next one waits, so
/// that the GPU has no gap between them.
const DEPTH: usize = 3;

/// How long a submission is waited for. Windows resets the driver long
/// before that when the GPU hangs.
const SILENT_AFTER_S: u64 = 20;

/// The largest buffer of the memory under test. A shader addresses a buffer
/// by a 32-bit byte offset.
const BUFFER_BYTES: u64 = 1 << 30;

/// The part of what Windows grants that is left alone, so that the desktop
/// and other programs keep theirs: a fifth.
const LEFT_ALONE: u64 = 5;

const INTEGERS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/integers.cso"));
const FLOATS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/floats.cso"));
const MEMORY_WRITE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/memory_write.cso"));
const MEMORY_CHECK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/memory_check.cso"));

/// An event of Windows, closed when it is dropped.
struct Event(HANDLE);

impl Drop for Event {
    fn drop(&mut self) {
        // SAFETY: the handle is this value's own and is closed once.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

/// The shaders, ready to run.
struct Kernels {
    integers: ID3D12PipelineState,
    floats: ID3D12PipelineState,
    memory_write: ID3D12PipelineState,
    memory_check: ID3D12PipelineState,
}

impl Kernels {
    fn of(&self, kernel: Kernel) -> &ID3D12PipelineState {
        match kernel {
            Kernel::Integers => &self.integers,
            Kernel::Floats | Kernel::Narrow => &self.floats,
            Kernel::MemoryWrite => &self.memory_write,
            Kernel::MemoryCheck => &self.memory_check,
        }
    }
}

/// A GPU that runs the load.
pub struct Gpu {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    layout: ID3D12RootSignature,
    kernels: Kernels,
    fence: ID3D12Fence,
    event: Event,
    /// Ticks of the GPU's clock in a second.
    frequency: u64,
    /// The value the newest submission sets the fence to.
    newest: u64,
    slots: Vec<Slot>,
    /// The submissions under way: which slot, and its fence value.
    under_way: VecDeque<(usize, u64)>,
    next_slot: usize,
    memory: Vec<ID3D12Resource>,
    memory_groups: Vec<u32>,
}

/// A failed call as the run knows it. The device is asked whether it is
/// still there, because any call fails once it is gone.
fn trouble(device: &ID3D12Device, call: &'static str, error: &Error) -> Trouble {
    lost(device).unwrap_or(Trouble::Call { call, code: error.code().0 as u32 })
}

/// Why the device is gone, when it is.
fn lost(device: &ID3D12Device) -> Option<Trouble> {
    // SAFETY: a plain query on a live device.
    let error = unsafe { device.GetDeviceRemovedReason() }.err()?;
    let name = match error.code() {
        DXGI_ERROR_DEVICE_HUNG => "device hung",
        DXGI_ERROR_DEVICE_REMOVED => "device removed",
        DXGI_ERROR_DEVICE_RESET => "device reset",
        DXGI_ERROR_DRIVER_INTERNAL_ERROR => "driver internal error",
        DXGI_ERROR_INVALID_CALL => "invalid call",
        _ => "",
    };
    let code = error.code().0 as u32;
    let reason =
        if name.is_empty() { format!("{code:#010X}") } else { format!("{name}, {code:#010X}") };
    Some(Trouble::Lost { reason })
}

/// Makes a buffer of `bytes` bytes.
fn buffer(
    device: &ID3D12Device,
    heap: D3D12_HEAP_TYPE,
    bytes: u64,
    flags: D3D12_RESOURCE_FLAGS,
    state: D3D12_RESOURCE_STATES,
) -> Result<ID3D12Resource, Error> {
    let properties = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
    let description = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: both descriptions are live for the call, and `made` takes the
    // buffer or stays empty.
    unsafe {
        device.CreateCommittedResource(
            &properties,
            D3D12_HEAP_FLAG_NONE,
            &description,
            state,
            None,
            &mut made,
        )?;
    }
    Ok(made.expect("a call that succeeds gives the buffer"))
}

/// Makes one shader ready to run.
fn pipeline(
    device: &ID3D12Device,
    layout: &ID3D12RootSignature,
    code: &'static [u8],
) -> Result<ID3D12PipelineState, Error> {
    let mut description = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        pRootSignature: std::mem::ManuallyDrop::new(Some(layout.clone())),
        CS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: code.as_ptr().cast::<c_void>(),
            BytecodeLength: code.len(),
        },
        ..Default::default()
    };
    // SAFETY: the description and the code it points to are live for the
    // call; the reference it holds is given back right after it.
    unsafe {
        let made = device.CreateComputePipelineState(&description);
        std::mem::ManuallyDrop::drop(&mut description.pRootSignature);
        made
    }
}

impl Gpu {
    /// Opens `adapter` for the load, with at most `most_memory` bytes under
    /// test. How much it takes is less than that where Windows grants less.
    pub fn open(adapter: &Adapter, most_memory: u64) -> Result<Gpu, Trouble> {
        let failed = |call: &'static str| {
            move |error: Error| Trouble::Call { call, code: error.code().0 as u32 }
        };
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: the adapter is live, and `device` takes the device or
        // stays empty.
        unsafe { D3D12CreateDevice(adapter.dxgi(), D3D_FEATURE_LEVEL_11_0, &mut device) }
            .map_err(failed("D3D12CreateDevice"))?;
        let device = device.expect("a call that succeeds gives the device");

        let queue_description =
            D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_COMPUTE, ..Default::default() };
        // SAFETY: the description is live for the call.
        let queue: ID3D12CommandQueue = unsafe { device.CreateCommandQueue(&queue_description) }
            .map_err(failed("CreateCommandQueue"))?;
        // SAFETY: a plain query on a live queue.
        let frequency =
            unsafe { queue.GetTimestampFrequency() }.map_err(failed("GetTimestampFrequency"))?;
        // Every shader carries the same root signature.
        // SAFETY: the code is a compiled shader with a root signature in it.
        let layout: ID3D12RootSignature =
            unsafe { device.CreateRootSignature(0, INTEGERS) }.map_err(failed("CreateRootSignature"))?;
        let ready = |code: &'static [u8]| {
            pipeline(&device, &layout, code).map_err(failed("CreateComputePipelineState"))
        };
        let kernels = Kernels {
            integers: ready(INTEGERS)?,
            floats: ready(FLOATS)?,
            memory_write: ready(MEMORY_WRITE)?,
            memory_check: ready(MEMORY_CHECK)?,
        };
        // SAFETY: plain creations; the event is closed by its owner.
        let fence: ID3D12Fence =
            unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.map_err(failed("CreateFence"))?;
        let event = Event(
            unsafe { CreateEventW(None, false, false, None) }.map_err(failed("CreateEventW"))?,
        );
        let slots = (0..DEPTH)
            .map(|_| Slot::new(&device))
            .collect::<Result<Vec<_>, Error>>()
            .map_err(failed("a submission's buffers"))?;

        let granted = adapter.granted_bytes().map_or(0, |bytes| bytes - bytes / LEFT_ALONE);
        let (memory, memory_groups) = take_memory(&device, granted.min(most_memory))?;
        Ok(Gpu {
            device,
            queue,
            layout,
            kernels,
            fence,
            event,
            frequency,
            newest: 0,
            slots,
            under_way: VecDeque::new(),
            next_slot: 0,
            memory,
            memory_groups,
        })
    }

    /// How many bytes are under test.
    pub fn memory_bytes(&self) -> u64 {
        self.memory_groups.iter().map(|groups| u64::from(*groups) * GROUP_BYTES).sum()
    }

    /// Waits until the fence has reached `value`.
    fn wait_for(&self, value: u64) -> Result<(), Trouble> {
        // SAFETY: plain calls on a live fence and a live event.
        let reached = unsafe { self.fence.GetCompletedValue() };
        if reached < value {
            // SAFETY: as above; the event outlives the wait.
            let waited = unsafe {
                self.fence
                    .SetEventOnCompletion(value, self.event.0)
                    .map_err(|e| trouble(&self.device, "SetEventOnCompletion", &e))?;
                WaitForSingleObject(self.event.0, SILENT_AFTER_S as u32 * 1000)
            };
            if waited != WAIT_OBJECT_0 {
                return Err(lost(&self.device).unwrap_or(Trouble::Silent { seconds: SILENT_AFTER_S }));
            }
        }
        // A device that is gone sets every fence to its highest value, so a
        // wait that ends says nothing yet.
        match lost(&self.device) {
            Some(gone) => Err(gone),
            None => Ok(()),
        }
    }
}

/// Takes `bytes` bytes of the GPU's memory in buffers of at most
/// [`BUFFER_BYTES`]. A buffer that is refused ends the taking: the ones
/// before it are used.
fn take_memory(device: &ID3D12Device, bytes: u64) -> Result<(Vec<ID3D12Resource>, Vec<u32>), Trouble> {
    let (mut memory, mut groups) = (Vec::new(), Vec::new());
    let mut left = bytes;
    while left >= GROUP_BYTES {
        let size = left.min(BUFFER_BYTES) / GROUP_BYTES * GROUP_BYTES;
        let made = buffer(
            device,
            D3D12_HEAP_TYPE_DEFAULT,
            size,
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COMMON,
        );
        match made {
            Ok(made) => memory.push(made),
            Err(error) => match lost(device) {
                Some(gone) => return Err(gone),
                None if memory.is_empty() => {
                    return Err(trouble(device, "CreateCommittedResource", &error))
                }
                None => break,
            },
        }
        groups.push(u32::try_from(size / GROUP_BYTES).expect("a buffer is at most 1 GiB"));
        left -= size;
    }
    Ok((memory, groups))
}

impl Device for Gpu {
    fn buffers(&self) -> &[u32] {
        &self.memory_groups
    }

    fn depth(&self) -> usize {
        DEPTH
    }

    fn submit(&mut self, ask: &Ask) -> Result<(), Trouble> {
        assert!(self.under_way.len() < DEPTH, "a slot is free");
        let memory = match ask.kernel {
            Kernel::Integers | Kernel::Floats | Kernel::Narrow => None,
            Kernel::MemoryWrite | Kernel::MemoryCheck => {
                let end = u64::from(ask.first) + u64::from(ask.shape.groups());
                let most = u64::from(self.memory_groups[ask.buffer]);
                assert!(end <= most, "{ask:?} is not inside a buffer of {most} groups");
                Some(&self.memory[ask.buffer])
            }
        };
        let slot = &mut self.slots[self.next_slot];
        let value = self.newest + 1;
        slot.record(ask, self.kernels.of(ask.kernel), &self.layout, memory)
            .and_then(|list| {
                // SAFETY: the list is closed, everything it uses lives in
                // this value, and the slot is not used again before the
                // fence has passed `value`.
                unsafe {
                    self.queue.ExecuteCommandLists(&[Some(list)]);
                    self.queue.Signal(&self.fence, value)
                }
            })
            .map_err(|e| trouble(&self.device, "a submission", &e))?;
        self.newest = value;
        self.under_way.push_back((self.next_slot, value));
        self.next_slot = (self.next_slot + 1) % DEPTH;
        Ok(())
    }

    fn collect(&mut self) -> Result<Found, Trouble> {
        let (slot, value) = *self.under_way.front().expect("a submission is under way");
        self.wait_for(value)?;
        self.under_way.pop_front();
        self.slots[slot]
            .read(self.frequency)
            .map_err(|e| trouble(&self.device, "reading an answer", &e))
    }
}

impl Drop for Gpu {
    /// Waits for what is under way, so that nothing the GPU still uses is
    /// freed. A device that is gone has nothing under way.
    fn drop(&mut self) {
        if !self.under_way.is_empty() {
            let _ = self.wait_for(self.newest);
        }
    }
}

#[cfg(test)]
mod tests;
