//! Photos added later to a finished focus stack (chosen in `merge_add.rs`). Recipe, frames left
//! out and the stack in the grid change together, one ⌘Z takes all of it back; the result is computed beside the work.

use super::library_hdr::check_recipe;
use super::*;
use crate::hdr_ui::SourceRow;
use crate::merge_kind::Kind;

/// `settings` for the frames `to` instead of `from`: the ones left out and the ranges of the corrections are counted by
/// their place. A correction whose frames are all gone goes with them.
pub(crate) fn moved(settings: &focus::Settings, from: &[i64], to: &[i64]) -> focus::Settings {
    let place = |i: &usize| from.get(*i).and_then(|f| to.iter().position(|t| t == f));
    let range = |c: &focus::Correction| {
        let kept = || (c.from..=c.to).filter_map(|i| place(&i));
        Some(focus::Correction { from: kept().min()?, to: kept().max()?, ..c.clone() })
    };
    focus::Settings {
        left_out: settings.left_out.as_ref().map(|out| out.iter().filter_map(place).collect()),
        corrections: settings.corrections.iter().filter_map(range).collect(),
        ..settings.clone()
    }
}

/// What a photo added later changed, for ⌘Z.
pub(super) struct Before {
    sources: Vec<i64>,
    /// the stack in the grid (`None`: it stayed as it is)
    stack: Option<library::series::Change>,
}

/// Recipe of a focus stack: its photos and settings.
fn recipe(db: &Db, file: i64) -> Result<(Vec<i64>, focus::Settings), String> {
    check_recipe(db, file)?;
    let r = library::merge::recipe(&db.conn, file).ok_or_else(|| crate::tr("Rezept fehlt").to_string())?;
    let settings = serde_json::from_str(&r.settings).map_err(|e| e.to_string())?;
    Ok((r.sources.iter().map(|s| s.file).collect(), settings))
}

/// Give the focus stack these photos; what is left out now stays left out.
fn store(db: &Db, file: i64, sources: &[i64]) -> Result<focus::Settings, String> {
    let (old, settings) = recipe(db, file)?;
    let settings = moved(&settings, &old, sources);
    library::merge::set_sources(db, file, sources, &serde_json::to_string(&settings).map_err(|e| e.to_string())?)?;
    Ok(settings)
}

/// Library side of the addition, in one transaction. `images`: the photos that come in, for the stack in the grid.
fn add(db: &Db, file: i64, image: i64, sources: &[i64], images: &[i64]) -> Result<(focus::Settings, Before), String> {
    let tx = db.begin_write()?;
    let (old, _) = recipe(db, file)?;
    let settings = store(db, file, sources)?;
    let holding = library::series::stack_of(&tx, image)?.and_then(|id| library::series::get(&tx, id).ok().flatten());
    let stack = match holding {
        Some(s) if images.iter().any(|i| !s.images.contains(i)) => {
            let all: Vec<i64> = s.images.iter().chain(images).copied().collect();
            let (change, id) = library::series::create_in(&tx, &all, image)?;
            library::series::set_collapsed(db, id, s.collapsed)?;
            Some(change)
        }
        _ => None,
    };
    tx.commit().map_err(|e| e.to_string())?;
    Ok((settings, Before { sources: old, stack }))
}

