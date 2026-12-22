// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::sys::MODULE_ORDER;
use crate::tui::app::{App, Focus};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::meta::{self, SettingKind, SettingMeta, TreeRow};
use crate::tui::theme;
use crate::tui::widgets::{
    display_width, draw_scrollbar, pad_to_width, padded_inner, split_scrollbar, wrap_styled_spans,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn truncate(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = display_width(&ch.to_string());
        if used + w > max {
            break;
        }
        out.push(ch);
        used += w;
    }
    out
}

fn fg(color: ratatui::style::Color) -> Style {
    Style::default().fg(color)
}

fn module_row_spans(app: &App, module: &'static str) -> Vec<Span<'static>> {
    let g = app.glyphs;
    let info = meta::module_info(module);
    let idx = MODULE_ORDER.iter().position(|m| *m == module).unwrap_or(0);
    let selected = app.selected.get(idx).copied().unwrap_or(false);
    let modified = meta::module_modified_count(&app.settings, &app.applied_settings, module);
    let check = if selected {
        g.box_checked()
    } else {
        g.box_unchecked()
    };
    let mut spans = vec![
        Span::styled(
            format!("{} ", check),
            fg(if selected { theme::OK } else { theme::MUTED }),
        ),
        Span::styled(
            format!("{:<11}", info.map(|i| i.short).unwrap_or(module)),
            if selected {
                fg(theme::TEXT).add_modifier(ratatui::style::Modifier::BOLD)
            } else {
                fg(theme::MUTED)
            },
        ),
    ];
    if modified > 0 {
        spans.push(Span::styled(
            format!("{}{}", g.modified_dot(), modified),
            fg(theme::WARN).add_modifier(ratatui::style::Modifier::BOLD),
        ));
    } else if app.applied_modules[idx] {
        spans.push(Span::styled("applied".to_string(), fg(theme::OK)));
    }
    spans
}

fn render_modules(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.setup.focus == Focus::Modules && app.content_focused();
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
    let inner = padded_inner(&block, area);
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
    let visible = app.visible_modules();
    let current_pos = visible
        .iter()
        .position(|i| *i == app.setup.module_idx)
        .unwrap_or(0);
    let row_h = list_area.height as usize;
    let max_scroll = visible.len().saturating_sub(row_h);
    app.scroll_max.insert(ScrollArea::SetupModules, max_scroll);
    app.hitmap.add_scroll(list_area, ScrollArea::SetupModules);
    if row_h > 0 {
        // Only follow the selection when it actually moved. Wheel scrolling
        // changes module_scroll alone, so re-running this every frame would
        // snap the viewport back to the selected row.
        if app.setup.last_module_pos != current_pos {
            if current_pos < app.setup.module_scroll {
                app.setup.module_scroll = current_pos;
            } else if current_pos >= app.setup.module_scroll + row_h {
                app.setup.module_scroll = current_pos + 1 - row_h;
            }
            app.setup.last_module_pos = current_pos;
        }
        app.setup.module_scroll = app.setup.module_scroll.min(max_scroll);
        let build = |_width: u16| -> Vec<Line<'static>> {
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
                let _ = pos;
            }
            if visible.is_empty() {
                lines.push(Line::from(Span::styled(
                    " No modules match the filter",
                    theme::muted(),
                )));
            }
            lines
        };
        let mut lines = build(list_area.width);
        let (mut content_rect, mut track) = split_scrollbar(list_area, visible.len(), row_h);
        if track.is_some() && content_rect.width > 0 {
            lines = build(content_rect.width);
            (content_rect, track) = split_scrollbar(list_area, visible.len(), row_h);
        }
        let main_w = content_rect.width.max(1);
        let start = app.setup.module_scroll.min(visible.len());
        let end = (app.setup.module_scroll + row_h).min(visible.len());
        for (rel, (_, &idx)) in visible.iter().enumerate().take(end).skip(start).enumerate() {
            let y = content_rect.y + rel as u16;
            app.hitmap.add(
                Rect::new(content_rect.x, y, main_w, 1),
                HitAction::SetupModule(idx),
            );
            app.hitmap.add(
                Rect::new(content_rect.x, y, 5.min(main_w), 1),
                HitAction::SetupModuleToggle(idx),
            );
        }
        let total = visible.len();
        frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
        if let Some(track) = track {
            draw_scrollbar(
                frame,
                track,
                app.glyphs,
                app.setup.module_scroll,
                total,
                row_h,
            );
        }
    }
    if filter_extra > 0 {
        let y = inner.y + inner.height.saturating_sub(action_row + 1);
        let line = if app.setup.filter_editing {
            format!("/{}▏", app.setup.filter)
        } else {
            format!("Filter: {}", app.setup.filter)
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
        let items: [(&str, HitAction); 2] = [
            ("[a] All", HitAction::FooterKey("a".into())),
            ("[n] None", HitAction::FooterKey("n".into())),
        ];
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut col = 0u16;
        for (label, action) in items {
            let piece = format!("{} ", label);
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

fn tree_value_text(app: &App, meta: &SettingMeta) -> String {
    match meta.kind {
        SettingKind::Bool => {
            if crate::config::is_truthy(app.settings.get(meta.key)) {
                app.glyphs.box_checked().to_string()
            } else {
                app.glyphs.box_unchecked().to_string()
            }
        }
        _ => meta::formatted_value(&app.settings, meta),
    }
}

fn dim_lines(lines: Vec<Line<'static>>) -> Vec<Line<'static>> {
    lines
        .into_iter()
        .map(|line| {
            let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
            Line::from(Span::styled(text, theme::dim()))
        })
        .collect()
}

fn semantic_spans(app: &App, text: &str) -> Vec<Span<'static>> {
    let g = app.glyphs;
    if text.is_empty() {
        return vec![Span::styled("(empty)".to_string(), theme::muted())];
    }
    let style = if text == g.box_checked() {
        theme::ok()
    } else if text == g.box_unchecked() || (text.starts_with('(') && text.ends_with(')')) {
        theme::muted()
    } else {
        theme::base()
    };
    vec![Span::styled(text.to_string(), style)]
}

fn selected_line(line: Line<'static>, width: usize) -> Line<'static> {
    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    Line::from(Span::styled(pad_to_width(&text, width), theme::selected()))
}

/// `label ──── value` with styled label segments and styled value spans.
fn leader_lines(
    label_spans: Vec<Span<'static>>,
    value_spans: Vec<Span<'static>>,
    width: usize,
    selected: bool,
) -> Vec<Line<'static>> {
    let width = width.max(1);
    let label_w: usize = label_spans.iter().map(|s| display_width(&s.content)).sum();
    let value_w: usize = value_spans.iter().map(|s| display_width(&s.content)).sum();
    if width >= 4 && label_w + 3 + value_w <= width {
        let fill = width.saturating_sub(label_w + value_w + 2).max(1);
        let mut spans = label_spans;
        spans.push(Span::styled(" ".to_string(), theme::border()));
        spans.push(Span::styled("─".repeat(fill), theme::border()));
        spans.push(Span::styled(" ".to_string(), theme::border()));
        spans.extend(value_spans);
        let line = Line::from(spans);
        return vec![if selected {
            selected_line(line, width)
        } else {
            line
        }];
    }
    let hanging = label_w + 4;
    let chunks = wrap_styled_spans(value_spans, width.saturating_sub(hanging).max(1));
    let mut out = Vec::new();
    for (i, chunk) in chunks.into_iter().enumerate() {
        let mut spans: Vec<Span<'static>> = Vec::new();
        if i == 0 {
            spans.extend(label_spans.clone());
            spans.push(Span::styled(" ── ".to_string(), theme::border()));
        } else {
            spans.push(Span::styled(" ".repeat(hanging), theme::border()));
        }
        spans.extend(chunk);
        let line = Line::from(spans);
        out.push(if selected {
            selected_line(line, width)
        } else {
            line
        });
    }
    out
}

fn tree_row_lines(app: &App, row: &TreeRow, width: usize, selected: bool) -> Vec<Line<'static>> {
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
            let mut label = format!("{} {}", arrow, group.title);
            if *modified_count > 0 {
                label.push_str(&format!(" {}{}", g.modified_dot(), modified_count));
            }
            let label_style = if selected {
                theme::selected()
            } else {
                theme::accent().add_modifier(Modifier::BOLD)
            };
            let value_spans = toggle
                .map(|m| semantic_spans(app, &tree_value_text(app, m)))
                .unwrap_or_default();
            let lines = leader_lines(
                vec![Span::styled(label, label_style)],
                value_spans,
                width,
                selected,
            );
            if *dimmed && !selected {
                dim_lines(lines)
            } else {
                lines
            }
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
                format!("{} ", g.bullet())
            } else if *depth == 0 {
                String::new()
            } else if *last_child {
                format!("{} ", g.branch_last())
            } else {
                format!("{} ", g.branch_mid())
            };
            let marker = if *modified {
                format!("{} ", g.modified_dot())
            } else {
                String::new()
            };
            let label_style = if selected {
                theme::selected()
            } else if *dimmed {
                theme::muted()
            } else {
                theme::base()
            };
            let mut label_spans: Vec<Span<'static>> = Vec::new();
            if !prefix.is_empty() {
                label_spans.push(Span::styled(prefix, theme::border()));
            }
            if !marker.is_empty() {
                label_spans.push(Span::styled(marker, theme::warn()));
            }
            label_spans.push(Span::styled(meta.label.to_string(), label_style));
            let value_spans = semantic_spans(app, &tree_value_text(app, meta));
            let lines = leader_lines(label_spans, value_spans, width, selected);
            if *dimmed && !selected {
                dim_lines(lines)
            } else {
                lines
            }
        }
    }
}

