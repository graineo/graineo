# Modifications to rawler 0.8.0

This directory holds rawler 0.8.0 (dnglab, LGPL-2.1, see `LICENSE`) exactly as published on crates.io, used by
graineo through `[patch.crates-io]` in the workspace `Cargo.toml`. Changes:

1. Added `data/cameras/canon/r1.toml` (Canon EOS R1). rawler 0.8.0 does not know this camera and builds its camera
   list into the library at compile time, so the description cannot be added at run time. Colour matrix from LibRaw
   (`src/tables/colordata.cpp`, "Canon EOS R1", LGPL-2.1/CDDL). Modes `raw` and `craw`; hint `activearea_bug` as for
   the EOS R5 Mark II (only takes effect when the file's active area overflows its crop; otherwise rawler asserts). Checked with five full-size R1 files (ISO 100–640, one portrait): black 512 (ISO 640: 2048), white 14351, active area 132+124 6022×4014, crop 144+136 6000×4000, the hint does not take effect; `craw` not yet checked with a real file.
2. Removed `data/testdata/` (32 MB of sample files used only by rawler's own test suite; not needed to build).
3. Removed the crates.io marker files `.cargo-ok` and `.cargo_vcs_info.json`.

4. Pentax lens names (graineo): `src/decoders/pef.rs` resolves the lens from the makernote's lens record in
   `lens_from_makernote` (now shared, with the focal length and f-number of the shot as a second try for third-party
   lenses that share one ID); `src/decoders/dng.rs` uses it for Pentax and Ricoh DNG files, whose makernote is stored as DNG
   private data (tag 0xC634, "PENTAX \0" layout) or in the EXIF makernote tag; `src/lens.rs` got `resolve_quiet`
   (resolve without the warning). `data/lenses/k_mount/pentax.toml`: five entries appended (HD PENTAX-FA 43 mm, 77 mm and
   31 mm Limited, HD PENTAX-DA Fisheye 10-17 mm, Irix 45 mm F1.4), ID-to-name facts from ExifTool's Pentax lens table
   (`pentaxLensTypes`, 13.65); no code taken from it.

5. Makernotes read without panics (graineo): `src/formats/tiff/ifd.rs` `parse_makernote` checks every look at the
   block against its length (a short or damaged makernote panicked on the slices) and checks the byte-order mark
   against the IFD behind it (`plausible_order`: a Pentax K-70 JPEG writes "AOC\0MM" in front of a little-endian
   IFD; the order whose entry count fits the block wins). `src/decoders/orf.rs` `parse_makernote`: bounds-checked,
   the `assert_eq!` on the OM SYSTEM byte order is an error instead. `src/decoders/pef.rs`: a makernote that cannot
   be read no longer fails `PefDecoder::new`.

6. Panasonic RAW without a format number (graineo): `src/decoders/rw2.rs` `decode_panasonic` returns an error for an
   unknown raw format instead of `todo!()`. Files of the DMC-FZ50 and Leica Digilux 3 store plain 16-bit values and no
   format number; read only up to the preview they looked like an unknown format and every preview logged a crash.

7. Colour matrices of four medium-format backs (graineo): `data/cameras/phase_one/iq3_100mp_trichr.toml`,
   `iq3_100mp.toml`, `iq150.toml` and `data/cameras/leaf/credo50.toml` held diagonal placeholders (no colour
   separation): orange came out pink, blue teal. Replaced by
   - IQ3 100MP Trichromatic: measured by graineo on the ColorChecker of a CC0 sample of raw.pixls.us (mean ΔE00 2.0,
     each patch left out in turn 2.6; placeholder 14.3, matrix embedded in the file 6.9),
   - IQ3 100MP: the values rawler has for the IQ4 150MP,
   - IQ150 and Credo 50: the values rawler has for the Pentax 645Z (same sensor size and generation).
   The last two are stand-ins, chosen against the preview embedded in CC0 samples (mean ΔE00 of the colour: IQ3 100MP
   6.6 → 4.2, IQ150 12.7 → 4.6); no sample of the Credo 50 was available. `raw::upstream_cameras` checks that no camera of
   the list has a diagonal matrix.

8. `data/cameras/olympus/sp570uz.toml` (graineo): the D65 matrix did not fit the A matrix of the same file (mean ΔE00
   14.6 on ColorChecker colours, median of all cameras 3.4). Replaced by the values of LibRaw (LGPL-2.1/CDDL). No
   sample file was available.
9. `data/cameras/nikon/coolpix_p330.toml` (graineo): black level 0 → 3200 (200 as in LibRaw, on the 16-bit scale the
   file stores; smallest value in a CC0 sample 3424). Photos came out milky with a purple cast.
10. Files read instead of memory-mapped (graineo): `src/rawsource.rs` `RawSource::new` reads the whole file into memory; the
    dependency `memmap2` is gone (`Cargo.toml`). If a mapped file gets shorter or its network drive goes away, the system
    ends the program (SIGBUS); now it is an error. The mapping was requested whole (`WillNeed`) and read as many bytes
    from the drive, also for a look at the header only.

Further cameras: add one more file under `data/cameras/<make>/` and list it here and in
`crates/raw/UPSTREAM-GAPS.md`. This whole directory goes away once a rawler release knows all listed cameras
(`raw::upstream_cameras` test).
