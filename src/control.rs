#[cfg(not(windows))]
use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

pub const PID_FILENAME: &str = "deltatune.pid";

#[cfg(windows)]
pub use platform::{
    HOST_CLASS, WM_APP_MEDIA, WM_APP_QUIT, WM_APP_RELAYOUT, WM_APP_RELOAD, WM_APP_TOGGLE,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunningSignal {
    Toggle,
    Reload,
    Quit,
}

#[cfg(not(windows))]
pub fn pidfile_path_from(runtime_dir: Option<&OsStr>, uid: u32) -> PathBuf {
    match runtime_dir {
        Some(dir) if !dir.is_empty() => PathBuf::from(dir).join(PID_FILENAME),
        _ => PathBuf::from(format!("/tmp/deltatune-{uid}.pid")),
    }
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

#[cfg(target_os = "linux")]
mod platform {
    use super::*;

    impl RunningSignal {
        fn signal(self) -> i32 {
            match self {
                RunningSignal::Toggle => libc::SIGUSR2,
                RunningSignal::Reload => libc::SIGUSR1,
                RunningSignal::Quit => libc::SIGTERM,
            }
        }
    }

    pub fn pidfile_path() -> PathBuf {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR");
        let uid = unsafe { libc::getuid() };
        pidfile_path_from(runtime.as_deref(), uid)
    }

    /// Held for the lifetime of the overlay service; the kernel drops the
    /// `flock` when the process exits, even if it crashes.
    pub struct InstanceGuard {
        _file: std::fs::File,
    }

    /// Take the single-instance lock, or report the PID that already holds it.
    pub fn acquire_instance() -> Result<InstanceGuard, String> {
        use std::os::fd::AsRawFd;
        let mut path = pidfile_path().into_os_string();
        path.push(".lock");
        let path = PathBuf::from(path);
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(|e| format!("cannot open lock file {}: {e}", path.display()))?;
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc != 0 {
            return Err(already_running_message());
        }
        Ok(InstanceGuard { _file: file })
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
}

#[cfg(windows)]
mod platform {
    use super::*;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, WPARAM,
    };
    use windows::Win32::System::Threading::{
        CreateMutexW, OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_FORMAT,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, GetWindowThreadProcessId, PostMessageW, WM_APP,
    };

    /// Window class of the hidden host window that receives control messages.
    pub const HOST_CLASS: PCWSTR = w!("DeltaTuneHost");
    /// Per-session mutex that keeps a second overlay service from starting.
    const INSTANCE_MUTEX: PCWSTR = w!("Local\\DeltaTune.SingleInstance");

    pub const WM_APP_MEDIA: u32 = WM_APP + 1;
    pub const WM_APP_RELAYOUT: u32 = WM_APP + 2;
    pub const WM_APP_TOGGLE: u32 = WM_APP + 3;
    pub const WM_APP_RELOAD: u32 = WM_APP + 4;
    pub const WM_APP_QUIT: u32 = WM_APP + 5;

    /// Held for the lifetime of the overlay service. Windows releases the
    /// mutex when the process exits, even if it crashes.
    pub struct InstanceGuard(HANDLE);

    impl Drop for InstanceGuard {
        fn drop(&mut self) {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    /// Take the single-instance mutex, or report the PID that already holds it.
    pub fn acquire_instance() -> Result<InstanceGuard, String> {
        let handle = unsafe { CreateMutexW(None, false, INSTANCE_MUTEX) }
            .map_err(|e| format!("cannot create instance mutex: {e}"))?;
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = CloseHandle(handle);
            }
            return Err(already_running_message());
        }
        Ok(InstanceGuard(handle))
    }

    pub fn pidfile_path() -> PathBuf {
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            return PathBuf::from(dir).join("deltatune").join(PID_FILENAME);
        }
        std::env::temp_dir().join(PID_FILENAME)
    }

    pub fn process_is_deltatune(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            return false;
        };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_FORMAT(0),
                windows::core::PWSTR(buf.as_mut_ptr()),
                &mut len,
            )
        }
        .is_ok();
        unsafe {
            let _ = CloseHandle(handle);
        }
        if !ok {
            return false;
        }
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        let stem = Path::new(&path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        stem.eq_ignore_ascii_case("deltatune")
    }

    /// The running service's host window, if it belongs to `pid`.
    fn host_window(pid: u32) -> Option<HWND> {
        let hwnd = unsafe { FindWindowW(HOST_CLASS, PCWSTR::null()) }.ok()?;
        let mut owner = 0u32;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
        (owner == pid).then_some(hwnd)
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
        let hwnd = host_window(pid).ok_or_else(|| {
            format!("deltatune process {pid} is running but its control window was not found")
        })?;
        let msg = match kind {
            RunningSignal::Toggle => WM_APP_TOGGLE,
            RunningSignal::Reload => WM_APP_RELOAD,
            RunningSignal::Quit => WM_APP_QUIT,
        };
        unsafe { PostMessageW(Some(hwnd), msg, WPARAM(0), LPARAM(0)) }
            .map_err(|e| format!("failed to signal deltatune process {pid}: {e}"))?;
        Ok(pid)
    }
}

#[cfg(any(windows, target_os = "linux"))]
pub use platform::{acquire_instance, pidfile_path, process_is_deltatune, signal_running};

#[cfg(any(windows, target_os = "linux"))]
fn already_running_message() -> String {
    match read_pidfile(&pidfile_path()).filter(|pid| process_is_deltatune(*pid)) {
        Some(pid) => format!(
            "deltatune is already running (pid {pid}); use --toggle, --reload or --set to control it"
        ),
        None => "deltatune is already running; use --toggle, --reload or --set to control it"
            .to_string(),
    }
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

    #[cfg(not(windows))]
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
