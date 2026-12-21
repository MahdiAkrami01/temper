// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::storage::{format_bytes, MountRow, SwapRow};
use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, render_action_bar, split_scrollbar,
    styled_value_lines, title_with_spinner, value_lines, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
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

fn message_lines(app: &App, width: usize) -> (Vec<Line<'static>>, u16) {
    let lines: Vec<Line<'static>> = app
        .storage
        .message
        .as_deref()
        .map(|msg| {
            wrap_text(msg, width)
                .into_iter()
                .take(3)
                .map(|part| Line::from(Span::styled(part, theme::ok())))
                .collect()
        })
        .unwrap_or_default();
    let h = lines.len() as u16;
    (lines, h)
}

fn build_spans(visual: &[(Option<usize>, Line)]) -> Vec<(usize, usize, usize)> {
    let mut spans: Vec<(usize, usize, usize)> = Vec::new();
    for (pos, (idx, _)) in visual.iter().enumerate() {
        let Some(idx) = idx else { continue };
        match spans.last_mut() {
            Some(last) if last.0 == *idx => last.2 += 1,
            _ => spans.push((*idx, pos, 1)),
        }
    }
    spans
}

fn selection_offset(
    spans: &[(usize, usize, usize)],
    selected: usize,
    scroll: usize,
    view_rows: usize,
    max_scroll: usize,
) -> usize {
    let mut s = scroll;
    if let Some((_, sel_start, sel_h)) = spans.iter().find(|(idx, _, _)| *idx == selected) {
        if *sel_start < s {
            s = *sel_start;
        } else if *sel_start + *sel_h > s + view_rows {
            s = (*sel_start + *sel_h).saturating_sub(view_rows);
        }
    }
    s.min(max_scroll)
}

fn render_disks(frame: &mut Frame, area: Rect, app: &mut App) {
    let title = title_with_spinner(
        app,
        "Storage — Disks",
        app.storage.rx.is_some() || app.storage.action_rx.is_some(),
    );
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let (msg_lines, msg_h) = message_lines(app, width);
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let view_rows = body.height as usize;
    let build_lines = |width: usize| -> Vec<Line<'static>> {
        let mut lines: Vec<Line> = Vec::new();
        match app.storage.snapshot.as_ref() {
            None => lines.push(if app.storage.rx.is_some() {
                loading_line(app, "Collecting storage data")
            } else {
                Line::from(Span::styled(
                    "No storage snapshot available.",
                    theme::muted(),
                ))
            }),
            Some(snapshot) => {
                lines.push(Line::from(Span::styled("Block devices", theme::accent())));
                if snapshot.disks.devices.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "No block devices reported.",
                        theme::muted(),
                    )));
                }
                for dev in &snapshot.disks.devices {
                    let label = format!("{} ({})", dev.name, dev.dev_type);
                    let fstype = if dev.fstype.is_empty() {
                        "-"
                    } else {
                        &dev.fstype
                    };
                    let mountpoint = if dev.mountpoint.is_empty() {
                        "-"
                    } else {
                        &dev.mountpoint
                    };
                    let mut spans = vec![
                        Span::styled(format_bytes(dev.size), theme::base()),
                        Span::styled("  ".to_string(), theme::base()),
                        Span::styled(fstype.to_string(), theme::accent()),
                        Span::styled("  ".to_string(), theme::base()),
                        Span::styled(mountpoint.to_string(), theme::base()),
                    ];
                    if !dev.model.is_empty() {
                        spans.push(Span::styled(format!("  {}", dev.model), theme::muted()));
                    }
                    if !dev.smart.is_empty() {
                        let smart_lower = dev.smart.to_ascii_lowercase();
                        let smart_style = if smart_lower.contains("pass") {
                            theme::ok()
                        } else if smart_lower.contains("fail") {
                            theme::err()
                        } else {
                            theme::muted()
                        };
                        spans.push(Span::styled("  SMART ".to_string(), theme::muted()));
                        spans.push(Span::styled(dev.smart.clone(), smart_style));
                    }
                    lines.extend(styled_value_lines(&label, spans, width, false));
                }
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled("Directory usage", theme::accent())));
                if snapshot.disks.usage.is_empty() {
                    lines.push(Line::from(Span::styled(
                        "No directory usage summary available.",
                        theme::muted(),
                    )));
                }
                for (path, size) in &snapshot.disks.usage {
                    lines.extend(value_lines(path, size, width));
                }
                if !snapshot.disks.raid.is_empty() {
                    lines.push(Line::from(""));
                    lines.push(Line::from(Span::styled("Software RAID", theme::accent())));
                    for array in &snapshot.disks.raid {
                        let state_lower = array.state.to_ascii_lowercase();
                        let state_style = if state_lower.contains("active") {
                            theme::ok()
                        } else if state_lower.contains("degraded") || state_lower.contains("fail") {
                            theme::err()
                        } else {
                            theme::warn()
                        };
                        let spans = vec![
                            Span::styled(array.state.clone(), state_style),
                            Span::styled(format!("  {}", array.detail), theme::muted()),
                        ];
                        lines.extend(styled_value_lines(
                            &format!("{} ({})", array.device, array.level),
                            spans,
                            width,
                            false,
                        ));
                    }
                }
                if !snapshot.disks.lvm.is_empty() {
                    lines.push(Line::from(""));
                    lines.push(Line::from(Span::styled("LVM", theme::accent())));
                    for volume in &snapshot.disks.lvm {
                        lines.extend(value_lines(
                            &format!("{}/{}", volume.vg, volume.lv),
                            &format!("{}  {}", volume.size, volume.attr),
                            width,
                        ));
                    }
                }
            }
        }
        lines
    };
    let mut lines = build_lines(width);
    let mut content_rect = body;
    let mut track: Option<Rect> = None;
    if lines.len() > view_rows && body.width > 2 {
        let (cr, t) = split_scrollbar(body, lines.len(), view_rows);
        content_rect = cr;
        track = t;
        lines = build_lines(content_rect.width as usize);
    }
    let total = lines.len();
    let max_scroll = total.saturating_sub(view_rows);
    app.storage.disks_scroll = app.storage.disks_scroll.min(max_scroll);
    let offset = app.storage.disks_scroll;
    app.scroll_max.insert(ScrollArea::StorageDisks, max_scroll);
    app.hitmap
        .add_scroll(content_rect, ScrollArea::StorageDisks);
    let shown: Vec<Line> = lines.into_iter().skip(offset).take(view_rows).collect();
    frame.render_widget(Paragraph::new(shown).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, offset, total, view_rows);
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    render_action_bar(frame, chunks[2], app, &[("[r] Refresh", "r")]);
}

