// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::is_truthy;
use crate::tui::app::{App, PROXY_TARGET_KEYS};
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, value_lines};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(" Proxy ", theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let width = inner.width as usize;
    let on = is_truthy(&app.settings.proxy_enabled);
    let mut lines: Vec<Line> = Vec::new();
    lines.extend(value_lines(
        "Status",
        &format!(
            "{}  (detected: {})",
            if on { "ON" } else { "OFF" },
            if app.proxy_view.detected.is_empty() {
                "none"
            } else {
                &app.proxy_view.detected
            }
        ),
        width,
    ));
    lines.extend(value_lines(
        "Proxy URL",
        &crate::modules::proxy::proxy_badge_text(&app.settings),
        width,
    ));
    lines.extend(value_lines("Scope", &app.settings.proxy_scope, width));
    lines.extend(value_lines("no_proxy", &app.settings.no_proxy, width));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("Targets", theme::accent())));
    for (key, label, _) in PROXY_TARGET_KEYS {
        let mark = if is_truthy(app.settings.get(key)) {
            app.glyphs.box_checked()
        } else {
            app.glyphs.box_unchecked()
        };
        lines.push(Line::from(Span::styled(
            format!("{} {}  ({})", mark, label, key),
            theme::base(),
        )));
    }
    if let Some(msg) = &app.proxy_view.message {
        lines.push(Line::from(""));
        for part in crate::tui::widgets::wrap_text(msg, width) {
            lines.push(Line::from(Span::styled(part, theme::warn())));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "[o] Proxy ON  [f] Proxy OFF  [u] URL  [n] no_proxy  [t] Targets  [s] Scope",
        theme::accent(),
    )));
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    app.proxy_view.scroll = app.proxy_view.scroll.min(max_scroll);
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((app.proxy_view.scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
}
