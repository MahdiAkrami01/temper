// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, StacksFocus};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, render_action_bar, split_scrollbar,
    title_with_spinner, value_lines, value_lines_selected,
};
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
    let loading = app.stacks.rx.is_some() || app.stacks.action_rx.is_some();
    let title = title_with_spinner(
        app,
        &format!("Stacks ({})", app.stacks.stacks.len()),
        loading,
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), theme::bold()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if app.stacks.stacks.is_empty() {
        app.hitmap.add_scroll(inner, ScrollArea::StacksList);
        let no_runtime = app
            .containers
            .runtime
            .as_ref()
            .map(|r| !r.docker.installed && !r.podman.installed)
            .unwrap_or(false);
        let line = if no_runtime {
            Line::from(Span::styled(
                "No container runtime installed. Press [I] to install Podman or [D] for Docker.",
                theme::warn(),
            ))
        } else if app.stacks.rx.is_some() {
            loading_line(app, "Discovering compose stacks")
        } else {
            Line::from(Span::styled("No compose stacks found.", theme::muted()))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), inner);
        return;
    }
    let selected = app.stacks.selected.min(app.stacks.stacks.len() - 1);
    let view = inner.height as usize;
    let build_rows = |width: usize| -> Vec<(usize, Vec<Line>)> {
        app.stacks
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
            .collect()
    };
    let mut rendered = build_rows(inner.width as usize);
    let mut total: usize = rendered.iter().map(|(_, l)| l.len()).sum();
    let (mut content_rect, mut track) = split_scrollbar(inner, total, view);
    if track.is_some() && content_rect.width > 0 {
        rendered = build_rows(content_rect.width as usize);
        total = rendered.iter().map(|(_, l)| l.len()).sum();
        (content_rect, track) = split_scrollbar(inner, total, view);
    }
    let heights: Vec<usize> = rendered.iter().map(|(_, l)| l.len()).collect();
    let sel_start: usize = heights.iter().take(selected).sum();
    let sel_h = heights.get(selected).copied().unwrap_or(1);
    let start = (sel_start + sel_h)
        .saturating_sub(view)
        .min(total.saturating_sub(view));
    app.scroll_max
        .insert(ScrollArea::StacksList, total.saturating_sub(view));
    app.hitmap.add_scroll(content_rect, ScrollArea::StacksList);
    let mut entry_start = 0usize;
    for (idx, h) in heights.iter().enumerate() {
        let from = entry_start.max(start);
        let to = (entry_start + h).min(start + view);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (from - start) as u16,
                    content_rect.width,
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
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view);
    }
}

fn render_details(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.stacks.focus == StacksFocus::Details;
    let loading = app.stacks.action_rx.is_some() || app.stacks.pending_logs;
    let title = title_with_spinner(app, "Stack Details, Services & Actions", loading);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), theme::bold()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    let build_lines = |width: usize| -> (Vec<Line<'static>>, Vec<(usize, usize)>) {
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
            let style = theme::message_style(msg);
            for part in crate::tui::widgets::wrap_text(msg, width) {
                lines.push(Line::from(Span::styled(part, style)));
            }
        }
        (lines, action_rows)
    };
    let view = inner.height as usize;
    let (mut lines, mut action_rows) = build_lines(inner.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(inner, lines.len(), view);
    if track.is_some() && content_rect.width > 0 {
        (lines, action_rows) = build_lines(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(inner, lines.len(), view);
    }
    let total = lines.len();
    let max_scroll = total.saturating_sub(view);
    if focused && app.stacks.last_action != app.stacks.action {
        if let Some((_, row)) = action_rows
            .iter()
            .find(|(idx, _)| *idx == app.stacks.action)
        {
            if *row < app.stacks.detail_scroll {
                app.stacks.detail_scroll = *row;
            } else if row + 1 > app.stacks.detail_scroll + view {
                app.stacks.detail_scroll = row + 1 - view;
            }
            app.stacks.last_action = app.stacks.action;
        }
    }
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
    app.stacks.detail_scroll = app.stacks.detail_scroll.min(max_scroll);
    let offset = app.stacks.detail_scroll;
    for (idx, row) in action_rows {
        if row >= offset && row < offset + view {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (row - offset) as u16,
                    content_rect.width,
                    1,
                ),
                HitAction::StackActionRow(idx),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((offset.min(u16::MAX as usize) as u16, 0)),
        content_rect,
    );
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, offset, total, view);
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let no_runtime = app
        .containers
        .runtime
        .as_ref()
        .map(|r| !r.docker.installed && !r.podman.installed)
        .unwrap_or(false);
    if no_runtime && area.height > 1 {
        let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(area);
        let left_w = if chunks[0].width < 100 { 26 } else { 34 };
        let panes = Layout::horizontal([Constraint::Length(left_w), Constraint::Min(0)])
            .spacing(1)
            .split(chunks[0]);
        render_list(frame, panes[0], app);
        render_details(frame, panes[1], app);
        render_action_bar(
            frame,
            chunks[1],
            app,
            &[
                ("[I] Install Podman", "I"),
                ("[D] Install Docker", "D"),
                ("[r] Refresh", "r"),
            ],
        );
        return;
    }
    let left_w = if area.width < 100 { 26 } else { 34 };
    let chunks = Layout::horizontal([Constraint::Length(left_w), Constraint::Min(0)])
        .spacing(1)
        .split(area);
    render_list(frame, chunks[0], app);
    render_details(frame, chunks[1], app);
}
