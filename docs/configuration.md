# Configuration

Every option has a safe default and can be set with a `TEMPER_*` environment
variable, a config file (`--config FILE_OR_URL` or `TEMPER_CONFIG_URL`), or the
interactive dashboard. Booleans accept `1/0`, `true/false`, `yes/no` and
`on/off`.

## Command line

| Option | Description |
| --- | --- |
| `-y`, `--unattended`, `--yes`, `--non-interactive` | Run without the interactive UI using settings from environment, `--config` and saved state. |
| `--dry-run` | Print the plan and changes without modifying the system. |
| `--config <file-or-url>` | Load shell `KEY=value` or TOML settings from a local file or an HTTP(S) URL. |
| `--proxy-on [URL]` | Apply the proxy immediately, optionally saving a new URL, and exit. |
| `--proxy-off` | Remove temper-managed proxy config, keep the saved URL, and exit. |
| `--health` | Print the live health and verification report and exit (root not required). |
| `--no-state` | Ignore saved state for this run and do not write it. |
| `--reset-state` | Delete saved state before starting; the new run choices are saved when it completes/confirms. |
| `--install` | Copy the running binary to `/usr/local/bin/temper` (mode `0755`). |
| `--confirm-ssh` | Confirm and disarm an active SSH rollback safety guard immediately (same as running `sudo temper-ssh-confirm`). |
| `--uninstall [MODULES]` | Revert selected modules (comma list), or all modules when omitted/`all`. Full `--uninstall` also removes `/etc/temper/`, `/var/log/temper.log` and `/usr/local/bin/temper`. Honors `--dry-run`. |
| `--purge-packages` | With `--uninstall`, also remove packages recorded as installed by temper (off by default). |
| `--check-update` | Compare the installed version with the latest GitHub release and exit. Exits 0 and warns when offline. Works without root. |
| `--update` | Download the latest release, verify `SHA256SUMS`, check the architecture/asset name and atomically replace the installed binary. Pair with `--dry-run` to preview without downloading or replacing. |
| `--cleanup` | Scan and reclaim safe disk space (package caches, old journal logs, rotated logs, stale temp files, dangling images and old snapshots). Honors `--dry-run`. Never touches running containers, named volumes or the earliest manifest backup. |
| `-v`, `--verbose` | Print debug log lines. |
| `-h`, `--help` | Show help. |
| `-V`, `--version` | Show the version. |

Unknown options and a missing `--config` argument exit with status `2`.
A dry-run exits `1` if any selected module failed.

## Configuration precedence

From highest to lowest:

1. Command-line flags.
2. Explicit `TEMPER_*` environment variables present in the caller's environment.
3. `--config <source>` (or `TEMPER_CONFIG_URL`).
4. Saved state `/etc/temper/config.toml` (unless `--no-state` / `--reset-state`).
5. Built-in defaults.

An explicitly supplied `TEMPER_PROXY_URL` in the environment or `--config`
enables the proxy for that run. A saved `proxy_enabled = "0"` from
`--proxy-off` stays off on later runs unless the proxy is enabled explicitly.

Config files may be shell assignments (`export TEMPER_SSH_PORT=2222`, quoted
multiline values are supported) or TOML (`[proxy] proxy_url = "..."` or flat
keys). URLs are fetched with the proxy when the proxy is enabled.

## Saved state, log and backups

- Saved state: `/etc/temper/config.toml`, mode `0600`, root only. Override the
  path with `TEMPER_STATE_FILE`. `TEMPER_ADMIN_PASSWORD` and
  `TEMPER_SSH_PUBKEY` are never written to it. Last selected modules and last
  run timestamp are saved.
- Manifest: `/etc/temper/manifest.toml`, mode `0600`. Records applied modules,
  files created vs modified per module, the earliest backup path for every
  modified file, newly installed packages and module metadata used by revert.
  Override with `TEMPER_MANIFEST_FILE` (mainly for tests).
- Log: `/var/log/temper.log` (mode `0640`), or `${TMPDIR}/temper.<...>/temper-dry-run.log`
  in dry-run mode. Override with `TEMPER_LOG_FILE`.
- Backups: the first time a run modifies an existing file, it is copied once
  to `/var/backups/temper-<timestamp>/<path>` (override the parent with
  `TEMPER_BACKUP_DIR`). Dry-run makes no backups and writes nothing to the
  system.

