#[cfg(target_os = "windows")]
use std::{
    env, fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};
use std::{path::PathBuf, process::Command};

use serde::Serialize;

#[cfg(target_os = "windows")]
use crate::state::{
    classify_elevation_failure, detect_installed_install_path, run_elevated_process,
};
use crate::{
    logging::{append_log_line, log_folder_path, read_log_snapshot, LogSnapshot},
    state::{AppError, AppState, PresetLibrary},
};
#[cfg(all(test, not(target_os = "windows")))]
use std::path::Path;

#[cfg(target_os = "windows")]
const INSTALL_APO_SCRIPT: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/resources/scripts/install-apo.ps1"
));

#[cfg(target_os = "windows")]
fn escape_for_powershell(value: &str) -> String {
    value.replace('\'', "''")
}

#[cfg(target_os = "windows")]
fn write_install_script() -> Result<PathBuf, AppError> {
    let token = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let script_path = env::temp_dir().join(format!("install-apo-{token}.ps1"));
    fs::write(&script_path, INSTALL_APO_SCRIPT)?;
    Ok(script_path)
}

#[cfg(target_os = "linux")]
use crate::linux_eq::{eq_sink_id, inspected_default_is_eq, EQ_SINK_NAME};

#[cfg(target_os = "windows")]
fn installer_log_path() -> PathBuf {
    let token = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    env::temp_dir().join(format!("install-apo-{token}.log"))
}

#[cfg(any(target_os = "windows", test))]
fn selector_path_from_install_path(install_path: &Path) -> PathBuf {
    install_path.join("DeviceSelector.exe")
}

#[cfg(any(target_os = "windows", test))]
fn should_retry_with_windows_powershell(error: &AppError) -> bool {
    let message = error.to_string().to_lowercase();
    message.contains("pwsh.exe")
        && (message.contains("cannot find")
            || message.contains("does not exist")
            || message.contains("not recognized"))
}

#[cfg(target_os = "windows")]
fn run_installer_script(script_path: &Path, log_path: &Path) -> Result<(), AppError> {
    let arguments = vec![
        "-NoProfile".to_string(),
        "-NonInteractive".to_string(),
        "-ExecutionPolicy".to_string(),
        "Bypass".to_string(),
        "-File".to_string(),
        script_path.to_string_lossy().into_owned(),
        "-LogPath".to_string(),
        log_path.to_string_lossy().into_owned(),
    ];

    match run_elevated_process(Path::new("pwsh.exe"), &arguments) {
        Ok(()) => Ok(()),
        Err(error) if should_retry_with_windows_powershell(&error) => {
            append_log_line(
                "WARN",
                "pwsh.exe was unavailable for the installer; retrying with powershell.exe.",
            );
            run_elevated_process(Path::new("powershell.exe"), &arguments)
        }
        Err(error) => Err(error),
    }
}

#[cfg(target_os = "windows")]
fn append_installer_log_to_app(log_path: &Path) {
    match fs::read_to_string(log_path) {
        Ok(content) => {
            for line in content
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty())
            {
                append_log_line("INFO", format!("[Installer] {line}"));
            }
        }
        Err(error) => append_log_line(
            "WARN",
            format!(
                "Unable to read the installer log at '{}': {error}",
                log_path.display()
            ),
        ),
    }
}

#[cfg(target_os = "windows")]
fn installer_log_summary(log_path: &Path) -> Option<String> {
    let content = fs::read_to_string(log_path).ok()?;
    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .last()
        .map(|line| line.to_string())
}

#[cfg(target_os = "windows")]
fn launch_device_selector(selector_path: &Path, working_directory: &Path) -> Result<(), AppError> {
    let command = format!(
        "Start-Process -FilePath '{}' -WorkingDirectory '{}' -Verb RunAs -ErrorAction Stop",
        escape_for_powershell(selector_path.as_os_str().to_string_lossy().as_ref()),
        escape_for_powershell(working_directory.as_os_str().to_string_lossy().as_ref())
    );
    let shells = ["pwsh.exe", "powershell.exe"];
    let mut last_error: Option<std::io::Error> = None;

    for shell in shells {
        let result = Command::new(shell)
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                command.as_str(),
            ])
            .output();

        match result {
            Ok(output) if output.status.success() => return Ok(()),
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
                let fallback_message = format!(
                    "Failed to launch Device Selector from '{}'.",
                    selector_path.display()
                );
                return Err(classify_elevation_failure(
                    output.status.code(),
                    stdout.as_str(),
                    stderr.as_str(),
                    fallback_message,
                ));
            }
            Err(error) => {
                last_error = Some(error);
            }
        }
    }

    Err(last_error.map_or_else(
        || AppError::Message("Unable to start an elevated PowerShell shell.".to_string()),
        |error| error.into(),
    ))
}

