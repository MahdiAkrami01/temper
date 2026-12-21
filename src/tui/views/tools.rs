// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, ToolKind, QUICK_FIELDS};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, pad_to_width, padded_inner, render_action_bar,
    render_sortable_header, split_scrollbar, styled_value_lines, title_with_spinner,
    truncate_width,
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

fn render_quick(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = frame_block("Host & Time", app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let view = body.height as usize;
    let selected = app.tools.quick.selected;
    let build_content = |width: usize| -> Vec<(usize, Line)> {
        let mut content: Vec<(usize, Line)> = Vec::new();
        for (idx, (_, label, _)) in QUICK_FIELDS.iter().enumerate() {
            let row_selected = idx == selected;
            let val = app.tools.quick.values.get(idx).cloned().unwrap_or_default();
            let row = if row_selected {
                crate::tui::widgets::value_lines_selected(label, &val, width)
            } else {
                crate::tui::widgets::value_lines(label, &val, width)
            };
            content.extend(row.into_iter().map(|line| (idx, line)));
        }
        let sync_idx = QUICK_FIELDS.len();
        let sync_selected = selected == sync_idx;
        let sync_row = if sync_selected {
            crate::tui::widgets::value_lines_selected("Sync clock", "run now", width)
        } else {
            crate::tui::widgets::value_lines("Sync clock", "run now", width)
        };
        content.extend(sync_row.into_iter().map(|line| (sync_idx, line)));
        content
    };
    let mut content = build_content(body.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(body, content.len(), view);
    if track.is_some() && content_rect.width > 0 {
        content = build_content(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, content.len(), view);
    }
    let max_scroll = content.len().saturating_sub(view);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
    let mut spans_by_entry: Vec<(usize, usize, usize)> = Vec::new();
    for (pos, (idx, _)) in content.iter().enumerate() {
        match spans_by_entry.last_mut() {
            Some(last) if last.0 == *idx => last.2 += 1,
            _ => spans_by_entry.push((*idx, pos, 1)),
        }
    }
    if app.tools.quick.last_selected != Some(selected) {
        if let Some((_, start, h)) = spans_by_entry.iter().find(|(idx, _, _)| *idx == selected) {
            if *start < app.tools.quick.scroll {
                app.tools.quick.scroll = *start;
            } else if start + h > app.tools.quick.scroll + view {
                app.tools.quick.scroll = (start + h).saturating_sub(view);
            }
        }
        app.tools.quick.last_selected = Some(selected);
    }
    app.tools.quick.scroll = app.tools.quick.scroll.min(max_scroll);
    let start = app.tools.quick.scroll;
    for (idx, entry_start, h) in spans_by_entry {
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
                HitAction::QuickRow(idx),
            );
        }
    }
    let total = content.len();
    let lines: Vec<Line> = content
        .into_iter()
        .skip(start)
        .take(view)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view);
    }
    render_action_bar(
        frame,
        chunks[1],
        app,
        &[
            ("[Enter] Edit", "Enter"),
            ("[s] Sync clock", "s"),
            ("[R] Reboot", "R"),
            ("[P] Poweroff", "P"),
            ("[r] Refresh", "r"),
        ],
    );
}

