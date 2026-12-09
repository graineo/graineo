# Modifications to rawler 0.8.0

This directory holds rawler 0.8.0 (dnglab, LGPL-2.1, see `LICENSE`) exactly as published on crates.io, used by
graineo through `[patch.crates-io]` in the workspace `Cargo.toml`. Changes:

1. Added `data/cameras/canon/r1.toml` (Canon EOS R1). rawler 0.8.0 does not know this camera and builds its camera
   list into the library at compile time, so the description cannot be added at run time. Colour matrix from LibRaw
   (`src/tables/colordata.cpp`, "Canon EOS R1", LGPL-2.1/CDDL). Modes `raw` and `craw`; hint `activearea_bug` as for
   the EOS R5 Mark II (only takes effect when the file's active area overflows its crop; otherwise rawler asserts). Checked with five full-size R1 files (ISO 100–640, one portrait): black 512 (ISO 640: 2048), white 14351, active area 132+124 6022×4014, crop 144+136 6000×4000, the hint does not take effect; `craw` not yet checked with a real file.
2. Removed `data/testdata/` (32 MB of sample files used only by rawler's own test suite; not needed to build).
3. Removed the crates.io marker files `.cargo-ok` and `.cargo_vcs_info.json`.

Further cameras: add one more file under `data/cameras/<make>/` and list it here and in
`crates/raw/UPSTREAM-GAPS.md`. This whole directory goes away once a rawler release knows all listed cameras
(`raw::upstream_cameras` test).
