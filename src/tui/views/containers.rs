// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::containers::RuntimeSnapshot;
use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, draw_table, loading_line, padded_inner, pane_block, render_action_bar,
    split_scrollbar, styled_value_lines, table_divider, title_with_spinner, value_lines,
    value_lines_selected, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};
use ratatui::Frame;

fn frame_block(title: &str, app: &App) -> Block<'static> {
    pane_block(title, app.content_focused())
}

fn no_runtime(app: &App) -> bool {
    app.containers
        .runtime
        .as_ref()
        .map(|r| !r.docker.installed && !r.podman.installed)
        .unwrap_or(false)
}

fn state_style(state: &str) -> Style {
    let lower = state.trim().to_ascii_lowercase();
    if lower.starts_with("restarting") {
        theme::warn()
    } else {
        theme::state_badge(state, true)
    }
}

pub fn runtime_owner_label(runtime: &str, owner: &str) -> String {
    let owner = owner.trim();
    if owner.is_empty() || owner == "root" {
        runtime.to_string()
    } else {
        format!("{} ({})", runtime, owner)
    }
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
    let detail_h = u16::from(logs.is_none());
    let list_chunks =
        Layout::vertical([Constraint::Min(0), Constraint::Length(detail_h)]).split(list_area);
    let table_area = list_chunks[0];
    let columns: Vec<(&'static str, usize)> = vec![
        ("NAME", 18),
        ("STATE", 9),
        ("RUNTIME", 16),
        ("IMAGE", 20),
        ("STATUS", 20),
    ];
    let cells: Vec<Vec<(String, Style)>> = rows
        .iter()
        .map(|row| {
            vec![
                (row.name.clone(), theme::bold()),
                (row.state.clone(), state_style(&row.state)),
                (
                    runtime_owner_label(&row.runtime, &row.owner),
                    theme::accent(),
                ),
                (row.image.clone(), theme::dim()),
                (row.status.clone(), theme::muted()),
            ]
        })
        .collect();
    if rows.is_empty() {
        app.hitmap
            .add_scroll(table_area, ScrollArea::ContainersList);
        app.scroll_max.insert(ScrollArea::ContainersList, 0);
        let line = if app.containers.rx.is_some() {
            loading_line(app, "Querying Docker and Podman")
        } else if no_runtime(app) {
            Line::from(Span::styled(
                "No container runtime installed. Press [I] to install Podman or [D] for Docker.",
                theme::warn(),
            ))
        } else {
            Line::from(Span::styled("No containers found.", theme::muted()))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), table_area);
    } else {
        let start = draw_table(
            frame,
            app,
            table_area,
            &columns,
            &cells,
            selected,
            app.containers.scroll,
            ScrollArea::ContainersList,
            Some(&|idx| HitAction::ContainerRow(idx)),
        );
        app.containers.scroll = start;
    }
    if logs.is_none() {
        let detail = rows
            .get(selected)
            .map(|row| {
                format!(
                    "ID: {}  Ports: {}",
                    row.short_id(),
                    if row.ports.is_empty() {
                        "(none)"
                    } else {
                        row.ports.as_str()
                    }
                )
            })
            .unwrap_or_else(|| "ID: (none)".to_string());
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(detail, theme::muted()))).style(theme::base()),
            list_chunks[1],
        );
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
        let style = theme::message_style(message.as_deref().unwrap_or_default());
        let msg_lines: Vec<Line> = message_lines
            .iter()
            .map(|line| Line::from(Span::styled(line.clone(), style)))
            .collect();
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    let running = rows.get(selected).map(|r| r.is_running()).unwrap_or(false);
    let start_stop = if running { "[s] Stop" } else { "[s] Start" };
    let mut entries: Vec<(&str, &str)> = vec![(start_stop, "s"), ("[R] Restart", "R")];
    if no_runtime(app) {
        entries.push(("[I] Install Podman", "I"));
        entries.push(("[D] Install Docker", "D"));
    }
    entries.push(("[l] Logs", "l"));
    entries.push(("[r] Refresh", "r"));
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
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(inner);
    let table_area = chunks[0];
    let columns: Vec<(&'static str, usize)> = vec![
        ("IMAGE", 24),
        ("RUNTIME", 16),
        ("SIZE", 8),
        ("CREATED", 11),
        ("ID", 16),
    ];
    let cells: Vec<Vec<(String, Style)>> = rows
        .iter()
        .map(|row| {
            vec![
                (
                    if row.is_dangling() {
                        format!("{}  (dangling)", row.short_id())
                    } else {
                        row.reference()
                    },
                    theme::accent(),
                ),
                (
                    runtime_owner_label(&row.runtime, &row.owner),
                    theme::muted(),
                ),
                (row.size.clone(), theme::base()),
                (row.created.clone(), theme::muted()),
                (row.short_id().to_string(), theme::base()),
            ]
        })
        .collect();
    if rows.is_empty() {
        app.hitmap
            .add_scroll(table_area, ScrollArea::ContainersImages);
        app.scroll_max.insert(ScrollArea::ContainersImages, 0);
        let line = if !app.containers.images_loaded && app.containers.images_rx.is_some() {
            loading_line(app, "Querying Docker and Podman images")
        } else if no_runtime(app) {
            Line::from(Span::styled(
                "No container runtime installed. Press [I] to install Podman or [D] for Docker.",
                theme::warn(),
            ))
        } else {
            Line::from(Span::styled("No container images found.", theme::muted()))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), table_area);
    } else {
        let start = draw_table(
            frame,
            app,
            table_area,
            &columns,
            &cells,
            selected,
            app.containers.image_scroll,
            ScrollArea::ContainersImages,
            Some(&|idx| HitAction::ImageRow(idx)),
        );
        app.containers.image_scroll = start;
    }
    if msg_h > 0 {
        let style = theme::message_style(message.as_deref().unwrap_or_default());
        let msg_lines: Vec<Line> = message_lines
            .iter()
            .map(|line| Line::from(Span::styled(line.clone(), style)))
            .collect();
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    frame.render_widget(
        Paragraph::new(table_divider(table_area.width as usize)).style(theme::base()),
        Rect::new(chunks[2].x, chunks[2].y, chunks[2].width, 1),
    );
    let detail = rows
        .get(selected)
        .map(|row| format!("Reference: {}  ID: {}", row.reference(), row.id))
        .unwrap_or_else(|| "Reference: (none)".to_string());
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(detail, theme::muted()))).style(theme::base()),
        chunks[3],
    );
    render_action_bar(frame, chunks[4], app, &{
        let mut entries = vec![("[p] Pull", "p"), ("[x] Remove", "x")];
        if no_runtime(app) {
            entries.push(("[I] Install Podman", "I"));
            entries.push(("[D] Install Docker", "D"));
        }
        entries.push(("[P] Prune dangling", "P"));
        entries.push(("[r] Refresh", "r"));
        entries
    });
}

