// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::triage::Level;
use crate::tui::app::App;
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, render_action_bar, split_scrollbar,
    title_with_spinner, value_lines,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn level_style(level: Level) -> Style {
    match level {
        Level::Ok => theme::ok(),
        Level::Warn => theme::warn(),
        Level::Crit => theme::err(),
    }
}

fn build_lines(app: &App, width: usize) -> Vec<Line<'static>> {
    let Some(report) = &app.triage.report else {
        return vec![loading_line(
            app,
            "Sampling CPU, inodes, OOM history and TCP sockets",
        )];
    };
    let mut lines: Vec<Line> = Vec::new();
    let level = report.cpu_level.unwrap_or(Level::Ok);
    lines.push(Line::from(vec![
        Span::styled("CPU pressure  ", theme::accent()),
        Span::styled(format!("[{}]", level.label()), level_style(level)),
    ]));
    for (label, value) in [
        ("User", format!("{:.1}%", report.cpu.user)),
        ("System", format!("{:.1}%", report.cpu.system)),
        ("I/O wait", format!("{:.1}%", report.cpu.iowait)),
        ("Steal", format!("{:.1}%", report.cpu.steal)),
        ("Idle", format!("{:.1}%", report.cpu.idle)),
    ] {
        lines.extend(value_lines(label, &value, width));
    }
    for note in &report.cpu_notes {
        lines.push(Line::from(Span::styled(
            format!("  ! {}", note),
            theme::warn(),
        )));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("Inode usage", theme::accent())));
    if report.inodes.is_empty() {
        lines.push(Line::from(Span::styled(
            "  no real filesystems found",
            theme::muted(),
        )));
    }
    for row in &report.inodes {
        let level = crate::triage::inode_level(row.pct);
        lines.push(Line::from(vec![
            Span::styled(
                format!("{:<18} {:<8} ", row.mount, row.fs_type),
                theme::muted(),
            ),
            Span::styled(
                format!(
                    "{} / {} inodes ({:.0}%) [{}]",
                    row.used,
                    row.total,
                    row.pct,
                    level.label()
                ),
                level_style(level),
            ),
        ]));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "OOM killer history",
        theme::accent(),
    )));
    if report.oom.is_empty() {
        lines.push(Line::from(Span::styled(
            "  no recent OOM events",
            theme::muted(),
        )));
    }
    for event in report.oom.iter().take(12) {
        lines.extend(value_lines(
            if event.timestamp.is_empty() {
                "OOM"
            } else {
                &event.timestamp
            },
            &event.message,
            width,
        ));
    }

    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "TCP socket states",
        theme::accent(),
    )));
    for (state, count) in &report.tcp {
        lines.extend(value_lines(state, &count.to_string(), width));
    }
    for note in &report.tcp_notes {
        lines.push(Line::from(Span::styled(
            format!("  ! {}", note),
            theme::warn(),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!("Sampled at {}", report.collected),
        theme::dim(),
    )));
    lines
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let title = title_with_spinner(app, "Triage", app.triage.rx.is_some());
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
    let view = inner.height as usize;
    let mut lines = build_lines(app, inner.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(inner, lines.len(), view);
    if track.is_some() && content_rect.width > 0 {
        lines = build_lines(app, content_rect.width as usize);
        (content_rect, track) = split_scrollbar(inner, lines.len(), view);
    }
    let max_scroll = lines.len().saturating_sub(view);
    app.scroll_max.insert(ScrollArea::Triage, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::Triage);
    app.triage.scroll = app.triage.scroll.min(max_scroll);
    let scroll = app.triage.scroll;
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(scroll).take(view).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, scroll, total, view);
    }
    render_action_bar(frame, chunks[1], app, &[("[r] Refresh", "r")]);
}
