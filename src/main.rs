#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use smart_eq_preset_switcher_lib::{self as app, autorun, state, tui};

fn autorun_command(command: &str) -> Result<(), state::AppError> {
    match command {
        "enable" => {
            autorun::enable()?;
            println!("Autorun enabled.");
        }
        "disable" => {
            autorun::disable()?;
            println!("Autorun disabled.");
        }
        "status" => {
            let status = if autorun::status()? {
                "enabled"
            } else {
                "disabled"
            };
            println!("Autorun is {status}.");
        }
        _ => {
            return Err(state::AppError::Message(
                "Usage: --autorun [status|enable|disable]".into(),
            ))
        }
    }
    Ok(())
}

fn run() -> Result<i32, Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let command = args.next();
    #[cfg(all(windows, not(debug_assertions)))]
    if matches!(
        command.as_deref(),
        Some("--tui" | "--boot-sync" | "--autorun")
    ) {
        use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
        // A Windows-subsystem binary has no console of its own. Attach only
        // for terminal invocations; a background sync may have no parent console.
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
    match command.as_deref() {
        Some("--tui") => return Ok(tui::run(&args.collect::<Vec<_>>())),
        Some("--boot-sync") => {
            autorun::boot_sync().map_err(|e| format!("Boot sync failed: {e}"))?
        }
        Some("--autorun") => autorun_command(args.next().as_deref().unwrap_or("status"))?,
        _ => {
            if let Some(code) = state::try_handle_cli_mode() {
                return Ok(code);
            }
            app::run()?;
        }
    }
    Ok(0)
}

fn main() {
    std::panic::set_hook(Box::new(|info| {
        eprintln!("SmartEQPresetSwitcher: {info}");
        app::log_process_error(format!(
            "SmartEQ {} unhandled panic: {info}",
            env!("CARGO_PKG_VERSION")
        ));
    }));
    let code = run().unwrap_or_else(|error| {
        eprintln!("SmartEQPresetSwitcher: {error}");
        app::log_process_error(error.to_string());
        1
    });
    std::process::exit(code);
}
