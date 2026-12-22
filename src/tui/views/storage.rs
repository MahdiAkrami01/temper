// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::storage::{format_bytes, SwapRow};
use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, draw_table, loading_line, padded_inner, render_action_bar, split_scrollbar,
    table_divider, table_header, table_row, table_widths, title_with_spinner, value_lines,
    wrap_text,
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

fn message_lines(app: &App, width: usize) -> (Vec<Line<'static>>, u16) {
    let lines: Vec<Line<'static>> = app
        .storage
        .message
        .as_deref()
        .map(|msg| {
            let style = theme::message_style(msg);
            wrap_text(msg, width)
                .into_iter()
                .take(3)
                .map(|part| Line::from(Span::styled(part, style)))
                .collect()
        })
        .unwrap_or_default();
    let h = lines.len() as u16;
    (lines, h)
}

fn embedded_table(
    columns: &[(&'static str, usize)],
    rows: &[Vec<(String, Style)>],
    width: usize,
) -> Vec<Line<'static>> {
    let widths = table_widths(columns, width);
    let header_cols: Vec<(&str, usize)> = columns
        .iter()
        .zip(widths.iter())
        .map(|((label, _), w)| (*label, *w))
        .collect();
    let mut out = vec![table_header(&header_cols), table_divider(width)];
    out.extend(
        rows.iter()
            .map(|cells| table_row(cells.clone(), &widths, width, false)),
    );
    out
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
                let rows: Vec<Vec<(String, Style)>> = snapshot
                    .disks
                    .devices
                    .iter()
                    .map(|dev| {
                        let smart_style = {
                            let smart = dev.smart.to_ascii_lowercase();
                            if smart.contains("pass") {
                                theme::ok()
                            } else if smart.contains("fail") {
                                theme::err()
                            } else {
                                theme::muted()
                            }
                        };
                        vec![
                            (dev.name.clone(), theme::accent()),
                            (dev.dev_type.clone(), theme::muted()),
                            (format_bytes(dev.size), theme::base()),
                            (
                                if dev.fstype.is_empty() {
                                    "-".to_string()
                                } else {
                                    dev.fstype.clone()
                                },
                                theme::accent(),
                            ),
                            (
                                if dev.mountpoint.is_empty() {
                                    "-".to_string()
                                } else {
                                    dev.mountpoint.clone()
                                },
                                theme::base(),
                            ),
                            (
                                format!(
                                    "{}  {}",
                                    dev.model,
                                    if dev.smart.is_empty() {
                                        "n/a"
                                    } else {
                                        dev.smart.as_str()
                                    }
                                ),
                                smart_style,
                            ),
                        ]
                    })
                    .collect();
                lines.extend(embedded_table(
                    &[
                        ("DEVICE", 9),
                        ("TYPE", 5),
                        ("SIZE", 9),
                        ("FSTYPE", 7),
                        ("MOUNT", 14),
                        ("MODEL / SMART", 20),
                    ],
                    &rows,
                    width,
                ));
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
                    let rows: Vec<Vec<(String, Style)>> = snapshot
                        .disks
                        .raid
                        .iter()
                        .map(|array| {
                            let state_lower = array.state.to_ascii_lowercase();
                            let state_style = if state_lower.contains("active") {
                                theme::ok()
                            } else if state_lower.contains("degraded")
                                || state_lower.contains("fail")
                            {
                                theme::err()
                            } else {
                                theme::warn()
                            };
                            vec![
                                (array.device.clone(), theme::accent()),
                                (array.level.clone(), theme::muted()),
                                (array.state.clone(), state_style),
                                (array.detail.clone(), theme::base()),
                            ]
                        })
                        .collect();
                    lines.extend(embedded_table(
                        &[("ARRAY", 14), ("LEVEL", 8), ("STATE", 12), ("DETAIL", 20)],
                        &rows,
                        width,
                    ));
                }
                if !snapshot.disks.lvm.is_empty() {
                    lines.push(Line::from(""));
                    lines.push(Line::from(Span::styled("LVM", theme::accent())));
                    let rows: Vec<Vec<(String, Style)>> = snapshot
                        .disks
                        .lvm
                        .iter()
                        .map(|volume| {
                            vec![
                                (format!("{}/{}", volume.vg, volume.lv), theme::accent()),
                                (volume.size.clone(), theme::base()),
                                (volume.attr.clone(), theme::muted()),
                            ]
                        })
                        .collect();
                    lines.extend(embedded_table(
                        &[("VOLUME", 24), ("SIZE", 10), ("ATTR", 10)],
                        &rows,
                        width,
                    ));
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

fn render_mounts(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = app.visible_mounts();
    let loading = app.storage.rx.is_some() || app.storage.action_rx.is_some();
    let title = title_with_spinner(
        app,
        &format!(
            "Storage — Mounts ({}){}",
            rows.len(),
            if app.storage.show_virtual {
                " +virtual"
            } else {
                ""
            }
        ),
        loading,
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
        Constraint::Length(2),
        Constraint::Length(1),
    ])
    .split(inner);
    let selected = app
        .storage
        .mounts_selected
        .min(rows.len().saturating_sub(1));
    let columns: Vec<(&'static str, usize)> = vec![
        ("TARGET", 18),
        ("STATE", 9),
        ("SOURCE", 18),
        ("FSTYPE", 8),
        ("OPTIONS", 20),
    ];
    let cells: Vec<Vec<(String, Style)>> = rows
        .iter()
        .map(|row| {
            vec![
                (row.target.clone(), theme::accent()),
                (
                    if row.mounted { "mounted" } else { "unmounted" }.to_string(),
                    if row.mounted {
                        theme::ok()
                    } else {
                        theme::muted()
                    },
                ),
                (row.source.clone(), theme::ipv6()),
                (row.fstype.clone(), theme::accent()),
                (row.options.clone(), theme::muted()),
            ]
        })
        .collect();
    if rows.is_empty() {
        let line = if !app.storage.loaded && app.storage.rx.is_some() {
            loading_line(app, "Collecting storage data")
        } else {
            Line::from(Span::styled("No mount points found.", theme::muted()))
        };
        app.hitmap.add_scroll(chunks[0], ScrollArea::StorageMounts);
        app.scroll_max.insert(ScrollArea::StorageMounts, 0);
        frame.render_widget(Paragraph::new(line).style(theme::base()), chunks[0]);
    } else {
        let start = draw_table(
            frame,
            app,
            chunks[0],
            &columns,
            &cells,
            selected,
            app.storage.mounts_scroll,
            ScrollArea::StorageMounts,
            Some(&|idx| HitAction::MountRow(idx)),
        );
        app.storage.mounts_scroll = start;
    }

    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    frame.render_widget(
        Paragraph::new(table_divider(width)).style(theme::base()),
        chunks[2],
    );
    let detail: Vec<Line> = match rows.get(selected) {
        Some(row) => vec![
            Line::from(vec![
                Span::styled("Source: ", theme::muted()),
                Span::styled(row.source.clone(), theme::ipv6()),
                Span::styled(
                    if row.in_fstab { "  [fstab]" } else { "" }.to_string(),
                    theme::accent(),
                ),
            ]),
            Line::from(vec![
                Span::styled("Options: ", theme::muted()),
                Span::styled(row.options.clone(), theme::base()),
            ]),
        ],
        None => vec![
            Line::from(Span::styled("Source: (none)", theme::muted())),
            Line::from(Span::styled("Options: (none)", theme::muted())),
        ],
    };
    frame.render_widget(
        Paragraph::new(detail)
            .style(theme::base())
            .wrap(ratatui::widgets::Wrap { trim: false }),
        chunks[3],
    );
    render_action_bar(
        frame,
        chunks[4],
        app,
        &[
            ("[m] Mount/Umount", "m"),
            ("[a] Add fstab", "a"),
            (
                if app.storage.show_virtual {
                    "[v] Virtual: ON"
                } else {
                    "[v] Virtual: OFF"
                },
                "v",
            ),
            ("[r] Refresh", "r"),
        ],
    );
}

fn render_swaps(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows: Vec<SwapRow> = app
        .storage
        .snapshot
        .as_ref()
        .map(|s| s.swaps.clone())
        .unwrap_or_default();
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
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(inner);
    let zram_active = app
        .storage
        .snapshot
        .as_ref()
        .map(|s| s.zram_active)
        .unwrap_or(false);
    let zram_size = app
        .storage
        .snapshot
        .as_ref()
        .map(|s| s.zram_size.clone())
        .unwrap_or_default();
    let zram_algo = app
        .storage
        .snapshot
        .as_ref()
        .map(|s| s.zram_algo.clone())
        .unwrap_or_default();
    let zram_line = Line::from(vec![
        Span::styled("ZRAM: ", theme::muted()),
        if zram_active {
            Span::styled(
                format!(
                    "active ({}{})",
                    if zram_size.is_empty() {
                        "enabled"
                    } else {
                        zram_size.as_str()
                    },
                    if zram_algo.is_empty() {
                        String::new()
                    } else {
                        format!(", {}", zram_algo)
                    }
                ),
                theme::ok(),
            )
        } else {
            Span::styled("off", theme::muted())
        },
        Span::styled("  •  [z] Configure ZRAM", theme::accent()),
    ]);
    frame.render_widget(Paragraph::new(zram_line).style(theme::base()), chunks[0]);
    let selected = app.storage.swap_selected.min(rows.len().saturating_sub(1));
    let columns: Vec<(&'static str, usize)> = vec![
        ("DEVICE / FILE", 28),
        ("STATE", 9),
        ("TYPE", 6),
        ("SIZE", 10),
        ("USED", 10),
        ("PRIO", 6),
    ];
    let cells: Vec<Vec<(String, Style)>> = rows
        .iter()
        .map(|row| {
            vec![
                (row.filename.clone(), theme::accent()),
                (
                    if row.active { "active" } else { "inactive" }.to_string(),
                    if row.active {
                        theme::ok()
                    } else {
                        theme::muted()
                    },
                ),
                (row.kind.clone(), theme::accent()),
                (
                    format_bytes(row.size_kb.saturating_mul(1024)),
                    theme::base(),
                ),
                (
                    format_bytes(row.used_kb.saturating_mul(1024)),
                    if row.used_kb > 0 {
                        theme::accent()
                    } else {
                        theme::muted()
                    },
                ),
                (row.priority.to_string(), theme::accent()),
            ]
        })
        .collect();
    if rows.is_empty() {
        let line = if !app.storage.loaded && app.storage.rx.is_some() {
            loading_line(app, "Collecting storage data")
        } else {
            Line::from(Span::styled("No active swap devices.", theme::muted()))
        };
        app.hitmap.add_scroll(chunks[1], ScrollArea::StorageSwaps);
        app.scroll_max.insert(ScrollArea::StorageSwaps, 0);
        frame.render_widget(Paragraph::new(line).style(theme::base()), chunks[1]);
    } else {
        let start = draw_table(
            frame,
            app,
            chunks[1],
            &columns,
            &cells,
            selected,
            app.storage.swap_scroll,
            ScrollArea::StorageSwaps,
            Some(&|idx| HitAction::SwapRow(idx)),
        );
        app.storage.swap_scroll = start;
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[2]);
    }
    frame.render_widget(
        Paragraph::new(table_divider(width)).style(theme::base()),
        chunks[3],
    );
    let detail = match rows.get(selected) {
        Some(row) => format!(
            "File: {}  Type: {}  Priority: {}",
            row.filename, row.kind, row.priority
        ),
        None => "File: (none)".to_string(),
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(detail, theme::muted()))).style(theme::base()),
        chunks[4],
    );
    render_action_bar(
        frame,
        chunks[5],
        app,
        &[
            ("[z] Configure ZRAM", "z"),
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
