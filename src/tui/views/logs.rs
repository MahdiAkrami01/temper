// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::padded_inner;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let source = app
        .logs
        .sources
        .get(app.logs.source_idx)
        .map(|s| s.label())
        .unwrap_or_else(|| "none".to_string());
    let title = format!(
        " Logs — {}  •  severity: {}  •  {} line(s) ",
        source,
        app.logs.severity.label(),
        app.logs.lines.len()
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(title, theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let height = inner.height as usize;

    if app.logs.lines.is_empty() {
        let msg = if app.logs.rx.is_some() {
            " Loading logs in the background…"
        } else {
            " No log entries for this source and severity filter."
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(msg, theme::muted()))).style(theme::base()),
            inner,
        );
        return;
    }

    let max_scroll = app.logs.lines.len().saturating_sub(height);
    app.scroll_max.insert(ScrollArea::Logs, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::Logs);
    let scroll = app.logs.scroll.min(max_scroll);
    let mut lines: Vec<Line> = Vec::new();
    for raw in app.logs.lines.iter().skip(scroll).take(height) {
        let lower = raw.to_ascii_lowercase();
        let style = if lower.contains("error") || lower.contains("fail") || lower.contains("panic")
        {
            theme::err()
        } else if lower.contains("warn") {
            theme::warn()
        } else {
            theme::base()
        };
        // Trim to the visible width so long lines stay one row each.
        let shown: String = raw.chars().take(width).collect();
        lines.push(Line::from(Span::styled(shown, style)));
    }
    frame.render_widget(
        Paragraph::new(lines).style(theme::base()).scroll((0, 0)),
        inner,
    );
}
