// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, render_action_bar, split_scrollbar,
    styled_value_lines, styled_value_lines_labeled, title_with_spinner, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn ip_style(token: &str) -> Style {
    let core = token.trim_end_matches(',');
    if core.parse::<std::net::Ipv4Addr>().is_ok() {
        theme::ipv4()
    } else if core.parse::<std::net::Ipv6Addr>().is_ok() || core.contains(':') {
        theme::ipv6()
    } else {
        theme::base()
    }
}

fn ip_tokens_spans(tokens: &[String], sep: &str) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (idx, token) in tokens.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled(sep.to_string(), theme::base()));
        }
        spans.push(Span::styled(token.clone(), ip_style(token)));
    }
    spans
}

fn split_ip_spans(value: &str) -> Vec<Span<'static>> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (idx, token) in value.split_whitespace().enumerate() {
        if idx > 0 {
            spans.push(Span::styled(" ".to_string(), theme::base()));
        }
        spans.push(Span::styled(token.to_string(), ip_style(token)));
    }
    if spans.is_empty() {
        spans.push(Span::styled("(none)".to_string(), theme::muted()));
    }
    spans
}

fn value_style_for_field(key: &str, raw: &str) -> Option<Style> {
    if key == "dnssec" || key == "dns_over_tls" {
        match raw.trim().to_ascii_lowercase().as_str() {
            "yes" => Some(theme::ok()),
            "opportunistic" => Some(theme::accent()),
            "no" => Some(theme::muted()),
            "allow-downgrade" | "false" | "true" => Some(theme::warn()),
            _ => None,
        }
    } else {
        None
    }
}

fn field_value_spans(key: &str, raw: &str, empty_label: &str) -> Vec<Span<'static>> {
    if raw.is_empty() {
        return vec![Span::styled(empty_label.to_string(), theme::muted())];
    }
    if let Some(style) = value_style_for_field(key, raw) {
        return vec![Span::styled(raw.to_string(), style)];
    }
    if matches!(key, "dns" | "fallback_dns" | "dns_stub_listener_extra") {
        return split_ip_spans(raw);
    }
    vec![Span::styled(raw.to_string(), theme::base())]
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    if app.dns_sub == 0 {
        render_dns(frame, area, app);
    } else {
        render_hosts(frame, area, app);
    }
}

