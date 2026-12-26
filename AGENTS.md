# SmartEQPresetSwitcher contributor notes

SmartEQPresetSwitcher is a native Rust and Slint desktop app for Windows and Linux. Read the affected code first and keep changes focused. The root `Cargo.toml` defines the package and version; commit `Cargo.lock`. The Cargo executable is `smart_eq_preset_switcher`; Linux packages expose `smart-eq-preset-switcher`.

## Source map

- `build.rs` compiles `ui/app.slint` and its imported Slint components. Keep layout and transient presentation in `ui/` and backend work in Rust.
- `src/main.rs`, `src/lib.rs`, `src/desktop.rs`: startup, shared state, window, tray and shortcuts. Dispatch terminal and headless modes without initializing the desktop. Keep the window reachable if the tray or shortcut is unavailable.
- `src/library.rs`, `src/discover.rs`, `src/settings.rs`: bind the corresponding views. Preserve unsaved drafts across unrelated refreshes and confirm before discarding edits. Refresh the library, settings and tray after mutations.
- `src/state.rs`, `src/commands.rs`: persisted data, backups, managed config and platform services. Preserve existing data paths, backup compatibility and legacy migration. Use old branding only for migration.
- `src/autoeq.rs`, `src/linux_eq.rs`, `src/autorun.rs`, `src/tui.rs`, `src/logging.rs`: catalog and downloads, Linux exports, startup, terminal commands and diagnostics.
- `icons/` and `resources/` contain source assets. Keep build, bootstrap and installer scripts in `scripts/`.

Use weak Slint handles in callbacks. Keep network, installation and service operations off the UI thread. Release state locks before UI callbacks or process waits. Report actionable errors and log external command failures. Keep platform-specific code behind `#[cfg(target_os = "...")]`. Equalizer APO installation, Device Selector, registry `ConfigPath`, UAC and Run-key autorun are Windows-only.

## Linux audio safety

**Disable EQ is a soft bypass, not graph teardown.** Persist `eq_disabled=true`, clear the active selection and write `Preamp: -0.1 dB` to the shadow `linux-eq/active-parametric-eq.txt`. Keep the PipeWire configuration and exports. Apply a preset to re-enable EQ. Preserve bypass across GUI, tray, TUI, boot sync and backup restore.

Never delete links, remove the filter-chain snippet or active exports, or force streams back to hardware on disable. These actions can mute audio. Any future teardown needs its own explicit action. Export readiness is not proof of routing. Do not conflate `pactl` sinks, `wpctl` IDs and PipeWire nodes. See [Linux diagnostics](docs/TUI_AND_LINUX.md#diagnostics) for paths and inspection commands.

## Checks and packaging

Run applicable checks from the repository root:

```bash
cargo check --locked
cargo test --locked
scripts/check-project.sh --strict-source
```

For audio changes, include a manual plan for apply, bypass, restart and reapply. Check the app log, sink and stream routing, not just file existence. For packaging changes, exercise the affected native builder on its host; see [Building](docs/BUILDING.md). Arch uses `makepkg`, not hand-written pacman metadata, a Debian package or an AppImage by default. Keep an existing system Rust toolchain on Arch. Do not force a display backend in the launcher.

Keep `target/` and `dist/` out of source control. Update [README](README.md) for user-facing changes, [Building](docs/BUILDING.md) for build and packaging changes, and [Terminal and Linux](docs/TUI_AND_LINUX.md) for command or audio changes.
