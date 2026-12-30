# Changes relative to wgpu-hal 31.0.1 (MIT OR Apache-2.0)

Made for graineo (December 2026; moved from 30.0.1 to 31.0.1 on 10.12.2026). The Metal backend is changed (failed command buffers, below); the Metal, Vulkan and
Direct3D 12 devices also report their card memory (last section); everything else is unchanged.

Problem: when the driver aborts a Metal command buffer (out of GPU memory, watchdog, page fault), its status is
`MTLCommandBufferStatus::Error`. Upstream treats it like a completed one (completion handler):
the fence advances, mappings succeed and no wgpu error callback fires. The output buffers keep their old contents,
so a job could deliver the previous job's data as its result.

- `src/metal/failed.rs` (new): process-wide count of failed command buffers (`command_buffer_failures()`, with the
  out-of-memory ones separately, `last_command_buffer_failure()`), and `SubmitCheck`, which holds the command buffers
  of one submission and counts the failed ones exactly once. Test hook `set_discard_compute_submissions(bool)`: while
  on, submissions with a compute pass are dropped without running and counted as failed (their fence still
  advances), which reproduces the silent case without a driver error.
  Test hook `set_refused_compute_pipelines(labels)`: compute pipelines whose label contains one of them are refused
  with an internal error (`device.rs`), as when a driver's shader compiler rejects a shader wgpu accepted.
- `src/metal/mod.rs`: `Queue::submit` builds a `SubmitCheck` per submission; it is settled in the completion handler
  of the signalling command buffer before the fence value is stored (since wgpu-hal 31 that handler is the only place a
  Metal fence advances; 30.x also read the command buffer status in `Fence::get_latest`, settled there too). With
  the test hook on, the submission's command buffers are not committed and the signal goes on an extra command buffer.
  Re-exports of the functions above. `failed.rs` locks with `wgpu_sync::CondvarMutex` (31 has no direct
  `parking_lot` dependency).
- `src/metal/command.rs`, `src/metal/device.rs`: `CommandEncoder`/`CommandBuffer` remember whether a compute pass
  was encoded (`has_compute`, only for the test hook).

graineo reads the count in `pools::gpu_errors()` (crates/pools/src/gpu.rs), which every GPU job compares before and
after its work.

## Card memory of a device (graineo 1.9.1)

- `src/lib.rs`: new `LocalMemory { budget, usage }`.
- `src/metal/device.rs`, `src/vulkan/device.rs`, `src/dx12/device.rs`: `Device::local_memory()` – the budget the system
  gives the process for the card's own memory and its current usage, as the native API reports them (Metal
  `recommendedMaxWorkingSetSize`/`currentAllocatedSize`; Vulkan with `VK_EXT_memory_budget` budget and usage of the
  largest device-local heap (a small second one is the window the processor sees, where no buffer or texture of the
  card goes; until 1.12.0 their sum), else the sizes of the device-local heaps; Direct3D 12 `QueryVideoMemoryInfo` of the local segment group). Read only.
- `src/vulkan/adapter.rs`, `src/dx12/adapter.rs` (1.12.1): `Adapter::local_memory_size()` – the size of the card's own
  memory before a device is open (largest device-local heap; `DedicatedVideoMemory`), for the allocator's block sizes
  (`pools::gpu_device::memory_hints`).

graineo reads it in `pools::gpu_device` (crates/pools/src/gpu_device.rs, `card_memory`): the budget of the memory book
(`pools::gpu_ledger`, wgpu reports no memory size) and the usage in the log line of every card event.

## Test card (graineo 1.12.1)

- `src/vulkan/device.rs`, `src/vulkan/mod.rs`: `set_test_card(bytes)` – test hook: the device reports a card of this
  size, and a card-only buffer or a texture that takes the reported usage beyond it is freed again and answered with
  `OutOfMemory`, as a full card does. Off unless set; graineo sets it from `GRAINEO_GPU_TEST_CARD`
  (crates/pools/src/gpu_test_card.rs), test runs only.
- `src/vulkan/adapter.rs`: on macOS (MoltenVK, development runs only) workgroup memory is zeroed by naga's own code
  instead of `VK_KHR_zero_initialize_workgroup_memory`: MoltenVK 1.4.2 announces the feature but translates such
  shaders to Metal code that does not compile (`gl_WorkGroupSize` undeclared), and the device was lost.

## Compute pipelines under Direct3D 12 (graineo 1.12.3)

- `src/dx12/shader_store.rs` (new), `src/dx12/shader_compilation.rs`: FXC gets `[loop]` in front of every loop naga
  writes (it otherwise tries for up to a minute per shader to unroll loops whose number of rounds is only known on the
  card; a shader it accepts only without the hint is compiled as it is), and what it compiled is kept in the folder of
  `set_shader_store(dir)`. The name of a file is a hash of source, entry point, target, flags and a revision; the content
  carries a checksum, a damaged file is ignored and written anew; above 2000 files the store starts anew. The stored
  code (DXBC) does not depend on card or driver – the driver translates it further at every start.
- `src/dx12/device.rs`: compute pipelines are made one after another. `finish_pipelines(patience)`: before the process
  ends, no pipeline is begun any more and the one the driver is making is waited for; a process that ends inside the
  driver can stay behind there and block the card for every program. With `GRAINEO_GPU_TIMING=1` a line per pipeline with
  the time of the compiler and of the driver.
