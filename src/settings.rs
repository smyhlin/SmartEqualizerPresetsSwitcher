use crate::{
    commands, library, logging::LogSnapshot, state::AppError, Library, MainWindow, Settings, State,
};
use rfd::{FileDialog, MessageButtons, MessageDialog, MessageDialogResult, MessageLevel};
use slint::ComponentHandle;
use std::path::{Path, PathBuf};

pub(crate) fn bind(ui: &MainWindow, state: &State) {
    let settings = ui.global::<Settings>();
    settings.set_version(env!("CARGO_PKG_VERSION").into());
    let weak = ui.as_weak();
    let state = state.clone();
    settings.on_run(move |action, argument| {
        let Some(ui) = weak.upgrade() else { return };
        let panel = ui.global::<Settings>();
        if panel.get_busy() {
            return;
        }
        panel.set_message("".into());
        if action == "refresh" {
            refresh(&ui, &state);
            return;
        }
        let task = Task::Action {
            action: action.to_string(),
            argument: argument.to_string(),
            enable: !panel.get_autorun(),
        };
        run(&ui, &state, task);
    });
}

pub(crate) fn refresh(ui: &MainWindow, state: &State) {
    let panel = ui.global::<Settings>();
    if panel.get_loading() || panel.get_busy() {
        panel.set_pending(true);
        return;
    }
    panel.set_loading(true);
    panel.set_pending(false);
    let weak = ui.as_weak();
    let state = state.clone();
    std::thread::spawn(move || {
        let status = commands::get_eq_backend_status(&state);
        let autorun = commands::get_autorun_enabled();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            let panel = ui.global::<Settings>();
            panel.set_loading(false);
            if panel.get_pending() || panel.get_busy() {
                refresh(&ui, &state);
                return;
            }
            match status {
                Ok(status) => present(&ui, status),
                Err(error) => {
                    ui.set_backend_label("EQ status unknown".into());
                    panel.set_heading("EQ status unknown".into());
                    panel.set_detail(error.to_string().into());
                    panel.set_selection("".into());
                    panel.set_platform("".into());
                    panel.set_config("".into());
                    ui.set_status(error.to_string().into());
                }
            }
            match autorun {
                Ok(enabled) => show_autorun(&ui, enabled),
                Err(error) => {
                    panel.set_autorun_known(false);
                    panel.set_message(format!("Could not read startup setting: {error}").into());
                }
            }
        });
    });
}

fn show_autorun(ui: &MainWindow, enabled: bool) {
    let panel = ui.global::<Settings>();
    panel.set_autorun(enabled);
    panel.set_autorun_known(true);
    crate::desktop::set_autorun(enabled);
}

fn needs_setup(
    platform: &str,
    prompted: bool,
    protected: bool,
    apo_path: Option<&str>,
    empty: bool,
) -> bool {
    !prompted
        && match platform {
            "windows" => protected || apo_path.is_none(),
            "linux" => empty,
            _ => false,
        }
}

