//! Orchestration: scan synced folders once, hand the folder trees to the
//! library backend(s), update the state. Only Serato DJ exists today; other
//! libraries would get their own plan/apply step next to Serato's.

use crate::scan;
use crate::serato;
use crate::state::State;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Instant;

#[derive(Debug)]
pub enum SyncError {
    AppRunning(String),
    /// Serato has unsaved library changes that a sync would overwrite.
    Unexported { dir: String, count: i64 },
    Io(std::io::Error),
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            SyncError::AppRunning(app) => write!(f, "{app} is running. Close it first."),
            SyncError::Unexported { dir, count } => write!(
                f,
                "Serato has {count} change(s), for example new analysis, that it has not saved \
                 to {dir} yet. Syncing now would overwrite them. Start Serato and quit it normally \
                 (it saves on quit), then sync again."
            ),
            SyncError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl From<std::io::Error> for SyncError {
    fn from(e: std::io::Error) -> Self {
        SyncError::Io(e)
    }
}

#[derive(Default, Clone, Copy)]
pub struct Options {
    /// ignore the scan cache
    pub full: bool,
    pub dry_run: bool,
    /// sync even if Serato has unsaved changes
    pub force: bool,
}

/// Sync `targets` (root keys of `state.roots`; empty = all) and remove `remove`
/// (deletes the crates it created). Missing folders (drive unplugged) are
/// skipped. Returns the number of changes written.
pub fn run(state: &mut State, targets: &[String], remove: &[String], opts: Options,
           log: &mut dyn FnMut(String)) -> Result<usize, SyncError> {
    if !opts.dry_run
        && let Some(app) = serato::running_app() {
            return Err(SyncError::AppRunning(app));
        }
    let t0 = Instant::now();
    let mut targets: Vec<String> = if targets.is_empty() && remove.is_empty() {
        state.roots.keys().cloned().collect()
    } else {
        targets.to_vec()
    };
    targets.retain(|r| !remove.contains(r) && state.roots.contains_key(r));

    // ---- scan + plan, grouped by Serato folder (= drive)
    struct Item {
        root: String,
        plan: Option<serato::Plan>, // None = being removed
        tree: Option<scan::FolderTree>,
    }
    let mut groups: BTreeMap<String, Vec<Item>> = BTreeMap::new();
    for root in remove {
        let Some(r) = state.roots.get(root) else { continue };
        if Path::new(&r.serato.serato_dir).is_dir() {
            groups.entry(r.serato.serato_dir.clone()).or_default()
                .push(Item { root: root.clone(), plan: None, tree: None });
        } else {
            log(format!("Drive not connected. Removing {root} from the list without touching its crates."));
            if !opts.dry_run {
                state.roots.remove(root);
            }
        }
    }
    for root in &targets {
        let r = &state.roots[root];
        if !Path::new(root).is_dir() {
            log(format!("Skipping {root} (not found, drive not connected?)"));
            continue;
        }
        log(format!("Syncing {root}  ->  crate '{}'", r.name));
        let ts = Instant::now();
        let tree = scan::scan(Path::new(root), &r.dir_cache, opts.full, log);
        log(format!(
            "  {} folders ({} read, {} cached), {} tracks, scanned in {:.2}s",
            tree.folders.len(), tree.listed, tree.cached, tree.track_count(), ts.elapsed().as_secs_f64()
        ));
        let plan = serato::plan(&r.name, Path::new(&r.volume_root), r.include_subfolder_tracks, &tree, log);
        groups.entry(r.serato.serato_dir.clone()).or_default()
            .push(Item { root: root.clone(), plan: Some(plan), tree: Some(tree) });
    }

    // ---- safety first: never overwrite changes Serato has not exported yet
    if !opts.force && !opts.dry_run {
        for (dir, items) in &groups {
            let Some(count) = serato::unexported_changes(Path::new(dir)).filter(|n| *n > 0) else { continue };
            let plans: Vec<&serato::Plan> = items.iter().filter_map(|i| i.plan.as_ref()).collect();
            let prev: Vec<&serato::RootState> = items.iter().map(|i| &state.roots[&i.root].serato).collect();
            let db_fp = state.serato.db_fp.get(dir).copied().flatten();
            if serato::apply(Path::new(dir), &plans, &prev, db_fp, true, &mut |_| {})?.changes > 0 {
                return Err(SyncError::Unexported { dir: dir.clone(), count });
            }
        }
    }

    // ---- apply
    let mut total = 0;
    for (dir, items) in groups {
        let plans: Vec<&serato::Plan> = items.iter().filter_map(|i| i.plan.as_ref()).collect();
        let prev: Vec<&serato::RootState> = items.iter().map(|i| &state.roots[&i.root].serato).collect();
        let db_fp = state.serato.db_fp.get(&dir).copied().flatten();
        let res = serato::apply(Path::new(&dir), &plans, &prev, db_fp, opts.dry_run, log)?;
        total += res.changes;
        if opts.dry_run {
            continue;
        }
        state.serato.db_fp.insert(dir.clone(), res.db_fp);
        for item in items {
            let (Some(plan), Some(tree)) = (item.plan, item.tree) else {
                state.roots.remove(&item.root);
                log(format!("Removed {}", item.root));
                continue;
            };
            let r = state.roots.get_mut(&item.root).expect("root exists");
            let mut tracks: Vec<String> = plan.tracks.into_iter().collect();
            tracks.sort();
            r.serato.crate_fp = plan.crates.keys()
                .filter_map(|f| res.crate_fp.get(f).map(|v| (f.clone(), v.clone())))
                .collect();
            r.serato.crates = plan.crates.into_keys().collect();
            r.serato.tracks = tracks;
            r.folder_count = tree.folders.len();
            r.track_count = tree.track_count();
            r.dir_cache = tree.cache;
            r.last_sync = chrono_now();
        }
    }
    if !opts.dry_run {
        state.save()?;
    }
    let msg = match (opts.dry_run, total) {
        (true, n) => format!("{n} change(s) would be made (dry run, nothing written)."),
        (false, 0) => "Already in sync, nothing written.".into(),
        (false, n) => format!("{n} change(s) written. Serato picks them up on its next start."),
    };
    log(format!("Done in {:.2}s. {msg}", t0.elapsed().as_secs_f64()));
    Ok(total)
}

fn chrono_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
