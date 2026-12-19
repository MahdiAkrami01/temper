// SPDX-License-Identifier: AGPL-3.0-or-later

pub mod input;

use crate::sys::{hostname, metrics};
use crate::tui::app::{
    App, Overlay, PackageRow, Section, SshGuardStatus, StatusKind, Tab, ToolKind,
};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::meta::{self, SettingKind};
use crate::tui::theme;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;
use std::time::{SystemTime, UNIX_EPOCH};
use unicode_width::UnicodeWidthStr;

pub fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for raw in text.lines() {
        if raw.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut count = 0usize;
        for ch in raw.chars() {
            if count >= width {
                out.push(std::mem::take(&mut current));
                count = 0;
            }
            current.push(ch);
            count += 1;
        }
        out.push(current);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// Terminal cell width of a string using the same Unicode tables ratatui uses
/// for rendering, so hitboxes and padding line up with what is on screen.
pub fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

fn truncate_width(text: &str, max: usize) -> String {
    if display_width(text) <= max {
        return text.to_string();
    }
    if max <= 1 {
        return "…".chars().take(max).collect();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = UnicodeWidthStr::width(ch.encode_utf8(&mut [0u8; 4]) as &str);
        if used + w + 1 > max {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

/// One scannable `Label ──────── Value` row. Descriptions never belong here:
/// they live in the edit / picker / inspector popup instead.
pub fn value_line(label: &str, value: &str, width: usize) -> Line<'static> {
    let width = width.max(1);
    if width < 4 {
        return Line::from(Span::styled(
            truncate_width(&format!("{} {}", label, value), width),
            theme::base(),
        ));
    }
    let label = truncate_width(label, width.saturating_sub(3));
    let label_w = display_width(&label);
    let room = width.saturating_sub(label_w + 3);
    let value = truncate_width(value, room);
    let value_w = display_width(&value);
    let fill = width.saturating_sub(label_w + value_w + 2).max(1);
    Line::from(vec![
        Span::styled(label, theme::muted()),
        Span::styled(" ", theme::border()),
        Span::styled("─".repeat(fill), theme::border()),
        Span::styled(format!(" {}", value), theme::base()),
    ])
}

pub fn render_header(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border_focus())
        .style(theme::base());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let width = inner.width as usize;
    let g = app.glyphs;
    let left = format!("{} temper v{}", g.flame(), env!("CARGO_PKG_VERSION"));
    let crumb = format!("{} › {}", app.section.group(), app.section.title());
    let preset = app.settings.preset_name.trim().to_string();
    let preset_pill = if preset.is_empty() {
        String::new()
    } else if g.utf8 {
        format!(" 🏷 {} ", preset)
    } else {
        format!(" [{}] ", preset)
    };
    // Never let a long preset name crowd out the OS/host and About actions.
    let preset_pill = truncate_width(&preset_pill, (width / 3).max(8));
    let os = app.env.os_short_label();
    let host = hostname();
    let sep = format!(" {} ", g.bullet());
    let mut right = format!("{}{}{}", os, sep, host);
    let about = " [i] About";
    let about_w = display_width(about);
    let dry = if app.dry_run { " [DRY-RUN]" } else { "" };
    let fixed_left = display_width(&left) + display_width(dry) + display_width(&crumb) + 2;
    let fixed_pill = display_width(&preset_pill);
    let pill_sep = usize::from(!preset_pill.is_empty());
    let max_right = width.saturating_sub(fixed_left + fixed_pill + pill_sep + about_w + 1);
    if display_width(&right) > max_right {
        right = truncate_width(&right, max_right);
    }
    let right_len = display_width(&right);
    let used = fixed_left + fixed_pill + pill_sep + right_len + about_w;
    let gap = width.saturating_sub(used).max(1);
    let left_style = Style::default()
        .fg(theme::ACCENT)
        .bg(theme::BG)
        .add_modifier(Modifier::BOLD);
    let mut spans = vec![Span::styled(left, left_style)];
    if app.dry_run {
        spans.push(Span::styled(
            dry,
            Style::default()
                .fg(theme::BG)
                .bg(theme::WARN)
                .add_modifier(Modifier::BOLD),
        ));
    }
    spans.push(Span::styled("  ", theme::dim()));
    spans.push(Span::styled(crumb, theme::bold()));
    if !preset_pill.is_empty() {
        spans.push(Span::styled(" ".repeat(gap.max(1)), theme::base()));
        spans.push(Span::styled(
            preset_pill,
            Style::default()
                .fg(theme::BG)
                .bg(theme::ACCENT)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(" ", theme::base()));
    } else {
        spans.push(Span::styled(" ".repeat(gap), theme::base()));
    }
    if !right.is_empty() {
        spans.push(Span::styled(right, theme::muted()));
    }
    spans.push(Span::styled(about, theme::accent()));
    let about_x = inner.x + inner.width.saturating_sub(about_w as u16);
    app.hitmap.add(
        Rect::new(about_x, inner.y, about_w as u16, 1),
        HitAction::Section(Section::About),
    );
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme::base()),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
}

fn sidebar_child_text(g: crate::tui::glyphs::Glyphs, section: Section, last: bool) -> String {
    let connector = if last {
        g.branch_last()
    } else {
        g.branch_mid()
    };
    let icon = section.icon(g.utf8);
    if icon.is_empty() {
        format!("   {} {}", connector, section.title())
    } else {
        format!("   {} {} {}", connector, icon, section.title())
    }
}

pub fn render_sidebar(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let focused = app.nav_focus == crate::tui::app::NavFocus::Sidebar;
    let title = if app.sidebar_collapsed {
        " › "
    } else {
        " ‹ "
    };
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(if focused {
            theme::border_focus()
        } else {
            theme::border()
        })
        .style(theme::base())
        .title(Span::styled(title, theme::accent()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    app.hitmap.add(
        Rect::new(area.x, area.y, area.width.min(3), 1),
        HitAction::SidebarCollapse,
    );
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let g = app.glyphs;
    let height = inner.height as usize;
    app.sidebar_view_height = height;
    if app.sidebar_collapsed {
        let sections = crate::tui::app::sidebar_sections();
        let max_scroll = sections.len().saturating_sub(height);
        app.sidebar_max_scroll = max_scroll;
        app.sidebar_scroll = app.sidebar_scroll.min(max_scroll);
        app.hitmap.add_scroll(inner, ScrollArea::Sidebar);
        let start = app.sidebar_scroll;
        let mut lines = Vec::new();
        for (i, section) in sections.iter().enumerate().skip(start).take(height) {
            let cursor =
                app.nav_focus == crate::tui::app::NavFocus::Sidebar && i == app.sidebar_cursor;
            let active = *section == app.section;
            let style = if cursor {
                theme::selected()
            } else if active {
                if app.content_focused() {
                    theme::selected()
                } else {
                    theme::accent()
                }
            } else {
                theme::muted()
            };
            let icon = section.icon(g.utf8);
            let text = if icon.is_empty() {
                section.title().chars().next().unwrap_or('?').to_string()
            } else {
                icon.to_string()
            };
            lines.push(Line::from(Span::styled(format!(" {}", text), style)));
            app.hitmap.add(
                Rect::new(inner.x, inner.y + (i - start) as u16, inner.width, 1),
                HitAction::Section(*section),
            );
        }
        frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
        return;
    }
    let rows = app.sidebar_rows();
    let max_scroll = rows.len().saturating_sub(height);
    app.sidebar_max_scroll = max_scroll;
    app.sidebar_scroll = app.sidebar_scroll.min(max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::Sidebar);
    let start = app.sidebar_scroll;
    let width = inner.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    for (row_idx, (is_group, label, section)) in rows.iter().enumerate().skip(start).take(height) {
        let y = inner.y + (row_idx - start) as u16;
        let cursor =
            app.nav_focus == crate::tui::app::NavFocus::Sidebar && row_idx == app.sidebar_cursor;
        if *is_group {
            let collapsed = app.sidebar_groups_collapsed.contains(label);
            let arrow = if collapsed {
                g.tree_closed()
            } else {
                g.tree_open()
            };
            let text = truncate_width(&format!(" {} {}", arrow, label), width);
            let style = if cursor {
                theme::selected()
            } else {
                theme::accent()
            };
            lines.push(Line::from(Span::styled(text, style)));
            app.hitmap.add(
                Rect::new(inner.x, y, inner.width, 1),
                HitAction::SidebarGroup(label),
            );
        } else if let Some(section) = section {
            let last_child = rows
                .get(row_idx + 1)
                .map(|(is_group, _, _)| *is_group)
                .unwrap_or(true);
            let text = sidebar_child_text(g, *section, last_child);
            let text = truncate_width(&text, width);
            let active = *section == app.section;
            let style = if cursor {
                theme::selected()
            } else if active {
                if app.content_focused() {
                    theme::selected()
                } else {
                    theme::accent()
                }
            } else {
                theme::base()
            };
            lines.push(Line::from(Span::styled(text, style)));
            app.hitmap.add(
                Rect::new(inner.x, y, inner.width, 1),
                HitAction::Section(*section),
            );
        }
    }
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
    if rows.len() > height && inner.width > 1 {
        let bar = g.scrollbar(start, rows.len(), height);
        frame.render_widget(
            Paragraph::new(bar).style(theme::border()),
            Rect::new(inner.x + inner.width - 1, inner.y, 1, inner.height),
        );
    }
}

struct SubTab {
    label: String,
    active: bool,
    action: HitAction,
}

fn subtab_specs(app: &App) -> Vec<SubTab> {
    match app.active_tab {
        Tab::System => ["Overview", "Health", "Processes"]
            .iter()
            .enumerate()
            .map(|(i, label)| SubTab {
                label: (*label).to_string(),
                active: app.section
                    == match i {
                        0 => Section::Dashboard,
                        1 => Section::Health,
                        _ => Section::Processes,
                    },
                action: HitAction::SystemSubview(i),
            })
            .collect(),
        Tab::Setup => vec![
            SubTab {
                label: "Modules".into(),
                active: app.setup.focus == crate::tui::app::Focus::Modules,
                action: HitAction::SetupSubtab(0),
            },
            SubTab {
                label: "Settings".into(),
                active: app.setup.focus == crate::tui::app::Focus::Tree,
                action: HitAction::SetupSubtab(1),
            },
        ],
        Tab::Services => vec![SubTab {
            label: "Systemd Units".into(),
            active: true,
            action: HitAction::Section(Section::Services),
        }],
        Tab::Network => match app.section {
            Section::Firewall => vec![SubTab {
                label: "Firewall".into(),
                active: true,
                action: HitAction::NetworkSubview(3),
            }],
            Section::Ssh => vec![SubTab {
                label: "SSH Logins".into(),
                active: true,
                action: HitAction::NetworkSubview(4),
            }],
            _ => ["Interfaces", "Ports", "Connections"]
                .iter()
                .enumerate()
                .map(|(i, label)| SubTab {
                    label: (*label).to_string(),
                    active: app.network.subview == i,
                    action: HitAction::NetworkSubview(i),
                })
                .collect(),
        },
        Tab::Logs => {
            if app.logs.sources.is_empty() {
                vec![SubTab {
                    label: "Logs".into(),
                    active: true,
                    action: HitAction::Noop,
                }]
            } else {
                app.logs
                    .sources
                    .iter()
                    .enumerate()
                    .map(|(i, src)| SubTab {
                        label: src.label(),
                        active: app.logs.source_idx == i,
                        action: HitAction::LogsSource(i),
                    })
                    .collect()
            }
        }
        Tab::Tools => {
            let label = match app.tools.active {
                None => "Menu",
                Some(ToolKind::Quick) => "Host & Time",
                Some(ToolKind::Cron) => "Cron Jobs",
                Some(ToolKind::Cleanup) => "Disk Cleanup",
                Some(ToolKind::Vps) => "VPS Diagnostics",
                Some(ToolKind::Revert) => "Revert / Uninstall",
                Some(ToolKind::Config) => "Config & Manifest",
                Some(ToolKind::Audit) => "Audit Trail",
            };
            vec![SubTab {
                label: label.into(),
                active: true,
                action: HitAction::Noop,
            }]
        }
        Tab::About => vec![SubTab {
            label: "About".into(),
            active: true,
            action: HitAction::Section(Section::About),
        }],
    }
}

/// Sub-tab bar height: a single view needs no bar at all.
pub fn subtabs_height(app: &App) -> u16 {
    if subtab_specs(app).len() > 1 {
        3
    } else {
        0
    }
}

pub fn render_subtabs(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let specs = subtab_specs(app);
    if specs.len() <= 1 {
        return;
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let g = app.glyphs;
    let sep = if g.utf8 { " │ " } else { " | " };
    let sep_w = display_width(sep);
    let mut spans: Vec<Span> = Vec::new();
    let mut col = 0usize;
    let max_cols = inner.width as usize;
    for (idx, spec) in specs.iter().enumerate() {
        if idx > 0 {
            if col + sep_w + display_width(&spec.label) > max_cols {
                break;
            }
            spans.push(Span::styled(sep, theme::dim()));
            col += sep_w;
        }
        let label = format!(" {} ", spec.label);
        let w = display_width(&label);
        if col + w > max_cols {
            let remaining = max_cols.saturating_sub(col);
            if remaining == 0 {
                break;
            }
            let shown = truncate_width(&label, remaining);
            let sw = display_width(&shown);
            app.hitmap.add(
                Rect::new(inner.x + col as u16, inner.y, sw as u16, 1),
                spec.action.clone(),
            );
            spans.push(Span::styled(
                shown,
                if spec.active {
                    Style::default()
                        .fg(theme::ACCENT)
                        .bg(theme::PANEL_BG)
                        .add_modifier(Modifier::BOLD)
                } else {
                    theme::muted()
                },
            ));
            break;
        }
        let style = if spec.active {
            Style::default()
                .fg(theme::ACCENT)
                .bg(theme::PANEL_BG)
                .add_modifier(Modifier::BOLD)
        } else {
            theme::muted()
        };
        spans.push(Span::styled(label, style));
        app.hitmap.add(
            Rect::new(inner.x + col as u16, inner.y, w as u16, 1),
            spec.action.clone(),
        );
        col += w;
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme::base()),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
}

fn footer_hints(app: &App) -> Vec<(&'static str, &'static str)> {
    match app.active_tab {
        Tab::System => vec![
            ("Ctrl+K", "Commands"),
            ("←→", "Sub-view"),
            ("↑↓", "Scroll"),
            ("r", "Refresh"),
            ("?", "Help"),
            ("q", "Quit"),
        ],
        Tab::Setup => vec![
            ("Ctrl+K", "Commands"),
            ("Space", "Toggle"),
            ("Enter", "Edit"),
            ("Tab", "Pane"),
            ("/", "Filter"),
            ("p", "Presets"),
            ("k", "Packages"),
            ("t", "Proxy targets"),
            ("r", "Run"),
            ("?", "Help"),
            ("q", "Quit"),
        ],
        Tab::Services => vec![
            ("Ctrl+K", "Commands"),
            ("↑↓", "Select"),
            ("s", "Start/Stop"),
            ("e", "Enable/Disable"),
            ("R", "Restart"),
            ("r", "Refresh"),
            ("?", "Help"),
            ("q", "Quit"),
        ],
        Tab::Network => vec![
            ("Ctrl+K", "Commands"),
            ("←→", "Section"),
            ("↑↓", "Select"),
            ("d", "Del rule"),
            ("b", "Ban IP"),
            ("p", "Firewall presets"),
            ("r", "Refresh"),
            ("?", "Help"),
            ("q", "Quit"),
        ],
        Tab::Logs => vec![
            ("Ctrl+K", "Commands"),
            ("←→", "Source"),
            ("f", "Severity"),
            ("↑↓", "Scroll"),
            ("r", "Refresh"),
            ("?", "Help"),
            ("q", "Quit"),
        ],
        Tab::Tools => match app.tools.active {
            Some(ToolKind::Cleanup) => vec![
                ("Space", "Toggle"),
                ("a", "All"),
                ("n", "None"),
                ("Enter", "Review"),
                ("r", "Rescan"),
                ("Esc", "Back"),
                ("?", "Help"),
                ("q", "Quit"),
            ],
            Some(ToolKind::Revert) => vec![
                ("Space", "Toggle"),
                ("r", "Review"),
                ("u", "Uninstall"),
                ("p", "Purge pkgs"),
                ("Esc", "Back"),
                ("?", "Help"),
                ("q", "Quit"),
            ],
            Some(ToolKind::Config) => vec![
                ("Tab", "File"),
                ("d", "Reset config"),
                ("↑↓", "Scroll"),
                ("Esc", "Back"),
                ("?", "Help"),
                ("q", "Quit"),
            ],
            Some(ToolKind::Audit) => vec![
                ("↑↓", "Select"),
                ("f", "Filter"),
                ("r", "Refresh"),
                ("Esc", "Back"),
                ("?", "Help"),
                ("q", "Quit"),
            ],
            Some(ToolKind::Vps) => vec![
                ("↑↓", "Scroll"),
                ("r", "Refresh"),
                ("Esc", "Back"),
                ("?", "Help"),
                ("q", "Quit"),
            ],
            Some(ToolKind::Quick) => vec![
                ("↑↓", "Select"),
                ("Enter", "Edit"),
                ("r", "Refresh"),
                ("Esc", "Back"),
                ("?", "Help"),
                ("q", "Quit"),
            ],
            Some(ToolKind::Cron) => vec![
                ("↑↓", "Select"),
                ("r", "Refresh"),
                ("Esc", "Back"),
                ("?", "Help"),
                ("q", "Quit"),
            ],
            _ => vec![
                ("Ctrl+K", "Commands"),
                ("↑↓", "Select"),
                ("Enter", "Open"),
                ("?", "Help"),
                ("q", "Quit"),
            ],
        },
        Tab::About => vec![
            ("Ctrl+K", "Commands"),
            ("u", "Check updates"),
            ("U", "Install update"),
            ("?", "Help"),
            ("q", "Quit"),
        ],
    }
}

fn status_style(kind: StatusKind) -> Style {
    match kind {
        StatusKind::Info => theme::accent(),
        StatusKind::Ok => theme::ok(),
        StatusKind::Warn => theme::warn(),
        StatusKind::Error => theme::err(),
    }
}

fn footer_key_parts(key: &str) -> Vec<&str> {
    match key {
        "←→" => vec!["←", "→"],
        "↑↓" => vec!["↑", "↓"],
        "PgUp/PgDn" => vec!["PgUp", "PgDn"],
        _ => vec![key],
    }
}

pub fn render_footer(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let hints = if app.runner.is_some() {
        vec![
            ("↑↓", "Scroll log"),
            ("PgUp/PgDn", "Page"),
            ("Ctrl+C", "Quit"),
        ]
    } else {
        footer_hints(app)
    };
    let width = area.width as usize;
    let mut spans: Vec<Span> = Vec::new();
    let mut col = 0usize;
    for (key, label) in hints {
        let key_text = format!("[{}]", key);
        let label_text = format!(" {}  ", label);
        let need = display_width(&key_text) + display_width(&label_text);
        if col + need > width {
            break;
        }
        let key_w = display_width(&key_text) as u16;
        let parts = footer_key_parts(key);
        let seg = key_w / parts.len().max(1) as u16;
        for (i, part) in parts.iter().enumerate() {
            let x = area.x + col as u16 + (i as u16 * seg);
            let w = if i + 1 == parts.len() {
                key_w - seg * i as u16
            } else {
                seg
            };
            app.hitmap.add(
                Rect::new(x, area.y, w, 1),
                if *part == "?" {
                    HitAction::OpenHelp
                } else {
                    HitAction::FooterKey(part.to_string())
                },
            );
        }
        spans.push(Span::styled(key_text, theme::accent()));
        spans.push(Span::styled(label_text, theme::muted()));
        col += need;
    }
    if app.runner.is_none() {
        let key_text = "[i]";
        let label_text = " About  ";
        let need = display_width(key_text) + display_width(label_text);
        if col + need <= width {
            app.hitmap.add(
                Rect::new(
                    area.x + col as u16,
                    area.y,
                    display_width(key_text) as u16,
                    1,
                ),
                HitAction::Section(Section::About),
            );
            spans.push(Span::styled(key_text, theme::accent()));
            spans.push(Span::styled(label_text, theme::muted()));
            col += need;
        }
    }
    if let Some(msg) = &app.status {
        let sep = " │ ";
        let sep_w = display_width(sep);
        let room = width.saturating_sub(col + sep_w);
        if room > 2 {
            spans.push(Span::styled(sep, theme::dim()));
            spans.push(Span::styled(
                truncate_width(&msg.text, room),
                status_style(msg.kind),
            ));
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme::base()),
        Rect::new(area.x, area.y, area.width, 1),
    );
}

fn level_style(pct: f32) -> Style {
    match metrics::level(pct) {
        2 => theme::err(),
        1 => theme::warn(),
        _ => theme::ok(),
    }
}

/// Always-visible telemetry strip: CPU, RAM, disk, load and throughput.
/// Segments are dropped on narrow terminals, with the least important first.
pub fn render_telemetry(frame: &mut Frame, area: Rect, app: &App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let g = app.glyphs;
    let snap = metrics::snapshot();
    let width = area.width as usize;
    let compact = width < 90;
    let sep = if g.utf8 { " │ " } else { " | " };
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    let push = |spans: &mut Vec<Span<'static>>, used: &mut usize, text: String, style: Style| {
        let w = display_width(&text);
        if !spans.is_empty() {
            let sep_w = display_width(sep);
            if *used + sep_w + w > width {
                return false;
            }
            spans.push(Span::styled(sep, theme::dim()));
            *used += sep_w;
        } else if w > width {
            return false;
        }
        spans.push(Span::styled(text, style));
        *used += w;
        true
    };

    let cpu = format!("CPU {} {:.0}%", metrics::bar(snap.cpu_pct, 6), snap.cpu_pct);
    let ram = if compact {
        format!("RAM {:.0}%", snap.ram_pct)
    } else if snap.ram_total_mb > 0 {
        format!(
            "RAM {:.1}/{:.1}G {:.0}%",
            snap.ram_used_mb as f64 / 1024.0,
            snap.ram_total_mb as f64 / 1024.0,
            snap.ram_pct
        )
    } else {
        format!("RAM {:.0}%", snap.ram_pct)
    };
    let disk = if compact {
        format!("Disk {:.0}%", snap.disk_pct)
    } else if snap.disk_total_gb > 0.0 {
        format!(
            "Disk {:.0}/{:.0}G {:.0}%",
            snap.disk_used_gb, snap.disk_total_gb, snap.disk_pct
        )
    } else {
        format!("Disk {:.0}%", snap.disk_pct)
    };
    let load = format!("Load {:.2}", snap.load1);
    let net = format!(
        "Net ↓{} ↑{}",
        metrics::format_rate(snap.rx_bps),
        metrics::format_rate(snap.tx_bps)
    );

    let mut ok = push(&mut spans, &mut used, cpu, level_style(snap.cpu_pct));
    if ok {
        ok = push(&mut spans, &mut used, ram, level_style(snap.ram_pct));
    }
    if ok {
        ok = push(&mut spans, &mut used, disk, level_style(snap.disk_pct));
    }
    if ok && snap.steal_pct >= 5.0 {
        let style = if snap.steal_pct > 85.0 {
            theme::err()
        } else {
            theme::warn()
        };
        ok = push(
            &mut spans,
            &mut used,
            format!("ST:{:.0}%", snap.steal_pct),
            style,
        );
    }
    if ok && !compact {
        ok = push(&mut spans, &mut used, load, theme::muted());
    }
    if ok && !compact {
        push(&mut spans, &mut used, net, theme::muted());
    }
    spans.insert(0, Span::styled(" ", theme::panel()));
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme::panel()),
        Rect::new(area.x, area.y, area.width, 1),
    );
}

pub fn render_bottom(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border())
        .style(theme::base());
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let telemetry = Rect::new(inner.x, inner.y, inner.width, 1);
    render_telemetry(frame, telemetry, app);
    if inner.height > 1 {
        // Leave the row between telemetry and hints empty: the telemetry strip
        // sits on its own panel band, the key hints on the base row below.
        let footer_y = if inner.height > 2 {
            inner.y + inner.height - 1
        } else {
            inner.y + 1
        };
        let footer = Rect::new(inner.x, footer_y, inner.width, 1);
        render_footer(frame, footer, app);
    }
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width, height)
}

