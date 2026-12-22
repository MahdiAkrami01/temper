// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, render_action_bar, split_scrollbar,
    title_with_spinner, value_lines, wrap_text,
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
        .kernel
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

fn format_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1}M", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{}K", bytes / 1024)
    } else {
        format!("{}B", bytes)
    }
}

fn filter_bar(app: &App) -> Vec<Line<'static>> {
    let active = app.kernel.filter_editing || !app.kernel.filter.value().is_empty();
    if !active {
        return Vec::new();
    }
    let label = if app.kernel.filter_editing {
        "Filter (editing): "
    } else {
        "Filter: "
    };
    vec![Line::from(vec![
        Span::styled(label, theme::accent()),
        Span::styled(app.kernel.filter.value().to_string(), theme::bold()),
    ])]
}

fn render_sysctl(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = app.sysctl_rows();
    let loading = app.kernel.sysctl_rx.is_some() || app.kernel.action_rx.is_some();
    let title = title_with_spinner(app, &format!("Sysctl ({})", rows.len()), loading);
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let filter_lines = filter_bar(app);
    let (msg_lines, msg_h) = message_lines(app, width);
    let filter_h = filter_lines.len() as u16;
    let selected = app.kernel.sysctl_selected.min(rows.len().saturating_sub(1));
    let detail_lines = sysctl_detail_lines(app, &rows, selected, width);
    let detail_h = detail_lines.len() as u16;
    let chunks = Layout::vertical([
        Constraint::Length(filter_h),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(detail_h),
        Constraint::Length(msg_h),
        Constraint::Length(1),
    ])
    .split(inner);
    if filter_h > 0 {
        frame.render_widget(Paragraph::new(filter_lines).style(theme::base()), chunks[0]);
    }
    let tuned_active = !app.kernel.sysctl_active_tuned.trim().is_empty()
        && !app
            .kernel
            .sysctl_active_tuned
            .trim()
            .eq_ignore_ascii_case("none");
    let mut status_spans = vec![
        Span::styled("Drop-in: ", theme::muted()),
        Span::styled(crate::kernel::SYSCTL_FILE, theme::accent()),
        Span::styled(" | ", theme::muted()),
    ];
    if tuned_active {
        status_spans.push(Span::styled(
            format!(
                "tuned: {} ({} sysctl keys)",
                app.kernel.sysctl_active_tuned.trim(),
                app.kernel.sysctl_tuned_count
            ),
            theme::warn(),
        ));
    } else {
        status_spans.push(Span::styled("tuned: none", theme::muted()));
    }
    frame.render_widget(
        Paragraph::new(Line::from(status_spans)).style(theme::base()),
        chunks[1],
    );
    frame.render_widget(
        Paragraph::new(crate::tui::widgets::table_divider(chunks[2].width as usize))
            .style(theme::base()),
        Rect::new(chunks[2].x, chunks[2].y, chunks[2].width, 1),
    );
    let body = chunks[3];
    if rows.is_empty() {
        app.hitmap.add_scroll(body, ScrollArea::KernelSysctl);
        app.scroll_max.insert(ScrollArea::KernelSysctl, 0);
        app.kernel.sysctl_last_selected = None;
        app.kernel.sysctl_scroll = 0;
        let line = if !app.kernel.sysctl_loaded && app.kernel.sysctl_rx.is_some() {
            loading_line(app, "Reading kernel sysctl values")
        } else if !app.kernel.filter.value().trim().is_empty() {
            Line::from(Span::styled("No matching sysctl keys.", theme::muted()))
        } else {
            Line::from(Span::styled("No sysctl values loaded.", theme::muted()))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), body);
    } else {
        let columns: Vec<(&'static str, usize)> = vec![
            ("KEY", 32),
            ("LIVE", 10),
            ("PERSISTED", 10),
            ("REC", 10),
            ("OWNER", 18),
        ];
        let cells: Vec<Vec<(String, ratatui::style::Style)>> = rows
            .iter()
            .map(|row| {
                let persisted = if row.persisted.trim().is_empty() {
                    "-".to_string()
                } else {
                    row.persisted.clone()
                };
                let recommended = if row.recommended.trim().is_empty() {
                    "-".to_string()
                } else {
                    row.recommended.clone()
                };
                let has_persisted = !row.persisted.trim().is_empty();
                let (owner, owner_style) = if !row.tuned_owner.trim().is_empty() {
                    (
                        format!("tuned:{}", row.tuned_owner.trim()),
                        if row.has_tuned_conflict() {
                            theme::warn()
                        } else {
                            theme::accent()
                        },
                    )
                } else if has_persisted {
                    ("temper".to_string(), theme::ok())
                } else {
                    ("kernel".to_string(), theme::muted())
                };
                let live_style = if !row.recommended.trim().is_empty()
                    && row
                        .value
                        .trim()
                        .eq_ignore_ascii_case(row.recommended.trim())
                {
                    theme::ok()
                } else {
                    theme::base()
                };
                vec![
                    (row.key.clone(), theme::accent()),
                    (row.value.clone(), live_style),
                    (
                        persisted,
                        if has_persisted {
                            theme::base()
                        } else {
                            theme::muted()
                        },
                    ),
                    (
                        recommended,
                        if row.recommended.trim().is_empty() {
                            theme::muted()
                        } else {
                            theme::ok()
                        },
                    ),
                    (owner, owner_style),
                ]
            })
            .collect();
        let start = crate::tui::widgets::draw_table(
            frame,
            app,
            body,
            &columns,
            &cells,
            selected,
            app.kernel.sysctl_scroll,
            ScrollArea::KernelSysctl,
            Some(&|idx| HitAction::SysctlRow(idx)),
        );
        app.kernel.sysctl_scroll = start;
        if app.kernel.sysctl_last_selected != Some(selected) {
            app.kernel.sysctl_last_selected = Some(selected);
        }
    }
    frame.render_widget(
        Paragraph::new(crate::tui::widgets::table_divider(chunks[4].width as usize))
            .style(theme::base()),
        Rect::new(chunks[4].x, chunks[4].y, chunks[4].width, 1),
    );
    if detail_h > 0 {
        frame.render_widget(Paragraph::new(detail_lines).style(theme::base()), chunks[5]);
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[6]);
    }
    render_action_bar(
        frame,
        chunks[7],
        app,
        &[
            ("[/] Filter", "/"),
            ("[Enter] Edit", "Enter"),
            ("[a] Add key", "a"),
            ("[P] Presets", "P"),
            ("[r] Refresh", "r"),
        ],
    );
}

