//! Diagnosis of a batch export: where each photo was computed (graphics card or processor, and why the processor,
//! from [`pools::compute_path`]), how long its steps took, one line per photo and one per batch in `timings.log`
//! (the lines go to the interface as `JobResult::ExportTiming`, which owns the log), and the note for the export message
//! when the processor computed although a card would be expected.
//!
//! Like the rest of the timing log: no file name, no path (the photo is `n/N` with its file type).

use pools::compute_path::{Outcome, Reason};
use std::time::Duration;
use sysdirs::clock::Instant;

use crate::text::Text;

/// One exported photo, filled while the export job runs.
pub struct Photo {
    /// position in the batch (1-based) and size of the batch
    pub index: usize,
    pub total: usize,
    /// file type of the original (`X3F`, `RAF` …)
    pub file_type: String,
    /// camera family and format (`Merrill`, `X-Trans RAF` …), `-` when the photo did not open
    pub family: String,
    /// megapixels of the original, when known
    pub megapixels: Option<f64>,
    /// target: format and size limit (`JPEG/long-edge-2048`)
    pub target: String,
    started: Instant,
    watch: pools::compute_path::Watch,
    /// time until the original was decoded and ready (RAW: `open_for_output`; Sigma: the session)
    pub open: Option<Duration>,
    /// time of development and scaling (with the encoding where it is not split off, see [`Self::write`])
    pub develop_encode: Option<Duration>,
    /// encoding and writing the file beside the next photo's development (`export_job`)
    pub write: Duration,
    /// the original was opened while the previous photo developed (open = waiting for it)
    pub ahead: bool,
    /// where the development computed, taken when it ended ([`Self::developed`]): the stages after it run beside the
    /// next photo, whose card work must not count for this one
    outcome: Option<Outcome>,
    /// HDR gain map (scene + map)
    pub gain_map: Duration,
    /// metadata written into the file
    pub metadata: Duration,
    /// moving the side file to its name (and replacing)
    pub publish: Duration,
}

impl Photo {
    pub fn start(index: usize, total: usize, source: &std::path::Path, format: develop::export::Format, size: Option<&develop::export::OutputSize>) -> Photo {
        Photo {
            index,
            total,
            file_type: source.extension().map(|e| e.to_string_lossy().to_uppercase()).unwrap_or_else(|| "-".into()),
            family: "-".into(),
            megapixels: None,
            target: target(format, size),
            started: Instant::now(),
            watch: pools::compute_path::Watch::start(),
            open: None,
            develop_encode: None,
            write: Duration::ZERO,
            ahead: false,
            outcome: None,
            gain_map: Duration::ZERO,
            metadata: Duration::ZERO,
            publish: Duration::ZERO,
        }
    }

    /// Since the photo started.
    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    /// The development ended: where it computed is taken now (the rest runs beside the next photo).
    pub fn developed(&mut self) {
        self.outcome = Some(self.watch.finish());
    }

    /// The photo is finished (written or failed): its line goes to `log`, its outcome into `batch`.
    pub fn finish(self, ok: bool, bytes: Option<u64>, batch: &mut Batch, log: &dyn Fn(String)) {
        let outcome = self.outcome.clone().unwrap_or_else(|| self.watch.finish());
        let total = self.started.elapsed();
        log(line(&self, ok, bytes, total, &outcome));
        for step in outcome.steps.iter().filter(|s| s.way != pools::compute_path::Way::Card) {
            log(format!("export step photo={}/{} {}", self.index, self.total, step.line()));
        }
        batch.add(ok, total, &outcome);
    }
}

