// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::procs::format_rss;
use crate::sys::{cmd::have, current_ssh_client_ip, format_mb, ram_available_mb, ram_total_mb};
use crate::tui::app::App;
use crate::tui::theme;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Gauge, Paragraph};
use ratatui::Frame;
use std::collections::BTreeMap;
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
    pub load: String,
    pub timezone: String,
    pub ntp: String,
    pub mem_total_mb: u64,
    pub mem_used_mb: u64,
    pub swap_total_mb: u64,
    pub swap_used_mb: u64,
    pub swap_detail: String,
    pub disk_used: String,
    pub disk_total: String,
    pub disk_percent: u16,
    pub interfaces: Vec<String>,
    pub ssh_client_ip: String,
    pub ssh_port: String,
    pub firewall: String,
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

fn collect_interfaces() -> Vec<String> {
    let mut addrs: BTreeMap<String, (Vec<String>, Vec<String>)> = BTreeMap::new();
    if have("ip") {
        if let Some(out) = capture("ip", &["-o", "addr", "show"]) {
            for line in out.lines() {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() < 4 {
                    continue;
                }
                let name = cols[1].trim_end_matches(':').to_string();
                let family = cols[2];
                let address = cols[3].split('/').next().unwrap_or(cols[3]).to_string();
                let entry = addrs.entry(name).or_default();
                if family == "inet" {
                    entry.0.push(address);
                } else if family == "inet6" {
                    entry.1.push(address);
                }
            }
        }
    }
    if addrs.is_empty() {
        if let Ok(rd) = fs::read_dir("/sys/class/net") {
            for entry in rd.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name != "lo" {
                    addrs.insert(name, (Vec::new(), Vec::new()));
                }
            }
        }
    }
    addrs
        .into_iter()
        .map(|(name, (v4, v6))| {
            let mut parts = v4;
            parts.extend(v6);
            if parts.is_empty() {
                name
            } else {
                format!("{}: {}", name, parts.join(", "))
            }
        })
        .collect()
}

fn collect_disk() -> (String, String, u16) {
    if let Some(out) = capture("df", &["-Pk", "/"]) {
        let lines: Vec<&str> = out.lines().collect();
        if lines.len() >= 2 {
            let cols: Vec<&str> = lines[1].split_whitespace().collect();
            if cols.len() >= 5 {
                let total_kb: u64 = cols[1].parse().unwrap_or(0);
                let used_kb: u64 = cols[2].parse().unwrap_or(0);
                let pct: u16 = cols[4].trim_end_matches('%').parse().unwrap_or(0);
                return (
                    format_mb(used_kb / 1024),
                    format_mb(total_kb / 1024),
                    pct.min(100),
                );
            }
        }
    }
    ("unknown".into(), "unknown".into(), 0)
}

fn collect_swap() -> (u64, u64, String) {
    let mut total = 0u64;
    let mut used = 0u64;
    let mut names = Vec::new();
    if let Ok(text) = fs::read_to_string("/proc/swaps") {
        for line in text.lines().skip(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 4 {
                total += cols[2].parse::<u64>().unwrap_or(0);
                used += cols[3].parse::<u64>().unwrap_or(0);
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
    (total / 1024, used / 1024, detail)
}

fn ssh_port() -> String {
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
                if parts.next() == Some("port") {
                    if let Some(p) = parts.next() {
                        return p.to_string();
                    }
                }
            }
        }
    }
    "22".to_string()
}

fn firewall_status() -> String {
    if have("ufw") {
        if let Some(out) = capture("ufw", &["status"]) {
            let first = out.lines().next().unwrap_or("").trim();
            if first == "Status: active" {
                let allowed: Vec<String> = out
                    .lines()
                    .skip(1)
                    .map(str::trim)
                    .filter(|l| l.contains("ALLOW"))
                    .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
                    .collect();
                return if allowed.is_empty() {
                    "ufw active".into()
                } else {
                    format!("ufw active ({})", allowed.join("; "))
                };
            }
            return "ufw inactive".into();
        }
    }
    if have("firewall-cmd") {
        if capture("firewall-cmd", &["--state"]).as_deref() == Some("running") {
            let ports = capture("firewall-cmd", &["--list-ports"]).unwrap_or_default();
            return if ports.trim().is_empty() {
                "firewalld running".into()
            } else {
                format!("firewalld running ({})", ports.replace('\n', " "))
            };
        }
        return "firewalld inactive".into();
    }
    "not installed".into()
}

