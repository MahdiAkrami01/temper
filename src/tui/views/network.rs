// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    display_width, draw_scrollbar, loading_line, pad_to_width, padded_inner, render_action_bar,
    split_scrollbar, title_with_spinner, wrap_styled_spans, wrap_text,
};
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn subview_label(idx: usize) -> &'static str {
    match idx {
        0 => "Interfaces",
        1 => "Ports — Listening",
        2 => "Ports — Connections",
        3 => "Firewall",
        4 => "SSH",
        _ => "",
    }
}

type ColumnStyle = (usize, usize, Style);
type TableRow = (String, Style, Vec<ColumnStyle>);

struct TableShell {
    header: String,
    status_spans: Option<Vec<Span<'static>>>,
    columns: Option<Vec<(&'static str, usize)>>,
    sort: Option<(usize, crate::tui::hitmap::SortDir)>,
    lines: Vec<TableRow>,
}

fn firewall_guidance(snapshot: &crate::netinfo::NetworkSnapshot) -> Option<Line<'static>> {
    let backend = snapshot.firewall_backend.trim();
    let not_installed =
        backend.is_empty() || backend.contains("not installed") || backend == "none";
    let active = snapshot.firewall_active
        || snapshot
            .firewall_status
            .to_ascii_lowercase()
            .contains("active");
    if not_installed {
        Some(Line::from(Span::styled(
            "No firewall backend detected. [I] installs ufw (Debian/Ubuntu) or firewalld (RHEL family), allows the SSH port first and enables it.",
            theme::warn(),
        )))
    } else if !active {
        Some(Line::from(Span::styled(
            "Firewall is installed but inactive. Press [t] Enable (the SSH port is protected automatically).",
            theme::warn(),
        )))
    } else {
        None
    }
}

fn build_header(table: &TableShell, width: usize) -> Vec<Line<'static>> {
    let mut header: Vec<Line> = Vec::new();
    if let Some(spans) = &table.status_spans {
        for parts in wrap_styled_spans(spans.clone(), width.max(1)) {
            header.push(Line::from(parts));
        }
        header.push(Line::from(Span::styled(
            "─".repeat(width.max(1)),
            theme::border(),
        )));
    } else {
        for h in table.header.lines() {
            for part in wrap_text(h, width) {
                header.push(Line::from(Span::styled(part, theme::bold())));
            }
        }
    }
    header
}

/// Split a plain row into styled column segments (start/end in chars).
fn colorize(text: &str, cols: &[(usize, usize, Style)]) -> Vec<Span<'static>> {
    let chars: Vec<char> = text.chars().collect();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut pos = 0usize;
    for (start, end, style) in cols {
        let start = (*start).max(pos).min(chars.len());
        let end = (*end).min(chars.len());
        if start > pos {
            spans.push(Span::styled(
                chars[pos..start].iter().collect::<String>(),
                theme::base(),
            ));
        }
        if start < end {
            spans.push(Span::styled(
                chars[start..end].iter().collect::<String>(),
                *style,
            ));
        }
        pos = end.max(pos);
    }
    if pos < chars.len() {
        spans.push(Span::styled(
            chars[pos..].iter().collect::<String>(),
            theme::base(),
        ));
    }
    spans
}

fn col_starts(widths: &[usize]) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut x = 0usize;
    for (i, w) in widths.iter().enumerate() {
        if i > 0 {
            x += 2;
        }
        starts.push(x);
        x += w;
    }
    starts
}

fn col_widths(rows: &[Vec<String>], headers: &[&str]) -> Vec<usize> {
    headers
        .iter()
        .enumerate()
        .map(|(i, header)| {
            rows.iter()
                .map(|row| row.get(i).map(|v| display_width(v)).unwrap_or(0))
                .max()
                .unwrap_or(0)
                .max(display_width(header) + 2)
        })
        .collect()
}

