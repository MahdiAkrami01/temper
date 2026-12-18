# temper

`temper` is a single bash script that sets up, secures and tunes a fresh Linux server. It runs on Debian 12/13, Ubuntu 22.04/24.04+ and on RHEL 9+, AlmaLinux 9+, Rocky Linux 9+ and Fedora.

It has an interactive dashboard (whiptail), a Quick Setup mode with three questions, and a fully unattended mode, so it works for one server or for a hundred.

## Quick start

Normal run on a server where `sudo` is installed:

```bash
curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/temper.sh | sudo bash
```

> Use the pipe form. `sudo bash <(curl ...)` can fail with `/dev/fd/63: No such file or directory` because sudo closes extra file descriptors.

Fresh root server (you are already root and `wget` exists, but maybe not `curl`):

```bash
wget -qO- https://github.com/MahdiAkrami01/temper/releases/latest/download/temper.sh | bash
```

Very small image with neither `curl` nor `wget`:

```bash
# Debian / Ubuntu
apt-get update && apt-get install -y curl && curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/temper.sh | bash

# RHEL / Rocky / Alma / Fedora
dnf install -y curl && curl -fsSL https://github.com/MahdiAkrami01/temper/releases/latest/download/temper.sh | bash
```

Preview only. It changes nothing and also works without root:

```bash
sudo bash temper.sh --dry-run
sudo bash temper.sh --unattended --dry-run
```

## Proxy on/off

```bash
sudo bash temper.sh --proxy-on                      # reuses the saved URL
sudo bash temper.sh --proxy-on socks5h://host:1080  # or set a new URL
sudo bash temper.sh --proxy-off                     # removes proxy config, keeps the URL saved
```

## Saved config

The last choices are saved to `/etc/temper/config.conf` (mode `0600`, root only) and loaded on the next run. `--no-state` ignores them for one run, `--reset-state` deletes them. Passwords and SSH public keys are never saved.

## What it sets up

- **Proxy (optional):** APT, DNF, shell environment, container runtime and proxychains4, either for this run only or saved on disk.
- **System:** updates, timezone, NTP, hostname, UTF-8 locale and the QEMU guest agent on KVM/Proxmox.
- **Tools:** common admin tools, `lsd` with one shared config for root, existing users and new users, and safe shell aliases.
- **Memory:** ZRAM swap with zstd (`zram-generator`, `zram-tools` or a small systemd unit) and an optional disk swapfile.
- **Performance:** a `tuned` profile with TCP BBR/FQ and network limits, plus journald and open-file limits.
- **SSH:** an admin user with sudo, your SSH keys, and SSH hardening that refuses changes which could lock you out.
- **Security:** firewall, fail2ban and automatic security updates.
- **Containers (optional):** Docker CE, or Podman with the official Docker Compose binary.

## Screenshots

| Main menu with live status | Module checklist |
| --- | --- |
| ![temper main menu](docs/screenshots/01-dashboard.png) | ![temper module checklist](docs/screenshots/02-checklist.png) |

| One settings hub per module | SSH key source |
| --- | --- |
| ![temper SSH settings hub](docs/screenshots/03-ssh-hub.png) | ![temper SSH key source selection](docs/screenshots/04-ssh-key-source.png) |

| Execution plan | Confirm and run |
| --- | --- |
| ![temper execution plan](docs/screenshots/05-execution-plan.png) | ![temper confirm execution](docs/screenshots/06-confirm-execution.png) |

## Podman + official Docker Compose

If you pick Podman, temper does not install `podman-compose`. It installs Podman, then the official Docker Compose binary (checksum checked), and tells Podman to use it:

```bash
podman compose -v      # Docker Compose version v5.x
docker compose -v      # same output when podman-docker is installed
```

`podman compose` needs Podman 4.7 or newer. On older Podman (for example Debian 12) you can still call `docker-compose` directly against the Podman socket.

You can choose where packages come from: `TEMPER_DOCKER_REPO=official|distro`, `TEMPER_PODMAN_REPO=distro|backports` and `TEMPER_COMPOSE_SOURCE=github|distro`.

## Unattended mode (multiple servers)

Every setting is an environment variable. This example sets the admin user, your key, a new SSH port and some firewall ports:

```bash
sudo env \
  TEMPER_ADMIN_USER=ops \
  TEMPER_SSH_PUBKEY="$(cat ~/.ssh/id_ed25519.pub)" \
  TEMPER_SSH_PORT=2222 \
  TEMPER_SSH_PASSWORD_AUTH=no \
  TEMPER_FIREWALL_PORTS="80/tcp,443/tcp" \
  bash temper.sh --unattended
```

