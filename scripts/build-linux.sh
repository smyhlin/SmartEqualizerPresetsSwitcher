#!/usr/bin/env bash
set -Eeuo pipefail
umask 022

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }
have() { command -v "$1" >/dev/null 2>&1; }

mode=auto
bootstrap=1
check=1
clean=0
install_tools=1
for arg in "$@"; do
  case "$arg" in
    --skip-bootstrap) bootstrap=0 ;;
    --no-install|--skip-system-install) install_tools=0 ;;
    --no-check|--skip-check) check=0 ;;
    --clean) clean=1 ;;
    --auto) mode=auto ;;
    --arch|--pacman|--pkgbuild|--pkg.tar.zst) mode=arch ;;
    --deb) mode=deb ;;
    --appimage) mode=appimage ;;
    --windows|--win|--windows-nsis|--cross-windows) mode=windows ;;
    --all|--deb-appimage|--appimage-deb) mode=all ;;
    -h|--help)
      cat <<'USAGE'
Usage: scripts/build-linux.sh [target] [options]
       scripts/build-arch-package.sh [options]
       scripts/build-deb.sh [options]

  --auto             Select the host package format (default).
  --arch             Build dist/arch/*.pkg.tar.zst using makepkg as a normal user.
  --deb              Build dist/deb/*.deb using dpkg-deb.
  --appimage         Build dist/appimage/*.AppImage using appimagetool on PATH.
  --all              Build both Debian and AppImage outputs from one release build.
  --windows          Cross-build dist/nsis/*.exe using cargo-xwin and NSIS.
  --skip-bootstrap   Use the existing toolchain without running bootstrap.
  --no-install       Verify tools without installing packages or toolchains.
  --skip-check       Skip project checks before building.
  --clean            Remove the selected package outputs first.
USAGE
      exit 0 ;;
    *) fail "Unknown argument: $arg" ;;
  esac
done

[[ $(uname -s) == Linux ]] || fail 'Run this script on Linux.'
case "$(uname -m)" in
  x86_64|amd64) ;;
  *) fail 'Only Linux x86_64 hosts are supported.' ;;
esac

if [[ $mode == auto ]]; then
  if [[ -f /etc/arch-release ]] || have pacman; then
    mode=arch
  elif [[ -f /etc/debian_version ]] || have apt-get; then
    mode=deb
  else
    mode=appimage
  fi
fi

args=()
if (( !install_tools )); then
  args+=(--no-install)
  # Keep proxy auto-install disabled for the release build as well as bootstrap.
  export RUSTUP_AUTO_INSTALL=0
fi
if (( !check )); then args+=(--skip-check); fi
if [[ $mode == windows ]]; then
  # The cross-builder owns bootstrap, target selection and installer generation.
  if (( !bootstrap )); then args+=(--skip-bootstrap); fi
  if (( clean )); then args+=(--clean); fi
  exec bash scripts/build-windows-from-linux.sh "${args[@]}"
fi

if [[ $mode == arch && $EUID == 0 ]]; then
  fail 'makepkg cannot run as root. Build as a normal user.'
fi
if [[ $mode == appimage || $mode == all ]]; then
  have appimagetool || fail 'Install appimagetool on PATH for AppImage packaging, or select --arch or --deb.'
fi

# A previously installed per-user toolchain may not be on a CI shell's PATH.
if ! have cargo; then export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"; fi
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT_DIR/target}"
if (( bootstrap )); then
  bash scripts/bootstrap-linux.sh "${args[@]}"
elif (( check )); then
  bash scripts/check-project.sh
fi

have cargo || fail 'cargo is required.'
outputs=("$mode")
if [[ $mode == all ]]; then outputs=(deb appimage); fi
for format in "${outputs[@]}"; do
  case "$format" in
    arch) have makepkg || fail 'Install base-devel for makepkg.' ;;
    deb) have dpkg-deb || fail 'Install dpkg for dpkg-deb.' ;;
  esac
  if (( clean )); then rm -rf -- "dist/$format"; fi
  mkdir -p "dist/$format"
done

PKG_NAME=smart-eq-preset-switcher
BIN_NAME=smart_eq_preset_switcher
# Keep the window/launcher identity stable, but don't reuse the old artwork's
# theme lookup key. These names also drive the Linux tray and login entry.
APP_ID=com.myhli.smarteqpresetswitcher
ICON_NAME=$APP_ID.studio
PKG_VERSION="$(awk -F '"' '/^\[/ { pkg = ($0 ~ /^\[package\]/) } pkg && /^version[[:space:]]*=/ { print $2; exit }' Cargo.toml)"
[[ $PKG_VERSION =~ ^[0-9]+\.[0-9]+\.[0-9]+([+-][0-9A-Za-z.+-]+)?$ ]] || fail 'Invalid package version in Cargo.toml.'

cargo build --release --locked --bin "$BIN_NAME"
BIN="$CARGO_TARGET_DIR/release/$BIN_NAME"
[[ -x $BIN ]] || fail "Release binary not found: $BIN"

# Keep a single install tree for every format. Never clean a shared Cargo cache.
WORK_DIR="$(mktemp -d "$ROOT_DIR/dist/.package.XXXXXXXX")"
trap 'rm -rf -- "$WORK_DIR"' EXIT
APP_DIR="$WORK_DIR/AppDir"
SHARE="$APP_DIR/usr/share"
DESKTOP="$SHARE/applications/$APP_ID.desktop"
ICON_PNG="$SHARE/icons/hicolor/512x512/apps/$ICON_NAME.png"
ICON_SVG="$SHARE/icons/hicolor/scalable/apps/$ICON_NAME.svg"
LAUNCHER="$APP_DIR/usr/bin/$PKG_NAME"
install -Dm755 "$BIN" "$APP_DIR/usr/lib/$PKG_NAME/$BIN_NAME"
install -Dm644 LICENSE "$SHARE/licenses/$PKG_NAME/LICENSE"
install -Dm644 icons/icon.png "$ICON_PNG"
install -Dm644 icons/icon.svg "$ICON_SVG"
mkdir -p "$APP_DIR/usr/bin" "$SHARE/applications"
cat > "$LAUNCHER" <<EOF
#!/bin/sh
exec /usr/lib/$PKG_NAME/$BIN_NAME "\$@"
EOF
chmod 755 "$LAUNCHER"
cat > "$DESKTOP" <<EOF
[Desktop Entry]
Type=Application
Name=SmartEQPresetSwitcher
Comment=Manage equalizer presets and export PipeWire filters
Exec=$PKG_NAME --gui
Icon=$ICON_NAME
StartupWMClass=$APP_ID
Terminal=false
Categories=AudioVideo;Audio;
StartupNotify=true
EOF

for format in "${outputs[@]}"; do
  OUT_DIR="$ROOT_DIR/dist/$format"
  case "$format" in
    arch) source scripts/build-arch-package.sh ;;
    deb) source scripts/build-deb.sh ;;
    appimage)
      # AppImage has no fixed installation prefix. Use relative entry points.
      ln -sf "../lib/$PKG_NAME/$BIN_NAME" "$LAUNCHER"
      ln -s "usr/bin/$PKG_NAME" "$APP_DIR/AppRun"
      ln -s "${DESKTOP#"$APP_DIR/"}" "$APP_DIR/$APP_ID.desktop"
      ln -s "${ICON_PNG#"$APP_DIR/"}" "$APP_DIR/$ICON_NAME.png"
      ln -s "${ICON_SVG#"$APP_DIR/"}" "$APP_DIR/$ICON_NAME.svg"
      artifact="$OUT_DIR/SmartEQPresetSwitcher-$PKG_VERSION-x86_64.AppImage"
      ARCH=x86_64 VERSION="$PKG_VERSION" appimagetool "$APP_DIR" "$artifact"
      ;;
  esac
  [[ -s $artifact ]] || fail "Package not produced: $artifact"
  printf 'Built %s\n' "$artifact"
done
