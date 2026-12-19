// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config;
use crate::tui::app::App;
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border_focus())
        .style(theme::base())
        .title(Span::styled(" About temper ", theme::accent()));
    let inner = block.inner(area);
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
    let lines = vec![
        Line::from(Span::styled(
            format!(" {} temper v{}", app.glyphs.flame(), version),
            theme::accent(),
        )),
        Line::from(Span::styled(
            " Set up, harden, and tune a fresh Linux VPS (Debian & RedHat).",
            theme::bold(),
        )),
        Line::from(""),
        Line::from(vec![
            Span::styled(" License     ", theme::muted()),
            Span::styled("GNU AGPLv3 (AGPL-3.0-or-later)", theme::base()),
        ]),
        Line::from(vec![
            Span::styled(" Repository  ", theme::muted()),
            Span::styled("https://github.com/MahdiAkrami01/temper", theme::base()),
        ]),
        Line::from(vec![
            Span::styled(" Updates     ", theme::muted()),
            Span::styled(
                update_text,
                if app.tools.update.latest.is_some() {
                    theme::warn()
                } else {
                    theme::base()
                },
            ),
        ]),
        Line::from(""),
        Line::from(Span::styled(" Active paths", theme::accent())),
        Line::from(vec![
            Span::styled(" Saved config ", theme::muted()),
            Span::styled(
                config::default_state_path().display().to_string(),
                theme::base(),
            ),
        ]),
        Line::from(vec![
            Span::styled(" Manifest     ", theme::muted()),
            Span::styled(
                crate::manifest::manifest_path().display().to_string(),
                theme::base(),
            ),
        ]),
        Line::from(vec![
            Span::styled(" Log file     ", theme::muted()),
            Span::styled(
                if app.dry_run {
                    "${TMPDIR}/temper.<...>/temper-dry-run.log".to_string()
                } else {
                    "/var/log/temper.log".to_string()
                },
                theme::base(),
            ),
        ]),
        Line::from(vec![
            Span::styled(" Backups      ", theme::muted()),
            Span::styled("/var/backups/temper-<timestamp>/", theme::base()),
        ]),
        Line::from(vec![
            Span::styled(" Audit trail  ", theme::muted()),
            Span::styled(crate::audit::default_path().display().to_string(), theme::base()),
        ]),
        Line::from(""),
        Line::from(Span::styled(" Quick shortcuts", theme::accent())),
        Line::from(Span::styled(
            " 1-7 / [ ] Switch tabs   ? Help   q Quit",
            theme::base(),
        )),
        Line::from(Span::styled(
            " System: ←/→ Overview/Health/Processes   Setup: k Packages checklist",
            theme::base(),
        )),
        Line::from(Span::styled(
            " Services: s start/stop   e enable/disable   R restart",
            theme::base(),
        )),
        Line::from(Span::styled(
            " Network: ←/→ section   d delete rule   b ban IP",
            theme::base(),
        )),
        Line::from(Span::styled(
            " Tools: Quick Host Settings, Cleanup, VPS Diagnostics, Revert, Config, Audit, Update",
            theme::base(),
        )),
        Line::from(Span::styled(
            " About: u check updates   U install available update",
            theme::base(),
        )),
        Line::from(""),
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
