// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, render_action_bar, value_lines};
use crate::vpn::Handshake;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn handshake_style(handshake: Handshake) -> Style {
    match handshake {
        Handshake::Online => theme::ok(),
        Handshake::Stale => theme::warn(),
        Handshake::Never => theme::muted(),
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(" VPN / WireGuard ", theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let width = body.width as usize;
    let Some(snap) = app.vpn.snapshot.clone() else {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Reading WireGuard, tunnel interfaces and VPN services…",
                theme::muted(),
            )))
            .style(theme::base()),
            body,
        );
        render_action_bar(
            frame,
            chunks[1],
            app,
            &[
                ("[a] Add peer", "a"),
                ("[x] Remove", "x"),
                ("[g] Gen key", "g"),
                ("[s] Up/Down", "s"),
                ("[r] Refresh", "r"),
            ],
        );
        return;
    };
    let selected_peer = app.vpn.selected_peer;
    let mut lines: Vec<Line> = Vec::new();
    let mut peer_blocks: Vec<(usize, usize, usize)> = Vec::new();
    lines.push(Line::from(Span::styled("WireGuard", theme::accent())));
    if snap.wg.is_empty() {
        lines.push(Line::from(Span::styled(
            "  no WireGuard interfaces",
            theme::muted(),
        )));
    }
    let mut flat_idx = 0usize;
    for iface in &snap.wg {
        lines.extend(value_lines(
            &format!("Interface {}", iface.name),
            &format!("listen port {}", iface.listen_port),
            width,
        ));
        for peer in &iface.peers {
            let start = lines.len();
            let is_selected = flat_idx == selected_peer;
            lines.push(Line::from(vec![
                Span::styled(
                    if is_selected { "› peer " } else { "  peer " },
                    if is_selected {
                        theme::selected()
                    } else {
                        theme::muted()
                    },
                ),
                Span::styled(
                    peer.public_key.clone(),
                    if is_selected {
                        theme::selected()
                    } else {
                        theme::bold()
                    },
                ),
            ]));
            for (label, value) in [
                ("Endpoint", peer.endpoint.clone()),
                ("Allowed IPs", peer.allowed_ips.clone()),
                (
                    "Transfer",
                    format!(
                        "rx {}  tx {}  keepalive {}",
                        crate::netinfo::format_bytes(peer.rx_bytes),
                        crate::netinfo::format_bytes(peer.tx_bytes),
                        if peer.persistent_keepalive == "off"
                            || peer.persistent_keepalive.is_empty()
                        {
                            "off".to_string()
                        } else {
                            peer.persistent_keepalive.clone()
                        }
                    ),
                ),
            ] {
                lines.extend(value_lines(&format!("  {}", label), &value, width));
            }
            lines.push(Line::from(vec![
                Span::styled("  Handshake", theme::muted()),
                Span::styled(
                    format!("  {}  ({})", peer.handshake.label(), peer.age),
                    handshake_style(peer.handshake).add_modifier(Modifier::BOLD),
                ),
            ]));
            let height = lines.len() - start;
            peer_blocks.push((flat_idx, start, height));
            flat_idx += 1;
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Tunnel interfaces",
        theme::accent(),
    )));
    if snap.tunnels.is_empty() {
        lines.push(Line::from(Span::styled("  none detected", theme::muted())));
    }
    for tun in &snap.tunnels {
        let mut addr = tun.ipv4.clone();
        addr.extend(tun.ipv6.clone());
        for (label, value) in [
            ("State", tun.operstate.clone()),
            ("MTU", tun.mtu.to_string()),
            (
                "Addresses",
                if addr.is_empty() {
                    "(none)".to_string()
                } else {
                    addr.join(", ")
                },
            ),
            (
                "Traffic",
                format!(
                    "rx {}  tx {}",
                    crate::netinfo::format_bytes(tun.rx_bytes),
                    crate::netinfo::format_bytes(tun.tx_bytes)
                ),
            ),
        ] {
            lines.extend(value_lines(
                &format!("{} ({})", label, tun.name),
                &value,
                width,
            ));
        }
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("VPN services", theme::accent())));
    if snap.services.is_empty() {
        lines.push(Line::from(Span::styled(
            "  none active or installed",
            theme::muted(),
        )));
    }
    for service in &snap.services {
        lines.extend(value_lines(&service.unit, &service.active, width));
    }
    if let Some(msg) = &app.vpn.message {
        lines.push(Line::from(""));
        for part in crate::tui::widgets::wrap_text(msg, width) {
            lines.push(Line::from(Span::styled(part, theme::ok())));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!("Collected at {}", snap.collected),
        theme::dim(),
    )));

    let max_scroll = lines.len().saturating_sub(body.height as usize);
    let view_h = body.height as usize;
    if app.vpn.last_selected != Some(selected_peer) {
        if let Some((_, start, height)) =
            peer_blocks.iter().find(|(idx, _, _)| *idx == selected_peer)
        {
            let mut s = app.vpn.scroll;
            if *start < s {
                s = *start;
            } else if *start + *height > s + view_h {
                s = (*start + *height).saturating_sub(view_h);
            }
            app.vpn.scroll = s.min(max_scroll);
        }
        app.vpn.last_selected = Some(selected_peer);
    }
    app.scroll_max.insert(ScrollArea::Vpn, max_scroll);
    app.hitmap.add_scroll(body, ScrollArea::Vpn);
    app.vpn.scroll = app.vpn.scroll.min(max_scroll);
    let scroll = app.vpn.scroll;
    for &(idx, start, height) in &peer_blocks {
        let from = start.max(scroll);
        let to = (start + height).min(scroll + view_h);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    body.x,
                    body.y + (from - scroll) as u16,
                    body.width,
                    (to - from) as u16,
                ),
                HitAction::VpnPeerRow(idx),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((scroll.min(u16::MAX as usize) as u16, 0)),
        body,
    );
    render_action_bar(
        frame,
        chunks[1],
        app,
        &[
            ("[a] Add peer", "a"),
            ("[x] Remove", "x"),
            ("[g] Gen key", "g"),
            ("[s] Up/Down", "s"),
            ("[r] Refresh", "r"),
        ],
    );
}