Or keep the settings in a file (or URL) and pass it with `--config`:

```bash
sudo bash temper.sh --unattended --config /etc/temper/fleet.conf
sudo TEMPER_CONFIG_URL="https://config.example.com/web.conf" bash temper.sh --unattended
```

## All options

Every option is optional and has a safe default. Booleans accept `1/0`, `true/false`, `yes/no` and `on/off`.

<details>
<summary>All environment variables</summary>

### Runtime

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_CONFIG_URL` | *(empty)* | Default config file URL/path sourced at startup (overridden by `--config`). |
| `TEMPER_STATE_FILE` | `/etc/temper/config.conf` | Saved config file (mode `0600`) loaded on the next run. |
| `TEMPER_LAST_MODULES` | *(empty)* | Modules selected on the last run, used to pre-fill the checklist. |
| `TEMPER_LAST_RUN` | *(empty)* | UTC timestamp of the last saved run. |
| `TEMPER_LOG_FILE` | `/var/log/temper.log` | Full verbose log path (dry-run defaults to a temp file). |
| `TEMPER_BACKUP_DIR` | `/var/backups` | Parent directory for `temper-<timestamp>/` backups. |
| `TEMPER_MODULES` | `all` | Modules for unattended mode (`all` or comma list: `proxy,system,packages,memory,tuned,systemd,ssh,security,containers`). |
| `TEMPER_DRY_RUN` | `0` | Same as `--dry-run`. |
| `TEMPER_VERBOSE` | `0` | Debug logging. |
| `TEMPER_EXTRA_PACKAGES` | *(empty)* | Extra packages appended to the essentials list (space/comma separated). |

### Proxy (module 10)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_PROXY_URL` | *(empty)* | `http://`, `https://`, `socks5://` or `socks5h://` URL with optional `user:pass@`. Empty skips the module. |
| `TEMPER_PROXY_ENABLED` | `0` | Saved proxy on/off switch (`1` after `--proxy-on`, `0` after `--proxy-off`). |
| `TEMPER_NO_PROXY` | `localhost,127.0.0.1,::1,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16` | `no_proxy` / `NO_PROXY` value. |
| `TEMPER_PROXY_SCOPE` | `persistent` | `persistent` writes config files; `session` exports proxy env only for this run. |
| `TEMPER_PROXY_REMOVE` | `0` | `1` removes all temper-managed proxy configuration and exits the module. |
| `TEMPER_PROXY_APT` | `1` | Write `/etc/apt/apt.conf.d/99proxy` on Debian family. |
| `TEMPER_PROXY_DNF` | `1` | Update `proxy=` keys in `/etc/dnf/dnf.conf` `[main]` on RedHat family. |
| `TEMPER_PROXY_ENV` | `1` | Write `/etc/profile.d/99-temper-proxy.sh`. |
| `TEMPER_PROXY_CONTAINERS` | `1` | Docker systemd drop-in or Podman `containers.conf.d` proxy env. |
| `TEMPER_PROXY_PROXYCHAINS` | `0` | Install and configure `proxychains4` from the proxy URL. |
| `TEMPER_PROXYCHAINS_CONF` | `auto` | Override proxychains config path (`/etc/proxychains4.conf` Debian, `/etc/proxychains.conf` RedHat). |

### System (module 20)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_UPDATE` | `1` | Run standard updates (`apt update && upgrade`, `dnf upgrade`) and cleanup. |
| `TEMPER_DISTRO_UPGRADE` | `0` | Use `apt full-upgrade` (Debian/Ubuntu) or `dnf distro-sync` (RedHat) instead of safe upgrade. |
| `TEMPER_CLEANUP` | `1` | Remove orphaned packages and clean caches after updates. |
| `TEMPER_TIMEZONE` | `UTC` | IANA timezone; empty keeps current. |
| `TEMPER_NTP` | `1` | Enable NTP (chrony or systemd-timesyncd, installs chrony if neither exists). |
| `TEMPER_HOSTNAME` | *(empty)* | Hostname to set and map to `127.0.1.1` in `/etc/hosts`; empty keeps current. |
| `TEMPER_LOCALE` | `en_US.UTF-8` | UTF-8 locale to generate and configure; empty skips. |
| `TEMPER_QEMU_AGENT` | `auto` | `auto` installs `qemu-guest-agent` when KVM/QEMU/Proxmox is detected; `yes`/`no` force. |

