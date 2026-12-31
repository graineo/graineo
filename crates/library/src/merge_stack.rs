//! The stack of a merged photo in the grid follows its frames: a photo that becomes a frame joins the stack, one that
//! stops being a frame leaves it again. Only what came in this way goes out again ([`FRAME`]), and what the user stacked
//! or took apart is never touched: a photo in a stack of the user, one that was taken out of this stack, one the user
//! has put into place since.

use rusqlite::{params, Connection, OptionalExtension};

use crate::series::{make_user, remove_broken, renumber, stack_of};

type R<T> = Result<T, String>;
fn e(x: rusqlite::Error) -> String {
    x.to_string()
}

/// `stack_image.pinned` of a photo that is in the stack because it became a frame. Every way the user puts photos into a
/// stack or in order writes another value; versions before 1.13 read any value as "in this stack".
const FRAME: i64 = 3;

fn image_of(conn: &Connection, file: i64) -> R<Option<i64>> {
    conn.query_row("SELECT id FROM image WHERE file = ?1 AND copy IS NULL", [file], |r| r.get(0)).optional().map_err(e)
}

/// Is the photo free to join: in no stack, or in a series the grouping found and the user never touched?
fn free(conn: &Connection, image: i64) -> R<bool> {
    conn.query_row(
        "SELECT NOT EXISTS (SELECT 1 FROM stack_image i JOIN stack s ON s.id = i.stack WHERE i.image = ?1 AND (s.origin <> 'auto' OR s.reviewed IS NOT NULL OR s.cover_by = 'user' OR i.pinned <> 0))",
        [image],
        |r| r.get(0),
    )
    .map_err(e)
}

/// Did the user take the photo apart from one of this stack?
fn parted(conn: &Connection, image: i64, stack: i64) -> R<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM stack_never n JOIN stack_image i ON i.stack = ?2 AND ((n.a = ?1 AND n.b = i.image) OR (n.b = ?1 AND n.a = i.image)))",
        params![image, stack],
        |r| r.get(0),
    )
    .map_err(e)
}

/// Is `file` a frame of another merged photo of this stack?
fn frame_of_another(conn: &Connection, file: i64, merged: i64, stack: i64) -> R<bool> {
    let mut st = conn.prepare_cached("SELECT m.file FROM merge m JOIN image b ON b.file = m.file JOIN stack_image i ON i.image = b.id WHERE i.stack = ?1 AND m.file <> ?2").map_err(e)?;
    let others: Vec<i64> = st.query_map(params![stack, merged], |r| r.get(0)).map_err(e)?.collect::<Result<_, _>>().map_err(e)?;
    Ok(others.iter().any(|m| crate::merge::recipe(conn, *m).is_some_and(|r| r.sources.iter().any(|s| s.file == file))))
}

/// The frames of the merged photo `merged` (file) change from `old` to `new` (files): its stack follows. A merged photo in
/// no stack, or in one without any of its frames, has none to follow. Returns whether a stack changed. Inside a
/// transaction the caller holds.
pub fn follow_in(tx: &Connection, merged: i64, old: &[i64], new: &[i64]) -> R<bool> {
    let Some(own) = image_of(tx, merged)? else { return Ok(false) };
    let Some(stack) = stack_of(tx, own)? else { return Ok(false) };
    let mut with_frames = false;
    for f in old {
        with_frames |= image_of(tx, *f)?.map(|i| stack_of(tx, i)).transpose()?.flatten() == Some(stack);
    }
    if !with_frames {
        return Ok(false);
    }
    let mut changed = false;
    for f in new.iter().filter(|f| !old.contains(f)) {
        let Some(image) = image_of(tx, *f)? else { continue };
        let was = stack_of(tx, image)?;
        if was == Some(stack) || !free(tx, image)? || parted(tx, image, stack)? {
            continue;
        }
        tx.execute("DELETE FROM stack_image WHERE image = ?1", [image]).map_err(e)?;
        if let Some(was) = was {
            renumber(tx, was)?;
        }
        tx.execute("INSERT INTO stack_image(image, stack, position, pinned) SELECT ?1, ?2, coalesce(max(position), 0) + 1, ?3 FROM stack_image WHERE stack = ?2", params![image, stack, FRAME]).map_err(e)?;
        changed = true;
    }
    if changed {
        make_user(tx, stack)?;
    }
    let mut free_again = Vec::new();
    for f in old.iter().filter(|f| !new.contains(f)) {
        let Some(image) = image_of(tx, *f)? else { continue };
        if frame_of_another(tx, *f, merged, stack)? {
            continue;
        }
        if tx.execute("DELETE FROM stack_image WHERE image = ?1 AND stack = ?2 AND pinned = ?3", params![image, stack, FRAME]).map_err(e)? > 0 {
            tx.execute("UPDATE stack SET cover = NULL, cover_by = NULL WHERE id = ?1 AND cover = ?2", params![stack, image]).map_err(e)?;
            free_again.push(image);
        }
    }
    if !free_again.is_empty() {
        renumber(tx, stack)?;
        // (a series it was taken from is found again)
        crate::series::invalidate_days_of(tx, &free_again)?;
        changed = true;
    }
    if changed {
        remove_broken(tx)?;
    }
    Ok(changed)
}

#[cfg(test)]
#[path = "merge_stack_tests.rs"]
mod tests;
