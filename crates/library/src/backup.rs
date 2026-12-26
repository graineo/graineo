//! Backup and rebuild of the library. Since 08.11.2026 the library is the main store (develop settings, ratings,
//! keywords, Lightroom data – sidecars next to the photos only if switched on): the daily backup protects it, and
//! optionally a second copy goes to another target (e.g. the NAS, [`second_target`]). A rebuild takes what the
//! folders and existing sidecars hold; without sidecars the edits are only in the library and its backups.
//!
//! - Backup: one snapshot per day via `VACUUM INTO` (consistent even while in use), without the regenerable search
//!   index, checked (`quick_check`), then packed with zstd (`library-YYYY-MM-DD.sqlite.zst`, since 0.107.0) and the
//!   packed file decoded once more and compared (SHA-256) before it counts. Target freely selectable (e.g. NAS).
//!   Older unpacked backups (`library-YYYY-MM-DD.sqlite`) stay readable and are only removed by the normal rule.
//! - Kept ([`prune`]): the [`KEEP`] newest backups plus exactly one monthly backup ([`monthly_backup`]); a backup
//!   holding at least twice as many photos as the newest is never removed.
//! - The root folder list additionally as a readable file `roots.json` in Application Support (for
//!   rebuilding without a database).
//! - Rebuild into a new file: root folders from `roots.json`, Lightroom catalog (read-only),
//!   sync (sidecars), shooting data, search index.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::db::Db;

/// Daily backups kept (the newest ones).
pub const KEEP: usize = 3;
/// Monthly backups kept in addition (see [`monthly_backup`]).
pub const MONTHLY: usize = 1;
/// zstd level of the packed backups. Measured (one core, 14.11.2026): text and numbers of the library pack to about a
/// sixth, the float vectors (faces, search) hardly at all; level 9 is 2–15 % smaller than level 3 at ~1 s per 80 MB,
/// higher levels gain under 1 % and take three to eight times longer.
const LEVEL: i32 = 9;
/// File ending of packed backups.
const PACKED: &str = ".sqlite.zst";
/// zstd skippable frame (ignored by every zstd decoder) at the start of a packed backup: a small JSON with the photo
/// count and schema, so cleaning up and the list need not unpack 800 MB to know what a backup holds.
const HEADER_MAGIC: u32 = 0x184D_2A50;

/// Default target: `backups/` next to the database.
pub fn default_target(db: &Db) -> PathBuf {
    db.path.parent().unwrap_or(Path::new(".")).join("backups")
}

/// Second target for the daily backup (e.g. the NAS; `info.backup_dir2`): the library holds all edits since 08.11.2026,
/// a copy elsewhere protects them. `None`: not chosen.
pub fn second_target(db: &Db) -> Option<PathBuf> {
    db.info("backup_dir2").filter(|d| !d.trim().is_empty()).map(PathBuf::from)
}

/// Prefix of the side files of a backup in progress (next to the library and in the backup folders).
const TEMP_PREFIX: &str = ".library-backup-";

/// What became of the copy into the second target.
#[derive(Clone, Debug, PartialEq)]
pub enum SecondCopy {
    /// no second target chosen (or it is the first one)
    NotChosen,
    /// copied and checked (SHA-256 of the copy read back from the target)
    Copied(PathBuf),
    /// the target is not reachable (drive not mounted, NAS away): noted, caught up later ([`catch_up_second`])
    Unreachable(PathBuf),
}

/// `info` key: name of the newest backup the second target is missing (it was not reachable).
const SECOND_MISSED: &str = "backup2_missed";
/// `info` key: time (seconds) of the last checked copy into the second target.
pub const SECOND_LAST: &str = "backup2_last";

/// Is `dir` reachable as a second target? A folder below an unmounted drive (`/Volumes/NAS` left behind as an empty
/// folder of the system disk) does not count: the copy would land on the local disk.
fn reachable(dir: &Path) -> bool {
    dir.is_dir() && crate::relink::volume_present(dir)
}

/// Copy a backup into the second target (if chosen and reachable), check the copy (SHA-256 read back from the target)
/// and clean up there by the same rule ([`prune`]). Not reachable: noted in the library ([`SECOND_MISSED`]) and caught
/// up by [`catch_up_second`]; the first time a notice for the user ([`take_second_notice`]).
fn copy_to_second(db: &Db, backup: &Path) -> Result<SecondCopy, String> {
    let Some(dir) = second_target(db) else { return Ok(SecondCopy::NotChosen) };
    if dir == backup.parent().unwrap_or(Path::new("")) {
        return Ok(SecondCopy::NotChosen);
    }
    let name = backup.file_name().ok_or("kein Dateiname")?.to_string_lossy().into_owned();
    if !reachable(&dir) {
        let first = db.info(SECOND_MISSED).is_none();
        db.set_info(SECOND_MISSED, &name).map_err(|e| e.to_string())?;
        if first {
            raise_second_notice(&dir);
        }
        return Ok(SecondCopy::Unreachable(dir));
    }
    // the name carries this computer's tag: other computers backing up into the same folder keep theirs
    let tag = computer_tag();
    let target = dir.join(name.replacen("library-", &format!("library-{tag}-"), 1));
    remove_stale_temp_files(&dir);
    // the copy goes to a side file `.library-backup-<process>.tmp.<…>.copying` and is renamed once checked
    let anchor = dir.join(format!("{}{}.tmp", &TEMP_PREFIX[1..], std::process::id()));
    let r = (|| -> Result<(), String> {
        let want = crate::card_import::sha256_uncached(backup)?;
        let (part, got) = crate::files::side_copy_with_sum(backup, &anchor, &mut |_| {}).map_err(|e| format!("{}: {e}", dir.display()))?;
        let checked = (|| {
            if got != want {
                return Err(format!("{}: changed while copying", backup.display()));
            }
            let back = crate::card_import::sha256_uncached(&part)?;
            if back != want {
                return Err(format!("{}: copy differs from the backup", target.display()));
            }
            std::fs::rename(&part, &target).map_err(|e| format!("{}: {e}", target.display()))
        })();
        if checked.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        checked
    })();
    r?;
    crate::files::sync_dir_best_effort(&dir);
    let _ = db.conn.execute("DELETE FROM info WHERE name = ?1", [SECOND_MISSED]);
    db.set_info(SECOND_LAST, &crate::now().to_string()).map_err(|e| e.to_string())?;
    drop_superseded(&target);
    prune_own(&dir, Some(&tag));
    Ok(SecondCopy::Copied(target))
}

/// Notice for the user, once per time the second target went missing: (time raised, text).
static SECOND_NOTICE: std::sync::Mutex<Option<(sysdirs::clock::Instant, String)>> = std::sync::Mutex::new(None);

fn raise_second_notice(dir: &Path) {
    eprintln!("second backup target not reachable: {}", dir.display());
    *SECOND_NOTICE.lock().unwrap_or_else(|e| e.into_inner()) = Some((sysdirs::clock::Instant::now(), dir.display().to_string()));
}

/// The second target that went missing, while the notice is fresh (`within`); the notice is raised once per time the
/// target goes missing ([`copy_to_second`]).
pub fn second_notice(within: std::time::Duration) -> Option<String> {
    SECOND_NOTICE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().filter(|(t, _)| t.elapsed() < within).map(|(_, d)| d.clone())
}

/// Time (seconds) of the last try of [`catch_up_second`] in this run.
static SECOND_TRIED: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
/// Minimum time between two tries to catch up the second target.
const SECOND_RETRY_SECS: i64 = 15 * 60;

/// Is the second target missing a backup, and has it not been tried for a while? Reads only the library (never the
/// target: a NAS that is away may hang), for the UI thread.
pub fn second_due(db: &Db) -> bool {
    crate::backup_view::active().is_none() && db.info(SECOND_MISSED).is_some() && crate::now() - SECOND_TRIED.load(std::sync::atomic::Ordering::Relaxed) >= SECOND_RETRY_SECS
}

/// [`second_due`], and if so the try is claimed (the next one comes [`SECOND_RETRY_SECS`] later): for the UI, which then
/// runs [`catch_up_second`] on a thread of its own.
pub fn claim_second_catch_up(db: &Db) -> bool {
    if !second_due(db) {
        return false;
    }
    SECOND_TRIED.store(crate::now(), std::sync::atomic::Ordering::Relaxed);
    true
}

/// Catch up the second target: copy the newest daily backup there once it is reachable again ([`copy_to_second`]).
pub fn catch_up_second(db: &Db) -> Result<SecondCopy, String> {
    // (a backup does not wait for the end of the user's pause)
    let _job = db.conn.as_job().map_err(|e| e.to_string())?;
    crate::backup_view::refuse()?;
    SECOND_TRIED.store(crate::now(), std::sync::atomic::Ordering::Relaxed);
    pools::platform::background_priority();
    let newest = list(&target(db)).into_iter().find(|p| is_packed(p) && is_daily_backup(&p.file_name().unwrap_or_default().to_string_lossy()));
    match newest {
        Some(p) => copy_to_second(db, &p),
        None => Ok(SecondCopy::NotChosen),
    }
}

/// Remove side files of backups that ended without finishing (the app quit or crashed meanwhile): own prefix (also
/// the one up to 1.9.0, [`legacy_names::files::BACKUP_TEMP`]), from another process, untouched for 15 minutes (a
/// running backup keeps writing its file). The backup itself is made again: [`due`] holds until it exists.
pub fn remove_stale_temp_files(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let own = format!("-{}-", std::process::id());
    let own_end = format!("-{}.", std::process::id());
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(TEMP_PREFIX).or_else(|| name.strip_prefix(legacy_names::files::BACKUP_TEMP)) else { continue };
        if !rest.contains(".tmp") || name.contains(&own) || name.contains(&own_end) {
            continue;
        }
        let idle = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|a| a.as_secs() >= 15 * 60);
        if idle && e.file_type().is_ok_and(|t| t.is_file()) {
            match std::fs::remove_file(e.path()) {
                Ok(()) => eprintln!("backup: removed the leftover {}", e.path().display()),
                Err(err) => eprintln!("backup: leftover {} not removed: {err}", e.path().display()),
            }
        }
    }
}

pub fn target(db: &Db) -> PathBuf {
    db.info("backup_dir").map(PathBuf::from).unwrap_or_else(|| default_target(db))
}

/// Local date "YYYY-MM-DD".
pub fn today() -> String {
    let s = crate::now();
    let (j, m, t) = crate::platform::local_date(s);
    format!("{j:04}-{m:02}-{t:02}")
}

/// Date ("YYYY-MM-DD") of an automatic daily backup: `library-YYYY-MM-DD.sqlite.zst` (packed) or
/// `library-YYYY-MM-DD.sqlite` (unpacked, before 0.107.0). Only those are counted and removed when cleaning up; other
/// files in the folder (e.g. a manually created `library-prior-0.36.0-….sqlite`) stay untouched and do not displace
/// a daily backup.
fn backup_date(name: &str) -> Option<&str> {
    backup_parts(name).map(|(_, d)| d)
}

