// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, ToolKind, QUICK_FIELDS, TOOL_ITEMS};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn trunc(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if text.chars().count() <= max {
        text.to_string()
    } else if max == 1 {
        "…".into()
    } else {
        let mut out: String = text.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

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

fn render_menu(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = frame_block("Tools", app);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let mut lines: Vec<Line> = Vec::new();
    app.scroll_max.insert(ScrollArea::ToolsMenu, 0);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsMenu);
    for (idx, (_, name, _)) in TOOL_ITEMS.iter().enumerate() {
        let selected = idx == app.tools.selected;
        let marker = if selected { "›" } else { " " };
        let style = if selected {
            theme::selected()
        } else {
            theme::base()
        };
        let line_idx = lines.len();
        if (line_idx as u16) < inner.height {
            app.hitmap.add(
                Rect::new(inner.x, inner.y + line_idx as u16, inner.width, 1),
                HitAction::ToolsItem(idx),
            );
        }
        lines.push(Line::from(Span::styled(
            format!(" {} {}", marker, name),
            style,
        )));
    }
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

fn render_quick(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = frame_block("Host & Time", app);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.scroll_max.insert(ScrollArea::ToolsBody, 0);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    let row = |label: &str, value: &str, selected: bool| -> Line<'static> {
        let base = crate::tui::widgets::value_line(label, value, width.saturating_sub(2));
        if selected {
            let text: String = base.spans.iter().map(|s| s.content.as_ref()).collect();
            Line::from(vec![
                Span::styled("▸ ", theme::selected()),
                Span::styled(text, theme::selected()),
            ])
        } else {
            let mut spans = vec![Span::styled("  ", theme::base())];
            spans.extend(base.spans);
            Line::from(spans)
        }
    };
    for (idx, (_, label, _)) in QUICK_FIELDS.iter().enumerate() {
        let selected = idx == app.tools.quick.selected;
        let val = app.tools.quick.values.get(idx).cloned().unwrap_or_default();
        let line_idx = lines.len();
        if (line_idx as u16) < inner.height {
            app.hitmap.add(
                Rect::new(inner.x, inner.y + line_idx as u16, inner.width, 1),
                HitAction::QuickRow(idx),
            );
        }
        lines.push(row(label, &val, selected));
    }
    let sync_selected = app.tools.quick.selected == QUICK_FIELDS.len();
    let line_idx = lines.len();
    if (line_idx as u16) < inner.height {
        app.hitmap.add(
            Rect::new(inner.x, inner.y + line_idx as u16, inner.width, 1),
            HitAction::QuickRow(QUICK_FIELDS.len()),
        );
    }
    lines.push(row("Sync clock", "run now", sync_selected));
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

fn render_cron(frame: &mut Frame, area: Rect, app: &mut App) {
    let entries = &app.tools.cron.entries;
    let block = frame_block(
        &format!("Cron Jobs — {} schedule(s), read-only", entries.len()),
        app,
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let height = inner.height as usize;
    let mut lines: Vec<Line> = Vec::new();
    if !app.tools.cron.loaded && app.tools.cron.rx.is_some() {
        app.scroll_max.insert(ScrollArea::ToolsBody, 0);
        frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
        return;
    }
    if entries.is_empty() {
        lines.push(Line::from(Span::styled(
            " No cron jobs found.",
            theme::muted(),
        )));
        app.scroll_max.insert(ScrollArea::ToolsBody, 0);
        frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
        return;
    }
    let view_rows = height.saturating_sub(1).max(1);
    let selected = app.tools.cron.selected.min(entries.len() - 1);
    let offset = if selected >= app.tools.cron.scroll + view_rows {
        selected + 1 - view_rows
    } else {
        app.tools.cron.scroll.min(selected)
    };
    app.scroll_max.insert(
        ScrollArea::ToolsBody,
        entries.len().saturating_sub(view_rows),
    );
    let cmd_w = width.saturating_sub(12 + 1 + 30 + 1 + 24 + 1).max(6);
    for (idx, entry) in entries.iter().enumerate().skip(offset).take(view_rows) {
        let style = if idx == selected {
            theme::selected()
        } else if entry.enabled {
            theme::base()
        } else {
            theme::muted()
        };
        app.hitmap.add(
            Rect::new(inner.x, inner.y + (lines.len() as u16), inner.width, 1),
            HitAction::CronRow(idx),
        );
        let status = if entry.enabled {
            "enabled "
        } else {
            "disabled"
        };
        let summary = crate::cronjobs::humanize(&entry.schedule);
        let text = format!(
            " {} {:<8} {:<30} {:<24} {}",
            if idx == selected { "›" } else { " " },
            status,
            trunc(&summary, 30),
            trunc(entry.raw.trim(), 24),
            trunc(&entry.command, cmd_w),
        );
        lines.push(Line::from(Span::styled(text, style)));
    }
    if let Some(entry) = entries.get(selected) {
        lines.push(Line::from(Span::styled(
            format!(" Source: {}", entry.source),
            theme::dim(),
        )));
    }
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

fn render_cleanup(frame: &mut Frame, area: Rect, app: &mut App) {
    let title = if app.dry_run {
        "Disk Cleanup [DRY-RUN]"
    } else {
        "Disk Cleanup"
    };
    let block = frame_block(title, app);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    app.scroll_max.insert(ScrollArea::ToolsBody, 0);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let height = inner.height as usize;
    let Some(plan) = &app.tools.cleanup.plan else {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " Scanning package caches, old logs, temp files, dangling images and old backups…",
                theme::muted(),
            )))
            .style(theme::base()),
            inner,
        );
        return;
    };
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled(" Selected: ", theme::muted()),
        Span::styled(
            crate::cleanup::format_size(plan.total_bytes()),
            theme::bold(),
        ),
        Span::styled(
            format!(
                "   ({} item(s); running containers, named volumes and the earliest backup are never touched)",
                plan.candidates.iter().filter(|c| c.selected).count()
            ),
            theme::muted(),
        ),
    ]));
    if let Some(msg) = &app.tools.cleanup.message {
        lines.push(Line::from(Span::styled(msg.clone(), theme::ok())));
    }
    lines.push(Line::from(Span::styled(
        "  Space toggle • a all • n none • Enter review & apply • r rescan",
        theme::dim(),
    )));
    let header_rows = lines.len();
    if plan.candidates.is_empty() {
        lines.push(Line::from(Span::styled(
            "  Nothing to clean — everything already tidy.",
            theme::muted(),
        )));
    } else {
        let view_rows = height.saturating_sub(header_rows).max(1);
        let selected = app.tools.cleanup.cursor.min(plan.candidates.len() - 1);
        let offset = if selected >= view_rows {
            selected + 1 - view_rows
        } else {
            0
        };
        for (idx, cand) in plan
            .candidates
            .iter()
            .enumerate()
            .skip(offset)
            .take(view_rows)
        {
            let mark = if cand.selected {
                app.glyphs.box_checked()
            } else {
                app.glyphs.box_unchecked()
            };
            let size = crate::cleanup::format_size(cand.size_bytes);
            let label = format!("{} {}", mark, cand.category.label());
            let value = format!("{}  {}  {}", size, cand.target, cand.detail);
            let base = crate::tui::widgets::value_line(&label, &value, width);
            let line = if idx == selected {
                let text: String = base.spans.iter().map(|s| s.content.as_ref()).collect();
                Line::from(Span::styled(text, theme::selected()))
            } else {
                base
            };
            let line_y = inner.y + lines.len() as u16;
            if lines.len() < height {
                app.hitmap.add(
                    Rect::new(inner.x, line_y, inner.width, 1),
                    HitAction::CleanupRow(idx),
                );
            }
            lines.push(line);
        }
    }
    for skip in plan.skipped.iter().take(3) {
        lines.push(Line::from(Span::styled(
            format!("  skipped: {}", trunc(skip, width.saturating_sub(12))),
            theme::dim(),
        )));
    }
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

