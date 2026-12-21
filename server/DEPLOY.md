# Self-host the Aether Server

One Docker image contains the sync API, embedded PostgreSQL migrations and the web admin console. Local desktop workspaces do not need this server.

## 1. Prepare your server directory

Copy [server/compose.yaml](compose.yaml) to a directory on your host and create a `.env` file alongside it:

```sh
(
  set -euC
  umask 077
  {
    echo 'AETHER_IMAGE=ghcr.io/ihsanbudiman/aether-server:server-v0.1.1'
    echo 'AETHER_PUBLIC_URL=https://sync.example.org'
    echo 'AETHER_SERVER_NAME=Aether'
    echo "POSTGRES_PASSWORD=$(openssl rand -hex 32)"
  } > .env
)
```

To build from source instead of pulling a prebuilt image, run from the repository root:

```sh
docker build --file server/Dockerfile --tag aether-server:local .
```

Then set `AETHER_IMAGE=aether-server:local` in `.env`.

## 2. Start the stack

```sh
docker compose up -d --wait
docker compose ps
```

PostgreSQL stays on an internal Docker network without any published port. `aether-server` binds to `127.0.0.1:8080` on the host, ready for your reverse proxy.

## 3. Put HTTPS in front (Caddy example)

```caddyfile
sync.example.org {
    header Strict-Transport-Security "max-age=31536000"
    reverse_proxy 127.0.0.1:8080
}
```

When using a reverse proxy, add `AETHER_TRUSTED_PROXIES=<proxy source IP or CIDR>` to `.env` (comma-separated IPs/CIDRs are allowed) and restart the server so credential rate limiting sees real client IPs. The value is the address the server sees as its socket peer, not the client address: with the Caddy example on the host and Docker port publishing, find the gateway address with `docker network inspect <compose-network>` (or use the proxy container's network CIDR), while a proxy sharing the host network namespace connects from `127.0.0.1`. Have the proxy overwrite or append `X-Forwarded-For` (Caddy does this by default) rather than forwarding an untrusted client-supplied header. Do not trust proxies you do not control, because the server uses the rightmost untrusted, well-formed `X-Forwarded-For` hop only when the socket peer is in `AETHER_TRUSTED_PROXIES`. Without `AETHER_TRUSTED_PROXIES`, `X-Forwarded-For` is ignored and all clients share the proxy's socket IP.

Open `https://sync.example.org` in your browser, create your admin account with an email and password, and optionally turn on two-factor authentication under **Configuration → Two-factor authentication**. Teammates then connect Aether Desktop with the server URL and their email and password (or create their own personal API keys in **Settings → Account**); the server admin has access to every collection.

## 4. Backups and upgrades

Back up PostgreSQL regularly (`pg_dump -U aether -d aether -Fc`) to encrypted off-host storage. Before upgrading, take a backup, update `AETHER_IMAGE` in `.env`, and run:

```sh
docker compose pull server
docker compose up -d --wait server
```

Migrations run automatically on startup. Never remove the `postgres-data` volume during an upgrade.

When upgrading from `server-v0.1.0`, expect to sign in to the web console again. The new member console links web sessions to individual accounts, so the migration ends previous web sessions. Existing API keys and collection access carry over.