fn present(ui: &MainWindow, status: commands::EqBackendStatus) {
    let panel = ui.global::<Settings>();
    let welcome = needs_setup(
        &status.platform,
        status.config_path_prompted,
        status.needs_config_migration,
        status.installed_config_path.as_deref(),
        status.library_empty && status.state == "no_active_preset",
    );
    panel.set_welcome(welcome);
    if !panel.get_initialized() {
        panel.set_initialized(true);
        if welcome && ui.get_page() == 0 {
            ui.set_page(2);
        }
    }
    panel.set_protected_path(status.needs_config_migration);
    panel.set_platform(status.platform.into());
    panel.set_bypassed(status.state == "eq_disabled");
    panel.set_can_apply(status.active_preset_name.is_some() && status.state != "eq_disabled");
    let label = if status.state == "connected" {
        "APO ConfigPath matched".to_owned()
    } else {
        status.status_label
    };
    ui.set_backend_label(label.as_str().into());
    panel.set_heading(format!("{}  /  {label}", status.backend_name).into());
    panel.set_detail(status.status_detail.into());
    panel.set_selection(
        match (status.active_group_name, status.active_preset_name) {
            (Some(group), Some(preset)) => format!("Active preset: {group}  /  {preset}").into(),
            _ => "Active preset: none".into(),
        },
    );
    panel.set_config(status.config_path.unwrap_or_default().into());
    panel.set_managed(status.default_config_path.into());
    panel.set_installed(status.installed_config_path.unwrap_or_default().into());
    if let Some(path) = status.active_export_path {
        let parametric = Path::new(&path).with_file_name("active-parametric-eq.txt");
        panel.set_parametric(parametric.to_string_lossy().as_ref().into());
        panel.set_export_path(path.into());
    }
    panel.set_snippet(status.pipewire_config_path.unwrap_or_default().into());
    panel.set_setup_label(status.setup_action_label.into());
    panel.set_detection(status.detected_backend_label.unwrap_or_default().into());
    let detail = status.detected_backend_detail.unwrap_or_default();
    let hint = status.setup_hint.unwrap_or_default();
    panel.set_hint(format!("{detail} {hint}").trim().into());
    panel.set_install_command(status.install_command.unwrap_or_default().into());
    panel.set_restart_command(status.restart_command.unwrap_or_default().into());
}

enum Task {
    Action {
        action: String,
        argument: String,
        enable: bool,
    },
    Restore(String),
}

enum Outcome {
    Cancelled,
    Done(String),
    Changed(String),
    Autorun(bool),
    Logs(LogSnapshot),
    Restore(String),
    Restored(Option<String>),
    Library,
}

fn restore(state: &State, path: String) -> Result<Outcome, AppError> {
    let warning = match commands::import_app_settings(state, path)? {
        commands::RestoreOutcome::Restored(_) => None,
        commands::RestoreOutcome::RestoredWithWarning(error) => {
            crate::logging::append_log_line("WARN", format!("Backup restored. {error}"));
            Some(error.to_string())
        }
    };
    Ok(Outcome::Restored(warning))
}

// The software renderer uses bounded physical coordinates. A 64 KiB tail
// can contain tens of thousands of lines, or a single very long diagnostic.
fn log_pages(mut text: &str) -> Vec<slint::SharedString> {
    let mut pages = Vec::new();
    while !text.is_empty() {
        let mut start = text.len();
        let mut lines = 0;
        let mut boundary = None;
        for (i, ch) in text.char_indices().rev() {
            if ch == '\n' && i + 1 < text.len() {
                boundary = Some(i + 1);
            }
            lines += usize::from(ch == '\n' || ch == '\r');
            if lines > 100 || text.len() - i > 4096 {
                // Keep entries intact unless a line alone exceeds a page.
                start = boundary.unwrap_or(start);
                break;
            }
            start = i;
        }
        pages.push(text[start..].into());
        text = &text[..start];
    }
    if pages.is_empty() {
        pages.push("The log is empty.".into());
    }
    pages
}

