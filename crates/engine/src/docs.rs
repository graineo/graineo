//! Identity of loaded photos for the engine interface (first step of the document register, see
//! the web-version plan, Phase 1 part 4): every loaded photo gets a [`DocId`] when it is opened, the jobs that
//! work on it carry it, and a result is matched to the photo by it ([`Origin::Data`]) – no longer by
//! the addresses of its shared data, which a browser engine behind a message channel would not have.
//!
//! The register: the engine keeps the data of every loaded photo (Sigma session, RawDoc of other formats) under its
//! `DocId`; the interface holds a [`Handle`] in its `Loaded` and the entry lives as long as that handle. Jobs that
//! carry only the `DocId` look the data up here ([`get`]); a browser engine keeps the same table in its worker.

use crate::DocId;
use develop::session::Preview;
use develop::{Session, Settings};
use std::path::PathBuf;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

/// The engine's data of one loaded photo.
#[derive(Clone, Default)]
pub struct Entry {
    /// Sigma session (`None` for other formats)
    pub session: Option<Arc<Mutex<develop::Session>>>,
    /// Other formats: the developing document
    pub foreign: Option<Arc<rawdev::RawDoc>>,
    /// The previews the interface uses now (kept in step by [`apply`]: the exact base installed, a new
    /// preparation); jobs that carry only the `DocId` render from these
    pub previews: Option<Previews>,
    /// Camera data of the photo (Sigma; a placeholder for other formats)
    pub cal: Option<Arc<develop::Calibration>>,
    /// Previews computed for this photo and announced to the interface ([`Parked`]), not yet taken over by it
    /// ([`PreviewChange`]); the newest few, older ones are dropped
    pub parked: Vec<(u64, Arc<Preview>)>,
}

/// How many announced previews a photo keeps until the interface takes them over (a preparation is two).
const PARKED_MAX: usize = 6;

fn register() -> std::sync::MutexGuard<'static, HashMap<DocId, Entry>> {
    static REGISTER: std::sync::LazyLock<Mutex<HashMap<DocId, Entry>>> = std::sync::LazyLock::new(Default::default);
    REGISTER.lock().unwrap_or_else(|e| e.into_inner())
}

/// What the interface tells the engine about a loaded photo (natively applied directly, across the wire sent as
/// `ToEngine::Doc`).
#[derive(serde::Serialize, serde::Deserialize)]
pub enum DocMsg {
    /// the interface dropped the last handle of the photo: the engine forgets its data
    Release(DocId),
    /// the interface changed the previews it uses ([`OpenedDoc::update_previews`]); `stand` is their new stand
    Previews { doc: DocId, stand: u64, change: PreviewChange },
}

/// How a handle received over a wire tells the core ([`DocMsg`]).
pub type Teller = Arc<dyn Fn(DocMsg) + Send + Sync>;

/// The interface's hold on a registered photo: dropping it removes the entry (the engine data is freed once no
/// running job holds it any more). Not cloneable: one owner, the loaded photo of the interface.
///
/// On the wire (inside `JobResult::Opened`) it is the `DocId`, and ownership moves with it: the sending side lets go
/// (its handle no longer removes anything), the received handle owns the entry – across a message channel its drop
/// tells the core ([`DocMsg::Release`]) instead of touching a register on this side.
pub struct Handle {
    id: DocId,
    armed: std::sync::atomic::AtomicBool,
    /// received over a wire: how to tell the core
    teller: Option<Teller>,
}

impl Handle {
    pub fn id(&self) -> DocId {
        self.id
    }

    /// Hand the entry over to a job that removes it when done ([`forget`], `Job::Release { forget: true }`): dropping
    /// this handle then leaves it alone.
    pub fn disarm(&mut self) {
        *self.armed.get_mut() = false;
    }

    /// Tell the engine (natively: the register here; across a wire: the core).
    fn tell(&self, m: DocMsg) {
        match &self.teller {
            Some(t) => t(m),
            None => apply(m),
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        if *self.armed.get_mut() {
            self.tell(DocMsg::Release(self.id));
        }
    }
}

impl serde::Serialize for Handle {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        if crate::frame::encoding() {
            // the entry belongs to the receiver now
            self.armed.store(false, Ordering::SeqCst);
        }
        self.id.serialize(s)
    }
}

