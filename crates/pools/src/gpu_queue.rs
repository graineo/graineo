//! Submitting to and waiting for the one queue every GPU path shares ([`crate::gpu_device`]).
//!
//! Rules for every path:
//! - **Wait only for your own submission** ([`wait_for`] with the index your `submit` returned), never for "all work
//!   submitted so far" (`PollType::wait_indefinitely`, `submission_index: None`): that also waits for every job other
//!   threads submitted after yours (a background preload, the look stage of another view).
//! - **Wait in short steps.** wgpu holds a device lock (shared) for the whole time a thread waits in `device.poll`;
//!   destroying a buffer takes the same lock exclusively and queues behind the waiter, and every further thread that
//!   then touches the device (creating a buffer, submitting) queues behind the destroy. One long wait thus stalled all
//!   other paths. [`wait_for`] waits in steps of [`STEP`]: the completion still wakes it at once (condition variable of
//!   the driver), but the lock is free between two steps.
//! - Worker threads only: drawing threads use [`crate::Readback::try_take`].
//!
//! Measurement: with `GRAINEO_GPU_TIMING=1` every wait longer than 1 ms is written to stderr
//! (`gpu timing: wait <what> <ms> (thread …)`).

use std::time::Duration;
use sysdirs::clock::Instant;

use crate::GpuError;

/// Longest single wait inside the device lock of wgpu (see the module documentation).
pub const STEP: Duration = Duration::from_millis(2);

/// Waits until the card has done submission `index` (and, by queue order, everything submitted before it), at most
/// `patience`, in steps of [`STEP`]. Only waits: the caller decides what a timeout means (most use [`wait_for`]).
pub fn poll_until(device: &wgpu::Device, index: &wgpu::SubmissionIndex, patience: Duration, what: &str) -> Result<(), wgpu::PollError> {
    if crate::gpu::test_once("timeout-once") {
        return Err(wgpu::PollError::Timeout);
    }
    let started = Instant::now();
    let until = started + patience;
    let result = loop {
        let left = until.saturating_duration_since(Instant::now());
        match device.poll(wgpu::PollType::Wait { submission_index: Some(index.clone()), timeout: Some(STEP.min(left)) }) {
            Ok(_) => break Ok(()),
            Err(wgpu::PollError::Timeout) if !left.is_zero() => continue,
            Err(e) => break Err(e),
        }
    };
    if crate::gpu_timing::enabled() {
        let ms = started.elapsed().as_secs_f64() * 1e3;
        if ms >= 1.0 {
            eprintln!("[{}] gpu timing: wait {what} {ms:.1} ms (thread {})", crate::gpu_timing::stamp(), std::thread::current().name().unwrap_or("?"));
        }
    }
    result
}

/// [`poll_until`]; an error when it ran out (the caller computes this job on the processor). A timeout is not a lost
/// card (until 1.9.0 it switched the card off for the session): [`crate::gpu_health::note_timeout`] gives back card
/// memory and lowers the budget, and only a second one within a while opens a new device.
pub fn wait_for(device: &wgpu::Device, index: &wgpu::SubmissionIndex, patience: Duration, what: &str) -> Result<(), GpuError> {
    poll_until(device, index, patience, what).map_err(|e| {
        if matches!(e, wgpu::PollError::Timeout) {
            timed_out(what, patience);
        }
        GpuError::Failed(format!("{what}: {e}"))
    })
}

/// A wait for the shared device ran out (see [`crate::gpu_health::note_timeout`]).
fn timed_out(what: &str, patience: Duration) {
    if let Some(d) = crate::gpu_device::opened() {
        crate::gpu_health::note_timeout(d.generation, what, patience);
    }
}

/// Submits `commands`; `Err` when the submission never reached the driver (an invalid command buffer, a lost
/// device: since wgpu 31 `Queue::submit` returns no index then, and nothing would ever signal one). The cause also
/// reaches the device's error callback, which counts it ([`crate::gpu_errors`]).
pub fn submit<I: IntoIterator<Item = wgpu::CommandBuffer>>(queue: &wgpu::Queue, commands: I, what: &str) -> Result<wgpu::SubmissionIndex, GpuError> {
    queue.submit(commands).ok_or_else(|| GpuError::Failed(format!("{what}: the submission did not reach the card")))
}

/// Submits `commands` and waits for exactly this submission ([`wait_for`]).
pub fn submit_and_wait(device: &wgpu::Device, queue: &wgpu::Queue, commands: wgpu::CommandBuffer, patience: Duration, what: &str) -> Result<(), GpuError> {
    let index = submit(queue, [commands], what)?;
    wait_for(device, &index, patience, what)
}

