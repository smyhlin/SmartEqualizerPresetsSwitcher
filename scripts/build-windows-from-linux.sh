#!/usr/bin/env bash
set -Eeuo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET=x86_64-pc-windows-msvc
RUN_BOOTSTRAP=1
RUN_CHECK=1
CLEAN=0
BOOTSTRAP_ARGS=(--cross-windows --skip-check)

for arg in "$@"; do
  case "$arg" in
    --skip-bootstrap) RUN_BOOTSTRAP=0 ;;
    --no-check|--skip-check) RUN_CHECK=0 ;;
    --clean) CLEAN=1 ;;
    --no-install|--skip-system-install) BOOTSTRAP_ARGS+=(--no-install) ;;
    --nsis|--target="$TARGET") ;;
    --target=*) echo "Only --target=$TARGET is supported." >&2; exit 2 ;;
    -h|--help)
      cat <<USAGE
Cross-build SmartEQPresetSwitcher for Windows x64 into dist/nsis.

Usage: scripts/build-windows-from-linux.sh [options]
  --clean              Clean Windows release artifacts and previous installers.
  --skip-bootstrap     Use the existing cross-build environment.
  --no-install         Verify prerequisites without installing tools or Rust targets.
  --skip-check         Skip cargo xwin check before the release build.
  --nsis               Build the NSIS installer (default).
  --target=$TARGET
USAGE
      exit 0
      ;;
    *) echo "Unknown argument: $arg" >&2; exit 2 ;;
  esac
done

if [[ $(uname -s) != Linux || $(uname -m) != @(x86_64|amd64) ]]; then
  echo 'Windows cross-builds require an x86_64 Linux host.' >&2
  exit 1
fi
cd "$ROOT_DIR"
if (( RUN_BOOTSTRAP )); then
  bash scripts/bootstrap-linux.sh "${BOOTSTRAP_ARGS[@]}"
fi

# Bootstrap may have installed rustup alongside a system Rust toolchain.
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
for tool in cargo rustc cargo-xwin llvm-rc lld-link clang makensis; do
  if ! command -v "$tool" >/dev/null; then
    echo "Missing $tool. Run scripts/bootstrap-linux.sh --cross-windows." >&2
    exit 1
  fi
done

if (( CLEAN )); then
  cargo clean --release --target "$TARGET" --target-dir target
  rm -f dist/nsis/SmartEQPresetSwitcher-*-x64-setup.exe
fi
if (( RUN_CHECK )); then
  cargo xwin check --locked --target "$TARGET" --target-dir target
fi
cargo xwin build --locked --release --target "$TARGET" --target-dir target --bin smart_eq_preset_switcher
mkdir -p dist/nsis
makensis -NOCD scripts/installer.nsi
