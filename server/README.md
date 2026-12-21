# Aether Workspace Server

One `aether-server` process serves both the web admin console (`/admin/`) and the desktop sync API (`/v1/*`). Local desktop workspaces do not require this server.

## Quick start (local)

From the repository root:

```sh
docker compose up -d
```

Open [http://localhost:8080](http://localhost:8080). Enter a server name, admin email, display name (optional) and password, then click **Create admin account**. Registration closes permanently after the first admin is created. Aether Desktop can also complete this first-run setup from **Connect server…** when `GET /v1/info` reports `setup_required: true`.

Teammates connect Aether Desktop with the server URL, their email and password. On first sign-in with an admin-issued temporary password they choose a new password. Any active member can also sign in at `/admin/` with the same email and password: the server administrator gets the full console, while a normal member gets a limited console for their visible collections, their own API keys and their own account/password. A member with a temporary password must change it in the web console before seeing anything else. Each user can also create, label and revoke their own personal API keys in **Settings → Account**; admins can still issue or revoke keys for any member from `/admin/`.

For production self-hosting over HTTPS, see [DEPLOY.md](DEPLOY.md) and [server/compose.yaml](compose.yaml).

## Configuration

| Variable | Required | Default | Purpose |
| --- | --- | --- | --- |
| `DATABASE_URL` | Yes | — | PostgreSQL connection URL. |
| `AETHER_PUBLIC_URL` | Recommended in production | Auto-detected from request `Host` | External HTTPS origin (or `http://localhost:<port>` locally) pinned for CSRF/origin checks and shown in Admin → Configuration. Also accepts `AETHER_PUBLIC_ORIGIN`. |
| `AETHER_SERVER_NAME` | No | `Aether` | Initial server display name (editable anytime in Admin → Configuration). |
| `AETHER_LISTEN` | No | `127.0.0.1:8080` | Bind address (the Docker image sets `0.0.0.0:8080`). |
| `AETHER_ADMIN_DIR` | No | `server/admin/dist` | Directory containing the built admin frontend. |
| `AETHER_TRUSTED_PROXIES` | No | empty | Comma-separated IP addresses and/or CIDRs of reverse proxies whose `X-Forwarded-For` header is trusted to identify the client IP. Empty means always use the socket peer. |

The server runs embedded SQLx migrations automatically before accepting traffic.

Credential endpoints (`/v1/auth/login`, `/v1/auth/setup`, `/v1/account/password`, `/admin/api/me/password`) and the admin console login (server administrator and normal members) are rate-limited per client IP (10 attempts per minute, bounding Argon2 work). On `/v1`, each attempt is charged before verification and refunded only after a successful request or a path that never verifies a password (for example a `two_factor_required` challenge or setup success), so failed attempts consume the budget; abandoned requests (client disconnect, database error) keep their charge until the window expires. The admin console setup, login and password change count every attempt against the per-client IP budget; their failure and backstop reservations are charged up front and refunded only after a verified-correct password or a path that never verifies one, while abandoned attempts stay charged until the window expires. Login failures are also counted per normalized identifier **and** client IP (10 failures per minute, checked before verification and cleared by a successful login), so one client cannot lock another client or the server admin out of signing in. A per-member account backstop, shared by desktop sign-in, admin-console sign-in and web password changes and keyed by member ID, uses a two-bucket sliding-window approximation and reserves a slot atomically before verification; it counts failures for every real member (not only the server administrator) across all client IPs (100 failures per 15 minutes). A successful login or a `two_factor_required` challenge gives back only its reserved slot, not the account's other failures, and the backstop expires on its own window. Unknown emails, disabled members and members without a password run a dummy Argon2 verification and receive the same generic `401` message. Per-IP limiter keys normalize IPv6 clients to their /64 prefix (IPv4-mapped IPv6 stays IPv4), so a /64 shares one budget. While tripped, sign-in for that account returns 429 before password verification. The backstop is the only remaining way to block a single account and requires many failures; bounded limiter tables evict entries below their cap first (lowest count, then oldest) and only evict tripped entries when all are tripped. A tripped backstop reveals that an account exists: known accounts return 429 immediately, while unknown identifiers return 401 after a dummy Argon2 verification. Enumerating an email therefore costs 100 failures and locks that account for 15 minutes. Behind a reverse proxy, set `AETHER_TRUSTED_PROXIES` to the proxy's IP/CIDR and make the proxy overwrite or append `X-Forwarded-For`. Walking from the right and skipping trusted proxies, the server takes the first untrusted, well-formed address; junk to its left is ignored, and a malformed entry reached before finding one falls back to the socket peer. Otherwise `X-Forwarded-For` is ignored entirely and all clients share the proxy's socket IP; configure proxy-level rate limiting or per-client connection limits if you cannot use trusted proxies.

## Build and test

Run from the repository root:

```sh
cargo fmt --manifest-path server/Cargo.toml --check
cargo clippy --locked --manifest-path server/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path server/Cargo.toml
```

To build and test the admin frontend:

```sh
cd server/admin
npm ci
npm test
npm run build
```

## HTTP interface

- `/` redirects to `/admin/`.
- `/admin/` and `/admin/api/*` serve the browser admin console using `HttpOnly`, `SameSite=Strict` session cookies (`Secure` on HTTPS) and session-bound `X-CSRF-Token` headers. Any active member can sign in there: the server administrator gets the full console (with optional 2FA), and normal members get the limited member console. Desktop API keys are rejected on admin routes, and admin-only endpoints return `403` for member sessions.
- `GET /v1/info` is public and returns the server's `instance_id`, live `name`, supported API versions and `setup_required`.
- `POST /v1/auth/setup` and `POST /v1/auth/login` are public credential endpoints (rate-limited per client IP) and return a desktop session token (`<id>.<secret>`).
- All other `/v1/*` routes require `Authorization: Bearer <id>.<secret>` for an active, unexpired API key or session belonging to an enabled member. Cookies and query-string keys are rejected.
- While `must_change_password` is true, only `/v1/auth/logout`, `/v1/account/password` and `GET /v1/workspaces` succeed; workspace sync/create/manage and `/v1/account/keys*` return `403`.

| Route under `/v1` | Result |
| --- | --- |
| `GET /info` | Instance ID, display name, API versions and setup state. |
| `POST /auth/setup` | First-run admin setup with email + password; returns a session token. |
| `POST /auth/login` | Email + password sign-in; when server-admin 2FA is enabled, include `otp` (authenticator or recovery code). Returns a session token. |
| `POST /auth/logout` | Revoke the caller's current desktop session token; manual API keys are unaffected. |
| `POST /account/password` | Change the caller's password (revokes other sessions); server-admin 2FA requires `otp`. |
| `GET /account/keys` | List the caller's own keys and sessions (never verifiers/secrets). |
| `POST /account/keys` | Create a personal `api_key` with optional label and 1–365 day expiry; returns the token once. |
| `DELETE /account/keys/{id}` | Revoke one of the caller's own keys (`404` for another user's key). |
| `GET /workspaces` | Caller's ID/name/email plus visible collections, effective role, admin flag, default role and owner. |
| `POST /workspaces` | Create a collection (`{ name, default_role }`); creator becomes collection admin. |
| `PATCH /workspaces/{id}` | Rename a collection or change its `default_role` (collection admin). |
| `GET /workspaces/{id}/members` | Collection access list (collection admin). |
| `POST /workspaces/{id}/members` | Invite an active user by email with optional role override. |
| `PATCH /workspaces/{id}/members/{memberId}` | Set or clear (`null` = default) a user's role override. |
| `DELETE /workspaces/{id}/members/{memberId}` | Remove an invited member. |
| `GET /workspaces/{id}` | Full workspace snapshot with revision and items (including deletion markers). |
| `GET /workspaces/{id}/items/{itemId}` | Single item version, author and timestamp. |
| `GET /workspaces/{id}/revisions?before=42&limit=20` | Revision history, newest first (1–100). |
| `GET /workspaces/{id}/revisions/{revision}` | One historical revision. |
| `PUT` / `PATCH` / `DELETE /workspaces/{id}/items/{itemId}` | Conditional item writes (`If-None-Match: *` for create, `If-Match: "<version>"` for update/restore/delete). |

Authorization for a collection: the server admin and the collection owner always see it with `editor`/`is_admin: true`; an invited member gets their explicit override or the collection `default_role`; everyone else receives `404`.

See [ADMIN.md](ADMIN.md) for admin console workflows and [DEPLOY.md](DEPLOY.md) for production deployment and backups.
