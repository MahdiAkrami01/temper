// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::logs::{LogCategory, SeverityFilter};
use crate::tui::app::{App, LogsFocus};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, wrap_text};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn pane_border(app: &App, focused: bool) -> Style {
    if focused && app.content_focused() {
        theme::border_focus()
    } else {
        theme::border()
    }
}

enum Row {
    Group(&'static str),
    Source(usize),
}

fn source_rows(app: &App) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut last: Option<LogCategory> = None;
    for (idx, source) in app.logs.sources.iter().enumerate() {
        if last != Some(source.category) {
            rows.push(Row::Group(source.category.label()));
            last = Some(source.category);
        }
        rows.push(Row::Source(idx));
    }
    rows
}

fn render_sources(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.logs.focus == LogsFocus::Sources;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(
            format!(" Sources ({}) ", app.logs.sources.len()),
            theme::bold(),
        ));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    app.hitmap.add_scroll(inner, ScrollArea::LogSources);
    if app.logs.sources.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Discovering log sources…",
                theme::muted(),
            )))
            .style(theme::base()),
            inner,
        );
        return;
    }
    let rows = source_rows(app);
    let height = inner.height as usize;
    let selected = rows
        .iter()
        .position(|r| matches!(r, Row::Source(idx) if *idx == app.logs.source_idx))
        .unwrap_or(0);
    let max_scroll = rows.len().saturating_sub(height);
    app.scroll_max.insert(ScrollArea::LogSources, max_scroll);
    if app.logs.last_source_idx != app.logs.source_idx {
        if selected < app.logs.sources_scroll {
            app.logs.sources_scroll = selected;
        } else if selected >= app.logs.sources_scroll + height {
            app.logs.sources_scroll = selected + 1 - height;
        }
        app.logs.last_source_idx = app.logs.source_idx;
    }
    app.logs.sources_scroll = app.logs.sources_scroll.min(max_scroll);
    let start = app.logs.sources_scroll;
    let g = app.glyphs;
    let mut lines: Vec<Line> = Vec::new();
    for (pos, row) in rows.iter().enumerate().skip(start).take(height) {
        let y = inner.y + (pos - start) as u16;
        match row {
            Row::Group(label) => {
                lines.push(Line::from(Span::styled(
                    format!("{} {}", g.tree_open(), label),
                    theme::accent(),
                )));
            }
            Row::Source(idx) => {
                let source = &app.logs.sources[*idx];
                let last = rows
                    .get(pos + 1)
                    .map(|r| !matches!(r, Row::Source(_)))
                    .unwrap_or(true);
                let connector = if last {
                    g.branch_last()
                } else {
                    g.branch_mid()
                };
                let active = *idx == app.logs.source_idx;
                let style = if active && focused {
                    theme::selected()
                } else if active {
                    theme::accent()
                } else if source.failed {
                    theme::err()
                } else {
                    theme::base()
                };
                let detail = if source.detail.is_empty() {
                    String::new()
                } else {
                    format!("  ({})", source.detail)
                };
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("  {} ", connector),
                        Style::default().fg(theme::ACCENT_DIM).bg(theme::BG),
                    ),
                    Span::styled(format!("{}{}", source.title, detail), style),
                ]));
                app.hitmap.add(
                    Rect::new(inner.x, y, inner.width, 1),
                    HitAction::LogSourceRow(*idx),
                );
            }
        }
    }
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

fn severity_style(line: &str) -> Style {
    let lower = line.to_ascii_lowercase();
    if ["error", "fail", "panic", "crit", "emerg", "alert"]
        .iter()
        .any(|n| lower.contains(n))
    {
        theme::err()
    } else if lower.contains("warn") {
        theme::warn()
    } else {
        theme::base()
    }
}

fn render_viewer(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.logs.focus == LogsFocus::Viewer;
    let title = app
        .logs
        .sources
        .get(app.logs.source_idx)
        .map(|s| s.title.clone())
        .unwrap_or_else(|| "Logs".to_string());
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let parts = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(inner);
    let width = inner.width as usize;

    let mut controls: Vec<Span> = Vec::new();
    let mut x = 0usize;
    let pills = [
        (SeverityFilter::All, "All"),
        (SeverityFilter::Warn, "Warn+"),
        (SeverityFilter::Error, "Error+"),
    ];
    for (i, (severity, label)) in pills.iter().enumerate() {
        if i > 0 {
            controls.push(Span::styled(" ", theme::dim()));
            x += 1;
        }
        let text = format!(" {} ", label);
        let w = crate::tui::widgets::display_width(&text);
        app.hitmap.add(
            Rect::new(parts[0].x + x as u16, parts[0].y, w as u16, 1),
            HitAction::LogSeverity(i),
        );
        let style = if app.logs.severity == *severity {
            Style::default()
                .fg(theme::BG)
                .bg(theme::ACCENT)
                .add_modifier(Modifier::BOLD)
        } else {
            theme::muted()
        };
        controls.push(Span::styled(text, style));
        x += w;
    }
    let live_text = format!(" [L] Live: {} ", if app.logs.live { "ON" } else { "OFF" });
    let live_w = crate::tui::widgets::display_width(&live_text);
    if x + live_w <= width {
        app.hitmap.add(
            Rect::new(parts[0].x + x as u16, parts[0].y, live_w as u16, 1),
            HitAction::LogToggleLive,
        );
        controls.push(Span::styled(
            live_text,
            if app.logs.live {
                theme::ok()
            } else {
                theme::muted()
            },
        ));
        x += live_w;
    }
    let query = app.logs.search.value();
    let search_text = if app.logs.search_editing {
        format!(" /{}▏", query)
    } else if query.is_empty() {
        " [/] Search".to_string()
    } else {
        format!(" /{}", query)
    };
    let search_w = crate::tui::widgets::display_width(&search_text);
    if x + search_w <= width {
        app.hitmap.add(
            Rect::new(parts[0].x + x as u16, parts[0].y, search_w as u16, 1),
            HitAction::LogSearch,
        );
        controls.push(Span::styled(search_text, theme::dim()));
    }
    frame.render_widget(
        Paragraph::new(Line::from(controls)).style(theme::base()),
        parts[0],
    );

    let query = app.logs.search.value().to_ascii_lowercase();
    let mut visual: Vec<Line> = Vec::new();
    if app.logs.lines.is_empty() && app.logs.rx.is_some() {
        visual.push(Line::from(Span::styled("Loading logs…", theme::muted())));
    }
    for raw in &app.logs.lines {
        if !query.is_empty() && !raw.to_ascii_lowercase().contains(&query) {
            continue;
        }
        let style = severity_style(raw);
        for part in wrap_text(raw, width) {
            visual.push(Line::from(Span::styled(part, style)));
        }
    }
    let max_scroll = visual.len().saturating_sub(parts[1].height as usize);
    app.scroll_max.insert(ScrollArea::Logs, max_scroll);
    app.hitmap.add_scroll(parts[1], ScrollArea::Logs);
    if app.logs.auto_scroll {
        app.logs.scroll = max_scroll;
    } else {
        app.logs.scroll = app.logs.scroll.min(max_scroll);
    }
    let scroll = app.logs.scroll;
    let lines: Vec<Line> = visual.into_iter().skip(scroll).collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), parts[1]);
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let left_w = if area.width < 100 { 26 } else { 32 };
    let chunks = Layout::horizontal([Constraint::Length(left_w), Constraint::Min(0)])
        .spacing(1)
        .split(area);
    render_sources(frame, chunks[0], app);
    render_viewer(frame, chunks[1], app);
}
