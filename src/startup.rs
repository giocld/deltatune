pub fn install() -> Result<String, String> {
    #[cfg(windows)]
    {
        platform::install()
    }
    #[cfg(target_os = "linux")]
    {
        platform::install()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err("startup installation is not supported on this platform".into())
    }
}

pub fn uninstall() -> Result<String, String> {
    #[cfg(windows)]
    {
        platform::uninstall()
    }
    #[cfg(target_os = "linux")]
    {
        platform::uninstall()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err("startup installation is not supported on this platform".into())
    }
}

/// Whether the per-user autostart entry currently exists.
#[allow(dead_code)]
pub fn is_installed() -> bool {
    #[cfg(windows)]
    {
        platform::is_installed()
    }
    #[cfg(target_os = "linux")]
    {
        platform::is_installed()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        false
    }
}

#[cfg(windows)]
mod platform {
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS};
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegGetValueW, RegSetValueExW, HKEY,
        HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    };

    const RUN_KEY_STR: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    const VALUE_NAME: PCWSTR = w!("DeltaTune");
    const VALUE_NAME_STR: &str = "DeltaTune";

    fn set_run_value(data: &str) -> Result<(), String> {
        unsafe {
            let mut hkey = HKEY::default();
            let status = RegCreateKeyExW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            );
            if status != ERROR_SUCCESS {
                return Err(format!(
                    "cannot open registry key HKCU\\{RUN_KEY_STR} (error {})",
                    status.0
                ));
            }
            let wide: Vec<u16> = data.encode_utf16().chain(std::iter::once(0)).collect();
            let bytes: Vec<u8> = wide.iter().flat_map(|u| u.to_le_bytes()).collect();
            let status = RegSetValueExW(hkey, VALUE_NAME, None, REG_SZ, Some(&bytes));
            let _ = RegCloseKey(hkey);
            if status != ERROR_SUCCESS {
                return Err(format!(
                    "cannot write registry value {VALUE_NAME_STR} (error {})",
                    status.0
                ));
            }
            Ok(())
        }
    }

    pub fn install() -> Result<String, String> {
        let exe =
            std::env::current_exe().map_err(|e| format!("cannot locate own executable: {e}"))?;
        let dir = exe
            .parent()
            .ok_or_else(|| "cannot determine executable directory".to_string())?;
        let launcher = dir.join("deltatunew.exe");
        let command = if launcher.exists() {
            format!("\"{}\"", launcher.display())
        } else {
            eprintln!(
                "deltatune: warning: {} was not found; falling back to deltatune.exe (a console window may flash at login)",
                launcher.display()
            );
            format!("\"{}\"", exe.display())
        };
        set_run_value(&command)?;
        Ok(format!(
            "installed startup entry: HKCU\\{RUN_KEY_STR}\\{VALUE_NAME_STR} -> {command}"
        ))
    }

    pub fn uninstall() -> Result<String, String> {
        let status = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE_NAME) };
        if status == ERROR_SUCCESS {
            Ok(format!(
                "removed startup entry: HKCU\\{RUN_KEY_STR}\\{VALUE_NAME_STR}"
            ))
        } else if status == ERROR_FILE_NOT_FOUND || status == ERROR_PATH_NOT_FOUND {
            Ok(format!(
                "startup entry not present: HKCU\\{RUN_KEY_STR}\\{VALUE_NAME_STR}"
            ))
        } else {
            Err(format!(
                "cannot remove registry value {VALUE_NAME_STR} (error {})",
                status.0
            ))
        }
    }

    pub fn is_installed() -> bool {
        // Passing a null buffer and a size pointer asks only whether the value
        // exists and is a string; ERROR_SUCCESS means it is present.
        let mut size = 0u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                VALUE_NAME,
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&mut size),
            )
        };
        status == ERROR_SUCCESS
    }
}

/// Quote a path for the `Exec=` key of a `.desktop` file.
///
/// `%` is doubled so it is not interpreted as a field code (also inside
/// quotes), and characters with special meaning in the Exec grammar are
/// backslash-escaped inside double quotes.
#[cfg(any(target_os = "linux", test))]
fn quote_exec(path: &str) -> String {
    if path
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c))
    {
        return path.to_string();
    }
    let mut out = String::from("\"");
    for c in path.chars() {
        match c {
            '\\' | '"' | '`' | '$' => {
                out.push('\\');
                out.push(c);
            }
            '%' => out.push_str("%%"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(target_os = "linux")]
mod platform {
    use super::quote_exec;
    use std::path::PathBuf;

    fn autostart_path() -> Result<PathBuf, String> {
        let base = if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty())
        {
            PathBuf::from(dir)
        } else if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
            PathBuf::from(home).join(".config")
        } else {
            return Err(
                "cannot determine autostart directory (XDG_CONFIG_HOME and HOME are unset)".into(),
            );
        };
        Ok(base.join("autostart").join("deltatune.desktop"))
    }

    pub fn install() -> Result<String, String> {
        let exe =
            std::env::current_exe().map_err(|e| format!("cannot locate own executable: {e}"))?;
        let path = autostart_path()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        }
        let exec = quote_exec(&exe.to_string_lossy());
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=DeltaTune\nComment=Now-playing overlay\nExec={exec} --detach\nTerminal=false\nX-GNOME-Autostart-enabled=true\n"
        );
        std::fs::write(&path, content)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        Ok(format!("installed startup entry: {}", path.display()))
    }

    pub fn uninstall() -> Result<String, String> {
        let path = autostart_path()?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(format!("removed startup entry: {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                Ok(format!("startup entry not present: {}", path.display()))
            }
            Err(e) => Err(format!("cannot remove {}: {e}", path.display())),
        }
    }

    #[allow(dead_code)]
    pub fn is_installed() -> bool {
        autostart_path().map(|p| p.exists()).unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use super::quote_exec;

    #[test]
    fn quote_exec_escapes_desktop_entry_specials() {
        assert_eq!(quote_exec("/usr/bin/deltatune"), "/usr/bin/deltatune");
        assert_eq!(
            quote_exec("/opt/delta tune/deltatune"),
            "\"/opt/delta tune/deltatune\""
        );
        assert_eq!(
            quote_exec("/opt/100%/deltatune"),
            "\"/opt/100%%/deltatune\""
        );
        assert_eq!(
            quote_exec("/opt/a\"b$c`d\\e%f"),
            "\"/opt/a\\\"b\\$c\\`d\\\\e%%f\""
        );
    }
}