### Packages, lsd & aliases (module 30)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_PACKAGES` | `curl,wget,git,jq,tmux,htop,btop,ncdu,mtr,rsync,unzip,ca-certificates,gnupg,dnsutils,iproute2,zstd,lsof,tcpdump` | Essentials list (generic names mapped per distro; `btop` is best-effort). |
| `TEMPER_INSTALL_LSD` | `1` | Install `lsd` and deploy the shared config. |
| `TEMPER_LSD_VERSION` | `latest` | `latest` or a pinned release tag such as `v1.2.0` for the GitHub fallback binary. |
| `TEMPER_LSD_CONFIG_PATH` | `/etc/lsd/config.yaml` | Canonical lsd config path (also written to `/etc/xdg/lsd/config.yaml`). |
| `TEMPER_INSTALL_ALIASES` | `1` | Deploy global aliases. |
| `TEMPER_ALIASES_FILE` | `/etc/profile.d/aliases.sh` | Global aliases file. |

### Memory & ZRAM (module 40)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_ZRAM` | `1` | Enable ZRAM swap. |
| `TEMPER_ZRAM_SIZE` | `min(ram / 2, 4096)` | MiB number or supported expression (`ram`, `ram / N`, `min(ram / N, M)`); default caps at 4 GiB or half RAM. |
| `TEMPER_ZRAM_ALGO` | `zstd` | Compression algorithm (`zstd`, `lz4`, `lzo-rle`, …). |
| `TEMPER_ZRAM_PRIORITY` | `100` | ZRAM swap priority. |
| `TEMPER_ZRAM_METHOD` | `auto` | `auto` (generator → zram-tools → native unit), `generator`, `zram-tools`, or `unit`. |
| `TEMPER_SWAPFILE` | `0` | Create a low-priority emergency disk swapfile (off by default when ZRAM is used). |
| `TEMPER_SWAPFILE_SIZE` | `2G` | Swapfile size (`2G`, `512M`, or MiB number; minimum 64M). |
| `TEMPER_SWAPFILE_PATH` | `/swapfile` | Swapfile path, persisted in `/etc/fstab`. |
| `TEMPER_SWAPFILE_PRIORITY` | `10` | Swapfile priority (below ZRAM's 100). |

### Performance tuning (module 50)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_TUNED` | `1` | Install/configure tuned and activate the custom profile. |
| `TEMPER_TUNED_PROFILE` | `temper` | Custom tuned profile name (`/etc/tuned/<name>/tuned.conf`). |
| `TEMPER_TUNED_BASE_PROFILE` | `auto` | `auto` picks `virtual-guest` on VMs and `throughput-performance` on bare metal. |
| `TEMPER_BBR` | `1` | Enable TCP BBR + FQ when the `tcp_bbr` module loads. |
| `TEMPER_SOMAXCONN` | `4096` | `net.core.somaxconn`. |
| `TEMPER_NETDEV_MAX_BACKLOG` | `16384` | `net.core.netdev_max_backlog`. |
| `TEMPER_TCP_MAX_SYN_BACKLOG` | `8192` | `net.ipv4.tcp_max_syn_backlog`. |
| `TEMPER_TCP_FASTOPEN` | `3` | `net.ipv4.tcp_fastopen`. |
| `TEMPER_TCP_TW_REUSE` | `1` | `net.ipv4.tcp_tw_reuse`. |
| `TEMPER_RP_FILTER` | `2` | `rp_filter` loose mode for all/default (keeps Docker/Podman/VPN routing working). |
| `TEMPER_INOTIFY_WATCHES` | `524288` | `fs.inotify.max_user_watches`. |
| `TEMPER_INOTIFY_INSTANCES` | `1024` | `fs.inotify.max_user_instances`. |
| `TEMPER_FILE_MAX` | `2097152` | `fs.file-max`. |
| `TEMPER_SWAPPINESS_ZRAM` | `180` | `vm.swappiness` on ZRAM-only hosts. |
| `TEMPER_SWAPPINESS_DISK` | `60` | `vm.swappiness` when disk swap exists or ZRAM is off. |
| `TEMPER_VFS_CACHE_PRESSURE` | `50` | `vm.vfs_cache_pressure`. |
| `TEMPER_DIRTY_BACKGROUND_RATIO` | `5` | `vm.dirty_background_ratio`. |
| `TEMPER_DIRTY_RATIO` | `10` | `vm.dirty_ratio`. |

### Systemd & logging (module 60)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_SYSTEMD` | `1` | Enable the systemd and logging settings module. |
| `TEMPER_JOURNALD_STORAGE` | `persistent` | `persistent`, `volatile` or `auto`. |
| `TEMPER_JOURNALD_SYSTEM_MAX_USE` | `500M` | `SystemMaxUse`. |
| `TEMPER_JOURNALD_RUNTIME_MAX_USE` | `64M` | `RuntimeMaxUse`. |
| `TEMPER_JOURNALD_MAX_RETENTION` | `1month` | `MaxRetentionSec`. |
| `TEMPER_JOURNALD_COMPRESS` | `yes` | `Compress` (`yes`/`no`). |
| `TEMPER_JOURNALD_RATE_LIMIT_INTERVAL` | `30s` | `RateLimitIntervalSec`. |
| `TEMPER_JOURNALD_RATE_LIMIT_BURST` | `10000` | `RateLimitBurst`. |
| `TEMPER_STOP_TIMEOUT` | `15s` | `DefaultTimeoutStopSec` for system and user managers. |
| `TEMPER_SYSTEM_NOFILE` | `524288` | `DefaultLimitNOFILE` in `system.conf.d`. |
| `TEMPER_USER_NOFILE` | `524288` | `DefaultLimitNOFILE` in `user.conf.d`. |
| `TEMPER_LIMITS_NOFILE` | `1048576` | `nofile` soft/hard in `/etc/security/limits.d/99-temper.conf`. |

### Admin user, SSH keys & SSH hardening (module 70)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_ADMIN_USER` | *(empty)* | Non-root sudo admin username; empty skips user creation. |
| `TEMPER_ADMIN_PASSWORD` | *(empty)* | Password set via `chpasswd` (never logged). Empty keeps key-only/current password. |
| `TEMPER_SUDO_GROUP` | `auto` | Sudo group (`sudo` on Debian, `wheel` on RedHat, or custom). |
| `TEMPER_SUDO_NOPASSWD` | `0` | `1` writes `NOPASSWD: ALL` to `/etc/sudoers.d/90-temper-<user>`. |
| `TEMPER_SSH_PUBKEY` | *(empty)* | Raw OpenSSH public key line(s) to install. |
| `TEMPER_SSH_KEY_FILE` | *(empty)* | Path to a file containing OpenSSH public key(s). |
| `TEMPER_SSH_KEY_URL` | *(empty)* | Explicit opt-in one-time HTTPS fetch of public key(s); never stored. |
| `TEMPER_SSH_IMPORT_ROOT_KEYS` | `0` | Import keys from existing `/root/.ssh/authorized_keys`. |
| `TEMPER_SSH_KEY_TARGET_USER` | *(admin user or `root`)* | User whose `~/.ssh/authorized_keys` receives keys. |
| `TEMPER_SSH_HARDEN` | `1` | Write and apply the SSH hardening drop-in. |
| `TEMPER_SSH_PORT` | `22` | SSH listening port (service, socket override, SELinux, firewall, fail2ban). |
| `TEMPER_PERMIT_ROOT_LOGIN` | `prohibit-password` | `no`, `prohibit-password` or `yes` (subject to anti-lockout). |
| `TEMPER_SSH_PASSWORD_AUTH` | `yes` | `yes` or `no` (subject to anti-lockout). |
| `TEMPER_SSH_ALLOW_TCP_FORWARDING` | `yes` | `yes` (local+remote+dynamic tunnels), `local` (only `-L`/`-D`), `no` (disables tunnels). |
| `TEMPER_SSH_ALLOW_AGENT_FORWARDING` | `no` | `yes` or `no`. |
| `TEMPER_SSH_X11_FORWARDING` | `no` | `yes` or `no`. |
| `TEMPER_SSH_MAX_AUTH_TRIES` | `3` | `MaxAuthTries`. |
| `TEMPER_SSH_LOGIN_GRACE_TIME` | `30` | `LoginGraceTime` (seconds). |
| `TEMPER_SSH_CLIENT_ALIVE_INTERVAL` | `300` | `ClientAliveInterval` (seconds). |
| `TEMPER_SSH_CLIENT_ALIVE_COUNT_MAX` | `2` | `ClientAliveCountMax`. |
| `TEMPER_SSH_PERMIT_EMPTY_PASSWORDS` | `no` | `PermitEmptyPasswords`. |

### Firewall, fail2ban & automatic updates (module 80)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_FIREWALL` | `1` | Configure `ufw` (Debian family) or `firewalld` (RedHat family); deny incoming, allow outgoing. |
| `TEMPER_FIREWALL_PORTS` | *(empty)* | Extra allowed ports, e.g. `80/tcp,443/tcp,443/udp,8080,9000:9010/tcp`. SSH port is always allowed first. |
| `TEMPER_FIREWALL_DOCKER_PROTECT` | `0` | Enable `DOCKER-USER` inbound guard for published Docker ports. |
| `TEMPER_FAIL2BAN` | `1` | Install and configure fail2ban. |
| `TEMPER_FAIL2BAN_BACKEND` | `systemd` | fail2ban backend (`systemd` required on Debian 12/13 and RHEL 9+). |
| `TEMPER_FAIL2BAN_BANACTION` | `auto` | `auto` (nftables-multiport, installs nftables, falls back to iptables-multiport), or explicit action name. |
| `TEMPER_FAIL2BAN_BANTIME` | `1h` | Initial ban duration (`bantime.increment = true`). |
| `TEMPER_FAIL2BAN_FINDTIME` | `10m` | Detection window. |
| `TEMPER_FAIL2BAN_MAXRETRY` | `5` | Failures before ban. |
| `TEMPER_FAIL2BAN_IGNOREIP` | *(empty)* | Extra ignoreip entries (comma/space separated). `127.0.0.1/8 ::1` are always present. |
| `TEMPER_FAIL2BAN_IGNORE_SSH_CLIENT` | `auto` | `auto`/`yes` adds the current SSH client IP to `ignoreip`; `no` disables. |
| `TEMPER_UNATTENDED_UPGRADES` | `1` | Enable security-only automatic updates (`unattended-upgrades` / `dnf-automatic`). |
| `TEMPER_UNATTENDED_AUTO_REBOOT` | `0` | Allow automatic reboot after updates (off by default). |
| `TEMPER_UNATTENDED_REBOOT_TIME` | `02:00` | Reboot time when auto-reboot is enabled (Debian/Ubuntu). |
| `TEMPER_EPEL_ON_RHEL` | `1` | Install EPEL when `fail2ban` is not in base RedHat repositories. |

### Container runtime (module 90)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_CONTAINER_RUNTIME` | `none` | `none`, `docker` (Docker CE) or `podman` (Podman + official Docker Compose binary). |
| `TEMPER_DOCKER_REPO` | `official` | Docker source: `official` (download.docker.com, latest Docker CE + Compose plugin, recommended) or `distro` (native packages). |
| `TEMPER_PODMAN_REPO` | `distro` | Podman source: `distro` (native, recommended) or `backports` (Debian only, when a `*-backports` APT repo exists). |
| `TEMPER_COMPOSE_SOURCE` | `github` | Compose binary for Podman: `github` (latest official binary, SHA-256 verified, recommended) or `distro` (native package, may be older). |
| `TEMPER_DOCKER_GROUP` | `1` | Add the admin user to the `docker` group (root-equivalent; explicit choice). |
| `TEMPER_DOCKER_LOG_MAX_SIZE` | `10m` | `daemon.json` `log-opts.max-size`. |
| `TEMPER_DOCKER_LOG_MAX_FILE` | `3` | `daemon.json` `log-opts.max-file`. |
| `TEMPER_DOCKER_LIVE_RESTORE` | `true` | `daemon.json` `live-restore`. |
| `TEMPER_DOCKER_USERLAND_PROXY` | `false` | `daemon.json` `userland-proxy`. |
| `TEMPER_COMPOSE_VERSION` | `latest` | `latest` or pinned `vX.Y.Z` for the official Docker Compose binary. |
| `TEMPER_PODMAN_LINGER` | `1` | Enable `loginctl enable-linger` + user-level `podman.socket` for the admin user. |
| `TEMPER_PODMAN_DOCKER_SOCKET` | `1` | Install `podman-docker`, keep `/run/docker.sock -> /run/podman/podman.sock` after reboot (tmpfiles.d) and export the right `DOCKER_HOST` per user. |

</details>

## Security notes

- No SSH keys are stored in the repo, and temper never looks up keys on GitHub.
- Keys come only from what you give it (paste, file, one-time URL or existing root keys), and each one is checked with `ssh-keygen` first.
- A lockout guard refuses SSH changes that would leave you no way to log in, and `sshd -t` must pass or the old config is put back.
- Every file temper changes is copied to `/var/backups/temper-<timestamp>/` first.

## License

[![License: AGPL v3](https://img.shields.io/badge/License-AGPL_v3-blue.svg)](LICENSE)

temper is free software under the GNU AGPL v3 or later. See [LICENSE](LICENSE) for the full text.
