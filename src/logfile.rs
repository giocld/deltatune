#![allow(dead_code)]

use std::fs::OpenOptions;
use std::io;
use std::path::{Path, PathBuf};

pub const MAX_LOG_BYTES: u64 = 1024 * 1024;
const PID_FILENAME: &str = "deltatune.pid";

/// Log file path next to the PID file (the `--detach` log location).
/// The log keeps the PID file's name with a `.log` extension, so the
/// `/tmp/deltatune-<uid>.pid` fallback gets a per-user `/tmp/deltatune-<uid>.log`.
pub fn log_path_next_to_pidfile(pidfile: &Path) -> PathBuf {
    pidfile.with_extension("log")
}

/// Default log location for the windowless launcher, matching the PID file:
/// `%LOCALAPPDATA%\deltatune\deltatune.log` on Windows (fallback `%TEMP%`).
pub fn default_log_path() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            let pidfile = PathBuf::from(dir).join("deltatune").join(PID_FILENAME);
            return log_path_next_to_pidfile(&pidfile);
        }
    }
    log_path_next_to_pidfile(&std::env::temp_dir().join(PID_FILENAME))
}

/// Rotate `path` to `<path>.old` when it is larger than 1 MiB.
pub fn rotate_if_large(path: &Path) {
    let too_big = std::fs::metadata(path)
        .map(|m| m.len() > MAX_LOG_BYTES)
        .unwrap_or(false);
    if !too_big {
        return;
    }
    let mut old = path.as_os_str().to_os_string();
    old.push(".old");
    let old = PathBuf::from(old);
    let _ = std::fs::remove_file(&old);
    let _ = std::fs::rename(path, &old);
}

/// Open `path` for appending, creating parent directories and rotating an
/// oversized log first.
pub fn open_log_append(path: &Path) -> io::Result<std::fs::File> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    rotate_if_large(path);
    OpenOptions::new().create(true).append(true).open(path)
}

/// Last `max_lines` lines of `path`, for error reporting.
pub fn tail_lines(path: &Path, max_lines: usize) -> String {
    let Ok(text) = std::fs::read_to_string(path) else {
        return String::new();
    };
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_path_is_derived_from_pidfile_name() {
        let runtime = Path::new("runtime").join("deltatune.pid");
        assert_eq!(
            log_path_next_to_pidfile(&runtime),
            Path::new("runtime").join("deltatune.log")
        );

        let fallback = Path::new("tmp").join("deltatune-1000.pid");
        assert_eq!(
            log_path_next_to_pidfile(&fallback),
            Path::new("tmp").join("deltatune-1000.log")
        );
    }
}