fn sysctl_detail_lines(
    app: &App,
    rows: &[crate::kernel::SysctlRow],
    selected: usize,
    width: usize,
) -> Vec<Line<'static>> {
    let Some(row) = rows.get(selected) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut meta = String::new();
    if !row.desc.trim().is_empty() {
        meta.push_str(row.desc.trim());
    }
    if !row.default_val.trim().is_empty() {
        if !meta.is_empty() {
            meta.push_str(" | ");
        }
        meta.push_str(&format!("default: {}", row.default_val.trim()));
    }
    if !row.recommended.trim().is_empty() {
        if !meta.is_empty() {
            meta.push_str(" | ");
        }
        meta.push_str(&format!("recommended: {}", row.recommended.trim()));
    }
    if !meta.is_empty() {
        for part in wrap_text(&meta, width.max(1)) {
            out.push(Line::from(Span::styled(part, theme::muted())));
        }
    }
    if row.has_tuned_conflict() {
        let warning = format!(
            "Conflict: tuned profile '{}' also manages {} while temper persists it; tuned may override this value.",
            app.kernel.sysctl_active_tuned.trim(),
            row.key
        );
        for part in wrap_text(&warning, width.max(1)) {
            out.push(Line::from(Span::styled(part, theme::warn())));
        }
    }
    out
}

