# Aether API Client — contributor guide

Applies to the entire workspace, regardless of agent or editor. This is a native Linux x86_64 Rust application, not a web app. The directory may be named `aether`; the product is Aether API Client.

## Start here

- Run commands from the directory containing the workspace `Cargo.toml`. Inspect existing changes first (`git status --short` if available); preserve unrelated work. Some copies have no `.git` directory.
- Read [README.md](README.md) for user workflows and [docs/implementation.md](docs/implementation.md) for known gaps. [docs/postman-current.csv](docs/postman-current.csv) tracks parity evidence. `PLAN.md` is the original plan, not the current feature list. Prefer current source and fresh test results over historical counts or `target/` logs.
- Use the Rust toolchain in `rust-toolchain.toml` (1.99.1, rustfmt, Clippy). Use `--locked`; don't update `Cargo.lock` incidentally. The Rune dependencies in `desktop/Cargo.toml` and the platform patches in root `Cargo.toml` must use the same Git revision. The first build needs network access to fetch dependencies.
- For a disposable interactive workspace: `RUNE_API_DATA_DIR="$(mktemp -d)" cargo run --locked --bin desktop`. This redirects files, **not** the system keyring. Use synthetic data only. See [Linux dependencies](packaging/DEPENDENCIES.md).

## Where to change code

| Area | Entry points |
| --- | --- |
| Desktop | `desktop/src/main.rs` composes the Rune view and global shortcuts. `state.rs` owns tabs, drafts, send/completion and workspace actions. `navigation.rs` handles the sidebar, tabs and menus. |
| Request and response UI | `desktop/src/editor.rs`, `bulk.rs`, `config.rs`, `environments.rs`, `oauth/`, `viewer.rs`, `responses.rs` (saved examples), `transfer.rs` (import/export). |
| Shared behavior | `model/src/lib.rs` defines requests, workspace, auth, variable expansion and redaction. `model/src/interchange/` and `interchange.rs` parse/export Postman and cURL. |
| Execution | `transport/src/` handles HTTP, TLS, redirects, cookies and downloads. `protocol-client/src/` handles gRPC and WebSocket sessions; `desktop/src/protocols/` renders them. |
| Automation | `model/src/automation.rs` implements the bounded script grammar. `desktop/src/automation.rs` and `runner.rs` handle desktop tests and collection runs. `desktop/src/bin/rune-run.rs` is the separate stateless CLI; see [CLI contract](packaging/README.md#command-line-runner-rune-run). |
| Persistence | `desktop/src/persistence.rs` bridges UI state and the storage worker. `storage/src/lib.rs` owns the SQLite snapshot and workspace lock; `registry.rs` lists workspaces and maps their directories and keyring keys; `desktop/src/state/workspaces.rs` switches them; `storage/src/secrets.rs` wraps Secret Service. |

## Verify changes

- **Default:** `scripts/test.sh` runs formatting, Clippy with warnings denied, locked workspace tests and Python end-to-end tests of the freshly built debug CLI. Requires Bash, Python 3 and permission to bind loopback sockets. No display, account or public API is required.
- **Native flows:** `scripts/test.sh --ui --keyring` adds both optional suites. Either flag works alone. Missing requested tools fail the run. For just the desktop smoke test use `scripts/live-rest.sh`; for just the disposable Secret Service test use `scripts/check-keyring.sh`. Never run the ignored keyring test directly against the user's session.
- **Focus:** `cargo test --locked -p model`, `cargo test --locked -p transport --test loopback`, `cargo test --locked -p desktop --bin desktop state::tests`, `cargo test --locked -p desktop --bin rune-run`. For CLI integration: `cargo build --locked --bin rune-run && python3 scripts/check-runner.py target/debug/rune-run` (default Cargo target directory).
- **UI failures:** inspect `target/live-rest/failure.png`, numbered captures and `app.log`. The script drives a 1440×900 Xvfb window. If layout changes, verify which action moved and keep assertions on the observed HTTP calls, SQLite state or exported bytes. `scripts/live-ui.sh` drives `design-demo` with synthetic data, not the working client.
- **Release:** see [README build instructions](README.md#build-and-test). `target/` is generated; don't edit it as source or ship local workspaces, logs or credentials.
- **Distribution:** Prefer native installers for each supported platform.
  Keep portable archives for automatic updates and compatibility.
- **Release changes:** Verify packaging, installation and update compatibility
  across all supported platforms, not only the local platform.
- **Local macOS builds:** When the user asks to build Aether, install the release in `/Applications/Aether API Client.app` without asking again unless they request a build only. Back up the old app and verify the installed signature.

## Invariants and handoff

- Keep network and storage work off the UI thread. Route completions to the originating tab and attempt. A saved request and its unsaved draft are different; collection runs use saved versions of existing requests.
- Preserve variable precedence: workspace defaults → collection → active environment → iteration data where applicable. Resolve inherited auth from the nearest configured parent; explicit No auth stops inheritance.
- Never execute imported scripts. Keep marked secret values out of SQLite, reports and logs. Response bodies require explicit saving. Keep TLS verification enabled and avoid forwarding credentials across redirect origins.
- Put regression tests next to the behavior or under the owning crate's `tests/`. Use temporary directories, synthetic credentials and loopback servers on ephemeral ports. `rune-run` sends real traffic: never point tests at arbitrary user collections.
- Before handing off, report changed paths, commands actually run, any failures or skipped checks and the next concrete step if unfinished. Update the relevant docs when behavior or verification changes.
