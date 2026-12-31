//! Help → Report a Problem …: shows an anonymised report (version, system, graphics, the last crash, the
//! last lines of the trace log) and opens a pre-filled issue in the browser; the user sends it with their
//! own GitHub account. Nothing is ever sent by the app itself: no key in the app, no upload.
//!
//! Anonymised: home folder → `~`, every path → `~/…/Datei.ext` (source files of a backtrace keep
//! `src/file.rs:line`), photo file names → `Datei.ext`, quoted text (search words, names) → `…`, user
//! and computer name, e-mail addresses, and every keyword, person, collection and folder name of the
//! library → `‹…›`. The window shows exactly what would be sent; the user can read it first.
//!
//! Opens from the Help menu and once after a crash (the previous run ended with a panic in the main
//! thread). Test hook: `GRAINEO_DIALOG=report-bug` (screenshots; `error` is the error dialog of the library).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use eframe::egui;

use crate::dialog;
use crate::lr::{self, Tip};

/// Address for reports by e-mail. `None` until a project address exists – then the button is hidden.
/// TODO: enter the project address once there is one.
pub const REPORT_EMAIL: Option<&str> = None;
/// GitHub refuses longer addresses (HTTP 414); the rest goes through the clipboard.
const MAX_URL: usize = 7800;
/// Lines of the trace log in the report.
const LOG_LINES: usize = 80;
/// Last export lines of `timings.log` in the report (where each exported photo was computed, card or processor).
const EXPORT_LINES: usize = 10;
/// Lines of the last crash entry (message, place, backtrace).
const CRASH_LINES: usize = 40;

static OPEN: AtomicBool = AtomicBool::new(false);

struct State {
    /// built in the background when the window opens
    report: Option<Report>,
    crashed: bool,
    with_log: bool,
    /// time of the last "copied" (for the short confirmation)
    copied: f64,
}

static STATE: Mutex<State> = Mutex::new(State { report: None, crashed: false, with_log: true, copied: f64::NEG_INFINITY });

/// Open the window; `crashed`: shown after a crash (other title and text).
pub fn open(crashed: bool) {
    if OPEN.swap(true, Ordering::SeqCst) {
        return;
    }
    {
        let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        st.report = None;
        st.crashed = crashed;
        st.with_log = true;
    }
    // browser: collected at the next frame of the interface (no threads there)
    sysdirs::thread::background("bug-report", || {
        let r = Report::collect();
        STATE.lock().unwrap_or_else(|e| e.into_inner()).report = Some(r);
    });
}

pub fn is_open() -> bool {
    OPEN.load(Ordering::Relaxed)
}

/// Every frame: the window, while open.
pub fn frame(ctx: &egui::Context) {
    if !is_open() {
        return;
    }
    let (report, crashed, mut with_log, copied) = {
        let st = STATE.lock().unwrap_or_else(|e| e.into_inner());
        (st.report.clone(), st.crashed, st.with_log, st.copied)
    };
    if report.is_none() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
    let now = ctx.input(|i| i.time);
    let title = if crashed { "graineo wurde unerwartet beendet" } else { "Fehler melden" };
    let mut copy = false;
    let answer = dialog::show(
        ctx,
        "fehler-melden",
        title,
        560.0,
        |ui| {
            if crashed {
                dialog::text(ui, crate::tr("Beim letzten Mal ist graineo abgestürzt."));
            }
            dialog::hint(ui, crate::tr("Ohne Pfade, Dateinamen, Personennamen und Stichwörter. graineo sendet nichts selbst – du siehst den Bericht vorher im Browser und sendest ihn mit deinem GitHub-Konto."));
            ui.add_space(4.0);
            let text = report.as_ref().map_or_else(|| crate::tr("Bericht wird erstellt …").to_string(), |r| r.text(with_log));
            egui::Frame::new().fill(crate::lr::gray(0x16)).stroke(egui::Stroke::new(1.0, lr::FIELD_STROKE())).inner_margin(8.0).show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(260.0).min_scrolled_height(260.0).auto_shrink([false, false]).show(ui, |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(text).monospace().size(10.5).color(lr::TEXT())).wrap().selectable(true));
                });
            });
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                dialog::toggle(ui, &mut with_log);
                ui.label(egui::RichText::new(crate::tr("Protokollzeilen anhängen")).color(lr::TEXT()));
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let ready = report.is_some();
                let b = ui.add_enabled(ready, egui::Button::new(crate::tr("Bericht kopieren")).min_size(egui::vec2(120.0, 24.0)).corner_radius(0.0));
                if b.clone().tip(ui, "Ganzen Bericht in die Zwischenablage, zum Einfügen ins Issue (für lange Protokolle)").clicked() {
                    copy = true;
                }
                if ui.add(egui::Button::new(crate::tr("Protokolle anzeigen")).min_size(egui::vec2(120.0, 24.0)).corner_radius(0.0)).clicked() {
                    crate::crash_log::show_folder();
                }
                if let (Some(addr), Some(r)) = (REPORT_EMAIL, report.as_ref()) {
                    if ui.add(egui::Button::new(crate::tr("Per E-Mail")).min_size(egui::vec2(100.0, 24.0)).corner_radius(0.0)).tip(ui, "Öffnet dein Mailprogramm mit dem Bericht; gesendet wird erst, wenn du dort sendest").clicked() {
                        crate::system::open(mailto(addr, &r.title(), &r.text(with_log)));
                    }
                }
                if now - copied < 2.0 {
                    ui.label(egui::RichText::new(crate::tr("Kopiert")).small().color(lr::TEXT_DIM()));
                }
            });
        },
        dialog::Buttons { cancel: "Schließen", primary: Some(("Auf GitHub melden", dialog::Style::Normal, report.is_some())), enter: dialog::Enter::Auto },
    );
    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    st.with_log = with_log;
    if copy {
        if let Some(r) = &report {
            ctx.copy_text(r.text(with_log));
            st.copied = now;
            ctx.request_repaint_after(std::time::Duration::from_secs(2));
        }
    }
    match answer {
        dialog::Answer::Primary => {
            if let Some(r) = &report {
                let url = r.issue_url(with_log);
                engine::log(&format!("report: issue page opened ({} characters)", url.len()));
                crate::system::open(&url);
            }
            OPEN.store(false, Ordering::SeqCst);
        }
        dialog::Answer::Cancel => OPEN.store(false, Ordering::SeqCst),
        dialog::Answer::Open => {}
    }
}

