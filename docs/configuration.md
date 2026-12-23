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
| `--config-b64 <BASE64>` | Decode an exported preset (base64 JSON) and apply its preset name, modules and settings. `TEMPER_CONFIG_B64` works too. |
| `--export-json` | Print the current preset as JSON and exit. |
| `--export-env` | Print the current preset as a curl + `TEMPER_*` env command and exit. |
| `--export-b64` | Print the current preset as a curl + `--config-b64` command and exit. |
| `--proxy-on [URL]` | Apply the proxy immediately, optionally saving a new URL, and exit. |
| `--proxy-off` | Remove temper-managed proxy config, keep the saved URL, and exit. |
| `--health` | Print the live health and verification report and exit (root not required). |
| `--audit` | Run the read-only security audit, print the weighted 0–100 score and per-check remediation hints, and exit (root not required). |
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
- UI state: the last open page (section, active sub-tab and sidebar collapse
  state) is saved atomically with mode `0600` at
  `$XDG_STATE_HOME/temper/ui-state.json`, falling back to
  `$HOME/.local/state/temper/ui-state.json` and finally
  `/tmp/temper-ui-state-<uid>.json`. Override the path with
  `TEMPER_UI_STATE_FILE`. No secrets or settings are stored. `--no-state`
  ignores and does not write it; `--reset-state` deletes it along with saved
  config.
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

## TUI navigation and keys

The interactive manager is keyboard-first: it starts with the Sidebar focused,
and the mouse is optional. The header shows the version, `[DRY-RUN]` when
active, breadcrumb, preset badge, a clickable `[↑ vX.Y.Z]` update pill when a
newer release is known, the always-visible clickable Target User badge
(`👤 <name>`, ASCII `user: <name>`) and a clickable `[i] About`. The single
telemetry strip at the bottom shows CPU/RAM/Disk meters, load, network rates and
`OS • hostname` right-aligned (or the active status message).

Sidebar groups:

- `MONITOR`: Dashboard, Diagnostics (Health | Triage | Hardware), Logs
- `SYSTEM`: Host & Time, Packages (Updates | Installed | Repos), Storage
  (Disks | Mounts | Swap | Cleanup), Services, Schedules (Cron | Timers),
  Containers (Stacks | Containers | Images | Runtime), Kernel
  (Sysctl | Modules | Tuned & Limits)
- `NETWORK`: Interfaces (Interfaces | Routes | ARP), Ports (Listening |
  Connections), DNS & Hosts (DNS | Hosts), Proxy, VPN (Interfaces | Peers |
  Tunnels)
- `SECURITY`: Firewall, Fail2ban (Jails | Config), SSH (Config | Logins),
  Users, SELinux/MAC (SELinux: Status | Booleans | Ports | Denials; AppArmor:
  Status | Profiles | Denials), Certs, Audit
- `TEMPER`: Setup, Import/Exp, Revert, State (Config | Manifest | Activity)

Global keys:

- `↑/↓` or `j/k` move; `Space`/`Enter`/`←`/`→` collapse or expand groups and
  open children; `Enter`/`→`/`l` opens a section and focuses content.
- `F2`, `Shift+Tab` or `Ctrl+←` toggles Sidebar/Content. In content, `Esc`
  returns to the Sidebar (`Setup` walks Tree → Modules → Sidebar, an active
  filter clears first) and `←` at the left edge returns too. `q` and `Ctrl+C`
  quit.
- `[i] About` in the header, `F1` and `i` toggle About and restore the previous
  page on the second press (or `Esc`). `?` opens Help and `Ctrl+K` the command
  palette. Clicking the header Target User badge or pressing `Ctrl+U` opens the
  Target User switcher (`Target User — active account for all modules`) with
  `root`, detected passwd accounts and `+ Custom / new user…`; choosing commits
  via the `target_user` key, saves state (honoring `--dry-run` and `--no-state`)
  and refreshes account-scoped views.

Views:

- `Dashboard` / `Diagnostics`: live views; `r` refreshes and
  `↑/↓`/`PgUp`/`PgDn` scroll. Triage pins CPU steal/I/O wait, inode usage,
  OOM history and TCP socket states with OK/WARN/CRIT badges.
