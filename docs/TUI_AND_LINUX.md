# Terminal, startup and Linux audio

The examples use `smart-eq-preset-switcher`, the installed Linux command. For a release build, substitute `./target/release/smart_eq_preset_switcher` or `target\release\smart_eq_preset_switcher.exe` on Windows. Run as your normal user so the app sees your library, audio session and startup settings.

## Terminal commands

`--tui` starts a command prompt without opening a desktop window. Supply a command after `--tui` to run it once and exit. The interactive prompt splits input on whitespace. For names or paths containing spaces, use single-command mode and let your shell handle quoting:

```bash
smart-eq-preset-switcher --tui
smart-eq-preset-switcher --tui list
smart-eq-preset-switcher --tui presets "Desk headphones"
smart-eq-preset-switcher --tui apply "Desk headphones" "Studio pair"
smart-eq-preset-switcher --tui disable
```

| Command | Effect |
| --- | --- |
| `help` | Show command help. |
| `list` or `ls` | Show groups, presets and active selections. |
| `groups` | List group names. |
| `presets <group>` | List presets in a group. |
| `create-group <name>` | Add a group. |
| `create-preset <group> <name>` | Create an empty preset. |
| `import <group> <file> [files...]` | Import one or more preset files. |
| `apply <group> <preset>` | Activate the named preset. |
| `disable` | Bypass EQ. Apply a preset to re-enable it. |
| `config <path>` | Set the backend config directory, not the library location. |
| `autorun status`, `autorun enable`, `autorun disable` | Query or change startup for the current user. |
| `linux-status` or `status` | **Write** Linux exports for the current selection. This is not a read-only routing check. |
| `quit` or `exit` | Leave the interactive prompt. |

## Desktop and startup

Use `--gui` to open the main window and `--tray` to request a background launch. A tray requires desktop support. Where the system allows global shortcut registration, **Ctrl+Alt+E** toggles the window. Some Wayland sessions restrict global shortcuts. Use the tray or launch with `--gui` if the shortcut is unavailable.

`--boot-sync` refreshes the saved configuration without opening a window or prompting for input. It is a one-shot operation, not an audio daemon. `--autorun` is also available directly:

```bash
smart-eq-preset-switcher --boot-sync
smart-eq-preset-switcher --autorun status
smart-eq-preset-switcher --autorun enable
smart-eq-preset-switcher --autorun disable
```

Enable autorun from the installation you intend to keep: startup entries refer to the executable path. Windows uses the current user's Run registry key. Linux uses two separate entries under the user config directory (normally `~/.config`, or `$XDG_CONFIG_HOME` when set):

- `autostart/smart-eq-preset-switcher.desktop` requests tray mode at desktop login.
- `systemd/user/smart-eq-preset-switcher.service` runs `--boot-sync` through the user service manager.

The login checkbox reflects the desktop autostart entry. If the user manager is offline, SmartEQ configures the boot-sync unit without starting it immediately. With a running user manager, enabling autorun also attempts `loginctl enable-linger` so the manager can start before login. System policy may prevent this. Lingering is shared by other services; disabling the app's autorun does not turn it off. Inspect startup separately from audio routing:

```bash
systemctl --user is-enabled smart-eq-preset-switcher.service
journalctl --user -b -u smart-eq-preset-switcher.service --no-pager
loginctl show-user "$USER" -p Linger
```

## PipeWire setup

Linux support exports compatible preset syntax, not a complete Equalizer APO implementation. For system EQ you need PipeWire with `libpipewire-module-filter-chain` and the builtin `param_eq` filter, a session manager such as WirePlumber, and `pipewire-pulse` plus `pactl` for automatic routing. EasyEffects is optional for manual workflows. Windows installation and Device Selector controls do not apply to Linux.

1. Open **Settings → Audio backend**. Check the detected tools and services. Review the suggested package command before running it yourself; the app need not run as root.
2. Use a preset with parametric `Filter:` lines if available. For a GraphicEQ-only preset, the app approximates the curve with a 31-band parametric EQ. Other directives, including convolution, are not automatically translated into PipeWire effects.
3. In **Library**, select the preset and choose **Apply**. Use **Refresh exports** in Settings to regenerate files without requesting a service restart. Use the setup or restart action to load the filter chain.
4. Check the **SmartEQPresetSwitcher EQ** output in your desktop sound settings. If a player continues using hardware directly, choose the EQ output for that stream as well.

