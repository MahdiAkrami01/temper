// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, draw_table, loading_line, padded_inner, render_action_bar, split_scrollbar,
    table_divider, table_header, table_row, table_widths, title_with_spinner, wrap_text,
};
use crate::vpn::{Handshake, WgPeerConfig};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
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

fn handshake_style(handshake: Handshake) -> Style {
    match handshake {
        Handshake::Online => theme::ok(),
        Handshake::Stale => theme::warn(),
        Handshake::Never => theme::muted(),
    }
}

fn ip_style(value: &str) -> Style {
    if value.is_empty() {
        return theme::muted();
    }
    let host = if let Some(rest) = value.strip_prefix('[') {
        rest.split(']').next().unwrap_or(rest)
    } else {
        match value.rsplit_once(':') {
            Some((host, port)) if port.chars().all(|c| c.is_ascii_digit()) => host,
            _ => value,
        }
    };
    if host.parse::<std::net::Ipv6Addr>().is_ok() || value.matches(':').count() > 1 {
        theme::ipv6()
    } else if host.parse::<std::net::Ipv4Addr>().is_ok() || value.contains('.') {
        theme::ipv4()
    } else {
        theme::base()
    }
}

fn short_key(key: &str) -> String {
    if key.chars().count() <= 16 {
        return key.to_string();
    }
    let head: String = key.chars().take(10).collect();
    format!("{}…", head)
}

fn message_lines(app: &App, width: usize) -> (Vec<Line<'static>>, u16) {
    let lines: Vec<Line<'static>> = app
        .vpn
        .message
        .as_deref()
        .map(|msg| {
            wrap_text(msg, width)
                .into_iter()
                .take(3)
                .map(|part| Line::from(Span::styled(part, theme::ok())))
                .collect()
        })
        .unwrap_or_default();
    let h = lines.len() as u16;
    (lines, h)
}

fn render_interfaces(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = app.vpn_interface_rows();
    let loading = app.vpn.rx.is_some() || app.vpn.action_rx.is_some() || app.vpn.gen_rx.is_some();
    let wg_missing = app
        .vpn
        .snapshot
        .as_ref()
        .map(|s| !s.wg_installed)
        .unwrap_or(false);
    let title = title_with_spinner(
        app,
        &format!("VPN / WireGuard — Interfaces ({})", rows.len()),
        loading,
    );
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let (msg_lines, msg_h) = message_lines(app, inner.width as usize);
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let selected = app.vpn.iface_selected.min(rows.len().saturating_sub(1));
    let columns: Vec<(&'static str, usize)> = vec![
        ("INTERFACE", 16),
        ("STATE", 7),
        ("ADDRESS", 24),
        ("PORT", 6),
        ("PEERS", 6),
        ("BOOT", 8),
        ("TRANSFER", 16),
    ];
    let cells: Vec<Vec<(String, Style)>> = rows
        .iter()
        .map(|(name, up, address, port, peers, boot, rx, tx)| {
            vec![
                (name.clone(), theme::accent()),
                (
                    if *up { "up" } else { "down" }.to_string(),
                    if *up { theme::ok() } else { theme::muted() },
                ),
                (address.clone(), theme::ipv6()),
                (port.clone(), theme::base()),
                (peers.to_string(), theme::base()),
                (
                    if *boot { "enabled" } else { "manual" }.to_string(),
                    if *boot { theme::ok() } else { theme::muted() },
                ),
                (
                    format!(
                        "↓{} ↑{}",
                        crate::netinfo::format_bytes(*rx),
                        crate::netinfo::format_bytes(*tx)
                    ),
                    theme::muted(),
                ),
            ]
        })
        .collect();
    if rows.is_empty() {
        app.hitmap.add_scroll(body, ScrollArea::Vpn);
        app.scroll_max.insert(ScrollArea::Vpn, 0);
        let line = if wg_missing {
            Line::from(Span::styled(
                "WireGuard tools (`wg`) are not installed. Press [I] to install `wireguard-tools`.",
                theme::warn(),
            ))
        } else if loading {
            loading_line(app, "Reading WireGuard interfaces and configuration")
        } else {
            Line::from(Span::styled(
                "No WireGuard interfaces configured.",
                theme::muted(),
            ))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), body);
    } else {
        let start = draw_table(
            frame,
            app,
            body,
            &columns,
            &cells,
            selected,
            app.vpn.iface_scroll,
            ScrollArea::Vpn,
            None,
        );
        app.vpn.iface_scroll = start;
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    frame.render_widget(
        Paragraph::new(table_divider(body.width as usize)).style(theme::base()),
        Rect::new(chunks[2].x, chunks[2].y, chunks[2].width, 1),
    );
    let cfg = app
        .vpn
        .snapshot
        .as_ref()
        .and_then(|s| s.configs.get(selected));
    let (line1, line2) = match cfg {
        Some(cfg) => (
            format!(
                "PublicKey: {}   MTU: {}   DNS: {}",
                if cfg.public_key.is_empty() {
                    "(derived on demand)"
                } else {
                    cfg.public_key.as_str()
                },
                if cfg.mtu.is_empty() { "-" } else { &cfg.mtu },
                if cfg.dns.is_empty() { "-" } else { &cfg.dns }
            ),
            format!(
                "PostUp: {}   PostDown: {}",
                if cfg.post_up.is_empty() {
                    "-"
                } else {
                    cfg.post_up.as_str()
                },
                if cfg.post_down.is_empty() {
                    "-"
                } else {
                    cfg.post_down.as_str()
                }
            ),
        ),
        None => (
            "PublicKey: (none)   MTU: -   DNS: -".to_string(),
            "PostUp: -   PostDown: -".to_string(),
        ),
    };
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(line1, theme::muted())),
            Line::from(Span::styled(line2, theme::muted())),
        ])
        .style(theme::base()),
        Rect::new(chunks[3].x, chunks[3].y, chunks[3].width, 2),
    );
    if wg_missing {
        render_action_bar(
            frame,
            chunks[4],
            app,
            &[("[I] Install WireGuard", "I"), ("[r] Refresh", "r")],
        );
    } else {
        render_action_bar(
            frame,
            chunks[4],
            app,
            &[("[v] View", "v"), ("[r] Refresh", "r")],
        );
    }
}