fn render_modules(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = app.module_rows();
    let loading = app.kernel.modules_rx.is_some() || app.kernel.action_rx.is_some();
    let title = title_with_spinner(app, &format!("Modules ({})", rows.len()), loading);
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let filter_lines = filter_bar(app);
    let (msg_lines, msg_h) = message_lines(app, width);
    let filter_h = filter_lines.len() as u16;
    let chunks = Layout::vertical([
        Constraint::Length(filter_h),
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(inner);
    if filter_h > 0 {
        frame.render_widget(Paragraph::new(filter_lines).style(theme::base()), chunks[0]);
    }
    let body = chunks[1];
    let selected = app
        .kernel
        .modules_selected
        .min(rows.len().saturating_sub(1));
    let columns: Vec<(&'static str, usize)> = vec![("MODULE", 32), ("SIZE", 12), ("USED BY", 24)];
    let cells: Vec<Vec<(String, ratatui::style::Style)>> = rows
        .iter()
        .map(|module| {
            vec![
                (module.name.clone(), theme::accent()),
                (format_size(module.size), theme::base()),
                (
                    if module.used_by.is_empty() {
                        "-".to_string()
                    } else {
                        module.used_by.clone()
                    },
                    theme::muted(),
                ),
            ]
        })
        .collect();
    if rows.is_empty() {
        app.hitmap.add_scroll(body, ScrollArea::KernelModules);
        app.scroll_max.insert(ScrollArea::KernelModules, 0);
        let line = if !app.kernel.modules_loaded && app.kernel.modules_rx.is_some() {
            loading_line(app, "Reading loaded kernel modules")
        } else if !app.kernel.filter.value().trim().is_empty() {
            Line::from(Span::styled("No matching modules.", theme::muted()))
        } else {
            Line::from(Span::styled("No loaded kernel modules.", theme::muted()))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), body);
    } else {
        let start = crate::tui::widgets::draw_table(
            frame,
            app,
            body,
            &columns,
            &cells,
            selected,
            app.kernel.modules_scroll,
            ScrollArea::KernelModules,
            Some(&|idx| HitAction::KernelModuleRow(idx)),
        );
        app.kernel.modules_scroll = start;
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[2]);
    }
    frame.render_widget(
        Paragraph::new(crate::tui::widgets::table_divider(body.width as usize))
            .style(theme::base()),
        Rect::new(chunks[3].x, chunks[3].y, chunks[3].width, 1),
    );
    let detail = rows
        .get(selected)
        .map(|module| {
            format!(
                "Used by: {}",
                if module.used_by.is_empty() {
                    "(nothing)"
                } else {
                    module.used_by.as_str()
                }
            )
        })
        .unwrap_or_else(|| "Used by: (none)".to_string());
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(detail, theme::muted()))).style(theme::base()),
        Rect::new(chunks[4].x, chunks[4].y, chunks[4].width, 1),
    );
    render_action_bar(
        frame,
        chunks[5],
        app,
        &[
            ("[/] Filter", "/"),
            ("[l] Load module", "l"),
            ("[r] Refresh", "r"),
        ],
    );
}

fn tuned_missing_text(tuned: &str) -> bool {
    tuned.trim().is_empty()
        || tuned.to_ascii_lowercase().contains("not installed")
        || tuned.eq_ignore_ascii_case("none")
}

fn tuned_profile_display(tuned: &str) -> String {
    let trimmed = tuned.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("current active profile") {
        if let Some((_, rest)) = trimmed.split_once(':') {
            return rest.trim().to_string();
        }
    }
    trimmed.to_string()
}

fn or_default(value: &str) -> &str {
    if value.trim().is_empty() {
        "(system default)"
    } else {
        value.trim()
    }
}

fn limits_lines(app: &App, width: usize) -> (Vec<Line<'static>>, Vec<(usize, usize, usize)>) {
    let mut lines: Vec<Line> = Vec::new();
    let mut spans: Vec<(usize, usize, usize)> = Vec::new();
    let Some(snapshot) = app.kernel.limits.as_ref() else {
        lines.push(if app.kernel.limits_rx.is_some() {
            loading_line(app, "Reading limits and tuned profile")
        } else {
            Line::from(Span::styled("No limits loaded.", theme::muted()))
        });
        return (lines, spans);
    };
    let selected = app.kernel.limits_selected.min(3);
    lines.push(Line::from(Span::styled("Kernel", theme::accent())));
    let osrelease = if snapshot.osrelease.is_empty() {
        "unknown"
    } else {
        snapshot.osrelease.as_str()
    };
    lines.extend(value_lines("Kernel release", osrelease, width));
    let cmdline = if snapshot.cmdline.is_empty() {
        "(empty)"
    } else {
        snapshot.cmdline.as_str()
    };
    lines.extend(value_lines("Kernel cmdline", cmdline, width));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("Tuning", theme::accent())));
    let selected_lines =
        |label: &str, value: &str, width: usize, selected: bool| -> Vec<Line<'static>> {
            if selected {
                crate::tui::widgets::value_lines_selected(label, value, width)
            } else {
                value_lines(label, value, width)
            }
        };
    let start = lines.len();
    let bbr_value = if snapshot.bbr_active {
        "bbr (active)"
    } else {
        "cubic (BBR inactive)"
    };
    lines.extend(selected_lines(
        "TCP Congestion",
        bbr_value,
        width,
        selected == 0,
    ));
    spans.push((0, start, lines.len() - start));
    let missing = tuned_missing_text(&snapshot.tuned);
    let tuned_value = if missing {
        "not installed".to_string()
    } else {
        let profile = tuned_profile_display(&snapshot.tuned);
        let profile = if profile.trim().is_empty() {
            "none".to_string()
        } else {
            profile
        };
        let service = if snapshot.tuned_service_active {
            "active"
        } else {
            "inactive"
        };
        format!(
            "{} | {} | service {} | {} tuned sysctl keys | {} profiles available",
            profile,
            if snapshot.tuned_installed {
                "installed"
            } else {
                "not installed"
            },
            service,
            snapshot.tuned_sysctl_count,
            snapshot.tuned_available.len()
        )
    };
    let start = lines.len();
    lines.extend(selected_lines(
        "Tuned profile",
        &tuned_value,
        width,
        selected == 1,
    ));
    spans.push((1, start, lines.len() - start));
    let custom_path = if snapshot.tuned_custom_path.trim().is_empty() {
        "(none)"
    } else {
        snapshot.tuned_custom_path.trim()
    };
    let custom_state = if snapshot.tuned_custom_exists {
        "exists"
    } else {
        "not created yet"
    };
    lines.extend(value_lines(
        "Custom profile",
        &format!("{} ({})", custom_path, custom_state),
        width,
    ));
    let journald_value = format!(
        "SystemMaxUse={} | MaxRetentionSec={}",
        or_default(&snapshot.journald_max_use),
        or_default(&snapshot.journald_max_retention)
    );
    let start = lines.len();
    lines.extend(selected_lines(
        "Journald limits",
        &journald_value,
        width,
        selected == 2,
    ));
    spans.push((2, start, lines.len() - start));
    let nofile_value = format!(
        "DefaultLimitNOFILE={} | login limits={}",
        or_default(&snapshot.nofile_system),
        or_default(&snapshot.nofile_limits)
    );
    let start = lines.len();
    lines.extend(selected_lines(
        "File limits",
        &nofile_value,
        width,
        selected == 3,
    ));
    spans.push((3, start, lines.len() - start));
    if missing {
        for part in crate::tui::widgets::wrap_text(
            "tuned is not installed. Press [I] or activate this row to install it for profile-based tuning.",
            width.max(1),
        ) {
            lines.push(Line::from(Span::styled(part, theme::warn())));
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("Limits", theme::accent())));
    if snapshot.limits.is_empty() {
        lines.push(Line::from(Span::styled(
            "No limits configured.",
            theme::muted(),
        )));
    } else {
        for (label, value) in &snapshot.limits {
            lines.extend(value_lines(label, value, width));
        }
    }
    (lines, spans)
}

