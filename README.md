<div align="center">

# temper

Set up, harden, and tune a fresh Linux VPS (Debian & RedHat)

[![Release](https://img.shields.io/github/v/release/MahdiAkrami01/temper?include_prereleases&style=flat-square)](https://github.com/MahdiAkrami01/temper/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/MahdiAkrami01/temper/ci.yml?branch=main&style=flat-square)](https://github.com/MahdiAkrami01/temper/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-AGPL--3.0-blue?style=flat-square)](LICENSE)
![Linux](https://img.shields.io/badge/Linux-amd64%20%7C%20arm64-informational?style=flat-square)

<img src="docs/screenshots/setup.png" alt="temper setup view" width="900">

</div>

temper prepares a fresh Linux server from one static binary and a single command. It works on Debian, Ubuntu, RHEL, Rocky Linux, AlmaLinux and Fedora. Use the full-screen tabbed server manager or run it unattended across your fleet.

> [!WARNING]
> temper is pre-1.0 software (`0.1.0-pre.N`): flags, config keys and the TUI may still change between prereleases. Every change is reversible through the manifest and backups, but test on a disposable VPS first. Stable installs should pin a specific prerelease tag instead of `latest`.

## 🚀 Quick start

```bash
curl -fsSL https://raw.githubusercontent.com/MahdiAkrami01/temper/main/scripts/run.sh | sudo sh
```

Already root? Use `wget`:

```bash
wget -qO- https://raw.githubusercontent.com/MahdiAkrami01/temper/main/scripts/run.sh | sh
```

Install the binary once, then run it anytime:

```bash
curl -fsSL https://raw.githubusercontent.com/MahdiAkrami01/temper/main/scripts/run.sh | sudo sh -s -- --install
sudo temper
sudo temper --update          # fetch, verify with SHA256SUMS and install the latest release
```

Preview without changing anything (works without root):

```bash
curl -fsSL https://raw.githubusercontent.com/MahdiAkrami01/temper/main/scripts/run.sh | sh -s -- --dry-run
```

## 💻 Supported systems

| Family | Distributions |
| --- | --- |
| Debian | Debian 12 (bookworm), Debian 13 (trixie), Ubuntu 22.04 LTS, Ubuntu 24.04 LTS |
| Red Hat | RHEL 9+, Rocky Linux 9+, AlmaLinux 9+, Fedora |

Both `amd64` and `arm64` are supported on Linux with a static musl binary. The launcher checks `SHA256SUMS` before running. A very small image with neither `curl` nor `wget` needs one package first: `apt-get update && apt-get install -y curl` or `dnf install -y curl`.

## ✨ Features

- 🌐 **Network & proxy:** APT/DNF proxy settings, shell environment and container configs, plus hostname, DNS, `/etc/hosts`, timezone, NTP and QEMU guest agent.
- 🛠️ **Packages & shell:** grouped checklist of admin tools with `[installed]` badges, `lsd` with one shared config for all users and safe shell aliases.
- ⚡ **Memory & performance:** ZRAM swap with zstd and an optional disk swapfile, a tuned profile with TCP BBR/FQ and kernel network limits, journald retention and limits.
- 🔒 **SSH & rollback guard:** admin user, sudo, SSH keys, OpenSSH hardening and a temporary auto-rollback watchdog that restores the old config if no new login succeeds.
- ♻️ **Security & updates:** firewall rules, fail2ban with incremental bans that never lock out the active SSH client, and security-only automatic updates.
- 🐳 **Containers (optional):** Docker CE, or Podman with the official Docker Compose binary.
- 📊 **Live server manager:** seven tabs for system, setup, services, network, logs, tools and about, with live CPU/RAM/disk/network telemetry and tools for Quick Host Settings, cron jobs, firewall rules, remote-IP attack monitoring, SSH logins, audit trail, disk cleanup, VPS diagnostics, revert/uninstall and self-update.

Every module is reversible. The manifest at `/etc/temper/manifest.toml` records applied modules, changed files, earliest backups and installed packages. The first backup of each modified file is preserved.

## 🛠️ Screenshots

<img src="docs/screenshots/setup.png" alt="temper setup checklist" width="900">

<img src="docs/screenshots/system.png" alt="temper live system dashboard" width="900">

## 💻 CLI & unattended mode

Every setting is an environment variable, TOML key or interactive field. Unattended changes use the same safe plan:

```bash
curl -fsSL https://raw.githubusercontent.com/MahdiAkrami01/temper/main/scripts/run.sh | sudo env \
  TEMPER_ADMIN_USER=ops \
  TEMPER_SSH_PUBKEY="$(cat ~/.ssh/id_ed25519.pub)" \
  TEMPER_SSH_PORT=2222 \
  TEMPER_SSH_PASSWORD_AUTH=no \
  TEMPER_FIREWALL_PORTS="80/tcp,443/tcp" \
  sh -s -- --unattended
```

Keep settings in a file or URL and pass `--config`:

```bash
sudo temper --unattended --config /etc/temper/fleet.conf
curl -fsSL https://raw.githubusercontent.com/MahdiAkrami01/temper/main/scripts/run.sh | sudo env TEMPER_CONFIG_URL="https://config.example.com/web.conf" sh -s -- --unattended
```

The last choices are saved in `/etc/temper/config.toml` (mode `0600`, root only); `--no-state` ignores them and `--reset-state` deletes them. Passwords and SSH public keys are never saved. Logs go to `/var/log/temper.log`; modified files are backed up under `/var/backups/temper-<timestamp>/` and tracked in `/etc/temper/manifest.toml`.

Useful commands:

```bash
sudo temper --check-update                 # compare with the latest GitHub release
sudo temper --update                       # verify and replace the installed binary
sudo temper --dry-run --cleanup            # preview safe disk cleanup
sudo temper --cleanup                      # reclaim caches, old logs, temp files and old backups
sudo temper --health                       # print the live verification report
sudo temper --confirm-ssh                  # disarm an active SSH rollback guard
sudo temper --uninstall proxy,tuned        # revert selected modules only
sudo temper --uninstall --purge-packages   # revert everything and remove temper
```

When an interactive run changes SSH configuration, temper arms a temporary watchdog before applying changes. Log in from a second terminal and the guard disarms automatically; if nothing verifies the new login before `TEMPER_SSH_ROLLBACK_TIMEOUT` (default `120s`), the previous SSH files are restored and the old port is re-allowed in the firewall. No permanent cron job or timer is left behind. Use `TEMPER_SSH_ROLLBACK=yes` to enable it in unattended runs.

Disk cleanup is conservative: it never touches running containers or named volumes, and it always preserves the earliest manifest baseline backup. `--dry-run` makes no changes.

## 📄 Documentation & license

All flags, environment variables, config formats, saved state, manifest, logging, backups, SSH rollback details, revert/uninstall behavior and keyboard shortcuts are in [docs/configuration.md](docs/configuration.md).

temper is free software under the GNU AGPL v3 or later. See [LICENSE](LICENSE) for the full text.
