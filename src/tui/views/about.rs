// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config;
use crate::tui::app::App;
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, padded_inner, render_action_bar, split_scrollbar, title_with_spinner,
    value_lines,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let loading = app.tools.update.checking || app.tools.update.installing;
    let title = format!(" {} ", title_with_spinner(app, "About", loading));
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(title, theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let version = env!("CARGO_PKG_VERSION");
    let update_text = {
        let st = &app.tools.update;
        if st.installing {
            "Installing update".to_string()
        } else if st.checking {
            "Checking GitHub releases".to_string()
        } else if let Some(latest) = &st.latest {
            format!("Update available: v{}", latest)
        } else if !st.message.is_empty() {
            st.message.clone()
        } else {
            "Not checked yet".to_string()
        }
    };
    let logs_path = if app.dry_run {
        "${TMPDIR}/temper.<...>/temper-dry-run.log".to_string()
    } else {
        "/var/log/temper.log".to_string()
    };
    let build = |width: usize| -> Vec<Line<'static>> {
        let mut lines = vec![
            Line::from(Span::styled(
                format!("temper v{}", version),
                theme::accent(),
            )),
            Line::from(""),
        ];
        for (label, value) in [
            ("License", "GNU AGPLv3 (AGPL-3.0-or-later)".to_string()),
            (
                "Repository",
                "https://github.com/MahdiAkrami01/temper".to_string(),
            ),
            ("Updates", update_text.clone()),
        ] {
            lines.extend(value_lines(label, &value, width));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled("Active paths", theme::accent())));
        for (label, value) in [
            (
                "Saved config",
                config::default_state_path().display().to_string(),
            ),
            (
                "Manifest",
                crate::manifest::manifest_path().display().to_string(),
            ),
            ("Log file", logs_path.clone()),
            ("Backups", "/var/backups/temper-<timestamp>/".to_string()),
            (
                "Audit trail",
                crate::audit::default_path().display().to_string(),
            ),
        ] {
            lines.extend(value_lines(label, &value, width));
        }
        lines.push(Line::from(""));
        for part in crate::tui::widgets::wrap_text(
            "The temporary SSH rollback guard only exists while an SSH configuration change is unconfirmed.",
            width.max(1),
        ) {
            lines.push(Line::from(Span::styled(part, theme::dim())));
        }
        lines
    };
    let view_h = body.height as usize;
    let mut lines = build(body.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(body, lines.len(), view_h);
    if track.is_some() && content_rect.width > 0 {
        lines = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, lines.len(), view_h);
    }
    let max_scroll = lines.len().saturating_sub(view_h);
    app.scroll_max.insert(ScrollArea::About, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::About);
    let scroll = app.about_scroll.min(max_scroll);
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(scroll).take(view_h).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, scroll, total, view_h);
    }
    render_action_bar(
        frame,
        chunks[1],
        app,
        &[("[u] Check updates", "u"), ("[U] Install update", "U")],
    );
}
