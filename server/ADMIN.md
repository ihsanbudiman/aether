# Aether Server Administration

Each Aether server has one administrator account (email + password) for managing server settings, members, collections, and any user's API keys or desktop sessions. The server admin always has editor/admin access to every collection, including collections created by other users.

Any member can sign in to Aether Desktop with their email and password, create their own collections, invite colleagues, and manage their own personal API keys. Active members can also sign in to the web console at `/admin/` with the same email and password to use a limited member console (collections they can see, their own API keys, and their own account).

## First-time setup

1. Start the server (`docker compose up -d` locally, or follow [DEPLOY.md](DEPLOY.md) in production).
2. Open the server URL in your browser (for example `http://localhost:8080` or `https://sync.example.org`).
3. Enter a server name, admin email, optional display name, and a password (at least 8 characters), then click **Create admin account**.
4. Registration closes automatically once the first admin account exists. Aether Desktop can also complete first-run setup from **Connect server…** when the server reports `setup_required: true`.

## Sign-in and sessions

- Web console (`/admin/`): sign in with any active member's email and password (legacy deployments may still use the server admin's old username). Web sessions stay active for 7 days unless you sign out, change your password, get disabled, or an admin resets your password or revokes access. The server administrator receives the full admin console (`kind: "admin"`, optional 2FA applies only to the server admin); a normal member receives the limited member console (`kind: "member"`) and never sees 2FA prompts. Wrong password, unknown email and disabled accounts all return the same generic `Invalid email or password.` message after Argon2/dummy Argon2 work.
- Forced password change: when a member signs in with a temporary password (`must_change_password: true`), the web console shows only a password-change screen (and Sign out) until they set a new password. The server returns `403` on all other member-console endpoints until then. Changing the password revokes the member's other web sessions and desktop sessions while keeping the rotated current web session and manual API keys.
- Migration `0009_member_console_sessions.sql` ends existing web sessions once during the upgrade. If you set up the server with a username, enter it in **Email or username** and use your existing password. You can add an email under **Configuration → Admin account**.
- Desktop: sign in with your email and password from **Connect server…**. When the server admin has 2FA enabled, desktop login and admin password changes also require an authenticator or recovery code. Aether stores only the bearer session token in the OS keyring — never the password, SQLite, or `servers.json`.
- Desktop sessions do not expire until you sign out, change your password, get disabled, or an admin revokes the session. Up to 20 active desktop sessions per member are kept. Signing out disconnects desktop sessions only; manual API keys stay active until revoked.
- When a member created by an admin signs in with a temporary password (`must_change_password: true`), Aether Desktop prompts them inline to set a new password before they can open or create collections. The server enforces this with `403` on workspace/API-key management until the password is changed.
- Credential endpoints and web-console sign-in (for every member) are rate-limited per client IP (10 attempts per minute, bounding Argon2 work); IPv6 clients are grouped by /64 prefix. `/v1` attempts are charged up front and refunded only after a successful request or a path that never verifies a password, while admin console setup, login and own-password change count every attempt against the per-client budget; abandoned requests (client disconnect, database error) stay charged until the window expires. Failed logins are counted per (identifier, client IP) and cleared by a successful login; a per-member backstop shared by desktop sign-in, web-console sign-in and web password changes counts failures for every real member across all client IPs (100 failures per 15 minutes, two-bucket sliding window, atomically reserved before verification), is not cleared by success (only the reserved slot is refunded on success or a 2FA challenge), expires on its own window, and returns 429 before password verification while tripped. A tripped backstop reveals account existence: known accounts return 429 immediately while unknown identifiers return 401 after dummy Argon2, so enumerating an email costs 100 failures and locks that account for 15 minutes. Behind a reverse proxy set `AETHER_TRUSTED_PROXIES` so real client IPs come from `X-Forwarded-For`; otherwise all clients share the proxy IP.
- Sensitive account actions on the **Configuration** page (changing email/display name/password or toggling 2FA) ask for your current password.