fn runtime_lines(
    app: &App,
    snapshot: &RuntimeSnapshot,
    width: usize,
) -> (Vec<Line<'static>>, Vec<(usize, usize)>) {
    let mut lines: Vec<Line> = Vec::new();
    let mut setting_lines: Vec<(usize, usize)> = Vec::new();
    if !snapshot.docker.installed && !snapshot.podman.installed {
        for part in wrap_text(
            "Neither Docker nor Podman is installed. Press [I] to install Podman or [D] for Docker.",
            width.max(1),
        ) {
            lines.push(Line::from(Span::styled(part, theme::warn())));
        }
        lines.push(Line::from(""));
    }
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
    if !snapshot.rootless_users.is_empty() {
        lines.push(Line::from(Span::styled(
            "Rootless Podman users",
            theme::badge_info(),
        )));
        for user in &snapshot.rootless_users {
            lines.push(Line::from(Span::styled(
                format!("{} (uid {})", user.name, user.uid),
                theme::accent(),
            )));
            lines.extend(styled_value_lines(
                "Socket",
                vec![Span::styled(
                    if user.socket_active {
                        "active"
                    } else {
                        "inactive"
                    },
                    if user.socket_active {
                        theme::ok()
                    } else {
                        theme::muted()
                    },
                )],
                width,
                false,
            ));
            lines.extend(styled_value_lines(
                "Linger",
                vec![Span::styled(
                    if user.linger { "enabled" } else { "disabled" },
                    if user.linger {
                        theme::ok()
                    } else {
                        theme::muted()
                    },
                )],
                width,
                false,
            ));
            lines.extend(value_lines("Home", &user.home, width));
            if user.has_user_config {
                lines.extend(styled_value_lines(
                    "Config",
                    vec![Span::styled(
                        "WARN ~/.config/containers overrides /etc/containers",
                        theme::warn(),
                    )],
                    width,
                    false,
                ));
            } else {
                lines.extend(styled_value_lines(
                    "Config",
                    vec![Span::styled("system defaults", theme::muted())],
                    width,
                    false,
                ));
            }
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
    lines.push(Line::from(Span::styled(
        "Editable settings",
        theme::accent(),
    )));
    for (idx, (key, label)) in crate::tui::app::RUNTIME_SETTINGS.iter().enumerate() {
        let display = if *key == "podman_config_scope" {
            app.effective_podman_config_scope().label()
        } else {
            let value = app.settings.get(key);
            if value.trim().is_empty() {
                "(unset)".to_string()
            } else {
                value.to_string()
            }
        };
        let row = if idx == app.containers.runtime_selected {
            value_lines_selected(label, &display, width)
        } else {
            value_lines(label, &display, width)
        };
        let start = lines.len();
        let height = row.len().max(1);
        lines.extend(row);
        setting_lines.push((start, height));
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
    (lines, setting_lines)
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
    let none_installed = !snapshot.docker.installed && !snapshot.podman.installed;
    let view = body.height as usize;
    let (mut lines, mut setting_lines) = runtime_lines(app, &snapshot, width);
    let mut content_rect = body;
    let mut track: Option<Rect> = None;
    if lines.len() > view && body.width > 2 {
        let (cr, t) = split_scrollbar(body, lines.len(), view);
        content_rect = cr;
        track = t;
        let reflowed = runtime_lines(app, &snapshot, content_rect.width as usize);
        lines = reflowed.0;
        setting_lines = reflowed.1;
    }
    let total = lines.len();
    let max_scroll = total.saturating_sub(view);
    app.scroll_max
        .insert(ScrollArea::ContainersRuntime, max_scroll);
    app.hitmap
        .add_scroll(content_rect, ScrollArea::ContainersRuntime);
    let selected = app
        .containers
        .runtime_selected
        .min(crate::tui::app::RUNTIME_SETTINGS.len().saturating_sub(1));
    if !setting_lines.is_empty() && app.containers.runtime_last_selected != Some(selected) {
        if let Some(&(line_idx, height)) = setting_lines.get(selected) {
            if line_idx < app.containers.runtime_scroll {
                app.containers.runtime_scroll = line_idx;
            } else if line_idx + height > app.containers.runtime_scroll + view {
                app.containers.runtime_scroll =
                    (line_idx + height).saturating_sub(view).min(max_scroll);
            }
        }
        app.containers.runtime_last_selected = Some(selected);
    }
    app.containers.runtime_scroll = app.containers.runtime_scroll.min(max_scroll);
    let offset = app.containers.runtime_scroll;
    let visible_end = offset.saturating_add(content_rect.height as usize);
    for (idx, &(line_idx, height)) in setting_lines.iter().enumerate() {
        let from = line_idx.max(offset);
        let to = (line_idx + height.max(1)).min(visible_end);
        if from < to {
            let row = content_rect.y + (from - offset) as u16;
            app.hitmap.add(
                Rect::new(content_rect.x, row, content_rect.width, (to - from) as u16),
                HitAction::RuntimeSettingRow(idx),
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
    if none_installed {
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
    } else {
        render_action_bar(
            frame,
            chunks[1],
            app,
            &[
                ("[Enter] Edit", "Enter"),
                ("[a] Apply", "a"),
                ("[r] Refresh", "r"),
            ],
        );
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.containers_sub {
        0 => crate::tui::views::stacks::render(frame, area, app),
        1 => render_list(frame, area, app),
        2 => render_images(frame, area, app),
        _ => render_runtime(frame, area, app),
    }
}
