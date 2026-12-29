# AGENTS.md

Notes for AI coding assistants working on graineo, a RAW developer and photo library in Rust (egui, wgpu) for macOS, Windows and Linux. [CONTRIBUTING.md](CONTRIBUTING.md) has the full rules and wins if the two ever differ. The crates and how they fit together are in [ARCHITECTURE.md](ARCHITECTURE.md). Read both before a larger change.

## Never

- Never start the app or a test with the user's real library. Set `GRAINEO_DATA_DIR=<empty folder>`, and for the app also `GRAINEO_NO_XMP=1` (not for `cargo test`). Run tests through `cargo test`, never by starting a test binary directly.
- Never write to, move or delete original photos. Work on copies.
- Never bring in code, tables, profiles or models from proprietary software, and do not reconstruct code from its program files for a contribution. Code from open projects needs a compatible licence and a source note.
- Never add photos to the repository.
- Do not push, sign off commits, or open issues and pull requests on your own. The person you work for reads the change, tests it and signs it.

## Where things go

- Interface: `crates/app`, one module per feature. In `main.rs`, `library_ui.rs` and `lr.rs` add only the call.
- Sigma: `crates/x3f` reads, `crates/develop` develops. Other cameras: `crates/raw` decodes, `crates/rawdev` develops. Film: `crates/develop/src/film.rs` and `third_party/spektrafilm-rs`.
- Library and metadata: `crates/library`, written only through `store.rs`.
- GPU or processor, memory, thread pools: `crates/pools`.
- Changes in `third_party/` are noted in the `MODIFICATIONS.md` of that folder.

Look for an existing owner before you add state or a second way of doing the same thing.

## Build and test

```sh
cargo check -p graineo
cargo test --release -p <crate you changed>
cargo test --release -p develop --features spp-gpu
python3 scripts/i18n-keys.py --languages
```

The workspace is large: check and test only what you touched. A test that prints “skipped” did not run; do not report it as passed. A bug fix comes with a small test that fails without it, new logic with one that checks the result. Do not reformat files.

## Image processing

- Preview, zoomed view and export must show the same picture.
- Every GPU stage has a processor version with the same result, used without a card, when memory is short and after an error. The choice is made in `pools::exec`, not in the caller.
- Keep pictures on the card between stages. Book long-lived buffers in `pools::gpu_ledger`. Cut long work into several submits.
- Add a test that compares both versions, as in `crates/rawdev/tests/gpu_xtrans_small.rs`.
- The Sigma reference path stays bit-identical. If a cached stage changes its output, raise its version number.

## Interface

- Visible text is German in the code, wrapped in `crate::tr` / `crate::trf!`, with translations in `crates/app/locales/`. Everything else is English.
- While drawing: no computing, no file or database access, no waiting for locks.
- Colours from `lr.rs`, shortcuts in `shortcuts.rs`, file dialogs through `file_dialog.rs`. The layout must not jump.
- The name is written graineo, always in lower case.

## Before you hand over

Keep the change to one topic. Tell the person what you changed, which commands you ran with what result, what you measured (computer, photo, settings), and what is untested. Never claim a test or measurement that did not happen.
