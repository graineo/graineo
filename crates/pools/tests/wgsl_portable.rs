//! Every shader of the workspace keeps clear of a loop that Direct3D skips without an error (seen on a Radeon R9 M370X:
//! Merrill photos came out black): `for (var x = c - r; x <= c + r; …)` with unsigned numbers. The compiler reduces the
//! condition to `-r <= r`, which is false without a sign. Such loops count from 0 instead.

use std::path::{Path, PathBuf};

fn shaders(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            if !path.ends_with("target") {
                shaders(&path, found);
            }
        } else if path.extension().is_some_and(|e| e == "wgsl" || e == "rs") {
            found.push(path);
        }
    }
}

/// The variable a bound is counted from: the text before ` - ` or ` + `.
fn base<'a>(bound: &'a str, sign: &str) -> Option<&'a str> {
    let (base, rest) = bound.split_once(sign)?;
    (!base.is_empty() && base.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.') && !rest.is_empty()).then_some(base)
}

/// Is this line the head of a loop from `c - …` to `c + …`? Signed literals (`c - 1`) are fine.
fn skipped_by_direct3d(line: &str) -> bool {
    let Some(head) = line.trim_start().strip_prefix("for (var ") else { return false };
    let mut parts = head.split(';');
    let (Some(start), Some(condition)) = (parts.next(), parts.next()) else { return false };
    let Some((_, from)) = start.split_once(" = ") else { return false };
    let Some((_, to)) = condition.split_once("<= ").or_else(|| condition.split_once("< ")) else { return false };
    let signed = |bound: &str| bound.rsplit(' ').next().is_some_and(|last| last.parse::<i32>().is_ok());
    matches!((base(from, " - "), base(to.trim(), " + ")), (Some(a), Some(b)) if a == b) && !signed(from)
}

#[test]
fn no_shader_has_a_loop_direct3d_skips() {
    assert!(skipped_by_direct3d("    for (var yy = y - 1u; yy <= y + 1u; yy++) {"));
    assert!(skipped_by_direct3d("for (var x = id.x - r; x <= id.x + r; x++) {"));
    assert!(!skipped_by_direct3d("for (var yy = gy - 1; yy <= gy + 1; yy++) {"));
    assert!(!skipped_by_direct3d("for (var ky = 0u; ky <= 2u * r; ky++) {"));
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in ["crates", "third_party"] {
        shaders(&root.join(dir), &mut files);
    }
    assert!(files.len() > 100, "the shaders were not found");
    let mut wrong = Vec::new();
    for file in files.iter().filter(|f| !f.ends_with("wgsl_portable.rs")) {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        wrong.extend(text.lines().enumerate().filter(|(_, l)| skipped_by_direct3d(l)).map(|(i, l)| format!("{}:{}: {}", file.display(), i + 1, l.trim())));
    }
    assert!(wrong.is_empty(), "loops Direct3D skips; count from 0 instead:\n{}", wrong.join("\n"));
}
