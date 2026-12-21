# Aether API Client · Postman workflow review

## Current build

The [current checklist](postman-current.csv) preserves the 508 original checks and adds **Current assessment** and **Current evidence**. Use those last two columns for the new build. The current assessment counts 186 working, 145 partial, and 177 missing checks. These are overlapping requirements drawn from the Postman desktop and platform documentation. Most verdicts come from inspecting source. A working row applies only to its named behavior.

See the [implementation and verification record](implementation.md) for the shipped scope of each roadmap item. The client now includes native protocol sessions, transfer and networking improvements, scripts and collection runs. Hosted products remain outside this local build.

## Original audit

**Baseline** — Postman desktop v12, compared with the Linux REST client built on December 13, 2026. The functional reference is Postman. The visual reference remains the compact OpenCode theme. The review covers local desktop workflows and identifies separate protocol, testing and hosted products that would require additional development.

## How to use the audit

Start with the [filterable checklist](postman-checklist.csv). Filter Assessment to Missing or Partial, select the work area and sort by priority. Each row includes a proposed acceptance check. The ID ends with the line number in the linked audit at this revision. Related workflows can cover the same capability more than once.

- [HTTP editor and response details](parity-http.md) contains 276 checks for URL editing, request bodies, headers, authentication, cookies, certificates, network settings, sending, inspecting, saving, debugging and examples.
- [Workspace details](parity-workspace.md) contains 159 checks for navigation, tabs, keyboard use, collections, ordering, environments, data safety, history, settings, transfers and snippets.
- [Protocols, automation and platform features](parity-platform.md) contains 73 checks including gRPC, GraphQL, WebSocket, scripts, runners, mocks, monitors, team workflows and developer tools.

Of the 508 checks, 166 have an implementation for the named scope, 74 have a material limitation, 263 are missing and 5 need further verification. The totals count review rows, including overlapping checks. They do not measure a percentage of Postman implemented. A Working row can be based on code inspection alone. Only the paths listed in the verification record were exercised in this pass.

