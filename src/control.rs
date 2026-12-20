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

    fn lock_path() -> PathBuf {
        let mut path = pidfile_path().into_os_string();
        path.push(".lock");
        PathBuf::from(path)
    }

    /// Take the single-instance lock, or report the PID that already holds it.
    pub fn acquire_instance() -> Result<InstanceGuard, String> {
        use std::os::fd::AsRawFd;
        let path = lock_path();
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

    /// Whether an overlay instance currently holds the single-instance lock.
    pub fn instance_running() -> bool {
        use std::os::fd::AsRawFd;
        let path = lock_path();
        let file = match std::fs::OpenOptions::new().write(true).open(&path) {
            Ok(f) => f,
            Err(_) => return false,
        };
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            // We got it, so nobody else holds it; release immediately.
            unsafe {
                let _ = libc::flock(file.as_raw_fd(), libc::LOCK_UN);
            }
            false
        } else {
            io::Error::last_os_error().kind() == io::ErrorKind::WouldBlock
        }
    }

    pub fn process_exists(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
            return Path::new(&format!("/proc/{pid}")).exists();
        };
        // The comm field is `(name)` and may itself contain spaces or `)`;
        // the process state is the first field after the last `)`.
        let state = stat
            .rfind(')')
            .and_then(|close| stat[close + 1..].trim_start().chars().next());
        // Zombies (and dead tasks) are not running instances.
        match state {
            Some('Z') | Some('X') | Some('x') | None => false,
            Some(_) => true,
        }
    }

    /// Fallback identity check when `/proc/<pid>/exe` cannot be read: compare
    /// the kernel's 15-character comm name with our executable's file name.
    fn comm_matches(pid: u32, current_exe: &Path) -> bool {
        let Some(name) = current_exe.file_name() else {
            return false;
        };
        let expected: String = name.to_string_lossy().chars().take(15).collect();
        std::fs::read_to_string(format!("/proc/{pid}/comm"))
            .map(|comm| comm.trim_end() == expected)
            .unwrap_or(false)
    }

    /// Whether `pid` is actually a deltatune executable, not an unrelated
    /// process that reused the PID from a stale PID file.
    fn is_deltatune_process(pid: u32) -> bool {
        let Ok(current) = std::env::current_exe() else {
            return false;
        };
        match std::fs::read_link(format!("/proc/{pid}/exe")) {
            // Compare executable *names*, not full paths: after a NixOS or
            // package upgrade the running instance still lives at the old
            // store path (or shows as "... (deleted)") while this command runs
            // from the new one. The name still rules out an unrelated process
            // that reused a stale PID.
            Ok(proc_exe) => exe_names_match(&proc_exe, &current),
            Err(_) => comm_matches(pid, &current),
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
        if !process_exists(pid) {
            return Err(format!(
                "stale PID file {}: process {pid} is not running",
                path.display()
            ));
        }
        if !instance_running() {
            return Err(format!(
                "stale PID file {}: no running deltatune instance",
                path.display()
            ));
        }
        if !is_deltatune_process(pid) {
            return Err(format!(
                "stale PID file {}: process {pid} is not deltatune",
                path.display()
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
        CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, STILL_ACTIVE, WPARAM,
    };
    use windows::Win32::System::Threading::{
        CreateMutexW, GetExitCodeProcess, OpenMutexW, OpenProcess,
        PROCESS_QUERY_LIMITED_INFORMATION, SYNCHRONIZATION_ACCESS_RIGHTS,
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

    /// Whether an overlay instance currently holds the single-instance mutex.
    pub fn instance_running() -> bool {
        // SYNCHRONIZE (0x0010_0000): only need the right to open/close it.
        match unsafe {
            OpenMutexW(
                SYNCHRONIZATION_ACCESS_RIGHTS(0x0010_0000),
                false,
                INSTANCE_MUTEX,
            )
        } {
            Ok(handle) => {
                unsafe {
                    let _ = CloseHandle(handle);
                }
                true
            }
            Err(_) => false,
        }
    }

    pub fn process_exists(pid: u32) -> bool {
        if pid == 0 {
            return false;
        }
        let Ok(handle) = (unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) })
        else {
            return false;
        };
        let mut code = 0u32;
        let ok = unsafe { GetExitCodeProcess(handle, &mut code) }.is_ok();
        unsafe {
            let _ = CloseHandle(handle);
        }
        ok && code == STILL_ACTIVE.0 as u32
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
        if !process_exists(pid) {
            return Err(format!(
                "stale PID file {}: process {pid} is not running",
                path.display()
            ));
        }
        if !instance_running() {
            return Err(format!(
                "stale PID file {}: no running deltatune instance",
                path.display()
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
pub use platform::{
    acquire_instance, instance_running, pidfile_path, process_exists, signal_running, InstanceGuard,
};

/// Wait until the single-instance lock is released, polling every 50 ms.
/// Returns `true` when the instance has exited, `false` on timeout.
#[cfg(any(windows, target_os = "linux"))]
pub fn wait_for_exit(timeout: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if !instance_running() {
            return true;
        }
        let now = std::time::Instant::now();
        if now >= deadline {
            return false;
        }
        let remaining = deadline - now;
        std::thread::sleep(remaining.min(std::time::Duration::from_millis(50)));
    }
}

#[cfg(any(windows, target_os = "linux"))]
fn already_running_message() -> String {
    match read_pidfile(&pidfile_path()).filter(|pid| process_exists(*pid)) {
        Some(pid) => format!(
            "deltatune is already running (pid {pid}); use --toggle, --reload or --set to control it"
        ),
        None => "deltatune is already running; use --toggle, --reload or --set to control it"
            .to_string(),
    }
}

/// Whether two executable paths name the same program. The kernel appends
/// " (deleted)" to `/proc/<pid>/exe` when the running binary was replaced.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn exe_names_match(proc_exe: &Path, current: &Path) -> bool {
    let name = |p: &Path| {
        p.file_name().map(|n| {
            n.to_string_lossy()
                .trim_end_matches(" (deleted)")
                .to_string()
        })
    };
    match (name(proc_exe), name(current)) {
        (Some(a), Some(b)) => !a.is_empty() && a == b,
        _ => false,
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
        // The test binary exists, but it does not hold the instance lock.
        write_pidfile(&path, std::process::id()).unwrap();
        let err = signal_running(&path, RunningSignal::Reload).unwrap_err();
        // A real overlay may be running on the machine running the tests; then
        // the lock is held, but its window still does not belong to this pid.
        if !instance_running() {
            assert!(err.contains("stale PID file"), "{err}");
        }
        assert!(process_exists(std::process::id()));
        assert!(!process_exists(0));
        assert!(!process_exists(u32::MAX));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn exe_names_match_across_upgrades() {
        let new = Path::new("/nix/store/bbb-deltatune/bin/deltatune");
        assert!(exe_names_match(
            Path::new("/nix/store/aaa-deltatune/bin/deltatune"),
            new
        ));
        assert!(exe_names_match(
            Path::new("/nix/store/aaa-deltatune/bin/deltatune (deleted)"),
            new
        ));
        assert!(!exe_names_match(Path::new("/usr/bin/firefox"), new));
        assert!(!exe_names_match(Path::new("/"), new));
    }
}
