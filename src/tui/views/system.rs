// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::sys::metrics;
use crate::sys::{cmd::have, format_mb};
use crate::tui::app::App;
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::{
    card_block, draw_scrollbar, loading_line, meter_spans, padded_inner, split_scrollbar,
    styled_value_lines, title_with_spinner,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use ratatui::Frame;
use std::fs;
use std::process::Command;

#[derive(Debug, Clone)]
pub struct SystemDashboard {
    pub os: String,
    pub family: String,
    pub pkg_mgr: String,
    pub kernel: String,
    pub arch: String,
    pub cpu: String,
    pub cores: usize,
    pub virt: String,
    pub hostname: String,
    pub uptime: String,
    // Kept for existing state/test constructors; the dashboard renders the
    // live `metrics::snapshot().load_avg()` value instead.
    #[allow(dead_code)]
    pub load: String,
    pub timezone: String,
    pub ntp: String,
    pub swap_detail: String,
    pub primary_ip: String,
    pub firewall_active: bool,
    pub firewall_backend: String,
    pub firewall_rules_count: usize,
    pub ssh_port: String,
    pub ssh_password_auth: String,
    pub ssh_root_login: String,
    pub fail2ban_state: String,
    pub mac_kind: crate::mac::MacKind,
    pub mac_state: String,
    pub mac_enforcing: bool,
    pub failed_units: usize,
    pub reboot_required: bool,
}

fn capture(program: &str, args: &[&str]) -> Option<String> {
    Command::new(program)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
}

fn format_uptime(seconds: f64) -> String {
    let total = seconds.max(0.0) as u64;
    let days = total / 86400;
    let hours = (total % 86400) / 3600;
    let mins = (total % 3600) / 60;
    if days > 0 {
        format!("{}d {}h {}m", days, hours, mins)
    } else if hours > 0 {
        format!("{}h {}m", hours, mins)
    } else {
        format!("{}m", mins)
    }
}

fn capture_status(program: &str, args: &[&str]) -> Option<(bool, String)> {
    Command::new(program).args(args).output().ok().map(|o| {
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stdout).trim().to_string(),
        )
    })
}

fn collect_primary_ip() -> String {
    let mut ipv4: Option<String> = None;
    let mut ipv6: Option<String> = None;
    if have("ip") {
        if let Some(out) = capture("ip", &["-o", "addr", "show"]) {
            for line in out.lines() {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() < 4 {
                    continue;
                }
                let name = cols[1].trim_end_matches(':');
                if name == "lo"
                    || name.starts_with("docker")
                    || name.starts_with("veth")
                    || name.starts_with("br-")
                {
                    continue;
                }
                let full = cols[3];
                let addr = full.split('/').next().unwrap_or(full);
                if cols[2] == "inet" && !addr.starts_with("127.") {
                    if ipv4.is_none() {
                        ipv4 = Some(addr.to_string());
                    }
                } else if cols[2] == "inet6"
                    && addr != "::1"
                    && !addr.starts_with("fe80")
                    && ipv6.is_none()
                {
                    ipv6 = Some(addr.to_string());
                }
            }
        }
    }
    if let Some(v4) = ipv4 {
        return v4;
    }
    if let Some(v6) = ipv6 {
        return v6;
    }
    "none".to_string()
}

fn collect_swap() -> String {
    let mut names = Vec::new();
    if let Ok(text) = fs::read_to_string("/proc/swaps") {
        for line in text.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 4 {
                names.push(cols[0].to_string());
            }
        }
    }
    let mut detail = if names.is_empty() {
        "no swap".to_string()
    } else {
        names.join(", ")
    };
    if let Some(out) = capture("zramctl", &["--noheadings", "--output", "NAME,ALGORITHM"]) {
        if let Some(line) = out.lines().next() {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 2 {
                detail = format!("{} ({}, algo {})", detail, cols[0], cols[1]);
            }
        }
    }
    detail
}

