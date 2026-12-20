// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, value_lines, value_lines_selected};
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(" DNS & Hosts ", theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let width = inner.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    lines.extend(value_lines("Backend", &app.dns_hosts.backend, width));
    lines.extend(value_lines(
        "Resolvers",
        &if app.dns_hosts.dns_servers.is_empty() {
            "(none)".to_string()
        } else {
            app.dns_hosts.dns_servers.join(", ")
        },
        width,
    ));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("/etc/hosts", theme::accent())));
    if app.dns_hosts.entries.is_empty() {
        lines.push(Line::from(Span::styled("  no entries", theme::muted())));
    }
    for (pos, (_, entry)) in app.dns_hosts.entries.iter().enumerate() {
        let value = entry.names.join(" ");
        let row = if pos == app.dns_hosts.selected {
            value_lines_selected(&entry.ip, &value, width)
        } else {
            value_lines(&entry.ip, &value, width)
        };
        lines.extend(row);
    }
    if let Some(msg) = &app.dns_hosts.message {
        lines.push(Line::from(""));
        for part in crate::tui::widgets::wrap_text(msg, width) {
            lines.push(Line::from(Span::styled(part, theme::warn())));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "[d] Edit DNS  [a] Add host  [e] Edit  [x] Delete  [r] Refresh",
        theme::accent(),
    )));
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    app.dns_hosts.scroll = app.dns_hosts.scroll.min(max_scroll);
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((app.dns_hosts.scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
}
