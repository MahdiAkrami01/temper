// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, Fail2banFocus};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, render_action_bar, split_scrollbar,
    styled_value_lines, title_with_spinner, value_lines, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn pane_border(app: &App, focused: bool) -> Style {
    if focused && app.content_focused() {
        theme::border_focus()
    } else {
        theme::border()
    }
}

fn render_jails(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.fail2ban.focus == Fail2banFocus::Jails;
    let count = app
        .fail2ban
        .snapshot
        .as_ref()
        .map(|s| s.jails.len())
        .unwrap_or(0);
    let loading = app.fail2ban.rx.is_some() || app.fail2ban.action_rx.is_some();
    let title = title_with_spinner(app, &format!("Jails ({})", count), loading);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), theme::bold()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let jails = app
        .fail2ban
        .snapshot
        .as_ref()
        .map(|s| s.jails.clone())
        .unwrap_or_default();
    if jails.is_empty() {
        app.scroll_max.insert(ScrollArea::Fail2banJails, 0);
        app.hitmap.add_scroll(inner, ScrollArea::Fail2banJails);
        let line = if app.fail2ban.snapshot.is_none() && app.fail2ban.rx.is_some() {
            loading_line(app, "Checking fail2ban")
        } else {
            match &app.fail2ban.snapshot {
                None => Line::from(Span::styled("Press r to inspect fail2ban.", theme::muted())),
                // The details pane explains the missing dependency once.
                Some(s) if !s.installed => {
                    Line::from(Span::styled("No jails to show.", theme::muted()))
                }
                Some(_) => Line::from(Span::styled("No jails configured.", theme::muted())),
            }
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), inner);
        return;
    }
    let view = inner.height as usize;
    let selected = app.fail2ban.selected.min(jails.len() - 1);
    let build_rows = |width: usize| -> Vec<(usize, Vec<Line>)> {
        jails
            .iter()
            .enumerate()
            .map(|(idx, jail)| {
                let spans = vec![
                    Span::styled(
                        jail.currently_banned.to_string(),
                        theme::state_badge(
                            if jail.currently_banned > 0 {
                                "warn"
                            } else {
                                "ok"
                            },
                            false,
                        ),
                    ),
                    Span::styled(" banned  ".to_string(), theme::muted()),
                    Span::styled(jail.currently_failed.to_string(), theme::base()),
                    Span::styled(" failed".to_string(), theme::muted()),
                ];
                let lines = styled_value_lines(&jail.name, spans, width, idx == selected);
                (idx, lines)
            })
            .collect()
    };
    let mut rendered = build_rows(inner.width as usize);
    let mut total: usize = rendered.iter().map(|(_, l)| l.len()).sum();
    let (mut content_rect, mut track) = split_scrollbar(inner, total, view);
    if track.is_some() && content_rect.width > 0 {
        rendered = build_rows(content_rect.width as usize);
        total = rendered.iter().map(|(_, l)| l.len()).sum();
        (content_rect, track) = split_scrollbar(inner, total, view);
    }
    let heights: Vec<usize> = rendered.iter().map(|(_, l)| l.len()).collect();
    let sel_start: usize = heights.iter().take(selected).sum();
    let sel_h = heights.get(selected).copied().unwrap_or(1);
    let start = (sel_start + sel_h)
        .saturating_sub(view)
        .min(total.saturating_sub(view));
    app.scroll_max
        .insert(ScrollArea::Fail2banJails, total.saturating_sub(view));
    app.hitmap
        .add_scroll(content_rect, ScrollArea::Fail2banJails);
    let mut entry_start = 0usize;
    for (idx, h) in heights.iter().enumerate() {
        let from = entry_start.max(start);
        let to = (entry_start + h).min(start + view);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (from - start) as u16,
                    content_rect.width,
                    (to - from) as u16,
                ),
                HitAction::Fail2banJailRow(idx),
            );
        }
        entry_start += h;
    }
    let lines: Vec<Line> = rendered
        .into_iter()
        .flat_map(|(_, l)| l)
        .skip(start)
        .take(view)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view);
    }
}

