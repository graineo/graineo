//! The open Sigma photo a second time in the other binning size, for the before/after comparison (`Job::OpenAlt`,
//! shown by `app/src/binning_ui.rs`): its own session and previews in the engine's register (Sigma's base from the disk
//! cache or computed once); the interface gets what it needs to name it in jobs.

use std::path::Path;
use std::sync::Arc;

use develop::Settings;

/// What the interface gets of the second session (the session and its previews stay in the register under
/// `previews.doc`; dropping `handle` releases them).
#[derive(serde::Serialize, serde::Deserialize)]
pub struct AltOpened {
    pub previews: crate::docs::PreviewFacts,
    pub cal: Arc<develop::CalFacts>,
    pub full_size: [usize; 2],
    pub handle: crate::docs::Handle,
}

/// Open `path` with the settings `s` (another binning than on screen).
pub fn open(path: &Path, s: &Settings) -> Result<AltOpened, String> {
    let t = sysdirs::clock::Instant::now();
    let session = develop::Session::open_for(path, s).map_err(|e| e.to_string())?;
    let mut previews = crate::jobs::previews(&session, s);
    if develop::Session::uses_spp(s) {
        let base = session.ensure_spp(s)?;
        let m = base.matrix(&session.cal);
        previews.spp = Some(Arc::new(develop::session::Preview::from_spp(&base, m, crate::jobs::PREVIEW_EDGE)));
    }
    let (cal, full_size) = (session.cal.clone(), session.size());
    let (facts, cal_facts) = (previews.facts(true), Arc::new(cal.facts()));
    let session = Arc::new(std::sync::Mutex::new(session));
    let handle = crate::docs::add(previews.doc, crate::docs::Entry { session: Some(session), foreign: None, previews: Some(previews), cal: Some(cal), ..Default::default() });
    crate::log(&format!("binning comparison: other size opened in {:.2} s ({} × {})", t.elapsed().as_secs_f32(), full_size[0], full_size[1]));
    Ok(AltOpened { previews: facts, cal: cal_facts, full_size, handle })
}