/// Computer and date of a daily backup: `library-DATE…` (no computer: the main target, or a second target written
/// before 1.7) or `library-COMPUTER-DATE…` (second target, see [`computer_tag`]).
fn backup_parts(name: &str) -> Option<(Option<&str>, &str)> {
    let rest = name.strip_prefix("library-")?;
    let rest = rest.strip_suffix(PACKED).or_else(|| rest.strip_suffix(".sqlite"))?;
    let is_date = |d: &str| {
        let b = d.as_bytes();
        b.len() == 10 && b.iter().enumerate().all(|(i, c)| if i == 4 || i == 7 { *c == b'-' } else { c.is_ascii_digit() })
    };
    if is_date(rest) {
        return Some((None, rest));
    }
    let (host, date) = rest.split_at_checked(rest.len().checked_sub(10)?)?;
    let host = host.strip_suffix('-')?;
    (is_date(date) && !host.is_empty() && host.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())).then_some((Some(host), date))
}

/// Tag of this computer in the names of backups in the second target: several computers may back up into the same
/// folder (the NAS), and each cleans up only its own. The host name's first part, lower case letters and digits only.
pub fn computer_tag() -> String {
    #[cfg(unix)]
    let name = {
        let mut buf = [0u8; 256];
        // SAFETY: the buffer is large enough; gethostname NUL-terminates on success.
        let ok = unsafe { libc::gethostname(buf.as_mut_ptr() as *mut libc::c_char, buf.len()) } == 0;
        let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        if ok { String::from_utf8_lossy(&buf[..end]).into_owned() } else { String::new() }
    };
    #[cfg(not(unix))]
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    let tag: String = name.split('.').next().unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric()).map(|c| c.to_ascii_lowercase()).collect();
    if tag.is_empty() { "pc".into() } else { tag }
}

fn is_daily_backup(name: &str) -> bool {
    backup_date(name).is_some()
}

fn date_of(p: &Path) -> String {
    p.file_name().and_then(|n| backup_date(&n.to_string_lossy()).map(str::to_string)).unwrap_or_default()
}

/// Is this backup packed (zstd)?
pub fn is_packed(p: &Path) -> bool {
    p.to_string_lossy().ends_with(PACKED)
}

/// Existing daily backups, packed and unpacked (newest first; of the same day the packed one first).
pub fn list(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|rd| rd.flatten().map(|e| e.path()).filter(|p| p.file_name().is_some_and(|n| is_daily_backup(&n.to_string_lossy()))).collect())
        .unwrap_or_default();
    // by date (names with a computer tag sort differently), of a day the packed one first; newest first
    v.sort_by_key(|p| (date_of(p), is_packed(p), p.clone()));
    v.reverse();
    v
}

/// Already backed up today (packed or, from before the update, unpacked)?
pub fn due(db: &Db) -> bool {
    due_at(&target(db))
}

/// [`due`] for the backup folder `dir` (looks at the drive: not for the interface thread, the folder may be on a
/// network drive).
pub fn due_at(dir: &Path) -> bool {
    if crate::backup_view::active().is_some() {
        return false;
    }
    let d = today();
    !dir.join(format!("library-{d}{PACKED}")).exists() && !dir.join(format!("library-{d}.sqlite")).exists()
}

/// The JSON at the start of a packed backup (photos, schema, size unpacked), `None` if missing or unreadable.
pub fn packed_header(p: &Path) -> Option<serde_json::Value> {
    let mut f = std::fs::File::open(p).ok()?;
    let mut head = [0u8; 8];
    f.read_exact(&mut head).ok()?;
    if u32::from_le_bytes(head[..4].try_into().ok()?) != HEADER_MAGIC {
        return None;
    }
    let n = u32::from_le_bytes(head[4..].try_into().ok()?) as usize;
    if n > 65536 {
        return None;
    }
    let mut b = vec![0u8; n];
    f.read_exact(&mut b).ok()?;
    serde_json::from_slice(&b).ok()
}

/// Number of images in a backup file (read only), `None` if it cannot be read. Packed: from its header.
fn image_count(p: &Path) -> Option<i64> {
    if is_packed(p) {
        return packed_header(p)?["images"].as_i64();
    }
    let c = rusqlite::Connection::open_with_flags(p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()?;
    count_images(&c).ok()
}

/// Number of images in a library file of any schema (backups made before schema 20 keep their old table names).
fn count_images(c: &rusqlite::Connection) -> rusqlite::Result<i64> {
    let schema: i32 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    c.query_row(legacy_names::sql::image_count_sql(schema), [], |r| r.get(0))
}

/// Reader that hashes (SHA-256) and counts what passes through.
struct Hashing<R> {
    inner: R,
    sum: sha2::Sha256,
    len: u64,
}

impl<R: Read> Read for Hashing<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use sha2::Digest;
        let n = self.inner.read(buf)?;
        self.sum.update(&buf[..n]);
        self.len += n as u64;
        Ok(n)
    }
}

impl<R> Hashing<R> {
    fn new(inner: R) -> Self {
        use sha2::Digest;
        Hashing { inner, sum: sha2::Sha256::new(), len: 0 }
    }
    fn finish(self) -> (Vec<u8>, u64) {
        use sha2::Digest;
        (self.sum.finalize().to_vec(), self.len)
    }
}

/// Writer that only hashes (for checking a packed file without writing it out).
struct HashSink(sha2::Sha256, u64);

impl Write for HashSink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        use sha2::Digest;
        self.0.update(buf);
        self.1 += buf.len() as u64;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Pack the SQLite file `raw` into `out` (header frame + one zstd frame with checksum) and check it: the written
/// file is decoded again and must give the same bytes (SHA-256, length). Single-threaded.
pub(crate) fn pack(raw: &Path, out: &Path, header: &serde_json::Value) -> Result<(), String> {
    let err = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    let len = std::fs::metadata(raw).map_err(|e| err(raw, e))?.len();
    let (sum, n) = {
        let f = std::fs::File::create(out).map_err(|e| err(out, e))?;
        let mut w = std::io::BufWriter::with_capacity(1 << 20, f);
        let h = header.to_string();
        w.write_all(&HEADER_MAGIC.to_le_bytes()).and_then(|_| w.write_all(&(h.len() as u32).to_le_bytes())).and_then(|_| w.write_all(h.as_bytes())).map_err(|e| err(out, e))?;
        let mut enc = zstd::stream::Encoder::new(w, LEVEL).map_err(|e| err(out, e))?;
        enc.include_checksum(true).map_err(|e| err(out, e))?;
        enc.set_pledged_src_size(Some(len)).map_err(|e| err(out, e))?;
        let mut src = Hashing::new(std::io::BufReader::with_capacity(1 << 20, std::fs::File::open(raw).map_err(|e| err(raw, e))?));
        std::io::copy(&mut src, &mut enc).map_err(|e| err(out, e))?;
        let w = enc.finish().map_err(|e| err(out, e))?;
        let f = w.into_inner().map_err(|e| err(out, e.into_error()))?;
        f.sync_all().map_err(|e| err(out, e))?;
        src.finish()
    };
    // check: decode what landed on the drive
    use sha2::Digest;
    let mut sink = HashSink(sha2::Sha256::new(), 0);
    let f = std::fs::File::open(out).map_err(|e| err(out, e))?;
    zstd::stream::copy_decode(std::io::BufReader::with_capacity(1 << 20, f), &mut sink).map_err(|e| format!("Sicherung nach dem Packen unlesbar ({}): {e}", out.display()))?;
    if sink.1 != n || sink.0.finalize().to_vec() != sum {
        return Err(format!("Sicherung nach dem Packen verändert ({})", out.display()));
    }
    Ok(())
}

/// Unpack a packed backup into `out` (overwritten).
pub fn unpack(p: &Path, out: &Path) -> Result<(), String> {
    let f = std::fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let o = std::fs::File::create(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut w = std::io::BufWriter::with_capacity(1 << 20, o);
    let r = zstd::stream::copy_decode(std::io::BufReader::with_capacity(1 << 20, f), &mut w).and_then(|_| w.flush());
    if let Err(e) = r {
        drop(w);
        let _ = std::fs::remove_file(out);
        return Err(format!("Sicherung nicht entpackbar ({}): {e}", p.display()));
    }
    Ok(())
}

/// Put the backup `p` as a plain SQLite file at `out`: unpack a packed one, copy an unpacked one.
pub(crate) fn materialize(p: &Path, out: &Path) -> Result<(), String> {
    if is_packed(p) {
        unpack(p, out)
    } else {
        std::fs::copy(p, out).map_err(|e| format!("{}: {e}", out.display()))?;
        take_in_wal(p, out)
    }
}

/// The last changes of a plain library file may still lie in its `-wal` (a library set aside by a restore after a
/// crash): taken into the copy `out`, which is one complete file afterwards.
fn take_in_wal(p: &Path, out: &Path) -> Result<(), String> {
    let with = |p: &Path, ext: &str| PathBuf::from(format!("{}{ext}", p.display()));
    let wal = with(p, "-wal");
    if std::fs::metadata(&wal).map_or(true, |m| m.len() == 0) {
        return Ok(());
    }
    let r = std::fs::copy(&wal, with(out, "-wal")).map_err(|e| e.to_string()).and_then(|_| {
        let c = rusqlite::Connection::open(out).map_err(|e| e.to_string())?;
        let busy: i64 = c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0)).map_err(|e| e.to_string())?;
        if busy == 0 { Ok(()) } else { Err("-wal".into()) }
    });
    for ext in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(with(out, ext));
    }
    r.map_err(|e| format!("{}: {e}", wal.display()))
}

const KEPT: &str = "library-before-restore-";

/// When a library was set aside by a restore (Unix seconds), from its name.
pub fn kept_at(p: &Path) -> Option<i64> {
    p.file_name()?.to_str()?.strip_prefix(KEPT)?.strip_suffix(".sqlite")?.parse().ok()
}

/// Libraries set aside by a restore, next to the library, newest first.
pub fn list_kept(db_path: &Path) -> Vec<PathBuf> {
    let Some(dir) = db_path.parent() else { return Vec::new() };
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir).map(|rd| rd.flatten().map(|e| e.path()).filter(|p| kept_at(p).is_some()).collect()).unwrap_or_default();
    v.sort_by_key(|p| std::cmp::Reverse(kept_at(p)));
    v
}

/// The monthly backup kept besides the [`KEEP`] newest: of the backups older than those, the oldest one of the newest
/// calendar month among them. In practice the first backup of the current month; until it has left the daily backups
/// (the first days of a month), the first backup of the previous month stays. So it is between about 3 and 33 days old,
/// and there is always exactly one (once a backup older than the daily ones exists).
fn monthly_backup(all: &[PathBuf]) -> Option<&PathBuf> {
    let month = all.iter().skip(KEEP).map(|p| date_of(p)).filter(|d| d.len() == 10).map(|d| d[..7].to_string()).max()?;
    // newest first: the last one of that month is its oldest
    all.iter().skip(KEEP).filter(|p| date_of(p).starts_with(&month)).last()
}

