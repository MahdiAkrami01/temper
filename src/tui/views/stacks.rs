// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, StacksFocus};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, value_lines, value_lines_selected};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn pane_border(app: &App, focused: bool) -> Style {
    if focused && app.content_focused() {
        theme::border_focus()
    } else {
        theme::border()
    }
}

fn render_list(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.stacks.focus == StacksFocus::List;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(
            format!(" Stacks ({}) ", app.stacks.stacks.len()),
            theme::bold(),
        ));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    app.hitmap.add_scroll(inner, ScrollArea::StacksList);
    if app.stacks.stacks.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                if app.stacks.rx.is_some() {
                    "Discovering compose stacks…"
                } else {
                    "No compose stacks found."
                },
                theme::muted(),
            )))
            .style(theme::base()),
            inner,
        );
        return;
    }
    let width = inner.width as usize;
    let selected = app.stacks.selected.min(app.stacks.stacks.len() - 1);
    let rendered: Vec<(usize, Vec<Line>)> = app
        .stacks
        .stacks
        .iter()
        .enumerate()
        .map(|(idx, stack)| {
            let value = format!("{}  {}", stack.runtime, stack.status);
            let lines = if idx == selected {
                value_lines_selected(&stack.name, &value, width)
            } else {
                value_lines(&stack.name, &value, width)
            };
            (idx, lines)
        })
        .collect();
    let heights: Vec<usize> = rendered.iter().map(|(_, l)| l.len()).collect();
    let total: usize = heights.iter().sum();
    let view = inner.height as usize;
    let sel_start: usize = heights.iter().take(selected).sum();
    let sel_h = heights.get(selected).copied().unwrap_or(1);
    let start = (sel_start + sel_h)
        .saturating_sub(view)
        .min(total.saturating_sub(view));
    let mut entry_start = 0usize;
    for (idx, h) in heights.iter().enumerate() {
        let from = entry_start.max(start);
        let to = (entry_start + h).min(start + view);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    inner.x,
                    inner.y + (from - start) as u16,
                    inner.width,
                    (to - from) as u16,
                ),
                HitAction::StackRow(idx),
            );
        }
        entry_start += h;
    }
    let lines: Vec<Line> = rendered
        .into_iter()
        .flat_map(|(_, l)| l)
        .skip(start)
        .take(view)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

fn render_details(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.stacks.focus == StacksFocus::Details;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(
            " Stack Details, Services & Actions ",
            theme::bold(),
        ));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    let width = inner.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    if let Some(stack) = app.stacks.stacks.get(app.stacks.selected) {
        for (label, value) in [
            ("Name", stack.name.clone()),
            ("Directory", stack.dir.display().to_string()),
            ("Compose file", stack.compose_file.display().to_string()),
            ("Runtime", stack.runtime.clone()),
            ("Status", stack.status.clone()),
            (
                "Services",
                if stack.services.is_empty() {
                    "(none reported)".to_string()
                } else {
                    stack.services.join(", ")
                },
            ),
            (
                ".env",
                if stack.env_exists {
                    "present"
                } else {
                    "absent"
                }
                .to_string(),
            ),
        ] {
            lines.extend(crate::tui::widgets::value_lines(label, &value, width));
        }
    } else {
        lines.push(Line::from(Span::styled(
            "Select a stack to inspect it.",
            theme::muted(),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("Actions", theme::accent())));
    let mut action_rows: Vec<(usize, usize)> = Vec::new();
    for (idx, label) in App::stack_actions().iter().enumerate() {
        let active = idx == app.stacks.action && focused;
        action_rows.push((idx, lines.len()));
        lines.push(Line::from(Span::styled(
            format!("{} {}", if active { "›" } else { " " }, label),
            if active {
                theme::selected()
            } else {
                theme::base()
            },
        )));
    }
    if let Some(logs) = &app.stacks.logs {
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled("Logs", theme::accent())));
        for raw in logs.lines() {
            for part in crate::tui::widgets::wrap_text(raw, width) {
                lines.push(Line::from(Span::styled(part, theme::muted())));
            }
        }
    }
    if let Some(msg) = &app.stacks.message {
        lines.push(Line::from(""));
        for part in crate::tui::widgets::wrap_text(msg, width) {
            lines.push(Line::from(Span::styled(part, theme::ok())));
        }
    }
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    if focused && app.stacks.last_action != app.stacks.action {
        if let Some((_, row)) = action_rows
            .iter()
            .find(|(idx, _)| *idx == app.stacks.action)
        {
            let height = inner.height as usize;
            if *row < app.stacks.detail_scroll {
                app.stacks.detail_scroll = *row;
            } else if row + 1 > app.stacks.detail_scroll + height {
                app.stacks.detail_scroll = row + 1 - height;
            }
            app.stacks.last_action = app.stacks.action;
        }
    }
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    app.stacks.detail_scroll = app.stacks.detail_scroll.min(max_scroll);
    for (idx, row) in action_rows {
        if row >= app.stacks.detail_scroll && row < app.stacks.detail_scroll + inner.height as usize
        {
            app.hitmap.add(
                Rect::new(
                    inner.x,
                    inner.y + (row - app.stacks.detail_scroll) as u16,
                    inner.width,
                    1,
                ),
                HitAction::StackActionRow(idx),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((app.stacks.detail_scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let left_w = if area.width < 100 { 26 } else { 34 };
    let chunks = Layout::horizontal([Constraint::Length(left_w), Constraint::Min(0)])
        .spacing(1)
        .split(area);
    render_list(frame, chunks[0], app);
    render_details(frame, chunks[1], app);
}
