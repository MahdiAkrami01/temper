// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::logs::{LogCategory, LogPriority, SeverityFilter};
use crate::tui::app::{App, LogsFocus};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, split_scrollbar, title_with_spinner, wrap_text,
};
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
    let loadsrc = app.logs.sources_rx.is_some();
    let title = title_with_spinner(
        app,
        &format!("Sources ({})", app.logs.sources.len()),
        loadsrc,
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), theme::bold()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if app.logs.sources.is_empty() {
        app.hitmap.add_scroll(inner, ScrollArea::LogSources);
        let line = if loadsrc {
            loading_line(app, "Discovering log sources")
        } else {
            Line::from(Span::styled("No log sources found.", theme::muted()))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), inner);
        return;
    }
    let rows = source_rows(app);
    let height = inner.height as usize;
    let g = app.glyphs;
    let build_visual = |width: usize| -> Vec<(Option<usize>, Line)> {
        let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
        for (pos, row) in rows.iter().enumerate() {
            match row {
                Row::Group(label) => visual.push((
                    None,
                    Line::from(Span::styled(
                        format!("{} {}", g.tree_open(), label),
                        theme::accent(),
                    )),
                )),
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
                    } else {
                        theme::base()
                    };
                    let title = source
                        .title
                        .strip_suffix(".service")
                        .unwrap_or(&source.title);
                    let prefix = format!("  {} ", connector);
                    let prefix_w = crate::tui::widgets::display_width(&prefix);
                    for (line_no, part) in wrap_text(title, width.saturating_sub(prefix_w).max(1))
                        .into_iter()
                        .enumerate()
                    {
                        let mut spans = Vec::new();
                        if line_no == 0 {
                            spans.push(Span::styled(
                                prefix.clone(),
                                Style::default().fg(theme::ACCENT_DIM).bg(theme::BG),
                            ));
                        } else {
                            spans.push(Span::styled(" ".repeat(prefix_w), theme::base()));
                        }
                        spans.push(Span::styled(part, style));
                        if line_no == 0 && source.failed {
                            spans.push(Span::styled(" [failed]", theme::err()));
                        }
                        visual.push((Some(*idx), Line::from(spans)));
                    }
                }
            }
        }
        visual
    };
    let mut visual = build_visual(inner.width as usize);
    let mut content_rect = inner;
    let mut track: Option<Rect> = None;
    if visual.len() > height && inner.width > 2 {
        let (cr, t) = split_scrollbar(inner, visual.len(), height);
        content_rect = cr;
        track = t;
        visual = build_visual(content_rect.width as usize);
    }
    let max_scroll = visual.len().saturating_sub(height);
    app.scroll_max.insert(ScrollArea::LogSources, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::LogSources);
    let selected = visual
        .iter()
        .position(|(idx, _)| *idx == Some(app.logs.source_idx))
        .unwrap_or(0);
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
    let mut entry_start = 0usize;
    let mut last: Option<usize> = None;
    for (pos, (idx, _)) in visual.iter().enumerate() {
        let Some(idx) = idx else {
            last = None;
            continue;
        };
        if last != Some(*idx) {
            entry_start = pos;
            last = Some(*idx);
        }
        if pos + 1 == visual.len() || visual[pos + 1].0 != Some(*idx) {
            let from = entry_start.max(start);
            let to = (pos + 1).min(start + height);
            if from < to {
                app.hitmap.add(
                    Rect::new(
                        content_rect.x,
                        content_rect.y + (from - start) as u16,
                        content_rect.width,
                        (to - from) as u16,
                    ),
                    HitAction::LogSourceRow(*idx),
                );
            }
        }
    }
    let total = visual.len();
    let lines: Vec<Line> = visual
        .into_iter()
        .skip(start)
        .take(height)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, height);
    }
}

fn priority_style(priority: LogPriority) -> Style {
    match priority {
        LogPriority::Crit | LogPriority::Error => theme::err(),
        LogPriority::Warn => theme::warn(),
        LogPriority::Notice => theme::accent(),
        LogPriority::Info => theme::muted(),
        LogPriority::Debug => theme::dim(),
    }
}

