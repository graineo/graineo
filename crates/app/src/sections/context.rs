//! The context stack of the section system (1.8.0 rebuild): what is
//! being drawn around the code running now, the one implicit hand-over of the sections. The containers push a level
//! while their content is drawn – a column of cards ([`super::card::column`]), a collection of sticky headers
//! ([`crate::sticky::scope`], or a host where nothing sticks, [`crate::sticky::without`]), a tray
//! (`section_dock::scope`) – and every section ([`super::Section::show`]) pushes one for itself: where it was placed
//! ([`Surface`]) and whether its body is being drawn.
//!
//! The containers ask how deep inside sections the code runs, each counted from its own innermost level:
//!
//! - a column of cards: a section is one of its cards only directly in it, not inside another section
//!   ([`in_column`]);
//! - sticky headers: a header sticks only outside every section's body ([`sticks`]);
//! - a tray: a section is placed into its slot only directly in it, not inside a section placed there
//!   ([`in_tray`], [`placed_in_tray`]).
//!
//! [`current`] tells a section's code where the innermost section lies. Per UI thread (egui draws on one thread; each
//! test thread has its own).

use std::cell::RefCell;

/// Where a section is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    /// not placed by a tray: outside the trays, a tool's own group, inside another section's body
    Plain,
    /// in its slot of its tray
    Tray,
    /// in a further zone of a side panel
    Zone,
    /// as a floating field
    Field,
}

/// One level of the stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    /// a column of cards
    Column,
    /// a collection of sticky headers; `sticks: false` – a host whose headers stick nowhere (a zone)
    Sticky { sticks: bool },
    /// a tray placing its sections
    Tray,
    /// a section: where it was placed and whether its body is being drawn
    Section { surface: Surface, body: bool },
}

thread_local!(static STACK: RefCell<Vec<Level>> = const { RefCell::new(Vec::new()) });

fn with<R>(f: impl FnOnce(&mut Vec<Level>) -> R) -> R {
    STACK.with(|s| f(&mut s.borrow_mut()))
}

fn within<R>(level: Level, add: impl FnOnce() -> R) -> R {
    with(|s| s.push(level));
    let r = add();
    with(|s| {
        let top = s.pop();
        debug_assert_eq!(top.map(|t| std::mem::discriminant(&t)), Some(std::mem::discriminant(&level)), "section context out of balance");
    });
    r
}

/// Draw `add` as the content of a column of cards.
pub fn column<R>(add: impl FnOnce() -> R) -> R {
    within(Level::Column, add)
}

/// Draw `add` collecting sticky headers (`sticks`), or as a host whose headers stick nowhere.
pub fn sticky<R>(sticks: bool, add: impl FnOnce() -> R) -> R {
    within(Level::Sticky { sticks }, add)
}

/// Draw `add` as a tray placing its sections.
pub fn tray<R>(add: impl FnOnce() -> R) -> R {
    within(Level::Tray, add)
}

/// Draw `add` as a section (not placed yet: [`place`]).
pub fn within_section<R>(add: impl FnOnce() -> R) -> R {
    within(Level::Section { surface: Surface::Plain, body: false }, add)
}

/// The innermost section was placed on `surface` (by its tray).
pub fn place(surface: Surface) {
    with(|s| {
        if let Some(Level::Section { surface: at, .. }) = s.iter_mut().rev().find(|l| matches!(l, Level::Section { .. })) {
            *at = surface;
        }
    });
}

/// Draw `add` as the body of the innermost section.
pub fn body<R>(add: impl FnOnce() -> R) -> R {
    let set = |on: bool| {
        with(|s| {
            if let Some(Level::Section { body, .. }) = s.iter_mut().rev().find(|l| matches!(l, Level::Section { .. })) {
                *body = on;
            }
        })
    };
    set(true);
    let r = add();
    set(false);
    r
}

/// How many levels above the innermost one matching `container` match `counts` (`None`: no such container).
fn above(container: impl Fn(&Level) -> bool, counts: impl Fn(&Level) -> bool) -> Option<usize> {
    with(|s| {
        let at = s.iter().rposition(container)?;
        Some(s[at + 1..].iter().filter(|l| counts(l)).count())
    })
}

/// Is a column of cards being drawn and the next section one of its cards (not inside another section)?
pub fn in_column() -> bool {
    above(|l| *l == Level::Column, |l| matches!(l, Level::Section { .. })) == Some(0)
}

/// Does a header registered now stick (inside a collection of sticky headers, outside every section's body there)?
pub fn sticks() -> bool {
    with(|s| {
        let Some(at) = s.iter().rposition(|l| matches!(l, Level::Sticky { .. })) else { return false };
        s[at] == Level::Sticky { sticks: true } && !s[at + 1..].iter().any(|l| matches!(l, Level::Section { body: true, .. }))
    })
}

/// Is a tray being drawn and a section begun now placed by it (not inside a section placed there)?
pub fn in_tray() -> bool {
    placed_in_tray() == Some(0)
}

/// How many sections placed by the innermost tray enclose the code running now (`None`: no tray).
pub fn placed_in_tray() -> Option<usize> {
    above(|l| *l == Level::Tray, |l| matches!(l, Level::Section { surface: Surface::Tray | Surface::Zone | Surface::Field, .. }))
}

/// Where the innermost section being drawn lies and whether its body is being drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Current {
    pub surface: Surface,
    pub in_body: bool,
}

/// The innermost section being drawn (`None`: no section).
pub fn current() -> Option<Current> {
    with(|s| {
        s.iter().rev().find_map(|l| match *l {
            Level::Section { surface, body } => Some(Current { surface, in_body: body }),
            _ => None,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every container counted from its own innermost level, through every nesting a tray draws (table).
    #[test]
    fn each_container_counts_from_its_own_level() {
        // nothing around: no column, nothing sticks, no tray
        assert!(!in_column() && !sticks() && !in_tray() && current().is_none());
        sticky(true, || {
            column(|| {
                tray(|| {
                    assert!(in_column() && sticks() && in_tray());
                    within_section(|| {
                        // the section's own level, not placed yet: its tray places it, its header sticks, it is no card
                        // of the column any more (the column asks before)
                        assert_eq!((in_tray(), sticks(), in_column()), (true, true, false));
                        place(Surface::Tray);
                        assert_eq!(placed_in_tray(), Some(1));
                        assert_eq!(current(), Some(Current { surface: Surface::Tray, in_body: false }));
                        body(|| {
                            assert_eq!(current(), Some(Current { surface: Surface::Tray, in_body: true }));
                            // inside the body: nothing sticks, nothing is placed by the tray
                            assert!(!sticks() && !in_tray());
                            within_section(|| {
                                assert_eq!(current(), Some(Current { surface: Surface::Plain, in_body: false }));
                                assert!(!sticks() && !in_tray() && !in_column());
                            });
                            // a column and a scroll area of their own inside the body count from their own level
                            sticky(true, || {
                                column(|| {
                                    tray(|| assert!(in_column() && sticks() && in_tray()));
                                })
                            });
                        });
                        assert!(sticks(), "the header of the next section sticks again");
                    });
                    // a tool's own group (not placed by the tray): sections in its body are still placed
                    within_section(|| {
                        body(|| assert!(in_tray() && !sticks()));
                    });
                    assert!(in_column() && in_tray() && current().is_none());
                })
            })
        });
        // a zone: nothing sticks in it, whatever is inside
        sticky(true, || sticky(false, || assert!(!sticks())));
        assert!(!in_column() && !sticks() && !in_tray());
    }
}