/// `JPEG/long-edge-2048`, `TIFF16/full` …
fn target(format: develop::export::Format, size: Option<&develop::export::OutputSize>) -> String {
    use develop::export::{Format, OutputSize};
    let f = match format {
        Format::Jpeg { quality } => format!("JPEG-q{quality}"),
        Format::Tiff16 => "TIFF16".into(),
        Format::Dng => "DNG".into(),
        Format::DngProfiles => "DNG-profiles".into(),
        Format::Png16 => "PNG16".into(),
        Format::TiffFloat => "TIFF32".into(),
        Format::Exr { half } => if half { "EXR-half" } else { "EXR-float" }.into(),
        Format::RawLayers => "layers".into(),
        Format::Jxl { quality, lossless, .. } => if lossless { "JXL-lossless".into() } else { format!("JXL-q{quality}") },
        Format::Webp { quality, lossless } => if lossless { "WebP-lossless".into() } else { format!("WebP-q{quality}") },
    };
    let s = match size {
        None => "full".to_string(),
        Some(OutputSize::LongEdge(p)) => format!("long-edge-{p}"),
        Some(OutputSize::ShortEdge(p)) => format!("short-edge-{p}"),
        Some(OutputSize::BoundingBox { width, height }) => format!("box-{width}x{height}"),
        Some(OutputSize::FixedBox { width, height }) => format!("fixed-{width}x{height}"),
        Some(OutputSize::Megapixel(mp)) => format!("{mp}mp"),
    };
    format!("{f}/{s}")
}

fn ms(d: Option<Duration>) -> String {
    d.map_or("-".into(), |d| format!("{:.0}", d.as_secs_f64() * 1e3))
}

/// The log line of one photo. Pure (tests).
fn line(p: &Photo, ok: bool, bytes: Option<u64>, total: Duration, o: &Outcome) -> String {
    let family: String = p.family.chars().map(|c| if c.is_whitespace() { '_' } else { c }).collect();
    format!(
        "export photo={}/{} type={} family={family} mp={} target={} ok={} total_ms={} open_ms={} ahead={} develop_encode_ms={} write_ms={} gain_map_ms={} metadata_ms={} publish_ms={} out_kb={} path={} reason={}",
        p.index,
        p.total,
        p.file_type,
        p.megapixels.map_or("-".into(), |m| format!("{m:.1}")),
        p.target,
        u8::from(ok),
        ms(Some(total)),
        ms(p.open),
        u8::from(p.ahead),
        ms(p.develop_encode),
        ms(Some(p.write)),
        ms(Some(p.gain_map)),
        ms(Some(p.metadata)),
        ms(Some(p.publish)),
        bytes.map_or("-".into(), |b| (b / 1024).to_string()),
        o.path(),
        o.reason_keys()
    )
}

/// The whole batch.
#[derive(Default)]
pub struct Batch {
    /// wall time from the first photo to the last (photos overlap: their totals add up to more)
    wall: Option<Instant>,
    photos: usize,
    failed: usize,
    total: Duration,
    card: usize,
    cpu: usize,
    mixed: usize,
    /// the first reason the user would not expect, and on how many photos it (or another unexpected one) occurred
    unexpected: Option<Reason>,
    unexpected_photos: usize,
}

impl Batch {
    /// The batch starts (wall time from here).
    pub fn start(&mut self) {
        self.wall = Some(Instant::now());
    }

    fn add(&mut self, ok: bool, total: Duration, o: &Outcome) {
        self.photos += 1;
        self.failed += usize::from(!ok);
        self.total += total;
        match o.path() {
            "card" => self.card += 1,
            "cpu" => self.cpu += 1,
            _ => self.mixed += 1,
        }
        if let Some(r) = o.unexpected() {
            self.unexpected.get_or_insert(r);
            self.unexpected_photos += 1;
        }
    }

    /// Gives the summary line to `log` (nothing for an empty batch).
    pub fn log_summary(&self, log: &dyn Fn(String)) {
        if self.photos > 0 {
            log(self.summary_line());
        }
    }

