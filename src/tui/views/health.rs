// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::health::Status;
use crate::tui::app::App;
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, render_action_bar, split_scrollbar,
    title_with_spinner, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn push_wrapped(lines: &mut Vec<Line<'static>>, text: &str, style: Style, width: usize) {
    for part in wrap_text(text, width) {
        lines.push(Line::from(Span::styled(part, style)));
    }
}

fn build_lines(app: &App, width: usize) -> Vec<Line<'static>> {
    let mut lines: Vec<Line<'static>> = Vec::new();

    if !app.health.reminder.is_empty() {
        for reminder in &app.health.reminder {
            let style = if reminder.contains("with errors") || reminder.contains("failed") {
                theme::err()
            } else if reminder.starts_with("Run finished successfully")
                || reminder.starts_with("Revert finished successfully")
                || reminder.starts_with("Full uninstall complete")
            {
                theme::ok()
            } else if reminder.starts_with("REBOOT REQUIRED")
                || reminder.starts_with("IMPORTANT")
                || reminder.starts_with("SSH auto-rollback guard")
            {
                theme::warn()
            } else {
                theme::base()
            };
            push_wrapped(&mut lines, &format!("▶ {}", reminder), style, width);
        }
        lines.push(Line::from(""));
    }

    if app.health.report.is_none() {
        if app.health_rx.is_some() {
            lines.push(loading_line(app, "Collecting health report"));
        } else {
            push_wrapped(
                &mut lines,
                "No health report available.",
                theme::muted(),
                width,
            );
        }
    }
    if let Some(report) = &app.health.report {
        push_wrapped(&mut lines, "System information", theme::accent(), width);
        for line in report.info.lines() {
            push_wrapped(&mut lines, &line, theme::base(), width);
        }
        lines.push(Line::from(""));
        push_wrapped(
            &mut lines,
            "Verification & health report",
            theme::accent(),
            width,
        );
        push_wrapped(
            &mut lines,
            &format!("{:<6} {:<26} {}", "STATUS", "CHECK", "LIVE STATE"),
            theme::bold(),
            width,
        );
        for row in &report.rows {
            let style = match row.status {
                Status::Ok => theme::ok(),
                Status::Warn => theme::warn(),
                Status::Skip => theme::dim(),
                Status::Fail => theme::err(),
            };
            let text = format!(
                "[{:<4}] {:<26} {}",
                row.status.label(),
                row.check,
                row.detail
            );
            push_wrapped(&mut lines, &text, style, width);
        }
    }
    lines
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let title = title_with_spinner(app, "Health", app.health_rx.is_some());
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let inner = chunks[0];
    let inner_h = inner.height as usize;
    let mut lines = build_lines(app, inner.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(inner, lines.len(), inner_h);
    if track.is_some() && content_rect.width > 0 {
        lines = build_lines(app, content_rect.width as usize);
        (content_rect, track) = split_scrollbar(inner, lines.len(), inner_h);
    }
    let max_scroll = lines.len().saturating_sub(inner_h);
    app.scroll_max.insert(ScrollArea::Health, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::Health);
    if app.health.scroll > max_scroll {
        app.health.scroll = max_scroll;
    }
    let scroll = app.health.scroll;
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(scroll).take(inner_h).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, scroll, total, inner_h);
    }
    render_action_bar(frame, chunks[1], app, &[("[r] Refresh", "r")]);
}
