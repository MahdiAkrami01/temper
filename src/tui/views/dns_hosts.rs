// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, render_action_bar, value_lines, value_lines_selected};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    if app.dns_sub == 0 {
        render_dns(frame, area, app);
    } else {
        render_hosts(frame, area, app);
    }
}

fn render_dns(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(" DNS & Hosts — DNS ", theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let width = chunks[0].width as usize;
    let active = app.dns_resolved_active();
    let mut lines: Vec<Line> = Vec::new();
    let mut entry_spans: Vec<(usize, usize, usize)> = Vec::new();
    let snapshot = app.dns_hosts.snapshot.clone();

    if let Some(snap) = &snapshot {
        lines.extend(value_lines("Backend", &snap.backend, width));
        let upstream = snap.all_upstreams();
        lines.extend(value_lines(
            "Upstream DNS",
            &if upstream.is_empty() {
                "(none)".to_string()
            } else {
                upstream.join(", ")
            },
            width,
        ));
        if !snap.protocols.is_empty() {
            lines.extend(value_lines("Protocols", &snap.protocols, width));
        }
        if let Some(stats) = &snap.cache_stats {
            lines.extend(value_lines(
                "Cache",
                &format!(
                    "size {} · hits {} · misses {}",
                    stats.current_size, stats.hits, stats.misses
                ),
                width,
            ));
        }
        if !snap.links.is_empty() {
            lines.push(Line::from(Span::styled("Links", theme::accent())));
            for link in &snap.links {
                let mut parts: Vec<String> = Vec::new();
                if !link.current.is_empty() && !link.dns.contains(&link.current) {
                    parts.push(format!("current {}", link.current));
                }
                if !link.dns.is_empty() {
                    parts.push(format!("dns {}", link.dns.join(", ")));
                } else if !link.current.is_empty() {
                    parts.push(format!("dns {}", link.current));
                }
                if !link.domains.is_empty() {
                    parts.push(format!("domains {}", link.domains.join(" ")));
                }
                lines.extend(value_lines(
                    &link.name,
                    &if parts.is_empty() {
                        "(no upstream)".to_string()
                    } else {
                        parts.join(" · ")
                    },
                    width,
                ));
            }
        }
    } else {
        lines.extend(value_lines("Backend", &app.dns_hosts.backend, width));
        lines.extend(value_lines(
            "Upstream DNS",
            &if app.dns_hosts.dns_servers.is_empty() {
                "(loading)".to_string()
            } else {
                app.dns_hosts.dns_servers.join(", ")
            },
            width,
        ));
    }

    lines.push(Line::from(""));
    let heading = if active {
        "[Resolve] — 99-temper-dns.conf"
    } else {
        "/etc/resolv.conf"
    };
    lines.push(Line::from(Span::styled(heading, theme::accent())));
    if active && app.dns_hosts.resolved != app.dns_hosts.loaded {
        lines.push(Line::from(Span::styled("● unsaved changes", theme::warn())));
    }

    if active {
        for (idx, field) in crate::dns::FIELDS.iter().enumerate() {
            let raw = app.dns_hosts.resolved.get(field.key);
            let value = if raw.is_empty() {
                if field.options.is_empty() {
                    "(unset)".to_string()
                } else {
                    "(default)".to_string()
                }
            } else {
                raw.to_string()
            };
            let row = if idx == app.dns_hosts.dns_selected {
                value_lines_selected(field.label, &value, width)
            } else {
                value_lines(field.label, &value, width)
            };
            let start = lines.len();
            lines.extend(row);
            entry_spans.push((idx, start, lines.len() - start));
        }
    } else {
        for (idx, field) in crate::dns::RESOLV_FIELDS.iter().enumerate() {
            let raw = app.dns_hosts.resolv.get(field.key);
            let value = if raw.is_empty() {
                "(unset)".to_string()
            } else {
                raw
            };
            let row = if idx == app.dns_hosts.dns_selected {
                value_lines_selected(field.label, &value, width)
            } else {
                value_lines(field.label, &value, width)
            };
            let start = lines.len();
            lines.extend(row);
            entry_spans.push((idx, start, lines.len() - start));
        }
    }
    if let Some(msg) = &app.dns_hosts.message {
        lines.push(Line::from(""));
        for part in crate::tui::widgets::wrap_text(msg, width) {
            lines.push(Line::from(Span::styled(part, theme::warn())));
        }
    }

    let max_scroll = lines.len().saturating_sub(chunks[0].height as usize);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(chunks[0], ScrollArea::ToolsBody);
    let view_h = chunks[0].height as usize;
    if app.dns_hosts.last_dns_selected != Some(app.dns_hosts.dns_selected) {
        if let Some((_, start, h)) = entry_spans
            .iter()
            .find(|(i, _, _)| *i == app.dns_hosts.dns_selected)
        {
            if *start < app.dns_hosts.dns_scroll {
                app.dns_hosts.dns_scroll = *start;
            } else if start + h > app.dns_hosts.dns_scroll + view_h {
                app.dns_hosts.dns_scroll = (start + h).saturating_sub(view_h);
            }
        }
        app.dns_hosts.last_dns_selected = Some(app.dns_hosts.dns_selected);
    }
    app.dns_hosts.dns_scroll = app.dns_hosts.dns_scroll.min(max_scroll);
    let start = app.dns_hosts.dns_scroll;
    for (idx, s, h) in entry_spans {
        let from = s.max(start);
        let to = (s + h).min(start + view_h);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    chunks[0].x,
                    chunks[0].y + (from - start) as u16,
                    chunks[0].width,
                    (to - from) as u16,
                ),
                HitAction::DnsFieldRow(idx),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((start.min(u16::MAX as usize) as u16, 0)),
        chunks[0],
    );
    if active {
        render_action_bar(
            frame,
            chunks[1],
            app,
            &[
                ("[Enter] Edit", "Enter"),
                ("[a] Apply & Restart", "a"),
                ("[P] Presets", "P"),
                ("[F] Flush Cache", "F"),
                ("[r] Refresh", "r"),
            ],
        );
    } else {
        render_action_bar(
            frame,
            chunks[1],
            app,
            &[
                ("[Enter] Edit", "Enter"),
                ("[a] Apply & Restart", "a"),
                ("[r] Refresh", "r"),
            ],
        );
    }
}