    fn summary_line(&self) -> String {
        let total = self.total.as_secs_f64() * 1e3;
        format!(
            "export batch photos={} failed={} total_ms={:.0} mean_ms={:.0} wall_ms={} card={} cpu={} card+cpu={} unexpected_cpu={}",
            self.photos,
            self.failed,
            total,
            total / self.photos.max(1) as f64,
            self.wall.map_or("-".into(), |t| format!("{:.0}", t.elapsed().as_secs_f64() * 1e3)),
            self.card,
            self.cpu,
            self.mixed,
            self.unexpected.map_or("-".into(), |r| format!("{}x{}", self.unexpected_photos, r.key()))
        )
    }

    /// The note for the closing message (` · Ohne Grafikkarte gerechnet – Grund`), empty when every photo computed
    /// where expected.
    pub fn note(&self) -> Text {
        let Some(r) = self.unexpected else { return Text::default() };
        if self.unexpected_photos >= self.photos {
            crate::text!(" · Ohne Grafikkarte gerechnet – {reason}", reason = reason_text(r))
        } else {
            crate::text!(" · {n} von {total} ohne Grafikkarte gerechnet – {reason}", n = self.unexpected_photos, total = self.photos, reason = reason_text(r))
        }
    }
}

/// The reason in words (export message).
pub fn reason_text(r: Reason) -> Text {
    Text::of(match r {
        Reason::Reference => crate::text::key("Referenzmodus"),
        Reason::Software => crate::text::key("Darstellung ohne Grafikkarte"),
        Reason::NoSafeAdapter => crate::text::key("kein sicherer Grafiktreiber"),
        Reason::DeviceLost => crate::text::key("keine Grafikkarte mehr nutzbar, bis zum Neustart"),
        Reason::CardReset => crate::text::key("Grafikkarte kurz ausgefallen, danach neu gestartet"),
        Reason::SettingOff => crate::text::key("„Grafikkarte verwenden“ ist aus"),
        Reason::NoCard => crate::text::key("keine nutzbare Grafikkarte"),
        Reason::CardBusy => crate::text::key("Grafikkarte über 20 s belegt"),
        Reason::Memory => crate::text::key("zu wenig Grafikspeicher für dieses Foto"),
        Reason::GpuError => crate::text::key("Fehler der Grafikkarte"),
        Reason::NoCardStage => crate::text::key("mit dem gewählten Verfahren ohne Grafikkartenweg"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_and_summary() {
        let mut p = Photo::start(2, 4, std::path::Path::new("/x/DSCF7106.RAF"), develop::export::Format::Jpeg { quality: 90 }, Some(&develop::export::OutputSize::LongEdge(2048)));
        p.family = "X-Trans RAF".into();
        p.megapixels = Some(26.14);
        p.open = Some(Duration::from_millis(812));
        let o = pools::compute_path::combine(false, Some(Reason::DeviceLost), vec![]);
        let l = line(&p, true, Some(4_200_000), Duration::from_millis(3000), &o);
        assert!(l.starts_with("export photo=2/4 type=RAF family=X-Trans_RAF mp=26.1 target=JPEG-q90/long-edge-2048 ok=1 total_ms=3000 open_ms=812 ahead=0 develop_encode_ms=- write_ms=0 "), "{l}");
        assert!(l.ends_with("out_kb=4101 path=cpu reason=device-lost"), "{l}");
        assert!(!l.contains("DSCF7106"));
        let mut b = Batch::default();
        b.add(true, Duration::from_millis(3000), &o);
        b.add(true, Duration::from_millis(1000), &pools::compute_path::combine(true, None, vec![]));
        assert_eq!(b.summary_line(), "export batch photos=2 failed=0 total_ms=4000 mean_ms=2000 wall_ms=- card=1 cpu=1 card+cpu=0 unexpected_cpu=1xdevice-lost");
        assert!(b.note().untranslated().contains("1 von 2"));
        let mut quiet = Batch::default();
        quiet.add(true, Duration::from_millis(1), &pools::compute_path::combine(false, Some(Reason::SettingOff), vec![]));
        assert!(quiet.note().is_empty());
    }
}
