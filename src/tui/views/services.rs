// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, pad_to_width, padded_inner, render_action_bar,
    render_sortable_header, split_scrollbar, title_with_spinner, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

type RenderedServiceRows = Vec<(usize, Vec<Line<'static>>)>;
type ServiceColumns = Vec<(&'static str, usize)>;

fn selection_offset(heights: &[usize], selected: usize, scroll: usize, view_rows: usize) -> usize {
    let total: usize = heights.iter().sum();
    let max_scroll = total.saturating_sub(view_rows);
    let sel_start: usize = heights.iter().take(selected).sum();
    let sel_h = heights.get(selected).copied().unwrap_or(1);
    let mut s = scroll.min(max_scroll);
    if sel_start < s {
        s = sel_start;
    } else if sel_start + sel_h > s + view_rows {
        s = (sel_start + sel_h).saturating_sub(view_rows);
    }
    s.min(max_scroll)
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = app.visible_services();
    let loading = app.services.rx.is_some() || app.services.action_rx.is_some();
    let title = title_with_spinner(
        app,
        &format!(
            "Services ({}) — state: {}",
            rows.len(),
            app.services.state_filter.label()
        ),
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
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let width = body.width as usize;
    let mut top: Vec<Line> = Vec::new();
    if app.services.filter_editing || !app.services.filter.value().is_empty() {
        let label = if app.services.filter_editing {
            "Filter (editing): "
        } else {
            "Filter: "
        };
        top.push(Line::from(vec![
            Span::styled(label, theme::accent()),
            Span::styled(app.services.filter.value().to_string(), theme::bold()),
        ]));
    }
    if let Some(msg) = &app.services.message {
        for part in wrap_text(msg, width).into_iter().take(2) {
            top.push(Line::from(Span::styled(part, theme::ok())));
        }
    }
    if rows.is_empty() {
        let line = if app.services.rows.is_empty() && app.services.rx.is_some() {
            loading_line(app, "Collecting service units from systemd")
        } else {
            let text = if app.services.rows.is_empty() {
                "No service units loaded."
            } else {
                "No matching services."
            };
            Line::from(Span::styled(text, theme::muted()))
        };
        top.push(line);
        frame.render_widget(Paragraph::new(top).style(theme::base()), body);
        render_action_bar(
            frame,
            chunks[1],
            app,
            &[
                ("[/] Filter", "/"),
                ("[f] State", "f"),
                ("[s] Start/Stop", "s"),
                ("[e] Enable/Disable", "e"),
                ("[R] Restart", "R"),
                ("[m] Mask", "m"),
                ("[o] Override", "o"),
                ("[l] Logs", "l"),
                ("[v] Unit", "v"),
                ("[n] New", "n"),
                ("[r] Refresh", "r"),
            ],
        );
        return;
    }
    let active_w = 11usize;
    let sub_w = 9usize;
    let enabled_w = 9usize;
    let selected = app.services.selected.min(rows.len() - 1);
    let build = |list_width: usize| -> (RenderedServiceRows, ServiceColumns) {
        let unit_w = list_width
            .saturating_sub(active_w + sub_w + enabled_w + 6)
            .max(8);
        let columns: Vec<(&'static str, usize)> = vec![
            ("UNIT", unit_w),
            ("ACTIVE", active_w),
            ("SUB", sub_w),
            ("ENABLED", enabled_w),
        ];
        let rendered: Vec<(usize, Vec<Line>)> = rows
            .iter()
            .enumerate()
            .map(|(idx, row)| {
                let style = if idx == selected {
                    theme::selected()
                } else if row.active == "failed" || row.sub == "failed" {
                    theme::err()
                } else if row.is_masked() {
                    theme::warn()
                } else if row.is_active() {
                    theme::health_state()
                } else if row.enabled == "enabled" {
                    theme::base()
                } else {
                    theme::state_badge(&row.active, true)
                };
                let lines = wrap_text(&row.unit, unit_w)
                    .into_iter()
                    .enumerate()
                    .map(|(i, part)| {
                        let text = if i == 0 {
                            format!(
                                "{:<unit_w$}  {:<active_w$}  {:<sub_w$}  {:<enabled_w$}",
                                part, row.active, row.sub, row.enabled
                            )
                        } else {
                            format!("  {}", part)
                        };
                        let text = if idx == selected {
                            pad_to_width(&text, list_width)
                        } else {
                            text
                        };
                        Line::from(Span::styled(text, style))
                    })
                    .collect();
                (idx, lines)
            })
            .collect();
        (rendered, columns)
    };
    let top_h = (top.len() as u16).min(body.height);
    let split = Layout::vertical([
        Constraint::Length(top_h),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .split(body);
    let header_area = split[1];
    let list_area = split[2];
    let view_rows = list_area.height as usize;
    let (mut rendered, mut columns) = build(list_area.width as usize);
    let initial_total: usize = rendered.iter().map(|(_, ls)| ls.len()).sum();
    let (mut content_rect, mut track) = split_scrollbar(list_area, initial_total, view_rows);
    if track.is_some() && content_rect.width > 0 {
        (rendered, columns) = build(content_rect.width as usize);
        let rebuilt_total: usize = rendered.iter().map(|(_, ls)| ls.len()).sum();
        (content_rect, track) = split_scrollbar(list_area, rebuilt_total, view_rows);
    }
    let heights: Vec<usize> = rendered.iter().map(|(_, ls)| ls.len()).collect();
    let header_rect = Rect::new(
        header_area.x,
        header_area.y,
        content_rect.width,
        header_area.height,
    );
    render_sortable_header(
        frame,
        header_rect,
        app,
        &columns,
        app.services.sort_col,
        app.services.sort_dir,
    );
    if app.services.last_selected != Some(selected) && view_rows > 0 {
        app.services.scroll = selection_offset(&heights, selected, app.services.scroll, view_rows);
        app.services.last_selected = Some(selected);
    }
    let total: usize = heights.iter().sum();
    let max_scroll = total.saturating_sub(view_rows);
    app.services.scroll = app.services.scroll.min(max_scroll);
    app.scroll_max.insert(ScrollArea::Services, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::Services);
    let start = app.services.scroll;
    let mut entry_start = 0usize;
    for (idx, h) in heights.iter().enumerate() {
        let entry_end = entry_start + h;
        let from = entry_start.max(start);
        let to = entry_end.min(start + view_rows);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (from - start) as u16,
                    content_rect.width,
                    (to - from) as u16,
                ),
                HitAction::ServiceRow(idx),
            );
        }
        entry_start = entry_end;
    }
    if top_h > 0 {
        let shown: Vec<Line> = top.into_iter().take(top_h as usize).collect();
        frame.render_widget(Paragraph::new(shown).style(theme::base()), split[0]);
    }
    if view_rows > 0 && content_rect.width > 0 {
        let lines: Vec<Line> = rendered
            .into_iter()
            .flat_map(|(_, ls)| ls)
            .skip(start)
            .take(view_rows)
            .collect();
        frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    }
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view_rows);
    }
    render_action_bar(
        frame,
        chunks[1],
        app,
        &[
            ("[/] Filter", "/"),
            ("[f] State", "f"),
            ("[s] Start/Stop", "s"),
            ("[e] Enable/Disable", "e"),
            ("[R] Restart", "R"),
            ("[m] Mask", "m"),
            ("[o] Override", "o"),
            ("[l] Logs", "l"),
            ("[v] Unit", "v"),
            ("[n] New", "n"),
            ("[r] Refresh", "r"),
        ],
    );
}
