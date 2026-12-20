// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::netcfg::{ArpRow, RouteRow};
use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, render_action_bar, value_lines, value_lines_selected};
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
    let block = frame_block(&format!("Interfaces ({})", ifaces.len()), app);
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
    let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
    if ifaces.is_empty() {
        visual.push((
            None,
            Line::from(Span::styled(
                if app.network.rx.is_some() {
                    "Collecting network interfaces"
                } else {
                    "No network interfaces found."
                },
                theme::muted(),
            )),
        ));
    } else {
        let selected = app
            .network
            .iface_selected
            .min(ifaces.len().saturating_sub(1));
        for (idx, iface) in ifaces.iter().enumerate() {
            let mut addr = iface.ipv4.clone();
            addr.extend(iface.ipv6.clone());
            let value = format!(
                "{}  mtu {}  mac {}  {}  rx {}  tx {}",
                if iface.up { "UP" } else { "DOWN" },
                iface.mtu,
                if iface.mac.is_empty() {
                    "-"
                } else {
                    &iface.mac
                },
                if addr.is_empty() {
                    "(no address)".to_string()
                } else {
                    addr.join(", ")
                },
                crate::netinfo::format_bytes(iface.rx_bytes),
                crate::netinfo::format_bytes(iface.tx_bytes)
            );
            let lines = if idx == selected {
                value_lines_selected(&iface.name, &value, width)
            } else {
                value_lines(&iface.name, &value, width)
            };
            visual.extend(lines.into_iter().map(|line| (Some(idx), line)));
        }
    }
    let spans = build_spans(&visual);
    let view_rows = body.height as usize;
    let max_scroll = visual.len().saturating_sub(view_rows);
    let selected = app
        .network
        .iface_selected
        .min(ifaces.len().saturating_sub(1));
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
    app.hitmap.add_scroll(body, ScrollArea::NetInterfaces);
    register_rows(app, body, &spans, offset, view_rows, HitAction::IfaceRow);
    let lines: Vec<Line> = visual
        .into_iter()
        .skip(offset)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), body);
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
    let block = frame_block(&format!("Routes ({})", routes.len()), app);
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
    let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
    if routes.is_empty() {
        visual.push((
            None,
            Line::from(Span::styled(
                if app.network.routes_rx.is_some() {
                    "Reading kernel routing table"
                } else {
                    "No routes found."
                },
                theme::muted(),
            )),
        ));
    } else {
        let selected = app
            .network
            .route_selected
            .min(routes.len().saturating_sub(1));
        for (idx, route) in routes.iter().enumerate() {
            let value = format!(
                "via {}  dev {}  proto {}  metric {}",
                if route.via.is_empty() {
                    "-"
                } else {
                    &route.via
                },
                if route.dev.is_empty() {
                    "-"
                } else {
                    &route.dev
                },
                if route.proto.is_empty() {
                    "-"
                } else {
                    &route.proto
                },
                if route.metric.is_empty() {
                    "-"
                } else {
                    &route.metric
                }
            );
            let lines = if idx == selected {
                value_lines_selected(&route.dest, &value, width)
            } else {
                value_lines(&route.dest, &value, width)
            };
            visual.extend(lines.into_iter().map(|line| (Some(idx), line)));
        }
    }
    let spans = build_spans(&visual);
    let view_rows = body.height as usize;
    let max_scroll = visual.len().saturating_sub(view_rows);
    let selected = app
        .network
        .route_selected
        .min(routes.len().saturating_sub(1));
    if !routes.is_empty() && app.network.route_last_selected != Some(selected) {
        app.network.route_scroll = selection_offset(
            &spans,
            selected,
            app.network.route_scroll,
            view_rows,
            max_scroll,
        );
        app.network.route_last_selected = Some(selected);
    }
    app.network.route_scroll = app.network.route_scroll.min(max_scroll);
    let offset = app.network.route_scroll;
    app.scroll_max.insert(ScrollArea::NetRoutes, max_scroll);
    app.hitmap.add_scroll(body, ScrollArea::NetRoutes);
    register_rows(app, body, &spans, offset, view_rows, HitAction::RouteRow);
    let lines: Vec<Line> = visual
        .into_iter()
        .skip(offset)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), body);
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    render_action_bar(
        frame,
        chunks[2],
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
    let block = frame_block(&format!("ARP / Neighbours ({})", arp.len()), app);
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
    let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
    if arp.is_empty() {
        visual.push((
            None,
            Line::from(Span::styled(
                if app.network.arp_rx.is_some() {
                    "Reading neighbour table"
                } else {
                    "No neighbour entries."
                },
                theme::muted(),
            )),
        ));
    } else {
        let selected = app.network.arp_selected.min(arp.len().saturating_sub(1));
        for (idx, entry) in arp.iter().enumerate() {
            let value = format!(
                "dev {}  lladdr {}  {}",
                if entry.dev.is_empty() {
                    "-"
                } else {
                    &entry.dev
                },
                if entry.lladdr.is_empty() {
                    "-"
                } else {
                    &entry.lladdr
                },
                entry.state
            );
            let lines = if idx == selected {
                value_lines_selected(&entry.ip, &value, width)
            } else {
                value_lines(&entry.ip, &value, width)
            };
            visual.extend(lines.into_iter().map(|line| (Some(idx), line)));
        }
    }
    let spans = build_spans(&visual);
    let view_rows = body.height as usize;
    let max_scroll = visual.len().saturating_sub(view_rows);
    let selected = app.network.arp_selected.min(arp.len().saturating_sub(1));
    if !arp.is_empty() && app.network.arp_last_selected != Some(selected) {
        app.network.arp_scroll = selection_offset(
            &spans,
            selected,
            app.network.arp_scroll,
            view_rows,
            max_scroll,
        );
        app.network.arp_last_selected = Some(selected);
    }
    app.network.arp_scroll = app.network.arp_scroll.min(max_scroll);
    let offset = app.network.arp_scroll;
    app.scroll_max.insert(ScrollArea::NetArp, max_scroll);
    app.hitmap.add_scroll(body, ScrollArea::NetArp);
    register_rows(app, body, &spans, offset, view_rows, HitAction::ArpRow);
    let lines: Vec<Line> = visual
        .into_iter()
        .skip(offset)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), body);
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    render_action_bar(
        frame,
        chunks[2],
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