fn render_limits(frame: &mut Frame, area: Rect, app: &mut App) {
    let loading = app.kernel.limits_rx.is_some() || app.kernel.action_rx.is_some();
    let title = title_with_spinner(app, "Tuned & Limits", loading);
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
    let (mut lines, mut spans) = limits_lines(app, width);
    let mut content_rect = body;
    let mut track: Option<Rect> = None;
    if lines.len() > view_rows && body.width > 2 {
        let (cr, t) = split_scrollbar(body, lines.len(), view_rows);
        content_rect = cr;
        track = t;
        let reflowed = limits_lines(app, content_rect.width as usize);
        lines = reflowed.0;
        spans = reflowed.1;
    }
    let total = lines.len();
    let max_scroll = total.saturating_sub(view_rows);
    app.kernel.limits_selected = app.kernel.limits_selected.min(3);
    let selected = app.kernel.limits_selected;
    if !spans.is_empty() && app.kernel.limits_last_selected != Some(selected) {
        app.kernel.limits_scroll = selection_offset(
            &spans,
            selected,
            app.kernel.limits_scroll,
            view_rows.max(1),
            max_scroll,
        );
        app.kernel.limits_last_selected = Some(selected);
    }
    app.kernel.limits_scroll = app.kernel.limits_scroll.min(max_scroll);
    let offset = app.kernel.limits_scroll;
    app.scroll_max.insert(ScrollArea::KernelLimits, max_scroll);
    app.hitmap
        .add_scroll(content_rect, ScrollArea::KernelLimits);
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
                HitAction::KernelLimitRow(*idx),
            );
        }
    }
    let shown: Vec<Line> = lines.into_iter().skip(offset).take(view_rows).collect();
    frame.render_widget(Paragraph::new(shown).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, offset, total, view_rows);
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    let tuned_missing = app
        .kernel
        .limits
        .as_ref()
        .map(|l| tuned_missing_text(&l.tuned))
        .unwrap_or(false);
    let mut actions: Vec<(&str, &str)> = vec![("[Enter] Edit/Toggle", "Enter")];
    if tuned_missing {
        actions.push(("[I] Install tuned", "I"));
    }
    actions.push(("[r] Refresh", "r"));
    render_action_bar(frame, chunks[2], app, &actions);
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.kernel_sub {
        0 => render_sysctl(frame, area, app),
        1 => render_modules(frame, area, app),
        _ => render_limits(frame, area, app),
    }
}