fn run(ui: &MainWindow, state: &State, task: Task) {
    // Tray navigation can still open the editor while Settings is busy.
    let restoring = matches!(task, Task::Restore(_));
    let disabling = matches!(&task, Task::Action { action, .. } if action == "disable");
    if restoring {
        ui.global::<Library>().set_busy(true);
    }
    let panel = ui.global::<Settings>();
    if panel.get_loading() {
        panel.set_pending(true);
    }
    panel.set_busy(true);
    panel.set_message("Working…".into());
    let weak = ui.as_weak();
    let state = state.clone();
    std::thread::spawn(move || {
        let result = match task {
            Task::Action {
                action,
                argument,
                enable,
            } => perform(&state, &action, argument, enable),
            Task::Restore(path) => restore(&state, path),
        };
        if let Err(error) = &result {
            crate::logging::append_log_line("ERROR", error.to_string());
        }
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if restoring {
                ui.global::<Library>().set_busy(false);
            }
            let panel = ui.global::<Settings>();
            panel.set_busy(false);
            panel.set_message("".into());
            let mut reload = false;
            let message = match result {
                Ok(Outcome::Cancelled) => None,
                Ok(Outcome::Done(message)) => Some(message),
                Ok(Outcome::Changed(message)) => {
                    reload = true;
                    Some(message)
                }
                Ok(Outcome::Library) => {
                    panel.set_welcome(false);
                    ui.set_page(0);
                    None
                }
                Ok(Outcome::Restore(path)) => {
                    if library::approve_discard(&ui) {
                        run(&ui, &state, Task::Restore(path));
                        return;
                    }
                    None
                }
                Ok(Outcome::Restored(warning)) => {
                    // Let refresh reselect from the restored library, even for a
                    // preset with the same name as the previously edited one.
                    library::discard_draft(&ui);
                    reload = true;
                    Some(match warning {
                        Some(detail) => format!("Backup restored. {detail}"),
                        None => "Backup restored.".into(),
                    })
                }
                Ok(Outcome::Autorun(enabled)) => {
                    show_autorun(&ui, enabled);
                    Some(
                        if enabled {
                            "Startup enabled."
                        } else {
                            "Startup disabled."
                        }
                        .into(),
                    )
                }
                Ok(Outcome::Logs(log)) => {
                    panel.set_log_path(log.log_path.into());
                    panel.set_log_page(0);
                    panel.set_logs(slint::ModelRc::new(slint::VecModel::from(log_pages(
                        &log.content,
                    ))));
                    None
                }
                Err(error) => {
                    // Bypass may already have cleared the active selection.
                    reload = disabling;
                    panel.set_pending(true);
                    Some(error.to_string())
                }
            };
            if let Some(message) = message {
                panel.set_message(message.as_str().into());
                ui.set_status(message.into());
            }
            if reload {
                crate::refresh(&ui, &state);
            } else if panel.get_pending() {
                refresh(&ui, &state);
            }
        });
    });
}

fn confirm(title: &str, description: &str) -> bool {
    MessageDialog::new()
        .set_level(MessageLevel::Warning)
        .set_title(title)
        .set_description(description)
        .set_buttons(MessageButtons::OkCancel)
        .show()
        == MessageDialogResult::Ok
}

fn path_string(path: PathBuf) -> Result<String, AppError> {
    path.into_os_string()
        .into_string()
        .map_err(|_| AppError::Message("Choose a path with valid Unicode characters.".into()))
}

