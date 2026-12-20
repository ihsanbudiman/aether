#!/usr/bin/env bash
set -euo pipefail
version=${1:?expected release version}
package="rune-api-client-$version-linux-x86_64"
archive="Aether-$version-linux-x86_64.tar.xz"
dist=${2:-target/dist}
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
(cd "$dist" && sha256sum -c "$archive.sha256")
tar -xJf "$dist/$archive" -C "$tmp"
(
    cd "$tmp/$package"
    sha256sum --quiet -c SHA256SUMS
    grep -q '^Packages listed:' THIRD_PARTY_LICENSES.txt
    for crate in shared sync-client; do
        grep -Eq "^- $crate [^ ]+ \[workspace\]$" THIRD_PARTY_LICENSES.txt
    done
    export RUNE_API_CLIENT_PREFIX="$tmp/clean prefix"
    export RUNE_API_DATA_DIR="$tmp/disposable data"
    bin="$RUNE_API_CLIENT_PREFIX/bin"
    ./install.sh
    test -f "$bin/.aether-client/automatic"
    unlink "$bin/.aether-client/automatic"
    ./install.sh
    test ! -e "$bin/.aether-client/automatic"
    ./install.sh --auto-update
    test -f "$bin/.aether-client/automatic"
    cmp rune-api-client "$bin/rune-api-client"
    cmp rune-run "$bin/rune-run"
    test "$("$bin/rune-run" --version)" = "rune-run $version"
    secondary="$RUNE_API_DATA_DIR/workspaces/other"
    mkdir -p "$secondary/examples" "$RUNE_API_DATA_DIR/examples"
    touch "$RUNE_API_DATA_DIR"/{appearance.json,workspaces.json,workspace.sqlite3,workspaces.lock}
    backup="$RUNE_API_DATA_DIR/workspace-v2-00000000-0000-4000-8000-000000000000.sqlite3"
    touch "$backup"
    touch "$secondary"/{workspace.sqlite3,workspace.lock}
    touch "$RUNE_API_DATA_DIR/examples"/{one.rune-example,unrelated.txt}
    touch "$secondary/examples/two.rune-example"
    ./uninstall.sh
    test ! -L "$bin/rune-run"
    test ! -L "$bin/rune-api-client"
    test ! -e "$bin/.aether-client"
    test -f "$RUNE_API_DATA_DIR/appearance.json"
    test -f "$secondary/examples/two.rune-example"
    # Neither kind of contention may partially purge a workspace.
    for lock in "$RUNE_API_DATA_DIR/workspaces.lock" "$secondary/workspace.lock"; do
        if flock "$lock" ./uninstall.sh --purge-data; then
            echo "Purge incorrectly proceeded with an active lock" >&2
            exit 1
        fi
        test -f "$RUNE_API_DATA_DIR/workspace.sqlite3"
        test -f "$secondary/workspace.sqlite3"
        test -f "$RUNE_API_DATA_DIR/examples/one.rune-example"
    done
    ./uninstall.sh --purge-data
    test ! -e "$RUNE_API_DATA_DIR/appearance.json"
    test ! -e "$RUNE_API_DATA_DIR/workspaces.json"
    test ! -e "$RUNE_API_DATA_DIR/workspaces.lock"
    test ! -e "$RUNE_API_DATA_DIR/workspace.sqlite3"
    test -f "$backup"
    test ! -e "$RUNE_API_DATA_DIR/examples/one.rune-example"
    test ! -e "$secondary"
    test -f "$RUNE_API_DATA_DIR/examples/unrelated.txt"
)
python3 scripts/check-runner.py "$tmp/$package/rune-run"