- `Schedules`: `Cron | Timers` sub-tabs switched with `←/→` or `Tab`. The `Cron`
  tab manages `/etc/cron.d/temper-<slug>` files (mode `0644`, dot-free slugs,
  validated five-field schedules or `@reboot|@hourly|@daily|@weekly|@monthly|@yearly`,
  `/etc/passwd` users and single-line commands): `a` creates, `e`/`Enter`
  edits in place, `t` toggles the `#` marker, `R` runs the job now on a
  worker thread, `x` deletes after confirmation and `r` refreshes. The
  `Timers` tab lists `systemctl list-timers --all` with `s` start/stop
  (critical units confirmed), `e` enable/disable, `R` triggers the activated
  unit (`systemctl start <activates>`) and `r` refreshes.
- `Setup`: modules on the left, settings tree on the right. `Space` toggles or
  cycles, `Enter` edits, `←`/`→`/`c` handle groups, `/` filters, `p` presets,
  `k` packages, `t` proxy targets, `R` resets a module, `r` opens the plan.
- `Host & Time`: hostname, timezone, locale (`/etc/locale.conf` `LANG`, written with
  `localectl set-locale` or atomically) and NTP. `Space`/`Enter` edits the
  highlighted field, `s` syncs the clock, `r` refreshes the cached values,
  `R` reboots and `P` powers off after confirmation (both honor `--dry-run`
  and are audited). DNS and `/etc/hosts` live in `DNS & Hosts`.
- `Users & Access`: accounts on the left, details and actions on the right.
  `Tab`/`←`/`→` switch panes, `↑/↓` select, `s` shows/hides system accounts.
  The detail pane shows groups, sudo policy, lock state, systemd `linger`
  and active login sessions. Actions cover password (stdin only),
  lock/unlock, shell, SSH keys, groups, sudo policy, delete, create and
  toggle linger (`loginctl enable-linger`/`disable-linger`).
- Every column-header table (`Services`, `Ports`, `Firewall`, `Audit`) is
  clickable: clicking a column sorts by it with its natural direction and
  clicking the active column flips `▲/▼`.
- `Services`: `/` filters inline (swallowing global keys; `Esc` clears it),
  `f` cycles the state filter (`All | Active | Failed | Inactive`);
  `↑/↓`/`PgUp`/`PgDn`/`Home`/`End` select; `s` starts or stops, `e` enables or
  disables, `R` restarts, `o` edits a multiline drop-in
  `/etc/systemd/system/<unit>.d/override.conf` (mode `0644`, `daemon-reload`),
  `l` jumps to `Logs` focused on the unit's journal, `n` opens the
  new-service wizard (name, description, ExecStart, working directory, user,
  restart policy, environment file, enable-now, live unit preview), `m`
  masks/unmasks (critical units require confirmation), `v` opens the full unit
  file (`systemctl cat`) and `r` refreshes.
- `Containers`: `Stacks | Containers | Images | Runtime` sub-tabs switched
  with `←/→` or `Tab`. Rootless Podman users are discovered across the target
  user, login hint/`SUDO_USER` and passwd accounts; the list tabs aggregate
  multi-owner results with per-owner actions, `.env` ownership and rootless
  owner labels. `Stacks` is the two-pane compose manager: `Tab`/`←`/`→`
  switch, `↑/↓` select, `Enter` runs the highlighted action (`up`, `stop`,
  `restart`, `pull`, `down` without volumes, logs or `.env` editing), `r`
  rediscovers. `Containers` lists every Docker and Podman container with
  state colors; `↑/↓` select, `s` starts or stops (stop is confirmed and
  never removes volumes), `R` restarts, `l` opens the log drawer
  (`logs --tail 200`) and `r` refreshes. `Images` lists Docker and Podman
  images: `p` pulls (`<runtime> <image:tag>`), `x` removes after
  confirmation, `P` prunes DANGLING images only (`image prune -f`, never
  `-a` or volumes) after confirmation and `r` refreshes. `Runtime` shows
  Docker/Podman versions, service state, daemon and registry configuration,
  Compose binaries and `system df` disk usage, and edits the runtime settings
  with row navigation and `Enter`/`Space`; `PodmanConfigScope` selects `System`
  or `User` drop-ins with matching ownership, manifest tracking and service
  restarts, and rootless overrides are flagged with warnings/restarts in
  Runtime and Proxy.
