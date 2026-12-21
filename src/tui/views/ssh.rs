// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, render_action_bar, split_scrollbar,
    title_with_spinner, value_lines, value_lines_selected, wrap_text,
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

fn status_style(app: &App) -> ratatui::style::Style {
    if app.content_focused() {
        theme::border_focus()
    } else {
        theme::border()
    }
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

fn render_config_tab(frame: &mut Frame, area: Rect, app: &mut App) {
    let loading = app.ssh_view.rx.is_some()
        || app.ssh_view.apply_rx.is_some()
        || app.ssh_view.test_rx.is_some();
    let title = title_with_spinner(
        app,
        &format!("SSH Config — {}", crate::sshcfg::DROPIN_PATH),
        loading,
    );
    let block = frame_block(&title, app).border_style(status_style(app));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let dirty = app.ssh_view.draft != app.ssh_view.loaded;
    let mut strip: Vec<Line> = Vec::new();
    if let Some(load) = app.ssh_view.load.as_ref() {
        let summary = format!(
            "sshd: {}  •  $SSH_CLIENT: {}  •  Rollback guard: {}  •  source: {}",
            if load.active { "active" } else { "inactive" },
            load.ssh_client.as_deref().unwrap_or("not an SSH session"),
            if load.guard_active { "armed" } else { "none" },
            if load.effective {
                "sshd -T"
            } else {
                "config files"
            }
        );
        for part in wrap_text(&summary, width) {
            strip.push(Line::from(Span::styled(part, theme::muted())));
        }
    } else if app.ssh_view.rx.is_some() {
        strip.push(loading_line(app, "Reading effective SSH configuration"));
    } else {
        strip.push(Line::from(Span::styled(
            "No SSH configuration loaded.",
            theme::muted(),
        )));
    }
    if dirty {
        strip.push(Line::from(Span::styled("● unsaved changes", theme::warn())));
    }
    let msg_lines: Vec<Line> = app
        .ssh_view
        .message
        .as_deref()
        .map(|m| {
            wrap_text(m, width)
                .into_iter()
                .take(3)
                .map(|part| Line::from(Span::styled(part, theme::ok())))
                .collect()
        })
        .unwrap_or_default();
    let strip_h = strip.len() as u16;
    let msg_h = msg_lines.len() as u16;
    let chunks = Layout::vertical([
        Constraint::Length(strip_h),
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
    ])
    .split(inner);
    if strip_h > 0 {
        frame.render_widget(Paragraph::new(strip).style(theme::base()), chunks[0]);
    }
    let fields_area = chunks[1];
    let visible = crate::sshcfg::visible_field_count(app.ssh_view.penalty_supported());
    if fields_area.width > 0 && fields_area.height > 0 {
        let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
        if app.ssh_view.load.is_none() {
            let line = if app.ssh_view.rx.is_some() {
                loading_line(app, "Waiting for sshd configuration")
            } else {
                Line::from(Span::styled(
                    "No sshd configuration available.",
                    theme::muted(),
                ))
            };
            visual.push((None, line));
        } else {
            for idx in 0..visible {
                let label = crate::sshcfg::FIELDS[idx].label;
                let raw = app.ssh_view.draft.get(idx);
                let value = if raw.trim().is_empty() {
                    "(unset)".to_string()
                } else {
                    raw
                };
                let lines = if idx == app.ssh_view.selected {
                    value_lines_selected(label, &value, width)
                } else {
                    value_lines(label, &value, width)
                };
                visual.extend(lines.into_iter().map(|line| (Some(idx), line)));
            }
        }
        let spans = build_spans(&visual);
        let view_rows = fields_area.height as usize;
        let total = visual.len();
        let (content_rect, track) = split_scrollbar(fields_area, total, view_rows);
        let max_scroll = total.saturating_sub(view_rows);
        if visible > 0 && app.ssh_view.last_selected != Some(app.ssh_view.selected) {
            app.ssh_view.scroll = selection_offset(
                &spans,
                app.ssh_view.selected,
                app.ssh_view.scroll,
                view_rows,
                max_scroll,
            );
            app.ssh_view.last_selected = Some(app.ssh_view.selected);
        }
        app.ssh_view.scroll = app.ssh_view.scroll.min(max_scroll);
        let offset = app.ssh_view.scroll;
        app.scroll_max.insert(ScrollArea::SshConfig, max_scroll);
        app.hitmap.add_scroll(content_rect, ScrollArea::SshConfig);
        for (idx, entry_start, h) in &spans {
            let from = (*entry_start).max(offset);
            let to = (*entry_start + *h).min(offset + view_rows);
            if from < to {
                app.hitmap.add(
                    Rect::new(
                        content_rect.x,
                        content_rect.y + (from - offset) as u16,
                        content_rect.width,
                        (to - from) as u16,
                    ),
                    HitAction::SshFieldRow(*idx),
                );
            }
        }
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
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[2]);
    }
    render_action_bar(
        frame,
        chunks[3],
        app,
        &[
            ("[a] Apply Safely", "a"),
            ("[t] Test sshd -t", "t"),
            ("[r] Refresh", "r"),
        ],
    );
}

