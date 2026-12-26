//! Cross‑platform autorun management.
//!
//! This module exposes a small API to enable, disable and query
//! application autostart status on supported operating systems.  On
//! Windows the implementation writes to the per‑user Run registry key.
//! On Linux the implementation generates a freedesktop `.desktop`
//! entry and a user systemd service.  Both approaches allow the
//! application to start automatically when the user logs in or the
//! system boots.  A boot‑sync mode is provided to refresh the
//! currently active preset without showing a GUI.  On other
//! operating systems the functions are no‑ops.

#[cfg(target_os = "linux")]
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::state::{AppError, AppState};
#[cfg(target_os = "linux")]
use crate::{
    desktop::{APP_ID, ICON_NAME},
    logging::append_log_line,
    state::write_text_file_atomically,
};

#[cfg(target_os = "linux")]
fn startup_executable() -> Result<PathBuf, AppError> {
    let exe = std::env::current_exe()
        .map_err(|e| AppError::Message(format!("Failed to resolve current executable: {e}")))?;
    // An AppImage's mounted executable disappears on exit. Ignore variables
    // inherited from another AppImage that merely launched the native app.
    if let (Some(dir), Some(image)) = (std::env::var_os("APPDIR"), std::env::var_os("APPIMAGE")) {
        let dir = Path::new(&dir);
        if dir.is_absolute() && exe.starts_with(dir) && Path::new(&image).is_absolute() {
            return Ok(image.into());
        }
    }
    Ok(exe)
}

#[cfg(target_os = "linux")]
fn startup_commands(path: &Path) -> Result<(String, String), AppError> {
    let path = path
        .to_str()
        .filter(|path| !path.contains(['\r', '\n']))
        .ok_or_else(|| AppError::Message("Invalid executable path for autorun.".into()))?;
    let mut desktop = String::with_capacity(path.len());
    let mut service = String::with_capacity(path.len());
    for ch in path.chars() {
        // Desktop entries unescape backslashes before interpreting Exec quotes.
        match ch {
            '\\' => desktop.push_str(r"\\\\"),
            '"' | '$' | '`' => {
                desktop.push_str(r"\\");
                desktop.push(ch);
            }
            '%' => desktop.push_str("%%"),
            _ => desktop.push(ch),
        }
        match ch {
            '\\' | '"' => service.push('\\'),
            '$' | '%' => service.push(ch),
            _ => {}
        }
        service.push(ch);
    }
    Ok((desktop, service))
}

