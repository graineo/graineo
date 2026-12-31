# Changes relative to egui-wgpu 0.37.0 (MIT OR Apache-2.0)

Made for graineo (November 2026). Everything else is unchanged.

- `src/lib.rs`: `PREFER_FLOAT_SURFACE` (static flag) – `preferred_framebuffer_format` then picks
  `Rgba16Float` if the surface offers it. egui still uses its gamma-space shader path (the format is not
  sRGB), so UI colours and blending are the same as on an 8-bit surface.
- `src/winit.rs`: a `Rgba16Float` surface is configured with `SurfaceColorSpace::ExtendedSrgb`
  (sRGB-encoded values, below 0 / above 1 allowed: colours outside sRGB and HDR highlights).
- `src/renderer.rs`: `Renderer::register_photo_texture` (a native texture marked as photo, optionally
  HDR) and `Renderer::set_photo_proof` (colour proof as part of the uniform buffer); the texture flags get
  two more bits (photo, HDR), `NUM_TEXTURE_FLAGS` 6 → 32.
- `src/egui.wgsl`: `Locals.photo_proof` and `photo_proof()`: for photo textures only, limit to a proof
  colour space and/or mark pixels outside it (soft proof, gamut warning); other textures pass unchanged.
- `src/capture.rs`: screenshots of a `Rgba16Float` surface (clamped to 8 bit for the image; the
  unclamped values are kept in `LAST_FLOAT_CAPTURE` for measurements).
- `src/renderer.rs` (25.11.2026): `update_buffers` no longer panics when `queue.write_buffer_with` returns
  `None` (device lost or invalid after a graphics switch or sleep): the error is logged once, the slices are
  cleared and the frame is skipped (`render` draws nothing). `render` no longer panics on missing slices.
  Test hook `TEST_STAGING_FAILURE` (static flag) simulates the failure.
- `src/winit.rs` (29.11.2026): `recreate_surface` drops the old surface (and its swap chain) before the new one is
  created and configured. Direct3D 12 allows one swap chain per window; with the old one still alive the new
  `CreateSwapChainForHwnd` fails (E_ACCESSDENIED, wgpu: "swapchain creation"), so recreating a lost or invalid surface could not work
  there.
- `src/lib.rs`, `src/winit.rs` (29.11.2026; 10.12.2026 `TEST_SURFACE_STATUS` with Validation, Timeout or Occluded instead of the flag `TEST_SURFACE_INVALID`): test hook (clears itself) – the next
  frame is handled as if `get_current_texture` had returned that status.
- `src/renderer.rs`, `src/egui.wgsl` (07.12.2026): `Renderer::set_display_profile` and `Locals.display_profile` – last
  step of every pixel (`display_transform()`): sRGB → monitor profile (matrix linear sRGB → display RGB, inverse
  transfer curve per channel as a 64-node table). All zero: off (macOS, sRGB monitors).
- `Cargo.toml`, `src/renderer.rs`, `src/capture.rs`, `src/winit.rs` (10.12.2026): built against wgpu 31 instead of 30
  (egui-wgpu 0.37/0.38 require wgpu 30): `TextureDescriptor::texture_binding_view_dimension: None` (four textures),
  `TextureFormat::is_srgb` → `has_srgb_suffix`. Nothing else of egui-wgpu changes.
- `src/lib.rs`, `src/winit.rs` (10.12.2026): `PAINT_STAGE` (static, the step `paint_and_update_textures` is in:
  prepare, acquire = `get_current_texture`, submit, present; idle outside) and `FRAMES_PRESENTED` (counter), for
  graineo's UI watchdog: a UI thread that does not answer is then known to hang in the graphics driver or to wait in the
  event loop. Nothing else changes.
- `src/winit.rs` (24.12.2026): `FRAMES_PRESENTED` and `TEST_SURFACE_STATUS` only for the root viewport: with a second window
  open, its frames must not count as frames of the main window (`surface_recovery.rs`, `ui_watchdog.rs`).
- `src/renderer.rs`, `src/egui.wgsl` (28.12.2026): `averaged(id)` marks a texture id for one draw call; the shader then
  averages the texels under each screen pixel instead of one bilinear lookup (`sample_averaged`). `Averaging`
  (`Sharp` = Catmull-Rom, `Quick` = area) is set with `Renderer::set_averaging`; it travels in the second number of the
  texture flags uniform, 0 for every other texture. The second bind group of a texture is made when a marked id is first
  drawn. At 1:1 and enlarged, and for unmarked ids, the picture is the same as before. Used through graineo's crate
  `photo_minify`, whose tests compare it with a processor reference.
