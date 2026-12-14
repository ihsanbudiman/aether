# Aether API Client — runtime dependency notes (Linux x86_64)

This file is shipped in the archive next to the binaries (the
`rune-api-client` desktop app and, when included, the `rune-run` CLI).
The packaging script appends a packaging-time `ldd` snapshot at the
end; everything above that appendix is the standing guidance for a
new Linux account. Where a requirement applies to only one of the two
binaries, it says so — most importantly, `rune-run` is a headless
command-line tool and needs no display, Wayland/X11, or libxkbcommon.

## Required

- **Linux on x86_64.** The desktop app (`rune-api-client`) additionally
  needs a graphical session: either Wayland or X11. The CLI
  (`rune-run`, when included) needs no graphical session at all. The
  binaries in this archive are x86_64 executables; they will not run on
  other architectures.
- **glibc and the C/C++ runtime libraries** the binaries are dynamically
  linked against (`libc`, `libm`, `libgcc_s` on the reference build).
  Any mainstream desktop distribution provides these. The exact list
  found when the archive was built is in the `ldd` appendix below —
  compare it against `ldd ~/.local/bin/rune-api-client` (and
  `ldd ~/.local/bin/rune-run`, when installed) on your machine. The CLI
  links only the transport/HTTP stack, not the GUI stack.
- **libxkbcommon** (`libxkbcommon.so.0`, desktop app only), used for
  keyboard handling by the windowing layer. Install the distribution
  package named `libxkbcommon` (for example: Arch `libxkbcommon`,
  Debian/Ubuntu `libxkbcommon0`, Fedora `libxkbcommon`). `rune-run`
  does not need it.
- **A Wayland compositor or an X11 server** (desktop app only), plus the
  client libraries your session already uses. Depending on session and
  GPU, the graphics stack may load further system libraries at run time
  (for example Wayland/XCB/X11 client libraries and a Mesa GL/EGL or
  Vulkan driver). Those are provided by the distribution ("mesa",
  "libwayland-client", "libxcb", "libglv1"/"libegl1" style package names
  vary by distro) and are not bundled in this archive.
- **CA certificates** for TLS: verification uses rustls with the
  operating system's native root store in every network path —
  HTTPS requests (reqwest), `wss://` WebSocket endpoints
  (tokio-tungstenite with rustls native roots), and `https://` gRPC
  endpoints (tonic with native roots) — so a populated system trust
  store (distribution "ca-certificates" package) must be present for
  TLS endpoints.
- **Update tools.** Installing the full release uses Bash, GNU coreutils
  and `flock` from util-linux. Updating also needs `/usr/bin/tar` and xz
  (Ubuntu packages `tar` and `xz-utils`). Checks use HTTPS to GitHub and
  its release asset hosts only when enabled or triggered in Settings.
- **Network reachability for API requests.**
  Connections are made only when you act (desktop **Send**, a
  **Protocols** connect/discover/invoke, or a `rune-run` run) and only
  to the host/port in the URL you supplied (WebSocket: `ws://`/`wss://`
  URL; gRPC: `http://host:port` or `https://host:port`). Hostname
  resolution uses the system resolver (glibc) as for any other client.
  No vendor/account/telemetry/cloud endpoint is required for core
  sending, and the install/uninstall scripts use no network at all.

## Used when present (optional features)

- **A Secret Service keyring** with the `secret-tool` program
  (distribution package usually `libsecret`), used only to store
  credentials the user marks as secrets. Without it the application
  still runs and sends requests; saving a secret reports that the
  system keyring is unavailable.
- **Zenity — optional native file picker (desktop app).** The app
  invokes the `zenity` program directly (never through a shell) for
  optional chooser dialogs: picking a file for a binary/multipart
  upload part, choosing where to save a response or an export, and
  choosing a file to import. Distribution package: `zenity` (e.g. Arch
  `zenity`, Debian/Ubuntu `zenity`, Fedora `zenity`). Without it the
  app still runs and sends normally: the picker reports itself
  unavailable and the path/text can be typed or pasted instead, and a
  cancelled picker leaves the current draft untouched. `rune-run`
  never uses zenity — its collection/dataset are command-line paths.
- **`xdg-open` — optional (desktop app).** Used only to hand an OAuth
  sign-in URL to your browser when you start that flow; if it is
  missing the app tells you to copy the sign-in URL instead. Core
  HTTP and `rune-run` need no session tools. The installer itself
  uses only POSIX-ish shell utilities: `install`, `mkdir`, `rm`, and,
  when found, `update-desktop-database` / `gtk-update-icon-cache` to
  refresh launcher caches. Missing cache tools are not an error.

## Bundled in the binaries (no system package needed)

- SQLite, via rusqlite's bundled build — no system `libsqlite3` needed.
- Inter and IBM Plex Mono fonts, bundled through the Rune OpenCode
  theme — no system font packages needed.
- The Rust HTTP/TLS stack (reqwest/rustls, HTTP/2, gzip/brotli/deflate)
  used by both binaries, and the Rune UI/rendering stack (desktop app
  only).
- The protocol stack of the workspace crate `protocol-client`
  (WebSocket via tokio-tungstenite/rustls, gRPC via tonic/prost over
  HTTP/2, with server reflection or a user-supplied `.proto` file) —
  all statically linked Rust crates; no system gRPC/WebSocket
  libraries and no separate protocol service are needed.
- Every other crate — including `protocol-client` itself and the
  crates only it pulls in — is listed, with its cargo-reported
  licence, in `THIRD_PARTY_LICENSES.txt`.

## Not bundled and never installed by these scripts

`install.sh` never uses sudo and never writes outside the user's home
directory. System libraries above must be installed with your
distribution's package manager if they are missing; a symptom is the
dynamic loader reporting a missing shared library when a binary is
started from a terminal (`rune-run` included). Missing optional
programs (`zenity`, `xdg-open`, `secret-tool`) never stop a binary
from starting — the affected feature reports that it is unavailable
instead (see "Used when present" above).