// ─────────────────────────────────────────────── the report

#[derive(Clone, Debug, Default)]
pub struct Report {
    pub version: String,
    /// (label, value) lines of the system section
    pub system: Vec<(String, String)>,
    /// anonymised excerpt of the last crash entry
    pub crash: Vec<String>,
    /// anonymised last lines of the trace log
    pub log: Vec<String>,
}

impl Report {
    /// Collect everything (background thread: runs `sw_vers`, `sysctl`, reads the logs and the names of the library).
    pub fn collect() -> Report {
        let redact = Redact::collect();
        let mut log = Vec::new();
        let mut crash = Vec::new();
        if let Some((dir, name)) = engine::log::folder() {
            if let Ok(t) = sysdirs::vfs::read_to_string(dir.join("crash.log")) {
                if let Some(i) = t.rfind("==== ") {
                    crash = own_frames(&t[i..]).into_iter().take(CRASH_LINES).map(|l| redact.line(l)).collect();
                }
            }
            // the log of this run; after a crash the one of the run that ended (kept as "-previous")
            let mut lines: Vec<String> = Vec::new();
            for n in [engine::log::previous_name(name), name.to_string()] {
                if let Ok(t) = sysdirs::vfs::read_to_string(dir.join(n)) {
                    lines.extend(t.lines().map(str::to_string));
                }
            }
            let start = lines.len().saturating_sub(LOG_LINES);
            log = lines[start..].iter().map(|l| redact.line(l)).collect();
            // the card's last events of this run (losses, timeouts, out of memory, devices opened), also when the
            // trace log has moved on since
            log.extend(pools::gpu_health::recent_events().iter().map(|l| redact.line(&format!("gpu event {l}"))));
            // the last exports from the timing log (no names in it); last, so a shortened report keeps them longest
            log.extend(export_lines(&crate::timing_log::last_lines(&dir, 400)).into_iter().map(|l| redact.line(&format!("timings: {l}"))));
        }
        Report { version: library::update::current_version(), system: system_info(), crash, log }
    }

    pub fn title(&self) -> String {
        let os = self.system.iter().find(|(k, _)| k == "System").map(|(_, v)| v.clone()).unwrap_or_default();
        format!("Problem in graineo {} ({os})", self.version)
    }

    fn body(&self, log: &[String], crash: &[String], note: bool) -> String {
        let mut b = String::from("**What happened?**\n<!-- Please describe what you did and what went wrong. Screenshots help. -->\n\n\n**System**\n");
        for (k, v) in &self.system {
            b.push_str(&format!("- {k}: {v}\n"));
        }
        if !crash.is_empty() {
            b.push_str("\n**Last crash**\n```\n");
            for l in crash {
                b.push_str(l);
                b.push('\n');
            }
            b.push_str("```\n");
        }
        if !log.is_empty() {
            b.push_str("\n**Log (last lines, anonymised)**\n```\n");
            for l in log {
                b.push_str(l);
                b.push('\n');
            }
            b.push_str("```\n");
        }
        if note {
            b.push_str("\n_Shortened. The full report is in the clipboard (graineo → Help → Report a Problem → Copy Report)._\n");
        }
        b
    }

    /// The whole report (shown in the window, copied to the clipboard).
    pub fn text(&self, with_log: bool) -> String {
        self.body(if with_log { &self.log } else { &[] }, &self.crash, false)
    }