## Optional two-factor authentication

Two-factor authentication (TOTP) is **off by default**. To turn it on—recommended when exposing the admin console publicly:

1. Open **Configuration → Two-factor authentication** and click **Enable 2FA**.
2. Confirm your current password, scan the QR code in any authenticator app (or copy the manual key), and enter the 6-digit code.
3. Save the 10 one-time recovery codes in a safe place.
4. On subsequent sign-ins, after entering your email and password, Aether prompts for your 6-digit code (or a recovery code).
5. You can disable 2FA anytime from **Configuration** by confirming your current password.

## Managing members

- **Single user:** **Members → Add member → Single user**. Enter the colleague's email, optional display name, an initial password (8–256 characters), and keep **Require password change on first sign-in** checked by default. Optionally assign initial collection access (`No access`, `Viewer`, `Editor`, defaulting to `Editor`).
- **Bulk add:** Switch to **Bulk add** and paste comma- or newline-separated emails (supports `Name <email@example.com>` and `email@example.com, Display Name`). Live validation shows valid and invalid entries. All users share one initial password and the first-sign-in password-change requirement (up to 50 users per batch). Existing emails are skipped idempotently and reported in the result summary.
- **Reset password:** Use **Reset password** on any member to set a new temporary password and force a change at next sign-in. This revokes their desktop sessions and API keys. The server administrator's email and password cannot be changed from **Members**; use **Configuration → Admin account** with current-password step-up instead.
- **Disable / enable:** Disabling a member immediately revokes all their keys and sessions. The server administrator cannot be disabled.
- **Self-service password change:** Any user can change their own password in Aether Desktop → **Settings → Account → Change password…** (or via `POST /v1/account/password`). The admin can also change their own email, display name, or password in **Configuration**.

## Member console

Normal members who sign in at `/admin/` see only three navigation items:

- **Workspaces:** collections they can see under the `/v1` rules (owned, invited, or all non-archived collections for the server admin), with their effective role and whether they are the collection admin. They can create a collection (name + default access Viewer/Editor; creator becomes collection admin/owner). For collections where they are collection admin they can rename, change default access, and open **Access** to invite an existing user by email (choosing Viewer or Editor, pre-selected to the collection's default access) and set each invited user's access to No access / Viewer / Editor or remove access. Members whose stored role inherits the collection default are shown with their effective role selected; saving writes an explicit role. Inviting an email with no active user shows `No user with that email. Ask your server admin to add them.` The collection owner and server administrator rows are read-only. Collection admins cannot archive or restore collections; only the server admin can.
- **API keys:** only their own keys and desktop sessions. They can create a key with optional label and 1–365 day expiry (or no expiry; two-active-key cap with a 15-minute handover for the older key) and revoke their own keys. Another user's key returns `404`.
- **Account:** read-only display name, email and Server URL; change own password; choose the UI theme (client-side only). Server name, admin account email/username, 2FA and other server configuration are not shown or reachable.

Authorization for all member-console collection/access/key actions reuses the same domain code paths and `/v1` rules (owner/collection-admin checks, server-admin override, archived collections, disabled members). The server enforces that admin-only endpoints return `403` (`Administrator access required.`) for member sessions regardless of the UI.

## Collections, ownership and access

In the codebase and API, collections are stored as `workspaces` rows.

- **Create:** Any signed-in user can create a collection from **Workspace menu → New shared collection…** or **Connections → New collection…**, choosing its name and default access for invited members (`Viewer` or `Editor`). The creator becomes the collection admin/owner.
- **Default access:** The collection admin can change `Default access` between `Viewer` and `Editor` in **Collection access…**. Invited members with no explicit override follow this default dynamically.
- **Invite by email:** From **Collection access…**, enter an active member's email and choose `Viewer` or `Editor` (pre-selected to the collection's default access). Invited collections appear for the member in the Workspace switcher (grouped under the server origin) and in **Connections** on the next poll.
- **Per-user roles:** In **Collection access…**, each invited member can be set to `No access`, `Viewer`, or `Editor`. Members inheriting the collection default display their effective role (`Viewer` or `Editor`). The owner and server administrators are shown read-only as `Owner (Editor)` / `Server admin (Editor)`.
- **Server admin access:** The server admin sees every non-archived collection with full editor/admin access, even without being invited.
- **Admin web console:** **Workspaces** shows owner and default access and lets the server admin create/edit collections and manage access across all members. Archived collections are hidden from desktop sync (`404`).
- **Viewer vs Editor:** Viewers can open, send requests, run collections and inspect history. Editors can also save changes, import collections and resolve conflicts.