- `DNS & Hosts`: two sub-tabs (`DNS | Hosts`) switched with `←/→` or `Tab`,
  each with a pinned action bar and clamped wheel scrolling. The `DNS` tab
  shows live `resolvectl status`/`statistics` (backend, upstreams, per-link
  DNS/domains, cache) and edits every `resolved.conf(5)` `[Resolve]` directive
  written to `/etc/systemd/resolved.conf.d/99-temper-dns.conf`; `↑/↓` selects a
  field, `Enter`/`Space` edits or cycles it, `a` validates, writes and restarts
  `systemd-resolved`, `P` opens provider presets (Cloudflare and Quad9 DoT,
  Google DoT, Mullvad, stub-listener disable) and `F` flushes the resolved
  cache, `r` refreshes. When `systemd-resolved` is inactive it falls back to
  editing `/etc/resolv.conf` (`nameserver`, `search`, `domain`, `options`).
  The `Hosts` tab edits `/etc/hosts`: `a` adds, `Enter`/`e` edits, `x` deletes
  after confirmation (localhost entries are protected), `r` refreshes.
- `Packages`: `Updates | Installed | Repos` sub-tabs switched with `←/→` or
  `Tab`, supporting both `apt` and `dnf` with `--dry-run` and audit on every
  mutation. `Updates` lists available upgrades (with `[SECURITY]` badges):
  `↑/↓` select, `u` upgrades one package, `U` upgrades all after confirmation,
  `a` installs a validated package name, `s` searches repositories, `v` shows
  package info/files and `r` refreshes the package cache.
  `Installed` lists local packages (held ones carry a `[HELD]` badge):
  `/` filters inline, `a` installs, `h` holds/unholds, `v` shows info/files,
  `s` searches repositories, `x`
  removes after confirmation (the critical-package guard refuses
  `openssh-server`, `sudo`, `systemd`, `glibc`, `libc6`, `bash`, `apt`, `dnf`,
  `rpm`, `dpkg`, `kernel` and `linux-image-*`) and `r` refreshes. `Repos` is a
  read-only list of `sources.list`/`sources.list.d` or `*.repo` entries with
  enabled/disabled badges, scroll and `r` refresh.
- `Kernel`: `Sysctl | Modules | Tuned & Limits` sub-tabs switched with `←/→`
  or `Tab`. `Sysctl` lists curated server keys (18-key metadata) as an aligned
  `KEY | LIVE | PERSISTED | REC | OWNER` table with conflict detection, read
  from `/proc/sys`, `/etc/sysctl.d/99-temper-kernel.conf` and the active tuned
  profile, plus a sysctl drop-in/tuned status strip: `/` filters, `Enter` edits
  a value (`sysctl -w` and persists mode `0644` with key-preserving merges), `a`
  adds any `key=value`, curated sysctl presets are available and `r` refreshes.
  `Modules` parses `/proc/modules` with `/` filter, `l` loads a validated
  module via `modprobe` and `r` refreshes. `Tuned & Limits` shows the active
  `tuned` profile (profile/conf parsing with cycle-safe recursive includes),
  live tuned, journald and nofile values, kernel release/cmdline and
  `/etc/security/limits.conf` plus `limits.d/*.conf` entries with row
  navigation/editing, clamped wheel scroll and `r` refresh.
  `Diagnostics > Hardware` also lists hwmon/thermal-zone temperatures.
- `Storage`: `Disks | Mounts | Swap | Cleanup` sub-tabs switched with `←/→` or
  `Tab`. `Disks` shows `lsblk` block devices, best-effort SMART health,
  top-level directory usage and detected software RAID (`/proc/mdstat`) and
  LVM (`lvs`) volumes. `Mounts` merges `/proc/mounts` with `/etc/fstab`:
  `m` mounts/unmounts after confirmation (protected mounts are refused), `a`
  adds a validated six-field fstab entry (mode `0644` + `daemon-reload`), `r`
  refreshes. `Swap` lists `/proc/swaps`: `a` creates a swapfile (path + size
  such as `/swapfile 2G`, minimum 64 MiB, `0600`, `mkswap`, `swapon`, persisted
  to fstab), `s` toggles swap on/off after confirmation, `r` refreshes.
  `Cleanup` keeps `Space` toggle, `a`/`n` select all/none, `Enter`
  review/apply and `r` rescan.
