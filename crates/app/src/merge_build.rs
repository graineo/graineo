//! Watching a focus stack come together in the merge area: while its first pass runs, the frames merged so far stand in
//! the place of the single frame that waits for the result, and the marks of the ruler grow with them. The engine makes
//! the pictures (`rawdev::focus_build`), only while this asks for them. Here too belongs holding a merge.

use eframe::egui;
use std::time::Duration;
use sysdirs::clock::Instant;

use crate::hdr_paint::Info;
use crate::lr;
use crate::merge_ruler::Mark;
use rawdev::focus_build::Stand;

/// Between two questions.
const EVERY: Duration = Duration::from_millis(150);
/// An answer that takes this long is lost.
const LOST: Duration = Duration::from_secs(5);
/// A mark reaches its new length in this time.
const GROW: f32 = 0.25;

#[derive(Default)]
pub(crate) struct Build {
    file: i64,
    id: Option<engine::DocId>,
    stand: Stand,
    /// the picture, and the develop settings it was made with
    picture: Option<(egui::TextureHandle, u64)>,
    settings: u64,
    asked: Option<Instant>,
    waits: bool,
}

/// Is there something to watch: the photo has no picture of its own, and it is computed (or about to be)?
fn on(info: &Info) -> bool {
    info.pending && info.busy && info.failed.is_none() && !crate::hdr_ui::cancelling(info.file)
}

impl Build {
    /// Once per frame while the result of `info` is on screen: asks for the next picture, returns the last one.
    pub fn step(&mut self, ctx: &egui::Context, worker: &engine::jobs::Worker<crate::photo_display::Received>, id: engine::DocId, info: &Info, settings: &crate::Settings) -> Option<egui::TextureId> {
        if !on(info) {
            *self = Build::default();
            return None;
        }
        if self.file != info.file || self.id != Some(id) {
            *self = Build { file: info.file, id: Some(id), ..Default::default() };
        }
        self.settings = crate::hdr_paint::settings_hash(settings);
        let due = self.asked.is_none_or(|t| t.elapsed() >= if self.waits { LOST } else { EVERY });
        if due {
            (self.asked, self.waits) = (Some(Instant::now()), true);
            let after = self.picture.as_ref().filter(|p| p.1 == self.settings).map(|_| (self.stand.build, self.stand.done.len()));
            worker.send(engine::jobs::Job::StackBuild { id, after, settings: settings.clone(), settings_hash: self.settings });
        }
        ctx.request_repaint_after(EVERY);
        self.picture.as_ref().map(|p| p.0.id())
    }

    /// Answer of `Job::StackBuild`.
    pub fn arrived(&mut self, ctx: &egui::Context, id: engine::DocId, settings: u64, stand: Option<Stand>, image: Option<egui::ColorImage>) {
        if self.id != Some(id) {
            return;
        }
        self.waits = false;
        // (none: the pass is over, its picture is about to come)
        let Some(stand) = stand else { return };
        if stand.build != self.stand.build {
            // begun anew, with other frames
            (self.picture, self.stand) = (None, Stand { build: stand.build, ..Default::default() });
        }
        if let Some(image) = image {
            self.picture = Some((ctx.load_texture("stack-build", image, egui::TextureOptions::LINEAR), settings));
            self.stand = stand;
        }
        ctx.request_repaint();
    }

    fn shown(&self, file: i64) -> Option<&Stand> {
        self.picture.as_ref().filter(|_| self.file == file).map(|_| &self.stand)
    }

    /// The frame that came last.
    pub fn newest(&self, file: i64) -> Option<usize> {
        self.shown(file)?.done.last().copied()
    }

    /// What is on screen: a stand, not the result.
    pub fn caption(&self, file: i64, used: usize) -> Option<String> {
        let (s, i) = (self.shown(file)?, self.newest(file)?);
        Some(crate::trf!("Zwischenstand · {k} von {n} · Aufnahme {i}", k = s.done.len(), n = used.max(s.done.len()), i = i + 1))
    }

    /// The marks of the ruler: as far as the frames have come, and every new length reached smoothly.
    pub fn marks(&self, ctx: &egui::Context, file: i64, pending: bool, mut marks: Vec<Mark>) -> Vec<Mark> {
        if pending {
            fill(&mut marks, self.shown(file));
        }
        let time = if crate::zoom::reduced_motion() { 0.0 } else { GROW };
        for (i, m) in marks.iter_mut().enumerate() {
            m.share = ctx.animate_value_with_time(egui::Id::new(("merge-mark", file, i)), m.share, time);
        }
        marks
    }

    pub fn trace(&self) -> String {
        format!("build={}", self.picture.as_ref().map_or(0, |_| self.stand.done.len()))
    }
}

/// Marks of the frames that are in it by their share, as those of the result; the others are short and dark.
fn fill(marks: &mut [Mark], stand: Option<&Stand>) {
    let most = stand.map_or(0.0, |s| s.share.iter().copied().fold(0.0, f32::max)).max(1e-6);
    for (i, m) in marks.iter_mut().enumerate().filter(|m| !m.1.left_out) {
        match stand.filter(|s| s.done.contains(&i)) {
            Some(s) => m.share = (s.share.get(i).copied().unwrap_or(0.0) / most).max(0.0).sqrt(),
            None => (m.share, m.color) = (0.0, Some(lr::gray(0x44))),
        }
    }
}

/// The button that holds the merge of `file` and lets it go on, at `at`.
pub(crate) fn hold_button(ui: &mut egui::Ui, at: egui::Rect, file: i64) {
    let held = crate::merge_jobs::held(file);
    // (what waits for this merge goes first: nothing is held then)
    let free = !crate::hdr_ui::turn::any_waiting();
    let (icon, tip) = if held { (lr::Icon::Play, "Fortsetzen") } else { (lr::Icon::Pause, if free { "Anhalten" } else { "Eine andere Berechnung wartet auf diese" }) };
    let r = ui.scope_builder(egui::UiBuilder::new().max_rect(at).id(ui.scope_id().with("merge-hold")), |ui| lr::ghost_icon_button(ui, icon, 24.0, 14.0, false, held || free)).inner;
    lr::hover_tip(ui, &r, crate::tr(tip));
    if r.clicked() {
        if held { rawdev::merged::go_on() } else { rawdev::merged::hold(file) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_grow_with_the_frames_that_came() {
        let mut marks = vec![Mark { share: 0.9, ..Default::default() }; 4];
        marks[3].left_out = true;
        let stand = Stand { build: 1, done: vec![1, 2], share: vec![0.0, 0.2, 0.8, 0.0] };
        let mut m = marks.clone();
        fill(&mut m, Some(&stand));
        assert_eq!([m[0].share, m[1].share, m[2].share], [0.0, 0.5, 1.0]);
        assert!(m[0].color.is_some() && m[1].color.is_none());
        assert_eq!(m[3], marks[3], "left out: as always");
        fill(&mut marks, None);
        assert!(marks[..3].iter().all(|m| m.share == 0.0 && m.color.is_some()));
    }
}
