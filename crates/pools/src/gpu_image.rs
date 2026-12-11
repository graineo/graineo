//! An image that stays on the card between stages ([`GpuImage`]) and its asynchronous read back ([`Readback`]).
//!
//! An image goes up once, the stages of a chain pass it on as [`GpuImage`] (each writes a new one or works in place),
//! and the result comes back once. Reading back never blocks a thread that draws: [`Readback::try_take`] only polls
//! the device and returns `None` while the card still works (the UI thread and a web page ask again in the next
//! frame); a worker thread may [`Readback::wait`].

use std::sync::mpsc;
use std::time::Duration;

use crate::gpu_device::GpuDevice;

/// Values per pixel and their type on the card.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// 32-bit float per channel (scene-linear stages)
    F32,
    /// 16 bit per channel, two values packed into one `u32` word (outputs)
    U16,
}

impl Format {
    pub fn bytes(self) -> u64 {
        match self {
            Format::F32 => 4,
            Format::U16 => 2,
        }
    }
}

/// Why a GPU stage did not compute; the caller takes the processor path of the same stage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum GpuError {
    /// GPU computing is switched off or there is no card
    Unavailable,
    /// the image does not fit the budget or the largest buffer
    TooLarge,
    /// a validation or out-of-memory error, or the card did not answer in time
    Failed(String),
}

/// An image resident on the card: a storage buffer of `width × height × channels` values, interleaved per pixel.
pub struct GpuImage {
    pub buffer: wgpu::Buffer,
    pub width: u32,
    pub height: u32,
    pub channels: u32,
    pub format: Format,
    /// what the image was made from (photo, settings, stage), so a chain can tell whether a resident image is still
    /// current; `0` = unknown
    pub key: u64,
    /// its bytes in the device's memory book ([`crate::gpu_ledger`]); `None` for images of a stage that are not booked
    pub booking: Option<std::sync::Arc<crate::gpu_ledger::Booking>>,
}

impl GpuImage {
    /// Bytes of an image of this size (rounded up to whole `u32` words, as the shaders index them).
    pub fn bytes_for(width: u32, height: u32, channels: u32, format: Format) -> u64 {
        (width as u64 * height as u64 * channels as u64 * format.bytes()).div_ceil(4) * 4
    }

    pub fn bytes(&self) -> u64 {
        Self::bytes_for(self.width, self.height, self.channels, self.format)
    }

    pub fn pixels(&self) -> usize {
        self.width as usize * self.height as usize
    }

    /// An empty image on the card (contents undefined until a stage writes them). Checks the budget first.
    pub fn new(dev: &GpuDevice, width: u32, height: u32, channels: u32, format: Format, key: u64) -> Result<GpuImage, GpuError> {
        let bytes = Self::bytes_for(width, height, channels, format);
        if bytes == 0 {
            return Err(GpuError::TooLarge);
        }
        if bytes > dev.max_buffer || !crate::gpu_fits_memory(width as usize * height as usize) {
            return Err(GpuError::TooLarge);
        }
        let booking = dev.ledger.book(crate::gpu_ledger::Class::Work, bytes).ok_or(GpuError::TooLarge)?;
        let buffer = dev.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("resident image"),
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Ok(GpuImage { buffer, width, height, channels, format, key, booking: Some(std::sync::Arc::new(booking)) })
    }

    /// Uploads `values` (f32, interleaved) as a new resident image.
    pub fn upload_f32(dev: &GpuDevice, width: u32, height: u32, channels: u32, values: &[f32], key: u64) -> Result<GpuImage, GpuError> {
        if values.len() != width as usize * height as usize * channels as usize {
            return Err(GpuError::Failed("upload: wrong number of values".into()));
        }
        let _t = crate::gpu_timing::Span::start("upload");
        let img = Self::new(dev, width, height, channels, Format::F32, key)?;
        dev.queue.write_buffer(&img.buffer, 0, bytemuck::cast_slice(values));
        Ok(img)
    }

