// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::sys::{hostname, kernel_release, metrics};
use crate::tui::app::{App, Overlay, SshGuardStatus, StatusKind, Tab};
use crate::tui::glyphs::Glyphs;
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

pub fn render_header(frame: &mut Frame, area: Rect, app: &App) {
    let width = area.width as usize;
    let g = app.glyphs;
    let left = format!("{} temper v{}", g.flame(), env!("CARGO_PKG_VERSION"));
    let os = app.env.os_label();
    let kernel = kernel_release();
    let host = hostname();
    let sep = format!(" {} ", g.bullet());
    let mut right = format!("{}{}{}{}{}", os, sep, kernel, sep, host);
    let pill = if app.dry_run { " [DRY-RUN]" } else { "" };
    let left_len = display_width(&left);
    let pill_len = display_width(pill);
    let max_right = width.saturating_sub(left_len + pill_len + 1);
    if display_width(&right) > max_right {
        right = truncate_width(&right, max_right);
    }
    let right_len = display_width(&right);
    let gap = width
        .saturating_sub(left_len + pill_len + right_len + 1)
        .max(1);
    let left_style = Style::default()
        .fg(theme::ACCENT)
        .bg(theme::BG)
        .add_modifier(Modifier::BOLD);
    let mut spans = vec![Span::styled(left, left_style)];
    if app.dry_run {
        spans.push(Span::styled(
            pill,
            Style::default()
                .fg(theme::BG)
                .bg(theme::WARN)
                .add_modifier(Modifier::BOLD),
        ));
    }
    spans.push(Span::styled(" ".repeat(gap), theme::base()));
    spans.push(Span::styled(right, theme::muted()));
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme::base()),
        Rect::new(area.x, area.y, area.width, 1),
    );
}

fn tab_pill_label(idx: usize, tab: Tab, compact: bool, g: Glyphs) -> String {
    let num = idx + 1;
    let title = tab.title();
    if compact || !g.utf8 {
        format!(" {} {} ", num, title)
    } else {
        format!(" {} {} {} ", num, g.tab_emoji(idx), title)
    }
}

/// Column ranges of the tab pills (start, width) within a bar of `area_width`.
/// Uses the exact Unicode display width the renderer uses so mouse hitboxes
/// line up with emoji pills.
pub fn tab_hitboxes(area_width: u16, compact: bool, g: Glyphs) -> Vec<(u16, u16)> {
    let sep = if g.utf8 { " │ " } else { " | " };
    let sep_w = display_width(sep) as u16;
    let mut col: u16 = 0;
    let mut out = Vec::new();
    for (idx, tab) in Tab::ALL.iter().enumerate() {
        let label = tab_pill_label(idx, *tab, compact, g);
        let len = display_width(&label) as u16;
        let visible = len.min(area_width.saturating_sub(col));
        out.push((col, visible));
        col = col.saturating_add(len);
        if idx + 1 < Tab::ALL.len() {
            col = col.saturating_add(sep_w);
        }
    }
    out
}

/// One-line tab bar: padded pills such as ` 1 📊 System ` separated by ` │ `.
/// The emoji icons are dropped on narrow terminals. Below the pills a divider
/// line closes the bar.
pub fn render_tab_bar(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.height == 0 || area.width == 0 {
        return;
    }
    let g = app.glyphs;
    let compact = area.width < 105;
    let sep = if g.utf8 { " │ " } else { " | " };
    let hitboxes = tab_hitboxes(area.width, compact, g);
    let mut spans: Vec<Span> = Vec::new();
    let mut rects: Vec<Rect> = Vec::new();
    for (idx, tab) in Tab::ALL.iter().enumerate() {
        let (start, len) = hitboxes[idx];
        let title = tab_pill_label(idx, *tab, compact, g);
        let style = if *tab == app.active_tab {
            Style::default()
                .fg(theme::ACCENT)
                .bg(theme::PANEL_BG)
                .add_modifier(Modifier::BOLD)
        } else {
            theme::muted()
        };
        if start < area.width {
            spans.push(Span::styled(title, style));
        }
        rects.push(Rect::new(area.x.saturating_add(start), area.y, len, 1));
        if idx + 1 < Tab::ALL.len() {
            let sep_start =
                start.saturating_add(display_width(&tab_pill_label(idx, *tab, compact, g)) as u16);
            if sep_start < area.width {
                spans.push(Span::styled(sep, theme::border()));
            }
        }
    }
    app.tab_rects = rects;
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme::base()),
        Rect::new(area.x, area.y, area.width, 1),
    );
    if area.height >= 2 {
        let line = if g.utf8 { "─" } else { "-" };
        let divider = Span::styled(line.repeat(area.width as usize), theme::border());
        frame.render_widget(
            Paragraph::new(Line::from(divider)).style(theme::base()),
            Rect::new(area.x, area.y + 1, area.width, 1),
        );
    }
}