## TUI tabs and keys

The interactive dashboard opens on the live `System` tab. It uses a single-line
header (`temper v2.2.0`, an amber `[DRY-RUN]` pill when previewing, and the
hostname, distro and kernel on the right), a clickable tab bar and a bottom
telemetry bar shown on every tab with CPU, RAM, disk usage, load average and
network rates (`ST:X%` when CPU steal is high). Values turn amber at 60% and
red above 85%. Below 105 columns the tab bar drops emoji and switches to compact
labels. UTF-8 locales get emoji and tree glyphs; `C`/`POSIX` locales use plain
ASCII fallback.

Tabs switch with `1`-`7`, `[` / `]` or a mouse click:

- `1 📊 System`: three sub-views cycled with `←`/`→` or `Tab` — Overview (host,
  CPU, RAM/ZRAM/Disk gauges, network, firewall, SSH access), Health (scrollable
  color-coded verification table) and Processes (top processes with CPU/RAM
  percentages). `r` refreshes, `PgUp`/`PgDn`/`Home` scroll.
- `2 🛠️ Setup` (default editing view): left pane lists modules with checkboxes and
  modified counters (`●N`). Right pane shows a collapsible tree of settings
  grouped into sections with a fixed inspector box underneath. `↑/↓` move;
  `Space` toggles a module or setting, cycles enums inline or opens an editor;
  `Enter` toggles, opens the typed Enum picker, or edits text/password/multiline
  values; `→` expands a collapsed group; `←` collapses an expanded parent or,
  when the parent is already collapsed or the row is not a group, moves focus to
  the Modules pane; `Tab` switches module/tree focus; `/` filters modules or
  settings by name, env var or value; `p` opens Presets (Fresh VPS Recommended,
  Minimal Security Only, Docker Host, Podman Host, Select All, Select None);
  `a`/`n` select all/no modules; `Backspace`/`d` resets the highlighted field to
  default; `R` resets the current module with confirmation; `r` opens Review &
  Confirm Plan; `k` opens the grouped Packages checklist for `TEMPER_PACKAGES`
  (`↑/↓` move, `Space` toggles, `a`/`n` select all/none, `Enter` saves; known
  packages are grouped into Core & Transfer, Monitoring & Diagnostics and Shell
  & Editors with `[installed]` badges, and unknown/custom entries are preserved
  as a comma list — existing env vars and TOML values remain compatible, and
  `TEMPER_EXTRA_PACKAGES` still appends extra packages below); `o`/`f` apply
  proxy ON/OFF immediately inside the Proxy module. Modified fields are amber
  with a `●` prefix and show their default in the inspector. All fixed-choice
  settings use the typed Enum picker (`●`/`○`, `(default)` tag and description
  per choice).
- `3 ⚙️ Services`: systemd unit list with load/active/sub-state/enabled columns.
  `↑/↓`/`PgUp`/`PgDn`/`Home`/`End` select; `s` starts or stops the selected
  unit, `e` enables or disables it, `R` restarts it, `r` refreshes. Actions run
  off the UI thread and report into the status line.
- `4 🌐 Network`: five sub-views cycled with `←`/`→` — Interfaces, Ports,
  Connections, Firewall and SSH Logins. Connections are aggregated per remote IP
  with flood thresholds; SSH logins are parsed from `sshd` and
  `sshd-session` journal/auth logs. `d` deletes the selected firewall rule
  (refuses to delete the active SSH port rule or blanket allow/deny rules), `b`
  bans the selected remote IP (refuses loopback, `::1` and the active
  `$SSH_CLIENT`/SSH source), `r` refreshes, `↑/↓`/`PgUp`/`PgDn` scroll.
- `5 📜 Logs`: source selector (journal, auth, syslog, kernel and related
  sources) with `←`/`→` to switch, `f` cycles severity filters, `r` refreshes,
  and `↑/↓`/`PgUp`/`PgDn`/`Home`/`End` scroll.