fn perform(
    state: &State,
    action: &str,
    argument: String,
    enable: bool,
) -> Result<Outcome, AppError> {
    use commands as api;
    let outcome = match action {
        "local" => {
            state.lock()?.mark_config_path_prompted(true)?;
            Outcome::Library
        }
        "show" => {
            api::reveal_path_in_explorer(argument)?;
            Outcome::Done("Opened location.".into())
        }
        "logs" => Outcome::Logs(api::load_logs()?),
        "folder" => {
            api::open_logs_location()?;
            Outcome::Done("Opened logs folder.".into())
        }
        "repository" => {
            api::open_repository_url()?;
            Outcome::Done("Opened project in browser.".into())
        }
        "autoeq" => {
            webbrowser::open("https://github.com/jaakkopasanen/AutoEq")
                .map_err(|e| AppError::Message(format!("Could not open AutoEQ: {e}")))?;
            Outcome::Done("Opened AutoEQ in browser.".into())
        }
        "autorun" => Outcome::Autorun(api::set_autorun_enabled(enable)?),
        "disable" => Outcome::Changed(api::disable_eq(state)?.status_label),
        #[cfg(target_os = "linux")]
        "export" => Outcome::Changed(api::export_linux_eq_status(state)?.status_label),
        #[cfg(target_os = "linux")]
        "setup" => {
            if !confirm("Set up Linux EQ?", "This can restart PipeWire and WirePlumber, briefly interrupting playback, and route audio to the EQ sink.") {
                return Ok(Outcome::Cancelled);
            }
            Outcome::Changed(api::setup_linux_system_eq(state)?.status_label)
        }
        #[cfg(target_os = "windows")]
        "install" => {
            if !confirm("Install or repair Equalizer APO?", "Run the Equalizer APO installer with administrator privileges? Check your playback device in Device Selector afterwards.") {
                return Ok(Outcome::Cancelled);
            }
            api::install_or_reinstall_apo(state)?;
            Outcome::Changed(
                "Installer finished. Check ConfigPath and select your playback device.".into(),
            )
        }
        #[cfg(target_os = "windows")]
        "selector" => {
            api::open_apo_device_selector()?;
            Outcome::Done("Opened Device Selector.".into())
        }
        "choose" | "path" => {
            let path = if action == "choose" {
                let Some(path) = FileDialog::new()
                    .set_title("Choose config folder")
                    .set_directory(argument)
                    .pick_folder()
                else {
                    return Ok(Outcome::Cancelled);
                };
                path_string(path)?
            } else {
                argument
            };
            let change = if cfg!(target_os = "windows") {
                "Update Equalizer APO’s registry ConfigPath and write the active config here? Administrator permission may be required."
            } else {
                "Write the active configuration to this folder?"
            };
            if !confirm("Change config folder?", &format!("{change}\n\n{path}")) {
                return Ok(Outcome::Cancelled);
            }
            api::set_config_path(state, path)?;
            #[cfg(target_os = "windows")]
            state.lock()?.mark_config_path_prompted(true)?;
            Outcome::Changed("Configuration folder updated.".into())
        }
        "backup" | "restore" => {
            let dialog = FileDialog::new().add_filter("JSON backup", &["json"]);
            if action == "backup" {
                let Some(path) = dialog
                    .set_file_name("smart-eq-preset-switcher-backup.json")
                    .save_file()
                else {
                    return Ok(Outcome::Cancelled);
                };
                let path = path_string(path)?;
                if !confirm("Save backup?", &format!("Save groups, presets and settings here, replacing any existing file?\n\n{path}")) {
                    return Ok(Outcome::Cancelled);
                }
                api::export_app_settings(state, path)?;
                Outcome::Done("Backup saved.".into())
            } else {
                let Some(path) = dialog.pick_file() else {
                    return Ok(Outcome::Cancelled);
                };
                let path = path_string(path)?;
                if !confirm("Restore backup?", &format!("Replace all current groups, presets and settings with this backup? Only restore a file you trust.\n\n{path}")) {
                    return Ok(Outcome::Cancelled);
                }
                Outcome::Restore(path)
            }
        }
        _ => {
            return Err(AppError::Message(format!(
                "Unavailable settings action: {action}"
            )))
        }
    };
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::{log_pages, needs_setup};

    #[test]
    fn protected_config_offers_migration_even_with_an_existing_library() {
        let apo = Some(r"C:\Program Files\EqualizerAPO\config");
        assert!(needs_setup("windows", false, true, apo, false));
        assert!(!needs_setup("windows", true, true, apo, false));
        assert!(!needs_setup("windows", false, false, apo, false));
    }

    #[test]
    fn log_pages_keep_newest_text_and_bound_rendered_height() {
        let text = format!("{}{}latest", "x\r\n".repeat(12000), "ї".repeat(9000));
        let pages = log_pages(&text);
        assert!(pages[0].ends_with("latest"));
        for page in &pages {
            assert!(page.len() <= 4096 && page.lines().count() <= 101);
        }
        let restored: String = pages.iter().rev().map(|p| p.as_str()).collect();
        assert_eq!(restored, text);
    }

    #[test]
    fn local_only_choice_survives_an_empty_library_and_missing_backend() {
        for platform in ["linux", "windows"] {
            assert!(needs_setup(platform, false, false, None, true));
            assert!(!needs_setup(platform, true, false, None, true));
        }
        assert!(!needs_setup("linux", false, false, None, false));
    }
}
