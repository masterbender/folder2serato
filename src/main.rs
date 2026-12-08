// No console window for the GUI on Windows release builds.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

//! folder2serato - mirror folders (and all sub folders) as crates in Serato DJ.
//!
//! Without arguments a small window opens. For scripting:
//!
//!   folder2serato sync [PATH...] [--full] [--dry-run] [--force] [--quit-serato] [--launch]
//!   folder2serato list
//!   folder2serato remove PATH

mod gui;
mod platform;
mod scan;
mod serato;
mod state;
mod sync;

use state::State;
use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // macOS passes -psn_... when started from Finder in some cases
    if args.is_empty() || args.iter().all(|a| a.starts_with("-psn")) {
        return match gui::run() {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("GUI error: {e}");
                ExitCode::FAILURE
            }
        };
    }
    cli(&args)
}

fn usage() -> ExitCode {
    eprintln!(
        "folder2serato - mirror folders (incl. sub folders) as crates in Serato DJ\n\n\
         usage:\n  folder2serato                    open the window\n  \
         folder2serato sync [PATH...]     sync PATHs (added if new) or all folders\n  \
         folder2serato list               list synced folders\n  \
         folder2serato remove PATH        stop syncing PATH, delete its crates\n\n\
         sync options:\n  --full          ignore the scan cache\n  \
         --dry-run       show what would change\n  \
         --force         sync even if Serato has unsaved changes\n  \
         --quit-serato   quit Serato first (it must be closed while syncing)\n  \
         --launch        start Serato afterwards"
    );
    ExitCode::from(64)
}

fn cli(args: &[String]) -> ExitCode {
    let flag = |f: &str| args.iter().any(|a| a == f);
    let paths: Vec<&String> = args.iter().skip(1).filter(|a| !a.starts_with("--")).collect();
    let mut state = State::load();
    let mut log = |s: String| println!("{s}");

    let (targets, remove) = match args[0].as_str() {
        "list" => {
            if state.roots.is_empty() {
                println!("No folders synced yet.");
            }
            for (root, r) in &state.roots {
                println!("{root}\n    crate '{}', {} folders, {} tracks -> {}",
                         r.name, r.folder_count, r.track_count, r.serato.serato_dir);
            }
            return ExitCode::SUCCESS;
        }
        "sync" => {
            let mut targets = vec![];
            for p in &paths {
                match state.add_root(Path::new(p)) {
                    Ok(root) => targets.push(root),
                    Err(e) => {
                        eprintln!("{p}: {e}");
                        return ExitCode::FAILURE;
                    }
                }
            }
            (targets, vec![])
        }
        "remove" => {
            let Some(p) = paths.first() else { return usage() };
            let key = platform::canonical(Path::new(p)).unwrap_or_else(|_| p.to_string());
            if !state.roots.contains_key(&key) {
                eprintln!("Not a synced folder: {key}");
                return ExitCode::FAILURE;
            }
            (vec![], vec![key])
        }
        _ => return usage(),
    };

    let opts = sync::Options { full: flag("--full"), dry_run: flag("--dry-run"), force: flag("--force") };
    if flag("--quit-serato") && !opts.dry_run
        && let Some(app) = serato::running_app() {
            println!("Quitting {app}…");
            if !serato::quit_app() {
                eprintln!("Serato did not quit in time.");
                return ExitCode::from(2);
            }
        }
    match sync::run(&mut state, &targets, &remove, opts, &mut log) {
        Ok(_) => {
            if flag("--launch") && !opts.dry_run {
                serato::launch_app();
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("\n! {e}");
            if matches!(e, sync::SyncError::Unexported { .. }) {
                eprintln!("  Nothing was written. Use --force to sync anyway.");
                ExitCode::from(3)
            } else {
                ExitCode::from(2)
            }
        }
    }
}