fn draw_modal_block(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    border_style: Style,
    app: &mut App,
) -> Rect {
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .style(theme::panel())
        .title(Span::styled(format!(" {} ", title), theme::accent()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    // The modal body is not a backdrop: clicking it must do nothing, while a
    // click outside closes/cancels through the backdrop registered below.
    app.hitmap.add(area, HitAction::Noop);
    inner
}

fn modal_shell(_frame: &mut Frame, area: Rect, app: &mut App) -> Rect {
    app.hitmap
        .add(area, HitAction::FooterKey("Esc".to_string()));
    area
}

/// Make labelled fragments of a modal's hint line clickable. `buttons` maps
/// the exact on-screen label to the key it should synthesize.
fn register_hint_buttons(
    app: &mut App,
    inner: Rect,
    line_idx: usize,
    hint: &str,
    buttons: &[(&str, &str)],
) {
    if line_idx >= inner.height as usize {
        return;
    }
    let y = inner.y + line_idx as u16;
    for (label, key) in buttons {
        let Some(pos) = hint.find(label) else {
            continue;
        };
        let x = inner.x + display_width(&hint[..pos]) as u16;
        let w = display_width(label) as u16;
        if w > 0 && x.saturating_add(w) <= inner.x.saturating_add(inner.width) {
            app.hitmap.add(
                Rect::new(x, y, w, 1),
                HitAction::FooterKey((*key).to_string()),
            );
        }
    }
}

pub fn render_overlay(frame: &mut Frame, area: Rect, app: &mut App) {
    if app.overlay.is_none() {
        return;
    }
    modal_shell(frame, area, app);
    let Some(overlay) = app.overlay.clone() else {
        return;
    };
    match &overlay {
        Overlay::Input(modal) => render_input(frame, area, app, modal),
        Overlay::Select(modal) => render_select(frame, area, app, modal),
        Overlay::Presets(modal) => render_presets(frame, area, app, modal),
        Overlay::Plan(modal) => render_plan(frame, area, app, modal),
        Overlay::Help(modal) => render_help(frame, area, app, modal),
        Overlay::Confirm(modal) => render_confirm(frame, area, app, modal),
        Overlay::SshGuard(modal) => render_ssh_guard(frame, area, app, modal),
        Overlay::Packages(modal) => render_packages(frame, area, app, modal),
        Overlay::Checklist(modal) => render_checklist(frame, area, app, modal),
        Overlay::Commands(modal) => render_commands(frame, area, app, modal),
    }
}

fn render_input(frame: &mut Frame, area: Rect, app: &mut App, modal: &crate::tui::app::InputModal) {
    let width = area.width.saturating_sub(8).min(88).max(area.width.min(44));
    let inner_w = width.saturating_sub(2).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    for line in wrap_text(&modal.prompt, inner_w).into_iter().take(3) {
        lines.push(Line::from(Span::styled(line, theme::muted())));
    }
    if let Some(env) = &modal.env {
        let default = modal.default.as_deref().unwrap_or("");
        lines.push(Line::from(Span::styled(
            format!("Env: {}  •  Default: {}", env, default),
            theme::dim(),
        )));
    }
    if let Some(hint) = &modal.hint {
        if !hint.is_empty() {
            lines.push(Line::from(Span::styled(hint.clone(), theme::dim())));
        }
    }
    lines.push(Line::from(""));
    let text_w = inner_w.saturating_sub(2).max(4);
    for (idx, vis) in modal
        .input
        .visible_lines(text_w, modal.masked)
        .iter()
        .enumerate()
    {
        if !modal.multiline && idx > 0 {
            break;
        }
        let prefix = "> ";
        let mut spans = vec![Span::styled(prefix, theme::accent())];
        spans.push(Span::styled(vis.before.clone(), theme::bold()));
        if vis.active {
            spans.push(Span::styled(
                vis.cursor.clone(),
                Style::default()
                    .fg(theme::BG)
                    .bg(theme::ACCENT)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(vis.after.clone(), theme::bold()));
        } else {
            spans.push(Span::styled(vis.after.clone(), theme::bold()));
        }
        lines.push(Line::from(spans));
    }
    lines.push(Line::from(""));
    let hint = "Enter save • Esc cancel • ←→/Home/End • Ctrl+A/E/U/K/W • Ctrl+←→ word";
    let hint_idx = lines.len();
    lines.push(Line::from(Span::styled(hint, theme::dim())));
    let height = ((lines.len() as u16) + 2).max(10).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, &modal.title, theme::border_focus(), app);
    register_hint_buttons(
        app,
        inner,
        hint_idx,
        hint,
        &[("Enter save", "Enter"), ("Esc cancel", "Esc")],
    );
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn render_select(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::SelectModal,
) {
    let SettingKind::Enum(options) = modal.meta.kind else {
        return;
    };
    let default = meta::default_value(modal.meta);
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(52), area.width.min(84));
    let inner_w = width.saturating_sub(4).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    for wrapped in wrap_text(modal.meta.desc, inner_w) {
        lines.push(Line::from(Span::styled(
            format!(" {}", wrapped),
            theme::muted(),
        )));
    }
    lines.push(Line::from(""));
    let mut option_rows: Vec<(usize, usize, usize)> = Vec::new();
    for (idx, opt) in options.iter().enumerate() {
        let selected = idx == modal.selected;
        let radio = if selected {
            app.glyphs.radio_selected()
        } else {
            app.glyphs.radio_unselected()
        };
        let default_tag = if opt.value.eq_ignore_ascii_case(&default) {
            " (default)"
        } else {
            ""
        };
        let line_idx = lines.len();
        let text = format!(" {} {}{}", radio, opt.label, default_tag);
        let style = if selected {
            theme::selected()
        } else {
            theme::base()
        };
        lines.push(Line::from(Span::styled(text, style)));
        let desc_lines = wrap_text(opt.desc, inner_w.saturating_sub(4));
        for wrapped in &desc_lines {
            lines.push(Line::from(Span::styled(
                format!("    {}", wrapped),
                theme::muted(),
            )));
        }
        let count = 1 + desc_lines.len();
        option_rows.push((idx, line_idx, count));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!(" Env: {}  •  Default: {}", modal.meta.env, default),
        theme::muted(),
    )));
    let hint = "↑↓/click choose • Enter select • Esc cancel";
    let hint_idx = lines.len();
    lines.push(Line::from(Span::styled(hint, theme::dim())));
    let height = ((lines.len() as u16) + 2).max(10).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, &modal.title, theme::border_focus(), app);
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.scroll_max.insert(ScrollArea::SelectList, max_scroll);
    let scroll = modal.scroll.min(max_scroll);
    register_hint_buttons(
        app,
        inner,
        hint_idx.saturating_sub(scroll),
        hint,
        &[("Enter select", "Enter"), ("Esc cancel", "Esc")],
    );
    let shown: Vec<Line> = lines.into_iter().skip(scroll).collect();
    app.hitmap.add_scroll(inner, ScrollArea::SelectList);
    for (idx, line_idx, count) in option_rows {
        if line_idx + count > scroll && line_idx < scroll + inner.height as usize {
            let rel = line_idx.saturating_sub(scroll);
            app.hitmap.add(
                Rect::new(
                    inner.x,
                    inner.y + rel as u16,
                    inner.width,
                    (count as u16).min(inner.height.saturating_sub(rel as u16)),
                ),
                HitAction::SelectOption(idx),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(shown)
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn render_presets(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::PresetModal,
) {
    let width = area
        .width
        .saturating_sub(10)
        .clamp(area.width.min(56), area.width.min(84));
    let inner_w = width.saturating_sub(4).max(1) as usize;
    let mut lines: Vec<Line> = vec![Line::from(Span::styled(
        " Choose a quick starting point for the selected modules and safe overrides.",
        theme::muted(),
    ))];
    lines.push(Line::from(""));
    let mut offsets = Vec::new();
    for (idx, preset) in meta::PRESETS.iter().enumerate() {
        let selected = idx == modal.selected;
        let radio = if selected {
            app.glyphs.radio_selected()
        } else {
            app.glyphs.radio_unselected()
        };
        let style = if selected {
            theme::selected()
        } else {
            theme::bold()
        };
        offsets.push((idx, lines.len()));
        lines.push(Line::from(vec![
            Span::styled(format!(" {} ", radio), style),
            Span::styled(preset.name, style),
        ]));
        for wrapped in wrap_text(preset.desc, inner_w.saturating_sub(4)) {
            lines.push(Line::from(Span::styled(
                format!("    {}", wrapped),
                theme::muted(),
            )));
        }
    }
    let hint = "↑↓/click choose • Enter apply • Esc cancel";
    let hint_idx = lines.len();
    lines.push(Line::from(Span::styled(hint, theme::dim())));
    let height = ((lines.len() as u16) + 2).max(10).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, "Presets", theme::border_focus(), app);
    register_hint_buttons(
        app,
        inner,
        hint_idx,
        hint,
        &[("Enter apply", "Enter"), ("Esc cancel", "Esc")],
    );
    app.hitmap.add_scroll(inner, ScrollArea::PresetsList);
    app.scroll_max.insert(ScrollArea::PresetsList, 0);
    for (idx, line) in offsets {
        if (line as u16) < inner.height {
            app.hitmap.add(
                Rect::new(inner.x, inner.y + line as u16, inner.width, 1),
                HitAction::PresetOption(idx),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn render_plan(frame: &mut Frame, area: Rect, app: &mut App, modal: &crate::tui::app::PlanModal) {
    let width = area
        .width
        .saturating_sub(6)
        .clamp(area.width.min(60), area.width.min(104));
    let height = area.height.saturating_sub(4).max(10);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let inner = draw_modal_block(
        frame,
        modal_rect,
        "Review & Confirm Plan",
        theme::border_focus(),
        app,
    );
    let inner_w = inner.width.saturating_sub(1).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    for raw in app.plan_text().lines() {
        let style = if raw.starts_with("[x]") {
            theme::ok()
        } else if raw.starts_with("[ ]") {
            theme::dim()
        } else if raw.starts_with("Nothing has been changed") {
            theme::warn()
        } else if raw.starts_with("OS:") || raw.starts_with("Virtualization:") {
            theme::bold()
        } else if raw.starts_with("  ") {
            theme::muted()
        } else {
            theme::base()
        };
        for wrapped in wrap_text(raw, inner_w) {
            lines.push(Line::from(Span::styled(wrapped, style)));
        }
    }
    lines.push(Line::from(""));
    let hint = "Enter/y Run  •  Esc/b Back  •  ↑↓/PgUp/PgDn Scroll";
    let hint_idx = lines.len();
    lines.push(Line::from(Span::styled(hint, theme::accent())));
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::Modal);
    let scroll = modal.scroll.min(max_scroll) as u16;
    register_hint_buttons(
        app,
        inner,
        hint_idx.saturating_sub(scroll as usize),
        hint,
        &[("Enter/y Run", "Enter"), ("Esc/b Back", "Esc")],
    );
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::panel())
            .scroll((scroll, 0)),
        inner,
    );
}

fn render_help(frame: &mut Frame, area: Rect, app: &mut App, modal: &crate::tui::app::HelpModal) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(56), area.width.min(88));
    let height = area.height.saturating_sub(4).max(12);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let inner = draw_modal_block(
        frame,
        modal_rect,
        "Keybindings Help",
        theme::border_focus(),
        app,
    );
    let lines_data = [
        "GLOBAL",
        "  Ctrl+K          Open the command palette",
        "  Ctrl+B          Collapse / expand the sidebar",
        "  F2 / Shift+Tab  Focus the sidebar (Enter / → / Tab returns to content)",
        "  F1 / i          Open About (version, paths, update check)",
        "  1..7            Switch top-level views (System, Setup, Services, Network, Logs, Tools, About)",
        "  [ / ]           Previous / next top-level view",
        "  ?               Open this help overlay",
        "  q / Esc         Quit (while not editing a field or filter)",
        "  Mouse           Click sidebar sections, sub-tabs, checkboxes, keycap hints; wheel scrolls the pane under the cursor",
        "",
        "SETUP — MODULE LIST",
        "  ↑ / ↓           Move between modules",
        "  Space           Select / deselect the highlighted module",
        "  Enter / Tab     Move focus to the settings tree",
        "  /               Filter modules or settings by name / env var",
        "  p               Open Presets modal",
        "  k               Packages checklist (TEMPER_PACKAGES)",
        "  t               Proxy Targets checklist (when on the proxy module)",
        "  a / n           Select all / no modules",
        "",
        "SETUP — SETTINGS TREE",
        "  ↑ / ↓           Move between settings and groups",
        "  Space           Toggle bool, cycle enum inline, edit text",
        "  Enter           Toggle bool, open Enum picker, edit text",
        "  ← / → / c       ← collapses an open group, or moves focus left when closed",
        "                  → expands a collapsed group",
        "  Backspace / d   Reset highlighted field to default",
        "  R               Reset current module to defaults (with confirm)",
        "  r               Review & Confirm Plan, then run",
        "  o / f           Proxy module: apply proxy ON / OFF immediately",
        "  Tab             Return focus to the module list",
        "  Esc             Clear filter, or return focus to modules",
        "",
        "SELECT / TEXT MODALS",
        "  ↑ / ↓ / ← / →   Choose an enum option",
        "  Enter           Save value / confirm selection",
        "  Esc             Cancel",
        "  Ctrl+A/E/U/K/W  Home / End / kill line / kill word",
        "  Ctrl+←/→        Word movement",
        "  Paste           Bracketed paste is supported (multiline keys kept)",
        "",
        "SYSTEM / SERVICES / NETWORK / LOGS",
        "  System: ←/→ cycle Overview / Health / Processes, r refresh",
        "  Services: ↑↓ select, s start/stop, e enable/disable, R restart, r refresh",
        "  Network: ←/→ cycle Interfaces / Ports / Connections / Firewall / SSH",
        "           d delete selected firewall rule, b ban selected remote IP",
        "           p firewall presets checklist (Firewall sub-view)",
        "  Logs: ←/→ source, f severity filter, r refresh, ↑↓ scroll",
        "",
        "TOOLS / ABOUT",
        "  Sidebar: F2 focuses it; ↑↓ move, Space/←/→ collapse or expand, Enter opens",
        "  Host & Time: ↑↓ select, Enter edit, r refresh values",
        "  Cron Jobs: ↑↓ select, r refresh (read-only)",
        "  Disk Cleanup: Space toggle, a/n all/none, Enter review, r rescan",
        "  VPS Diagnostics: ↑↓ scroll, r refresh (read-only)",
        "  Revert: ↑↓ item, Space toggle, p purge packages, r review, u full uninstall",
        "  Config & Manifest: Tab switch file, d reset saved config",
        "  Audit Trail: ↑↓ select, f filter, r refresh",
        "  About: u check for updates, U install available update",
        "",
        "SSH VERIFICATION COUNTDOWN",
        "  Enter / y       Confirm the new SSH login manually and disarm guard",
        "  r               Roll back SSH configuration immediately",
        "  Second session  Any new successful SSH login auto-disarms the guard",
    ];
    let mut lines: Vec<Line> = Vec::new();
    for raw in lines_data {
        let style = if raw
            .chars()
            .next()
            .map(|c| c.is_uppercase())
            .unwrap_or(false)
            && !raw.starts_with(' ')
        {
            theme::accent()
        } else if raw.is_empty() {
            theme::dim()
        } else {
            theme::base()
        };
        lines.push(Line::from(Span::styled(raw, style)));
    }
    let hint = "Esc / ? close help • ↑↓ scroll";
    let hint_idx = lines.len();
    lines.push(Line::from(Span::styled(hint, theme::dim())));
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::Modal);
    let scroll = modal.scroll.min(max_scroll) as u16;
    register_hint_buttons(
        app,
        inner,
        hint_idx.saturating_sub(scroll as usize),
        hint,
        &[("Esc / ? close help", "Esc")],
    );
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::panel())
            .scroll((scroll, 0))
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn render_confirm(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::ConfirmModal,
) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(50), area.width.min(80));
    let inner_w = width.saturating_sub(4).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    for raw in &modal.lines {
        for wrapped in wrap_text(raw, inner_w) {
            lines.push(Line::from(Span::styled(wrapped, theme::base())));
        }
    }
    lines.push(Line::from(""));
    let hint = "[y / Enter] Confirm    [n / Esc] Cancel";
    let hint_idx = lines.len();
    lines.push(Line::from(Span::styled(hint, theme::accent())));
    let height = ((lines.len() as u16) + 2).max(8).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, &modal.title, theme::border_focus(), app);
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::Modal);
    let scroll = modal.scroll.min(max_scroll) as u16;
    register_hint_buttons(
        app,
        inner,
        hint_idx.saturating_sub(scroll as usize),
        hint,
        &[
            ("[y / Enter] Confirm", "Enter"),
            ("[n / Esc] Cancel", "Esc"),
        ],
    );
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::panel())
            .scroll((scroll, 0)),
        inner,
    );
}

