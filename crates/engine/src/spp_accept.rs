//! Which Sigma base may be shown for the settings now asked for.
//!
//! The exact Sigma base takes seconds. If the settings change while it is computed, the result that arrives
//! belongs to the old settings: it is never shown (otherwise the picture jumps back to the old state before
//! the base for the new settings follows). A base already shown stays in use for small changes – colour mode,
//! noise and CA sliders are converted from it – but never across the switch between colour and the grey base of
//! black & white: a grey base renders grey whatever the settings say, a colour base cannot give the grey of the
//! Sigma way. Until the fitting base is there, the fast preview with the new settings is shown (where that preview is
//! too rough to be shown, the picture on screen stays instead, see `preview_hold.rs`). A base still being
//! computed for settings changed meanwhile is cancelled (finished anyway, it stays in the disk cache under its key,
//! by the cache's rules); the one for the new settings starts once they have rested for [`SETTLE_SECS`].

use develop::SppKey;

/// Rest after a change that needs another base before that base is started (seconds): a quick back and forth
/// (colour mode, treatment) starts no base; the fast preview shows each step at once.
pub const SETTLE_SECS: f64 = 0.25;

/// What to do with a finished base for the photo on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arrival {
    /// Made for the settings asked for now: show it
    Show,
    /// Made for settings changed meanwhile: never shown (the base for the settings now is asked for instead)
    Outdated,
}

/// Decide about a base `arrived` for the settings whose key is `wanted` now.
pub fn arrival(arrived: &SppKey, wanted: &SppKey) -> Arrival {
    if arrived == wanted { Arrival::Show } else { Arrival::Outdated }
}

/// May a base made for `base` stand in for the settings with key `wanted` until their own base is there?
/// Yes for the same kind of base (colour mode, noise and CA differ: converted linearly as before), no across
/// colour ↔ black & white and for another layer mix of the grey base (the mix is part of the grey values).
pub fn stands_in(base: &SppKey, wanted: &SppKey) -> bool {
    base.mono == wanted.mono && (!base.mono || base.mono_mix == wanted.mono_mix) && base.prepared == wanted.prepared && base.binning == wanted.binning
}

/// Next step for the base of the photo on screen, decided each frame from the base on its way (`pending`, already
/// for the settings now – one for older settings is cancelled before), the base shown, the settings waiting to rest
/// (`settling`) and the key of the settings now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// Nothing to do: the base is on its way, or the one shown fits
    Wait,
    /// Back to the base on screen before the settings rested: the waiting start is dropped
    BackToShown,
    /// Another base needed: start it once the settings have rested ([`SETTLE_SECS`] after the last change)
    Settle,
    /// No base and no change (opened without one, noise slider back): ask for it as before
    Plain,
}

pub fn step(pending: bool, shown: Option<&SppKey>, settling: Option<&SppKey>, wanted: &SppKey) -> Step {
    if pending {
        Step::Wait
    } else if shown == Some(wanted) {
        if settling.is_some() { Step::BackToShown } else { Step::Wait }
    } else if shown.is_some() || settling.is_some() {
        Step::Settle
    } else {
        Step::Plain
    }
}

/// Time after a delivered base during which the engine's report of the installed base may still lag (browser: the
/// value is mirrored onto the shared table every 10 ms), in seconds: within it nothing is asked again.
pub const INSTALL_LAG_SECS: f64 = 0.5;

/// Guard against asking for the same base again and again: the base for a key was delivered and taken, but the engine
/// still reports another installed base (seen in the browser: the report never arrived, the zoomed view asked for the
/// base once a second for ever, fans running). Asking again would deliver the same base once more, so it is not asked
/// for; the mismatch is logged once with both keys.
#[derive(Debug, Default)]
pub struct Delivered {
    /// photo (document), key of the base delivered last and when
    last: Option<(crate::DocId, SppKey, f64)>,
    warned: bool,
}

/// What to do when a view needs the base of the photo on screen ([`Delivered::again`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Again {
    /// Not delivered yet for these settings: ask for it
    Ask,
    /// Just delivered: the engine's report may still be on its way
    Wait,
    /// Delivered and taken, but not reported as installed: never asked again; `warn` once with both keys
    Refuse { warn: Option<String> },
}

impl Delivered {
    /// The base for `key` of photo `doc` arrived and was taken (`now`: seconds of the interface clock).
    pub fn note(&mut self, doc: crate::DocId, key: &SppKey, now: f64) {
        self.last = Some((doc, key.clone(), now));
        self.warned = false;
    }