/// Maps `slice` for reading after submission `index` and waits for it ([`wait_for`]); `Err` when the mapping failed.
pub fn map_read(device: &wgpu::Device, slice: wgpu::BufferSlice<'_>, index: &wgpu::SubmissionIndex, patience: Duration, what: &str) -> Result<(), GpuError> {
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r.is_ok());
    });
    wait_for(device, index, patience, what)?;
    // the callback ran inside the poll that saw the submission done; a short grace for a poll of another thread that
    // took it and fires it right after
    match rx.recv_timeout(Duration::from_millis(500)) {
        Ok(true) => Ok(()),
        _ => Err(GpuError::Failed(format!("{what}: mapping failed"))),
    }
}

/// Maps `slice` of a buffer that no pending submission uses (a staging buffer from a pool, filled by the processor
/// before its copy is recorded): wgpu maps it at the next poll, so this only polls and never waits for the queue
/// (waiting for "all work" here held the look stage's upload behind every other path's jobs).
pub fn map_idle(device: &wgpu::Device, slice: wgpu::BufferSlice<'_>, mode: wgpu::MapMode, what: &str) -> Result<(), GpuError> {
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(mode, move |r| {
        let _ = tx.send(r.is_ok());
    });
    let until = Instant::now() + Duration::from_secs(2);
    loop {
        let _ = device.poll(wgpu::PollType::Poll);
        match rx.try_recv() {
            Ok(true) => return Ok(()),
            Ok(false) | Err(std::sync::mpsc::TryRecvError::Disconnected) => return Err(GpuError::Failed(format!("{what}: mapping failed"))),
            Err(std::sync::mpsc::TryRecvError::Empty) if Instant::now() < until => sysdirs::thread::sleep(Duration::from_micros(100)),
            Err(std::sync::mpsc::TryRecvError::Empty) => return Err(GpuError::Failed(format!("{what}: mapping timed out"))),
        }
    }
}

/// Maps `slice` for reading once the last submission that wrote the buffer is done, without knowing that submission
/// (a job of many submits): wgpu delivers the mapping as soon as the buffer's own last use is done, so this polls in
/// steps of [`STEP`] until then, at most `patience`, and does not wait for later work of other paths. A timeout is
/// written as such ([`crate::gpu_health::note_timeout`]), not as a lost card.
pub fn map_read_when_done(device: &wgpu::Device, slice: wgpu::BufferSlice<'_>, patience: Duration, what: &str) -> Result<(), GpuError> {
    let started = Instant::now();
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r.is_ok());
    });
    let result = loop {
        // a short wait for any progress of the queue; the mapping arrives with the poll that sees its submission done
        let _ = device.poll(wgpu::PollType::Wait { submission_index: None, timeout: Some(STEP) });
        match rx.try_recv() {
            Ok(true) => break Ok(()),
            Ok(false) | Err(std::sync::mpsc::TryRecvError::Disconnected) => break Err(GpuError::Failed(format!("{what}: mapping failed"))),
            Err(std::sync::mpsc::TryRecvError::Empty) if started.elapsed() < patience => {}
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                timed_out(what, patience);
                break Err(GpuError::Failed(format!("{what}: the card did not answer")));
            }
        }
    };
    if crate::gpu_timing::enabled() {
        let ms = started.elapsed().as_secs_f64() * 1e3;
        if ms >= 1.0 {
            eprintln!("[{}] gpu timing: wait {what} {ms:.1} ms (thread {})", crate::gpu_timing::stamp(), std::thread::current().name().unwrap_or("?"));
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waits_for_its_own_submission_and_maps() {
        let Ok(dev) = crate::shared_gpu() else { return };
        let data: Vec<u32> = (0..1024).collect();
        let src = crate::buffer_init(&dev.device, None, bytemuck::cast_slice(&data), wgpu::BufferUsages::COPY_SRC);
        let dst = dev.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 4096, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let mut enc = dev.device.create_command_encoder(&Default::default());
        enc.copy_buffer_to_buffer(&src, 0, &dst, 0, 4096);
        let index = submit(&dev.queue, [enc.finish()], "test").expect("submitted");
        map_read(&dev.device, dst.slice(..), &index, Duration::from_secs(10), "test").expect("mapped");
        let got: Vec<u32> = bytemuck::cast_slice(&dst.slice(..).get_mapped_range().unwrap()).to_vec();
        assert_eq!(got, data);
        dst.unmap();
        // an index that is long done: returns at once
        let t = Instant::now();
        wait_for(&dev.device, &index, Duration::from_secs(10), "test").unwrap();
        assert!(t.elapsed() < Duration::from_millis(50));
    }
}