fn render_details(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.fail2ban.focus == Fail2banFocus::BannedIps;
    let jail = app
        .fail2ban
        .snapshot
        .as_ref()
        .and_then(|s| s.jails.get(app.fail2ban.selected))
        .cloned();
    let loading = app.fail2ban.rx.is_some() || app.fail2ban.action_rx.is_some();
    let title = match &jail {
        Some(j) => format!("Jail: {}", j.name),
        None => "Jail Details".to_string(),
    };
    let title = title_with_spinner(app, &title, loading);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), theme::bold()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let view = body.height as usize;
    let build_lines = |width: usize| -> (Vec<Line<'static>>, Vec<(usize, usize)>, Option<usize>) {
        let mut lines: Vec<Line> = Vec::new();
        let mut ip_rows: Vec<(usize, usize)> = Vec::new();
        let mut selected_ip: Option<usize> = None;
        if let Some(snap) = &app.fail2ban.snapshot {
            let (status, style) = if !snap.installed {
                ("not installed", theme::muted())
            } else if snap.active {
                ("active", theme::ok())
            } else {
                ("inactive", theme::warn())
            };
            lines.push(Line::from(vec![
                Span::styled("fail2ban: ", theme::muted()),
                Span::styled(status.to_string(), style),
            ]));
            if !snap.installed {
                lines.push(Line::from(Span::styled(
                    "fail2ban monitors SSH/service logs and bans brute-force IPs. On RHEL/AlmaLinux, EPEL is enabled automatically if needed. Press [I] to install it.",
                    theme::muted(),
                )));
            } else if !snap.active {
                lines.push(Line::from(Span::styled(
                    "fail2ban is installed but inactive. Press [s] to start and enable it.",
                    theme::warn(),
                )));
            }
        }
        match &jail {
            None => {
                let line = if app.fail2ban.rx.is_some() {
                    loading_line(app, "Checking fail2ban")
                } else {
                    Line::from(Span::styled(
                        "Select a jail on the left to inspect it.",
                        theme::muted(),
                    ))
                };
                lines.push(line);
            }
            Some(jail) => {
                for (label, value) in [
                    ("Currently failed", jail.currently_failed.to_string()),
                    ("Total failed", jail.total_failed.to_string()),
                    ("Currently banned", jail.currently_banned.to_string()),
                    ("Total banned", jail.total_banned.to_string()),
                ] {
                    lines.extend(value_lines(label, &value, width));
                }
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled(
                    format!("Banned IPs ({})", jail.banned_ips.len()),
                    theme::accent(),
                )));
                if jail.banned_ips.is_empty() {
                    lines.push(Line::from(Span::styled("No banned IPs.", theme::muted())));
                }
                let selected = app
                    .fail2ban
                    .ip_selected
                    .min(jail.banned_ips.len().saturating_sub(1));
                selected_ip = Some(selected);
                for (idx, ip) in jail.banned_ips.iter().enumerate() {
                    let marker = if idx == selected { "›" } else { " " };
                    let style = if idx == selected {
                        theme::selected()
                    } else {
                        theme::err()
                    };
                    ip_rows.push((idx, lines.len()));
                    lines.push(Line::from(Span::styled(
                        format!("{} {}", marker, ip),
                        style,
                    )));
                }
            }
        }
        if let Some(msg) = &app.fail2ban.message {
            lines.push(Line::from(""));
            let style = theme::message_style(msg);
            for part in wrap_text(msg, width) {
                lines.push(Line::from(Span::styled(part, style)));
            }
        }
        (lines, ip_rows, selected_ip)
    };
    let (mut lines, mut ip_rows, mut selected_ip) = build_lines(body.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(body, lines.len(), view);
    if track.is_some() && content_rect.width > 0 {
        (lines, ip_rows, selected_ip) = build_lines(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, lines.len(), view);
    }
    let max_scroll = lines.len().saturating_sub(view);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
    if let Some(sel) = selected_ip {
        if app.fail2ban.last_ip_selected != Some(sel) {
            if let Some((_, row)) = ip_rows.iter().find(|(idx, _)| *idx == sel) {
                if *row < app.fail2ban.detail_scroll {
                    app.fail2ban.detail_scroll = *row;
                } else if *row + 1 > app.fail2ban.detail_scroll + view {
                    app.fail2ban.detail_scroll = (*row + 1).saturating_sub(view);
                }
            }
            app.fail2ban.last_ip_selected = Some(sel);
        }
    } else {
        app.fail2ban.last_ip_selected = None;
    }
    app.fail2ban.detail_scroll = app.fail2ban.detail_scroll.min(max_scroll);
    for (idx, row) in &ip_rows {
        if *row >= app.fail2ban.detail_scroll && *row < app.fail2ban.detail_scroll + view {
            let rect = Rect::new(
                content_rect.x,
                content_rect.y + (row - app.fail2ban.detail_scroll) as u16,
                content_rect.width,
                1,
            );
            app.hitmap.add(rect, HitAction::Fail2banIpRow(*idx));
            app.hitmap.add_scroll(rect, ScrollArea::Fail2banIps);
        }
    }
    let start = app.fail2ban.detail_scroll;
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(start).take(view).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view);
    }
    let (installed, active) = app
        .fail2ban
        .snapshot
        .as_ref()
        .map(|s| (s.installed, s.active))
        .unwrap_or((true, true));
    if !installed {
        render_action_bar(
            frame,
            chunks[1],
            app,
            &[("[I] Install fail2ban", "I"), ("[r] Refresh", "r")],
        );
    } else if !active {
        render_action_bar(
            frame,
            chunks[1],
            app,
            &[("[s] Start & Enable", "s"), ("[r] Refresh", "r")],
        );
    } else {
        render_action_bar(
            frame,
            chunks[1],
            app,
            &[
                ("[b] Ban IP", "b"),
                ("[u] Unban", "u"),
                ("[r] Refresh", "r"),
            ],
        );
    }
}

