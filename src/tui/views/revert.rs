// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::sys::MODULE_ORDER;
use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::meta;
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, render_action_bar};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(" Revert / Uninstall ", theme::accent()));
    let inner = padded_inner(&block, chunks[0]);
    frame.render_widget(block, chunks[0]);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    app.scroll_max.insert(ScrollArea::ToolsBody, 0);
    let mut lines: Vec<Line> = Vec::new();
    let g = app.glyphs;
    let width = inner.width as usize;
    for (idx, module) in MODULE_ORDER.iter().enumerate() {
        let selected = app.revert.selected[idx];
        let has_state = app.revert.module_states[idx];
        let info = meta::module_info(module);
        let focused = app.revert.index == idx;
        let mark = if selected {
            g.box_checked()
        } else {
            g.box_unchecked()
        };
        let state = if has_state {
            format!("{} managed files present", g.modified_dot())
        } else {
            "no managed files detected".to_string()
        };
        let label = format!("{} {}", mark, info.map(|i| i.short).unwrap_or(module));
        let row_lines = if focused {
            crate::tui::widgets::value_lines_selected(&label, &state, width)
        } else {
            crate::tui::widgets::value_lines(&label, &state, width)
        };
        let start = lines.len();
        if start < inner.height as usize {
            let h = (row_lines.len() as u16).min(inner.height.saturating_sub(start as u16));
            app.hitmap.add(
                Rect::new(inner.x, inner.y + start as u16, inner.width, h),
                HitAction::RevertRow(idx),
            );
        }
        lines.extend(row_lines);
    }
    let purge_focused = app.revert.index == MODULE_ORDER.len();
    let purge_mark = if app.revert.purge_packages {
        g.box_checked()
    } else {
        g.box_unchecked()
    };
    let purge_label = format!("{} Also remove packages installed by temper", purge_mark);
    let purge_value = if app.revert.purge_packages {
        "ON"
    } else {
        "OFF"
    };
    let purge_lines = if purge_focused {
        crate::tui::widgets::value_lines_selected(&purge_label, purge_value, width)
    } else {
        crate::tui::widgets::value_lines(&purge_label, purge_value, width)
    };
    let start = lines.len();
    if start < inner.height as usize {
        let h = (purge_lines.len() as u16).min(inner.height.saturating_sub(start as u16));
        app.hitmap.add(
            Rect::new(inner.x, inner.y + start as u16, inner.width, h),
            HitAction::RevertRow(MODULE_ORDER.len()),
        );
    }
    lines.extend(purge_lines);
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "⚠ User accounts and home directories are never deleted automatically.",
        theme::warn(),
    )));
    lines.push(Line::from(Span::styled(
        "Reverting restores files from the earliest manifest backup and removes temper-created files.",
        theme::dim(),
    )));
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
    render_action_bar(
        frame,
        chunks[1],
        app,
        &[
            ("[Space] Toggle", "Space"),
            ("[r] Revert", "r"),
            ("[u] Uninstall", "u"),
            ("[p] Purge packages", "p"),
        ],
    );
}
