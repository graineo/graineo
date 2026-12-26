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

Further cameras: add one more file under `data/cameras/<make>/` and list it here and in
`crates/raw/UPSTREAM-GAPS.md`. This whole directory goes away once a rawler release knows all listed cameras
(`raw::upstream_cameras` test).
