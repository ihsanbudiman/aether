# Aether API Client

A local HTTP, GraphQL, gRPC and WebSocket client for Linux x86_64 and Apple silicon Macs built in Rust with Rune. Choose System, Light or Dark appearance. It opens an empty GET request on first launch. No account or external demo service is needed.

## Install and update on Linux

Download the Linux x86_64 `.tar.xz` and matching `.sha256` from
[GitHub Releases](https://github.com/ihsanbudiman/aether/releases/latest).
[Verify and extract the archive](packaging/README.md), then run
`./install.sh` for a local install or `./install.sh --auto-update` to enable
automatic upgrades. No sudo is needed.

In **Settings**, choose **Enable auto-updates** to install newer signed
releases on launch or **Update now** for a one-time install. Restart Aether
to use the new version. The desktop and `rune-run` update together. Source
builds and the CLI itself never check for updates.

## Run

Use Rustup or mise with the pinned Rust 1.99.1 toolchain. From the project root, run the following command.

```sh
cargo run --release --locked --bin desktop
```

Use the release build for interactive use, especially when resizing panes in large collections. For development, `cargo run --locked --bin desktop` optimizes the Rune UI runtime but leaves the workspace code unoptimized.

The first build fetches Rune and the locked crates. On macOS, Aether uses Keychain for secrets, `osascript` for file dialogs and `open` for browser sign-in. The packaging scripts and UI smoke tests target Linux only.

On Linux, the desktop app uses Wayland or X11, libxkbcommon and the system CA trust store. Secret variables use Secret Service through `secret-tool`. See [Linux dependencies](packaging/DEPENDENCIES.md) for details.

## Choose an appearance

Open **Settings** (the gear at top right), or click the workspace name and look under **Appearance**. You can also press **Ctrl+K** and type `Appearance`. Selecting **System**, **Light** or **Dark** changes the whole window immediately, without saving or closing your tabs. The choice is saved separately from request settings, in `appearance.json` in the app data directory, and applies across workspaces.

Aether starts in **Dark** unless you’ve saved a different choice. System follows Linux appearance changes through the XDG Settings portal. The workspace menu shows the current result. A portal value of “no preference” means Light. When the portal is unavailable Rune checks local desktop and window preferences, falling back to Dark if none are available.

## Make a request

On a blank HTTP tab, **Start a request** offers URL entry, import and a local example. The example opens a separate GET draft for `localhost:3000` and waits for you to send it. If you try to send an empty URL, Aether highlights and focuses the field.

1. Enter a full HTTP or HTTPS URL or paste a cURL command. Select a standard method or choose **Custom** to enter a method.
2. Edit Params and Headers in the grid. The checkboxes include or exclude rows. The URL and query rows update together. **Bulk edit** accepts lists of parameters or headers, replaces path variables and previews managed headers. Body supports JSON, raw text, URL-encoded rows, multipart fields, binary files and GraphQL queries with JSON variables. For multipart fields, choose **Text** or **File** from the **Type** dropdown, including on the blank row. File uploads have a 64 MiB limit.
3. Choose Send or press Ctrl+Enter. Send becomes Cancel during a transfer. A cancellation stops this client waiting. The server may already have received a write.
4. Inspect the response status, timing, size, headers and body. Choose the preview format (Auto, JSON, XML, text, hex or Base64) from the format menu. The filter icon opens a JSONPath or XPath field; both support common selectors. A **Request changed** label means you edited the request after sending it. Find navigates matches by page. Press **Ctrl+Shift+I** or click **Timings** to open the inspector for recent timings, time to headers, body read time and followed redirect codes. Each hop shows time to complete headers, and the final hop also shows time to the first decoded body byte when present. “Likely reused” means the client recently saw the same local and remote socket pair; it is not a confirmed pool hit. DNS, TCP, TLS and wire-level first-byte timings are unavailable.
5. Press Ctrl+S to choose a name and collection the first time. Later saves update the request in place unless credentials need review. Use a slash to create nested folders, such as `Accounts/Users`. Right-click a collection, folder or saved request to move, rename, duplicate or delete it. Right-click empty space in the collection tree to create a collection or import requests. Drag the pane dividers to resize. Double-click to reset.

Middle-click a request, folder or collection tab to close it. If you have unsaved changes, you can save, discard or keep editing.

Untitled drafts use the last literal URL path segment as a display name until you rename or save them. Press **Ctrl+L** to focus the URL. Use **New** for GraphQL, gRPC or WebSocket requests, or **New → Local example** to open a GET draft without sending it. Use **History** to revisit requests and **Import** for cURL, OpenAPI or Postman data. Use **Ctrl+K** to find saved requests and commands. A gold dot on a tab indicates unsaved changes.

Hover over an icon in the compact left rail to see its action. The sidebar collapses initially below 980 px. Press Ctrl+B to hide or show it without losing your chosen width. The Params and Headers tables keep their headings visible while you scroll. Choose **Expand** beside Save to give the request editor the full pane. Press Escape or choose **Restore** to return to the split view. Sending restores the response pane automatically. The collection icon opens it. Use Ctrl+T for a new request, Ctrl+W to close a tab, Ctrl+L for the URL, Ctrl+K for commands, Ctrl+I to import, Ctrl+F to search a response and Escape to dismiss a panel or cancel a send.

## Preview a PNG or CSV response

**Auto** displays static `image/png` responses up to 4 MiB, 4,096 pixels per side and 2,097,152 pixels total. Animated PNGs and some compressed metadata are unsupported. For `text/csv` and `application/csv`, Auto shows a scrollable UTF-8 table up to 256 KiB, 100 records, 32 columns, 1,000 cells and 4 KiB per field. Truncated, malformed or unsupported previews fall back to source or bytes. Choose **Text** or **Hex** to inspect the underlying response. SVG stays text; nothing is executed or fetched.

## Explore a JSON response

For complete JSON objects or arrays up to 1 MiB, choose **Explore** beside Pretty and Raw. Open a nested row to drill down, use **Up** to return, and page through 50 entries at a time. **Copy path** copies an RFC 6901 JSON Pointer (not a JSONPath expression); **Copy value** copies the value as JSON. Find and filter temporarily switch to the text view.

## Save a response

Choose **Save response** in the response toolbar. **Save to file** writes the captured body or includes the reconstructed status and headers. Choose a file or enter a new absolute path. A bodyless response defaults to including headers. **Save as example** creates a named snapshot you can reopen, export or delete under **Examples**. A linked example opens its current saved request. To delete just the example, right-click its row under the request in Collections, choose **Delete example…**, then confirm. Duplicate or rename examples and edit complete text bodies up to 1 MiB. **Clear response** removes the displayed result and keeps the request.

To compare a response with a baseline, leave the response open in its HTTP tab, open **Examples**, select a saved example and choose **Compare**. The report compares status, header names with changed values, byte counts and the first differing byte. For complete JSON bodies up to 1 MiB each, it lists up to 80 changed JSON paths, matching arrays by index. The comparison stays in memory and does not save the current response.

Files and examples contain unencrypted response data and may contain credentials. The app never saves a response automatically. Captures stop at 10 MiB of decoded content. A partial export contains only the captured bytes. Use **Send ▾ → Send and download** before sending to stream a full response to a new file. The file picker requires Zenity. Examples are stored under `examples/` in the app data directory.

## Collections and folders

Use **+** beside Collections to create a collection. Use the arrow beside a collection or folder to expand or collapse it. Click the name once or press Enter on a focused row to open its settings without expanding or collapsing the tree. Requests with saved examples have their own chevron one level deeper. Click it to show or hide those examples while keeping the current request open. Edit the title, description or Authorization and save with Ctrl+S. Open **Variables** on a collection to add plain text values that apply to its requests and subfolders. The active environment takes precedence over collection values, which take precedence over workspace defaults.

Choose **… → New folder** on any collection or folder, type the name and press Enter. Choose **… → New request** to start a draft inside that folder. Press Ctrl+S to save it to the tree.

Choose **… → Rename** to edit any row in place. Enter or clicking away commits the name. Escape cancels. **Duplicate** copies the saved content, including subfolders and their auth settings. **Move** accepts a slash-separated path. **Move to Trash…** asks for confirmation. Choose **Undo** in the notice to restore the saved item immediately. Open **Ctrl+K → Trash** to restore it with its original IDs, versions and linked examples. Recreate a missing parent or resolve a name conflict before restoring. **Delete permanently…** requires a second confirmation and also removes versions, linked examples and associated send history. Unsaved edits stay in a separate draft.

## Environments and credentials

Type `{{` in the request URL to list available workspace, collection and active environment variable names. Keep typing to filter, then click a suggestion or use ↑/↓ and Enter or Tab. Escape dismisses the list. Suggestions insert a reference, never the value.

Open **Environments** and set variables in Workspace defaults or a named environment. Set `base_url` to your API origin and mark `api_token` as Secret. Use `{{base_url}}/users` and select Bearer in Authorization with `{{api_token}}` as the value. The selected environment takes precedence over defaults. Values are resolved once per send. Basic and API key in a header or query are also supported.

For an extra check before HTTP writes, include `prod` or `production` as a separate word in the active environment name (for example, `EU-Prod`). The desktop highlights the environment and asks for confirmation on each send or collection run containing methods other than GET, HEAD, OPTIONS or TRACE. The reminder depends on the environment name. For an individual HTTP request, the prompt shows the literal origin when available. It omits URL credentials, paths and query strings and leaves variable-based destinations hidden. It does not apply to the CLI or protocol sessions.

Click a collection or folder name and open **Authorization** to set its credentials. Use variable references for tokens, passwords, API key values and Basic usernames. Requests created in that menu default to **Inherit from parent**. Existing requests keep their original setting. In the Authorization tab, choose **Inherit from parent** to use the nearest configured folder or collection, or **No auth** to stop inheritance. **Edit in parent** opens the source shown there. Moving an inheriting request can change the credentials it sends.

Marked secrets are referenced by ID in SQLite. When the keyring is unavailable they remain in memory for the session. Save checks common credential fields and offers to omit them from the saved copy. Other literals in URLs, bodies, descriptions, unmarked variables and custom fields are plain local data. Review imports and exports before use. Copying a response may expose sensitive server data.

## Workspaces

Click the workspace name at the top left to switch workspaces, or choose **New workspace…**, **Rename workspace…** or **Delete workspace…**. Ctrl+K also finds workspaces by name. Each workspace has its own collections, environments, history, open tabs, saved examples and keyring secrets. Session cookies and protocol sessions don't carry over. Save or discard unsaved tabs and stop running requests before switching. The app reopens the workspace you used last. The original **Personal workspace** can be renamed but not deleted. Deleting another workspace permanently removes its data and secrets.

### Request versions

Right-click a saved request and choose **Versions…**, or use **Ctrl+K → Request versions**. Use **Older** and **Newer** to compare each version with the current saved definition. **Restore as draft** opens a separate, unsaved copy without replacing any existing tab or sending a request.

Aether retains the last 20 changed explicit saves per request, separate from send history. Renaming, moving and saving identical content do not create versions. Existing workspaces start recording versions on the next explicit save.

### Recover interrupted edits

Aether checkpoints changed request tabs in the workspace database after 0.8 seconds of inactivity or about every five seconds during continuous editing. After an unexpected exit choose **Restore as draft** to open an independent, unsaved copy or **Discard draft** to remove it. Close the prompt to decide later under **Ctrl+K → Recover drafts**. Restoring never overwrites or sends a request. Saving or explicitly discarding a tab clears its checkpoint.

Recovery includes editable request templates, not responses, sessions, collection settings or uncommitted modal edits. Common credential fields and inactive values can be omitted; review the restored copy before use. Other literal text, including message bodies and scripts, is plain local data. Use variable references rather than typing secrets into requests.

## Workspace shortcuts

- **Ctrl+K** searches commands and saved requests, folders and environments. Type to filter, then use the arrow keys and Enter. **Ctrl+B** toggles the sidebar. Drag request tabs to reorder them. When tabs overflow, use the mouse wheel over the tab strip, swipe horizontally, or drag the scrollbar under the tabs. **Ctrl+Shift+T** reopens a recently closed saved request.
- Drag a request or folder onto a destination folder. The checkmark in the filter field enables selection of several requests. Use **Undo** in the notice after a move, rename or deletion, or search for **Undo organization change** to reverse the last move, rename or deletion in this session. Review inherited authorization after moving between folders.
- The selector at the top right switches the active environment. **Ctrl+E** opens the editor.
- Request **Settings** controls per-request timeout, redirects, session cookies, HTTP version, proxy, CA and client identity PEM files. Cookies and redirects start off. Certificate verification stays enabled. The terminal icon opens a metadata-only session console.
- Under request **Authorization**, choose **OAuth 2.0** for authorization code with PKCE, client credentials or a refresh token. Review the provider and redirect URI before sign-in. Applying a token stores it as a secret and sets a Bearer variable reference. If the provider issues a refresh token and lifetime, select **Remember refresh token and client credentials** and then **Refresh automatically** before applying. Desktop HTTP sends and runner steps using that Bearer variable refresh within 30 seconds of expiry. Concurrent sends share the exchange. If refresh fails, reopen OAuth in the credential’s environment and authorize again. A 401 never triggers a retry. Leave automatic refresh off for manual refresh. The CLI never reads keyring credentials.

## Run a collection

Open a collection or folder, then **Run**, press **Ctrl+R** or choose the runner icon in the left rail. The runner opens in its own tab, so a run continues while you work in other tabs. Review selected requests, choose iterations, add optional JSON or UTF-8 CSV data rows and set expectations. Run sequentially, cancel, rerun or save a JSON report. Enabled cookies share the desktop session. The runner uses saved versions of existing requests and labels unsaved drafts.

CSV requires unique column names in the first row and consistent row widths. Double-quote fields containing commas or newlines and double embedded quotes. Desktop limits: 512 KiB, 200 rows, 100 columns and 16 KiB per cell.

On a root collection, open **Scripts** and save with Ctrl+S. Desktop sends and runs use the saved collection pre-request script, request pre-request script, request post-response script and collection post-response script, in that order. Folder scripts are not supported.

**Scripts** supports local variable assignments and a bounded subset of Postman-style tests. Use **Insert example** for syntax and **Run tests** to evaluate the current response again without resending. Script text is saved with the request as plain text. Use variable references for credentials. Imported scripts never execute. This runtime does not run arbitrary JavaScript.

The Linux archive includes a separate CLI. It reads Postman collection JSON and writes a JSON report to standard output. Use explicit assertions to make an HTTP status fail a run. The [CLI guide](packaging/README.md) describes its limits.

```sh
rune-run collection.json --data rows.json --expect-status 200-299 > report.json
```

## Protocols

### Make a gRPC request

1. Open the **New** menu in the tab strip and choose **gRPC request**, or press Ctrl+K and choose **New gRPC request**.
2. Enter the server address. A bare `localhost:50051`, `grpc://` or `http://` uses plaintext. Use **TLS on**, `grpcs://` or `https://` for TLS. Leave the service and method out of the address.
3. Set **Authorization** and **Metadata** if required. Choose **Discover** to use server reflection. If reflection is unavailable, choose **Import .proto** or type an absolute file path under **Service definition** and click **Load proto**.
4. Select a method. Edit **Message** as JSON or choose **Generate example** for the default fields. Press **Invoke** or Ctrl+Enter.
5. Inspect the decoded **Response**, response **Metadata** or the **Events** log. For client and bidirectional streams, use **Send** for additional messages and **End stream** to finish sending. Escape cancels an active call.

### Save a gRPC or WebSocket request

Press **Ctrl+S** to name the request and choose a collection or folder. The saved definition includes the endpoint, timeout, message template, headers or metadata, authorization choice and WebSocket encoding or gRPC proto path and fully qualified method. Reopening starts disconnected, without reading files or sending traffic. Choose **Discover** or **Load proto** to rebind a saved method by name. Connections, received frames, event logs and descriptor catalogs are never saved.

Use variable references for credentials, static header and query names, and no URL user information. Other literals, including message contents, are plain text. Check the destination prompt before sending headers, auth or variables. Save or discard edits and stop running sessions before switching workspaces. The HTTP runner skips protocol requests. Postman and cURL export require an HTTP request or HTTP-only subtree.

### WebSocket and GraphQL

Open the **New** menu and choose **WebSocket** for text and binary messages, headers and subprotocols. Each WebSocket session has its own tab. Connect, then use **Send** or Ctrl+Enter. Closing the tab ends the session. For a GraphQL HTTP request, use **Body → GraphQL** or **Ctrl+K → New GraphQL request**. Press **Ctrl+J → Fetch schema** to introspect using the HTTP settings and credentials, without running scripts or recording history. In the query, place the cursor after a field prefix and press **Ctrl+J**. Use ↑/↓ and Enter to complete a field, or **All types** to search field and argument signatures. The tab caches the schema in memory only; fetch again after endpoint or authorization changes. Requests saved in GraphQL mode reopen in that editor.

## Data and compatibility

- The database defaults to `$XDG_DATA_HOME/rune-api/workspace.sqlite3` or `~/.local/share/rune-api/workspace.sqlite3`. Override the directory with `RUNE_API_DATA_DIR`. Additional workspaces live in `workspaces/<id>/` under that directory, and `workspaces.json` holds their names. One app instance can write to a workspace at a time. Other instances can open different workspaces.
- Saved request tabs and pane sizes reopen on startup. History stores up to 500 metadata entries. With history enabled, the most recent 30 request drafts are also available in memory for session replay. Clear history to discard those snapshots. Responses require an explicit save.
- The default timeout is 30 seconds. JSON formatting and XML parsing are limited to 1 MiB. The normal decoded preview is capped at 10 MiB.
- **Ctrl+I** accepts pasted text or files up to 8 MiB. Choose cURL, OpenAPI 3.x JSON, Postman Collection v2.1 (supported fields only) or Postman environment JSON. Review the preview and warnings before importing. File references require local reselection. A colliding collection name gets a separate root.
- **OpenAPI:** Preview up to 2,000 inline HTTP operations. Aether uses the first applicable server, converts path placeholders to `{{variables}}`, and imports supported query/header parameters and inline JSON examples. Set `{{base_url}}` for missing or relative servers and supply URL-encoded path values. YAML, `$ref` resolution, security configuration, callbacks, response examples and body generation from schemas are not supported. Review example data for credentials before confirming. Import does not fetch references or send requests.
- To export the selected environment, open the top-right environment menu and choose **Export Postman environment…**. Copy the JSON or save a `.postman_environment.json` file. Imports create a separate environment without switching to it. Disabled variables are skipped. Secret and recognized credential values are blank in both directions. Re-enter them in **Environments** after import.
- Click the export icon in the **Collections** sidebar heading, choose a collection, the current request or the selected environment, then click **Save to file…** or **Copy**. You can also right-click a collection, folder or request and choose **Export…**. Request export includes the active draft. **Export** on a folder or collection includes its saved subtree. Linked text examples are opt-in. Review all bodies and unmarked variables before sharing.
- [Implementation notes](docs/implementation.md) and the [current Postman checklist](docs/postman-current.csv) track supported behavior and remaining limits.

## Measure memory on Linux

Run `python3 scripts/bench-memory.py Aether /tmp/aether.csv --pid PID` with the running client's main PID. Repeat for Postman with its main PID and a different CSV path. Use the same open tabs, payloads and window size, one client at a time. The default run waits 15 seconds and samples each process tree once per second for 30 seconds. Compare median PSS (shared pages counted proportionally), not summed RSS. For a fresh profile, replace `--pid PID` with `--launch target/release/desktop` or `--launch postman`; this closes the launched process after sampling. Check that both windows actually load. Temporary profiles do not isolate the system keyring or network.

For an idle tab benchmark, run `python3 scripts/bench-memory.py Aether /tmp/tabs-100.csv --launch target/release/desktop --tabs 100`. Vary `--tabs` from 1 to 100. The disposable collection always contains 100 synthetic GET requests; none are sent, so this excludes response bodies.

## Build and test

Run `scripts/test.sh` locally or in CI. It checks formatting, runs Clippy and the locked Rust workspace tests, then builds and tests the debug `rune-run` binary against a loopback server. The CLI tests check request order, variable and auth resolution, JSON and CSV datasets, early exit, invalid inputs and report redaction. The default suite needs Bash, Python 3 and Rust, but no display or external API.

```sh
scripts/test.sh                 # headless checks
scripts/test.sh --ui --keyring  # same checks plus both native integrations
```

Either flag can be used on its own:

- `--ui` drives the real desktop app in Light and Dark with temporary workspaces and a loopback HTTP server. It also checks that the request divider moves during a drag, saves on release and resets on double-click. Requires Xvfb, xvfb-run, xauth, xdotool and ImageMagick 7. See `target/live-rest/{light,dark}/` for captures and logs. For one theme run `scripts/live-rest.sh light` or `scripts/live-rest.sh dark`.
- `--keyring` runs the otherwise ignored OAuth test in a disposable D-Bus session. Requires dbus-run-session, gnome-keyring-daemon and secret-tool.

To test live System changes, run `cargo build --locked --bin desktop && python3 scripts/check-appearance.py`. This uses a private D-Bus session and a simulated XDG Settings portal. It requires the UI tools above, dbus-run-session, dbus-python and PyGObject.

See [AGENTS.md](AGENTS.md) for focused test commands and a map of the source. To test and package a release:

```sh
cargo build --release --locked --bin desktop --bin rune-run
python3 scripts/check-runner.py
RUNE_TEST_BIN=target/release/desktop scripts/live-rest.sh
scripts/package-linux.sh
```

The archive and checksum are written to `target/dist/`. See [installation instructions](packaging/README.md).

See the [native before and after screenshots](docs/design-review/README.md) for the request workflow in both themes.

The [Doop prototype](https://doop.design/c/OZpna2KnSC/proto) is preserved separately for visual comparisons. Run `cargo run --locked --bin design-demo -- --screen 1` for the fixture or `scripts/live-ui.sh` for the six design captures. This demo uses synthetic data and never sends requests.

## Publish a release

[CI](https://github.com/ihsanbudiman/aether/actions/workflows/ci.yml) runs
on pull requests and pushes to `main`. The [release workflow](.github/workflows/release.yml)
also runs CI on the tagged commit. Only stable tags matching the desktop
package version can publish. For example, the next patch can use the following steps.

1. Change `version` in `desktop/Cargo.toml` to `0.1.1`. Run
   `cargo update --offline -p desktop` and confirm only the desktop version
   changed in `Cargo.lock`. Commit both files with the release changes.
2. Push the tested commit to `main`, then run `git tag v0.1.1` and
   `git push origin v0.1.1` on that commit.
3. Follow the [release run](https://github.com/ihsanbudiman/aether/actions/workflows/release.yml).
   GitHub builds on Ubuntu 24.04 x86_64, checks the archive, installation,
   CLI and uninstall, and publishes the archive, checksum and signed update
   metadata after all checks pass. Never move a published tag.

The signing step requires the Ed25519 PEM private key in the repository
Actions secret `AETHER_RELEASE_KEY`. The public key lives in
[`packaging/release.pub`](packaging/release.pub). Keep the private key out
of source control. Replacing it requires a transition release signed with
the old key or a manual reinstall for existing users.