## API keys (self-service and admin)

- **Self-service (normal flow):** Each user manages their own keys in Aether Desktop → **Settings → Account**. They can list their keys and desktop sessions, **Create API key…** with an optional label and optional 1–365 day expiry (blank = never expires), copy the full `<id>.<secret>` token once with a clear “you won't see this again” note, and **Revoke** any of their own keys.
- Secrets are shown once and are never stored in SQLite, `servers.json`, logs, activity rows, or list responses.
- Active manual API keys per member are capped at two. Creating a new key while one is active shortens the older key to a 15-minute handover window; with two active keys the server returns `409`.
- **Session tokens:** Desktop login sessions are stored with `kind = 'session'` and are listed clearly as **Desktop session** so they can be distinguished from manual **API key** entries.
- **Admin console:** The **API keys** page still lets the server admin see and revoke any user's keys and desktop sessions, and optionally issue a key for a member. The normal flow is self-service in Aether Desktop.

## Activity and configuration

- **Activity:** Filter the 500 most recent server and sync events by search text, member, workspace or UTC date. Member-initiated workspace/access/password actions resolve to the member's display name.
- **Configuration:** Edit the live server display name, copy the Server URL and Instance ID, update admin email/display name/password, manage optional 2FA, and choose the UI theme (`System`, `Dark`, `Light`).

## Browser API (`/admin/api`)

All admin endpoints live under `/admin/api` on the same origin. `GET /session` establishes or reuses the `aether_admin` session cookie (`HttpOnly`, `SameSite=Strict`, plus `Secure` over HTTPS) and returns the session-bound `csrf` token. Every `POST` requires JSON, the session cookie, a matching `Origin` header and `X-CSRF-Token`.

Access column legend: **Public** = works with the anonymous session cookie; **Authenticated** = any authenticated admin or member web session (member sessions still get `403` while `must_change_password` is true); **Admin only** = `403 Administrator access required.` for member sessions. Every non-GET/HEAD request requires the session cookie, `X-CSRF-Token` and matching `Origin`. All routes return `401` when unauthenticated, expired, or called with an `Authorization` header.

