# Desktop implementation and verification

Aether is a native, local API client. The [December QA report](qa-2026-12-14.md) covers the latest macOS and Linux runs, performance measurements and remaining gaps. The [current checklist](postman-current.csv) keeps the original audit columns alongside the current assessment and new evidence. Where new evidence is blank, refer to the original evidence. The checklist covers overlapping product requirements. Its totals do not represent a percentage of Postman compatibility.

## Roadmap results

| Area | Available now | Remaining work |
| --- | --- | --- |
| 1. Collection transfer | Preview and import of inline OpenAPI 3.x JSON operations (no YAML or reference resolution). Stable IDs, nested and empty folders, descriptions, scoped variables, explicit No auth, inherited auth, disabled rows, linked text examples and subtree export. Collisions receive fresh IDs and distinct root names. | Full Postman schema fidelity, arbitrary events, binary examples and external file references. Review preview warnings before import. |
| 2. Request composition | Custom HTTP methods, structured and raw URL-encoded fields, multipart text and file parts, binary files, GraphQL query and variables, bulk editing, URL path substitution and a masked generated header preview. | Path replacements modify the URL on Apply. No independent path variable store or complete method library. GraphQL introspection is opt-in and capped at 1 MiB, 1,024 types, 8,192 members and six type wrappers. Uploads are limited to 64 MiB. |
| 3. Transport | Per-request timeout, redirect limit, HTTP version, proxy, trusted CA and client identity, session cookies with visible names and masked values, manual cookie setting and clearing. Cross-origin redirects strip user headers. | No system proxy discovery, full domain browser, proxy authentication or persistent cookie database. Redirects never replay an upload. TLS verification is mandatory. |
| 4. Authorization | PKCE with a loopback callback and state validation, client credentials, token lifetime, rotating refresh and optional keyring persistence. Refresh credentials are separate from request variables. | Remembered Bearer credentials can opt into pre-send refresh on desktop HTTP and runner steps. The workspace shares one exchange per credential; cancellation, stale edits, rotation and keyring restoration have loopback and isolated-keyring coverage. Protocol sessions and the CLI do not refresh. Other grant types, Digest, JWT signing and cloud-specific signatures are outside this release. |
| 5. Response workbench | Compare an example against the current HTTP response (status, headers, byte differences and bounded JSON paths). Streaming download, file picker, editable linked examples, JSONPath and XPath subsets, text and binary previews, bounded static PNG and CSV rendering, case-sensitive search, match paging, live desktop server-sent events with continuous scrolling through rows and message data, per-hop header and final decoded first-byte/body timing, recent socket-pair reuse hints, followed redirect statuses and a metadata console. | The time until headers includes connection setup and redirects. Separate DNS, TCP and TLS measurements, rendered web pages, audio/video, other image formats, full query languages and editable example status and headers remain open. |
| 6. Organization | Use the arrow to expand a collection or folder and click its name once for settings. Drag request tabs, move a subtree or multiple requests, undo the last move, rename or deletion from the notice, switch environments, search objects and reopen recent drafts. Create, rename, switch and delete local workspaces, each with separate data, examples and keyring entries. | SQLite v3 retains workspace changes without an age or count limit. Recovery opens a private copy. Change history can restore a request as a draft with its original ID or as a copy. Undo covers the latest move, rename or deletion. Trash preserves IDs, examples and versions across restart; permanent purge queues linked example cleanup on the storage worker. Stop requests before switching. Folder sorting, tags and automatic response history remain open. |
| 7. Automation | Root collection and request pre-request and post-response scripts, named assertions, test rerun, sequential collection execution, JSON and CSV data files, iteration and delay controls, cancellation, JSON reports and the Linux CLI. | The local grammar has no general JS engine, filesystem or network API. No imported script execution, folder scripts or scheduled runs. The CLI uses explicit assertions. |
| 8. Protocols | Saved gRPC definitions with reflection, local proto discovery, method search, JSON examples, authorization, metadata, status, trailers, deadlines and streaming controls. WebSocket text and binary sessions, subprotocols and events. GraphQL over HTTP uses the request editor. | gRPC and WebSocket definitions reopen disconnected. Sessions and received messages are temporary; rediscover methods explicitly. No protocol export, GraphQL subscriptions or full document validation. The schema dialog supports simple nested selection sets, not fragment-aware completion. Loopback fixtures cover client streaming with half-close, gRPC over TLS and secure WebSocket sessions. |
| 9. Services | Local SQLite and system keyring. Optional HTTPS workspace links with role checks, per-item revisions and conflicts. The separate server hosts a web admin and stores shared data in PostgreSQL. | No hosted infrastructure, mocks, monitors or Git hosting. The CLI does not read workspace links or personal server keys. |