fn render_ssh_guard(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::SshGuardModal,
) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(56), area.width.min(78));
    let border_style = match modal.status {
        SshGuardStatus::Active => theme::warn(),
        SshGuardStatus::ConfirmedAuto | SshGuardStatus::ConfirmedManual => theme::ok(),
        SshGuardStatus::RolledBack => theme::err(),
    };
    let title = match modal.status {
        SshGuardStatus::Active => "SSH Verification Required",
        SshGuardStatus::ConfirmedAuto => "SSH Verified — Guard Disarmed",
        SshGuardStatus::ConfirmedManual => "SSH Confirmed — Guard Disarmed",
        SshGuardStatus::RolledBack => "SSH Configuration Rolled Back",
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let remaining = modal.deadline_epoch.saturating_sub(now);
    let mm = remaining / 60;
    let ss = remaining % 60;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled(" New SSH port: ", theme::muted()),
        Span::styled(modal.port.clone(), theme::bold()),
        Span::styled("    User: ", theme::muted()),
        Span::styled(modal.user.clone(), theme::bold()),
    ]));
    lines.push(Line::from(""));
    let hint_idx: Option<usize>;
    match modal.status {
        SshGuardStatus::Active => {
            lines.push(Line::from(Span::styled(
                format!(" ⏱  Rollback in {:02}:{:02}", mm, ss),
                Style::default()
                    .fg(theme::WARN)
                    .add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(Span::styled(
                " Log in from a second terminal now to verify the new SSH port.",
                theme::base(),
            )));
            lines.push(Line::from(Span::styled(
                " A successful login disarms the guard automatically (green).",
                theme::muted(),
            )));
            lines.push(Line::from(Span::styled(
                " If no login is verified before 00:00, the old SSH config is restored.",
                theme::muted(),
            )));
            lines.push(Line::from(""));
            hint_idx = Some(lines.len());
            lines.push(Line::from(Span::styled(
                "[Enter / y] Confirm manually    [r] Rollback now",
                theme::accent(),
            )));
        }
        SshGuardStatus::ConfirmedAuto | SshGuardStatus::ConfirmedManual => {
            lines.push(Line::from(Span::styled(
                format!(" {}", modal.message),
                theme::ok(),
            )));
            lines.push(Line::from(Span::styled(
                " The temporary watchdog, timer/cron job and confirm binary were removed.",
                theme::muted(),
            )));
            lines.push(Line::from(""));
            hint_idx = Some(lines.len());
            lines.push(Line::from(Span::styled(
                " Press Enter to continue",
                theme::dim(),
            )));
        }
        SshGuardStatus::RolledBack => {
            lines.push(Line::from(Span::styled(
                format!(" {}", modal.message),
                theme::err(),
            )));
            lines.push(Line::from(Span::styled(
                " The previous SSH configuration was restored and the old port reopened.",
                theme::muted(),
            )));
            hint_idx = Some(lines.len());
            lines.push(Line::from(Span::styled(
                " Press Enter to continue",
                theme::dim(),
            )));
        }
    }
    let height = ((lines.len() as u16) + 2).max(11).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, title, border_style, app);
    if let Some(idx) = hint_idx {
        match modal.status {
            SshGuardStatus::Active => register_hint_buttons(
                app,
                inner,
                idx,
                "[Enter / y] Confirm manually    [r] Rollback now",
                &[
                    ("[Enter / y] Confirm manually", "Enter"),
                    ("[r] Rollback now", "r"),
                ],
            ),
            _ => register_hint_buttons(
                app,
                inner,
                idx,
                " Press Enter to continue",
                &[("Press Enter to continue", "Enter")],
            ),
        }
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn render_packages(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::PackagesModal,
) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(54), area.width.min(92));
    let height = area.height.saturating_sub(2).max(12);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let inner = draw_modal_block(
        frame,
        modal_rect,
        "Packages — checkbox tree (TEMPER_PACKAGES)",
        theme::border_focus(),
        app,
    );
    let inner_w = inner.width.saturating_sub(1).max(1) as usize;
    let rows = modal.rows();
    let visible = inner.height.saturating_sub(3) as usize;
    let max_scroll = rows.len().saturating_sub(visible);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.scroll_max.insert(ScrollArea::PackageList, max_scroll);
    let offset = if modal.cursor >= visible {
        modal.cursor + 1 - visible
    } else {
        0
    }
    .min(max_scroll);
    let g = app.glyphs;
    let mut lines: Vec<Line> = Vec::new();
    let mut line_rows: Vec<(usize, bool)> = Vec::new();
    for (idx, row) in rows.iter().enumerate().skip(offset).take(visible) {
        let focused = idx == modal.cursor;
        let is_add_custom = matches!(row, PackageRow::AddCustom);
        if is_add_custom && modal.adding_custom {
            let mut spans = vec![Span::styled(
                "   + Add custom package: ",
                if focused {
                    theme::selected()
                } else {
                    theme::accent()
                },
            )];
            let vis = modal
                .new_custom
                .visible_lines(inner_w.saturating_sub(29).max(4), false);
            if let Some(line) = vis.first() {
                spans.push(Span::styled(line.before.clone(), theme::bold()));
                spans.push(Span::styled(
                    line.cursor.clone(),
                    Style::default()
                        .fg(theme::BG)
                        .bg(theme::ACCENT)
                        .add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::styled(line.after.clone(), theme::bold()));
            }
            lines.push(Line::from(spans));
            line_rows.push((idx, true));
            continue;
        }
        let (text, style) = match row {
            PackageRow::Group(gi) => {
                let group = &crate::pkglist::GROUPS[*gi];
                let selected_n = group.selected_count(&modal.selected);
                let installed_n = group
                    .items
                    .iter()
                    .filter(|i| modal.installed.contains(i.name))
                    .count();
                let all_on = group.items.iter().all(|i| modal.selected.contains(i.name));
                let mark = if all_on {
                    g.box_checked()
                } else {
                    g.box_unchecked()
                };
                (
                    format!(
                        " {} {} {}  ({}/{} selected, {} installed)",
                        g.tree_open(),
                        mark,
                        group.title,
                        selected_n,
                        group.items.len(),
                        installed_n
                    ),
                    if focused {
                        theme::selected()
                    } else {
                        theme::accent()
                    },
                )
            }
            PackageRow::Item(gi, ii) => {
                let group = &crate::pkglist::GROUPS[*gi];
                let item = &group.items[*ii];
                let on = modal.selected.contains(item.name);
                let installed = modal.installed.contains(item.name);
                let mark = if on {
                    g.box_checked()
                } else {
                    g.box_unchecked()
                };
                let badge = if installed { "  [installed]" } else { "" };
                let connector = if ii + 1 == group.items.len() {
                    g.branch_last()
                } else {
                    g.branch_mid()
                };
                let text = format!(
                    "   {} {} {:<16} {}{}",
                    connector, mark, item.name, item.label, badge
                );
                let style = if focused {
                    theme::selected()
                } else if on {
                    theme::base()
                } else {
                    theme::muted()
                };
                (text, style)
            }
            PackageRow::AddCustom => {
                let text = if modal.adding_custom {
                    format!("   + Add custom package: {}", modal.new_custom.value())
                } else {
                    "   + Add custom package…".to_string()
                };
                (
                    text,
                    if focused {
                        theme::selected()
                    } else {
                        theme::accent()
                    },
                )
            }
            PackageRow::Custom(name) => {
                let more = rows
                    .get(idx + 1)
                    .map(|r| matches!(r, PackageRow::Custom(_)))
                    .unwrap_or(false);
                let connector = if more {
                    g.branch_mid()
                } else {
                    g.branch_last()
                };
                let text = format!(
                    "   {} {} {}  [custom]  (d remove)",
                    connector,
                    g.box_checked(),
                    name
                );
                (
                    text,
                    if focused {
                        theme::selected()
                    } else {
                        theme::warn()
                    },
                )
            }
        };
        let text = truncate_width(&text, inner_w);
        lines.push(Line::from(Span::styled(text, style)));
        line_rows.push((idx, is_add_custom));
    }
    let body = Rect::new(
        inner.x,
        inner.y,
        inner.width,
        inner.height.saturating_sub(2),
    );
    app.hitmap.add_scroll(body, ScrollArea::PackageList);
    for (line_y, (row_idx, add_custom)) in line_rows.iter().enumerate() {
        if (line_y as u16) < body.height {
            app.hitmap.add(
                Rect::new(inner.x, inner.y + line_y as u16, inner.width, 1),
                if *add_custom {
                    HitAction::PackageAddCustom
                } else {
                    HitAction::PackageRow(*row_idx)
                },
            );
        }
    }
    frame.render_widget(Paragraph::new(lines).style(theme::panel()), body);
    let hint = Rect::new(
        inner.x,
        inner.y + inner.height.saturating_sub(2),
        inner.width,
        2,
    );
    let hint_text = if modal.adding_custom {
        "Type package name • Enter add • Esc cancel"
    } else {
        "Space/click toggle • a all • n none • d remove custom • Space on + Add custom • Enter save • Esc cancel"
    };
    register_hint_buttons(
        app,
        inner,
        inner.height.saturating_sub(2) as usize,
        hint_text,
        if modal.adding_custom {
            &[("Enter add", "Enter"), ("Esc cancel", "Esc")]
        } else {
            &[("Enter save", "Enter"), ("Esc cancel", "Esc")]
        },
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(hint_text, theme::dim())))
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        hint,
    );
}

