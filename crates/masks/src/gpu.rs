//! wgpu CPU/GPU reference backend: mask rasterization on CPU, dense filters and corrections on GPU.
use pools::compute_path;
use super::*;
struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipelines: [wgpu::ComputePipeline; 3],
    limit: u64,
    /// image-sized buffers of the last layer, reused by the next job of the same size
    pool: pools::BufferPool,
}
static GPU: pools::GpuPath<Gpu> = pools::GpuPath::new("masks");

/// Warm-up entry of this path ([`pools::gpu_warm`]).
pub static WARM: pools::Warm = pools::Warm { label: "masks", formats: &[pools::WarmFormat::Any], run: || { let _ = GPU.get(Gpu::new); } };
impl Gpu {
    /// Shaders and pipelines on the shared compute device (`pools::gpu_device`); a shader the driver rejects is a
    /// setup failure (the processor computes, tests fail).
    fn new(dev: &'static pools::GpuDevice) -> std::result::Result<Self, pools::NoDevice> {
        let (device, queue) = (dev.device.clone(), dev.queue.clone());
        let entries: Vec<_> = (0..8)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Storage {
                        read_only: binding != 6,
                    },
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            })
            .collect();
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: None,
            entries: &entries,
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        // SAFETY (loops of `gpu.wgsl`): constant 8/3 bounds, `x < w`/`y < h` with step 1, and the box windows
        // `−r ≤ d ≤ r` with `r` clamped to 2²⁰ in the shader.
        let pipelines = pools::gpu_device::validated(&device, || {
            let source = include_str!("gpu.wgsl").replace("#SHARED#", include_str!("gpu_layer.wgsl"));
            let module = unsafe { pools::trusted_shader(&device, "masks", &source) };
            ["box_h", "box_v", "correct"].map(|entry| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&pl),
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: pools::pipeline_cache(),
                })
            })
        })?;
        Ok(Self {
            device,
            queue,
            layout,
            pipelines,
            limit: dev.max_buffer,
            pool: pools::BufferPool::new(),
        })
    }
    fn buffer(&self, data: &[f32]) -> wgpu::Buffer {
        pools::buffer_init(&self.device, None, bytemuck::cast_slice(data), wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC)
    }
    fn layer(&self, image: Image<'_>, weights: &[f32], a: &Adjustments, view: View, table: Option<&crate::GradeTable>) -> Result<Vec<f32>> {
        // the card's turn with precedence (`pools::card`); without it the processor computes
        let _turn = pools::card::turn("masks").ok_or_else(|| "GPU busy".to_owned())?;
        let errors_before = pools::gpu_errors();
        let bytes = image.data.len() as u64 * 4;
        if bytes > self.limit {
            return Err("GPU-Puffergrenze überschritten".into());
        }
        // the image-sized buffers come from the pool (slider steps of the same layer reuse them)
        let mut job = self.pool.job(&self.device);
        let storage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;
        let src = job.filled(&self.queue, "masks image", bytemuck::cast_slice(image.data), storage);
        let mask = job.filled(&self.queue, "masks weights", bytemuck::cast_slice(weights), storage);
        let out = job.buffer("masks out", bytes, storage);
        let temp = job.buffer("masks temp", bytes, storage);
        let spatial =
            a.clarity != 0.0 || a.texture != 0.0 || a.sharpness != 0.0 || a.noise_reduction != 0.0;
        let needed = [
            a.noise_reduction != 0.0 || a.sharpness != 0.0,
            a.texture != 0.0,
            a.clarity != 0.0,
        ];
        let planes: Vec<_> = (0..3)
            .map(|i| job.buffer("masks plane", if needed[i] { bytes } else { 12 }, storage))
            .collect();
        let dummy = self.buffer(&[0.0; 3]);
        let grade_table = match table {
            Some(t) => self.buffer(t.data()),
            None => self.buffer(&[0.0; 3]),
        };
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        let base = crate::correction::layer_params(a, table, image.width, image.height);
        let dispatch = |enc: &mut wgpu::CommandEncoder,
                        k: usize,
                        params: &[f32],
                        input: &wgpu::Buffer,
                        output: &wgpu::Buffer,
                        ps: [&wgpu::Buffer; 3]| {
            let p = self.buffer(params);
            let buffers = [&p, input, &mask, ps[0], ps[1], ps[2], output, &grade_table];
            let entries: Vec<_> = buffers
                .iter()
                .enumerate()
                .map(|(i, b)| wgpu::BindGroupEntry {
                    binding: i as u32,
                    resource: b.as_entire_binding(),
                })
                .collect();
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.layout,
                entries: &entries,
            });
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: None,
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipelines[k]);
            pass.set_bind_group(0, &group, &[]);
            if k == 0 {
                pass.dispatch_workgroups((image.height * 3).div_ceil(64) as u32, 1, 1);
            } else if k == 1 {
                pass.dispatch_workgroups((image.width * 3).div_ceil(64) as u32, 1, 1);
            } else {
                pass.dispatch_workgroups(
                    image.width.div_ceil(16) as u32,
                    image.height.div_ceil(16) as u32,
                    1,
                );
            }
        };
        if spatial {
            for (i, r) in crate::correction::radii(view.short()).map(|r| r as f32).iter().enumerate() {
                if !needed[i] {
                    continue;
                }
                let mut p = base.clone();
                p[2] = *r;
                dispatch(&mut enc, 0, &p, &src, &temp, [&dummy; 3]);
                dispatch(&mut enc, 1, &p, &temp, &planes[i], [&dummy; 3]);
            }
        }
        // No spatial parameters: shader still reads planes, so bind the original image as neutral planes.
        let ps = if spatial {
            [
                if needed[0] { &planes[0] } else { &src },
                if needed[1] { &planes[1] } else { &src },
                if needed[2] { &planes[2] } else { &src },
            ]
        } else {
            [&src; 3]
        };
        dispatch(&mut enc, 2, &base, &src, &out, ps);
        let read = job.buffer("masks readback", bytes, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
        enc.copy_buffer_to_buffer(&out, 0, &read, 0, bytes);
        let index = pools::gpu_queue::submit(&self.queue, [enc.finish()], "masks").map_err(|e| format!("{e:?}"))?;
        pools::gpu_queue::map_read(&self.device, read.slice(..bytes), &index, pools::gpu_stage::PATIENCE, "masks")
            .map_err(|e| format!("{e:?}"))?;
        if pools::gpu_errors() != errors_before {
            return Err("GPU-Fehler".into());
        }
        let mapped = read
            .slice(..bytes)
            .get_mapped_range()
            .map_err(|e| e.to_string())?;
        let result: Vec<f32> = bytemuck::cast_slice(&mapped).to_vec();
        drop(mapped);
        read.unmap();
        job.finish(true);
        if result.iter().any(|v| !v.is_finite()) {
            return Err("Nichtendliches GPU-Ergebnis".into());
        }
        Ok(result)
    }
}
/// Does the layer have a spatial filter (clarity, texture, sharpness, noise reduction: box passes)?
fn spatial(layer: &Layer) -> bool {
    let a = &layer.adjustments;
    a.clarity != 0.0 || a.texture != 0.0 || a.sharpness != 0.0 || a.noise_reduction != 0.0
}
/// Does the card pay for this document? Each layer is a round trip of the whole picture (up to the card, the weights
/// up, all of it back), which the processor beats unless the layer has a spatial filter (box passes the processor
/// computes slowly). So only the layers with one go to the card ([`run`], `hybrid`), and a document without such a
/// layer stays on the processor altogether. Measured 22.12.2026.
/// `GRAINEO_MASKS_GPU=1` forces the card for every layer, `=0` the processor; `GRAINEO_EXEC=reference` the processor.
/// Asked by [`apply_auto_view_graded`] (what the program calls); the explicit `apply*` functions always try the card.
fn card_pays(document: &Document) -> bool {
    if std::env::var("GRAINEO_MASKS_GPU").as_deref() == Ok("1") {
        return true;
    }
    pools::exec::stage(pools::Stage::Masks) && document.layers.iter().any(|l| l.active() && spatial(l))
}
/// None: no GPU or legacy document; errors can be handled by the caller without losing settings.
pub fn apply(image: Image<'_>, document: &Document) -> Result<Option<Vec<f32>>> {
    apply_view(image, document, View::whole(&image))
}
/// Like [`apply`] for a crop of a larger image (see [`View`]).
pub fn apply_view(image: Image<'_>, document: &Document, view: View) -> Result<Option<Vec<f32>>> {
    apply_view_graded(image, document, view, &[])
}
/// Like [`apply_view`], with the colour grading of layers given as tables ([`crate::GradeTables`]).
pub fn apply_view_graded(image: Image<'_>, document: &Document, view: View, tables: &crate::GradeTables) -> Result<Option<Vec<f32>>> {
    run(image, document, view, tables, false)
}
/// The card path. `hybrid`: only the layers with a spatial filter go to the card, the others stay on the processor
/// ([`card_pays`]); otherwise every layer goes to the card.
fn run(image: Image<'_>, document: &Document, view: View, tables: &crate::GradeTables, hybrid: bool) -> Result<Option<Vec<f32>>> {
    document.validate()?;
    if document.version < 2 || !pools::gpu_allowed() {
        return Ok(None);
    }
    let Some(gpu) = GPU.get(Gpu::new) else {
        return Ok(None);
    };
    if hybrid {
        crate::correction::check_finite(image.data, document)?;
    }
    let mut data = image.data.to_vec();
    for (index, layer) in document.layers.iter().enumerate() {
        if !layer.active() {
            continue;
        }
        if hybrid && !spatial(layer) {
            data = crate::correction::layer_cpu(std::borrow::Cow::Owned(data), [image.width, image.height], document.version, layer, crate::grade_table::of(tables, index), view)?.into_owned();
            continue;
        }
        let a = &layer.adjustments;
        let mut known = None;
        if a.smooths_skin() {
            known = crate::skin_smooth::layer_in_place(&mut data, image.width, image.height, layer, view)?;
            if a.only_skin() {
                continue;
            }
        }
        let im = Image::new(image.width, image.height, &data)?;
        // weights that do not depend on the picture: the ones of the skin smoothing, not computed twice; otherwise the
        // kept ones when nothing they depend on changed ([`crate::weight_cache`])
        let kept = if known.is_none() { crate::weight_cache::get(layer, im, view)? } else { None };
        let mut weights: std::borrow::Cow<'_, [f32]> = match (known, &kept) {
            (Some(w), _) => std::borrow::Cow::Owned(w),
            (None, Some(k)) => std::borrow::Cow::Borrowed(k.as_slice()),
            (None, None) => std::borrow::Cow::Owned(layer.weights(im, view)?),
        };
        // strength of the mask: the weights scaled on the processor (the shader stays the same)
        if layer.amount != 1.0 {
            weights.to_mut().par_iter_mut().for_each(|w| *w *= layer.amount);
        }
        data = gpu.layer(im, &weights, &layer.adjustments, view, crate::grade_table::of(tables, index))?;
    }
    Ok(Some(data))
}
pub fn apply_auto(image: Image<'_>, document: &Document) -> Result<Vec<f32>> {
    apply_auto_view(image, document, View::whole(&image))
}
/// Like [`apply_auto`] for a crop of a larger image (see [`View`]).
pub fn apply_auto_view(image: Image<'_>, document: &Document, view: View) -> Result<Vec<f32>> {
    apply_auto_view_graded(image, document, view, &[])
}
/// Like [`apply_auto_view`], with the colour grading of layers given as tables ([`crate::GradeTables`]).
pub fn apply_auto_view_graded(image: Image<'_>, document: &Document, view: View, tables: &crate::GradeTables) -> Result<Vec<f32>> {
    // the card only where it pays (the explicit `apply*` functions above always try it)
    let stage = pools::Stage::Masks;
    let refused = compute_path::refusal(stage);
    if !card_pays(document) {
        let _step = compute_path::on_processor(stage, Some(refused.unwrap_or(compute_path::Cause::Planned("picture held by the processor, no layer with a filter"))));
        return super::apply_view_graded(image, document, view, tables);
    }
    let hybrid = std::env::var("GRAINEO_MASKS_GPU").as_deref() != Ok("1");
    let card = compute_path::on_card(stage, || {
        run(image, document, view, tables, hybrid).unwrap_or_else(|e| {
            eprintln!("local adjustments: GPU fallback ({e})");
            None
        })
    });
    if let Some(v) = card {
        return Ok(v);
    }
    let old = (document.version < 2).then_some(compute_path::Cause::Planned("legacy document"));
    let _step = compute_path::on_processor(stage, old);
    super::apply_view_graded(image, document, view, tables)
}