impl SystemDashboard {
    pub fn collect() -> Self {
        let env = crate::sys::EnvInfo::detect();
        let os = env.os_label();
        let kernel = crate::sys::kernel_release();
        let arch = format!("{} ({})", env.arch, env.arch_raw);
        let cpu_full = crate::sys::cpu_model();
        let cpu: String = if cpu_full.chars().count() > 24 {
            let mut s: String = cpu_full.chars().take(23).collect();
            s.push('…');
            s
        } else {
            cpu_full
        };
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
        let mem_total_mb = ram_total_mb();
        let mem_avail_mb = ram_available_mb();
        let mem_used_mb = mem_total_mb.saturating_sub(mem_avail_mb);
        let (swap_total_mb, swap_used_mb, swap_detail) = collect_swap();
        let (disk_used, disk_total, disk_percent) = collect_disk();
        let interfaces = collect_interfaces();
        let ssh_client_ip = current_ssh_client_ip().unwrap_or_else(|| "not an SSH session".into());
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
            mem_total_mb,
            mem_used_mb,
            swap_total_mb,
            swap_used_mb,
            swap_detail,
            disk_used,
            disk_total,
            disk_percent,
            interfaces,
            ssh_client_ip,
            ssh_port: ssh_port(),
            firewall: firewall_status(),
        }
    }
}

fn card_block(title: &str, color: Style) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border())
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), color))
}

fn trunc(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else if max <= 1 {
        "…".into()
    } else {
        let mut s: String = text.chars().take(max - 1).collect();
        s.push('…');
        s
    }
}

fn status_style(color: ratatui::style::Color) -> Style {
    Style::default().fg(color).bg(theme::BG)
}

fn render_subview_bar(frame: &mut Frame, area: Rect, app: &App) {
    let labels = ["Overview", "Health", "Processes"];
    let g = app.glyphs;
    let sep = if g.utf8 { " │ " } else { " | " };
    let mut spans: Vec<Span> = vec![Span::styled(" ", theme::base())];
    for (idx, label) in labels.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled(sep, theme::dim()));
        }
        let style = if idx == app.system_state.subview {
            Style::default()
                .fg(theme::ACCENT)
                .add_modifier(ratatui::style::Modifier::BOLD)
        } else {
            theme::muted()
        };
        spans.push(Span::styled(*label, style));
    }
    let used: usize =
        labels.iter().map(|l| l.chars().count()).sum::<usize>() + (labels.len() - 1) * 3 + 1;
    let hint = "  ←/→ switch • r refresh";
    if used + hint.chars().count() <= area.width as usize {
        spans.push(Span::styled(hint, theme::dim()));
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme::base()),
        Rect::new(area.x, area.y, area.width, 1),
    );
}