| Route | Access | Purpose |
| --- | --- | --- |
| `GET /session` | Public | Session status, `setup_required`, `authenticated`, `kind` (`"admin"`, `"member"` or `null`), `is_server_admin`, `must_change_password`, `member_id`, `display_name`, `username`, `email`, `server_name`, and `csrf` token. |
| `POST /setup` | Public (first run) | One-time admin creation (`{ email, name?, password, server_name? }`; legacy `username` accepted). |
| `POST /login` | Public (anonymous) | Sign in any active member (`{ email | username, password, otp? }`). Server admin gets `kind: "admin"` (2FA prompt when enabled and `otp` omitted); normal members get `kind: "member"` without 2FA. Returns `{}` and rotates the cookie. |
| `POST /logout` | Authenticated | End current session (including while a password change is required) and clear cookie. |
| `GET /state` | Admin only | Dashboard snapshot (`server` including email/display name, `workspaces` with owner/default role, `members` without password hashes, `memberships` with nullable role, `keys` with kind/label/created/expires/revoked/last-used but never verifiers, `activity`). |
| `POST /workspaces` | Admin only | Create or edit a workspace (`{ id?, name, archived?, default_role? }`). New workspaces record the admin as owner. |
| `POST /members` | Admin only | Add or update a member (`{ id?, name?, email?, password?, must_change_password?, disabled? }`). Passwords are hashed outside the DB transaction; resetting a password forces a change and revokes the member's web and desktop sessions; disabling revokes web sessions and all keys. |
| `POST /members/bulk` | Admin only | Create 1–50 users with one shared initial password (`{ users: [{ email, name? }], initial_password, must_change_password? }`). Existing emails are skipped; returns `{ created, skipped }`. |
| `POST /access` | Admin only | Update single `{ member_id, workspace_id, role }` or batch `{ updates: [...] }` memberships. `role` is `viewer`, `editor`, `"default"` (inherit workspace default) or `null` (remove). Owner/server-admin rows are protected (`409`). |
| `POST /keys` | Admin only | Issue or replace a member's manual API key (`{ member_id, days }`). Only manual `api_key` rows count toward the two-key overlap cap. |
| `POST /revoke` | Admin only | Revoke any API key or desktop session (`{ id }`). |
| `POST /settings` | Admin only | Update persisted server display name (`{ server_name }`). |
| `POST /account` | Admin only | Update admin email, display name, legacy username, and/or password (requires `current_password`). |
| `POST /account/2fa/start` | Admin only | Generate a pending TOTP secret (requires `current_password`). |
| `POST /account/2fa/enable` | Admin only | Verify 6-digit TOTP code and enable 2FA, returning 10 recovery codes. |
| `POST /account/2fa/disable` | Admin only | Disable 2FA (requires `current_password`). |
| `GET /me/state` | Authenticated | Member console snapshot: `server` (`name`, `public_url`, `api_version`), `member` (`id`, `name`, `email`, `is_server_admin`, `must_change_password`), visible `workspaces` (effective role, default role, `is_admin`, owner) and caller's own `keys`. |
| `POST /me/password` | Authenticated (allowed while change required) | Change own password (`{ current_password, new_password, otp? }`). Wrong current password → `422`; revokes other web sessions and own desktop sessions, rotates current cookie/CSRF, clears `must_change_password`; returns `{ must_change_password: false }`. Server-admin 2FA requires `otp`. |
| `POST /me/workspaces` | Authenticated | Create a collection (`{ name, default_role: "viewer" | "editor" }`); creator becomes collection admin/owner. `201`. |
| `POST /me/workspaces/{workspace}` | Authenticated (collection admin) | Rename or change default access (`{ name?, default_role? }`; `archived` is rejected). `403` invited non-admin, `404` uninvited/archived. |
| `GET /me/workspaces/{workspace}/members` | Authenticated (collection admin) | Collection access list (active server admin, owner, invited active members only; never a full directory). |
| `POST /me/workspaces/{workspace}/members` | Authenticated (collection admin) | Invite an active user by email (`{ email, role?: "viewer" | "editor" | null }`). Unknown or disabled email → `404 No user with that email. Ask your server admin to add them.` Owner/server admin protected and duplicate invite → `409`. |
| `POST /me/workspaces/{workspace}/members/{member_id}/role` | Authenticated (collection admin) | Set role override (`{ role: "viewer" | "editor" | null }`; `null` = default). Owner/server admin protected → `409`; missing member → `404`. |
| `POST /me/workspaces/{workspace}/members/{member_id}/remove` | Authenticated (collection admin) | Remove an invited member (`{}`). Owner/server admin protected → `409`. |
| `POST /me/keys` | Authenticated | Create own manual API key (`{ label?, days?: 1..=365 | null }`). `201` returns the token once; two-active-key cap → `409`. |
| `POST /me/keys/revoke` | Authenticated | Revoke one of the caller's own keys or desktop sessions (`{ id }`). Another user's key → `404 API key not found.` |

See [README.md](README.md) for the desktop `/v1/*` API route table.