- `Firewall`: dedicated sidebar item with no sub-tabs, supporting both `ufw`
  and `firewalld`. `a` adds a rule (`<port>[/proto] [from <src>]`, or
  `deny`/`limit <port>[/proto]`), `d` deletes a rule (guarded), `b` bans a
  remote IP (guarded), `u` unbans an IP, `t` enables/disables the firewall
  (SSH is always pre-allowed before enabling UFW), `D` sets the default
  incoming policy (`deny` or `reject`), `p` opens firewall presets, `s` toggles ICMP
  ping, `g` restarts the container port guard and `r` refreshes. Firewall
  rules show a `USED` badge with the owning process/container or `Unused`.
- `SSH`: `Config | Logins` sub-tabs switched with `←/→` or `Tab`. `Config`
  shows the effective `sshd` configuration (from `sshd -T`, falling back to
  sorted `/etc/ssh/sshd_config.d/*.conf` + `/etc/ssh/sshd_config`,
  first-match-wins) with 15 editable directives including
  `PerSourcePenaltyExemptList` on OpenSSH >= 9.8; the top strip shows sshd
  state, `$SSH_CLIENT` and the rollback guard, and edits mark amber
  `● unsaved changes`. `↑/↓` select, `Enter`/`Space` edits or cycles enums,
  `t` runs `sshd -t`, `a` applies safely (validates, refuses or confirms
  `PasswordAuthentication=no` without `authorized_keys`, writes
  `/etc/ssh/sshd_config.d/99-temper-hardening.conf` mode `0600`, updates the
  `ssh.socket` drop-in when the port changes, pre-opens active ufw/firewalld,
  runs `sshd -t` before reload, arms the rollback guard overlay and audits)
  and `r` refreshes. `Logins` lists recent SSH login events with `r` refresh.
- `Fail2ban`: `Jails | Config` sub-tabs switched with `←/→` or `Tab`.
  `Jails` lists active jails and banned IPs: `↑/↓` select, `b` bans a new IP
  in the selected jail (input modal, guarded against loopback and the active
  SSH client), `u` unbans the selected IP after confirmation and `r`
  refreshes. `Config` is the live parity menu for fail2ban settings (enable,
  backend, banaction, bantime, findtime, maxretry, ignoreip and SSH client
  trust) with row navigation and `Enter`/`Space` edit/toggle, `r` refresh.
  Every action honors `--dry-run` and is recorded in the audit trail.
- `SELinux/MAC`: dynamic sidebar label (`SELinux` or `AppArmor`) with unified
  pane chrome. SELinux shows `Status | Booleans | Ports | Denials`; AppArmor
  shows `Status | Profiles | Denials` — sub-tabs switched with `←/→` or `Tab`.
  Tables are filterable (`/`) and aligned with pinned detail strips; `↑/↓`
  selects, `r` refreshes and actions cover runtime/boot mode, boolean toggles,
  port management (with the SSH anti-lockout guard), `restorecon`, profile
  modes and guided policy-tool actions. Every mutation honors `--dry-run` and
  is audited.
- `Interfaces`: `Interfaces | Routes | ARP` sub-tabs switched with `←/→` or
  `Tab`. `Interfaces` lists every link with state, MTU, MAC, addresses and
  traffic: `s` brings it up/down after confirmation (loopback and the
  SSH-carrying interface are refused), `a`/`d` add or delete an address (the
  SSH/loopback guards apply) and `r` refreshes. `Routes` lists IPv4+IPv6
  routes: `a` adds `<dest_cidr> via <gw> [dev <iface>]`, `x` deletes after
  confirmation (the default route is refused while connected over SSH) and
  `r` refreshes. `ARP` lists neighbours: `f` flushes STALE entries after
  confirmation and `r` refreshes. All writes honour `--dry-run` and are
  audited.
- `Ports`: `Listening | Connections` sub-tabs showing `PORT PROTO BIND PROCESS
  CONTAINER FIREWALL`; `a` allows, `x` blocks/removes and `k` kills (all
  guarded).
