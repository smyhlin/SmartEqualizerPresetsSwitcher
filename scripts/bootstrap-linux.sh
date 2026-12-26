#!/usr/bin/env bash
set -Eeuo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

install_tools=1
check=1
rust_provider=auto
cross=0
for arg in "$@"; do
  case "$arg" in
    --no-install|--skip-system-install) install_tools=0 ;;
    --skip-check|--no-check) check=0 ;;
    --rustup) rust_provider=rustup ;;
    --rust) rust_provider=rust ;;
    --cross-windows|--xwin) cross=1 ;;
    -h|--help)
      cat <<'USAGE'
Usage: scripts/bootstrap-linux.sh [options]

Prepare a Linux x86_64 host for native Rust/Slint builds on Arch or Debian/Ubuntu.
  --no-install      Verify tools without installing packages, toolchains or targets.
  --skip-check      Skip scripts/check-project.sh and its locked Cargo check.
  --rust            Use distribution Rust packages.
  --rustup          Use rustup and a stable toolchain.
  --cross-windows   Also prepare LLVM, NSIS, cargo-xwin and the x64 MSVC target.

By default, keep an existing Rust installation. Arch's rust and rustup packages
conflict. Cross-compilation requires rustup even with a system Rust installation.
Optional AppImage builds require appimagetool separately on PATH.
USAGE
      exit 0 ;;
    *) echo "Unknown argument: $arg" >&2; exit 2 ;;
  esac
done

have() { command -v "$1" >/dev/null 2>&1; }
fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }
[[ $(uname -s) == Linux ]] || fail 'Run this script on Linux.'
case "$(uname -m)" in
  x86_64|amd64) ;;
  *) fail 'Only Linux x86_64 hosts are supported.' ;;
esac

cargo_bin="${CARGO_HOME:-$HOME/.cargo}/bin"
if (( cross )) || [[ $rust_provider == rustup ]] || ! have cargo; then
  export PATH="$cargo_bin:$PATH"
fi

# Use the same output directory whether run directly or by the package driver.
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"

if (( install_tools )); then
  elevate=()
  if (( EUID != 0 )); then
    have sudo || fail 'Install dependencies manually and use --no-install, or install sudo.'
    elevate=(sudo)
  fi
  if have pacman; then
    packages=(base-devel git curl ca-certificates pkgconf fontconfig libx11 libxcursor libxi
              libxrandr libxkbcommon libxkbcommon-x11 wayland zstd)
    case "$rust_provider" in
      auto)
        if ! have rustup && { ! have rustc || ! have cargo; }; then
          if pacman -Q rust >/dev/null 2>&1; then
            fail 'Arch rust is installed but not on PATH. Fix PATH rather than installing a conflicting rustup package.'
          fi
          packages+=(rustup)
        fi ;;
      rustup)
        if pacman -Q rust >/dev/null 2>&1; then fail 'Arch rust conflicts with rustup. Use --rust or keep automatic selection.'; fi
        packages+=(rustup) ;;
      rust)
        if pacman -Q rustup >/dev/null 2>&1; then fail 'Arch rustup conflicts with rust. Use --rustup or keep automatic selection.'; fi
        packages+=(rust) ;;
    esac
    if (( cross )); then packages+=(llvm clang lld); fi
    "${elevate[@]}" pacman -S --needed --noconfirm "${packages[@]}"
    if (( cross )) && ! have makensis; then
      if have yay; then
        yay -S --needed --noconfirm nsis
      elif have paru; then
        paru -S --needed --noconfirm nsis
      else
        fail 'Install nsis (makensis) from the AUR before cross-building.'
      fi
    fi
  elif have apt-get; then
    packages=(build-essential git curl ca-certificates pkg-config dpkg libfontconfig1-dev
              libx11-dev libxcursor-dev libxi-dev libxrandr-dev libxkbcommon-dev
              libxkbcommon-x11-dev libwayland-dev)
    if [[ $rust_provider == rust ]]; then packages+=(rustc cargo); fi
    if (( cross )); then packages+=(llvm clang lld nsis); fi
    "${elevate[@]}" apt-get update
    "${elevate[@]}" env DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends "${packages[@]}"
  else
    fail 'Unsupported package manager. Install dependencies manually and use --no-install.'
  fi

  # Debian stable can ship a compiler too old for Slint. Only install a local
  # rustup when no compiler exists or a rustup-managed toolchain was requested.
  if ! have rustup && { (( cross )) || [[ $rust_provider == rustup ]] || ! have cargo || ! have rustc; }; then
    curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs \
      | sh -s -- -y --profile minimal --default-toolchain stable --no-modify-path
    export PATH="$cargo_bin:$PATH"
  fi
  if have rustup && { (( cross )) || [[ $rust_provider == rustup ]] || ! rustc --version >/dev/null 2>&1; }; then
    if ! rustup which rustc >/dev/null 2>&1; then rustup default stable; fi
  fi
  if (( cross )); then
    rustup target add x86_64-pc-windows-msvc
    if ! have cargo-xwin; then cargo install --locked cargo-xwin; fi
  fi
else
  # In particular, do not let a rustup proxy auto-install a missing toolchain.
  export RUSTUP_AUTO_INSTALL=0
fi

tools=(cc c++ pkg-config rustc cargo)
if (( cross )) || [[ $rust_provider == rustup ]]; then tools+=(rustup); fi
if (( cross )); then tools+=(cargo-xwin clang llvm-rc lld-link makensis); fi
missing=()
for tool in "${tools[@]}"; do
  have "$tool" || missing+=("$tool")
done
if (( ${#missing[@]} )); then fail "Missing required tools: ${missing[*]}"; fi
rustc --version
cargo --version
if (( cross )); then
  rustup target list --installed | grep -Fxq x86_64-pc-windows-msvc \
    || fail 'Missing Windows target. Run rustup target add x86_64-pc-windows-msvc.'
fi
if (( check )); then bash scripts/check-project.sh; fi
printf 'Linux bootstrap complete.\n'
