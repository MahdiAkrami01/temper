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

fn frame_block(title: &str) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border_focus())
        .style(theme::base())
        .title(Span::styled(
            format!(" {} ", title),
            crate::tui::theme::accent(),
        ))
}

fn render_menu(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = frame_block("Tools — server utilities");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let mut lines: Vec<Line> = vec![Line::from(Span::styled(
        " Safe, single-purpose utilities. Enter opens the highlighted tool; Esc returns here.",
        theme::muted(),
    ))];
    lines.push(Line::from(""));
    app.scroll_max.insert(ScrollArea::ToolsMenu, 0);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsMenu);
    for (idx, (_, name, desc)) in TOOL_ITEMS.iter().enumerate() {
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
            format!(
                " {} {:<26} {}",
                marker,
                name,
                trunc(desc, width.saturating_sub(32))
            ),
            style,
        )));
    }
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

fn render_quick(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = frame_block("Quick Host Settings — safe, backed up and audited");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.scroll_max.insert(ScrollArea::ToolsBody, 0);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let mut lines: Vec<Line> = vec![Line::from(Span::styled(
        " Each change backs up the file and records an audit entry. Enter edits the highlighted field.",
        theme::muted(),
    ))];
    lines.push(Line::from(""));
    let current = |field: &str| -> String {
        match field {
            "hostname" => crate::quick::read_hostname(),
            "hosts" => std::fs::read_to_string("/etc/hosts")
                .ok()
                .and_then(|t| {
                    crate::quick::parse_hosts(&t)
                        .into_iter()
                        .find_map(|l| match l {
                            crate::quick::HostsLine::Entry(e) if e.ip == "127.0.1.1" => {
                                Some(format!("{} {}", e.ip, e.names.join(" ")))
                            }
                            _ => None,
                        })
                })
                .unwrap_or_default(),
            "dns" => crate::quick::read_dns_servers().join(", "),
            "timezone" => std::fs::read_to_string("/etc/timezone")
                .map(|t| t.trim().to_string())
                .unwrap_or_default(),
            "password" => "(hidden)".to_string(),
            _ => "(keypress applies)".to_string(),
        }
    };
    for (idx, (field, label, desc)) in QUICK_FIELDS.iter().enumerate() {
        let selected = idx == app.tools.quick.selected;
        let style = if selected {
            theme::selected()
        } else {
            theme::base()
        };
        let val = current(field);
        let line_idx = lines.len();
        if (line_idx as u16) < inner.height {
            app.hitmap.add(
                Rect::new(inner.x, inner.y + line_idx as u16, inner.width, 1),
                HitAction::QuickRow(idx),
            );
        }
        lines.push(Line::from(Span::styled(
            format!(
                " {} {:<18} {}   [{}]",
                if selected { "▸" } else { " " },
                label,
                trunc(desc, width.saturating_sub(46)),
                trunc(&val, 32),
            ),
            style,
        )));
    }
    let sync_selected = app.tools.quick.selected == QUICK_FIELDS.len();
    let line_idx = lines.len();
    if (line_idx as u16) < inner.height {
        app.hitmap.add(
            Rect::new(inner.x, inner.y + line_idx as u16, inner.width, 1),
            HitAction::QuickRow(QUICK_FIELDS.len()),
        );
    }
    lines.push(Line::from(Span::styled(
        format!(
            " {} {:<18} Trigger immediate clock synchronisation",
            if sync_selected { "▸" } else { " " },
            "Sync clock now"
        ),
        if sync_selected {
            theme::selected()
        } else {
            theme::base()
        },
    )));
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

fn render_cron(frame: &mut Frame, area: Rect, app: &mut App) {
    let entries = &app.tools.cron.entries;
    let block = frame_block(&format!(
        "Cron Jobs — {} schedule(s), read-only",
        entries.len()
    ));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let height = inner.height as usize;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        " User crontab, /etc/crontab and /etc/cron.d with plain-English schedules.",
        theme::muted(),
    )));
    lines.push(Line::from(""));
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
    let view_rows = height.saturating_sub(3).max(1);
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
        "Disk Cleanup — [DRY-RUN] scan preview"
    } else {
        "Disk Cleanup — scan and reclaim safely"
    };
    let block = frame_block(title);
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
            let style = if idx == selected {
                theme::selected()
            } else if cand.selected {
                theme::base()
            } else {
                theme::muted()
            };
            let size = crate::cleanup::format_size(cand.size_bytes);
            let text = format!(
                " {} {:<17} {:<9} {:<44} {}",
                mark,
                cand.category.label(),
                size,
                trunc(&cand.target, 44),
                trunc(&cand.detail, width.saturating_sub(82)),
            );
            let line_y = inner.y + lines.len() as u16;
            if lines.len() < height {
                app.hitmap.add(
                    Rect::new(inner.x, line_y, inner.width, 1),
                    HitAction::CleanupRow(idx),
                );
            }
            lines.push(Line::from(Span::styled(text, style)));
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
    let block = frame_block("VPS Diagnostics — read-only host details");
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
        lines.push(Line::from(vec![
            Span::styled(format!(" {:<17}", label), theme::accent()),
            Span::styled(trunc(&value, width.saturating_sub(20)), theme::base()),
        ]));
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
    let block = frame_block(&format!(
        "Audit Trail — {} ({} record(s))",
        filter.label(),
        records.len()
    ));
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
        app.scroll_max.insert(
            ScrollArea::ToolsBody,
            records.len().saturating_sub(view_rows),
        );
        let selected = app.tools.audit.selected.min(records.len() - 1);
        let offset = app.tools.audit.scroll.min(selected);
        let start = if selected >= offset + view_rows {
            selected + 1 - view_rows
        } else {
            offset
        };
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

