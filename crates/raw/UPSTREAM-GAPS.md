# Upstream gaps in rawler

graineo reads non-Sigma RAW files with [rawler](https://github.com/dnglab/dnglab) (LGPL-2.1), pinned exactly
(`rawler = "=0.8.0"`). Where rawler lacks something, a **workaround** fills the gap. Each workaround lives in its own
file under a `workarounds` module, starts with the same header (gap, affected files, rawler version when added,
upstream report, condition for removal, expiry test) and has an **expiry test** that compares rawler with the
workaround on a small synthetic file.

Our own corrections that are plain fixes (for example an unknown calibration illuminant counting as D65 in
`make_info`) are not workarounds: they stay where they are and are not listed here.

## Workarounds

| Workaround | Gap in rawler | Location | Added with rawler | Upstream report | Remove when | Expiry test |
|---|---|---|---|---|---|---|
| `lossy_dng` | 8-bit JPEG DNG (Lightroom "lossy compression", JPEG converted to DNG): Compression 7 with 8-bit streams is refused ("ljpeg: … found DQT" / "sof.precision 8"); Compression 34892 is decoded | `crates/raw/src/workarounds/lossy_dng.rs` | 0.8.0 | none | rawler decodes both variants and its raw values match ours within mean ΔE76 ≤ 1 | `upstream_gap_lossy_dng` |
| `dng_fast` | No partial reads: `RawSource::new` maps the whole file with `populate`, a source with only the start of the file cannot reach a preview stored behind the raw data (decoding the preview itself works) | `crates/library/src/preview/workarounds/dng_fast.rs` | 0.8.0 | none | rawler delivers the same preview from a source holding only the first megabyte (rest read on demand); measure thumbnail times on a memory card first | `upstream_gap_dng_fast` |
| `orf_fast` | The ORF decoder offers no embedded image (preview, full and thumbnail image all return nothing) | `crates/library/src/preview/workarounds/orf_fast.rs` | 0.8.0 | none | rawler returns the maker note preview of an ORF (same size, mean difference ≤ 1 code) | `upstream_gap_orf_fast` |
| `cr3_fast` | To show a CR3 preview rawler maps the whole file and decodes the full-size JPEG instead of PRVW (about 10× slower) | `crates/library/src/preview/workarounds/cr3_fast.rs` | 0.8.0 | none | rawler returns PRVW from the start of the file in comparable time | manual: time `raw_preview` on a CR3 with and without the reader, compare images |
| `nef_fast` | Only the full-size JPEG of a NEF (seconds per thumbnail); no HE NEF at all; JPEGs of 3FR, MOS, ERF, DCR, KDC, MEF, PEF, ARW not offered or full size only | `crates/library/src/preview/workarounds/nef_fast.rs` | 0.8.0 | none | rawler offers the medium JPEGs and decodes HE NEF | manual: `GRAINEO_TEST_NEF_DIR=… cargo test -p library nef_fast_matches_the_raw_reader`, compare times |
| `srw_fast` | No SRW preview (full-size JPEG without Compression entry, medium JPEG behind the maker note) | `crates/library/src/preview/workarounds/srw_fast.rs` | 0.8.0 | none | rawler returns the SRW previews | manual: `GRAINEO_TEST_FORMATS_DIR=… cargo test -p library srw_and_iiq_fast_find_the_preview` |
| `iiq_fast` | IIQ directory at the end of the file: rawler maps the whole file (60-150 MB) for the thumbnail | `crates/library/src/preview/workarounds/iiq_fast.rs` | 0.8.0 | none | rawler reads the thumbnail with a partial read | manual: same test as `srw_fast`, compare with rawler's `thumbnail_image` |
| `any_tiff_jpeg` | No preview at all when rawler refuses a file (unknown camera, file cut short) | `crates/library/src/preview/workarounds/any_tiff_jpeg.rs` | 0.8.0 | none | rawler returns embedded previews of files it cannot decode | manual: thumbnail of an unknown-camera or truncated test copy comes from this reader (`GRAINEO_PREVIEW_LOG=1`) |
| `canon_sraw_black` | Canon sRAW/mRAW gets the black level of the mosaic data although the values are already black-subtracted | `crates/raw/src/workarounds/canon_sraw_black.rs` | 0.8.0 | none | rawler reports black level 0 for sRAW/mRAW | manual: rawler's `blacklevel` on a CR2 sRAW (file on disk only) |
| `panasonic_zeros` | Pixels with the value 0 (missing: defects, on the Leica Digilux 3 one blue pixel in every 32 × 32) are passed on unfilled and show as coloured dots | `crates/raw/src/workarounds/panasonic_zeros.rs` | 0.8.0 | none | rawler fills or reports them | manual: `GRAINEO_TEST_RW2_DIR=… cargo test -p raw --lib panasonic_zeros -- --nocapture` lists what rawler leaves |
| `value_maps` | OpcodeList2 value maps (MapTable, MapPolynomial) are not applied | `crates/raw/src/workarounds/value_maps.rs` | 0.8.0 | none | rawler applies OpcodeList2 maps | manual: DNG with maps through rawler vs `RawFile::open`; formulas `cargo test -p raw dng_map` |
| `nikon_he` | HE/HE* NEF not decoded; refusal wrapped in "possibly corrupt image" | `crates/raw/src/workarounds/nikon_he.rs` | 0.8.0 | none | rawler decodes HE NEF | manual: `GRAINEO_TEST_NEF_HE_DIR=… cargo test -p raw --test nikon_samples`; `rawler_version_is_the_one_checked` fails on each update |
| `decoder_guard` | Header image size trusted (gigabyte allocations), decoder methods may panic | `crates/raw/src/workarounds/decoder_guard.rs` | 0.8.0 | none | rawler checks sizes and never panics in decoder methods | manual: truncated and size-inflated test copies through rawler alone |
| `fuji` | RAF maker note read but not exposed (dynamic range DR100/200/400) | `crates/raw/src/workarounds/fuji.rs` | 0.8.0 | none | rawler exposes the RAF dynamic range | manual: RAF with DR200/DR400 (file on disk): `fuji::dynamic_range` gives 200/400, rawler's metadata does not |
| `rawler camera list` | Camera unknown ("Unknown camera"): Canon EOS R1. The camera list is compiled into rawler, nothing can be added at run time | `third_party/rawler/data/cameras/canon/r1.toml` (rawler 0.8.0 unchanged otherwise, `[patch.crates-io]`, see `third_party/rawler/MODIFICATIONS.md`) | 0.8.0 | none | remove the file once rawler ≥ the next release knows the R1 (drop `third_party/rawler` and the patch entry when no added file is left) | `upstream_gap_camera_list` (fails when the crates.io source of the locked version has the file), `added_cameras_are_built_in` (fails when the patch no longer applies) |

Status with rawler 0.8.0 (01.12.2026): all gaps open; automatic expiry tests for the first three. `lossy_dng`: Compression 7 refused, Compression 34892
already matches (mean ΔE76 0.23 on the raw values), so the workaround stays for Compression 7. `dng_fast`: from the
first megabyte rawler only finds the 64 × 48 IFD0 thumbnail. `orf_fast`: rawler finds no preview.

**More cameras:** a camera rawler does not know gets one more description file under `third_party/rawler/data/cameras/<make>/` (format as rawler's own files, matrix with source) and one more entry in `ADDED` in `crates/raw/tests/upstream_cameras.rs`; no code changes.

## Running the expiry tests

```sh
GRAINEO_DATA_DIR=<test folder> cargo test --release -p raw -p library upstream_gap_ -- --nocapture
```

A workaround whose test file would be too costly to synthesize has a **manual** expiry test: the check named in its
header and in the table, with free sample files (raw.pixls.us) only when they are already on disk. Run those by hand
at the same time.

Each automatic test passes while the gap is open and prints "upstream gap still open …". When rawler handles the case, the test
fails with **"workaround obsolete: remove …"**: delete the named file, route the callers to rawler, remove the row
above and note it in the changelog. Run these tests against every new rawler version before a release.
