# Changes relative to wgpu-hal 30.0.1 (MIT OR Apache-2.0)

Made for graineo (December 2026). The Metal backend is changed (failed command buffers, below); the Metal, Vulkan and
Direct3D 12 devices also report their card memory (last section); everything else is unchanged.

Problem: when the driver aborts a Metal command buffer (out of GPU memory, watchdog, page fault), its status is
`MTLCommandBufferStatus::Error`. Upstream treats it like a completed one (`Fence::get_latest`, completion handler):
the fence advances, mappings succeed and no wgpu error callback fires. The output buffers keep their old contents,
so a job could deliver the previous job's data as its result.

- `src/metal/failed.rs` (new): process-wide count of failed command buffers (`command_buffer_failures()`, with the
  out-of-memory ones separately, `last_command_buffer_failure()`), and `SubmitCheck`, which holds the command buffers
  of one submission and counts the failed ones exactly once. Test hook `set_discard_compute_submissions(bool)`: while
  on, submissions with a compute pass are dropped without running and counted as failed (their fence still
  advances), which reproduces the silent case without a driver error.
- `src/metal/mod.rs`: `Queue::submit` builds a `SubmitCheck` per submission; it is settled in the completion handler
  of the signalling command buffer before the fence value is stored, and in `Fence::get_latest` before a completed
  or failed submission's value is taken (whichever runs first), so the count has moved before anyone can see the
  submission as done. The pending entries of `Fence` carry the check. With the test hook on, the submission's command
  buffers are not committed and the signal goes on an extra command buffer. Re-exports of the functions above.
- `src/metal/command.rs`, `src/metal/device.rs`: `CommandEncoder`/`CommandBuffer` remember whether a compute pass
  was encoded (`has_compute`, only for the test hook).

graineo reads the count in `pools::gpu_errors()` (crates/pools/src/gpu.rs), which every GPU job compares before and
after its work.

## Card memory of a device (graineo 1.9.1)

- `src/lib.rs`: new `LocalMemory { budget, usage }`.
- `src/metal/device.rs`, `src/vulkan/device.rs`, `src/dx12/device.rs`: `Device::local_memory()` – the budget the system
  gives the process for the card's own memory and its current usage, as the native API reports them (Metal
  `recommendedMaxWorkingSetSize`/`currentAllocatedSize`; Vulkan the device-local heaps with `VK_EXT_memory_budget`
  budget and usage, else the heap sizes; Direct3D 12 `QueryVideoMemoryInfo` of the local segment group). Read only.

graineo reads it in `pools::gpu_device` (crates/pools/src/gpu_device.rs, `card_memory`): the budget of the memory book
(`pools::gpu_ledger`, wgpu reports no memory size) and the usage in the log line of every card event.
