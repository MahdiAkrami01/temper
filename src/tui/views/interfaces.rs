// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::netcfg::{ArpRow, RouteRow};
use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, render_action_bar, split_scrollbar,
    title_with_spinner, wrap_styled_spans,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn frame_block(title: &str, app: &App) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(
            format!(" {} ", title),
            crate::tui::theme::accent(),
        ))
}

fn build_spans(visual: &[(Option<usize>, Line)]) -> Vec<(usize, usize, usize)> {
    let mut spans: Vec<(usize, usize, usize)> = Vec::new();
    for (pos, (idx, _)) in visual.iter().enumerate() {
        let Some(idx) = idx else { continue };
        match spans.last_mut() {
            Some(last) if last.0 == *idx => last.2 += 1,
            _ => spans.push((*idx, pos, 1)),
        }
    }
    spans
}

fn selection_offset(
    spans: &[(usize, usize, usize)],
    selected: usize,
    scroll: usize,
    view_rows: usize,
    max_scroll: usize,
) -> usize {
    let mut s = scroll;
    if let Some((_, sel_start, sel_h)) = spans.iter().find(|(idx, _, _)| *idx == selected) {
        if *sel_start < s {
            s = *sel_start;
        } else if *sel_start + *sel_h > s + view_rows {
            s = (*sel_start + *sel_h).saturating_sub(view_rows);
        }
    }
    s.min(max_scroll)
}

fn message_lines(app: &App, width: usize) -> (Vec<Line<'static>>, u16) {
    let lines: Vec<Line<'static>> = app
        .network
        .message
        .as_deref()
        .map(|msg| {
            crate::tui::widgets::wrap_text(msg, width)
                .into_iter()
                .take(3)
                .map(|part| Line::from(Span::styled(part, theme::ok())))
                .collect()
        })
        .unwrap_or_default();
    let h = lines.len() as u16;
    (lines, h)
}

fn register_rows(
    app: &mut App,
    rows_area: Rect,
    spans: &[(usize, usize, usize)],
    offset: usize,
    view_rows: usize,
    make: impl Fn(usize) -> HitAction,
) {
    for (idx, entry_start, h) in spans {
        let from = (*entry_start).max(offset);
        let to = (*entry_start + *h).min(offset + view_rows);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    rows_area.x,
                    rows_area.y + (from - offset) as u16,
                    rows_area.width,
                    (to - from) as u16,
                ),
                make(*idx),
            );
        }
    }
}

