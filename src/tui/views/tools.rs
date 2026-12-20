// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, ToolKind, QUICK_FIELDS};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, render_action_bar};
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
    let block = frame_block("Host", app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    let width = inner.width as usize;
    let mut content: Vec<(usize, Line)> = Vec::new();
    for (idx, (_, label, _)) in QUICK_FIELDS.iter().enumerate() {
        let selected = idx == app.tools.quick.selected;
        let val = app.tools.quick.values.get(idx).cloned().unwrap_or_default();
        let row = if selected {
            crate::tui::widgets::value_lines_selected(label, &val, width)
        } else {
            crate::tui::widgets::value_lines(label, &val, width)
        };
        content.extend(row.into_iter().map(|line| (idx, line)));
    }
    let sync_idx = QUICK_FIELDS.len();
    let sync_selected = app.tools.quick.selected == sync_idx;
    let sync_row = if sync_selected {
        crate::tui::widgets::value_lines_selected("Sync clock", "run now", width)
    } else {
        crate::tui::widgets::value_lines("Sync clock", "run now", width)
    };
    content.extend(sync_row.into_iter().map(|line| (sync_idx, line)));
    let max_scroll = content.len().saturating_sub(inner.height as usize);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    let mut spans_by_entry: Vec<(usize, usize, usize)> = Vec::new();
    for (pos, (idx, _)) in content.iter().enumerate() {
        match spans_by_entry.last_mut() {
            Some(last) if last.0 == *idx => last.2 += 1,
            _ => spans_by_entry.push((*idx, pos, 1)),
        }
    }
    let selected = app.tools.quick.selected;
    if app.tools.quick.last_selected != Some(selected) {
        if let Some((_, start, h)) = spans_by_entry.iter().find(|(idx, _, _)| *idx == selected) {
            let view = inner.height as usize;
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
        let to = (entry_start + h).min(start + inner.height as usize);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    inner.x,
                    inner.y + (from - start) as u16,
                    inner.width,
                    (to - from) as u16,
                ),
                HitAction::QuickRow(idx),
            );
        }
    }
    let lines: Vec<Line> = content
        .into_iter()
        .skip(start)
        .take(inner.height as usize)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

fn render_cron(frame: &mut Frame, area: Rect, app: &mut App) {
    let entries = &app.tools.cron.entries;
    let block = frame_block(
        &format!("Cron Jobs — {} schedule(s), read-only", entries.len()),
        app,
    );
    let inner = padded_inner(&block, area);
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
    let selected = app.tools.cron.selected.min(entries.len() - 1);
    let mut content: Vec<(Option<usize>, Line)> = Vec::new();
    for (idx, entry) in entries.iter().enumerate() {
        let style = if idx == selected {
            theme::selected()
        } else if entry.enabled {
            theme::base()
        } else {
            theme::muted()
        };
        let status = if entry.enabled { "enabled" } else { "disabled" };
        let summary = crate::cronjobs::humanize(&entry.schedule);
        let text = format!(
            "{} {:<8} {}  [{}]  {}",
            if idx == selected { "›" } else { " " },
            status,
            summary,
            entry.raw.trim(),
            entry.command,
        );
        for (i, part) in crate::tui::widgets::wrap_text(&text, width.saturating_sub(2).max(1))
            .into_iter()
            .enumerate()
        {
            let text = if i == 0 { part } else { format!("  {}", part) };
            content.push((Some(idx), Line::from(Span::styled(text, style))));
        }
    }
    if let Some(entry) = entries.get(selected) {
        for part in crate::tui::widgets::wrap_text(&format!("Source: {}", entry.source), width) {
            content.push((None, Line::from(Span::styled(part, theme::dim()))));
        }
    }
    let view_rows = height;
    let max_scroll = content.len().saturating_sub(view_rows);
    let mut spans_by_entry: Vec<(usize, usize, usize)> = Vec::new();
    for (pos, (idx, _)) in content.iter().enumerate() {
        let Some(idx) = idx else { continue };
        match spans_by_entry.last_mut() {
            Some(last) if last.0 == *idx => last.2 += 1,
            _ => spans_by_entry.push((*idx, pos, 1)),
        }
    }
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
    app.tools.cron.scroll = start;
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    for (idx, entry_start, h) in spans_by_entry {
        let from = entry_start.max(start);
        let to = (entry_start + h).min(start + view_rows);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    inner.x,
                    inner.y + (from - start) as u16,
                    inner.width,
                    (to - from) as u16,
                ),
                HitAction::CronRow(idx),
            );
        }
    }
    lines.extend(
        content
            .into_iter()
            .skip(start)
            .take(view_rows)
            .map(|(_, l)| l),
    );
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