fn ssh_info() -> (String, String, String) {
    let mut port = "22".to_string();
    let mut password_auth = "yes".to_string();
    let mut root_login = "prohibit-password".to_string();
    let bin = if have("sshd") {
        "sshd".to_string()
    } else if std::path::Path::new("/usr/sbin/sshd").exists() {
        "/usr/sbin/sshd".to_string()
    } else {
        String::new()
    };
    if !bin.is_empty() {
        if let Some(out) = capture(&bin, &["-T"]) {
            for line in out.lines() {
                let mut parts = line.split_whitespace();
                match parts.next() {
                    Some("port") => {
                        if let Some(p) = parts.next() {
                            port = p.to_string();
                        }
                    }
                    Some("passwordauthentication") => {
                        if let Some(v) = parts.next() {
                            password_auth = v.to_ascii_lowercase();
                        }
                    }
                    Some("permitrootlogin") => {
                        if let Some(v) = parts.next() {
                            root_login = v.to_ascii_lowercase();
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    (port, password_auth, root_login)
}

fn firewall_info() -> (bool, String, usize) {
    match crate::firewall::backend() {
        "ufw" => {
            if let Some(out) = capture("ufw", &["status"]) {
                let first = out.lines().next().unwrap_or("").trim();
                let active = first.eq_ignore_ascii_case("Status: active");
                let rules = out
                    .lines()
                    .skip(1)
                    .map(str::trim)
                    .filter(|l| {
                        let u = l.to_ascii_uppercase();
                        u.contains("ALLOW")
                            || u.contains("DENY")
                            || u.contains("REJECT")
                            || u.contains("LIMIT")
                    })
                    .count();
                return (active, "ufw".into(), rules);
            }
            (false, "ufw".into(), 0)
        }
        "firewalld" => {
            let active = capture("firewall-cmd", &["--state"]).as_deref() == Some("running");
            let rules = if active {
                let mut count = 0usize;
                for arg in ["--list-ports", "--list-services"] {
                    if let Some(out) = capture("firewall-cmd", &[arg]) {
                        count += out.split_whitespace().count();
                    }
                }
                count
            } else {
                0
            };
            (active, "firewalld".into(), rules)
        }
        _ => (false, "not installed".into(), 0),
    }
}

fn fail2ban_state() -> String {
    if !have("fail2ban-client")
        && !have("fail2ban-server")
        && !std::path::Path::new("/etc/fail2ban").exists()
    {
        return "not installed".into();
    }
    if let Some((_, out)) = capture_status("systemctl", &["is-active", "fail2ban"]) {
        let s = out.lines().next().unwrap_or("").trim();
        if s == "active" {
            return "active".into();
        }
        if matches!(s, "inactive" | "failed" | "deactivating" | "unknown") {
            return "inactive".into();
        }
    }
    if capture("fail2ban-client", &["status"]).is_some() {
        "active".into()
    } else {
        "inactive".into()
    }
}

fn failed_systemd_units() -> usize {
    capture(
        "systemctl",
        &["list-units", "--state=failed", "--no-legend", "--plain"],
    )
    .map(|out| out.lines().filter(|l| !l.trim().is_empty()).count())
    .unwrap_or(0)
}

fn reboot_required() -> bool {
    if std::path::Path::new("/var/run/reboot-required").exists()
        || std::path::Path::new("/run/reboot-required").exists()
    {
        return true;
    }
    let env = crate::sys::EnvInfo::detect();
    if env.os_family == "rhel" {
        if needs_restarting_exit_reboots(
            Command::new("needs-restarting")
                .arg("-r")
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .ok()
                .and_then(|s| s.code()),
        ) {
            return true;
        }
        if have("dnf")
            && needs_restarting_exit_reboots(
                Command::new("dnf")
                    .args(["needs-restarting", "-r"])
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .ok()
                    .and_then(|s| s.code()),
            )
        {
            return true;
        }
    }
    false
}

/// `needs-restarting -r` exits 1 when a reboot is recommended.
fn needs_restarting_exit_reboots(code: Option<i32>) -> bool {
    code == Some(1)
}

impl SystemDashboard {
    pub fn collect() -> Self {
        let env = crate::sys::EnvInfo::detect();
        let os = env.os_label();
        let kernel = crate::sys::kernel_release();
        let arch = format!("{} ({})", env.arch, env.arch_raw);
        let cpu = crate::sys::cpu_model();
        let hostname = crate::sys::hostname();
        let uptime = fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|t| {
                t.split_whitespace()
                    .next()
                    .and_then(|v| v.parse::<f64>().ok())
            })
            .map(format_uptime)
            .unwrap_or_else(|| "unknown".into());
        let load = fs::read_to_string("/proc/loadavg")
            .ok()
            .map(|t| {
                let parts: Vec<&str> = t.split_whitespace().take(3).collect();
                parts.join(" / ")
            })
            .unwrap_or_else(|| "unknown".into());
        let (timezone, ntp) = if have("timedatectl") {
            let tz = capture("timedatectl", &["show", "-p", "Timezone", "--value"])
                .unwrap_or_else(|| "unknown".into());
            let sync = capture("timedatectl", &["show", "-p", "NTPSynchronized", "--value"])
                .unwrap_or_default();
            let ntp = if sync.is_empty() {
                "unknown".into()
            } else if sync == "yes" {
                "synchronized".into()
            } else {
                "not synchronized".into()
            };
            (tz, ntp)
        } else {
            let tz = fs::read_to_string("/etc/timezone")
                .ok()
                .and_then(|t| t.lines().next().map(str::to_string))
                .unwrap_or_else(|| "unknown".into());
            (tz, "unavailable".into())
        };
        let swap_detail = collect_swap();
        let primary_ip = collect_primary_ip();
        let (firewall_active, firewall_backend, firewall_rules_count) = firewall_info();
        let (ssh_port, ssh_password_auth, ssh_root_login) = ssh_info();
        let fail2ban_state = fail2ban_state();
        let (mac_kind, mac_state, mac_enforcing) = crate::mac::mac_summary_for_dashboard();
        let failed_units = failed_systemd_units();
        let reboot_required = reboot_required();
        Self {
            os,
            family: env.os_family.clone(),
            pkg_mgr: env.pkg_mgr.clone(),
            kernel,
            arch,
            cpu,
            cores: crate::sys::cpu_cores(),
            virt: env.virt_label(),
            hostname,
            uptime,
            load,
            timezone,
            ntp,
            swap_detail,
            primary_ip,
            firewall_active,
            firewall_backend,
            firewall_rules_count,
            ssh_port,
            ssh_password_auth,
            ssh_root_login,
            fail2ban_state,
            mac_kind,
            mac_state,
            mac_enforcing,
            failed_units,
            reboot_required,
        }
    }
}

fn status_style(color: ratatui::style::Color) -> Style {
    Style::default().fg(color).bg(theme::BG)
}

fn mac_status_spans(data: &SystemDashboard) -> Vec<Span<'static>> {
    let style = match data.mac_kind {
        crate::mac::MacKind::SeLinux => {
            if data.mac_state.starts_with("Enforcing") {
                theme::ok()
            } else if data.mac_state.starts_with("Permissive") {
                theme::warn()
            } else {
                theme::err()
            }
        }
        crate::mac::MacKind::AppArmor => {
            if data.mac_enforcing {
                theme::ok()
            } else {
                theme::muted()
            }
        }
        crate::mac::MacKind::None => theme::muted(),
    };
    vec![Span::styled(data.mac_state.clone(), style)]
}

fn server_status_rows(data: &SystemDashboard, width: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();

    // Firewall
    let fw_spans: Vec<Span<'static>> = if data.firewall_backend == "not installed" {
        vec![Span::styled("not installed", theme::muted())]
    } else if data.firewall_active {
        vec![
            Span::styled("ACTIVE", theme::ok()),
            Span::styled(
                format!(
                    " ({}, {} rules)",
                    data.firewall_backend, data.firewall_rules_count
                ),
                theme::muted(),
            ),
        ]
    } else {
        vec![
            Span::styled("INACTIVE", theme::err()),
            Span::styled(format!(" ({})", data.firewall_backend), theme::muted()),
        ]
    };
    lines.extend(styled_value_lines("Firewall", fw_spans, width, false));

    // SSH
    let auth_span = if data.ssh_password_auth == "no" {
        Span::styled("key-only", theme::ok())
    } else {
        Span::styled("password auth", theme::warn())
    };
    let root_style = if matches!(data.ssh_root_login.as_str(), "no" | "prohibit-password") {
        theme::ok()
    } else {
        theme::warn()
    };
    let ssh_spans = vec![
        Span::styled(format!("port {}", data.ssh_port), theme::accent()),
        Span::styled(" │ ", theme::muted()),
        auth_span,
        Span::styled(" │ ", theme::muted()),
        Span::styled(format!("root: {}", data.ssh_root_login), root_style),
    ];
    lines.extend(styled_value_lines("SSH", ssh_spans, width, false));

    // Fail2ban
    let f2b_style = match data.fail2ban_state.as_str() {
        "active" => theme::ok(),
        "inactive" => theme::warn(),
        _ => theme::muted(),
    };
    lines.extend(styled_value_lines(
        "Fail2ban",
        vec![Span::styled(data.fail2ban_state.clone(), f2b_style)],
        width,
        false,
    ));

    // SELinux / AppArmor MAC
    lines.extend(styled_value_lines(
        data.mac_kind.label(),
        mac_status_spans(data),
        width,
        false,
    ));

    // Services
    let svc_spans = if data.failed_units == 0 {
        vec![Span::styled("all healthy", theme::ok())]
    } else {
        vec![Span::styled(
            format!("{} failed", data.failed_units),
            theme::err(),
        )]
    };
    lines.extend(styled_value_lines("Services", svc_spans, width, false));

    // Reboot
    let reboot_spans = if data.reboot_required {
        vec![Span::styled("reboot required", theme::warn())]
    } else {
        vec![Span::styled("up to date", theme::ok())]
    };
    lines.extend(styled_value_lines("Reboot", reboot_spans, width, false));

    // Primary IP
    let ip_spans = if data.primary_ip.is_empty() || data.primary_ip == "none" {
        vec![Span::styled("none", theme::muted())]
    } else {
        vec![Span::styled(data.primary_ip.clone(), theme::ipv4())]
    };
    lines.extend(styled_value_lines("Primary IP", ip_spans, width, false));
    lines
}

fn render_scroll_card(
    frame: &mut Frame,
    app: &mut App,
    area: Rect,
    block: Block<'static>,
    scroll_area: ScrollArea,
    scroll: &mut usize,
    mut build: impl FnMut(usize) -> Vec<Line<'static>>,
) {
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    let mut lines = build(inner.width as usize);
    let visible = inner.height as usize;
    let (content_rect, track) = split_scrollbar(inner, lines.len(), visible);
    if track.is_some() {
        lines = build(content_rect.width as usize);
    }
    let total = lines.len();
    let max_scroll = total.saturating_sub(visible);
    app.scroll_max.insert(scroll_area, max_scroll);
    app.hitmap.add_scroll(content_rect, scroll_area);
    *scroll = (*scroll).min(max_scroll);
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll(((*scroll).min(u16::MAX as usize) as u16, 0)),
        content_rect,
    );
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, *scroll, total, visible);
    }
}