fn mount_rows(app: &App) -> Vec<MountRow> {
    app.storage
        .snapshot
        .as_ref()
        .map(|s| s.mounts.clone())
        .unwrap_or_default()
}

fn render_mounts(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = mount_rows(app);
    let loading = app.storage.rx.is_some() || app.storage.action_rx.is_some();
    let title = title_with_spinner(app, &format!("Storage — Mounts ({})", rows.len()), loading);
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let (msg_lines, msg_h) = message_lines(app, width);
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let view_rows = body.height as usize;
    let selected = app
        .storage
        .mounts_selected
        .min(rows.len().saturating_sub(1));
    let build_visual = |width: usize| -> Vec<(Option<usize>, Line)> {
        let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
        if rows.is_empty() {
            let line = if !app.storage.loaded && app.storage.rx.is_some() {
                loading_line(app, "Collecting storage data")
            } else {
                Line::from(Span::styled("No mount points found.", theme::muted()))
            };
            visual.push((None, line));
        } else {
            for (idx, row) in rows.iter().enumerate() {
                let state = if row.mounted { "mounted" } else { "unmounted" };
                let state_style = if row.mounted {
                    theme::ok()
                } else {
                    theme::muted()
                };
                let mut spans = vec![
                    Span::styled(state.to_string(), state_style),
                    Span::styled(format!("  {}", row.source), theme::base()),
                    Span::styled(format!("  {}", row.fstype), theme::accent()),
                    Span::styled(format!("  {}", row.options), theme::muted()),
                ];
                if row.in_fstab {
                    spans.push(Span::styled("  [fstab]".to_string(), theme::accent()));
                }
                let style_lines = styled_value_lines(&row.target, spans, width, idx == selected);
                visual.extend(style_lines.into_iter().map(|line| (Some(idx), line)));
            }
        }
        visual
    };
    let mut visual = build_visual(width);
    let mut content_rect = body;
    let mut track: Option<Rect> = None;
    if visual.len() > view_rows && body.width > 2 {
        let (cr, t) = split_scrollbar(body, visual.len(), view_rows);
        content_rect = cr;
        track = t;
        visual = build_visual(content_rect.width as usize);
    }
    let spans = build_spans(&visual);
    let total = visual.len();
    let max_scroll = total.saturating_sub(view_rows);
    if !rows.is_empty() && app.storage.mounts_last_selected != Some(selected) {
        app.storage.mounts_scroll = selection_offset(
            &spans,
            selected,
            app.storage.mounts_scroll,
            view_rows,
            max_scroll,
        );
        app.storage.mounts_last_selected = Some(selected);
    }
    app.storage.mounts_scroll = app.storage.mounts_scroll.min(max_scroll);
    let offset = app.storage.mounts_scroll;
    app.scroll_max.insert(ScrollArea::StorageMounts, max_scroll);
    app.hitmap
        .add_scroll(content_rect, ScrollArea::StorageMounts);
    for (idx, entry_start, h) in &spans {
        let from = (*entry_start).max(offset);
        let to = (*entry_start + *h).min(offset + view_rows);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (from - offset) as u16,
                    content_rect.width,
                    (to - from) as u16,
                ),
                HitAction::MountRow(*idx),
            );
        }
    }
    let lines: Vec<Line> = visual
        .into_iter()
        .skip(offset)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, offset, total, view_rows);
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    render_action_bar(
        frame,
        chunks[2],
        app,
        &[
            ("[m] Mount/Umount", "m"),
            ("[a] Add fstab", "a"),
            ("[r] Refresh", "r"),
        ],
    );
}

