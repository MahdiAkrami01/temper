// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::ssl::Urgency;
use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, render_action_bar, split_scrollbar,
    styled_value_lines, title_with_spinner,
};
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
    let loading = app.ssl_view.rx.is_some()
        || app.ssl_view.probe_rx.is_some()
        || app.ssl_view.action_rx.is_some()
        || app.ssl_view.certbot_rx.is_some();
    let title = title_with_spinner(
        app,
        &format!("SSL / TLS Radar ({})", app.ssl_view.certs.len()),
        loading,
    );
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
    let status_h = u16::from(app.ssl_view.message.is_some());
    let certbot_missing = app
        .ssl_view
        .certbot
        .as_ref()
        .map(|s| !s.installed)
        .unwrap_or(false);
    let strip_h = if certbot_missing { 2 } else { 1 };
    let chunks = Layout::vertical([
        Constraint::Length(strip_h),
        Constraint::Min(0),
        Constraint::Length(status_h),
        Constraint::Length(1),
    ])
    .split(inner);
    let mut strip: Vec<Line> = Vec::new();
    match app.ssl_view.certbot.as_ref() {
        Some(status) => {
            let installed_style = if status.installed {
                theme::ok()
            } else {
                theme::muted()
            };
            let timer_style = if status.timer_active {
                theme::ok()
            } else {
                theme::warn()
            };
            let spans = vec![
                Span::styled("certbot: ", theme::muted()),
                Span::styled(
                    if status.installed {
                        "installed"
                    } else {
                        "not installed"
                    }
                    .to_string(),
                    installed_style,
                ),
                Span::styled("  •  timer: ", theme::muted()),
                Span::styled(
                    if status.timer_active {
                        "active"
                    } else {
                        "inactive"
                    }
                    .to_string(),
                    timer_style,
                ),
            ];
            strip.push(Line::from(spans));
        }
        None => {
            let line = if app.ssl_view.certbot_rx.is_some() {
                loading_line(app, "Checking certbot and certificate timers")
            } else {
                Line::from(vec![
                    Span::styled("certbot: ", theme::muted()),
                    Span::styled("unknown", theme::muted()),
                ])
            };
            strip.push(line);
        }
    }
    if certbot_missing {
        strip.push(Line::from(Span::styled(
            "certbot is not installed — press [I] to install it for Let's Encrypt issuance & auto-renewal",
            theme::warn(),
        )));
    }
    frame.render_widget(Paragraph::new(strip).style(theme::base()), chunks[0]);
    let content_area = chunks[1];
    if app.ssl_view.certs.is_empty() {
        let line = if app.ssl_view.rx.is_some() || app.ssl_view.action_rx.is_some() {
            loading_line(
                app,
                "Scanning Let's Encrypt, Caddy, Nginx and Apache certificate paths",
            )
        } else {
            Line::from(Span::styled("No local certificates found.", theme::muted()))
        };
        app.scroll_max.insert(ScrollArea::ToolsBody, 0);
        app.hitmap.add_scroll(content_area, ScrollArea::ToolsBody);
        frame.render_widget(Paragraph::new(line).style(theme::base()), content_area);
    }
    let selected = app
        .ssl_view
        .selected
        .min(app.ssl_view.certs.len().saturating_sub(1));
    let build = |width: usize| -> Vec<(Option<usize>, Line)> {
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
            let days_left = if cert.days_left < 0 {
                format!("{} (expired)", cert.days_left)
            } else {
                cert.days_left.to_string()
            };
            content.extend(
                styled_value_lines(
                    "Days left",
                    vec![Span::styled(days_left, urgency_style(cert.urgency))],
                    width,
                    false,
                )
                .into_iter()
                .map(|line| (Some(idx), line)),
            );
            for (label, value) in [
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
                let style = if label == "SANs" && value != "(none)" {
                    theme::accent()
                } else if value == "(none)" {
                    theme::muted()
                } else {
                    theme::base()
                };
                content.extend(
                    styled_value_lines(label, vec![Span::styled(value, style)], width, false)
                        .into_iter()
                        .map(|line| (Some(idx), line)),
                );
            }
            content.push((None, Line::from("")));
        }
        content
    };
    let view_rows = content_area.height as usize;
    let mut content = build(content_area.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(content_area, content.len(), view_rows);
    if track.is_some() && content_rect.width > 0 {
        content = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(content_area, content.len(), view_rows);
    }
    let max_scroll = content.len().saturating_sub(view_rows);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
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
                        content_rect.x,
                        content_rect.y + (from - start) as u16,
                        content_rect.width,
                        (to - from) as u16,
                    ),
                    HitAction::SslRow(*idx),
                );
            }
        }
    }
    let total = content.len();
    let lines: Vec<Line> = content
        .into_iter()
        .skip(start)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    if !app.ssl_view.certs.is_empty() {
        frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
        if let Some(track) = track {
            draw_scrollbar(frame, track, app.glyphs, start, total, view_rows);
        }
    }

    if let Some(message) = &app.ssl_view.message {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(message.clone(), theme::muted())))
                .style(theme::base()),
            chunks[2],
        );
    }
    if certbot_missing {
        render_action_bar(
            frame,
            chunks[3],
            app,
            &[
                ("[I] Install certbot", "I"),
                ("[p] Probe", "p"),
                ("[x] Delete", "x"),
                ("[r] Rescan", "r"),
            ],
        );
    } else {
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
}