    /// Address of a new, pre-filled issue; long logs are cut from the oldest line on (at most [`MAX_URL`]).
    pub fn issue_url(&self, with_log: bool) -> String {
        let title = self.title();
        let make = |body: &str| format!("{}?title={}&body={}", library::update::NEW_ISSUE_URL, encode(&title), encode(body));
        let mut log: &[String] = if with_log { &self.log } else { &[] };
        let mut crash: &[String] = &self.crash;
        let mut url = make(&self.body(log, crash, false));
        while url.len() > MAX_URL {
            if !log.is_empty() {
                log = &log[(log.len() / 4).max(1)..];
            } else if crash.len() > 3 {
                crash = &crash[..crash.len() * 3 / 4];
            } else {
                // only the system section is left
                return make(&self.body(&[], &[], true));
            }
            url = make(&self.body(log, crash, true));
        }
        url
    }
}

/// The last [`EXPORT_LINES`] export lines of the timing log (`… export …`).
fn export_lines(lines: &[String]) -> Vec<String> {
    let export: Vec<&String> = lines.iter().filter(|l| l.contains(" export ")).collect();
    export[export.len().saturating_sub(EXPORT_LINES)..].iter().map(|l| l.to_string()).collect()
}

/// A crash entry without the frames of the runtime (panic machinery, std, core): header lines and the
/// frames of the app and its libraries, each with its `at …` line.
fn own_frames(entry: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut skip = false;
    for l in entry.lines().filter(|l| !l.trim().is_empty()) {
        let t = l.trim_start();
        let frame = t.split_once(": ").filter(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).map(|(_, f)| f);
        if let Some(f) = frame {
            skip = ["std::", "core::", "alloc::", "<std::", "<core::", "<alloc::", "backtrace", "rust_begin_unwind", "__rust", "_main", "start", "<unknown>"].iter().any(|p| f.starts_with(p)) || f.contains("::panicking::") || f.contains("crash_log::install");
        } else if t.starts_with("at ") {
            // belongs to the frame above
        } else {
            skip = false;
        }
        if !skip {
            out.push(l);
        }
    }
    out
}

/// `mailto:` with subject and text (only when [`REPORT_EMAIL`] is set).
fn mailto(addr: &str, subject: &str, body: &str) -> String {
    let body: String = body.chars().take(1800).collect();
    format!("mailto:{addr}?subject={}&body={}", encode(subject), encode(&body))
}

