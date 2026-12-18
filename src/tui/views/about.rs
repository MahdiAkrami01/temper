// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config;
use crate::tui::app::App;
use crate::tui::theme;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border_focus())
        .style(theme::base())
        .title(Span::styled(" About temper ", theme::accent()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let version = env!("CARGO_PKG_VERSION");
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
        Line::from(""),
        Line::from(Span::styled(" Quick shortcuts", theme::accent())),
        Line::from(Span::styled(
            " 1-6 / [ ] Switch tabs   ? Help   q Quit   Tab focus / switch file",
            theme::base(),
        )),
        Line::from(Span::styled(
            " Setup: Space toggle  Enter edit  / filter  p presets  r run",
            theme::base(),
        )),
        Line::from(Span::styled(
            " Revert: Space toggle  r review  u full uninstall  p purge packages",
            theme::base(),
        )),
        Line::from(Span::styled(
            " Config: d reset saved config   Health/System: r refresh",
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
