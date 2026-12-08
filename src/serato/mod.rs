//! Serato DJ backend.
//!
//! Writes only Serato's legacy library files (`_Serato_/database V2` and
//! `_Serato_/Subcrates/*.crate`). Serato DJ 3+ keeps its real library in SQLite,
//! fingerprints the legacy files and re-imports them on its next start when they
//! changed. Verified with Serato DJ Pro 5.2 on macOS.

pub mod format;

use crate::platform;
use crate::scan::FolderTree;
use format::{build_crate, build_database, build_track_record, parse_database, read_crate_tracks};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

const MAX_FILENAME_BYTES: usize = 255;

// ------------------------------------------------------------------ state --

/// What this tool created in Serato for one synced folder.
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct RootState {
    /// `_Serato_` folder the crates live in (one per drive).
    pub serato_dir: String,
    /// crate files owned by this folder
    pub crates: Vec<String>,
    /// drive-relative track paths this folder added to `database V2`
    pub tracks: Vec<String>,
    /// crate file -> (content signature, mtime_ns, size) as last written/verified
    pub crate_fp: BTreeMap<String, (String, i64, u64)>,
}

impl RootState {
    pub fn new(volume_root: &Path) -> Self {
        RootState { serato_dir: serato_dir_for_volume(volume_root).to_string_lossy().into(), ..Default::default() }
    }
}

#[derive(Serialize, Deserialize, Default, Debug, Clone)]
#[serde(default)]
pub struct GlobalState {
    /// serato_dir -> (mtime_ns, size) of `database V2` after our last sync
    pub db_fp: BTreeMap<String, Option<(i64, u64)>>,
}

// ------------------------------------------------------------------ paths --

/// Serato keeps the system drive's library in `~/Music/_Serato_` and that of
/// every other drive in `<drive>/_Serato_` (paths relative to that drive).
pub fn serato_dir_for_volume(volume_root: &Path) -> PathBuf {
    if Some(volume_root.to_path_buf()) == platform::home_volume()
        && let Some(music) = dirs::audio_dir().or_else(|| dirs::home_dir().map(|h| h.join("Music"))) {
            return music.join("_Serato_");
        }
    volume_root.join("_Serato_")
}

/// Serato 3+ SQLite library belonging to a `_Serato_` folder, if present.
fn sqlite_for(serato_dir: &Path) -> Option<PathBuf> {
    let home = serato_dir_for_volume(&platform::home_volume().unwrap_or_default());
    let candidates: Vec<PathBuf> = if serato_dir == home {
        // macOS: ~/Library/Application Support/Serato/Library/root.sqlite (verified)
        // Windows: %APPDATA% / %LOCALAPPDATA%\Serato\Library\root.sqlite (unverified)
        [dirs::data_dir(), dirs::data_local_dir()]
            .into_iter()
            .flatten()
            .map(|d| d.join("Serato").join("Library").join("root.sqlite"))
            .collect()
    } else {
        vec![serato_dir.join("Library").join("location.sqlite")]
    };
    candidates.into_iter().find(|p| p.exists())
}

// -------------------------------------------------------------------- app --

#[cfg(target_os = "macos")]
const APPS: &[&str] = &["Serato DJ Pro", "Serato DJ Lite"];
#[cfg(windows)]
const APPS: &[&str] = &["Serato DJ Pro.exe", "Serato DJ Lite.exe"];
#[cfg(all(unix, not(target_os = "macos")))]
const APPS: &[&str] = &[]; // Serato does not run on Linux

/// Name of the running Serato app, if any.
pub fn running_app() -> Option<String> {
    APPS.iter()
        .find(|a| platform::process_running(a))
        .map(|a| a.trim_end_matches(".exe").to_string())
}

