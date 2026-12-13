//! The automatic settings (auto row, auto buttons of the sections, Upright), measured on the previews of one photo:
//! computed in the engine (`Job::Auto`, a selection in `jobs::auto_for_file`), shown by `hist_block` of the app.

use crate::text::Text;

/// The automatic settings of the auto row, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Auto {
    WhiteBalance,
    Tone,
    Curve,
    Perspective,
}

impl Auto {
    pub const ALL: [Auto; 4] = [Auto::WhiteBalance, Auto::Tone, Auto::Curve, Auto::Perspective];
}

/// "Weißabgleich: Automatisch" on `s`, as choosing "Automatisch" in the white balance list of the basic settings:
/// other cameras (`foreign`) switch to the automatic mode; Sigma takes the camera's preset "Auto" from `presets` (the
/// list of the section), if it has one. Returns false when there is no automatic white balance.
pub fn white_balance_auto(s: &mut develop::Settings, foreign: bool, presets: &[String]) -> bool {
    if foreign {
        s.raw.wb_mode = "auto".into();
        true
    } else if presets.iter().any(|p| p == "Auto") {
        s.white_balance = Some("Auto".into());
        s.wb_mult = [1.0; 3];
        true
    } else {
        false
    }
}

/// What an automatic setting needs of one photo (the open one or one loaded in the background for a selection).
pub struct AutoSource<'a> {
    pub previews: &'a crate::docs::Previews,
    pub cal: &'a develop::Calibration,
    /// size of the whole photo (sensor orientation)
    pub full_size: [usize; 2],
    /// histogram of the developed photo as shown (tone curve)
    pub out_hist: Option<&'a [Vec<u32>; 3]>,
}

/// Result of an automatic setting on the open photo ([`auto_open`]): the new settings, the feedback of Perspective
/// (text and whether it set something, also shown under the Align buttons) and whether it acted (white balance switched
/// to automatic, tone curve brightness moved a point, perspective set).
#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct AutoOutcome {
    pub settings: develop::Settings,
    pub note: Option<(Text, bool)>,
    pub acted: bool,
}

/// What a `Job::Auto` does on the open photo: a button of the auto row (`Row`, with its ⌘Z step
/// named after the area and a message) or an auto button of a section – Tone (⌘U), the tone curve's brightness or
/// per-channel auto (`rgb`), and the upright modes of the Align tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum AutoTask {
    Row(Auto),
    Tone,
    Curve { rgb: bool },
    Upright(develop::upright::Mode),
    /// the open photo of an auto setting for a selection (`auto_multi`): the settings of [`auto_settings`] (an error
    /// also when Perspective finds nothing to straighten)
    Selection(Auto),
}

/// [`auto_open`] for any [`AutoTask`] (runs in the engine).
pub fn auto_task(task: AutoTask, src: &AutoSource, s: &develop::Settings) -> Result<AutoOutcome, Text> {
    match task {
        AutoTask::Row(a) => auto_open(a, src, s),
        AutoTask::Tone => auto_open(Auto::Tone, src, s),
        AutoTask::Curve { rgb: false } => auto_open(Auto::Curve, src, s),
        AutoTask::Curve { rgb: true } => {
            let Some(h) = src.out_hist else { return Err(crate::text!("Das Histogramm wird noch berechnet")) };
            let mut s = s.clone();
            let on = !s.bypass.curve;
            let acted = crate::curve_auto::per_channel(&mut s.tone_curve, h, on);
            Ok(AutoOutcome { settings: s, note: None, acted })
        }
        AutoTask::Upright(m) => upright(m, src, s),
        AutoTask::Selection(a) => auto_settings(a, src, s).map(|settings| AutoOutcome { settings, note: None, acted: true }),
    }
}

/// Upright in `mode`: lines found in the developed preview set angle and perspective; the note is the feedback shown
/// under the Align buttons (text, whether it set something).
fn upright(mode: develop::upright::Mode, src: &AutoSource, s: &develop::Settings) -> Result<AutoOutcome, Text> {
    use develop::geometry::{self, Frame};
    if src.previews.developed.lin.width == 0 {
        return Err(crate::text!("Die Vorschau wird noch berechnet"));
    }
    let mut s = s.clone();
    let ([fw, fh], cam) = (src.full_size, src.cal.orientation);
    let base = Frame { angle: s.crop_angle, ..Frame::full_settings(&s, fw, fh, cam) };
    let t = sysdirs::clock::Instant::now();
    let segs = develop::upright::detect(&src.previews.developed.lin, &base);
    let r = develop::upright::solve(&segs, &base, mode);
    eprintln!("upright {mode:?}: {} lines, {:.0} ms → {r:?}", segs.len(), t.elapsed().as_secs_f64() * 1e3);
    let (note, acted) = match r {
        Ok(u) => {
            // the automatic result replaces guide lines (they would otherwise override it)
            s.perspective_guides = Default::default();
            geometry::set_transform(&mut s, u.angle, u.pv, u.ph, fw, fh, cam);
            ((upright_text(u.angle, u.pv, u.ph, u.lines), true), true)
        }
        Err(e) => ((Text::message(e.to_string()), false), false),
    };
    Ok(AutoOutcome { settings: s, note: Some(note), acted })
}

