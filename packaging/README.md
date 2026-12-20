# Aether API Client (Linux x86_64) — install, upgrade, uninstall

Aether API Client is a native desktop REST/HTTP client: organise requests
in collections, resolve `{{variables}}` from environments, keep secrets
in the system keyring, and inspect formatted responses.

This archive is a **user-local** package for Linux x86_64. Installing it
needs no `sudo`, writes nothing outside your home directory, and can be
removed again at any time. The desktop binary is shipped as
`rune-api-client`, and release archives also ship the `rune-run`
command-line collection runner next to it (see "Command-line runner:
rune-run" below).

## Contents of this archive

| Path | What it is |
| --- | --- |
| `rune-api-client` | The desktop application binary |
| `rune-run` | CLI Postman Collection runner, when included (see below) |
| `install.sh` / `uninstall.sh` | User-local install / uninstall (see below) |
| `README.md` | This file |
| `DEPENDENCIES.md` | Runtime library requirements for a clean account |
| `NOTICE.txt` | Project and third-party notices |
| `THIRD_PARTY_LICENSES.txt` | Licence summary generated from `cargo metadata` (includes workspace crate `protocol-client` and the crates only it pulls in) |
| `SHA256SUMS` | Checksums of the files above (inside the archive) |
| `share/applications/rune-api-client.desktop` | Launcher entry |
| `share/icons/hicolor/scalable/apps/rune-api-client.svg` | Application icon |

## 1. Verify the download (recommended)

Next to the archive (`Aether-<version>-linux-x86_64.tar.xz`)
there is a matching `<archive>.sha256` file. In that directory run:

```sh
sha256sum -c Aether-<version>-linux-x86_64.tar.xz.sha256
```

It must report `OK`. (`SHA256SUMS` inside the archive covers the
individual files after extraction; it cannot cover the archive itself.)

## 2. Install

Replace `<version>` with the release number. The folder inside the archive keeps its original name for older updaters.

```sh
tar -xJf Aether-<version>-linux-x86_64.tar.xz
cd rune-api-client-<version>-linux-x86_64
./install.sh
```

(`.tar.gz` instead of `.tar.xz` if your archive has that suffix; the
commands are otherwise identical.)

`install.sh`:

- installs both executables in a private `.aether-client` directory under
  `~/.local/bin` and links `rune-api-client` and `rune-run` there through
  a shared `current` link. Custom and desktop-only installs copy files directly,
- copies the launcher to `~/.local/share/applications/` and the icon to
  `~/.local/share/icons/hicolor/scalable/apps/`,
- honours `XDG_BIN_HOME` and `XDG_DATA_HOME` when they are absolute, and
- runs `RUNE_API_CLIENT_PREFIX=/some/prefix ./install.sh` as an override
  (binary to `$RUNE_API_CLIENT_PREFIX/bin`, data files to
  `$RUNE_API_CLIENT_PREFIX/share`).

No administrator rights are needed and no system package is installed.
Check first that the runtime libraries are present — see
[DEPENDENCIES.md](DEPENDENCIES.md); on a typical desktop the only
addition a minimal system needs is `libxkbcommon`.

**PATH:** most desktop sessions include `~/.local/bin` in `PATH`. If
`rune-api-client` is not found in a terminal, add it, e.g. to
`~/.profile`:

```sh
export PATH="$HOME/.local/bin:$PATH"
```

Then start the app from your application launcher ("Aether API Client")
or by running `rune-api-client` (and the CLI with `rune-run`, below).
If the launcher entry does not appear immediately, log out and back
in, or run
`update-desktop-database ~/.local/share/applications` if available.

Manual equivalent, if you prefer not to use the script:

```sh
install -Dm755 rune-api-client ~/.local/bin/rune-api-client
install -Dm755 rune-run ~/.local/bin/rune-run   # when included
install -Dm644 share/applications/rune-api-client.desktop \
  ~/.local/share/applications/rune-api-client.desktop
install -Dm644 share/icons/hicolor/scalable/apps/rune-api-client.svg \
  ~/.local/share/icons/hicolor/scalable/apps/rune-api-client.svg
```

## Command-line runner: `rune-run`

Release archives ship `rune-run`, a small local Postman Collection
runner, next to the desktop binary (`~/.local/bin/rune-run` after
install, or `./rune-run` inside the extracted archive). It parses a
Postman Collection v2.1 JSON file, sends every request through the
same HTTP transport as the desktop app, and prints a single JSON
report to stdout.

```text
rune-run [OPTIONS] <COLLECTION>

<COLLECTION>               Path to a Postman Collection v2.1 JSON file.
```

| Option | Meaning |
| --- | --- |
| `--data <FILE>`, `--dataset <FILE>` | JSON array of objects with unique variable names per row or UTF-8 CSV with a unique header row (up to 256 columns, 16 KiB per field, 500,000 cells including headers). One record per iteration. Scalar values become variables for that iteration and override collection variables of the same name. |
| `--iterations <N>` | Run the whole collection N times (`1`..=`10000`). Without a dataset this repeats the same run; with a dataset, iteration *i* uses dataset row *i* mod rows. Without `--iterations` and with a dataset, the collection runs once per row. |
| `--timeout <SECONDS>` | Per-request timeout in seconds (`1`..=`86400`, default `30`). Overrides any per-request timeout. |
| `--bail` | Stop the run after the first failed execution. |
| `--expect-status <CODE>` | Assert the HTTP status code: a single code such as `200`, or an inclusive range such as `200-299`. May be given once. |
| `--expect-body-contains <TEXT>` | Assert the response text body contains TEXT. May be given multiple times; all must match. A binary response cannot satisfy this. |
| `-h`, `--help` | Print help and exit. |
| `-V`, `--version` | Print the version and exit. |

Options accepting a value take either `--flag value` or
`--flag=value` forms. Examples:

```sh
rune-run --help
rune-run --expect-status 200-299 --expect-body-contains '"ok":true' collection.postman_collection.json
rune-run --dataset rows.json --iterations 10 --timeout 10 --bail collection.postman_collection.json
```

Exit codes: `0` = every execution passed, `1` = at least one
execution failed, `2` = usage or input error (details are then JSON
on stderr).

Notes (all deliberate):

- **It sends live requests.** Running `rune-run` contacts the URLs in
  the collection (with variables resolved, inherited folder auth and
  collection variables honoured, and dataset values on top). It is
  not a dry/offline mode, and it needs network access to those
  endpoints when they are remote.
- The JSON report omits request and response bodies, headers and URLs.
  Keep credentials out of names and review reports before sharing.
- JSON dataset keys are checked after decoding and trimming whitespace.
  Duplicate keys stop the run before the first request. HTTP methods
  preserve their case in the request and report.
- Without `--expect-status`, any received HTTP status is reported but
  does not by itself fail the run. Transport errors, missing
  variables, and failed explicit assertions fail the execution.
- Postman scripts (`event`s) are never executed; if present, that is
  reported as a warning. Process environment variables are never read
  and no external commands are run: variables come only from the
  collection and the optional dataset.
- Requests that would touch local files beyond the collection/dataset
  inputs — binary or multipart file uploads, a proxy, a custom CA
  bundle, or a client certificate — fail before transmission. Disabled
  multipart file fields are skipped. Enabled text fields still send.
- `rune-run` is stateless: it does not open the workspace database,
  the keyring, or any file picker. Collection and dataset paths are
  plain command-line arguments, so no `zenity`/display is needed.
- Input limits: collection and dataset files up to 16 MiB, a dataset
  of up to 100000 rows, and at most 100000 executions per run.

## 3. Upgrade

Open **Settings → Updates** to see the running version and the last check result.
New packaged installations check GitHub Releases at startup and every 24 hours.
The Linux installer keeps your previous choice on reinstall. Use `./install.sh --auto-update` to enable checks again.
Turn off **Automatic updates** to stop future checks. **Check and update now** does a single check without changing this preference.

Aether verifies the Ed25519 signature on the version and SHA-256 digest from
[GitHub Releases](https://github.com/ihsanbudiman/aether/releases/latest).
It only installs newer stable releases. Linux switches both executables together.
On macOS and Windows, the desktop updates separately from the CLI. Keep the original app name and use a writable directory.
Choose **Restart to update** or reopen the app later. Running sessions stay open.
Source builds and standalone Linux copies only check on request. The CLI never checks.

For a manual upgrade or to refresh launcher files, extract the new
archive anywhere, enter it, and run `./install.sh`
again. The binary, the CLI (when included), the launcher and the icon
are overwritten in place; your saved work is not touched (see "Data
and secrets" below).

## 4. Uninstall

Use the uninstaller from this release or a newer one to remove the managed binaries and links.

```sh
./uninstall.sh
```

This removes only the installed files (`~/.local/bin/rune-api-client`,
`~/.local/bin/rune-run` when installed, the launcher entry and the
icon) and **retains your application data** by default, so
reinstalling or upgrading never loses saved work.

To also delete active workspace databases, saved examples and preferences, run

```sh
./uninstall.sh --purge-data
```

Close all Aether instances before using `--purge-data`. The uninstaller
checks the workspace list and writer locks before removing known databases,
saved examples, workspace registrations and appearance preferences. It
keeps pre-upgrade backups (`workspace-v1-*.sqlite3` or `workspace-v2-*.sqlite3`)
beside each original database, along with unrelated files. These backups can
contain saved requests. Remove saved secrets separately through
your desktop keyring tool under the label "Aether API Client".

## Data and secrets

| Thing | Default location |
| --- | --- |
| Workspace database | `$XDG_DATA_HOME/rune-api/workspace.sqlite3`, i.e. `~/.local/share/rune-api/` |
| Additional workspaces | `workspaces/<id>/` under the data directory; names in `workspaces.json` |
| Data-dir override | `$RUNE_API_DATA_DIR` when set |
| Saved secrets | OS Secret Service keyring (via `secret-tool`), not the database file |
| `rune-run` CLI state | None — it reads only the collection/dataset files named on its command line and prints a JSON report; it does not use the database or keyring |

### When does anything contact the network?

Packaged desktop apps check GitHub Releases at startup and every 24 hours unless you disable automatic updates.
Manual checks also contact GitHub. These requests send no
workspace data, cookies or API credentials. Other connections depend
on your actions.

- after you connect a shared workspace, Aether checks the server for updates
  in the background and uploads saved changes, even when another workspace
  is open. Environments, marked secrets and unsaved drafts stay local.
- the desktop app sends an HTTP request when you choose **Send**
  (the URL is the request's, after variable expansion),
- the **WebSocket** dialog connects to the address you enter. A **gRPC**
  tab contacts its server for method discovery and invocation. You can
  also load a local `.proto` file without making a network request,
- `rune-run` sends the requests in the collection you point it at,
  as described above.

`install.sh`/`uninstall.sh` never use the network. No account, demo
service, telemetry, or cloud-sync endpoint is contacted by the
installers, and none is needed to run the app locally. The endpoints
*you* send to will of course receive your request (with whatever
auth/headers it carries).

## Troubleshooting

- **`error while loading shared libraries`** — a system library from
  DEPENDENCIES.md is missing. Install it with your distribution's
  package manager (commonly `libxkbcommon` on minimal systems), then
  retry.
- **`cannot execute binary file` / wrong architecture** — this archive
  is for Linux x86_64 only. Check with `file rune-api-client`.
- **Launcher entry missing** — confirm the `.desktop` file landed in
  `~/.local/share/applications/`, then log out/in or refresh caches as
  in step 2. The terminal command `rune-api-client` works regardless.
- **HTTPS certificate errors on a brand-new system** — install/update
  your distribution's CA certificate bundle (`ca-certificates`). This
  applies to HTTPS requests, `wss://` WebSocket endpoints, and TLS
  gRPC endpoints alike (see DEPENDENCIES.md).
- **"File picker unavailable" / no chooser opens** — the desktop app's
  optional native file picker uses the `zenity` program when present
  (choosing files for uploads, saving a response/export, choosing an
  import file). It is *optional*: without it the app still runs and
  sends, and you can type the path (or paste import text) instead.
  Install your distribution's `zenity` package to get the chooser.
  `rune-run` never needs it.
- **`rune-run` exits `2`** — usage or input error; the reason is JSON
  on stderr (also check `rune-run --help`). Exit `1` means the run
  executed but at least one execution failed — read the JSON report
  on stdout (`passed`, per-request `assertions`/`error`).
- **Protocols endpoint will not connect** — the WebSocket/gRPC
  endpoint is yours to supply: check the host/port (and `ws://` vs
  `wss://`, `http://` vs `https://` for gRPC) and, for TLS endpoints,
  the CA bundle above. Nothing is contacted until you connect.
