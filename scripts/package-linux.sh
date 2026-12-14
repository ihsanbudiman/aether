#!/usr/bin/env bash
# Package already-built Aether API Client binaries into a Linux x86_64
# user-local archive. This script never builds the application and
# never installs anything on the packager's or the user's system.
#
# Usage:
#   scripts/package-linux.sh [PATH-TO-BINARY] [OUTPUT-DIR]
#
#   PATH-TO-BINARY  desktop binary to ship as "rune-api-client"
#                   (default: target/release/desktop)
#   OUTPUT-DIR      where the archive and its .sha256 file are written
#                   (default: $OUT_DIR, else ./target/dist under the repo)
#
# The "rune-run" CLI (desktop/src/bin/rune-run.rs) is shipped alongside
# the desktop binary as "rune-run" whenever it is available:
#   * by default it is looked for next to the desktop binary (for the
#     default build that is target/release/rune-run, sibling to
#     target/release/desktop);
#   * with no PATH-TO-BINARY argument the CLI is required, so a real
#     release built with only the desktop binary fails here instead of
#     silently shipping without the CLI — build both first, e.g.:
#       cargo build --release --locked --bin desktop --bin rune-run
#   * with an explicit custom PATH-TO-BINARY (e.g. a dummy/stand-in
#     desktop binary used in packaging tests) a missing sibling
#     "rune-run" is tolerated as before (a warning is printed and a
#     desktop-only archive is produced);
#   * RUNE_RUN_BIN overrides the location (and is then required to
#     exist); RUNE_RUN_BIN=none deliberately packs desktop-only.
#
# Environment:
#   VERSION                     version string for the archive name
#                               (default: workspace "desktop" package
#                               version from cargo metadata, else 0.1.0)
#   RUNE_RUN_BIN                path to the rune-run CLI to include
#                               (default: "rune-run" next to $1;
#                               "none" = pack desktop-only on purpose)
#   OUT_DIR                     output directory when $2 is omitted
#   SOURCE_DATE_EPOCH           if set, tar entry timestamps use it
#   RUNE_PACKAGE_ALLOW_ANY_ARCH=1  allow packaging on a non-x86_64 host
#                               (the archive is still named x86_64, so
#                               only use this if $1 really is x86_64)
#
# Output (in OUTPUT-DIR):
#   rune-api-client-<version>-linux-x86_64.tar.xz   (or .tar.gz)
#   rune-api-client-<version>-linux-x86_64.tar.xz.sha256
#
# The archive contains the desktop binary (renamed to
# rune-api-client), the rune-run CLI when included (see above), the
# desktop entry and icon, install.sh/uninstall.sh, README.md,
# DEPENDENCIES.md, NOTICE.txt, a THIRD_PARTY_LICENSES.txt summary
# generated from `cargo metadata` when cargo+python3 are available
# (covering every workspace crate, including protocol-client and the
# crates only it pulls in), and a SHA256SUMS manifest of the archived
# files.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_BIN="rune-api-client"
CLI_BIN="rune-run"
DESKTOP_FILE="$APP_BIN.desktop"
ICON_FILE="$APP_BIN.svg"
PACKAGING_DIR="$ROOT_DIR/packaging"

die() { printf 'package-linux.sh: %s\n' "$*" >&2; exit 1; }
warn() { printf 'package-linux.sh: warning: %s\n' "$*" >&2; }

# --- arguments -------------------------------------------------------------
BIN_INPUT="${1:-target/release/desktop}"
# Was the desktop binary chosen explicitly? A custom/stand-in binary
# may legitimately have no sibling CLI (see header); the default built
# binary must ship the CLI built next to it.
BIN_EXPLICIT=0
if [ "$#" -ge 1 ] && [ -n "${1:-}" ]; then
    BIN_EXPLICIT=1
fi
if [ "$#" -gt 2 ]; then
    die "unexpected extra argument: $3 (usage: package-linux.sh [BINARY] [OUTPUT-DIR])"
