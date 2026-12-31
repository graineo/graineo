//! The running HDR merges as the interface knows them: the list the engine delivered last with the merge state
//! (`Job::MergeStatus`, [`crate::hdr_paint::send_status_request`]). The interface never reads the engine's job list
//! (`rawdev::merged::jobs`) itself – in the browser it lives in another module; it asks again only when the engine's
//! merge stand changed ([`engine::link::EngineLink::merge_stand`]).

use std::sync::Mutex;

use engine::merge_status::MergeJob;

static JOBS: Mutex<Vec<MergeJob>> = Mutex::new(Vec::new());

/// The list arrived with a merge state.
pub(crate) fn arrived(jobs: Vec<MergeJob>) {
    *JOBS.lock().unwrap_or_else(|e| e.into_inner()) = jobs;
}

/// The merge of `file` ended (the next list comes a moment later).
pub(crate) fn ended(file: i64) {
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).retain(|j| j.file != file);
}

/// The merges running now, as last delivered.
pub(crate) fn jobs() -> Vec<MergeJob> {
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Does a merge of `file` run (as last delivered)?
pub(crate) fn running(file: i64) -> bool {
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|j| j.file == file)
}

/// Does the user hold the merge of `file`?
pub(crate) fn held(file: i64) -> bool {
    JOBS.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|j| j.file == file && j.held)
}

/// Does any merge run?
pub(crate) fn any() -> bool {
    !JOBS.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
}