fn render_vps(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = frame_block("VPS Diagnostics", app);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let height = inner.height as usize;
    let Some(info) = &app.tools.vps.info else {
        app.scroll_max.insert(ScrollArea::ToolsBody, 0);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                " Collecting hardware, virtualization, disk and kernel diagnostics…",
                theme::muted(),
            )))
            .style(theme::base()),
            inner,
        );
        return;
    };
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
        lines.push(crate::tui::widgets::value_line(&label, &value, width));
    }
    let max_scroll = lines.len().saturating_sub(height);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    let scroll = app.tools.vps.scroll.min(max_scroll);
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
}

fn render_audit(frame: &mut Frame, area: Rect, app: &mut App) {
    let filter = app.tools.audit.filter;
    let records = crate::audit::filter(&app.tools.audit.records, "", filter);
    let block = frame_block(
        &format!(
            "Audit Trail — {} ({} record(s))",
            filter.label(),
            records.len()
        ),
        app,
    );
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let height = inner.height as usize;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        format!(
            " {:<19} {:<14} {:<22} {:<22} {:<8} {}",
            "TIME", "CATEGORY", "ACTION", "TARGET", "STATUS", "DETAIL"
        ),
        theme::bold(),
    )));
    if records.is_empty() {
        app.scroll_max.insert(ScrollArea::ToolsBody, 0);
        lines.push(Line::from(Span::styled(
            "  No audit records yet. Changes made by temper are appended here.",
            theme::muted(),
        )));
    } else {
        let view_rows = height.saturating_sub(1).max(1);
        let max_scroll = records.len().saturating_sub(view_rows);
        app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
        let selected = app.tools.audit.selected.min(records.len() - 1);
        if app.tools.audit.scroll > max_scroll {
            app.tools.audit.scroll = max_scroll;
        }
        let offset = app.tools.audit.scroll.min(selected);
        let start = if selected >= offset + view_rows {
            selected + 1 - view_rows
        } else {
            offset
        };
        // Keep the stored offset in sync with what is drawn so the next wheel
        // tick starts from the same place instead of snapping back.
        app.tools.audit.scroll = start;
        let detail_w = width
            .saturating_sub(19 + 1 + 14 + 1 + 22 + 1 + 22 + 1 + 8 + 1)
            .max(4);
        for (idx, rec) in records.iter().enumerate().skip(start).take(view_rows) {
            let style = if idx == selected {
                theme::selected()
            } else if rec.status.eq_ignore_ascii_case("success") {
                theme::base()
            } else {
                theme::err()
            };
            let text = format!(
                " {:<19} {:<14} {:<22} {:<22} {:<8} {}",
                trunc(&rec.timestamp, 19),
                trunc(&rec.category, 14),
                trunc(&rec.action, 22),
                trunc(&rec.target, 22),
                trunc(&rec.status, 8),
                trunc(&rec.detail, detail_w),
            );
            if lines.len() < height {
                app.hitmap.add(
                    Rect::new(inner.x, inner.y + lines.len() as u16, inner.width, 1),
                    HitAction::AuditRow(idx),
                );
            }
            lines.push(Line::from(Span::styled(text, style)));
        }
    }
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.tools.active {
        None => render_menu(frame, area, app),
        Some(ToolKind::Quick) => render_quick(frame, area, app),
        Some(ToolKind::Cron) => render_cron(frame, area, app),
        Some(ToolKind::Cleanup) => render_cleanup(frame, area, app),
        Some(ToolKind::Vps) => render_vps(frame, area, app),
        Some(ToolKind::Revert) => crate::tui::views::revert::render(frame, area, app),
        Some(ToolKind::Config) => crate::tui::views::config::render(frame, area, app),
        Some(ToolKind::Audit) => render_audit(frame, area, app),
    }
}
