//! The kernel set: every pipeline of `nn_gpu` on the shared device, built once per device.
//!
//! All kernels share one binding layout (parameters, four inputs, one output), so a recorded pass is a pipeline, a
//! bind group and a grid. Everything runs on every card; the narrow convolution kernel (32 × 256 per group) needs
//! 18 KB of group memory and is replaced by the 64-row kernel where the card offers only the guaranteed 16 KB.

use pools::{GpuDevice, GpuError, NoDevice};

/// Bindings of every kernel: parameters, inputs A–D, output O.
pub(crate) const BINDINGS: u32 = 6;

/// Threads per group of the 1-D kernels.
pub(crate) const GROUP: u32 = 256;

/// One pipeline of the set.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kernel {
    /// convolution, portable, 8 rows per thread (128 rows per group)
    Conv128,
    /// convolution, portable, 4 rows per thread (64 rows per group)
    Conv64,
    /// convolution, portable, 4 rows per thread, 32 rows × 256 pixels per group (layers of ≤ 32 output channels)
    Conv32,
    Gemm,
    LayerNorm,
    GroupNorm,
    Softmax,
    /// attention with heads of 16, 32, 64
    Attention16,
    Attention32,
    Attention64,
    Merge,
    Im2col,
    GatePool,
    Eltwise,
    Pool,
    Resize,
    Sample,
    Transpose,
    /// multi-scale deformable attention (sampling and weighted sum)
    Deform,
    /// additive attention bias from mask logits (masked attention)
    MaskBias,
    /// convolution of pixel-major maps of any plane size (3×3, 1×1 with stride 1 or 2, transposed k×k with stride k)
    ConvMap,
    /// bilinear resampling of pixel-major maps
    ResizeMap,
}

/// Pipeline constants (`override` values) of a kernel.
type Constants = &'static [(&'static str, f64)];

/// Shader, entry point and constants of each kernel.
const TABLE: [(Kernel, Src, &str, Constants); 22] = [
    (Kernel::Conv128, Src::Conv, "conv", &[("RM", 8.0), ("TY", 16.0)]),
    (Kernel::Conv64, Src::Conv, "conv", &[("RM", 4.0), ("TY", 16.0)]),
    (Kernel::Conv32, Src::Conv, "conv", &[("RM", 4.0), ("TY", 8.0)]),
    (Kernel::Gemm, Src::Gemm, "gemm", &[]),
    (Kernel::LayerNorm, Src::Misc, "layer_norm", &[]),
    (Kernel::GroupNorm, Src::Misc, "group_norm", &[]),
    (Kernel::Softmax, Src::Misc, "softmax", &[]),
    (Kernel::Attention16, Src::Misc, "attention", &[("HD", 16.0)]),
    (Kernel::Attention32, Src::Misc, "attention", &[("HD", 32.0)]),
    (Kernel::Attention64, Src::Misc, "attention", &[("HD", 64.0)]),
    (Kernel::Merge, Src::Misc, "merge", &[]),
    (Kernel::Im2col, Src::Misc, "im2col", &[]),
    (Kernel::GatePool, Src::Misc, "gate_pool", &[]),
    (Kernel::Eltwise, Src::Misc, "eltwise", &[]),
    (Kernel::Pool, Src::Misc, "pool", &[]),
    (Kernel::Resize, Src::Misc, "resize_bilinear", &[]),
    (Kernel::Sample, Src::Misc, "sample_bilinear", &[]),
    (Kernel::Transpose, Src::Misc, "transpose", &[]),
    (Kernel::Deform, Src::Misc, "deform_attention", &[]),
    (Kernel::MaskBias, Src::Misc, "mask_bias", &[]),
    (Kernel::ConvMap, Src::Direct, "conv_nhwc", &[]),
    (Kernel::ResizeMap, Src::Direct, "resize_nhwc", &[]),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Src {
    Conv,
    Gemm,
    Misc,
    Direct,
}

pub(crate) const CONV_WGSL: &str = include_str!("conv.wgsl");
pub(crate) const GEMM_WGSL: &str = include_str!("gemm.wgsl");
pub(crate) const MISC_WGSL: &str = include_str!("misc.wgsl");
pub(crate) const DIRECT_WGSL: &str = include_str!("direct.wgsl");

/// The pipelines on one device.
pub(crate) struct Kernels {
    pub layout: wgpu::BindGroupLayout,
    pipes: Vec<(Kernel, wgpu::ComputePipeline)>,
    /// the device has the group memory of the narrow convolution kernel ([`Kernel::Conv32`])
    pub narrow: bool,
}

static KERNELS: pools::GpuPath<Kernels> = pools::GpuPath::new("neural networks");

/// Group memory of the narrow convolution kernel (two stages of 8 × 32 weights and 8 × 256 pixels).
const NARROW_BYTES: u32 = 18432;

impl Kernels {
    /// # Safety
    /// Every loop of the kernels ends (bounds from the parameters, steps of 1, fixed steps or halving).
    unsafe fn new(dev: &'static GpuDevice) -> Result<Kernels, NoDevice> {
        let l = &dev.limits;
        if l.max_storage_buffers_per_shader_stage < BINDINGS || l.max_compute_invocations_per_workgroup < GROUP || l.max_compute_workgroup_storage_size < 16384 {
            return Err(NoDevice::NoCard);
        }
        let narrow = l.max_compute_workgroup_storage_size >= NARROW_BYTES;
        pools::gpu_device::validated(&dev.device, || {
            let entries: Vec<_> = (0..BINDINGS)
                .map(|binding| wgpu::BindGroupLayoutEntry {
                    binding,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: binding < BINDINGS - 1 }, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                })
                .collect();
            let layout = dev.device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("nn"), entries: &entries });
            let pl = dev.device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            // SAFETY (all four): passed on from the caller
            let conv = unsafe { pools::trusted_shader(&dev.device, "nn conv", CONV_WGSL) };
            let gemm = unsafe { pools::trusted_shader(&dev.device, "nn gemm", GEMM_WGSL) };
            let misc = unsafe { pools::trusted_shader(&dev.device, "nn misc", MISC_WGSL) };
            let direct = unsafe { pools::trusted_shader(&dev.device, "nn direct", DIRECT_WGSL) };
            let pipes = TABLE
                .iter()
                .filter(|(kernel, ..)| narrow || *kernel != Kernel::Conv32)
                .map(|(kernel, src, entry, constants)| {
                    let module = match src {
                        Src::Conv => &conv,
                        Src::Gemm => &gemm,
                        Src::Misc => &misc,
                        Src::Direct => &direct,
                    };
                    let compilation_options = wgpu::PipelineCompilationOptions { constants, ..Default::default() };
                    let p = dev.device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(entry), layout: Some(&pl), module, entry_point: Some(entry), compilation_options, cache: pools::pipeline_cache() });
                    (*kernel, p)
                })
                .collect();
            Kernels { layout, pipes, narrow }
        })
    }

    pub fn pipe(&self, k: Kernel) -> &wgpu::ComputePipeline {
        &self.pipes.iter().find(|p| p.0 == k).expect("kernel of the set").1
    }
}

