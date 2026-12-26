#!/usr/bin/env bash
set -Eeuo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

run_cargo=1
strict_source=0
fail_local=0
for arg in "$@"; do
  case "$arg" in
    --skip-cargo) run_cargo=0 ;;
    --strict-source|--archive|--packaging) strict_source=1 ;;
    --fail-local-generated|--clean-worktree) fail_local=1 ;;
    -h|--help)
      cat <<'USAGE'
Usage: scripts/check-project.sh [--skip-cargo] [--strict-source] [--fail-local-generated]

  --skip-cargo            Check the source tree without a Rust toolchain.
  --strict-source         Report local build outputs in addition to checking
                          that generated directories are not tracked by Git.
  --fail-local-generated  Reject local build outputs in a clean source archive.
USAGE
      exit 0 ;;
    *) echo "Unknown argument: $arg" >&2; exit 2 ;;
  esac
done

fail() { printf 'Error: %s\n' "$*" >&2; exit 1; }

for file in Cargo.toml Cargo.lock build.rs \
    src/{main,lib,desktop,library,discover,settings,response,state,commands,autoeq,linux_eq,autorun,tui,logging}.rs \
    ui/{app,studio,library,discover,settings,response}.slint \
    icons/icon.svg icons/icon.png icons/icon.ico LICENSE resources/scripts/install-apo.ps1 \
    scripts/{bootstrap-linux,build-linux,build-arch-package,build-deb,build-windows-from-linux}.sh \
    scripts/{bootstrap-windows,build-windows}.bat scripts/installer.nsi; do
  [[ -s $file ]] || fail "Missing or empty source file: $file"
done

for script in scripts/*.sh; do
  bash -n "$script"
done

generated=(target dist)
if [[ -e .git ]]; then
  command -v git >/dev/null || fail 'Git is required to inspect this checkout.'
  tracked="$(git ls-files -- "${generated[@]}")"
  if [[ -n $tracked ]]; then
    printf '%s\n' "$tracked" >&2
    fail 'Generated files are tracked by Git.'
  fi
fi
if (( strict_source || fail_local )); then
  for path in "${generated[@]}"; do
    if [[ -e $path ]]; then
      if (( fail_local )); then fail "Generated path in source archive: $path"; fi
      printf 'Ignoring local build output: %s/\n' "$path"
    fi
  done
fi

# Restrict scans to maintained source, never dependencies or generated output.
reject_matches() {
  local message=$1
  shift
  if grep -rIn --exclude=check-project.sh "$@" src ui scripts resources build.rs Cargo.toml; then
    fail "$message"
  elif [[ $? != 1 ]]; then
    fail 'Could not inspect project sources.'
  fi
}
reject_matches 'Unfinished source markers found.' -E 'TODO|FIXME|todo!\(|unimplemented!\('
# The repository URL still uses SmartEqualizerPresetsSwitcher. Only the old
# product and configuration names are reserved for migration code.
reject_matches 'Legacy name outside migration code.' --exclude=state.rs --exclude=autorun.rs \
  -Ei 'SmartEqualizerAPO|smart_equalizer_apo|smart-equalizer-apo|Smart Equalizer APO'

if (( run_cargo )); then
  command -v cargo >/dev/null || fail 'Cargo is required unless --skip-cargo is set.'
  CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}" cargo check --locked
fi
printf 'Project checks complete.\n'
