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
    let width = inner.width as usize;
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
                    iface.name,
                    state,
                    iface.mac,
                    iface.mtu,
                    v4,
                    v6,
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
                    port.port, port.proto, port.bind, port.process,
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
                    remote.ip,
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
                    rule.action,
                    rule.to,
                    rule.from,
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
                    result, login.time, login.user, login.source_ip, login.method,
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
    let mut header: Vec<Line> = Vec::new();
    for h in table.header.lines() {
        for part in crate::tui::widgets::wrap_text(h, width) {
            header.push(Line::from(Span::styled(part, theme::bold())));
        }
    }
    let presets_row = subview == 3 && inner_h > header.len() + 2;
    let reserved = header.len() + usize::from(presets_row);
    let view_rows = inner_h.saturating_sub(reserved).max(1);
    // Every entry becomes one or more visual lines; hit rects span them all.
    let mut visual: Vec<(usize, Line)> = Vec::new();
    for (idx, (text, style)) in table.lines.iter().enumerate() {
        for (i, part) in crate::tui::widgets::wrap_text(text, width.saturating_sub(2).max(1))
            .into_iter()
            .enumerate()
        {
            let text = if i == 0 { part } else { format!("  {}", part) };
            visual.push((idx, Line::from(Span::styled(text, *style))));
        }
    }
    let max_scroll = visual.len().saturating_sub(view_rows);
    let mut spans_by_entry: Vec<(usize, usize, usize)> = Vec::new();
    for (pos, (idx, _)) in visual.iter().enumerate() {
        match spans_by_entry.last_mut() {
            Some(last) if last.0 == *idx => last.2 += 1,
            _ => spans_by_entry.push((*idx, pos, 1)),
        }
    }
    // Keep the viewport where the user scrolled it unless the selection moved.
    if app.network.last_selected != selected {
        let (sel_start, sel_h) = spans_by_entry
            .iter()
            .find(|(idx, _, _)| *idx == selected)
            .map(|(_, start, h)| (*start, *h))
            .unwrap_or((0, 1));
        let mut s = app.network.scroll;
        if sel_start < s {
            s = sel_start;
        } else if sel_start + sel_h > s + view_rows {
            s = (sel_start + sel_h).saturating_sub(view_rows);
        }
        app.network.scroll = s.min(max_scroll);
        app.network.last_selected = selected;
    }
    app.network.scroll = app.network.scroll.min(max_scroll);
    let offset = app.network.scroll;
    app.scroll_max.insert(ScrollArea::Network, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::Network);
    for (idx, entry_start, h) in spans_by_entry {
        let from = entry_start.max(offset);
        let to = (entry_start + h).min(offset + view_rows);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    inner.x,
                    inner.y + header.len() as u16 + (from - offset) as u16,
                    inner.width,
                    (to - from) as u16,
                ),
                HitAction::NetworkRow(idx),
            );
        }
    }
    lines.extend(header);
    if visual.is_empty() {
        lines.push(Line::from(Span::styled("(no entries)", theme::muted())));
    } else {
        lines.extend(
            visual
                .into_iter()
                .skip(offset)
                .take(view_rows)
                .map(|(_, l)| l),
        );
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
