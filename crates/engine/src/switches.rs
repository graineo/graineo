//! Process-wide switches of the computing crates that the app sets from its preferences (at start in `App::new_in`,
//! later when a preference changes): binning allowed, use of the graphics card, the way of Sigma's Merrill base, HDR
//! brightness on by default, the highlight rebuild for Merrill, Quattro and the older cameras.
//!
//! The app stays their one owner: it sets them in its own process as before. Where the computing core runs in that
//! same process (desktop, [`crate::link::InProcess`]) nothing more happens. In the browser the core is a separate
//! module with its own copies of these values; [`publish`] hands the app's values to it ([`crate::wire::ToEngine::Switches`],
//! applied on arrival before later jobs). Before this the core computed with its defaults while the interface built
//! its keys from the app's values.

/// The switches as one value (what crosses the wire).
#[derive(serde::Serialize, serde::Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Switches {
    /// binning of the Quattro at high ISO allowed (`develop::quattro::enable_binning`)
    pub binning: bool,
    /// graphics card allowed ("Grafikkarte verwenden", `pools::set_gpu_allowed`)
    pub gpu: bool,
    /// "Sigma: genau" (`develop::spp::set_exact`)
    pub sigma_exact: bool,
    /// "HDR-Leuchtkraft automatisch an" (`develop::HdrOutput::set_default_on`)
    pub hdr_default_on: bool,
    /// highlight rebuild for Merrill, for Quattro and for the older cameras (`develop::highlight_rebuild`)
    pub highlight_merrill: bool,
    pub highlight_quattro: bool,
    pub highlight_classic: bool,
}

impl Switches {
    /// The values in effect in this process.
    pub fn current() -> Self {
        Switches {
            binning: develop::quattro::binning_enabled(),
            gpu: pools::gpu_allowed(),
            sigma_exact: develop::spp::exact_chosen(),
            hdr_default_on: develop::HdrOutput::default_on(),
            highlight_merrill: develop::highlight_rebuild::enabled_merrill(),
            highlight_quattro: develop::highlight_rebuild::enabled_quattro(),
            highlight_classic: develop::highlight_rebuild::enabled_classic(),
        }
    }

    /// Set them in this process (the computing core's side of [`publish`]). A changed highlight switch drops the kept
    /// preparations, as the preference does in the app, so open photos are developed again.
    pub fn apply(self) {
        let before = Self::current();
        develop::quattro::enable_binning(self.binning);
        pools::set_gpu_allowed(self.gpu);
        develop::spp::set_exact(self.sigma_exact);
        develop::HdrOutput::set_default_on(self.hdr_default_on);
        develop::highlight_rebuild::set_enabled_merrill(self.highlight_merrill);
        develop::highlight_rebuild::set_enabled_quattro(self.highlight_quattro);
        develop::highlight_rebuild::set_enabled_classic(self.highlight_classic);
        let rebuilds = |s: &Self| (s.highlight_merrill, s.highlight_quattro, s.highlight_classic);
        if rebuilds(&before) != rebuilds(&self) {
            develop::quattro::forget_all();
            develop::merrill_source::forget_all();
        }
        crate::log(&format!("switches: {self:?}"));
    }
}

/// The app set or changed switches in its process: hand them to the computing core (browser; natively a no-op, the
/// core shares the process).
pub fn publish() {
    crate::link::current().switches(Switches::current());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the app sets at start reaches the core unchanged over the wire format.
    #[test]
    fn switches_cross_the_wire_unchanged() {
        let s = Switches { binning: true, gpu: false, sigma_exact: true, hdr_default_on: true, highlight_merrill: false, highlight_quattro: true, highlight_classic: false };
        let j = serde_json::to_string(&crate::wire::ToEngine::Switches(s)).unwrap();
        match serde_json::from_str::<crate::wire::ToEngine>(&j).unwrap() {
            crate::wire::ToEngine::Switches(t) => assert_eq!(t, s),
            _ => panic!("other message"),
        }
    }
}
