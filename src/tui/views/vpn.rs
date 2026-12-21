// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, render_action_bar, split_scrollbar,
    styled_value_lines, title_with_spinner, wrap_text,
};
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

fn endpoint_span(endpoint: &str) -> Span<'static> {
    if endpoint.is_empty() {
        return Span::styled("(none)".to_string(), theme::muted());
    }
    let style = if endpoint.contains('[') && endpoint.contains("]:") {
        theme::ipv6()
    } else if endpoint.matches(':').count() == 1 {
        theme::ipv4()
    } else if endpoint.contains(':') {
        theme::ipv6()
    } else {
        theme::base()
    };
    Span::styled(endpoint.to_string(), style)
}

fn allowed_span(allowed: &str) -> Span<'static> {
    if allowed.is_empty() {
        Span::styled("(none)".to_string(), theme::muted())
    } else {
        Span::styled(allowed.to_string(), theme::cidr())
    }
}

fn tunnel_state_style(state: &str) -> Style {
    match state.trim().to_ascii_lowercase().as_str() {
        "up" => theme::ok(),
        "down" | "lowerlayerdown" | "notpresent" => theme::muted(),
        "unknown" | "dormant" => theme::warn(),
        _ => theme::state_badge(state, false),
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let loading = app.vpn.rx.is_some() || app.vpn.action_rx.is_some() || app.vpn.gen_rx.is_some();
    let title = title_with_spinner(app, "VPN / WireGuard", loading);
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
    let Some(snap) = app.vpn.snapshot.clone() else {
        app.scroll_max.insert(ScrollArea::Vpn, 0);
        app.hitmap.add_scroll(body, ScrollArea::Vpn);
        let line = if loading {
            loading_line(app, "Reading WireGuard, tunnel interfaces and VPN services")
        } else {
            Line::from(Span::styled(
                "No VPN snapshot available. Press r to refresh.",
                theme::muted(),
            ))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), body);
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
    let build = |width: usize| -> (Vec<Line<'static>>, Vec<(usize, usize, usize)>) {
        let mut lines: Vec<Line> = Vec::new();
        let mut peer_blocks: Vec<(usize, usize, usize)> = Vec::new();
        lines.push(Line::from(Span::styled("WireGuard", theme::accent())));
        if !snap.wg_installed {
            for part in crate::tui::widgets::wrap_text(
                "WireGuard tools (`wg`) are not installed. Press [I] to install `wireguard-tools`.",
                width.max(1),
            ) {
                lines.push(Line::from(Span::styled(part, theme::warn())));
            }
        }
        if snap.wg.is_empty() {
            lines.push(Line::from(Span::styled(
                "  no WireGuard interfaces",
                theme::muted(),
            )));
        }
        let mut flat_idx = 0usize;
        for iface in &snap.wg {
            lines.extend(styled_value_lines(
                &format!("Interface {}", iface.name),
                vec![Span::styled(
                    format!("listen port {}", iface.listen_port),
                    theme::muted(),
                )],
                width,
                false,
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
                lines.extend(styled_value_lines(
                    "  Endpoint",
                    vec![endpoint_span(&peer.endpoint)],
                    width,
                    false,
                ));
                lines.extend(styled_value_lines(
                    "  Allowed IPs",
                    vec![allowed_span(&peer.allowed_ips)],
                    width,
                    false,
                ));
                let keepalive =
                    if peer.persistent_keepalive == "off" || peer.persistent_keepalive.is_empty() {
                        "off".to_string()
                    } else {
                        peer.persistent_keepalive.clone()
                    };
                lines.extend(styled_value_lines(
                    "  Transfer",
                    vec![Span::styled(
                        format!(
                            "rx {}  tx {}  keepalive {}",
                            crate::netinfo::format_bytes(peer.rx_bytes),
                            crate::netinfo::format_bytes(peer.tx_bytes),
                            keepalive
                        ),
                        theme::base(),
                    )],
                    width,
                    false,
                ));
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
            lines.extend(styled_value_lines(
                &format!("State ({})", tun.name),
                vec![Span::styled(
                    tun.operstate.clone(),
                    tunnel_state_style(&tun.operstate),
                )],
                width,
                false,
            ));
            lines.extend(styled_value_lines(
                &format!("MTU ({})", tun.name),
                vec![Span::styled(tun.mtu.to_string(), theme::base())],
                width,
                false,
            ));
            let mut addr_spans: Vec<Span<'static>> = Vec::new();
            for (idx, ip) in tun.ipv4.iter().chain(tun.ipv6.iter()).enumerate() {
                if idx > 0 {
                    addr_spans.push(Span::styled(", ".to_string(), theme::muted()));
                }
                let style = if tun.ipv4.contains(ip) {
                    theme::ipv4()
                } else {
                    theme::ipv6()
                };
                addr_spans.push(Span::styled(ip.clone(), style));
            }
            if addr_spans.is_empty() {
                addr_spans.push(Span::styled("(none)".to_string(), theme::muted()));
            }
            lines.extend(styled_value_lines(
                &format!("Addresses ({})", tun.name),
                addr_spans,
                width,
                false,
            ));
            lines.extend(styled_value_lines(
                &format!("Traffic ({})", tun.name),
                vec![Span::styled(
                    format!(
                        "rx {}  tx {}",
                        crate::netinfo::format_bytes(tun.rx_bytes),
                        crate::netinfo::format_bytes(tun.tx_bytes)
                    ),
                    theme::base(),
                )],
                width,
                false,
            ));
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
            let style = if service.active.eq_ignore_ascii_case("active") {
                theme::ok()
            } else if service.active.eq_ignore_ascii_case("failed") {
                theme::err()
            } else {
                theme::muted()
            };
            lines.extend(styled_value_lines(
                &service.unit,
                vec![Span::styled(service.active.clone(), style)],
                width,
                false,
            ));
        }
        if let Some(msg) = &app.vpn.message {
            lines.push(Line::from(""));
            for part in wrap_text(msg, width) {
                lines.push(Line::from(Span::styled(part, theme::ok())));
            }
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("Collected at {}", snap.collected),
            theme::dim(),
        )));
        (lines, peer_blocks)
    };
    let (mut lines, mut peer_blocks) = build(body.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(body, lines.len(), view_h);
    if track.is_some() && content_rect.width > 0 {
        (lines, peer_blocks) = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, lines.len(), view_h);
    }
    let max_scroll = lines.len().saturating_sub(view_h);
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
    app.hitmap.add_scroll(content_rect, ScrollArea::Vpn);
    app.vpn.scroll = app.vpn.scroll.min(max_scroll);
    let scroll = app.vpn.scroll;
    for &(idx, start, height) in &peer_blocks {
        let from = start.max(scroll);
        let to = (start + height).min(scroll + view_h);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (from - scroll) as u16,
                    content_rect.width,
                    (to - from) as u16,
                ),
                HitAction::VpnPeerRow(idx),
            );
        }
    }
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(scroll).take(view_h).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, scroll, total, view_h);
    }
    if snap.wg_installed {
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
    } else {
        render_action_bar(
            frame,
            chunks[1],
            app,
            &[("[I] Install WireGuard", "I"), ("[r] Refresh", "r")],
        );
    }
}