/// Remove daily backups beyond the [`KEEP`] newest and the monthly one ([`monthly_backup`]) in `dir` – but never one
/// that holds clearly more photos than the newest (at least twice as many): a library that was emptied or lost most of
/// its rows (deleted file → new empty library, a mistaken mass removal) would otherwise push the last good backups out
/// within [`KEEP`] days.
fn prune(dir: &Path) {
    prune_own(dir, None)
}

/// [`prune`] limited to the backups of one computer (`Some(tag)`, second target): those of other computers and
/// untagged ones (older versions; whose they are is unknown) stay.
fn prune_own(dir: &Path, own: Option<&str>) {
    let all: Vec<PathBuf> = list(dir)
        .into_iter()
        .filter(|p| own.is_none() || p.file_name().and_then(|n| backup_parts(&n.to_string_lossy()).map(|(h, _)| h.map(str::to_string))).flatten().as_deref() == own)
        .collect();
    let newest = all.first().and_then(|p| image_count(p)).unwrap_or(0);
    let monthly = monthly_backup(&all).cloned();
    for old in all.into_iter().skip(KEEP) {
        if monthly.as_ref() == Some(&old) {
            continue;
        }
        if let Some(n) = image_count(&old).filter(|&n| n > 0 && n >= newest.saturating_mul(2)) {
            eprintln!("backup kept (holds {n} photos, the newest {newest}): {}", old.display());
            continue;
        }
        let _ = std::fs::remove_file(old);
    }
}

/// A packed backup replaces the unpacked one of the same day (written before the update, or by an earlier
/// "Jetzt sichern" of the same day) – as a new backup of the day always replaced the earlier one.
fn drop_superseded(packed: &Path) {
    let name = packed.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if let Some(stem) = name.strip_suffix(".zst").filter(|_| is_packed(packed)) {
        let _ = std::fs::remove_file(packed.with_file_name(stem));
    }
}

/// Write a snapshot, pack it, clean up (see [`prune`]). Returns: file, size (packed). The snapshot is checked
/// (`quick_check`) and the packed file decoded and compared before it replaces today's backup or displaces older
/// ones. Runs quietly: the calling thread goes to the background (efficiency cores, throttled disk), one core.
pub fn create_backup(db: &Db) -> Result<(PathBuf, u64), String> {
    // (a backup does not wait for the end of the user's pause)
    let _job = db.conn.as_job().map_err(|e| e.to_string())?;
    // viewing a backup: its copy is never backed up (and the real backups are not cleaned up from there)
    crate::backup_view::refuse()?;
    pools::platform::background_priority();
    let dir = target(db);
    // Never create a backup directory on the startup disk below an absent mount point.
    if !crate::relink::volume_present(&dir) {
        eprintln!("backup volume is not reachable: {}", dir.display());
        return Err("Ziel nicht erreichbar".into());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    // leftovers of backups cut off by quitting (made again now)
    remove_stale_temp_files(db.path.parent().unwrap_or(Path::new(".")));
    remove_stale_temp_files(&dir);
    let target = dir.join(format!("library-{}{PACKED}", today()));
    write_packed(db, &dir, &target)?;
    drop_superseded(&target);
    prune(&dir);
    let n = std::fs::metadata(&target).map_or(0, |m| m.len());
    if let Err(e) = copy_to_second(db, &target) {
        eprintln!("second backup target: {e}");
    }
    // the learned camera looks live next to the library, not in it: copied along (small, only new or changed files)
    let looks = db.path.parent().unwrap_or(Path::new(".")).join(LOOKS_DIR);
    if let Err(e) = mirror(&looks, &dir.join(LOOKS_DIR)) {
        eprintln!("backup of learned looks: {e}");
    }
    if let Some(second) = second_target(db) {
        if let Err(e) = mirror(&looks, &second.join(LOOKS_DIR)) {
            eprintln!("second backup target, learned looks: {e}");
        }
    }
    Ok((target, n))
}

/// Folder of the learned camera looks next to the library (see `rawdev::learn`), copied with the daily backup.
pub const LOOKS_DIR: &str = "looks";

/// Copy the files of `from` (recursively) to `to` where missing or different in size or newer; never deletes in `to`
/// (a reset look stays in the backup). Missing `from`: nothing to do.
pub fn mirror(from: &Path, to: &Path) -> Result<(), String> {
    if !from.is_dir() {
        return Ok(());
    }
    let rd = std::fs::read_dir(from).map_err(|e| format!("{}: {e}", from.display()))?;
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name();
        if name.to_string_lossy().starts_with('.') || name.to_string_lossy().contains(".tmp") {
            continue;
        }
        let target = to.join(&name);
        if p.is_dir() {
            mirror(&p, &target)?;
            continue;
        }
        let (a, b) = (std::fs::metadata(&p).ok(), std::fs::metadata(&target).ok());
        let same = match (&a, &b) {
            (Some(a), Some(b)) => a.len() == b.len() && a.modified().ok() <= b.modified().ok(),
            _ => false,
        };
        if !same {
            std::fs::create_dir_all(to).map_err(|e| format!("{}: {e}", to.display()))?;
            let tmp = to.join(format!(".{}.tmp", name.to_string_lossy()));
            std::fs::copy(&p, &tmp).and_then(|_| std::fs::rename(&tmp, &target)).map_err(|e| format!("{}: {e}", target.display()))?;
        }
    }
    Ok(())
}

/// Folder (below the backup target) of the backups made before large actions.
pub const ACTION_DIR: &str = "before-action";
/// Backups before an action of one kind older than this are removed (the newest of each kind always stays).
const ACTION_KEEP_SECS: u64 = 7 * 86_400;

/// Backup before an action that changes many photos at once (merging, deleting keywords, applying suggestions):
/// its own file `before-action/library-before-<kind>-YYYY-MM-DD-HHMMSS.sqlite.zst` below the backup target. It never
/// replaces the daily backup (a second action of the day would otherwise overwrite the state before the first) and
/// is never counted or removed with the daily ones. Backups of the same kind older than 7 days are removed, the
/// newest of each kind always stays. Checked and packed like the daily backup.
pub fn create_action_backup(db: &Db, kind: &str) -> Result<(PathBuf, u64), String> {
    // (a backup does not wait for the end of the user's pause)
    let _job = db.conn.as_job().map_err(|e| e.to_string())?;
    crate::backup_view::refuse()?;
    pools::platform::background_priority();
    let kind: String = kind.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '-' }).collect();
    let dir = target(db).join(ACTION_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let t = crate::platform::local_time(crate::now());
    let stamp = format!("{:04}-{:02}-{:02}-{:02}{:02}{:02}", t.year, t.month, t.tag, t.hour, t.minute, t.second);
    // never over an existing file (two actions within one second)
    let mut target = dir.join(format!("library-before-{kind}-{stamp}{PACKED}"));
    let mut nr = 1;
    while target.exists() {
        nr += 1;
        target = dir.join(format!("library-before-{kind}-{stamp}-{nr}{PACKED}"));
    }
    write_packed(db, &dir, &target)?;
    prune_actions(&dir, &kind, &target);
    let n = std::fs::metadata(&target).map_or(0, |m| m.len());
    Ok((target, n))
}

/// Remove backups before actions of `kind` older than [`ACTION_KEEP_SECS`]; `newest` (just written) always stays.
fn prune_actions(dir: &Path, kind: &str, newest: &Path) {
    let prefix = format!("library-before-{kind}-");
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let now = sysdirs::clock::now();
    for p in rd.flatten().map(|e| e.path()) {
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        // only this kind: "library-before-merge-2026-…" (a kind continuing with a letter is another kind)
        let Some(rest) = name.strip_prefix(&prefix) else { continue };
        if !rest.starts_with(|c: char| c.is_ascii_digit()) || !name.ends_with(PACKED) || p == newest {
            continue;
        }
        let old = std::fs::metadata(&p).and_then(|m| m.modified()).ok().and_then(|m| now.duration_since(m).ok()).is_some_and(|a| a.as_secs() > ACTION_KEEP_SECS);
        if old {
            let _ = std::fs::remove_file(&p);
        }
    }
}

