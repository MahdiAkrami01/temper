// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, Fail2banFocus};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, render_action_bar, value_lines, value_lines_selected};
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

fn empty_state(app: &App) -> &'static str {
    match &app.fail2ban.snapshot {
        None if app.fail2ban.rx.is_some() => "Checking fail2ban",
        None => "Press r to inspect fail2ban.",
        Some(s) if !s.installed => "fail2ban is not installed.",
        Some(s) if !s.active => "fail2ban is installed but the service is not running.",
        Some(_) => "No jails configured.",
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
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(format!(" Jails ({}) ", count), theme::bold()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    app.hitmap.add_scroll(inner, ScrollArea::Fail2banJails);
    let jails = app
        .fail2ban
        .snapshot
        .as_ref()
        .map(|s| s.jails.clone())
        .unwrap_or_default();
    if jails.is_empty() {
        app.scroll_max.insert(ScrollArea::Fail2banJails, 0);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(empty_state(app), theme::muted())))
                .style(theme::base()),
            inner,
        );
        return;
    }
    let width = inner.width as usize;
    let selected = app.fail2ban.selected.min(jails.len() - 1);
    let rendered: Vec<(usize, Vec<Line>)> = jails
        .iter()
        .enumerate()
        .map(|(idx, jail)| {
            let value = format!(
                "{} banned  {} failed",
                jail.currently_banned, jail.currently_failed
            );
            let lines = if idx == selected {
                value_lines_selected(&jail.name, &value, width)
            } else {
                value_lines(&jail.name, &value, width)
            };
            (idx, lines)
        })
        .collect();
    let heights: Vec<usize> = rendered.iter().map(|(_, l)| l.len()).collect();
    let total: usize = heights.iter().sum();
    let view = inner.height as usize;
    let sel_start: usize = heights.iter().take(selected).sum();
    let sel_h = heights.get(selected).copied().unwrap_or(1);
    let start = (sel_start + sel_h)
        .saturating_sub(view)
        .min(total.saturating_sub(view));
    app.scroll_max
        .insert(ScrollArea::Fail2banJails, total.saturating_sub(view));
    let mut entry_start = 0usize;
    for (idx, h) in heights.iter().enumerate() {
        let from = entry_start.max(start);
        let to = (entry_start + h).min(start + view);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    inner.x,
                    inner.y + (from - start) as u16,
                    inner.width,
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
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

fn render_details(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.fail2ban.focus == Fail2banFocus::BannedIps;
    let jail = app
        .fail2ban
        .snapshot
        .as_ref()
        .and_then(|s| s.jails.get(app.fail2ban.selected))
        .cloned();
    let title = match &jail {
        Some(j) => format!(" Jail: {} ", j.name),
        None => " Jail Details ".to_string(),
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(title, theme::bold()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let width = body.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    let mut ip_rows: Vec<(usize, usize)> = Vec::new();
    let mut selected_ip: Option<usize> = None;
    match &jail {
        None => {
            lines.push(Line::from(Span::styled(
                "Select a jail on the left to inspect it.",
                theme::muted(),
            )));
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
                    theme::base()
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
        for part in crate::tui::widgets::wrap_text(msg, width) {
            lines.push(Line::from(Span::styled(part, theme::ok())));
        }
    }
    let max_scroll = lines.len().saturating_sub(body.height as usize);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(body, ScrollArea::ToolsBody);
    if let Some(sel) = selected_ip {
        if app.fail2ban.last_ip_selected != Some(sel) {
            if let Some((_, row)) = ip_rows.iter().find(|(idx, _)| *idx == sel) {
                let height = body.height as usize;
                if *row < app.fail2ban.detail_scroll {
                    app.fail2ban.detail_scroll = *row;
                } else if *row + 1 > app.fail2ban.detail_scroll + height {
                    app.fail2ban.detail_scroll = (*row + 1).saturating_sub(height);
                }
            }
            app.fail2ban.last_ip_selected = Some(sel);
        }
    } else {
        app.fail2ban.last_ip_selected = None;
    }
    app.fail2ban.detail_scroll = app.fail2ban.detail_scroll.min(max_scroll);
    for (idx, row) in &ip_rows {
        if *row >= app.fail2ban.detail_scroll
            && *row < app.fail2ban.detail_scroll + body.height as usize
        {
            let rect = Rect::new(
                body.x,
                body.y + (row - app.fail2ban.detail_scroll) as u16,
                body.width,
                1,
            );
            app.hitmap.add(rect, HitAction::Fail2banIpRow(*idx));
            app.hitmap.add_scroll(rect, ScrollArea::Fail2banIps);
        }
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((app.fail2ban.detail_scroll.min(u16::MAX as usize) as u16, 0)),
        body,
    );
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

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let left_w = if area.width < 100 { 28 } else { 34 };
    let chunks = Layout::horizontal([Constraint::Length(left_w), Constraint::Min(0)])
        .spacing(1)
        .split(area);
    render_jails(frame, chunks[0], app);
    render_details(frame, chunks[1], app);
}