**Apply and setup can briefly interrupt all playback.** When a preset generates a filter chain, both the desktop app and `--tui apply` request a reload of user audio services. SmartEQ first tries WirePlumber (`wpctl` and `pw-dump`) to select the EQ sink. It uses `pactl` as a fallback and for moving existing Pulse streams. A raw export alone (for example, a preset containing only `Preamp: -4 dB`) needs no audio service. Explicit setup requires a compatible active preset and reports errors if the reload or automatic routing fails. A successful export does not guarantee a service restart, a working filter or correct routing. The equivalent service reload on a systemd desktop is:

```bash
systemctl --user try-restart pipewire.service pipewire-pulse.service wireplumber.service
```

`try-restart` only restarts active services. Check the journal if services are missing or fail to start. On other desktops, use your session's audio controls or sign out and back in after first setup.

### Generated files

Paths below are relative to the user config directory. Edit the library preset, not these generated copies.

| File | Purpose |
| --- | --- |
| `SmartEQPresetSwitcher/linux-eq/active-equalizerapo.txt` | Active preset text for compatible tools. |
| `SmartEQPresetSwitcher/linux-eq/active-parametric-eq.txt` | Parametric input read by the PipeWire filter. |
| `pipewire/pipewire.conf.d/99-smart-eq-preset-switcher-parametric-eq.conf` | Filter-chain definition for the virtual sink `smart-eq-preset-switcher.eq`. |

**Preset exported only** means the raw export exists without a filter-chain snippet. A generated PipeWire configuration is separate from the system's default output. If `pactl` reports `Failure: Not supported`, check that `wpctl` and `pw-dump` are installed and the WirePlumber session is running. Check the default and existing streams separately.

### Disable EQ safely

**Disable EQ** and `--tui disable` use a soft bypass. The app records bypass, clears the active selection and writes a flat parametric preset:

```text
Preamp: -0.1 dB
```

This keeps the PipeWire configuration and other exports in place. Without the app’s filter-chain snippet, bypass is local and requires neither PipeWire nor systemd. With the snippet installed, bypass requests a reload without changing routing. A reload can briefly interrupt playback. Do not remove the snippet, unlink nodes, delete exports or force every stream to hardware as part of bypass: this can leave PipeWire or WirePlumber with a silent route. To resume EQ, select a preset and **Apply** it again. Turning off autorun is a separate setting.

If a reload fails after **Apply** or **Disable EQ**, the selection or bypass is still saved. The terminal reports the failure with a nonzero exit code. Check `--tui list` for the saved state, then reload the audio session and check the live routing separately. Similarly, **Backup restored** followed by a warning means the new library is already in place; address the audio error rather than restoring the backup again.

## Diagnostics

If you hear no effect, play audio and compare the default sink, per-stream sink indices and the graph:

```bash
pactl get-default-sink
pactl list short sinks
pactl list short sink-inputs
wpctl status --name
pw-link -lI
journalctl --user -b -u pipewire.service -u pipewire-pulse.service -u wireplumber.service -n 120 --no-pager
```

Look for `smart-eq-preset-switcher.eq` in the sink list. Compare its index with the sink column in `pactl list short sink-inputs`. A default sink alone does not tell you where an existing stream plays. PulseAudio sink names and indices, WirePlumber IDs and PipeWire node names are not interchangeable.

**Settings → Logs** opens the latest page of the log tail. Use **Older**, **Newer** and **Latest** to navigate or **Open folder** for the full file. For startup issues, run the installed app from a terminal and inspect the log and user journal:

```bash
smart-eq-preset-switcher --gui
tail -n 120 "${XDG_CONFIG_HOME:-$HOME/.config}/SmartEQPresetSwitcher/logs/application.log"
journalctl --user -b --grep='SmartEQPresetSwitcher|smart-eq-preset-switcher|smart_eq_preset_switcher' --no-pager
```