- `6 🧰 Tools`: a menu of safe server utilities with `↑/↓` and `Enter`; `Esc`
  returns to the menu. Items: Quick Host Settings (hostname, `/etc/hosts`, DNS,
  timezone, NTP, admin password — each change backed up and audited), Cron Jobs
  (read-only monitor of user/system crontabs with plain-English schedules and
  enabled/disabled state; `r` refreshes), Disk Cleanup (scan preview; `Space`
  toggles items, `a`/`n` select all/none, `Enter` confirms apply, `r` rescans),
  VPS Diagnostics (read-only virtualization, CPU, memory, disks, kernel
  cmdline), Revert / Uninstall (per-module revert list; `Space` toggles the
  highlighted module or package-purge option, `p` toggles
  `Also remove packages installed by temper`, `a`/`n` select all/none, `r`
  opens Review & Confirm Revert Plan, `u` opens Full Uninstall; confirmed
  reverts execute in the live Runner view), Configuration Viewer (switch
  `/etc/temper/config.toml` and `/etc/temper/manifest.toml` with `Tab` or `m`,
  scroll with `↑/↓`/`PgUp`/`PgDn`, `d` resets saved config with `y/N`
  confirmation), Audit Trail (timestamped JSONL trail of every temper change;
  `↑/↓` select, `f` cycles status filter, `r` refreshes) and Self-Update
  (`u` checks GitHub releases, `U` installs the available update after SHA-256
  verification, `r` re-checks).
- `7 ℹ️ About`: version, description, license, repository, active paths and
  shortcut overview; `u` checks for updates and `U` installs them.
- `?` opens the full Keybindings Help overlay from any tab.
- Runner view: live logs, overall gauge, per-module status and elapsed time;
  `↑/↓`/`PgUp`/`PgDn` scroll, `End` follows the tail, `Home` jumps to top.
- SSH verification countdown: after an SSH-changing run, a modal shows the new
  port/user and a ticking countdown. A successful new SSH login turns it green
  automatically (`✔ New SSH login detected — guard disarmed!`); `Enter`/`y`
  confirms manually; `r` triggers immediate rollback.

## SSH auto-rollback safety guard

When interactive SSH configuration changes are about to be written, temper
arms a temporary dead-man's switch (controlled by `TEMPER_SSH_ROLLBACK`,
default `auto`, which is enabled in interactive mode and off in `--unattended`
runs unless explicitly set to `yes`/`1`). It snapshots the current
`/etc/ssh/sshd_config`, hardening drop-in and socket drop-in, old port and
timestamps under `/var/lib/temper/ssh-guard/`, writes a self-contained POSIX
watchdog (`/var/lib/temper/ssh-guard/watchdog.sh`, `0700`) and a manual confirm
command (`/usr/local/sbin/temper-ssh-confirm`, `0755`).

While armed, a temporary systemd timer/service (or `/etc/cron.d` fallback)
checks every 10 seconds (or every minute on cron fallback):

1. A new successful SSH login after arming (journalctl across `ssh`/`sshd`
   units and `sshd`/`sshd-session` tags, with `/var/log/auth.log` or
   `/var/log/secure` fallback) disarms the guard when auto-disarm is enabled.
2. If the deadline expires first, the original SSH files are restored (or
   newly created drop-ins deleted), the old port is re-allowed in an active
   UFW/firewalld, systemd is reloaded and SSH is restarted, and the rollback is
   logged to `/var/log/temper.log`.
3. `disarm_and_cleanup` always removes the temporary systemd timer/service,
   `/etc/cron.d/temper-ssh-rollback`, `/usr/local/sbin/temper-ssh-confirm` and
   `/var/lib/temper/ssh-guard/` — no permanent timer or cron job is left behind.

The guard is only armed when SSH configuration actually changes, and is skipped
in `--dry-run`. `--confirm-ssh` or `sudo temper-ssh-confirm` disarms it
immediately.

## Revert and uninstall

Per-module revert uses `/etc/temper/manifest.toml` to restore the earliest
backup of each modified file, delete temper-created files and (with
`--purge-packages` / the Revert tab toggle) remove packages recorded as
installed by temper. If no manifest exists, known temper-managed drop-ins and
configuration files are still cleaned up. User accounts and home directories
are never deleted automatically.

- `--uninstall proxy,tuned` reverts only those modules and keeps temper and the
  manifest entries for other modules.
- `--uninstall` or `--uninstall all` reverts every module, removes
  `/etc/temper/`, `/var/log/temper.log` and `/usr/local/bin/temper`.
