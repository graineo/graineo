# Changes relative to eframe 0.37.0 (MIT OR Apache-2.0)

Made for graineo (December 2026). Everything else is unchanged.

- `Cargo.toml` (10.12.2026): the browser's `wgpu` dependency (only for `wasm32`) is wgpu 31 instead of 30, the same
  version graineo's egui-wgpu is built against (`third_party/egui-wgpu/MODIFICATIONS.md`); with two wgpu versions the
  browser painter (`src/web/web_painter_wgpu.rs`) did not compile. The desktop build does not use this dependency.
- `src/web/web_painter_wgpu.rs` (10.12.2026): the depth texture's descriptor names `texture_binding_view_dimension: None`
  (new field in wgpu 31, as in egui-wgpu).
- `src/native/viewport_windows.rs` (new), `src/native/mod.rs`, `src/native/wgpu_integration.rs`, `src/lib.rs` (25.12.2026):
  `eframe::viewport_window(id)` – the winit window of a viewport (event loop thread only). A deferred viewport's callback gets
  no `Frame`; graineo's second window needs its native window for the colour space and EDR of its layer, the monitor it is
  on and the list of monitors.