/// Quit Serato normally (it saves its library on quit). Waits up to 60 s.
pub fn quit_app() -> bool {
    for a in APPS.iter().filter(|a| platform::process_running(a)) {
        platform::request_quit(a);
    }
    for _ in 0..120 {
        if running_app().is_none() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    false
}

pub fn launch_app() {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").args(["-a", "Serato DJ Pro"]).spawn();
    #[cfg(windows)]
    {
        let exe = r"C:\Program Files\Serato\Serato DJ Pro\Serato DJ Pro.exe";
        if Path::new(exe).exists() {
            let _ = std::process::Command::new(exe).spawn();
        }
    }
}

pub fn can_launch() -> bool {
    cfg!(any(target_os = "macos", windows))
}

// ---------------------------------------------------------------- helpers --

pub fn path_key(path: &str) -> String {
    // macOS hands out NFD names, Serato may store NFC; volumes are case-insensitive
    path.nfc().collect::<String>().to_lowercase()
}

pub fn sanitize_crate_name(name: &str) -> String {
    let mut n = name.to_string();
    while n.contains("%%") {
        n = n.replace("%%", "%"); // "%%" is Serato's crate hierarchy separator
    }
    let n = n.trim();
    if n.is_empty() { "_".into() } else { n.into() }
}

fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("f2s-tmp");
    fs::write(&tmp, data)?;
    fs::rename(&tmp, path)?;
    remove_appledouble(path);
    Ok(())
}

/// macOS writes `._name` sidecars on exFAT/FAT drives; keep `_Serato_` clean.
fn remove_appledouble(path: &Path) {
    if let (Some(dir), Some(name)) = (path.parent(), path.file_name()) {
        let _ = fs::remove_file(dir.join(format!("._{}", name.to_string_lossy())));
    }
}

fn file_fp(path: &Path) -> Option<(i64, u64)> {
    fs::metadata(path).ok().map(|m| (crate::scan::mtime_ns(&m), m.len()))
}