pub fn render_cleanup(frame: &mut Frame, area: Rect, app: &mut App) {
    let title = if app.dry_run {
        "Disk Cleanup [DRY-RUN]"
    } else {
        "Disk Cleanup"
    };
    let title = title_with_spinner(app, title, app.tools.cleanup.rx.is_some());
    let block = frame_block(&title, app);
    let outer = padded_inner(&block, area);
    frame.render_widget(block, area);
    if outer.height == 0 || outer.width == 0 {
        return;
    }
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(2),
        Constraint::Length(1),
    ])
    .split(outer);
    let inner = chunks[0];
    let height = inner.height as usize;
    let Some(plan) = &app.tools.cleanup.plan else {
        app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
        app.scroll_max.insert(ScrollArea::ToolsBody, 0);
        let line = loading_line(
            app,
            "Scanning package caches, old logs, temp files, container garbage and old backups",
        );
        frame.render_widget(Paragraph::new(line).style(theme::base()), inner);
        render_action_bar(
            frame,
            chunks[1],
            app,
            &[
                ("[a] All", "a"),
                ("[n] None", "n"),
                ("[Enter] Clean", "Enter"),
                ("[r] Rescan", "r"),
            ],
        );
        return;
    };
    let build_header = |plan: &crate::cleanup::CleanupPlan| -> Vec<Line> {
        let mut header: Vec<Line> = Vec::new();
        header.push(Line::from(vec![
            Span::styled("Selected: ", theme::muted()),
            Span::styled(
                crate::cleanup::format_size(plan.total_bytes()),
                theme::bold(),
            ),
            Span::styled(
                format!(
                    "  ({} item(s); running containers, named volumes and the earliest backup are never touched)",
                    plan.candidates.iter().filter(|c| c.selected).count()
                ),
                theme::muted(),
            ),
        ]));
        if let Some(msg) = &app.tools.cleanup.message {
            header.push(Line::from(Span::styled(msg.clone(), theme::ok())));
        }
        header
    };
    let header = build_header(plan);
    let header_rows = header.len();
    let list_area = Rect::new(
        inner.x,
        inner.y + header_rows as u16,
        inner.width,
        inner.height.saturating_sub(header_rows as u16),
    );
    let view_rows = height.saturating_sub(header_rows).max(1);
    let columns: Vec<(&'static str, usize)> = vec![
        ("ITEM", 30),
        ("SIZE", 10),
        ("LEVEL", 12),
        ("TARGET / DETAIL", 24),
    ];
    let build_content = |width: usize| -> Vec<(Option<usize>, Line)> {
        let mut content: Vec<(Option<usize>, Line)> = Vec::new();
        let widths = crate::tui::widgets::table_widths(&columns, width);
        let header_cols: Vec<(&str, usize)> = columns
            .iter()
            .zip(widths.iter())
            .map(|((label, _), w)| (*label, *w))
            .collect();
        content.push((None, crate::tui::widgets::table_header(&header_cols)));
        content.push((None, crate::tui::widgets::table_divider(width)));
        if plan.candidates.is_empty() {
            content.push((
                None,
                Line::from(Span::styled(
                    "Nothing to clean — everything already tidy.",
                    theme::muted(),
                )),
            ));
        }
        for (section, items) in crate::cleanup::grouped(plan) {
            content.push((
                None,
                Line::from(Span::styled(
                    format!("{} {}", app.glyphs.tree_open(), section.label()),
                    theme::accent().add_modifier(ratatui::style::Modifier::BOLD),
                )),
            ));
            for idx in items {
                let cand = &plan.candidates[idx];
                let mark = if cand.selected {
                    app.glyphs.box_checked()
                } else {
                    app.glyphs.box_unchecked()
                };
                let cells = vec![
                    (
                        format!("{} {}", mark, cand.category.label()),
                        if cand.selected {
                            theme::ok()
                        } else {
                            theme::muted()
                        },
                    ),
                    (
                        crate::cleanup::format_size(cand.size_bytes),
                        theme::accent(),
                    ),
                    (
                        cand.recommendation.label().to_string(),
                        theme::state_badge(cand.recommendation.label(), true),
                    ),
                    (format!("{}  {}", cand.target, cand.detail), theme::base()),
                ];
                content.push((
                    Some(idx),
                    crate::tui::widgets::table_row(
                        cells,
                        &widths,
                        width,
                        idx == app.tools.cleanup.cursor,
                    ),
                ));
            }
        }
        for skip in &plan.skipped {
            for part in crate::tui::widgets::wrap_text(&format!("skipped: {}", skip), width) {
                content.push((None, Line::from(Span::styled(part, theme::dim()))));
            }
        }
        content
    };
    let mut content = build_content(inner.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(list_area, content.len(), view_rows);
    if track.is_some() && content_rect.width > 0 {
        content = build_content(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(list_area, content.len(), view_rows);
    }
    let max_scroll = content.len().saturating_sub(view_rows);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
    let mut spans_by_entry: Vec<(usize, usize, usize)> = Vec::new();
    for (pos, (idx, _)) in content.iter().enumerate() {
        let Some(idx) = idx else { continue };
        match spans_by_entry.last_mut() {
            Some(last) if last.0 == *idx => last.2 += 1,
            _ => spans_by_entry.push((*idx, pos, 1)),
        }
    }
    if app.tools.cleanup.last_cursor != app.tools.cleanup.cursor {
        if let Some((_, start, h)) = spans_by_entry
            .iter()
            .find(|(idx, _, _)| *idx == app.tools.cleanup.cursor)
        {
            if *start < app.tools.cleanup.scroll {
                app.tools.cleanup.scroll = *start;
            } else if start + h > app.tools.cleanup.scroll + view_rows {
                app.tools.cleanup.scroll = (start + h).saturating_sub(view_rows);
            }
        }
        app.tools.cleanup.last_cursor = app.tools.cleanup.cursor;
    }
    app.tools.cleanup.scroll = app.tools.cleanup.scroll.min(max_scroll);
    let start = app.tools.cleanup.scroll;
    for (idx, entry_start, h) in spans_by_entry {
        let from = entry_start.max(start);
        let to = (entry_start + h).min(start + view_rows);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (from - start) as u16,
                    content_rect.width,
                    (to - from) as u16,
                ),
                HitAction::CleanupRow(idx),
            );
        }
    }
    let header_rect = Rect::new(inner.x, inner.y, inner.width, header_rows as u16);
    frame.render_widget(Paragraph::new(header).style(theme::base()), header_rect);
    let total = content.len();
    let lines: Vec<Line> = content
        .into_iter()
        .skip(start)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view_rows);
    }
    let cursor = plan.candidates.get(app.tools.cleanup.cursor);
    let detail: Vec<Line> = match cursor {
        Some(cand) => vec![
            Line::from(vec![
                Span::styled("Target: ", theme::muted()),
                Span::styled(cand.target.clone(), theme::accent()),
            ]),
            Line::from(vec![
                Span::styled("Detail: ", theme::muted()),
                Span::styled(cand.detail.clone(), theme::base()),
            ]),
        ],
        None => vec![Line::from(Span::styled(
            "Target: (none selected)",
            theme::muted(),
        ))],
    };
    frame.render_widget(
        Paragraph::new(detail).style(theme::base()),
        Rect::new(inner.x, chunks[1].y, inner.width, 2),
    );
    render_action_bar(
        frame,
        chunks[2],
        app,
        &[
            ("[a] All", "a"),
            ("[n] None", "n"),
            ("[Enter] Clean", "Enter"),
            ("[r] Rescan", "r"),
        ],
    );
}

