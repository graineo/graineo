//! Rating, flag and colour label of a photo as plain data (stored by the library or in the XMP sidecar, handed to
//! the export with each photo).

use serde::{Deserialize, Serialize};

/// Flag: P = picked, X = rejected.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Flag {
    #[default]
    None,
    Pick,
    Reject,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    /// 0 … 5 stars
    #[serde(default)]
    pub rating: u8,
    #[serde(default)]
    pub flag: Flag,
    /// Color label as in the library: 0 none, 1 red, 2 yellow, 3 green, 4 blue, 5 purple
    #[serde(default, skip_serializing_if = "is_zero")]
    pub label: u8,
}

fn is_zero(v: &u8) -> bool {
    *v == 0
}

impl Flag {
    /// As in the library: 1 picked, 0 none, −1 rejected.
    pub fn as_i8(self) -> i8 {
        match self {
            Flag::Pick => 1,
            Flag::Reject => -1,
            Flag::None => 0,
        }
    }
    pub fn from_i8(v: i8) -> Flag {
        match v {
            1 => Flag::Pick,
            -1 => Flag::Reject,
            _ => Flag::None,
        }
    }
}
