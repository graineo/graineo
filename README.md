<p align="center">
  <img src=".github/readme/icon.svg" width="96" alt="graineo icon">
</p>

<h1 align="center">graineo</h1>

<p align="center"><b>RAW &amp; Film, with Foveon support.</b><br>
A photo library, a RAW developer and a Film Lab in one – free, open source, and entirely on your own computer.<br>
<a href="https://graineo.app">graineo.app</a> · <a href="https://graineo.app/app/">Try it in the browser (beta)</a> · <a href="https://github.com/graineo/graineo/releases">Download</a> · <a href="CHANGELOG.md">What's new</a></p>

<p align="center"><img src=".github/readme/develop.jpg" alt="graineo Develop view with a Sigma Merrill photograph of a damselfly on a blade of grass" width="900"></p>

## What it is

graineo organises, develops and prints your photos. Scroll through tens of thousands of pictures, open one and work on it with your camera's colours – and, if you like, with film and paper simulated from measured data.

- **Library, developer and Film Lab in one app**, written in Rust, with GPU processing.
- **Every common RAW format:** Sigma Foveon (X3F), Fujifilm X-Trans, Canon, Nikon, Sony, Olympus/OM System, Pentax, Panasonic, Leica, Ricoh and more, plus DNG, JPEG, HEIC, TIFF and PNG.
- **Local and private:** no account, no cloud, no telemetry. Your originals stay as they are.
- **macOS, Windows and Linux.** Free software under the GPL-3.0.

## Sigma Foveon

graineo began as a developer for Sigma's Foveon cameras and still gives them special care:

- **Every Foveon generation:** Merrill, Quattro and the classic SD9 to SD15 and DP1 to DP2x.
- **A dedicated three-layer development**, separate from the Bayer/X-Trans path, with colour, noise reduction and highlight reconstruction for each generation.
- **Sensor view and layer mixer:** look at each layer on its own, map the layers freely to red, green and blue (for infrared, for instance) or blend them into black and white.
- **Fast:** a first picture right away, full quality computed on the graphics card; once rendered, zooming and panning re-render nothing.
- **Quick Look on macOS:** press the space bar in Finder to view X3F files, thumbnails included.

## Screenshots

| | |
|---|---|
| ![Library grid with the source panel and the info panel](.github/readme/library.jpg) | ![Film Lab with Kodak Portra 400, grain settings and the print panel](.github/readme/filmlab.jpg) |
| *Library: sources, grid and info panel.* | *Film Lab: Kodak Portra 400 on Portra Endura paper.* |
| ![Masks tool with a radial and a brush mask and a red overlay](.github/readme/masks.jpg) | ![Print module with a page layout and the sunset photograph](.github/readme/print.jpg) |
| *Masks: radial, brush and range masks, combined from parts.* | *Print: templates, page layout and output.* |

## Features

**Library &amp; import**
- Tens of thousands of photos on any drive, including a NAS. Filter by camera, lens, year, person, rating, aperture or ISO; search by words or by meaning.
- Import from cards, folders and Apple Photos: in place, copied or moved, copies verified with a checksum, with folder patterns per camera and import templates. The import keeps running in the background and resumes after an interruption.
- **Other programs:** ratings, labels and keywords come along from Capture One catalogs, darktable and Nikon sidecar files; foreign files are never changed.
- **Lightroom Classic catalogs:** ratings, keywords, collections, edits and faces come along; the catalog is only read.
- Collections and smart collections, keywords as a tree, series and stacks, RAW+JPEG pairs, duplicates, full IPTC metadata, “Move to …” with undo.
- Edits live in the library, which is backed up daily; XMP sidecars for other programs are optional.

**Develop**
- Non-destructive: white balance, tone, tone equalizer, curves, colour mixer, colour grading wheel, clarity and texture, dehaze, sharpening, and noise reduction guided by a measured noise model.
- Lens correction (the lensfun database and installed profiles, or measure your own lens), crop, perspective with guide lines, wide-angle correction.
- Presets with live previews, camera looks, virtual copies, auto sync across several photos, compare views, HDR display on Macs with an EDR screen.

**Masks &amp; retouch**
- Brush, linear and radial gradients, colour and luminance ranges, depth; parts can be added, subtracted or intersected.
- Clone, heal, red eye, object removal.