    /// Starts reading the image back; the copy is submitted now, the result is fetched with [`Readback::try_take`]
    /// or [`Readback::wait`].
    pub fn read_back(&self, dev: &GpuDevice) -> Readback {
        read_buffer(dev, &self.buffer, 0, self.bytes(), self.format)
    }
}

/// Starts reading `bytes` bytes of a plain buffer from `offset` back (a counter, a histogram, a flag: anything that
/// is not an image). The copy is submitted now; fetch with [`Readback::try_take`] or [`Readback::wait`]
/// ([`Readback::wait_f32`] only when `format` is [`Format::F32`]). `offset` and `bytes` must be multiples of 4.
pub fn read_buffer(dev: &GpuDevice, buffer: &wgpu::Buffer, offset: u64, bytes: u64, format: Format) -> Readback {
    let staging = dev.device.create_buffer(&wgpu::BufferDescriptor { label: Some("read back"), size: bytes, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let mut enc = dev.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("read back") });
    enc.copy_buffer_to_buffer(buffer, offset, &staging, 0, bytes);
    let errors_before = crate::gpu_errors();
    let index = dev.queue.submit([enc.finish()]);
    let (tx, rx) = mpsc::channel();
    staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
        let _ = tx.send(r.is_ok());
    });
    Readback { staging, rx, index, errors_before, format }
}

/// A read back whose copy never reached the card (`Queue::submit` without index, wgpu 31).
const NOT_SUBMITTED: &str = "read back: the copy did not reach the card";

/// A read back in flight.
pub struct Readback {
    staging: wgpu::Buffer,
    rx: mpsc::Receiver<bool>,
    /// `None`: the copy never reached the card (the mapping would see an unwritten buffer)
    index: Option<wgpu::SubmissionIndex>,
    errors_before: u64,
    format: Format,
}

impl Readback {
    /// Non-blocking: polls the device once; `None` while the card still works, else the bytes (or the error).
    pub fn try_take(&self, dev: &GpuDevice) -> Option<Result<Vec<u8>, GpuError>> {
        if self.index.is_none() {
            return Some(Err(GpuError::Failed(NOT_SUBMITTED.into())));
        }
        let _ = dev.device.poll(wgpu::PollType::Poll);
        match self.rx.try_recv() {
            Ok(ok) => Some(self.finish(ok)),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Err(GpuError::Failed("read back dropped".into()))),
        }
    }

    /// Blocking, for worker threads only: waits at most `patience` for this submit (not for other paths' work).
    pub fn wait(self, dev: &GpuDevice, patience: Duration) -> Result<Vec<u8>, GpuError> {
        let index = self.index.as_ref().ok_or_else(|| GpuError::Failed(NOT_SUBMITTED.into()))?;
        crate::gpu_queue::wait_for(&dev.device, index, patience, "read back")?;
        let ok = self.rx.recv_timeout(patience).unwrap_or(false);
        self.finish(ok)
    }

    /// As f32 values (only for [`Format::F32`] images).
    pub fn wait_f32(self, dev: &GpuDevice, patience: Duration) -> Result<Vec<f32>, GpuError> {
        if self.format != Format::F32 {
            return Err(GpuError::Failed("read back: not an f32 image".into()));
        }
        self.wait(dev, patience).map(|b| bytemuck::cast_slice(&b).to_vec())
    }

    fn finish(&self, mapped: bool) -> Result<Vec<u8>, GpuError> {
        if !mapped {
            return Err(GpuError::Failed("read back: mapping failed".into()));
        }
        let out = self.staging.slice(..).get_mapped_range().map(|v| v.to_vec()).map_err(|e| GpuError::Failed(e.to_string()));
        if out.is_ok() {
            self.staging.unmap();
        }
        if crate::gpu_errors() != self.errors_before {
            return Err(GpuError::Failed("a GPU error happened during the job".into()));
        }
        out
    }
}
