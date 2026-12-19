// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::secaudit::AuditStatus;
use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, wrap_text};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn status_style(status: AuditStatus) -> Style {
    match status {
        AuditStatus::Pass => theme::ok(),
        AuditStatus::Warn => theme::warn(),
        AuditStatus::Fail => theme::err(),
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(" Security Audit ", theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let width = inner.width as usize;
    let chunks = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .split(inner);
    let Some(report) = &app.secaudit.report else {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Running the security audit…",
                theme::muted(),
            )))
            .style(theme::base()),
            chunks[1],
        );
        return;
    };

    let score_style = if report.score >= 80 {
        theme::ok()
    } else if report.score >= 60 {
        theme::warn()
    } else {
        theme::err()
    };
    let bar = crate::sys::metrics::bar(report.score as f32, 24);
    let header = vec![
        Line::from(vec![
            Span::styled("Security Score: ", theme::accent()),
            Span::styled(
                format!("{} / {}", report.score, report.max_score),
                score_style,
            ),
            Span::styled(format!("  {}", bar), score_style),
        ]),
        Line::from(Span::styled(
            app.secaudit
                .message
                .clone()
                .unwrap_or_else(|| "↑↓ select • f fix • r rescan".to_string()),
            theme::muted(),
        )),
    ];
    frame.render_widget(
        Paragraph::new(header).style(theme::base()),
        Rect::new(chunks[0].x, chunks[0].y, chunks[0].width, 2),
    );

    let selected = app
        .secaudit
        .selected
        .min(report.checks.len().saturating_sub(1));
    let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
    for (idx, check) in report.checks.iter().enumerate() {
        let title = format!(
            "[{}] {}  {}  #{}",
            check.status.label(),
            check.category,
            check.title,
            check.id
        );
        let title_style = status_style(check.status);
        if idx == selected {
            visual.push((
                Some(idx),
                Line::from(Span::styled(title, theme::selected())),
            ));
        } else {
            visual.push((Some(idx), Line::from(Span::styled(title, title_style))));
        }
        for part in wrap_text(&check.detail, width.saturating_sub(4)) {
            visual.push((
                Some(idx),
                Line::from(Span::styled(format!("  {}", part), theme::muted())),
            ));
        }
        if let Some(fix) = &check.fix {
            for part in wrap_text(&format!("fix: {}", fix.label()), width.saturating_sub(4)) {
                visual.push((
                    Some(idx),
                    Line::from(Span::styled(format!("  {}", part), theme::accent())),
                ));
            }
        }
        visual.push((None, Line::from("")));
    }
    let view_rows = chunks[1].height as usize;
    let max_scroll = visual.len().saturating_sub(view_rows);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(chunks[1], ScrollArea::ToolsBody);
    // Selection-driven viewport: wheel moves the selection via apply_scroll.
    let sel_start = visual
        .iter()
        .position(|(idx, _)| *idx == Some(selected))
        .unwrap_or(0);
    let sel_h = visual[sel_start..]
        .iter()
        .take_while(|(idx, _)| *idx == Some(selected))
        .count()
        .max(1);
    let start = (sel_start + sel_h)
        .saturating_sub(view_rows)
        .min(max_scroll);
    app.secaudit.scroll = start;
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
            let to = (pos + 1).min(start + view_rows);
            if from < to {
                app.hitmap.add(
                    Rect::new(
                        chunks[1].x,
                        chunks[1].y + (from - start) as u16,
                        chunks[1].width,
                        (to - from) as u16,
                    ),
                    HitAction::SecAuditRow(*idx),
                );
            }
        }
    }
    let lines: Vec<Line> = visual
        .into_iter()
        .skip(start)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), chunks[1]);

    let actions = [("[f] Fix selected", "f"), ("[r] Rescan", "r")];
    let mut spans = Vec::new();
    let mut x = 0u16;
    for (label, key) in actions {
        let w = crate::tui::widgets::display_width(label) as u16;
        if x + w > chunks[2].width {
            break;
        }
        app.hitmap.add(
            Rect::new(chunks[2].x + x, chunks[2].y, w, 1),
            HitAction::FooterKey(key.to_string()),
        );
        spans.push(Span::styled(format!("{} ", label), theme::accent()));
        x += w + 1;
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme::base()),
        chunks[2],
    );
}