/// Write a checked, packed snapshot of the library to `target` (in `dir`): via a temporary file, renamed at the end.
fn write_packed(db: &Db, dir: &Path, target: &Path) -> Result<(), String> {
    // the snapshot next to the library (local), only the packed file goes to the target (possibly the NAS)
    // own names per run: the daily backup and "Jetzt sichern" may meet
    static NR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let id = format!("{}-{}", std::process::id(), NR.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let raw = db.path.with_file_name(format!("{TEMP_PREFIX}{id}.sqlite.tmp"));
    let tmp = dir.join(format!("{TEMP_PREFIX}{id}.tmp"));
    // the snapshot with its journal (`VACUUM INTO` leaves one behind when it fails, e.g. on a full disk)
    let remove_raw = || {
        for ext in ["", "-journal", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{ext}", raw.display()));
        }
    };
    remove_raw();
    let _ = std::fs::remove_file(&tmp);
    let r = (|| -> Result<(), String> {
        db.conn.execute("VACUUM INTO ?1", [raw.to_string_lossy()]).map_err(|e| e.to_string())?;
        let (images, schema) = {
            // the search index can be regenerated – do not back it up (saves ~140 MB)
            let c = rusqlite::Connection::open(&raw).map_err(|e| e.to_string())?;
            c.execute_batch("DROP TABLE IF EXISTS search_vocab; DROP TABLE IF EXISTS search_word; DROP TABLE IF EXISTS search_trigram; DELETE FROM info WHERE name='search_index'; VACUUM;").map_err(|e| e.to_string())?;
            let ok: String = c.query_row("PRAGMA quick_check", [], |r| r.get(0)).map_err(|e| e.to_string())?;
            if ok != "ok" {
                return Err(format!("Sicherung fehlerhaft ({ok}) – ältere Sicherungen bleiben"));
            }
            let images: i64 = c.query_row("SELECT count(*) FROM image", [], |r| r.get(0)).map_err(|e| e.to_string())?;
            let schema: i32 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| e.to_string())?;
            (images, schema)
        };
        let size = std::fs::metadata(&raw).map_or(0, |m| m.len());
        pack(&raw, &tmp, &json!({"app": crate::APP, "images": images, "schema": schema, "size": size}))?;
        std::fs::rename(&tmp, target).map_err(|e| e.to_string())
    })();
    remove_raw();
    if let Err(e) = r {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// What a backup holds (checked before restoring it).
#[derive(Clone, Debug, PartialEq)]
pub struct BackupInfo {
    pub images: i64,
    pub schema: i32,
}

/// Check a backup before restoring: readable, intact (`quick_check`), a graineo library this version can open
/// (schema not newer, or newer but marked compatible). Read only; a packed backup is unpacked into a temporary file
/// for the check (removed afterwards).
pub fn check_backup(p: &Path) -> Result<BackupInfo, String> {
    if !is_packed(p) {
        return check_backup_file(p);
    }
    static NR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nr = NR.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = sysdirs::process::temp_dir().join(format!("graineo-sicherung-pruefen-{}-{nr}.sqlite", std::process::id()));
    let r = unpack(p, &tmp).and_then(|_| check_backup_file(&tmp));
    let _ = std::fs::remove_file(&tmp);
    r
}

/// [`check_backup`] of a plain SQLite file.
pub(crate) fn check_backup_file(p: &Path) -> Result<BackupInfo, String> {
    let c = rusqlite::Connection::open_with_flags(p, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).map_err(|e| format!("{}: {e}", p.display()))?;
    let ok: String = c.query_row("PRAGMA quick_check", [], |r| r.get(0)).map_err(|e| format!("{}: {e}", p.display()))?;
    if ok != "ok" {
        return Err(format!("Sicherung beschädigt ({ok})"));
    }
    let schema: i32 = c.query_row("PRAGMA user_version", [], |r| r.get(0)).map_err(|e| e.to_string())?;
    if schema < 1 {
        return Err("keine Bibliothek von graineo".into());
    }
    if schema > crate::db::VERSION {
        let compatible = legacy_names::sql::compatible_marker(&c, schema);
        if compatible.is_none_or(|k| k > crate::db::VERSION) {
            return Err(format!("Sicherung stammt aus einer neueren Version (Schema {schema})"));
        }
    }
    let images = count_images(&c).map_err(|e| format!("keine Bibliothek von graineo: {e}"))?;
    Ok(BackupInfo { images, schema })
}

/// Marker next to the library: restore this backup at the next start (before anything opens the library).
fn restore_marker(db_path: &Path) -> PathBuf {
    db_path.with_file_name("restore-pending.json")
}

/// Restore `backup` at the next start of the app (the running app has the library open in many places; swapping the
/// file under them would lose their writes). Checks the backup first. Nothing is removed: the current library is kept
/// as `library-before-restore-<time>.sqlite` next to it.
pub fn schedule_restore(db_path: &Path, backup: &Path) -> Result<BackupInfo, String> {
    let info = check_backup(backup)?;
    let v = json!({"backup": backup.to_string_lossy(), "images": info.images});
    crate::files::write_atomic(&restore_marker(db_path), v.to_string().as_bytes()).map_err(|e| e.to_string())?;
    Ok(info)
}

/// Backup waiting to be restored at the next start, if any.
pub fn pending_restore(db_path: &Path) -> Option<PathBuf> {
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(restore_marker(db_path)).ok()?).ok()?;
    v["backup"].as_str().map(PathBuf::from)
}

/// Do not restore after all (removes the marker).
pub fn cancel_restore(db_path: &Path) {
    let _ = std::fs::remove_file(restore_marker(db_path));
}

/// A restore carried out at startup.
#[derive(Clone, Debug)]
pub struct Restored {
    pub backup: PathBuf,
    pub images: i64,
    /// the library before the restore (kept), `None` if there was none
    pub kept: Option<PathBuf>,
}

/// Result of a restore at startup (for the notice in the library).
static RESTORED: std::sync::Mutex<Option<Result<Restored, String>>> = std::sync::Mutex::new(None);

/// Result of the restore carried out at this start (once).
pub fn take_restore_message() -> Option<Result<Restored, String>> {
    RESTORED.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// At startup, before anything opens the library: carry out a restore requested with [`schedule_restore`]. The
/// current library (with `-wal`/`-shm`) is renamed to `library-before-restore-<time>.sqlite`, the backup is unpacked
/// (or, unpacked from before 0.107.0, copied) in its place (via a side file, checked, then renamed). On an error the current library stays (or is put back) and the marker is
/// removed so the app does not try again at every start. Returns the message (also kept for
/// [`take_restore_message`]); `None`: nothing to restore.
pub fn apply_pending_restore(db_path: &Path) -> Option<Result<Restored, String>> {
    let marker = restore_marker(db_path);
    if !marker.exists() {
        return None;
    }
    let backup = pending_restore(db_path);
    let _ = std::fs::remove_file(&marker);
    let r = (|| -> Result<Restored, String> {
        let backup = backup.ok_or("Wiederherstellung: Angabe der Sicherung unlesbar")?;
        let name = db_path.file_name().ok_or("Bibliothek ohne Dateiname")?.to_string_lossy().into_owned();
        let part = db_path.with_file_name(format!("{name}.wiederherstellen"));
        let _ = std::fs::remove_file(&part);
        // unpack (or copy) first, then check exactly the file that takes the library's place
        materialize(&backup, &part)?;
        let info = match check_backup_file(&part) {
            Ok(i) => i,
            Err(e) => {
                let _ = std::fs::remove_file(&part);
                return Err(e);
            }
        };
        // ids the current library (and the files on disk) gave since the backup are never given again: developed
        // previews, move journals and ⌘Z states name photos by id
        let carried = rusqlite::Connection::open(&part).and_then(|c| crate::id_sequence::carry_over(&c, db_path, crate::id_sequence::highest_of(db_path)));
        if let Err(e) = carried {
            let _ = std::fs::remove_file(&part);
            return Err(format!("Wiederherstellung: IDs nicht übernommen: {e}"));
        }
        let kept = db_path.with_file_name(format!("{KEPT}{}.sqlite", crate::now()));
        let with = |p: &Path, ext: &str| PathBuf::from(format!("{}{ext}", p.display()));
        let mut moved: Vec<&str> = Vec::new();
        for ext in ["", "-wal", "-shm"] {
            let a = with(db_path, ext);
            if a.exists() {
                if let Err(e) = std::fs::rename(&a, with(&kept, ext)) {
                    // put back what was already moved: the library stays as it was
                    for x in &moved {
                        let _ = std::fs::rename(with(&kept, x), with(db_path, x));
                    }
                    let _ = std::fs::remove_file(&part);
                    return Err(format!("{}: {e}", a.display()));
                }
                moved.push(ext);
            }
        }
        if let Err(e) = std::fs::rename(&part, db_path) {
            for x in &moved {
                let _ = std::fs::rename(with(&kept, x), with(db_path, x));
            }
            let _ = std::fs::remove_file(&part);
            return Err(format!("{}: {e}", db_path.display()));
        }
        Ok(Restored { backup, images: info.images, kept: (!moved.is_empty()).then_some(kept) })
    })();
    eprintln!("restore: {r:?}");
    *RESTORED.lock().unwrap_or_else(|e| e.into_inner()) = Some(r.clone());
    Some(r)
}

/// `roots.json` next to the database.
pub fn roots_file(db_path: &Path) -> PathBuf {
    db_path.parent().unwrap_or(Path::new(".")).join("roots.json")
}

/// Root folder list as a readable file (for rebuilding without a database).
pub fn write_roots(db: &Db) -> Result<(), String> {
    let s = db.roots().map_err(|e| e.to_string())?;
    let v = json!({
        "app": crate::APP,
        "version": 1,
        "lightroomCatalog": db.info("lightroom_catalog"),
        // exclusions (removed folders and photos, partly added folders): a rebuild keeps them out again
        "roots": s.iter().map(|r| {
            let mut excluded: Vec<String> = crate::manage::exclusions(&db.conn, r.id).into_iter().collect();
            excluded.sort();
            // the photos of partly added folders (relative paths): a rebuild takes in exactly these there
            let mut admitted: Vec<String> = excluded.iter().filter_map(|x| x.strip_suffix(crate::manage::PARTIAL)).flat_map(|rel| admitted_in(db, r.id, rel)).collect();
            admitted.sort();
            // the folders of the library: below a partly added or closed folder only these are taken in again
            let folders: Vec<String> = db.conn.prepare("SELECT path FROM folder WHERE root = ?1 ORDER BY path").and_then(|mut st| st.query_map([r.id], |x| x.get::<_, String>(0)).map(|rows| rows.flatten().collect())).unwrap_or_default();
            json!({"path": r.path, "name": r.name, "origin": match r.origin.as_str() { "own" => "own", crate::apple_photos::ORIGIN => "apple-photos", _ => "lightroom" }, "excluded": excluded, "admitted": admitted, "folders": folders})
        }).collect::<Vec<_>>(),
    });
    let p = roots_file(&db.path);
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    crate::files::write_atomic(&p, serde_json::to_string_pretty(&v).unwrap_or_default().as_bytes()).map_err(|e| e.to_string())
}

/// Photos of the library in folder `rel` ('' or 'a/b/') of root `root`, as paths relative to the root.
fn admitted_in(db: &Db, root: i64, rel: &str) -> Vec<String> {
    let Ok(mut st) = db.conn.prepare("SELECT d.name FROM file d JOIN folder o ON o.id = d.folder WHERE o.root = ?1 AND o.path = ?2") else { return Vec::new() };
    st.query_map(rusqlite::params![root, rel], |r| r.get::<_, String>(0)).map(|rows| rows.flatten().map(|n| format!("{rel}{n}")).collect()).unwrap_or_default()
}

/// Build a new library from the sources. Returns: report (JSON).
/// `roots_path`: `roots.json` of the previous library; `default_catalog`: Lightroom catalog, if none is listed there.
///
/// Nothing is removed before it is certain that the description is usable: the rebuild is created in
/// a side file and replaces `target` only at the end. An existing database is only replaced if it is itself
/// an earlier rebuild (name contains "rebuild"); the running library stays untouched.
pub fn rebuild(target: &Path, roots_path: &Path, default_catalog: Option<PathBuf>, progress: &dyn Fn(&str)) -> Result<serde_json::Value, String> {
    let text = std::fs::read_to_string(roots_path).map_err(|e| format!("Stammordner-Beschreibung nicht lesbar ({}): {e}", roots_path.display()))?;
    let w: serde_json::Value = serde_json::from_str(&text).map_err(|e| format!("Stammordner-Beschreibung ungültig: {e}"))?;
    if !w["roots"].is_array() {
        return Err("Stammordner-Beschreibung enthält keine Liste der Stammordner".into());
    }
    let name = target.file_name().ok_or("Ziel ohne Dateiname")?.to_string_lossy().into_owned();
    let replaceable = name.contains("rebuild");
    if std::fs::symlink_metadata(target).is_ok() && !replaceable {
        return Err(format!("Ziel {} existiert bereits und wird nicht ersetzt", target.display()));
    }
    let part = target.with_file_name(format!("{name}.teil"));
    let prune = |p: &Path| {
        for extension_of in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(PathBuf::from(format!("{}{extension_of}", p.display())));
        }
    };
    prune(&part);
    let report = {
        let db = Db::open(&part).map_err(|e| e.to_string())?;
        let r = build(&db, &w, default_catalog, progress).and_then(|mut report| {
            // the rasters of bitmap masks and removed objects exist only in the library: take them from the previous
            // one (next to `roots.json`), the sidecars only name them
            let previous = roots_path.with_file_name("library.sqlite");
            if previous.exists() && previous != target && previous != part {
                progress("Masken-Raster übernehmen …");
                // a damaged previous library (the reason for many rebuilds) does not stop the rebuild
                report["rasters"] = match copy_rasters(&db, &previous) {
                    Ok(n) => json!(n),
                    Err(e) => json!({ "error": e }),
                };
                // merged photos (HDR) have no file and no sidecar: they exist only in the library as well
                progress("HDR-Fotos übernehmen …");
                report["merges"] = match copy_merges(&db, &previous) {
                    Ok(c) => json!({ "copied": c.copied, "lost": c.lost }),
                    Err(e) => json!({ "error": e }),
                };
                // ratings, keywords, develop settings, virtual copies and collections exist only in the library
                // (sidecars are optional): without this a rebuild would lose them
                progress("Bearbeitungen übernehmen …");
                report["carried"] = match rusqlite::Connection::open_with_flags(&previous, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY) {
                    Ok(src) => crate::rebuild_carry::carry_over(&src, &db.conn).json(),
                    Err(x) => json!({ "errors": [format!("{}: {x}", previous.display())] }),
                };
            }
            // the rebuilt library takes the running one's place (restore at the next start): ids it ever gave stay
            // given
            crate::id_sequence::carry_over(&db.conn, target, crate::id_sequence::highest_of(&previous)).map_err(|e| format!("IDs nicht übernommen: {e}"))?;
            Ok(report)
        });
        drop(db);
        r
    };
    let report = match report {
        Ok(b) => b,
        Err(e) => {
            prune(&part);
            return Err(e);
        }
    };
    if replaceable {
        prune(target);
    }
    std::fs::rename(&part, target).map_err(|e| e.to_string())?;
    Ok(report)
}

/// Copy every raster of the library at `previous` (opened read only) into the rebuilt one: also those of photos
/// outside the library, whose sidecars name them. Returns: copied.
fn copy_merges(db: &Db, previous: &Path) -> Result<crate::merge::Copied, String> {
    let src = rusqlite::Connection::open_with_flags(previous, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| format!("{}: {e}", previous.display()))?;
    crate::merge::copy_from(&src, db)
}

fn copy_rasters(db: &Db, previous: &Path) -> Result<usize, String> {
    let src = rusqlite::Connection::open_with_flags(previous, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).map_err(|e| format!("{}: {e}", previous.display()))?;
    let ids: std::collections::HashSet<String> = match src.prepare("SELECT id FROM mask_raster") {
        Ok(mut st) => st.query_map([], |r| r.get(0)).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())?,
        Err(_) => return Ok(0), // older library without the table
    };
    crate::mask_raster::copy_from(&src, &db.conn, &ids)
}