- `Logs`: two-column browser. Priority sources (SSH/auth, kernel/OOM,
  firewall/fail2ban, temper/audit) are pinned above discovered services,
  containers and the full journal. `↑/↓` chooses a source, `Tab`/`→` enters the
  viewer, `s`/`f` cycle severity, `/` searches, `L` toggles Live Follow, `r`
  reloads. Journal entries render as `DATE PRIO SERVICE MESSAGE` columns with
  wrapped messages. Live Follow kills and reaps its child on every exit path.
- `Diagnostics`: `Health | Triage | Hardware` sub-tabs switched with `←/→`
  or `Tab`; `Hardware` is read-only host details with `↑/↓` scroll and `r`
  refresh.
- `Audit`: weighted score with PASS/WARN/FAIL checks, `↑/↓` select,
  `f` applies the selected safe fix after confirmation, `r` rescans.
- `Certs`: local certificates sorted by expiry with CN, SANs, issuer,
  source and days left, plus a certbot status line (installed, renewal timer).
  `p` probes a live host (5s timeout), `n` issues a certificate
  (`<domains> | <email> | <standalone|nginx|apache|/webroot>`), `R` renews,
  `x` deletes the selected Let's Encrypt certificate after confirmation and
  `r` rescans. Certificate mutations honour `--dry-run` and are audited.
- `VPN`: `Interfaces | Peers | Tunnels` sub-tabs switched with `←/→` or
  `Tab`. `Interfaces` shows WireGuard interfaces, `Peers` lists selectable
  WireGuard peers (handshake age, transfer), and `Tunnels` shows tunnel
  interfaces (including custom names with `tun_flags`) plus VPN services.
  `↑/↓` selects a peer, `a` adds one
  (`<iface> | <pubkey> | <allowed_ips> [| <endpoint>]`), `x` removes it after
  confirmation, `g` generates a one-shot keypair (public + private shown once,
  never logged), `s` brings the interface up/down after confirmation (the
  SSH-carrying interface is refused), `r` refreshes and the wheel scrolls.
- `Revert`: `p` toggles package purge, `r` reviews the revert plan, `u`
  starts a full uninstall.
- `Import / Export`: `n` edits the preset name, `1`/`2`/`3` or `f` switch
  JSON / curl+env / curl+base64, `t` opts into secrets, `c` copies via OSC 52,
  `w` saves a file and `p` imports (with a diff preview before applying).
- `State`: three sub-tabs (`Config | Manifest | Activity`) switched with
  `←/→` or `Tab`; `Config`/`Manifest` show saved files with `b` creating a
  safe timestamped `/etc` configuration backup (secrets excluded, mode `0600`,
  audited), `d` resetting saved config, and `Activity` supports `↑/↓` select,
  `f` status filter cycling and `r` refresh.
- `About`: `u` checks for updates, `U` installs the available update and `a`
  toggles `Auto update check` (backed by `TEMPER_AUTO_UPDATE_CHECK`, default
  `1`). A silent startup check shows a clickable `[↑ vX.Y.Z]` warning pill in
  the header before `[i] About` when a newer release exists without surfacing
  transient offline errors; manual `u` keeps full status/errors.
- Runner view: live wrapped logs, overall gauge, per-module status and elapsed
  time; `↑/↓`/`PgUp`/`PgDn` scroll, `End` follows the tail, `Home` jumps to top.
