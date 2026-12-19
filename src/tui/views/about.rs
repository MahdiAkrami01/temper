// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config;
use crate::tui::app::App;
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::padded_inner;
use ratatui::layout::Rect;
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
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    app.scroll_max.insert(ScrollArea::ToolsBody, 0);
    let version = env!("CARGO_PKG_VERSION");
    let update_text = {
        let st = &app.tools.update;
        if st.installing {
            "Installing update…".to_string()
        } else if st.checking {
            "Checking GitHub releases…".to_string()
        } else if let Some(latest) = &st.latest {
            format!("Update available: v{} — press U to install", latest)
        } else if !st.message.is_empty() {
            st.message.clone()
        } else {
            "Press u to check GitHub releases for a newer version".to_string()
        }
    };
    let kv = |label: &str, value: &str, width: usize| {
        crate::tui::widgets::value_line(label, value, width)
    };
    let width = inner.width.saturating_sub(1) as usize;
    let lines = vec![
        Line::from(Span::styled(
            format!("temper v{}", version),
            theme::accent(),
        )),
        Line::from(""),
        kv("License", "GNU AGPLv3 (AGPL-3.0-or-later)", width),
        kv("Repository", "https://github.com/MahdiAkrami01/temper", width),
        kv(
            "Updates",
            &update_text,
            width,
        ),
        Line::from(""),
        Line::from(Span::styled("Active paths", theme::accent())),
        kv(
            "Saved config",
            &config::default_state_path().display().to_string(),
            width,
        ),
        kv(
            "Manifest",
            &crate::manifest::manifest_path().display().to_string(),
            width,
        ),
        kv(
            "Log file",
            if app.dry_run {
                "${TMPDIR}/temper.<...>/temper-dry-run.log"
            } else {
                "/var/log/temper.log"
            },
            width,
        ),
        kv("Backups", "/var/backups/temper-<timestamp>/", width),
        kv(
            "Audit trail",
            &crate::audit::default_path().display().to_string(),
            width,
        ),
        Line::from(""),
        Line::from(Span::styled(
            " u check updates   U install available update   F1 / i reopen About",
            theme::accent(),
        )),
        Line::from(Span::styled(
            " The temporary SSH rollback guard only exists while an SSH configuration change is unconfirmed.",
            theme::dim(),
        )),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .wrap(Wrap { trim: false }),
        inner,
    );
}
