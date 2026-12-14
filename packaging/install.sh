#!/usr/bin/env bash
# User-local install for Aether API Client (Linux x86_64).
#
# Writes only under the installing user's home directory (or under
# $RUNE_API_CLIENT_PREFIX when set). Never uses sudo, never touches
# system directories, and is safe to re-run to upgrade in place.
#
# Usage:
#   ./install.sh [--auto-update] [PATH-TO-BINARY]
#
# With no argument the binary is looked for next to this script
# (rune-api-client, as shipped in the archive) and then in
# bin/rune-api-client and ../target/release/desktop (source tree).
# The rune-run CLI is installed alongside it when present: looked for
# next to the chosen desktop binary first (in the archive that is
# ./rune-run; in a source tree target/release/rune-run, sibling to
# target/release/desktop), then next to this script / bin/. Set
# RUNE_RUN_BIN=/path/to/rune-run to choose it explicitly (then it must
# exist), or RUNE_RUN_BIN=none to skip it. Desktop-only archives (no
# CLI shipped) still install fine, as before.
# The desktop entry and icon are taken from share/... in the archive,
# or from the files next to this script in a source tree's packaging/.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_BIN="rune-api-client"
CLI_BIN="rune-run"
DESKTOP_FILE="$APP_BIN.desktop"
ICON_FILE="$APP_BIN.svg"

die() { printf 'install.sh: %s\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
Usage: install.sh [--auto-update] [PATH-TO-BINARY]

User-local install of Aether API Client. Copies:
  binary      -> <bin dir>/rune-api-client
  CLI         -> <bin dir>/rune-run (when shipped/found; see below)
  desktop     -> <data dir>/applications/rune-api-client.desktop
  icon        -> <data dir>/icons/hicolor/scalable/apps/rune-api-client.svg

The rune-run CLI is looked for next to the desktop binary (archive:
./rune-run; source tree: target/release/rune-run) and next to this
script. RUNE_RUN_BIN=/path/to/rune-run selects it explicitly (and
must exist); RUNE_RUN_BIN=none skips it. Without a CLI the desktop
app still installs on its own.

<bin dir>  is $XDG_BIN_HOME, or ~/.local/bin
<data dir> is $XDG_DATA_HOME, or ~/.local/share
Setting RUNE_API_CLIENT_PREFIX overrides both (<prefix>/bin, <prefix>/share).
--auto-update re-enables signed GitHub updates (on by default) for the full
release package. You can also enable or disable them later in Settings.
Re-running install.sh upgrades in place; application data is untouched.
EOF
}

# --- argument -------------------------------------------------------------
AUTO_UPDATE=0
if [ "${1:-}" = --auto-update ]; then
    AUTO_UPDATE=1
    shift
fi
BIN_SRC_ARG=""
case "${1:-}" in
    -h|--help) usage; exit 0 ;;
    "") BIN_SRC_ARG="" ;;
    -*) die "unknown option: $1 (try --help)" ;;
    *)
        BIN_SRC_ARG="$1"
        [ "$#" -le 1 ] || die "unexpected extra argument: $2"
        ;;
esac

# --- destination directories ----------------------------------------------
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
APP_DIR="$DATA_HOME/applications"
ICON_DIR="$DATA_HOME/icons/hicolor/scalable/apps"

# --- source files ---------------------------------------------------------
first_existing() {
    local candidate
    for candidate in "$@"; do
        if [ -f "$candidate" ]; then
            printf '%s\n' "$candidate"
            return 0
        fi
    done
    return 1
}

BIN_SRC=""
if [ -n "$BIN_SRC_ARG" ]; then
    BIN_SRC="$BIN_SRC_ARG"
    [ -f "$BIN_SRC" ] || die "binary not found: $BIN_SRC"
else
    BIN_SRC="$(first_existing \
        "$SCRIPT_DIR/$APP_BIN" \
        "$SCRIPT_DIR/bin/$APP_BIN" \
        "$SCRIPT_DIR/../target/release/desktop" || true)"
    [ -n "$BIN_SRC" ] || die "no binary found next to install.sh; pass its path as \$1, e.g. ./install.sh /path/to/$APP_BIN"
fi

DESKTOP_SRC="$(first_existing \
    "$SCRIPT_DIR/share/applications/$DESKTOP_FILE" \
    "$SCRIPT_DIR/$DESKTOP_FILE" \
    "$SCRIPT_DIR/../packaging/$DESKTOP_FILE" || true)"
ICON_SRC="$(first_existing \
    "$SCRIPT_DIR/share/icons/hicolor/scalable/apps/$ICON_FILE" \
    "$SCRIPT_DIR/$ICON_FILE" \
    "$SCRIPT_DIR/../packaging/$ICON_FILE" || true)"

# rune-run CLI: explicit RUNE_RUN_BIN, else sibling of the desktop
# binary, else next to this script. Absence is not an error (see the
# header): desktop-only archives and dummy stand-in installs keep
# working as before.
CLI_SRC=""
if [ -n "${RUNE_RUN_BIN:-}" ] && [ "$RUNE_RUN_BIN" != "none" ]; then
    CLI_SRC="$RUNE_RUN_BIN"
    [ -f "$CLI_SRC" ] || die "rune-run CLI not found: $CLI_SRC (from RUNE_RUN_BIN)"
elif [ -n "${RUNE_RUN_BIN:-}" ]; then
    : # RUNE_RUN_BIN=none: deliberately skip the CLI.
