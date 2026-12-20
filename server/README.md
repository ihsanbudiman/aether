# Aether Workspace Server

One `aether-server` process serves both the web admin console (`/admin/`) and the desktop sync API (`/v1/*`). Local desktop workspaces do not require this server.

## Quick start (local)

From the repository root:

```sh
docker compose up -d
```

Open [http://localhost:8080](http://localhost:8080). Enter a server name, username and password, then click **Create admin account**. Registration closes permanently after the first admin is created.

To connect Aether Desktop locally, open **Workspaces → Connect server…** and paste `http://localhost:8080` together with a member's API key (or paste **Copy both**) from `/admin/`.

For production self-hosting over HTTPS, see [DEPLOY.md](DEPLOY.md) and [server/compose.yaml](compose.yaml).

## Configuration

| Variable | Required | Default | Purpose |
| --- | --- | --- | --- |
| `DATABASE_URL` | Yes | — | PostgreSQL connection URL. |
| `AETHER_PUBLIC_URL` | Recommended in production | Auto-detected from request `Host` | External HTTPS origin (or `http://localhost:<port>` locally) pinned for CSRF/origin checks and shown in Admin → Configuration. Also accepts `AETHER_PUBLIC_ORIGIN`. |
| `AETHER_SERVER_NAME` | No | `Aether` | Initial server display name (editable anytime in Admin → Configuration). |
| `AETHER_LISTEN` | No | `127.0.0.1:8080` | Bind address (the Docker image sets `0.0.0.0:8080`). |
| `AETHER_ADMIN_DIR` | No | `server/admin/dist` | Directory containing the built admin frontend. |

The server runs embedded SQLx migrations automatically before accepting traffic.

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
- `/admin/` and `/admin/api/*` serve the browser admin console using `HttpOnly`, `SameSite=Strict` session cookies (`Secure` on HTTPS) and session-bound `X-CSRF-Token` headers. Desktop API keys are rejected on admin routes.
- `GET /v1/info` is public and returns the server's `instance_id`, live `name` and supported API versions.
- All other `/v1/*` routes require `Authorization: Bearer <id>.<secret>` for an active, unexpired API key belonging to an enabled member.

| Route under `/v1` | Result |
| --- | --- |
| `GET /info` | Instance ID, display name and API versions. |
| `GET /workspaces` | Member ID, display name and active workspace assignments. |
| `GET /workspaces/{id}` | Full workspace snapshot with revision and items (including deletion markers). |
| `GET /workspaces/{id}/items/{itemId}` | Single item version, author and timestamp. |
| `GET /workspaces/{id}/revisions?before=42&limit=20` | Revision history, newest first (1–100). |
| `GET /workspaces/{id}/revisions/{revision}` | One historical revision. |
| `PUT` / `PATCH` / `DELETE /workspaces/{id}/items/{itemId}` | Conditional item writes (`If-None-Match: *` for create, `If-Match: "<version>"` for update/restore/delete). |

See [ADMIN.md](ADMIN.md) for admin console workflows and [DEPLOY.md](DEPLOY.md) for production deployment and backups.
