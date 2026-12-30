//! A pipeline the driver's shader compiler refuses although wgpu accepted the shader (Direct3D's FXC, report: Radeon R9
//! M370X on Windows 10, black exports): an internal error of wgpu, not a validation error. The setup must fail, so the
//! processor computes, and a job that uses such a pipeline anyway must not count as clean. Own test binary: the hook
//! is process-wide.

#![cfg(target_os = "macos")]

use pools::gpu_device::{validated, NoDevice};
use pools::gpu_scope::JobScope;

const SHADER: &str = "@group(0) @binding(0) var<storage, read_write> o: array<u32>; @compute @workgroup_size(1) fn main() { o[0] = 7u; }";

fn pipeline(device: &wgpu::Device, label: &str) -> wgpu::ComputePipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(label), layout: None, module: &module, entry_point: Some("main"), compilation_options: Default::default(), cache: None })
}

#[test]
fn a_refused_pipeline_is_a_failed_setup_and_never_a_clean_job() {
    let Ok(dev) = pools::gpu_device::shared() else {
        eprintln!("no GPU, skipped");
        return;
    };
    pools::refuse_gpu_pipelines(&["refused"]);
    let r = validated(&dev.device, || pipeline(&dev.device, "refused one"));
    assert!(matches!(r, Err(NoDevice::Failed(_))), "the setup of a refused pipeline passed");
    assert!(validated(&dev.device, || pipeline(&dev.device, "good one")).is_ok(), "a pipeline that was not refused failed");

    // a pipeline made and used inside one job: the job is not clean, and the session counts an error
    let errors = pools::gpu_errors();
    let scope = JobScope::open(&dev.device, "refused pipeline test");
    let p = pipeline(&dev.device, "refused two");
    let mut enc = dev.device.create_command_encoder(&Default::default());
    {
        let mut pass = enc.begin_compute_pass(&Default::default());
        pass.set_pipeline(&p);
        pass.dispatch_workgroups(1, 1, 1);
    }
    dev.queue.submit([enc.finish()]);
    assert!(!scope.close(), "a job with a refused pipeline counted as clean");
    assert!(pools::gpu_errors() > errors, "the error was not counted");
}
