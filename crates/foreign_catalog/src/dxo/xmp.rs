//! XMP sidecars written by DxO PhotoLab (`NAME.xmp`): `xmp:Rating`, `xmp:Label` (color name), keywords.
//!
//! Whether PhotoLab writes pick/reject into XMP (e.g. as `xmp:Rating = -1`) is **[unconfirmed]**; −1 is read as
//! reject like in every XMP. The color names are the seven of the `.dop` (Red … Purple).

use crate::generic_xmp::read_xmp_sidecars;
use crate::{ForeignImport, Program, ReadOptions, Result};
use std::path::Path;

pub fn read(path: &Path, options: &ReadOptions) -> Result<ForeignImport> {
    read_xmp_sidecars(path, options, Program::DxoPhotoLab, &|_, _, _| {})
}
