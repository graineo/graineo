//! Questions the interface's planner (`detail_plan`) asks about the document of a photo of another format while it
//! decides: is the full resolution of these settings there, what would the whole image need, can the half resolution
//! be decoded. Answered where the document is: natively the interface shares the process with the computing core
//! ([`crate::link::InProcess`]); the browser's interface holds no documents and gets `None` – it decides from the facts
//! delivered with the opening (`rawdev::RawFacts`). Kept apart so that the answers can later travel as live state of
//! the document (the web-version plan, open points).

use develop::Settings;

use crate::DocId;

fn doc(id: DocId) -> Option<std::sync::Arc<rawdev::RawDoc>> {
    crate::docs::get(id).and_then(|e| e.foreign)
}

/// Is the full resolution of these settings there (`RawDoc::full_ready`)?
pub fn full_ready(id: DocId, s: &Settings) -> Option<bool> {
    doc(id).map(|d| d.full_ready(s))
}

/// What the whole image of these settings needs on top of what is there (`RawDoc::whole_need`).
pub fn whole_need(id: DocId, s: &Settings) -> Option<pools::need::Need> {
    doc(id).map(|d| d.whole_need(s))
}

/// Can the half resolution be decoded from the bytes held (`RawDoc::half_possible`)?
pub fn half_possible(id: DocId) -> Option<bool> {
    doc(id).map(|d| d.half_possible())
}

/// The noise of the preview's layers as far as known now (`RawDoc::known_profile`: a finished image's model follows
/// once a noise reduction is set, later than the opening's facts).
pub fn noise_layers(id: DocId) -> Option<Option<[f32; 6]>> {
    doc(id).map(|d| d.known_profile(&d.preview).map(|p| p.sigma[1]))
}
