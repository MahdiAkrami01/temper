// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::containers::{ContainerRow, RuntimeSnapshot};
use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, render_action_bar, split_scrollbar,
    title_with_spinner, value_lines, value_lines_selected, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn frame_block(title: &str, app: &App) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(
            format!(" {} ", title),
            crate::tui::theme::accent(),
        ))
}

fn state_style(state: &str) -> Style {
    let lower = state.trim().to_ascii_lowercase();
    if lower.starts_with("restarting") {
        theme::warn()
    } else {
        theme::state_badge(state, true)
    }
}

fn row_lines(row: &ContainerRow, selected: bool, width: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line> = Vec::new();
    let name_style = if selected {
        theme::selected()
    } else {
        theme::bold()
    };
    for part in wrap_text(&row.name, width) {
        lines.push(Line::from(Span::styled(part, name_style)));
    }
    for part in wrap_text(&format!("{}  {}", row.runtime, row.state), width) {
        lines.push(Line::from(Span::styled(part, state_style(&row.state))));
    }
    for part in wrap_text(&row.image, width) {
        lines.push(Line::from(Span::styled(part, theme::dim())));
    }
    for part in wrap_text(&row.status, width) {
        lines.push(Line::from(Span::styled(part, theme::muted())));
    }
    if !row.ports.is_empty() {
        for part in wrap_text(&format!("ports: {}", row.ports), width) {
            lines.push(Line::from(Span::styled(part, theme::dim())));
        }
    }
    lines
}

