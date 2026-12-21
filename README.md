<div align="center">

# 🛠️ temper

**Set up, harden, and tune a fresh Linux VPS** (Debian & RedHat)

[![Release](https://img.shields.io/github/v/release/MahdiAkrami01/temper?include_prereleases&style=flat-square)](https://github.com/MahdiAkrami01/temper/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/MahdiAkrami01/temper/ci.yml?branch=main&style=flat-square)](https://github.com/MahdiAkrami01/temper/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-AGPL--3.0-blue?style=flat-square)](LICENSE)
![Linux](https://img.shields.io/badge/Linux-amd64%20%7C%20arm64-informational?style=flat-square)

<img src="docs/screenshots/setup.png" alt="temper setup view" width="900">

</div>

temper prepares a fresh Linux server from one static binary and a single command. It works on Debian, Ubuntu, RHEL, Rocky Linux, AlmaLinux and Fedora. Use the framed, keyboard-first server manager or run it unattended across your fleet.

> [!WARNING]
> temper is pre-1.0 software (`0.x`): flags, config keys and the TUI may still change between prereleases. Every change is reversible through the manifest and backups, but test on a disposable VPS first. Stable installs should pin a specific prerelease tag instead of `latest`.

## 🚀 Quick start

```bash
curl -fsSL https://raw.githubusercontent.com/MahdiAkrami01/temper/main/scripts/run.sh | sudo sh
```

Install, update, unattended fleet runs, presets and every CLI flag are documented in [docs/configuration.md](docs/configuration.md).

## 🐧 Supported systems

| Family | Distributions |
| --- | --- |
| Debian | Debian 12 (bookworm), Debian 13 (trixie), Ubuntu 22.04 LTS, Ubuntu 24.04 LTS |
| Red Hat | RHEL 9+, Rocky Linux 9+, AlmaLinux 9+, Fedora |

Both `amd64` and `arm64` are supported on Linux with a static musl binary. The launcher checks `SHA256SUMS` before running. A very small image with neither `curl` nor `wget` needs one package first: `apt-get update && apt-get install -y curl` or `dnf install -y curl`.

## ✨ Features

- 🖥️ **Framed server manager:** keyboard-first sidebar with MONITOR, SYSTEM, NETWORK, SECURITY and TEMPER groups, live CPU/RAM/disk/network telemetry, mouse and wheel support, and a consistent focused-pane highlight.
- 👥 **Users & Access:** root and regular accounts, password changes over stdin, lock/unlock with lockout guards, shell picker, SSH keys with SHA256 fingerprints, group checkboxes, `visudo`-validated sudo policy and guarded account deletion.
- 📋 **Prioritized per-app Logs:** SSH/auth, kernel/OOM, firewall/fail2ban and temper/audit pinned first, then discovered systemd services, running containers and the full journal. Severity pills, live search and clean-reaping Live Follow.
- 📦 **Export / Import:** deterministic JSON, `curl + env` and `curl + base64` presets that carry the preset name and selected modules, with secrets excluded by default, diff preview on import and OSC 52 clipboard copy.
- ⚙️ **Setup & hardening:** proxy configuration, hostname/DNS/hosts/timezone/NTP, packages, ZRAM and swap, tuned profiles with TCP BBR/FQ, journald limits, SSH hardening and firewall/fail2ban. The DNS & Hosts view manages the full `systemd-resolved` configuration (DoT, DNSSEC, cache, stub listener, presets) with a `/etc/resolv.conf` fallback, live `resolvectl` status and `/etc/hosts` editing.
- 🔑 **SSH & rollback guard:** admin user, sudo, SSH keys, OpenSSH hardening and a temporary auto-rollback watchdog that restores the old config if no new login succeeds.
- 🛡️ **Security & updates:** firewall rules, fail2ban with incremental bans that never lock out the active SSH client, and security-only automatic updates.
- 🐳 **Containers (optional):** Docker CE or Podman with pasta networking, registry mirrors and the official Docker Compose binary.
- 🧰 **Operations toolkit:** incident triage (CPU steal/I/O wait, inodes, OOM history, TCP states), weighted security audit with one-key safe fixes and `--audit`, SSL/TLS certificate radar with live probing, a validated systemd service wizard and a WireGuard/VPN monitor.

## ♻️ Reversible by design

Every module is reversible. The manifest at `/etc/temper/manifest.toml` records applied modules, changed files, earliest backups and installed packages. The first backup of each modified file is preserved.

`--dry-run` previews every change without touching the system. Modified files are backed up under `/var/backups/temper-<timestamp>/`, so reverting a module restores its earliest baseline.

When an interactive run changes SSH configuration, a temporary watchdog restores the previous files and reopens the old port unless a new login is verified in time. No permanent timer or cron job is left behind.

## 📸 Screenshots

<img src="docs/screenshots/setup.png" alt="temper setup checklist" width="900">

<img src="docs/screenshots/system.png" alt="temper live system dashboard" width="900">

## 📚 Documentation

All flags, environment variables, config formats, saved state, manifest, logging, backups, SSH rollback details, revert/uninstall behavior, preset formats and keyboard shortcuts are in [docs/configuration.md](docs/configuration.md).

## 📄 License

temper is free software under the GNU AGPL v3 or later. See [LICENSE](LICENSE) for the full text.
