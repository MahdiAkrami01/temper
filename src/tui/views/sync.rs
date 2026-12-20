// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, SyncFormat};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, value_lines, wrap_text};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn render_controls(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(" Import / Export ", theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let width = inner.width as usize;
    let g = app.glyphs;
    let mut lines: Vec<Line> = Vec::new();
    let mut actions: Vec<(usize, &'static str)> = Vec::new();

    for line in value_lines(
        "Preset",
        if app.settings.preset_name.is_empty() {
            "(empty)"
        } else {
            app.settings.preset_name.as_str()
        },
        width,
    ) {
        actions.push((lines.len(), "n"));
        lines.push(line);
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("Format", theme::accent())));
    for (format, key) in [
        (SyncFormat::Json, "1"),
        (SyncFormat::Env, "2"),
        (SyncFormat::B64, "3"),
    ] {
        let mark = if app.sync_view.format == format {
            g.radio_selected()
        } else {
            g.radio_unselected()
        };
        actions.push((lines.len(), key));
        lines.push(Line::from(vec![
            Span::styled(format!("{} ", mark), theme::accent()),
            Span::styled(
                format.label(),
                if app.sync_view.format == format {
                    theme::bold()
                } else {
                    theme::base()
                },
            ),
        ]));
    }
    lines.push(Line::from(""));
    for line in value_lines(
        "Secrets",
        if app.sync_view.include_secrets {
            "INCLUDED (plain text)"
        } else {
            "excluded"
        },
        width,
    ) {
        actions.push((lines.len(), "t"));
        lines.push(line);
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("Actions", theme::accent())));
    for (key, label) in [
        ("c", "Copy (OSC 52)"),
        ("w", "Save file"),
        ("p", "Import / paste"),
        ("f", "Next format"),
    ] {
        actions.push((lines.len(), key));
        lines.push(Line::from(vec![
            Span::styled(format!("[{}] ", key), theme::accent()),
            Span::styled(label, theme::base()),
        ]));
    }

    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    app.scroll_max.insert(ScrollArea::SyncControls, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::SyncControls);
    app.sync_view.controls_scroll = app.sync_view.controls_scroll.min(max_scroll);
    let scroll = app.sync_view.controls_scroll;
    for (row, key) in actions {
        if row >= scroll && row < scroll + inner.height as usize {
            app.hitmap.add(
                Rect::new(inner.x, inner.y + (row - scroll) as u16, inner.width, 1),
                HitAction::FooterKey(key.to_string()),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
}

fn render_preview(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(
            format!(" Preview — {} ", app.sync_view.format.label()),
            theme::accent(),
        ));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let message = app
        .sync_view
        .message
        .clone()
        .or_else(|| app.status.as_ref().map(|s| s.text.clone()));
    let parts = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let payload = app.sync_payload();
    let mut lines: Vec<Line> = Vec::new();
    for raw in payload.lines() {
        for part in wrap_text(raw, parts[0].width as usize) {
            lines.push(Line::from(Span::styled(part, theme::base())));
        }
    }
    let max_scroll = lines.len().saturating_sub(parts[0].height as usize);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(parts[0], ScrollArea::ToolsBody);
    app.sync_view.scroll = app.sync_view.scroll.min(max_scroll);
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((app.sync_view.scroll.min(u16::MAX as usize) as u16, 0)),
        parts[0],
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            message.unwrap_or_default(),
            theme::muted(),
        )))
        .style(theme::base()),
        parts[1],
    );
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let left_w = if area.width < 100 { 30 } else { 36 };
    let chunks = Layout::horizontal([Constraint::Length(left_w), Constraint::Min(0)])
        .spacing(1)
        .split(area);
    render_controls(frame, chunks[0], app);
    render_preview(frame, chunks[1], app);
}
