# Self-host the Aether Server

One Docker image contains the sync API, embedded PostgreSQL migrations and the web admin console. Local desktop workspaces do not need this server.

## 1. Prepare your server directory

Copy [server/compose.yaml](compose.yaml) to a directory on your host and create a `.env` file alongside it:

```sh
(
  set -euC
  umask 077
  {
    echo 'AETHER_IMAGE=ghcr.io/ihsanbudiman/aether-server:server-v0.1.0'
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

Open `https://sync.example.org` in your browser, create your admin account, and optionally turn on two-factor authentication under **Configuration → Two-factor authentication**.

## 4. Backups and upgrades

Back up PostgreSQL regularly (`pg_dump -U aether -d aether -Fc`) to encrypted off-host storage. Before upgrading, take a backup, update `AETHER_IMAGE` in `.env`, and run:

```sh
docker compose pull server
docker compose up -d --wait server
```

Migrations run automatically on startup. Never remove the `postgres-data` volume during an upgrade.