- SSH verification countdown: after an SSH-changing run a modal shows the new
  port/user and a countdown. A successful new login turns it green; `Enter`/`y`
  confirms manually and `r` rolls back immediately.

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
| `TEMPER_CONFIG_B64` | *(empty)* | Base64 preset payload applied like `--config-b64`. |
| `TEMPER_PRESET_NAME` | *(empty)* | Preset name embedded in exports and shown in the header badge. |
| `TEMPER_STATE_FILE` | `/etc/temper/config.toml` | Saved state path (mode `0600`). |
| `TEMPER_UI_STATE_FILE` | XDG state dir `temper/ui-state.json` | Last open UI page (section, sub-tab, sidebar collapse), mode `0600`. |
| `TEMPER_LAST_MODULES` | *(empty)* | Last selected modules, used to pre-fill the interactive checklist. |
| `TEMPER_LAST_RUN` | *(empty)* | UTC timestamp of the last saved run. |
| `TEMPER_LOG_FILE` | `/var/log/temper.log` | Log path (dry-run defaults to a temp file). |
| `TEMPER_BACKUP_DIR` | `/var/backups` | Parent directory for `temper-<timestamp>/` backups. |
| `TEMPER_MODULES` | `all` | Unattended modules: `all`, or comma list `proxy,system,packages,memory,tuned,systemd,ssh,security,containers`. |
| `TEMPER_DRY_RUN` | `0` | Same as `--dry-run`. |
| `TEMPER_VERBOSE` | `0` | Debug logging. |
| `TEMPER_EXTRA_PACKAGES` | *(empty)* | Extra packages appended to the essentials list (space/comma separated). |
| `TEMPER_PRERELEASE` | `0` | `1` opts into the newest release including pre-releases (resolved via `releases.atom`). `TEMPER_CHANNEL=beta\|pre` does the same. |
| `GITHUB_TOKEN` | *(empty)* | Optional token used only by the GitHub API fallback when the Atom feed is unavailable. |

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
| `TEMPER_AUTO_UPDATE_CHECK` | `1` | Silent startup check for a newer GitHub release; when found, shows a clickable `[↑ vX.Y.Z]` pill in the header before `[i] About` (never surfaces transient offline errors). Toggle in About with `a`. |
| `TEMPER_DISTRO_UPGRADE` | `0` | Use `apt-get full-upgrade` or `dnf distro-sync` instead of safe upgrade. |
| `TEMPER_CLEANUP` | `1` | Remove orphaned packages and clean caches after updating. |
| `TEMPER_TIMEZONE` | `UTC` | IANA timezone; empty keeps the current one. |
| `TEMPER_NTP` | `1` | Enable NTP (existing chrony/chronyd, else systemd-timesyncd, else install chrony). |
| `TEMPER_HOSTNAME` | *(empty)* | Hostname to set and map to `127.0.1.1` in `/etc/hosts`; empty keeps it. |
| `TEMPER_LOCALE` | `en_US.UTF-8` | UTF-8 locale to generate and configure; empty skips. |
| `TEMPER_QEMU_AGENT` | `auto` | `auto` installs/starts `qemu-guest-agent` on KVM/QEMU/Proxmox DMI; `yes`/`no` force. |

### Packages, shell & aliases (module 3 / `packages`)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_PACKAGES` | `curl,wget,git,jq,tmux,htop,btop,ncdu,mtr,rsync,unzip,ca-certificates,gnupg,dnsutils,iproute2,zstd,lsof,tcpdump` | Essentials list (mapped per distro; `btop` best-effort). A failed batch is retried package by package. The Setup `k` checklist edits this same comma-separated value; unknown/custom package names are preserved. |
| `TEMPER_INSTALL_LSD` | `0` | Legacy flag kept for old configs/presets (`1` still requests lsd); `lsd` is normally selected as a regular item in the Packages checklist. |
| `TEMPER_LSD_CUSTOM_CONFIG` | `1` | Deploy temper's default `config.yaml` and user symlinks when `lsd` is installed (`0` skips). |
| `TEMPER_LSD_VERSION` | `latest` | Legacy: `latest` or a pinned release tag for the verified GitHub fallback binary. |
| `TEMPER_LSD_CONFIG_PATH` | `/etc/lsd/config.yaml` | Legacy: canonical lsd config path (also written to `/etc/xdg/lsd/config.yaml`). |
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

### Target user, SSH keys & SSH hardening (module 7 / `ssh`)

