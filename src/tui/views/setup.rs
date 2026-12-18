// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::sys::MODULE_ORDER;
use crate::tui::app::{App, Focus};
use crate::tui::meta::{self, GroupMeta, SettingKind, SettingMeta, TreeRow};
use crate::tui::theme;
use crate::tui::widgets::wrap_text;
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
            format!(" {}", check),
            fg(if selected { theme::OK } else { theme::MUTED }),
        ),
        Span::styled(format!(" {}", g.module_emoji(module)), fg(theme::TEXT)),
        Span::styled(
            format!("{:<10}", info.map(|i| i.short).unwrap_or(module)),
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
    let list_area = Rect::new(
        inner.x,
        inner.y,
        inner.width,
        inner.height.saturating_sub(filter_extra),
    );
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
        for &idx in visible.iter().take(end).skip(start) {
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
        let y = inner.y + inner.height.saturating_sub(1);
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
}

fn tree_row_text(app: &App, row: &TreeRow, width: usize) -> String {
    let g = app.glyphs;
    match row {
        TreeRow::Group {
            group,
            toggle,
            open,
            modified_count,
            ..
        } => {
            let arrow = if *open {
                g.tree_open()
            } else {
                g.tree_closed()
            };
            let mut text = format!("{} {}", arrow, group.title);
            if let Some(meta) = toggle {
                text.push(' ');
                text.push_str(&meta::formatted_value(&app.settings, meta));
            }
            if *modified_count > 0 {
                text.push(' ');
                text.push_str(g.modified_dot());
                text.push_str(&modified_count.to_string());
            }
            truncate(&text, width)
        }
        TreeRow::Setting {
            meta,
            depth,
            modified,
            last_child,
            leaf,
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
            let marker = if *modified {
                format!("{} ", g.modified_dot())
            } else {
                String::new()
            };
            let value = meta::formatted_value(&app.settings, meta);
            let fixed = format!("{}{}{}  ", prefix, marker, meta.label);
            let fixed_len = fixed.chars().count();
            let value_room = width.saturating_sub(fixed_len).max(4);
            format!("{}{}", fixed, truncate(&value, value_room))
        }
    }
}

fn tree_row_style(row: &TreeRow, is_selected: bool) -> Style {
    if is_selected {
        return theme::selected();
    }
    match row {
        TreeRow::Group {
            dimmed,
            modified_count,
            ..
        } => {
            if *dimmed {
                theme::dim()
            } else if *modified_count > 0 {
                theme::warn()
            } else {
                theme::bold()
            }
        }
        TreeRow::Setting {
            dimmed, modified, ..
        } => {
            if *dimmed {
                theme::dim()
            } else if *modified {
                theme::warn()
            } else {
                theme::base()
            }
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
        let main_w = rows_area.width.saturating_sub(1).max(1);
        let main_area = Rect::new(rows_area.x, rows_area.y, main_w, rows_area.height);
        let scroll_area = Rect::new(
            rows_area.x + main_w,
            rows_area.y,
            1.min(rows_area.width),
            rows_area.height,
        );
        let mut lines: Vec<Line> = Vec::new();
        for (idx, row) in rows
            .iter()
            .enumerate()
            .skip(app.setup.tree_scroll)
            .take(row_h)
        {
            let selected = idx == app.setup.selected_row;
            let text = tree_row_text(app, row, main_w.saturating_sub(1) as usize);
            lines.push(Line::from(Span::styled(
                text,
                tree_row_style(row, selected),
            )));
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
    let _ = width;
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