fn render_list(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = app.containers.rows.clone();
    let selected = app.containers.selected.min(rows.len().saturating_sub(1));
    let logs = app.containers.logs.clone();
    let message = app.containers.message.clone();
    let loading = app.containers.rx.is_some() || app.containers.action_rx.is_some();
    let title = title_with_spinner(app, &format!("Containers ({})", rows.len()), loading);
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let message_lines: Vec<String> = message
        .as_deref()
        .map(|msg| {
            wrap_text(msg, inner.width as usize)
                .into_iter()
                .take(3)
                .collect()
        })
        .unwrap_or_default();
    let msg_h = message_lines.len() as u16;
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let logs_h = if logs.is_some() {
        (body.height / 2).clamp(5, 16).min(body.height)
    } else {
        0
    };
    let panes = Layout::vertical([Constraint::Min(0), Constraint::Length(logs_h)]).split(body);
    let list_area = panes[0];
    let width = list_area.width as usize;
    if rows.is_empty() {
        app.hitmap.add_scroll(list_area, ScrollArea::ContainersList);
        let line = if app.containers.rx.is_some() {
            loading_line(app, "Querying Docker and Podman")
        } else {
            Line::from(Span::styled("No containers found.", theme::muted()))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), list_area);
    } else {
        let build_rows = |width: usize| -> Vec<(usize, Vec<Line>)> {
            rows.iter()
                .enumerate()
                .map(|(idx, row)| (idx, row_lines(row, idx == selected, width)))
                .collect()
        };
        let view = list_area.height as usize;
        let mut rendered = build_rows(width);
        let mut total: usize = rendered.iter().map(|(_, l)| l.len()).sum();
        let (mut content_rect, mut track) = split_scrollbar(list_area, total, view);
        if track.is_some() && content_rect.width > 0 {
            rendered = build_rows(content_rect.width as usize);
            total = rendered.iter().map(|(_, l)| l.len()).sum();
            (content_rect, track) = split_scrollbar(list_area, total, view);
        }
        let heights: Vec<usize> = rendered.iter().map(|(_, l)| l.len()).collect();
        let sel_start: usize = heights.iter().take(selected).sum();
        let sel_h = heights.get(selected).copied().unwrap_or(1);
        let start = (sel_start + sel_h)
            .saturating_sub(view)
            .min(total.saturating_sub(view));
        app.scroll_max
            .insert(ScrollArea::ContainersList, total.saturating_sub(view));
        app.hitmap
            .add_scroll(content_rect, ScrollArea::ContainersList);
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
                    HitAction::ContainerRow(idx),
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
    if let Some(text) = logs {
        let logs_area = panes[1];
        if logs_area.height > 0 {
            let build_logs = |width: usize| -> Vec<Line> {
                let mut lines: Vec<Line> = Vec::new();
                lines.push(Line::from(Span::styled("Logs (tail 200)", theme::accent())));
                for raw in text.lines() {
                    for part in wrap_text(raw, width) {
                        lines.push(Line::from(Span::styled(part, theme::muted())));
                    }
                }
                lines
            };
            let view = logs_area.height as usize;
            let mut lines = build_logs(logs_area.width as usize);
            let mut content_rect = logs_area;
            let mut track: Option<Rect> = None;
            if lines.len() > view && logs_area.width > 2 {
                let (cr, t) = split_scrollbar(logs_area, lines.len(), view);
                content_rect = cr;
                track = t;
                lines = build_logs(content_rect.width as usize);
            }
            let total = lines.len();
            let max_scroll = total.saturating_sub(view);
            app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
            app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
            app.containers.logs_scroll = app.containers.logs_scroll.min(max_scroll);
            let offset = app.containers.logs_scroll;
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
    }
    if msg_h > 0 {
        let msg_lines: Vec<Line> = message_lines
            .iter()
            .map(|line| Line::from(Span::styled(line.clone(), theme::ok())))
            .collect();
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    let running = rows.get(selected).map(|r| r.is_running()).unwrap_or(false);
    let start_stop = if running { "[s] Stop" } else { "[s] Start" };
    let entries: Vec<(&str, &str)> = vec![
        (start_stop, "s"),
        ("[R] Restart", "R"),
        ("[l] Logs", "l"),
        ("[r] Refresh", "r"),
    ];
    render_action_bar(frame, chunks[2], app, &entries);
}

fn render_images(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = app.containers.images.clone();
    let selected = app
        .containers
        .image_selected
        .min(rows.len().saturating_sub(1));
    let message = app.containers.message.clone();
    let loading = app.containers.images_rx.is_some() || app.containers.image_action_rx.is_some();
    let title = title_with_spinner(app, &format!("Images ({})", rows.len()), loading);
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let message_lines: Vec<String> = message
        .as_deref()
        .map(|msg| {
            wrap_text(msg, inner.width as usize)
                .into_iter()
                .take(3)
                .collect()
        })
        .unwrap_or_default();
    let msg_h = message_lines.len() as u16;
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
    ])
    .split(inner);
    let list_area = chunks[0];
    let width = list_area.width as usize;
    if rows.is_empty() {
        app.hitmap
            .add_scroll(list_area, ScrollArea::ContainersImages);
        let line = if !app.containers.images_loaded && app.containers.images_rx.is_some() {
            loading_line(app, "Querying Docker and Podman images")
        } else {
            Line::from(Span::styled("No container images found.", theme::muted()))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), list_area);
    } else {
        let build_rows = |width: usize| -> Vec<(usize, Vec<Line>)> {
            rows.iter()
                .enumerate()
                .map(|(idx, row)| {
                    let label = if row.is_dangling() {
                        format!("{}  (dangling)", row.short_id())
                    } else {
                        row.reference()
                    };
                    let value =
                        format!("{}  {}  {}  {}", row.runtime, row.size, row.created, row.id);
                    let lines = if idx == selected {
                        value_lines_selected(&label, &value, width)
                    } else {
                        value_lines(&label, &value, width)
                    };
                    (idx, lines)
                })
                .collect()
        };
        let view = list_area.height as usize;
        let mut rendered = build_rows(width);
        let mut total: usize = rendered.iter().map(|(_, l)| l.len()).sum();
        let (mut content_rect, mut track) = split_scrollbar(list_area, total, view);
        if track.is_some() && content_rect.width > 0 {
            rendered = build_rows(content_rect.width as usize);
            total = rendered.iter().map(|(_, l)| l.len()).sum();
            (content_rect, track) = split_scrollbar(list_area, total, view);
        }
        let heights: Vec<usize> = rendered.iter().map(|(_, l)| l.len()).collect();
        let sel_start: usize = heights.iter().take(selected).sum();
        let sel_h = heights.get(selected).copied().unwrap_or(1);
        if app.containers.image_last_selected != Some(selected) {
            let mut s = app.containers.image_scroll;
            if sel_start < s {
                s = sel_start;
            } else if sel_start + sel_h > s + view {
                s = (sel_start + sel_h).saturating_sub(view);
            }
            app.containers.image_scroll = s.min(total.saturating_sub(view));
            app.containers.image_last_selected = Some(selected);
        }
        let max_scroll = total.saturating_sub(view);
        app.containers.image_scroll = app.containers.image_scroll.min(max_scroll);
        let start = app.containers.image_scroll;
        app.scroll_max
            .insert(ScrollArea::ContainersImages, max_scroll);
        app.hitmap
            .add_scroll(content_rect, ScrollArea::ContainersImages);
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
                    HitAction::ImageRow(idx),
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
    if msg_h > 0 {
        let msg_lines: Vec<Line> = message_lines
            .iter()
            .map(|line| Line::from(Span::styled(line.clone(), theme::ok())))
            .collect();
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    render_action_bar(
        frame,
        chunks[2],
        app,
        &[
            ("[p] Pull", "p"),
            ("[x] Remove", "x"),
            ("[P] Prune dangling", "P"),
            ("[r] Refresh", "r"),
        ],
    );
}

fn runtime_lines(snapshot: &RuntimeSnapshot, width: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line> = Vec::new();
    for runtime in [&snapshot.docker, &snapshot.podman] {
        lines.push(Line::from(Span::styled(
            runtime.name.clone(),
            if runtime.name == "Docker" {
                theme::tag_docker()
            } else {
                theme::tag_podman()
            },
        )));
        if !runtime.installed {
            lines.push(Line::from(Span::styled(
                format!("{} not detected", runtime.name.to_ascii_lowercase()),
                theme::muted(),
            )));
            lines.push(Line::from(""));
            continue;
        }
        lines.extend(value_lines("Version", &runtime.version, width));
        lines.extend(value_lines("Service", &runtime.service, width));
        for (label, value) in &runtime.settings {
            lines.extend(value_lines(label, value, width));
        }
        lines.push(Line::from(""));
    }
    lines.push(Line::from(Span::styled("Compose", theme::badge_info())));
    if snapshot.compose.is_empty() {
        lines.push(Line::from(Span::styled(
            "No compose binary detected.",
            theme::muted(),
        )));
    }
    for (label, value) in &snapshot.compose {
        lines.extend(value_lines(label, value, width));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Registry & Networking",
        theme::accent(),
    )));
    if snapshot.network.is_empty() {
        lines.push(Line::from(Span::styled(
            "No registry mirrors configured.",
            theme::muted(),
        )));
    }
    for (label, value) in &snapshot.network {
        lines.extend(value_lines(label, value, width));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("Disk Usage", theme::accent())));
    if snapshot.disk.is_empty() {
        lines.push(Line::from(Span::styled(
            "No container images or volumes reported.",
            theme::muted(),
        )));
    }
    for line in &snapshot.disk {
        for part in wrap_text(line, width) {
            lines.push(Line::from(Span::styled(part, theme::muted())));
        }
    }
    lines
}