- `--uninstall ... --purge-packages` additionally removes packages installed by
  temper (for example `lsd` from `/usr/local/bin/lsd` and Docker/Podman
  packages recorded by the manifest). Critical packages such as
  `openssh-server`, `sudo`, `curl`, `ca-certificates`, `systemd` and `glibc`
  are never removed, and system packages are never downgraded.

## Environment variables

### Runtime

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_CONFIG_URL` | *(empty)* | Default config file URL/path loaded at startup (overridden by `--config`). |
| `TEMPER_STATE_FILE` | `/etc/temper/config.toml` | Saved state path (mode `0600`). |
| `TEMPER_LAST_MODULES` | *(empty)* | Last selected modules, used to pre-fill the interactive checklist. |
| `TEMPER_LAST_RUN` | *(empty)* | UTC timestamp of the last saved run. |
| `TEMPER_LOG_FILE` | `/var/log/temper.log` | Log path (dry-run defaults to a temp file). |
| `TEMPER_BACKUP_DIR` | `/var/backups` | Parent directory for `temper-<timestamp>/` backups. |
| `TEMPER_MODULES` | `all` | Unattended modules: `all`, or comma list `proxy,system,packages,memory,tuned,systemd,ssh,security,containers`. |
| `TEMPER_DRY_RUN` | `0` | Same as `--dry-run`. |
| `TEMPER_VERBOSE` | `0` | Debug logging. |
| `TEMPER_EXTRA_PACKAGES` | *(empty)* | Extra packages appended to the essentials list (space/comma separated). |

### Proxy (module 1 / `proxy`)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_PROXY_URL` | *(empty)* | `http://`, `https://`, `socks5://` or `socks5h://` URL with optional `user:pass@`. Empty skips the module. |
| `TEMPER_PROXY_ENABLED` | `0` | Saved proxy switch (`1` after `--proxy-on`, `0` after `--proxy-off`). |
| `TEMPER_NO_PROXY` | `localhost,127.0.0.1,::1,10.0.0.0/8,172.16.0.0/12,192.168.0.0/16` | `no_proxy` / `NO_PROXY` value. |
| `TEMPER_PROXY_SCOPE` | `persistent` | `persistent` writes config files; `session` exports proxy environment only for the run. |
| `TEMPER_PROXY_REMOVE` | `0` | `1` removes all temper-managed proxy configuration. |
| `TEMPER_PROXY_APT` | `1` | Write `/etc/apt/apt.conf.d/99proxy` on Debian family (mode `0600` with credentials). |
| `TEMPER_PROXY_DNF` | `1` | Rewrite `proxy` keys in `/etc/dnf/dnf.conf` `[main]` on RedHat family (credentials separate; mode `0600` with credentials). |
| `TEMPER_PROXY_ENV` | `1` | Write `/etc/profile.d/99-temper-proxy.sh`. |
| `TEMPER_PROXY_CONTAINERS` | `1` | Docker systemd drop-in or Podman `containers.conf.d` proxy env. |
| `TEMPER_PROXY_PROXYCHAINS` | `0` | Install and configure proxychains4 from the proxy URL. |
| `TEMPER_PROXYCHAINS_CONF` | `auto` | Override proxychains path (`/etc/proxychains4.conf` on Debian; `/etc/proxychains.conf` on RedHat when present, otherwise `/etc/proxychains4.conf`). |

### System (module 2 / `system`)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_UPDATE` | `1` | Run updates (`apt-get upgrade` / `dnf upgrade`) and cleanup. |
| `TEMPER_DISTRO_UPGRADE` | `0` | Use `apt-get full-upgrade` or `dnf distro-sync` instead of safe upgrade. |
| `TEMPER_CLEANUP` | `1` | Remove orphaned packages and clean caches after updating. |
| `TEMPER_TIMEZONE` | `UTC` | IANA timezone; empty keeps the current one. |
| `TEMPER_NTP` | `1` | Enable NTP (existing chrony/chronyd, else systemd-timesyncd, else install chrony). |
| `TEMPER_HOSTNAME` | *(empty)* | Hostname to set and map to `127.0.1.1` in `/etc/hosts`; empty keeps it. |
| `TEMPER_LOCALE` | `en_US.UTF-8` | UTF-8 locale to generate and configure; empty skips. |
| `TEMPER_QEMU_AGENT` | `auto` | `auto` installs/starts `qemu-guest-agent` on KVM/QEMU/Proxmox DMI; `yes`/`no` force. |

