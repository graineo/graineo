//! The keyword column of the library filters as a tree ([`super::facet_tree`]; fold state: setting `keywordTreeOpen`,
//! list of keyword ids): the tooltip of a parent adds how many photos carry the term itself, the context menu of a row
//! manages the keyword.

use eframe::egui;

use super::facet_tree::{ArrowTips, OpenSet, TreeRow};
use crate::lr;

static OPEN: OpenSet<i64> = OpenSet::new("keywordTreeOpen");

impl super::Facets {
    /// The keyword column: search field and the foldable tree. Returns: selection changed.
    pub(super) fn keyword_list(&mut self, ui: &mut egui::Ui, w: f32) -> bool {
        let k = super::KEYWORD_COL;
        // test aid (screenshots): GRAINEO_KEYWORD_SEARCH fills the column search once
        static TEST_SEARCH: std::sync::Once = std::sync::Once::new();
        TEST_SEARCH.call_once(|| {
            if let Ok(t) = std::env::var("GRAINEO_KEYWORD_SEARCH") {
                self.search[k] = t;
            }
        });
        let tip_of = |f: &Self, r: &TreeRow| -> String {
            if r.value == super::NO_VALUE {
                return String::new();
            }
            let mut parts: Vec<String> = Vec::new();
            // a name in several branches: which one this is
            if f.kw_ambiguous.contains(&r.value) && r.depth > 0 {
                parts.push(f.kw_path(r.value));
            }
            if r.has_children {
                let direct = f.kw_direct.get(r.value as usize).copied().unwrap_or(0);
                parts.push(crate::trf!("{a} mit Unterbegriffen · {b} direkt vergeben", a = crate::library_ui::thousands(r.count), b = crate::library_ui::thousands(direct)));
            }
            parts.join("\n")
        };
        // rename, move, delete in the context menu of a row
        let kw_ids = self.kw_ids.clone();
        let mut request = None;
        let mut menu = |resp: &egui::Response, value: u32| {
            let Some(&(id, has_parent)) = kw_ids.get(value as usize) else { return };
            resp.context_menu(|ui| {
                let arrange_key = crate::shortcuts::display("arrange_keywords");
                for (action, text, key, on) in [
                    (super::KeywordAction::Rename, "Umbenennen …", String::new(), true),
                    (super::KeywordAction::NewChild, "Neuer Unterbegriff …", String::new(), true),
                    (super::KeywordAction::Move, "Verschieben nach …", String::new(), true),
                    (super::KeywordAction::ToTop, "Auf oberste Ebene", String::new(), has_parent),
                    (super::KeywordAction::Arrange, "Stichwörter ordnen …", arrange_key, true),
                    (super::KeywordAction::Delete, "Stichwort löschen …", String::new(), true),
                ] {
                    if matches!(action, super::KeywordAction::Delete | super::KeywordAction::Arrange) {
                        ui.separator();
                    }
                    if lr::menu_item(ui, crate::tr(text), &key, on) {
                        request = Some((id, action));
                    }
                }
            });
        };
        let id_of = |v: u32| kw_ids.get(v as usize).map(|x| x.0);
        let tips = ArrowTips { open: crate::tr("Aufklappen (⌥-Klick: mit allen Unterbegriffen)"), close: crate::tr("Zuklappen (⌥-Klick: mit allen Unterbegriffen)") };
        let (selected, fold) = self.tree_column(ui, k, w, &|v| id_of(v).is_some_and(|id| OPEN.is_open(&id)), &tip_of, tips, Some(&mut menu));
        if request.is_some() {
            self.keyword_request = request;
        }
        let ids: Vec<i64> = fold.into_iter().filter_map(id_of).collect();
        if let Some(first) = ids.first() {
            OPEN.set(&ids, !OPEN.is_open(first));
        }
        selected
    }
}
