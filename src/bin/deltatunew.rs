#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
#[path = "../logfile.rs"]
mod logfile;

#[cfg(windows)]
fn main() {
    use std::process::{Command, Stdio};

    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            log_error(&format!("deltatunew: cannot locate own executable: {e}"));
            std::process::exit(1);
        }
    };
    let target = exe.with_file_name("deltatune.exe");
    if !target.exists() {
        log_error(&format!("deltatunew: {} not found", target.display()));
        std::process::exit(1);
    }
    let log_path = logfile::default_log_path();
    let (out, err) = match logfile::open_log_append(&log_path).and_then(|f| Ok((f.try_clone()?, f)))
    {
        Ok((a, b)) => (Stdio::from(a), Stdio::from(b)),
        Err(_) => (Stdio::null(), Stdio::null()),
    };

    let mut cmd = Command::new(&target);
    cmd.args(std::env::args_os().skip(1))
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    match cmd.spawn() {
        Ok(_child) => {}
        Err(e) => {
            log_error(&format!(
                "deltatunew: failed to start {}: {e}",
                target.display()
            ));
            std::process::exit(1);
        }
    }
}

#[cfg(windows)]
fn log_error(message: &str) {
    use std::io::Write;
    let path = logfile::default_log_path();
    if let Ok(mut file) = logfile::open_log_append(&path) {
        let _ = writeln!(file, "{message}");
    }
}

#[cfg(not(windows))]
fn main() {
    eprintln!("deltatunew: this launcher is only available on Windows (use deltatune --detach)");
    std::process::exit(1);
}
