// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::is_truthy;
use crate::tui::app::{App, PROXY_TARGET_KEYS};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, value_lines};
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
    let width = inner.width as usize;
    let on = is_truthy(&app.settings.proxy_enabled);
    let mut lines: Vec<Line> = Vec::new();
    let detected = redact(&app.proxy_view.detected);
    lines.extend(value_lines(
        "Status",
        &format!(
            "{}  (detected: {})",
            if on { "ON" } else { "OFF" },
            if app.proxy_view.detected.is_empty() {
                "none"
            } else {
                &detected
            }
        ),
        width,
    ));
    lines.extend(value_lines(
        "Proxy URL",
        &crate::modules::proxy::proxy_badge_text(&app.settings),
        width,
    ));
    lines.extend(value_lines("Scope", &app.settings.proxy_scope, width));
    lines.extend(value_lines("no_proxy", &app.settings.no_proxy, width));
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("Targets", theme::accent())));
    for (idx, (key, label, _)) in PROXY_TARGET_KEYS.iter().enumerate() {
        let mark = if is_truthy(app.settings.get(key)) {
            app.glyphs.box_checked()
        } else {
            app.glyphs.box_unchecked()
        };
        if lines.len() < chunks[0].height as usize {
            app.hitmap.add(
                Rect::new(inner.x, inner.y + lines.len() as u16, inner.width, 1),
                HitAction::ProxyTarget(idx),
            );
        }
        lines.push(Line::from(Span::styled(
            format!("{} {}  ({})", mark, label, key),
            theme::base(),
        )));
    }
    if let Some(msg) = &app.proxy_view.message {
        lines.push(Line::from(""));
        for part in crate::tui::widgets::wrap_text(msg, width) {
            lines.push(Line::from(Span::styled(part, theme::warn())));
        }
    }
    let max_scroll = lines.len().saturating_sub(chunks[0].height as usize);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    app.proxy_view.scroll = app.proxy_view.scroll.min(max_scroll);
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((app.proxy_view.scroll.min(u16::MAX as usize) as u16, 0)),
        chunks[0],
    );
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
