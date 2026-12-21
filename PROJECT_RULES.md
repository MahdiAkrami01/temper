# temper — Project Rules, Architecture & Roadmap (Source of Truth)

All contributors and coding agents MUST follow this file strictly across every phase.

## 1. Core Identity & Non-Negotiable Constraints
- **Product Scope:** temper is a focused **Linux Server Configuration Manager & VPS Provisioner** covering settings, security, networking, services, packages, storage and containers with real CRUD, safe guards, confirmation and audit. It intentionally excludes file managers, process monitors (`htop`/`btop`), and web/database hosting panels.
- **Deliverable:** Single static Linux musl binary (`amd64` & `arm64`) supporting Debian/Ubuntu (`apt`) and RHEL/Rocky/Alma/Fedora (`dnf`).
- **License:** **GNU AGPLv3 (`AGPL-3.0-or-later`)** headers and `LICENSE` MUST remain intact everywhere.
- **Public Copy (`README.md`):**
  - Short and clean (~65–75 lines max), peer-to-peer tone, zero hype.
  - **NEVER** mention Rust, Ratatui, or implementation libraries in `README.md` taglines, intros, or feature lists.
  - Keep a prominent `> [!WARNING]` **Under heavy development (pre-1.0)** callout near the top until `v1.0.0`.
  - Quick Start shows ONLY the single `curl | sudo sh` launcher command (no manual `--install`, `--update`, `wget`, or giant CLI walls — put all CLI/fleet/build docs in `docs/configuration.md`).
  - Release badge MUST include `?include_prereleases&style=flat-square`.
  - While pre-1.0, `README.md` launcher URL points to `https://raw.githubusercontent.com/MahdiAkrami01/temper/main/scripts/run.sh`.
- **Commits:** Conventional Commits + Gitmoji, clean and human-crafted (no boilerplate AI spam).

## 2. Versioning & Release Policy
- **Pre-1.0 Track:** All versions before `v1.0.0` use `0.x` SemVer and MUST be published as GitHub **Pre-releases** (`.github/workflows/release.yml` auto-sets `--prerelease` for `v0.*` and `*-*`).
- **Strict Pre-1.0 SemVer:** every feature pass uses `0.<minor>.0-pre.<n>`, milestone stabilization uses `0.<minor>.0`, and hotfixes use `0.<minor>.<patch>`.
- **Auto-Push & Pre-Release Every Pass:** after the 4 mandatory checks pass and `dist/temper` is verified, commit on `main`, create the annotated tag `v<Cargo.toml version>` and push `main` plus the tag so GitHub Actions publishes the Pre-release.
- **Hard Stability Gate:** **NEVER** bump to `1.0.0` or tag `v1.0.0` unless the maintainer explicitly instructs to freeze and release `v1.0.0`.
- **Pre-Release Resolution:** Both `scripts/run.sh` and `src/selfupdate.rs` resolve the tag from `https://github.com/<repo>/releases.atom` first whenever `/releases/latest` 404s/ignores pre-releases or `TEMPER_PRERELEASE=1`/`TEMPER_CHANNEL=beta|pre` is set (the Atom feed lives on `github.com`, so it avoids the unauthenticated API 60 req/h limit). Only if the feed fails do they fall back to the GitHub API `/releases?per_page=1` with `Accept: application/vnd.github+json`, `User-Agent: temper` and `Authorization: Bearer $GITHUB_TOKEN` when the token is set.

