// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::sys::MODULE_ORDER;
use crate::tui::app::{App, Focus};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::meta::{self, GroupMeta, SettingKind, SettingMeta, TreeRow};
use crate::tui::theme;
use crate::tui::widgets::{display_width, wrap_text};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn truncate(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if text.chars().count() <= max {
        text.to_string()
    } else if max == 1 {
        "…".to_string()
    } else {
        let mut out: String = text.chars().take(max - 1).collect();
        out.push('…');
        out
    }
}

fn pad_trunc(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let count = display_width(text);
    if count > max {
        return truncate(text, max);
    }
    format!("{}{}", text, " ".repeat(max - count))
}

fn fg(color: ratatui::style::Color) -> Style {
    Style::default().fg(color)
}

fn module_row_spans(app: &App, module: &'static str) -> Vec<Span<'static>> {
    let g = app.glyphs;
    let info = meta::module_info(module);
    let idx = MODULE_ORDER.iter().position(|m| *m == module).unwrap_or(0);
    let selected = app.selected.get(idx).copied().unwrap_or(false);
    let modified = meta::module_modified_count(&app.settings, module);
    let check = if selected {
        g.box_checked()
    } else {
        g.box_unchecked()
    };
    let mut spans = vec![
        Span::styled(
            format!(" {} ", check),
            fg(if selected { theme::OK } else { theme::MUTED }),
        ),
        Span::styled(
            format!("{} ", g.module_emoji(module).trim_end()),
            fg(theme::TEXT),
        ),
        Span::styled(
            format!("{:<12}", info.map(|i| i.short).unwrap_or(module)),
            if selected {
                fg(theme::TEXT).add_modifier(ratatui::style::Modifier::BOLD)
            } else {
                fg(theme::MUTED)
            },
        ),
    ];
    if modified > 0 {
        spans.push(Span::styled(
            format!(" {}{}", g.modified_dot(), modified),
            fg(theme::WARN).add_modifier(ratatui::style::Modifier::BOLD),
        ));
    }
    spans
}

fn render_modules(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.setup.focus == Focus::Modules;
    let title = format!(" Modules ({}/9) ", app.selection_count());
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(if focused {
            theme::border_focus()
        } else {
            theme::border()
        })
        .style(theme::base())
        .title(Span::styled(title, theme::bold()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let filter_extra = if !app.setup.filter.is_empty() || app.setup.filter_editing {
        1u16
    } else {
        0
    };
    let action_row = if inner.height >= 4 { 1u16 } else { 0 };
    let list_area = Rect::new(
        inner.x,
        inner.y,
        inner.width,
        inner
            .height
            .saturating_sub(filter_extra)
            .saturating_sub(action_row),
    );
    app.scroll_max.insert(ScrollArea::SetupModules, 0);
    app.hitmap.add_scroll(list_area, ScrollArea::SetupModules);
    let visible = app.visible_modules();
    let current_pos = visible
        .iter()
        .position(|i| *i == app.setup.module_idx)
        .unwrap_or(0);
    let row_h = list_area.height as usize;
    if row_h > 0 {
        if current_pos < app.setup.module_scroll {
            app.setup.module_scroll = current_pos;
        } else if current_pos >= app.setup.module_scroll + row_h {
            app.setup.module_scroll = current_pos + 1 - row_h;
        }
        let max_scroll = visible.len().saturating_sub(row_h);
        if app.setup.module_scroll > max_scroll {
            app.setup.module_scroll = max_scroll;
        }
        let main_w = list_area.width.saturating_sub(1).max(1);
        let main_area = Rect::new(list_area.x, list_area.y, main_w, list_area.height);
        let scroll_area = Rect::new(
            list_area.x + main_w,
            list_area.y,
            1.min(list_area.width),
            list_area.height,
        );
        let mut lines: Vec<Line> = Vec::new();
        let start = app.setup.module_scroll.min(visible.len());
        let end = (app.setup.module_scroll + row_h).min(visible.len());
        for (pos, &idx) in visible.iter().enumerate().take(end).skip(start) {
            let module = MODULE_ORDER[idx];
            let focused_row = idx == app.setup.module_idx && focused;
            let spans = module_row_spans(app, module);
            let line = Line::from(spans).style(if idx == app.setup.module_idx {
                if focused_row {
                    theme::selected()
                } else {
                    Style::default().fg(theme::TEXT).bg(theme::PANEL_BG)
                }
            } else {
                theme::base()
            });
            lines.push(line);
            let y = list_area.y + (pos - start) as u16;
            app.hitmap.add(
                Rect::new(list_area.x, y, main_w, 1),
                HitAction::SetupModule(idx),
            );
            app.hitmap.add(
                Rect::new(list_area.x, y, 4.min(main_w), 1),
                HitAction::SetupModuleToggle(idx),
            );
        }
        if visible.is_empty() {
            lines.push(Line::from(Span::styled(
                " No modules match the filter",
                theme::muted(),
            )));
        }
        frame.render_widget(Paragraph::new(lines).style(theme::base()), main_area);
        if visible.len() > row_h {
            let bar = app.glyphs.scrollbar(
                app.setup.module_scroll,
                visible.len(),
                list_area.height as usize,
            );
            frame.render_widget(Paragraph::new(bar).style(theme::border()), scroll_area);
        }
    }
    if filter_extra > 0 {
        let y = inner.y + inner.height.saturating_sub(action_row + 1);
        let line = if app.setup.filter_editing {
            format!(" /{}▏", app.setup.filter)
        } else {
            format!(" Filter: {} (Esc clear)", app.setup.filter)
        };
        let style = if app.setup.filter_editing {
            theme::accent()
        } else {
            theme::muted()
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                truncate(&line, inner.width.saturating_sub(1) as usize),
                style,
            )))
            .style(theme::base()),
            Rect::new(inner.x, y, inner.width, 1),
        );
    }
    if action_row > 0 {
        let y = inner.y + inner.height.saturating_sub(1);
        let items: [(&str, HitAction); 3] = [
            ("[p] Presets", HitAction::OpenPresets),
            ("[k] Packages", HitAction::OpenPackages),
            ("[t] Proxy Targets", HitAction::OpenProxyTargets),
        ];
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut col = 0u16;
        for (label, action) in items {
            let piece = format!(" {} ", label);
            let w = display_width(&piece) as u16;
            if col + w > inner.width {
                break;
            }
            app.hitmap.add(Rect::new(inner.x + col, y, w, 1), action);
            spans.push(Span::styled(piece, theme::accent()));
            col += w;
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).style(theme::base()),
            Rect::new(inner.x, y, inner.width, 1),
        );
    }
}

