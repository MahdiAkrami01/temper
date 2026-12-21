// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, SyncFocus, SyncFormat};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, pad_to_width, padded_inner, render_action_bar, split_scrollbar,
    styled_value_lines, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn control_line(
    spans: Vec<Span<'static>>,
    idx: usize,
    selected: usize,
    focused: bool,
    width: usize,
) -> Line<'static> {
    if focused && idx == selected {
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        Line::from(Span::styled(pad_to_width(&text, width), theme::selected()))
    } else {
        Line::from(spans)
    }
}

fn render_controls(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.sync_view.focus == SyncFocus::Controls;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(if focused {
            theme::border_focus()
        } else {
            theme::border()
        })
        .style(theme::base())
        .title(Span::styled(" Import / Export ", theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let list_area = chunks[0];
    let g = app.glyphs;
    let include_secrets = app.sync_view.include_secrets;
    let format = app.sync_view.format;
    let selected = app.sync_view.selected;
    let preset = if app.settings.preset_name.is_empty() {
        "(empty)".to_string()
    } else {
        app.settings.preset_name.clone()
    };
    let build = |width: usize| -> (Vec<Line<'static>>, Vec<(usize, u16)>) {
        let mut lines: Vec<Line> = Vec::new();
        let mut rows: Vec<(usize, u16)> = Vec::new();

        rows.push((0, lines.len() as u16));
        lines.extend(styled_value_lines(
            "Preset",
            vec![Span::styled(preset.clone(), theme::base())],
            width,
            false,
        ));
        if let Some(line) = lines.last_mut() {
            *line = control_line(
                line.spans
                    .iter()
                    .map(|s| Span::styled(s.content.to_string(), s.style))
                    .collect(),
                0,
                selected,
                focused,
                width,
            );
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled("Format", theme::accent())));
        for (i, (fmt, key)) in [
            (SyncFormat::Json, "1"),
            (SyncFormat::Env, "2"),
            (SyncFormat::B64, "3"),
        ]
        .into_iter()
        .enumerate()
        {
            let mark = if format == fmt {
                g.radio_selected()
            } else {
                g.radio_unselected()
            };
            rows.push((1 + i, lines.len() as u16));
            let spans = vec![
                Span::styled(
                    format!("{} {}", mark, fmt.label()),
                    if format == fmt {
                        theme::bold()
                    } else {
                        theme::base()
                    },
                ),
                Span::styled(format!("   ({})", key), theme::muted()),
            ];
            lines.push(control_line(spans, 1 + i, selected, focused, width));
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
        rows.push((4, lines.len() as u16));
        for line in styled_value_lines("Secrets", secret_spans, width, false) {
            lines.push(control_line(
                line.spans
                    .iter()
                    .map(|s| Span::styled(s.content.to_string(), s.style))
                    .collect(),
                4,
                selected,
                focused,
                width,
            ));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled("Actions", theme::accent())));
        for (i, (key, label)) in [
            ("c", "Copy (OSC 52)"),
            ("w", "Save file"),
            ("p", "Import / paste"),
        ]
        .into_iter()
        .enumerate()
        {
            rows.push((5 + i, lines.len() as u16));
            let spans = vec![
                Span::styled(format!("[{}] ", key), theme::accent()),
                Span::styled(label, theme::base()),
            ];
            lines.push(control_line(spans, 5 + i, selected, focused, width));
        }
        (lines, rows)
    };

    let view_h = list_area.height as usize;
    let (mut lines, mut rows) = build(list_area.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(list_area, lines.len(), view_h);
    if track.is_some() && content_rect.width > 0 {
        (lines, rows) = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(list_area, lines.len(), view_h);
    }
    let max_scroll = lines.len().saturating_sub(view_h);
    app.scroll_max.insert(ScrollArea::SyncControls, max_scroll);
    app.sync_view.controls_scroll = app.sync_view.controls_scroll.min(max_scroll);
    let scroll = app.sync_view.controls_scroll;
    app.hitmap
        .add_scroll(content_rect, ScrollArea::SyncControls);
    for (idx, row) in rows {
        if row as usize >= scroll && (row as usize) < scroll + view_h {
            let y = content_rect.y + (row as usize - scroll) as u16;
            app.hitmap.add(
                Rect::new(content_rect.x, y, content_rect.width, 1),
                HitAction::SyncControlRow(idx),
            );
        }
    }
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(scroll).take(view_h).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, scroll, total, view_h);
    }
    let tab_label = if focused {
        "[Tab] Preview"
    } else {
        "[Tab] Controls"
    };
    render_action_bar(
        frame,
        chunks[1],
        app,
        &[("[Enter] Select/Run", "Enter"), (tab_label, "Tab")],
    );
}

fn render_preview(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.sync_view.focus == SyncFocus::Preview;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(if focused {
            theme::border_focus()
        } else {
            theme::border()
        })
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
