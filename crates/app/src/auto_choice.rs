//! Which automatic settings the "AUTO" button of the auto row applies (forum feedback 1.9.4): a click on "AUTO"
//! applies the chosen ones, a right-click chooses them (white balance, tone, curve, perspective; several at once).
//! Remembered in `settings.json` as `autoSelection` (list of `"whiteBalance"`, `"tone"`, `"curve"`, `"perspective"`);
//! default and unreadable values: all four, as ⇧-click on a button of the row.

use engine::auto::Auto;

/// Settings key.
const KEY: &str = "autoSelection";

/// Stored id of an automatic setting.
fn id(a: Auto) -> &'static str {
    match a {
        Auto::WhiteBalance => "whiteBalance",
        Auto::Tone => "tone",
        Auto::Curve => "curve",
        Auto::Perspective => "perspective",
    }
}

/// The choice as a set over [`Auto::ALL`] (true = applied).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choice(pub [bool; 4]);

impl Default for Choice {
    fn default() -> Self {
        Choice([true; 4])
    }
}

impl Choice {
    /// From the stored value: a list of ids; anything else (missing, broken): the default.
    pub fn from_value(v: &serde_json::Value) -> Choice {
        let Some(list) = v.as_array() else { return Choice::default() };
        let ids: Vec<&str> = list.iter().filter_map(|x| x.as_str()).collect();
        Choice(Auto::ALL.map(|a| ids.contains(&id(a))))
    }

    pub fn to_value(self) -> serde_json::Value {
        serde_json::json!(self.chosen().into_iter().map(id).collect::<Vec<_>>())
    }

    pub fn has(self, a: Auto) -> bool {
        Auto::ALL.iter().position(|x| *x == a).is_some_and(|i| self.0[i])
    }

    /// `a` in or out of the choice.
    pub fn toggled(mut self, a: Auto) -> Choice {
        if let Some(i) = Auto::ALL.iter().position(|x| *x == a) {
            self.0[i] = !self.0[i];
        }
        self
    }

    /// The chosen settings in the order of the row.
    pub fn chosen(self) -> Vec<Auto> {
        Auto::ALL.into_iter().filter(|a| self.has(*a)).collect()
    }
}

/// The choice of the user.
pub fn get() -> Choice {
    if cfg!(test) {
        return Choice::default();
    }
    Choice::from_value(&library::settings::value(KEY))
}

/// Remember the choice.
pub fn set(c: Choice) {
    if !cfg!(test) {
        library::settings::set(KEY, c.to_value());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn default_is_all_four_and_broken_values_fall_back() {
        assert_eq!(Choice::from_value(&serde_json::Value::Null).chosen(), Auto::ALL.to_vec());
        assert_eq!(Choice::from_value(&json!("tone")), Choice::default());
        // an empty list is a choice of its own (nothing applied), not the default
        assert!(Choice::from_value(&json!([])).chosen().is_empty());
    }

    #[test]
    fn round_trip_in_row_order_and_toggle() {
        let c = Choice::from_value(&json!(["perspective", "whiteBalance", "unknown"]));
        assert_eq!(c.chosen(), vec![Auto::WhiteBalance, Auto::Perspective], "row order, unknown ids ignored");
        assert_eq!(c.to_value(), json!(["whiteBalance", "perspective"]));
        assert_eq!(Choice::from_value(&c.to_value()), c);
        let c = c.toggled(Auto::Tone).toggled(Auto::WhiteBalance);
        assert_eq!(c.chosen(), vec![Auto::Tone, Auto::Perspective]);
        assert!(c.has(Auto::Tone) && !c.has(Auto::Curve));
    }
}