fn value_spans(app: &App, meta: &'static SettingMeta, room: usize) -> Vec<Span<'static>> {
    let raw = meta::formatted_value(&app.settings, meta);
    match meta.kind {
        SettingKind::Bool => {
            let on = crate::config::is_truthy(app.settings.get(meta.key));
            let mark = if on {
                app.glyphs.box_checked()
            } else {
                app.glyphs.box_unchecked()
            };
            vec![Span::styled(
                truncate(mark, room),
                fg(if on { theme::OK } else { theme::MUTED }),
            )]
        }
        _ => vec![Span::styled(truncate(&raw, room), fg(theme::TEXT))],
    }
}

fn tree_row_line(app: &App, row: &TreeRow, width: usize) -> (Vec<Span<'static>>, bool) {
    let g = app.glyphs;
    match row {
        TreeRow::Group {
            group,
            toggle,
            open,
            modified_count,
            dimmed,
            ..
        } => {
            let arrow = if *open {
                g.tree_open()
            } else {
                g.tree_closed()
            };
            let mut spans = vec![
                Span::styled(
                    format!(" {} ", arrow),
                    fg(if *dimmed { theme::MUTED } else { theme::ACCENT }),
                ),
                Span::styled(
                    group.title.to_string(),
                    fg(if *dimmed { theme::MUTED } else { theme::TEXT })
                        .add_modifier(ratatui::style::Modifier::BOLD),
                ),
            ];
            if let Some(meta) = toggle {
                let used = 2 + display_width(group.title);
                let sep_len = width.saturating_sub(used + 2).clamp(1, 8);
                spans.push(Span::styled(
                    format!(" {} ", "─".repeat(sep_len)),
                    fg(theme::ACCENT_DIM),
                ));
                let room = width.saturating_sub(used + sep_len + 4).max(2);
                spans.extend(value_spans(app, meta, room));
            }
            if *modified_count > 0 {
                spans.push(Span::styled(
                    format!(" {}{}", g.modified_dot(), modified_count),
                    fg(theme::WARN).add_modifier(ratatui::style::Modifier::BOLD),
                ));
            }
            (spans, *dimmed)
        }
        TreeRow::Setting {
            meta,
            depth,
            modified,
            last_child,
            leaf,
            dimmed,
            ..
        } => {
            let prefix = if *leaf {
                format!(" {} ", g.bullet())
            } else if *depth == 0 {
                "  ".to_string()
            } else if *last_child {
                format!(" {} ", g.branch_last())
            } else {
                format!(" {} ", g.branch_mid())
            };
            let prefix_w = display_width(&prefix);
            let marker = if *modified {
                format!("{} ", g.modified_dot())
            } else {
                String::new()
            };
            let marker_w = display_width(&marker);
            let avail = width.saturating_sub(prefix_w + marker_w);
            let label_w = if avail <= 12 {
                avail
            } else {
                (avail * 2 / 5).clamp(8, 24)
            };
            let sep_len = if avail >= label_w + 8 { 4 } else { 0 };
            let value_room = avail
                .saturating_sub(label_w + sep_len + if sep_len > 0 { 2 } else { 0 })
                .max(2);
            let mut spans = vec![Span::styled(
                prefix,
                fg(if *dimmed {
                    theme::MUTED
                } else {
                    theme::ACCENT_DIM
                }),
            )];
            if !marker.is_empty() {
                spans.push(Span::styled(
                    marker,
                    fg(theme::WARN).add_modifier(ratatui::style::Modifier::BOLD),
                ));
            }
            let label_style = if *dimmed {
                fg(theme::MUTED)
            } else if *modified {
                fg(theme::TEXT).add_modifier(ratatui::style::Modifier::BOLD)
            } else {
                fg(theme::TEXT)
            };
            spans.push(Span::styled(pad_trunc(meta.label, label_w), label_style));
            if sep_len > 0 {
                spans.push(Span::styled(
                    format!(" {} ", "─".repeat(sep_len)),
                    fg(theme::ACCENT_DIM),
                ));
            }
            spans.extend(value_spans(app, meta, value_room));
            (spans, *dimmed)
        }
    }
}

fn render_tree(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.setup.focus == Focus::Tree;
    let module = app.current_module();
    let info = meta::module_info(module);
    let emoji = app.glyphs.module_emoji(module);
    let title = format!(
        " {}{} settings ",
        emoji,
        info.map(|i| i.name).unwrap_or(module)
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(if focused {
            theme::border_focus()
        } else {
            theme::border()
        })
        .style(theme::base())
        .title(Span::styled(title, theme::bold()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let inner_w = inner.width.saturating_sub(1).max(1) as usize;
    let desc = info.map(|i| i.desc).unwrap_or("");
    let desc_lines = wrap_text(desc, inner_w);
    let desc_count = desc_lines.len().min(2) as u16;
    let desc_area = Rect::new(inner.x, inner.y, inner.width, desc_count.min(inner.height));
    let mut desc_rendered: Vec<Line> = Vec::new();
    for line in desc_lines.into_iter().take(2) {
        desc_rendered.push(Line::from(Span::styled(line, theme::muted())));
    }
    frame.render_widget(
        Paragraph::new(desc_rendered).style(theme::base()),
        desc_area,
    );
    let rows_area_y = inner.y + desc_count;
    if rows_area_y >= inner.y + inner.height {
        return;
    }
    let rows_area = Rect::new(
        inner.x,
        rows_area_y,
        inner.width,
        inner.height.saturating_sub(desc_count),
    );
    let rows = app.current_tree_rows();
    let row_h = rows_area.height as usize;
    if row_h > 0 {
        if app.setup.selected_row < app.setup.tree_scroll {
            app.setup.tree_scroll = app.setup.selected_row;
        } else if app.setup.selected_row >= app.setup.tree_scroll + row_h {
            app.setup.tree_scroll = app.setup.selected_row + 1 - row_h;
        }
        let max_scroll = rows.len().saturating_sub(row_h);
        if app.setup.tree_scroll > max_scroll {
            app.setup.tree_scroll = max_scroll;
        }
        app.scroll_max.insert(ScrollArea::SetupTree, max_scroll);
        let main_w = rows_area.width.saturating_sub(1).max(1);
        let main_area = Rect::new(rows_area.x, rows_area.y, main_w, rows_area.height);
        let scroll_area = Rect::new(
            rows_area.x + main_w,
            rows_area.y,
            1.min(rows_area.width),
            rows_area.height,
        );
        app.hitmap.add_scroll(rows_area, ScrollArea::SetupTree);
        let mut lines: Vec<Line> = Vec::new();
        let start = app.setup.tree_scroll;
        for (rel, (idx, row)) in rows.iter().enumerate().skip(start).take(row_h).enumerate() {
            let selected = idx == app.setup.selected_row;
            let (spans, dimmed) = tree_row_line(app, row, main_w.saturating_sub(1) as usize);
            let line_style = if selected {
                theme::selected()
            } else if dimmed {
                theme::dim()
            } else {
                theme::base()
            };
            lines.push(Line::from(spans).style(line_style));
            app.hitmap.add(
                Rect::new(rows_area.x, rows_area.y + rel as u16, main_w, 1),
                HitAction::SetupRow(idx),
            );
        }
        if rows.is_empty() {
            lines.push(Line::from(Span::styled(
                " No matching settings in this module",
                theme::muted(),
            )));
        }
        frame.render_widget(Paragraph::new(lines).style(theme::base()), main_area);
        if rows.len() > row_h {
            let bar =
                app.glyphs
                    .scrollbar(app.setup.tree_scroll, rows.len(), rows_area.height as usize);
            frame.render_widget(Paragraph::new(bar).style(theme::border()), scroll_area);
        }
    }
}

fn group_inspector_lines(
    app: &App,
    group: &GroupMeta,
    toggle: Option<&'static SettingMeta>,
    width: usize,
) -> Vec<Line<'static>> {
    let mut raw: Vec<(String, Style)> = Vec::new();
    if let Some(meta) = toggle {
        raw.extend(meta_inspector_raw(app, meta, width));
        raw.push((format!(" Group: {}", group.desc), theme::muted()));
    } else {
        raw.push((format!(" {} — {}", group.title, group.desc), theme::base()));
        raw.push((
            " Enter or Space expands / collapses this group; ←/→ or c also work.".to_string(),
            theme::dim(),
        ));
    }
    let mut lines = Vec::new();
    for (text, style) in raw {
        for wrapped in wrap_text(&text, width) {
            lines.push(Line::from(Span::styled(wrapped, style)));
        }
    }
    lines
}

fn meta_inspector_raw(app: &App, meta: &'static SettingMeta, width: usize) -> Vec<(String, Style)> {
    let modified = meta::is_modified(&app.settings, meta);
    let raw_default = meta::default_value(meta);
    let default = if raw_default.is_empty() {
        "(empty)".to_string()
    } else {
        raw_default
    };
    let current = meta::formatted_value(&app.settings, meta);
    let mut out = Vec::new();
    let title = if modified {
        format!(
            " {} {}  (modified — default: {})",
            app.glyphs.modified_dot(),
            meta.label,
            default
        )
    } else {
        format!(" {}  (default: {})", meta.label, default)
    };
    out.push((
        title,
        if modified {
            theme::warn()
        } else {
            theme::bold()
        },
    ));
    out.push((format!(" Env var: {}", meta.env), theme::accent()));
    for wrapped in wrap_text(meta.desc, width.saturating_sub(1)) {
        out.push((format!(" {}", wrapped), theme::base()));
    }
    if let SettingKind::Enum(options) = meta.kind {
        let choices: Vec<&str> = options.iter().map(|o| o.value).collect();
        out.push((format!(" Choices: {}", choices.join(" | ")), theme::muted()));
    } else {
        out.push((format!(" Format: {}", meta.hint), theme::muted()));
    }
    if modified {
        out.push((
            format!(" Current: {} (default: {})", current, default),
            theme::warn(),
        ));
    }
    out
}

fn setting_inspector_lines(
    app: &App,
    meta: &'static SettingMeta,
    width: usize,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (raw, style) in meta_inspector_raw(app, meta, width) {
        for wrapped in wrap_text(&raw, width) {
            lines.push(Line::from(Span::styled(wrapped, style)));
        }
    }
    lines.push(Line::from(Span::styled(
        " [Enter] edit  [Space] toggle/cycle  [Backspace] reset  [R] reset module",
        theme::dim(),
    )));
    lines
}

fn render_inspector(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border())
        .style(theme::base())
        .title(Span::styled(" Inspector ", theme::bold()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let rows = app.current_tree_rows();
    let lines = match rows.get(app.setup.selected_row).cloned() {
        Some(TreeRow::Setting { meta, .. }) => setting_inspector_lines(app, meta, width),
        Some(TreeRow::Group { group, toggle, .. }) => {
            group_inspector_lines(app, group, toggle, width)
        }
        None => vec![Line::from(Span::styled(
            " No setting highlighted",
            theme::muted(),
        ))],
    };
    let max_lines = inner.height as usize;
    let rendered: Vec<Line> = lines.into_iter().take(max_lines).collect();
    frame.render_widget(Paragraph::new(rendered).style(theme::base()), inner);
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    app.ensure_visible_module();
    app.clamp_tree_selection();
    let left_w = if area.width < 90 { 24 } else { 26 };
    let chunks = Layout::horizontal([Constraint::Length(left_w), Constraint::Min(0)])
        .spacing(1)
        .split(area);
    render_modules(frame, chunks[0], app);
    let right = Layout::vertical([Constraint::Min(0), Constraint::Length(8)]).split(chunks[1]);
    render_tree(frame, right[0], app);
    render_inspector(frame, right[1], app);
}