fn render_interfaces_tab(frame: &mut Frame, area: Rect, app: &mut App) {
    let ifaces = app
        .network
        .snapshot
        .as_ref()
        .map(|s| s.interfaces.clone())
        .unwrap_or_default();
    let title = title_with_spinner(
        app,
        &format!("Interfaces ({})", ifaces.len()),
        app.network.rx.is_some() || app.network.net_action_rx.is_some(),
    );
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let (msg_lines, msg_h) = message_lines(app, width);
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let view_rows = body.height as usize;
    let selected = app
        .network
        .iface_selected
        .min(ifaces.len().saturating_sub(1));
    let build_visual = |width: usize| -> Vec<(Option<usize>, Line)> {
        let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
        if ifaces.is_empty() {
            let line = if app.network.rx.is_some() {
                loading_line(app, "Collecting network interfaces")
            } else {
                Line::from(Span::styled("No network interfaces found.", theme::muted()))
            };
            visual.push((None, line));
        } else {
            for (idx, iface) in ifaces.iter().enumerate() {
                let name_style = if idx == selected {
                    theme::selected()
                } else {
                    theme::iface()
                };
                let mut head = vec![
                    Span::styled(iface.name.clone(), name_style),
                    Span::styled("  ".to_string(), theme::dim()),
                    Span::styled(
                        if iface.up { "UP" } else { "DOWN" }.to_string(),
                        if iface.up {
                            theme::badge_ok()
                        } else if iface.ipv4.is_empty() && iface.ipv6.is_empty() {
                            // Unconfigured/idle NIC: benign, not alarming.
                            theme::badge_muted()
                        } else {
                            // Down while carrying addresses is a real outage.
                            theme::badge_err()
                        },
                    ),
                    Span::styled(format!("  mtu {}", iface.mtu), theme::muted()),
                ];
                if !iface.mac.is_empty() {
                    head.push(Span::styled("  mac ".to_string(), theme::dim()));
                    head.push(Span::styled(iface.mac.clone(), theme::mac()));
                }
                visual.push((Some(idx), Line::from(head)));
                if !iface.ipv4.is_empty() {
                    let mut spans = vec![Span::styled("  inet ".to_string(), theme::dim())];
                    for (i, ip) in iface.ipv4.iter().enumerate() {
                        if i > 0 {
                            spans.push(Span::styled(" ".to_string(), theme::dim()));
                        }
                        spans.push(Span::styled(ip.clone(), theme::ipv4()));
                    }
                    for line in wrap_styled_spans(spans, width) {
                        visual.push((Some(idx), Line::from(line)));
                    }
                }
                if !iface.ipv6.is_empty() {
                    let mut spans = vec![Span::styled("  inet6 ".to_string(), theme::dim())];
                    for (i, ip) in iface.ipv6.iter().enumerate() {
                        if i > 0 {
                            spans.push(Span::styled(" ".to_string(), theme::dim()));
                        }
                        spans.push(Span::styled(ip.clone(), theme::ipv6()));
                    }
                    for line in wrap_styled_spans(spans, width) {
                        visual.push((Some(idx), Line::from(line)));
                    }
                }
                let traffic = vec![
                    Span::styled("  traffic ".to_string(), theme::dim()),
                    Span::styled(
                        format!("↓{}", crate::netinfo::format_bytes(iface.rx_bytes)),
                        theme::ok(),
                    ),
                    Span::styled("  ".to_string(), theme::dim()),
                    Span::styled(
                        format!("↑{}", crate::netinfo::format_bytes(iface.tx_bytes)),
                        theme::accent(),
                    ),
                ];
                for line in wrap_styled_spans(traffic, width) {
                    visual.push((Some(idx), Line::from(line)));
                }
                visual.push((None, Line::from("")));
            }
        }
        visual
    };
    let mut visual = build_visual(width);
    let mut content_rect = body;
    let mut track: Option<Rect> = None;
    if visual.len() > view_rows && body.width > 2 {
        let (cr, t) = split_scrollbar(body, visual.len(), view_rows);
        content_rect = cr;
        track = t;
        visual = build_visual(content_rect.width as usize);
    }
    let spans = build_spans(&visual);
    let total = visual.len();
    let max_scroll = total.saturating_sub(view_rows);
    if !ifaces.is_empty() && app.network.iface_last_selected != Some(selected) {
        app.network.iface_scroll = selection_offset(
            &spans,
            selected,
            app.network.iface_scroll,
            view_rows,
            max_scroll,
        );
        app.network.iface_last_selected = Some(selected);
    }
    app.network.iface_scroll = app.network.iface_scroll.min(max_scroll);
    let offset = app.network.iface_scroll;
    app.scroll_max.insert(ScrollArea::NetInterfaces, max_scroll);
    app.hitmap
        .add_scroll(content_rect, ScrollArea::NetInterfaces);
    register_rows(
        app,
        content_rect,
        &spans,
        offset,
        view_rows,
        HitAction::IfaceRow,
    );
    let lines: Vec<Line> = visual
        .into_iter()
        .skip(offset)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, offset, total, view_rows);
    }
    if msg_h > 0 {
        frame.render_widget(
            Paragraph::new(msg_lines.clone()).style(theme::base()),
            chunks[1],
        );
    }
    render_action_bar(
        frame,
        chunks[2],
        app,
        &[
            ("[s] Up/Down", "s"),
            ("[a] Add IP", "a"),
            ("[d] Del IP", "d"),
            ("[r] Refresh", "r"),
        ],
    );
}

