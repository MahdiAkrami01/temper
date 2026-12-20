// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    padded_inner, render_action_bar, value_lines, value_lines_selected, wrap_text,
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

fn build_spans(visual: &[(Option<usize>, Line)]) -> Vec<(usize, usize, usize)> {
    let mut spans: Vec<(usize, usize, usize)> = Vec::new();
    for (pos, (idx, _)) in visual.iter().enumerate() {
        let Some(idx) = idx else { continue };
        match spans.last_mut() {
            Some(last) if last.0 == *idx => last.2 += 1,
            _ => spans.push((*idx, pos, 1)),
        }
    }
    spans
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

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = app.file_rows();
    let block = frame_block(&format!("Files ({})", rows.len()), app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let mut top: Vec<Line> = Vec::new();
    for part in wrap_text(&format!("Path: {}", app.files.cwd), width) {
        top.push(Line::from(Span::styled(part, theme::accent())));
    }
    if app.files.filter_editing || !app.files.filter.value().is_empty() {
        let label = if app.files.filter_editing {
            "Filter (editing): "
        } else {
            "Filter: "
        };
        top.push(Line::from(vec![
            Span::styled(label, theme::accent()),
            Span::styled(app.files.filter.value().to_string(), theme::bold()),
        ]));
    }
    if let Some(msg) = &app.files.message {
        for part in wrap_text(msg, width).into_iter().take(3) {
            top.push(Line::from(Span::styled(part, theme::ok())));
        }
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let top_h = (top.len() as u16).min(body.height);
    let split = Layout::vertical([Constraint::Length(top_h), Constraint::Min(0)]).split(body);
    if top_h > 0 {
        let shown: Vec<Line> = top.into_iter().take(top_h as usize).collect();
        frame.render_widget(Paragraph::new(shown).style(theme::base()), split[0]);
    }
    let list_area = split[1];
    if list_area.width > 0 && list_area.height > 0 {
        let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
        if rows.is_empty() {
            let text = if !app.files.loaded && app.files.rx.is_some() {
                "Reading directory"
            } else if !app.files.filter.value().trim().is_empty() {
                "No matching files."
            } else {
                "Empty directory."
            };
            visual.push((None, Line::from(Span::styled(text, theme::muted()))));
        } else {
            let selected = app.files.selected.min(rows.len() - 1);
            for (idx, entry) in rows.iter().enumerate() {
                let label = if entry.is_dir {
                    format!("{}/", entry.name)
                } else if entry.is_symlink {
                    format!("{} ->", entry.name)
                } else {
                    entry.name.clone()
                };
                let value = format!(
                    "{:04o}  {}:{}  {}  {}",
                    entry.mode & 0o7777,
                    entry.owner,
                    entry.group,
                    if entry.is_dir {
                        "dir".to_string()
                    } else {
                        format_size(entry.size)
                    },
                    entry.modified
                );
                let lines = if idx == selected {
                    value_lines_selected(&label, &value, width)
                } else {
                    value_lines(&label, &value, width)
                };
                visual.extend(lines.into_iter().map(|line| (Some(idx), line)));
            }
        }
        let spans = build_spans(&visual);
        let view_rows = list_area.height as usize;
        let max_scroll = visual.len().saturating_sub(view_rows);
        let selected = app.files.selected.min(rows.len().saturating_sub(1));
        if !rows.is_empty() && app.files.last_selected != Some(selected) {
            app.files.scroll =
                selection_offset(&spans, selected, app.files.scroll, view_rows, max_scroll);
            app.files.last_selected = Some(selected);
        }
        app.files.scroll = app.files.scroll.min(max_scroll);
        let offset = app.files.scroll;
        app.scroll_max.insert(ScrollArea::FilesList, max_scroll);
        app.hitmap.add_scroll(list_area, ScrollArea::FilesList);
        for (idx, entry_start, h) in &spans {
            let from = (*entry_start).max(offset);
            let to = (*entry_start + *h).min(offset + view_rows);
            if from < to {
                app.hitmap.add(
                    Rect::new(
                        list_area.x,
                        list_area.y + (from - offset) as u16,
                        list_area.width,
                        (to - from) as u16,
                    ),
                    HitAction::FileRow(*idx),
                );
            }
        }
        let lines: Vec<Line> = visual
            .into_iter()
            .skip(offset)
            .take(view_rows)
            .map(|(_, line)| line)
            .collect();
        frame.render_widget(Paragraph::new(lines).style(theme::base()), list_area);
    }
    render_action_bar(
        frame,
        chunks[1],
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
