//! The answers of the interface's planner (`detail_plan`: the computer class, the settings) that the computing core
//! needs while it works: does Sigma's exact base start together with the opening of a photo (then the first preview of
//! a Merrill photo skips its own noise reduction, `preview_hold::first_preview_denoised`), is a finished image
//! kept decoded at full resolution on opening (`raw_open::load`), and does the computer save (the batch export opens no
//! photo ahead, `export_job`) or run short of memory?
//!
//! The interface registers its planner once at the start ([`set`]); the core never decides the class itself. Without
//! a registered planner (the browser's core, tests of this crate) the answers are those for the browser and for weak
//! computers: no base with the opening, nothing kept decoded, saving, memory not short.

use std::sync::OnceLock;

/// The planner's rules.
#[derive(Clone, Copy)]
pub struct Rules {
    /// `uses_base` (the settings use the exact base) and the key of the base → the base follows the opening
    pub base_follows: fn(uses_base: bool, key: &develop::SppKey) -> bool,
    /// a finished image keeps its decoded full resolution (else a large JPEG opens at a reduced size)
    pub keep_decoded_full: fn() -> bool,
    /// the computer saves (not the strong class, battery, heat, memory short): no work ahead in a batch export
    pub saving: fn() -> bool,
    /// memory was short within the last minute (the batch export finishes a photo before the next one develops)
    pub memory_short: fn() -> bool,
}

static RULES: OnceLock<Rules> = OnceLock::new();

/// The interface hands over its planner (first call wins).
pub fn set(rules: Rules) {
    let _ = RULES.set(rules);
}

/// Does the exact base of this photo follow its opening?
pub fn base_follows(uses_base: bool, key: &develop::SppKey) -> bool {
    RULES.get().is_some_and(|r| (r.base_follows)(uses_base, key))
}

/// Is a finished image kept decoded at full resolution on opening?
pub fn keep_decoded_full() -> bool {
    RULES.get().is_some_and(|r| (r.keep_decoded_full)())
}

/// Does the computer save (a batch export opens no photo ahead)? Without a planner: yes.
pub fn export_saving() -> bool {
    RULES.get().is_none_or(|r| (r.saving)())
}

/// Was memory short within the last minute? Without a planner: no.
pub fn memory_short() -> bool {
    RULES.get().is_some_and(|r| (r.memory_short)())
}
