#!/usr/bin/env bash
# Shared local/CI entry point. Native integrations are opt-in, never silently skipped.
set -euo pipefail
cd "$(dirname "$0")/.."

ui=false
keyring=false
for arg in "$@"; do
    case "$arg" in
        --ui) ui=true ;;
        --keyring) keyring=true ;;
        -h|--help)
            echo 'Usage: scripts/test.sh [--ui] [--keyring]'
            echo '  --ui  Run the desktop smoke test in both Light and Dark.'
            exit 0 ;;
        *) echo "Unknown option: $arg (see --help)" >&2; exit 2 ;;
    esac
done

require() {
    for tool in "$@"; do
        command -v "$tool" >/dev/null || { echo "Missing test dependency: $tool" >&2; exit 1; }
    done
}
require cargo python3
if $ui; then require Xvfb xvfb-run xauth xdotool magick; fi
if $keyring; then require dbus-run-session gnome-keyring-daemon secret-tool; fi

cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked

target_dir=$(cargo metadata --locked --no-deps --format-version 1 |
    python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
cargo build --locked --bin rune-run
python3 scripts/check-runner.py "$target_dir/debug/rune-run"

if $ui; then
    cargo build --locked --bin desktop
    RUNE_TEST_BIN="$target_dir/debug/desktop" scripts/live-rest.sh light dark
fi
if $keyring; then scripts/check-keyring.sh; fi
