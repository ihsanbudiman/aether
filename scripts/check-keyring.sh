#!/usr/bin/env bash
# Exercise only synthetic credentials on a new private session bus and keyring.
set -euo pipefail
cd "$(dirname "$0")/.."
test_bin=$(cargo test --locked -p desktop --bin desktop --no-run --message-format=json |
    python3 -c 'import json,sys
artifacts = list(map(json.loads,sys.stdin))
print(next(item["executable"] for item in artifacts if item.get("executable") and item["target"]["name"]=="desktop"))')
folder=$(mktemp -d)
trap 'rm -rf -- "$folder"' EXIT
mkdir -m 700 "$folder/runtime" "$folder/data" "$folder/config"
env -i PATH=/usr/bin:/bin HOME="$folder" XDG_RUNTIME_DIR="$folder/runtime" \
    XDG_DATA_HOME="$folder/data" XDG_CONFIG_HOME="$folder/config" RUNE_API_DATA_DIR="$folder/workspace" \
    RUNE_ISOLATED_TEST_KEYRING=1 dbus-run-session -- bash -ec '
    printf "%s" "temporary-fixture" | gnome-keyring-daemon --unlock --components=secrets >/dev/null
    gnome-keyring-daemon --start --components=secrets >/dev/null
    "$1" --ignored --exact oauth::tests::private_keyring_round_trip
    RUNE_API_DATA_DIR="$HOME/deletion" "$1" --ignored --exact \
        state::workspaces::tests::private_keyring_deletion_preserves_the_same_id_in_another_workspace
' bash "$test_bin"