impl<'de> serde::Deserialize<'de> for Handle {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let id = DocId::deserialize(d)?;
        Ok(Handle { id, armed: true.into(), teller: crate::frame::teller() })
    }
}

/// Register the data of the loaded photo `id`.
pub fn add(id: DocId, entry: Entry) -> Handle {
    // a replaced entry is dropped outside the lock (see [`forget`])
    let replaced = register().insert(id, entry);
    drop(replaced);
    Handle { id, armed: true.into(), teller: None }
}

/// The engine's data of photo `id` (shared handles), `None` once it is released – and always on the interface side
/// of a wire (the data lives in the core). The interface uses it only where a step still needs the engine's data in
/// the same process (listed in the web-version plan, Phase 2 part 16).
pub fn get(id: DocId) -> Option<Entry> {
    register().get(&id).cloned()
}

/// Apply a message of the interface ([`DocMsg`]).
pub fn apply(m: DocMsg) {
    match m {
        DocMsg::Release(id) => forget(id),
        DocMsg::Previews { doc, stand, change } => {
            let mut g = register();
            let Some(e) = g.get_mut(&doc) else { return };
            let take = |parked: &mut Vec<(u64, Arc<Preview>)>, p: &Parked| parked.iter().position(|(t, _)| *t == p.ticket).map(|i| parked.remove(i).1);
            let Some(mut previews) = e.previews.clone() else { return };
            match change {
                PreviewChange::Prepared { developed, sensor, own_key } => {
                    if let (Some(d), Some(s)) = (take(&mut e.parked, &developed), take(&mut e.parked, &sensor)) {
                        previews.developed = d;
                        previews.sensor = s;
                    }
                    previews.own_key = own_key;
                }
                PreviewChange::Spp(Some(p)) => {
                    if let Some(p) = take(&mut e.parked, &p) {
                        previews.spp = Some(p);
                    }
                }
                PreviewChange::Spp(None) => previews.spp = None,
                PreviewChange::OwnKey(k) => previews.own_key = k,
            }
            previews.stand = stand;
            e.previews = Some(previews);
        }
    }
}

/// Announce a preview computed for photo `id` to the interface: it stays with the engine until the interface takes
/// it over ([`PreviewChange`]); the interface gets its plain data. `None` once the photo is gone.
pub fn park(id: DocId, preview: Arc<Preview>) -> Parked {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let info = Parked { ticket: NEXT.fetch_add(1, Ordering::Relaxed), size: [preview.lin.width, preview.lin.height], spp: preview.spp.as_ref().map(|(k, _)| k.clone()) };
    if let Some(e) = register().get_mut(&id) {
        e.parked.push((info.ticket, preview));
        let n = e.parked.len();
        if n > PARKED_MAX {
            e.parked.drain(..n - PARKED_MAX);
        }
    }
    info
}

/// Previews and camera data of photo `id` (`None` once it is gone).
pub fn previews(id: DocId) -> Option<(Previews, Arc<develop::Calibration>)> {
    let e = register().get(&id).cloned()?;
    Some((e.previews?, e.cal?))
}

/// Previews and camera data of photo `id` as they were at stand `stand` ([`Previews::stand`]): `None`
/// once the photo is gone or its previews changed since the job was sent (the result would be outdated; the job
/// answers with its end message, the interface asks again for the new state).
pub fn previews_at(id: DocId, stand: u64) -> Option<(Previews, Arc<develop::Calibration>)> {
    previews(id).filter(|(p, _)| p.stand == stand)
}

/// The Sigma session of photo `id` (`None` for other formats or once it is gone).
pub fn session(id: DocId) -> Option<Arc<Mutex<develop::Session>>> {
    register().get(&id)?.session.clone()
}

