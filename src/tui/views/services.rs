// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::padded_inner;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn trunc(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if text.chars().count() <= max {
        text.to_string()
    } else if max == 1 {
        "…".into()
    } else {
        let mut out: String = text.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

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
                " Collecting service units from systemd…",
                theme::muted(),
            )))
            .style(theme::base()),
            inner,
        );
        return;
    }
    lines.push(Line::from(Span::styled(
        format!(
            "{:<30} {:<11} {:<9} {:<9}",
            "UNIT", "ACTIVE", "SUB", "ENABLED"
        ),
        theme::bold(),
    )));
    let view_rows = height.saturating_sub(1).max(1);
    let selected = app.services.selected.min(app.services.rows.len() - 1);
    let offset = selected
        .saturating_sub(view_rows.saturating_sub(1))
        .max(app.services.scroll.min(selected));
    let max_scroll = app.services.rows.len().saturating_sub(view_rows);
    app.scroll_max.insert(ScrollArea::Services, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::Services);
    let visible_rows = app
        .services
        .rows
        .len()
        .saturating_sub(offset)
        .min(view_rows);
    let enabled_w = 9usize;
    let unit_w = 30usize;
    for (idx, row) in app
        .services
        .rows
        .iter()
        .enumerate()
        .skip(offset)
        .take(view_rows)
    {
        let text = format!(
            "{:<unit_w$} {:<11} {:<9} {:<enabled_w$}",
            trunc(&row.unit, unit_w),
            trunc(&row.active, 11),
            trunc(&row.sub, 9),
            trunc(&row.enabled, enabled_w),
        );
        let style = if idx == selected {
            theme::selected()
        } else if row.is_active() {
            theme::ok()
        } else if row.enabled == "enabled" {
            theme::base()
        } else {
            theme::muted()
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    for rel in 0..visible_rows {
        app.hitmap.add(
            Rect::new(inner.x, inner.y + 1 + rel as u16, inner.width, 1),
            HitAction::ServiceRow(offset + rel),
        );
    }
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}
