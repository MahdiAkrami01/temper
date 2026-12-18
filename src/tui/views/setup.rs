// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::is_truthy;
use crate::modules;
use crate::sys::MODULE_ORDER;
use crate::tui::app::App;
use crate::tui::theme;
use crate::tui::widgets::wrap_text;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Bool,
    Text,
    Password,
}

#[derive(Debug, Clone, Copy)]
pub struct FieldDef {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: FieldKind,
}

const B: FieldKind = FieldKind::Bool;
const T: FieldKind = FieldKind::Text;
const P: FieldKind = FieldKind::Password;

const fn f(key: &'static str, label: &'static str, kind: FieldKind) -> FieldDef {
    FieldDef { key, label, kind }
}

const PROXY_FIELDS: &[FieldDef] = &[
    f("TEMPER_PROXY_URL", "Proxy URL", T),
    f("TEMPER_PROXY_ENABLED", "Proxy enabled", B),
    f("TEMPER_NO_PROXY", "no_proxy list", T),
    f("TEMPER_PROXY_SCOPE", "Scope (persistent|session)", T),
    f("TEMPER_PROXY_APT", "Configure APT", B),
    f("TEMPER_PROXY_DNF", "Configure DNF", B),
    f("TEMPER_PROXY_ENV", "Configure shell env", B),
    f("TEMPER_PROXY_CONTAINERS", "Configure containers", B),
    f("TEMPER_PROXY_PROXYCHAINS", "Configure proxychains4", B),
    f("TEMPER_PROXYCHAINS_CONF", "proxychains conf path", T),
    f("TEMPER_PROXY_REMOVE", "Remove managed proxy", B),
];

const SYSTEM_FIELDS: &[FieldDef] = &[
    f("TEMPER_UPDATE", "Apply package updates", B),
    f("TEMPER_DISTRO_UPGRADE", "Smart distro upgrade", B),
    f("TEMPER_CLEANUP", "Cleanup orphaned packages", B),
    f("TEMPER_TIMEZONE", "Timezone", T),
    f("TEMPER_NTP", "Enable NTP", B),
    f("TEMPER_HOSTNAME", "Hostname (empty=keep)", T),
    f("TEMPER_LOCALE", "UTF-8 locale", T),
    f("TEMPER_QEMU_AGENT", "qemu-guest-agent (auto|yes|no)", T),
];

const PACKAGES_FIELDS: &[FieldDef] = &[
    f("TEMPER_PACKAGES", "Package list", T),
    f("TEMPER_EXTRA_PACKAGES", "Extra packages", T),
    f("TEMPER_INSTALL_LSD", "Install lsd", B),
    f("TEMPER_LSD_VERSION", "lsd version (latest|tag)", T),
    f("TEMPER_LSD_CONFIG_PATH", "lsd config path", T),
    f("TEMPER_INSTALL_ALIASES", "Install global aliases", B),
    f("TEMPER_ALIASES_FILE", "Aliases file path", T),
];

const MEMORY_FIELDS: &[FieldDef] = &[
    f("TEMPER_ZRAM", "Enable ZRAM", B),
    f("TEMPER_ZRAM_SIZE", "ZRAM size formula", T),
    f("TEMPER_ZRAM_ALGO", "ZRAM algorithm", T),
    f("TEMPER_ZRAM_PRIORITY", "ZRAM swap priority", T),
    f(
        "TEMPER_ZRAM_METHOD",
        "ZRAM method (auto|generator|zram-tools|unit)",
        T,
    ),
    f("TEMPER_SWAPFILE", "Enable emergency swapfile", B),
    f("TEMPER_SWAPFILE_SIZE", "Swapfile size (G/M/MiB)", T),
    f("TEMPER_SWAPFILE_PATH", "Swapfile path", T),
    f("TEMPER_SWAPFILE_PRIORITY", "Swapfile priority", T),
];

