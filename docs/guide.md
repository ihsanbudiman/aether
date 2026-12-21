# Aether API Client guide

[Quick start](../README.md) · [Installation](#install-aether) · [Requests](#make-a-request) · [Responses](#inspect-a-response) · [Credentials](#environments-and-credentials) · [Shared workspaces](#shared-workspaces) · [Shortcuts](#workspace-shortcuts) · [Collection runner](#run-a-collection) · [Protocols](#protocols) · [Import and export](#import-and-export) · [Build and test](#build-and-test) · [Releases](#publish-a-release)

## Install Aether

Find your platform on [GitHub Releases](https://github.com/ihsanbudiman/aether/releases/latest).
Choose the file that starts with `Aether-<version>-` and ends with the suffix below.
Verify the download against its matching `.sha256` file before installation.

| Platform | File suffix | Installation |
| --- | --- | --- |
| macOS on Apple silicon | `macos-arm64.dmg` | Open the disk image. Drag **Aether API Client** to **Applications**, then eject the disk image. |
| Windows x64 | `windows-x86_64-setup.exe` | Run Setup. Open **Aether API Client** from the Start menu. |
| Debian or Ubuntu amd64 | `linux-x86_64.deb` | Install the local file with your package manager. |
| Linux x86_64, user account only | `linux-x86_64.tar.xz` | Extract the archive and run `./install.sh`. |

Apple has not notarized the Mac app. It has an ad hoc signature. The Windows downloads have no publisher signature.
The macOS and Windows ZIPs contain the app and the [`rune-run` CLI](#command-line-runner).
The DMG contains only the app. Windows Setup and both Linux downloads include the CLI.
Older releases such as 0.1.1 have archives only. Extract the ZIP and move the app to Applications on macOS, or run `Aether API Client.exe` on Windows.

### Install and update on Linux

Check the [Linux dependencies](../packaging/DEPENDENCIES.md) and [archive verification steps](../packaging/README.md#1-verify-the-download-recommended).
The desktop app needs Wayland or X11 and libxkbcommon. The archive installer does not need `sudo`.
For a system installation, use `sudo apt install ./Aether-<version>-linux-x86_64.deb` with the actual filename.
To upgrade, install the newer DEB the same way. To uninstall, run `sudo apt remove aether-api-client`.
Choose one installation method to avoid duplicate launchers.

### Automatic updates

Open **Settings → Updates** to see the running version, check for updates or open the release notes.
The Mac app, Windows app and Linux `install.sh` installation check GitHub Releases at startup and every 24 hours.
Turn off **Automatic updates** to stop background checks. Choose **Check and update now** for a single check.

Aether downloads only newer stable releases and verifies the signed update metadata and archive checksum.
A green dot on Settings means an update is ready. Choose **Restart to update** or reopen Aether later. A gold dot on Settings means a newer release is available. Open **Settings → Updates** to check the download or installation status.
Save your work and finish running requests before you restart. Aether never forces a restart.

On Linux, the installer preserves your existing choice. Use `./install.sh --auto-update` to enable automatic updates again.
Linux updates the desktop and CLI together. On macOS and Windows, automatic updates replace only the desktop app.
Keep the original app name in a writable folder. On macOS, move the app to Applications before use.
DEB installations and source builds only check on request. The CLI never checks.

## Run from source

Use Rustup or mise with [Rust 1.99.1](../rust-toolchain.toml). Run this command from the project root:

```sh
cargo run --release --locked --bin desktop
```

The first build downloads Rune and the locked dependencies.
For development, use `cargo run --locked --bin desktop`. Use the release build for large collections.

| Platform | Secrets | File picker | Browser sign-in |
| --- | --- | --- | --- |
| Linux | Secret Service via `secret-tool` | Zenity | `xdg-open` |
| macOS | Keychain | `osascript` | `open` |
| Windows | Session only | Enter a path where available | Copy the sign-in URL |

On Windows, use an absolute drive path for an upload, CA bundle or client identity. The reader rejects network-share and device paths. The desktop smoke tests require Linux.

## Make a request

Aether starts in **Dark** mode with a blank GET request. On macOS, use **Command** instead of **Ctrl** for shortcuts.

1. Enter an HTTP or HTTPS URL, or paste a cURL command.
2. Choose a method. Edit **Params**, **Headers** and **Body** as needed.
3. Choose **Send** or press **Ctrl+Enter**. Check the status, headers and body in the response pane.
4. Press **Ctrl+S** to name the request and choose a collection. Use a path such as `Accounts/Users` to create a nested folder.

**New → Local example** opens a draft for `GET http://localhost:3000/users?limit=10`.
It does not start a server or send the request. Use your own server or change the URL before sending.

The response pane shows the elapsed time while a line traces the Aether logo. With reduced motion on, the logo stays still. Choose **Cancel** or press **Esc** to stop waiting. The server may already have received the request.

### Edit a request

| Control | What you can do |
| --- | --- |
| **Custom** | Enter a case-sensitive HTTP method of up to 64 characters. |
| **Params** and **Headers** | Clear a checkbox to exclude a row. Changes to query parameters also update the URL. Aether encodes variable values in query fields so a value containing `&`, `+` or `#` stays in one field. |
| **Bulk edit** | Paste parameters or headers, replace path variables and preview managed headers. |
| **Body** | Choose JSON, raw text, URL-encoded rows, multipart fields, binary files or GraphQL with JSON variables. |
| **Settings** | Set the timeout, redirects, cookies, HTTP version, proxy, CA or client identity. |

In **Body → JSON**, place the cursor on a line or select several lines. Click **//** or press **Ctrl+/** (**Cmd+/** on macOS) to comment or uncomment them. You can also type `/* ... */` around a block.

**Format** and **Save** keep comments. Sending a request or copying it as cURL omits comments and skips variables inside them. If you comment out the last item, Aether also omits the comma immediately before the comment. Quoted text such as `"https://example.test"` stays intact. Use **Raw** to send comment markers literally.

Comments remain visible in shared requests and exported Postman collections. Keep credentials in secret variables.

For multipart uploads, select **Text** or **File** in the **Type** column. Uploads have a 64 MiB limit.
The default timeout is 30 seconds. Cookies and redirects start off. Aether always verifies TLS certificates.

## Inspect a response

Click inside the response body to place a read-only cursor. Drag, double-click a word, or hold **Shift** and use the arrow keys to select text. Press **Ctrl+C** (**Cmd+C** on macOS) to copy the selection. **Ctrl+A** selects the current page. The toolbar’s **Copy** button copies the full current view across pages.

Choose **Auto**, **JSON**, **XML**, **Text**, **Hex** or **Base64** from the format menu.
Use **Find** to highlight and jump to matches across pages. The filter icon opens the JSONPath and XPath tools. Aether supports common selectors. JSONPath displays up to 1,000 matches and limits formatted output to 10 MiB. Copy is unavailable when a filter is invalid or finds no matches.
**Request changed** means you edited the draft after sending it.

Open **Timings** with **Ctrl+Shift+I** to see redirects, time to headers for each hop and body read time.
The final hop also shows the time to the first decoded body byte, if available.
**Likely reused** means Aether recently saw the same local and remote socket pair. It does not confirm connection reuse.
Aether does not report separate DNS, TCP, TLS or wire-level first-byte timings.

### Read server-sent events

The desktop shows each message as soon as the server sends its blank line. Click a row to see formatted JSON or wrapped text. **Copy data** copies the original message without the `data:` prefixes. **Copy ID** copies the full ID. Scroll through the event list or an expanded message without changing pages. The list follows new messages while you are at the bottom with no row open.

For reliable detection, serve events as `text/event-stream`. Aether can also recognize a named event in plain text when it sees both `event:` and `data:` within the preview plus a 4 KiB detection window. Once the stream starts, the request timeout no longer ends it. **Cancel** stops the stream and keeps received messages available for inspection. After a normal close, use **Text**, **Find** or **Save to file** for the full response.

There is no fixed byte or message limit for desktop event streams. Aether keeps them in memory until you clear the response, resend or close the tab. Long streams can exhaust available memory. Individual messages over 1 MiB use wrapped text instead of JSON formatting.

### Preview a PNG or CSV response

**Auto** displays static `image/png` responses up to 4 MiB, 4,096 pixels per side and 2,097,152 pixels total. Animated PNGs and some compressed metadata are unsupported. For `text/csv` and `application/csv`, Auto shows a scrollable UTF-8 table up to 256 KiB, 100 records, 32 columns, 1,000 cells and 4 KiB per field. Truncated, malformed or unsupported previews fall back to source or bytes. Choose **Text** or **Hex** to inspect the underlying response. SVG stays text; nothing is executed or fetched.

### Explore a JSON response

For complete JSON objects or arrays up to 1 MiB, choose **Explore** beside Pretty and Raw. Open a nested row to drill down, use **Up** to return, and page through 50 entries at a time. **Copy path** copies an RFC 6901 JSON Pointer (not a JSONPath expression); **Copy value** copies the value as JSON. Find and filter temporarily switch to the text view.

### Save a response

Choose **Save response** in the response toolbar. **Save to file** writes the captured body or includes the reconstructed status and headers. Choose a file or enter a new absolute path. A bodyless response defaults to including headers. **Save as example** creates a named snapshot you can reopen, export or delete under **Examples**. A linked example opens its current saved request. To delete just the example, right-click its row under the request in Collections, choose **Delete example…**, then confirm. Duplicate or rename examples and edit complete text bodies up to 1 MiB. **Clear response** removes the displayed result and keeps the request.

The **Examples** list loads in the background and shows 50 entries per page. If reading the directory fails, choose **Retry**.

To compare a response with a baseline, leave the response open in its HTTP tab, open **Examples**, select a saved example and choose **Compare**. The report compares status, header names with changed values, byte counts and the first differing byte. For complete JSON bodies up to 1 MiB each, it lists up to 80 changed JSON paths, matching arrays by index. The comparison stays in memory and does not save the current response.

Files and examples contain unencrypted response data and may contain credentials. The app never saves a response automatically. Ordinary response previews default to 10 MiB. Saved examples have a 10 MiB limit. Desktop event streams can exceed this limit. A partial export contains only the captured bytes. Use **Send ▾ → Send and download** before sending to stream a full response to a new file. Examples are stored under `examples/` in the app data directory.

## Collections and folders

Use **+** beside Collections to create a collection. Use the arrow beside a collection or folder to expand or collapse it. Click the name once or press Enter on a focused row to open its settings without expanding or collapsing the tree. Requests with saved examples have their own chevron one level deeper. Click it to show or hide those examples while keeping the current request open. Edit the title, description or Authorization and save with Ctrl+S. Open **Variables** on a collection to add plain text values that apply to its requests and subfolders. The active environment takes precedence over collection values, which take precedence over workspace defaults.

Choose **… → New folder** on any collection or folder, type the name and press Enter. Choose **… → New request** to start a draft inside that folder. Press Ctrl+S to save it to the tree.

Choose **… → Rename** to edit any row in place. Enter or clicking away commits the name. Escape cancels. **Duplicate** copies the saved content, including subfolders and their auth settings. **Move** accepts a slash-separated path. **Move to Trash…** asks for confirmation. In a local workspace, choose **Undo** to restore the saved item. In a shared workspace, Editors can choose **Undo** to restore deleted items. Open **Ctrl+K → Trash** to restore it with its original IDs, versions and linked examples. Recreate a missing parent or resolve a name conflict before restoring. **Delete permanently…** requires a second confirmation. It removes linked examples and send history. It does not erase workspace change history. Unsaved edits stay in a separate draft.

## Environments and credentials

Use the selector at the top right to switch environments. Press **Ctrl+E** to edit one. Deleting the selected environment returns you to workspace defaults. If validation fails, Aether takes you to the field that needs attention.
When names match, each level overrides the previous one: workspace defaults → collection → active environment → iteration data.

Type `{{` in the request URL to list available workspace, collection and active environment variable names. Keep typing to filter, then click a suggestion or use ↑/↓ and Enter or Tab. Escape dismisses the list. Suggestions insert a reference, never the value.

### Use a token without putting it in the request

1. Open **Environments** and set `base_url` to your API origin.
2. Add `api_token`, mark it as **Secret** and enter the token.
3. Enter `{{base_url}}/users` in the request URL.
4. Under **Authorization**, choose **Bearer** and enter `{{api_token}}`.

Aether resolves variables once per send. You can also use Basic auth or an API key in a header or query parameter.

### Production requests

For an extra check before HTTP writes, include `prod` or `production` as a separate word in the active environment name (for example, `EU-Prod`). The desktop highlights the environment and asks for confirmation on each send or collection run containing methods other than the exact uppercase names GET, HEAD, OPTIONS or TRACE. The reminder depends on the environment name. For an individual HTTP request, the prompt shows the literal origin when available. It omits URL credentials, paths and query strings and leaves variable-based destinations hidden. It does not apply to the CLI or protocol sessions.

### Inherited credentials

Click a collection or folder name and open **Authorization** to set its credentials. Use variable references for tokens, passwords, API key values and Basic usernames. Requests created in that menu default to **Inherit from parent**. Existing requests keep their original setting. In the Authorization tab, choose **Inherit from parent** to use the nearest configured folder or collection, or **No auth** to stop inheritance. **Edit in parent** opens the source shown there. Moving an inheriting request can change the credentials it sends.

Marked secrets are referenced by ID in SQLite. When the keyring is unavailable they remain in memory for the session. If a secret change could not be saved, unlock the keyring and choose **Retry** before leaving. Continuing without saving discards those edits and may leave older credentials in the keyring. Save checks common credential fields and offers to omit them from the saved copy. Other literals in URLs, bodies, descriptions, unmarked variables and custom fields are plain local data. Review imports and exports before use. Copying a response may expose sensitive server data.

### OAuth 2.0

Under request **Authorization**, choose **OAuth 2.0** for authorization code with PKCE, client credentials or a refresh token. Review the provider and redirect URI before sign-in. Applying a token stores it as a secret and sets a Bearer variable reference. If the provider issues a refresh token and lifetime, select **Remember refresh token and client credentials** and then **Refresh automatically** before applying.

Desktop HTTP sends and runner steps using that Bearer variable refresh within 30 seconds of expiry. Concurrent sends share the exchange. If refresh fails, reopen OAuth in the credential’s environment and authorize again. A 401 never triggers a retry. Leave automatic refresh off for manual refresh. The CLI never reads keyring credentials.

## Workspaces

Click the workspace name at the top left to switch workspaces, or choose **New workspace…**, **Rename workspace…** or **Delete workspace…**. Ctrl+K also finds workspaces by name. Each workspace has its own collections, environments, history, open tabs, saved examples and keyring secrets. Session cookies and protocol sessions don't carry over. Stop running requests before switching. Save or discard local edits first. The app reopens the workspace you used last. The original **Personal workspace** can be renamed but not deleted. Deleting another workspace permanently removes its local data. Aether also tries to remove its keyring entries. If that step fails, unlock the keyring and choose **Retry removal**, or choose **Leave in keyring** to keep those entries.

Workspace changes run in the background. A read-only session cannot delete a workspace or modify saved examples. After the other writer closes, select the same workspace again to reopen it.

### Shared workspaces

1. Open the workspace menu and select **Connect server…**. Enter the server URL, email and password your server admin gave you. If you have a personal API key, choose **Use API key instead** or paste the **Copy both** snippet into **Server URL**.
2. Select **Connect**. If you received a temporary password, choose a new one when prompted. On a new server, the first user can set up the administrator account here.
3. Open the workspace menu or **Connections…** to find shared collections grouped by server. To start a collection, choose **New shared collection…** and set the default role for invited members.

**Collection access.** The creator becomes the collection admin. Open **Collection access…** to invite an existing member by email, change a role or remove access. The server admin has access to every collection.

**Account.** In **Settings → Account**, choose a server to change your password, create a personal API key or revoke keys and desktop sessions. Copy each new key when it appears. You can also sign in to the server’s web console at `/admin/` to manage your account.

Aether uses the system keyring where available. All server API keys share one keyring item, so the keyring asks at most once per launch however many servers you connect, and the keys stay in memory for that session. Keys saved by earlier versions move into the shared item the first time they are used. If you cancel or deny the keyring prompt, servers stop syncing without asking again until you click **Sync now** or connect again. On Windows or without a keyring, enter the key again after restart. To replace a key, use **Connect server…** with the same server and account. Aether verifies the server identity when you connect.

**Viewers and Editors.** Viewers can open any request, change fields locally in the tab and select **Send**. They can also run collections, gRPC requests and WebSocket sessions immediately. Saving changes and collection mutations such as create, rename, move, delete or import require Editor access. Editors use **Save** (**Ctrl+S**, or **Command+S** on macOS), import collections directly into the shared workspace and can choose **Undo** to restore deleted items.

**Shared data.** Shared items sync only allowlisted template fields. Environments, marked secrets, scripts, responses, files and certificates stay on the device. Marked secrets cannot be shared. Each changed Save stays separate. A confirmed rename, move, restore or deletion also goes to the team. Use variable references for credentials. Review literal values before you save: other members can read them in the template and in history. Binary bodies and file parts cannot be shared.

**Sync status.** The toolbar stays **Synced** during routine background checks. Select refresh to check now. **Syncing…** appears during manual refresh and uploads. **Pending** counts saves awaiting confirmation. If the connection fails, **Sync paused** stays visible during retries. Open **Connections…** for details.

**Editing during sync.** Updates refresh clean tabs. Aether keeps your draft, selection and unrelated folder settings open while you edit. If your request changes, **Reload latest** replaces your draft with the current saved version. When you save, choose **Overwrite with mine**, **Reload latest** or **Cancel**. If a teammate deleted the request, choose **Restore mine** or **Cancel**. An update that arrives while the Save dialog is open keeps the name and folder you typed and asks when you confirm. If both of you edited the same folder settings, save or close those settings before syncing again.

**Review team changes.** A **Review** label marks items that need your approval before sending, fetching a schema, starting a protocol session or running a collection. **Connections…** shows the count. Aether checks new requests, folder moves, authorization, destinations, methods, headers and protocol metadata. It also checks changes to bodies and messages that use variables. A rename, timeout or plain text body edit alone does not trigger review. Separate query rows do not trigger review unless the URL also changes.

Scroll through the changes, then choose **Trust** and repeat the action. Trust applies on this device. Both Viewers and Editors can review. If your draft differs from the saved request, the dialog distinguishes the two. Collection runs use saved versions of existing requests. **Cancel** keeps your edits and leaves the review pending. A newer change to an item under review requires a fresh review.

Aether treats the initial workspace contents as trusted when you join. Check destinations before using local credentials. Review markers do not travel through plain text, cURL or exports. Change history uses display names to identify your own revisions, so two members with the same display name can look like one author.

**Offline work.** You can open a cached copy while offline. Each changed save keeps its own revision. Aether can upload several consecutive saves in one sync and retries connected workspaces even when Personal is open. Typing and draft recovery stay local. Use **Recover drafts** to open a private copy. A server can remove access or pause writes when you reconnect.

**Conflicts.** Open **Connections…** and choose **Review…** beside the conflict. Compare the original, your edit and the server copy. **Use server** keeps the edit only in local history. **Keep mine** applies that edit to the current server version. **Edit JSON…** lets you edit the result. Confirm each pending save separately. Other independent requests continue to sync. Only Editors can resolve conflicts.

**Disconnect.** Open **Connections…** to see your role and sync state. Choose **Disconnect…** to remove a collection’s synced copy from this device. Aether switches to Personal if the collection was open. Choose **Sign out…** to disconnect the server account. Manually issued API keys stay active until you or the server admin revoke them.

**Administration.** Use the server website at `/admin` to manage members, roles, keys and workspaces. See [server setup](../server/DEPLOY.md) and [admin recovery](../server/ADMIN.md). The desktop and CLI builds do not require PostgreSQL, Node.js or a running server.

### Change history

Choose **Ctrl+K → Change history**. **On this device** includes local changes, even in Personal. **Team history** shows the changes that the server accepted. Compare saved requests or open an older version as a private draft. Saving the draft adds a change. It does not rewrite earlier history.

History lasts for the life of the workspace. It is separate from optional send history. Clearing Trash or disabling send history does not erase saved changes. Changes to private settings, variables and examples have local metadata only. Aether makes a backup before it upgrades an older workspace database. The upgrade cannot recover versions that older releases already removed.

### Request versions

Right-click a saved request and choose **Versions…**, or use **Ctrl+K → Request versions**. Use **Older** and **Newer** to compare each version with the current saved definition. **Restore as draft** opens a separate, unsaved copy without replacing any existing tab or sending a request.

Request versions show changed explicit saves. Use **Change history** to find renames, moves and deleted requests. An unchanged save adds no version.

### Recover interrupted edits

Aether checkpoints changed request tabs in the workspace database after 0.8 seconds of inactivity or about every five seconds during continuous editing. After an unexpected exit choose **Restore as draft** to open an independent, unsaved copy or **Discard draft** to remove it. Close the prompt to decide later under **Ctrl+K → Recover drafts**. Restoring never overwrites or sends a request. Saving or explicitly discarding a tab clears its checkpoint.

Recovery includes editable request templates, not responses, sessions, collection settings or uncommitted modal edits. Common credential fields and inactive values can be omitted; review the restored copy before use. Other literal text, including message bodies and scripts, is plain local data. Use variable references rather than typing secrets into requests.

## Workspace shortcuts

| Shortcut | Action |
| --- | --- |
| **Ctrl+K** | Search commands, saved requests, folders, environments and workspaces |
| **Ctrl+T** / **Ctrl+W** | Open a new request / close the current tab |
| **Ctrl+Shift+T** | Reopen a recently closed saved request |
| **Ctrl+L** | Focus the URL or gRPC endpoint |
| **Ctrl+Enter** | Send a request or start a collection run |
| **Ctrl+/** | Toggle comments on the current or selected lines in a JSON request body |
| **Ctrl+S** | Save changes |
| **Ctrl+F** / **Ctrl+Shift+I** | Search the response / show timings |
| **Ctrl+B** | Show or hide the sidebar |
| **Ctrl+E** / **Ctrl+I** | Edit environments / import data |
| **Ctrl+R** | Open the collection runner |
| **Ctrl+J** | Open the GraphQL schema tools |
| **Esc** | Dismiss a panel, restore the split view or cancel a send |

Drag tabs to reorder them. Scroll the tab strip to see more tabs. Middle-click a tab to close it.
A gold dot indicates unsaved changes. Use **History** to revisit requests or the terminal icon to see session metadata.

Drag a divider to resize a pane. Double-click it to reset the size.
Choose **Expand** beside **Save** to fill the pane with the editor. **Restore** or **Send** brings the response pane back.

Drag a request or folder to move it. Use the checkmark in the filter field to select several requests.
Search for **Undo organization change** to reverse the last move, rename or deletion in this session.
Check inherited credentials after a move.

### Change settings

Open the gear in the toolbar or search for **Settings** with **Ctrl+K**.
Choose **Save changes** to apply workspace preferences. Theme and update controls act immediately.

| Section | Controls |
| --- | --- |
| **General** | Reopen saved tabs or start with a blank request. Turning off send history clears its entries when you save. |
| **Appearance** | Choose the theme, editor font and size, and collection row spacing. |
| **Requests** | Set the workspace timeout. Choose the HTTP version, redirects and cookies for new requests. Existing requests keep their own options. |
| **Responses** | Choose the initial format, wrap long lines and limit new HTTP previews to 1, 5 or 10 MiB. Full downloads and live streams keep their own behavior. |
| **Updates** | Manage [automatic updates](#automatic-updates) for the desktop app. |

### Choose an appearance

Open **Settings → Appearance** or search for `Appearance` with **Ctrl+K**.
Choose **Dark** (default), **Light** or **System**. Aether applies the change immediately across workspaces.
It stores your choice in `appearance.json` in the app data directory.

On Linux, **System** follows the XDG Settings portal. A “no preference” result selects Light.
If the portal is unavailable, Rune checks local preferences and uses Dark as a last resort.

## Run a collection

Open a collection or folder, then **Run**, press **Ctrl+R** or choose the runner icon in the left rail. The runner opens in its own tab, so a run continues while you work in other tabs. Review selected requests, choose iterations, add optional JSON or UTF-8 CSV data rows and set expectations. Run sequentially, cancel, rerun or save a JSON report. Enabled cookies share the desktop session. The runner uses saved versions of existing requests and labels unsaved drafts.

Each JSON data row must have unique variable names after trimming whitespace. A duplicate stops the run before any request is sent. CSV requires unique column names in the first row and consistent row widths. Double-quote fields containing commas or newlines and double embedded quotes. Desktop limits: 512 KiB, 200 rows, 100 columns and 16 KiB per cell.

On a root collection, open **Scripts** and save with Ctrl+S. Desktop sends and runs use the saved collection pre-request script, request pre-request script, request post-response script and collection post-response script, in that order. Folder scripts are not supported.

**Scripts** supports local variable assignments and a bounded subset of Postman-style tests. Use **Insert example** for syntax and **Run tests** to evaluate the current response again without resending. Script text is saved with the request as plain text. Use variable references for credentials. Imported scripts never execute. This runtime does not run arbitrary JavaScript.

### Command-line runner

`rune-run` sends real HTTP requests from a Postman Collection v2.1 JSON file.
Check the destinations first. The CLI does not read your desktop workspace or keyring.

This example runs the collection with data from `rows.json` and writes a JSON report.
The status check fails for responses outside the 200–299 range.
Without `--expect-status`, an HTTP error status alone does not fail the run.

```sh
rune-run collection.json --data rows.json --expect-status 200-299 > report.json
```

See the [CLI guide](../packaging/README.md#command-line-runner-rune-run) for options, limits and exit codes.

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

### WebSocket

Open the **New** menu and choose **WebSocket** for text and binary messages, headers and subprotocols. Each WebSocket session has its own tab. Connect, then use **Send** or Ctrl+Enter. Closing the tab ends the session.

### GraphQL

For a GraphQL HTTP request, use **Body → GraphQL** or **Ctrl+K → New GraphQL request**. Press **Ctrl+J → Fetch schema** to introspect using the HTTP settings and credentials, without running scripts or recording history. In the query, place the cursor after a field prefix and press **Ctrl+J**. Use ↑/↓ and Enter to complete a field, or **All types** to search field and argument signatures. The tab caches the schema in memory only; fetch again after endpoint or authorization changes. Requests saved in GraphQL mode reopen in that editor.

## Data and compatibility

- Aether stores `workspace.sqlite3` in `$XDG_DATA_HOME/rune-api/` or `~/.local/share/rune-api/` on Linux and macOS. On Windows, it uses `%LOCALAPPDATA%\rune-api`. Override the directory with `RUNE_API_DATA_DIR`. Additional workspaces live in `workspaces/<id>/` under that directory, and `workspaces.json` holds their names. One app instance can write to a workspace at a time. Other instances can open different workspaces.
- Saved request tabs and pane sizes reopen on startup. History stores up to 500 metadata entries. With history enabled, the most recent 30 request drafts are also available in memory for session replay. Clear history to discard those snapshots. Responses require an explicit save.
- JSON formatting and XML parsing have a 1 MiB limit. Ordinary previews capture up to 10 MiB of decoded data. [Desktop event streams](#read-server-sent-events) can exceed this limit.

### Import and export

- **Ctrl+I** accepts pasted text or files up to 8 MiB. Choose cURL, OpenAPI 3.x JSON, Postman Collection v2.1 (supported fields only) or Postman environment JSON. Review the preview and warnings before importing. The preview shows up to 50 items per page. File references require local reselection. A colliding collection name gets a separate root.
- **OpenAPI:** Preview up to 2,000 inline HTTP operations. Aether uses the first applicable server, converts path placeholders to `{{variables}}`, and imports supported query/header parameters and inline JSON examples. Set `{{base_url}}` for missing or relative servers and supply URL-encoded path values. YAML, `$ref` resolution, security configuration, callbacks, response examples and body generation from schemas are not supported. Review example data for credentials before confirming. Import does not fetch references or send requests.
- To export the selected environment, open the top-right environment menu and choose **Export Postman environment…**. Copy the JSON or save a `.postman_environment.json` file. Imports create a separate environment without switching to it. Disabled variables are skipped. Secret and recognized credential values are blank in both directions. Re-enter them in **Environments** after import.
- Click the export icon in the **Collections** sidebar heading, choose a collection, the current request or the selected environment, then click **Save to file…** or **Copy**. You can also right-click a collection, folder or request and choose **Export…**. Request export includes the active draft. **Export** on a folder or collection includes its saved subtree. Linked text examples are opt-in. Copy and Save become available once the examples finish loading. Review all bodies and unmarked variables before sharing.
- On Postman import and export, Aether withholds recognized credential values and collection variables referenced by those credentials. Unsupported authorization does not silently select inherited credentials. Review the warning list and re-enter required secrets locally.
- [Implementation notes](implementation.md) and the [current Postman checklist](postman-current.csv) track supported behavior and remaining limits.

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
- `--keyring` tests OAuth token rotation and workspace credential deletion in a disposable D-Bus session. Requires dbus-run-session, gnome-keyring-daemon and secret-tool.

To test live System changes, run `cargo build --locked --bin desktop && python3 scripts/check-appearance.py`. This uses a private D-Bus session and a simulated XDG Settings portal. It requires the UI tools above, dbus-run-session, dbus-python and PyGObject.

See [AGENTS.md](../AGENTS.md) for focused test commands and a map of the source. To test and package a Linux release:

```sh
cargo build --release --locked --bin desktop --bin rune-run
python3 scripts/check-runner.py
RUNE_TEST_BIN=target/release/desktop scripts/live-rest.sh
BUILD_DEB=1 scripts/package-linux.sh
```

Install `dpkg-dev` and `desktop-file-utils` for the DEB. Omit `BUILD_DEB=1` for the archive only.
The script writes downloads and checksums to `target/dist/`. See [installation instructions](../packaging/README.md).

The [design review](design-review/README.md) shows earlier versions of the interface, not the current theme.

The [Doop prototype](https://doop.design/c/OZpna2KnSC/proto) is preserved separately for visual comparisons. Run `cargo run --locked --bin design-demo -- --screen 1` for the fixture or `scripts/live-ui.sh` for the six design captures. This demo uses synthetic data and never sends requests.

## Publish a release

[CI](https://github.com/ihsanbudiman/aether/actions/workflows/ci.yml) runs
on pull requests and pushes to `main`. The [release workflow](../.github/workflows/release.yml)
also runs CI on the tagged commit. Use **Run workflow** in CI to download test packages without publishing.
Only stable tags matching the desktop
package version can publish. Replace `X.Y.Z` below with the new version.

1. Change `version` in `desktop/Cargo.toml` to `X.Y.Z`. Run
   `cargo update --offline -p desktop` and confirm only the desktop version
   changed in `Cargo.lock`. Commit both files with the release changes.
2. Push the tested commit to `main`, then run `git tag vX.Y.Z` and
   `git push origin vX.Y.Z` on that commit.
3. Follow the [release run](https://github.com/ihsanbudiman/aether/actions/workflows/release.yml).
   CI checks the DMG, Windows installer, DEB and all three archives.
   After all checks pass, GitHub publishes the downloads, checksums and signed update metadata.
   The `rune-api-client` copies let clients through 0.1.1 download the same signed archives.
   Never move a published tag.

The signing step requires the Ed25519 PEM private key in the repository
Actions secret `AETHER_RELEASE_KEY`. The public key lives in
[`packaging/release.pub`](../packaging/release.pub). Keep the private key out
of source control. Replacing it requires a transition release signed with
the old key or a manual reinstall for existing users.