fn render_peers(frame: &mut Frame, area: Rect, app: &mut App) {
    let snapshot = app.vpn.snapshot.clone();
    let mut rows: Vec<(String, WgPeerConfig, Option<crate::vpn::WgPeer>)> = Vec::new();
    if let Some(snap) = &snapshot {
        for cfg in &snap.configs {
            for peer in &cfg.peers {
                let live = snap
                    .wg
                    .iter()
                    .flat_map(|iface| iface.peers.iter())
                    .find(|p| p.public_key == peer.public_key)
                    .cloned();
                rows.push((cfg.name.clone(), peer.clone(), live));
            }
        }
        for iface in &snap.wg {
            for peer in &iface.peers {
                if rows
                    .iter()
                    .any(|(_, cfg, _)| cfg.public_key == peer.public_key)
                {
                    continue;
                }
                rows.push((
                    iface.name.clone(),
                    WgPeerConfig {
                        public_key: peer.public_key.clone(),
                        allowed_ips: peer.allowed_ips.clone(),
                        endpoint: peer.endpoint.clone(),
                        persistent_keepalive: peer.persistent_keepalive.clone(),
                        ..Default::default()
                    },
                    Some(peer.clone()),
                ));
            }
        }
    }
    let loading = app.vpn.rx.is_some() || app.vpn.action_rx.is_some() || app.vpn.gen_rx.is_some();
    let wg_missing = snapshot.as_ref().map(|s| !s.wg_installed).unwrap_or(false);
    let title = title_with_spinner(
        app,
        &format!("VPN / WireGuard — Peers ({})", rows.len()),
        loading,
    );
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let (msg_lines, msg_h) = message_lines(app, inner.width as usize);
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
        Constraint::Length(2),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let selected = app.vpn.selected_peer.min(rows.len().saturating_sub(1));
    let columns: Vec<(&'static str, usize)> = vec![
        ("IFACE", 10),
        ("NAME / KEY", 28),
        ("HANDSHAKE", 10),
        ("ENDPOINT", 24),
        ("ALLOWED IPS", 20),
        ("TRANSFER", 12),
    ];
    let cells: Vec<Vec<(String, Style)>> = rows
        .iter()
        .map(|(iface, cfg, live)| {
            let key = if cfg.name.is_empty() {
                short_key(&cfg.public_key)
            } else {
                format!("{} / {}", cfg.name, short_key(&cfg.public_key))
            };
            let handshake = live
                .as_ref()
                .map(|p| p.handshake)
                .unwrap_or(Handshake::Never);
            let endpoint = live
                .as_ref()
                .map(|p| p.endpoint.clone())
                .filter(|e| !e.is_empty())
                .unwrap_or_else(|| cfg.endpoint.clone());
            let transfer = live
                .as_ref()
                .map(|p| {
                    format!(
                        "↓{} ↑{}",
                        crate::netinfo::format_bytes(p.rx_bytes),
                        crate::netinfo::format_bytes(p.tx_bytes)
                    )
                })
                .unwrap_or_default();
            vec![
                (iface.clone(), theme::accent()),
                (key, theme::base()),
                (
                    if live.is_some() {
                        handshake.label().to_string()
                    } else {
                        "-".to_string()
                    },
                    handshake_style(handshake),
                ),
                (
                    if endpoint.is_empty() {
                        "-".to_string()
                    } else {
                        endpoint.clone()
                    },
                    ip_style(&endpoint),
                ),
                (
                    if cfg.allowed_ips.is_empty() {
                        "-".to_string()
                    } else {
                        cfg.allowed_ips.clone()
                    },
                    theme::cidr(),
                ),
                (transfer, theme::muted()),
            ]
        })
        .collect();
    if rows.is_empty() {
        app.hitmap.add_scroll(body, ScrollArea::Vpn);
        app.scroll_max.insert(ScrollArea::Vpn, 0);
        let line = if loading {
            loading_line(app, "Reading WireGuard peers")
        } else if wg_missing {
            Line::from(Span::styled(
                "WireGuard tools (`wg`) are not installed. Press [I] to install `wireguard-tools`.",
                theme::warn(),
            ))
        } else {
            Line::from(Span::styled("No WireGuard peers found.", theme::muted()))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), body);
    } else {
        let start = draw_table(
            frame,
            app,
            body,
            &columns,
            &cells,
            selected,
            app.vpn.scroll,
            ScrollArea::Vpn,
            Some(&|idx| HitAction::VpnPeerRow(idx)),
        );
        app.vpn.scroll = start;
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    frame.render_widget(
        Paragraph::new(table_divider(body.width as usize)).style(theme::base()),
        Rect::new(chunks[2].x, chunks[2].y, chunks[2].width, 1),
    );
    let detail: Vec<Line> = match rows.get(selected) {
        Some((_, cfg, live)) => vec![
            Line::from(vec![
                Span::styled("PublicKey: ", theme::muted()),
                Span::styled(cfg.public_key.clone(), theme::base()),
            ]),
            Line::from(vec![
                Span::styled("PSK: ", theme::muted()),
                Span::styled(
                    if cfg.preshared_key.is_empty() {
                        "none"
                    } else {
                        "set"
                    }
                    .to_string(),
                    if cfg.preshared_key.is_empty() {
                        theme::muted()
                    } else {
                        theme::ok()
                    },
                ),
                Span::styled("  Keepalive: ", theme::muted()),
                Span::styled(
                    if cfg.persistent_keepalive.is_empty() {
                        "-".to_string()
                    } else {
                        cfg.persistent_keepalive.clone()
                    },
                    theme::base(),
                ),
                Span::styled("  AllowedIPs: ", theme::muted()),
                Span::styled(cfg.allowed_ips.clone(), theme::cidr()),
                Span::styled(
                    format!(
                        "  Endpoint: {}",
                        live.as_ref()
                            .map(|p| p.endpoint.clone())
                            .filter(|e| !e.is_empty())
                            .unwrap_or_else(|| cfg.endpoint.clone())
                    ),
                    theme::muted(),
                ),
            ]),
        ],
        None => vec![Line::from(Span::styled(
            "PublicKey: (none)",
            theme::muted(),
        ))],
    };
    frame.render_widget(
        Paragraph::new(detail).style(theme::base()),
        Rect::new(chunks[3].x, chunks[3].y, chunks[3].width, 2),
    );
    if wg_missing {
        render_action_bar(
            frame,
            chunks[4],
            app,
            &[("[I] Install WireGuard", "I"), ("[r] Refresh", "r")],
        );
    } else {
        render_action_bar(
            frame,
            chunks[4],
            app,
            &[
                ("[a] Add peer", "a"),
                ("[x] Remove", "x"),
                ("[g] Gen key", "g"),
                ("[r] Refresh", "r"),
            ],
        );
    }
}