const TUNED_FIELDS: &[FieldDef] = &[
    f("TEMPER_TUNED", "Manage tuned profile", B),
    f("TEMPER_TUNED_PROFILE", "Profile name", T),
    f("TEMPER_TUNED_BASE_PROFILE", "Base profile (auto|name)", T),
    f("TEMPER_BBR", "Enable TCP BBR/FQ", B),
    f("TEMPER_SOMAXCONN", "net.core.somaxconn", T),
    f("TEMPER_NETDEV_MAX_BACKLOG", "netdev_max_backlog", T),
    f("TEMPER_TCP_MAX_SYN_BACKLOG", "tcp_max_syn_backlog", T),
    f("TEMPER_TCP_FASTOPEN", "tcp_fastopen", T),
    f("TEMPER_TCP_TW_REUSE", "tcp_tw_reuse", T),
    f("TEMPER_RP_FILTER", "rp_filter", T),
    f("TEMPER_INOTIFY_WATCHES", "inotify max_user_watches", T),
    f("TEMPER_INOTIFY_INSTANCES", "inotify max_user_instances", T),
    f("TEMPER_FILE_MAX", "fs.file-max", T),
    f("TEMPER_SWAPPINESS_ZRAM", "swappiness with ZRAM", T),
    f("TEMPER_SWAPPINESS_DISK", "swappiness with disk swap", T),
    f("TEMPER_VFS_CACHE_PRESSURE", "vfs_cache_pressure", T),
    f("TEMPER_DIRTY_BACKGROUND_RATIO", "dirty_background_ratio", T),
    f("TEMPER_DIRTY_RATIO", "dirty_ratio", T),
];

const SYSTEMD_FIELDS: &[FieldDef] = &[
    f("TEMPER_SYSTEMD", "Manage systemd & limits", B),
    f(
        "TEMPER_JOURNALD_STORAGE",
        "journald Storage (persistent|volatile|auto)",
        T,
    ),
    f("TEMPER_JOURNALD_SYSTEM_MAX_USE", "SystemMaxUse", T),
    f("TEMPER_JOURNALD_RUNTIME_MAX_USE", "RuntimeMaxUse", T),
    f("TEMPER_JOURNALD_MAX_RETENTION", "MaxRetentionSec", T),
    f("TEMPER_JOURNALD_COMPRESS", "Compress (yes|no)", T),
    f(
        "TEMPER_JOURNALD_RATE_LIMIT_INTERVAL",
        "RateLimitIntervalSec",
        T,
    ),
    f("TEMPER_JOURNALD_RATE_LIMIT_BURST", "RateLimitBurst", T),
    f("TEMPER_STOP_TIMEOUT", "DefaultTimeoutStopSec", T),
    f("TEMPER_SYSTEM_NOFILE", "system.conf nofile", T),
    f("TEMPER_USER_NOFILE", "user.conf nofile", T),
    f("TEMPER_LIMITS_NOFILE", "limits.conf nofile", T),
];

const SSH_FIELDS: &[FieldDef] = &[
    f("TEMPER_ADMIN_USER", "Non-root admin username", T),
    f("TEMPER_ADMIN_PASSWORD", "Admin password", P),
    f("TEMPER_SUDO_GROUP", "Sudo group (auto|name)", T),
    f("TEMPER_SUDO_NOPASSWD", "Passwordless sudo", B),
    f("TEMPER_SSH_PUBKEY", "SSH public key (multiline ok)", T),
    f("TEMPER_SSH_KEY_FILE", "SSH key file path", T),
    f("TEMPER_SSH_KEY_URL", "SSH key URL", T),
    f(
        "TEMPER_SSH_IMPORT_ROOT_KEYS",
        "Import root authorized_keys",
        B,
    ),
    f("TEMPER_SSH_KEY_TARGET_USER", "Key target user override", T),
    f("TEMPER_SSH_HARDEN", "Harden sshd", B),
    f("TEMPER_SSH_PORT", "SSH port", T),
    f("TEMPER_PERMIT_ROOT_LOGIN", "PermitRootLogin", T),
    f("TEMPER_SSH_PASSWORD_AUTH", "PasswordAuthentication", T),
    f("TEMPER_SSH_ALLOW_TCP_FORWARDING", "AllowTcpForwarding", T),
    f(
        "TEMPER_SSH_ALLOW_AGENT_FORWARDING",
        "AllowAgentForwarding",
        T,
    ),
    f("TEMPER_SSH_X11_FORWARDING", "X11Forwarding", T),
    f("TEMPER_SSH_MAX_AUTH_TRIES", "MaxAuthTries", T),
    f("TEMPER_SSH_LOGIN_GRACE_TIME", "LoginGraceTime", T),
    f("TEMPER_SSH_CLIENT_ALIVE_INTERVAL", "ClientAliveInterval", T),
    f(
        "TEMPER_SSH_CLIENT_ALIVE_COUNT_MAX",
        "ClientAliveCountMax",
        T,
    ),
    f(
        "TEMPER_SSH_PERMIT_EMPTY_PASSWORDS",
        "PermitEmptyPasswords",
        T,
    ),
];

