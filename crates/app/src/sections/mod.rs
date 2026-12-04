//! The section system of the trays (1.8.0 rebuild): the register of all sections
//! ([`registry`]), the model with its commands and invariants ([`model`]), reading and writing it with all migrations
//! ([`store`]) and its one owner at run time ([`runtime`]). `section_dock` (trays, floating fields) and `panel_zones`
//! (zones of the side panels) draw; their model is the one here, and so is the drag of a section: one state machine
//! ([`drag`], pure) run once per frame ([`interact`]) on what was drawn in the last pass ([`geometry`], measured per
//! pass, never kept as state). Every section is drawn through the one API ([`api`], [`Section`]); its header is made of
//! the components in [`head`], its card in [`card`]; it is set in its tray, a zone or a floating field by
//! one of the hosts in [`host`]. What is drawn around a section (column, sticky headers, tray, the sections it lies in)
//! is the one context stack ([`context`]); the test hooks are read in [`test_hooks`].
//!
//! The model changes only through commands (`runtime::apply`, `model::Command`); geometry lives one pass; nothing
//! else keeps state about a section.

pub mod api;
pub mod card;
pub mod context;
pub mod dispatch;
pub mod drag;
pub mod geometry;
pub mod head;
pub mod host;
pub mod interact;
pub mod model;
pub mod registry;
pub mod runtime;
pub mod store;
pub mod test_hooks;

pub use api::Section;
