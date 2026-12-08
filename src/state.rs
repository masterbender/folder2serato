//! Persistent state: the synced folders, the scan cache, and per-library
//! bookkeeping (what each library backend created, so it can clean up later).

use crate::scan::DirCache;
use crate::{platform, serato};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

const VERSION: u32 = 2;

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Root {
    /// Name of the top crate/playlist (default: folder name).
    pub name: String,
    pub volume_root: String,
    /// Parent crates also contain the tracks of all sub folders.
    pub include_subfolder_tracks: bool,
    pub dir_cache: DirCache,
    pub last_sync: i64,
    pub folder_count: usize,
    pub track_count: usize,
    /// Serato DJ bookkeeping. Future libraries (Engine DJ, Rekordbox) get their own field.
    pub serato: serato::RootState,
}

#[derive(Serialize, Deserialize, Default, Debug, Clone)]
#[serde(default)]
pub struct State {
    pub version: u32,
    pub roots: BTreeMap<String, Root>,
    pub serato: serato::GlobalState,
}

pub fn state_file() -> PathBuf {
    dirs::data_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("folder2serato")
        .join("state.json")
}

impl State {
    pub fn load() -> State {
        fs::read(state_file())
            .ok()
            .and_then(|d| serde_json::from_slice::<State>(&d).ok())
            .filter(|s| s.version == VERSION)
            .unwrap_or(State { version: VERSION, ..Default::default() })
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = state_file();
        fs::create_dir_all(path.parent().expect("state dir"))?;
        let data = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, data)?;
        fs::rename(tmp, path)
    }

    /// Register a folder (not synced yet). Returns its canonical path.
    pub fn add_root(&mut self, folder: &Path) -> std::io::Result<String> {
        let root = platform::canonical(folder)?;
        if !Path::new(&root).is_dir() {
            return Err(std::io::Error::other(format!("not a folder: {root}")));
        }
        if !self.roots.contains_key(&root) {
            let vol = platform::volume_root(Path::new(&root));
            let name = Path::new(&root)
                .file_name()
                .or_else(|| vol.file_name())
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "Music".into());
            self.roots.insert(
                root.clone(),
                Root {
                    name: serato::sanitize_crate_name(&name),
                    volume_root: vol.to_string_lossy().to_string(),
                    serato: serato::RootState::new(&vol),
                    ..Default::default()
                },
            );
        }
        Ok(root)
    }
}