## 3. UI/UX Standards (Web-Panel-Grade TUI)
- **Fully Framed Geometry & Uniform Padding:** Every pane sits inside crisp borders/dividers — ZERO floating or unframed elements. Apply the shared `padded_inner()` helper (1 cell left/right when width allows) to every bordered pane and modal. No ad-hoc leading spaces: padding is the only source of horizontal inset.
- **Top Header Bar (height 3):** `temper vX.Y.Z` + `[DRY-RUN]` (only when active) + active breadcrumb + accent Preset Badge (`🏷 <preset_name>` when `TEMPER_PRESET_NAME` is non-empty) + clickable `[i] About` (inverted accent pill while About is active). `OS • hostname` is NEVER rendered in the header.
- **Bottom Telemetry Bar (height 3):** one framed `htop`-style strip. CPU, RAM and Disk use the exact same meter + compact value + percent shape; then Load and compact rates (`↓5.8K ↑2.7K`). `OS • hostname` is right-aligned on the same strip, and an active status toast replaces that right side until cleared. Every span (including filler) shares one background color — no two-tone tail. There is NO permanent keybinding/help row. `metrics::bar()` must always show a visible mark for a non-zero percentage.
- **Left Sidebar:** Collapsible (`Ctrl+B` / click / `F2` focus), vertically scrollable, grouped under uppercase categories with real indented tree connectors (`▼ GROUP`, `├─ child`, `└─ child`). Tasteful 1-cell UTF-8 icons (with clean ASCII fallbacks) are allowed and encouraged for the header brand, group headers and sidebar items, each colored per group; icons must never break `display_width` alignment. Menu names must accurately describe their views (`Import/Exp` exports/imports presets, `Schedules` covers Cron + Timers, `Host & Time` covers identity/time/locale/power) while `Section::id()` stays stable for saved UI state. Starts focused on launch.
- **Semantic Coloring:** Views use the semantic palette (interface/device names cyan-bold, IPv4 magenta, IPv6 blue, MAC amber, CIDR cyan, state badges green/amber/red/muted, Docker blue, Podman magenta) so no pane is an uncolored wall of text. All spans are built at render time from cached state (zero render I/O), and per-span wrapping preserves colors without `…` truncation.
- **Keyboard-First Navigation:** Startup focus is the Sidebar. `↑/↓` (and `j/k`) move across visible groups and children; `Space`/`Enter`/`←`/`→` collapse or expand groups and open children; `Enter`/`→`/`l` opens a child section and focuses Content. `F2`, `Shift+Tab` and `Ctrl+←` toggle Sidebar/Content. In Content, `Esc` returns to the Sidebar (Setup walks Tree → Modules → Sidebar; an active filter clears first), and `←` at the left edge returns to the Sidebar. `q` and `Ctrl+C` quit. The focused pane uses `border_focus()`; unfocused panes use `border()`.
- **Toggleable About:** `[i] About` in the header, `F1` and `i` toggle About without losing the current screen. `about_return` remembers the exact `(Section, NavFocus)`; toggling again or pressing `Esc` restores it (fallback Dashboard) without resetting the previous view's scroll, selection or sub-view.
- **Strict Sub-Tabs:** The sidebar has five groups — `MONITOR`, `SYSTEM`, `NETWORK`, `SECURITY`, `TEMPER` (group titles ≤ 11 chars). A sub-tab bar appears ONLY for the eleven active cohesive multi-view sections: `Diagnostics` (`Health | Triage | Hardware`), `Storage` (`Disks | Mounts | Swap | Cleanup`), `Cron` (`Cron | Timers`), `Containers` (`Stacks | Containers | Images | Runtime`), `Packages` (`Updates | Installed | Repos`), `Kernel` (`Sysctl | Modules | Limits`), `Interfaces` (`Interfaces | Routes | ARP`), `Ports` (`Listening | Connections`), `DNS & Hosts` (`DNS | Hosts`), `SSH` (`Config | Logins`) and `State` (`Config | Manifest | Activity`). Every other section renders zero sub-tab rows.
- **5-Tier Semantic Color Policy:** Green = healthy/active/positive, red = failure/danger/hard block, amber = caution/exposure/attention, muted = neutral/benign-off/optional (never red for a benign `off`/`disabled`), accent = names/ports/units, plus the network palette (IPv4 magenta, IPv6 blue, MAC amber, CIDR cyan). `theme::state_badge()` is the shared implementation.
- **Universal Visible Scrollbars:** Every scrollable pane, list, table and modal renders the shared `render_scrollbar()` track (`█`/`░`, ASCII `#`/`.`) whenever `total > visible`, reserving 1-2 columns so text never collides with it.
- **Universal Loading Spinners:** Every async view/pane with a background `rx.is_some()` renders the animated `loading_line()` spinner on initial/empty load and shows the spinner in its pane title during in-place refresh; no static loading string and no silent refresh.
- **Clean Table/Header Separation:** A status/summary strip above a data table uses clean semantic pills (no duplicated backend text) and is separated from the sortable column header by a 1-line `─` divider in `theme::border()`.
- **Columnar Logs & Unified Port Map:** Journal entries render as `DATE / PRIO / SERVICE / MESSAGE` with colored priority pills and wrapped messages (zero truncation). `Network -> Ports` correlates listening socket -> process/PID -> container -> firewall verdict, and Firewall rules show a `USED` badge (owner or `Unused`). `ufw` and `firewalld` are both first-class read/write backends, and the SSH/loopback/`$SSH_CLIENT` guards apply to both.
- **Value-First Multi-Line Lists:** Use `Label ──── Value` rows (`value_lines`) with amber `●` when modified and `[✓]`/`[ ]` checkboxes. `wrap_text()` wraps by terminal display width, word-aware with char-boundary fallback for long tokens (URLs, paths, hashes). NEVER truncate readable content with `…` or `.take(width)`; only fixed 1-line header/telemetry chrome may truncate. Long values wrap onto hanging-indent continuation lines, `max_scroll` is computed from wrapped visual lines, and `HitMap` rects span every visual line of an entry. Descriptions belong only inside Edit/Enum/picker modals.
- **Dense Data Tables & Sortable Headers:** Dense multi-row data tables (audit/ports/firewall/services/storage tables) MAY use compact one-line rows clipped with `…` for scannability, but MUST pair them with a pinned detail strip or Enter modal showing the full unwrapped content. Every column-header table supports clickable sorting with a visible `ASC ▲` / `DESC ▼` indicator, and rendering plus row actions MUST read from the exact same sorted accessor.
- **Tables Over Key-Value Rows:** NEVER use `value_lines` / `styled_value_lines` (`Label ──── Value`) for multi-column tabular lists where values contain multiple fields of varying lengths; it produces jagged right-aligned vs wrapped zigzag rows. Every multi-column list renders as an aligned column table: fixed-width header row + 1-line `─` divider (`theme::border()`) + 1-line aligned semantic rows (`truncate_width` + full-width `pad_to_width` in `theme::selected()` on the selected row) + two-pass `split_scrollbar`/`draw_scrollbar` + a pinned 1–2 line Detail Strip below a `─` divider showing the full unwrapped content of the selected row. Keep `value_lines` / `styled_value_lines` strictly for genuine 2-column key-value settings/cards (`Dashboard`, `Host & Time`, `DNS`, `Proxy`, `SSH Config`, `Sysctl`, `Limits`, `Runtime`, `About`, `Setup`).
- **Clean Modals:** Clear and fill the backdrop with solid `theme::base()` before drawing the centered card so nothing bleeds through behind it. Every non-selected modal span uses `PANEL_BG` (via `theme::on_panel`); only the highlighted row (`SELECT_BG`) and cursor cell (`ACCENT`) differ. Modal height fits its content. Clicking outside dismisses dismissible modals (never an active `SshGuard`), and every modal action hint is a `HitMap` button.
- **Zero Tutorial Chrome:** Full keybindings live ONLY in the `?` Help overlay. Modals and views never show extra navigation/editing tutorials, scroll instructions, toggle hints or permanent keybinding help rows. Keep only compact, clickable domain action labels (`register_hint_buttons` / `render_action_bar`) while every shortcut continues to work silently.
- **About & Self-Update:** About is not a sidebar group. It houses version, license, active paths and update check/install (`u`/`U`). Self-Update never lives in a generic Tools menu.
- **Universal Mouse & Scroll (`HitMap`):** Every sidebar item, sub-tab, row, checkbox, tree arrow, modal button, hint button and footer keycap MUST be clickable; mouse wheel scrolls whichever pane is under the cursor (3 lines/tick, clamped, zero snap-back).
- **Real `TextInput`:** UTF-8-safe cursor movement, `Ctrl+←/→` word jump, `Home/End`, `Ctrl+A/E/U/K/W`, bracketed paste at cursor, multiline support, horizontal scroll.
- **Direct Interactive Controls:** Selectable lists (`Packages` with `[installed]` badges + `+ Add custom`, Proxy Targets, Firewall Presets, Cleanup, Revert) MUST use clickable checkboxes — NEVER raw comma-separated textboxes. Fixed choices use typed Radio Pickers. In Host & Time, `Space` activates the highlighted field (`s` triggers an immediate clock sync).
- **Single Source of Truth & Zero Render I/O:** Dashboard Overview and bottom Telemetry Bar MUST read identical `SystemMetrics` snapshots. NEVER perform disk/subprocess I/O inside `render()` loops; cache state and run system commands on background threads.