const SECURITY_FIELDS: &[FieldDef] = &[
    f("TEMPER_FIREWALL", "Configure firewall", B),
    f("TEMPER_FIREWALL_PORTS", "Extra firewall ports", T),
    f("TEMPER_FIREWALL_DOCKER_PROTECT", "DOCKER-USER guard", B),
    f("TEMPER_FAIL2BAN", "Install/configure fail2ban", B),
    f("TEMPER_FAIL2BAN_BACKEND", "fail2ban backend", T),
    f("TEMPER_FAIL2BAN_BANACTION", "fail2ban banaction", T),
    f("TEMPER_FAIL2BAN_BANTIME", "fail2ban bantime", T),
    f("TEMPER_FAIL2BAN_FINDTIME", "fail2ban findtime", T),
    f("TEMPER_FAIL2BAN_MAXRETRY", "fail2ban maxretry", T),
    f("TEMPER_FAIL2BAN_IGNOREIP", "fail2ban ignoreip extras", T),
    f(
        "TEMPER_FAIL2BAN_IGNORE_SSH_CLIENT",
        "Ignore current SSH client",
        T,
    ),
    f(
        "TEMPER_UNATTENDED_UPGRADES",
        "Automatic security updates",
        B,
    ),
    f("TEMPER_UNATTENDED_AUTO_REBOOT", "Automatic reboot", B),
    f("TEMPER_UNATTENDED_REBOOT_TIME", "Auto reboot time", T),
    f("TEMPER_EPEL_ON_RHEL", "Enable EPEL on RHEL", B),
];

const CONTAINERS_FIELDS: &[FieldDef] = &[
    f(
        "TEMPER_CONTAINER_RUNTIME",
        "Container runtime (none|docker|podman)",
        T,
    ),
    f("TEMPER_DOCKER_REPO", "Docker repo (official|distro)", T),
    f("TEMPER_PODMAN_REPO", "Podman repo (distro|backports)", T),
    f("TEMPER_COMPOSE_SOURCE", "Compose source (github|distro)", T),
    f("TEMPER_DOCKER_GROUP", "Add admin to docker group", B),
    f("TEMPER_DOCKER_LOG_MAX_SIZE", "Docker log max-size", T),
    f("TEMPER_DOCKER_LOG_MAX_FILE", "Docker log max-file", T),
    f("TEMPER_DOCKER_LIVE_RESTORE", "Docker live-restore", T),
    f("TEMPER_DOCKER_USERLAND_PROXY", "Docker userland-proxy", T),
    f(
        "TEMPER_COMPOSE_VERSION",
        "Compose version (latest|vX.Y.Z)",
        T,
    ),
    f("TEMPER_PODMAN_LINGER", "Enable Podman linger", B),
    f("TEMPER_PODMAN_DOCKER_SOCKET", "Podman Docker socket", B),
];

pub fn module_fields(module: &str) -> &'static [FieldDef] {
    match module {
        "proxy" => PROXY_FIELDS,
        "system" => SYSTEM_FIELDS,
        "packages" => PACKAGES_FIELDS,
        "memory" => MEMORY_FIELDS,
        "tuned" => TUNED_FIELDS,
        "systemd" => SYSTEMD_FIELDS,
        "ssh" => SSH_FIELDS,
        "security" => SECURITY_FIELDS,
        "containers" => CONTAINERS_FIELDS,
        _ => &[],
    }
}

