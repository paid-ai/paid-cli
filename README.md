# Paid CLI

The command line for [Paid](https://paid.ai), the monetization platform for AI agents: design pricing, track costs, and show value.

## Install

macOS and Linux:

```bash
curl -fsSL https://cli.paid.ai/install.sh | sh
```

Windows (PowerShell):

```powershell
irm https://cli.paid.ai/install.ps1 | iex
```

Or with npm: `npm install -g @paid-ai/cli`.

The installers put `paid` in `~/.paid/bin` (`%LOCALAPPDATA%\Paid\bin` on Windows) and add it to your PATH. Set `PAID_VERSION=1.3.0` for a particular version, `PAID_INSTALL_DIR` for another folder, or `PAID_NO_MODIFY_PATH=1` to leave your PATH alone. To uninstall, delete that folder.

Update with `paid update`. At a terminal the CLI checks npm for a new version once a day; `PAID_NO_UPDATE_CHECK=1` turns that off.

Builds: macOS (Apple silicon and Intel), Linux (x64 and arm64, any distribution) and Windows (x64), each a single native binary.

## Use

```bash
paid login                  # sign in with your browser, for the organizations you choose
paid --help                 # every command
paid customers list -p      # customers, as a table
```

Documentation: [docs.paid.ai](https://docs.paid.ai).

## This repository

This is a read-only mirror of the CLI's source, which lives in Paid's monorepo; each change there syncs here, and releases are built here. Please report bugs and ideas as [issues](https://github.com/paid-ai/paid-cli/issues).

Build it with Rust (`cargo build --release`). The commands come from the OpenAPI specs in `openapi/`, compiled at build time. `cargo test` and `npx vitest run` (after `npm install`) run its tests.

MIT licensed.