pub fn render_vps(frame: &mut Frame, area: Rect, app: &mut App) {
    let title = title_with_spinner(app, "Hardware & Kernel", app.tools.vps.rx.is_some());
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let inner = chunks[0];
    let height = inner.height as usize;
    let Some(info) = &app.tools.vps.info else {
        app.scroll_max.insert(ScrollArea::ToolsBody, 0);
        app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
        let line = loading_line(
            app,
            "Collecting hardware, virtualization, disk and kernel diagnostics",
        );
        frame.render_widget(Paragraph::new(line).style(theme::base()), inner);
        render_action_bar(frame, chunks[1], app, &[("[r] Refresh", "r")]);
        return;
    };
    let build_lines = |width: usize| -> Vec<Line> {
        let mut rows: Vec<(String, String)> = vec![
            (
                "Virtualization".into(),
                format!(
                    "{}  (hypervisor flag: {}, AES: {})",
                    info.virt,
                    if info.virt_flags { "yes" } else { "no" },
                    if info.aes { "yes" } else { "no" }
                ),
            ),
            (
                "Hardware".into(),
                format!("{} / {} / {}", info.vendor, info.product, info.board),
            ),
            (
                "CPU".into(),
                format!(
                    "{}  ({} cores, {} threads)",
                    info.cpu_model, info.cores, info.threads
                ),
            ),
            (
                "Memory".into(),
                format!(
                    "RAM {} MB   Swap {} MB",
                    info.mem_total_mb, info.swap_total_mb
                ),
            ),
            ("Init system".into(), info.init.clone()),
            ("Package manager".into(), info.pkg_mgr.clone()),
            ("Timezone".into(), info.timezone.clone()),
            ("Kernel cmdline".into(), info.kernel_cmdline.clone()),
        ];
        for disk in &info.disks {
            rows.push((
                format!("Disk {}", disk.name),
                format!(
                    "{:.1} GiB  {}  rotational={}",
                    disk.size_gb, disk.model, disk.rotational
                ),
            ));
        }
        if !info.flags.is_empty() {
            rows.push(("CPU flags".into(), info.flags.join(" ")));
        }
        let mut lines: Vec<Line> = Vec::new();
        for (label, value) in rows {
            lines.extend(crate::tui::widgets::value_lines(&label, &value, width));
        }
        if info.temps.is_empty() {
            lines.extend(crate::tui::widgets::value_lines(
                "Temperatures",
                "none detected",
                width,
            ));
        } else {
            for (name, temp) in &info.temps {
                let style = if *temp >= 80.0 {
                    theme::err()
                } else if *temp >= 65.0 {
                    theme::warn()
                } else {
                    theme::ok()
                };
                let spans = vec![Span::styled(format!("{:.1} °C", temp), style)];
                lines.extend(styled_value_lines(
                    &format!("Temp {}", name),
                    spans,
                    width,
                    false,
                ));
            }
        }
        lines
    };
    let mut lines = build_lines(inner.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(inner, lines.len(), height);
    if track.is_some() && content_rect.width > 0 {
        lines = build_lines(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(inner, lines.len(), height);
    }
    let max_scroll = lines.len().saturating_sub(height);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
    let scroll = app.tools.vps.scroll.min(max_scroll);
    app.tools.vps.scroll = scroll;
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(scroll).take(height).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, scroll, total, height);
    }
    render_action_bar(frame, chunks[1], app, &[("[r] Refresh", "r")]);
}

