//! graineo addition: error scope of a setup on the graphics card that also sees what the shader compiler refuses.

/// The error scope of one setup or one job on the graphics card: validation errors of wgpu and internal ones. An
/// internal error is what the driver's shader compiler reports (Direct3D: FXC) for a shader wgpu itself accepted; a
/// validation scope alone lets it pass, and the pipeline that was not built would be used. Out-of-memory errors go on
/// to the uncaptured handler of the device. Not `Send`: opened and popped on one thread.
pub struct ErrorScope {
    // popped in reverse order of opening
    internal: wgpu::ErrorScopeGuard,
    validation: wgpu::ErrorScopeGuard,
}

impl ErrorScope {
    pub fn open(device: &wgpu::Device) -> ErrorScope {
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal = device.push_error_scope(wgpu::ErrorFilter::Internal);
        ErrorScope { internal, validation }
    }

    /// Closes the scope; the error it caught, the internal one first (the cause of later validation errors).
    pub fn pop(self) -> Option<wgpu::Error> {
        let internal = pollster::block_on(self.internal.pop());
        let validation = pollster::block_on(self.validation.pop());
        internal.or(validation)
    }
}
