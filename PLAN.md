# Native API client • Build plan

**Build status** — See the [roadmap implementation record](docs/implementation.md) for the current desktop and CLI behavior, verification and limitations. The sections below retain the original plan and decisions.

**Goal** — Open a desktop app, paste a URL or cURL command, send a request, inspect the response, and save the request for reuse across environments. The app works without an account. Local APIs remain usable without internet access.

**Proposed scope** — A single-user, Linux-first REST client in Rust and Rune. Match the supplied OpenCode Console reference in typography, contrast, spacing, and interaction density. Keep the project name, icon, and distribution identity open until packaging.

**First decision point** — After milestone 1, use the app against a real development API. Assess typing, resizing, cancellation, and readability before investing in storage or imports.

## Collection and authorization workflow review

The review uses Postman’s [collection actions](https://learning.postman.com/docs/use/use-collections/manage-collections/) and [authorization inheritance](https://learning.postman.com/docs/use/send-requests/authorization/specifying-authorization-details/) as references. Keep the existing compact Rune theme and pane layout.

| Priority | Gap found | Implementation and acceptance check |
| --- | --- | --- |
| P0 | Auth choices overlapped response text | Render dropdowns above all panes. Open them over a populated response in a narrow window and select a lower item. |
| P0 | Three dots opened a management dialog | Anchor a menu to the row. Rename in place, commit with Enter or blur, cancel with Escape. Only delete after confirmation. |
| P0 | Adding a child required entering a full path | Offer New folder and New request on both collections and folders. Verify the chosen parent and preserve the tree after restart. |
| P0 | Requests had no parent auth option | Store variable references on the parent. Use the nearest setting for inheriting children. Display its source. Verify explicit No auth with a local server. |
| P1 | Subtree operations can lose settings or drafts | Remap folder settings when moving or renaming. Duplicate saved content with independent IDs. Keep unsaved edits when deleting a saved copy. |

Collection and folder names now open workbench tabs with Overview and Authorization. Collections also have Variables. Saved responses can be exported or reopened in Examples. See the [Postman feature audit](docs/postman-parity.md) for the remaining gaps, including drag-and-drop reordering and preserving folder-level auth structure in Postman imports and exports. The current export resolves templates per request.

## 1. What ships when

| Release | What a developer can do | Estimate for one full-time Rust developer |
| --- | --- | --- |
| Working prototype • M0–M1 | Send GET and JSON POST requests, cancel them, inspect the result | 4–7 working days |
| Daily-use alpha • M2–M4 | Work in several tabs, save and organize requests, use credentials and environments, reopen history | 12–19 additional days |
| Linux beta • M5–M6 | Move supported requests between tools, use keyboard commands, install and upgrade a build | 7–12 additional days |

Total planning range is **23–38 working days**, roughly 5–8 weeks. This assumes one Linux target, no hosted services, and the compatibility limits below. Re-estimate after the prototype. The largest unknowns are native editor behavior, desktop credential storage, and import fidelity.

Defer WebSockets, gRPC, GraphQL schema tooling, OAuth browser flows, cookie jars, client certificates, collection runners, scripts, cloud sync, collaboration, and other operating systems. A plain HTTP POST can still carry a GraphQL payload.

## 2. The main workflow

1. Launch into an untitled GET tab with the URL field focused. The empty response pane shows the send shortcut. Do not contact a demo API automatically.
2. Enter `{{base_url}}/users?limit=10`. The Params grid shows one enabled row. Adding another parameter updates the URL immediately.
3. Select **Local** in the environment menu, then select **Bearer** and reference `{{api_token}}`. Missing values are listed beside the relevant fields. Block Send until the request resolves.
4. Press **Ctrl+Enter**. The Send button becomes Cancel. Keep the editor usable. Label the result with the environment and method used for this send, even if the draft changes.
5. Read the status, elapsed time, and response size. Switch between formatted JSON, raw text, and headers. A 401 or 500 still has an inspectable response.
6. Press **Ctrl+S**, name it “List users,” and save it under **Accounts / Users**. Reopen it after restart, select **Staging**, and send again without editing the template.

## 3. Interface specification

[Editable Doop canvas](https://doop.design/c/OZpna2KnSC) · [Clickable desktop prototype](https://doop.design/c/OZpna2KnSC/proto)

Keep Postman's desktop placement. Put the navigation rail and collection tree on the left. Stack the request tabs, request name and actions, URL bar, editor, and response down the right. Use the OpenCode reference for the controls, typography, fine dividers, and underlined tabs.

| Region | Proposed behavior | Rune starting point |
| --- | --- | --- |
| Toolbar | Sidebar toggle, workspace name, environment selector, command search, settings | `Toolbar`, `Select`, `IconButton` |
| Left rail and sidebar | Collections, Environments and History in the rail. Filter field, new request/folder and method labels in the adjacent tree | `SplitView`, `Sidebar`, `Tree` |
| Request tabs | Method, saved name or path, unsaved dot, close button, new tab | `TabStrip` |
| Request heading | Collection and folder breadcrumb, request name, Save and secondary actions on the right | `Toolbar`, `Button`, `IconButton` |
| Request bar | Method dropdown, expanding URL field, prominent Send/Cancel button | `Select`, `TextField`, `Button` |
| Editor | Params, Authorization, Headers, Body. Show counts for enabled rows | Editable rows composed from `TextField` and `Checkbox`, plus `CodeEditor` |
| Response | Draggable horizontal divider, status line, Body and Headers, format toggle, find and copy | `SplitPane`, `CodeView`, `FindBar`, `CopyButton` |

**Visual rules**

- Start with `rune_theme_opencode::kit(true)`, bundled Inter and IBM Plex Mono, and theme icons. Use semantic theme colors. Approximate screenshot checks are a near-black toolbar, #161616 workspace, #242424 raised controls, #363636 borders, and off-white active text.
- Use 13 px interface and payload text, 19 px code line height, 28 px tree and table rows, 34 px toolbars, 14 px main gutters and 6 px corners. Keep separators subtle. Use an underline for active sections and a visible keyboard focus outline.
- Color method labels sparingly. Always spell out methods and status codes. Use a high-contrast Send button. Reserve warning colors for errors, missing values, and risky environment changes.
- Start with a 38 px rail and 212 px sidebar. Fit the request pane to its content, up to half the available height by default, and give the remaining space to the response. Keep the timing inspector collapsed until opened. At 1440 × 900, the List users example should show all 24 JSON lines without scrolling.
- Below 980 px window width, collapse the sidebar and move secondary actions into a menu. Keep method, URL, and Send visible. Remember user resizing.
- Review the dense state with long URLs, duplicate headers, ten tabs, a narrow window, and both 100% and 150% display scaling. Compare against the supplied reference at its original size.

**Keyboard behavior** — Ctrl+T creates a tab, Ctrl+W closes it, Ctrl+L focuses the URL, Ctrl+Enter sends, Ctrl+S saves, Ctrl+K opens commands, and Ctrl+F searches the response when focused. Escape dismisses the top overlay first. Expose Cancel as a keyboard-focusable action. Prompt to save, discard, or keep editing when closing a dirty tab or quitting.

## 4. Implementation sequence and acceptance tests

### M0 • Prove Rune on the target desktop — 1–2 days

- Set up the Rust toolchain and a Cargo workspace. The inspected shell is Linux x86_64 on Omarchy. Neither cargo nor rustc was on PATH during planning. Check existing toolchain managers before installing anything.
- Start from Rune's hello example. Pin the dependency revision listed below, enable editor support, load the OpenCode theme and fonts, and commit Cargo.lock.
- Render a toolbar, sidebar, resizable panes, URL field, JSON editor, and read-only response. Verify a background result can wake the UI. Use a local fixture for this stage.

**Pass when** a clean build opens a native window, keyboard focus and clipboard work under Wayland, and a headless test renders the same layout. Confirm cursor movement, undo, selection, and scrolling with a large JSON sample. If highlighting stalls, ship plain text above a measured size threshold.

### M1 • Complete one real request — 3–5 days

- Implement HTTP(S) GET and POST, JSON input, URL validation, a configurable timeout, Send, and Cancel. Show raw response bytes as text where appropriate, formatted JSON, headers, elapsed time, and size.
- Add a loopback fixture with echo, delay, invalid JSON, empty body, and HTTP error routes. Use ephemeral ports. Make the same client usable from tests without Rune.
- Separate HTTP responses from DNS, TLS, connection, timeout, validation, and cancellation outcomes. Keep the user's draft on every error.

**Pass when** the fixture receives the exact POST body, HTTP 404 displays its body, invalid JSON falls back to raw text, and cancelling a delayed request then sending again cannot replace the new result with the old one. No UI freeze during either send.

### M2 • Build the everyday editor — 4–6 days

- Add PUT, PATCH, DELETE, HEAD, and OPTIONS. Support empty, JSON, raw text, and URL-encoded form bodies. Set a suggested Content-Type only when the user has not provided one.
- Keep query parameters and the URL synchronized. Preserve duplicate keys, blank values, order, percent escapes, and disabled rows. Treat a URL paste as a replacement of its query. Avoid rewriting untouched URL text.
- Add editable headers, per-tab state, dirty indicators, tab switching, response search and copy, and the resizable sidebar. Offer an explicit raw mode for deliberately malformed JSON.

**Pass when** two simultaneous requests finish out of order in their own tabs, an edited draft stays intact, closing a running tab cancels its work, and a fixture verifies exactly what was transmitted for repeated and escaped parameters.

### M3 • Save and reopen work — 4–6 days

- Add SQLite migrations, one default workspace, collections, nested folders, request naming, duplication, move, rename, delete with confirmation, and filtering.
- Implement the persistence filter before the first database write. Block saving known credential headers as literals. Until M4 supplies secret references, offer to omit those fields from the saved copy. Show a preview and keep the open draft unchanged. Test the filter with a synthetic secret.
- Save explicitly. Restore saved tab identifiers, selection, and pane sizes at startup. Keep unsaved drafts in memory for the first release. Do not claim crash recovery.
- Record bounded, clearable history with timestamp, request reference, method, status or error class, elapsed time, and size. Reopening a saved entry loads the current template. Unsaved entries show metadata only. Link history to a saved revision so changes are visible.

**Pass when** saved requests survive restart, duplicated requests edit independently, removing a collection requires confirmation, and an interrupted migration rolls back without losing the original data.

### M4 • Environments and credentials — 4–7 days

- Add workspace defaults and named environments. Resolve `{{name}}` once at send time, with environment values overriding workspace defaults. Validate the URL after expansion. Show unresolved names without their values.
- Support no auth, Bearer, Basic, and API key in header or query. Reject conflicting auth settings and manually supplied Authorization headers until the user chooses one.
- Store marked secrets through an OS credential store. If it is unavailable or locked, offer session-only values and explain what will be lost on exit. Keep a visible environment name next to Send.
- Extend the M3 persistence filter to cover credential references. Define redacted copies for the import and export features in M5. Copying an actual response is a separate explicit action.

**Pass when** the same saved request reaches two local servers using different credentials, switching environments during a send has no effect on that send, and a test secret cannot be found in the database, logs, history, snapshots, or default exports.

### M5 • Bring existing requests over — 4–7 days

- Parse a documented subset of cURL as data. Cover URL, method, repeated headers, and literal body flags. Never execute shell input, command substitutions, or file reads. Show unsupported flags and a preview before creating an unsaved draft.
- Import and export the supported subset of Postman Collection v2.1 JSON. Cover folders, requests, URL parameters, headers, supported bodies, and supported auth templates. Preview counts, conflicts, skipped features, and potential secrets before an atomic import.
- Export a redacted cURL command with explicit placeholders. Warn when redaction or unsupported features prevent exact replay. Ignore scripts and flag inherited auth or variables that cannot be represented faithfully.

**Pass when** supported fixture collections survive import → export → import with equivalent requests, unsupported items produce an itemized report, and cancelling a preview leaves the workspace unchanged.

### M6 • Package and test the beta — 3–5 days

- Add a searchable command palette and settings for timeout and history. Audit keyboard navigation, accessible labels, focus restoration, and error messages across all screens.
- Run headless regression tests and real desktop checks. Test cold start, large responses, slow connections, offline use, repeated sends, and database upgrades.
- Produce a Linux x86_64 archive with binary, desktop entry, icon, dependency notes, license notices, checksum, and install/uninstall instructions. Test on a clean Linux account.

**Pass when** a new user can install, run the complete workflow in section 2, upgrade without losing saved work, and remove the app with an explicit option to retain local data.

## 5. Rust architecture

Use a small Cargo workspace with four crates. Keep Rune types inside the desktop crate so tests and future integrations can execute requests independently.

| Crate | Owns | Proposed libraries |
| --- | --- | --- |
| `desktop` | Rune views, keyboard commands, tab state, dialogs, background service coordination | rune, rune-kit, rune-theme-opencode |
| `model` | Request templates, variable expansion, validation, redaction, import/export mapping | serde, serde_json, url, uuid |
| `transport` | HTTP execution, redirects, timeouts, cancellation, response limits | reqwest, Tokio, tokio-util |
| `storage` | SQLite migrations, repositories, preferences, credential-store adapter | rusqlite, OS keyring integration |

### Request lifecycle

1. The UI creates a unique run ID and snapshots the tab ID, draft revision, and selected environment. Allow one active run per tab.
2. The worker resolves variables and secret references in memory, validates the snapshot, then constructs an HTTP request. Keep resolved values out of debug output.
3. A long-lived Tokio runtime uses a reusable reqwest client. Read chunks with a limit, measure time until completion, and do JSON formatting off the UI thread. Send typed completion events back through Rune's background service mechanism.
4. Apply a completion only if the tab still exists and its active run ID matches. Mark the result as belonging to an earlier draft if the user edited during the send.
5. Cancel invalidates the run ID immediately and signals the worker. Cancellation stops waiting locally. The server may already have processed a write. Never automatically retry a failed write.
6. Persist only the allowed history metadata through a serialized database worker. A storage error must leave the response visible and provide a retry for saving.

### Proposed data model

| Record | Important fields |
| --- | --- |
| Workspace | ID, name, selected environment, preferences |
| Collection / folder | ID, workspace or collection ID, parent folder, name, sort position |
| Saved request | ID, collection, optional folder, name, versioned template JSON, revision, updated time |
| Environment / variable | Scope ID, name, literal value or opaque credential reference, secret flag |
| History entry | ID, optional saved request ID and revision, timestamp, method, outcome, duration, byte count |
| Session | Ordered saved request IDs, active tab, sidebar width, split position |

Represent query parameters and headers as ordered rows with stable IDs, enabled state, name, and value. Keep the original URL text and edit only the affected query segments. Store templates with placeholders. Keep effective credentials, in-flight state, and received bodies in memory.

## 6. Proposed defaults and boundaries

- **Network** — Allow HTTP and HTTPS. Verify TLS certificates. Start with a 30-second total timeout and manual redirect handling. Show Location and ask before following a different origin. Never forward credentials automatically across origins.
- **Payloads** — Start with a 10 MiB decoded preview cap and a 1 MiB automatic JSON formatting threshold. Above the preview cap, stop reading, label the result as truncated, and show bytes captured. Show metadata for binary data. Never render returned HTML as an active page.
- **History** — Keep the latest 500 metadata entries by default. Provide Off and Clear. Exclude URLs, headers, cookies, request and response bodies, and raw error strings.
- **Secrets** — Treat auth fields and known credential headers as sensitive. Prompt to convert literals to secret references before saving or importing. Show exactly what an export will contain. Arbitrary literals inside paths, query values, or JSON cannot be recognized reliably. Warn that unmarked saved content is plain local data.
- **Storage** — Put the database in the user's application data directory. Use transactional migrations and a backup before destructive schema changes. Never substitute plaintext disk storage for an unavailable credential store.
- **Performance** — Measure on a named reference machine in release mode. Initial targets are a usable window within two seconds, visible Send/Cancel feedback within 100 ms, and responsive typing during a 10 MiB transfer. Record actual measurements before committing to these targets.

## 7. Verification and release checklist

| Layer | Required checks |
| --- | --- |
| Model | Duplicate and encoded query keys, disabled rows, invalid URLs, escaping, missing variables, auth conflicts, redaction |
| HTTP | Echo, 204, 401, 500, redirects, slow chunks, timeout, cancel/resend, malformed JSON, oversized and binary bodies |
| Storage | Empty database, migration from prior schema, failed transaction, locked credential store, history pruning, secret scan |
| Rune headless | Keyboard-only send/save, focus order, dirty close, tab switching, narrow layout, loading, error, success, truncated response |
| Desktop | Wayland clipboard, text selection, IME input, fractional scaling, resize, keyboard focus, fresh install and upgrade |

Run formatting, Clippy, unit tests, loopback integration tests, and headless interaction tests on each change. Use synthetic data for snapshots. Review screenshot changes when updating Rune. Keep dependency upgrades separate from feature work.

**Cut order if the schedule slips** — Move Postman export, command search, and form editing to the next release, in that order. Retain the end-to-end send/save/reopen workflow, cancellation correctness, credential handling, migration tests, and visible import warnings.

## 8. Verified starting points

The following upstream sources informed the plan. The pinned revision is a candidate for M0. It has been inspected, not built in this workspace.

- [Rune at 0d44733](https://github.com/anomalyco/rune/tree/0d44733ce9b0e345f991afca745373a445ff5479) and [toolchain file](https://github.com/anomalyco/rune/blob/0d44733ce9b0e345f991afca745373a445ff5479/rust-toolchain.toml) — Rust 1.99.1 at this revision. Pin rune, rune-kit, and rune-theme-opencode to the same full revision and URL.
- [Rune dependency and headless testing guide](https://github.com/anomalyco/rune/blob/0d44733ce9b0e345f991afca745373a445ff5479/crates/rune/README.md) — mirror the root Cargo patches for winit, sctk-adwaita, parley_engine, wgpu-hal, and naga at that same revision. Recheck the patch list on each upgrade.
- [OpenCode theme](https://github.com/anomalyco/rune/blob/0d44733ce9b0e345f991afca745373a445ff5479/themes/opencode/src/lib.rs), [component exports](https://github.com/anomalyco/rune/blob/0d44733ce9b0e345f991afca745373a445ff5479/crates/rune-kit-core/src/lib.rs), and [desktop shell](https://github.com/anomalyco/rune/blob/0d44733ce9b0e345f991afca745373a445ff5479/crates/rune-kit-core/src/shell/mod.rs) — verify component behavior in the gallery before writing custom controls.
- [reqwest client configuration](https://docs.rs/reqwest/latest/reqwest/struct.ClientBuilder.html), [keyring documentation](https://docs.rs/keyring/latest/keyring/), and [Postman Collection v2.1 schema](https://schema.postman.com/collection/json/v2.1.0/draft-07/collection.json) — references for transport configuration, credential storage, and interoperability tests.
