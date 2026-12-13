//! State of an HDR merge for the HDR tool (`Job::MergeStatus`): the running job of the photo, what is in the cache,
//! the stored recipe, the motion plane, and every merge running now. Read by the engine, shown by `hdr_paint` and
//! `merge_jobs` of the app.

use std::path::PathBuf;

/// One running merge, as far as the interface shows it.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MergeJob {
    pub file: i64,
    pub name: String,
    /// overall fraction 0…1 (analysis, preview, full resolution)
    pub overall: f32,
    /// remaining seconds when read (after the first 5 %)
    pub remaining: Option<f32>,
}

impl MergeJob {
    /// Engine side: the view of one job of `rawdev::merged`.
    pub fn of(j: &rawdev::merged::Status) -> Self {
        MergeJob { file: j.file, name: j.name.clone(), overall: j.overall(), remaining: j.remaining_secs() }
    }
}

/// The stored recipe of a merged photo as the tool needs it.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Stored {
    /// library files of the sources (recipe order)
    pub ids: Vec<i64>,
    /// their paths now (same order)
    pub paths: Vec<PathBuf>,
    /// cache key of the stored recipe
    pub key: Option<String>,
    /// when the recipe was created
    pub created: i64,
    /// settings JSON of the stored recipe
    pub settings: Option<String>,
}

/// State of the open merge for the tool, read by the engine (`Job::MergeStatus`): the running job of the photo, what
/// is in the cache, the stored recipe and, when asked for, the motion plane; with it the list of all running merges.
/// The interface never reads the merge cache, the job list or the library itself; it shows the last state delivered
/// and asks again only when the engine's merge stand or what it shows changed (`hdr_paint::send_status_request` of the app).
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MergeStatus {
    pub file: i64,
    pub key: String,
    pub base_key: String,
    /// the running job of the photo: phase, fraction of the phase, overall fraction
    pub job: Option<(rawdev::merged::Phase, f32, f32)>,
    /// is the full resolution of `key` in the cache?
    pub full_cached: bool,
    pub stored: Stored,
    /// is the full resolution of the stored recipe's key in the cache?
    pub stored_full_cached: bool,
    /// the motion plane of `base_key` (asked for once per base): `Some(None)` = the base has none, `None` = not
    /// asked or not computed yet
    pub motion: Option<Option<(Vec<f32>, usize, usize)>>,
    /// `recipe_changed` count the request was sent under (an older answer carries an outdated recipe)
    pub revision: u64,
    /// every merge running now, of any photo (title bar, quitting, the automatic steps: `merge_jobs` of the app)
    pub jobs: Vec<MergeJob>,
}

/// The stored recipe of `file` (through the host: the library keeps the recipes).
fn merge_files(file: i64) -> Stored {
    let host = rawdev::host::get();
    host.merge_recipe_of_file(file)
        .map(|(r, paths)| Stored { ids: r.sources.iter().map(|s| s.file).collect(), paths, key: host.merge_keys_for(file, &[&r.settings]).and_then(|mut k| k.pop()), created: r.created, settings: Some(r.settings) })
        .unwrap_or_default()
}

/// The engine's part of `Job::MergeStatus` (`file` -1: only the running jobs).
pub fn read_status(file: i64, key: String, base_key: String, motion: bool, revision: u64) -> MergeStatus {
    let all = rawdev::merged::jobs();
    let jobs: Vec<MergeJob> = all.iter().map(MergeJob::of).collect();
    if file < 0 {
        return MergeStatus { file, key, base_key, jobs, revision, ..Default::default() };
    }
    let job = all.iter().find(|j| j.file == file).map(|j| (j.phase, j.fraction, j.overall()));
    let stored = merge_files(file);
    let stored_full_cached = stored.key.as_deref().is_some_and(rawdev::merged::cached);
    let motion = motion
        .then(|| match rawdev::merged::motion(&base_key) {
            Some((m, w, h)) => Some(Some((m.to_vec(), w, h))),
            // not there yet (still computing): asked again later
            None if rawdev::merged::read_base_meta(&base_key).is_none() => None,
            None => Some(None),
        })
        .flatten();
    MergeStatus { file, full_cached: rawdev::merged::cached(&key), key, base_key, job, stored, stored_full_cached, motion, revision, jobs }
}

