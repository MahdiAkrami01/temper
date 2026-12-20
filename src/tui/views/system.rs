// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::procs::format_rss;
use crate::sys::metrics;
use crate::sys::{cmd::have, current_ssh_client_ip, format_mb};
use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, render_action_bar};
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
    pub swap_detail: String,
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
            swap_detail,
            interfaces,
            ssh_client_ip,
            ssh_port: ssh_port(),
            firewall: firewall_status(),
        }
    }
}

fn card_block(title: &str, color: Style, border: Style) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(border)
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), color))
}

fn status_style(color: ratatui::style::Color) -> Style {
    Style::default().fg(color).bg(theme::BG)
}

fn render_overview(frame: &mut Frame, area: Rect, app: &mut App) {
    let Some(data) = app.system_state.dashboard.clone() else {
        let block = card_block("System Overview", theme::accent(), app.content_border());
        let inner = padded_inner(&block, area);
        frame.render_widget(block, area);
        app.scroll_max.insert(ScrollArea::System, 0);
        app.hitmap.add_scroll(inner, ScrollArea::System);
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
    let live = metrics::snapshot();
    if width < 80 || area.height < 12 {
        let block = card_block("System Info", theme::accent(), app.content_border());
        let inner = padded_inner(&block, area);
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
                    "{} / {} ({:.0}%)",
                    format_mb(live.ram_used_mb),
                    format_mb(live.ram_total_mb),
                    live.ram_pct
                ),
            ),
            (
                "Swap",
                if live.swap_configured() {
                    format!(
                        "{} / {} ({:.0}%) {}",
                        format_mb(live.swap_used_mb),
                        format_mb(live.swap_total_mb),
                        live.swap_pct,
                        data.swap_detail
                    )
                } else {
                    "Not configured".to_string()
                },
            ),
            (
                "Disk /",
                format!(
                    "{:.1} GiB / {:.1} GiB ({:.0}%)",
                    live.disk_used_gb, live.disk_total_gb, live.disk_pct
                ),
            ),
            (
                "SSH",
                format!("client {} | port {}", data.ssh_client_ip, data.ssh_port),
            ),
            ("Firewall", data.firewall.clone()),
        ];
        for (label, value) in rows {
            lines.extend(crate::tui::widgets::value_lines(
                &format!("{:<14}", label),
                &value,
                inner.width as usize,
            ));
        }
        let max_scroll = lines.len().saturating_sub(inner.height as usize);
        app.scroll_max.insert(ScrollArea::System, max_scroll);
        app.hitmap.add_scroll(inner, ScrollArea::System);
        let scroll = app.system_state.scroll.min(max_scroll) as u16;
        frame.render_widget(
            Paragraph::new(lines)
                .style(theme::base())
                .scroll((scroll, 0)),
            inner,
        );
        return;
    }
    app.scroll_max.insert(ScrollArea::System, 0);
    app.hitmap.add_scroll(area, ScrollArea::System);
    let outer = Layout::vertical([Constraint::Min(0), Constraint::Length(9)]).split(area);
    let top = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
        .spacing(1)
        .split(outer[0]);

    // OS & Hardware card
    let hw_block = card_block("OS & Hardware", theme::accent(), app.content_border());
    let hw_inner = padded_inner(&hw_block, top[0]);
    frame.render_widget(hw_block, top[0]);
    let hw_width = hw_inner.width as usize;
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
        ("Load average", data.load.clone()),
        (
            "Timezone",
            format!("{}  |  NTP: {}", data.timezone, data.ntp),
        ),
    ];
    let mut hw_lines: Vec<Line> = Vec::new();
    for (label, value) in hw_rows {
        hw_lines.extend(crate::tui::widgets::value_lines(label, &value, hw_width));
    }
    let hw_total = hw_lines.len();
    let hw_max = hw_total.saturating_sub(hw_inner.height as usize);
    app.scroll_max.insert(ScrollArea::DashboardHw, hw_max);
    app.hitmap.add_scroll(hw_inner, ScrollArea::DashboardHw);
    app.system_state.hw_scroll = app.system_state.hw_scroll.min(hw_max);
    frame.render_widget(
        Paragraph::new(hw_lines)
            .style(theme::base())
            .scroll((app.system_state.hw_scroll.min(u16::MAX as usize) as u16, 0)),
        hw_inner,
    );
    if hw_max > 0 {
        let bar = app.glyphs.scrollbar(
            app.system_state.hw_scroll,
            hw_total,
            hw_inner.height as usize,
        );
        frame.render_widget(
            Paragraph::new(bar).style(theme::border()),
            Rect::new(
                top[0].x + top[0].width.saturating_sub(2),
                hw_inner.y,
                1,
                hw_inner.height,
            ),
        );
    }

    // Resources card with gauges — the same snapshot that feeds the telemetry
    // bar so both always show identical numbers.
    let res_block = card_block("Resources", theme::ok(), app.content_border());
    let res_inner = padded_inner(&res_block, top[1]);
    frame.render_widget(res_block, top[1]);
    let mem_pct = live.ram_pct.round().clamp(0.0, 100.0) as u16;
    let swap_pct = live.swap_pct.round().clamp(0.0, 100.0) as u16;
    let disk_pct = live.disk_pct.round().clamp(0.0, 100.0) as u16;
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
    frame.render_widget(
        Gauge::default()
            .percent(mem_pct)
            .gauge_style(status_style(if mem_pct >= 85 {
                theme::ERR
            } else {
                theme::ACCENT
            }))
            .style(theme::panel()),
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
    if live.swap_configured() {
        frame.render_widget(
            Gauge::default()
                .percent(swap_pct)
                .gauge_style(status_style(if swap_pct >= 85 {
                    theme::WARN
                } else {
                    theme::OK
                }))
                .style(theme::panel()),
            rows[4],
        );
    }
    let disk_title = live.disk_title();
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(disk_title, theme::bold()))).style(theme::base()),
        rows[6],
    );
    frame.render_widget(
        Gauge::default()
            .percent(disk_pct)
            .gauge_style(status_style(if disk_pct >= 85 {
                theme::ERR
            } else {
                theme::ACCENT
            }))
            .style(theme::panel()),
        rows[7],
    );

    // Network & Access card
    let net_block = card_block("Network & Access", theme::accent(), app.content_border());
    let net_inner = padded_inner(&net_block, outer[1]);
    frame.render_widget(net_block, outer[1]);
    let nw = net_inner.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    let iface_text = if data.interfaces.is_empty() {
        "none detected".to_string()
    } else {
        data.interfaces.join("  |  ")
    };
    for (label, value) in [
        ("Interfaces", iface_text),
        (
            "SSH",
            format!(
                "client {}   listening port {}",
                data.ssh_client_ip, data.ssh_port
            ),
        ),
        ("Firewall", data.firewall.clone()),
    ] {
        lines.extend(crate::tui::widgets::value_lines(
            &format!("{:<11}", label),
            &value,
            nw,
        ));
    }
    let net_total = lines.len();
    let net_max = net_total.saturating_sub(net_inner.height as usize);
    app.scroll_max.insert(ScrollArea::DashboardNet, net_max);
    app.hitmap.add_scroll(net_inner, ScrollArea::DashboardNet);
    app.system_state.net_scroll = app.system_state.net_scroll.min(net_max);
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((app.system_state.net_scroll.min(u16::MAX as usize) as u16, 0)),
        net_inner,
    );
    if net_max > 0 {
        let bar = app.glyphs.scrollbar(
            app.system_state.net_scroll,
            net_total,
            net_inner.height as usize,
        );
        frame.render_widget(
            Paragraph::new(bar).style(theme::border()),
            Rect::new(
                outer[1].x + outer[1].width.saturating_sub(2),
                net_inner.y,
                1,
                net_inner.height,
            ),
        );
    }
}

