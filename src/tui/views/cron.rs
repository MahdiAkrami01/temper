// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, draw_table, loading_line, padded_inner, render_action_bar, split_scrollbar,
    table_divider, table_header, table_row, table_widths, title_with_spinner, wrap_text,
};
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

fn timer_state_style(active: bool, failed: bool) -> Style {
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
        Constraint::Length(2),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let selected = app.tools.cron.selected.min(jobs.len().saturating_sub(1));
    let managed_columns: Vec<(&'static str, usize)> = vec![
        ("STATE", 9),
        ("JOB", 14),
        ("SCHEDULE", 14),
        ("USER", 8),
        ("COMMAND", 24),
    ];
    let discovered_columns: Vec<(&'static str, usize)> = vec![
        ("STATE", 9),
        ("SOURCE", 24),
        ("SCHEDULE", 16),
        ("COMMAND", 24),
    ];
    let build_visual = |width: usize| -> Vec<(Option<usize>, Line)> {
        let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
        let widths = table_widths(&managed_columns, width);
        let header_cols: Vec<(&str, usize)> = managed_columns
            .iter()
            .zip(widths.iter())
            .map(|((label, _), w)| (*label, *w))
            .collect();
        visual.push((None, table_header(&header_cols)));
        visual.push((None, table_divider(width)));
        if jobs.is_empty() {
            let line = if !app.tools.cron.loaded && loading {
                loading_line(app, "Loading cron jobs")
            } else {
                Line::from(Span::styled("No managed cron jobs.", theme::muted()))
            };
            visual.push((None, line));
        } else {
            for (idx, job) in jobs.iter().enumerate() {
                let cells = vec![
                    (
                        if job.enabled { "enabled" } else { "disabled" }.to_string(),
                        if job.enabled {
                            theme::ok()
                        } else {
                            theme::muted()
                        },
                    ),
                    (job.slug.clone(), theme::accent()),
                    (job.schedule.clone(), theme::base()),
                    (job.user.clone(), theme::muted()),
                    (job.command.clone(), theme::base()),
                ];
                visual.push((Some(idx), table_row(cells, &widths, width, idx == selected)));
            }
        }
        if !entries.is_empty() {
            visual.push((None, Line::from("")));
            visual.push((
                None,
                Line::from(Span::styled("Discovered schedules", theme::accent())),
            ));
            let widths = table_widths(&discovered_columns, width);
            let header_cols: Vec<(&str, usize)> = discovered_columns
                .iter()
                .zip(widths.iter())
                .map(|((label, _), w)| (*label, *w))
                .collect();
            visual.push((None, table_header(&header_cols)));
            visual.push((None, table_divider(width)));
            for entry in &entries {
                let cells = vec![
                    (
                        if entry.enabled { "enabled" } else { "disabled" }.to_string(),
                        if entry.enabled {
                            theme::ok()
                        } else {
                            theme::muted()
                        },
                    ),
                    (entry.source.clone(), theme::accent()),
                    (entry.schedule.clone(), theme::base()),
                    (entry.command.clone(), theme::base()),
                ];
                visual.push((None, table_row(cells, &widths, width, false)));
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
    let max_scroll = visual.len().saturating_sub(view_rows);
    if !jobs.is_empty() {
        // Managed rows start after the header + divider.
        let sel_pos = 2 + selected;
        let mut start = app.tools.cron.scroll.min(max_scroll);
        if sel_pos < start {
            start = sel_pos;
        } else if view_rows > 0 && sel_pos >= start + view_rows {
            start = sel_pos + 1 - view_rows;
        }
        app.tools.cron.scroll = start.min(max_scroll);
    } else {
        app.tools.cron.scroll = app.tools.cron.scroll.min(max_scroll);
    }
    let offset = app.tools.cron.scroll;
    app.scroll_max.insert(ScrollArea::CronList, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::CronList);
    for idx in 0..jobs.len() {
        let pos = 2 + idx;
        if pos >= offset && pos < offset + view_rows {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (pos - offset) as u16,
                    content_rect.width,
                    1,
                ),
                HitAction::CronRow(idx),
            );
        }
    }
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
    frame.render_widget(
        Paragraph::new(table_divider(content_rect.width as usize)).style(theme::base()),
        Rect::new(content_rect.x, chunks[2].y, content_rect.width, 1),
    );
    let detail: Vec<Line> = match jobs.get(selected) {
        Some(job) => vec![
            Line::from(vec![
                Span::styled("File: ", theme::muted()),
                Span::styled(job.path.clone(), theme::accent()),
                Span::styled(
                    format!(
                        "  Schedule: {} ({})",
                        crate::cronjobs::humanize(&job.schedule),
                        job.schedule
                    ),
                    theme::base(),
                ),
            ]),
            Line::from(vec![
                Span::styled("Command: ", theme::muted()),
                Span::styled(job.command.clone(), theme::base()),
            ]),
        ],
        None => vec![Line::from(Span::styled("File: (none)", theme::muted()))],
    };
    frame.render_widget(
        Paragraph::new(detail).style(theme::base()),
        Rect::new(content_rect.x, chunks[3].y, content_rect.width, 2),
    );
    render_action_bar(
        frame,
        chunks[4],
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
        Constraint::Length(2),
        Constraint::Length(1),
    ])
    .split(inner);
    let selected = app
        .tools
        .cron
        .timer_selected
        .min(rows.len().saturating_sub(1));
    let columns: Vec<(&'static str, usize)> = vec![
        ("STATE", 9),
        ("TIMER", 20),
        ("LEFT", 11),
        ("PASSED", 11),
        ("ACTIVATES", 24),
    ];
    let cells: Vec<Vec<(String, Style)>> = rows
        .iter()
        .map(|row| {
            let failed = row.last.eq_ignore_ascii_case("failed")
                || row.unit.to_ascii_lowercase().contains("failed")
                || row.activates.to_ascii_lowercase().contains("failed");
            let state = if failed {
                "failed"
            } else if row.active {
                "active"
            } else {
                "inactive"
            };
            vec![
                (state.to_string(), timer_state_style(row.active, failed)),
                (row.unit.clone(), theme::accent()),
                (row.left.clone(), theme::base()),
                (row.passed.clone(), theme::muted()),
                (row.activates.clone(), theme::base()),
            ]
        })
        .collect();
    if rows.is_empty() {
        let line = if !app.tools.cron.timers_loaded && app.tools.cron.timers_rx.is_some() {
            loading_line(app, "Querying systemd timers")
        } else {
            Line::from(Span::styled("No systemd timers found.", theme::muted()))
        };
        app.hitmap.add_scroll(chunks[0], ScrollArea::TimersList);
        app.scroll_max.insert(ScrollArea::TimersList, 0);
        frame.render_widget(Paragraph::new(line).style(theme::base()), chunks[0]);
    } else {
        let start = draw_table(
            frame,
            app,
            chunks[0],
            &columns,
            &cells,
            selected,
            app.tools.cron.timer_scroll,
            ScrollArea::TimersList,
            Some(&|idx| HitAction::TimerRow(idx)),
        );
        app.tools.cron.timer_scroll = start;
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    frame.render_widget(
        Paragraph::new(table_divider(chunks[1].width as usize)).style(theme::base()),
        Rect::new(chunks[2].x, chunks[2].y, chunks[2].width, 1),
    );
    let detail: Vec<Line> = match rows.get(selected) {
        Some(row) => vec![
            Line::from(vec![
                Span::styled("Next: ", theme::muted()),
                Span::styled(row.next.clone(), theme::base()),
                Span::styled("  Left: ", theme::muted()),
                Span::styled(row.left.clone(), theme::base()),
            ]),
            Line::from(vec![
                Span::styled("Last: ", theme::muted()),
                Span::styled(row.last.clone(), theme::base()),
                Span::styled("  Passed: ", theme::muted()),
                Span::styled(row.passed.clone(), theme::muted()),
                Span::styled("  Activates: ", theme::muted()),
                Span::styled(row.activates.clone(), theme::base()),
            ]),
        ],
        None => vec![Line::from(Span::styled("Next: (none)", theme::muted()))],
    };
    frame.render_widget(Paragraph::new(detail).style(theme::base()), chunks[3]);
    render_action_bar(
        frame,
        chunks[4],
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