fn render_overview(frame: &mut Frame, area: Rect, app: &mut App) {
    let Some(data) = app.system_state.dashboard.clone() else {
        let block = card_block("System Overview", theme::accent());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " Collecting system information…",
                theme::muted(),
            )))
            .style(theme::base())
            .scroll((app.system_state.scroll.min(u16::MAX as usize) as u16, 0)),
            inner,
        );
        return;
    };
    let width = area.width as usize;
    if width < 80 || area.height < 12 {
        let block = card_block("System Info", theme::accent());
        let inner = block.inner(area);
        frame.render_widget(block, area);
        let mut lines: Vec<Line> = Vec::new();
        let rows = [
            ("OS", data.os.clone()),
            ("Kernel", data.kernel.clone()),
            ("Arch", data.arch.clone()),
            ("CPU", format!("{} ({} cores)", data.cpu, data.cores)),
            ("Virtualization", data.virt.clone()),
            ("Hostname", data.hostname.clone()),
            ("Uptime", format!("{} | load {}", data.uptime, data.load)),
            ("Timezone", format!("{} | NTP {}", data.timezone, data.ntp)),
            (
                "RAM",
                format!(
                    "{} / {}",
                    format_mb(data.mem_used_mb),
                    format_mb(data.mem_total_mb)
                ),
            ),
            (
                "Swap",
                format!(
                    "{} / {} ({})",
                    format_mb(data.swap_used_mb),
                    format_mb(data.swap_total_mb),
                    data.swap_detail
                ),
            ),
            (
                "Disk /",
                format!(
                    "{} / {} ({}%)",
                    data.disk_used, data.disk_total, data.disk_percent
                ),
            ),
            (
                "SSH",
                format!("client {} | port {}", data.ssh_client_ip, data.ssh_port),
            ),
            ("Firewall", data.firewall.clone()),
        ];
        for (label, value) in rows {
            let max = inner.width.saturating_sub(label.len() as u16 + 3) as usize;
            lines.push(Line::from(vec![
                Span::styled(format!(" {:<14} ", label), theme::accent()),
                Span::styled(trunc(&value, max), theme::base()),
            ]));
        }
        frame.render_widget(
            Paragraph::new(lines)
                .style(theme::base())
                .scroll((app.system_state.scroll.min(u16::MAX as usize) as u16, 0)),
            inner,
        );
        return;
    }
    let outer = Layout::vertical([Constraint::Min(0), Constraint::Length(9)]).split(area);
    let top = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
        .spacing(1)
        .split(outer[0]);

    // OS & Hardware card
    let hw_block = card_block("OS & Hardware", theme::accent());
    let hw_inner = hw_block.inner(top[0]);
    frame.render_widget(hw_block, top[0]);
    let w = hw_inner.width.saturating_sub(1) as usize;
    let hw_rows = [
        (
            "Distro",
            format!("{}  ({}, {})", data.os, data.family, data.pkg_mgr),
        ),
        ("Kernel", data.kernel.clone()),
        ("Architecture", data.arch.clone()),
        ("CPU", format!("{}  ({} cores)", data.cpu, data.cores)),
        ("Virtualization", data.virt.clone()),
        ("Hostname", data.hostname.clone()),
        ("Uptime", data.uptime.clone()),
        ("Load average", format!("{}  (1m / 5m / 15m)", data.load)),
        (
            "Timezone",
            format!("{}  |  NTP: {}", data.timezone, data.ntp),
        ),
    ];
    let mut hw_lines = Vec::new();
    for (label, value) in hw_rows {
        let label_w = 15usize;
        let value_w = w.saturating_sub(label_w + 2).max(4);
        hw_lines.push(Line::from(vec![
            Span::styled(format!(" {:<label_w$}", label), theme::muted()),
            Span::styled(trunc(&value, value_w), theme::base()),
        ]));
    }
    frame.render_widget(Paragraph::new(hw_lines).style(theme::base()), hw_inner);

    // Resources card with gauges
    let res_block = card_block("Resources", theme::ok());
    let res_inner = res_block.inner(top[1]);
    frame.render_widget(res_block, top[1]);
    let res_w = res_inner.width.saturating_sub(1) as usize;
    let mem_pct = data
        .mem_used_mb
        .saturating_mul(100)
        .checked_div(data.mem_total_mb)
        .unwrap_or(0)
        .min(100) as u16;
    let swap_pct = data
        .swap_used_mb
        .saturating_mul(100)
        .checked_div(data.swap_total_mb)
        .unwrap_or(0)
        .min(100) as u16;
    let rows = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .split(res_inner);
    let ram_title = trunc(
        &format!(
            " RAM  {} / {}  ({}%)",
            format_mb(data.mem_used_mb),
            format_mb(data.mem_total_mb),
            mem_pct
        ),
        res_w,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(ram_title, theme::bold()))).style(theme::base()),
        rows[0],
    );
    frame.render_widget(
        Gauge::default()
            .percent(mem_pct)
            .label(Span::styled(format!("{}%", mem_pct), theme::base()))
            .gauge_style(status_style(if mem_pct >= 85 {
                theme::ERR
            } else {
                theme::ACCENT
            }))
            .style(theme::panel()),
        rows[1],
    );
    let swap_title = trunc(
        &format!(
            " Swap / ZRAM  {} / {}  ({}%)  {}",
            format_mb(data.swap_used_mb),
            format_mb(data.swap_total_mb),
            swap_pct,
            data.swap_detail
        ),
        res_w,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(swap_title, theme::bold()))).style(theme::base()),
        rows[2],
    );
    frame.render_widget(
        Gauge::default()
            .percent(swap_pct)
            .label(Span::styled(format!("{}%", swap_pct), theme::base()))
            .gauge_style(status_style(if swap_pct >= 85 {
                theme::WARN
            } else {
                theme::OK
            }))
            .style(theme::panel()),
        rows[3],
    );
    let disk_title = trunc(
        &format!(
            " Disk /  {} / {}  ({}%)",
            data.disk_used, data.disk_total, data.disk_percent
        ),
        res_w,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(disk_title, theme::bold()))).style(theme::base()),
        rows[4],
    );
    frame.render_widget(
        Gauge::default()
            .percent(data.disk_percent)
            .label(Span::styled(
                format!("{}%", data.disk_percent),
                theme::base(),
            ))
            .gauge_style(status_style(if data.disk_percent >= 85 {
                theme::ERR
            } else {
                theme::ACCENT
            }))
            .style(theme::panel()),
        rows[5],
    );

    // Network & Access card
    let net_block = card_block("Network & Access", theme::accent());
    let net_inner = net_block.inner(outer[1]);
    frame.render_widget(net_block, outer[1]);
    let nw = net_inner.width.saturating_sub(1) as usize;
    let mut lines = Vec::new();
    let iface_text = if data.interfaces.is_empty() {
        "none detected".to_string()
    } else {
        data.interfaces.join("  |  ")
    };
    lines.push(Line::from(vec![
        Span::styled(" Interfaces   ", theme::muted()),
        Span::styled(trunc(&iface_text, nw.saturating_sub(14)), theme::base()),
    ]));
    lines.push(Line::from(vec![
        Span::styled(" SSH client   ", theme::muted()),
        Span::styled(data.ssh_client_ip.clone(), theme::base()),
        Span::styled("    Listening port: ", theme::muted()),
        Span::styled(data.ssh_port.clone(), theme::bold()),
    ]));
    lines.push(Line::from(vec![
        Span::styled(" Firewall     ", theme::muted()),
        Span::styled(trunc(&data.firewall, nw.saturating_sub(14)), theme::base()),
    ]));
    lines.push(Line::from(Span::styled(
        " Press [r] to refresh system information",
        theme::dim(),
    )));
    frame.render_widget(Paragraph::new(lines).style(theme::base()), net_inner);
}

