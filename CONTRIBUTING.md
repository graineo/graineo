# Contributing to graineo

Thank you for your interest, it is good to have you here. graineo is a spare-time project with one maintainer, so reviews and answers can take a while. Small, focused pull requests are the easiest to review.

You do not have to write code. A good bug report, a sample file from a camera that does not work yet, a better translation or a test on Windows or Linux helps just as much.

## Where to go

- **Question or loose idea:** [Discussions](https://github.com/graineo/graineo/discussions).
- **Bug:** an [issue](https://github.com/graineo/graineo/issues) with the template “Bug report”. In the app, **Help → Report a Problem …** fills in version and system for you.
- **Camera or file that does not work:** the template “Camera or file not supported”. A sample file helps most.
- **Small fix:** just open a pull request.
- **Larger change, new feature, or anything that changes how pictures look:** open an issue first and describe what you want to do. That saves both of us work if the idea does not fit or somebody is already on it.
- **Security issue:** never as a public issue, see [SECURITY.md](SECURITY.md).

## How your change gets into graineo

- `main` shows the last release.
- `next` shows the coming release. It is updated whenever something is finished and tested, not with every step, and it is not a release: use it with a data folder of its own (see below).

Day-to-day work happens outside this repository, so both can be a little behind.

1. Fork the repository and start a branch from `next`.
2. Open the pull request against `next`. One against `main` is fine too. If it does not fit the newer state, that is not your problem: the maintainer adapts it.
3. The maintainer reviews and tests it.
4. It ships with one of the next releases.

A pull request may be changed before it is merged (squash, rebase, wording). There are no automatic checks for pull requests yet, so please say what you tested.

## Building and testing

What you need is listed under “Build from source” in the [README](README.md). How the code is organised is in [ARCHITECTURE.md](ARCHITECTURE.md).

```sh
cargo check -p graineo                               # does it compile?
cargo build --release -p graineo -p graineo-dev      # the app and the developer tool
cargo test --release -p <crate>                      # tests of the crate you changed
cargo test --release -p develop --features spp-gpu   # develop: with the GPU path for Merrill
```

- **Please add a test where it makes sense.** For a bug fix: a small one that fails without your change. For new logic or a new calculation: one that checks the result. Texts, translations and pure looks need none. Tests usually sit at the end of the same file. If you are not sure how to write one, send the change anyway and say so; the maintainer adds it.
- **Never test with your real library.** Give every development build a data folder of its own:

  ```sh
  GRAINEO_DATA_DIR=/tmp/graineo-test GRAINEO_NO_XMP=1 target/release/graineo
  ```

  Open copies of photos, not your only originals. Start test programs through `cargo test`, not directly.
- Tests that need sample photos which cannot be part of the repository are **skipped** when the files are missing; they print a short note. `GRAINEO_TEST_RAW_DIR=<folder with RAW files>` enables some of them. Others need particular files of the maintainer, who runs them for you.
- **Sigma development must stay bit-identical** on its reference path. `scripts/check.sh` checks that, but needs the maintainer's files. If you touch `crates/x3f`, `crates/develop` or `third_party/x3fuse-core`, say so in the pull request.
- **Windows** can be checked from a Mac with `cargo check --target x86_64-pc-windows-gnu -p graineo` (toolchain: `scripts/bundle-windows.sh`). Mac-only parts sit behind `#[cfg(target_os = "macos")]` with a fallback. If you cannot test a system, just say so.

## Changes to image processing and speed

- **View and export must match.** Preview, zoomed view and export of the same photo have to look the same.
- **GPU code needs a processor version** that gives the same picture and takes over when there is no card, too little memory or an error. Keep data on the card between steps instead of reading it back. The rules are under “GPU and processor” in [ARCHITECTURE.md](ARCHITECTURE.md).
- **Add a test that compares both,** ideally on a small synthetic picture so that it runs everywhere. `crates/rawdev/tests/gpu_xtrans_small.rs` is a good example.
- **A new shader file or entry point must translate for Direct3D, Vulkan and Metal.** The tests with `translate` in their name check that without a graphics card: `cargo test --release -p develop translate`. Add your shader there. Please avoid writing to a vector component picked by a loop variable (`v[i] = …`): the Direct3D compiler unrolls every loop around it and may refuse the shader.
- **A result does not have to be bit-identical** to the old one (apart from the Sigma reference path), but say how large the difference is: mean and largest difference, and which photos and settings you compared.
- **Look at the result at 100 % and larger,** including fine texture. Numbers alone miss a lot.
- **For speed,** give times before and after, median of several runs, with computer, memory, photo size and settings, and say what you did not measure. Please mention the memory use too: many people run graineo with 16 GB or less.

## Code

- Keep the formatting of the surrounding code (lines up to about 160 characters). Please do not run `cargo fmt` over whole files. Keep `cargo clippy` quiet for the code you touch.
- Names, comments and messages for developers are in English. Every new source file starts with a `//!` line that says what it is for.
- `main.rs`, `library_ui.rs` and `lr.rs` in `crates/app/src` are large: put new things in a module of their own and keep changes there small.
- In many crates, files, time and threads go through `sysdirs::{vfs, clock, thread}` instead of `std`, so that the browser version works. `cargo clippy` tells you where.
- Edits, ratings and other library data are written only through `library::store`. A change to the database schema needs an issue first.
- Never write to original photos. Metadata goes into the library and, if switched on, into XMP sidecars.
- Do not block the interface: no computing, file reading or waiting for a lock while drawing, and system file dialogs only through `file_dialog.rs`.
- Files, folders and metadata keys the app writes have English names.

## Interface and texts

- Panels stay where they are, nothing jumps. One highlighted main button per window. Short labels; explanations go into tooltips (`lr::hover_tip`, with a shortcut `lr::tip_key`).
- Colours come from `lr.rs`, so that all themes work. Shortcuts are defined in `shortcuts.rs`.
- **Texts are written in German in the code** and wrapped in `crate::tr("…")` or `crate::trf!("… {a}", a = …)`; the German text is the key. The translations are in `crates/app/locales/`: `en-ui.tsv`, `fr-ui.tsv`, `es-ui.tsv`, `ja-ui.tsv`. `python3 scripts/i18n-keys.py --languages` counts missing ones, `--list <file>` writes the texts that have no English entry yet.
- No German? Write the English text in the pull request and the maintainer adds the German one. French, Spanish and Japanese are welcome but can be added later.

## Translations

French, Spanish and Japanese are machine-translated, so corrections by native speakers are very welcome, and you do not need to build anything:

- Open the file of your language in `crates/app/locales/`. Each line is the German text, a tab, and the translation. Change only the part after the tab.
- Keep placeholders such as `{n}`, `\n` and `**` as they are.
- You can edit the file on GitHub, which opens a pull request for you. Or write an issue with the text you saw and a better one.

## Photos in tests, issues and pull requests

Only use photos you took yourself, or photos whose licence allows it (name the source). No recognisable people. Please do not add sample photos to the repository; link to them instead, for example on [raw.pixls.us](https://raw.pixls.us/).

## Licence and origin

graineo does not ask for a contributor licence agreement. Instead, every commit must carry a `Signed-off-by` line, which certifies the [Developer Certificate of Origin 1.1](https://developercertificate.org/): you wrote the change, or you have the right to submit it under the project's licence.

```sh
git commit -s -m "Fix crash when opening an empty folder"
```

The name and e-mail address in your commits become public.

All contributions are accepted under **GPL-3.0-only** (see [LICENSE](LICENSE)).

- Code and formulas from projects with a compatible licence, such as darktable or RawTherapee, are welcome with a source note in the code and an entry in [THIRD_PARTY.md](THIRD_PARTY.md).
- **Bundled libraries** in `third_party/` may be changed if there is no good way around it. Describe the change in the `MODIFICATIONS.md` of that folder.
- **Not accepted:** code, profiles, presets, tables or models taken from proprietary software, and code reconstructed from its program files. This also holds when an AI assistant did the work. Describing a file format, or comparing pictures you made yourself, is fine. If you are not sure about a source, ask before you send it.

## Working with an AI assistant

That is fine, and the same rules apply. You sign the commits, so you answer for what is in them: read and understand the change, and run the tests yourself. A short note in the pull request that you used one is welcome, but not required. [AGENTS.md](AGENTS.md) has the short version for assistants; many tools read it on their own.

## Pull requests

- One topic per pull request, with a short description of what and why.
- Say how you tested it, and what you could not test.
- Screenshots for interface changes, comparison pictures for image processing.
- If users will notice the change, add one sentence for the changelog to the description. Please leave `CHANGELOG.md` itself alone, it is written with each release.
