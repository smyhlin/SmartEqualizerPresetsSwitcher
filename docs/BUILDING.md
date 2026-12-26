# Building and packaging

Run commands from the repository root. SmartEQPresetSwitcher is a single Rust package for Windows x64 and Linux x86_64. Cargo reads `Cargo.toml` and `Cargo.lock`; `build.rs` compiles `ui/app.slint` and its imports into the application. Slint uses the winit backend and software rendering. No separate frontend build or development server is required.

## Build an executable

Install a current stable Rust toolchain with Cargo and the native toolchain for your host (see below). The first build needs access to the locked dependencies.

```bash
cargo check --locked
cargo run --locked -- --gui
cargo run --locked -- --tui list
cargo build --release --locked
```

Cargo passes arguments after `--` to the app. Debug builds go under `target/debug/`. A native release build produces `target/release/smart_eq_preset_switcher` on Linux or `target\release\smart_eq_preset_switcher.exe` on Windows. Builds with an explicit target triple use `target/<triple>/release/`. These executables are not installers.

The Windows and Linux release builds prioritize executable size with `opt-level = "z"`, whole-program LTO, one codegen unit and stripped symbols. Release builds abort on panic. Use a debug build for troubleshooting. The Windows installer compresses its payload with LZMA; the standalone executable is not packed.

## Linux

Use a C/C++ build toolchain, `pkg-config` and Rust. For desktop use, provide a working Wayland or X11 session, system fonts and a desktop portal with a file chooser. Tray integration uses the session bus and a StatusNotifier host. PipeWire is for [audio integration](TUI_AND_LINUX.md#pipewire-setup), not a prerequisite for editing the library.

### Bootstrap

The bootstrap script supports Arch with `pacman` and Debian/Ubuntu with `apt-get`. Start with the check-only form to inspect prerequisites without installing packages. Run the second command if you want the script to install missing build dependencies.

```bash
scripts/bootstrap-linux.sh --no-install
scripts/bootstrap-linux.sh
```

Run scripts as a normal user. System package installation can require elevated privileges; `makepkg` must not run as root. On Arch, the `rust` and `rustup` packages conflict. Keep your existing provider. Use `--rust` or `--rustup` with the bootstrap script only when selecting one explicitly. A system Rust toolchain is sufficient for native builds.

### Packages

`scripts/build-linux.sh` selects Arch packaging on Arch and Debian packaging on Debian/Ubuntu. To choose a specific output, run **one** of these commands with the corresponding packaging tools installed:

| Command | Tool | Output |
| --- | --- | --- |
| `scripts/build-linux.sh --arch` | `makepkg` | `dist/arch/*.pkg.tar.zst` |
| `scripts/build-linux.sh --deb` | `dpkg-deb` | `dist/deb/*.deb` |
| `scripts/build-linux.sh --appimage` | `appimagetool` | `dist/appimage/*.AppImage` |
| `scripts/build-linux.sh --all` | `dpkg-deb` and `appimagetool` | Debian package and AppImage |

The native package builders are also available directly as `scripts/build-arch-package.sh` and `scripts/build-deb.sh`. The installed launcher is `/usr/bin/smart-eq-preset-switcher`; the executable lives under `/usr/lib/smart-eq-preset-switcher/`. The launcher does not require a particular display protocol.

**Arch:** prefer the native package. The builder stages the Cargo release executable and desktop assets, then lets `makepkg` generate pacman metadata. Install the newly built package with `pacman -U`:

```bash
sudo pacman -U dist/arch/smart-eq-preset-switcher-*.pkg.tar.zst
```

**Debian/Ubuntu:** install the local package through APT to resolve dependencies:

```bash
sudo apt install ./dist/deb/*.deb
```

If several versions are present, replace the glob with the exact file you want to install.

**AppImage:** this output is optional. Put `appimagetool` on `PATH` before using `--appimage` or `--all`; bootstrap does not download it. A successful Cargo build alone does not supply the packaging tool.

## Windows

### Native NSIS installer

Use stable Rust for `x86_64-pc-windows-msvc`, Visual Studio Build Tools with the C++ desktop workload and Windows SDK, and NSIS (`makensis`) for packaging. The SDK resource compiler embeds `icons/icon.ico`. Run from an x64 Developer Command Prompt so the compiler, linker and SDK tools are on `PATH`.

```bat
scripts\bootstrap-windows.bat --no-install
```

To set up missing prerequisites and build the installer:

```bat
scripts\bootstrap-windows.bat
scripts\build-windows.bat
```

Reopen the Developer Command Prompt if newly installed tools are not yet on `PATH`. The builder packages the Cargo release executable using `scripts/installer.nsi` and writes `dist\nsis\*.exe`. Equalizer APO is configured separately from the app's **Settings → Audio backend** page.

### Cross-build NSIS from Linux

Prefer a native Windows build for release testing. The Linux cross-build requires `rustup` with the `x86_64-pc-windows-msvc` target, `cargo-xwin`, LLVM/Clang, LLD, the LLVM resource compiler and NSIS. The first cross-build may download Windows SDK and MSVC components. Allow for network access and review the applicable license terms.

```bash
scripts/bootstrap-linux.sh --cross-windows
scripts/build-linux.sh --windows
```

The direct builder is `scripts/build-windows-from-linux.sh`. The cross-compiled executable goes under `target/x86_64-pc-windows-msvc/release/`; the packaged installer goes to `dist/nsis/*.exe`, just as on Windows. Cross-compilation does not exercise Windows installation, UAC or audio devices.

## Checks and source layout

```bash
cargo test --locked
scripts/check-project.sh --strict-source
```

Use `scripts/check-project.sh --skip-cargo` for script and source checks without compiling the Rust code. This does not replace a Cargo check. For packaging, inspect the output for the selected target and try the installed `--tui list` and `--gui` modes on that platform.

Keep `Cargo.lock`, `build.rs`, `src/`, `ui/`, `icons/`, `resources/` and `scripts/` with the source. Do not commit `target/` or `dist/`. The Cargo package name is `smart_eq_preset_switcher`; use `SmartEQPresetSwitcher` for the product and data directory and `smart-eq-preset-switcher` for the Linux package and launcher.