#[cfg(target_os = "windows")]
fn selector_path_error(selector_path: &Path) -> AppError {
    AppError::Message(format!(
        "Device Selector was not found at '{}'. Reinstall Equalizer APO to repair the install.",
        selector_path.display()
    ))
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EqBackendStatus {
    pub platform: String,
    pub state: String,
    pub backend_name: String,
    pub status_label: String,
    pub status_detail: String,
    pub active_group_name: Option<String>,
    pub active_preset_name: Option<String>,
    pub config_path: Option<String>,
    pub default_config_path: String,
    pub needs_config_migration: bool,
    pub config_path_prompted: bool,
    pub library_empty: bool,
    pub installed_config_path: Option<String>,
    pub active_export_path: Option<String>,
    pub pipewire_config_path: Option<String>,
    pub setup_action_label: String,
    pub detected_backend_label: Option<String>,
    pub detected_backend_detail: Option<String>,
    pub install_command: Option<String>,
    pub restart_command: Option<String>,
    pub setup_hint: Option<String>,
}

fn active_selection(snapshot: &PresetLibrary) -> (Option<String>, Option<String>) {
    for group in &snapshot.groups {
        if let Some(active) = &group.active_preset {
            return (Some(group.name.clone()), Some(active.clone()));
        }
    }

    (None, None)
}

#[cfg(target_os = "linux")]
fn linux_eq_paths(snapshot: &PresetLibrary) -> (PathBuf, PathBuf) {
    let active_export_path = PathBuf::from(&snapshot.app_data_dir)
        .join("linux-eq")
        .join("active-equalizerapo.txt");
    let root = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));
    let pipewire_config_path = crate::linux_eq::pipewire_config_path(&root);

    (active_export_path, pipewire_config_path)
}

#[cfg(target_os = "linux")]
fn linux_install_command() -> String {
    if Command::new("pacman").arg("--version").output().is_ok() {
        return "sudo pacman -S --needed pipewire pipewire-pulse wireplumber easyeffects".into();
    }

    if Command::new("apt").arg("--version").output().is_ok()
        || Command::new("apt-get").arg("--version").output().is_ok()
    {
        return "sudo apt update && sudo apt install -y pipewire pipewire-pulse wireplumber easyeffects".into();
    }

    if Command::new("dnf").arg("--version").output().is_ok() {
        return "sudo dnf install pipewire pipewire-pulseaudio wireplumber easyeffects".into();
    }

    if Command::new("zypper").arg("--version").output().is_ok() {
        return "sudo zypper install pipewire pipewire-pulseaudio wireplumber easyeffects".into();
    }

    "Install PipeWire, WirePlumber, pipewire-pulse and EasyEffects with your distribution package manager".into()
}

#[cfg(target_os = "linux")]
fn linux_restart_command() -> String {
    "systemctl --user try-restart pipewire.service pipewire-pulse.service wireplumber.service"
        .into()
}