/// Remove the entry of `id` (end of a job that took it over, see [`Handle::disarm`]).
pub fn forget(id: DocId) {
    // the entry (session, document, previews: often the last owner of hundreds of MB) is dropped after the register's
    // lock is released – freeing it must neither hold every other register access nor ever run code that asks the
    // register again under its lock
    let gone = register().remove(&id);
    drop(gone);
}

/// Number of registered photos (log, tests).
pub fn count() -> usize {
    register().len()
}

/// Preview of the denoised image and of the unprocessed sensor image (the engine's side; the interface sees
/// [`PreviewFacts`]).
#[derive(Clone)]
pub struct Previews {
    pub developed: Arc<Preview>,
    pub sensor: Arc<Preview>,
    /// Noise reduction and lens profile correction `developed` was made with ([`Settings::own_key`])
    pub own_key: develop::OwnKey,
    /// The photo (Sigma: resolves default lens rules for [`Settings::spp_key_at`])
    pub path: PathBuf,
    /// Preview from Sigma's exact base, once computed
    pub spp: Option<Arc<Preview>>,
    /// Raw data (shared with the session) for the "Raw data" stage of the pipeline inspection
    pub raw: Arc<x3f::RawImage>,
    /// Non-Sigma RAW (CR2/CR3/RAF/DNG/ARW …): own chain (crates/rawdev); the fields above
    /// are then only placeholders (preview of the linear camera image for straightening/display)
    pub foreign: Option<Arc<rawdev::RawDoc>>,
    /// Identity of the loaded photo these previews belong to (job origins, see [this register](self))
    pub doc: DocId,
    /// Sigma: which exact base the engine has installed (zoomed view, crops from the base)
    pub base: crate::live::BaseStand,
    /// Version of these previews within their photo: counted up by every change ([`OpenedDoc::update_previews`]); a
    /// `Render`/`HoverRender` carries the stand it was sent for and computes nothing once the previews moved on
    pub stand: u64,
}

/// What the interface knows of the previews of a loaded photo: plain data, no pixels ([`Previews::facts`]).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct PreviewFacts {
    pub doc: DocId,
    /// see [`Previews::stand`]
    pub stand: u64,
    pub own_key: develop::OwnKey,
    pub path: PathBuf,
    pub base: crate::live::BaseStand,
    /// the preview from Sigma's exact base: `None` none, `Some(key)` with the key it was made for (`Some(None)`: made
    /// without one, stands in for any settings)
    pub spp: Option<Option<develop::SppKey>>,
    /// size of the developed preview (`[0, 0]` while it is a placeholder)
    pub developed_size: [usize; 2],
    /// size of the sensor preview
    pub sensor_size: [usize; 2],
    /// another format than Sigma (the engine keeps a `RawDoc`)
    pub foreign: bool,
    /// a Sigma photo with its session in the engine
    pub sigma: bool,
}

impl PreviewFacts {
    /// Is the preview from Sigma's exact base there?
    pub fn has_spp(&self) -> bool {
        self.spp.is_some()
    }

    /// Is the developed preview for these settings the one from Sigma's exact base ([`Previews::developed_for`])?
    pub fn developed_is_spp(&self, settings: &Settings) -> bool {
        match &self.spp {
            Some(k) => Session::uses_spp(settings) && k.as_ref().is_none_or(|k| crate::spp_accept::stands_in(k, &settings.spp_key_at(&self.path, k.prepared))),
            None => false,
        }
    }
}

/// A preview computed by the engine and announced to the interface ([`park`]): its ticket and plain data.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Parked {
    pub ticket: u64,
    pub size: [usize; 2],
    /// made from Sigma's exact base for this key
    pub spp: Option<develop::SppKey>,
}

/// A change of the previews the interface uses ([`OpenedDoc::update_previews`]).
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub enum PreviewChange {
    /// a new preparation (noise reduction, lens correction)
    Prepared { developed: Parked, sensor: Parked, own_key: develop::OwnKey },
    /// the exact base's preview installed (`Some`) or dropped (`None`)
    Spp(Option<Parked>),
    /// marked as made for this noise state
    OwnKey(develop::OwnKey),
}