fn keycap_spans(hints: &[(&str, &str)]) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for (key, label) in hints {
        spans.push(Span::styled(format!("[{}]", key), theme::accent()));
        spans.push(Span::styled(format!(" {}  ", label), theme::muted()));
    }
    spans
}

fn footer_hints(tab: Tab) -> Vec<(&'static str, &'static str)> {
    match tab {
        Tab::System => vec![
            ("←→", "Sub-view"),
            ("↑↓", "Scroll"),
            ("r", "Refresh"),
            ("?", "Help"),
            ("q", "Quit"),
        ],
        Tab::Setup => vec![
            ("Space", "Toggle"),
            ("Enter", "Edit"),
            ("Tab", "Pane"),
            ("/", "Filter"),
            ("p", "Presets"),
            ("k", "Packages"),
            ("r", "Run"),
            ("?", "Help"),
            ("q", "Quit"),
        ],
        Tab::Services => vec![
            ("↑↓", "Select"),
            ("s", "Start/Stop"),
            ("e", "Enable/Disable"),
            ("R", "Restart"),
            ("r", "Refresh"),
            ("?", "Help"),
            ("q", "Quit"),
        ],
        Tab::Network => vec![
            ("←→", "Section"),
            ("↑↓", "Select"),
            ("d", "Del rule"),
            ("b", "Ban IP"),
            ("r", "Refresh"),
            ("?", "Help"),
            ("q", "Quit"),
        ],
        Tab::Logs => vec![
            ("←→", "Source"),
            ("f", "Severity"),
            ("↑↓", "Scroll"),
            ("r", "Refresh"),
            ("?", "Help"),
            ("q", "Quit"),
        ],
        Tab::Tools => vec![
            ("↑↓", "Select"),
            ("Enter", "Open"),
            ("Esc", "Back"),
            ("?", "Help"),
            ("q", "Quit"),
        ],
        Tab::About => vec![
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

pub fn render_footer(frame: &mut Frame, area: Rect, app: &App) {
    let hints = if app.runner.is_some() {
        vec![
            ("↑↓", "Scroll log"),
            ("PgUp/PgDn", "Page"),
            ("Ctrl+C", "Quit"),
        ]
    } else {
        footer_hints(app.active_tab)
    };
    let mut spans = keycap_spans(&hints);
    if let Some(msg) = &app.status {
        spans.push(Span::styled(" │ ", theme::dim()));
        spans.push(Span::styled(msg.text.clone(), status_style(msg.kind)));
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

/// Always-visible telemetry strip above the footer: CPU, RAM, disk, load and
/// throughput. Segments are dropped on narrow terminals, with the least
/// important first.
pub fn render_telemetry(frame: &mut Frame, area: Rect, app: &App) {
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

    let icon = |u: &'static str, a: &'static str| if g.utf8 { u } else { a };
    let cpu = format!(
        "{} CPU {} {:.0}%",
        icon("⚡", ""),
        metrics::bar(snap.cpu_pct, 6),
        snap.cpu_pct
    );
    let ram = if compact {
        format!("{} RAM {:.0}%", icon("🧠", ""), snap.ram_pct)
    } else if snap.ram_total_mb > 0 {
        format!(
            "{} RAM {:.1}/{:.1}G {:.0}%",
            icon("🧠", ""),
            snap.ram_used_mb as f64 / 1024.0,
            snap.ram_total_mb as f64 / 1024.0,
            snap.ram_pct
        )
    } else {
        format!("{} RAM {:.0}%", icon("🧠", ""), snap.ram_pct)
    };
    let disk = if compact {
        format!("{} Disk {:.0}%", icon("💿", ""), snap.disk_pct)
    } else if snap.disk_total_gb > 0.0 {
        format!(
            "{} Disk {:.0}/{:.0}G {:.0}%",
            icon("💿", ""),
            snap.disk_used_gb,
            snap.disk_total_gb,
            snap.disk_pct
        )
    } else {
        format!("{} Disk {:.0}%", icon("💿", ""), snap.disk_pct)
    };
    let load = format!("{} load {:.2}", icon("⚙", "ld"), snap.load1);
    let net = format!(
        "{} ↓ {} ↑ {}",
        icon("⇄", "net"),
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
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme::base()),
        Rect::new(area.x, area.y, area.width, 1),
    );
}

fn render_packages(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    modal: &crate::tui::app::PackagesModal,
) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(52), area.width.min(86));
    let height = area.height.saturating_sub(2).max(10);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let inner = draw_modal_block(
        frame,
        modal_rect,
        "Packages — checked items go into TEMPER_PACKAGES",
        theme::border_focus(),
    );
    let visible = inner.height as usize;
    let flat_count = crate::pkglist::all_items().len();
    let total_rows = flat_count + crate::pkglist::GROUPS.len();
    let _ = total_rows;
    let offset = modal
        .cursor
        .saturating_sub(visible.saturating_sub(2))
        .min(flat_count.saturating_sub(1));
    let mut lines: Vec<Line> = Vec::new();
    let mut flat = 0usize;
    for group in crate::pkglist::GROUPS {
        let selected_n = group.selected_count(&modal.selected);
        let installed_n = group
            .items
            .iter()
            .filter(|i| modal.installed.contains(i.name))
            .count();
        lines.push(Line::from(Span::styled(
            format!(
                " {}  ({}/{} selected, {} installed)",
                group.title,
                selected_n,
                group.items.len(),
                installed_n
            ),
            theme::accent(),
        )));
        for item in group.items {
            let on = modal.selected.contains(item.name);
            let installed = modal.installed.contains(item.name);
            let check = if on {
                app.glyphs.box_checked()
            } else {
                app.glyphs.box_unchecked()
            };
            let badge = if installed { "  [installed]" } else { "" };
            let text = format!("   {} {:<16} {}{}", check, item.name, item.label, badge);
            let style = if flat == modal.cursor {
                theme::selected()
            } else if on {
                theme::base()
            } else {
                theme::muted()
            };
            lines.push(Line::from(Span::styled(text, style)));
            flat += 1;
        }
        lines.push(Line::from(""));
    }
    let shown: Vec<Line> = lines.into_iter().skip(offset).collect();
    frame.render_widget(
        Paragraph::new(shown)
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        inner,
    );
    let hint = Rect::new(
        inner.x,
        inner.y + inner.height.saturating_sub(1),
        inner.width,
        1,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "Space toggle • a all • n none • Enter save • Esc cancel",
            theme::dim(),
        )))
        .style(theme::panel()),
        hint,
    );
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width, height)
}