fn truncate(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if text.chars().count() <= max {
        text.to_string()
    } else if max == 1 {
        "…".to_string()
    } else {
        let mut out: String = text.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

fn display_value(kind: FieldKind, value: &str) -> String {
    match kind {
        FieldKind::Bool => {
            if is_truthy(value) {
                "[on]".to_string()
            } else {
                "[off]".to_string()
            }
        }
        FieldKind::Password => {
            if value.is_empty() {
                "(not set)".to_string()
            } else {
                "••••••••".to_string()
            }
        }
        FieldKind::Text => {
            if value.is_empty() {
                "(empty)".to_string()
            } else {
                value.replace(['\r', '\n'], " ↵ ")
            }
        }
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let chunks = Layout::horizontal([Constraint::Percentage(35), Constraint::Percentage(65)])
        .spacing(1)
        .split(area);

    // Checklist pane
    let left_focused = !app.setup.editor_focus;
    let left_title = format!(" Modules ({}/9) ", app.selection_count());
    let left_block = Block::default()
        .borders(Borders::ALL)
        .border_style(if left_focused {
            theme::border_focus()
        } else {
            theme::border()
        })
        .style(theme::base())
        .title(Span::styled(left_title, theme::bold()));
    let left_inner = left_block.inner(chunks[0]);
    frame.render_widget(left_block, chunks[0]);
    let mut left_lines = Vec::new();
    for (idx, module) in MODULE_ORDER.iter().enumerate() {
        let mark = if app.selected[idx] { "✓" } else { " " };
        let text = format!(
            " [{}] {:<10} {}",
            mark,
            module,
            truncate(
                modules::label(module),
                left_inner.width.saturating_sub(15) as usize
            )
        );
        let style = if idx == app.setup.module {
            theme::selected()
        } else if app.selected[idx] {
            theme::base()
        } else {
            theme::muted()
        };
        left_lines.push(Line::from(Span::styled(text, style)));
    }
    left_lines.push(Line::from(""));
    left_lines.push(Line::from(Span::styled(
        " Space toggle • Tab/→ settings",
        theme::dim(),
    )));
    frame.render_widget(Paragraph::new(left_lines).style(theme::base()), left_inner);

    // Settings pane
    let module = MODULE_ORDER
        .get(app.setup.module)
        .copied()
        .unwrap_or(MODULE_ORDER[0]);
    let fields = module_fields(module);
    let right_focused = app.setup.editor_focus;
    let right_title = format!(" {} settings ({}) ", module, fields.len());
    let right_block = Block::default()
        .borders(Borders::ALL)
        .border_style(if right_focused {
            theme::border_focus()
        } else {
            theme::border()
        })
        .style(theme::base())
        .title(Span::styled(right_title, theme::bold()));
    let right_inner = right_block.inner(chunks[1]);
    frame.render_widget(right_block, chunks[1]);

    let view_h = right_inner.height as usize;
    if view_h > 0 {
        let idx = app.setup.editor_index;
        if idx < app.setup.editor_scroll {
            app.setup.editor_scroll = idx;
        } else if idx >= app.setup.editor_scroll + view_h {
            app.setup.editor_scroll = idx + 1 - view_h;
        }
        if fields.is_empty() {
            app.setup.editor_scroll = 0;
        }
    }
    let inner_width = right_inner.width.saturating_sub(1) as usize;
    let label_width = (inner_width / 3).clamp(12, 32);
    let value_width = inner_width.saturating_sub(label_width + 3).max(4);
    let mut lines = Vec::new();
    let start = app.setup.editor_scroll.min(fields.len());
    let end = (app.setup.editor_scroll + view_h).min(fields.len());
    for (idx, def) in fields.iter().enumerate().take(end).skip(start) {
        let selected_row = idx == app.setup.editor_index;
        let val = display_value(def.kind, app.settings.get(def.key));
        let row_text = format!(
            " {} {:<label_width$} {}",
            if selected_row { "›" } else { " " },
            truncate(def.label, label_width),
            truncate(&val, value_width)
        );
        let line = if selected_row {
            Line::from(Span::styled(row_text, theme::selected()))
        } else {
            let val_style = match def.kind {
                FieldKind::Bool => {
                    if is_truthy(app.settings.get(def.key)) {
                        theme::ok()
                    } else {
                        theme::dim()
                    }
                }
                FieldKind::Password => theme::muted(),
                FieldKind::Text => theme::base(),
            };
            Line::from(vec![
                Span::styled(
                    format!("   {:<label_width$} ", truncate(def.label, label_width)),
                    theme::muted(),
                ),
                Span::styled(truncate(&val, value_width), val_style),
            ])
        };
        lines.push(line);
    }
    if fields.is_empty() {
        lines.push(Line::from(Span::styled(
            " No settings exposed for this module",
            theme::muted(),
        )));
    }
    if right_focused && !fields.is_empty() {
        let def = &fields[app.setup.editor_index.min(fields.len() - 1)];
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!(" {}={}", def.key, app.settings.get(def.key)),
            theme::dim(),
        )));
    }
    frame.render_widget(Paragraph::new(lines).style(theme::base()), right_inner);
}

pub fn render_plan(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border_focus())
        .style(theme::base())
        .title(Span::styled(" Review & Confirm Plan ", theme::accent()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    for raw in app.plan_text().lines() {
        let style = if raw.starts_with("[x]") {
            theme::ok()
        } else if raw.starts_with("[ ]") {
            theme::dim()
        } else if raw.starts_with("Nothing has been changed") {
            theme::warn()
        } else if raw.starts_with("OS:") || raw.starts_with("Virtualization:") {
            theme::bold()
        } else if raw.starts_with("  ") {
            theme::muted()
        } else {
            theme::base()
        };
        for wrapped in wrap_text(raw, width) {
            lines.push(Line::from(Span::styled(wrapped, style)));
        }
    }
    let inner_h = inner.height as usize;
    let max_scroll = lines.len().saturating_sub(inner_h);
    if app.plan.scroll > max_scroll {
        app.plan.scroll = max_scroll;
    }
    let paragraph = Paragraph::new(lines)
        .style(theme::base())
        .scroll((app.plan.scroll.min(u16::MAX as usize) as u16, 0));
    frame.render_widget(paragraph, inner);
}