/// Percent-encoding for a URL query value (everything except the unreserved characters).
pub fn encode(s: &str) -> String {
    let mut o = String::with_capacity(s.len() * 3);
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// Version, system, computer (model class, processor, memory), graphics, language.
fn system_info() -> Vec<(String, String)> {
    let mut v = vec![("graineo".to_string(), format!("{} ({}, {}{})", library::update::current_version(), std::env::consts::OS, std::env::consts::ARCH, if cfg!(debug_assertions) { ", debug" } else { "" }))];
    let out = |p: &str, a: &[&str]| sysdirs::process::Command::new(p).args(a).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|s| !s.is_empty());
    #[cfg(target_os = "macos")]
    {
        let ver = out("/usr/bin/sw_vers", &["-productVersion"]).unwrap_or_default();
        let build = out("/usr/bin/sw_vers", &["-buildVersion"]).map(|b| format!(" ({b})")).unwrap_or_default();
        v.push(("System".into(), format!("macOS {ver}{build}")));
        let model = out("/usr/sbin/sysctl", &["-n", "hw.model"]).unwrap_or_default();
        let cpu = out("/usr/sbin/sysctl", &["-n", "machdep.cpu.brand_string"]).unwrap_or_default();
        let mem = out("/usr/sbin/sysctl", &["-n", "hw.memsize"]).and_then(|m| m.parse::<u64>().ok()).map(|b| format!("{} GB", (b as f64 / 1_073_741_824.0).round())).unwrap_or_default();
        v.push(("Computer".into(), [model, cpu, mem].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ")));
    }
    #[cfg(windows)]
    {
        let ver = out("cmd", &["/C", "ver"]).unwrap_or_default();
        v.push(("System".into(), ver.trim().to_string()));
        let cpu = std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_default();
        let n = sysdirs::thread::available_parallelism().map_or(0, |n| n.get());
        v.push(("Computer".into(), format!("{cpu} · {n} threads")));
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    let _ = out;
    v.push(("GPU".into(), gpu_line()));
    v.push(("On the processor".into(), processor_steps()));
    v.push(("Language".into(), format!("{:?}", crate::menu::i18n::language())));
    v
}

/// The computing steps the processor took over in this session although the card was meant to, with the reasons.
fn processor_steps() -> String {
    let steps: Vec<String> = pools::compute_path::all().iter().filter(|s| s.way == pools::compute_path::Way::Evaded).map(|s| s.line()).collect();
    if steps.is_empty() { "only what is planned there".into() } else { steps.join("; ") }
}

/// The state of the graphics card for the report: why it is off, or its state from the card's own book
/// (`pools::gpu_health`: active, lost and opened again, moved to the other adapter, given up), with adapter, backend
/// and budget. Before 1.9.1 a lost card showed as "off (setting)".
fn gpu_line() -> String {
    let health = pools::gpu_health::summary();
    let with = |head: &str| match &health {
        Some(h) => format!("{head}; last state: {h}"),
        None => head.to_string(),
    };
    if pools::software_render() {
        "off (without graphics card, software renderer)".to_string()
    } else if pools::no_safe_adapter() {
        "off (only Mesa NVK on a pre-Turing NVIDIA card)".to_string()
    } else if pools::gpu::lost() {
        with("off for this session (the card was lost again and again on every adapter)")
    } else if !pools::gpu_allowed() {
        let by = crate::gpu_guard::off_by().unwrap_or_else(|| "unknown".into());
        with(&format!("off (setting \"Grafikkarte verwenden\", switched off by: {by})"))
    } else {
        // opens the device when no job did yet (as before 1.9.1), so the line names the card
        match (rawdev::gpu::gpu().is_some(), pools::gpu_health::summary()) {
            (true, Some(h)) => h,
            (false, Some(h)) => format!("none usable (CPU); {h}"),
            (true, None) => "active".to_string(),
            (false, None) => "none usable (CPU)".to_string(),
        }
    }
}

// ─────────────────────────────────────────────── anonymising

/// What must not leave the computer.
#[derive(Default, Clone)]
pub struct Redact {
    pub home: String,
    /// user name, computer name
    pub own: Vec<String>,
    /// keywords, persons, collections, folders of the library (lower case)
    pub names: Vec<String>,
}

/// Photo, sidecar and video endings: such file names become `Datei.<ext>`.
const FILE_EXT: &[&str] = &[
    "jpg", "jpeg", "heic", "heif", "png", "tif", "tiff", "dng", "x3f", "cr2", "cr3", "crw", "raf", "arw", "srf", "sr2", "nef", "nrw", "orf", "rw2", "pef", "srw", "3fr", "iiq", "erf", "mos", "gpr", "psd", "xmp", "mov", "mp4", "m4v", "avi", "mts", "webp", "avif", "gif", "bmp", "lrcat", "lrdata", "pdf", "txt", "csv", "zip",
];

impl Redact {
    pub(crate) fn collect() -> Redact {
        let home = sysdirs::home().map(|h| h.to_string_lossy().trim_end_matches(['/', '\\']).to_string()).unwrap_or_default();
        let mut own = Vec::new();
        if let Some(user) = std::path::Path::new(&home).file_name() {
            own.push(user.to_string_lossy().to_string());
        }
        for v in ["USER", "USERNAME", "COMPUTERNAME"] {
            if let Ok(u) = std::env::var(v) {
                own.push(u);
            }
        }
        #[cfg(target_os = "macos")]
        for k in ["ComputerName", "LocalHostName"] {
            if let Ok(o) = sysdirs::process::Command::new("/usr/sbin/scutil").args(["--get", k]).output() {
                own.push(String::from_utf8_lossy(&o.stdout).trim().to_string());
            }
        }
        // the full name of the account ("Anna Schmidt") and its parts
        #[cfg(target_os = "macos")]
        if let Ok(o) = sysdirs::process::Command::new("/usr/bin/id").arg("-F").output() {
            let full = String::from_utf8_lossy(&o.stdout).trim().to_string();
            own.extend(full.split_whitespace().map(str::to_string));
            own.push(full);
        }
        // names of paired devices ("Annas iPad")
        own.extend(crate::remote_access::device_names());
        own.retain(|s| s.chars().count() >= 2);
        own.sort_by_key(|n| std::cmp::Reverse(n.chars().count()));
        let mut r = Redact { home, own, names: Vec::new() };
        r.names = library_names();
        r
    }

    /// One anonymised line.
    pub fn line(&self, l: &str) -> String {
        // one Unicode normal form (NFC) for the line and the names: macOS file names come decomposed (NFD), the
        // library stores composed names; very long lines are cut (char boundary)
        let mut s: String = nfc(l).chars().take(400).collect();
        if self.home.len() > 1 {
            s = s.replace(&nfc(&self.home), "~");
        }
        // names first: they may contain spaces and stand inside paths or quotes
        for n in self.names.iter().chain(&self.own) {
            s = replace_word(&s, &fold(&nfc(n)), "‹…›");
        }
        s = quoted(&s);
        // whole paths (they may contain spaces) first, the text between them token by token
        let mut out = String::with_capacity(s.len());
        let mut rest = s.as_str();
        while let Some((a, b)) = path_span(rest) {
            out.extend(rest[..a].split_inclusive(char::is_whitespace).map(token));
            out.push_str(&anonymise_core(&rest[a..b]));
            rest = &rest[b..];
        }
        out.extend(rest.split_inclusive(char::is_whitespace).map(token));
        out
    }
}

/// Keyword, person, collection and folder names of the library (read-only, never in the UI thread).
fn library_names() -> Vec<String> {
    let Ok(db) = library::db::Db::read_only(&library::db_path()) else { return Vec::new() };
    let mut names = std::collections::BTreeSet::new();
    // persons also with short names ("Jo", "Li"); other names from 3 characters (fewer false hits in technical text)
    for (sql, min) in [
        ("SELECT name FROM keyword WHERE person = 1", 2),
        ("SELECT name FROM keyword", 3),
        ("SELECT name FROM collection", 3),
        ("SELECT name FROM root_folder", 3),
        ("SELECT path FROM folder", 3),
    ] {
        let Ok(mut st) = db.conn.prepare(sql) else { continue };
        let Ok(rows) = st.query_map([], |r| r.get::<_, String>(0)) else { continue };
        for n in rows.flatten() {
            for part in n.split(['/', '\\', '|']) {
                let p = nfc(part.trim()).to_lowercase();
                // short and purely numeric names (years, dates) say nothing about a person
                if p.chars().count() >= min && p.chars().any(char::is_alphabetic) {
                    names.insert(p);
                }
            }
            if names.len() > 50_000 {
                break;
            }
        }
    }
    // longer names first, so "Anna Maria" goes before "Anna"
    let mut v: Vec<String> = names.into_iter().collect();
    v.sort_by_key(|n| std::cmp::Reverse(n.chars().count()));
    v
}

/// Text in quotes → `…`, except short lower-case identifiers (thread names like 'main').
fn quoted(s: &str) -> String {
    const PAIRS: [(char, char); 6] = [('"', '"'), ('\'', '\''), ('„', '“'), ('“', '”'), ('«', '»'), ('‘', '’')];
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let before_ok = i == 0 || !chars[i - 1].is_alphanumeric();
        if let Some(&(_, close)) = PAIRS.iter().find(|(o, _)| *o == c).filter(|_| before_ok) {
            if let Some(len) = chars[i + 1..].iter().position(|&x| x == close) {
                let j = i + 1 + len;
                let after_ok = j + 1 >= chars.len() || !chars[j + 1].is_alphanumeric();
                if after_ok {
                    let inner: String = chars[i + 1..j].iter().collect();
                    let harmless = inner.len() <= 24 && !inner.is_empty() && inner.chars().all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || "_-".contains(x));
                    out.push(c);
                    out.push_str(if harmless { &inner } else { "…" });
                    out.push(close);
                    i = j + 1;
                    continue;
                }
            }
        }
        out.push(c);
        i += 1;
    }
    out
}

/// One whitespace-separated token: paths, photo file names, e-mail addresses.
fn token(t: &str) -> String {
    let trimmed = t.trim_end();
    let space = &t[trimmed.len()..];
    // punctuation around the token stays
    let start = trimmed.find(|c: char| !"([{<\"'=:,".contains(c)).unwrap_or(trimmed.len());
    let core_end = trimmed.trim_end_matches(|c: char| "),;]}>\"':.".contains(c)).len().max(start);
    let (pre, core, post) = (&trimmed[..start], &trimmed[start..core_end], &trimmed[core_end..]);
    let new = anonymise_core(core);
    format!("{pre}{new}{post}{space}")
}

fn anonymise_core(core: &str) -> String {
    if core.is_empty() {
        return String::new();
    }
    if core.contains('@') && core.contains('.') && !core.contains("://") {
        return "‹e-mail›".into();
    }
    if is_ip(core) {
        return "‹ip›".into();
    }
    if let Some(i) = core.find("://") {
        // web addresses: only scheme and a public host; file shares and hosts of the local network say nothing
        let scheme = &core[..i];
        if !["http", "https"].iter().any(|w| scheme.eq_ignore_ascii_case(w)) {
            return format!("{scheme}://…");
        }
        let host = core[i + 3..].split(['/', '?', '#']).next().unwrap_or("");
        let host = if local_host(host) { "‹host›" } else { host };
        return format!("{scheme}://{host}/…");
    }
    let is_path = core.starts_with('/') || core.starts_with("~/") || core.starts_with("./") || core.starts_with("\\\\") || (core.len() > 2 && core.as_bytes()[1] == b':' && (core.as_bytes()[2] == b'\\' || core.as_bytes()[2] == b'/'));
    let has_sep = core.contains('/') || core.contains('\\');
    let last = core.rsplit(['/', '\\']).next().unwrap_or(core);
    // source places of a backtrace: keep `src/file.rs:line:col`
    let (file, place) = match last.split_once(':') {
        Some((f, p)) if p.chars().all(|c| c.is_ascii_digit() || c == ':') => (f, Some(p)),
        _ => (last, None),
    };
    if file.ends_with(".rs") && has_sep {
        let parts: Vec<&str> = core.rsplit(['/', '\\']).take(2).collect();
        return parts.into_iter().rev().collect::<Vec<_>>().join("/");
    }
    if is_path {
        let home = core.starts_with("~/");
        let name = file_name(file);
        let place = place.map(|p| format!(":{p}")).unwrap_or_default();
        return format!("{}…/{name}{place}", if home { "~/" } else { "" });
    }
    if has_sep {
        // relative path inside a message (`a/b/c.jpg`)
        if let Some(ext) = photo_ext(file) {
            return format!("…/Datei.{ext}");
        }
        // any other relative path (folder names): gone; ratios and numbers ("3/4") stay
        return if core.chars().any(char::is_alphabetic) { "…/…".into() } else { core.to_string() };
    }
    match photo_ext(core) {
        Some(ext) => format!("Datei.{ext}"),
        None => core.to_string(),
    }
}

/// Composed Unicode form (NFC).
fn nfc(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    s.nfc().collect()
}

/// An IP address, also with port or in brackets; loopback and unspecified addresses (`127.0.0.1`, `0.0.0.0`) say
/// nothing about the network and stay.
fn is_ip(core: &str) -> bool {
    let ip = core.parse::<std::net::SocketAddr>().map(|a| a.ip()).or_else(|_| core.trim_start_matches('[').trim_end_matches(']').parse::<std::net::IpAddr>());
    ip.is_ok_and(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

/// Host of the local network (IP, `.local`, a name without dots): names a device or a person.
fn local_host(host: &str) -> bool {
    let name = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let bare = if name.starts_with('[') { name } else { name.rsplit_once(':').filter(|(_, p)| p.chars().all(|c| c.is_ascii_digit())).map_or(name, |(h, _)| h) };
    let lower = bare.to_ascii_lowercase();
    if lower == "localhost" || lower.is_empty() {
        return false;
    }
    is_ip(bare) || !lower.contains('.') || [".local", ".lan", ".home", ".fritz.box", ".internal"].iter().any(|s| lower.ends_with(s))
}

/// The next absolute path in `s` as a byte range: from its start (`/`, `~/`, `\\`, `X:\`) at the start of a word
/// up to `: `, `, `, `;`, a closing bracket or quote, an arrow or the line end; within the last part only up to the
/// first word with a file ending, so `/a/My Trip/IMG 1.CR3 opened` takes `IMG 1.CR3`. Paths may contain spaces.
fn path_span(s: &str) -> Option<(usize, usize)> {
    let b = s.as_bytes();
    let starts = |i: usize| -> bool {
        let prev_ok = i == 0 || s[..i].chars().next_back().is_some_and(|c| c.is_whitespace() || "([{<\"'=".contains(c));
        let rest = &b[i..];
        let next_ok = |k: usize| rest.get(k).is_some_and(|c| !c.is_ascii_whitespace());
        prev_ok
            && ((rest[0] == b'/' && next_ok(1) && rest.get(1) != Some(&b'/'))
                || rest.starts_with(b"~/")
                || (rest.starts_with(b"\\\\") && next_ok(2))
                || (rest.len() > 3 && rest[0].is_ascii_alphabetic() && rest[1] == b':' && (rest[2] == b'\\' || rest[2] == b'/') && next_ok(3)))
    };
    let a = s.char_indices().map(|(i, _)| i).find(|&i| starts(i))?;
    // end of the region
    let mut e = s.len();
    for (j, c) in s[a + 1..].char_indices().map(|(j, c)| (a + 1 + j, c)) {
        let next = s[j + c.len_utf8()..].chars().next();
        let stop = match c {
            ':' | ',' => next.is_none_or(char::is_whitespace),
            ';' | ')' | ']' | '}' | '>' | '"' | '\'' | '“' | '”' | '»' | '\t' => true,
            ' ' => s[j..].starts_with(" → ") || s[j..].starts_with(" -> ") || s[j..].starts_with(" ("),
            _ => false,
        };
        if stop {
            e = j;
            break;
        }
    }
    // within the last part: up to the first word with a file ending
    let last_sep = s[a..e].rfind(['/', '\\']).map_or(a, |k| a + k + 1);
    let mut off = last_sep;
    for w in s[last_sep..e].split_inclusive(' ') {
        let word = w.trim_end().trim_end_matches(['.', ',', ':', ';']);
        let has_ext = word.rsplit_once('.').is_some_and(|(stem, ext)| !stem.is_empty() && (1..=6).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphanumeric()) && ext.chars().any(|c| c.is_ascii_alphabetic()));
        if has_ext {
            return Some((a, off + word.len()));
        }
        off += w.len();
    }
    Some((a, s[..e].trim_end().len().max(a + 1)))
}

/// A file name keeps only its ending; a folder name becomes `…`.
fn file_name(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() && ext.len() <= 6 && ext.chars().all(|c| c.is_ascii_alphanumeric()) => format!("Datei.{ext}"),
        _ if name.is_empty() => String::new(),
        _ => "…".to_string(),
    }
}

/// Ending of a photo/sidecar/video file name (`IMG_1234.CR3` → `CR3`).
fn photo_ext(name: &str) -> Option<&str> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty() && FILE_EXT.iter().any(|e| e.eq_ignore_ascii_case(ext))).then_some(ext)
}

