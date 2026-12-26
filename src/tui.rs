//! Headless, single-command and interactive terminal interfaces.

use std::{
    io::{self, BufRead, Write},
    path::PathBuf,
};

use crate::{
    autorun,
    state::{AppError, AppState},
};

const HELP: &str = "Available commands:
  help                           Show this message
  list | ls                      List preset groups and active presets
  apply <group> <preset>         Activate the given preset
  disable                        Bypass EQ until a preset is applied
  groups                         List group names
  presets <group>                List presets in a group
  create-group <name>            Create a new preset group
  create-preset <group> <name>   Create a new empty preset
  import <group> <file> [files]  Import one or more preset files into a group
  config <path>                  Set the active backend configuration path
  autorun status                 Show whether the app starts automatically
  autorun enable                 Enable autorun at login / boot
  autorun disable                Disable autorun
  linux-status | status          Export the current preset to Linux EQ files
  quit | exit                    Exit the program";

/// Arguments after `--tui` form one command. Without arguments, read a REPL.
pub fn run(args: &[String]) -> i32 {
    // Listing presets or requesting help must not rewrite live audio files.
    match AppState::load() {
        Ok(state) => run_session(&state, args, io::stdin().lock()),
        Err(error) => {
            eprintln!("Error initializing application state: {error}");
            1
        }
    }
}

fn run_session(state: &AppState, args: &[String], mut input: impl BufRead) -> i32 {
    if !args.is_empty() {
        return match handle_command(args, state) {
            Ok(_) => 0,
            Err(error) => {
                eprintln!("{error}");
                1
            }
        };
    }

    println!("SmartEQPresetSwitcher (TUI mode)");
    println!("Type 'help' to see available commands. Type 'quit' or 'exit' to leave.\n");
    let mut line = String::new();
    loop {
        print!("smart-eq> ");
        if let Err(error) = io::stdout().flush() {
            eprintln!("Cannot write prompt: {error}");
            return 1;
        }
        line.clear();
        match input.read_line(&mut line) {
            Ok(0) => return 0,
            Ok(_) => {}
            Err(error) => {
                eprintln!("Cannot read command: {error}");
                return 1;
            }
        }
        let parts: Vec<_> = line.split_whitespace().map(str::to_owned).collect();
        match handle_command(&parts, state) {
            Ok(false) => return 0,
            Ok(true) => {}
            Err(error) => eprintln!("{error}"),
        }
    }
}

fn usage(syntax: &str) -> AppError {
    AppError::Message(format!("Usage: {syntax}"))
}