fn render_tree(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.setup.focus == Focus::Tree && app.content_focused();
    let module = app.current_module();
    let info = meta::module_info(module);
    let title = format!(" {} settings ", info.map(|i| i.name).unwrap_or(module));
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(if focused {
            theme::border_focus()
        } else {
            theme::border()
        })
        .style(theme::base())
        .title(Span::styled(title, theme::bold()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let rows_area = inner;
    let rows = app.current_tree_rows();
    let row_h = rows_area.height as usize;
    let selected_row = app.setup.selected_row;
    let build = |width: usize| -> Vec<(Option<usize>, Line<'static>)> {
        let mut flat: Vec<(Option<usize>, Line<'static>)> = Vec::new();
        for (idx, row) in rows.iter().enumerate() {
            // Visual break between top-level groups so they scan as blocks.
            if idx > 0 && matches!(row, TreeRow::Group { .. }) {
                flat.push((None, Line::from("")));
            }
            for line in tree_row_lines(app, row, width, idx == selected_row) {
                flat.push((Some(idx), line));
            }
        }
        flat
    };
    let mut flat = build(rows_area.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(rows_area, flat.len(), row_h);
    if track.is_some() && content_rect.width > 0 {
        flat = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(rows_area, flat.len(), row_h);
    }
    let main_w = content_rect.width.max(1);
    let mut heights = vec![0usize; rows.len()];
    let mut starts = vec![0usize; rows.len()];
    for (pos, (idx, _)) in flat.iter().enumerate() {
        if let Some(idx) = idx {
            if heights[*idx] == 0 {
                starts[*idx] = pos;
            }
            heights[*idx] += 1;
        }
    }
    let total = flat.len();
    let max_scroll = total.saturating_sub(row_h);
    app.scroll_max.insert(ScrollArea::SetupTree, max_scroll);
    if row_h > 0 {
        // Follow the selection only when it moved; wheel scrolling changes
        // tree_scroll alone and must persist across frames.
        if app.setup.last_tree_row != selected_row {
            let start = starts.get(selected_row).copied().unwrap_or(0);
            let h = heights.get(selected_row).copied().unwrap_or(1);
            if start < app.setup.tree_scroll {
                app.setup.tree_scroll = start;
            } else if start + h > app.setup.tree_scroll + row_h {
                app.setup.tree_scroll = start + h - row_h;
            }
            app.setup.last_tree_row = selected_row;
        }
        app.setup.tree_scroll = app.setup.tree_scroll.min(max_scroll);
        app.hitmap.add_scroll(content_rect, ScrollArea::SetupTree);
        let mut lines: Vec<Line> = Vec::new();
        let mut runs: Vec<(usize, u16, u16)> = Vec::new();
        for (rel, (idx, line)) in flat
            .iter()
            .skip(app.setup.tree_scroll)
            .take(row_h)
            .enumerate()
        {
            lines.push(line.clone());
            if let Some(idx) = idx {
                match runs.last_mut() {
                    Some(last) if last.0 == *idx => last.2 += 1,
                    _ => runs.push((*idx, rel as u16, 1)),
                }
            }
        }
        for (idx, y, h) in runs {
            app.hitmap.add(
                Rect::new(content_rect.x, content_rect.y + y, main_w, h),
                HitAction::SetupRow(idx),
            );
        }
        if rows.is_empty() {
            lines.push(Line::from(Span::styled(
                "No matching settings in this module",
                theme::muted(),
            )));
        }
        frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
        if let Some(track) = track {
            draw_scrollbar(
                frame,
                track,
                app.glyphs,
                app.setup.tree_scroll,
                total,
                row_h,
            );
        }
    }
}

fn render_setup_actions(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let count = app.selection_count();
    let mut entries: Vec<(String, Style, HitAction)> = vec![
        (
            format!("[r] Review & Apply ({})", count),
            if count > 0 {
                theme::ok()
            } else {
                theme::muted()
            },
            HitAction::FooterKey("r".into()),
        ),
        (
            "[p] Presets".to_string(),
            theme::accent(),
            HitAction::OpenPresets,
        ),
        (
            "[k] Packages".to_string(),
            theme::accent(),
            HitAction::OpenPackages,
        ),
        (
            "[/] Filter".to_string(),
            theme::accent(),
            HitAction::FooterKey("/".into()),
        ),
        (
            "[R] Reset".to_string(),
            theme::accent(),
            HitAction::FooterKey("R".into()),
        ),
    ];
    if app.current_module() == "proxy" {
        entries.push((
            "[o] Proxy ON".to_string(),
            theme::accent(),
            HitAction::FooterKey("o".into()),
        ));
        entries.push((
            "[f] Proxy OFF".to_string(),
            theme::accent(),
            HitAction::FooterKey("f".into()),
        ));
        entries.push((
            "[t] Targets".to_string(),
            theme::accent(),
            HitAction::OpenProxyTargets,
        ));
    }
    let inset = if area.width >= 4 { 1u16 } else { 0 };
    let bar_x = area.x + inset;
    let bar_w = area.width.saturating_sub(inset * 2);
    let mut x = 0u16;
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (label, style, action) in entries {
        let w = display_width(&label) as u16;
        if x + w > bar_w {
            break;
        }
        app.hitmap.add(Rect::new(bar_x + x, area.y, w, 1), action);
        spans.push(Span::styled(label, style));
        spans.push(Span::styled("  ".to_string(), theme::base()));
        x += w + 2;
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme::base()),
        Rect::new(bar_x, area.y, bar_w, 1),
    );
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    app.ensure_visible_module();
    app.clamp_tree_selection();
    let rows = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(area);
    let left_w = if rows[0].width < 90 { 26 } else { 28 };
    let chunks = Layout::horizontal([Constraint::Length(left_w), Constraint::Min(0)])
        .spacing(1)
        .split(rows[0]);
    render_modules(frame, chunks[0], app);
    render_tree(frame, chunks[1], app);
    render_setup_actions(frame, rows[1], app);
}
