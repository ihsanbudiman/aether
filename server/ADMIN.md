# Aether Server Administration

Each Aether server has one administrator account for managing workspaces, members, API keys, and server settings. Admin access does not grant desktop sync access. Create a member, assign workspace access and issue a personal API key. In Aether Desktop, choose **Connect server…** and paste the key dialog’s **Copy both** snippet.

## First-time setup

1. Start the server (`docker compose up -d` locally, or follow [DEPLOY.md](DEPLOY.md) in production).
2. Open the server URL in your browser (for example `http://localhost:8080` or `https://sync.example.org`).
3. Choose a server name, username and password (at least 8 characters), then click **Create admin account**.
4. Registration closes automatically once the first admin account exists.

## Sign-in and sessions

- Sign in with your username and password. Sessions stay active for 7 days unless you sign out or change your password.
- No extra confirmation prompts interrupt normal workspace, member or key management.
- Sensitive account actions on the **Configuration** page (changing password or toggling 2FA) ask for your current password.

## Optional two-factor authentication

Two-factor authentication (TOTP) is **off by default**. To turn it on—recommended when exposing the admin console publicly:

1. Open **Configuration → Two-factor authentication** and click **Enable 2FA**.
2. Confirm your current password, scan the QR code in any authenticator app (or copy the manual key), and enter the 6-digit code.
3. Save the 10 one-time recovery codes in a safe place.
4. On subsequent sign-ins, after entering your username and password, Aether prompts for your 6-digit code (or a recovery code).
5. You can disable 2FA anytime from **Configuration** by confirming your current password.

## Managing workspaces, members and API keys

- **Workspaces:** Create, rename or archive workspaces. Click **Access** on any workspace to assign `No access`, `Viewer` or `Editor` across all active members in one step. `Viewer` members can open and send requests and run collections and protocol sessions. `Editor` members can also save changes, import collections and resolve conflicts.
- **Members:** Add teammates (optionally setting their initial workspace roles right in the dialog), edit their access matrix, rename or disable them. Disabling a member immediately revokes all their API keys.
- **API keys:** Issue personal keys with a 1–365 day lifetime (presets for 7d, 30d, 90d, 1 year, or **No expiry**). Keys are displayed once with a **Copy both** button and separate copy buttons for the Server URL and the API key. Aether Desktop accepts the **Copy both** snippet in either field in **Connect server…**. Replacing an active key gives the previous key a 15-minute overlap window before expiry.
- **Activity:** Filter the 500 most recent server and sync events by search text, member, workspace or UTC date.
- **Configuration:** Edit the live server display name, copy the Server URL and Instance ID, update admin username/password, manage optional 2FA, and choose the UI theme (`System`, `Dark`, `Light`).

## Browser API (`/admin/api`)

All admin endpoints live under `/admin/api` on the same origin. `GET /session` establishes or reuses the `aether_admin` session cookie (`HttpOnly`, `SameSite=Strict`, plus `Secure` over HTTPS) and returns the session-bound `csrf` token. Every `POST` requires JSON, the session cookie, a matching `Origin` header and `X-CSRF-Token`.

| Route | Purpose |
| --- | --- |
| `GET /session` | Session status, `setup_required`, `server_name`, and `csrf` token. |
| `POST /setup` | One-time admin creation (`{ username, password, server_name? }`). |
| `POST /login` | Sign in (`{ username, password, otp? }`). Returns `401` with `mfa_required: true` when 2FA is enabled and `otp` is omitted. |
| `POST /logout` | End current session and clear cookie. |
| `GET /state` | Full dashboard snapshot (`server`, `workspaces`, `members`, `memberships`, `keys`, `activity`). |
| `POST /workspaces` | Create, rename, archive or restore a workspace. |
| `POST /members` | Add, rename, disable or enable a member. |
| `POST /access` | Update single `{ member_id, workspace_id, role }` or batch `{ updates: [...] }` memberships. |
| `POST /keys` | Issue or replace a member's API key (`{ member_id, days }`). |
| `POST /revoke` | Revoke an API key (`{ id }`). |
| `POST /settings` | Update persisted server display name (`{ server_name }`). |
| `POST /account` | Update admin username and/or password (requires `current_password`). |
| `POST /account/2fa/start` | Generate a pending TOTP secret (requires `current_password`). |
| `POST /account/2fa/enable` | Verify 6-digit TOTP code and enable 2FA, returning 10 recovery codes. |
| `POST /account/2fa/disable` | Disable 2FA (requires `current_password`). |