impl LibraryView {
    /// Add these photos to the focus stack `stack` (image).
    pub(crate) fn add_to_stack(&mut self, stack: i64, chosen: Vec<SourceRow>) {
        let Some((file, name)) = self.index.get(&stack).map(|&i| &self.rows[i]).map(|z| (z.file, library::merge::shown_name(&z.name, z.status as i64))) else { return };
        self.in_background(
            move |db| recipe(db, file),
            move |b, actions, r| {
                let have = match r {
                    Ok((have, _)) => have,
                    Err(e) => return actions.push(Action::Status(Kind::Focus.not_changed(&e))),
                };
                let new: Vec<_> = chosen.into_iter().filter(|c| !have.contains(&c.file)).collect();
                if new.is_empty() {
                    return actions.push(Action::Status(crate::tr("Schon im Fokus-Stapel").to_string()));
                }
                let images: Vec<i64> = new.iter().map(|r| r.image).collect();
                let mut rows = b.hdr_rows_of_files(&have);
                if rows.len() < have.len() {
                    return actions.push(Action::Status(Kind::Focus.not_changed(crate::tr("Quellfotos fehlen"))));
                }
                rows.extend(new);
                crate::hdr_ui::in_order(&mut rows);
                if let Some(why) = crate::hdr_ui::refusal_of(Kind::Focus, &rows) {
                    return crate::hdr_ui::ask_question(crate::hdr_ui::Question::Refused(Kind::Focus, why));
                }
                let sources: Vec<i64> = rows.iter().map(|r| r.file).collect();
                let ticket = crate::hdr_ui::ticket();
                crate::hdr_live::asked(file);
                b.in_background(
                    move |db| add(db, file, stack, &sources, &images),
                    move |b, actions, r| match r {
                        Ok((settings, before)) => {
                            let label = crate::tr("Zum Fokus-Stapel hinzufügen").to_string();
                            b.manage.push(library_manage::Undo::MergeSources { label, file, name: name.clone(), before });
                            b.focus_sources_changed(file, settings, name, ticket);
                        }
                        Err(e) => {
                            crate::hdr_paint::change_arrived();
                            actions.push(Action::Status(Kind::Focus.not_changed(&e)))
                        }
                    },
                );
            },
        );
    }

    fn focus_sources_changed(&mut self, file: i64, settings: focus::Settings, name: String, ticket: u64) {
        super::library_hdr::compute_focus(file, settings, name, ticket);
        self.read_merges();
        crate::series_job::changed();
        self.reload();
    }

    /// ⌘Z of [`Self::add_to_stack`]; frames left out since then stay so.
    pub(super) fn undo_merge_sources(&mut self, label: String, file: i64, name: String, before: Before, at: u64) {
        let ticket = crate::hdr_ui::ticket();
        crate::hdr_live::asked(file);
        let (sources, stack) = (before.sources.clone(), before.stack.clone());
        self.in_background(
            move |db| {
                let tx = db.begin_write()?;
                let settings = store(db, file, &sources)?;
                if let Some(c) = &stack {
                    library::series::restore_in(&tx, c)?;
                }
                tx.commit().map_err(|e| e.to_string())?;
                Ok(settings)
            },
            move |b, actions, r| match r {
                Ok(settings) => {
                    b.focus_sources_changed(file, settings, name, ticket);
                    actions.push(Action::Status(crate::trf!("Rückgängig: {a}", a = label)));
                }
                Err(e) => {
                    crate::hdr_paint::change_arrived();
                    b.manage.put_back(library_manage::Undo::MergeSources { label, file, name, before }, at);
                    actions.push(Action::Status(Kind::Focus.not_changed(&e)));
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_left_out_stay_the_same_photos() {
        let s = |out: Option<Vec<usize>>| focus::Settings { left_out: out, ..Default::default() };
        // photos 1 and 6 come in before and between
        assert_eq!(moved(&s(Some(vec![0, 2])), &[2, 4, 8], &[1, 2, 4, 6, 8]), s(Some(vec![1, 4])));
        assert_eq!(moved(&s(Some(vec![1, 3, 4])), &[1, 2, 4, 6, 8], &[2, 4, 8]), s(Some(vec![0, 2])), "one that goes is not left out");
        assert_eq!(moved(&s(None), &[1, 2], &[1, 2, 3]), s(None), "the automatic choice stays automatic");
    }

    #[test]
    fn corrections_keep_their_photos() {
        let c = |from, to| focus::Correction { from, to, mask: masks::Mask::Brush { points: vec![[0.5, 0.5]], radius: 0.1, hardness: 0.5, flow: 1.0, density: 1.0, auto: None }, off: false, within: None };
        let s = |corrections| focus::Settings { corrections, far_first: Some(true), ..Default::default() };
        assert_eq!(moved(&s(vec![c(0, 1), c(2, 2)]), &[2, 4, 8], &[1, 2, 4, 6, 8]), s(vec![c(1, 2), c(4, 4)]));
        assert_eq!(moved(&s(vec![c(0, 2), c(3, 3)]), &[1, 2, 4, 6], &[2, 4]), s(vec![c(0, 1)]), "its only photo went: so does the correction");
    }
}