/// The kernels on the shared device.
pub(crate) fn kernels() -> Result<&'static Kernels, GpuError> {
    // SAFETY: see `Kernels::new`
    KERNELS.state(|dev| unsafe { Kernels::new(dev) }).map_err(|e| match e {
        NoDevice::NoCard | NoDevice::Building => GpuError::Unavailable,
        NoDevice::Failed(m) => GpuError::Failed(m.clone()),
    })
}

/// The kernels for a test (`None` without a card; a failed build panics).
pub(crate) fn kernels_for_test() -> Option<&'static Kernels> {
    // SAFETY: see `Kernels::new`
    KERNELS.for_test(|dev| unsafe { Kernels::new(dev) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shaders as the backends get them (the `override` constants fixed, as wgpu does for the pipelines).
    fn check(src: &str) {
        let module = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(src)));
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).unwrap_or_else(|e| panic!("{e:?}"));
        naga::back::msl::write_string(&module, &info, &Default::default(), &Default::default()).unwrap_or_else(|e| panic!("MSL: {e:?}"));
        let mut hlsl = String::new();
        let opts = naga::back::hlsl::Options { shader_model: naga::back::hlsl::ShaderModel::V5_1, ..Default::default() };
        naga::back::hlsl::Writer::new(&mut hlsl, &opts, &Default::default()).write(&module, &info, None).unwrap_or_else(|e| panic!("HLSL: {e:?}"));
        naga::back::spv::write_vec(&module, &info, &Default::default(), None).unwrap_or_else(|e| panic!("SPIR-V: {e:?}"));
    }

    #[test]
    fn shaders_translate_for_every_backend() {
        for (kernel, src, _, constants) in TABLE {
            let mut s = match src {
                Src::Conv => CONV_WGSL,
                Src::Gemm => GEMM_WGSL,
                Src::Misc => MISC_WGSL,
                Src::Direct => DIRECT_WGSL,
            }
            .to_string();
            for (name, _) in constants {
                assert!(s.contains(&format!("override {name}:")), "{kernel:?}: no override {name}");
            }
            // every override as the pipeline fixes it (its own value or the default)
            let lines: Vec<String> = s.lines().filter(|l| l.starts_with("override ")).map(String::from).collect();
            for from in lines {
                let name = from["override ".len()..].split(':').next().unwrap().to_string();
                let to = match constants.iter().find(|c| c.0 == name) {
                    Some((_, v)) => format!("const {name}: u32 = {}u;", *v as u32),
                    None => from.replacen("override", "const", 1),
                };
                s = s.replace(&from, &to);
            }
            check(&s);
        }
    }
}
