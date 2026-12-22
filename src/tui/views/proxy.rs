// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config::is_truthy;
use crate::sys::parse_proxy_url;
use crate::tui::app::{App, PROXY_TARGET_KEYS};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, pad_to_width, padded_inner, render_action_bar, split_scrollbar,
    styled_value_lines, wrap_text,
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

fn sanitized_url(url: &str) -> String {
    if url.trim().is_empty() {
        return String::new();
    }
    match parse_proxy_url(url) {
        Ok(parts) => parts.url_noauth,
        Err(()) => redact(url),
    }
}

fn selection_offset(
    spans: &[(usize, usize, usize)],
    selected: usize,
    scroll: usize,
    view_rows: usize,
    max_scroll: usize,
) -> usize {
    let mut s = scroll;
    if let Some((_, sel_start, sel_h)) = spans.iter().find(|(idx, _, _)| *idx == selected) {
        if *sel_start < s {
            s = *sel_start;
        } else if *sel_start + *sel_h > s + view_rows {
            s = (*sel_start + *sel_h).saturating_sub(view_rows);
        }
    }
    s.min(max_scroll)
}

fn selected_target_line(spans: Vec<Span<'static>>, width: usize, selected: bool) -> Line<'static> {
    if selected {
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        Line::from(Span::styled(pad_to_width(&text, width), theme::selected()))
    } else {
        Line::from(spans)
    }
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
    let selected = app.proxy_view.selected.min(8);
    let build = |width: usize| -> (Vec<Line<'static>>, Vec<(usize, usize, usize)>) {
        let mut lines: Vec<Line> = Vec::new();
        let mut spans: Vec<(usize, usize, usize)> = Vec::new();
        let on = is_truthy(&app.settings.proxy_enabled);
        let detected_raw = app.proxy_view.detected.as_str();
        let detected = sanitized_url(detected_raw);
        let detected_text = if detected.is_empty() {
            "none".to_string()
        } else {
            detected
        };

        let start = lines.len();
        let status_spans = vec![
            Span::styled(
                if on { "ON" } else { "OFF" }.to_string(),
                if on { theme::ok() } else { theme::muted() },
            ),
            Span::styled(format!("  (detected: {})", detected_text), theme::muted()),
        ];
        let status_lines = {
            let plain = styled_value_lines("Status", status_spans.clone(), width, false);
            if selected == 0 {
                if plain.len() == 1 {
                    plain
                        .into_iter()
                        .map(|line| {
                            let spans: Vec<Span<'static>> = line
                                .spans
                                .into_iter()
                                .map(|mut span| {
                                    span.style.bg = Some(theme::SELECT_BG);
                                    span
                                })
                                .collect();
                            Line::from(spans)
                        })
                        .collect()
                } else {
                    styled_value_lines("Status", status_spans, width, true)
                }
            } else {
                plain
            }
        };
        lines.extend(status_lines);
        spans.push((0, start, lines.len() - start));

        let saved = app.settings.proxy_url.trim();
        let (url_text, url_style) = if !saved.is_empty() {
            (sanitized_url(saved), theme::base())
        } else if !detected_raw.trim().is_empty() {
            (
                format!("detected: {}", sanitized_url(detected_raw)),
                theme::muted(),
            )
        } else {
            ("(not set)".to_string(), theme::muted())
        };
        let start = lines.len();
        lines.extend(styled_value_lines(
            "Proxy URL",
            vec![Span::styled(url_text, url_style)],
            width,
            selected == 1,
        ));
        spans.push((1, start, lines.len() - start));

        let start = lines.len();
        lines.extend(styled_value_lines(
            "Scope",
            vec![Span::styled(
                app.settings.proxy_scope.clone(),
                theme::accent(),
            )],
            width,
            selected == 2,
        ));
        spans.push((2, start, lines.len() - start));

        let start = lines.len();
        lines.extend(styled_value_lines(
            "no_proxy",
            vec![Span::styled(app.settings.no_proxy.clone(), theme::base())],
            width,
            selected == 3,
        ));
        spans.push((3, start, lines.len() - start));

        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled("Targets", theme::accent())));
        for (idx, (key, label, _)) in PROXY_TARGET_KEYS.iter().enumerate() {
            let row_idx = 4 + idx;
            let on_target = is_truthy(app.settings.get(key));
            let mark = if on_target {
                app.glyphs.box_checked()
            } else {
                app.glyphs.box_unchecked()
            };
            let row_spans = vec![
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
            ];
            let start = lines.len();
            lines.push(selected_target_line(row_spans, width, selected == row_idx));
            spans.push((row_idx, start, 1));
        }
        if let Some(msg) = &app.proxy_view.message {
            lines.push(Line::from(""));
            for part in wrap_text(msg, width) {
                lines.push(Line::from(Span::styled(part, theme::warn())));
            }
        }
        (lines, spans)
    };
    let (mut lines, mut spans) = build(body.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(body, lines.len(), view_h);
    if track.is_some() && content_rect.width > 0 {
        (lines, spans) = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, lines.len(), view_h);
    }
    let max_scroll = lines.len().saturating_sub(view_h);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
    if app.proxy_view.last_selected != Some(selected) {
        app.proxy_view.scroll = selection_offset(
            &spans,
            selected,
            app.proxy_view.scroll,
            view_h.max(1),
            max_scroll,
        );
        app.proxy_view.last_selected = Some(selected);
    }
    app.proxy_view.scroll = app.proxy_view.scroll.min(max_scroll);
    let start = app.proxy_view.scroll;
    for (idx, row, h) in &spans {
        let from = (*row).max(start);
        let to = (*row + *h).min(start + view_h);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (from - start) as u16,
                    content_rect.width,
                    (to - from) as u16,
                ),
                HitAction::ProxyRow(*idx),
            );
        }
    }
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(start).take(view_h).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view_h);
    }
    render_action_bar(
        frame,
        chunks[1],
        app,
        &[
            ("[Enter] Edit/Toggle", "Enter"),
            ("[o] Apply ON", "o"),
            ("[f] Remove OFF", "f"),
            ("[r] Refresh", "r"),
        ],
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