fn render_checklist(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::ChecklistModal,
) {
    let entries = modal.entries(&app.settings);
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(54), area.width.min(92));
    let height = area.height.saturating_sub(2).max(12);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let inner = draw_modal_block(frame, modal_rect, modal.title(), theme::border_focus(), app);
    let inner_w = inner.width.saturating_sub(1).max(1) as usize;
    let visible = inner.height.saturating_sub(4) as usize;
    let max_scroll = entries.len().saturating_sub(visible);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.scroll_max.insert(ScrollArea::ChecklistList, max_scroll);
    let offset = if modal.cursor >= visible {
        modal.cursor + 1 - visible
    } else {
        0
    }
    .min(max_scroll);
    let g = app.glyphs;
    let mut lines: Vec<Line> = Vec::new();
    for (idx, entry) in entries.iter().enumerate().skip(offset).take(visible) {
        let focused = idx == modal.cursor;
        let mark = if entry.checked {
            g.box_checked()
        } else {
            g.box_unchecked()
        };
        let text = format!(
            " {} {:<20} {}",
            mark,
            truncate_width(&entry.label, 20),
            truncate_width(&entry.detail, inner_w.saturating_sub(28))
        );
        let style = if focused {
            theme::selected()
        } else if entry.checked {
            theme::ok()
        } else {
            theme::base()
        };
        lines.push(Line::from(Span::styled(
            truncate_width(&text, inner_w),
            style,
        )));
    }
    let list_h = visible.min(inner.height.saturating_sub(4) as usize) as u16;
    for (i, _) in entries
        .iter()
        .enumerate()
        .skip(offset)
        .take(visible)
        .enumerate()
    {
        let y = inner.y + i as u16;
        if i < list_h as usize {
            app.hitmap.add(
                Rect::new(inner.x, y, inner.width, 1),
                HitAction::ChecklistRow(offset + i),
            );
        }
    }
    let list_rect = Rect::new(inner.x, inner.y, inner.width, list_h);
    app.hitmap.add_scroll(list_rect, ScrollArea::ChecklistList);
    frame.render_widget(Paragraph::new(lines).style(theme::panel()), list_rect);
    if let Some(entry) = entries.get(modal.cursor) {
        let desc_y = inner.y + inner.height.saturating_sub(3);
        let desc = format!(" {} — {}", entry.label, entry.desc);
        let desc_w = inner.width.saturating_sub(1) as usize;
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate_width(&desc, desc_w),
                theme::bold(),
            )))
            .style(theme::panel()),
            Rect::new(inner.x, desc_y, inner.width, 1),
        );
    }
    let hint = Rect::new(
        inner.x,
        inner.y + inner.height.saturating_sub(1),
        inner.width,
        1,
    );
    let hint_text = "Space/Enter/click toggle • ↑↓ choose • Esc close";
    register_hint_buttons(
        app,
        inner,
        inner.height.saturating_sub(1) as usize,
        hint_text,
        &[("Esc close", "Esc")],
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(hint_text, theme::dim()))).style(theme::panel()),
        hint,
    );
}