fn swap_rows(app: &App) -> Vec<SwapRow> {
    app.storage
        .snapshot
        .as_ref()
        .map(|s| s.swaps.clone())
        .unwrap_or_default()
}

fn render_swaps(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = swap_rows(app);
    let loading = app.storage.rx.is_some() || app.storage.action_rx.is_some();
    let title = title_with_spinner(app, &format!("Storage — Swap ({})", rows.len()), loading);
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let (msg_lines, msg_h) = message_lines(app, width);
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let view_rows = body.height as usize;
    let selected = app.storage.swap_selected.min(rows.len().saturating_sub(1));
    let build_visual = |width: usize| -> Vec<(Option<usize>, Line)> {
        let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
        if rows.is_empty() {
            let line = if !app.storage.loaded && app.storage.rx.is_some() {
                loading_line(app, "Collecting storage data")
            } else {
                Line::from(Span::styled("No active swap devices.", theme::muted()))
            };
            visual.push((None, line));
        } else {
            for (idx, row) in rows.iter().enumerate() {
                let state = if row.active { "active" } else { "inactive" };
                let state_style = if row.active {
                    theme::ok()
                } else {
                    theme::muted()
                };
                let used_style = if row.used_kb > 0 {
                    theme::accent()
                } else {
                    theme::muted()
                };
                let spans = vec![
                    Span::styled(state.to_string(), state_style),
                    Span::styled(format!("  {}", row.kind), theme::accent()),
                    Span::styled(
                        format!("  {}", format_bytes(row.size_kb.saturating_mul(1024))),
                        theme::base(),
                    ),
                    Span::styled("  used ".to_string(), theme::muted()),
                    Span::styled(format_bytes(row.used_kb.saturating_mul(1024)), used_style),
                    Span::styled(format!("  priority {}", row.priority), theme::accent()),
                ];
                let lines = styled_value_lines(&row.filename, spans, width, idx == selected);
                visual.extend(lines.into_iter().map(|line| (Some(idx), line)));
            }
        }
        visual
    };
    let mut visual = build_visual(width);
    let mut content_rect = body;
    let mut track: Option<Rect> = None;
    if visual.len() > view_rows && body.width > 2 {
        let (cr, t) = split_scrollbar(body, visual.len(), view_rows);
        content_rect = cr;
        track = t;
        visual = build_visual(content_rect.width as usize);
    }
    let spans = build_spans(&visual);
    let total = visual.len();
    let max_scroll = total.saturating_sub(view_rows);
    if !rows.is_empty() && app.storage.swap_last_selected != Some(selected) {
        app.storage.swap_scroll = selection_offset(
            &spans,
            selected,
            app.storage.swap_scroll,
            view_rows,
            max_scroll,
        );
        app.storage.swap_last_selected = Some(selected);
    }
    app.storage.swap_scroll = app.storage.swap_scroll.min(max_scroll);
    let offset = app.storage.swap_scroll;
    app.scroll_max.insert(ScrollArea::StorageSwaps, max_scroll);
    app.hitmap
        .add_scroll(content_rect, ScrollArea::StorageSwaps);
    for (idx, entry_start, h) in &spans {
        let from = (*entry_start).max(offset);
        let to = (*entry_start + *h).min(offset + view_rows);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (from - offset) as u16,
                    content_rect.width,
                    (to - from) as u16,
                ),
                HitAction::SwapRow(*idx),
            );
        }
    }
    let lines: Vec<Line> = visual
        .into_iter()
        .skip(offset)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, offset, total, view_rows);
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    render_action_bar(
        frame,
        chunks[2],
        app,
        &[
            ("[a] New swapfile", "a"),
            ("[s] On/Off", "s"),
            ("[r] Refresh", "r"),
        ],
    );
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.storage_sub {
        0 => render_disks(frame, area, app),
        1 => render_mounts(frame, area, app),
        2 => render_swaps(frame, area, app),
        _ => crate::tui::views::tools::render_cleanup(frame, area, app),
    }
}
