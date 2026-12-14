# Aether desktop design review

These captures compare the native Linux client at baseline `1e07590` with the updated client. Each pair uses the same synthetic workspace and theme in Xvfb. The populated workspaces contain fictional members and a loopback HTTP endpoint. The production prompt was cancelled. Only the GET ran.

| Workflow | Appearance | Original | Updated |
| --- | --- | --- | --- |
| New request | Light | [Before](start-light-before.png) | [After](start-light-after.png) |
| New request | Dark | [Before](start-dark-before.png) | [After](start-dark-after.png) |
| Saved GET and JSON response | Light | [Before](response-light-before.png) | [After](response-light-after.png) |
| Saved GET and JSON response | Dark | [Before](response-dark-before.png) | [After](response-dark-after.png) |
| Quick search | Light | [Before](commands-light-before.png) | [After](commands-light-after.png) |
| Quick search | Dark | [Before](commands-dark-before.png) | [After](commands-dark-after.png) |
| Empty URL at 760 × 540 | Light | [Before](required-light-before.png) | [After](required-light-after.png) |
| Empty URL at 760 × 540 | Dark | [Before](required-dark-before.png) | [After](required-dark-after.png) |
| Production confirmation | Dark | [Before](confirm-dark-before.png) | [After](confirm-dark-after.png) |
| Move to Trash | Light | [Before](trash-light-before.png) | [After](trash-light-after.png) |
| Immediate Undo | Light | [Before](undo-light-before.png) | [After](undo-light-after.png) |

## Decisions

The numbers refer to [RPDC’s 52 Design Principles](https://rpdc.xiaohongshu.com/52-design-principles). The review focused on decisions users make while composing, sending and organizing requests.

| Decision | RPDC entries | Application |
| --- | --- | --- |
| Where to start | 1, 9, 24, 46, 48 | A blank request offers three paths. Once a URL is present, the shortcuts give way to the send hint. Missing variables get a direct route to their editor. |
| Where to click | 8, 27, 33, 36 | The full shortcut row is clickable. The sidebar groups Save with its shortcut. Larger menu and close targets keep the original row height. |
| Which control is active | 29, 30, 32, 38 | Shared colors distinguish selected rows, focus, and primary actions in both themes. Active sections also have a heavier label and underline. HTTP methods and status codes retain their text labels. |
| How to find a command | 10, 15, 16, 44 | Quick search puts common request actions first, keeps shortcuts aligned and offers a way to clear an unsuccessful search. This order is a design choice without usage telemetry. |
| What went wrong | 14, 39, 45 | Sending an empty URL reveals and focuses the field. The warning belongs to the current tab and clears when a URL is entered. |
| Whether to proceed | 20, 23, 39 | Production confirmations keep Cancel focused. Single requests show only the literal HTTP origin when available. The confirmation never expands variables for display. |
| How to recover | 40, 42, 49 | Rename, move and Trash notices offer immediate Undo. Unsaved drafts remain open. The command palette still exposes the latest organization change after the notice disappears. |

## Verification

Run `scripts/test.sh --ui --keyring` from the project root. The native test stages a local example at both window sizes, checks the draft and empty history, then exercises a loopback request. It verifies immediate Undo against the stored request and repeats the move to test restoration after restart. The screenshots above use a separate populated fixture. For a live desktop theme change, build the debug desktop and run `python3 scripts/check-appearance.py`.