fn render_commands(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::CommandModal,
) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(56), area.width.min(92));
    let height = area.height.saturating_sub(4).max(12);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let inner = draw_modal_block(
        frame,
        modal_rect,
        "Command Palette — Ctrl+K",
        theme::border_focus(),
        app,
    );
    app.hitmap.add_scroll(inner, ScrollArea::CommandList);
    let inner_w = inner.width.saturating_sub(2).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    let query_w = inner_w.saturating_sub(2).max(4);
    let vis = modal.query.visible_lines(query_w, false);
    if let Some(line) = vis.first() {
        let mut spans = vec![Span::styled(" > ", theme::accent())];
        spans.push(Span::styled(line.before.clone(), theme::bold()));
        spans.push(Span::styled(
            line.cursor.clone(),
            Style::default()
                .fg(theme::BG)
                .bg(theme::ACCENT)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(line.after.clone(), theme::bold()));
        lines.push(Line::from(spans));
    }
    lines.push(Line::from(Span::styled(
        "─".repeat(inner_w),
        theme::border(),
    )));
    let filtered = modal.filtered();
    let visible = inner.height.saturating_sub(4) as usize;
    let max_scroll = filtered.len().saturating_sub(visible);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.scroll_max.insert(ScrollArea::CommandList, max_scroll);
    let offset = if modal.selected >= visible {
        modal.selected + 1 - visible
    } else {
        0
    }
    .min(max_scroll);
    let mut hit_rows = Vec::new();
    for (idx, cmd) in filtered.iter().enumerate().skip(offset).take(visible) {
        let selected = idx == modal.selected;
        let style = if selected {
            theme::selected()
        } else {
            theme::base()
        };
        let text = format!(
            " {:<38} {:<10} {}",
            truncate_width(&cmd.label(), 38),
            cmd.hint(),
            truncate_width(cmd.desc(), inner_w.saturating_sub(52))
        );
        lines.push(Line::from(Span::styled(
            truncate_width(&text, inner_w),
            style,
        )));
        hit_rows.push((idx, lines.len() - 1));
    }
    if filtered.is_empty() {
        lines.push(Line::from(Span::styled(
            " No matching commands",
            theme::muted(),
        )));
    }
    let hint = "Type to filter • ↑↓ choose • Enter run • Esc close";
    let hint_idx = lines.len();
    lines.push(Line::from(Span::styled(hint, theme::dim())));
    register_hint_buttons(
        app,
        inner,
        hint_idx,
        hint,
        &[("Enter run", "Enter"), ("Esc close", "Esc")],
    );
    for (idx, line_y) in hit_rows {
        if (line_y as u16) < inner.height {
            app.hitmap.add(
                Rect::new(inner.x, inner.y + line_y as u16, inner.width, 1),
                HitAction::CommandRow(idx),
            );
        }
    }
    frame.render_widget(Paragraph::new(lines).style(theme::panel()), inner);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::{Command, NavFocus};
    use crate::tui::glyphs::Glyphs;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn test_app() -> App {
        let ctx = crate::sys::Ctx::new(crate::config::Settings::default(), false, true, false);
        App::new(
            ctx,
            crate::tui::TuiOptions {
                dry_run: true,
                verbose: false,
                no_state: true,
                state_loaded: false,
                config_set_proxy_url: false,
            },
        )
    }

    fn line_text(line: &Line) -> String {
        line.spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>()
    }

    fn line_width(line: &Line) -> usize {
        line.spans
            .iter()
            .map(|s| display_width(s.content.as_ref()))
            .sum()
    }

    #[test]
    fn display_width_handles_wide_glyphs() {
        assert_eq!(display_width("abc"), 3);
        assert!(display_width("🔥 temper") > "🔥 temper".chars().count());
        assert_eq!(truncate_width("abcdef", 4), "abc…");
    }

    #[test]
    fn value_rows_are_label_then_value_at_fixed_width() {
        for width in [20usize, 40, 80] {
            let line = value_line("Hostname", "web-01", width);
            assert_eq!(line_width(&line), width);
            let text = line_text(&line);
            assert!(text.starts_with("Hostname"), "{text}");
            assert!(text.ends_with("web-01"), "{text}");
            assert!(text.contains('─'), "{text}");
        }
        // An over-long label/value pair truncates inside the row.
        let long = "x".repeat(100);
        let line = value_line("Very long label that does not fit", &long, 20);
        assert_eq!(line_width(&line), 20);
    }

    #[test]
    fn sidebar_tree_uses_indented_connectors() {
        let g = Glyphs { utf8: true };
        let mid = sidebar_child_text(g, Section::Setup, false);
        assert!(mid.starts_with("   ├─ "), "{mid}");
        let last = sidebar_child_text(g, Section::Processes, true);
        assert!(last.starts_with("   └─ "), "{last}");
    }

    #[test]
    fn keyboard_focuses_sidebar_and_opens_sections() {
        let mut app = test_app();
        assert_eq!(app.nav_focus, NavFocus::Content);
        app.handle_key(KeyEvent::new(KeyCode::F(2), KeyModifiers::NONE));
        assert_eq!(app.nav_focus, NavFocus::Sidebar);
        app.sidebar_cursor = 0;
        let before = app.sidebar_rows().len();
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert!(app.sidebar_rows().len() < before);
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert_eq!(app.sidebar_rows().len(), before);
        let rows = app.sidebar_rows();
        let setup = rows
            .iter()
            .position(|(is_group, _, section)| !*is_group && *section == Some(Section::Setup))
            .unwrap_or_else(|| {
                panic!(
                    "setup row missing: {:?}",
                    rows.iter()
                        .map(|(g, l, s)| (*g, *l, *s))
                        .collect::<Vec<_>>()
                )
            });
        app.sidebar_cursor = setup;
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.section, Section::Setup);
        assert_eq!(app.nav_focus, NavFocus::Content);
        app.handle_key(KeyEvent::new(KeyCode::BackTab, KeyModifiers::SHIFT));
        assert_eq!(app.nav_focus, NavFocus::Sidebar);
    }

    #[test]
    fn about_is_reachable_without_a_sidebar_group() {
        let mut app = test_app();
        app.handle_key(KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE));
        assert_eq!(app.section, Section::About);
        app.switch_section(Section::Dashboard);
        app.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
        assert_eq!(app.section, Section::About);
        assert!(Command::ALL.contains(&Command::Section(Section::About)));
    }

    #[test]
    fn single_view_sections_hide_the_subtab_bar() {
        let mut app = test_app();
        assert_eq!(subtabs_height(&app), 3, "System has three sub-views");
        for section in [
            Section::Services,
            Section::About,
            Section::HostTime,
            Section::Revert,
            Section::Config,
            Section::Audit,
        ] {
            app.switch_section(section);
            assert_eq!(subtabs_height(&app), 0, "{:?}", section);
        }
        app.switch_section(Section::Network);
        assert_eq!(subtabs_height(&app), 3);
        app.switch_section(Section::Firewall);
        assert_eq!(subtabs_height(&app), 0);
    }

    #[test]
    fn sidebar_renders_tree_and_header_shows_about() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = test_app();
        let backend = TestBackend::new(90, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| {
                render_header(f, Rect::new(0, 0, 90, 3), &mut app);
            })
            .unwrap();
        let header: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(header.contains("[i] About"), "{header}");

        terminal
            .draw(|f| {
                render_sidebar(f, f.area(), &mut app);
            })
            .unwrap();
        let sidebar: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(sidebar.contains("MONITOR"), "{sidebar}");
        assert!(sidebar.contains("├─"), "{sidebar}");
        assert!(sidebar.contains("└─"), "{sidebar}");
        assert!(!sidebar.contains("Navigation"), "{sidebar}");
    }

    #[test]
    fn sidebar_rows_include_all_sections_and_respect_collapse() {
        let app = test_app();
        let rows = app.sidebar_rows();
        assert_eq!(
            rows.iter().filter(|(g, _, _)| !*g).count(),
            crate::tui::app::sidebar_sections().len()
        );
        assert_eq!(crate::tui::app::SIDEBAR_GROUPS.len(), 5);
        assert!(!crate::tui::app::SIDEBAR_GROUPS
            .iter()
            .any(|(_, sections)| sections.contains(&Section::About)));
    }
}