fn render_dns(frame: &mut Frame, area: Rect, app: &mut App) {
    let loading = app.dns_hosts.rx.is_some();
    let title = title_with_spinner(app, "DNS & Hosts — DNS", loading);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let view_h = body.height as usize;
    let active = app.dns_resolved_active();
    let selected_field = app.dns_hosts.dns_selected;
    let build = |width: usize| -> (Vec<Line<'static>>, Vec<(usize, usize, usize)>) {
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut entry_spans: Vec<(usize, usize, usize)> = Vec::new();
        let snapshot = app.dns_hosts.snapshot.clone();
        let mode_spans: Vec<Span<'static>> = match snapshot.as_ref() {
            Some(snap) => match snap.mode {
                crate::dns::DnsMode::SystemdResolved => vec![
                    Span::styled("Mode: ", theme::muted()),
                    Span::styled(snap.mode.label().to_string(), theme::ok()),
                    Span::styled(" (active)", theme::muted()),
                    Span::styled("  •  [m] Switch DNS mode", theme::accent()),
                ],
                crate::dns::DnsMode::PlainResolvConf => vec![
                    Span::styled("Mode: ", theme::muted()),
                    Span::styled(snap.mode.label().to_string(), theme::warn()),
                    Span::styled(
                        format!(
                            " ({}; resolv.conf is {})",
                            if snap.resolved_installed {
                                "systemd-resolved disabled"
                            } else {
                                "systemd-resolved not installed"
                            },
                            if snap.resolv_is_symlink {
                                "a symlink"
                            } else {
                                "a regular file"
                            }
                        ),
                        theme::muted(),
                    ),
                    Span::styled("  •  [m] Switch DNS mode", theme::accent()),
                ],
            },
            None => vec![
                Span::styled("Mode: ", theme::muted()),
                Span::styled(
                    if active {
                        "systemd-resolved"
                    } else {
                        "Plain /etc/resolv.conf"
                    },
                    theme::accent(),
                ),
                Span::styled("  •  [m] Switch DNS mode", theme::accent()),
            ],
        };
        lines.push(Line::from(mode_spans));
        lines.push(Line::from(""));
        if let Some(snap) = &snapshot {
            let backend_style = if snap.resolved_active {
                theme::ok()
            } else {
                theme::muted()
            };
            lines.extend(styled_value_lines(
                "Backend",
                vec![Span::styled(snap.backend.clone(), backend_style)],
                width,
                false,
            ));
            let upstream = snap.all_upstreams();
            let spans = if upstream.is_empty() {
                vec![Span::styled("(none)".to_string(), theme::muted())]
            } else {
                ip_tokens_spans(&upstream, ", ")
            };
            lines.extend(styled_value_lines("Upstream DNS", spans, width, false));
            if !snap.protocols.is_empty() {
                lines.extend(styled_value_lines(
                    "Protocols",
                    vec![Span::styled(snap.protocols.clone(), theme::base())],
                    width,
                    false,
                ));
            }
            if let Some(stats) = &snap.cache_stats {
                lines.extend(styled_value_lines(
                    "Cache",
                    vec![Span::styled(
                        format!(
                            "size {} · hits {} · misses {}",
                            stats.current_size, stats.hits, stats.misses
                        ),
                        theme::base(),
                    )],
                    width,
                    false,
                ));
            }
            if !snap.links.is_empty() {
                lines.push(Line::from(Span::styled("Links", theme::accent())));
                for link in &snap.links {
                    let mut spans: Vec<Span<'static>> = Vec::new();
                    let push_sep = |spans: &mut Vec<Span<'static>>| {
                        if !spans.is_empty() {
                            spans.push(Span::styled(" · ".to_string(), theme::muted()));
                        }
                    };
                    if !link.current.is_empty() && !link.dns.contains(&link.current) {
                        push_sep(&mut spans);
                        spans.push(Span::styled("current ".to_string(), theme::muted()));
                        spans.push(Span::styled(link.current.clone(), ip_style(&link.current)));
                    }
                    if !link.dns.is_empty() {
                        push_sep(&mut spans);
                        spans.push(Span::styled("dns ".to_string(), theme::muted()));
                        spans.extend(ip_tokens_spans(&link.dns, ", "));
                    } else if !link.current.is_empty() {
                        push_sep(&mut spans);
                        spans.push(Span::styled("dns ".to_string(), theme::muted()));
                        spans.push(Span::styled(link.current.clone(), ip_style(&link.current)));
                    }
                    if !link.domains.is_empty() {
                        push_sep(&mut spans);
                        spans.push(Span::styled("domains ".to_string(), theme::muted()));
                        spans.push(Span::styled(link.domains.join(" "), theme::base()));
                    }
                    if spans.is_empty() {
                        spans.push(Span::styled("(no upstream)".to_string(), theme::muted()));
                    }
                    lines.extend(styled_value_lines(&link.name, spans, width, false));
                }
            }
        } else {
            if loading {
                lines.push(loading_line(app, "Reading resolver configuration"));
            }
            lines.extend(styled_value_lines(
                "Backend",
                vec![Span::styled(app.dns_hosts.backend.clone(), theme::base())],
                width,
                false,
            ));
            let spans = if app.dns_hosts.dns_servers.is_empty() {
                vec![Span::styled(
                    if loading { "(loading)" } else { "(none)" }.to_string(),
                    theme::muted(),
                )]
            } else {
                ip_tokens_spans(&app.dns_hosts.dns_servers, ", ")
            };
            lines.extend(styled_value_lines("Upstream DNS", spans, width, false));
        }

        lines.push(Line::from(""));
        let heading = if active {
            "[Resolve] — 99-temper-dns.conf"
        } else {
            "/etc/resolv.conf"
        };
        lines.push(Line::from(Span::styled(
            heading,
            if active { theme::ok() } else { theme::accent() },
        )));
        let dirty = if active {
            app.dns_hosts.resolved != app.dns_hosts.loaded
        } else {
            app.dns_hosts.resolv != app.dns_hosts.loaded_resolv
        };
        if dirty {
            lines.push(Line::from(Span::styled("● unsaved changes", theme::warn())));
        }

        if active {
            for (idx, field) in crate::dns::FIELDS.iter().enumerate() {
                let raw = app.dns_hosts.resolved.get(field.key);
                let empty_label = if field.options.is_empty() {
                    "(unset)"
                } else {
                    "(default)"
                };
                let spans = field_value_spans(field.key, raw, empty_label);
                let row = styled_value_lines_labeled(
                    field.label,
                    theme::muted(),
                    spans,
                    width,
                    idx == selected_field,
                );
                let start = lines.len();
                lines.extend(row);
                entry_spans.push((idx, start, lines.len() - start));
            }
        } else {
            for (idx, field) in crate::dns::RESOLV_FIELDS.iter().enumerate() {
                let raw = app.dns_hosts.resolv.get(field.key);
                let spans = if raw.is_empty() {
                    vec![Span::styled("(unset)".to_string(), theme::muted())]
                } else if field.key == "nameservers" {
                    split_ip_spans(&raw)
                } else if field.key == "options" {
                    raw.split_whitespace()
                        .enumerate()
                        .flat_map(|(i, tok)| {
                            let mut v = Vec::new();
                            if i > 0 {
                                v.push(Span::styled(" ".to_string(), theme::base()));
                            }
                            let style = if tok.starts_with("trust-ad") || tok == "edns0" {
                                theme::muted()
                            } else {
                                theme::base()
                            };
                            v.push(Span::styled(tok.to_string(), style));
                            v
                        })
                        .collect()
                } else {
                    vec![Span::styled(raw, theme::base())]
                };
                let row = styled_value_lines_labeled(
                    field.label,
                    theme::muted(),
                    spans,
                    width,
                    idx == selected_field,
                );
                let start = lines.len();
                lines.extend(row);
                entry_spans.push((idx, start, lines.len() - start));
            }
        }
        if let Some(msg) = &app.dns_hosts.message {
            lines.push(Line::from(""));
            for part in wrap_text(msg, width) {
                lines.push(Line::from(Span::styled(part, theme::warn())));
            }
        }
        (lines, entry_spans)
    };

    let (mut lines, mut entry_spans) = build(body.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(body, lines.len(), view_h);
    if track.is_some() && content_rect.width > 0 {
        (lines, entry_spans) = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, lines.len(), view_h);
    }
    let max_scroll = lines.len().saturating_sub(view_h);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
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
    for (idx, s, h) in &entry_spans {
        let from = (*s).max(start);
        let to = (*s + *h).min(start + view_h);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (from - start) as u16,
                    content_rect.width,
                    (to - from) as u16,
                ),
                HitAction::DnsFieldRow(*idx),
            );
        }
    }
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(start).take(view_h).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view_h);
    }
    if active {
        render_action_bar(
            frame,
            chunks[1],
            app,
            &[
                ("[a] Apply & Restart", "a"),
                ("[P] Presets", "P"),
                ("[m] Switch Mode", "m"),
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
                ("[a] Apply", "a"),
                ("[P] Presets", "P"),
                ("[m] Switch Mode", "m"),
                ("[r] Refresh", "r"),
            ],
        );
    }
}

