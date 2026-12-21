// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::sys::LogLevel;
use crate::tui::app::{App, RunStatus};
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::{
    display_width, draw_scrollbar, meter_spans, padded_inner, split_scrollbar, title_with_spinner,
};
use ratatui::layout::{Constraint, Layout, Rect};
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

fn log_style(level: LogLevel) -> ratatui::style::Style {
    match level {
        LogLevel::Info => theme::base(),
        LogLevel::Ok => theme::ok(),
        LogLevel::Warn => theme::warn(),
        LogLevel::Error => theme::err(),
        LogLevel::Debug => theme::dim(),
        LogLevel::Section => theme::accent(),
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let running = app
        .runner
        .as_ref()
        .map(|r| {
            r.modules
                .iter()
                .any(|m| matches!(m.status, RunStatus::Pending | RunStatus::Running))
        })
        .unwrap_or(false);
    let base_title = app
        .runner
        .as_ref()
        .map(|r| r.title.clone())
        .unwrap_or_default();
    let gauge_title = title_with_spinner(app, &base_title, running);
    let Some(r) = app.runner.as_mut() else {
        return;
    };
    let chunks = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(6),
        Constraint::Min(0),
    ])
    .split(area);

    let completed = r
        .modules
        .iter()
        .filter(|m| matches!(m.status, RunStatus::Ok | RunStatus::Fail))
        .count();
    let total_modules = r.total.max(1);
    let pct = ((completed * 100) / total_modules).min(100) as u16;
    let elapsed = r.started.elapsed().as_secs_f32();
    let current = if completed >= r.modules.len() {
        "finished".to_string()
    } else if let Some(idx) = r.current {
        r.modules
            .get(idx)
            .map(|m| m.module.clone())
            .unwrap_or_else(|| "running".into())
    } else {
        "starting".into()
    };
    let label = format!(
        "{:>3}%  •  {}  •  {}/{} modules  •  {:.1}s",
        pct,
        current,
        completed,
        r.modules.len(),
        elapsed
    );
    let gauge_block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border_focus())
        .style(theme::base())
        .title(Span::styled(format!(" {} ", gauge_title), theme::accent()));
    let gauge_inner = padded_inner(&gauge_block, chunks[0]);
    frame.render_widget(gauge_block, chunks[0]);
    let label_w = display_width(&label);
    let meter_w = (gauge_inner.width as usize)
        .saturating_sub(label_w + 2)
        .clamp(4, 32);
    let mut span_line = meter_spans(pct as f32, meter_w, app.glyphs.utf8, theme::accent());
    span_line.push(Span::styled(format!(" {}", label), theme::bold()));
    frame.render_widget(
        Paragraph::new(Line::from(span_line)).style(theme::base()),
        gauge_inner,
    );

    let modules_block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border())
        .style(theme::base())
        .title(Span::styled(
            format!(" Modules ({}/{}) ", completed, r.modules.len()),
            theme::bold(),
        ));
    let modules_inner = padded_inner(&modules_block, chunks[1]);
    frame.render_widget(modules_block, chunks[1]);
    let col_w = (modules_inner.width as usize / 3).max(8);
    let mut module_lines = Vec::new();
    for row in 0..3 {
        let mut spans = Vec::new();
        for col in 0..3 {
            let idx = row * 3 + col;
            if let Some(m) = r.modules.get(idx) {
                let (symbol, style) = match m.status {
                    RunStatus::Pending => ("·", theme::dim()),
                    RunStatus::Running => ("▶", theme::accent()),
                    RunStatus::Ok => ("✓", theme::ok()),
                    RunStatus::Fail => ("✗", theme::err()),
                };
                let elapsed_txt = m
                    .elapsed_ms
                    .map(|ms| format!(" {:.1}s", ms as f64 / 1000.0))
                    .unwrap_or_default();
                let cell = format!("{} {}{}", symbol, m.module, elapsed_txt);
                let fitted = format!(
                    "{:<width$}",
                    truncate(&cell, col_w.saturating_sub(1)),
                    width = col_w
                );
                spans.push(Span::styled(fitted, style));
            } else {
                spans.push(Span::raw(" ".repeat(col_w)));
            }
        }
        module_lines.push(Line::from(spans));
    }
    frame.render_widget(
        Paragraph::new(module_lines).style(theme::base()),
        modules_inner,
    );

    let log_block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border())
        .style(theme::base())
        .title(Span::styled(" Live log ", theme::bold()));
    let log_inner = padded_inner(&log_block, chunks[2]);
    frame.render_widget(log_block, chunks[2]);
    let view_h = log_inner.height as usize;
    if view_h == 0 {
        return;
    }
    let build = |width: usize| -> Vec<Line<'static>> {
        let mut visual: Vec<Line> = Vec::new();
        if r.logs.is_empty() {
            visual.push(Line::from(Span::styled(
                "Waiting for module output...",
                theme::muted(),
            )));
        } else {
            for (level, text) in &r.logs {
                let prefix = match level {
                    LogLevel::Debug => "  · ",
                    LogLevel::Section => "── ",
                    _ => "  ",
                };
                let style = log_style(*level);
                for part in
                    crate::tui::widgets::wrap_text(&format!("{}{}", prefix, text), width.max(1))
                {
                    visual.push(Line::from(Span::styled(part, style)));
                }
            }
        }
        visual
    };
    let mut visual = build(log_inner.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(log_inner, visual.len(), view_h);
    if track.is_some() && content_rect.width > 0 {
        visual = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(log_inner, visual.len(), view_h);
    }
    let max_start = visual.len().saturating_sub(view_h);
    app.scroll_max.insert(ScrollArea::Runner, max_start);
    app.hitmap.add_scroll(content_rect, ScrollArea::Runner);
    let start = if r.auto_scroll {
        max_start
    } else {
        r.log_scroll.min(max_start)
    };
    let total = visual.len();
    let lines: Vec<Line> = visual.into_iter().skip(start).take(view_h).collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view_h);
    }
}