fn render_processes(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = app.process_rows();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(
            format!(
                " Processes ({}) — sort: {} ",
                rows.len(),
                app.system_state.proc_sort.label()
            ),
            theme::accent(),
        ));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let width = body.width as usize;
    let filter_active =
        app.system_state.proc_filter_editing || !app.system_state.proc_filter.value().is_empty();
    let mut top: Vec<Line> = Vec::new();
    if filter_active {
        let label = if app.system_state.proc_filter_editing {
            "Filter (editing): "
        } else {
            "Filter: "
        };
        top.push(Line::from(vec![
            Span::styled(label, theme::accent()),
            Span::styled(
                app.system_state.proc_filter.value().to_string(),
                theme::bold(),
            ),
        ]));
    }
    if let Some(msg) = &app.system_state.proc_message {
        for part in crate::tui::widgets::wrap_text(msg, width)
            .into_iter()
            .take(2)
        {
            top.push(Line::from(Span::styled(part, theme::ok())));
        }
    }
    let top_h = (top.len() as u16).min(body.height);
    let split = Layout::vertical([Constraint::Length(top_h), Constraint::Min(0)]).split(body);
    if top_h > 0 {
        let shown: Vec<Line> = top.into_iter().take(top_h as usize).collect();
        frame.render_widget(Paragraph::new(shown).style(theme::base()), split[0]);
    }
    let list_area = split[1];
    if list_area.height == 0 || list_area.width == 0 {
        return;
    }
    let header = "PID    USER       CPU%  MEM%  RSS      COMMAND";
    let header_lines: Vec<Line> = crate::tui::widgets::wrap_text(header, width)
        .into_iter()
        .map(|part| Line::from(Span::styled(part, theme::bold())))
        .collect();
    let header_h = (header_lines.len() as u16).min(list_area.height);
    let lsplit =
        Layout::vertical([Constraint::Length(header_h), Constraint::Min(0)]).split(list_area);
    frame.render_widget(Paragraph::new(header_lines).style(theme::base()), lsplit[0]);
    let rows_area = lsplit[1];
    if rows_area.height == 0 || rows_area.width == 0 {
        return;
    }
    if rows.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                if app.system_state.processes.is_empty() {
                    "Collecting process list"
                } else {
                    "No matching processes."
                },
                theme::muted(),
            )))
            .style(theme::base()),
            rows_area,
        );
        app.scroll_max.insert(ScrollArea::Processes, 0);
        app.hitmap.add_scroll(rows_area, ScrollArea::Processes);
        render_action_bar(
            frame,
            chunks[1],
            app,
            &[
                ("[/] Filter", "/"),
                ("[o] Sort", "o"),
                ("[k] Term", "k"),
                ("[K] Kill", "K"),
                ("[h] HUP", "h"),
                ("[n] Renice", "n"),
                ("[r] Refresh", "r"),
            ],
        );
        return;
    }
    let selected = app
        .system_state
        .proc_selected
        .min(rows.len().saturating_sub(1));
    let line_width = rows_area.width as usize;
    let mut visual: Vec<(usize, Line)> = Vec::new();
    for (idx, proc) in rows.iter().enumerate() {
        let style = if idx == selected {
            theme::selected()
        } else if proc.cpu_pct >= 50.0 {
            theme::err()
        } else if proc.cpu_pct >= 15.0 {
            theme::warn()
        } else {
            theme::base()
        };
        let text = format!(
            "{:<6} {:<10} {:>5.1} {:>5.1} {:>8} {}",
            proc.pid,
            proc.user,
            proc.cpu_pct,
            proc.mem_pct,
            format_rss(proc.rss_kb),
            proc.command,
        );
        for (i, part) in crate::tui::widgets::wrap_text(&text, line_width.saturating_sub(2).max(1))
            .into_iter()
            .enumerate()
        {
            let text = if i == 0 { part } else { format!("  {}", part) };
            visual.push((idx, Line::from(Span::styled(text, style))));
        }
    }
    let view_rows = rows_area.height as usize;
    let max_scroll = visual.len().saturating_sub(view_rows);
    let mut spans_by_entry: Vec<(usize, usize, usize)> = Vec::new();
    for (pos, (idx, _)) in visual.iter().enumerate() {
        match spans_by_entry.last_mut() {
            Some(last) if last.0 == *idx => last.2 += 1,
            _ => spans_by_entry.push((*idx, pos, 1)),
        }
    }
    if app.system_state.proc_last_selected != Some(selected) {
        if let Some((_, sel_start, sel_h)) =
            spans_by_entry.iter().find(|(idx, _, _)| *idx == selected)
        {
            let mut s = app.system_state.scroll;
            if *sel_start < s {
                s = *sel_start;
            } else if *sel_start + *sel_h > s + view_rows {
                s = (*sel_start + *sel_h).saturating_sub(view_rows);
            }
            app.system_state.scroll = s.min(max_scroll);
        }
        app.system_state.proc_last_selected = Some(selected);
    }
    app.system_state.scroll = app.system_state.scroll.min(max_scroll);
    let offset = app.system_state.scroll;
    app.scroll_max.insert(ScrollArea::Processes, max_scroll);
    app.hitmap.add_scroll(rows_area, ScrollArea::Processes);
    for (idx, entry_start, h) in spans_by_entry {
        let from = entry_start.max(offset);
        let to = (entry_start + h).min(offset + view_rows);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    rows_area.x,
                    rows_area.y + (from - offset) as u16,
                    rows_area.width,
                    (to - from) as u16,
                ),
                HitAction::ProcessRow(idx),
            );
        }
    }
    let lines: Vec<Line> = visual
        .into_iter()
        .skip(offset)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), rows_area);
    render_action_bar(
        frame,
        chunks[1],
        app,
        &[
            ("[/] Filter", "/"),
            ("[o] Sort", "o"),
            ("[k] Term", "k"),
            ("[K] Kill", "K"),
            ("[h] HUP", "h"),
            ("[n] Renice", "n"),
            ("[r] Refresh", "r"),
        ],
    );
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    if app.section == crate::tui::app::Section::Diagnostics {
        return super::diagnostics::render(frame, area, app);
    }
    match app.system_state.subview {
        0 => render_overview(frame, area, app),
        1 => super::health::render(frame, area, app),
        2 => render_processes(frame, area, app),
        _ => super::triage::render(frame, area, app),
    }
}
