//! OS specific helpers that are not tied to one DJ library.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Canonical absolute path as a plain string (no `\\?\` prefix on Windows).
pub fn canonical(path: &Path) -> std::io::Result<String> {
    let p = std::fs::canonicalize(path)?;
    let s = p.to_string_lossy().to_string();
    Ok(s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s))
}

/// Root of the drive/volume containing `path` (`/`, `/Volumes/USB`, `D:\`).
#[cfg(unix)]
pub fn volume_root(path: &Path) -> PathBuf {
    use std::os::unix::fs::MetadataExt;
    let dev = |p: &Path| std::fs::metadata(p).map(|m| m.dev()).ok();
    let mut cur = path.to_path_buf();
    let Some(d) = dev(&cur) else { return PathBuf::from("/") };
    while let Some(parent) = cur.parent() {
        if dev(parent) != Some(d) {
            return cur;
        }
        cur = parent.to_path_buf();
    }
    cur
}

#[cfg(windows)]
pub fn volume_root(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Prefix(_) | Component::RootDir => out.push(c.as_os_str()),
            _ => break,
        }
    }
    out
}

/// Drive containing the user's home folder (the "system drive").
pub fn home_volume() -> Option<PathBuf> {
    dirs::home_dir().map(|h| volume_root(&h))
}

/// Path of `file` relative to its drive root, `/`-separated.
pub fn drive_relative(file: &Path, volume_root: &Path) -> String {
    let rel = file.strip_prefix(volume_root).unwrap_or(file);
    rel.components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn quiet(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// Is a process with this exact name running? (Windows: image name incl. `.exe`)
pub fn process_running(name: &str) -> bool {
    #[cfg(windows)]
    {
        quiet(Command::new("tasklist").args(["/FI", &format!("IMAGENAME eq {name}"), "/NH"]))
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).contains(name))
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        quiet(Command::new("pgrep").args(["-x", name]))
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
}

/// Ask an application to quit normally (so it can save), like Cmd+Q / closing its window.
pub fn request_quit(name: &str) {
    #[cfg(target_os = "macos")]
    let _ = quiet(Command::new("osascript").args(["-e", &format!("quit app \"{name}\"")])).status();
    #[cfg(windows)]
    let _ = quiet(Command::new("taskkill").args(["/IM", name])).status();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = quiet(Command::new("pkill").args(["-TERM", "-x", name])).status();
}
