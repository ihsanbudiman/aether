#!/usr/bin/env bash
# User-local uninstall for Aether API Client (Linux x86_64).
#
# Removes only the files install.sh copied into the user's home
# directory. Application data is RETAINED by default so an upgrade or
# reinstall keeps saved work. Pass --purge-data to remove active
# databases, examples and preferences. Never uses sudo.
#
# Usage:
#   ./uninstall.sh [--purge-data]
set -euo pipefail

APP_BIN="rune-api-client"
CLI_BIN="rune-run"
DESKTOP_FILE="$APP_BIN.desktop"
ICON_FILE="$APP_BIN.svg"

die() { printf 'uninstall.sh: %s\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
Usage: uninstall.sh [--purge-data]

Removes the user-local installation of Aether API Client:
  <bin dir>/rune-api-client, <bin dir>/rune-run (when installed),
  the desktop entry and the icon.

Destination directories match install.sh: $XDG_BIN_HOME or
~/.local/bin, $XDG_DATA_HOME or ~/.local/share, honouring
RUNE_API_CLIENT_PREFIX when set.

Options:
  --purge-data   Also delete active databases, saved examples and
                 preferences from $RUNE_API_DATA_DIR, $XDG_DATA_HOME/rune-api
                 or ~/.local/share/rune-api. Pre-upgrade database backups
                 remain on disk and can contain saved requests.
  --keep-data    Keep application data (the default).
  -h, --help     Show this help.

Note: --purge-data removes local files only. Secrets stored in the
OS Secret Service keyring (label "Aether API Client") are not enumerated
or deleted by this script; remove them with your keyring tool if needed.
EOF
}

PURGE_DATA=0
for arg in "$@"; do
    case "$arg" in
        --purge-data|--remove-data|--with-data) PURGE_DATA=1 ;;
        --keep-data|--retain-data) PURGE_DATA=0 ;;
        -h|--help) usage; exit 0 ;;
        *) die "unknown argument: $arg (try --help)" ;;
    esac
done

# --- installed-file locations (must mirror install.sh) --------------------
if [ -n "${RUNE_API_CLIENT_PREFIX:-}" ]; then
    BIN_DIR="$RUNE_API_CLIENT_PREFIX/bin"
    DATA_HOME="$RUNE_API_CLIENT_PREFIX/share"
