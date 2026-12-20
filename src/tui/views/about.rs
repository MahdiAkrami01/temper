// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config;
use crate::tui::app::App;
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, render_action_bar};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(" About ", theme::accent()));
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
            "Installing update…".to_string()
        } else if st.checking {
            "Checking GitHub releases…".to_string()
        } else if let Some(latest) = &st.latest {
            format!("Update available: v{}", latest)
        } else if !st.message.is_empty() {
            st.message.clone()
        } else {
            "Not checked yet".to_string()
        }
    };
    let width = body.width as usize;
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
        ("Updates", update_text),
    ] {
        lines.extend(crate::tui::widgets::value_lines(label, &value, width));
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
        (
            "Log file",
            if app.dry_run {
                "${TMPDIR}/temper.<...>/temper-dry-run.log".to_string()
            } else {
                "/var/log/temper.log".to_string()
            },
        ),
        ("Backups", "/var/backups/temper-<timestamp>/".to_string()),
        (
            "Audit trail",
            crate::audit::default_path().display().to_string(),
        ),
    ] {
        lines.extend(crate::tui::widgets::value_lines(label, &value, width));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "The temporary SSH rollback guard only exists while an SSH configuration change is unconfirmed.",
        theme::dim(),
    )));
    let max_scroll = lines.len().saturating_sub(body.height as usize);
    app.scroll_max.insert(ScrollArea::About, max_scroll);
    app.hitmap.add_scroll(body, ScrollArea::About);
    let scroll = app.about_scroll.min(max_scroll) as u16;
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((scroll, 0))
            .wrap(Wrap { trim: false }),
        body,
    );
    render_action_bar(
        frame,
        chunks[1],
        app,
        &[("[u] Check updates", "u"), ("[U] Install update", "U")],
    );
}
