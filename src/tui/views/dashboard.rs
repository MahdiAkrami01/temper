// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::modules;
use crate::sys::MODULE_ORDER;
use crate::tui::app::App;
use crate::tui::theme;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else if max <= 1 {
        "…".to_string()
    } else {
        let mut out: String = text.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

fn module_lines(app: &App, module: &str) -> Vec<String> {
    let s = &app.settings;
    match module {
        "proxy" => {
            let url = if s.proxy_url.trim().is_empty() {
                "(no URL saved)"
            } else {
                "(URL saved)"
            };
            vec![
                format!("Proxy: {}", modules::proxy::proxy_badge_text(s)),
                format!("{}  scope={}", url, s.proxy_scope),
                format!("enabled={} targets apt/dnf/env/ctr", s.proxy_enabled),
            ]
        }
        "system" => vec![
            format!("updates={} upgrade={}", s.update, s.distro_upgrade),
            format!("cleanup={} ntp={}", s.cleanup, s.ntp),
            format!("tz={} locale={}", s.timezone, s.locale),
        ],
        "packages" => vec![
            format!("lsd={} version={}", s.install_lsd, s.lsd_version),
            format!("aliases={} file={}", s.install_aliases, s.aliases_file),
            format!(
                "extra={}",
                if s.extra_packages.is_empty() {
                    "(none)"
                } else {
                    &s.extra_packages
                }
            ),
        ],
        "memory" => vec![
            format!("zram={} size={}", s.zram, s.zram_size),
            format!("algo={} priority={}", s.zram_algo, s.zram_priority),
            format!(
                "swapfile={} {} @ {}",
                s.swapfile, s.swapfile_size, s.swapfile_path
            ),
        ],
        "tuned" => vec![
            format!("profile={} base={}", s.tuned_profile, s.tuned_base_profile),
            format!("BBR={} rp_filter={}", s.bbr, s.rp_filter),
            format!(
                "swappiness zram={} disk={}",
                s.swappiness_zram, s.swappiness_disk
            ),
        ],
        "systemd" => vec![
            format!(
                "storage={} compress={}",
                s.journald_storage, s.journald_compress
            ),
            format!(
                "system max={} runtime={}",
                s.journald_system_max_use, s.journald_runtime_max_use
            ),
            format!(
                "nofile system={} user={} limits={}",
                s.system_nofile, s.user_nofile, s.limits_nofile
            ),
        ],
        "ssh" => vec![
            format!(
                "admin={} port={}",
                if s.admin_user.is_empty() {
                    "(root)"
                } else {
                    &s.admin_user
                },
                s.ssh_port
            ),
            format!("harden={} root={}", s.ssh_harden, s.permit_root_login),
            format!(
                "password={} max_tries={}",
                s.ssh_password_auth, s.ssh_max_auth_tries
            ),
        ],
        "security" => vec![
            format!(
                "firewall={} ports={}",
                s.firewall,
                if s.firewall_ports.is_empty() {
                    "(none)"
                } else {
                    &s.firewall_ports
                }
            ),
            format!("fail2ban={} backend={}", s.fail2ban, s.fail2ban_backend),
            format!(
                "auto-updates={} reboot={}",
                s.unattended_upgrades, s.unattended_auto_reboot
            ),
        ],
        "containers" => vec![
            format!(
                "runtime={}",
                if s.container_runtime.is_empty() {
                    "none"
                } else {
                    &s.container_runtime
                }
            ),
            format!("docker={} podman={}", s.docker_repo, s.podman_repo),
            format!("compose={} version={}", s.compose_source, s.compose_version),
        ],
        _ => Vec::new(),
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = Layout::vertical([
        Constraint::Percentage(33),
        Constraint::Percentage(33),
        Constraint::Percentage(34),
    ])
    .spacing(1)
    .split(area);
    for (row_idx, row_area) in rows.iter().enumerate() {
        let cols = Layout::horizontal([
            Constraint::Percentage(33),
            Constraint::Percentage(33),
            Constraint::Percentage(34),
        ])
        .spacing(1)
        .split(*row_area);
        for (col_idx, col_area) in cols.iter().enumerate() {
            let idx = row_idx * 3 + col_idx;
            let Some(module) = MODULE_ORDER.get(idx).copied() else {
                continue;
            };
            let selected = app.selected[idx];
            let focused = app.dashboard_index == idx;
            let border_style = if focused {
                theme::border_focus()
            } else if selected {
                theme::border()
            } else {
                theme::dim()
            };
            let title = format!(" {} {} ", if selected { "[x]" } else { "[ ]" }, module);
            let block = Block::default()
                .borders(Borders::ALL)
                .border_style(border_style)
                .style(if focused {
                    theme::panel()
                } else {
                    theme::base()
                })
                .title(Span::styled(
                    title,
                    if focused {
                        theme::accent()
                    } else {
                        theme::bold()
                    },
                ));
            let inner = block.inner(*col_area);
            frame.render_widget(block, *col_area);
            let max_width = inner.width.saturating_sub(1) as usize;
            let max_summary_lines = inner.height.saturating_sub(1) as usize;
            let mut lines = Vec::new();
            lines.push(Line::from(Span::styled(
                truncate(modules::label(module), max_width),
                theme::muted(),
            )));
            for line in module_lines(app, module)
                .into_iter()
                .take(max_summary_lines)
            {
                lines.push(Line::from(Span::styled(
                    truncate(&line, max_width),
                    theme::base(),
                )));
            }
            let paragraph = Paragraph::new(lines).style(if focused {
                theme::panel()
            } else {
                theme::base()
            });
            frame.render_widget(paragraph, inner);
        }
    }
}
