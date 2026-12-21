// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::sys::MODULE_ORDER;
use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::meta;
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, padded_inner, render_action_bar, split_scrollbar, styled_value_lines, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(" Revert / Uninstall ", theme::accent()));
    let outer = padded_inner(&block, area);
    frame.render_widget(block, area);
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(outer);
    let inner = chunks[0];
    let g = app.glyphs;
    let selected_index = app.revert.index;
    let build = |width: usize| -> (Vec<Line<'static>>, Vec<(usize, usize, usize)>) {
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut spans: Vec<(usize, usize, usize)> = Vec::new();
        for (idx, module) in MODULE_ORDER.iter().enumerate() {
            let selected = app.revert.selected[idx];
            let has_state = app.revert.module_states[idx];
            let info = meta::module_info(module);
            let focused = selected_index == idx;
            let mark = if selected {
                g.box_checked()
            } else {
                g.box_unchecked()
            };
            let mark_style = if selected {
                theme::ok()
            } else {
                theme::muted()
            };
            let label = format!("{} {}", mark, info.map(|i| i.short).unwrap_or(module));
            let value_spans = if has_state {
                vec![
                    Span::styled(format!("{} ", g.modified_dot()), theme::warn()),
                    Span::styled("managed files present".to_string(), theme::base()),
                ]
            } else {
                vec![Span::styled(
                    "no managed files detected".to_string(),
                    theme::muted(),
                )]
            };
            let row = styled_value_lines(&label, value_spans, width, focused);
            // Keep the checkbox glyph itself semantic when unselected.
            let row: Vec<Line<'static>> = if focused {
                row
            } else {
                row.into_iter()
                    .enumerate()
                    .map(|(i, line)| {
                        if i == 0 {
                            if let Some(first) = line.spans.first() {
                                let rest: Vec<Span<'static>> =
                                    line.spans.iter().skip(1).cloned().collect();
                                let mut out =
                                    vec![Span::styled(first.content.to_string(), mark_style)];
                                out.extend(rest);
                                return Line::from(out);
                            }
                        }
                        line
                    })
                    .collect()
            };
            let start = lines.len();
            let h = row.len();
            lines.extend(row);
            spans.push((idx, start, h));
        }
        let purge_focused = selected_index == MODULE_ORDER.len();
        let purge_mark = if app.revert.purge_packages {
            g.box_checked()
        } else {
            g.box_unchecked()
        };
        let purge_label = format!("{} Also remove packages installed by temper", purge_mark);
        let purge_spans = if app.revert.purge_packages {
            vec![Span::styled("ON".to_string(), theme::ok())]
        } else {
            vec![Span::styled("OFF".to_string(), theme::muted())]
        };
        let purge_lines = styled_value_lines(&purge_label, purge_spans, width, purge_focused);
        let start = lines.len();
        let h = purge_lines.len();
        lines.extend(purge_lines);
        spans.push((MODULE_ORDER.len(), start, h));
        lines.push(Line::from(""));
        for part in wrap_text(
            "⚠ User accounts and home directories are never deleted automatically.",
            width.max(1),
        ) {
            lines.push(Line::from(Span::styled(part, theme::warn())));
        }
        for part in wrap_text(
            "Reverting restores files from the earliest manifest backup and removes temper-created files.",
            width.max(1),
        ) {
            lines.push(Line::from(Span::styled(part, theme::dim())));
        }
        (lines, spans)
    };

    let view_h = inner.height as usize;
    let (mut lines, mut spans) = build(inner.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(inner, lines.len(), view_h);
    if track.is_some() && content_rect.width > 0 {
        (lines, spans) = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(inner, lines.len(), view_h);
    }
    let max_scroll = lines.len().saturating_sub(view_h);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
    let selected = selected_index.min(MODULE_ORDER.len());
    let (sel_start, sel_h) = spans
        .iter()
        .find(|(idx, _, _)| *idx == selected)
        .map(|(_, start, h)| (*start, *h))
        .unwrap_or((0, 1));
    let scroll = sel_start
        .saturating_add(sel_h)
        .saturating_sub(view_h)
        .min(max_scroll);
    for &(idx, start, height) in &spans {
        let from = start.max(scroll);
        let to = (start + height).min(scroll + view_h);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (from - scroll) as u16,
                    content_rect.width,
                    (to - from) as u16,
                ),
                HitAction::RevertRow(idx),
            );
        }
    }
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(scroll).take(view_h).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, scroll, total, view_h);
    }
    render_action_bar(
        frame,
        chunks[1],
        app,
        &[
            ("[r] Revert", "r"),
            ("[u] Uninstall", "u"),
            ("[p] Purge packages", "p"),
            ("[a] All", "a"),
            ("[n] None", "n"),
        ],
    );
}