fn signature(tracks: &[String]) -> String {
    // FNV-1a 64: only needs to be stable, not cryptographic
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in tracks.iter().flat_map(|t| t.bytes().chain([0u8])) {
        h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

fn pretty(fname: &str) -> String {
    fname.trim_end_matches(".crate").replace("%%", " / ")
}

// -------------------------------------------------------------------- plan --

/// Desired Serato content for one synced folder.
pub struct Plan {
    /// crate file name -> drive-relative track paths
    pub crates: BTreeMap<String, Vec<String>>,
    /// drive-relative paths of all tracks
    pub tracks: HashSet<String>,
}

pub fn plan(name: &str, volume_root: &Path, include_subfolders: bool, tree: &FolderTree,
            log: &mut dyn FnMut(String)) -> Plan {
    let rel = |p: &PathBuf| platform::drive_relative(p, volume_root);
    let tracks = tree.folders.values().flatten().map(rel).collect();
    let mut crates = BTreeMap::new();
    for (folder, members) in tree.members(include_subfolders) {
        let parts: Vec<String> = std::iter::once(name)
            .chain(FolderTree::parts(&folder))
            .map(sanitize_crate_name)
            .collect();
        let fname = format!("{}.crate", parts.join("%%"));
        if fname.len() > MAX_FILENAME_BYTES {
            log(format!("  ! skipping crate, name too long: {}", pretty(&fname)));
            continue;
        }
        crates.insert(fname, members.iter().map(rel).collect());
    }
    Plan { crates, tracks }
}

// ------------------------------------------------------------------- apply --

pub struct Applied {
    pub changes: usize,
    pub crate_fp: BTreeMap<String, (String, i64, u64)>,
    pub db_fp: Option<(i64, u64)>,
}

/// Bring one `_Serato_` folder (= one drive) in line with `plans`.
/// `prev` = bookkeeping of every folder involved, including folders being removed.
pub fn apply(serato_dir: &Path, plans: &[&Plan], prev: &[&RootState], prev_db_fp: Option<(i64, u64)>,
             dry_run: bool, log: &mut dyn FnMut(String)) -> std::io::Result<Applied> {
    let subcrates = serato_dir.join("Subcrates");
    if !dry_run {
        fs::create_dir_all(&subcrates)?;
    }
    let mut changes = 0;

    // ---- crates: write changed ones, delete ones we own that are gone
    let wanted: BTreeMap<&String, &Vec<String>> = plans.iter().flat_map(|p| p.crates.iter()).collect();
    let prev_fp: HashMap<&String, &(String, i64, u64)> = prev.iter().flat_map(|s| s.crate_fp.iter()).collect();
    let mut crate_fp = BTreeMap::new();
    for (&fname, &list) in &wanted {
        let path = subcrates.join(fname);
        let sig = signature(list);
        let fp = file_fp(&path);
        if let (Some((m, s)), Some(&old)) = (fp, prev_fp.get(fname))
            && *old == (sig.clone(), m, s) {
                crate_fp.insert(fname.clone(), old.clone());
                continue; // untouched since we wrote it, content still right
            }
        if let (Some((m, s)), Ok(data)) = (fp, fs::read(&path)) {
            let have = read_crate_tracks(&data);
            if have.len() == list.len() && have.iter().zip(list).all(|(a, b)| path_key(a) == path_key(b)) {
                crate_fp.insert(fname.clone(), (sig, m, s));
                continue; // same content (maybe re-exported by Serato): leave it
            }
        }
        changes += 1;
        log(format!("  + crate {} ({} tracks)", pretty(fname), list.len()));
        if !dry_run {
            write_atomic(&path, &build_crate(list))?;
            let (m, s) = file_fp(&path).unwrap_or_default();
            crate_fp.insert(fname.clone(), (sig, m, s));
        }
    }
    let mut stale: Vec<&String> = prev.iter().flat_map(|s| s.crates.iter()).filter(|f| !wanted.contains_key(f)).collect();
    stale.sort();
    stale.dedup();
    for fname in stale {
        let path = subcrates.join(fname);
        if path.exists() {
            changes += 1;
            log(format!("  - crate {}", pretty(fname)));
            if !dry_run {
                fs::remove_file(&path)?;
                remove_appledouble(&path);
            }
        }
    }

    // ---- database V2: add new tracks, drop tracks we added that are gone
    let db_path = serato_dir.join("database V2");
    let wanted_tracks: BTreeMap<String, &String> =
        plans.iter().flat_map(|p| p.tracks.iter()).map(|t| (path_key(t), t)).collect();
    let prev_added: HashSet<String> = prev.iter().flat_map(|s| s.tracks.iter()).map(|t| path_key(t)).collect();
    let mut db_fp = file_fp(&db_path);
    if db_fp.is_some() && db_fp == prev_db_fp && prev_added.len() == wanted_tracks.len()
        && wanted_tracks.keys().all(|k| prev_added.contains(k))
    {
        return Ok(Applied { changes, crate_fp, db_fp }); // nothing to do: skip parsing
    }

    let db = parse_database(&fs::read(&db_path).unwrap_or_default());
    let mut kept = Vec::with_capacity(db.records.len() + wanted_tracks.len());
    let mut present = HashSet::new();
    let (mut added, mut removed) = (0, 0);
    for (path, raw) in db.records {
        let Some(path) = path else {
            kept.push(raw);
            continue;
        };
        let key = path_key(&path);
        if wanted_tracks.contains_key(&key) {
            if present.insert(key) {
                kept.push(raw); // Serato's own record (BPM, key, analysis...) stays as is
            } else {
                removed += 1; // duplicate
            }
        } else if prev_added.contains(&key) {
            removed += 1; // a track we added that is gone / out of scope
        } else {
            kept.push(raw); // someone else's track: leave alone
        }
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as u32)
        .unwrap_or(0);
    for (key, t) in &wanted_tracks {
        if !present.contains(key) {
            let ext = t.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
            kept.push(build_track_record(t, &ext, now));
            added += 1;
        }
    }
    if added + removed > 0 {
        changes += added + removed;
        log(format!("  database V2: +{added} / -{removed} tracks"));
        if !dry_run {
            write_atomic(&db_path, &build_database(&db.header, kept))?;
            db_fp = file_fp(&db_path);
        }
    }
    Ok(Applied { changes, crate_fp, db_fp })
}

// ------------------------------------------------------------------ guard --

/// Number of tracks/crates Serato changed after its last export to the legacy
/// files (e.g. fresh analysis). Syncing triggers an import that would overwrite
/// them. Serato exports ~1 min after changes and on quit, so this is normally 0
/// unless it crashed or was force-quit. `None` = cannot tell.
///
/// Rows touched by an import carry exactly `last_import_revision`; rows changed
/// in Serato afterwards carry a higher revision until the next export.
pub fn unexported_changes(serato_dir: &Path) -> Option<i64> {
    let db = sqlite_for(serato_dir)?;
    let con = rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    con.query_row(
        "WITH s AS (SELECT max(last_export_revision, last_import_revision) AS rev FROM dbv2_status)
         SELECT (SELECT count(*) FROM asset, s WHERE revision > s.rev)
              + (SELECT count(*) FROM container, s WHERE revision > s.rev)
              + (SELECT count(*) FROM container_asset, s WHERE revision > s.rev)",
        [],
        |r| r.get(0),
    )
    .ok()
}

#[cfg(test)]
mod tests;