fi

# Resolve the binary relative to the caller's directory first, then the
# repository root (so the default works from any working directory).
if [ -f "$BIN_INPUT" ]; then
    BIN_SRC="$BIN_INPUT"
elif [ -f "$ROOT_DIR/$BIN_INPUT" ]; then
    BIN_SRC="$ROOT_DIR/$BIN_INPUT"
else
    BIN_SRC="$BIN_INPUT"
fi
case "$BIN_SRC" in
    /*) ;;
    *) BIN_SRC="$PWD/$BIN_SRC" ;;
esac
[ -f "$BIN_SRC" ] || die "binary not found: $BIN_SRC
Build it first (this script does not build), e.g.: cargo build --release --locked
then re-run, or pass its path: scripts/package-linux.sh /path/to/binary"

# --- rune-run CLI -----------------------------------------------------------
# Resolve like the desktop binary: $RUNE_RUN_BIN when set, else the
# "rune-run" file next to the desktop binary ($BIN_SRC's directory).
CLI_SRC=""
if [ -n "${RUNE_RUN_BIN:-}" ] && [ "$RUNE_RUN_BIN" != "none" ]; then
    if [ -f "$RUNE_RUN_BIN" ]; then
        CLI_SRC="$RUNE_RUN_BIN"
    elif [ -f "$ROOT_DIR/$RUNE_RUN_BIN" ]; then
        CLI_SRC="$ROOT_DIR/$RUNE_RUN_BIN"
    else
        CLI_SRC="$RUNE_RUN_BIN"
    fi
    case "$CLI_SRC" in
        /*) ;;
        *) CLI_SRC="$PWD/$CLI_SRC" ;;
    esac
    [ -f "$CLI_SRC" ] || die "rune-run CLI not found: $CLI_SRC (from RUNE_RUN_BIN)
Build it first (this script does not build), e.g.: cargo build --release --locked --bin desktop --bin rune-run
then re-run, or unset RUNE_RUN_BIN, or set RUNE_RUN_BIN=none to pack desktop-only."
elif [ -n "${RUNE_RUN_BIN:-}" ]; then
    : # RUNE_RUN_BIN=none: deliberate desktop-only packaging.
else
    CLI_SRC_CANDIDATE="$(dirname -- "$BIN_SRC")/$CLI_BIN"
    if [ -f "$CLI_SRC_CANDIDATE" ]; then
        CLI_SRC="$CLI_SRC_CANDIDATE"
    elif [ "$BIN_EXPLICIT" -eq 0 ]; then
        CLI_SRC="$CLI_SRC_CANDIDATE"
        die "rune-run CLI not found: $CLI_SRC
The default (built) desktop binary must ship with the CLI built next to it.
Build it first (this script does not build), e.g.: cargo build --release --locked --bin desktop --bin rune-run
then re-run, or pass a custom binary path, or set RUNE_RUN_BIN=/path/to/rune-run, or set RUNE_RUN_BIN=none to pack desktop-only."
    else
        warn "no sibling $CLI_BIN next to the custom desktop binary ($CLI_SRC_CANDIDATE); packaging desktop-only as before. Pass RUNE_RUN_BIN=/path/to/$CLI_BIN to include the CLI."
    fi
fi

ENV_OUT_DIR="${OUT_DIR:-}"
if [ "$#" -ge 2 ] && [ -n "$2" ]; then
    OUT_DIR_INPUT="$2"
elif [ -n "$ENV_OUT_DIR" ]; then
    OUT_DIR_INPUT="$ENV_OUT_DIR"
else
    OUT_DIR_INPUT="$ROOT_DIR/target/dist"
fi
case "$OUT_DIR_INPUT" in
    /*) OUT_DIR="$OUT_DIR_INPUT" ;;
    *) OUT_DIR="$PWD/$OUT_DIR_INPUT" ;;
esac

# --- tools and host architecture -------------------------------------------
command -v tar >/dev/null 2>&1 || die "tar is required but was not found in PATH."
if command -v sha256sum >/dev/null 2>&1; then
    HASH_CMD=(sha256sum)
elif command -v shasum >/dev/null 2>&1; then
    HASH_CMD=(shasum -a 256)
else
    die "sha256sum (or shasum) is required but was not found in PATH."
fi
sha256_of() { "${HASH_CMD[@]}" -- "$1" | awk '{print $1}'; }

HOST_ARCH="$(uname -m)"
if [ "$HOST_ARCH" != "x86_64" ] && [ "${RUNE_PACKAGE_ALLOW_ANY_ARCH:-}" != "1" ]; then
    die "host architecture is '$HOST_ARCH', but this script produces a Linux x86_64 archive.
Pass an x86_64 binary on an x86_64 host, or set RUNE_PACKAGE_ALLOW_ANY_ARCH=1 if \$1 is x86_64."
fi

# Warn (do not fail) if `file` says the payload is not x86-64: packaging
# tests may use a stand-in file, and the packager may cross-package.
if command -v file >/dev/null 2>&1; then
    FILE_OUT="$(file -b -- "$BIN_SRC" 2>/dev/null || true)"
    case "$FILE_OUT" in
        *x86-64*|*x86_64*) ;;
        "") ;;
        *) warn "file(1) does not report an x86-64 binary for $BIN_SRC ($FILE_OUT); packaging it as x86_64 anyway." ;;
    esac
    if [ -n "$CLI_SRC" ]; then
        FILE_OUT="$(file -b -- "$CLI_SRC" 2>/dev/null || true)"
        case "$FILE_OUT" in
            *x86-64*|*x86_64*) ;;
            "") ;;
            *) warn "file(1) does not report an x86-64 binary for $CLI_SRC ($FILE_OUT); packaging it as x86_64 anyway." ;;
        esac
    fi
fi

for required in "$DESKTOP_FILE" "$ICON_FILE" install.sh uninstall.sh \
                NOTICE.txt README.md DEPENDENCIES.md; do
    [ -f "$PACKAGING_DIR/$required" ] || die "required packaging file missing: packaging/$required"
done

mkdir -p -- "$OUT_DIR"
OUT_DIR="$(cd -- "$OUT_DIR" && pwd)"

STAGE_ROOT="$(mktemp -d -- "$OUT_DIR/.rune-api-client-stage.XXXXXXXX")"
cleanup() {
    if [ -n "${STAGE_ROOT:-}" ] && [ -d "$STAGE_ROOT" ]; then
        rm -rf -- "$STAGE_ROOT"
    fi
}
trap cleanup EXIT

# --- third-party licence metadata (best effort, before staging) ------------
# Full dependency metadata is used only to summarise licences; failure
# here is not fatal — a placeholder THIRD_PARTY_LICENSES.txt is written
# instead and the reason is reported.
METADATA_FILE="$STAGE_ROOT/cargo-metadata.json"
METADATA_DESC="unavailable"
METADATA_ERR="$STAGE_ROOT/cargo-metadata.err"
if command -v cargo >/dev/null 2>&1 && command -v python3 >/dev/null 2>&1 && [ -f "$ROOT_DIR/Cargo.toml" ]; then
    if (cd "$ROOT_DIR" && cargo metadata --locked --format-version 1 --filter-platform x86_64-unknown-linux-gnu) \
        >"$METADATA_FILE" 2>"$METADATA_ERR" && [ -s "$METADATA_FILE" ]; then
        METADATA_DESC="cargo metadata --locked --filter-platform x86_64-unknown-linux-gnu"
    elif (cd "$ROOT_DIR" && cargo metadata --locked --format-version 1) \
        >"$METADATA_FILE" 2>"$METADATA_ERR" && [ -s "$METADATA_FILE" ]; then
        METADATA_DESC="cargo metadata --locked (all platforms; platform filter unavailable)"
    else
        warn "cargo metadata failed; THIRD_PARTY_LICENSES.txt will note this instead of listing crates:"
        sed 's/^/    /' "$METADATA_ERR" >&2 || true
        : >"$METADATA_FILE"
        METADATA_DESC="unavailable (cargo metadata failed)"
    fi
else
    warn "cargo and/or python3 not available; THIRD_PARTY_LICENSES.txt will note this instead of listing crates."
fi

# --- version ----------------------------------------------------------------
VERSION="${VERSION:-}"
if [ -z "$VERSION" ] && [ -s "$METADATA_FILE" ] && command -v python3 >/dev/null 2>&1; then
    VERSION="$(python3 - "$METADATA_FILE" <<'PY' 2>/dev/null || true
import json, sys
with open(sys.argv[1], encoding="utf-8") as fh:
    data = json.load(fh)
members = set(data.get("workspace_members", []))
for pkg in data.get("packages", []):
    if pkg.get("id") in members and pkg.get("name") == "desktop":
        print(pkg.get("version", ""))
        break
PY
)"
fi
if [ -z "$VERSION" ]; then
    VERSION="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$ROOT_DIR/desktop/Cargo.toml" 2>/dev/null | head -n 1 || true)"
fi
[ -n "$VERSION" ] || VERSION="0.1.0"
case "$VERSION" in
    *[!A-Za-z0-9._-]*|"") die "unsafe VERSION value: '$VERSION'" ;;
esac

TOP_DIR="rune-api-client-$VERSION-linux-x86_64"
STAGE="$STAGE_ROOT/$TOP_DIR"
mkdir -p -- \
    "$STAGE/share/applications" \
    "$STAGE/share/icons/hicolor/scalable/apps"

# --- stage payload ------------------------------------------------------------
install -m 0755 -- "$BIN_SRC" "$STAGE/$APP_BIN"
if [ -n "$CLI_SRC" ]; then
    install -m 0755 -- "$CLI_SRC" "$STAGE/$CLI_BIN"
fi

install -m 0755 -- "$PACKAGING_DIR/install.sh" "$STAGE/install.sh"
install -m 0755 -- "$PACKAGING_DIR/uninstall.sh" "$STAGE/uninstall.sh"
install -m 0644 -- "$PACKAGING_DIR/$DESKTOP_FILE" "$STAGE/share/applications/$DESKTOP_FILE"
install -m 0644 -- "$PACKAGING_DIR/$ICON_FILE" "$STAGE/share/icons/hicolor/scalable/apps/$ICON_FILE"
install -m 0644 -- "$PACKAGING_DIR/NOTICE.txt" "$STAGE/NOTICE.txt"

# Archive README: the user-local install README plus build provenance.
install -m 0644 -- "$PACKAGING_DIR/README.md" "$STAGE/README.md"
{
    printf '\n---\n\n'
    printf 'Build provenance: %s, Linux x86_64, packaged %s (UTC).\n' "$TOP_DIR" "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
    printf 'Source binary passed to the packager: %s\n' "$(basename -- "$BIN_SRC")"
    if [ -n "$CLI_SRC" ]; then
        printf 'Source CLI binary included as %s: %s\n' "$CLI_BIN" "$(basename -- "$CLI_SRC")"
    else
        printf 'No %s CLI was included in this archive (desktop-only packaging).\n' "$CLI_BIN"
    fi
} >>"$STAGE/README.md"

# Dependency notes: standing guidance plus the packaging-time ldd snapshot.
install -m 0644 -- "$PACKAGING_DIR/DEPENDENCIES.md" "$STAGE/DEPENDENCIES.md"
{
    printf '\n---\n\n## Appendix: dynamic libraries at packaging time (`ldd`)\n\n```text\n'
    if command -v ldd >/dev/null 2>&1; then
        printf '$ ldd %s\n' "$APP_BIN"
        ldd "$STAGE/$APP_BIN" 2>&1 || true
        if [ -n "$CLI_SRC" ]; then
            printf '\n$ ldd %s\n' "$CLI_BIN"
            ldd "$STAGE/$CLI_BIN" 2>&1 || true
        fi
    else
        printf '(ldd not available on the packaging host)\n'
    fi
    printf '```\n'
} >>"$STAGE/DEPENDENCIES.md"

# --- third-party licence summary ---------------------------------------------
LIC_OUT="$STAGE/THIRD_PARTY_LICENSES.txt"
LIC_OK=0
if [ -s "$METADATA_FILE" ] && command -v python3 >/dev/null 2>&1; then
    if python3 - "$METADATA_FILE" "$LIC_OUT" "$METADATA_DESC" "$(date -u +%Y-%m-%dT%H:%M:%SZ)" <<'PY'
import json, sys
from pathlib import Path

metadata_path, out_path, desc, generated = sys.argv[1:5]
with open(metadata_path, encoding="utf-8") as fh:
    data = json.load(fh)

members = set(data.get("workspace_members", []))
# Workspace crates, including protocol-client (WebSocket/gRPC sessions).
# The id check is authoritative; the name check (for local-path
# packages with no registry source) keeps protocol-client and friends
# marked [workspace] even in metadata without workspace_members.
WORKSPACE_NAMES = {"desktop", "model", "transport", "storage", "protocol-client"}

def is_workspace(pkg):
    return pkg.get("id") in members or (
        pkg.get("name") in WORKSPACE_NAMES and not pkg.get("source")
    )

rows = {}
for pkg in data.get("packages", []):
    workspace = is_workspace(pkg)
    key = (
        pkg.get("name", ""),
        pkg.get("version", ""),
        pkg.get("license") or "NOASSERTION (not reported by cargo)",
        pkg.get("license_file") or "-",
        pkg.get("source") or "local path (workspace member)",
        pkg.get("repository") or "-",
        pkg.get("checksum") or "-",
        workspace,
    )
    rows[key] = True
    # Licence files are copied for non-workspace crates only — this
    # includes every crate protocol-client pulls in (tonic, prost,
    # tokio-tungstenite, ...), which cargo metadata lists like any
    # other dependency of the desktop binary.
    if not workspace and pkg.get("manifest_path"):
        base = Path(pkg["manifest_path"]).parent
        licenses = [f for pattern in ("LICENSE*", "COPYING*", "NOTICE*", "UNLICENSE*")
                    for f in base.glob(pattern) if f.is_file()]
        if pkg["name"] == "rune" and (base.parents[1]/"LICENSE").exists():
            licenses.append(base.parents[1]/"LICENSE")
        if pkg["name"] == "rune-theme-opencode":
            licenses.extend((base/"assets/fonts").glob("*LICENSE.txt"))
        if licenses:
            dest = Path(out_path).parent / "licenses" / (pkg["name"] + "-" + pkg["version"])
            dest.mkdir(parents=True, exist_ok=True)
            for f in licenses:
                (dest / f.name).write_bytes(f.read_bytes())

lines = [
    "Aether API Client — third-party licence summary",
    "=============================================",
    "",
    f"Generated: {generated} (UTC)",
    f"Source: {desc}",
    "",
    "One entry per crate (name + version), sorted by name. The licence",
    "string is the SPDX expression reported by cargo for that crate;",
    "full licence texts are published upstream (see Repository).",
    "Entries marked [workspace] are this project's own crates:",
    "desktop, model, transport, storage and protocol-client.",
    "Crates used only through protocol-client (for example tonic,",
    "prost and tokio-tungstenite) are listed like any other crate.",
    "",
    f"Packages listed: {len(rows)}",
    "",
]
for name, version, lic, lic_file, source, repo, checksum, is_member in sorted(rows):
    marker = " [workspace]" if is_member else ""
    lines.append(f"- {name} {version}{marker}")
    lines.append(f"    SPDX: {lic}")
    if lic_file != "-":
        lines.append(f"    License file: {lic_file}")
    lines.append(f"    Source: {source}")
    lines.append(f"    Repository: {repo}")
    if checksum != "-":
        lines.append(f"    Checksum: {checksum}")
lines.append("")
with open(out_path, "w", encoding="utf-8") as fh:
    fh.write("\n".join(lines))
PY
    then
        [ -s "$LIC_OUT" ] && LIC_OK=1
    fi
fi
if [ "$LIC_OK" -ne 1 ]; then
    warn "could not generate the cargo-metadata licence summary; writing an explanatory placeholder."
    cat >"$LIC_OUT" <<EOF
Aether API Client — third-party licence summary
=============================================

UNAVAILABLE: this archive was packaged on a host where
"cargo metadata --locked" could not be run (cargo and/or python3
missing, or metadata generation failed: $METADATA_DESC), so no crate
licences are listed here — including those of the workspace crates
(desktop, model, transport, storage, protocol-client) and of the
crates only protocol-client pulls in (tonic, prost,
tokio-tungstenite, ...).

This is a packaging-time omission, not a licence grant. The exact
dependency set is pinned by Cargo.lock in the source distribution;
regenerate this summary with:

    cargo metadata --locked --format-version 1 --filter-platform x86_64-unknown-linux-gnu

and consult each crate's upstream repository for its licence text.
EOF
fi

# --- checksum manifest (archive contents, excluding itself) -------------------
(
    cd "$STAGE"
    find . -type f ! -path './SHA256SUMS' -print0 | LC_ALL=C sort -z |
        while IFS= read -r -d '' f; do
            "${HASH_CMD[@]}" -- "$f"
        done >SHA256SUMS
)
[ -s "$STAGE/SHA256SUMS" ] || die "failed to generate SHA256SUMS manifest."

# --- archive ---------------------------------------------------------------------
TAR_ARGS=(--sort=name --numeric-owner --owner=0 --group=0)
if [ -n "${SOURCE_DATE_EPOCH:-}" ]; then
    TAR_ARGS+=(--mtime="@$SOURCE_DATE_EPOCH")
fi

if command -v xz >/dev/null 2>&1; then
    ARCHIVE_NAME="$TOP_DIR.tar.xz"
    tar "${TAR_ARGS[@]}" -cJf "$OUT_DIR/$ARCHIVE_NAME" -C "$STAGE_ROOT" "$TOP_DIR"
else
    warn "xz not found; falling back to gzip (.tar.gz)."
    ARCHIVE_NAME="$TOP_DIR.tar.gz"
    tar "${TAR_ARGS[@]}" -czf "$OUT_DIR/$ARCHIVE_NAME" -C "$STAGE_ROOT" "$TOP_DIR"
fi

ARCHIVE_HASH="$(sha256_of "$OUT_DIR/$ARCHIVE_NAME")"
printf '%s  %s\n' "$ARCHIVE_HASH" "$ARCHIVE_NAME" >"$OUT_DIR/$ARCHIVE_NAME.sha256"

printf 'Archive: %s\n' "$OUT_DIR/$ARCHIVE_NAME"
printf 'SHA256: %s\n' "$ARCHIVE_HASH"
printf 'Checksum file: %s\n' "$OUT_DIR/$ARCHIVE_NAME.sha256"
printf 'Contents:\n'
tar -tf "$OUT_DIR/$ARCHIVE_NAME" | sed 's/^/  /'
printf 'Verify with: (cd "%s" && sha256sum -c "%s.sha256")\n' "$OUT_DIR" "$ARCHIVE_NAME"
if [ -n "$CLI_SRC" ]; then
    printf 'CLI included: %s (source: %s)\n' "$CLI_BIN" "$CLI_SRC"
else
    printf 'CLI included: none (desktop-only archive)\n'
fi
printf 'Install with: tar -xf "%s" && (cd "%s" && ./install.sh)\n' "$ARCHIVE_NAME" "$TOP_DIR"