fn build(db: &Db, w: &serde_json::Value, default_catalog: Option<PathBuf>, progress: &dyn Fn(&str)) -> Result<serde_json::Value, String> {
    let mut report = json!({});
    let catalog = w["lightroomCatalog"].as_str().map(PathBuf::from).or(default_catalog);
    if let Some(catalog) = catalog.filter(|k| k.exists()) {
        progress("Lightroom-Katalog lesen …");
        let b = crate::lightroom::import(db, &catalog, progress)?;
        report["import"] = b.json();
    }
    for r in w["roots"].as_array().into_iter().flatten() {
        if r["origin"] == "own" {
            if let Some(p) = r["path"].as_str() {
                let p = p.trim_end_matches('/');
                let name = Path::new(p).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let id = db.create_root(&format!("{p}/"), &name, "own", None).map_err(|e| e.to_string())?;
                db.create_folder(id, "", None).map_err(|e| e.to_string())?;
            }
        }
    }
    // exclusions of the previous library: removed folders and photos, and the markers of partly added folders, all before
    // the first sync; that sync takes in exactly the photos those folders held (`admitted`), never files that turned up
    // there later. A description written before `admitted` existed: the markers after the sync, as before (the sync
    // then takes in every photo there that is not excluded one by one)
    let with_admitted = w["roots"].as_array().into_iter().flatten().any(|r| r["admitted"].is_array());
    let excluded = |markers: bool| -> Result<(), String> {
        for r in w["roots"].as_array().into_iter().flatten() {
            let Some(id) = r["path"].as_str().and_then(|p| db.root_to_path(Path::new(p)).filter(|s| s.path == p).map(|s| s.id)) else { continue };
            for rel in r["excluded"].as_array().into_iter().flatten().filter_map(|x| x.as_str()) {
                if rel.ends_with(crate::manage::PARTIAL) == markers {
                    db.conn.execute("INSERT OR IGNORE INTO excluded_path(root, rel, time) VALUES(?1, ?2, ?3)", rusqlite::params![id, rel, crate::now()]).map_err(|e| e.to_string())?;
                }
            }
        }
        Ok(())
    };
    excluded(false)?;
    // the folders of own root folders as they were (without lifting exclusions): a partly added or closed folder takes
    // in no new subfolder by itself, so its subfolders of the library must be known before the sync
    for r in w["roots"].as_array().into_iter().flatten().filter(|r| r["origin"] == "own") {
        let Some(id) = r["path"].as_str().and_then(|p| db.root_to_path(Path::new(p)).filter(|s| s.path == p).map(|s| s.id)) else { continue };
        for rel in r["folders"].as_array().into_iter().flatten().filter_map(|x| x.as_str()) {
            db.conn.execute("INSERT INTO folder(root, path) SELECT ?1, ?2 WHERE NOT EXISTS (SELECT 1 FROM folder WHERE root = ?1 AND path = ?2)", rusqlite::params![id, rel]).map_err(|e| e.to_string())?;
        }
    }
    let a = if with_admitted {
        excluded(true)?;
        let admit: std::collections::HashSet<String> = w["roots"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| Some((r["path"].as_str()?, r["admitted"].as_array()?)))
            .flat_map(|(p, a)| a.iter().filter_map(|x| x.as_str()).map(move |rel| crate::nfc(&format!("{}/{rel}", p.trim_end_matches('/')))))
            .collect();
        progress("Abgleich mit den Begleitdateien …");
        crate::reconcile::reconcile_admitting(db, None, &admit, progress)?
    } else {
        progress("Abgleich mit den Begleitdateien …");
        let a = crate::reconcile::reconcile(db, None, progress)?;
        excluded(true)?;
        a
    };
    report["sync"] = a.json();
    // every existing sidecar once (also those of the photos from the catalog): the edits come back from them
    progress("Begleitdateien lesen …");
    let mut read = crate::sidecar_import::Report::default();
    loop {
        let r = crate::sidecar_import::import_unread(db, 2000, &|| {})?;
        if r.files == 0 {
            break;
        }
        read.files += r.files;
        read.sidecars += r.sidecars;
        read.taken += r.taken;
        read.develop += r.develop;
        read.lightroom += r.lightroom;
    }
    report["sidecars"] = read.json();
    progress("Aufnahmedaten …");
    let _ = crate::exif::backfill(db, 1_000_000, &std::sync::atomic::AtomicBool::new(false));
    progress("Texte in den Dateien …");
    let _ = crate::textmeta::backfill(db, 1_000_000, &std::sync::atomic::AtomicBool::new(false));
    progress("Ortsnamen …");
    let _ = crate::places::backfill(db, 1_000_000, &std::sync::atomic::AtomicBool::new(false), &|_| {});
    progress("Suchindex …");
    let (n, ms) = crate::search::build_index(db)?;
    report["index"] = json!({"images": n, "ms": ms});
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    static TEST_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    fn tmp() -> PathBuf {
        let d = sysdirs::process::temp_dir().join(format!("graineo-sich-{}-{}-{}", std::process::id(), sysdirs::clock::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos(), TEST_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn mirror_copies_new_and_changed_files_and_never_deletes() {
        let d = tmp();
        let (from, to) = (d.join("looks"), d.join("backup").join("looks"));
        std::fs::create_dir_all(from.join("gr3")).unwrap();
        std::fs::write(from.join("learned.json"), b"{}").unwrap();
        std::fs::write(from.join("gr3").join("standard.x3look"), b"one").unwrap();
        mirror(&from, &to).unwrap();
        assert_eq!(std::fs::read(to.join("gr3").join("standard.x3look")).unwrap(), b"one");
        std::fs::write(from.join("gr3").join("standard.x3look"), b"second").unwrap();
        std::fs::write(to.join("old.x3look"), b"kept").unwrap();
        mirror(&from, &to).unwrap();
        assert_eq!(std::fs::read(to.join("gr3").join("standard.x3look")).unwrap(), b"second");
        assert!(to.join("old.x3look").exists());
        assert!(mirror(&d.join("missing"), &to).is_ok());
    }

    /// Rebuilding takes every raster of the previous library (sidecars only name them); a previous library without
    /// the table copies nothing.
    #[test]
    fn rebuild_takes_the_rasters_of_the_previous_library() {
        let d = tmp();
        let previous = d.join("library.sqlite");
        let id = {
            let old = Db::open(&previous).unwrap();
            crate::mask_raster::put_rgb_in(&old.conn, 2, 1, &[1, 2, 3, 4, 5, 6], &json!({"file": "x.jpg", "keep": true})).unwrap()
        };
        let new = Db::open(&d.join("library-rebuild.sqlite.teil")).unwrap();
        assert_eq!(copy_rasters(&new, &previous).unwrap(), 1);
        assert_eq!(crate::mask_raster::get_rgb_in(&new.conn, &id), Some((2, 1, vec![1, 2, 3, 4, 5, 6])));
        let bare = d.join("bare.sqlite");
        rusqlite::Connection::open(&bare).unwrap().execute_batch("CREATE TABLE t(x)").unwrap();
        assert_eq!(copy_rasters(&new, &bare).unwrap(), 0);
        drop(new);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Regression (integrity audit 1.10, H1): a rebuild without sidecars keeps ratings, keywords, develop settings
    /// (with history), virtual copies and collections of the previous library; numbers before and after.
    #[test]
    fn rebuild_keeps_the_edits_of_the_previous_library() {
        let d = tmp();
        let previous = d.join("library.sqlite");
        let photos = d.join("fotos");
        std::fs::create_dir_all(&photos).unwrap();
        for i in 0..3 {
            std::fs::write(photos.join(format!("p{i}.jpg")), b"not really a jpeg").unwrap();
        }
        let before = {
            let db = Db::open(&previous).unwrap();
            let root = db.create_root(&format!("{}/", photos.display()), "fotos", "own", None).unwrap();
            let folder = db.create_folder(root, "", None).unwrap();
            let sql = |q: &str, p: &[&dyn rusqlite::ToSql]| db.conn.execute(q, p).unwrap();
            let mut images = Vec::new();
            for i in 0..3i64 {
                sql("INSERT INTO file(folder, name, format) VALUES(?1, ?2, 'JPG')", &[&folder, &format!("p{i}.jpg")]);
                let f = db.conn.last_insert_rowid();
                sql("INSERT INTO image(file, stars, flag, label, rating_time, caption) VALUES(?1, ?2, 1, 3, 100, 'cap')", &[&f, &(i + 3)]);
                images.push((f, db.conn.last_insert_rowid()));
                sql("INSERT INTO develop_state(file, copy, settings, settings_time) VALUES(?1, '', ?2, 50)", &[&f, &format!("{{\"exposure\":{i}}}")]);
                sql("INSERT INTO develop_step(file, copy, seq, time, kind, patch) VALUES(?1, '', 0, 50, 'start', '{}')", &[&f]);
            }
            // a virtual copy, a keyword tree, a collection
            let (f0, i0) = images[0];
            sql("INSERT INTO image(file, copy, stars) VALUES(?1, 'Copy 1', 2)", &[&f0]);
            sql("INSERT INTO develop_state(file, copy, settings, settings_time) VALUES(?1, 'Copy 1', '{\"exposure\":9}', 60)", &[&f0]);
            sql("INSERT INTO develop_snapshot(file, copy, name, position, settings, created, updated) VALUES(?1, '', 'Snap', 1, '{}', 5, 5), (?1, 'Copy 1', 'Snap copy', 2, '{}', 6, 6)", &[&f0]);
            sql("INSERT INTO keyword(name) VALUES('Tiere')", &[]);
            let parent = db.conn.last_insert_rowid();
            sql("INSERT INTO keyword(name, parent) VALUES('Katze', ?1)", &[&parent]);
            let kid = db.conn.last_insert_rowid();
            sql("INSERT INTO image_keyword(image, keyword) VALUES(?1, ?2)", &[&i0, &kid]);
            sql("INSERT INTO collection(name, kind) VALUES('Auswahl', 0)", &[]);
            let c = db.conn.last_insert_rowid();
            sql("INSERT INTO collection_image(collection, image, position) VALUES(?1, ?2, 1.0)", &[&c, &i0]);
            write_roots(&db).unwrap();
            let n = |q: &str| db.conn.query_row(q, [], |r| r.get::<_, i64>(0)).unwrap();
            (n("SELECT COUNT(*) FROM develop_state"), n("SELECT COUNT(*) FROM image WHERE copy IS NOT NULL"), n("SELECT COUNT(*) FROM image_keyword"), n("SELECT COUNT(*) FROM collection_image"))
        };
        assert_eq!(before, (4, 1, 1, 1));
        let target = d.join("library-rebuild.sqlite");
        let report = rebuild(&target, &roots_file(&previous), None, &|_| {}).unwrap();
        assert_eq!(report["carried"]["errors"], json!([]), "{report}");
        let db = Db::open(&target).unwrap();
        let n = |q: &str| db.conn.query_row(q, [], |r| r.get::<_, i64>(0)).unwrap();
        let after = (n("SELECT COUNT(*) FROM develop_state"), n("SELECT COUNT(*) FROM image WHERE copy IS NOT NULL"), n("SELECT COUNT(*) FROM image_keyword"), n("SELECT COUNT(*) FROM collection_image"));
        assert_eq!(after, before, "before/after {before:?} {after:?}");
        assert_eq!(n("SELECT COUNT(*) FROM develop_step"), 3);
        assert_eq!(n("SELECT COUNT(*) FROM develop_snapshot"), 2, "snapshots of the previous library are carried");
        let (stars, flag, label, caption): (i64, i64, i64, String) = db
            .conn
            .query_row("SELECT i.stars, i.flag, i.label, i.caption FROM image i JOIN file d ON d.id = i.file WHERE d.name = 'p2.jpg' AND i.copy IS NULL", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap();
        assert_eq!((stars, flag, label, caption.as_str()), (5, 1, 3, "cap"));
        let settings: String = db.conn.query_row("SELECT s.settings FROM develop_state s JOIN file d ON d.id = s.file WHERE d.name = 'p0.jpg' AND s.copy = 'Copy 1'", [], |r| r.get(0)).unwrap();
        assert_eq!(settings, "{\"exposure\":9}");
        let name: String = db.conn.query_row("SELECT k.name FROM image_keyword ik JOIN keyword k ON k.id = ik.keyword JOIN keyword p ON p.id = k.parent", [], |r| r.get(0)).unwrap();
        assert_eq!(name, "Katze");
        drop(db);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn unusable_description_changes_nothing() {
        let d = tmp();
        let target = d.join("library-rebuild.sqlite");
        std::fs::write(&target, b"vorhandener Neuaufbau").unwrap();
        // roots.json missing
        assert!(rebuild(&target, &d.join("roots.json"), None, &|_| {}).is_err());
        // roots.json without root folder list
        std::fs::write(d.join("roots.json"), b"{}").unwrap();
        assert!(rebuild(&target, &d.join("roots.json"), None, &|_| {}).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"vorhandener Neuaufbau");
        assert!(!d.join("library-rebuild.sqlite.teil").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn running_library_is_never_replaced() {
        let d = tmp();
        let live = d.join("library.sqlite");
        std::fs::write(&live, b"echte Bibliothek").unwrap();
        std::fs::write(d.join("roots.json"), br#"{"roots": []}"#).unwrap();
        let e = rebuild(&live, &d.join("roots.json"), None, &|_| {}).unwrap_err();
        assert!(e.contains("existiert bereits"), "{e}");
        assert_eq!(std::fs::read(&live).unwrap(), b"echte Bibliothek");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Backup and restore end to end (test library): back up, change and remove photos, restore at the "next start",
    /// everything is back and the changed library is kept next to it.
    #[test]
    fn backup_and_restore_end_to_end() {
        let d = tmp();
        let lib = d.join("library.sqlite");
        let image = {
            let db = Db::open(&lib).unwrap();
            let root = db.create_root("/tmp/graineo-restore-test/", "test", "own", None).unwrap();
            let folder = db.create_folder(root, "", None).unwrap();
            db.conn.execute("INSERT INTO file(folder, name, format) VALUES(?1, 'Ä bild.jpg', 'JPG')", [folder]).unwrap();
            let file = db.conn.last_insert_rowid();
            db.conn.execute("INSERT INTO image(file, stars) VALUES(?1, 4)", [file]).unwrap();
            let image = db.conn.last_insert_rowid();
            let (p, n) = create_backup(&db).unwrap();
            assert!(p.starts_with(d.join("backups")) && n > 0);
            assert_eq!(check_backup(&p).unwrap().images, 1);
            // after the backup: rating changed, photo removed
            db.set_rating(&[image], Some(1), None, None).unwrap();
            db.remove_images(&[image], &[]).unwrap();
            assert_eq!(db.image_count(), 0);
            let info = schedule_restore(&lib, &p).unwrap();
            assert_eq!(info.images, 1);
            assert_eq!(pending_restore(&lib).as_deref(), Some(p.as_path()));
            image
        };
        // next start
        let done = apply_pending_restore(&lib).unwrap().unwrap();
        assert_eq!(done.images, 1);
        assert!(done.kept.as_ref().is_some_and(|k| k.exists()));
        assert!(apply_pending_restore(&lib).is_none(), "only once");
        let db = Db::open(&lib).unwrap();
        assert_eq!(db.conn.query_row("SELECT stars FROM image WHERE id=?1", [image], |r| r.get::<_, i64>(0)).unwrap(), 4);
        assert_eq!(db.file_path(db.file_of(image).unwrap()).unwrap(), PathBuf::from("/tmp/graineo-restore-test/Ä bild.jpg"));
        // the search index (not in the backup) is there again as empty tables
        assert!(db.conn.query_row("SELECT count(*) FROM search_word", [], |r| r.get::<_, i64>(0)).is_ok());
        let kept: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("library-before-restore-")).collect();
        assert!(!kept.is_empty(), "the library before the restore is kept");
        drop(db);
        // … and offered for restoring itself (GitHub 68), with changes that are still in its -wal
        let kept = list_kept(&lib);
        assert_eq!(kept.len(), 1);
        let c = rusqlite::Connection::open(&kept[0]).unwrap();
        c.pragma_update(None, "journal_mode", "WAL").unwrap();
        c.execute("CREATE TABLE late_change (x)", []).unwrap();
        assert!(std::fs::metadata(format!("{}-wal", kept[0].display())).unwrap().len() > 0);
        schedule_restore(&lib, &kept[0]).unwrap();
        apply_pending_restore(&lib).unwrap().unwrap();
        drop(c);
        let db = Db::open(&lib).unwrap();
        assert_eq!(db.conn.query_row("SELECT count(*) FROM late_change", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        drop(db);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// D1 (review 1.9.0): ids given after a backup are never given again once the backup is restored – also for a
    /// backup from before schema 23 (no `sqlite_sequence` yet).
    #[test]
    fn restored_backup_never_gives_an_id_twice() {
        let _serial = crate::db::migration_test_serial();
        for old_schema in [false, true] {
            let d = tmp();
            let lib = d.join("library.sqlite");
            let add = |db: &Db, folder: i64, name: &str| -> (i64, i64) {
                db.conn.execute("INSERT INTO file(folder, name, format) VALUES(?1, ?2, 'JPG')", rusqlite::params![folder, name]).unwrap();
                let file = db.conn.last_insert_rowid();
                db.conn.execute("INSERT INTO image(file) VALUES(?1)", [file]).unwrap();
                (file, db.conn.last_insert_rowid())
            };
            let (folder, given) = {
                let db = Db::open(&lib).unwrap();
                let root = db.create_root("/tmp/graineo-ids-test/", "test", "own", None).unwrap();
                let folder = db.create_folder(root, "", None).unwrap();
                add(&db, folder, "a.jpg");
                let backup = d.join("library-2026-01-01.sqlite");
                if old_schema {
                    // as schema 22 left it: no AUTOINCREMENT, no sqlite_sequence; the same first photo
                    let c = rusqlite::Connection::open(&backup).unwrap();
                    c.execute_batch(&crate::db::SCHEMA.replace("PRIMARY KEY AUTOINCREMENT", "PRIMARY KEY")).unwrap();
                    c.pragma_update(None, "user_version", 22).unwrap();
                    c.execute("INSERT INTO info(name, value) VALUES('schema_compatible', '20')", []).unwrap();
                    let attach = format!("ATTACH DATABASE '{}' AS live", lib.display());
                    c.execute_batch(&attach).unwrap();
                    c.execute_batch("INSERT INTO root_folder SELECT * FROM live.root_folder; INSERT INTO folder SELECT * FROM live.folder; INSERT INTO file SELECT * FROM live.file; INSERT INTO image SELECT * FROM live.image; DETACH DATABASE live;").unwrap();
                    assert_eq!(c.query_row("SELECT count(*) FROM sqlite_master WHERE name = 'sqlite_sequence'", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
                } else {
                    db.conn.execute("VACUUM INTO ?1", [backup.to_string_lossy()]).unwrap();
                }
                let given: Vec<(i64, i64)> = (0..3).map(|i| add(&db, folder, &format!("n{i}.jpg"))).collect();
                schedule_restore(&lib, &backup).unwrap();
                (folder, given)
            };
            apply_pending_restore(&lib).unwrap().unwrap();
            let db = Db::open(&lib).unwrap();
            let (file, image) = add(&db, folder, "x1.jpg");
            let (max_file, max_image) = given.iter().fold((0, 0), |a, b| (a.0.max(b.0), a.1.max(b.1)));
            assert!(file > max_file && image > max_image, "old schema {old_schema}: new photo got file {file} / image {image}, ids given after the backup went up to {max_file} / {max_image}");
            drop(db);
            std::fs::remove_dir_all(d).unwrap();
        }
    }

    /// D1: a rebuilt library goes on with the ids of the library it replaces.
    #[test]
    fn rebuilt_library_never_gives_an_id_twice() {
        let d = tmp();
        let previous = d.join("library.sqlite");
        let photos = d.join("fotos");
        std::fs::create_dir_all(&photos).unwrap();
        let highest = {
            let db = Db::open(&previous).unwrap();
            let root = db.create_root(&format!("{}/", photos.display()), "fotos", "own", None).unwrap();
            let folder = db.create_folder(root, "", None).unwrap();
            for i in 0..5 {
                db.conn.execute("INSERT INTO file(folder, name, format) VALUES(?1, ?2, 'JPG')", rusqlite::params![folder, format!("g{i}.jpg")]).unwrap();
                let f = db.conn.last_insert_rowid();
                db.conn.execute("INSERT INTO image(file) VALUES(?1)", [f]).unwrap();
            }
            write_roots(&db).unwrap();
            crate::id_sequence::highest_ever(&db.conn, &previous)
        };
        assert!(highest.file >= 5 && highest.image >= 5);
        let target = d.join("library-rebuild.sqlite");
        rebuild(&target, &roots_file(&previous), None, &|_| {}).unwrap();
        let db = Db::open(&target).unwrap();
        let folder: i64 = db.conn.query_row("SELECT id FROM folder LIMIT 1", [], |r| r.get(0)).unwrap();
        db.conn.execute("INSERT INTO file(folder, name, format) VALUES(?1, 'neu.jpg', 'JPG')", [folder]).unwrap();
        let file = db.conn.last_insert_rowid();
        db.conn.execute("INSERT INTO image(file) VALUES(?1)", [file]).unwrap();
        let image = db.conn.last_insert_rowid();
        assert!(file > highest.file && image > highest.image, "rebuild: file {file} / image {image}, previous up to {highest:?}");
        drop(db);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Regression (review 1.2.0, M2): the backup before a large action has its own name and never replaces the daily
    /// backup of the day; two actions give two backups; older ones of the same kind go after 7 days, the newest stays.
    #[test]
    fn action_backup_never_replaces_the_daily_one() {
        let d = tmp();
        let db = Db::open(&d.join("library.sqlite")).unwrap();
        db.conn.execute_batch("INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/fotos/', 'fotos', 'own'); INSERT INTO folder(id, root, path) VALUES(1, 1, ''); INSERT INTO file(id, folder, name, format) VALUES(10, 1, 'a.jpg', 'JPG'); INSERT INTO image(id, file) VALUES(20, 10);").unwrap();
        let (daily, _) = create_backup(&db).unwrap();
        let before = std::fs::read(&daily).unwrap();
        db.conn.execute("INSERT INTO file(id, folder, name, format) VALUES(11, 1, 'b.jpg', 'JPG')", []).unwrap();
        db.conn.execute("INSERT INTO image(id, file) VALUES(21, 11)", []).unwrap();
        let (a, _) = create_action_backup(&db, "merge").unwrap();
        let (b, _) = create_action_backup(&db, "merge").unwrap();
        assert_ne!(a, b, "one backup per action");
        assert!(a.starts_with(d.join("backups").join(ACTION_DIR)), "{}", a.display());
        assert!(a.file_name().unwrap().to_string_lossy().starts_with("library-before-merge-"));
        assert_eq!(std::fs::read(&daily).unwrap(), before, "the daily backup stays as it was");
        assert_eq!(list(&d.join("backups")), vec![daily.clone()], "not counted as a daily backup");
        assert_eq!(check_backup(&a).unwrap().images, 2);
        // older than 7 days: removed with the next backup of the same kind, another kind stays
        let old = |p: &Path| std::fs::File::options().write(true).open(p).unwrap().set_modified(sysdirs::clock::now() - std::time::Duration::from_secs(8 * 86_400)).unwrap();
        old(&a);
        let (other, _) = create_action_backup(&db, "delete-keywords").unwrap();
        old(&other);
        let (c, _) = create_action_backup(&db, "merge").unwrap();
        assert!(!a.exists() && b.exists() && c.exists() && other.exists());
        // only the backups older than 7 days go
        old(&c);
        old(&b);
        let (e, _) = create_action_backup(&db, "merge").unwrap();
        assert!(e.exists() && !b.exists() && !c.exists());
        drop(db);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A damaged or foreign backup is refused; the library stays untouched.
    #[test]
    fn restore_refuses_bad_backups() {
        let d = tmp();
        let lib = d.join("library.sqlite");
        drop(Db::open(&lib).unwrap());
        let junk = d.join("library-2026-01-01.sqlite");
        std::fs::write(&junk, b"kein SQLite").unwrap();
        assert!(schedule_restore(&lib, &junk).is_err());
        let other = d.join("other.sqlite");
        rusqlite::Connection::open(&other).unwrap().execute_batch("CREATE TABLE x(a)").unwrap();
        assert!(check_backup(&other).is_err(), "no graineo library");
        let newer = d.join("newer.sqlite");
        {
            let c = rusqlite::Connection::open(&newer).unwrap();
            c.execute_batch(&format!("CREATE TABLE image(id); CREATE TABLE info(name TEXT PRIMARY KEY, value TEXT); INSERT INTO info VALUES('schema_compatible', '{v}'); PRAGMA user_version={v};", v = crate::db::VERSION + 1)).unwrap();
        }
        assert!(check_backup(&newer).unwrap_err().contains("neueren Version"));
        // a marker pointing at a vanished backup: error, library untouched, marker gone
        std::fs::write(restore_marker(&lib), br#"{"backup": "/nonexistent/x.sqlite"}"#).unwrap();
        let before = std::fs::read(&lib).unwrap();
        assert!(apply_pending_restore(&lib).unwrap().is_err());
        assert_eq!(std::fs::read(&lib).unwrap(), before);
        assert!(!restore_marker(&lib).exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Rotation never pushes out a backup with far more photos than the newest (emptied or lost library).
    #[test]
    fn rotation_keeps_backups_of_a_fuller_library() {
        let d = tmp();
        let mk = |name: &str, images: usize| {
            let c = rusqlite::Connection::open(d.join(name)).unwrap();
            c.execute_batch(&format!("CREATE TABLE image(id INTEGER PRIMARY KEY); PRAGMA user_version={};", crate::db::VERSION)).unwrap();
            for _ in 0..images {
                c.execute("INSERT INTO image DEFAULT VALUES", []).unwrap();
            }
        };
        mk("library-2026-10-01.sqlite", 100);
        mk("library-2026-10-02.sqlite", 100);
        mk("library-2026-10-03.sqlite", 0);
        mk("library-2026-10-04.sqlite", 0);
        mk("library-2026-10-05.sqlite", 0);
        prune(&d);
        let l = list(&d);
        assert_eq!(l.len(), 5, "{l:?}");
        // normal growth: old ones go
        mk("library-2026-10-06.sqlite", 100);
        mk("library-2026-10-07.sqlite", 100);
        mk("library-2026-10-08.sqlite", 101);
        prune(&d);
        // the three newest and the monthly one (the first of October)
        let l = list(&d);
        assert_eq!(l.len(), KEEP + MONTHLY, "{l:?}");
        assert!(l[KEEP].ends_with("library-2026-10-01.sqlite"));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Keeping rule with made-up dates: one backup per day (with gaps) from late September to mid-November, cleaned up
    /// after each one like the app does. Always the three newest plus exactly one monthly backup.
    #[test]
    fn rotation_keeps_three_days_and_one_month() {
        let d = tmp();
        let mut days: Vec<String> = Vec::new();
        for (m, last) in [(9, 30), (10, 31), (11, 12)] {
            for t in 1..=last {
                // September only from the 25th; a gap (app not opened) on 31.10. and 5.–6.11.
                if (m == 9 && t < 25) || (m == 10 && t == 31) || (m == 11 && (t == 5 || t == 6)) {
                    continue;
                }
                days.push(format!("2026-{m:02}-{t:02}"));
            }
        }
        let names = |d: &Path| list(d).iter().map(|p| date_of(p)).collect::<Vec<_>>();
        for (i, day) in days.iter().enumerate() {
            // until 15.10. unpacked (as before the update), from then on packed
            let ext = if day.as_str() < "2026-10-15" { ".sqlite" } else { PACKED };
            std::fs::write(d.join(format!("library-{day}{ext}")), b"x").unwrap();
            prune(&d);
            let have = names(&d);
            assert!(have.len() <= KEEP + MONTHLY, "{day}: {have:?}");
            assert_eq!(have[..KEEP.min(i + 1)], days[i + 1 - KEEP.min(i + 1)..=i].iter().rev().cloned().collect::<Vec<_>>()[..], "{day}");
            let expected_monthly = match day.as_str() {
                "2026-09-25" | "2026-09-26" | "2026-09-27" => None,
                "2026-11-01" | "2026-11-02" | "2026-11-03" => Some("2026-10-01"),
                x if x < "2026-10-04" => Some("2026-09-25"),
                x if x < "2026-11-01" => Some("2026-10-01"),
                _ => Some("2026-11-01"),
            };
            assert_eq!(have.get(KEEP).map(String::as_str), expected_monthly, "{day}: {have:?}");
        }
        // what is left: 12., 11., 10.11. and the monthly backup 1.11. (packed)
        assert_eq!(names(&d), ["2026-11-12", "2026-11-11", "2026-11-10", "2026-11-01"]);
        assert!(list(&d).iter().all(|p| is_packed(p)));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Packing: the backup is a zstd file that unpacks to an intact library (quick_check) with the same content; the
    /// header names the photo count; a damaged packed file is refused (unpacking and checking).
    #[test]
    fn packed_backup_unpacks_to_an_intact_library() {
        let d = tmp();
        let db = Db::open(&d.join("library.sqlite")).unwrap();
        let root = db.create_root("/tmp/graineo-pack-test/", "test", "own", None).unwrap();
        let folder = db.create_folder(root, "", None).unwrap();
        for i in 0..500 {
            db.conn.execute("INSERT INTO file(folder, name, format) VALUES(?1, ?2, 'JPG')", rusqlite::params![folder, format!("bild-{i:04}.jpg")]).unwrap();
            let file = db.conn.last_insert_rowid();
            db.conn.execute("INSERT INTO image(file, stars) VALUES(?1, ?2)", rusqlite::params![file, i % 6]).unwrap();
        }
        let (p, n) = create_backup(&db).unwrap();
        assert!(is_packed(&p) && p.file_name().unwrap().to_string_lossy() == format!("library-{}.sqlite.zst", today()));
        assert_eq!(std::fs::read(&p).unwrap().len() as u64, n);
        let h = packed_header(&p).unwrap();
        assert_eq!(h["images"], 500);
        assert_eq!(h["schema"], crate::db::VERSION);
        assert!(n < h["size"].as_u64().unwrap() / 2, "packed {n}, unpacked {}", h["size"]);
        assert_eq!(image_count(&p), Some(500));
        let out = d.join("unpacked.sqlite");
        unpack(&p, &out).unwrap();
        assert_eq!(std::fs::metadata(&out).unwrap().len(), h["size"].as_u64().unwrap());
        {
            let c = rusqlite::Connection::open(&out).unwrap();
            assert_eq!(c.query_row("PRAGMA quick_check", [], |r| r.get::<_, String>(0)).unwrap(), "ok");
            assert_eq!(c.query_row("SELECT sum(stars) FROM image", [], |r| r.get::<_, i64>(0)).unwrap(), (0..500).map(|i| i % 6).sum::<i64>());
        }
        assert_eq!(check_backup(&p).unwrap(), BackupInfo { images: 500, schema: crate::db::VERSION });
        // nothing left over: no temporary files in the target or next to the library
        let stray: Vec<_> = std::fs::read_dir(&d).unwrap().chain(std::fs::read_dir(d.join("backups")).unwrap()).flatten().filter(|e| e.file_name().to_string_lossy().contains(".tmp")).collect();
        assert!(stray.is_empty(), "{stray:?}");
        // damaged in the middle: refused
        let mut b = std::fs::read(&p).unwrap();
        let m = b.len() / 2;
        b[m] ^= 0x5a;
        let bad = d.join("library-2026-01-01.sqlite.zst");
        std::fs::write(&bad, &b).unwrap();
        assert!(check_backup(&bad).is_err());
        assert!(schedule_restore(&d.join("library.sqlite"), &bad).is_err());
        drop(db);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Restoring an old unpacked backup (from before 0.107.0) still works; the next backup of the same day replaces it
    /// packed.
    #[test]
    fn restore_from_old_unpacked_backup() {
        let d = tmp();
        let lib = d.join("library.sqlite");
        let old = d.join("backups").join(format!("library-{}.sqlite", today()));
        {
            let db = Db::open(&lib).unwrap();
            let root = db.create_root("/tmp/graineo-old-test/", "test", "own", None).unwrap();
            let folder = db.create_folder(root, "", None).unwrap();
            db.conn.execute("INSERT INTO file(folder, name, format) VALUES(?1, 'a.jpg', 'JPG')", [folder]).unwrap();
            let file = db.conn.last_insert_rowid();
            db.conn.execute("INSERT INTO image(file, stars) VALUES(?1, 5)", [file]).unwrap();
            std::fs::create_dir_all(d.join("backups")).unwrap();
            db.conn.execute("VACUUM INTO ?1", [old.to_string_lossy()]).unwrap();
            assert!(!due(&db), "the unpacked backup of today counts");
            assert_eq!(list(&d.join("backups")), vec![old.clone()]);
            db.conn.execute("DELETE FROM image", []).unwrap();
            schedule_restore(&lib, &old).unwrap();
        }
        let done = apply_pending_restore(&lib).unwrap().unwrap();
        assert_eq!(done.images, 1);
        let db = Db::open(&lib).unwrap();
        assert_eq!(db.image_count(), 1);
        assert!(!d.join("library.sqlite.wiederherstellen").exists());
        // "Jetzt sichern" on the same day: the packed backup replaces the unpacked one of the day
        let (p, _) = create_backup(&db).unwrap();
        assert_eq!(list(&d.join("backups")), vec![p]);
        drop(db);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Second target (e.g. the NAS): gets the packed backup, is cleaned up by the same rule, its packed and old
    /// unpacked backups can be restored.
    #[test]
    fn second_target_gets_packed_backups() {
        let d = tmp();
        let lib = d.join("library.sqlite");
        let nas = d.join("nas");
        std::fs::create_dir_all(&nas).unwrap();
        // old backups on the NAS: three unpacked from earlier days (one of them a real library), one foreign file
        for day in ["2026-09-01", "2026-09-02"] {
            std::fs::write(nas.join(format!("library-{day}.sqlite")), b"x").unwrap();
        }
        std::fs::write(nas.join("notizen.txt"), b"bleibt").unwrap();
        let p = {
            let db = Db::open(&lib).unwrap();
            let root = db.create_root("/tmp/graineo-nas-test/", "test", "own", None).unwrap();
            let folder = db.create_folder(root, "", None).unwrap();
            db.conn.execute("INSERT INTO file(folder, name, format) VALUES(?1, 'n.jpg', 'JPG')", [folder]).unwrap();
            let file = db.conn.last_insert_rowid();
            db.conn.execute("INSERT INTO image(file, stars) VALUES(?1, 3)", [file]).unwrap();
            db.conn.execute("VACUUM INTO ?1", [nas.join("library-2026-09-03.sqlite").to_string_lossy()]).unwrap();
            db.set_info("backup_dir2", &nas.to_string_lossy()).unwrap();
            let (p, _) = create_backup(&db).unwrap();
            p
        };
        let copy = nas.join(p.file_name().unwrap().to_string_lossy().replacen("library-", &format!("library-{}-", computer_tag()), 1));
        assert_eq!(std::fs::read(&copy).unwrap(), std::fs::read(&p).unwrap());
        // the untagged backups of older versions stay (whose they are is unknown); all are listed
        let l = list(&nas);
        assert_eq!(l.len(), 4, "{l:?}");
        assert_eq!(l[0], copy, "newest first");
        assert!(nas.join("notizen.txt").exists());
        assert_eq!(check_backup(&copy).unwrap().images, 1);
        assert_eq!(check_backup(&nas.join("library-2026-09-03.sqlite")).unwrap().images, 1);
        // restore from the NAS copy
        schedule_restore(&lib, &copy).unwrap();
        assert_eq!(apply_pending_restore(&lib).unwrap().unwrap().images, 1);
        assert_eq!(Db::open(&lib).unwrap().image_count(), 1);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// D4 (review 1.9.0): a second target that is not reachable is noted (once a notice, not silently skipped) and
    /// caught up as soon as it is back; the copy there is checked.
    #[test]
    fn unreachable_second_target_is_noted_and_caught_up() {
        let d = tmp();
        let lib = d.join("library.sqlite");
        let nas = d.join("nas-away");
        let db = Db::open(&lib).unwrap();
        db.conn.execute_batch("INSERT INTO root_folder(id, path, name, origin) VALUES(1, '/fotos/', 'fotos', 'own'); INSERT INTO folder(id, root, path) VALUES(1, 1, ''); INSERT INTO file(id, folder, name, format) VALUES(10, 1, 'a.jpg', 'JPG'); INSERT INTO image(id, file) VALUES(20, 10);").unwrap();
        db.set_info("backup_dir2", &nas.to_string_lossy()).unwrap();
        let (p, _) = create_backup(&db).unwrap();
        assert_eq!(db.info(SECOND_MISSED).as_deref(), Some(p.file_name().unwrap().to_string_lossy().as_ref()), "the missing copy is noted");
        assert!(second_notice(std::time::Duration::from_secs(60)).is_some_and(|t| t.contains("nas-away")), "the user is told");
        assert!(second_due(&db), "to be caught up");
        // the NAS is back
        std::fs::create_dir_all(&nas).unwrap();
        match catch_up_second(&db).unwrap() {
            SecondCopy::Copied(c) => assert_eq!(std::fs::read(&c).unwrap(), std::fs::read(&p).unwrap()),
            other => panic!("{other:?}"),
        }
        assert!(db.info(SECOND_MISSED).is_none() && db.info(SECOND_LAST).is_some());
        assert!(!second_due(&db));
        let left: Vec<String> = std::fs::read_dir(&nas).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with('.')).collect();
        assert!(left.is_empty(), "no side file on the target: {left:?}");
        drop(db);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// D3 (review 1.9.0): side files of backups cut off by quitting (also under the name up to 1.9.0) are removed by
    /// the next backup; a running one (written to within 15 minutes) and foreign files stay.
    #[test]
    fn leftovers_of_cut_off_backups_are_removed() {
        let d = tmp();
        let lib = d.join("library.sqlite");
        let db = Db::open(&lib).unwrap();
        let old = sysdirs::clock::now() - std::time::Duration::from_secs(3 * 3600);
        let stale = [".library-sicherung-4242-0.sqlite.tmp", ".library-sicherung-4242-0.sqlite.tmp-journal", ".library-backup-4243-1.sqlite.tmp"];
        for n in stale.iter().chain([".library-backup-4244-0.sqlite.tmp", ".other.tmp"].iter()) {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        for n in stale.iter().chain([".other.tmp"].iter()) {
            std::fs::File::options().write(true).open(d.join(n)).unwrap().set_modified(old).unwrap();
        }
        create_backup(&db).unwrap();
        for n in stale {
            assert!(!d.join(n).exists(), "{n} must be removed");
        }
        assert!(d.join(".library-backup-4244-0.sqlite.tmp").exists(), "a backup still being written stays");
        assert!(d.join(".other.tmp").exists(), "foreign files stay");
        drop(db);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Two computers back up into the same second target: each cleans up only its own.
    #[test]
    fn second_target_prunes_only_own_backups() {
        assert_eq!(backup_parts("library-macmini-2026-10-30.sqlite.zst"), Some((Some("macmini"), "2026-10-30")));
        assert_eq!(backup_parts("library-2026-10-30.sqlite"), Some((None, "2026-10-30")));
        assert_eq!(backup_parts("library-Mac-2026-10-30.sqlite"), None);
        let d = sysdirs::process::temp_dir().join(format!("graineo-sicherung-zwei-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for day in 1..=9 {
            for host in ["a", "b"] {
                std::fs::write(d.join(format!("library-{host}-2026-10-0{day}{PACKED}")), b"x").unwrap();
            }
        }
        prune_own(&d, Some("a"));
        let count = |h: &str| list(&d).iter().filter(|p| p.to_string_lossy().contains(&format!("library-{h}-"))).count();
        assert_eq!(count("a"), KEEP + MONTHLY);
        assert_eq!(count("b"), 9, "the other computer's backups stay");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn prune_only_touches_daily_backups() {
        assert!(is_daily_backup("library-2026-10-30.sqlite"));
        assert!(is_daily_backup("library-2026-10-30.sqlite.zst"));
        for no in ["library-vor-0.36.0-20261030-114030.sqlite", "library-vor-0.9.1.sqlite", "library-rebuild.sqlite", "library-2026-10-30.sqlite-wal", "library-2026-1-30.sqlite", "x-2026-10-30.sqlite", "library-2026-10-30.zst", "library-2026-10-30.sqlite.zst.tmp"] {
            assert!(!is_daily_backup(no), "{no}");
        }
        let d = sysdirs::process::temp_dir().join(format!("graineo-sicherung-rotation-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for n in ["library-vor-0.9.1.sqlite", "library-vor-0.36.0-20261030-114030.sqlite", "library-2026-10-01.sqlite", "library-2026-10-02.sqlite"] {
            std::fs::write(d.join(n), b"x").unwrap();
        }
        let l = list(&d);
        assert_eq!(l.len(), 2, "{l:?}");
        assert!(l[0].ends_with("library-2026-10-02.sqlite"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