pub fn render_audit(frame: &mut Frame, area: Rect, app: &mut App) {
    let filter = app.tools.audit.filter;
    let records = app.sorted_audit_records();
    let block = frame_block(
        &format!(
            "Audit Trail — {} ({} record(s))",
            filter.label(),
            records.len()
        ),
        app,
    );
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let split = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .split(inner);
    let list_area = split[1];
    let height = list_area.height as usize;
    let time_w = 19usize;
    let status_w = 8usize;
    let category_w = 10usize;
    let action_w = 12usize;
    let target_w = 12usize;
    let fixed = time_w + status_w + category_w + action_w + target_w + 5 * 2;
    let selected = if records.is_empty() {
        0
    } else {
        app.tools.audit.selected.min(records.len() - 1)
    };
    let build_content = |width: usize| -> Vec<(Option<usize>, Line)> {
        let detail_w = width.saturating_sub(fixed).max(8);
        let mut content: Vec<(Option<usize>, Line)> = Vec::new();
        if records.is_empty() {
            content.push((
                None,
                Line::from(Span::styled(
                    "No audit records yet. Changes made by temper are appended here.",
                    theme::muted(),
                )),
            ));
        } else {
            for (idx, rec) in records.iter().enumerate() {
                let style = if idx == selected {
                    theme::selected()
                } else {
                    theme::state_badge(&rec.status, false)
                };
                let time = truncate_width(&rec.timestamp, time_w);
                let status = truncate_width(&rec.status, status_w);
                let category = truncate_width(&rec.category, category_w);
                let action = truncate_width(&rec.action, action_w);
                let target = truncate_width(&rec.target, target_w);
                let detail_parts = crate::tui::widgets::wrap_text(&rec.detail, detail_w);
                let first = detail_parts.first().cloned().unwrap_or_default();
                let mut first_line = format!(
                    "{:<time_w$}  {:<status_w$}  {:<category_w$}  {:<action_w$}  {:<target_w$}  {}",
                    time, status, category, action, target, first
                );
                if idx == selected {
                    first_line = pad_to_width(&first_line, width);
                }
                content.push((Some(idx), Line::from(Span::styled(first_line, style))));
                let indent = " ".repeat(fixed.min(width.saturating_sub(1)));
                for part in detail_parts.iter().skip(1) {
                    let mut cont = format!("{}{}", indent, part);
                    if idx == selected {
                        cont = pad_to_width(&cont, width);
                    }
                    content.push((Some(idx), Line::from(Span::styled(cont, style))));
                }
            }
        }
        content
    };
    let mut content = build_content(list_area.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(list_area, content.len(), height);
    if track.is_some() && content_rect.width > 0 {
        content = build_content(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(list_area, content.len(), height);
    }
    let width = content_rect.width as usize;
    let detail_w = width.saturating_sub(fixed).max(8);
    let columns: Vec<(&str, usize)> = vec![
        ("TIME", time_w),
        ("STATUS", status_w),
        ("CATEGORY", category_w),
        ("ACTION", action_w),
        ("TARGET", target_w),
        ("DETAIL", detail_w),
    ];
    let header_rect = Rect::new(split[0].x, split[0].y, content_rect.width, split[0].height);
    render_sortable_header(
        frame,
        header_rect,
        app,
        &columns,
        app.tools.audit.sort_col,
        app.tools.audit.sort_dir,
    );
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
    let view_rows = height;
    let max_scroll = content.len().saturating_sub(view_rows);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    let mut spans_by_entry: Vec<(usize, usize, usize)> = Vec::new();
    for (pos, (idx, _)) in content.iter().enumerate() {
        let Some(idx) = idx else { continue };
        match spans_by_entry.last_mut() {
            Some(last) if last.0 == *idx => last.2 += 1,
            _ => spans_by_entry.push((*idx, pos, 1)),
        }
    }
    if !records.is_empty() {
        let selected = app.tools.audit.selected.min(records.len() - 1);
        let (sel_start, sel_h) = spans_by_entry
            .iter()
            .find(|(idx, _, _)| *idx == selected)
            .map(|(_, start, h)| (*start, *h))
            .unwrap_or((0, 1));
        let start = if sel_h >= view_rows {
            sel_start
        } else {
            (sel_start + sel_h)
                .saturating_sub(view_rows)
                .min(max_scroll)
        };
        if app.tools.audit.last_selected != Some(selected) {
            app.tools.audit.scroll = start.min(max_scroll);
            app.tools.audit.last_selected = Some(selected);
        }
        app.tools.audit.scroll = app.tools.audit.scroll.min(max_scroll);
    }
    let start = app.tools.audit.scroll.min(max_scroll);
    for (idx, entry_start, h) in spans_by_entry {
        let from = entry_start.max(start);
        let to = (entry_start + h).min(start + view_rows);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (from - start) as u16,
                    content_rect.width,
                    (to - from) as u16,
                ),
                HitAction::AuditRow(idx),
            );
        }
    }
    let total = content.len();
    let lines: Vec<Line> = content
        .into_iter()
        .skip(start)
        .take(view_rows)
        .map(|(_, l)| l)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view_rows);
    }
    render_action_bar(
        frame,
        split[2],
        app,
        &[
            ("[f] Filter", "f"),
            ("[o] Sort", "o"),
            ("[O] Dir", "O"),
            ("[r] Refresh", "r"),
        ],
    );
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.tools.active {
        None => {}
        Some(ToolKind::Quick) => render_quick(frame, area, app),
        Some(ToolKind::Cron) => crate::tui::views::cron::render(frame, area, app),
        Some(ToolKind::Cleanup) => render_cleanup(frame, area, app),
        Some(ToolKind::Vps) => render_vps(frame, area, app),
        Some(ToolKind::Users) => crate::tui::views::users::render(frame, area, app),
        Some(ToolKind::Stacks) => crate::tui::views::containers::render(frame, area, app),
        Some(ToolKind::Fail2ban) => crate::tui::views::fail2ban::render(frame, area, app),
        Some(ToolKind::Packages) => crate::tui::views::packages::render(frame, area, app),
        Some(ToolKind::Kernel) => crate::tui::views::kernel::render(frame, area, app),
        Some(ToolKind::Vpn) => crate::tui::views::vpn::render(frame, area, app),
        Some(ToolKind::Storage) => crate::tui::views::storage::render(frame, area, app),
        Some(ToolKind::DnsHosts) => crate::tui::views::dns_hosts::render(frame, area, app),
        Some(ToolKind::Proxy) => crate::tui::views::proxy::render(frame, area, app),
        Some(ToolKind::State) => crate::tui::views::state::render(frame, area, app),
        Some(ToolKind::SecurityAudit) => crate::tui::views::secaudit::render(frame, area, app),
        Some(ToolKind::Ssl) => crate::tui::views::ssl::render(frame, area, app),
        Some(ToolKind::Revert) => crate::tui::views::revert::render(frame, area, app),
        Some(ToolKind::Sync) => crate::tui::views::sync::render(frame, area, app),
        Some(ToolKind::Config) => crate::tui::views::config::render(frame, area, app),
        Some(ToolKind::Audit) => render_audit(frame, area, app),
    }
}