/// A successful quit returns false. Errors end a single command but not a REPL.
fn handle_command(args: &[String], state: &AppState) -> Result<bool, AppError> {
    let Some((cmd, args)) = args.split_first() else {
        return Ok(true);
    };
    match cmd.as_str() {
        "help" | "?" if args.is_empty() => println!("{HELP}"),
        "quit" | "exit" if args.is_empty() => return Ok(false),
        "list" | "ls" if args.is_empty() => {
            let snapshot = state.lock()?.snapshot()?;
            if snapshot.eq_disabled {
                println!("  (EQ bypassed)");
            }
            if snapshot.groups.is_empty() {
                println!("No preset groups found.");
            }
            for group in &snapshot.groups {
                let active = group.active_preset.as_deref().unwrap_or("(none)");
                println!("{} (active: {})", group.name, active);
                for preset in &group.presets {
                    let marker = if group.active_preset.as_ref() == Some(&preset.name) {
                        "*"
                    } else {
                        " "
                    };
                    println!("  {marker} {}", preset.name);
                }
            }
        }
        "groups" if args.is_empty() => {
            let snapshot = state.lock()?.snapshot()?;
            for group in snapshot.groups {
                println!("{}", group.name);
            }
        }
        "presets" => {
            let [name] = args else {
                return Err(usage("presets <group>"));
            };
            let snapshot = state.lock()?.snapshot()?;
            let group = snapshot
                .groups
                .iter()
                .find(|group| &group.name == name)
                .ok_or_else(|| AppError::GroupNotFound(name.clone()))?;
            for preset in &group.presets {
                println!("{}", preset.name);
            }
        }
        "apply" => {
            let [group, preset] = args else {
                return Err(usage("apply <group> <preset>"));
            };
            crate::commands::apply_selection(state, group, preset)?;
            println!("Applied preset '{group} / {preset}'");
        }
        "disable" if args.is_empty() => {
            crate::commands::bypass_eq(state)?;
            println!("EQ bypassed. Select a preset and Apply to re-enable.");
        }
        "create-group" => {
            let [name] = args else {
                return Err(usage("create-group <name>"));
            };
            state.lock()?.create_group(name)?;
            println!("Group '{name}' created.");
        }
        "create-preset" => {
            let [group, name] = args else {
                return Err(usage("create-preset <group> <name>"));
            };
            state.lock()?.create_preset(group, name, None)?;
            println!("Preset '{name}' created in group '{group}'.");
        }
        "import" => {
            let [group, files @ ..] = args else {
                return Err(usage("import <group> <file> [files...]"));
            };
            if files.is_empty() {
                return Err(usage("import <group> <file> [files...]"));
            }
            state.lock()?.import_presets(group, files)?;
            println!("Imported {} file(s) into group '{group}'.", files.len());
        }
        "config" => {
            let [path] = args else {
                return Err(usage("config <path>"));
            };
            state.lock()?.set_config_path(PathBuf::from(path))?;
            println!("Configuration path updated.");
        }
        "autorun" => {
            let [action] = args else {
                return Err(usage("autorun <status|enable|disable>"));
            };
            match action.as_str() {
                "status" => {
                    let status = if autorun::status()? {
                        "enabled"
                    } else {
                        "disabled"
                    };
                    println!("Autorun is {status}.");
                }
                "enable" => {
                    autorun::enable()?;
                    println!("Autorun enabled.");
                }
                "disable" => {
                    autorun::disable()?;
                    println!("Autorun disabled.");
                }
                _ => return Err(usage("autorun <status|enable|disable>")),
            }
        }
        "linux-status" | "status" if args.is_empty() => {
            #[cfg(target_os = "linux")]
            {
                crate::linux_eq::export_active_preset(state)?;
                println!("Linux EQ configuration exported.");
            }
            #[cfg(not(target_os = "linux"))]
            return Err(AppError::Message(
                "Linux EQ export is only available on Linux.".into(),
            ));
        }
        "help" | "?" | "quit" | "exit" | "list" | "ls" | "groups" | "disable" | "linux-status"
        | "status" => {
            return Err(usage(cmd));
        }
        _ => {
            return Err(AppError::Message(format!(
                "Unknown command: {cmd}. Type 'help' to see available commands."
            )))
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_shot_reports_usage_and_backend_failures() -> Result<(), AppError> {
        let dir = tempfile::tempdir()?;
        let state = AppState::load_from_dir(dir.path().to_owned())?;
        let run = |args: &[&str]| {
            let args: Vec<_> = args.iter().map(|arg| (*arg).to_owned()).collect();
            run_session(&state, &args, io::empty())
        };
        assert_eq!(run(&["unknown"]), 1);
        assert_eq!(run(&["apply", "group"]), 1);
        assert_eq!(run(&["create-group", "Studio speakers"]), 0);
        assert_eq!(run(&["create-group", "Studio speakers"]), 1);
        assert_eq!(run(&["create-preset", "missing", "Bass"]), 1);
        Ok(())
    }

    #[test]
    fn repl_continues_after_command_error_but_exits_on_eof_or_input_error() -> Result<(), AppError>
    {
        let dir = tempfile::tempdir()?;
        let state = AppState::load_from_dir(dir.path().to_owned())?;
        let commands = &b"unknown\ncreate-group Speakers\n"[..];
        assert_eq!(run_session(&state, &[], commands), 0);
        assert!(dir.path().join("presets/Speakers").is_dir());
        assert_eq!(run_session(&state, &[], &b"\xff"[..]), 1);
        Ok(())
    }
}
