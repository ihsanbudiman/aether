# Aether appearance: System, Light and Dark

Scope: the real Linux desktop client. Leave the design demo, CLI, request settings and exported data unchanged.

## Implementation and test status

Implemented in the desktop client, including an immediate selector in Settings as well as the workspace menu and command palette. Dark uses charcoal surfaces and soft gray text. Labels use regular weight (400). Headings and selected requests use medium weight (500). HTTP methods, status and syntax keep distinct colors.

- `scripts/test.sh --ui --keyring` passed, including the complete native smoke sequence in both themes. This covers startup and restart, desktop fallback without a portal, pending HTTP cancellation across a switch, and the existing compact and full-size workflows.
- `python3 scripts/check-appearance.py` passed on a private bus with simulated XDG settings, including the Settings, workspace menu and Ctrl+K controls.
- A separate loopback WebSocket check sent the same draft after switching to Dark and back to Light on one connection. Rune logged a debug warning about unkeyed siblings on connection; message delivery succeeded.
- The matrix below is a broader manual checklist, not a claim that every combination has been exercised. Real Wayland compositor behavior and every dialog at both sizes remain unverified.

## User experience

- Add **Appearance → System / Light / Dark** to the workspace menu and expose all three choices through Ctrl+K. Show a check beside the saved choice. For System, also show the current result, e.g. “System (Light)”.
- Default to Dark on first launch and on upgrade without a saved preference. Respect saved choices, including System.
- Apply changes immediately across the window, including popovers and native chrome. Keep the choice across restarts and workspace switches. Never reload a workspace or reset focus, drafts, scroll positions, responses or sessions to recolor it.

## Implementation order

1. **Define and persist the preference.** Add `Appearance` and a pure resolver in `desktop/src/appearance.rs`. Store the choice, not the resolved color, in a small app-level `appearance.json` under the data root, outside individual workspace directories. Load before first paint; serialize atomic writes off the UI thread using the persistence infrastructure. Handle unknown values or malformed files without blocking startup; report write failures without reverting the current session. Keep the preference when `desktop/src/state/workspaces.rs` replaces workspace state.
2. **Connect Linux and Rune.** Enable Rune’s `dbus` feature in `desktop/Cargo.toml`, keeping the pinned revision. Review any necessary lockfile diff separately. In `desktop/src/main.rs`, resolve System from `cx.system_dark()` on every render; explicit Light and Dark ignore OS changes. Use `App::color_scheme` and `tx.set_color_scheme` for native chrome. Use Rune’s portal subscription rather than polling. Respect its distinction between portal “no preference” (light) and no available OS/window signal (dark fallback).
3. **Build two semantic palettes.** Define the Dark palette in `desktop/src/ui.rs`. Define Light equivalents for surfaces, text, controls, focus, selection, HTTP methods, status, syntax, variables and warnings. Pass the resolved palette through rendering. Do not invert pixels or map raw hex values: `SOFT` and `CHECKED` currently share a value but have different roles. Replace the singleton `neutral_kit()` cache with kits keyed by appearance and blend mode. Remove forced `kit(true)` calls from `ui.rs`, `dialogs.rs` and `editor.rs`. Audit inline colors and cached spans throughout `desktop/src`, excluding `demo/`. Leave response image pixels untouched.
4. **Wire controls and document.** Add menu and command actions in `desktop/src/navigation.rs` and the command dispatch path. Both use the same update action. Update `README.md` and `docs/implementation.md` with defaults, persistence, Linux fallback and actual test results.

## Verification and release criteria

- **Unit tests:** cover all three choices against both system values, System → explicit → System, preference round trips, upgrade, corrupt/missing files, failed saves, rapid changes, workspace replacement and kit cache isolation. Check contrast for each real foreground/background pair: 4.5:1 for ordinary text, 3:1 for large text and essential controls/focus indicators.
- **Native automation:** extend `scripts/live-rest.sh` to seed separate disposable profiles for Light and Dark and keep separate captures. Replace dark-only brightness assumptions (notably divider detection) with relative contrast or geometry assertions. Keep wire, SQLite and exported-byte assertions. Run `scripts/test.sh --ui --keyring` with both appearances covered; use only loopback fixtures, synthetic credentials and the isolated keyring script.
- **System integration:** use a disposable D-Bus session with a controlled appearance portal. Verify both startup values, live changes in both directions, no preference, unavailable portal, explicit overrides and return to System. Verify the window repaints without mouse input. Restart and switch workspaces after each choice.
- **Visual and functional matrix:** exercise every row below in Light and Dark, then switch System live with an unsaved edit, an in-flight request and an active protocol session. Check at 1440×900 and 760×540. Verify keyboard and pointer access, hover, disabled, selected, focus, error and empty states. Capture failures and record pass/fail/blocked per row; existing smoke tests alone do not cover all features.

| Area | Workflows to exercise |
| --- | --- |
| Shell and organization | Sidebar, tabs, drag/resize, menus, shortcuts, search, workspaces, collections, folders, history, versions, recovery, Trash and undo |
| Request editor | All methods and body types, Params, Headers, bulk editing, file selection, variable completion, validation, send/cancel and downloads |
| Credentials and transport | Environment precedence, secret masking, inherited auth, OAuth, production prompt, redirects, timeout, cookies, proxy and TLS settings |
| Responses | Status and errors, timings, console, all preview formats, PNG/CSV, syntax, filters, find, JSON explorer, examples, compare and export |
| Transfer and automation | cURL, Postman and OpenAPI previews, import/export, scripts, assertions, runner data, cancellation, reruns and reports |
| Protocols | GraphQL schema and completion, gRPC discovery/proto and streaming, WebSocket text/binary, save/reopen, events and disconnects |

Release only after the regression suite and matrix pass or outstanding exceptions are explicitly documented. Confirm Dark uses the charcoal palette and switching adds no network calls, data changes beyond the preference, or unexpected prompts.