fn render_hosts(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(" DNS & Hosts — Hosts ", theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let width = chunks[0].width as usize;
    let mut lines: Vec<Line> = Vec::new();
    let mut entry_spans: Vec<(usize, usize, usize)> = Vec::new();
    lines.push(Line::from(Span::styled("/etc/hosts", theme::accent())));
    if app.dns_hosts.entries.is_empty() {
        lines.push(Line::from(Span::styled("  no entries", theme::muted())));
    }
    for (pos, (_, entry)) in app.dns_hosts.entries.iter().enumerate() {
        let value = entry.names.join(" ");
        let row = if pos == app.dns_hosts.selected {
            value_lines_selected(&entry.ip, &value, width)
        } else {
            value_lines(&entry.ip, &value, width)
        };
        let start = lines.len();
        lines.extend(row);
        entry_spans.push((pos, start, lines.len() - start));
    }
    if let Some(msg) = &app.dns_hosts.message {
        lines.push(Line::from(""));
        for part in crate::tui::widgets::wrap_text(msg, width) {
            lines.push(Line::from(Span::styled(part, theme::warn())));
        }
    }
    let max_scroll = lines.len().saturating_sub(chunks[0].height as usize);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(chunks[0], ScrollArea::ToolsBody);
    let view_h = chunks[0].height as usize;
    if app.dns_hosts.last_selected != Some(app.dns_hosts.selected) {
        if let Some((_, start, h)) = entry_spans
            .iter()
            .find(|(i, _, _)| *i == app.dns_hosts.selected)
        {
            if *start < app.dns_hosts.scroll {
                app.dns_hosts.scroll = *start;
            } else if start + h > app.dns_hosts.scroll + view_h {
                app.dns_hosts.scroll = (start + h).saturating_sub(view_h);
            }
        }
        app.dns_hosts.last_selected = Some(app.dns_hosts.selected);
    }
    app.dns_hosts.scroll = app.dns_hosts.scroll.min(max_scroll);
    let start = app.dns_hosts.scroll;
    for (pos, s, h) in entry_spans {
        let from = s.max(start);
        let to = (s + h).min(start + view_h);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    chunks[0].x,
                    chunks[0].y + (from - start) as u16,
                    chunks[0].width,
                    (to - from) as u16,
                ),
                HitAction::DnsHostRow(pos),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((start.min(u16::MAX as usize) as u16, 0)),
        chunks[0],
    );
    render_action_bar(
        frame,
        chunks[1],
        app,
        &[
            ("[a] Add host", "a"),
            ("[e] Edit", "e"),
            ("[x] Delete", "x"),
            ("[r] Refresh", "r"),
        ],
    );
}