/// Returns true if autorun is currently enabled for this user.
pub fn status() -> Result<bool, AppError> {
    #[cfg(target_os = "windows")]
    {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WOW64_64KEY};
        use winreg::RegKey;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key = match hkcu.open_subkey_with_flags(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Run",
            KEY_READ | KEY_WOW64_64KEY,
        ) {
            Ok(key) => key,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        let exe = std::env::current_exe()
            .map_err(|e| AppError::Message(format!("Failed to resolve current executable: {e}")))?;
        let name = exe
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("smart_eq_preset_switcher");
        match key.get_value::<String, _>(name) {
            Ok(value) => Ok(value.contains(exe.to_string_lossy().as_ref())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
    #[cfg(target_os = "linux")]
    {
        // The tray checkbox represents login, not the separate boot-sync unit.
        match fs::read_to_string(autostart_desktop_path()?) {
            Ok(entry) => Ok(!entry.lines().any(|line| {
                matches!(
                    line.trim(),
                    "Hidden=true" | "X-GNOME-Autostart-enabled=false"
                )
            })),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e.into()),
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        Ok(false)
    }
}

/// Enables autorun for the current user.  On Windows this adds a Run
/// registry entry.  On Linux this writes a freedesktop autostart
/// desktop entry and a systemd user service, enabling it if
/// `systemctl` is available.  It also attempts to enable user
/// lingering so the service can run at boot without a login session.
pub fn enable() -> Result<(), AppError> {
    #[cfg(target_os = "windows")]
    {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE, KEY_WOW64_64KEY};
        use winreg::RegKey;
        let exe = std::env::current_exe()
            .map_err(|e| AppError::Message(format!("Failed to resolve current executable: {e}")))?;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu
            .create_subkey_with_flags(
                "Software\\Microsoft\\Windows\\CurrentVersion\\Run",
                KEY_SET_VALUE | KEY_WOW64_64KEY,
            )
            .map_err(|e| AppError::Message(format!("Failed to open Run registry key: {e}")))?;
        let name = exe
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("smart_eq_preset_switcher");
        let cmd = format!("\"{}\" --tray", exe.to_string_lossy());
        key.set_value(name, &cmd)
            .map_err(|e| AppError::Message(format!("Failed to set registry value: {e}")))?;
        ignore_not_found(key.delete_value("smart_equalizer_apo_presets_manager"))?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        let (desktop_exe, service_exe) = startup_commands(&startup_executable()?)?;
        let content = format!(
            "[Desktop Entry]\nType=Application\nName=SmartEQPresetSwitcher\nComment=Start SmartEQPresetSwitcher at login\nExec=\"{desktop_exe}\" --tray\nIcon={ICON_NAME}\nStartupWMClass={APP_ID}\nHidden=false\nX-GNOME-Autostart-enabled=true\nNoDisplay=true\n"
        );
        let service_content = format!(
            "[Unit]\nDescription=SmartEQPresetSwitcher Boot Sync\n\n[Service]\nExecStart=\"{service_exe}\" --boot-sync\nRestart=no\n\n[Install]\nWantedBy=default.target\n"
        );
        write_text_file_atomically(&service_path()?, &service_content)?;
        if user_manager_online() {
            run_startup_command("systemctl", &["--user", "daemon-reload"])?;
            run_startup_command("systemctl", &["--user", "enable", "--now", service_name()])?;
            // Linger is optional and may be denied by system policy. Without
            // it the startup entries still work when the user logs in.
            let _ = run_startup_command("loginctl", &["--no-ask-password", "enable-linger"]);
        } else {
            run_startup_command(
                "systemctl",
                &["--user", "--no-reload", "enable", service_name()],
            )?;
        }
        write_text_file_atomically(&autostart_desktop_path()?, &content)?;
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        Ok(())
    }
}

/// Disables autorun for the current user.  It removes the Run
/// registry entry or the autostart files as appropriate.
pub fn disable() -> Result<(), AppError> {
    #[cfg(target_os = "windows")]
    {
        use winreg::enums::{HKEY_CURRENT_USER, KEY_SET_VALUE, KEY_WOW64_64KEY};
        use winreg::RegKey;
        let exe = std::env::current_exe()
            .map_err(|e| AppError::Message(format!("Failed to resolve current executable: {e}")))?;
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key = match hkcu.open_subkey_with_flags(
            "Software\\Microsoft\\Windows\\CurrentVersion\\Run",
            KEY_SET_VALUE | KEY_WOW64_64KEY,
        ) {
            Ok(key) => key,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e.into()),
        };
        let name = exe
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("smart_eq_preset_switcher");
        ignore_not_found(key.delete_value(name))?;
        ignore_not_found(key.delete_value("smart_equalizer_apo_presets_manager"))?;
        Ok(())
    }
    #[cfg(target_os = "linux")]
    {
        let service = service_path()?;
        if service.try_exists()? {
            if user_manager_online() {
                run_startup_command("systemctl", &["--user", "disable", "--now", service_name()])?;
            } else {
                run_startup_command(
                    "systemctl",
                    &["--user", "--no-reload", "disable", service_name()],
                )?;
            }
            ignore_not_found(fs::remove_file(service))?;
        }
        ignore_not_found(fs::remove_file(autostart_desktop_path()?))?;
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        Ok(())
    }
}

/// Reuse the saved selection, including soft bypass, without starting the
/// desktop, prompting for elevation or restarting the user's audio services.
pub fn boot_sync() -> Result<(), AppError> {
    let state = AppState::load()?;
    #[cfg(target_os = "linux")]
    crate::linux_eq::export_active_preset(&state)?;
    state.lock()?.write_boot_config()?;
    Ok(())
}

#[cfg(any(target_os = "windows", target_os = "linux"))]
fn ignore_not_found(result: std::io::Result<()>) -> std::io::Result<()> {
    match result {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(target_os = "linux")]
fn autostart_desktop_path() -> Result<PathBuf, AppError> {
    Ok(dirs::config_dir()
        .ok_or(AppError::AppDataUnavailable)?
        .join("autostart/smart-eq-preset-switcher.desktop"))
}

#[cfg(target_os = "linux")]
fn service_path() -> Result<PathBuf, AppError> {
    Ok(dirs::config_dir()
        .ok_or(AppError::AppDataUnavailable)?
        .join("systemd/user")
        .join(format!("{}.service", service_name())))
}

#[cfg(target_os = "linux")]
fn service_name() -> &'static str {
    "smart-eq-preset-switcher"
}

#[cfg(target_os = "linux")]
fn user_manager_online() -> bool {
    Command::new("systemctl")
        .args(["--user", "show", "--property=Version"])
        .output()
        .is_ok_and(|output| output.status.success())
}

#[cfg(target_os = "linux")]
fn run_startup_command(program: &str, args: &[&str]) -> Result<bool, AppError> {
    let reason = match Command::new(program).args(args).output() {
        Ok(output) if output.status.success() => return Ok(true),
        Ok(output) => format!(
            "{}: {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            append_log_line(
                "WARN",
                format!("{program} unavailable; skipping optional startup integration."),
            );
            return Ok(false);
        }
        Err(e) => e.to_string(),
    };
    let message = format!("{program} {} failed: {reason}", args.join(" "));
    append_log_line("WARN", &message);
    Err(AppError::Message(message))
}