fn render_runtime(frame: &mut Frame, area: Rect, app: &mut App) {
    let loading = app.containers.runtime_rx.is_some() || app.containers.action_rx.is_some();
    let title = title_with_spinner(app, "Runtime", loading);
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let width = body.width as usize;
    app.hitmap.add_scroll(body, ScrollArea::ContainersRuntime);
    let Some(snapshot) = app.containers.runtime.clone() else {
        app.scroll_max.insert(ScrollArea::ContainersRuntime, 0);
        app.hitmap.add_scroll(body, ScrollArea::ContainersRuntime);
        let line = if loading {
            loading_line(
                app,
                "Reading Docker, Podman, Compose and registry configuration",
            )
        } else {
            Line::from(Span::styled(
                "No container runtime snapshot available.",
                theme::muted(),
            ))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), body);
        render_action_bar(frame, chunks[1], app, &[("[r] Refresh", "r")]);
        return;
    };
    let view = body.height as usize;
    let mut lines = runtime_lines(&snapshot, width);
    let mut content_rect = body;
    let mut track: Option<Rect> = None;
    if lines.len() > view && body.width > 2 {
        let (cr, t) = split_scrollbar(body, lines.len(), view);
        content_rect = cr;
        track = t;
        lines = runtime_lines(&snapshot, content_rect.width as usize);
    }
    let total = lines.len();
    let max_scroll = total.saturating_sub(view);
    app.scroll_max
        .insert(ScrollArea::ContainersRuntime, max_scroll);
    app.hitmap
        .add_scroll(content_rect, ScrollArea::ContainersRuntime);
    app.containers.runtime_scroll = app.containers.runtime_scroll.min(max_scroll);
    let offset = app.containers.runtime_scroll;
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((offset.min(u16::MAX as usize) as u16, 0)),
        content_rect,
    );
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, offset, total, view);
    }
    render_action_bar(frame, chunks[1], app, &[("[r] Refresh", "r")]);
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.containers_sub {
        0 => crate::tui::views::stacks::render(frame, area, app),
        1 => render_list(frame, area, app),
        2 => render_images(frame, area, app),
        _ => render_runtime(frame, area, app),
    }
}
