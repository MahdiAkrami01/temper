<div align="center">

# temper

Set up, harden, and tune a fresh Linux VPS (Debian & RedHat)

[![Release](https://img.shields.io/github/v/release/MahdiAkrami01/temper?style=flat-square)](https://github.com/MahdiAkrami01/temper/releases/latest)
[![CI](https://img.shields.io/github/actions/workflow/status/MahdiAkrami01/temper/ci.yml?branch=main&style=flat-square)](https://github.com/MahdiAkrami01/temper/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-AGPL--3.0-blue?style=flat-square)](LICENSE)
![Linux](https://img.shields.io/badge/Linux-amd64%20%7C%20arm64-informational?style=flat-square)

<img src="docs/screenshots/setup.png" alt="temper tabbed setup view" width="900">

</div>

One static binary for Debian 12/13, Ubuntu 22.04/24.04+ and RHEL 9+, AlmaLinux 9+, Rocky Linux 9+ and Fedora. Use the full-screen tabbed interface or run unattended across your fleet.

## 🚀 Quick start
```bash
curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sudo sh
```
Already root and using `wget`:
```bash
wget -qO- https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sh
```
Very small image with neither `curl` nor `wget`:
```bash
apt-get update && apt-get install -y curl    # Debian / Ubuntu
dnf install -y curl                          # RHEL / Rocky / Alma / Fedora
```
Preview without changing anything (works without root):
```bash
curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sh -s -- --dry-run
```
## 🌐 Proxy on/off
```bash
curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sudo sh -s -- --proxy-on
curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sudo sh -s -- --proxy-on socks5h://host:1080
curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sudo sh -s -- --proxy-off
```
`--proxy-off` removes the managed proxy configuration and keeps the URL saved for later.

## ✨ What it sets up

- 🌐 **Proxy:** APT, DNF, shell environment, container runtime and proxychains4, saved on disk or for this run only.
- ✨ **System:** updates, timezone, NTP, hostname, UTF-8 locale and the QEMU guest agent on KVM/Proxmox.
- 🛠️ **Packages & tools:** common admin tools, `lsd` with one shared config for all users and safe shell aliases.
- ⚡ **Memory:** ZRAM swap with zstd (`zram-generator`, `zram-tools` or a small systemd unit) and an optional disk swapfile.
- 🚀 **Tuned:** a tuned profile with TCP BBR/FQ and kernel network limits.
- 💻 **systemd:** journald retention, manager timeouts and open-file limits.
- 🔒 **SSH:** admin user, sudo, SSH keys, hardening and a temporary auto-rollback safety guard.
- ♻️ **Security:** firewall, fail2ban and security-only automatic updates.
- 🐳 **Containers:** Docker CE, or Podman with the official Docker Compose binary (never `podman-compose`).
- 📄 **Tracking:** a manifest of applied modules, created/modified files, earliest backups and installed packages for clean reverts.

## 🛠️ Screenshots

<img src="docs/screenshots/system.png" alt="temper live system info tab" width="900">

## 💻 Unattended mode

Every setting is an environment variable. This sets an admin user, your key, a new SSH port and extra firewall ports:
```bash
curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sudo env \
  TEMPER_ADMIN_USER=ops \
  TEMPER_SSH_PUBKEY="$(cat ~/.ssh/id_ed25519.pub)" \
  TEMPER_SSH_PORT=2222 \
  TEMPER_SSH_PASSWORD_AUTH=no \
  TEMPER_FIREWALL_PORTS="80/tcp,443/tcp" \
  sh -s -- --unattended
```
Or keep settings in a file or URL and pass `--config`:
```bash
curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sudo sh -s -- --unattended --config /etc/temper/fleet.conf
sudo temper --unattended --config /etc/temper/fleet.conf
curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sudo env TEMPER_CONFIG_URL="https://config.example.com/web.conf" sh -s -- --unattended
```
The last choices are saved in `/etc/temper/config.toml` (mode `0600`, root only); `--no-state` ignores them and `--reset-state` deletes them. Passwords and SSH public keys are never saved. Logs go to `/var/log/temper.log`; modified files are backed up under `/var/backups/temper-<timestamp>/` and tracked in `/etc/temper/manifest.toml`.

## 🔒 SSH auto-rollback

When an interactive run changes SSH configuration, temper arms a temporary watchdog before applying changes. Log in from a second terminal and the guard disarms automatically; if nothing verified the new login before `TEMPER_SSH_ROLLBACK_TIMEOUT` (default `120s`), the previous SSH files are restored and the old port is re-allowed in the firewall. No permanent cron job or timer is left behind.
```bash
sudo temper --confirm-ssh          # or: sudo temper-ssh-confirm
```
Use `TEMPER_SSH_ROLLBACK=yes` to enable the guard in unattended runs (`auto` enables it only interactively; `no` disables it).

## ♻️ Revert & uninstall
```bash
sudo temper --uninstall proxy,tuned          # revert selected modules only
sudo temper --uninstall                      # revert all modules and remove temper
sudo temper --uninstall --purge-packages     # also remove temper-installed packages
sudo temper --uninstall --dry-run            # preview without changing anything
```
Per-module revert restores the earliest backup from the manifest and deletes temper-created files. User accounts and home directories are never deleted automatically. The same actions are available in the `♻️ Revert` tab.

## 🐳 Podman + official Compose

Picking Podman installs Podman and the official Docker Compose binary (checksum checked), then points `podman compose` and `docker compose` at it:
```bash
podman compose -v
docker compose -v
```
On older Podman (for example Debian 12) call `docker-compose` directly against `DOCKER_HOST=unix:///run/podman/podman.sock`. Package sources are selectable with `TEMPER_DOCKER_REPO=official|distro`, `TEMPER_PODMAN_REPO=distro|backports` and `TEMPER_COMPOSE_SOURCE=github|distro`.

## ⚡ Install, health & shortcuts
```bash
sudo temper --install        # copy the binary to /usr/local/bin/temper
sudo temper --health         # print the live verification report
temper                       # open the tabbed dashboard (1-6 / [ ] switch tabs, ? help)
```
## 📄 Documentation & license

All flags, environment variables, config formats, saved state, manifest, logging, backups, SSH rollback details, revert/uninstall behavior and keyboard shortcuts are in [docs/configuration.md](docs/configuration.md).

temper is free software under the GNU AGPL v3 or later. See [LICENSE](LICENSE) for the full text.
