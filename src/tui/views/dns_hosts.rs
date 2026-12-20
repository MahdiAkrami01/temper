// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, value_lines, value_lines_selected};
use ratatui::layout::{Constraint, Layout, Rect};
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
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let width = inner.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    let mut entry_spans: Vec<(usize, usize, usize)> = Vec::new();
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
        let start = lines.len();
        lines.extend(row);
        entry_spans.push((pos, start, lines.len() - start));
    }
    if let Some(msg) = &app.dns_hosts.message {
        lines.push(Line::from(""));
        for part in crate::tui::widgets::wrap_text(msg, width) {
            lines.push(Line::from(Span::styled(part, theme::warn())));
        }
    }
    let max_scroll = lines.len().saturating_sub(chunks[0].height as usize);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(chunks[0], ScrollArea::ToolsBody);
    app.dns_hosts.scroll = app.dns_hosts.scroll.min(max_scroll);
    let start = app.dns_hosts.scroll;
    for (pos, s, h) in entry_spans {
        let from = s.max(start);
        let to = (s + h).min(start + chunks[0].height as usize);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    chunks[0].x,
                    chunks[0].y + (from - start) as u16,
                    chunks[0].width,
                    (to - from) as u16,
                ),
                HitAction::DnsHostRow(pos),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((start.min(u16::MAX as usize) as u16, 0)),
        chunks[0],
    );
    let bar = "[d] Edit DNS  [a] Add host  [e] Edit  [x] Delete  [r] Refresh";
    let mut x = 0u16;
    for (label, key) in [
        ("[d] Edit DNS", "d"),
        ("[a] Add host", "a"),
        ("[e] Edit", "e"),
        ("[x] Delete", "x"),
        ("[r] Refresh", "r"),
    ] {
        let w = crate::tui::widgets::display_width(label) as u16;
        if x + w > chunks[1].width {
            break;
        }
        app.hitmap.add(
            Rect::new(chunks[1].x + x, chunks[1].y, w, 1),
            HitAction::FooterKey(key.to_string()),
        );
        x += w + 2;
    }
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(bar, theme::accent()))).style(theme::base()),
        chunks[1],
    );
}
