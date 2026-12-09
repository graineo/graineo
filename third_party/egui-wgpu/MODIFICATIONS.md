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
- `src/lib.rs`, `src/winit.rs` (29.11.2026): test hook `TEST_SURFACE_INVALID` (static flag, clears itself) – the next
  frame is handled as if `get_current_texture` had returned `CurrentSurfaceTexture::Validation`.
- `src/renderer.rs`, `src/egui.wgsl` (07.12.2026): `Renderer::set_display_profile` and `Locals.display_profile` – last
  step of every pixel (`display_transform()`): sRGB → monitor profile (matrix linear sRGB → display RGB, inverse
  transfer curve per channel as a 64-node table). All zero: off (macOS, sRGB monitors).
