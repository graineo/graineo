//! Sigma photos at full resolution: from the exact base wherever the settings use it. It is waited for or made when it is
//! not there; when it cannot be made there is no picture. The own development only serves settings without that base and
//! damaged files, whose rescued part has none.

use super::Refused;
use develop::session::SppBase;
use develop::{Calibration, Rgb16, Session, Settings};
use std::sync::{Arc, Mutex, MutexGuard};

type Live<'a> = &'a (dyn Fn() -> bool + Sync);

fn lock(session: &Mutex<Session>) -> MutexGuard<'_, Session> {
    crate::jobs::timed_session_lock(session)
}

/// Do these (effective) settings develop from Sigma's exact base?
pub(super) fn uses_base(s: &Settings) -> bool {
    s.view == develop::View::Developed && Session::uses_spp(s)
}

/// The exact base for the crop `region` (a part of the base that serves it is enough) or the whole picture; `None`: this
/// picture has none (see above). One that is just being computed is waited for, a missing one is made.
fn base(session: &Mutex<Session>, settings: &Settings, region: Option<[usize; 4]>, live: Live) -> Result<Option<Arc<SppBase>>, Refused> {
    let s = settings.effective();
    if !uses_base(&s) {
        return Ok(None);
    }
    let there = |sess: &Session| match region {
        Some(r) if sess.spp_ready_for(&s, r) => sess.spp_for_region(&s, r),
        Some(_) => None,
        None => sess.spp_snapshot().filter(|b| b.fits(&s)),
    };
    let found = there(&lock(session));
    if found.is_some() {
        return Ok(found);
    }
    // the job that computes the base of a photo holds this gate meanwhile
    let _gate = pools::gate::SPP_BASE.lock();
    if !live() {
        return Err(Refused::Superseded);
    }
    let sess = lock(session);
    if let Some(b) = there(&sess) {
        return Ok(Some(b));
    }
    let t = sysdirs::clock::Instant::now();
    match sess.ensure_spp(&s) {
        Ok(b) => {
            crate::log(&format!("picture: exact base was missing, made in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0));
            Ok(Some(b))
        }
        Err(e) if sess.damage.is_some() => {
            crate::log(&format!("picture: damaged file without exact base, own development of the rescued part: {e}"));
            Ok(None)
        }
        Err(e) => Err(Refused::NoBase(e)),
    }
}

/// `f` with the base for `region`; where a part of the base is not enough, with the whole one.
fn from_base<T>(session: &Mutex<Session>, s: &Settings, region: Option<[usize; 4]>, live: Live, f: impl Fn(&Calibration, &SppBase) -> Option<T>) -> Result<Option<T>, Refused> {
    let Some(b) = base(session, s, region, live)? else { return Ok(None) };
    let cal = lock(session).cal.clone();
    if let Some(done) = f(&cal, &b) {
        return Ok(Some(done));
    }
    if !b.is_whole() {
        if let Some(done) = base(session, s, None, live)?.and_then(|b| f(&cal, &b)) {
            return Ok(Some(done));
        }
    }
    Err(Refused::Failed("the exact base does not serve these settings".into()))
}

/// The session for the own development, unless nobody waits any more.
fn own<'a>(session: &'a Mutex<Session>, live: Live) -> Result<MutexGuard<'a, Session>, Refused> {
    let sess = lock(session);
    if live() { Ok(sess) } else { Err(Refused::Superseded) }
}

/// A crop with the film's grain enlarged by `factor` (1: the plain crop). With it the factor computed: 1 when the loupe
/// failed and the plain crop stands in.
pub(crate) fn crop(session: &Mutex<Session>, s: &Settings, region: [usize; 4], factor: usize, live: Live) -> Result<(Rgb16, usize), Refused> {
    let plain = |e: String| eprintln!("grain loupe: {e}; full pixel view");
    let shared = from_base(session, s, Some(region), live, |cal, b| match develop::session::grain_region_from_base(cal, b, s, region, factor) {
        Ok(img) => Some((img, factor)),
        Err(_) if factor <= 1 => None,
        Err(e) => develop::session::region_from_base(cal, b, s, region).map(|img| {
            plain(e);
            (img, 1)
        }),
    })?;
    if let Some(done) = shared {
        return Ok(done);
    }
    let mut sess = own(session, live)?;
    match sess.render_grain_region(s, region, factor) {
        Ok(img) => Ok((img, factor)),
        Err(e) => {
            plain(e);
            sess.render_region(s, region).map(|img| (img, 1)).map_err(Refused::Failed)
        }
    }
}

/// The whole picture.
pub(crate) fn whole(session: &Mutex<Session>, s: &Settings, live: Live) -> Result<Rgb16, Refused> {
    match from_base(session, s, None, live, |cal, b| develop::session::full_from_base(cal, b, s))? {
        Some(img) => Ok(img),
        None => own(session, live)?.render_full(s).map_err(Refused::Failed),
    }
}

/// The whole picture or a crop in extended sRGB; `None`: these settings have no wide output.
pub(crate) fn wide(session: &Mutex<Session>, s: &Settings, region: Option<[usize; 4]>, live: Live) -> Result<Option<develop::Linear>, Refused> {
    if !develop::session::wide_display_possible(&lock(session).cal, &s.effective()) {
        return Ok(None);
    }
    if let Some(img) = from_base(session, s, region, live, |cal, b| develop::session::wide_from_base(cal, b, s, region))? {
        return Ok(Some(img));
    }
    let mut sess = own(session, live)?;
    match region {
        Some(r) => sess.render_region_wide(s, r),
        None => sess.render_full_wide(s, false),
    }
    .map_err(Refused::Failed)
}
