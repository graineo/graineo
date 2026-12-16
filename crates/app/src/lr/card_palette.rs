//! Colours of the card windows (export, import; design "Gestaltung Export- und Import-Fenster"): the card on the
//! window ground, the choice tiles, the warm notice. Dark and Medium as design tokens, Light given (a card is lighter
//! than the window there, which the derived ladder would turn around). Text on them: `contrast_tests`.

use super::*;

/// Ground of a group card: one step lighter than the window ([`WINDOW`]) in the dark themes, lighter in Light too.
#[allow(non_snake_case)]
pub fn CARD_FILL() -> Color32 {
    design_token(0x2d2e32, 0x5a5b5f, Some(0xcbcccd))
}

/// Frame of a group card and of the path and name wells inside it.
#[allow(non_snake_case)]
pub fn CARD_FRAME() -> Color32 {
    design_token(0x3a3b40, 0x6d6e73, Some(0xa4a5a8))
}

/// Ground of a choice tile and of the wells of a card (path, file name): set into the card.
#[allow(non_snake_case)]
pub fn TILE_FILL() -> Color32 {
    design_token(0x1f2023, 0x4a4b4f, Some(0xbbbcbe))
}

/// Ground of the chosen tile.
#[allow(non_snake_case)]
pub fn TILE_ON_FILL() -> Color32 {
    design_token(0x414247, 0x666769, Some(0xe4e4e2))
}

/// Frame of the chosen tile (non-text, ≥ 3:1 on the card).
#[allow(non_snake_case)]
pub fn TILE_ON_FRAME() -> Color32 {
    design_token(0x8a8b90, 0xb6b7bb, Some(0x55565a))
}

/// Warm ground of a notice bar (something to know before starting, not an error).
#[allow(non_snake_case)]
pub fn NOTICE_FILL() -> Color32 {
    design_token(0x3a2f16, 0x6a5420, Some(0xead9a8))
}

/// Frame of a notice bar and of a card the notice is about.
#[allow(non_snake_case)]
pub fn NOTICE_FRAME() -> Color32 {
    design_token(0xa98330, 0xe8c46a, Some(0x7a5a10))
}

/// Ground of the template list beside the cards.
#[allow(non_snake_case)]
pub fn SIDE_FILL() -> Color32 {
    design_token(0x212225, 0x4e4f53, Some(0xaeafb1))
}
