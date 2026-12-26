# SmartEQPresetSwitcher

Manage equalizer presets on Windows and Linux with a native Rust and Slint desktop app. Switch presets from the library, the system tray or a terminal. Windows uses Equalizer APO; Linux exports compatible presets for PipeWire or manual use with other EQ tools.

[Download the latest release](https://github.com/smyhlin/SmartEqualizerPresetsSwitcher/releases/latest) · Windows x64 (portable or installer) · Debian / Ubuntu amd64 · Arch Linux x86_64

![SmartEQ library with a six-filter headphone preset and its frequency response](docs/images/library.png)

## First preset

1. In **Library**, create a group for a listening setup, such as `Headphones`.
2. Import a preset `.txt` file, create one in the editor, or open **AutoEQ** to find a headphone profile. Preview the profile and import it into your group.
3. Select the preset and choose **Apply**. Selecting a row to edit it is different from activating it.
4. Open **Settings → Audio backend** to check the output paths and finish setup for your platform. You can also start with the local library and set up audio later.

Drag a preset onto another group or choose **Move…** below the preset list. **About** lists keyboard shortcuts. Save and Revert appear when the text changes. If a preset is too large for the editor, **Export…** saves the full text for external editing.

**Settings → Startup & backup** controls sign-in startup and saves or restores the library as JSON. Restoring replaces the current library and settings, including the config path. Save a backup before restoring another one.

The editor and AutoEQ preview show an estimated frequency response. Move the pointer over the graph to inspect frequency and gain. Editing the preset updates the preview without applying it. **Filters only** means the estimate omits directives such as channel routing or convolution. The graph is not a measurement of your playback device. Choose **Hide graph** for more editing space.

### Choosing an AutoEQ format

**Auto** prefers parametric filters and falls back to GraphicEQ. Choose **ParametricEQ** for `Filter:` lines suitable for PipeWire's `param_eq` or Equalizer APO. Choose **GraphicEQ** when your target needs a frequency/gain curve. Linux can approximate a GraphicEQ curve with 31 parametric bands; the result is not an exact conversion.

![AutoEQ catalogue with headphone search and format selection](docs/images/autoeq.png)

### Windows x64

Use **Settings → Audio backend** to install or reinstall Equalizer APO and open **Device Selector**. Enable processing on the device you actually use. If the current config directory is protected, choose **Use managed folder** to point APO at a writable folder. Installation and changes to the registry or protected files may require UAC approval. A matching `ConfigPath` confirms the folder, not that a device is processing audio.

### Linux x64

For system EQ, use PipeWire with its filter-chain module, WirePlumber and the PulseAudio bridge. **Apply** can restart user audio services and move streams to the **SmartEQPresetSwitcher EQ** sink, briefly interrupting playback. SmartEQ prefers WirePlumber for default output selection. An export alone does not mean audio is routed through it. Check your desktop sound settings and the [Linux setup and troubleshooting guide](docs/TUI_AND_LINUX.md#pipewire-setup).

**Bypass EQ** on Linux is a soft bypass. It clears the active selection and supplies a flat `Preamp: -0.1 dB` preset without removing the PipeWire configuration or disconnecting streams. Apply a preset to enable EQ again. Linux does not run Equalizer APO or emulate every APO directive.

## Desktop and terminal

The installed Linux command is `smart-eq-preset-switcher`. A Cargo build produces `smart_eq_preset_switcher` (`smart_eq_preset_switcher.exe` on Windows). Use the appropriate executable with the same arguments:

```bash
smart-eq-preset-switcher --gui
smart-eq-preset-switcher --tray
smart-eq-preset-switcher --tui
smart-eq-preset-switcher --tui list
smart-eq-preset-switcher --tui apply Headphones "Studio pair"
smart-eq-preset-switcher --tui disable
smart-eq-preset-switcher --autorun status
smart-eq-preset-switcher --boot-sync
```

Where supported, **Ctrl+Alt+E** toggles the main window. With a tray available, close the window to hide it and choose **Exit** from the tray to quit. See the [terminal and startup reference](docs/TUI_AND_LINUX.md) for headless use, autorun and diagnostics.

## Data and upgrades

The app uses `%APPDATA%\SmartEQPresetSwitcher` on Windows and `${XDG_CONFIG_HOME:-$HOME/.config}/SmartEQPresetSwitcher` on Linux. The default layout includes `presets.json`, `presets/`, `config/` and `logs/application.log`. Linux exports are in `linux-eq/`. View logs in **Settings → Logs**.

The native app reuses existing SmartEQPresetSwitcher data. When the new directory does not exist, startup attempts to migrate the legacy `SmartEqualizerAPO` directory. Rebuilding the managed config also recognizes older managed block markers.

## Build from source

From the repository root with a current stable Rust toolchain and the [platform prerequisites](docs/BUILDING.md):

```bash
cargo run --locked -- --gui
cargo run --locked -- --tui list
cargo build --release --locked
```

Cargo builds the Slint UI and Rust code together. The executable is under `target/release/`. For installers and packages, see [Building and packaging](docs/BUILDING.md).

| Target | Build command | Package |
| --- | --- | --- |
| Arch Linux | `scripts/build-linux.sh --arch` | `dist/arch/*.pkg.tar.zst` |
| Debian / Ubuntu | `scripts/build-linux.sh --deb` | `dist/deb/*.deb` |
| Linux AppImage (optional) | `scripts/build-linux.sh --appimage` | `dist/appimage/*.AppImage` |
| Windows NSIS | `scripts\build-windows.bat` | `dist/nsis/*.exe` |

## License

[MIT](LICENSE).