## 4. Safety & Defensive Engineering
- **SSH Auto-Rollback (Dead-Man's Switch):** Temporary watchdog timer/cron on interactive SSH changes; auto-disarms on new login; restores snapshot & reopens old port on timeout; leaves zero permanent timer/cron behind.
- **Full Revert / Uninstall:** Every managed file tracked in `/etc/temper/manifest.toml` preserving the earliest baseline backup; critical system packages are never removed.
- **Anti-Lockout Guards:** Never delete active SSH allow rules or blanket/loopback/`$SSH_CLIENT` rules; never ban loopback or `$SSH_CLIENT`; never signal PID 1 or self; require confirmation before stopping/disabling critical services (`ssh`, `dbus`, `journald`, `logind`).
- **Secret Hygiene:** Passwords, SSH private/public keys, and proxy credentials MUST NEVER be written to `/var/log/temper.log`, `/var/lib/temper/audit.jsonl` (mode `0600`, auto-rotated), or `/etc/temper/config.toml` (mode `0600`).
- **Atomic & EXDEV-Safe Writes:** Self-update stages verified binaries in the target binary's own directory before `rename()`.

## 5. Development Workflow & End-of-Pass Checklist
- **Strict Gating:** Never start the next phase until all bugs from the current phase are fixed, tested, and approved.
- **Mandatory Checks (zero warnings/errors):**
  1. `cargo fmt --all -- --check`
  2. `cargo clippy --all-targets -- -D warnings`
  3. `cargo test --locked`
  4. `shellcheck -s sh scripts/run.sh`
- **Local Test Build (`dist/temper`):** At the end of EVERY phase/fix pass, ensure `dist/` is in `.gitignore`, build a release binary (prefer static `x86_64-unknown-linux-musl`, fallback native release) into `dist/temper` (`0755`), verify `--version` and `--health`, and report path, size, and build type.
- **Publish After Verification:** once all checks are green and the build is verified, commit on `main`, tag `v<Cargo.toml version>` and push both so the release workflow publishes the Pre-release.

## 6. Phased Roadmap
- [x] **Phase 1 (`0.1.0-pre.1`):** Pre-1.0 versioning reset, framed Sidebar shell, `HitMap`, wheel scroll, real `TextInput`, unified `SystemMetrics`, `TEMPER_PRESET_NAME` field.
- [x] **Phase 1 Bugfix Pass (`0.1.0-pre.1`):** Fix all 12 audit bugs (word-right whitespace, wheel snap-back, filtered module click index, modal buttons/backdrop & footer clicks, Packages checkbox launch & Inspector removal, render disk-I/O caching, proportional scrollbar & filtered audit scroll, cleanup `/var/tmp` 14d + DNF cache, quick timezone dry-run + resolved DNS read, `/etc/hosts` manifest tracking, `wget` case-insensitive `Location`, `README.md` pre-1.0 notice & links) + `dist/temper` build.
- [x] **Phase 2 (`v0.1.0` Pre-release):**
  - `Users & Access` (`root` + non-root accounts, password via `chpasswd` stdin, lock/unlock, shells, SSH keys with fingerprints, groups checkboxes, `visudo`-validated sudo policy, safe delete).
  - Prioritized & Per-App `Logs` (2-column browser: Priority/Security pinned on top, dynamic systemd service discovery, containers, all journal, severity pills, search, clean-reaping `Live Follow`).
  - `Sync & Revert` — Export/Import in 3 formats (`JSON`, `curl+env`, `curl+base64` / `--config-b64`) with **Preset Name** embedded across all 3 formats & shown in header badge, OSC 52 clipboard copy, Diff preview on import, secrets excluded by default.
  - Full `README.md` streamlining (~70 lines) with fresh Sidebar screenshots.
- [x] **Phase 3 (`v0.2.0` Pre-release) — 7 Selected Pro Operations Features:**
  - [x] **Phase 3A (implemented):** Podman 6 (`pasta`, unprivileged ports, registry mirror), OpenSSH 9.8+ penalty exemption, full `ufw`/`firewalld` management with unified port map, Compose Stacks manager, categorized Disk Cleanup and columnar Logs. New settings: `TEMPER_REGISTRY_MIRROR`, `TEMPER_REGISTRY_MIRROR_INSECURE`, `TEMPER_PODMAN_UNPRIVILEGED_PORTS`, `TEMPER_PODMAN_PASTA`, `TEMPER_SSH_PENALTY_EXEMPT`. Firewall view adds ICMP ping and container-guard controls.
  - [x] **Phase 3B (implemented):** Triage (CPU steal/I/O wait, inodes, OOM history, TCP states), weighted Security Audit with safe one-key fixes and `--audit`, SSL/TLS certificate radar with live probing, the validated systemd Service Wizard and the WireGuard/VPN monitor. New entries: `Section::Triage`, `Section::SecurityAudit`, `Section::Ssl`, `Section::Vpn`, `--audit`, `Overlay::ServiceWizard`.
  1. Incident & Bottleneck Triage (`Dashboard -> Triage`: OOM Killer, Inodes, CPU Steal/I/O Wait, TCP socket states).
  2. Interactive Security Audit + One-Key `[Fix]` + `--audit` CLI (0–100 score, exposed DB ports, account/`.ssh` hygiene, hardening checks).
  3. Compose Stack Manager + `.env` Editor (Docker & Podman; never `down -v`).
  4. SSL / TLS Certificate Radar (Let's Encrypt, Caddy, Nginx/Apache + live TLS probe).
  5. Unified Port -> Process -> Container -> Firewall Map (Kill/Allow/Block).
  6. Systemd Service Wizard (`Services -> [+] New Service`).
  7. WireGuard & VPN Tunnel Monitor (`wg show all dump` + `tun*`/`tap*` interfaces).
  - **Explicitly Excluded:** Config Diff / Time Machine / Drift Snapshot (do NOT build).
- [x] **Phase 4 (`v0.3.0`) Cockpit IA Pass 1:** 5-group sidebar (MONITOR / SYSTEM / NETWORK / SECURITY / TEMPER), cohesive sub-tabs for Diagnostics, Storage, Ports and State, dedicated DNS & Hosts and Proxy views, Host trimmed to identity/time.
- [x] **Phase 4 Cockpit IA Pass 2A (`v0.3.0-pre.5` Pre-release):** live Fail2ban view (jails, banned IPs, guarded ban/unban) and Containers upgraded to `Stacks | Containers | Runtime` with lifecycle actions, log drawer and Docker/Podman/Compose diagnostics.
- [x] **W1 `v0.3.0-pre.6`:** A2A bridge + tracked project rules + pre.5 bugfixes; `Cron | Timers`; `SSH (Config | Logins)`.
- [x] **W2 `v0.3.0-pre.7`:** Packages (`apt`/`dnf`: `Updates | Installed | Repos`) and Kernel (`Sysctl | Modules | Limits`: sysctl, modules, limits, tuned).
- [x] **W3 `v0.4.0-pre.1`:** Storage CRUD (`Disks | Mounts | Swap | Cleanup`: mount/fstab/SMART/swap/usage), Services (filters, override, logs) and Host (locale/power).
- [x] **W4 `v0.4.0-pre.2`:** Interfaces (`Interfaces | Routes | ARP`: UP/DOWN/IP/routes & ARP), advanced Firewall, WireGuard peers and Certbot.
- [x] **W5 `v0.5.0-pre.1`:** Core Server Manager polish + Containers `Images` sub-tab (`Stacks | Containers | Images | Runtime`) + W4 bugfixes.
- [x] **W5 polish `v0.5.0-pre.2`:** Shared clickable sortable headers (`▲/▼`), table alignment fixes and W5 bugfixes.
- [x] **W6 `v0.6.0-pre.1`:** Core Server Manager upgrades (service mask/unit view, user linger/sessions), lsd normalized as a regular package and the file manager removed. Web/database management stays out of core scope.
- [x] **W6 config focus `v0.6.0-pre.2`:** Processes UI removed (admins use `htop`/`btop`), LVM/software RAID/thermal sensors, package hold/info/repo search and safe `/etc` config backup snapshots.
- [x] **W6 fix pass `v0.6.0-pre.3`:** Symlink-safe atomic `/etc` backups, hardened package parsers/inspect, pinned read-only modal hints, compact package action bars and low-severity sysfs/mdstat hardening.
- [x] **W6 polish `v0.6.0-pre.4`:** Atom-feed release resolution (no API rate-limit 403), semantic color palette, 1-cell UTF-8 icons, accurate menu names (`Import/Exp`, `Schedules`, `Host & Time`), `ip -c a`-style network views and carry-over hardening.
- [x] **W6 UX polish `v0.6.0-pre.5`:** 5-tier semantic `state_badge` colors, universal visible scrollbars with reserved tracks (core views and all modals), animated loading spinners, crisp `─` divider above table headers, Dashboard `Server Status` card and deduplicated semantic Firewall status strip.
- [x] **W6 view coverage `v0.6.0-pre.6`:** Two-pass scrollbars with reserved tracks in the remaining views (Setup modules/tree, Import/Exp controls/preview, Revert, Config, About and the runner log), loading spinners in every async title and body, and the 5-tier semantic palette applied across Schedules, DNS & Hosts, Proxy, VPN, SSL and Security Audit. Also adds a base-style spacer before the `[DRY-RUN]` header badge and width-aware wrapping so scrollbars never clip columns.
- [x] **W6 polish fix `v0.6.0-pre.7`:** IFF_UP-aware interface state for loopback/TUN/WireGuard, loopback MAC suppression, full-width styled value rows with padded selection, complete SSH directive colors plus a status-strip divider, and scrollbar count alignment fixes in Modules and the package picker.
- [x] **W6 UX flow `v0.6.0-pre.8`:** Setup-wide action bar with a one-step Preset → Review & Apply flow, pinned Plan/Help hints, in-TUI install/reinstall with an About banner, the `/usr/bin/temper` sudo `secure_path` bridge, an early clean non-root check, consistent per-view action bars and full-width styled value rows.
- [x] **W6 repos CRUD `v0.6.0-pre.9`:** DNF/APT repository management with protected OS sources, atomic toggles and removal, a sortable Repos table with a pinned detail strip, and the Setup/Packages/Users action-bar fixes.
- [x] **W6 global alignment `v0.6.0-pre.10`:** Aligned column tables with pinned detail strips across Storage, Packages, Schedules, Containers, Kernel, Interfaces and SSH Logins; virtual-mount filtering; and the pre.9 Setup/Packages/Users fixes.
- [ ] **Stable `v1.0.0`:** Strictly gated on explicit maintainer sign-off.

## 7. A2A_BRIDGE_V1 Protocol
- Inbound prompts use the compact DSL (`[0]..[N]`, `WIRE`, `GATE`).
- Every final response MUST contain ONLY the `===A2A_REPORT===` block (zero prose outside).
- The report records `TASK`/`STATUS`, `GIT` (commit, tag, pushed, tracked), `CHECKS`, `BIN`, `FILES`, `MATRIX`, `SELF_AUDIT`, `DEVIATIONS_OR_RISKS` and `NEXT_IF_PARTIAL`.
- `SELF_AUDIT` includes `scrollbar`, `spinner` and `color_policy` checks so every future pass enforces the Section 3 UI standards.
- If any gate or item is incomplete, set `STATUS: PARTIAL`, do NOT tag or push, and list the exact remaining items in `NEXT_IF_PARTIAL`.