impl PreviewChange {
    fn to_facts(&self, f: &mut PreviewFacts) {
        match self {
            PreviewChange::Prepared { developed, sensor, own_key } => {
                f.developed_size = developed.size;
                f.sensor_size = sensor.size;
                f.own_key = own_key.clone();
            }
            PreviewChange::Spp(p) => f.spp = p.as_ref().map(|p| p.spp.clone()),
            PreviewChange::OwnKey(k) => f.own_key = k.clone(),
        }
    }
}

/// A photo opened by the engine: the plain data of the opening ([`OpenedDoc`], what `Opened` and `MergeBuilt` carry)
/// together with the engine's shared data of the photo. Fields of the plain data are reached directly (`Deref`).
/// Lives on the engine side; the interface holds only the [`OpenedDoc`] ([`Loaded`]).
pub struct Doc {
    /// Sigma session; `None` for non-Sigma RAWs (see [`Previews::foreign`])
    pub session: Option<Arc<Mutex<Session>>>,
    pub cal: Arc<develop::Calibration>,
    pub previews: Previews,
    pub data: OpenedDoc,
}

impl std::ops::Deref for Doc {
    type Target = OpenedDoc;
    fn deref(&self) -> &OpenedDoc {
        &self.data
    }
}

impl std::ops::DerefMut for Doc {
    fn deref_mut(&mut self) -> &mut OpenedDoc {
        &mut self.data
    }
}

/// The interface's loaded photo: the plain data of the opening, with a handle on the engine's data.
pub type Loaded = OpenedDoc;

/// The plain data of an opened photo, without the engine's shared data (session, previews, camera data: these stay in
/// the register under [`OpenedDoc::doc`]).
#[derive(serde::Serialize, serde::Deserialize)]
pub struct OpenedDoc {
    /// Entry of this photo in the engine's register, lives as long as this
    pub handle: Handle,
    /// What the interface knows of the previews (kept in step with the engine by [`Self::update_previews`])
    pub previews: PreviewFacts,
    /// Camera data the interface reads (Sigma; a placeholder for other formats)
    pub cal: Arc<develop::CalFacts>,
    /// Non-Sigma photo: the plain data the interface reads (`None` for Sigma)
    pub facts: Option<rawdev::RawFacts>,
    pub histograms: [Vec<u32>; 3],
    /// Rows of the info list: label (German key) and value as a text, translated by the interface where it shows it
    pub info: Vec<(String, crate::text::Text)>,
    pub full_size: [usize; 2],
    pub camera_mode: String,
    pub saturation: f32,
    /// Short info for the info line
    pub summary: String,
    /// Sigma file without own edit in graineo: starts with the settings SIGMA Photo Pro stored in the X3F
    pub start_values_from_spp: bool,
    /// Non-Sigma RAW: initial values from Lightroom (catalog or XMP), if present
    pub lr_start: Option<Settings>,
    /// Non-Sigma photo: the lens correction in use, reported by the engine after a development (`None` = not yet)
    pub lens_report: Option<rawdev::LensReport>,
    /// Apple path: the engine's times, reported after a development (`None` = not yet)
    pub apple_times: Option<rawdev::apple::Times>,
    /// Already developed while preloading: (settings, width, height, RGB) – then the image appears without delay when clicked
    pub prerendered: Option<(Settings, Box<crate::display_render::DisplayRender>)>,
    /// loaded file and chosen path (from [`crate::image_kind`]) – the app uses this to check that the
    /// result belongs to the image at this index
    pub path: PathBuf,
    pub kind: crate::image_kind::ImageKind,
    /// Damaged Sigma file, partly rescued: shares of the rescue (see the interface's photo state)
    pub damage: Option<develop::damaged::Damage>,
    /// Field of view as a 35 mm equivalent focal length from the file (wide-angle correction), read while opening
    pub focal35: Option<f32>,
}

/// Which photo a job works on, independent of its index in the list: the loaded photo (its [`DocId`], given when
/// it is opened) or the file. The interface takes a result only if it still belongs to the photo now at that index –
/// an index alone once let the result of one photo land on another.
#[derive(Clone, Debug, PartialEq)]
pub enum Origin {
    Data(DocId),
    Path(PathBuf),
}