#[cfg(target_os = "linux")]
fn command_available(command: &str) -> bool {
    let script = format!("command -v {command} >/dev/null 2>&1");
    Command::new("sh")
        .args(["-c", script.as_str()])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn user_service_active(unit: &str) -> bool {
    Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", unit])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

#[cfg(target_os = "linux")]
fn linux_detected_backend() -> (String, String) {
    let pipewire_available = command_available("pipewire")
        || command_available("pw-cli")
        || user_service_active("pipewire.service");
    let pipewire_pulse_available = command_available("pipewire-pulse")
        || command_available("pactl")
        || user_service_active("pipewire-pulse.service");
    let wireplumber_available =
        command_available("wireplumber") || user_service_active("wireplumber.service");
    let easyeffects_available = command_available("easyeffects");

    let mut installed = Vec::new();
    let mut missing = Vec::new();

    if pipewire_available {
        installed.push("PipeWire");
    } else {
        missing.push("PipeWire");
    }
    if pipewire_pulse_available {
        installed.push("pipewire-pulse/Pulse bridge");
    } else {
        missing.push("pipewire-pulse/Pulse bridge");
    }
    if wireplumber_available {
        installed.push("WirePlumber");
    } else {
        missing.push("WirePlumber");
    }
    if easyeffects_available {
        installed.push("EasyEffects");
    } else {
        missing.push("EasyEffects optional GUI");
    }

    let label = if pipewire_available && wireplumber_available {
        if easyeffects_available {
            "PipeWire + EasyEffects detected".to_string()
        } else {
            "PipeWire detected".to_string()
        }
    } else {
        "Linux EQ backend incomplete".to_string()
    };

    let detail = format!(
        "Detected: {}. Missing/optional: {}.",
        if installed.is_empty() {
            "none".to_string()
        } else {
            installed.join(", ")
        },
        if missing.is_empty() {
            "none".to_string()
        } else {
            missing.join(", ")
        },
    );

    (label, detail)
}

#[cfg(target_os = "linux")]
pub(crate) fn restart_linux_audio_services() -> Result<(), AppError> {
    let command = linux_restart_command();
    append_log_line("INFO", format!("Running Linux EQ setup command: {command}"));
    let output = Command::new("systemctl")
        .args([
            "--user",
            "try-restart",
            "pipewire.service",
            "pipewire-pulse.service",
            "wireplumber.service",
        ])
        .output();

    match output {
        Ok(output) if output.status.success() => {
            // try-restart succeeds without doing anything for inactive units.
            if !user_service_active("pipewire.service") {
                return Err(AppError::Message(
                    "PipeWire is not active after the reload request. Start it in your user session or sign out and back in.".into(),
                ));
            }
            append_log_line("INFO", "PipeWire is active after the reload request.");
            Ok(())
        }
        Ok(output) => {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
            append_log_line(
                "WARN",
                format!(
                    "PipeWire user service restart returned status {:?}. stdout='{}' stderr='{}'",
                    output.status.code(),
                    stdout,
                    stderr
                ),
            );
            Err(AppError::Message(format!(
                "Could not reload PipeWire user services. Run manually: {command}"
            )))
        }
        Err(error) => {
            append_log_line(
                "WARN",
                format!("Failed to run systemctl for Linux EQ setup: {error}"),
            );
            Err(AppError::Message(format!(
                "Could not run systemctl ({error}). Reload PipeWire from your audio session."
            )))
        }
    }
}

#[cfg(target_os = "linux")]
fn audio_command(program: &str, args: &[&str]) -> Option<Vec<u8>> {
    match Command::new(program).args(args).output() {
        Ok(output) if output.status.success() => Some(output.stdout),
        Ok(output) => {
            append_log_line(
                "WARN",
                format!(
                    "{program} {args:?}: {} stdout='{}' stderr='{}'",
                    output.status,
                    String::from_utf8_lossy(&output.stdout).trim(),
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
            );
            None
        }
        Err(error) => {
            append_log_line("WARN", format!("{program} {args:?}: {error}"));
            None
        }
    }
}

#[cfg(target_os = "linux")]
fn eq_is_default(pactl: bool, wpctl: bool) -> bool {
    if pactl {
        if let Some(name) = audio_command("pactl", &["get-default-sink"]) {
            let name = String::from_utf8_lossy(&name);
            return name.trim() == EQ_SINK_NAME;
        }
    }
    wpctl
        && audio_command("wpctl", &["inspect", "@DEFAULT_AUDIO_SINK@"])
            .is_some_and(|output| inspected_default_is_eq(&String::from_utf8_lossy(&output)))
}

#[cfg(target_os = "linux")]
fn select_eq_sink(pactl: bool) -> bool {
    let wpctl = command_available("wpctl");
    if eq_is_default(pactl, wpctl) {
        return true;
    }

    let pulse_requested =
        pactl && audio_command("pactl", &["set-default-sink", EQ_SINK_NAME]).is_some();
    let native_available = wpctl && command_available("pw-dump");
    append_log_line(
        "INFO",
        format!("EQ routing: pactl={pactl}, wpctl={wpctl}, native fallback={native_available}"),
    );

    // After a service restart both node publication and default changes are asynchronous.
    let mut requested_id = None;
    for attempt in 0..=15 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        if eq_is_default(pactl, wpctl) {
            return true;
        }
        if !native_available {
            if !pulse_requested {
                break;
            }
            continue;
        }
        if requested_id.is_some() || (pulse_requested && attempt < 3) {
            continue;
        }
        let Some(dump) = audio_command("pw-dump", &[]) else {
            continue;
        };
        match eq_sink_id(&dump) {
            Ok(Some(id)) => {
                append_log_line(
                    "INFO",
                    format!("Selecting {EQ_SINK_NAME} via wpctl set-default {id}"),
                );
                if audio_command("wpctl", &["set-default", &id.to_string()]).is_none() {
                    break;
                }
                requested_id = Some(id);
            }
            Ok(None) => {
                if attempt == 15 {
                    append_log_line(
                        "WARN",
                        format!("No Audio/Sink named {EQ_SINK_NAME} in pw-dump"),
                    );
                }
            }
            Err(error) => {
                append_log_line("WARN", format!("Invalid pw-dump output: {error}"));
                break;
            }
        }
    }
    if eq_is_default(pactl, wpctl) {
        return true;
    }
    if pactl {
        if let Some(name) = audio_command("pactl", &["get-default-sink"]) {
            append_log_line(
                "WARN",
                format!(
                    "Pulse default sink: {}",
                    String::from_utf8_lossy(&name).trim()
                ),
            );
        }
    }
    append_log_line(
        "WARN",
        format!("Could not verify {EQ_SINK_NAME} as default: pactl accepted={pulse_requested}, wpctl accepted node={requested_id:?}"),
    );
    false
}

#[cfg(target_os = "linux")]
pub(crate) fn route_linux_audio_to_eq_sink() -> Result<(), AppError> {
    let pactl = command_available("pactl");
    if !select_eq_sink(pactl) {
        return Err(AppError::Message(
            "Select SmartEQPresetSwitcher EQ in Sound Settings. See Logs for details.".into(),
        ));
    }
    append_log_line(
        "INFO",
        "Verified SmartEQPresetSwitcher EQ as default output.",
    );

    // Move already-playing streams best-effort; some applications pin their device.
    if pactl {
        let script = r#"pactl list short sink-inputs 2>/dev/null | awk '{print $1}' | while read -r input; do
  [ -n "$input" ] || continue
  pactl move-sink-input "$input" "$1" >/dev/null 2>&1 || true
done"#;
        let _ = Command::new("sh")
            .args(["-c", script, "sh", EQ_SINK_NAME])
            .status();
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn sync_linux_eq(state: &AppState) -> Result<(), AppError> {
    use crate::linux_eq::{export_for_reload, Export};

    let export = export_for_reload(state)?;
    if export == Export::LocalOnly {
        return Ok(());
    }
    restart_linux_audio_services()?;
    if export == Export::FilterChain {
        route_linux_audio_to_eq_sink()?;
    }
    export.check_supported()
}

fn build_eq_backend_status(snapshot: PresetLibrary) -> EqBackendStatus {
    let (active_group_name, active_preset_name) = active_selection(&snapshot);
    let has_active = active_preset_name.is_some();

    #[cfg(target_os = "windows")]
    {
        let config_path = PathBuf::from(&snapshot.config_path);
        let installed_path = snapshot.installed_config_path.as_ref().map(PathBuf::from);
        let connected = installed_path
            .as_ref()
            .map(|path| paths_equivalent(path, &config_path))
            .unwrap_or(false);

        let (state, status_label, status_detail) = if snapshot.eq_disabled {
            (
                "eq_disabled",
                "EQ bypassed",
                "EQ processing disabled. Select a preset and Apply to re-enable.",
            )
        } else if !has_active {
            (
                "no_active_preset",
                "No active preset",
                "Choose a preset and press Apply. Equalizer APO can only process the active preset.",
            )
        } else if connected {
            (
                "connected",
                "Equalizer APO connected",
                "The Windows Equalizer APO ConfigPath points at the SmartEQPresetSwitcher writable backend config folder.",
            )
        } else if snapshot.installed_config_path.is_some() {
            (
                "setup_needed",
                "APO setup needed",
                "Equalizer APO is installed, but its ConfigPath is not pointing at this app's managed config folder.",
            )
        } else {
            (
                "setup_needed",
                "APO not detected",
                "Use the setup panel to install or repair Equalizer APO and open the Device Selector.",
            )
        };

        let detected_backend_label = snapshot
            .installed_config_path
            .as_ref()
            .map(|_| "Equalizer APO detected".to_string());
        let detected_backend_detail = snapshot
            .installed_config_path
            .as_ref()
            .map(|path| format!("Equalizer APO ConfigPath: {path}"));

        return EqBackendStatus {
            platform: "windows".into(),
            state: state.into(),
            backend_name: "Equalizer APO".into(),
            status_label: status_label.into(),
            status_detail: status_detail.into(),
            active_group_name,
            active_preset_name,
            config_path: Some(snapshot.config_path),
            default_config_path: snapshot.default_config_path,
            needs_config_migration: snapshot.needs_config_migration,
            config_path_prompted: snapshot.config_path_prompted,
            library_empty: snapshot.groups.is_empty(),
            installed_config_path: snapshot.installed_config_path,
            active_export_path: None,
            pipewire_config_path: None,
            setup_action_label: "Open APO setup".into(),
            detected_backend_label,
            detected_backend_detail,
            install_command: None,
            restart_command: None,
            setup_hint: None,
        };
    }

    #[cfg(target_os = "linux")]
    {
        let (active_export_path, pipewire_config_path) = linux_eq_paths(&snapshot);
        let export_exists = active_export_path.exists();
        let pipewire_config_exists = pipewire_config_path.exists();

        let (state, status_label, status_detail) = if snapshot.eq_disabled {
            (
                "eq_disabled",
                "EQ bypass saved",
                "Bypass is saved locally. If PipeWire did not reload, reload it manually. Apply a preset to re-enable EQ.",
            )
        } else if !has_active {
            (
                "no_active_preset",
                "No active preset",
                "Choose a preset and press Apply. Linux exports are generated from the active preset.",
            )
        } else if export_exists && pipewire_config_exists {
            if eq_is_default(command_available("pactl"), command_available("wpctl")) {
                (
                    "export_ready",
                    "EQ is the default output",
                    "SmartEQPresetSwitcher EQ is the system default. Apps with a fixed output may bypass it.",
                )
            } else {
                (
                    "export_ready",
                    "EQ exported · routing unverified",
                    "Select SmartEQPresetSwitcher EQ in Sound Settings. If it is missing, reload PipeWire.",
                )
            }
        } else if export_exists {
            (
                "setup_needed",
                "Preset exported only",
                "The active preset was exported for manual Linux EQ tools, but no PipeWire filter-chain config was generated.",
            )
        } else {
            (
                "setup_needed",
                "System EQ not connected",
                "The preset is active inside SmartEQPresetSwitcher, but Linux system-wide EQ export has not been generated yet.",
            )
        };

        let (detected_backend_label, detected_backend_detail) = linux_detected_backend();

        return EqBackendStatus {
            platform: "linux".into(),
            state: state.into(),
            backend_name: "PipeWire / EasyEffects".into(),
            status_label: status_label.into(),
            status_detail: status_detail.into(),
            active_group_name,
            active_preset_name,
            config_path: Some(snapshot.config_path),
            default_config_path: snapshot.default_config_path,
            needs_config_migration: snapshot.needs_config_migration,
            config_path_prompted: snapshot.config_path_prompted,
            library_empty: snapshot.groups.is_empty(),
            installed_config_path: None,
            active_export_path: Some(active_export_path.to_string_lossy().into_owned()),
            pipewire_config_path: Some(pipewire_config_path.to_string_lossy().into_owned()),
            setup_action_label: if pipewire_config_exists {
                "Restart PipeWire EQ".into()
            } else {
                "Setup Linux EQ export".into()
            },
            detected_backend_label: Some(detected_backend_label),
            detected_backend_detail: Some(detected_backend_detail),
            install_command: Some(linux_install_command()),
            restart_command: Some(linux_restart_command()),
            setup_hint: Some(if pipewire_config_exists {
                "PipeWire setup exists. Restart services or route audio to the SmartEQPresetSwitcher EQ node if you do not hear the EQ yet.".into()
            } else if export_exists {
                "PipeWire setup was not generated. Try re-applying the preset; GraphicEQ presets are now converted to a parametric approximation automatically.".into()
            } else {
                "Apply a preset, then run setup. For system-wide PipeWire auto-setup, prefer AutoEQ parametric presets with Filter lines.".into()
            }),
        };
    }

    #[cfg(target_os = "macos")]
    {
        EqBackendStatus {
            platform: "macos".into(),
            state: "unsupported".into(),
            backend_name: "Unsupported".into(),
            status_label: "System EQ unsupported".into(),
            status_detail: "macOS system-wide EQ setup is not implemented in this project.".into(),
            active_group_name,
            active_preset_name,
            config_path: Some(snapshot.config_path),
            default_config_path: snapshot.default_config_path,
            needs_config_migration: snapshot.needs_config_migration,
            config_path_prompted: snapshot.config_path_prompted,
            library_empty: snapshot.groups.is_empty(),
            installed_config_path: snapshot.installed_config_path,
            active_export_path: None,
            pipewire_config_path: None,
            setup_action_label: "View details".into(),
            detected_backend_label: None,
            detected_backend_detail: None,
            install_command: None,
            restart_command: None,
            setup_hint: None,
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        EqBackendStatus {
            platform: "unknown".into(),
            state: "unsupported".into(),
            backend_name: "Unsupported".into(),
            status_label: "System EQ unsupported".into(),
            status_detail: "This platform does not have a supported SmartEQPresetSwitcher backend."
                .into(),
            active_group_name,
            active_preset_name,
            config_path: Some(snapshot.config_path),
            default_config_path: snapshot.default_config_path,
            needs_config_migration: snapshot.needs_config_migration,
            config_path_prompted: snapshot.config_path_prompted,
            library_empty: snapshot.groups.is_empty(),
            installed_config_path: snapshot.installed_config_path,
            active_export_path: None,
            pipewire_config_path: None,
            setup_action_label: "View details".into(),
            detected_backend_label: None,
            detected_backend_detail: None,
            install_command: None,
            restart_command: None,
            setup_hint: None,
        }
    }
}

#[cfg(target_os = "windows")]
fn paths_equivalent(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }

    let left = left.canonicalize().unwrap_or_else(|_| left.to_path_buf());
    let right = right.canonicalize().unwrap_or_else(|_| right.to_path_buf());
    left == right
}

pub fn get_config_path(state: &AppState) -> Result<String, AppError> {
    let guard = state.lock()?;
    Ok(guard.get_config_path())
}

pub fn load_logs() -> Result<LogSnapshot, AppError> {
    read_log_snapshot()
}

pub fn install_or_reinstall_apo(state: &AppState) -> Result<PresetLibrary, AppError> {
    // Equalizer APO is a Windows‑only application.  When called on
    // non‑Windows platforms we report that installation is not
    // available.  This prevents attempting to run PowerShell scripts
    // on unsupported systems.
    #[cfg(not(target_os = "windows"))]
    {
        let _ = state;
        return Err(AppError::Message(
            "Installing or reinstalling Equalizer APO is only supported on Windows.".into(),
        ));
    }

    // The following block executes only on Windows.  It invokes the
    // installer PowerShell script and refreshes the application
    // snapshot after completion.
    #[cfg(target_os = "windows")]
    {
        append_log_line("INFO", "Starting Equalizer APO install or reinstall.");
        let script_path = write_install_script()?;
        let log_path = installer_log_path();
        let result = run_installer_script(script_path.as_path(), log_path.as_path());

        let cleanup_result = fs::remove_file(&script_path);
        if let Err(error) = cleanup_result {
            append_log_line("WARN", error.to_string());
        }

        append_installer_log_to_app(log_path.as_path());
        let installer_summary = installer_log_summary(log_path.as_path());

        let cleanup_log_result = fs::remove_file(&log_path);
        if let Err(error) = cleanup_log_result {
            append_log_line("WARN", error.to_string());
        }

        match &result {
            Ok(_) => append_log_line("INFO", "Equalizer APO install script completed."),
            Err(error) => {
                let summary = installer_summary.unwrap_or_else(|| error.to_string());
                let failure_message = format!("Equalizer APO install failed: {summary}");
                append_log_line("ERROR", failure_message.as_str());
                return Err(AppError::Message(format!(
                    "{failure_message}. Open Logs for the full installer output."
                )));
            }
        }

        let snapshot = load_presets(state)?;
        append_log_line(
            "INFO",
            format!(
                "Equalizer APO snapshot refreshed after install. Detected install path: {}",
                snapshot
                    .installed_config_path
                    .as_deref()
                    .unwrap_or("not detected")
            ),
        );
        return Ok(snapshot);
    }
}

pub fn set_config_path(state: &AppState, new_path: String) -> Result<PresetLibrary, AppError> {
    let mut guard = state.lock()?;
    guard.set_config_path(PathBuf::from(new_path))?;
    guard.snapshot()
}

pub fn load_presets(state: &AppState) -> Result<PresetLibrary, AppError> {
    let mut guard = state.lock()?;
    guard.snapshot()
}

pub fn get_eq_backend_status(state: &AppState) -> Result<EqBackendStatus, AppError> {
    Ok(build_eq_backend_status(load_presets(state)?))
}

pub(crate) fn bypass_eq(state: &AppState) -> Result<(), AppError> {
    state.lock()?.set_eq_disabled(true)?;
    #[cfg(target_os = "linux")]
    sync_linux_eq(state).map_err(|error| {
        AppError::Message(format!(
            "Bypass saved locally. Linux EQ update failed: {error}"
        ))
    })?;
    Ok(())
}

pub fn disable_eq(state: &AppState) -> Result<EqBackendStatus, AppError> {
    bypass_eq(state)?;
    get_eq_backend_status(state)
}

pub fn export_linux_eq_status(state: &AppState) -> Result<EqBackendStatus, AppError> {
    #[cfg(target_os = "linux")]
    {
        crate::linux_eq::export_active_preset(state)?;
    }

    Ok(build_eq_backend_status(load_presets(state)?))
}

pub fn setup_linux_system_eq(state: &AppState) -> Result<EqBackendStatus, AppError> {
    #[cfg(target_os = "linux")]
    {
        let export = crate::linux_eq::export_for_reload(state)?;
        export.check_supported()?;
        if export != crate::linux_eq::Export::FilterChain {
            return Err(AppError::Message(
                "PipeWire setup requires an active preset with Filter or GraphicEQ lines. Apply one first.".into(),
            ));
        }
        restart_linux_audio_services()?;
        route_linux_audio_to_eq_sink()?;
        return get_eq_backend_status(state);
    }

    #[cfg(not(target_os = "linux"))]
    {
        get_eq_backend_status(state)
    }
}

pub(crate) fn apply_selection(state: &AppState, group: &str, name: &str) -> Result<(), AppError> {
    state.lock()?.apply_preset(group, name)?;
    #[cfg(target_os = "linux")]
    sync_linux_eq(state).map_err(|error| {
        AppError::Message(format!(
            "Preset selected locally. Linux EQ update failed: {error}"
        ))
    })?;
    Ok(())
}

pub fn apply_preset(
    state: &AppState,
    group: String,
    name: String,
) -> Result<PresetLibrary, AppError> {
    apply_selection(state, &group, &name)?;
    load_presets(state)
}

pub fn save_preset(
    state: &AppState,
    group: String,
    name: String,
    content: String,
) -> Result<PresetLibrary, AppError> {
    {
        let mut guard = state.lock()?;
        guard.save_preset(&group, &name, &content)?;
    }
    #[cfg(target_os = "linux")]
    {
        if let Err(error) = crate::linux_eq::export_active_preset(state) {
            append_log_line(
                "WARN",
                format!("Linux EQ export after save failed: {error}"),
            );
        }
    }
    load_presets(state)
}

pub fn create_group(state: &AppState, name: String) -> Result<PresetLibrary, AppError> {
    let mut guard = state.lock()?;
    guard.create_group(&name)?;
    guard.snapshot()
}

pub fn set_group_emoji(
    state: &AppState,
    group: String,
    emoji: Option<String>,
) -> Result<PresetLibrary, AppError> {
    let mut guard = state.lock()?;
    guard.set_group_emoji(&group, emoji)?;
    guard.snapshot()
}

pub fn rename_group(
    state: &AppState,
    old_name: String,
    new_name: String,
) -> Result<PresetLibrary, AppError> {
    let mut guard = state.lock()?;
    guard.rename_group(&old_name, &new_name)?;
    guard.snapshot()
}

pub fn delete_group(state: &AppState, name: String) -> Result<PresetLibrary, AppError> {
    let mut guard = state.lock()?;
    guard.delete_group(&name)?;
    guard.snapshot()
}

pub fn reorder_groups(state: &AppState, order: Vec<String>) -> Result<PresetLibrary, AppError> {
    let mut guard = state.lock()?;
    guard.reorder_groups(&order)?;
    guard.snapshot()
}

pub fn create_preset(
    state: &AppState,
    group: String,
    name: String,
    content: Option<String>,
) -> Result<PresetLibrary, AppError> {
    let mut guard = state.lock()?;
    guard.create_preset(&group, &name, content)?;
    guard.snapshot()
}

pub fn rename_preset(
    state: &AppState,
    group: String,
    old_name: String,
    new_name: String,
) -> Result<PresetLibrary, AppError> {
    let mut guard = state.lock()?;
    guard.rename_preset(&group, &old_name, &new_name)?;
    guard.snapshot()
}

pub fn delete_preset(
    state: &AppState,
    group: String,
    name: String,
) -> Result<PresetLibrary, AppError> {
    let mut guard = state.lock()?;
    guard.delete_preset(&group, &name)?;
    guard.snapshot()
}

pub fn move_preset(
    state: &AppState,
    old_group: String,
    new_group: String,
    name: String,
    target_index: Option<usize>,
) -> Result<PresetLibrary, AppError> {
    let mut guard = state.lock()?;
    guard.move_preset(&old_group, &new_group, &name, target_index)?;
    guard.snapshot()
}

pub fn import_presets(
    state: &AppState,
    group: String,
    paths: Vec<String>,
) -> Result<PresetLibrary, AppError> {
    let mut guard = state.lock()?;
    guard.import_presets(&group, &paths)?;
    guard.snapshot()
}

pub fn attach_convolution_wav(
    state: &AppState,
    group: String,
    name: String,
    content: String,
    source_path: String,
) -> Result<PresetLibrary, AppError> {
    let mut guard = state.lock()?;
    guard.attach_convolution_wav(&group, &name, &content, &PathBuf::from(source_path))?;
    guard.snapshot()
}

pub fn remove_convolution_wav(
    state: &AppState,
    group: String,
    name: String,
    content: String,
) -> Result<PresetLibrary, AppError> {
    let mut guard = state.lock()?;
    guard.remove_convolution_wav(&group, &name, &content)?;
    guard.snapshot()
}

pub fn export_preset(
    state: &AppState,
    group: String,
    name: String,
    destination: String,
) -> Result<String, AppError> {
    let guard = state.lock()?;
    guard.export_preset(&group, &name, &PathBuf::from(destination))?;
    Ok(name)
}

pub fn export_app_settings(state: &AppState, destination: String) -> Result<(), AppError> {
    let mut guard = state.lock()?;
    guard.export_app_settings(&PathBuf::from(destination))
}

#[derive(Debug)]
pub enum RestoreOutcome {
    Restored(PresetLibrary),
    RestoredWithWarning(AppError),
}

pub fn import_app_settings(state: &AppState, source: String) -> Result<RestoreOutcome, AppError> {
    state.lock()?.import_app_settings(&PathBuf::from(source))?;
    // The replacement is committed. Even if audio or snapshot refresh fails,
    // callers must stop editing the old library and refresh from disk.
    #[cfg(target_os = "linux")]
    if let Err(error) = sync_linux_eq(state) {
        return Ok(RestoreOutcome::RestoredWithWarning(AppError::Message(
            format!("Linux EQ update failed: {error}"),
        )));
    }
    Ok(match load_presets(state) {
        Ok(snapshot) => RestoreOutcome::Restored(snapshot),
        Err(error) => RestoreOutcome::RestoredWithWarning(error),
    })
}

pub fn get_autorun_enabled() -> Result<bool, AppError> {
    crate::autorun::status()
}

pub fn set_autorun_enabled(enabled: bool) -> Result<bool, AppError> {
    if enabled {
        crate::autorun::enable()?;
    } else {
        crate::autorun::disable()?;
    }
    get_autorun_enabled()
}

pub fn reveal_path_in_explorer(path: String) -> Result<(), AppError> {
    let target = PathBuf::from(path);
    if !target.exists() {
        return Err(AppError::Message(format!(
            "The file or folder does not exist: {}",
            target.display()
        )));
    }

    #[cfg(target_os = "windows")]
    {
        // On Windows use the native Explorer.  Highlight files when
        // possible using the /select syntax.
        if target.is_dir() {
            Command::new("explorer.exe").arg(&target).spawn()?;
        } else {
            Command::new("explorer.exe")
                .arg(format!("/select,{}", target.display()))
                .spawn()?;
        }
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        // Reveal the containing directory; never execute a file as a fallback.
        let folder = if target.is_dir() {
            target.as_path()
        } else {
            target.parent().unwrap_or(&target)
        };
        let status = Command::new("xdg-open").arg(folder).status().map_err(|e| {
            AppError::Message(format!(
                "Cannot open {} with xdg-open: {e}",
                folder.display()
            ))
        })?;
        if !status.success() {
            return Err(AppError::Message(format!(
                "Cannot open {}. Check your default file manager (xdg-open: {status}).",
                folder.display()
            )));
        }
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        // On macOS use the `open` command.  Use `-R` to reveal
        // files in Finder when available.
        if target.is_dir() {
            Command::new("open").arg(&target).spawn()?;
        } else {
            // Use -R to reveal the file in Finder.
            Command::new("open")
                .args(["-R", target.to_str().unwrap_or_default()])
                .spawn()?;
        }
        return Ok(());
    }

    // Fallback for unsupported platforms: return an error indicating the
    // feature is unavailable.
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        Err(AppError::Message(
            "Revealing paths is not supported on this platform.".to_string(),
        ))
    }
}

pub fn open_apo_device_selector() -> Result<(), AppError> {
    #[cfg(not(target_os = "windows"))]
    {
        return Err(AppError::Message(
            "The Equalizer APO Device Selector is only available on Windows.".into(),
        ));
    }

    #[cfg(target_os = "windows")]
    {
        append_log_line("INFO", "Opening Equalizer APO Device Selector.");
        let install_path = detect_installed_install_path().ok_or_else(|| {
            AppError::Message(
                "Equalizer APO is not installed yet. Install or reinstall it first.".to_string(),
            )
        })?;
        let selector_path = selector_path_from_install_path(&install_path);

        if !selector_path.exists() {
            append_log_line(
                "ERROR",
                format!(
                    "Device Selector was not found at '{}'.",
                    selector_path.display()
                ),
            );
            return Err(selector_path_error(&selector_path));
        }

        let result = launch_device_selector(&selector_path, &install_path);
        match &result {
            Ok(_) => append_log_line(
                "INFO",
                format!(
                    "Device Selector launched from '{}'.",
                    selector_path.display()
                ),
            ),
            Err(error) => {
                append_log_line("ERROR", format!("Device Selector launch failed: {error}"))
            }
        }
        return result;
    }
}

pub fn open_repository_url() -> Result<(), AppError> {
    append_log_line(
        "INFO",
        "Opening the project repository in the default browser.",
    );
    webbrowser::open("https://github.com/smyhlin/SmartEQPresetSwitcher")
        .map_err(|error| AppError::Message(format!("Failed to open the repository URL: {error}")))
}

pub fn open_logs_location() -> Result<(), AppError> {
    let folder_path = log_folder_path()?;
    append_log_line(
        "INFO",
        format!("Opening the logs folder at '{}'.", folder_path.display()),
    );
    reveal_path_in_explorer(folder_path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selector_path_from_install_path_should_point_to_device_selector_exe() {
        let install_path = Path::new(r"C:\Program Files\EqualizerAPO");

        let selector_path = selector_path_from_install_path(install_path);

        assert_eq!(selector_path.parent(), Some(install_path));
        assert_eq!(selector_path.file_name().unwrap(), "DeviceSelector.exe");
    }

    #[test]
    fn should_retry_with_windows_powershell_only_when_pwsh_is_missing() {
        let error = AppError::Message(
            "The elevated PowerShell command 'pwsh.exe' exited with code 1. The system cannot find the file specified.".to_string(),
        );

        assert!(should_retry_with_windows_powershell(&error));
    }

    #[test]
    fn should_not_retry_windows_powershell_for_installer_failures() {
        let error = AppError::Message("Equalizer APO installer exited with code 1603.".to_string());

        assert!(!should_retry_with_windows_powershell(&error));
    }
}