## Shared workspaces

The [desktop guide](../README.md#shared-workspaces) describes connecting, roles, sync status and conflict review. The [server guide](../server/README.md) describes the independent build and API. The desktop only sends allowlisted template fields from `shared::SharedItem`; local environments, marked secrets, scripts, responses, files and certificates never enter the shared projection. The server never needs the private workspace snapshot.

- `model/src/sharing.rs` maps templates by stable ID. It keeps local bindings separate and blocks marked secrets before sharing.
- `storage/src/history.rs` upgrades existing databases. SQLite commits the snapshot, history entries and pending operations together. Backups remain beside the database. Plan for disk growth.
- `desktop/src/state/collaboration/` schedules active and inactive connections. The worker reads committed operations before sending. A reply cannot replace a newer local generation. **Connect server…** reads both values from the admin **Copy both** snippet in either field, adds all unadded workspaces in one **Connect** step and opens the connected workspace. **Connections…** shows member name, role and sync state; **Disconnect…** switches to Personal when needed, removes the local synced copy and deletes the API key when no other workspace uses it.
- Viewers can change local tab state and send HTTP, collection, gRPC and WebSocket runs immediately. Save, collection mutations and conflict resolution require Editor access; the server rejects writes without Editor access. The toolbar keeps a steady **Synced** label on idle checks. Manual refreshes and uploads show progress. **Reload latest** replaces an outdated editing tab with the current server copy.
- `sync-client/src/queue.rs` keeps ordered saves for each item. A conflict pauses that item and dependent tree changes; Editors choose **Use server**, **Keep mine** or **Edit JSON…**. The server checks item versions and records operation IDs for retries.
- The sync client reuses HTTP connections and checks the server identity on each exchange. Each authenticated request uses the current key. A conditional snapshot check with no content or access changes updates the in-memory sync time without rewriting SQLite. The worker processes up to 32 writes per exchange, checking which saves are ready after each batch of receipts. Edits to existing requests keep local bindings and validate each changed template before installation. Structural updates rebuild the tree.
- The desktop collaboration tests exercise short and long review dialogs in Rune, editing during a sync, loopback HTTP retries, unchanged responses, role changes and ordered uploads. Run `cargo test --locked -p desktop --bin desktop state::collaboration` and `cargo test --locked -p model --test sharing`.
- The root [Compose file](../compose.yaml) starts the server and PostgreSQL on `http://localhost:8080` with one-step browser admin setup. [Production Compose](../server/compose.yaml) runs behind your HTTPS reverse proxy with `AETHER_PUBLIC_URL`. Optional TOTP two-factor authentication can be toggled anytime from Admin → Configuration.
- `scripts/test.sh` covers the desktop workspace. The separate [server workflow](../.github/workflows/server.yml) builds the site and server. Its disposable Compose job runs `scripts/check-shared-server.py` against separate production-mode and local-mode databases. The offline helper check alone does not verify PostgreSQL, authentication or recovery.

## Appearance

On macOS, Aether uses antialiasing without extra stroke thickness in both themes. In Dark mode, HTTP method labels and JSON syntax use stronger colors than the status indicators. JSON editors and response views use the same gray for punctuation. No JSON syntax color is brighter than the surrounding text.

On macOS, the toolbar uses Rune’s title bar inset to clear the native window controls and reclaims that space in full screen. Search collapses to a magnifying glass when the available width falls below 720 points. The desktop layout test checks the logo, sidebar toggle and Settings button at four window widths with and without the inset.

The [desktop design review](design-review/README.md) maps the interaction changes to the RPDC principles and includes matched screenshots. The native smoke test checks that the local example opens without sending at 1440 × 900 and 760 × 540, and that an immediate Undo restores the saved request with its original ID. A separate sidebar fixture checks that a single click on a folder name opens settings without expanding it and that nested arrows toggle their own children without changing tabs.

Dark is the default when no valid preference is available. The app resolves System from Rune's Linux appearance signal each frame. Explicit Light and Dark set both the window scheme and the semantic colors used by custom controls. Kits are cached by appearance and blend mode. The preference is global to the data root, not part of a workspace snapshot. The existing storage worker serializes atomic replacements. If it cannot save a choice, the session keeps the change and shows a notice.

`scripts/check-appearance.py` drives the native window under Xvfb with a private portal and checks rendered brightness and the preference file. It covers first launch in Dark on a light desktop, System startup in both schemes, live changes without input, portal “no preference”, explicit overrides, return to System and restart. See the [appearance plan](appearance-plan.md) for the broader visual regression checklist.

## Settings and signed updates

The workspace snapshot stores tab restore, editor text, collection spacing, new request defaults and response preferences.
Older snapshots use the original defaults. Theme and automatic updates stay independent of workspace selection.
The Settings test uses Rune at 760 × 540. Green indicates a staged update ready to restart. Gold indicates a newer release without a staged restart. The transport test checks that a short preview does not truncate a file download.

CI checks the installers and archives on their target systems. The release job checks all six file names and SHA-256 digests.
It also copies each archive to the `rune-api-client` filename that versions through 0.1.1 request.
Both names use identical bytes and the original internal folder. New clients download the `Aether` archive, never the installer.
The release workflow signs one manifest per archive. Linux keeps the original `version sha256` message.
Native ZIPs use `platform version sha256` to prevent substitution. GitHub API metadata can show a version but cannot authorize installation.
The macOS updater verifies the extracted app with codesign and swaps bundles on the same volume.
On Windows, the new executable waits for the old process to release the installation lock before it replaces the old file. If another process keeps the executable open throughout the retry window, the helper records the failure in the lock file for the next launch.
New native installations use the absence of `automatic-updates-disabled` in the app data directory to enable checks.
Linux archive installations use the `automatic` marker. DEB installations use the system package manager instead.
The CLI, DEB and source builds never start a background check.

## Rendering and storage

The sidebar and history mount the visible rows plus a buffer. The response viewer reuses the last prepared display and search result, including a search with no matches. It bounds JSONPath evaluation and caps formatted output at 10 MiB. Import previews and the saved example library display 50 rows per page. Indexing, browsing, opening and collecting examples for export run on workers. Pending deletions invalidate stale example previews.

Workspace changes keep the editor behind a progress panel while a worker flushes the old workspace and opens the new one. Registration follows successful initialization. Failed database writes preserve the old writer, and failed keyring edits retain an explicit retry. Workspace deletion records failed keyring removals separately so they can be retried from the default workspace. These retries live in memory.

## Release checks

- The locked workspace passed formatting and Clippy with warnings denied. All standard Rust tests and 18 CLI integration tests passed. The separate keyring suite uses a disposable D-Bus session.
- The [native smoke test](../scripts/live-rest.sh) drove the executable extracted from the Linux archive using Xvfb, an isolated workspace and a loopback HTTP server. It checked GET, cancellation, restart, JSON POST, nested folder actions, inherited and overridden authorization, missing variables and response saving. After restart the test exported a saved 301 example again and compared its bytes with the original.
- The smoke test saves both protocol types with Ctrl+S, restarts, edits the reopened definitions and checks the SQLite endpoints and absence of new fixture calls. It verifies saved gRPC revisions, restores the older definition as a new request, moves that copy to Trash and restores it by ID after restart. It also kills the process after an untitled checkpoint, then restores and saves without overwriting prior requests. It also scrolls a six-parameter request at 760 × 540 and checks the edited last value at the loopback server. Additional native checks exercised the request editor at 1440 × 900 and 760 × 540, including the sidebar, method menu, multipart, Scripts and send options. Manual checks covered the production write prompt, protocol close and quit prompts, OpenAPI preview and saved-example comparison. A local server received URL-encoded, multipart and exact binary bodies. A drag moved a saved request into a folder, then Undo restored the original stored path. A runner send included a cookie manually added in the main app.
- The desktop smoke test verifies the saved request on rerun, toggles the timings panel at 1440 × 900 and 760 × 540 without new traffic, and checks pixels rendered from a loopback PNG. At 760 × 540 it explicitly fetches a GraphQL schema, confirms there is no schema history entry, and verifies the keyboard-completed query body on the wire. Unit tests exercise corrupt and oversized preview inputs and CSV cell limits.
- The [CLI smoke test](../scripts/check-runner.py) sent a two-request collection with two data rows. The fixture returned one intentional 409. The report had three passes and one failure, omitted the response body and URL, and the CLI returned exit code 1.
- The SSE loopback tests check delivery before the server closes, named records split across the preview boundary, decoded gzip cancellation, delivery beyond 10 MiB and the request deadline, and isolation between tabs and attempts. Rune tests check that cancellation and normal completion keep an expanded event in view. Find and file export need a completed response. Ordinary previews and saved examples keep their size limits.
- Loopback tests covered cookie scope, header stripping on cross-origin redirects, private streamed downloads larger than the preview, no overwrite, cancelled transfers, PKCE, token rotation, gRPC discovery and calls, and WebSocket echo. A local HTTP/2 server required a custom CA and client certificate.
- Review fixes included raw and row-based form credential redaction, GraphQL validation and preservation of operation metadata, request-scoped exports and runner cookie sharing. Automated tests cover each regression.
- The archive checksum and the internal file manifest were verified after extraction. Installation was exercised in a temporary home directory.

## Repeat the checks

Run `cargo build --release --locked --bin desktop --bin rune-run` on the target system.
Use the packaging tools from [CI](../.github/workflows/ci.yml). The default output directory is `target/dist/`.

- Apple silicon: Install `dmgbuild==1.6.2` in a Python virtual environment. Run `python3 scripts/package-native.py macos-arm64`.
  The script checks both ARM64 executables in the ZIP, the app signatures, the Finder layout and the Applications link.
  CI uses `macos-15-intel` to avoid the Apple silicon runner queue. It builds the app and CLI with `--target aarch64-apple-darwin`.
  It also builds the CLI for Intel. The ZIP contains both CLI architectures in one executable. CI tests the Intel part on the runner.
  The desktop app still requires Apple silicon.
- Windows x64 with MSVC: Install Inno Setup 6 and Pillow. Run `python scripts/package-native.py windows-x86_64`.
  CI runs `scripts/check-setup.ps1` on a clean runner to check the installed files, shortcut and uninstall.
- Linux amd64: Install dpkg-dev, desktop-file-utils and xz-utils. Run `BUILD_DEB=1 scripts/package-linux.sh` and `scripts/check-package.sh <version>`.
  The DEB check compares the extracted files with the staged payload. The archive check installs in a temporary prefix.

All three jobs test the extracted CLI against a loopback server. On Linux, `python3 scripts/check-release.py` tests release preparation and signing with synthetic files and a temporary key.

The Windows build does not include a native keyring, file picker or OAuth browser launcher. Use session secrets, enter paths where available and copy the sign-in URL.

Use the [build instructions](../README.md#build-and-test). The optional [keyring check](../scripts/check-keyring.sh) needs dbus-run-session, gnome-keyring-daemon and secret-tool. It creates a temporary home and keyring and tests only synthetic credentials. Set RUNE_TEST_BIN to the extracted desktop binary to run the live smoke test against a packaged executable.