The [documentation inventory](postman-v12-coverage.csv) traces 727 distinct page URLs across 134 sections of the [official v12 directory](https://learning.postman.com/latest-v-12/llms.txt). It was assembled from section indexes, with duplicate URLs assigned to the most specific listed section and broad subsystem assessments applied by topic. Use this as a cross-reference for documentation coverage. An index entry is neither an independent test nor proof that every control on a page has been inspected. Some topics describe hosted plans, installation, SDKs or administration. The feature checklists take precedence for individual behaviors.

## Baseline interactions before implementation

| Operation | Where to find it | Remaining boundary |
| --- | --- | --- |
| Open collection or folder settings | Click the name to open the workbench and reveal its contents. Click the chevron alone to browse without leaving the current editor. | Request tabs restore across sessions. Settings tabs are opened again from the tree. |
| Rename and organize | Edit the title and Save, or rename inline in the tree. Open Overview to edit the description, select a child or create a folder or request. | Manual ordering, multi-select, trash, tags and an activity feed are missing. |
| Configure inheritance | Open Authorization in a collection or folder tab. Inheriting children use the closest saved setting. No auth stops the search. Edit in parent opens the source. | Existing requests retain their previous selection. Only the supported schemes are available. |
| Store collection values | Variables on the collection tab. The selected environment overrides the collection, which overrides workspace defaults. | These are plain-text values. Put credentials in secret environment variables. External Postman collection variables and parent auth are skipped with warnings during import. |
| Save a response to disk | In the response header choose Save response, then Save to file. Choose the decoded body alone or include the status and headers. Bodyless responses include headers by default. | Requires a new absolute path. Status and headers are reconstructed. Up to 10 MiB of decoded data is retained. Partial saves cannot recover the rest. |
| Save examples and clear a response | Save as example creates a named local snapshot. Open Examples to inspect, export or delete it. Clear response removes the active result. | Snapshots contain unencrypted data. They do not contain replayable request definitions. Sharing, editing, linking to a request and mock serving remain open. |

These interactions follow the [collection workflow](https://learning.postman.com/docs/use/use-collections/manage-collections/), [configuration pages](https://learning.postman.com/docs/use/use-collections/create-collections), [authorization model](https://learning.postman.com/docs/use/send-requests/authorization/specifying-authorization-details/) and [response actions](https://learning.postman.com/docs/use/send-requests/response-data/responses/). Postman’s [examples](https://learning.postman.com/docs/use/send-requests/response-data/examples/) also preserve request information, which matters for replay and documentation.

## Implementation plan used for this build

Priorities are proposed for a local desktop API client. P0 covers blocked common tasks and data integrity. P1 covers frequent professional workflows. P2 covers narrower workflow and integration work. P3 denotes separate service or organization projects. The order below groups dependencies across the individual audits.

| Order | Work | Acceptance gate |
| --- | --- | --- |
| 1 | Fix transfer fidelity before depending on imported collections. Give collections stable IDs. Preserve empty folders, descriptions, variables, explicit No auth, inherited settings and request-linked examples. | Import a nested v2.1 fixture, rename, duplicate, export that collection alone and reimport. Compare the resulting structure and the headers actually sent. Warn about every excluded field before import. |
| 2 | Complete request composition. Add multipart text and file fields, binary uploads, structured URL-encoded rows, path variables, bulk edit, custom methods and generated-header inspection. | Compare method, repeated fields, boundaries, file bytes and disabled rows against a local echo fixture. Restart and resend after a referenced file moves. |
| 3 | Make sending predictable. Add a scoped cookie jar, redirect options, per-request timeouts and transport settings, proxy configuration, custom trust roots and client certificates. | Verify cookie domain and path isolation. Exercise a redirect across two local origins without forwarding credentials. Confirm per-request overrides leave global settings untouched. |
| 4 | Add OAuth 2.0 with PKCE, callbacks, expiry and refresh, followed by the remaining auth schemes by demand. | Complete a local test grant, restart and refresh. Confirm logs, ordinary exports and workspace snapshots contain no resolved token. |
| 5 | Improve response handling. Add send-and-download, a file picker, linked editable examples, typed previews, JSONPath and XPath, search navigation, timing breakdown and a redacted console. | Save a large response without loading it into the editor, capture empty and binary examples, and reproduce a test from a saved request and response pair. |
| 6 | Complete everyday organization. Add drag-and-drop, multi-select, duplicate conflict handling, undo, tab reorder, quick environment switch, object search and history replay. | Move a dirty subtree, switch environment, undo and restart. Confirm that drafts, IDs, order and auth sources remain consistent. |
| 7 | Build the test runtime and runner. Add pre-request and post-response scripts, results, data files, iteration controls, a CLI and automated reports. | Run a two-step collection against a local fixture with two datasets, verify one failing assertion, cancel a run and export structured results. |
| 8 | Start gRPC as a distinct protocol milestone. Prioritize service definitions and discovery, unary calls, metadata, status and trailers, then all streaming modes. Plan GraphQL and WebSocket as separate editors. | Invoke a local service using a proto and reflection. Verify cancellation, deadlines, trailers and message order. See the [gRPC checklist](parity-platform.md). |
| 9 | Evaluate hosted products separately. Mocks, scheduled monitors, collaboration, workspaces, Git, API design, cloud agents and enterprise administration require independent scope decisions. | Decide which services should run locally or connect to existing systems before adding account, permission or synchronization UI. |

## Baseline verification record

- The locked Rust workspace passed 55 tests, formatting checks and Clippy with warnings treated as errors. Coverage includes request encoding, credential rejection, scoped variables, draft preservation, persistence, binary bytes, archive validation and empty redirects.
- [The live test](../scripts/live-rest.sh) drove a native Linux window in Xvfb against a temporary loopback server and isolated database. It exercised GET, save, restart, resend, cancellation, JSON POST, inline folder rename, collection descriptions and variables, inherited Bearer, a missing token, a folder override, file export and example persistence. The same flows passed using the executable extracted from the verified release archive.
- The redirect fixture returned HTTP 301 and zero body bytes. The saved file contained the status and Location. A reopened named example showed the saved headers. The narrow layout was checked at 760 × 540 with the sidebar visible. The default test window was 1440 × 900.
- The feature review used the repository, the supplied screenshots and official documentation. This pass did not exercise a separate Postman desktop session or paid tenant side by side. Platform-level presence is inferred from the available client modules. Unverified items remain explicitly labeled. No claim of full feature parity is made.
