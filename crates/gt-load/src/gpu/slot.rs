//! What one submission under way needs: its commands, the numbers it
//! answers, and the two readings of the GPU's clock around its work.

use std::ffi::c_void;
use std::mem::ManuallyDrop;

use windows::core::{Error, Interface};
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12Device, ID3D12GraphicsCommandList,
    ID3D12PipelineState, ID3D12QueryHeap, ID3D12Resource, ID3D12RootSignature,
    D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK,
    D3D12_HEAP_TYPE_UPLOAD, D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
    D3D12_QUERY_TYPE_TIMESTAMP, D3D12_RANGE, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
    D3D12_RESOURCE_BARRIER_TYPE_UAV, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATES, D3D12_RESOURCE_STATE_COMMON,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_RESOURCE_UAV_BARRIER,
};

use super::buffer;
use crate::device::{Ask, Found};

/// The six numbers of `answer` in `shaders/common.hlsl`.
const ANSWER_NUMBERS: usize = 6;
const ANSWER_BYTES: u64 = 4 * ANSWER_NUMBERS as u64;
/// Where the two clock readings are in the buffer that is read.
const CLOCK_AT: u64 = 32;
const READ_BYTES: u64 = CLOCK_AT + 16;

pub(super) struct Slot {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    /// Where the shaders put their answer.
    answer: ID3D12Resource,
    /// Zeroes, copied over the answer before each submission.
    zeroes: ID3D12Resource,
    /// What the CPU reads.
    readable: ID3D12Resource,
    clock: ID3D12QueryHeap,
}

/// Every write to a buffer is over before the next one begins.
fn writes_over() -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            UAV: ManuallyDrop::new(D3D12_RESOURCE_UAV_BARRIER { pResource: ManuallyDrop::new(None) }),
        },
        ..Default::default()
    }
}

/// `resource` changes from one use to another. The barrier borrows it: the
/// caller keeps it alive until the barrier has been recorded, and the
/// reference is not counted.
fn turned(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    // SAFETY: a copy of the pointer without a count of its own, inside
    // `ManuallyDrop`, so it is never released through the copy.
    let uncounted: Option<ID3D12Resource> = unsafe { std::mem::transmute_copy(resource) };
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: ManuallyDrop::new(uncounted),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
        ..Default::default()
    }
}

