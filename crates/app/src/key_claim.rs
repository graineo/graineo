//! Who owns the delete keys (⌫ / Del) of a frame: a list or card with its own meaning for them, or the photo.
//!
//! The central photo delete (`workspace_shortcuts`, "delete_selected") runs before the cards are drawn, so a card
//! cannot consume the key in time. Instead it claims the delete keys every frame it has the keyboard; the photo
//! delete stays away while a claim is fresh (this or the last frame). One place, no special case per card.

fn id() -> egui::Id {
    egui::Id::new("key-claim-delete")
}

/// A card or list that has the keyboard and gives ⌫ / Del its own meaning calls this in every frame it is drawn.
pub fn claim_delete(ctx: &egui::Context) {
    let frame = ctx.cumulative_frame_nr();
    ctx.data_mut(|d| d.insert_temp(id(), frame));
}

/// Has a card claimed the delete keys (this or the previous frame)? Then they do not delete the photo.
pub fn delete_claimed(ctx: &egui::Context) -> bool {
    let now = ctx.cumulative_frame_nr();
    ctx.data(|d| d.get_temp::<u64>(id())).is_some_and(|f| f + 1 >= now)
}

#[cfg(test)]
mod tests {
    #[test]
    fn claim_expires() {
        let ctx = egui::Context::default();
        assert!(!super::delete_claimed(&ctx));
        super::claim_delete(&ctx);
        assert!(super::delete_claimed(&ctx));
        let _ = ctx.run_ui(Default::default(), |_| {});
        let _ = ctx.run_ui(Default::default(), |_| {});
        let _ = ctx.run_ui(Default::default(), |_| {});
        assert!(!super::delete_claimed(&ctx));
    }
}
