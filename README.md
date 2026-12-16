# Kaarrot

**Fresh PHP development.** A free, Windows-native local development environment for PHP.

Kaarrot installs and runs the servers a PHP project needs — Apache, Nginx, PHP, a database,
Redis and a mail catcher — and gives every project a pretty `https://myapp.test` address.
One desktop app, one command-line tool, no containers and no virtual machine.

## What you get

- **Real web servers.** Apache (80/443) and Nginx (8080/8443) run side by side, so
  `.htaccess` works and your site behaves the way it will in production.
- **Several PHP versions.** Install PHP 8.2 through 8.5, pick one per project, switch
  extensions on and off, and edit `php.ini` from the app.
- **Databases.** MySQL or MariaDB (PostgreSQL is in preview), with phpMyAdmin built in and
  one-click launchers for DBeaver, HeidiSQL and TablePlus.
- **Pretty URLs and HTTPS.** Each project gets a `.test` domain and a certificate from a
  local certificate authority that Kaarrot creates on your machine.
- **Mail and cache.** Mailpit catches every email your app sends; Redis is one click away.
- **Quick apps.** Start a new Laravel or WordPress project, with its database and `.env`
  wired up for you.
- **Background workers.** Keep a project's queue worker and scheduler running.
- **Node.js too.** Install Node versions and pin one per project.
- **Share a site.** Open a public tunnel to a local project through Cloudflare or ngrok.
- **A real CLI.** Everything the app does is also a `kaarrot` command, with `--json` output
  for scripts and `kaarrot doctor` to diagnose a broken setup.

Every server and tool is downloaded on demand from its official source and checked against a
pinned SHA-256 before it is installed.

## Install

The downloads are on the [Releases page](https://github.com/sudeep2003/kaarrot/releases).

**Kaarrot (app + CLI)** — `Kaarrot_<version>_x64-setup.exe`. Run the installer. It installs
the desktop app and the `kaarrot` command, and puts the command on your PATH, so it works in
any new terminal.

**CLI only** — `Kaarrot-CLI_<version>_x64-setup.exe`. The same engine without the desktop
app: run the setup and `kaarrot` works in any new terminal. Installing the desktop app later
replaces it and keeps your sites.

**CLI only, no installer** — `kaarrot-cli_<version>_x64.zip`. Unzip it to a folder you want
to keep, then from that folder:

```powershell
.\kaarrot path add-self          # put `kaarrot` on your PATH for new terminals
.\kaarrot binary available      # what can be installed
.\kaarrot binary install php-8.4
.\kaarrot doctor                # checks the setup and tells you what to run next
```

Keep the four programs in the zip together: `kaarrot` starts the others.

- **Requires** Windows 10 or 11, 64-bit.
- Kaarrot asks for administrator approval when it adds or removes a site, because that edits
  the Windows hosts file.
- Early releases are not code-signed yet, so Windows SmartScreen may warn about an unknown
  publisher.

macOS and Linux are planned. They are not available today.

## Status

Kaarrot is new. Version 0.x releases are usable day to day but still changing; expect rough
edges, and please [open an issue](https://github.com/sudeep2003/kaarrot/issues) when you hit
one. The app can tell you when a new version is out; for now you update by running the new
installer.

## Build from source

You need [Rust](https://rustup.rs), [Node.js](https://nodejs.org) 24 and the
[Tauri prerequisites for Windows](https://tauri.app/start/prerequisites/).

```bash
cd apps/kaarrot-gui
npm install
npm run tauri dev        # run the app in development
npm run tauri:release    # build the installer
```

Checks:

```bash
cargo clippy --workspace --all-targets
cargo test --workspace

cd apps/kaarrot-gui
npm run lint
npm test
```

## How it is built

One engine, many clients.

- **`crates/`** — the engine: Rust libraries for services, projects, PHP, databases,
  certificates and downloads.
- **`bin/kaarrotd`** — a background daemon that owns all state and supervises the servers.
- **`bin/kaarrot`** — the command-line client.
- **`apps/kaarrot-gui`** — the desktop app (Tauri, React, TypeScript), also a client of the
  daemon.

Windows has no PHP-FPM, so `bin/kaarrot-pool` supervises a pool of `php-cgi` workers that
both web servers share.

## License

Kaarrot is licensed under the [GNU Affero General Public License v3.0](LICENSE).