    /// May the base for `wanted` of photo `doc` be asked for? `installed`: key hash the engine reports as installed.
    pub fn again(&mut self, doc: crate::DocId, wanted: &SppKey, installed: u64, now: f64) -> Again {
        match &self.last {
            Some((d, k, at)) if *d == doc && k == wanted => {
                if now - at < INSTALL_LAG_SECS {
                    Again::Wait
                } else if std::mem::replace(&mut self.warned, true) {
                    Again::Refuse { warn: None }
                } else {
                    let want = develop::session::spp_key_hash(wanted);
                    Again::Refuse {
                        warn: Some(format!(
                            "sigma base delivered but not installed – not asked again: wanted key {want:#018x} {wanted:?}, engine reports {installed:#018x}"
                        )),
                    }
                }
            }
            _ => Again::Ask,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(mono: bool, mode: &str) -> SppKey {
        let s = develop::Settings { monochrome: mono, color_mode: Some(mode.into()), ..Default::default() };
        s.spp_key_class(false)
    }

    /// The case reported: photo shot in black & white, treatment switched to colour while the grey base is
    /// computed – the grey base arriving afterwards must not be shown.
    #[test]
    fn outdated_base_is_not_shown() {
        let grey = key(true, "Standard");
        let colour = key(false, "Standard");
        assert_eq!(arrival(&grey, &colour), Arrival::Outdated);
        assert_eq!(arrival(&colour, &grey), Arrival::Outdated);
        assert_eq!(arrival(&colour, &colour), Arrival::Show);
        assert_eq!(arrival(&grey, &grey), Arrival::Show);
        // another colour mode or noise slider: outdated as well
        assert_eq!(arrival(&key(false, "Vivid"), &colour), Arrival::Outdated);
        let mut nr = colour.clone();
        nr.nr.0 += 1;
        assert_eq!(arrival(&nr, &colour), Arrival::Outdated);
    }

    /// A base on screen stands in only for the same kind of base.
    #[test]
    fn stand_in_only_same_kind() {
        let grey = key(true, "Standard");
        let colour = key(false, "Standard");
        assert!(!stands_in(&grey, &colour), "grey base shown for colour settings");
        assert!(!stands_in(&colour, &grey), "colour base shown for the grey base");
        assert!(stands_in(&key(false, "Vivid"), &colour), "colour mode is converted from the base");
        let mut nr = colour.clone();
        nr.nr = (0, 0);
        assert!(stands_in(&nr, &colour), "noise sliders: the base stays until the new one is there");
        let mut mix = grey.clone();
        mix.mono_mix = [500, 250, 250];
        assert!(!stands_in(&mix, &grey), "other layer mix of the grey base");
        assert!(stands_in(&grey, &grey));
    }

    /// The hover preview of the look "Foveon 2003" shows its colour parts on the base on hand: a base of the standard
    /// stands in for the variant's key (Classic, whose variant has a base of its own) and the other way round; for
    /// Merrill and Quattro the keys are the same anyway.
    #[test]
    fn the_base_on_hand_stands_in_for_the_look_in_the_hover() {
        let plain = SppKey { prepared: true, ..SppKey::default() };
        let look = SppKey { variant: develop::RenderVariant::Foveon2003, ..plain.clone() };
        assert!(stands_in(&plain, &look) && stands_in(&look, &plain));
        let slim = develop::Settings { variant: develop::RenderVariant::Foveon2003, ..Default::default() };
        let path = std::path::Path::new("/nowhere/not-classic.X3F");
        assert_eq!(slim.spp_key_at(path, true), develop::Settings::default().spp_key_at(path, true), "no other base to compute for the hover");
        assert_eq!(slim.spp_key_at(path, false), develop::Settings::default().spp_key_at(path, false));
    }

    /// Quick back and forth: while the settings change, no base starts; back to the base shown, nothing starts.
    #[test]
    fn back_and_forth_starts_nothing() {
        let grey = key(true, "Standard");
        let colour = key(false, "Standard");
        let vivid = key(false, "Vivid");
        // colour base shown, colour mode changed: wait for rest
        assert_eq!(step(false, Some(&colour), None, &vivid), Step::Settle);
        // and back before the rest is over: nothing started
        assert_eq!(step(false, Some(&colour), Some(&vivid), &colour), Step::BackToShown);
        assert_eq!(step(false, Some(&colour), None, &colour), Step::Wait);
        // grey base dropped for colour settings (nothing shown, settling): still waiting for rest, not asked at once
        assert_eq!(step(false, None, Some(&colour), &colour), Step::Settle);
        assert_eq!(step(false, None, Some(&colour), &grey), Step::Settle);
        // base for the settings now on its way
        assert_eq!(step(true, None, None, &colour), Step::Wait);
        // opened without a base, nothing changed
        assert_eq!(step(false, None, None, &colour), Step::Plain);
    }

    /// The loop seen in the browser: the base arrives, the engine never reports it installed – asked once, then a
    /// short wait for the report, then refused with one warning; another photo or other settings ask again.
    #[test]
    fn a_delivered_base_is_not_asked_for_again() {
        let mut d = Delivered::default();
        let (doc, other_doc) = (crate::DocId::new(), crate::DocId::new());
        let k = key(false, "Standard");
        assert_eq!(d.again(doc, &k, 0, 0.0), Again::Ask);
        d.note(doc, &k, 1.0);
        assert_eq!(d.again(doc, &k, 0, 1.1), Again::Wait);
        match d.again(doc, &k, 0, 2.0) {
            Again::Refuse { warn: Some(w) } => assert!(w.contains("engine reports 0x0000000000000000"), "{w}"),
            a => panic!("{a:?}"),
        }
        assert_eq!(d.again(doc, &k, 0, 3.0), Again::Refuse { warn: None }, "warned once");
        assert_eq!(d.again(doc, &key(false, "Vivid"), 0, 3.0), Again::Ask, "other settings");
        assert_eq!(d.again(other_doc, &k, 0, 3.0), Again::Ask, "another photo");
    }
}
