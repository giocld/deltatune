use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

pub const PID_FILENAME: &str = "deltatune.pid";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunningSignal {
    Toggle,
    Reload,
}

impl RunningSignal {
    fn signal(self) -> i32 {
        match self {
            RunningSignal::Toggle => libc::SIGUSR2,
            RunningSignal::Reload => libc::SIGUSR1,
        }
    }
}

pub fn pidfile_path_from(runtime_dir: Option<&OsStr>, uid: u32) -> PathBuf {
    match runtime_dir {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir).join(PID_FILENAME),
        _ => PathBuf::from(format!("/tmp/deltatune-{uid}.pid")),
    }
}

pub fn pidfile_path() -> PathBuf {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR");
    let uid = unsafe { libc::getuid() };
    pidfile_path_from(runtime.as_deref(), uid)
}

pub fn write_pidfile(path: &Path, pid: u32) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            std::fs::create_dir_all(dir)?;
        }
    }
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(format!(".tmp.{pid}"));
    let tmp = PathBuf::from(tmp);
    let write_result = std::fs::write(&tmp, format!("{pid}\n"));
    if let Err(e) = write_result {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

pub fn read_pidfile(path: &Path) -> Option<u32> {
    let raw = std::fs::read_to_string(path).ok()?;
    let pid = raw.trim().parse::<u32>().ok()?;
    if pid == 0 {
        None
    } else {
        Some(pid)
    }
}

pub fn remove_pidfile_if(path: &Path, own_pid: u32) -> io::Result<()> {
    if read_pidfile(path) == Some(own_pid) {
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e),
        }
    } else {
        Ok(())
    }
}

pub struct PidFile {
    path: PathBuf,
    pid: u32,
}

impl PidFile {
    pub fn create(path: PathBuf) -> io::Result<Self> {
        let pid = std::process::id();
        write_pidfile(&path, pid)?;
        Ok(Self { path, pid })
    }

    pub fn cleanup(&self) {
        let _ = remove_pidfile_if(&self.path, self.pid);
    }
}

impl Drop for PidFile {
    fn drop(&mut self) {
        self.cleanup();
    }
}

pub fn process_is_deltatune(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    match std::fs::read_to_string(format!("/proc/{pid}/comm")) {
        Ok(comm) => comm.trim() == "deltatune",
        Err(_) => false,
    }
}

fn send_signal(pid: u32, signal: i32) -> io::Result<()> {
    if pid == 0 || pid > i32::MAX as u32 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid pid"));
    }
    let rc = unsafe { libc::kill(pid as libc::pid_t, signal) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn signal_running(path: &Path, kind: RunningSignal) -> Result<u32, String> {
    let pid = read_pidfile(path).ok_or_else(|| {
        format!(
            "no running deltatune instance (no valid PID file at {})",
            path.display()
        )
    })?;
    if !process_is_deltatune(pid) {
        return Err(format!(
            "stale PID file {}: process {} is not deltatune",
            path.display(),
            pid
        ));
    }
    send_signal(pid, kind.signal())
        .map_err(|e| format!("failed to signal deltatune process {pid}: {e}"))?;
    Ok(pid)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    static NEXT_DIR: AtomicU32 = AtomicU32::new(0);

    fn temp_dir(tag: &str) -> PathBuf {
        let n = NEXT_DIR.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "deltatune-control-test-{}-{}-{}",
            std::process::id(),
            tag,
            n
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn pidfile_path_uses_runtime_dir_or_uid_fallback() {
        assert_eq!(
            pidfile_path_from(Some(OsStr::new("/run/user/1000")), 1000),
            PathBuf::from("/run/user/1000/deltatune.pid")
        );
        assert_eq!(
            pidfile_path_from(Some(OsStr::new("")), 1000),
            PathBuf::from("/tmp/deltatune-1000.pid")
        );
        assert_eq!(
            pidfile_path_from(None, 42),
            PathBuf::from("/tmp/deltatune-42.pid")
        );
    }

    #[test]
    fn pidfile_write_read_and_safe_removal() {
        let dir = temp_dir("pid");
        let path = dir.join("deltatune.pid");
        assert_eq!(read_pidfile(&path), None);

        write_pidfile(&path, 4242).unwrap();
        assert_eq!(read_pidfile(&path), Some(4242));

        remove_pidfile_if(&path, 9999).unwrap();
        assert_eq!(read_pidfile(&path), Some(4242));

        remove_pidfile_if(&path, 4242).unwrap();
        assert!(!path.exists());
        assert_eq!(read_pidfile(&path), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pidfile_ignores_garbage() {
        let dir = temp_dir("garbage");
        let path = dir.join("deltatune.pid");
        std::fs::write(&path, "not a pid\n").unwrap();
        assert_eq!(read_pidfile(&path), None);
        std::fs::write(&path, "0\n").unwrap();
        assert_eq!(read_pidfile(&path), None);
        remove_pidfile_if(&path, 0).unwrap();
        assert!(path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pidfile_guard_removes_only_own_pid() {
        let dir = temp_dir("guard");
        let path = dir.join("deltatune.pid");
        {
            let guard = PidFile::create(path.clone()).unwrap();
            assert_eq!(read_pidfile(&path), Some(std::process::id()));
            write_pidfile(&path, 5555).unwrap();
            drop(guard);
        }
        assert_eq!(read_pidfile(&path), Some(5555));

        {
            let _guard = PidFile::create(path.clone()).unwrap();
        }
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_missing_or_stale_running_instance() {
        let dir = temp_dir("signal");
        let path = dir.join("missing.pid");
        assert!(signal_running(&path, RunningSignal::Toggle).is_err());
        // Current test binary is not named "deltatune", so the pid is stale.
        write_pidfile(&path, std::process::id()).unwrap();
        let err = signal_running(&path, RunningSignal::Reload).unwrap_err();
        assert!(err.contains("stale PID file"), "{err}");
        assert!(!process_is_deltatune(0));
        assert!(!process_is_deltatune(u32::MAX));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
