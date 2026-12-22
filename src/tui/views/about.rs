// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config;
use crate::selfupdate::{InstallStatus, INSTALL_PATH};
use crate::tui::app::App;
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, padded_inner, pane_block, render_action_bar, split_scrollbar,
    styled_value_lines, title_with_spinner, value_lines, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::Line;
use ratatui::text::Span;
use ratatui::widgets::Paragraph;
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let loading = app.tools.update.checking
        || app.tools.update.installing
        || app.tools.update.installing_binary;
    let title = title_with_spinner(app, "About", loading);
    let block = pane_block(&title, app.content_focused());
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let version = env!("CARGO_PKG_VERSION");
    let install_status = app.tools.update.install_status;
    let current_exe = app.tools.update.current_exe.clone();
    let (update_text, update_style) = {
        let st = &app.tools.update;
        if st.installing {
            (
                format!("Installing v{}…", st.latest.clone().unwrap_or_default()),
                theme::accent(),
            )
        } else if st.installing_binary {
            ("Installing temper…".to_string(), theme::accent())
        } else if st.checking {
            ("Checking GitHub releases…".to_string(), theme::accent())
        } else if st.message.starts_with("Updated to v")
            || st.message.starts_with("Installed temper")
        {
            (st.message.clone(), theme::ok())
        } else if st.message.to_ascii_lowercase().contains("failed") {
            (st.message.clone(), theme::err())
        } else if st.message.starts_with("Update available") {
            (st.message.clone(), theme::warn())
        } else if !st.message.is_empty() {
            (st.message.clone(), theme::muted())
        } else {
            ("Not checked yet".to_string(), theme::muted())
        }
    };
    let (install_text, install_style) = match install_status {
        InstallStatus::Installed => (format!("Installed ({})", INSTALL_PATH), theme::ok()),
        InstallStatus::NotInstalled => ("Not installed (portable)".to_string(), theme::warn()),
        InstallStatus::InstalledDifferent => (
            "Installed (running different binary)".to_string(),
            theme::warn(),
        ),
        InstallStatus::RestartPending => ("Installed (restart required)".to_string(), theme::ok()),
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
        let banner = match install_status {
            InstallStatus::NotInstalled => Some(format!(
                "⚠ temper is not installed — running in temporary mode ({}). Press [I] to install to {}.",
                current_exe, INSTALL_PATH
            )),
            InstallStatus::InstalledDifferent => Some(format!(
                "⚠ Running from {} (installed binary at {}). Press [I] to replace it.",
                current_exe, INSTALL_PATH
            )),
            InstallStatus::Installed => None,
            InstallStatus::RestartPending => Some(
                "✓ temper was updated on disk — restart temper to run the new version."
                    .to_string(),
            ),
        };
        if let Some(banner) = banner {
            let style = if install_status == InstallStatus::RestartPending {
                theme::ok()
            } else {
                theme::warn()
            };
            for part in wrap_text(&banner, width.max(1)) {
                lines.push(Line::from(Span::styled(part, style)));
            }
            lines.push(Line::from(""));
        }
        lines.extend(styled_value_lines(
            "Installation",
            vec![Span::styled(install_text.clone(), install_style)],
            width,
            false,
        ));
        for (label, value) in [
            ("License", "GNU AGPLv3 (AGPL-3.0-or-later)".to_string()),
            (
                "Repository",
                "https://github.com/MahdiAkrami01/temper".to_string(),
            ),
        ] {
            lines.extend(value_lines(label, &value, width));
        }
        lines.extend(styled_value_lines(
            "Updates",
            vec![Span::styled(update_text.clone(), update_style)],
            width,
            false,
        ));
        let auto_update = config::is_truthy(&app.settings.auto_update_check);
        lines.extend(styled_value_lines(
            "Auto update check",
            vec![Span::styled(
                if auto_update { "ON" } else { "OFF" }.to_string(),
                if auto_update {
                    theme::ok()
                } else {
                    theme::muted()
                },
            )],
            width,
            false,
        ));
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
        for part in wrap_text(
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

    let install_label = match install_status {
        InstallStatus::NotInstalled => Some("[I] Install".to_string()),
        InstallStatus::InstalledDifferent => Some("[I] Reinstall".to_string()),
        InstallStatus::Installed | InstallStatus::RestartPending => None,
    };
    let update_label = app
        .tools
        .update
        .latest
        .as_ref()
        .map(|v| format!("[U] Update to v{}", v));
    let mut entries: Vec<(&str, &str)> = Vec::new();
    if let Some(label) = install_label.as_deref() {
        entries.push((label, "I"));
    }
    entries.push(("[u] Check updates", "u"));
    entries.push(("[a] Auto-check", "a"));
    if let Some(label) = update_label.as_deref() {
        entries.push((label, "U"));
    }
    render_action_bar(frame, chunks[1], app, &entries);
}