pub fn render_cleanup(frame: &mut Frame, area: Rect, app: &mut App) {
    let title = if app.dry_run {
        "Disk Cleanup [DRY-RUN]"
    } else {
        "Disk Cleanup"
    };
    let block = frame_block(title, app);
    let outer = padded_inner(&block, area);
    frame.render_widget(block, area);
    if outer.height == 0 || outer.width == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(outer);
    let inner = chunks[0];
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    let width = inner.width as usize;
    let height = inner.height as usize;
    let Some(plan) = &app.tools.cleanup.plan else {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Scanning package caches, old logs, temp files, container garbage and old backups…",
                theme::muted(),
            )))
            .style(theme::base()),
            inner,
        );
        return;
    };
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
    let header_rows = header.len();
    let mut content: Vec<(Option<usize>, Line)> = Vec::new();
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
                theme::accent(),
            )),
        ));
        for idx in items {
            let cand = &plan.candidates[idx];
            let mark = if cand.selected {
                app.glyphs.box_checked()
            } else {
                app.glyphs.box_unchecked()
            };
            let size = crate::cleanup::format_size(cand.size_bytes);
            let label = format!("{} {}", mark, cand.category.label());
            let value = format!(
                "{}  {}  {}  [{}]",
                size,
                cand.target,
                cand.detail,
                cand.recommendation.label()
            );
            let row = if idx == app.tools.cleanup.cursor {
                crate::tui::widgets::value_lines_selected(&label, &value, width)
            } else {
                crate::tui::widgets::value_lines(&label, &value, width)
            };
            content.extend(row.into_iter().map(|line| (Some(idx), line)));
        }
    }
    for skip in &plan.skipped {
        for part in crate::tui::widgets::wrap_text(&format!("skipped: {}", skip), width) {
            content.push((None, Line::from(Span::styled(part, theme::dim()))));
        }
    }
    let view_rows = height.saturating_sub(header_rows).max(1);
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
                    inner.x,
                    inner.y + header_rows as u16 + (from - start) as u16,
                    inner.width,
                    (to - from) as u16,
                ),
                HitAction::CleanupRow(idx),
            );
        }
    }
    let lines: Vec<Line> = header
        .into_iter()
        .chain(
            content
                .into_iter()
                .skip(start)
                .take(view_rows)
                .map(|(_, line)| line),
        )
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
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
}

pub fn render_vps(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = frame_block("Hardware & Kernel", app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let height = inner.height as usize;
    let Some(info) = &app.tools.vps.info else {
        app.scroll_max.insert(ScrollArea::ToolsBody, 0);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Collecting hardware, virtualization, disk and kernel diagnostics…",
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
        lines.extend(crate::tui::widgets::value_lines(&label, &value, width));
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

pub fn render_audit(frame: &mut Frame, area: Rect, app: &mut App) {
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
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let height = inner.height as usize;
    let mut content: Vec<(Option<usize>, Line)> = Vec::new();
    content.push((
        None,
        Line::from(Span::styled(
            "TIME  STATUS  CATEGORY  ACTION  TARGET  DETAIL".to_string(),
            theme::bold(),
        )),
    ));
    if records.is_empty() {
        content.push((
            None,
            Line::from(Span::styled(
                "No audit records yet. Changes made by temper are appended here.",
                theme::muted(),
            )),
        ));
    } else {
        let selected = app.tools.audit.selected.min(records.len() - 1);
        for (idx, rec) in records.iter().enumerate() {
            let style = if idx == selected {
                theme::selected()
            } else if rec.status.eq_ignore_ascii_case("success") {
                theme::base()
            } else {
                theme::err()
            };
            let text = format!(
                "{}  {}  {}  {}  {}  {}",
                rec.timestamp, rec.status, rec.category, rec.action, rec.target, rec.detail,
            );
            for (i, part) in crate::tui::widgets::wrap_text(&text, width.saturating_sub(2).max(1))
                .into_iter()
                .enumerate()
            {
                let text = if i == 0 { part } else { format!("  {}", part) };
                content.push((Some(idx), Line::from(Span::styled(text, style))));
            }
        }
    }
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
        if app.tools.audit.scroll > max_scroll {
            app.tools.audit.scroll = max_scroll;
        }
        app.tools.audit.scroll = start;
    }
    let start = app.tools.audit.scroll.min(max_scroll);
    for (idx, entry_start, h) in spans_by_entry {
        let from = entry_start.max(start);
        let to = (entry_start + h).min(start + view_rows);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    inner.x,
                    inner.y + (from - start) as u16,
                    inner.width,
                    (to - from) as u16,
                ),
                HitAction::AuditRow(idx),
            );
        }
    }
    let lines: Vec<Line> = content
        .into_iter()
        .skip(start)
        .take(view_rows)
        .map(|(_, l)| l)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.tools.active {
        None => {}
        Some(ToolKind::Quick) => render_quick(frame, area, app),
        Some(ToolKind::Cron) => render_cron(frame, area, app),
        Some(ToolKind::Cleanup) => render_cleanup(frame, area, app),
        Some(ToolKind::Vps) => render_vps(frame, area, app),
        Some(ToolKind::Users) => crate::tui::views::users::render(frame, area, app),
        Some(ToolKind::Stacks) => crate::tui::views::containers::render(frame, area, app),
        Some(ToolKind::Fail2ban) => crate::tui::views::fail2ban::render(frame, area, app),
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
