// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::is_truthy;
use crate::tui::app::{App, PROXY_TARGET_KEYS};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, padded_inner, split_scrollbar, styled_value_lines, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn redact(url: &str) -> String {
    if let Some(scheme) = url.find("://") {
        let rest = &url[scheme + 3..];
        let authority_end = rest.find('/').unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        if let Some(at) = authority.rfind('@') {
            return format!(
                "{}://***@{}{}",
                &url[..scheme],
                &authority[at + 1..],
                &rest[authority_end..]
            );
        }
    }
    url.to_string()
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(" Proxy ", theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let view_h = body.height as usize;
    let build = |width: usize| -> (Vec<Line<'static>>, Vec<(usize, usize)>) {
        let on = is_truthy(&app.settings.proxy_enabled);
        let mut lines: Vec<Line> = Vec::new();
        let detected = redact(&app.proxy_view.detected);
        let detected_text = if app.proxy_view.detected.is_empty() {
            "none".to_string()
        } else {
            detected
        };
        lines.extend(styled_value_lines(
            "Status",
            vec![
                Span::styled(
                    if on { "ON" } else { "OFF" }.to_string(),
                    if on { theme::ok() } else { theme::muted() },
                ),
                Span::styled(format!("  (detected: {})", detected_text), theme::muted()),
            ],
            width,
            false,
        ));
        lines.extend(styled_value_lines(
            "Proxy URL",
            vec![Span::styled(
                crate::modules::proxy::proxy_badge_text(&app.settings),
                theme::base(),
            )],
            width,
            false,
        ));
        lines.extend(styled_value_lines(
            "Scope",
            vec![Span::styled(
                app.settings.proxy_scope.clone(),
                theme::accent(),
            )],
            width,
            false,
        ));
        lines.extend(styled_value_lines(
            "no_proxy",
            vec![Span::styled(app.settings.no_proxy.clone(), theme::base())],
            width,
            false,
        ));
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled("Targets", theme::accent())));
        let mut target_rows: Vec<(usize, usize)> = Vec::new();
        for (idx, (key, label, _)) in PROXY_TARGET_KEYS.iter().enumerate() {
            let on_target = is_truthy(app.settings.get(key));
            let mark = if on_target {
                app.glyphs.box_checked()
            } else {
                app.glyphs.box_unchecked()
            };
            target_rows.push((idx, lines.len()));
            lines.push(Line::from(vec![
                Span::styled(
                    mark.to_string(),
                    if on_target {
                        theme::ok()
                    } else {
                        theme::muted()
                    },
                ),
                Span::styled(format!(" {}  (", label), theme::base()),
                Span::styled((*key).to_string(), theme::muted()),
                Span::styled(")", theme::base()),
            ]));
        }
        if let Some(msg) = &app.proxy_view.message {
            lines.push(Line::from(""));
            for part in wrap_text(msg, width) {
                lines.push(Line::from(Span::styled(part, theme::warn())));
            }
        }
        (lines, target_rows)
    };
    let (mut lines, mut target_rows) = build(body.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(body, lines.len(), view_h);
    if track.is_some() && content_rect.width > 0 {
        (lines, target_rows) = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, lines.len(), view_h);
    }
    let max_scroll = lines.len().saturating_sub(view_h);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
    app.proxy_view.scroll = app.proxy_view.scroll.min(max_scroll);
    let start = app.proxy_view.scroll;
    for (idx, row) in &target_rows {
        if *row >= start && *row < start + view_h {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (*row - start) as u16,
                    content_rect.width,
                    1,
                ),
                HitAction::ProxyTarget(*idx),
            );
        }
    }
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(start).take(view_h).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view_h);
    }
    let bar = "[o] Proxy ON  [f] Proxy OFF  [u] URL  [n] no_proxy  [t] Targets  [s] Scope";
    let mut x = 0u16;
    for (label, key) in [
        ("[o] Proxy ON", "o"),
        ("[f] Proxy OFF", "f"),
        ("[u] URL", "u"),
        ("[n] no_proxy", "n"),
        ("[t] Targets", "t"),
        ("[s] Scope", "s"),
    ] {
        let w = crate::tui::widgets::display_width(label) as u16;
        if x + w > chunks[1].width {
            break;
        }
        app.hitmap.add(
            Rect::new(chunks[1].x + x, chunks[1].y, w, 1),
            HitAction::FooterKey(key.to_string()),
        );
        x += w + 2;
    }
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(bar, theme::accent()))).style(theme::base()),
        chunks[1],
    );
}

#[cfg(test)]
mod tests {
    use super::redact;

    #[test]
    fn credentials_with_at_signs_are_fully_masked() {
        assert_eq!(redact("http://user:p@ss@host:8080"), "http://***@host:8080");
        assert_eq!(
            redact("http://user:pass@host:8080/path"),
            "http://***@host:8080/path"
        );
        assert_eq!(redact("http://host:8080"), "http://host:8080");
    }
}