else
    CLI_SRC="$(first_existing \
        "$(dirname -- "$BIN_SRC")/$CLI_BIN" \
        "$SCRIPT_DIR/$CLI_BIN" \
        "$SCRIPT_DIR/bin/$CLI_BIN" || true)"
fi

# A text/script dummy is fine for a dry test of this script, but a real
# x86_64 build is an ELF executable; warn rather than fail so packaging
# tests with a stand-in binary still exercise the install paths.
magic="$(dd if="$BIN_SRC" bs=4 count=1 2>/dev/null | od -An -v -tx1 | tr -d ' \n')"
if [ "$magic" != "7f454c46" ]; then
    printf 'install.sh: warning: %s is not an ELF binary (magic: %s); installing it anyway.\n' "$BIN_SRC" "${magic:-<empty>}" >&2
fi
if [ -n "$CLI_SRC" ]; then
    magic="$(dd if="$CLI_SRC" bs=4 count=1 2>/dev/null | od -An -v -tx1 | tr -d ' \n')"
    if [ "$magic" != "7f454c46" ]; then
        printf 'install.sh: warning: %s is not an ELF binary (magic: %s); installing it anyway.\n' "$CLI_SRC" "${magic:-<empty>}" >&2
    fi
fi

# --- install ---------------------------------------------------------------
mkdir -p -- "$BIN_DIR" "$APP_DIR" "$ICON_DIR"

# Only complete, packaged installations participate in background updates.
# Both entry points follow one link so activation changes them as a pair.
ROOT="$BIN_DIR/.aether-client"
if [ -z "$BIN_SRC_ARG" ] && [ -z "${RUNE_RUN_BIN:-}" ] && [ -n "$CLI_SRC" ] && [ -f "$SCRIPT_DIR/SHA256SUMS" ]; then
    mkdir -p -m 0700 -- "$ROOT"
    exec 9<"$ROOT"
    flock -n 9 || die "an update is already in progress"
    build=$(mktemp -d "$ROOT/build.XXXXXXXX")
    install -m 0755 -- "$BIN_SRC" "$build/$APP_BIN"
    install -m 0755 -- "$CLI_SRC" "$build/$CLI_BIN"
    previous=$(readlink "$ROOT/current" || true)
    ln -s -- "${build##*/}" "$build.link"
    mv -Tf -- "$build.link" "$ROOT/current"
    for name in "$APP_BIN" "$CLI_BIN"; do
        ln -sfnT -- ".aether-client/current/$name" "$BIN_DIR/$name"
        printf 'installed: %s\n' "$BIN_DIR/$name"
    done
    if [[ $previous =~ ^build\.[a-zA-Z0-9]{8}$ ]] && [ ! -L "$ROOT/$previous" ]; then
        rm -f -- "$ROOT/$previous/$APP_BIN" "$ROOT/$previous/$CLI_BIN"
        rmdir -- "$ROOT/$previous" 2>/dev/null || true
    fi
    if [ "$AUTO_UPDATE" = 1 ] || [ -z "$previous" ]; then touch "$ROOT/automatic"; fi
    printf 'Manage automatic GitHub updates in Settings.\n'
else
    [ "$AUTO_UPDATE" = 0 ] || die "--auto-update requires a complete release archive"
    install -m 0755 -- "$BIN_SRC" "$BIN_DIR/$APP_BIN"
    printf 'installed: %s\n' "$BIN_DIR/$APP_BIN"
    if [ -n "$CLI_SRC" ]; then
        install -m 0755 -- "$CLI_SRC" "$BIN_DIR/$CLI_BIN"
        printf 'installed: %s\n' "$BIN_DIR/$CLI_BIN"
    else
        printf 'install.sh: no %s CLI found; desktop-only install.\n' "$CLI_BIN" >&2
    fi
fi

if [ -n "$DESKTOP_SRC" ]; then
    install -m 0644 -- "$DESKTOP_SRC" "$APP_DIR/$DESKTOP_FILE"
    printf 'installed: %s\n' "$APP_DIR/$DESKTOP_FILE"
else
    printf 'install.sh: warning: no %s found; skipping desktop entry.\n' "$DESKTOP_FILE" >&2
fi

if [ -n "$ICON_SRC" ]; then
    install -m 0644 -- "$ICON_SRC" "$ICON_DIR/$ICON_FILE"
    printf 'installed: %s\n' "$ICON_DIR/$ICON_FILE"
else
    printf 'install.sh: warning: no %s found; skipping icon.\n' "$ICON_FILE" >&2
fi

# Best-effort launcher/icon cache refresh (user caches only).
if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$APP_DIR" >/dev/null 2>&1 || true
fi
if command -v gtk-update-icon-cache >/dev/null 2>&1; then
    gtk-update-icon-cache -f -t "$DATA_HOME/icons/hicolor" >/dev/null 2>&1 || true
fi

case ":${PATH:-}:" in
    *":$BIN_DIR:"*) ;;
    *)
        printf 'note: %s is not in PATH. Add it, e.g.: export PATH="%s:$PATH"\n' "$BIN_DIR" "$BIN_DIR"
        ;;
esac
printf 'run: %s\n' "$APP_BIN"
if [ -n "$CLI_SRC" ]; then
    printf 'run CLI: %s <COLLECTION> (see %s --help)\n' "$CLI_BIN" "$CLI_BIN"
fi
printf 'uninstall: run uninstall.sh from the extracted archive (application data is kept by default).\n'