### Packages, lsd & aliases (module 3 / `packages`)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_PACKAGES` | `curl,wget,git,jq,tmux,htop,btop,ncdu,mtr,rsync,unzip,ca-certificates,gnupg,dnsutils,iproute2,zstd,lsof,tcpdump` | Essentials list (mapped per distro; `btop` best-effort). A failed batch is retried package by package. The Setup `k` checklist edits this same comma-separated value; unknown/custom package names are preserved. |
| `TEMPER_INSTALL_LSD` | `1` | Install `lsd`, deploy the shared config and user symlinks. |
| `TEMPER_LSD_VERSION` | `latest` | `latest` or a pinned release tag (for example `v1.2.0`) for the verified GitHub fallback binary. |
| `TEMPER_LSD_CONFIG_PATH` | `/etc/lsd/config.yaml` | Canonical lsd config path (also written to `/etc/xdg/lsd/config.yaml`). |
| `TEMPER_INSTALL_ALIASES` | `1` | Deploy global aliases and zsh hook. |
| `TEMPER_ALIASES_FILE` | `/etc/profile.d/aliases.sh` | Global aliases file. |

### Memory & ZRAM (module 4 / `memory`)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_ZRAM` | `1` | Enable ZRAM swap. |
| `TEMPER_ZRAM_SIZE` | `min(ram / 2, 4096)` | MiB number or formula: `ram`, `ram / N`, `min(ram / N, M)`; minimum 16 MiB. |
| `TEMPER_ZRAM_ALGO` | `zstd` | `zstd`, `lz4`, `lzo`, `lzo-rle`, `lz4hc`, `deflate`, `842`; unsupported kernel algorithms fall back to `lz4`, `lzo-rle`, `lzo`. |
| `TEMPER_ZRAM_PRIORITY` | `100` | ZRAM swap priority (`1`-`65535`). |
| `TEMPER_ZRAM_METHOD` | `auto` | `auto` (generator, then zram-tools on Debian, then native unit), `generator`, `zram-tools`, or `unit`. |
| `TEMPER_SWAPFILE` | `0` | Create a low-priority emergency disk swapfile. |
| `TEMPER_SWAPFILE_SIZE` | `2G` | Swapfile size (`2G`, `512M`, or MiB number; minimum `64M`). |
| `TEMPER_SWAPFILE_PATH` | `/swapfile` | Swapfile path, persisted in `/etc/fstab`. |
| `TEMPER_SWAPFILE_PRIORITY` | `10` | Swapfile priority (`1`-`65535`). |

### Performance tuning (module 5 / `tuned`)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_TUNED` | `1` | Install/configure tuned and activate the custom profile. |
| `TEMPER_TUNED_PROFILE` | `temper` | Profile name (`/etc/tuned/profiles/<name>/tuned.conf` on tuned >= 2.23 or when profile dirs exist, otherwise `/etc/tuned/<name>/tuned.conf`). |
| `TEMPER_TUNED_BASE_PROFILE` | `auto` | `auto` picks `virtual-guest` on VMs and `throughput-performance` on bare metal, falling back through `virtual-guest`, `throughput-performance`, `balanced`. |
| `TEMPER_BBR` | `1` | Enable TCP BBR + FQ when the `tcp_bbr` module is available (and load it at boot). |
| `TEMPER_SOMAXCONN` | `4096` | `net.core.somaxconn`. |
| `TEMPER_NETDEV_MAX_BACKLOG` | `16384` | `net.core.netdev_max_backlog`. |
| `TEMPER_TCP_MAX_SYN_BACKLOG` | `8192` | `net.ipv4.tcp_max_syn_backlog`. |
| `TEMPER_TCP_FASTOPEN` | `3` | `net.ipv4.tcp_fastopen`. |
| `TEMPER_TCP_TW_REUSE` | `1` | `net.ipv4.tcp_tw_reuse`. |
| `TEMPER_RP_FILTER` | `2` | `rp_filter` for all/default (loose mode keeps container/VPN routing working). |
| `TEMPER_INOTIFY_WATCHES` | `524288` | `fs.inotify.max_user_watches`. |
| `TEMPER_INOTIFY_INSTANCES` | `1024` | `fs.inotify.max_user_instances`. |
| `TEMPER_FILE_MAX` | `2097152` | `fs.file-max`. |
| `TEMPER_SWAPPINESS_ZRAM` | `180` | `vm.swappiness` on ZRAM-only hosts. |
| `TEMPER_SWAPPINESS_DISK` | `60` | `vm.swappiness` when disk swap exists or ZRAM is off. |
| `TEMPER_VFS_CACHE_PRESSURE` | `50` | `vm.vfs_cache_pressure`. |
| `TEMPER_DIRTY_BACKGROUND_RATIO` | `5` | `vm.dirty_background_ratio`. |
| `TEMPER_DIRTY_RATIO` | `10` | `vm.dirty_ratio`. |