else
    BIN_DIR="${XDG_BIN_HOME:-}"
    case "$BIN_DIR" in
        /*) ;;
        *) BIN_DIR="" ;;
    esac
    if [ -z "$BIN_DIR" ]; then
        [ -n "${HOME:-}" ] || die "HOME is not set; set RUNE_API_CLIENT_PREFIX or HOME."
        BIN_DIR="$HOME/.local/bin"
    fi
    DATA_HOME="${XDG_DATA_HOME:-}"
    case "$DATA_HOME" in
        /*) ;;
        *) DATA_HOME="" ;;
    esac
    if [ -z "$DATA_HOME" ]; then
        [ -n "${HOME:-}" ] || die "HOME is not set; set RUNE_API_CLIENT_PREFIX or HOME."
        DATA_HOME="$HOME/.local/share"
    fi
fi

remove_file() {
    local path="$1"
    if [ -e "$path" ] || [ -L "$path" ]; then
        rm -f -- "$path"
        printf 'removed: %s\n' "$path"
    else
        printf 'not present (skipped): %s\n' "$path"
    fi
}

ROOT="$BIN_DIR/.aether-client"
if [ -d "$ROOT" ] && [ ! -L "$ROOT" ]; then
    exec 9<"$ROOT"
    flock -n 9 || die "an update is already in progress"
    remove_file "$ROOT/current"
    remove_file "$ROOT/automatic"
    for build in "$ROOT"/build.????????; do
        [ -d "$build" ] && [ ! -L "$build" ] || continue
        remove_file "$build/$APP_BIN"
        remove_file "$build/$CLI_BIN"
        rmdir -- "$build" 2>/dev/null || true
    done
    rmdir -- "$ROOT" 2>/dev/null || true
fi
remove_file "$BIN_DIR/$APP_BIN"
remove_file "$BIN_DIR/$CLI_BIN"
remove_file "$DATA_HOME/applications/$DESKTOP_FILE"
remove_file "$DATA_HOME/icons/hicolor/scalable/apps/$ICON_FILE"

# Best-effort launcher/icon cache refresh (user caches only).
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$DATA_HOME/applications" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$DATA_HOME/icons/hicolor" >/dev/null 2>&1 || true
fi

# --- application data ------------------------------------------------------
# Mirror storage's data_dir(): RUNE_API_DATA_DIR, else
# $XDG_DATA_HOME/rune-api, else ~/.local/share/rune-api.
APP_DATA_DIR="${RUNE_API_DATA_DIR:-}"
if [ -z "$APP_DATA_DIR" ]; then
    APP_DATA_HOME="${XDG_DATA_HOME:-}"
    case "$APP_DATA_HOME" in
        /*) ;;
        *) APP_DATA_HOME="" ;;
    esac
    if [ -z "$APP_DATA_HOME" ]; then
        [ -n "${HOME:-}" ] || die "HOME is not set; cannot locate application data directory."
        APP_DATA_HOME="$HOME/.local/share"
    fi
    APP_DATA_DIR="$APP_DATA_HOME/rune-api"
fi

if [ "$PURGE_DATA" -eq 1 ]; then
    # Refuse anything that cannot unambiguously be this app's data dir.
    if [ -z "$APP_DATA_DIR" ] || [ "$APP_DATA_DIR" = "/" ] || { [ -n "${HOME:-}" ] && [ "$APP_DATA_DIR" = "$HOME" ]; }; then
        die "refusing to purge unsafe data directory: '${APP_DATA_DIR:-<empty>}'"
    fi
    if [ -z "${RUNE_API_DATA_DIR:-}" ]; then
        case "$(basename -- "$APP_DATA_DIR")" in
            rune-api) ;;
            *) die "refusing to purge unexpected data directory: $APP_DATA_DIR" ;;
        esac
    fi
    if [ -e "$APP_DATA_DIR" ]; then
        # The override may point to a shared directory. Never delete unrelated files.
        [ ! -L "$APP_DATA_DIR" ] || die "refusing to purge through a symlink"
        # Match the application's registry → workspace lock order. The list
        # must not change between enumerating workspaces and clearing them.
        [ ! -L "$APP_DATA_DIR/workspaces.lock" ] || die "refusing to follow a registry lock symlink"
        exec {registry_fd}>>"$APP_DATA_DIR/workspaces.lock"
        flock -n "$registry_fd" || die "close Aether API Client before purging data"
        # The default workspace lives in the data directory itself; others in
        # workspaces/<id>/. Lock every one before deleting any of them.
        workspace_dirs=("$APP_DATA_DIR")
        if [ -d "$APP_DATA_DIR/workspaces" ] && [ ! -L "$APP_DATA_DIR/workspaces" ]; then
            for dir in "$APP_DATA_DIR"/workspaces/*; do
                if [ -d "$dir" ] && [ ! -L "$dir" ]; then
                    workspace_dirs+=("$dir")
                fi
            done
        fi
        for dir in "${workspace_dirs[@]}"; do
            [ ! -L "$dir/workspace.lock" ] || die "refusing to follow a workspace lock symlink"
            if [ -f "$dir/workspace.lock" ]; then
                # Each lock stays held on its own descriptor until exit.
                exec {lock_fd}>>"$dir/workspace.lock"
                flock -n "$lock_fd" || die "close Aether API Client before purging data"
            fi
        done
        for dir in "${workspace_dirs[@]}"; do
            if [ -d "$dir/examples" ] && [ ! -L "$dir/examples" ]; then
                for example in "$dir"/examples/*.rune-example; do
                    [ -f "$example" ] && [ ! -L "$example" ] || continue
                    rm -f -- "$example"
                done
                rmdir -- "$dir/examples" 2>/dev/null || true
            fi
            for file in workspace.sqlite3 workspace.sqlite3-journal workspace.sqlite3-wal workspace.sqlite3-shm workspace.lock; do
                rm -f -- "$dir/$file"
            done
            if [ "$dir" != "$APP_DATA_DIR" ]; then
                rmdir -- "$dir" 2>/dev/null || true
            fi
        done
        rm -f -- "$APP_DATA_DIR/workspaces.json" "$APP_DATA_DIR/appearance.json"
        rmdir -- "$APP_DATA_DIR/workspaces" 2>/dev/null || true
        rm -f -- "$APP_DATA_DIR/workspaces.lock"
        rmdir -- "$APP_DATA_DIR" 2>/dev/null || true
        printf 'removed active application data from %s (pre-upgrade backups are retained)\n' "$APP_DATA_DIR"
    else
        printf 'no application data to purge at: %s\n' "$APP_DATA_DIR"
    fi
else
    printf 'kept application data: %s\n' "$APP_DATA_DIR"
    printf 'to remove active data and keep pre-upgrade backups, run uninstall.sh --purge-data\n'
fi