impl Slot {
    pub(super) fn new(device: &ID3D12Device) -> Result<Slot, Error> {
        // SAFETY: plain creations on a live device; the list is made open
        // and closed at once, as `record` expects it.
        let (allocator, list) = unsafe {
            let allocator: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COMPUTE)?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COMPUTE, &allocator, None)?;
            list.Close()?;
            (allocator, list)
        };
        let description = D3D12_QUERY_HEAP_DESC {
            Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP,
            Count: 2,
            ..Default::default()
        };
        let mut clock: Option<ID3D12QueryHeap> = None;
        // SAFETY: the description is live, and `clock` takes the heap or
        // stays empty.
        unsafe { device.CreateQueryHeap(&description, &mut clock) }?;
        let zeroes = buffer(
            device,
            D3D12_HEAP_TYPE_UPLOAD,
            ANSWER_BYTES,
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_RESOURCE_STATE_GENERIC_READ,
        )?;
        let mut at: *mut c_void = std::ptr::null_mut();
        let nothing_read = D3D12_RANGE { Begin: 0, End: 0 };
        // SAFETY: an upload buffer can be mapped; exactly its own bytes are
        // written, and it is unmapped before anything uses it.
        unsafe {
            zeroes.Map(0, Some(&nothing_read), Some(&mut at))?;
            std::ptr::write_bytes(at.cast::<u8>(), 0, ANSWER_BYTES as usize);
            zeroes.Unmap(0, None);
        }
        Ok(Slot {
            allocator,
            list,
            answer: buffer(
                device,
                D3D12_HEAP_TYPE_DEFAULT,
                ANSWER_BYTES,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COMMON,
            )?,
            zeroes,
            readable: buffer(
                device,
                D3D12_HEAP_TYPE_READBACK,
                READ_BYTES,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_COPY_DEST,
            )?,
            clock: clock.expect("a call that succeeds gives the heap"),
        })
    }

    /// Writes down the commands of `ask`. The slot's last submission has to
    /// be over.
    ///
    /// Buffers go back to their common state after each submission by
    /// themselves, and from there into the first use; only the changes
    /// inside the submission are told.
    pub(super) fn record(
        &mut self,
        ask: &Ask,
        kernel: &ID3D12PipelineState,
        layout: &ID3D12RootSignature,
        memory: Option<&ID3D12Resource>,
    ) -> Result<ID3D12CommandList, Error> {
        let numbers =
            [ask.seed, ask.rounds, ask.expected, ask.shape.across, ask.first, ask.flip];
        let list = &self.list;
        // SAFETY: the allocator's last submission is over (the caller's
        // promise), every resource named lives in this slot or outlives the
        // submission in the caller, and `numbers` is live for the call that
        // copies it.
        unsafe {
            self.allocator.Reset()?;
            list.Reset(&self.allocator, kernel)?;
            list.CopyBufferRegion(&self.answer, 0, &self.zeroes, 0, ANSWER_BYTES);
            list.ResourceBarrier(&[
                turned(
                    &self.answer,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                ),
                writes_over(),
            ]);
            list.SetComputeRootSignature(layout);
            list.SetComputeRoot32BitConstants(
                0,
                numbers.len() as u32,
                numbers.as_ptr().cast::<c_void>(),
                0,
            );
            list.SetComputeRootUnorderedAccessView(1, self.answer.GetGPUVirtualAddress());
            // The shaders without a use for it are given the answer again:
            // a root view may not be left unset.
            let second = memory.unwrap_or(&self.answer);
            list.SetComputeRootUnorderedAccessView(2, second.GetGPUVirtualAddress());
            list.EndQuery(&self.clock, D3D12_QUERY_TYPE_TIMESTAMP, 0);
            list.Dispatch(ask.shape.across, ask.shape.down, 1);
            list.ResourceBarrier(&[
                writes_over(),
                turned(
                    &self.answer,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                ),
            ]);
            list.EndQuery(&self.clock, D3D12_QUERY_TYPE_TIMESTAMP, 1);
            list.CopyBufferRegion(&self.readable, 0, &self.answer, 0, ANSWER_BYTES);
            list.ResolveQueryData(
                &self.clock,
                D3D12_QUERY_TYPE_TIMESTAMP,
                0,
                2,
                &self.readable,
                CLOCK_AT,
            );
            list.Close()?;
        }
        list.cast()
    }

    /// Reads what the submission answered. It has to be over.
    pub(super) fn read(&self, frequency: u64) -> Result<Found, Error> {
        let mut at: *mut c_void = std::ptr::null_mut();
        let all = D3D12_RANGE { Begin: 0, End: READ_BYTES as usize };
        let nothing_written = D3D12_RANGE { Begin: 0, End: 0 };
        // SAFETY: a readback buffer can be mapped, the GPU is done with it
        // (the caller's promise), and exactly its own bytes are read; a
        // mapping is aligned far beyond what these reads need.
        let (numbers, clock) = unsafe {
            self.readable.Map(0, Some(&all), Some(&mut at))?;
            let numbers = at.cast::<[u32; ANSWER_NUMBERS]>().read();
            let clock = at.cast::<u8>().add(CLOCK_AT as usize).cast::<[u64; 2]>().read();
            self.readable.Unmap(0, Some(&nothing_written));
            (numbers, clock)
        };
        let ticks = clock[1].saturating_sub(clock[0]);
        Ok(Found {
            wrong: numbers[0],
            done: numbers[1],
            place: numbers[2],
            got: numbers[3],
            should: numbers[4],
            took_ms: ticks as f64 * 1000.0 / frequency.max(1) as f64,
        })
    }
}
