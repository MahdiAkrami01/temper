// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::padded_inner;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(
            format!(" Services ({}) ", app.services.rows.len()),
            theme::accent(),
        ));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    let height = inner.height as usize;
    let mut lines: Vec<Line> = Vec::new();
    if app.services.rows.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Collecting service units from systemd…",
                theme::muted(),
            )))
            .style(theme::base()),
            inner,
        );
        return;
    }
    let width = inner.width as usize;
    let active_w = 11usize;
    let sub_w = 9usize;
    let enabled_w = 9usize;
    let unit_w = width
        .saturating_sub(active_w + sub_w + enabled_w + 3)
        .max(8);
    lines.push(Line::from(Span::styled(
        format!(
            "{:<unit_w$} {:<active_w$} {:<sub_w$} {:<enabled_w$}",
            "UNIT", "ACTIVE", "SUB", "ENABLED"
        ),
        theme::bold(),
    )));
    let bar_h = u16::from(height >= 3);
    let list_area = Rect::new(
        inner.x,
        inner.y,
        inner.width,
        inner.height.saturating_sub(bar_h),
    );
    let view_rows = (list_area.height as usize).saturating_sub(1).max(1);
    let selected = app.services.selected.min(app.services.rows.len() - 1);
    let rendered: Vec<(usize, Vec<Line>)> = app
        .services
        .rows
        .iter()
        .enumerate()
        .map(|(idx, row)| {
            let style = if idx == selected {
                theme::selected()
            } else if row.is_active() {
                theme::ok()
            } else if row.enabled == "enabled" {
                theme::base()
            } else {
                theme::muted()
            };
            let lines = crate::tui::widgets::wrap_text(&row.unit, unit_w)
                .into_iter()
                .enumerate()
                .map(|(i, part)| {
                    let text = if i == 0 {
                        format!(
                            "{:<unit_w$} {:<active_w$} {:<sub_w$} {:<enabled_w$}",
                            part, row.active, row.sub, row.enabled
                        )
                    } else {
                        format!("  {}", part)
                    };
                    Line::from(Span::styled(text, style))
                })
                .collect();
            (idx, lines)
        })
        .collect();
    let heights: Vec<usize> = rendered.iter().map(|(_, ls)| ls.len()).collect();
    let total: usize = heights.iter().sum();
    let max_scroll = total.saturating_sub(view_rows);
    let sel_start: usize = heights.iter().take(selected).sum();
    let sel_h = heights.get(selected).copied().unwrap_or(1);
    let start = (sel_start + sel_h)
        .saturating_sub(view_rows)
        .min(max_scroll);
    app.services.scroll = start;
    app.scroll_max.insert(ScrollArea::Services, max_scroll);
    app.hitmap.add_scroll(list_area, ScrollArea::Services);
    // Hit rects span every visual line of an entry.
    let mut entry_start = 0usize;
    for (idx, h) in heights.iter().enumerate() {
        let entry_end = entry_start + h;
        let from = entry_start.max(start);
        let to = entry_end.min(start + view_rows);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    inner.x,
                    inner.y + 1 + (from - start) as u16,
                    inner.width,
                    (to - from) as u16,
                ),
                HitAction::ServiceRow(idx),
            );
        }
        entry_start = entry_end;
    }
    let flat: Vec<Line> = rendered
        .into_iter()
        .flat_map(|(_, ls)| ls)
        .skip(start)
        .take(view_rows)
        .collect();
    lines.extend(flat);
    frame.render_widget(Paragraph::new(lines).style(theme::base()), list_area);
    if bar_h > 0 {
        let y = inner.y + inner.height - 1;
        let items = [
            ("[n] + New Service", "n"),
            ("[s] Start/Stop", "s"),
            ("[e] Enable/Disable", "e"),
            ("[R] Restart", "R"),
            ("[r] Refresh", "r"),
        ];
        let mut spans = Vec::new();
        let mut col = 0u16;
        for (label, key) in items {
            let piece = format!("{} ", label);
            let w = crate::tui::widgets::display_width(&piece) as u16;
            if col + w > inner.width {
                break;
            }
            app.hitmap.add(
                Rect::new(inner.x + col, y, w, 1),
                HitAction::FooterKey(key.to_string()),
            );
            spans.push(Span::styled(piece, theme::accent()));
            col += w;
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(theme::base()),
            Rect::new(inner.x, y, inner.width, 1),
        );
    }
}
