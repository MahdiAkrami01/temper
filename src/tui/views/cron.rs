// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, render_action_bar, split_scrollbar,
    styled_value_lines, title_with_spinner, wrap_styled_spans, wrap_text,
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

fn message_row(app: &App, width: usize) -> (Vec<Line<'static>>, u16) {
    let lines: Vec<Line<'static>> = app
        .tools
        .cron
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

fn timer_state_style(active: bool, failed: bool) -> ratatui::style::Style {
    if failed {
        theme::err()
    } else if active {
        theme::ok()
    } else {
        theme::muted()
    }
}

fn render_cron_tab(frame: &mut Frame, area: Rect, app: &mut App) {
    let jobs = app.tools.cron.managed.clone();
    let entries = app.tools.cron.entries.clone();
    let loading = app.tools.cron.rx.is_some()
        || app.tools.cron.managed_rx.is_some()
        || app.tools.cron.action_rx.is_some();
    let title = title_with_spinner(
        app,
        &format!(
            "Cron Jobs — {} managed, {} discovered",
            jobs.len(),
            entries.len()
        ),
        loading,
    );
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let (msg_lines, msg_h) = message_row(app, inner.width.saturating_sub(2).max(1) as usize);
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let selected = app.tools.cron.selected.min(jobs.len().saturating_sub(1));
    let build_visual = |width: usize| -> Vec<(Option<usize>, Line)> {
        let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
        visual.push((
            None,
            Line::from(Span::styled("Managed jobs", theme::accent())),
        ));
        if jobs.is_empty() {
            let line = if !app.tools.cron.loaded && loading {
                loading_line(app, "Loading cron jobs")
            } else {
                Line::from(Span::styled("No managed cron jobs.", theme::muted()))
            };
            visual.push((None, line));
        } else {
            for (idx, job) in jobs.iter().enumerate() {
                let status = if job.enabled { "enabled" } else { "disabled" };
                let status_style = if job.enabled {
                    theme::ok()
                } else {
                    theme::muted()
                };
                let summary = crate::cronjobs::humanize(&job.schedule);
                let spans = vec![
                    Span::styled(summary, theme::base()),
                    Span::styled("  ", theme::base()),
                    Span::styled(format!("[{}]", status), status_style),
                    Span::styled(
                        format!("  {}  {}: ", job.schedule, job.user),
                        theme::muted(),
                    ),
                    Span::styled(job.command.clone(), theme::base()),
                ];
                let lines = styled_value_lines(&job.slug, spans, width, idx == selected);
                visual.extend(lines.into_iter().map(|line| (Some(idx), line)));
            }
        }
        if !entries.is_empty() {
            visual.push((None, Line::from("")));
            visual.push((
                None,
                Line::from(Span::styled("Discovered schedules", theme::accent())),
            ));
            for entry in &entries {
                let status = if entry.enabled { "enabled" } else { "disabled" };
                let status_style = if entry.enabled {
                    theme::ok()
                } else {
                    theme::muted()
                };
                let spans = vec![
                    Span::styled(entry.source.clone(), theme::accent()),
                    Span::styled("  ", theme::base()),
                    Span::styled(entry.schedule.clone(), theme::base()),
                    Span::styled("  ", theme::base()),
                    Span::styled(entry.command.clone(), theme::base()),
                    Span::styled("  ", theme::base()),
                    Span::styled(format!("[{}]", status), status_style),
                ];
                for part in wrap_styled_spans(spans, width) {
                    visual.push((None, Line::from(part)));
                }
            }
        }
        visual
    };
    let view_rows = body.height as usize;
    let mut visual = build_visual(body.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(body, visual.len(), view_rows);
    if track.is_some() && content_rect.width > 0 {
        visual = build_visual(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, visual.len(), view_rows);
    }
    let spans = build_spans(&visual);
    let max_scroll = visual.len().saturating_sub(view_rows);
    if !jobs.is_empty() && app.tools.cron.cron_last_selected != Some(selected) {
        app.tools.cron.scroll = selection_offset(
            &spans,
            selected,
            app.tools.cron.scroll,
            view_rows,
            max_scroll,
        );
        app.tools.cron.cron_last_selected = Some(selected);
    }
    app.tools.cron.scroll = app.tools.cron.scroll.min(max_scroll);
    let offset = app.tools.cron.scroll;
    app.scroll_max.insert(ScrollArea::CronList, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::CronList);
    register_rows(
        app,
        content_rect,
        &spans,
        offset,
        view_rows,
        HitAction::CronRow,
    );
    let total = visual.len();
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
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    render_action_bar(
        frame,
        chunks[2],
        app,
        &[
            ("[a] New", "a"),
            ("[e] Edit", "e"),
            ("[t] Toggle", "t"),
            ("[R] Run Now", "R"),
            ("[x] Delete", "x"),
            ("[r] Refresh", "r"),
        ],
    );
}

fn render_timers_tab(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = app.tools.cron.timers.clone();
    let loading = app.tools.cron.timers_rx.is_some() || app.tools.cron.action_rx.is_some();
    let title = title_with_spinner(app, &format!("Systemd Timers ({})", rows.len()), loading);
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let (msg_lines, msg_h) = message_row(app, inner.width.saturating_sub(2).max(1) as usize);
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let selected = app
        .tools
        .cron
        .timer_selected
        .min(rows.len().saturating_sub(1));
    let build_visual = |width: usize| -> Vec<(Option<usize>, Line)> {
        let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
        if rows.is_empty() {
            let line = if !app.tools.cron.timers_loaded && app.tools.cron.timers_rx.is_some() {
                loading_line(app, "Querying systemd timers")
            } else {
                Line::from(Span::styled("No systemd timers found.", theme::muted()))
            };
            visual.push((None, line));
        } else {
            for (idx, row) in rows.iter().enumerate() {
                let state = match (row.active, row.enabled) {
                    (true, true) => "active, enabled",
                    (true, false) => "active, disabled",
                    (false, true) => "inactive, enabled",
                    (false, false) => "inactive, disabled",
                };
                let failed = row.last.eq_ignore_ascii_case("failed")
                    || row.unit.to_ascii_lowercase().contains("failed")
                    || row.activates.to_ascii_lowercase().contains("failed");
                let style = timer_state_style(row.active, failed);
                let spans = vec![
                    Span::styled(state.to_string(), style),
                    Span::styled(
                        format!(
                            "  next {}  left {}  last {}  passed {}  -> {}",
                            row.next, row.left, row.last, row.passed, row.activates
                        ),
                        theme::muted(),
                    ),
                ];
                let lines = styled_value_lines(&row.unit, spans, width, idx == selected);
                visual.extend(lines.into_iter().map(|line| (Some(idx), line)));
            }
        }
        visual
    };
    let view_rows = body.height as usize;
    let mut visual = build_visual(body.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(body, visual.len(), view_rows);
    if track.is_some() && content_rect.width > 0 {
        visual = build_visual(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, visual.len(), view_rows);
    }
    let spans = build_spans(&visual);
    let max_scroll = visual.len().saturating_sub(view_rows);
    if !rows.is_empty() && app.tools.cron.timer_last_selected != Some(selected) {
        app.tools.cron.timer_scroll = selection_offset(
            &spans,
            selected,
            app.tools.cron.timer_scroll,
            view_rows,
            max_scroll,
        );
        app.tools.cron.timer_last_selected = Some(selected);
    }
    app.tools.cron.timer_scroll = app.tools.cron.timer_scroll.min(max_scroll);
    let offset = app.tools.cron.timer_scroll;
    app.scroll_max.insert(ScrollArea::TimersList, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::TimersList);
    register_rows(
        app,
        content_rect,
        &spans,
        offset,
        view_rows,
        HitAction::TimerRow,
    );
    let total = visual.len();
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
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    render_action_bar(
        frame,
        chunks[2],
        app,
        &[
            ("[s] Start/Stop", "s"),
            ("[e] Enable/Disable", "e"),
            ("[R] Trigger", "R"),
            ("[r] Refresh", "r"),
        ],
    );
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.cron_sub {
        0 => render_cron_tab(frame, area, app),
        _ => render_timers_tab(frame, area, app),
    }
}
