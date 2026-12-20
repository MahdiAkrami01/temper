// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::ssl::Urgency;
use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, render_action_bar, value_lines};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn urgency_style(urgency: Urgency) -> Style {
    match urgency {
        Urgency::Expired | Urgency::Critical => theme::err(),
        Urgency::Warning => theme::warn(),
        Urgency::Ok => theme::ok(),
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(
            format!(" SSL / TLS Radar ({}) ", app.ssl_view.certs.len()),
            theme::accent(),
        ));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let width = inner.width as usize;
    let status_h = u16::from(app.ssl_view.message.is_some());
    let chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(status_h),
        Constraint::Length(1),
    ])
    .split(inner);
    let certbot_line = match app.ssl_view.certbot.as_ref() {
        Some(status) => format!(
            "certbot: {}  •  timer: {}",
            if status.installed {
                "installed"
            } else {
                "missing"
            },
            if status.timer_active {
                "active"
            } else {
                "inactive"
            }
        ),
        None => "certbot: checking".to_string(),
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(certbot_line, theme::muted()))).style(theme::base()),
        chunks[0],
    );
    let content_area = chunks[1];
    if app.ssl_view.certs.is_empty() {
        let message = if app.ssl_view.rx.is_some() {
            "Scanning Let's Encrypt, Caddy, Nginx and Apache certificate paths"
        } else {
            "No local certificates found."
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(message, theme::muted()))).style(theme::base()),
            content_area,
        );
    }
    let selected = app
        .ssl_view
        .selected
        .min(app.ssl_view.certs.len().saturating_sub(1));
    let mut content: Vec<(Option<usize>, Line)> = Vec::new();
    for (idx, cert) in app.ssl_view.certs.iter().enumerate() {
        let title = format!(
            "[{}] {}{}",
            cert.urgency.label(),
            if cert.subject_cn.is_empty() {
                "(no CN)"
            } else {
                &cert.subject_cn
            },
            cert.verified
                .map(|ok| if ok { "  verified" } else { "  UNVERIFIED" })
                .unwrap_or("")
        );
        let head = if idx == selected {
            Line::from(Span::styled(title, theme::selected()))
        } else {
            Line::from(Span::styled(title, urgency_style(cert.urgency)))
        };
        content.push((Some(idx), head));
        let expires = cert
            .not_after
            .map(|d| d.format("%Y-%m-%d %H:%M UTC").to_string())
            .unwrap_or_else(|| "unknown".into());
        for (label, value) in [
            (
                "Days left",
                if cert.days_left < 0 {
                    format!("{} (expired)", cert.days_left)
                } else {
                    cert.days_left.to_string()
                },
            ),
            ("Issuer", cert.issuer_cn.clone()),
            (
                "SANs",
                if cert.sans.is_empty() {
                    "(none)".to_string()
                } else {
                    cert.sans.join(", ")
                },
            ),
            (
                "Not before",
                cert.not_before
                    .map(|d| d.format("%Y-%m-%d %H:%M UTC").to_string())
                    .unwrap_or_else(|| "unknown".into()),
            ),
            ("Expires", expires),
            ("Source", cert.source.clone()),
        ] {
            content.extend(
                value_lines(label, &value, width)
                    .into_iter()
                    .map(|line| (Some(idx), line)),
            );
        }
        content.push((None, Line::from("")));
    }
    let view_rows = content_area.height as usize;
    let max_scroll = content.len().saturating_sub(view_rows);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(content_area, ScrollArea::ToolsBody);
    let sel_start = content
        .iter()
        .position(|(idx, _)| *idx == Some(selected))
        .unwrap_or(0);
    let start = sel_start.saturating_sub(view_rows / 2).min(max_scroll);
    app.ssl_view.scroll = start;
    let mut entry_start = 0usize;
    let mut last: Option<usize> = None;
    for (pos, (idx, _)) in content.iter().enumerate() {
        let Some(idx) = idx else {
            last = None;
            continue;
        };
        if last != Some(*idx) {
            entry_start = pos;
            last = Some(*idx);
        }
        if pos + 1 == content.len() || content[pos + 1].0 != Some(*idx) {
            let from = entry_start.max(start);
            let to = (pos + 1).min(start + view_rows);
            if from < to {
                app.hitmap.add(
                    Rect::new(
                        content_area.x,
                        content_area.y + (from - start) as u16,
                        content_area.width,
                        (to - from) as u16,
                    ),
                    HitAction::SslRow(*idx),
                );
            }
        }
    }
    let lines: Vec<Line> = content
        .into_iter()
        .skip(start)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    if !app.ssl_view.certs.is_empty() {
        frame.render_widget(Paragraph::new(lines).style(theme::base()), content_area);
    }

    if let Some(message) = &app.ssl_view.message {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(message.clone(), theme::muted())))
                .style(theme::base()),
            chunks[2],
        );
    }
    render_action_bar(
        frame,
        chunks[3],
        app,
        &[
            ("[p] Probe", "p"),
            ("[n] Issue", "n"),
            ("[R] Renew", "R"),
            ("[x] Delete", "x"),
            ("[r] Rescan", "r"),
        ],
    );
}