fn render_config(frame: &mut Frame, area: Rect, app: &mut App) {
    let loading = app.fail2ban.action_rx.is_some();
    let title = title_with_spinner(
        app,
        &format!("Fail2ban Config — {}", crate::fail2ban::TEMPER_JAIL),
        loading,
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let msg_h = u16::from(app.fail2ban.message.is_some());
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let width = body.width as usize;
    let rows = app.fail2ban.config.rows();
    let selected = app
        .fail2ban
        .config_selected
        .min(rows.len().saturating_sub(1));
    let build = |width: usize| -> (Vec<Line<'static>>, Vec<(usize, usize)>) {
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut row_positions: Vec<(usize, usize)> = Vec::new();
        lines.push(Line::from(Span::styled(
            "Managed [DEFAULT] keys (same as Setup > fail2ban):",
            theme::muted(),
        )));
        lines.push(Line::from(""));
        for (idx, (label, value)) in rows.iter().enumerate() {
            row_positions.push((idx, lines.len()));
            let display = if value.trim().is_empty() {
                "(unset)".to_string()
            } else {
                value.clone()
            };
            let style = match idx {
                0 | 1 => theme::accent(),
                5 if display != "(unset)" => theme::ipv4(),
                _ if display == "(unset)" => theme::muted(),
                _ => theme::base(),
            };
            let lines_for_row = if idx == selected {
                crate::tui::widgets::value_lines_selected(label, &display, width)
            } else {
                let mut row = crate::tui::widgets::value_lines(label, &display, width);
                if let Some(line) = row.first_mut() {
                    if let Some(last) = line.spans.last_mut() {
                        last.style = style;
                    }
                }
                row
            };
            lines.extend(lines_for_row);
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "The [sshd] jail and any unmanaged keys are preserved on apply.",
            theme::dim(),
        )));
        (lines, row_positions)
    };
    let view_h = body.height as usize;
    let (mut lines, mut row_positions) = build(width);
    let (mut content_rect, mut track) = split_scrollbar(body, lines.len(), view_h);
    if track.is_some() && content_rect.width > 0 {
        (lines, row_positions) = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, lines.len(), view_h);
    }
    let max_scroll = lines.len().saturating_sub(view_h);
    app.scroll_max.insert(ScrollArea::Fail2banJails, max_scroll);
    app.hitmap
        .add_scroll(content_rect, ScrollArea::Fail2banJails);
    let total = lines.len();
    let offset = app.fail2ban.detail_scroll.min(max_scroll);
    app.fail2ban.detail_scroll = offset;
    for (idx, row) in row_positions.drain(..) {
        if row >= offset && row < offset + view_h {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (row - offset) as u16,
                    content_rect.width,
                    1,
                ),
                HitAction::Fail2banConfigRow(idx),
            );
        }
    }
    let visible: Vec<Line> = lines.into_iter().skip(offset).take(view_h).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, offset, total, view_h);
    }
    if msg_h > 0 {
        let msg = app.fail2ban.message.clone().unwrap_or_default();
        let style = theme::message_style(&msg);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(msg, style))).style(theme::base()),
            chunks[1],
        );
    }
    render_action_bar(
        frame,
        chunks[2],
        app,
        &[
            ("[Enter] Edit", "Enter"),
            ("[a] Apply & Reload", "a"),
            ("[g] Ignore SSH IP", "g"),
            ("[r] Reload", "r"),
        ],
    );
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    if app.fail2ban_sub == 0 {
        let left_w = if area.width < 100 { 28 } else { 34 };
        let chunks = Layout::horizontal([Constraint::Length(left_w), Constraint::Min(0)])
            .spacing(1)
            .split(area);
        render_jails(frame, chunks[0], app);
        render_details(frame, chunks[1], app);
    } else {
        render_config(frame, area, app);
    }
}