### Systemd & logging (module 6 / `systemd`)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_SYSTEMD` | `1` | Enable the systemd and limits drop-ins. |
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

### Admin user, SSH keys & SSH hardening (module 7 / `ssh`)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_ADMIN_USER` | *(empty)* | Non-root sudo admin username; empty skips user creation. |
| `TEMPER_ADMIN_PASSWORD` | *(empty)* | Password set via `chpasswd` (never logged or saved). Empty keeps key-only/current password. |
| `TEMPER_SUDO_GROUP` | `auto` | Sudo group (`sudo` on Debian, `wheel` on RedHat, or custom). |
| `TEMPER_SUDO_NOPASSWD` | `0` | `1` writes `NOPASSWD: ALL` to `/etc/sudoers.d/90-temper-<user>` (validated with `visudo -cf`). |
| `TEMPER_SSH_PUBKEY` | *(empty)* | Raw OpenSSH public key line(s) to install; validated with `ssh-keygen -l -f`. |
| `TEMPER_SSH_KEY_FILE` | *(empty)* | Path to a file containing OpenSSH public key(s). |
| `TEMPER_SSH_KEY_URL` | *(empty)* | Explicit HTTPS URL fetched once for public key(s); never stored. |
| `TEMPER_SSH_IMPORT_ROOT_KEYS` | `0` | Import keys from existing `/root/.ssh/authorized_keys`. |
| `TEMPER_SSH_KEY_TARGET_USER` | *(admin user or `root`)* | User whose `~/.ssh/authorized_keys` receives keys. |
| `TEMPER_SSH_HARDEN` | `1` | Write and apply the SSH hardening drop-in (`/etc/ssh/sshd_config.d/99-temper-hardening.conf`). |
| `TEMPER_SSH_PORT` | `22` | SSH listening port (service, socket drop-in, SELinux, firewall, fail2ban). |
| `TEMPER_PERMIT_ROOT_LOGIN` | `prohibit-password` | `no`, `prohibit-password` or `yes` (subject to anti-lockout). |
| `TEMPER_SSH_PASSWORD_AUTH` | `yes` | `yes` or `no` (subject to anti-lockout). |
| `TEMPER_SSH_ALLOW_TCP_FORWARDING` | `yes` | `yes`, `local`, `remote` or `no`. |
| `TEMPER_SSH_ALLOW_AGENT_FORWARDING` | `no` | `yes` or `no`. |
| `TEMPER_SSH_X11_FORWARDING` | `no` | `yes` or `no`. |
| `TEMPER_SSH_MAX_AUTH_TRIES` | `3` | `MaxAuthTries`. |
| `TEMPER_SSH_LOGIN_GRACE_TIME` | `30` | `LoginGraceTime` (seconds). |
| `TEMPER_SSH_CLIENT_ALIVE_INTERVAL` | `300` | `ClientAliveInterval` (seconds). |
| `TEMPER_SSH_CLIENT_ALIVE_COUNT_MAX` | `2` | `ClientAliveCountMax`. |
| `TEMPER_SSH_PERMIT_EMPTY_PASSWORDS` | `no` | `PermitEmptyPasswords`. |
| `TEMPER_SSH_ROLLBACK` | `auto` | Temporary SSH rollback guard mode: `auto` (on in interactive, off in unattended), `yes`, or `no`. |
| `TEMPER_SSH_ROLLBACK_TIMEOUT` | `120` | Seconds before an unverified SSH change is automatically rolled back (10-3600). |
| `TEMPER_SSH_ROLLBACK_AUTO_DISARM` | `1` | Automatically disarm the guard when a new successful SSH login is detected. |

