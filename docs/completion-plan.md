# Aether API Client — remaining workflows

This document records the implementation targets and review decisions. See [implementation notes](implementation.md) for current behavior and limits.

## Verification status

Items 1–10 are implemented within the review scope below. The locked workspace, CLI integration, native UI and isolated Secret Service suites passed together with `scripts/test.sh --ui --keyring`. The desktop smoke test checks actual loopback traffic, persisted state, exported bytes and selected rendered pixels.

- **5:** Automatic refresh requires remembered refresh credentials, a provider lifetime and explicit opt-in. Tests cover concurrent desktop and runner use, cancellation, stale edits, rotation and restoration.
- **6:** Complete headers and decoded body timing are observable. Connection reuse is inferred from a recent socket pair, not confirmed by the pool. DNS, TCP, TLS and wire-level first-byte boundaries are unavailable.
- **7:** The tab-local explorer covers ordinary nested field selection, not full GraphQL parsing, validation, fragments or subscriptions.
- **8–9:** Root collection scripts and bounded CSV datasets are available. Auto preview is limited to static PNG and bounded UTF-8 CSV; other content retains existing viewers.
- **10:** Save, recovery, inspect and rerun are covered by the native gate. Ctrl+Shift+I toggles timings; Ctrl+J opens schema completion.

## A. Protect user work

1. **Persistent gRPC and WebSocket requests.** In `model`, `storage` and `desktop/src/{protocols,state,navigation}`, give protocol definitions stable IDs and collection paths. Keep old HTTP snapshots readable. Save editable connection settings, method/message templates and safe credential references, never live connections, received frames or resolved secrets. Support Ctrl+S, reopen disconnected, rename, move and dirty-close prompts. Explicitly handle unsupported types in HTTP runners and export rather than converting them to HTTP. Test old snapshots and both protocols across restart and workspace switches with no network activity.
2. **Crash recovery.** Debounce dirty-tab checkpoints on the storage worker, with a maximum interval during continuous editing. Key by workspace and tab, with saved ID and revision if present. Reject stale writes after save/discard. On restart offer restore as draft or discard, never overwrite a saved version or send. Test interrupted writes, forced exit after checkpoint, untitled tabs, missing originals, clean close and isolation.
3. **Version history.** Record changed explicit saves atomically with bounded per-request retention (initially 20). Show time and diff; restore into a draft, preserving intervening work. Keep this separate from send history. Test duplicate saves, pruning, restart and restoring an older revision.
4. **Undo, trash and restore.** Extend drag undo to rename, move and deletion. Soft-delete requests and subtrees with linked examples and versions; exclude them from runs, search and export. Restore stable IDs with explicit handling for missing parents and name collisions. Confirm permanent purge and test restart, dirty tabs, undo conflicts and orphan cleanup.

## B. Improve sending and diagnostics

5. **Automatic OAuth refresh.** Opt in per credential. Before desktop sends and runner steps, refresh near expiry once per workspace/environment/provider/credential; share concurrent work, honor cancellation and token rotation. Fail closed with manual recovery, never replay a write after a 401. Test expiry, revoked tokens, stale completions and concurrent sends against a local provider.
6. **Network timings.** Inspect transport instrumentation before changing clients. Capture measured DNS, TCP, TLS, first byte and body phases per redirect where exposed. Distinguish reused connections and unavailable metrics from zero. Preserve existing totals, TLS, proxy and redirect behavior. Check delayed loopback responses, reuse and redirects without brittle time thresholds.
7. **GraphQL explorer and completion.** Fetch bounded introspection only on user action using current HTTP settings. Scope in-memory schemas to workspace, endpoint and auth context; invalidate on changes. Browse types, fields and arguments, insert context-aware suggestions by keyboard. Test nested types, stale replies, disabled introspection and continued manual editing.

## C. Automation and presentation

8. **Collection scripts and CSV.** Reuse the bounded local grammar. Run collection pre → request pre → request post → collection post; never activate imported scripts. Share CSV parsing and limits between desktop and CLI, preserving iteration precedence and CLI script restrictions. Test quoted commas/newlines, duplicate headers, inconsistent rows, cancellation, script errors and report redaction.
9. **Advanced previews.** Add bounded image and tabular CSV previews with explicit fallback to existing text/hex for malformed, truncated or oversized content. Cap decoded pixels and cells before allocation. No active content, remote resources or implicit response persistence. Exercise corrupt and oversized fixtures.
10. **Workflow polish.** Walk through save/reopen, recover, send, inspect and rerun. Consolidate duplicate actions, show actionable errors, preserve keyboard focus and expose shortcuts. Verify at 760×540 and 1440×900 with native smoke tests and assertions on actual saved data or loopback traffic.

## Implementation decisions after Gemini review

- **1:** Add a serde-defaulted protocol payload to `model::Request` (absent means HTTP). Persist the fully qualified gRPC method name, not an index. Rebind on explicit discovery; reopening must not read proto files. Compare editable definitions for dirtiness independently of running sessions. Test switching clean vs dirty/running tabs. Preserve inherited vs explicit no-auth; never silently send credentials to a changed host. Audit dialogs, search, organize, workspace switching, HTTP sends, runner, transfer and model interchange, including sidebar export. Test HTTP exclusion and method rebinding.
- **1–2:** Validate both in the save dialog and at storage boundaries. Cover userinfo, sensitive query parameters, literal auth, multiline metadata/headers and dynamic keys. Reject unsafe saves or offer explicit omission; sanitize checkpoints automatically, discard inactive fields and flag omissions on recovery. Test stored bytes using synthetic markers.
- **2–4:** Migrate SQLite transactionally from v1 to v2 with separate checkpoint and revision tables rather than rewriting history with every snapshot. Commit saves, checkpoint clears and revision inserts together. Keep secure deletion enabled. Metadata moves need not create content versions. Hide trashed examples by request ID and purge their files via the worker.
- **5:** Desktop HTTP only, including desktop runs. Persist expiry and opt-in metadata, preserve OAuth key IDs and commit rotated credentials before removing old ones. No CLI keyring access.
- **6–7:** Keep reqwest and mark unobservable phases unavailable. Introspection honors production confirmation, skips scripts/history, bounds bytes/types/depth and uses secret-free cache keys cleared on workspace switch. Restore GraphQL editing mode.
- **8–9:** Root collection scripts only; include them in missing-variable checks. Never import executable scripts. Use a bounded CSV parser with per-client limits, no cell values in errors and CLI end-to-end redaction tests. Start with supported PNG decoding; SVG remains text. Avoid incidental lockfile changes.
- Update `scripts/live-rest.sh` alongside layout changes. Run `--ui` for items 1–4 and 10, disposable `--keyring` for item 5 and extend `scripts/check-runner.py` for item 8.

## Gates for every change

- Keep I/O off the UI thread. Scope completions to the original workspace, tab and attempt. Reuse a single safe persistence projection across saves, recovery, revisions and trash; test synthetic secret markers against stored bytes, logs and reports. Never persist response bodies without explicit saving.
- Add owning-crate regression tests and update README, implementation notes and applicable parity evidence only for verified behavior. Use locked builds. Run `scripts/test.sh` at integration gates and `scripts/test.sh --ui --keyring` for native and credential changes in disposable environments. Record skipped checks and remaining limitations.