fn render_update(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = frame_block("Self-Update — signed GitHub release assets");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    app.scroll_max.insert(ScrollArea::ToolsBody, 0);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let st = &app.tools.update;
    let mut lines: Vec<Line> = vec![
        Line::from(vec![
            Span::styled(" Installed version  ", theme::muted()),
            Span::styled(format!("v{}", env!("CARGO_PKG_VERSION")), theme::bold()),
        ]),
        Line::from(vec![
            Span::styled(" Release channel    ", theme::muted()),
            Span::styled(
                format!("GitHub releases ({})", crate::selfupdate::REPO),
                theme::base(),
            ),
        ]),
        Line::from(vec![
            Span::styled(" Asset              ", theme::muted()),
            Span::styled(crate::selfupdate::asset_name().to_string(), theme::base()),
        ]),
        Line::from(""),
    ];
    let state_text = if st.installing {
        "Installing update (download, SHA-256 verify, atomic replace)…".to_string()
    } else if st.checking {
        "Checking GitHub for the latest release…".to_string()
    } else if let Some(latest) = &st.latest {
        format!("Update available: v{}", latest)
    } else if !st.message.is_empty() {
        st.message.clone()
    } else {
        "Press u to check for updates.".to_string()
    };
    let style = if st.latest.is_some() && !st.installing {
        theme::warn()
    } else if st.message.starts_with("Update failed") {
        theme::err()
    } else {
        theme::base()
    };
    for part in crate::tui::widgets::wrap_text(&state_text, width.saturating_sub(2)) {
        lines.push(Line::from(Span::styled(format!(" {}", part), style)));
    }
    if !st.checking && !st.installing && !st.message.is_empty() && state_text != st.message {
        lines.push(Line::from(""));
        for part in crate::tui::widgets::wrap_text(&st.message, width.saturating_sub(2)) {
            lines.push(Line::from(Span::styled(
                format!(" {}", part),
                theme::muted(),
            )));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        " u check for updates   •   U install the available update   •   r re-check",
        theme::accent(),
    )));
    lines.push(Line::from(Span::styled(
        " Updates are verified against SHA256SUMS before replacing the running binary.",
        theme::dim(),
    )));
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
        Some(ToolKind::Update) => render_update(frame, area, app),
    }
}