fn render_overview(frame: &mut Frame, area: Rect, app: &mut App) {
    let Some(data) = app.system_state.dashboard.clone() else {
        let title = title_with_spinner(
            app,
            "System Overview",
            app.system_state.dashboard_rx.is_some(),
        );
        let block = card_block(&title, theme::accent(), app.content_focused());
        let inner = padded_inner(&block, area);
        frame.render_widget(block, area);
        app.scroll_max.insert(ScrollArea::System, 0);
        app.hitmap.add_scroll(inner, ScrollArea::System);
        frame.render_widget(
            Paragraph::new(loading_line(app, "Collecting system information"))
                .style(theme::base())
                .scroll((app.system_state.scroll.min(u16::MAX as usize) as u16, 0)),
            inner,
        );
        return;
    };
    let width = area.width as usize;
    let live = metrics::snapshot();
    let loading = app.system_state.dashboard_rx.is_some();
    if width < 80 || area.height < 12 {
        let title = title_with_spinner(app, "System Info", loading);
        let block = card_block(&title, theme::accent(), app.content_focused());
        let mut scroll = app.system_state.scroll;
        let data = data.clone();
        let utf8 = app.glyphs.utf8;
        render_scroll_card(
            frame,
            app,
            area,
            block,
            ScrollArea::System,
            &mut scroll,
            |w| {
                let mut lines: Vec<Line> = Vec::new();
                let rows = [
                    ("OS", data.os.clone()),
                    ("Kernel", data.kernel.clone()),
                    ("Arch", data.arch.clone()),
                    ("CPU", format!("{} ({} cores)", data.cpu, data.cores)),
                    ("Virtualization", data.virt.clone()),
                    ("Hostname", data.hostname.clone()),
                    (
                        "Uptime",
                        format!("{} | load {}", data.uptime, live.load_avg()),
                    ),
                    ("Timezone", format!("{} | NTP {}", data.timezone, data.ntp)),
                    (
                        "SSH",
                        format!(
                            "port {} | password auth {} | root {}",
                            data.ssh_port, data.ssh_password_auth, data.ssh_root_login
                        ),
                    ),
                    (
                        "Firewall",
                        if data.firewall_backend == "not installed" {
                            "not installed".to_string()
                        } else if data.firewall_active {
                            format!(
                                "ACTIVE ({}, {} rules)",
                                data.firewall_backend, data.firewall_rules_count
                            )
                        } else {
                            format!("INACTIVE ({})", data.firewall_backend)
                        },
                    ),
                    ("Services", format!("{} failed", data.failed_units)),
                    (
                        "Reboot",
                        if data.reboot_required {
                            "reboot required".to_string()
                        } else {
                            "up to date".to_string()
                        },
                    ),
                    ("Primary IP", data.primary_ip.clone()),
                ];
                for (label, value) in rows {
                    lines.extend(crate::tui::widgets::value_lines(
                        &format!("{:<14}", label),
                        &value,
                        w,
                    ));
                    if label == "Firewall" {
                        lines.extend(crate::tui::widgets::styled_value_lines(
                            &format!("{:<14}", data.mac_kind.label()),
                            mac_status_spans(&data),
                            w,
                            false,
                        ));
                    }
                }
                let ram_spans = {
                    let mut spans = meter_spans(live.ram_pct, 12, utf8, theme::accent());
                    spans.push(Span::styled(
                        format!(
                            " {} / {} ({:.0}%)",
                            format_mb(live.ram_used_mb),
                            format_mb(live.ram_total_mb),
                            live.ram_pct
                        ),
                        theme::muted(),
                    ));
                    spans
                };
                lines.extend(crate::tui::widgets::styled_value_lines(
                    &format!("{:<14}", "RAM"),
                    ram_spans,
                    w,
                    false,
                ));
                let swap_spans = if live.swap_configured() {
                    let mut spans = meter_spans(live.swap_pct, 12, utf8, theme::ok());
                    spans.push(Span::styled(
                        format!(
                            " {} / {} ({:.0}%) {}",
                            format_mb(live.swap_used_mb),
                            format_mb(live.swap_total_mb),
                            live.swap_pct,
                            data.swap_detail
                        ),
                        theme::muted(),
                    ));
                    spans
                } else {
                    let mut spans = meter_spans(0.0, 12, utf8, theme::ok());
                    spans.push(Span::styled(" Not configured", theme::muted()));
                    spans
                };
                lines.extend(crate::tui::widgets::styled_value_lines(
                    &format!("{:<14}", "Swap"),
                    swap_spans,
                    w,
                    false,
                ));
                let disk_spans = {
                    let mut spans = meter_spans(live.disk_pct, 12, utf8, theme::accent());
                    spans.push(Span::styled(
                        format!(
                            " {:.1} GiB / {:.1} GiB ({:.0}%)",
                            live.disk_used_gb, live.disk_total_gb, live.disk_pct
                        ),
                        theme::muted(),
                    ));
                    spans
                };
                lines.extend(crate::tui::widgets::styled_value_lines(
                    &format!("{:<14}", "Disk /"),
                    disk_spans,
                    w,
                    false,
                ));
                lines
            },
        );
        app.system_state.scroll = scroll;
        return;
    }
    app.scroll_max.insert(ScrollArea::System, 0);
    app.hitmap.add_scroll(area, ScrollArea::System);
    let outer = Layout::vertical([Constraint::Min(0), Constraint::Length(10)]).split(area);
    let top = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
        .spacing(1)
        .split(outer[0]);

    // OS & Hardware card
    let hw_title = title_with_spinner(app, "OS & Hardware", loading);
    let hw_block = card_block(&hw_title, theme::accent(), app.content_focused());
    let mut hw_scroll = app.system_state.hw_scroll;
    let data_hw = data.clone();
    render_scroll_card(
        frame,
        app,
        top[0],
        hw_block,
        ScrollArea::DashboardHw,
        &mut hw_scroll,
        |w| {
            let hw_rows = [
                (
                    "Distro",
                    format!("{}  ({}, {})", data_hw.os, data_hw.family, data_hw.pkg_mgr),
                ),
                ("Kernel", data_hw.kernel.clone()),
                ("Architecture", data_hw.arch.clone()),
                ("CPU", format!("{}  ({} cores)", data_hw.cpu, data_hw.cores)),
                ("Virtualization", data_hw.virt.clone()),
                ("Hostname", data_hw.hostname.clone()),
                ("Uptime", data_hw.uptime.clone()),
                ("Load average", live.load_avg()),
                (
                    "Timezone",
                    format!("{}  |  NTP: {}", data_hw.timezone, data_hw.ntp),
                ),
            ];
            let mut hw_lines: Vec<Line> = Vec::new();
            for (label, value) in hw_rows {
                hw_lines.extend(crate::tui::widgets::value_lines(label, &value, w));
            }
            hw_lines
        },
    );
    app.system_state.hw_scroll = hw_scroll;

    // Resources card with gauges — the same snapshot that feeds the telemetry
    // bar so both always show identical numbers.
    let res_block = card_block("Resources", theme::ok(), app.content_focused());
    let res_inner = padded_inner(&res_block, top[1]);
    frame.render_widget(res_block, top[1]);
    let mem_pct = live.ram_pct;
    let swap_pct = live.swap_pct;
    let disk_pct = live.disk_pct;
    let meter_w = (res_inner.width as usize).saturating_sub(7).max(1);
    let utf8 = app.glyphs.utf8;
    let rows = Layout::vertical([
        Constraint::Length(1), // RAM label
        Constraint::Length(1), // RAM gauge
        Constraint::Length(1), // breathing room
        Constraint::Length(1), // swap label
        Constraint::Length(1), // swap gauge
        Constraint::Length(1), // breathing room
        Constraint::Length(1), // disk label
        Constraint::Length(1), // disk gauge
        Constraint::Min(0),
    ])
    .split(res_inner);
    let ram_title = live.ram_title();
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(ram_title, theme::bold()))).style(theme::base()),
        rows[0],
    );
    let mem_style = status_style(if mem_pct >= 85.0 {
        theme::ERR
    } else {
        theme::ACCENT
    });
    let mut mem_spans = meter_spans(mem_pct, meter_w, utf8, mem_style);
    mem_spans.push(Span::styled(format!(" {:>3.0}%", mem_pct), mem_style));
    frame.render_widget(
        Paragraph::new(Line::from(mem_spans)).style(theme::base()),
        rows[1],
    );
    let swap_title = live.swap_title();
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            swap_title,
            if live.swap_configured() {
                theme::bold()
            } else {
                theme::muted()
            },
        )))
        .style(theme::base()),
        rows[3],
    );
    let swap_style = status_style(if swap_pct >= 85.0 {
        theme::WARN
    } else {
        theme::OK
    });
    let mut swap_spans = meter_spans(swap_pct, meter_w, utf8, swap_style);
    if live.swap_configured() {
        swap_spans.push(Span::styled(format!(" {:>3.0}%", swap_pct), swap_style));
    } else {
        swap_spans.push(Span::styled("   --", theme::muted()));
    }
    frame.render_widget(
        Paragraph::new(Line::from(swap_spans)).style(theme::base()),
        rows[4],
    );
    let disk_title = live.disk_title();
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(disk_title, theme::bold()))).style(theme::base()),
        rows[6],
    );
    let disk_style = status_style(if disk_pct >= 85.0 {
        theme::ERR
    } else {
        theme::ACCENT
    });
    let mut disk_spans = meter_spans(disk_pct, meter_w, utf8, disk_style);
    disk_spans.push(Span::styled(format!(" {:>3.0}%", disk_pct), disk_style));
    frame.render_widget(
        Paragraph::new(Line::from(disk_spans)).style(theme::base()),
        rows[7],
    );

    // Server Status card — focused operational summary (no interface dump).
    let status_title = title_with_spinner(app, "Server Status", loading);
    let status_block = card_block(&status_title, theme::accent(), app.content_focused());
    let mut net_scroll = app.system_state.net_scroll;
    render_scroll_card(
        frame,
        app,
        outer[1],
        status_block,
        ScrollArea::DashboardNet,
        &mut net_scroll,
        |w| server_status_rows(&data, w),
    );
    app.system_state.net_scroll = net_scroll;
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    if app.section == crate::tui::app::Section::Diagnostics {
        return super::diagnostics::render(frame, area, app);
    }
    match app.system_state.subview {
        0 => render_overview(frame, area, app),
        1 => super::health::render(frame, area, app),
        _ => super::triage::render(frame, area, app),
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_restarting_exit_code_one_requests_reboot() {
        assert!(needs_restarting_exit_reboots(Some(1)));
        assert!(!needs_restarting_exit_reboots(Some(0)));
        assert!(!needs_restarting_exit_reboots(Some(2)));
        assert!(!needs_restarting_exit_reboots(Some(-1)));
        assert!(!needs_restarting_exit_reboots(None));
    }
}
