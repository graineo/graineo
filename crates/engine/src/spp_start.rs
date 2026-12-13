//! Start values of SIGMA Photo Pro stored in an X3F file.

use std::path::Path;

/// Do settings from SIGMA Photo Pro currently apply to the photo (none of our own stored, and SPP stored something
/// other than the defaults)?
pub fn applies(x3f: &Path) -> bool {
    !rawdev::host::get().has_own_develop(x3f) && develop::sppa::load(x3f).is_some_and(|s| s != develop::Settings::default())
}