/// Lower case that keeps every byte position (a letter whose lower case has another length stays).
fn fold(s: &str) -> String {
    s.chars()
        .map(|c| {
            let mut l = c.to_lowercase();
            match (l.next(), l.next()) {
                (Some(x), None) if x.len_utf8() == c.len_utf8() => x,
                _ => c,
            }
        })
        .collect()
}

/// Replace `word` (folded, see [`fold`]) wherever it stands as a whole word, ignoring case.
fn replace_word(s: &str, word: &str, with: &str) -> String {
    if word.is_empty() {
        return s.to_string();
    }
    let lower = fold(s);
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(pos) = lower[i..].find(word) {
        let a = i + pos;
        let b = a + word.len();
        let before = s[..a].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
        let after = s[b..].chars().next().is_none_or(|c| !c.is_alphanumeric());
        out.push_str(&s[i..a]);
        if before && after {
            out.push_str(with);
        } else {
            out.push_str(&s[a..b]);
        }
        i = b;
    }
    out.push_str(&s[i..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn redact() -> Redact {
        Redact { home: "/Users/anna".into(), own: vec!["anna".into(), "Annas-MacBook-Pro".into()], names: vec!["urlaub kreta".into(), "max mustermann".into(), "max".into()] }
    }

    #[test]
    fn paths_names_and_words_do_not_leave_the_computer() {
        let r = redact();
        let cases = [
            ("open /Users/anna/Pictures/Urlaub Kreta/IMG_1234.CR3: Foveon", "open ~/…/Datei.CR3: Foveon"),
            ("move folder: 12 files renamed → /Volumes/NAS/Fotos/Max Mustermann", "move folder: 12 files renamed → …/…"),
            ("full resolution: twice (Path(\"duplikat-test.X3F\"))", "full resolution: twice (Path(\"…\"))"),
            ("bedeutungssuche: „Max am Strand“ in 12 ms", "bedeutungssuche: „…“ in 12 ms"),
            ("crash: thread 'main' at crates/app/src/main.rs:12:5: boom", "crash: thread 'main' at src/main.rs:12:5: boom"),
            ("people: named Max Mustermann", "people: named ‹…›"),
            ("collection Urlaub Kreta created", "collection ‹…› created"),
            ("mail an anna@example.org", "mail an ‹e-mail›"),
            ("download https://huggingface.co/google/x/resolve/abc/model.onnx failed", "download https://huggingface.co/… failed"),
            ("export IMG_0042.jpg done", "export Datei.jpg done"),
            ("host Annas-MacBook-Pro ready", "host ‹…› ready"),
            ("C:\\Users\\anna\\Pictures\\a.dng read", "…/Datei.dng read"),
            ("library.sqlite opened, version 0.107.0", "library.sqlite opened, version 0.107.0"),
            ("Maximum 3", "Maximum 3"),
        ];
        for (a, b) in cases {
            assert_eq!(r.line(a), b, "{a}");
        }
    }

    /// Known hard cases for the removal of private data.
    #[test]
    fn review_cases_are_fully_anonymised() {
        let r = Redact {
            home: "/Users/anna".into(),
            own: vec!["Anna Schmidt".into(), "Schmidt".into(), "Annas iPad".into(), "Annas-MacBook-Pro".into(), "anna".into()],
            names: vec!["urlaub".into(), "müller".into(), "jo".into()],
        };
        let nfd = "/Volumes/Fotos/Mu\u{308}ller/IMG_1.CR3 opened";
        let cases = [
            ("open /Users/anna/Pictures/Mein Trip Paris/IMG 1234.CR3: failed", "open ~/…/Datei.CR3: failed"),
            ("lightroom: catalog /Volumes/Example NAS/Lightroom/Family Example.lrcat opened", "lightroom: catalog …/Datei.lrcat opened"),
            ("C:\\Users\\Anna Schmidt\\Bilder\\x.jpg", "…/Datei.jpg"),
            ("read \\\\nas\\fotos\\Paris 2024\\a b.dng, retry", "read …/Datei.dng, retry"),
            ("export to /Volumes/Example NAS/Export Sommer", "export to …/…"),
            ("scan /Volumes/NAS/Fotos/Sommer Tag (12 files)", "scan …/… (12 files)"),
            ("file IMG_1234.CR3: no preview", "file Datei.CR3: no preview"),
            ("relative Paris Urlaub/Tag 1/notes ok", "relative Paris …/… …/… ok"),
            ("remote: pair from 192.168.178.23:51234 ok", "remote: pair from ‹ip› ok"),
            ("remote: client fe80::1c2b:3aff:fe4d:5e6f", "remote: client ‹ip›"),
            ("listening on 0.0.0.0:47820 and 127.0.0.1:5000", "listening on 0.0.0.0:47820 and 127.0.0.1:5000"),
            ("mount smb://example-nas.local/Fotos/Paris failed", "mount smb://… failed"),
            ("mount afp://nas/Fotos", "mount afp://…"),
            ("open http://example-nas.local:5000/photo", "open http://‹host›/…"),
            ("open https://192.168.1.5/x", "open https://‹host›/…"),
            ("download https://huggingface.co/a/b.onnx", "download https://huggingface.co/…"),
            ("paired Annas iPad (write)", "paired ‹…› (write)"),
            ("user Anna Schmidt signed", "user ‹…› signed"),
            ("keyword Jo added", "keyword ‹…› added"),
            (nfd, "…/Datei.CR3 opened"),
            ("person Mu\u{308}ller named", "person ‹…› named"),
            ("ratio 3/4 kept", "ratio 3/4 kept"),
            ("version 1.9.0 ok.", "version 1.9.0 ok."),
        ];
        for (a, b) in cases {
            assert_eq!(r.line(a).trim_end(), b.trim_end(), "{a}");
        }
    }

    #[test]
    fn backtrace_keeps_only_source_files() {
        let r = redact();
        assert_eq!(r.line("             at /Users/anna/.cargo/registry/src/index.crates.io-1949cf8c6b5b557f/egui-0.37.0/src/context.rs:833:9"), "             at src/context.rs:833:9");
        assert_eq!(r.line("  12: graineo::main::h1234abcd"), "  12: graineo::main::h1234abcd");
    }

    #[test]
    fn report_takes_the_last_export_lines() {
        let mut lines: Vec<String> = (0..15).map(|i| format!("2026-12-08T10:00:00+01:00 v=1.9.0 export photo={i}/15 path=card reason=-")).collect();
        lines.insert(3, "2026-12-08T10:00:00+01:00 v=1.9.0 family=Merrill iso=<=200 first_ms=1".into());
        let e = export_lines(&lines);
        assert_eq!(e.len(), EXPORT_LINES);
        assert!(e[0].contains("photo=5/15") && e[9].contains("photo=14/15"));
    }

    #[test]
    fn issue_address_stays_below_the_limit() {
        let rep = Report {
            version: "0.107.0".into(),
            system: vec![("System".into(), "macOS 15.5".into()), ("GPU".into(), "Apple M2".into())],
            crash: (0..40).map(|i| format!("  {i}: frame with a long name {}", "x".repeat(80))).collect(),
            log: (0..80).map(|i| format!("[{i}] line {}", "ü".repeat(60))).collect(),
        };
        let url = rep.issue_url(true);
        assert!(url.len() <= MAX_URL, "{}", url.len());
        assert!(url.starts_with("https://github.com/graineo/graineo/issues/new?title=Problem%20in%20graineo%200.107.0"));
        assert!(url.contains("Shortened"));
        // the newest log line is kept, the oldest dropped
        assert!(url.contains(&encode("[79] line")));
        assert!(!url.contains(&encode("[0] line")));
        // short report: complete, no note
        let small = Report { log: vec!["[1] start".into()], crash: Vec::new(), ..rep.clone() };
        let u = small.issue_url(true);
        assert!(!u.contains("Shortened") && u.contains(&encode("[1] start")));
        assert!(!small.issue_url(false).contains(&encode("[1] start")));
        // only characters that are allowed in an address
        assert!(url.bytes().all(|b| b.is_ascii_graphic()));
    }

    #[test]
    fn crash_excerpt_without_runtime_frames() {
        let e = "==== 2026-11-14 · graineo 0.107.0 ====\nThread: main\nOrt: src/a.rs:1:1\nMeldung: boom\n   0: std::backtrace_rs::backtrace::trace\n             at backtrace/libunwind.rs:117:9\n   5: graineo::crash_log::install::{{closure}}\n             at src/crash_log.rs:75:9\n   7: graineo::App::update\n             at src/main.rs:12:5\n   9: core::ops::function::FnOnce::call_once\n";
        let v = own_frames(e);
        assert_eq!(v.len(), 6, "{v:?}");
        assert!(v.iter().any(|l| l.contains("graineo::App::update")) && v.iter().any(|l| l.contains("src/main.rs:12:5")));
        assert!(!v.iter().any(|l| l.contains("std::") || l.contains("libunwind") || l.contains("core::") || l.contains("crash_log.rs")));
    }

    #[test]
    fn percent_encoding() {
        assert_eq!(encode("a b&c=ü\n"), "a%20b%26c%3D%C3%BC%0A");
    }
}
