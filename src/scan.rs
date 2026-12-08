//! Library-independent folder scanning with an mtime cache.
//!
//! The result, a [`FolderTree`], is what every library backend (Serato now;
//! Engine DJ, Rekordbox, ... later) turns into crates/playlists.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

pub const AUDIO_EXTENSIONS: [&str; 10] =
    ["mp3", "m4a", "mp4", "aac", "alac", "aif", "aiff", "wav", "flac", "ogg"];
const SKIP_DIRS: [&str; 3] = ["$RECYCLE.BIN", "System Volume Information", "RECYCLER"];

/// relative dir -> (mtime_ns, audio files, sub dirs)
pub type DirCache = BTreeMap<String, (i64, Vec<String>, Vec<String>)>;

pub struct FolderTree {
    /// relative folder ("" = the synced folder itself, "/"-separated) -> absolute
    /// paths of the audio files directly inside it, sorted by name.
    pub folders: BTreeMap<String, Vec<PathBuf>>,
    pub cache: DirCache,
    pub listed: usize,
    pub cached: usize,
}

impl FolderTree {
    pub fn track_count(&self) -> usize {
        self.folders.values().map(Vec::len).sum()
    }

    /// Folder name parts of a relative folder ("" -> []).
    pub fn parts(rel: &str) -> Vec<&str> {
        if rel.is_empty() { vec![] } else { rel.split('/').collect() }
    }

    /// Tracks per folder, optionally including all tracks of sub folders.
    pub fn members(&self, include_subfolders: bool) -> BTreeMap<String, Vec<PathBuf>> {
        let mut members = self.folders.clone();
        if include_subfolders {
            // deepest first, so each parent receives its complete subtree
            let mut rels: Vec<String> = members.keys().filter(|r| !r.is_empty()).cloned().collect();
            rels.sort_by_key(|r| std::cmp::Reverse(r.matches('/').count()));
            for rel in rels {
                let parent = rel.rsplit_once('/').map(|(p, _)| p.to_string()).unwrap_or_default();
                let child = members[&rel].clone();
                members.get_mut(&parent).expect("parent scanned").extend(child);
            }
        }
        members
    }
}

pub fn mtime_ns(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos() as i64)
        .unwrap_or(0)
}

fn is_audio(name: &str) -> bool {
    name.rsplit_once('.')
        .map(|(_, ext)| AUDIO_EXTENSIONS.contains(&ext.to_lowercase().as_str()))
        .unwrap_or(false)
}

fn skip(name: &str) -> bool {
    // hidden files, any DJ software's own folders, Windows system folders
    name.starts_with('.') || name.starts_with("_Serato_") || name == "Engine Library"
        || SKIP_DIRS.contains(&name)
}

/// Walk `root`. Directories whose mtime is unchanged are taken from `cache`
/// instead of being listed again (unless `full`).
pub fn scan(root: &Path, cache: &DirCache, full: bool, log: &mut dyn FnMut(String)) -> FolderTree {
    let mut tree = FolderTree { folders: BTreeMap::new(), cache: BTreeMap::new(), listed: 0, cached: 0 };
    let mut stack = vec![String::new()];
    while let Some(rel) = stack.pop() {
        let dir = if rel.is_empty() { root.to_path_buf() } else { root.join(&rel) };
        let Ok(meta) = fs::metadata(&dir) else { continue };
        let mtime = mtime_ns(&meta);
        let (files, subdirs) = match cache.get(&rel).filter(|c| !full && c.0 == mtime) {
            Some(c) => {
                tree.cached += 1;
                (c.1.clone(), c.2.clone())
            }
            None => {
                let Ok(entries) = fs::read_dir(&dir) else {
                    log(format!("  ! cannot read {}", dir.display()));
                    continue;
                };
                let (mut files, mut subdirs) = (Vec::new(), Vec::new());
                for e in entries.flatten() {
                    let name = e.file_name().to_string_lossy().to_string();
                    if skip(&name) {
                        continue;
                    }
                    let Ok(ft) = e.file_type() else { continue };
                    if ft.is_dir() {
                        subdirs.push(name);
                    } else if is_audio(&name) && (ft.is_file() || e.path().is_file()) {
                        files.push(name);
                    }
                }
                files.sort_by_key(|s| s.to_lowercase());
                subdirs.sort_by_key(|s| s.to_lowercase());
                tree.listed += 1;
                (files, subdirs)
            }
        };
        tree.folders.insert(rel.clone(), files.iter().map(|f| dir.join(f)).collect());
        for d in &subdirs {
            stack.push(if rel.is_empty() { d.clone() } else { format!("{rel}/{d}") });
        }
        tree.cache.insert(rel, (mtime, files, subdirs));
    }
    tree
}