fn render_hosts(frame: &mut Frame, area: Rect, app: &mut App) {
    let loading = app.dns_hosts.rx.is_some();
    let title = title_with_spinner(app, "DNS & Hosts — Hosts", loading);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let view_h = body.height as usize;
    let selected = app.dns_hosts.selected;
    let build = |width: usize| -> (Vec<Line<'static>>, Vec<(usize, usize, usize)>) {
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut entry_spans: Vec<(usize, usize, usize)> = Vec::new();
        lines.push(Line::from(Span::styled("/etc/hosts", theme::accent())));
        if app.dns_hosts.entries.is_empty() {
            let line = if loading {
                loading_line(app, "Loading host entries")
            } else {
                Line::from(Span::styled("  no entries", theme::muted()))
            };
            lines.push(line);
        }
        for (pos, (_, entry)) in app.dns_hosts.entries.iter().enumerate() {
            let spans = vec![Span::styled(entry.names.join(" "), theme::base())];
            let row = styled_value_lines_labeled(
                &entry.ip,
                ip_style(&entry.ip),
                spans,
                width,
                pos == selected,
            );
            let start = lines.len();
            lines.extend(row);
            entry_spans.push((pos, start, lines.len() - start));
        }
        if let Some(msg) = &app.dns_hosts.message {
            lines.push(Line::from(""));
            for part in wrap_text(msg, width) {
                lines.push(Line::from(Span::styled(part, theme::warn())));
            }
        }
        (lines, entry_spans)
    };
    let (mut lines, mut entry_spans) = build(body.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(body, lines.len(), view_h);
    if track.is_some() && content_rect.width > 0 {
        (lines, entry_spans) = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, lines.len(), view_h);
    }
    let max_scroll = lines.len().saturating_sub(view_h);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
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
    for (pos, s, h) in &entry_spans {
        let from = (*s).max(start);
        let to = (*s + *h).min(start + view_h);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (from - start) as u16,
                    content_rect.width,
                    (to - from) as u16,
                ),
                HitAction::DnsHostRow(*pos),
            );
        }
    }
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(start).take(view_h).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view_h);
    }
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
