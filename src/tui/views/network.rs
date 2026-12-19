// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::padded_inner;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn trunc(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if text.chars().count() <= max {
        text.to_string()
    } else if max == 1 {
        "…".into()
    } else {
        let mut out: String = text.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

fn subview_label(idx: usize) -> &'static str {
    match idx {
        0 => "Interfaces",
        1 => "Ports",
        2 => "Connections",
        3 => "Firewall",
        4 => "SSH Logins",
        _ => "",
    }
}

struct TableShell {
    header: String,
    lines: Vec<(String, Style)>,
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let subview = app.network.subview;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(
            format!(" Network — {} ", subview_label(subview)),
            theme::accent(),
        ));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    let Some(snap) = &app.network.snapshot else {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " Collecting network data (interfaces, ports, connections, firewall, SSH)…",
                theme::muted(),
            )))
            .style(theme::base()),
            inner,
        );
        return;
    };
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let selected = app.network.selected;
    let mut lines: Vec<Line> = Vec::new();

    let table = match subview {
        0 => {
            let mut rows = Vec::new();
            for (idx, iface) in snap.interfaces.iter().enumerate() {
                let state = if iface.up { "UP" } else { "DOWN" };
                let v4 = if iface.ipv4.is_empty() {
                    "-".to_string()
                } else {
                    iface.ipv4.join(",")
                };
                let v6 = if iface.ipv6.is_empty() {
                    "-".to_string()
                } else {
                    iface.ipv6.join(",")
                };
                let name_w = 14usize;
                let text = format!(
                    "{:<name_w$} {:<4} {:<17} {:>5} {:<24} {:<24} {:>10} {:>10}",
                    trunc(&iface.name, name_w),
                    state,
                    trunc(&iface.mac, 17),
                    iface.mtu,
                    trunc(&v4, 24),
                    trunc(&v6, 24),
                    crate::netinfo::format_bytes(iface.rx_bytes),
                    crate::netinfo::format_bytes(iface.tx_bytes),
                );
                let style = if idx == selected {
                    theme::selected()
                } else if iface.up {
                    theme::base()
                } else {
                    theme::muted()
                };
                rows.push((text, style));
            }
            TableShell {
                header: format!(
                    "{:<14} {:<4} {:<17} {:>5} {:<24} {:<24} {:>10} {:>10}",
                    "IFACE", "UP", "MAC", "MTU", "IPV4", "IPV6", "RX", "TX"
                ),
                lines: rows,
            }
        }
        1 => {
            let mut rows = Vec::new();
            for (idx, port) in snap.ports.iter().enumerate() {
                let text = format!(
                    "{:<6} {:<6} {:<40} {}",
                    port.port,
                    trunc(&port.proto, 6),
                    trunc(&port.bind, 40),
                    trunc(&port.process, width.saturating_sub(58)),
                );
                let style = if idx == selected {
                    theme::selected()
                } else {
                    theme::base()
                };
                rows.push((text, style));
            }
            TableShell {
                header: format!(
                    "{:<6} {:<6} {:<40} {}",
                    "PORT", "PROTO", "BIND ADDRESS", "PROCESS"
                ),
                lines: rows,
            }
        }
        2 => {
            let mut rows = Vec::new();
            for (idx, remote) in snap.remotes.iter().enumerate() {
                let text = format!(
                    "{:<40} {:>6} {:>5} {:>8} {:>9}  {}",
                    trunc(&remote.ip, 40),
                    remote.total,
                    remote.established,
                    remote.syn_recv,
                    remote.time_wait,
                    remote.level.label(),
                );
                let style = if idx == selected {
                    theme::selected()
                } else {
                    match remote.level {
                        crate::netinfo::FloodLevel::Flood => theme::err(),
                        crate::netinfo::FloodLevel::High => theme::warn(),
                        crate::netinfo::FloodLevel::Normal => theme::base(),
                    }
                };
                rows.push((text, style));
            }
            TableShell {
                header: format!(
                    "{:<40} {:>6} {:>5} {:>8} {:>9}  {}",
                    "REMOTE IP", "TOTAL", "ESTAB", "SYN_RECV", "TIME_WAIT", "STATUS"
                ),
                lines: rows,
            }
        }
        3 => {
            let mut rows = Vec::new();
            for (idx, rule) in snap.firewall.iter().enumerate() {
                let text = format!(
                    "{:<4} {:<8} {:<34} {:<34} {}",
                    rule.num,
                    trunc(&rule.action, 8),
                    trunc(&rule.to, 34),
                    trunc(&rule.from, 34),
                    rule.port()
                        .map(|p| format!("port {}", p))
                        .unwrap_or_default(),
                );
                let style = if idx == selected {
                    theme::selected()
                } else if rule.allows() {
                    theme::ok()
                } else {
                    theme::warn()
                };
                rows.push((text, style));
            }
            let header = format!(
                "Firewall: {}   ({} rule(s))\n{:<4} {:<8} {:<34} {:<34} {}",
                snap.firewall_status,
                snap.firewall.len(),
                "#",
                "ACTION",
                "TO",
                "FROM",
                "NOTE"
            );
            TableShell {
                header,
                lines: rows,
            }
        }
        _ => {
            let mut rows = Vec::new();
            for (idx, login) in snap.logins.iter().enumerate() {
                let result = if login.accepted { "OK" } else { "FAIL" };
                let text = format!(
                    "{:<4} {:<19} {:<16} {:<39} {}",
                    result,
                    trunc(&login.time, 19),
                    trunc(&login.user, 16),
                    trunc(&login.source_ip, 39),
                    trunc(&login.method, width.saturating_sub(82)),
                );
                let style = if idx == selected {
                    theme::selected()
                } else if login.accepted {
                    theme::base()
                } else {
                    theme::err()
                };
                rows.push((text, style));
            }
            TableShell {
                header: format!(
                    "{:<4} {:<19} {:<16} {:<39} {}",
                    "RES", "TIME", "USER", "SOURCE IP", "METHOD"
                ),
                lines: rows,
            }
        }
    };

    let inner_h = inner.height as usize;
    let header_lines: Vec<&str> = table.header.lines().collect();
    for h in &header_lines {
        lines.push(Line::from(Span::styled(h.to_string(), theme::bold())));
    }
    let presets_row = subview == 3 && inner_h > header_lines.len() + 2;
    let reserved = header_lines.len() + usize::from(presets_row);
    let view_rows = inner_h.saturating_sub(reserved).max(1);
    let body_len = table.lines.len();
    let max_scroll = body_len.saturating_sub(view_rows);
    // Keep the viewport where the user scrolled it unless the selection moved.
    if app.network.last_selected != selected {
        let mut s = app.network.scroll;
        if selected < s {
            s = selected;
        } else if selected >= s + view_rows {
            s = selected + 1 - view_rows;
        }
        app.network.scroll = s.min(max_scroll);
        app.network.last_selected = selected;
    }
    app.network.scroll = app.network.scroll.min(max_scroll);
    let offset = app.network.scroll;
    app.scroll_max.insert(ScrollArea::Network, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::Network);
    if body_len == 0 {
        lines.push(Line::from(Span::styled("(no entries)", theme::muted())));
    } else {
        let mut rel = 0u16;
        for (idx, (text, style)) in table
            .lines
            .into_iter()
            .enumerate()
            .skip(offset)
            .take(view_rows)
        {
            lines.push(Line::from(Span::styled(text, style)));
            if idx < body_len {
                app.hitmap.add(
                    Rect::new(
                        inner.x,
                        inner.y + header_lines.len() as u16 + rel,
                        inner.width,
                        1,
                    ),
                    HitAction::NetworkRow(idx),
                );
            }
            rel = rel.saturating_add(1);
        }
    }
    if presets_row {
        let y = inner.y + inner.height.saturating_sub(1);
        let label = " [p] Firewall Presets — click to toggle port groups ";
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(label, theme::accent()))).style(theme::base()),
            Rect::new(inner.x, y, inner.width, 1),
        );
        app.hitmap.add(
            Rect::new(inner.x, y, inner.width, 1),
            HitAction::OpenFirewallPresets,
        );
    }
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}
