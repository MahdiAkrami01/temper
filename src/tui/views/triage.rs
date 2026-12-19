// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::triage::Level;
use crate::tui::app::App;
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, value_lines};
use ratatui::layout::Rect;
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

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(" Triage ", theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let width = inner.width as usize;
    let Some(report) = &app.triage.report else {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Sampling CPU, inodes, OOM history and TCP sockets…",
                theme::muted(),
            )))
            .style(theme::base()),
            inner,
        );
        return;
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

    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    app.scroll_max.insert(ScrollArea::Triage, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::Triage);
    app.triage.scroll = app.triage.scroll.min(max_scroll);
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((app.triage.scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
}
