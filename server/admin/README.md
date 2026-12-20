# Aether Server Admin UI

React + Vite frontend bundled into `aether-server` under `/admin/`. It talks exclusively to `/admin/api/*` on the same origin with no external CDN assets or runtime config files.

## Build and test

Requires Node.js 22.13+ or 24+. From `server/admin/`:

```sh
npm ci
npm test
npm run build
```

The production bundle is written to `dist/`. Set `AETHER_ADMIN_DIR` on `aether-server` if serving from a different path.

## Structure

- `src/pages/AuthPage.tsx` — First-run onboarding setup and sign-in (with optional 2FA step).
- `src/pages/WorkspacesPage.tsx` — Workspace CRUD and inline member overview.
- `src/pages/MembersPage.tsx` — Member management, one-step member creation with initial roles, and key actions.
- `src/pages/KeysPage.tsx` — API key inventory, status filtering and revocation.
- `src/pages/ActivityPage.tsx` — Human-readable, filterable server and sync audit log.
- `src/pages/ConfigurationPage.tsx` — Server name, desktop connection info, admin credentials, optional 2FA, and UI theme.
- `src/components/AccessModal.tsx` — Bulk `No access / Viewer / Editor` matrix editor for workspaces and members.
- `src/components/KeyModal.tsx` — API key issuance with lifetime presets and copy buttons.
