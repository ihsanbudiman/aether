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

## Shared workspaces

To join a team, open the workspace menu and select **Connect server…**.
Paste the administrator’s **Copy both** snippet into either field, then select **Connect**.
Aether selects your unadded workspaces and immediately opens the connected workspace.
Viewers can open requests and send them immediately. Editors can also save changes and import collections.

Shared workspaces sync only allowlisted request template fields. Marked secrets cannot be shared.
Environments, marked secrets, scripts, responses, files and certificates stay on your device.
Editors use **Save** to share changes. Teammates can read values you type directly into the template, even in its history.

To run the server locally, run `docker compose up -d` from the repository root.
Open [http://localhost:8080](http://localhost:8080) and create an admin account with a username and password.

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

[More tests and packaging](docs/guide.md#build-and-test) · [Contributor guide](AGENTS.md) · [Features and limits](docs/implementation.md)