fn message_style(priority: LogPriority) -> Style {
    match priority {
        LogPriority::Crit | LogPriority::Error => theme::err(),
        LogPriority::Warn => theme::warn(),
        _ => theme::base(),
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
    let loading = app.logs.rx.is_some() || app.logs.live_rx.is_some();
    let title = title_with_spinner(app, &title, loading);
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

    let body = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(parts[1]);
    let query = app.logs.search.value().to_ascii_lowercase();
    let entries = crate::logs::entries_from_lines(&app.logs.lines);
    let plain_mode = entries
        .iter()
        .all(|e| e.timestamp.is_empty() && e.service.is_empty());
    let service_name =
        |raw: &str| -> String { raw.strip_suffix(".service").unwrap_or(raw).to_string() };
    let longest_service = entries
        .iter()
        .map(|e| crate::tui::widgets::display_width(&service_name(&e.service)))
        .max()
        .unwrap_or(0);
    let header_for = |width: usize| -> String {
        let time_w = if width >= 70 { 19 } else { 8 };
        let service_w = longest_service
            .clamp(8, 20)
            .min(width.saturating_sub(time_w + 31).max(8));
        if plain_mode {
            format!("{:<8} {}", "PRIO", "MESSAGE")
        } else {
            format!(
                "{:<time_w$} {:<8} {:<service_w$} {}",
                if time_w == 19 { "DATE" } else { "TIME" },
                "PRIO",
                "SERVICE",
                "MESSAGE"
            )
        }
    };
    let build_visual = |width: usize| -> Vec<Line> {
        let time_w = if width >= 70 { 19 } else { 8 };
        let service_w = longest_service
            .clamp(8, 20)
            .min(width.saturating_sub(time_w + 31).max(8));
        let mut visual: Vec<Line> = Vec::new();
        if app.logs.lines.is_empty() && app.logs.rx.is_some() {
            visual.push(loading_line(app, "Loading logs"));
        }
        for entry in entries.iter() {
            if !query.is_empty()
                && !entry.message.to_ascii_lowercase().contains(&query)
                && !entry.service.to_ascii_lowercase().contains(&query)
            {
                continue;
            }
            let prio_style = priority_style(entry.priority);
            let msg_style = message_style(entry.priority);
            let prio = format!("[{:<6}]", entry.priority.label());
            if entry.timestamp.is_empty() && entry.service.is_empty() {
                // Plain file/container output: no empty DATE/SERVICE gap.
                let prefix = format!("{} ", prio);
                let prefix_w = crate::tui::widgets::display_width(&prefix);
                for (i, chunk) in wrap_text(&entry.message, width.saturating_sub(prefix_w))
                    .into_iter()
                    .enumerate()
                {
                    if i == 0 {
                        visual.push(Line::from(vec![
                            Span::styled(prio.clone(), prio_style),
                            Span::styled(format!(" {}", chunk), msg_style),
                        ]));
                    } else {
                        visual.push(Line::from(Span::styled(
                            format!("{}{}", " ".repeat(prefix_w), chunk),
                            msg_style,
                        )));
                    }
                }
                continue;
            }
            let service = service_name(&entry.service);
            let stamp = if time_w == 8 {
                entry
                    .timestamp
                    .rsplit(' ')
                    .next()
                    .unwrap_or(&entry.timestamp)
                    .to_string()
            } else {
                entry.timestamp.clone()
            };
            let prefix = format!("{:<time_w$} {} {:<service_w$} ", stamp, prio, service);
            let prefix_w = crate::tui::widgets::display_width(&prefix);
            if prefix_w + 12 <= width {
                for (i, chunk) in wrap_text(&entry.message, width - prefix_w)
                    .into_iter()
                    .enumerate()
                {
                    if i == 0 {
                        visual.push(Line::from(vec![
                            Span::styled(format!("{:<time_w$} ", stamp), theme::muted()),
                            Span::styled(format!("{} ", prio), prio_style),
                            Span::styled(format!("{:<service_w$} ", service), theme::accent()),
                            Span::styled(chunk, msg_style),
                        ]));
                    } else {
                        visual.push(Line::from(Span::styled(
                            format!("{}{}", " ".repeat(prefix_w), chunk),
                            msg_style,
                        )));
                    }
                }
            } else {
                for part in wrap_text(&format!("{} {} {}", entry.timestamp, prio, service), width) {
                    visual.push(Line::from(Span::styled(part, theme::muted())));
                }
                for part in wrap_text(&entry.message, width.saturating_sub(2)) {
                    visual.push(Line::from(Span::styled(format!("  {}", part), msg_style)));
                }
            }
        }
        visual
    };
    let view_rows = body[1].height as usize;
    let mut visual = build_visual(width);
    let mut content_rect = body[1];
    let mut track: Option<Rect> = None;
    if visual.len() > view_rows && body[1].width > 2 {
        let (cr, t) = split_scrollbar(body[1], visual.len(), view_rows);
        content_rect = cr;
        track = t;
        visual = build_visual(content_rect.width as usize);
    }
    let header = header_for(content_rect.width as usize);
    let header_rect = Rect::new(
        content_rect.x,
        body[0].y,
        content_rect.width,
        body[0].height,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(header, theme::bold()))).style(theme::base()),
        header_rect,
    );
    let max_scroll = visual.len().saturating_sub(view_rows);
    app.scroll_max.insert(ScrollArea::Logs, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::Logs);
    if app.logs.auto_scroll {
        app.logs.scroll = max_scroll;
    } else {
        app.logs.scroll = app.logs.scroll.min(max_scroll);
    }
    let scroll = app.logs.scroll;
    let total = visual.len();
    let lines: Vec<Line> = visual.into_iter().skip(scroll).collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, scroll, total, view_rows);
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let left_w = if area.width < 100 { 26 } else { 32 };
    let chunks = Layout::horizontal([Constraint::Length(left_w), Constraint::Min(0)])
        .spacing(1)
        .split(area);
    render_sources(frame, chunks[0], app);
    render_viewer(frame, chunks[1], app);
}