### Firewall, fail2ban & automatic updates (module 8 / `security`)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_FIREWALL` | `1` | Configure `ufw` (Debian family) or `firewalld` (RedHat family): deny incoming, allow outgoing, allow SSH first. |
| `TEMPER_FIREWALL_PORTS` | *(empty)* | Extra allowed ports, for example `80/tcp,443/tcp,443/udp,8080,9000:9010/tcp`. |
| `TEMPER_FIREWALL_DOCKER_PROTECT` | `0` | Enable the `DOCKER-USER` inbound guard for published Docker ports. |
| `TEMPER_FAIL2BAN` | `1` | Install and configure fail2ban. |
| `TEMPER_FAIL2BAN_BACKEND` | `systemd` | fail2ban backend. |
| `TEMPER_FAIL2BAN_BANACTION` | `auto` | `auto` (nftables-multiport, installs nftables, falls back to iptables-multiport), or an explicit action name. |
| `TEMPER_FAIL2BAN_BANTIME` | `1h` | Initial ban duration (incremental banning enabled). |
| `TEMPER_FAIL2BAN_FINDTIME` | `10m` | Detection window. |
| `TEMPER_FAIL2BAN_MAXRETRY` | `5` | Failures before ban. |
| `TEMPER_FAIL2BAN_IGNOREIP` | *(empty)* | Extra ignoreip entries (comma/space separated); `127.0.0.1/8 ::1` always present. |
| `TEMPER_FAIL2BAN_IGNORE_SSH_CLIENT` | `auto` | `auto`/`yes` adds the current SSH client IP to `ignoreip`; `no` disables. |
| `TEMPER_UNATTENDED_UPGRADES` | `1` | Enable security-only automatic updates (`unattended-upgrades` / `dnf-automatic`). |
| `TEMPER_UNATTENDED_AUTO_REBOOT` | `0` | Allow automatic reboot after updates (off by default). |
| `TEMPER_UNATTENDED_REBOOT_TIME` | `02:00` | Reboot time when auto-reboot is enabled. |
| `TEMPER_EPEL_ON_RHEL` | `1` | Install EPEL on RedHat family when fail2ban is not in base repositories. |

### Container runtime (module 9 / `containers`)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_CONTAINER_RUNTIME` | `none` | `none`, `docker` (Docker CE) or `podman` (Podman + official Docker Compose, never `podman-compose`). |
| `TEMPER_DOCKER_REPO` | `official` | Docker source: `official` (download.docker.com) or `distro` (native packages). |
| `TEMPER_PODMAN_REPO` | `distro` | Podman source: `distro` or `backports` (Debian when a backports repo exists). |
| `TEMPER_COMPOSE_SOURCE` | `github` | Compose binary for Podman: `github` (official binary, SHA-256 verified) or `distro`. |
| `TEMPER_DOCKER_GROUP` | `1` | Add the admin user to the `docker` group (root-equivalent). |
| `TEMPER_DOCKER_LOG_MAX_SIZE` | `10m` | `daemon.json` `log-opts.max-size`. |
| `TEMPER_DOCKER_LOG_MAX_FILE` | `3` | `daemon.json` `log-opts.max-file`. |
| `TEMPER_DOCKER_LIVE_RESTORE` | `true` | `daemon.json` `live-restore`. |
| `TEMPER_DOCKER_USERLAND_PROXY` | `false` | `daemon.json` `userland-proxy`. |
| `TEMPER_COMPOSE_VERSION` | `latest` | `latest` or pinned `vX.Y.Z` for official Docker Compose. |
| `TEMPER_PODMAN_LINGER` | `1` | Enable `loginctl enable-linger` and user-level `podman.socket` for the admin user. |
| `TEMPER_PODMAN_DOCKER_SOCKET` | `1` | Install `podman-docker` and persist `/run/docker.sock`, plus per-user `DOCKER_HOST` profile script. |

## Launcher environment

`scripts/run.sh` accepts:

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_RELEASE_TAG` | `latest` | Release tag to download (for example `v2.0.0`). |
| `TEMPER_REPO` | `MahdiAkrami01/temper` | GitHub repository that hosts release assets. |

## Build from source

Install a Rust toolchain and the `x86_64-unknown-linux-musl` target (plus a
musl C compiler for the TLS crypto dependency on x86_64), then:

```bash
cargo build --release --locked --target x86_64-unknown-linux-musl
```

The binary is written to `target/x86_64-unknown-linux-musl/release/temper`.
