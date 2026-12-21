// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, SyncFormat};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, padded_inner, split_scrollbar, styled_value_lines, value_lines, wrap_text,
};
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
    let g = app.glyphs;
    let include_secrets = app.sync_view.include_secrets;
    let format = app.sync_view.format;
    let preset = if app.settings.preset_name.is_empty() {
        "(empty)".to_string()
    } else {
        app.settings.preset_name.clone()
    };
    let build = |width: usize| -> (Vec<Line<'static>>, Vec<(usize, &'static str)>) {
        let mut lines: Vec<Line> = Vec::new();
        let mut actions: Vec<(usize, &'static str)> = Vec::new();

        for line in value_lines("Preset", &preset, width) {
            actions.push((lines.len(), "n"));
            lines.push(line);
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled("Format", theme::accent())));
        for (fmt, key) in [
            (SyncFormat::Json, "1"),
            (SyncFormat::Env, "2"),
            (SyncFormat::B64, "3"),
        ] {
            let mark = if format == fmt {
                g.radio_selected()
            } else {
                g.radio_unselected()
            };
            actions.push((lines.len(), key));
            lines.push(Line::from(vec![
                Span::styled(format!("{} ", mark), theme::accent()),
                Span::styled(
                    fmt.label(),
                    if format == fmt {
                        theme::bold()
                    } else {
                        theme::base()
                    },
                ),
            ]));
        }
        lines.push(Line::from(""));
        let secret_spans = if include_secrets {
            vec![Span::styled(
                "INCLUDED (plain text)".to_string(),
                theme::warn(),
            )]
        } else {
            vec![Span::styled("excluded".to_string(), theme::muted())]
        };
        actions.push((lines.len(), "t"));
        let secret_lines = styled_value_lines("Secrets", secret_spans, width, false);
        actions.truncate(actions.len().saturating_sub(1));
        actions.push((lines.len(), "t"));
        lines.extend(secret_lines);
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
        (lines, actions)
    };

    let view_h = inner.height as usize;
    let (mut lines, mut actions) = build(inner.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(inner, lines.len(), view_h);
    if track.is_some() && content_rect.width > 0 {
        (lines, actions) = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(inner, lines.len(), view_h);
    }
    let max_scroll = lines.len().saturating_sub(view_h);
    app.scroll_max.insert(ScrollArea::SyncControls, max_scroll);
    app.sync_view.controls_scroll = app.sync_view.controls_scroll.min(max_scroll);
    let scroll = app.sync_view.controls_scroll;
    app.hitmap
        .add_scroll(content_rect, ScrollArea::SyncControls);
    for (row, key) in actions {
        if row >= scroll && row < scroll + view_h {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (row - scroll) as u16,
                    content_rect.width,
                    1,
                ),
                HitAction::FooterKey(key.to_string()),
            );
        }
    }
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(scroll).take(view_h).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, scroll, total, view_h);
    }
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
    let build = |width: usize| -> Vec<Line<'static>> {
        let mut lines: Vec<Line> = Vec::new();
        for raw in payload.lines() {
            for part in wrap_text(raw, width.max(1)) {
                lines.push(Line::from(Span::styled(part, theme::base())));
            }
        }
        lines
    };
    let view_h = parts[0].height as usize;
    let mut lines = build(parts[0].width as usize);
    let (mut content_rect, mut track) = split_scrollbar(parts[0], lines.len(), view_h);
    if track.is_some() && content_rect.width > 0 {
        lines = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(parts[0], lines.len(), view_h);
    }
    let max_scroll = lines.len().saturating_sub(view_h);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.sync_view.scroll = app.sync_view.scroll.min(max_scroll);
    let scroll = app.sync_view.scroll;
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(scroll).take(view_h).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, scroll, total, view_h);
    }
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