| Variable | Default | Description |
| --- | --- | --- |
| `TEMPER_TARGET_USER` | *(empty)* | Primary global target account for all user-scoped settings and modules (SSH keys & sudo, rootless Podman/containers, `~/.config` files, lsd/shell aliases). Empty auto-detects the logged-in sudo user; `root` forces root-only; a non-root name is created if missing. Legacy `TEMPER_ADMIN_USER` remains a compatibility alias and the `target_user` key is also accepted. |
| `TEMPER_ADMIN_PASSWORD` | *(empty)* | Password set via `chpasswd` (never logged or saved). Empty keeps key-only/current password. |
| `TEMPER_SUDO_GROUP` | `auto` | Sudo group (`sudo` on Debian, `wheel` on RedHat, or custom). |
| `TEMPER_SUDO_NOPASSWD` | `0` | `1` writes `NOPASSWD: ALL` to `/etc/sudoers.d/90-temper-<user>` (validated with `visudo -cf`). |
| `TEMPER_SSH_PUBKEY` | *(empty)* | Raw OpenSSH public key line(s) to install; validated with `ssh-keygen -l -f`. |
| `TEMPER_SSH_KEY_FILE` | *(empty)* | Path to a file containing OpenSSH public key(s). |
| `TEMPER_SSH_KEY_URL` | *(empty)* | Explicit HTTPS URL fetched once for public key(s); never stored. |
| `TEMPER_SSH_IMPORT_ROOT_KEYS` | `0` | Import keys from existing `/root/.ssh/authorized_keys`. |
| `TEMPER_SSH_KEY_TARGET_USER` | *(target user or `root`)* | User whose `~/.ssh/authorized_keys` receives keys. |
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
| `TEMPER_SSH_PENALTY_EXEMPT` | `auto` | `PerSourcePenaltyExemptList` (OpenSSH 9.8+ only): `auto` adds the current SSH client, `none` clears it, or give comma/space-separated IPs/CIDRs. Older OpenSSH skips the directive automatically. |

`TEMPER_TARGET_USER` is the primary global target-user setting; legacy
`TEMPER_ADMIN_USER` is accepted as a compatibility alias (the `target_user` and
`admin_user` config keys also parse). The target account resolves from the
non-empty configured target user (including `root`), else the logged-in sudo
user (`SUDO_USER` / `/proc` ancestry), else `/proc/self/loginuid`, else `root`.
In the TUI, click the always-visible header Target User badge (`👤 <name>`,
ASCII `user: <name>`) or press `Ctrl+U` to open the Target User switcher.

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
| `TEMPER_DOCKER_GROUP` | `1` | Add the target user to the `docker` group (root-equivalent). |
| `TEMPER_DOCKER_LOG_MAX_SIZE` | `10m` | `daemon.json` `log-opts.max-size`. |
| `TEMPER_DOCKER_LOG_MAX_FILE` | `3` | `daemon.json` `log-opts.max-file`. |
| `TEMPER_DOCKER_LIVE_RESTORE` | `true` | `daemon.json` `live-restore`. |
| `TEMPER_DOCKER_USERLAND_PROXY` | `false` | `daemon.json` `userland-proxy`. |
| `TEMPER_COMPOSE_VERSION` | `latest` | `latest` or pinned `vX.Y.Z` for official Docker Compose. |
| `TEMPER_PODMAN_LINGER` | `1` | Enable `loginctl enable-linger` and user-level `podman.socket` for the target user. |
| `TEMPER_PODMAN_DOCKER_SOCKET` | `1` | Install `podman-docker` and persist `/run/docker.sock`, plus per-user `DOCKER_HOST` profile script. |
| `TEMPER_PODMAN_UNPRIVILEGED_PORTS` | `1` | Allow rootless containers to bind ports >= 80 (`net.ipv4.ip_unprivileged_port_start=80`). |
| `TEMPER_PODMAN_PASTA` | `auto` | `auto`/`yes`/`no`: set `[network] rootless_port_forwarder = "pasta"` when pasta is installed. |
| `TEMPER_REGISTRY_MIRROR` | *(empty)* | Optional Docker Hub mirror host or URL. Podman gets the bare host, Docker gets an `https://` URL. |
| `TEMPER_REGISTRY_MIRROR_INSECURE` | `0` | Allow an HTTP/insecure registry mirror in Podman. |

Rootless Podman users are discovered across the target user, the login
hint/`SUDO_USER` and passwd accounts. `Stacks`, `Containers` and `Images`
aggregate multi-owner results with per-owner actions, `.env` ownership and
rootless owner labels. Runtime and Proxy writes use `PodmanConfigScope`
(`System` vs `User`) drop-ins with matching ownership, manifest tracking and
service restarts; rootless overrides are surfaced with warnings/restarts.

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