fn render_routes_tab(frame: &mut Frame, area: Rect, app: &mut App) {
    let routes: Vec<RouteRow> = app.network.routes.clone();
    let title = title_with_spinner(
        app,
        &format!("Routes ({})", routes.len()),
        app.network.routes_rx.is_some() || app.network.net_action_rx.is_some(),
    );
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let (msg_lines, msg_h) = message_lines(app, width);
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let selected = app
        .network
        .route_selected
        .min(routes.len().saturating_sub(1));
    let columns: Vec<(&'static str, usize)> = vec![
        ("DESTINATION", 24),
        ("GATEWAY", 18),
        ("DEV", 12),
        ("PROTO", 8),
        ("METRIC", 8),
    ];
    let cells: Vec<Vec<(String, ratatui::style::Style)>> = routes
        .iter()
        .map(|route| {
            vec![
                (
                    route.dest.clone(),
                    if route.dest == "default" {
                        theme::warn()
                    } else {
                        theme::cidr()
                    },
                ),
                (
                    if route.via.is_empty() {
                        "-".to_string()
                    } else {
                        route.via.clone()
                    },
                    theme::ok(),
                ),
                (
                    if route.dev.is_empty() {
                        "-".to_string()
                    } else {
                        route.dev.clone()
                    },
                    theme::iface(),
                ),
                (route.proto.clone(), theme::muted()),
                (route.metric.clone(), theme::muted()),
            ]
        })
        .collect();
    if routes.is_empty() {
        app.hitmap.add_scroll(body, ScrollArea::NetRoutes);
        app.scroll_max.insert(ScrollArea::NetRoutes, 0);
        let line = if app.network.routes_rx.is_some() {
            loading_line(app, "Reading kernel routing table")
        } else {
            Line::from(Span::styled("No routes found.", theme::muted()))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), body);
    } else {
        let start = crate::tui::widgets::draw_table(
            frame,
            app,
            body,
            &columns,
            &cells,
            selected,
            app.network.route_scroll,
            ScrollArea::NetRoutes,
            Some(&|idx| HitAction::RouteRow(idx)),
        );
        app.network.route_scroll = start;
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    frame.render_widget(
        Paragraph::new(crate::tui::widgets::table_divider(body.width as usize))
            .style(theme::base()),
        Rect::new(chunks[2].x, chunks[2].y, chunks[2].width, 1),
    );
    let detail = routes
        .get(selected)
        .map(|route| format!("Raw: {}", route.raw))
        .unwrap_or_else(|| "Raw: (none)".to_string());
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(detail, theme::muted()))).style(theme::base()),
        Rect::new(chunks[3].x, chunks[3].y, chunks[3].width, 1),
    );
    render_action_bar(
        frame,
        chunks[4],
        app,
        &[
            ("[a] Add route", "a"),
            ("[x] Delete", "x"),
            ("[r] Refresh", "r"),
        ],
    );
}

fn render_arp_tab(frame: &mut Frame, area: Rect, app: &mut App) {
    let arp: Vec<ArpRow> = app.network.arp.clone();
    let title = title_with_spinner(
        app,
        &format!("ARP / Neighbours ({})", arp.len()),
        app.network.arp_rx.is_some() || app.network.net_action_rx.is_some(),
    );
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let (msg_lines, msg_h) = message_lines(app, width);
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let selected = app.network.arp_selected.min(arp.len().saturating_sub(1));
    let columns: Vec<(&'static str, usize)> = vec![
        ("IP ADDRESS", 20),
        ("DEV", 14),
        ("MAC ADDRESS", 20),
        ("STATE", 12),
    ];
    let cells: Vec<Vec<(String, ratatui::style::Style)>> = arp
        .iter()
        .map(|entry| {
            let state_style = match entry.state.as_str() {
                "REACHABLE" => theme::badge_ok(),
                "STALE" | "DELAY" | "PROBE" => theme::badge_warn(),
                "FAILED" | "INCOMPLETE" => theme::badge_err(),
                _ => theme::badge_muted(),
            };
            vec![
                (entry.ip.clone(), theme::ipv4()),
                (entry.dev.clone(), theme::iface()),
                (entry.lladdr.clone(), theme::mac()),
                (entry.state.clone(), state_style),
            ]
        })
        .collect();
    if arp.is_empty() {
        app.hitmap.add_scroll(body, ScrollArea::NetArp);
        app.scroll_max.insert(ScrollArea::NetArp, 0);
        let line = if app.network.arp_rx.is_some() {
            loading_line(app, "Reading neighbour table")
        } else {
            Line::from(Span::styled("No neighbour entries.", theme::muted()))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), body);
    } else {
        let start = crate::tui::widgets::draw_table(
            frame,
            app,
            body,
            &columns,
            &cells,
            selected,
            app.network.arp_scroll,
            ScrollArea::NetArp,
            Some(&|idx| HitAction::ArpRow(idx)),
        );
        app.network.arp_scroll = start;
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    frame.render_widget(
        Paragraph::new(crate::tui::widgets::table_divider(body.width as usize))
            .style(theme::base()),
        Rect::new(chunks[2].x, chunks[2].y, chunks[2].width, 1),
    );
    let detail = arp
        .get(selected)
        .map(|entry| {
            format!(
                "IP: {}  Dev: {}  MAC: {}  State: {}",
                entry.ip, entry.dev, entry.lladdr, entry.state
            )
        })
        .unwrap_or_else(|| "IP: (none)".to_string());
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(detail, theme::muted()))).style(theme::base()),
        Rect::new(chunks[3].x, chunks[3].y, chunks[3].width, 1),
    );
    render_action_bar(
        frame,
        chunks[4],
        app,
        &[("[f] Flush stale", "f"), ("[r] Refresh", "r")],
    );
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.interfaces_sub {
        0 => render_interfaces_tab(frame, area, app),
        1 => render_routes_tab(frame, area, app),
        _ => render_arp_tab(frame, area, app),
    }
}
