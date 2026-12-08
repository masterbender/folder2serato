# folder2serato

Mirror folders or whole drives, including all sub folders, as a crate tree in Serato DJ.
Sync again at any time: new folders and files appear, deleted or renamed ones disappear.

```
~/Music/DJ/                          Serato crates
├── House/                           DJ
│   ├── Deep/        ──────────►     ├── House
│   └── Tech/                        │   ├── Deep
└── Techno/                          │   └── Tech
                                     └── Techno
```

A single small program for macOS, Windows and Linux, written in Rust with an
[egui](https://github.com/emilk/egui) window. There is no runtime to install.

| Platform | Status |
|---|---|
| macOS | Tested with Serato DJ Pro 5.2, on the system disk and on exFAT USB drives |
| Windows | Builds in CI; **untested against Serato** (track path format and Serato's database location are assumptions) |
| Linux | Serato doesn't run on Linux. Use it to prepare USB drives for a Mac or Windows machine |

## Using it

Open the app. **Add folder…** lets you pick folders or drives, which are synced
right away. **Sync now** re-syncs everything in the list. Per folder you can:

- rename the **top crate** (default: the folder name)
- turn on **parent crates include sub folder tracks**
- **Remove** the folder from the list, which deletes its crates from Serato.
  Your music files are never touched.

Serato must be closed while syncing. If it is running, the app offers to quit it
normally (Serato saves its library on quit) and starts it again afterwards.
Drives that are not plugged in are skipped.

### Command line

```sh
folder2serato sync [PATH...]   # sync PATHs (added if new), or every folder in the list
folder2serato list
folder2serato remove PATH
#   --dry-run  --full (ignore scan cache)  --force  --quit-serato  --launch
```

(On Windows the release build is a GUI app, so command-line output is not shown.)

## How it works

Serato DJ 3 and later keep the library in SQLite, but they still read the legacy
"DBv2" files in `_Serato_/`:

- `database V2`: the track list
- `Subcrates/Parent%%Child.crate`: one file per crate

Serato fingerprints these files and, when they have changed, re-imports them on
its next start. folder2serato only writes these files. It never writes to Serato's
SQLite databases (it only reads them for the safety check below).

- **Where files go:** folders on the system drive use `~/Music/_Serato_`. Other
  drives use `<drive>/_Serato_` with drive-relative paths, which is how Serato
  handles external drives, so the crates travel with the drive.
- **Ownership:** only crates and track entries the tool created are ever removed.
  Your own crates and tracks are left alone.
- **Your analysis is kept:** on a re-import, the values in `database V2` win.
  Serato writes its analysis (BPM, key, …) back into `database V2` about a minute
  after a change and again on quit, and the tool keeps those entries byte-for-byte.
  Beatgrid, overview and BPM are also written into the music files' own tags on quit.
- **Safety check:** if Serato crashed before saving, its SQLite library holds
  changes newer than its last export (revision greater than
  max(last export, last import)). A sync would overwrite those, so the tool
  refuses and asks you to start and quit Serato once first (or to sync anyway).
- **Speed:** the state file (`folder2serato/state.json` in the app-data folder)
  caches each folder's listing by its modification time and fingerprints the
  files written. Re-syncs only read changed folders and only write changed crates.
  If nothing changed, nothing is written and Serato skips the import.
  On 2,000 folders with 50,000 tracks: first sync 0.9 s, no-op re-sync 0.14 s.

The folders are the source of truth: tracks you add to a synced crate inside
Serato are overwritten on the next sync.

## Project layout

```
src/
  main.rs          CLI entry, opens the GUI without arguments
  gui.rs           the window
  sync.rs          orchestration: scan folders, run library backends, save state
  scan.rs          library-independent folder scan with mtime cache
  state.rs         synced folders + per-library bookkeeping
  platform.rs      drives, paths, processes (macOS / Windows / Linux)
  serato/          Serato DJ backend (file format, paths, safety check)
```

Other libraries (Engine DJ, Rekordbox, …) can be added as a sibling of
`serato/`: a `plan` from the shared folder scan, an `apply`, and their own
section in each folder's state.

## Building

```sh
cargo test
cargo run --release            # run the app
scripts/bundle-macos.sh        # → dist/folder2serato.app
```

The GitHub Actions workflow (`.github/workflows/build.yml`) builds a universal
macOS `.app`, a Windows `.exe` and a Linux binary. Pushing a `v*` tag attaches
them to a GitHub release.