fn render_processes(frame: &mut Frame, area: Rect, app: &App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border_focus())
        .style(theme::base())
        .title(Span::styled(
            " Processes — live (read-only from /proc) ",
            theme::accent(),
        ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let height = inner.height as usize;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        if app.system_state.processes.is_empty() {
            " Collecting process list…"
        } else {
            " PID    USER       CPU%  MEM%  RSS      COMMAND"
        },
        theme::bold(),
    )));
    let max_scroll = app
        .system_state
        .processes
        .len()
        .saturating_sub(height.saturating_sub(1));
    let scroll = app.system_state.scroll.min(max_scroll);
    for proc in app
        .system_state
        .processes
        .iter()
        .skip(scroll)
        .take(height.saturating_sub(1))
    {
        let cmd_w = width.saturating_sub(42).max(4);
        let line = format!(
            " {:<6} {:<10} {:>5.1} {:>5.1} {:>8} {}",
            proc.pid,
            trunc(&proc.user, 10),
            proc.cpu_pct,
            proc.mem_pct,
            format_rss(proc.rss_kb),
            trunc(&proc.command, cmd_w),
        );
        let style = if proc.cpu_pct >= 50.0 {
            theme::err()
        } else if proc.cpu_pct >= 15.0 {
            theme::warn()
        } else {
            theme::base()
        };
        lines.push(Line::from(Span::styled(line, style)));
    }
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let chunks = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(area);
    render_subview_bar(frame, chunks[0], app);
    match app.system_state.subview {
        0 => render_overview(frame, chunks[1], app),
        1 => super::health::render(frame, chunks[1], app),
        _ => render_processes(frame, chunks[1], app),
    }
}
