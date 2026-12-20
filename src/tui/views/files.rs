// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    pad_to_width, padded_inner, render_action_bar, render_sortable_header, truncate_width,
    wrap_text,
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

fn format_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.1}G", bytes as f64 / (1024.0 * 1024.0 * 1024.0))
    } else if bytes >= 1024 * 1024 {
        format!("{:.1}M", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{}K", bytes / 1024)
    } else {
        format!("{}B", bytes)
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = app.file_rows();
    let block = frame_block(&format!("Files ({})", rows.len()), app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let path_lines: Vec<Line> = wrap_text(&format!("Path: {}", app.files.cwd), width)
        .into_iter()
        .take(2)
        .map(|part| Line::from(Span::styled(part, theme::accent())))
        .collect();
    let path_h = path_lines.len() as u16;
    let filter_active = app.files.filter_editing || !app.files.filter.value().is_empty();
    let filter_h = u16::from(filter_active);
    let msg_lines: Vec<Line> = app
        .files
        .message
        .as_deref()
        .map(|msg| {
            wrap_text(msg, width)
                .into_iter()
                .take(2)
                .map(|part| Line::from(Span::styled(part, theme::ok())))
                .collect()
        })
        .unwrap_or_default();
    let msg_h = msg_lines.len() as u16;
    let selected_entry = rows
        .get(app.files.selected.min(rows.len().saturating_sub(1)))
        .cloned();
    let detail_lines: Vec<Line> = selected_entry
        .as_ref()
        .map(|entry| {
            wrap_text(&entry.path, width)
                .into_iter()
                .take(2)
                .map(|part| Line::from(Span::styled(part, theme::muted())))
                .collect()
        })
        .unwrap_or_default();
    let detail_h = detail_lines.len() as u16;
    let chunks = Layout::vertical([
        Constraint::Length(path_h),
        Constraint::Length(filter_h),
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(detail_h),
        Constraint::Length(1),
    ])
    .split(inner);
    if path_h > 0 {
        frame.render_widget(Paragraph::new(path_lines).style(theme::base()), chunks[0]);
    }
    if filter_active {
        let label = if app.files.filter_editing {
            "Filter (editing): "
        } else {
            "Filter: "
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(label, theme::accent()),
                Span::styled(app.files.filter.value().to_string(), theme::bold()),
            ]))
            .style(theme::base()),
            chunks[1],
        );
    }
    let mode_w = 6usize;
    let owner_w = rows
        .iter()
        .map(|e| e.owner.len() + e.group.len() + 1)
        .max()
        .unwrap_or(10)
        .clamp(10, 24);
    let size_w = 8usize;
    let modified_w = 16usize;
    let fixed = mode_w + owner_w + size_w + modified_w + 4;
    let name_w = width.saturating_sub(fixed).max(10);
    let columns: Vec<(&str, usize)> = vec![
        ("NAME", name_w),
        ("MODE", mode_w),
        ("OWNER", owner_w),
        ("SIZE", size_w),
        ("MODIFIED", modified_w),
    ];
    render_sortable_header(
        frame,
        chunks[2],
        app,
        &columns,
        app.files.sort_col,
        app.files.sort_dir,
    );
    let list_area = chunks[3];
    if list_area.width == 0 || list_area.height == 0 {
        return;
    }
    let view_rows = list_area.height as usize;
    let max_scroll = rows.len().saturating_sub(view_rows);
    let selected = app.files.selected.min(rows.len().saturating_sub(1));
    app.scroll_max.insert(ScrollArea::FilesList, max_scroll);
    app.hitmap.add_scroll(list_area, ScrollArea::FilesList);
    if app.files.last_selected != Some(selected) {
        let mut s = app.files.scroll;
        if selected < s {
            s = selected;
        } else if selected >= s + view_rows {
            s = selected + 1 - view_rows;
        }
        app.files.scroll = s.min(max_scroll);
        app.files.last_selected = Some(selected);
    }
    app.files.scroll = app.files.scroll.min(max_scroll);
    let offset = app.files.scroll;
    if rows.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                if !app.files.loaded && app.files.rx.is_some() {
                    "Reading directory"
                } else if !app.files.filter.value().trim().is_empty() {
                    "No matching files."
                } else {
                    "Empty directory."
                },
                theme::muted(),
            )))
            .style(theme::base()),
            list_area,
        );
    } else {
        let mut lines: Vec<Line> = Vec::new();
        for (idx, entry) in rows.iter().enumerate().skip(offset).take(view_rows) {
            let name = if entry.is_dir {
                format!("{}/", entry.name)
            } else if entry.is_symlink {
                format!("{}@", entry.name)
            } else {
                entry.name.clone()
            };
            let name = truncate_width(&name, name_w);
            let owner = format!("{}:{}", entry.owner, entry.group);
            let mut text = format!(
                "{:<name_w$} {:>mode_w$o} {:<owner_w$} {:>size_w$} {:<modified_w$}",
                name,
                entry.mode & 0o7777,
                owner,
                if entry.is_dir {
                    "-".to_string()
                } else {
                    format_size(entry.size)
                },
                entry.modified,
            );
            let style = if idx == selected {
                text = pad_to_width(&text, width);
                theme::selected()
            } else if entry.is_dir {
                theme::accent()
            } else if entry.is_symlink {
                theme::warn()
            } else {
                theme::base()
            };
            app.hitmap.add(
                Rect::new(
                    list_area.x,
                    list_area.y + (idx - offset) as u16,
                    list_area.width,
                    1,
                ),
                HitAction::FileRow(idx),
            );
            lines.push(Line::from(Span::styled(text, style)));
        }
        frame.render_widget(Paragraph::new(lines).style(theme::base()), list_area);
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[4]);
    }
    if detail_h > 0 {
        frame.render_widget(Paragraph::new(detail_lines).style(theme::base()), chunks[5]);
    }
    render_action_bar(
        frame,
        chunks[6],
        app,
        &[
            ("[/] Filter", "/"),
            ("[n] File", "n"),
            ("[N] Dir", "N"),
            ("[m] Move", "m"),
            ("[p] Chmod", "p"),
            ("[o] Chown", "o"),
            ("[z] Tar", "z"),
            ("[x] Del", "x"),
            ("[.] Dot", "."),
            ("[r] Refresh", "r"),
        ],
    );
}