fn draw_modal_block(frame: &mut Frame, area: Rect, title: &str, border_style: Style) -> Rect {
    frame.render_widget(Clear, area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(border_style)
        .style(theme::panel())
        .title(Span::styled(format!(" {} ", title), theme::accent()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    inner
}

pub fn render_overlay(frame: &mut Frame, area: Rect, app: &App) {
    let Some(overlay) = &app.overlay else {
        return;
    };
    match overlay {
        Overlay::Input(modal) => render_input(frame, area, app, modal),
        Overlay::Select(modal) => render_select(frame, area, app, modal),
        Overlay::Presets(modal) => render_presets(frame, area, app, modal),
        Overlay::Plan(modal) => render_plan(frame, area, app, modal),
        Overlay::Help(modal) => render_help(frame, area, app, modal),
        Overlay::Confirm(modal) => render_confirm(frame, area, app, modal),
        Overlay::SshGuard(modal) => render_ssh_guard(frame, area, app, modal),
        Overlay::Packages(modal) => render_packages(frame, area, app, modal),
    }
}

fn render_input(frame: &mut Frame, area: Rect, app: &App, modal: &crate::tui::app::InputModal) {
    let width = area.width.saturating_sub(8).min(88).max(area.width.min(44));
    let inner_w = width.saturating_sub(2).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    for line in wrap_text(&modal.prompt, inner_w).into_iter().take(3) {
        lines.push(Line::from(Span::styled(line, theme::muted())));
    }
    lines.push(Line::from(""));
    if modal.multiline {
        let shown = if modal.masked {
            "•".repeat(modal.value.chars().count())
        } else {
            modal.value.clone()
        };
        let mut ml_lines: Vec<String> = shown.lines().map(str::to_string).collect();
        if ml_lines.is_empty() {
            ml_lines.push(String::new());
        }
        if ml_lines.len() > 5 {
            ml_lines = ml_lines.split_off(ml_lines.len() - 5);
        }
        for line in ml_lines {
            lines.push(Line::from(vec![
                Span::styled("> ", theme::accent()),
                Span::styled(line, theme::bold()),
            ]));
        }
        lines.push(Line::from(Span::styled("▏", theme::accent())));
    } else {
        let shown = if modal.masked {
            "•".repeat(modal.value.chars().count())
        } else {
            modal.value.clone()
        };
        lines.push(Line::from(vec![
            Span::styled("> ", theme::accent()),
            Span::styled(shown, theme::bold()),
            Span::styled("▏", theme::accent()),
        ]));
    }
    lines.push(Line::from(Span::styled(
        "Enter save • Esc cancel • Ctrl+U clear",
        theme::dim(),
    )));
    let height = ((lines.len() as u16) + 2).max(8).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, &modal.title, theme::border_focus());
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        inner,
    );
    let _ = app;
}

fn render_select(frame: &mut Frame, area: Rect, app: &App, modal: &crate::tui::app::SelectModal) {
    let SettingKind::Enum(options) = modal.meta.kind else {
        return;
    };
    let default = meta::default_value(modal.meta);
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(52), area.width.min(84));
    let mut lines: Vec<Line> = Vec::new();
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
        let text = format!(" {} {}{} — {}", radio, opt.label, default_tag, opt.desc);
        let style = if selected {
            theme::selected()
        } else {
            theme::base()
        };
        lines.push(Line::from(Span::styled(text, style)));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!(" Env: {}  •  Default: {}", modal.meta.env, default),
        theme::muted(),
    )));
    lines.push(Line::from(Span::styled(
        "↑↓ choose • Enter select • Esc cancel",
        theme::dim(),
    )));
    let height = ((lines.len() as u16) + 2).max(8).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, &modal.title, theme::border_focus());
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn render_presets(frame: &mut Frame, area: Rect, app: &App, modal: &crate::tui::app::PresetModal) {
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
    lines.push(Line::from(Span::styled(
        "↑↓ choose • Enter apply • Esc cancel",
        theme::dim(),
    )));
    let height = ((lines.len() as u16) + 2).max(10).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, "Presets", theme::border_focus());
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn render_plan(frame: &mut Frame, area: Rect, app: &App, modal: &crate::tui::app::PlanModal) {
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
    lines.push(Line::from(Span::styled(
        "Enter/y Run  •  Esc/b Back  •  ↑↓/PgUp/PgDn Scroll",
        theme::accent(),
    )));
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    let scroll = modal.scroll.min(max_scroll) as u16;
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::panel())
            .scroll((scroll, 0)),
        inner,
    );
}