/// The automatic setting `a` on a photo with the settings `s`, measured on that photo – the same functions as the
/// buttons of the sections. Runs in the engine (`Job::Auto` for the open photo, `jobs::auto_for_file` for a
/// selection). `Err`: why it cannot act on this photo at all (German, translated where shown); Perspective without
/// lines to straighten is `Ok` with the reason as its note and the settings unchanged.
pub fn auto_open(a: Auto, src: &AutoSource, s: &develop::Settings) -> Result<AutoOutcome, Text> {
    let mut s = s.clone();
    let foreign = src.previews.foreign.as_ref();
    let (note, mut acted) = (None, false);
    match a {
        Auto::WhiteBalance => {
            let presets: Vec<String> = src.cal.wb_presets.iter().map(|p| p.name.clone()).collect();
            if !white_balance_auto(&mut s, foreign.is_some(), &presets) {
                return Err(crate::text!("Diese Kamera hat keinen automatischen Weißabgleich"));
            }
            acted = true;
        }
        Auto::Tone => match foreign {
            Some(doc) => {
                doc.auto_tone(&mut s);
            }
            None => {
                auto_tone(src.previews, src.cal, &mut s);
            }
        },
        Auto::Curve => {
            let Some(h) = src.out_hist else { return Err(crate::text!("Das Histogramm wird noch berechnet")) };
            let on = !s.bypass.curve;
            acted = crate::curve_auto::brightness(&mut s.tone_curve, h, on);
        }
        Auto::Perspective => return upright(develop::upright::Mode::Auto, src, &s),
    }
    Ok(AutoOutcome { settings: s, note, acted })
}

/// The settings after the automatic setting `a` on a photo with the settings `s` (a selection: each photo measured
/// on itself). `Err` also when Perspective finds nothing to straighten.
pub fn auto_settings(a: Auto, src: &AutoSource, s: &develop::Settings) -> Result<develop::Settings, Text> {
    let o = auto_open(a, src, s)?;
    match o.note {
        Some((why, false)) if a == Auto::Perspective => Err(why),
        _ => Ok(o.settings),
    }
}

/// "Tonwerte: Automatisch" on a Sigma photo, measured on its preview; false when nothing could be measured.
pub fn auto_tone(previews: &crate::docs::Previews, cal: &develop::Calibration, s: &mut develop::Settings) -> bool {
    let preview = match &previews.spp {
        Some(spp) if develop::Session::uses_spp(s) => spp,
        _ => &previews.developed,
    };
    match develop::auto::auto_look(preview, cal, s) {
        Some(x) => {
            develop::auto_look::apply(&x, s);
            true
        }
        None => false,
    }
}

/// Feedback of Upright: "−1,4° · senkrecht +0,12 · waagerecht −0,05 (17 Linien)" (decimal mark of the language).
pub fn upright_text(angle: f32, pv: f32, ph: f32, lines: usize) -> Text {
    crate::text!(
        "{a}° · senkrecht {b} · waagerecht {c} ({d} Linien)",
        a = Text::Decimals(format!("{angle:+.1}")),
        b = Text::Decimals(format!("{pv:+.2}")),
        c = Text::Decimals(format!("{ph:+.2}")),
        d = lines
    )
}


#[cfg(test)]
mod tests {
    use super::*;

    /// `Job::AutoFiles` measures every photo once, reports a photo that does not load as skipped and always ends;
    /// cancelled before the first photo it measures nothing and still ends.
    #[test]
    fn auto_files_report_every_photo_and_end() {
        use crate::jobs::{Job, JobResult};
        let dir = sysdirs::temp_dir().join(format!("graineo-auto-files-{}", sysdirs::process::id()));
        let s = develop::Settings::default();
        let run = |cancel: crate::live::Cancel| {
            let got = std::sync::Mutex::new(Vec::new());
            let items = vec![(dir.join("missing-1.X3F"), s.clone()), (dir.join("missing-2.NEF"), s.clone())];
            crate::jobs::run(Job::AutoFiles { autos: vec![Auto::Tone], items, cancel }, &|r| got.lock().unwrap().push(r));
            got.into_inner().unwrap()
        };
        let got = run(crate::live::Cancel::new());
        assert_eq!(got.len(), 3);
        assert!(matches!(got[0], JobResult::AutoFile { n: 0, result: Err(_) }) && matches!(got[1], JobResult::AutoFile { n: 1, result: Err(_) }));
        assert!(matches!(got[2], JobResult::AutoFilesEnd));
        let cancel = crate::live::Cancel::new();
        cancel.cancel();
        let got = run(cancel);
        assert_eq!(got.len(), 1);
        assert!(matches!(got[0], JobResult::AutoFilesEnd));
    }
}
