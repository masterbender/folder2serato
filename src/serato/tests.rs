//! Sync scenarios against a temporary fake drive; the real library is never touched.

use super::format::{build_crate, build_database, build_track_record, parse_database, read_crate_tracks};
use super::*;
use crate::scan;
use std::collections::BTreeMap;
use std::path::PathBuf;

struct Drive {
    _tmp: tempfile::TempDir,
    vol: PathBuf,
    root: PathBuf,
    serato: PathBuf,
    prev: RootState,
    cache: scan::DirCache,
    db_fp: Option<(i64, u64)>,
}

impl Drive {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let vol = tmp.path().canonicalize().unwrap();
        let d = Drive {
            root: vol.join("DJ"),
            serato: vol.join("_Serato_"),
            vol,
            _tmp: tmp,
            prev: RootState::default(),
            cache: Default::default(),
            db_fp: None,
        };
        for f in ["House/a.mp3", "House/Deep/b.mp3", "Techno/c.flac", "Techno/notes.txt", ".hidden/d.mp3"] {
            d.touch(f);
        }
        d
    }

    fn touch(&self, rel: &str) {
        let p = self.root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, b"").unwrap();
    }

    fn sync(&mut self, include_sub: bool) -> usize {
        let tree = scan::scan(&self.root, &self.cache, false, &mut |_| {});
        let plan = plan("DJ", &self.vol, include_sub, &tree, &mut |_| {});
        let res = apply(&self.serato, &[&plan], &[&self.prev], self.db_fp, false, &mut |_| {}).unwrap();
        self.prev = RootState {
            serato_dir: self.serato.to_string_lossy().into(),
            crates: plan.crates.keys().cloned().collect(),
            tracks: plan.tracks.iter().cloned().collect(),
            crate_fp: res.crate_fp,
        };
        self.cache = tree.cache;
        self.db_fp = res.db_fp;
        res.changes
    }

    fn crates(&self) -> BTreeMap<String, Vec<String>> {
        fs::read_dir(self.serato.join("Subcrates"))
            .unwrap()
            .flatten()
            .map(|e| (e.file_name().to_string_lossy().into(), read_crate_tracks(&fs::read(e.path()).unwrap())))
            .collect()
    }

    fn db_paths(&self) -> Vec<String> {
        let db = parse_database(&fs::read(self.serato.join("database V2")).unwrap());
        let mut p: Vec<String> = db.records.into_iter().filter_map(|(p, _)| p).collect();
        p.sort();
        p
    }
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn initial_sync_builds_crate_tree() {
    let mut d = Drive::new();
    d.sync(false);
    let expected: BTreeMap<String, Vec<String>> = [
        ("DJ.crate", vec![]),
        ("DJ%%House.crate", vec!["DJ/House/a.mp3"]),
        ("DJ%%House%%Deep.crate", vec!["DJ/House/Deep/b.mp3"]),
        ("DJ%%Techno.crate", vec!["DJ/Techno/c.flac"]),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), strings(&v)))
    .collect();
    assert_eq!(d.crates(), expected);
    assert_eq!(d.db_paths(), strings(&["DJ/House/Deep/b.mp3", "DJ/House/a.mp3", "DJ/Techno/c.flac"]));
}

#[test]
fn resync_without_changes_writes_nothing() {
    let mut d = Drive::new();
    d.sync(false);
    assert_eq!(d.sync(false), 0);
}

#[test]
fn resync_adds_and_removes() {
    let mut d = Drive::new();
    d.sync(false);
    fs::remove_dir_all(d.root.join("Techno")).unwrap();
    fs::remove_file(d.root.join("House/a.mp3")).unwrap();
    d.touch("Breaks/new.mp3");
    d.sync(false);
    let names: Vec<String> = d.crates().into_keys().collect();
    assert_eq!(names, strings(&["DJ%%Breaks.crate", "DJ%%House%%Deep.crate", "DJ%%House.crate", "DJ.crate"]));
    assert_eq!(d.crates()["DJ%%House.crate"], Vec::<String>::new());
    assert_eq!(d.db_paths(), strings(&["DJ/Breaks/new.mp3", "DJ/House/Deep/b.mp3"]));
}

#[test]
fn foreign_crates_and_tracks_are_left_alone() {
    let mut d = Drive::new();
    fs::create_dir_all(d.serato.join("Subcrates")).unwrap();
    fs::write(d.serato.join("Subcrates/My Crate.crate"), build_crate(&strings(&["Other/x.mp3"]))).unwrap();
    fs::write(d.serato.join("database V2"), build_database(b"", vec![build_track_record("Other/x.mp3", "mp3", 1)]))
        .unwrap();
    d.sync(false);
    fs::remove_dir_all(&d.root).unwrap();
    fs::create_dir_all(&d.root).unwrap();
    d.sync(false);
    let names: Vec<String> = d.crates().into_keys().collect();
    assert_eq!(names, strings(&["DJ.crate", "My Crate.crate"]));
    assert_eq!(d.db_paths(), strings(&["Other/x.mp3"]));
}

#[test]
fn serato_records_are_preserved() {
    // a record as Serato exports it after analysis must survive a resync unchanged
    let mut d = Drive::new();
    d.sync(false);
    let mut inner = format::tlv(b"pfil", &format::utf16("DJ/House/a.mp3"));
    inner.extend(format::tlv(b"tbpm", &format::utf16("124.00")));
    let analysed = format::tlv(b"otrk", &inner);
    let db = parse_database(&fs::read(d.serato.join("database V2")).unwrap());
    let records = db.records.into_iter().map(|(p, r)| if p.as_deref() == Some("DJ/House/a.mp3") { analysed.clone() } else { r });
    fs::write(d.serato.join("database V2"), build_database(&db.header, records)).unwrap();
    d.touch("House/new.mp3");
    d.sync(false);
    let db = parse_database(&fs::read(d.serato.join("database V2")).unwrap());
    assert!(db.records.iter().any(|(_, r)| *r == analysed));
}

#[test]
fn include_subfolder_tracks() {
    let mut d = Drive::new();
    d.sync(true);
    let c = d.crates();
    let mut root = c["DJ.crate"].clone();
    root.sort();
    assert_eq!(root, strings(&["DJ/House/Deep/b.mp3", "DJ/House/a.mp3", "DJ/Techno/c.flac"]));
    let mut house = c["DJ%%House.crate"].clone();
    house.sort();
    assert_eq!(house, strings(&["DJ/House/Deep/b.mp3", "DJ/House/a.mp3"]));
}

#[test]
fn crate_separator_in_folder_name_is_sanitized() {
    let mut d = Drive::new();
    d.touch("50%%Off/x.mp3");
    d.sync(false);
    assert!(d.crates().contains_key("DJ%%50%Off.crate"));
}

#[test]
fn renaming_top_crate_replaces_crates() {
    let mut d = Drive::new();
    d.sync(false);
    let tree = scan::scan(&d.root, &d.cache, false, &mut |_| {});
    let p = plan("Renamed", &d.vol, false, &tree, &mut |_| {});
    apply(&d.serato, &[&p], &[&d.prev], d.db_fp, false, &mut |_| {}).unwrap();
    assert!(d.crates().keys().all(|k| k.starts_with("Renamed")));
}
