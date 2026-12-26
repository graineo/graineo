//! Test hook `GRAINEO_SET_JSON=<file.json>` (only with `GRAINEO_DATA_DIR`): applies a series of settings patches to the
//! open photo, for before/after measurements. The file holds `[{"at": <s>, "patch": {…}}, …]`; `at` counts from the
//! moment the photo is shown, `patch` is a JSON object merged (deeply) into the settings the photo had when the first
//! step ran, so every step starts from the same baseline (`{}` = back to the baseline). Field names are those of the
//! stored settings (`shadow`, `fill_light`, `hsl`, `raw`, …). Stderr: `set-json: step <n> applied`.

use eframe::egui;

use crate::App;

fn merge(into: &mut serde_json::Value, patch: &serde_json::Value) {
    match (into, patch) {
        (serde_json::Value::Object(a), serde_json::Value::Object(b)) => {
            for (k, v) in b {
                merge(a.entry(k.clone()).or_insert(serde_json::Value::Null), v);
            }
        }
        (a, b) => *a = b.clone(),
    }
}

type Steps = (Vec<(f64, serde_json::Value)>, usize, Option<serde_json::Value>);

impl App {
    pub(crate) fn settings_patch_test(&mut self, ctx: &egui::Context) {
        use std::sync::Mutex;
        static STATE: Mutex<Option<Steps>> = Mutex::new(None);
        if engine::env::var_os("GRAINEO_DATA_DIR").is_none() {
            return;
        }
        let Ok(path) = engine::env::var("GRAINEO_SET_JSON") else { return };
        let Some(i) = self.current.as_ref().map(|c| c.index).filter(|_| self.loading.is_none()) else { return };
        let mut g = STATE.lock().unwrap();
        let st = g.get_or_insert_with(|| {
            let steps: Vec<serde_json::Value> = sysdirs::vfs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
            let steps = steps.iter().filter_map(|s| Some((s.get("at")?.as_f64()?, s.get("patch")?.clone()))).collect();
            (steps, 0, None)
        });
        let Some((at, patch)) = st.0.get(st.1).cloned() else { return };
        if ctx.input(|i| i.time) - self.shown_at >= at {
            let s = &mut self.entries[i].settings;
            let base = st.2.get_or_insert_with(|| serde_json::to_value(&*s).unwrap_or_default()).clone();
            let mut v = base;
            merge(&mut v, &patch);
            match serde_json::from_value(v) {
                Ok(n) => *s = n,
                Err(e) => eprintln!("set-json: step {} rejected: {e}", st.1),
            }
            eprintln!("set-json: step {} applied at {:.1} s (photo shown at {:.1} s)", st.1, ctx.input(|i| i.time), self.shown_at);
            st.1 += 1;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
}
