# Aether API Client

Aether is a desktop app for testing APIs on Linux, macOS and Windows.
Send HTTP and GraphQL requests, read live events, or connect to gRPC and WebSocket servers.
You can work locally without an account.

[Download Aether](https://github.com/ihsanbudiman/aether/releases/latest) · [User guide](docs/guide.md) · [Build and test](#build-and-test)

![Aether showing a GET request and its JSON response](docs/aether-dark.png)

## Install Aether

Choose a file from [GitHub Releases](https://github.com/ihsanbudiman/aether/releases/latest).
Check its SHA-256 checksum against the matching `.sha256` file before you install it.

| Platform | File ends in | What to do |
| --- | --- | --- |
| macOS (Apple silicon) | `macos-arm64.dmg` | Open the disk image. Drag **Aether API Client** to **Applications**. |
| Windows (x64) | `windows-x86_64-setup.exe` | Run the installer. |
| Debian or Ubuntu (amd64) | `linux-x86_64.deb` | Install the file with your package manager. |
| Linux (x86_64, no sudo) | `linux-x86_64.tar.xz` | Extract the archive and run `./install.sh`. |

Apple has not notarized the macOS app. The Windows installer has no publisher signature.
See [Linux dependencies](packaging/DEPENDENCIES.md) and [update options](docs/guide.md#automatic-updates).

## Make a request

1. Enter your API URL or paste a cURL command.
2. Choose the HTTP method. Add parameters, headers or a body if needed.
3. Select **Send**. Check the status, headers and body in the response pane.
4. Press **Ctrl+S** to save the request in a collection.

On macOS, use **Command** instead of **Ctrl**.

**Need a token?** Mark it as **Secret** in **Environments**.
Use a reference such as `{{api_token}}` in **Authorization**.
[See the token example](docs/guide.md#use-a-token-without-putting-it-in-the-request).

## Workspace shortcuts

| Shortcut | Action |
| --- | --- |
| **Ctrl+K** | Find a command, request or workspace |
| **Ctrl+Enter** | Send the request |
| **Ctrl+I** | [Import cURL, OpenAPI or Postman data](docs/guide.md#import-and-export) |
| **Ctrl+R** | [Run a collection](docs/guide.md#run-a-collection) |

[All shortcuts](docs/guide.md#workspace-shortcuts) · [Response tools](docs/guide.md#inspect-a-response) · [Command-line runner](docs/guide.md#command-line-runner)

## Shared collections

To join a team, open the workspace menu and select **Connect server…**, enter the server URL and your email and password, then select **Connect**. On a brand-new server, the first user can complete first-run setup (admin email + password) from the same dialog. If an administrator gave you a temporary password, Aether asks you to choose a new password before opening collections. The administrator’s legacy **Copy both** snippet can still be pasted into the Server URL field (or the API key field) to switch to API-key sign-in.

Any signed-in user can create a collection and becomes its collection admin, choosing whether invited members default to **Viewer** or **Editor**. Collection admins invite colleagues by email from **Collection access…** and can set per-user overrides or remove access. The server administrator always has access to every collection. Invited collections appear under the server in the workspace switcher and **Connections**; viewers can open requests and send them immediately, while editors can also save changes and import collections.

**Settings → Account** lists your connected servers, lets you change your password, and manages your own personal API keys per server. Create a key with an optional label and expiry, copy the token once (it is never stored or shown again), and revoke keys or desktop sessions you no longer use.

Shared collections sync only allowlisted request template fields. Marked secrets cannot be shared.
Environments, marked secrets, scripts, responses, files and certificates stay on your device.
Editors use **Save** to share changes. Teammates can read values you type directly into the template, even in its history.

To run the server locally, run `docker compose up -d` from the repository root.
Open [http://localhost:8080](http://localhost:8080) and create an admin account with an email and password.

[Server quick start](server/README.md#quick-start-local) · [Connect and resolve conflicts](docs/guide.md#shared-workspaces) · [Deploy a team server](server/DEPLOY.md)

## Build and test

### Run from source

Install [Rust 1.99.1](rust-toolchain.toml). From the project root, run:

```sh
cargo run --release --locked --bin desktop
```

The first build downloads dependencies. You do not need a workspace server.

To check formatting, run Clippy and test the app and CLI, use Bash and Python 3:

```sh
scripts/test.sh
```

Add `--ui` or `--keyring` to include the optional desktop UI and Secret Service suites.

[More tests and packaging](docs/guide.md#build-and-test) · [Contributor guide](AGENTS.md) · [Features and limits](docs/implementation.md)