/// Did a job with this origin work on the photo `doc` (e.g. the second session of the binning comparison)?
pub fn is_origin_of(o: &Origin, doc: DocId) -> bool {
    *o == Origin::Data(doc)
}

impl OpenedDoc {
    /// Identity of this opened photo.
    pub fn doc(&self) -> DocId {
        self.handle.id()
    }

    /// Change the previews (exact base installed or dropped, a new preparation) and tell the engine, so that jobs
    /// carrying only the `DocId` see the same previews.
    pub fn update_previews(&mut self, change: PreviewChange) {
        let stand = self.previews.stand + 1;
        change.to_facts(&mut self.previews);
        self.previews.stand = stand;
        self.handle.tell(DocMsg::Previews { doc: self.doc(), stand, change });
    }

    /// Is this the loaded photo a job with this origin worked on?
    pub fn is_origin(&self, o: &Origin) -> bool {
        match o {
            Origin::Data(d) => *d == self.doc(),
            Origin::Path(p) => *p == self.path,
        }
    }
}

impl Doc {
    /// The engine side of an opening: the register gets the previews as they are now; the plain data goes to the
    /// interface (`JobResult::Opened`), the shared data stays in the register.
    pub fn into_data(mut self) -> OpenedDoc {
        let id = self.doc();
        self.data.previews = self.previews.facts(self.session.is_some());
        if let Some(e) = register().get_mut(&id) {
            e.previews = Some(self.previews);
        }
        self.data
    }

    /// Identity of this loaded photo.
    pub fn doc(&self) -> DocId {
        self.previews.doc
    }

    /// Change the previews on the engine side (the exact base installed while opening for an output) and keep the
    /// register in step.
    pub fn set_previews(&mut self, f: impl FnOnce(&mut Previews)) {
        f(&mut self.previews);
        self.previews.stand += 1;
        let (id, p) = (self.doc(), self.previews.clone());
        if let Some(e) = register().get_mut(&id) {
            e.previews = Some(p);
        }
        self.data.previews = self.previews.facts(self.session.is_some());
    }
}

impl Previews {
    /// The plain data the interface reads; `sigma`: the photo has a Sigma session.
    pub fn facts(&self, sigma: bool) -> PreviewFacts {
        PreviewFacts {
            doc: self.doc,
            stand: self.stand,
            own_key: self.own_key.clone(),
            path: self.path.clone(),
            base: self.base.clone(),
            spp: self.spp.as_ref().map(|p| p.spp.as_ref().map(|(k, _)| k.clone())),
            developed_size: [self.developed.lin.width, self.developed.lin.height],
            sensor_size: [self.sensor.lin.width, self.sensor.lin.height],
            foreign: self.foreign.is_some(),
            sigma,
        }
    }

    /// The developed Sigma preview for these settings: Sigma's exact base when it is used and can stand in for them,
    /// else the own pipeline. A grey base never stands in for colour settings (and a colour base not for black and
    /// white): the colour tiles and hover previews of a photo set to black and white come from the own pipeline.
    pub fn developed_for(&self, settings: &Settings) -> &Arc<Preview> {
        match &self.spp {
            Some(spp) if Session::uses_spp(settings) && spp.spp.as_ref().is_none_or(|(k, _)| crate::spp_accept::stands_in(k, &settings.spp_key_at(&self.path, k.prepared))) => spp,
            _ => &self.developed,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entry_lives_as_long_as_its_handle() {
        let id = DocId::new();
        let h = add(id, Entry::default());
        assert!(get(id).is_some());
        drop(h);
        assert!(get(id).is_none());
        let mut h = add(id, Entry::default());
        h.disarm();
        drop(h);
        assert!(get(id).is_some(), "a disarmed handle leaves the entry to its job");
        forget(id);
        assert!(get(id).is_none());
    }

    #[test]
    fn ids_are_unique() {
        let (a, b) = (DocId::new(), DocId::new());
        assert_ne!(a, b);
    }
}