fn render_logins_tab(frame: &mut Frame, area: Rect, app: &mut App) {
    let count = app
        .network
        .snapshot
        .as_ref()
        .map(|s| s.logins.len())
        .unwrap_or(0);
    let title = title_with_spinner(
        app,
        &format!("SSH Logins ({})", count),
        app.network.rx.is_some() || app.network.net_action_rx.is_some(),
    );
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let Some(snap) = app.network.snapshot.clone() else {
        let line = if app.network.rx.is_some() {
            loading_line(app, "Collecting SSH logins")
        } else {
            Line::from(Span::styled("No SSH login data available.", theme::muted()))
        };
        app.hitmap.add_scroll(body, ScrollArea::SshLogins);
        frame.render_widget(Paragraph::new(line).style(theme::base()), body);
        render_action_bar(frame, chunks[1], app, &[("[r] Refresh", "r")]);
        return;
    };
    let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
    let mut summary = String::new();
    for (label, value) in &snap.ssh_summary {
        if !summary.is_empty() {
            summary.push_str("  •  ");
        }
        summary.push_str(&format!("{}: {}", label, value));
    }
    if !summary.is_empty() {
        for part in wrap_text(&summary, width) {
            visual.push((None, Line::from(Span::styled(part, theme::bold()))));
        }
    }
    visual.push((
        None,
        Line::from(Span::styled(
            "RES  TIME  USER  SOURCE IP  METHOD",
            theme::bold(),
        )),
    ));
    if snap.logins.is_empty() {
        visual.push((
            None,
            Line::from(Span::styled("No SSH login events found.", theme::muted())),
        ));
    } else {
        let selected = app
            .ssh_view
            .login_selected
            .min(snap.logins.len().saturating_sub(1));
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
            for part in wrap_text(&text, width.saturating_sub(2).max(1)) {
                visual.push((Some(idx), Line::from(Span::styled(part, style))));
            }
        }
    }
    let spans = build_spans(&visual);
    let view_rows = body.height as usize;
    let total = visual.len();
    let (content_rect, track) = split_scrollbar(body, total, view_rows);
    let max_scroll = total.saturating_sub(view_rows);
    let selected = app
        .ssh_view
        .login_selected
        .min(snap.logins.len().saturating_sub(1));
    if !snap.logins.is_empty() && app.ssh_view.login_last_selected != Some(selected) {
        app.ssh_view.login_scroll = selection_offset(
            &spans,
            selected,
            app.ssh_view.login_scroll,
            view_rows,
            max_scroll,
        );
        app.ssh_view.login_last_selected = Some(selected);
    }
    app.ssh_view.login_scroll = app.ssh_view.login_scroll.min(max_scroll);
    let offset = app.ssh_view.login_scroll;
    app.scroll_max.insert(ScrollArea::SshLogins, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::SshLogins);
    for (idx, entry_start, h) in &spans {
        let from = (*entry_start).max(offset);
        let to = (*entry_start + *h).min(offset + view_rows);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (from - offset) as u16,
                    content_rect.width,
                    (to - from) as u16,
                ),
                HitAction::SshLoginRow(*idx),
            );
        }
    }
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
    render_action_bar(frame, chunks[1], app, &[("[r] Refresh", "r")]);
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.ssh_sub {
        0 => render_config_tab(frame, area, app),
        _ => render_logins_tab(frame, area, app),
    }
}