fn format_cols(cells: &[String], widths: &[usize]) -> String {
    cells
        .iter()
        .enumerate()
        .map(|(i, cell)| {
            let width = widths.get(i).copied().unwrap_or(0);
            if i + 1 == cells.len() {
                cell.clone()
            } else {
                format!("{:<width$}", cell, width = width)
            }
        })
        .collect::<Vec<_>>()
        .join("  ")
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    if app.section == crate::tui::app::Section::Ssh {
        return crate::tui::views::ssh::render(frame, area, app);
    }
    if app.section == crate::tui::app::Section::Interfaces {
        return crate::tui::views::interfaces::render(frame, area, app);
    }
    let subview = app.network.subview;
    let title = title_with_spinner(app, subview_label(subview), app.network.rx.is_some());
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    let Some(snap) = app.network.snapshot.clone() else {
        frame.render_widget(
            Paragraph::new(loading_line(app, "Collecting network data")).style(theme::base()),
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
                let mut parts = vec![
                    iface.name.clone(),
                    state.to_string(),
                    format!("mtu {}", iface.mtu),
                ];
                if !iface.mac.is_empty() {
                    parts.push(iface.mac.clone());
                }
                if !iface.ipv4.is_empty() {
                    parts.push(format!("v4 {}", iface.ipv4.join(",")));
                }
                if !iface.ipv6.is_empty() {
                    parts.push(format!("v6 {}", iface.ipv6.join(",")));
                }
                parts.push(format!(
                    "rx {}  tx {}",
                    crate::netinfo::format_bytes(iface.rx_bytes),
                    crate::netinfo::format_bytes(iface.tx_bytes)
                ));
                let style = if idx == selected {
                    theme::selected()
                } else if iface.up {
                    theme::base()
                } else {
                    theme::muted()
                };
                rows.push((parts.join("  "), style, Vec::new()));
            }
            TableShell {
                header: "IFACE  STATE  MTU  MAC  ADDRESSES  RX/TX".to_string(),
                status_spans: None,
                columns: None,
                sort: None,
                lines: rows,
            }
        }
        1 => {
            let headers = [
                "PORT",
                "PROTO",
                "BIND",
                "PROCESS (PID)",
                "CONTAINER",
                "FIREWALL",
            ];
            let ports = app.sorted_ports();
            let cells: Vec<Vec<String>> = ports
                .iter()
                .map(|port| {
                    vec![
                        port.port.to_string(),
                        port.proto.clone(),
                        port.bind.clone(),
                        if port.process.is_empty() {
                            "-".to_string()
                        } else {
                            port.process.clone()
                        },
                        if port.container.is_empty() {
                            "-".to_string()
                        } else {
                            port.container.clone()
                        },
                        port.firewall.clone(),
                    ]
                })
                .collect();
            let widths = col_widths(&cells, &headers);
            let starts = col_starts(&widths);
            let mut rows = Vec::new();
            for (idx, row) in cells.iter().enumerate() {
                let style = if idx == selected {
                    theme::selected()
                } else {
                    theme::base()
                };
                let bind = row.get(2).map(String::as_str).unwrap_or("");
                let bind_style = if bind == "0.0.0.0" || bind == "::" || bind == "*" {
                    theme::warn()
                } else {
                    theme::ok()
                };
                let verdict = row
                    .get(5)
                    .map(|v| v.to_ascii_uppercase())
                    .unwrap_or_default();
                let verdict_style = if verdict.contains("ALLOW") {
                    theme::health_state()
                } else if verdict.contains("DENY")
                    || verdict.contains("BLOCK")
                    || verdict.contains("REJECT")
                {
                    theme::err()
                } else {
                    theme::state_badge(&verdict, true)
                };
                let cols = vec![
                    (starts[0], starts[0] + widths[0], theme::iface()),
                    (starts[1], starts[1] + widths[1], theme::muted()),
                    (starts[2], starts[2] + widths[2], bind_style),
                    (starts[3], starts[3] + widths[3], theme::base()),
                    (
                        starts[4],
                        starts[4] + widths[4],
                        if row.get(4).map(|v| v == "-").unwrap_or(true) {
                            theme::optional_toggle()
                        } else {
                            theme::tag_podman()
                        },
                    ),
                    (starts[5], starts[5] + widths[5], verdict_style),
                ];
                rows.push((format_cols(row, &widths), style, cols));
            }
            TableShell {
                header: String::new(),
                status_spans: None,
                columns: Some(
                    headers
                        .iter()
                        .zip(widths.iter())
                        .map(|(h, w)| (*h, *w))
                        .collect(),
                ),
                sort: Some((app.network.port_sort_col, app.network.port_sort_dir)),
                lines: rows,
            }
        }
        2 => {
            let headers = [
                "REMOTE IP",
                "TOTAL",
                "ESTAB",
                "SYN_RECV",
                "TIME_WAIT",
                "STATUS",
            ];
            let remotes = app.sorted_remotes();
            let cells: Vec<Vec<String>> = remotes
                .iter()
                .map(|remote| {
                    vec![
                        remote.ip.clone(),
                        remote.total.to_string(),
                        remote.established.to_string(),
                        remote.syn_recv.to_string(),
                        remote.time_wait.to_string(),
                        remote.level.label().to_string(),
                    ]
                })
                .collect();
            let widths = col_widths(&cells, &headers);
            let starts = col_starts(&widths);
            let mut rows = Vec::new();
            for (idx, remote) in remotes.iter().enumerate() {
                let style = if idx == selected {
                    theme::selected()
                } else {
                    match remote.level {
                        crate::netinfo::FloodLevel::Flood => theme::err(),
                        crate::netinfo::FloodLevel::High => theme::warn(),
                        crate::netinfo::FloodLevel::Normal => theme::base(),
                    }
                };
                let level_style = match remote.level {
                    crate::netinfo::FloodLevel::Flood => theme::err(),
                    crate::netinfo::FloodLevel::High => theme::warn(),
                    crate::netinfo::FloodLevel::Normal => theme::ok(),
                };
                let cols = vec![
                    (starts[0], starts[0] + widths[0], theme::ipv4()),
                    (starts[1], starts[1] + widths[1], theme::base()),
                    (starts[2], starts[2] + widths[2], theme::base()),
                    (starts[3], starts[3] + widths[3], theme::base()),
                    (starts[4], starts[4] + widths[4], theme::base()),
                    (starts[5], starts[5] + widths[5], level_style),
                ];
                rows.push((format_cols(&cells[idx], &widths), style, cols));
            }
            TableShell {
                header: String::new(),
                status_spans: None,
                columns: Some(
                    headers
                        .iter()
                        .zip(widths.iter())
                        .map(|(h, w)| (*h, *w))
                        .collect(),
                ),
                sort: Some((app.network.remote_sort_col, app.network.remote_sort_dir)),
                lines: rows,
            }
        }
        3 => {
            let rules = app.sorted_firewall_rules();
            let num_w = rules
                .iter()
                .map(|r| r.num.to_string().len())
                .max()
                .unwrap_or(1)
                .max(3);
            let action_w = rules
                .iter()
                .map(|r| display_width(&r.action))
                .max()
                .unwrap_or(8)
                .clamp(8, 18);
            let to_w = rules
                .iter()
                .map(|r| display_width(&r.to))
                .max()
                .unwrap_or(10)
                .clamp(10, 30);
            let from_w = rules
                .iter()
                .map(|r| display_width(&r.from))
                .max()
                .unwrap_or(10)
                .clamp(10, 30);
            let mut rows = Vec::new();
            for (idx, rule) in rules.iter().enumerate() {
                let used = crate::netinfo::usage_for_rule(rule, &snap.ports);
                let text = format!(
                    "{:<num_w$}  {:<action_w$}  {:<to_w$}  {:<from_w$}  {}",
                    rule.num, rule.action, rule.to, rule.from, used
                );
                let style = if idx == selected {
                    theme::selected()
                } else {
                    theme::base()
                };
                let used_start = num_w + action_w + to_w + from_w + 4 * 2;
                let action_style = if rule.allows() {
                    theme::ok()
                } else if rule.action.to_ascii_uppercase().contains("LIMIT") {
                    theme::warn()
                } else {
                    theme::err()
                };
                let used_style = if used.to_ascii_lowercase().contains("unused") {
                    theme::muted()
                } else if used.starts_with("ctr:") {
                    theme::tag_podman()
                } else {
                    theme::accent()
                };
                let from_style = if crate::firewall::is_blanket(&rule.from) {
                    theme::warn()
                } else {
                    theme::ipv4()
                };
                let cols = vec![
                    (0, num_w, theme::dim()),
                    (num_w + 2, num_w + 2 + action_w, action_style),
                    (
                        num_w + 2 + action_w + 2,
                        num_w + 2 + action_w + 2 + to_w,
                        theme::iface(),
                    ),
                    (
                        num_w + 2 + action_w + 2 + to_w + 2,
                        num_w + 2 + action_w + 2 + to_w + 2 + from_w,
                        from_style,
                    ),
                    (used_start, used_start + used.chars().count(), used_style),
                ];
                rows.push((text, style, cols));
            }
            let backend = if snap.firewall_backend.trim().is_empty() {
                "none"
            } else {
                snap.firewall_backend.trim()
            };
            let not_installed = backend.contains("not installed") || backend == "none";
            let active = snap.firewall_active
                || snap.firewall_status.to_ascii_lowercase().contains("active");
            let sep = || Span::styled(" │ ", theme::muted());
            let state_span = if not_installed {
                Span::styled("not installed", theme::muted())
            } else if active {
                Span::styled("ACTIVE", theme::ok())
            } else {
                Span::styled("INACTIVE", theme::err())
            };
            let ipv6_span = if snap.ipv6_enabled {
                Span::styled("on", theme::ok())
            } else {
                Span::styled("off", theme::muted())
            };
            let ping_span = if snap.ping_disabled {
                Span::styled("blocked", theme::ok())
            } else {
                Span::styled("allowed", theme::muted())
            };
            let guard_span = if snap.docker_guard.contains("active") {
                Span::styled("active", theme::ok())
            } else {
                Span::styled("off", theme::muted())
            };
            let status_spans: Vec<Span<'static>> = vec![
                Span::styled("Backend: ", theme::muted()),
                Span::styled(backend.to_string(), theme::accent()),
                sep(),
                Span::styled("State: ", theme::muted()),
                state_span,
                sep(),
                Span::styled("IPv6: ", theme::muted()),
                ipv6_span,
                sep(),
                Span::styled("Ping: ", theme::muted()),
                ping_span,
                sep(),
                Span::styled("Docker guard: ", theme::muted()),
                guard_span,
                sep(),
                Span::styled(format!("{} rules", rules.len()), theme::muted()),
            ];
            TableShell {
                header: String::new(),
                status_spans: Some(status_spans),
                columns: Some(vec![
                    ("#", num_w),
                    ("ACTION", action_w),
                    ("TO", to_w),
                    ("FROM", from_w),
                    ("USED", 10),
                ]),
                sort: Some((app.network.fw_sort_col, app.network.fw_sort_dir)),
                lines: rows,
            }
        }
        _ => {
            let mut rows = Vec::new();
            for (idx, login) in snap.logins.iter().enumerate() {
                let result = if login.accepted { "OK" } else { "FAIL" };
                let text = format!(
                    "{}  {}  {}  {}  {}",
                    result, login.time, login.user, login.source_ip, login.method
                );
                let style = if idx == selected {
                    theme::selected()
                } else if login.accepted {
                    theme::base()
                } else {
                    theme::err()
                };
                rows.push((text, style, Vec::new()));
            }
            let mut summary = String::new();
            for (label, value) in &snap.ssh_summary {
                summary.push_str(&format!("{}: {}   ", label, value));
            }
            summary.push('\n');
            summary.push_str("RES  TIME  USER  SOURCE IP  METHOD");
            TableShell {
                header: summary,
                status_spans: None,
                columns: None,
                sort: None,
                lines: rows,
            }
        }
    };

    let inner_h = inner.height as usize;
    let mut header = build_header(&table, width);
    if subview == 3 {
        if let Some(line) = app.network.snapshot.as_ref().and_then(firewall_guidance) {
            header.push(line);
        }
    }
    let mut sortable_row = table.columns.is_some().then_some(header.len());
    if sortable_row.is_some() {
        header.push(Line::from(""));
    }
    let bar_row = matches!(subview, 1..=3) && inner_h > header.len() + 2;
    let reserved = header.len() + usize::from(bar_row);
    let mut view_rows = inner_h.saturating_sub(reserved).max(1);
    let content_height = inner.height.saturating_sub(u16::from(bar_row));
    let build_visual = |render_width: usize| -> Vec<(usize, Line)> {
        let mut visual: Vec<(usize, Line)> = Vec::new();
        for (idx, (text, style, cols)) in table.lines.iter().enumerate() {
            if *style != theme::selected()
                && !cols.is_empty()
                && display_width(text) <= render_width.saturating_sub(2).max(1)
            {
                visual.push((idx, Line::from(colorize(text, cols))));
                continue;
            }
            for (i, part) in wrap_text(text, render_width.saturating_sub(2).max(1))
                .into_iter()
                .enumerate()
            {
                let text = if i == 0 { part } else { format!("  {}", part) };
                let text = if *style == theme::selected() {
                    pad_to_width(&text, render_width)
                } else {
                    text
                };
                visual.push((idx, Line::from(Span::styled(text, *style))));
            }
        }
        visual
    };
    // Every entry becomes one or more visual lines; hit rects span them all.
    let mut visual = build_visual(width);
    let mut content_rect = Rect::new(inner.x, inner.y, inner.width, content_height);
    let mut track: Option<Rect> = None;
    if visual.len() > view_rows && inner.width > 2 {
        let (cr, t) = split_scrollbar(content_rect, visual.len(), view_rows);
        content_rect = cr;
        track = t;
        let render_width = content_rect.width as usize;
        header = build_header(&table, render_width);
        if subview == 3 {
            if let Some(line) = app.network.snapshot.as_ref().and_then(firewall_guidance) {
                header.push(line);
            }
        }
        sortable_row = table.columns.is_some().then_some(header.len());
        if sortable_row.is_some() {
            header.push(Line::from(""));
        }
        view_rows = inner_h
            .saturating_sub(header.len() + usize::from(bar_row))
            .max(1);
        visual = build_visual(render_width);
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
    app.hitmap.add_scroll(content_rect, ScrollArea::Network);
    let total_visual = visual.len();
    for (idx, entry_start, h) in spans_by_entry {
        let from = entry_start.max(offset);
        let to = (entry_start + h).min(offset + view_rows);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + header.len() as u16 + (from - offset) as u16,
                    content_rect.width,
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
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let (Some(columns), Some(row), Some((col, dir))) =
        (table.columns.as_ref(), sortable_row, table.sort)
    {
        if (row as u16) < content_rect.height {
            crate::tui::widgets::render_sortable_header(
                frame,
                Rect::new(
                    content_rect.x,
                    content_rect.y + row as u16,
                    content_rect.width,
                    1,
                ),
                app,
                columns,
                col,
                dir,
            );
        }
    }
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, offset, total_visual, view_rows);
    }
    if bar_row {
        let bar_area = Rect::new(
            inner.x,
            inner.y + inner.height.saturating_sub(1),
            inner.width,
            1,
        );
        if subview == 1 {
            render_action_bar(
                frame,
                bar_area,
                app,
                &[
                    ("[a] Allow", "a"),
                    ("[x] Block", "x"),
                    ("[k] Kill", "k"),
                    ("[r] Refresh", "r"),
                ],
            );
        } else if subview == 2 {
            render_action_bar(
                frame,
                bar_area,
                app,
                &[
                    ("[b] Ban", "b"),
                    ("[o] Sort", "o"),
                    ("[O] Dir", "O"),
                    ("[r] Refresh", "r"),
                ],
            );
        } else {
            let not_installed = app
                .network
                .snapshot
                .as_ref()
                .map(|s| {
                    let backend = s.firewall_backend.trim();
                    backend.is_empty() || backend.contains("not installed") || backend == "none"
                })
                .unwrap_or(false);
            if not_installed {
                render_action_bar(
                    frame,
                    bar_area,
                    app,
                    &[("[I] Install firewall", "I"), ("[r] Refresh", "r")],
                );
            } else {
                render_action_bar(
                    frame,
                    bar_area,
                    app,
                    &[
                        ("[a] Add rule", "a"),
                        ("[d] Delete", "d"),
                        ("[b] Ban", "b"),
                        ("[u] Unban", "u"),
                        ("[t] Enable/Disable", "t"),
                        ("[D] Policy", "D"),
                        ("[p] Presets", "p"),
                        ("[s] Ping", "s"),
                        ("[g] Guard", "g"),
                        ("[r] Refresh", "r"),
                    ],
                );
            }
        }
    }
}