fn render_tunnels(frame: &mut Frame, area: Rect, app: &mut App) {
    let Some(snap) = app.vpn.snapshot.clone() else {
        let block = frame_block("VPN / WireGuard — Tunnels", app);
        let inner = padded_inner(&block, area);
        frame.render_widget(block, area);
        let line = if app.vpn.rx.is_some() {
            loading_line(app, "Reading tunnel interfaces")
        } else {
            Line::from(Span::styled("No VPN snapshot available.", theme::muted()))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), inner);
        return;
    };
    let title = title_with_spinner(
        app,
        &format!(
            "VPN / WireGuard — Tunnels ({} tunnels, {} services)",
            snap.tunnels.len(),
            snap.services.len()
        ),
        app.vpn.rx.is_some(),
    );
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let view_rows = body.height as usize;
    let build = |width: usize| -> Vec<Line<'static>> {
        let mut lines: Vec<Line> = Vec::new();
        lines.push(Line::from(Span::styled(
            "Tunnel interfaces",
            theme::accent(),
        )));
        let tun_cols: Vec<(&'static str, usize)> = vec![
            ("IFACE", 16),
            ("STATE", 10),
            ("MTU", 7),
            ("ADDRESSES", 24),
            ("RX / TX", 20),
        ];
        let tun_widths = table_widths(&tun_cols, width);
        let header: Vec<(&str, usize)> = tun_cols
            .iter()
            .zip(tun_widths.iter())
            .map(|((label, _), w)| (*label, *w))
            .collect();
        lines.push(table_header(&header));
        lines.push(table_divider(width));
        if snap.tunnels.is_empty() {
            lines.push(Line::from(Span::styled("  none detected", theme::muted())));
        }
        for tun in &snap.tunnels {
            let state_style = match tun.operstate.trim().to_ascii_lowercase().as_str() {
                "up" => theme::ok(),
                "down" | "lowerlayerdown" | "notpresent" => theme::muted(),
                _ => theme::warn(),
            };
            let addresses = tun
                .ipv4
                .iter()
                .chain(tun.ipv6.iter())
                .cloned()
                .collect::<Vec<_>>()
                .join(", ");
            let cells = vec![
                (tun.name.clone(), theme::iface()),
                (tun.operstate.clone(), state_style),
                (tun.mtu.to_string(), theme::base()),
                (
                    if addresses.is_empty() {
                        "-".to_string()
                    } else {
                        addresses
                    },
                    theme::ipv4(),
                ),
                (
                    format!(
                        "↓{} ↑{}",
                        crate::netinfo::format_bytes(tun.rx_bytes),
                        crate::netinfo::format_bytes(tun.tx_bytes)
                    ),
                    theme::muted(),
                ),
            ];
            lines.push(table_row(cells, &tun_widths, width, false));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled("VPN services", theme::accent())));
        let svc_cols: Vec<(&'static str, usize)> = vec![("UNIT", 36), ("STATE", 12)];
        let svc_widths = table_widths(&svc_cols, width);
        let header: Vec<(&str, usize)> = svc_cols
            .iter()
            .zip(svc_widths.iter())
            .map(|((label, _), w)| (*label, *w))
            .collect();
        lines.push(table_header(&header));
        lines.push(table_divider(width));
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
            let cells = vec![
                (service.unit.clone(), theme::accent()),
                (service.active.clone(), style),
            ];
            lines.push(table_row(cells, &svc_widths, width, false));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            format!("Collected at {}", snap.collected),
            theme::dim(),
        )));
        lines
    };
    let mut lines = build(body.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(body, lines.len(), view_rows);
    if track.is_some() && content_rect.width > 0 {
        lines = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, lines.len(), view_rows);
    }
    let total = lines.len();
    let max_scroll = total.saturating_sub(view_rows);
    app.scroll_max.insert(ScrollArea::Vpn, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::Vpn);
    app.vpn.scroll = app.vpn.scroll.min(max_scroll);
    let offset = app.vpn.scroll;
    let visible: Vec<Line> = lines.into_iter().skip(offset).take(view_rows).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, offset, total, view_rows);
    }
    render_action_bar(frame, chunks[1], app, &[("[r] Refresh", "r")]);
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.vpn_sub {
        0 => render_interfaces(frame, area, app),
        1 => render_peers(frame, area, app),
        _ => render_tunnels(frame, area, app),
    }
}