**Film &amp; Film Lab**
- Dozens of colour and black-and-white films and papers, simulated with [spektrafilm](https://github.com/andreavolpato/spektrafilm) from the films' dye densities, with grain and halation.
- Test strips, preflash and paper grade, dodge and burn, contact sheet, paper borders. Save the result as a look and use it in Develop, or export it as a LUT.

**Print &amp; export**
- Print module with page layouts, templates, contact sheets, ICC printer profiles and soft proof; output to a printer, PDF, JPEG or TIFF.
- Export to JPEG, TIFF, PNG, JPEG XL and WebP in sRGB, Display P3, Adobe RGB or ProPhoto, with templates, a pausable queue and “replace if changed”, and a maximum file size if needed; 32-bit TIFF, linear DNG and OpenEXR for raw files; HDR with gain maps.

**Interface:** tools can sit on the left or the right rail, and every view remembers its layout; English, German, French, Spanish and Japanese; dark, medium and light themes.

## AI features – optional and local

All AI features are optional. Their models are downloaded only when you switch a feature on, verified by checksum, and then run **on your computer**; no photo is uploaded.

- **Search by meaning** (“dog on a beach”), similar photos and similar duplicates.
- **Best Photos:** sort by aesthetics, with a personal scorer that learns from your own stars and flags.
- **People:** faces are found and recognised locally.
- **Masks:** subject, click selection, depth and sky.
- **Remove objects** in the retouch panel.
- **AI denoising** for raw files and Sigma Merrill photos.

Which connections the app makes, and when: [docs/privacy.md](docs/privacy.md).

## Speed and graphics cards

graineo computes what you are looking at first and keeps background work quiet. Each state of the settings is rendered once at full resolution; zooming and panning re-render nothing after that. Most processing runs on the graphics card (Metal on the Mac, Vulkan or DirectX 12 elsewhere). If a card fails or is missing, graineo repeats the work, switches to the integrated graphics or computes on the processor. On modest computers it adapts and computes only the visible part when you zoom in.

## Get it

**In the browser (beta):** [graineo.app/app](https://graineo.app/app/) runs graineo in your browser, on your own computer. Your photos are not uploaded. It has limits (no film simulation, for example) and is not as fast as the app.

The app:

graineo runs on **macOS 12 or later** (Apple silicon and Intel), **Windows 10 and 11** and **Linux** (x86_64 and aarch64); 8 GB of memory or more, 16 GB recommended. Packages are under [Releases](https://github.com/graineo/graineo/releases); updates are signed and installed from within the app.

### Build from source

You need:

- a current stable Rust via [rustup](https://rustup.rs/) (1.95 or later)
- a C compiler and libclang (used to build the X3F decoder)
  - **macOS** 12 or later: the Xcode Command Line Tools have both (`xcode-select --install`)
  - **Linux:** the packages listed in [`scripts/linux/Dockerfile`](scripts/linux/Dockerfile) (names for Ubuntu 22.04)
- about 10 GB of free disk space for a release build with tests

```sh
git clone https://github.com/graineo/graineo.git graineo
cd graineo
cargo build --release -p graineo        # the program: target/release/graineo
./scripts/bundle-macos.sh               # macOS only: builds graineo.app and installs it to ~/Applications
```

`bundle-macos.sh` replaces a graineo.app that is already in `~/Applications`.

The Windows package is built on a Mac with `scripts/bundle-windows.sh` (MinGW), the Linux package with `scripts/bundle-linux.sh`; the requirements are at the top of each script. Building on Windows itself has not been tried yet; if you do, please tell us how it went. A self-built app is only signed locally, so macOS may ask you to confirm the first start (right-click → Open). AI models are not part of the repository; the app downloads them when you switch a feature on.

To try a build without touching your own library, give it an empty data folder:

```sh
GRAINEO_DATA_DIR=/tmp/graineo-test target/release/graineo
```

## Your data

- Your originals are not changed. The one exception is an option that is off by default: “Write metadata to JPEG files” (Settings → Library) puts ratings, keywords and texts into your JPEG files; the picture itself stays the same. Ratings, keywords, people and edits are stored in the library (`library.sqlite`, an ordinary SQLite file), which is backed up once a day.
- Data folders on macOS: `~/Library/Application Support/graineo/` (library, settings, modules, backups), `~/Library/Caches/graineo/` (previews, can be deleted) and `~/Library/Logs/graineo/`. To uninstall, delete the app and these three folders. On Windows the data is in `%APPDATA%\graineo` and `%LOCALAPPDATA%\graineo`, on Linux in `~/.local/share/graineo`, `~/.cache/graineo` and `~/.local/state/graineo`.
- What goes online: a daily update check with GitHub (can be switched off), the one-time download of the models you switch on, and originals from iCloud via macOS. Details: [docs/privacy.md](docs/privacy.md).

## Feedback

Bugs and files that will not open: [issues](https://github.com/graineo/graineo/issues). In the app, **Help → Report a Problem …** fills in version and system for you, and you see everything before it is sent. Questions and ideas: [discussions](https://github.com/graineo/graineo/discussions). Security issues: [SECURITY.md](SECURITY.md). Contributions: [CONTRIBUTING.md](CONTRIBUTING.md) and [ARCHITECTURE.md](ARCHITECTURE.md); a short outlook is in [ROADMAP.md](ROADMAP.md). graineo is a spare-time project; answers can take a while.

## Built on open source

graineo stands on the work of others, most of all [spektrafilm](https://github.com/andreavolpato/spektrafilm) by Andrea Volpato (the spectral film model and the film data), [spektrafilm-rs](https://github.com/turbasvin/spektrafilm-rs), [X3Fuse](https://github.com/sagwaco/x3fuse) (reading Sigma X3F files), [rawler / dnglab](https://github.com/dnglab/dnglab) (decoding other RAW formats), [lensfun](https://lensfun.github.io/), [darktable](https://www.darktable.org/) and [RawTherapee](https://www.rawtherapee.com/) (demosaicing), [egui](https://github.com/emilk/egui) and [wgpu](https://wgpu.rs/). The full list with licenses, including the AI models: [THIRD_PARTY.md](THIRD_PARTY.md).

This product includes DNG technology under license by Adobe Systems Incorporated.

The photographs in the screenshots are the author's own and free RAW files from [Signature Edits](https://www.signatureedits.com/free-raw-photos/); see [THIRD_PARTY.md](THIRD_PARTY.md).

## License

graineo is free software under the [GPL-3.0-only](LICENSE). Bundled third-party components keep their own licenses; see [THIRD_PARTY.md](THIRD_PARTY.md). What changed: [CHANGELOG.md](CHANGELOG.md).

Sigma, Foveon, Fujifilm, X-Trans, Canon, Sony, Nikon, Olympus, OM System, Pentax, Panasonic, Leica, Ricoh, Kodak, Ilford, Apple, Adobe, Lightroom and other product names are trademarks of their owners. They are used only to describe the file formats the app reads, the catalogs it can import and the films it simulates. graineo is not affiliated with or endorsed by any of them.
