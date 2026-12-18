<div align="center">

# temper

Set up, harden, and tune a fresh Linux VPS (Debian & RedHat)

[![License: AGPL v3](https://img.shields.io/badge/License-AGPL_v3-blue.svg)](LICENSE)
[![Release](https://img.shields.io/github/v/release/MahdiAkrami01/temper?display_name=tag)](https://github.com/MahdiAkrami01/temper/releases/latest)
[![CI](https://github.com/MahdiAkrami01/temper/actions/workflows/ci.yml/badge.svg)](https://github.com/MahdiAkrami01/temper/actions/workflows/ci.yml)

<img src="docs/screenshots/dashboard.png" alt="temper dashboard" width="900">

</div>

One static binary for Debian 12/13, Ubuntu 22.04/24.04+ and RHEL 9+, AlmaLinux 9+, Rocky Linux 9+ and Fedora. Run it from the terminal with the full-screen dashboard or unattended on many servers.

## Quick start

```bash
curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sudo sh
```

Already root and using `wget`:

```bash
wget -qO- https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sudo sh
```

Very small image with neither `curl` nor `wget`:

```bash
apt-get update && apt-get install -y curl    # Debian / Ubuntu
dnf install -y curl                          # RHEL / Rocky / Alma / Fedora
```

Preview only. It changes nothing and works without root:

```bash
curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sh -s -- --dry-run
```

## Proxy on/off

```bash
curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sudo sh -s -- --proxy-on
curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sudo sh -s -- --proxy-on socks5h://host:1080
curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/run.sh | sudo sh -s -- --proxy-off
```

`--proxy-off` removes the managed proxy files and keeps the URL saved for later.

## What it sets up

- **Proxy:** APT, DNF, shell environment, container runtime and proxychains4, either saved on disk or for this run only.
- **System:** updates, timezone, NTP, hostname, UTF-8 locale and the QEMU guest agent on KVM/Proxmox.
- **Tools:** common admin tools, `lsd` with one shared config for root and existing users, and safe shell aliases.
- **Memory:** ZRAM swap with zstd (`zram-generator`, `zram-tools` or a small systemd unit) and an optional disk swapfile.
- **Performance:** a `tuned` profile with TCP BBR/FQ and network limits.
- **systemd:** journald, manager timeouts and open-file limits.
- **SSH:** an admin user with sudo, your SSH keys, and SSH hardening that refuses changes which could lock you out.
- **Security:** firewall, fail2ban and automatic security updates.
- **Containers:** Docker CE, or Podman with the official Docker Compose binary (never `podman-compose`).

## Screenshots

<img src="docs/screenshots/setup.png" alt="temper custom setup" width="900">

## Unattended mode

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

Or keep the settings in a file or URL and pass `--config`:

```bash
sudo sh temper-run.sh --unattended --config /etc/temper/fleet.conf
sudo env TEMPER_CONFIG_URL="https://config.example.com/web.conf" sh temper-run.sh --unattended
```

The last choices are saved in `/etc/temper/config.toml` (mode `0600`, root only). `--no-state` ignores them for one run and `--reset-state` deletes them. Passwords and SSH public keys are never saved. Logs go to `/var/log/temper.log`; every modified file is backed up under `/var/backups/temper-<timestamp>/`.

## Podman + official Compose

Picking Podman installs Podman and the official Docker Compose binary (checksum checked), then points `podman compose` and `docker compose` at it:

```bash
podman compose -v
docker compose -v
```

On older Podman (for example Debian 12) call `docker-compose` directly against `DOCKER_HOST=unix:///run/podman/podman.sock`. Package sources are selectable with `TEMPER_DOCKER_REPO=official|distro`, `TEMPER_PODMAN_REPO=distro|backports` and `TEMPER_COMPOSE_SOURCE=github|distro`.

## Documentation

All flags, environment variables, config file formats, saved state, logging, backups and keyboard shortcuts are in [docs/configuration.md](docs/configuration.md).

## Build from source

Install a recent Rust toolchain, the `x86_64-unknown-linux-musl` target and a musl C compiler (`musl-tools`), then run:

```bash
cargo build --release --locked --target x86_64-unknown-linux-musl
```

The binary is `target/x86_64-unknown-linux-musl/release/temper`.

## License

temper is free software under the GNU AGPL v3 or later. See [LICENSE](LICENSE).
