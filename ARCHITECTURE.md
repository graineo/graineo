# Architecture

An overview for contributors. graineo is a Rust workspace; the interface is built with [egui](https://github.com/emilk/egui) 0.37 and rendered with [wgpu](https://wgpu.rs/) (Metal on macOS, Vulkan or DirectX 12 elsewhere). How to build and test is in [CONTRIBUTING.md](CONTRIBUTING.md).

## Crates

| Crate | Purpose |
|---|---|
| `crates/app` | The program `graineo`: interface, views, dialogs, background jobs. `main.rs`, `library_ui.rs` and `lr.rs` (shared widgets) are large; new features live in their own modules. Good places to start reading: `tool_rail.rs` (tool rail), `photo_screen.rs` (what is on screen for the current photo), `detail_plan.rs` (what is computed when), `shortcuts.rs`, `file_dialog.rs`, `prefs.rs`, `help.rs`, `import_ui.rs`. Translations in `locales/*.tsv`. |
| `crates/engine` | The seam between interface and computing core: jobs, live values, and the messages between the two when they run separately (browser version). Knows nothing of egui. |
| `crates/x3f` | Reading Sigma X3F files (Merrill, Quattro, older Foveon cameras), on top of `third_party/x3fuse-core`. |
| `crates/develop` | Sigma development: the three-layer pipeline (black level, colour, noise reduction, Fill Light, sharpening), Quattro specifics, geometry, layer mixer, film stage. |
| `crates/raw` | Non-Sigma RAW: decoding with rawler, demosaicing (RCD for Bayer, Markesteijn for X-Trans), highlight recovery, DNG colour, noise model and noise reduction, lens correction (own profiles, installed profiles, lensfun), camera looks (`looks/`, picture style from the maker notes). The processor versions here are the reference for the GPU versions in `rawdev`. |
| `crates/rawdev` | Developing those formats in the app: preview (≈ 2.8 MP), visible region, full resolution, white balance, starting values from imported catalogs, export. GPU versions of demosaicing, noise reduction, lens correction and output (`gpu/`, `gpu*.wgsl`). |
| `crates/merge_core`, `crates/hdr`, `crates/focus` | Merging several RAW files into one linear photo: the common core (loading frames, alignment, pyramid, demosaic and warp, cache file), exposure brackets (`hdr`) and focus stacks (`focus`). |
| `crates/sensor_view` | Analyses on the sensor mosaic (histogram, clipping, demosaic comparison, noise, defects, lens, sharpness). |
| `crates/legacy_names` | Names graineo 1.0 stored (German) and their translation: library migration to schema 20, old file names, old setting and report keys. The only place where the old names appear. |
| `crates/library` | The library: SQLite store (`library.sqlite`), catalog import (read-only), folder sync (FSEvents), preview cache, XMP sidecars, search (FTS5 and search by meaning), filters, duplicates, moving files with a journal and undo, card import, backup, modules, settings, update check. |
| `crates/masks` | Local adjustments (brush, gradients, ranges) with a GPU path and a CPU fallback. |
| `crates/segment` | Selection masks from the image: subject, people, click selection, sky, depth. |
| `crates/retouch` | Cloning and healing. |
| `crates/gainmap` | HDR gain map JPEGs, writing and reading. |
| `crates/photo_minify` | Draws a photo smaller than its texture so that it looks like a scaled export. |
| `crates/watermark` | Watermark for export and its preview. |
| `crates/print` | Page layout, page rendering, print files (PDF, JPEG, TIFF). |
| `crates/faces` | Faces: detection (Apple Vision on macOS, YuNet elsewhere) and recognition (SFace, own ONNX reader). |
| `crates/pools` | Where work runs: thread pools and priority gates, the shared GPU device, its memory book, the choice between GPU and processor. |
| `crates/nn_gpu` | Neural networks on the GPU: kernels and buffer planning. |
| `crates/photo_meta` | Plain data and parsers about photos, shared by the library and the engine. |
| `crates/foreign_catalog` | Read-only readers for metadata of other programs (Capture One, DxO PhotoLab, Nikon, XMP). |
| `crates/remote` | Browser access: a small HTTPS server inside the running app. |
| `crates/color` | Colour spaces, ICC profiles, conversions. |
| `crates/lensprof` | Own lens profiles: format, storage, flat-field measurement. |
| `crates/sysdirs` | System folders per platform, and the wrappers for files, time and threads that the browser version needs (`vfs`, `clock`, `thread`). |
| `crates/web-app`, `crates/web-probe` | Browser version: engine worker, page and build scripts; a headless measuring program. The interface is `crates/app` built for WebAssembly. |
| `crates/fuzzkit` | Small fuzzer for the readers of foreign files, used in tests. |
| `crates/graineo-dev` | Developer and measuring tool (`graineo-dev spphash`, `raw`, `sensor`, `looks`, …). |
| `third_party/x3fuse-core` | X3F decoder (Apache-2.0), changes in its `MODIFICATIONS.md`. |
| `third_party/spektrafilm-rs` | Spectral film model (GPL-3.0) with the spektrafilm film data (CC BY-SA 4.0). |
| `third_party/egui-wgpu`, `eframe`, `wgpu-hal` | Modified copies: floating-point window surface and photo textures; browser painter; noticing failed GPU jobs. |
| `third_party/rawler` | RAW decoder (LGPL-2.1) with added camera data. |

Every folder in `third_party/` has a `MODIFICATIONS.md` that lists what differs from the original.

Other folders: `scripts/` (bundling, checks, translation helpers), `tools/measure/` (measuring scripts behind the numbers in the changelog), `macos/quicklook/` (Finder previews for X3F). The website is [graineo.app](https://graineo.app); the old project page repository, [graineo.github.io](https://github.com/graineo/graineo.github.io), only redirects there.

## Principles

- **The library is the main store.** Ratings, flags, labels, keywords, virtual copies and edits live in `library.sqlite` and are read and written through `library::store`. XMP sidecars next to the photos are optional (setting `writeSidecars`, off by default); a background writer keeps them up to date when switched on. Existing sidecars are read once per file (on first import or a rebuild); changes made by other programs come in only through “Read sidecars …”. Photos opened from a folder outside the library keep using their sidecars.
- **Originals are read-only.** RAW files are never written to. The one exception for JPEG files is the option “Write metadata to JPEG files” (off by default): `library::embed_writer` replaces only the XMP and IPTC blocks, checks the result and swaps the file in one step. Nothing else may write to a photo.
- **Names the app writes are English:** `library.sqlite`, `previews`, `settings.json`, `modules`, `lens-profiles`, `.graineo/collections.json`, XMP namespace `https://graineo.github.io/ns/1.0/` with prefix `graineo:`; the tables, columns and stored values of the library too (schema 20). graineo 1.0 used German names; they appear only in `crates/legacy_names`, which migrates the library once (backup first, one transaction, checked) and translates old files and keys when they are read.
- **Data folders** come from `sysdirs`: `~/Library/Application Support/graineo/`, `~/Library/Caches/graineo/`, `~/Library/Logs/graineo/` on macOS; `%APPDATA%\graineo` and `%LOCALAPPDATA%\graineo` on Windows; the XDG folders on Linux. `GRAINEO_DATA_DIR` redirects all of them (use it for every test run).
- **Platforms:** macOS is the main system; Windows, Linux and the browser version are built from the same code. Platform differences live in `library::platform` and `crate::system`; Mac-only parts (Apple Photos, Vision, HDR, video, menu bar) use `#[cfg(target_os = "macos")]` with a fallback.
- **Interface thread:** never waits synchronously for a database write lock or a file dialog; background transactions stay short.
- **Computation:** each settings state renders the whole picture once; zoom and pan do not trigger new work (weaker computers compute only the visible part when zoomed in). Background work runs at low priority and with few threads.
- **Sigma development is guarded by checksums** (`scripts/check.sh`, references in `crates/graineo-dev/reference/sigma.txt`); a change that alters output on purpose updates the references and says why.

## GPU and processor

- **One device.** GPU work shares the device from `pools::gpu_device`, so a picture can stay on the card from one stage to the next (`pools::gpu_image`). The film simulation still opens a device of its own.
- **One decision.** Whether a stage runs on the card is decided in `pools::exec` (which way is preferred) and `pools::gpu_allowed` (whether a card can be used), not by the caller.
- **The processor is always there.** Image stages have a processor version that gives the same picture. It takes over without a card, when memory is short and when a job fails. A result from a failed job must never reach the screen, a file or a cache.
- **Memory is booked first.** Buffers that live longer than one stage are booked in `pools::gpu_ledger`. On many machines the card shares 16 GB or less with everything else.
- **Short jobs.** Long work is cut into several submits; Windows resets a card that is busy for about two seconds.
- **View and export match.** Whatever depends on the size of the rendering (grain, blur radii, sharpening) is scaled so that preview, zoomed view and export look the same.
- **Cached pictures carry a version.** If a change alters the output of a cached stage, its version number goes up (for Sigma `COMPUTE_PATH_VERSION` in `crates/develop/src/diskcache.rs`), otherwise old results stay on screen.

## Useful environment variables for development

| Variable | Effect |
|---|---|
| `GRAINEO_DATA_DIR=<folder>` | own data folder (library, previews, modules, settings, logs) |
| `GRAINEO_NO_XMP=1` | write no sidecar files anywhere (for running the app; not for `cargo test`, some tests write sidecars into their own temporary folders) |
| `GRAINEO_LIBRARY_NO_SYNC=1`, `GRAINEO_LIBRARY_SIDECARS=0` | no folder sync, no sidecar writing |
| `GRAINEO_NO_PHOTOKIT=1` | never ask Apple Photos |
| `GRAINEO_NO_SPLASH=1`, `GRAINEO_TAB=library\|develop\|prefs …`, `GRAINEO_IMAGE=<file>` | start state |
| `GRAINEO_SCREENSHOT="file.png@seconds"`, `GRAINEO_QUIT=<seconds>` | screenshot of the own window, quit after a delay |
| `GRAINEO_GPU=0` | no graphics card: everything on the processor |
| `GRAINEO_EXEC=reference` | every stage on its processor reference (table of all stages and their single switches: `crates/pools/src/exec.rs`) |
| `GRAINEO_GPU_TIMING=1` | time per GPU stage and the state of the memory book on stderr |
| `GRAINEO_TEST_RAW_DIR` | your own RAW files for some tests that are skipped otherwise |
