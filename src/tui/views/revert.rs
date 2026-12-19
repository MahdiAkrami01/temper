// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::sys::MODULE_ORDER;
use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::meta;
use crate::tui::theme;
use crate::uninstall;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(7)]).split(area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border_focus())
        .style(theme::base())
        .title(Span::styled(" Revert / Uninstall ", theme::accent()));
    let inner = block.inner(chunks[0]);
    frame.render_widget(block, chunks[0]);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    app.scroll_max.insert(ScrollArea::ToolsBody, 0);
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        " Toggle modules to revert, then press r to review. Press u for a full uninstall.",
        theme::muted(),
    )));
    lines.push(Line::from(""));
    let g = app.glyphs;
    for (idx, module) in MODULE_ORDER.iter().enumerate() {
        let selected = app.revert.selected[idx];
        let has_state = uninstall::module_has_state(module);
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
        let text = format!(
            " {} {}{:<11} {:<46} {}",
            mark,
            g.module_emoji(module),
            info.map(|i| i.short).unwrap_or(module),
            info.map(|i| i.name).unwrap_or(module),
            state
        );
        let style = if focused {
            theme::selected()
        } else if selected {
            theme::warn()
        } else if has_state {
            theme::base()
        } else {
            theme::muted()
        };
        if lines.len() < inner.height as usize {
            app.hitmap.add(
                Rect::new(inner.x, inner.y + lines.len() as u16, inner.width, 1),
                HitAction::RevertRow(idx),
            );
        }
        lines.push(Line::from(Span::styled(text, style)));
    }
    let purge_focused = app.revert.index == MODULE_ORDER.len();
    let purge_mark = if app.revert.purge_packages {
        g.box_checked()
    } else {
        g.box_unchecked()
    };
    let purge_text = format!(
        " {} Also remove packages installed by temper  [{}]",
        purge_mark,
        if app.revert.purge_packages {
            "ON"
        } else {
            "OFF"
        }
    );
    if lines.len() < inner.height as usize {
        app.hitmap.add(
            Rect::new(inner.x, inner.y + lines.len() as u16, inner.width, 1),
            HitAction::RevertRow(MODULE_ORDER.len()),
        );
    }
    lines.push(Line::from(Span::styled(
        purge_text,
        if purge_focused {
            theme::selected()
        } else if app.revert.purge_packages {
            theme::warn()
        } else {
            theme::muted()
        },
    )));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " ⚠ User accounts and home directories are never deleted automatically.",
        theme::warn(),
    )));
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);

    let action_block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border())
        .style(theme::panel())
        .title(Span::styled(" Actions ", theme::bold()));
    let action_inner = action_block.inner(chunks[1]);
    frame.render_widget(action_block, chunks[1]);
    for (line_idx, key) in [(0u16, "Space"), (1, "r"), (2, "u"), (3, "p")] {
        let y = action_inner.y + line_idx;
        if y < action_inner.y + action_inner.height {
            app.hitmap.add(
                Rect::new(action_inner.x, y, 9.min(action_inner.width), 1),
                HitAction::FooterKey(key.to_string()),
            );
        }
    }
    let selected_count = app.revert.selected.iter().filter(|b| **b).count();
    let actions = vec![
        Line::from(vec![
            Span::styled(" [Space] ", theme::accent()),
            Span::styled("Toggle the highlighted module or package purge option", theme::base()),
        ]),
        Line::from(vec![
            Span::styled(" [r]     ", theme::accent()),
            Span::styled(
                format!(
                    "Review & Confirm Revert Plan ({} module(s) selected)",
                    selected_count
                ),
                theme::base(),
            ),
        ]),
        Line::from(vec![
            Span::styled(" [u]     ", theme::accent()),
            Span::styled(
                "Full Uninstall — revert everything and remove temper",
                theme::warn(),
            ),
        ]),
        Line::from(vec![
            Span::styled(" [p]     ", theme::accent()),
            Span::styled(
                format!(
                    "Purge packages installed by temper: {}",
                    if app.revert.purge_packages {
                        "ON"
                    } else {
                        "OFF"
                    }
                ),
                theme::base(),
            ),
        ]),
        Line::from(Span::styled(
            " Reverting restores files from the earliest manifest backup and removes temper-created files.",
            theme::dim(),
        )),
    ];
    frame.render_widget(Paragraph::new(actions).style(theme::panel()), action_inner);
}