fn render_help(frame: &mut Frame, area: Rect, app: &App, modal: &crate::tui::app::HelpModal) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(56), area.width.min(88));
    let height = area.height.saturating_sub(4).max(12);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let inner = draw_modal_block(frame, modal_rect, "Keybindings Help", theme::border_focus());
    let lines_data = [
        "GLOBAL",
        "  1..7            Switch tabs (System, Setup, Services, Network, Logs, Tools, About)",
        "  [ / ]           Previous / next tab",
        "  ?               Open this help overlay",
        "  q / Esc         Quit (while not editing a field or filter)",
        "  Mouse           Click a tab in the top tab bar",
        "",
        "SETUP — MODULE LIST",
        "  ↑ / ↓           Move between modules",
        "  Space           Select / deselect the highlighted module",
        "  Enter / Tab     Move focus to the settings tree",
        "  /               Filter modules or settings by name / env var",
        "  p               Open Presets modal",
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
        "  k               Packages checklist (TEMPER_PACKAGES)",
        "  o / f           Proxy module: apply proxy ON / OFF immediately",
        "  Tab             Return focus to the module list",
        "  Esc             Clear filter, or return focus to modules",
        "",
        "SELECT / TEXT MODALS",
        "  ↑ / ↓ / ← / →   Choose an enum option",
        "  Enter           Save value / confirm selection",
        "  Esc             Cancel",
        "  Ctrl+U          Clear text input",
        "  Paste           Bracketed paste is supported (multiline keys kept)",
        "",
        "SYSTEM / SERVICES / NETWORK / LOGS",
        "  System: ←/→ cycle Overview / Health / Processes, r refresh",
        "  Services: ↑↓ select, s start/stop, e enable/disable, R restart, r refresh",
        "  Network: ←/→ cycle Interfaces / Ports / Connections / Firewall / SSH",
        "           d delete selected firewall rule, b ban selected remote IP",
        "  Logs: ←/→ source, f severity filter, r refresh, ↑↓ scroll",
        "",
        "TOOLS / ABOUT",
        "  Tools: Enter open item — quick host settings, cron jobs, cleanup, VPS",
        "         diagnostics, revert/uninstall, config viewer, audit, self-update",
        "  Revert: ↑↓ item, Space toggle, p purge packages, r review, u full uninstall",
        "  Config: Tab switch config.toml / manifest.toml, d reset saved config",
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
    lines.push(Line::from(Span::styled(
        "Esc / ? close help • ↑↓ scroll",
        theme::dim(),
    )));
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    let scroll = modal.scroll.min(max_scroll) as u16;
    let _ = app;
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
    _app: &App,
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
    lines.push(Line::from(Span::styled(
        "[y / Enter] Confirm    [n / Esc] Cancel",
        theme::accent(),
    )));
    let height = ((lines.len() as u16) + 2).max(8).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, &modal.title, theme::border_focus());
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::panel())
            .scroll((modal.scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
}

fn render_ssh_guard(
    frame: &mut Frame,
    area: Rect,
    app: &App,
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
            lines.push(Line::from(Span::styled(
                " Press Enter to continue",
                theme::dim(),
            )));
        }
    }
    let height = ((lines.len() as u16) + 2).max(11).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, title, border_style);
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        inner,
    );
    let _ = app;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_tab_hitboxes_use_display_widths() {
        let g = Glyphs { utf8: true };
        let hitboxes = tab_hitboxes(200, false, g);
        assert_eq!(hitboxes.len(), Tab::ALL.len());
        let sep_w = display_width(" │ ") as u16;
        let mut expected_col = 0u16;
        for (idx, tab) in Tab::ALL.iter().enumerate() {
            let label = tab_pill_label(idx, *tab, false, g);
            let width = display_width(&label) as u16;
            assert_eq!(hitboxes[idx], (expected_col, width));
            assert_eq!(width, display_width(&label) as u16);
            expected_col += width;
            if idx + 1 < Tab::ALL.len() {
                expected_col += sep_w;
            }
        }
        // Emoji pills are wider in display columns than a naive char count.
        let first_label = tab_pill_label(0, Tab::ALL[0], false, g);
        assert_eq!(display_width(&first_label) as u16, hitboxes[0].1);
        assert_ne!(
            hitboxes[0].1 as usize,
            first_label.chars().count(),
            "emoji pill width must include wide glyph columns"
        );
    }

    #[test]
    fn compact_and_ascii_hitboxes_stay_aligned() {
        for compact in [false, true] {
            for utf8 in [false, true] {
                let g = Glyphs { utf8 };
                let hitboxes = tab_hitboxes(120, compact, g);
                for (idx, tab) in Tab::ALL.iter().enumerate() {
                    let label = tab_pill_label(idx, *tab, compact, g);
                    assert_eq!(hitboxes[idx].1 as usize, display_width(&label));
                }
            }
        }
    }
}
