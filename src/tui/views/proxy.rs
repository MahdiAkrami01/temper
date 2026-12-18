// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::modules;
use crate::sys::valid_proxy_url;
use crate::tui::app::App;
use crate::tui::theme;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let chunks = Layout::vertical([Constraint::Length(8), Constraint::Min(0)]).split(area);

    let status_block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border_focus())
        .style(theme::panel())
        .title(Span::styled(" Proxy Switch ", theme::accent()));
    let status_inner = status_block.inner(chunks[0]);
    frame.render_widget(status_block, chunks[0]);

    let badge = modules::proxy::proxy_badge_text(&app.settings);
    let active = modules::proxy::proxy_is_active();
    let saved_url = if app.settings.proxy_url.trim().is_empty() {
        "(no URL saved)".to_string()
    } else {
        app.settings.proxy_url.clone()
    };
    let url_style =
        if app.settings.proxy_url.trim().is_empty() || valid_proxy_url(&app.settings.proxy_url) {
            theme::base()
        } else {
            theme::err()
        };
    let lines = vec![
        Line::from(vec![
            Span::styled("  Live status: ", theme::muted()),
            Span::styled(badge, if active { theme::ok() } else { theme::muted() }),
        ]),
        Line::from(vec![
            Span::styled("  Saved URL:   ", theme::muted()),
            Span::styled(saved_url, url_style),
        ]),
        Line::from(vec![
            Span::styled("  Scope:       ", theme::muted()),
            Span::styled(app.settings.proxy_scope.clone(), theme::base()),
            Span::styled("   enabled=", theme::muted()),
            Span::styled(app.settings.proxy_enabled.clone(), theme::base()),
        ]),
        Line::from(Span::styled(
            format!(
                "  Targets: apt={} dnf={} env={} containers={} proxychains={}",
                app.settings.proxy_apt,
                app.settings.proxy_dnf,
                app.settings.proxy_env,
                app.settings.proxy_containers,
                app.settings.proxy_proxychains
            ),
            theme::muted(),
        )),
        Line::from(Span::styled(
            format!("  no_proxy: {}", app.settings.no_proxy),
            theme::dim(),
        )),
    ];
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        status_inner,
    );

    let action_block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border())
        .style(theme::base())
        .title(Span::styled(" Actions ", theme::bold()));
    let action_inner = action_block.inner(chunks[1]);
    frame.render_widget(action_block, chunks[1]);
    let actions = vec![
        Line::from(vec![
            Span::styled("  [o] ", theme::accent()),
            Span::styled("Turn proxy ON now", theme::bold()),
            Span::styled("  (uses saved URL; one step)", theme::muted()),
        ]),
        Line::from(vec![
            Span::styled("  [f] ", theme::accent()),
            Span::styled("Turn proxy OFF now", theme::bold()),
            Span::styled("  (keeps the URL saved for later)", theme::muted()),
        ]),
        Line::from(vec![
            Span::styled("  [e] ", theme::accent()),
            Span::styled("Edit saved proxy URL", theme::bold()),
        ]),
        Line::from(vec![
            Span::styled("  [t] ", theme::accent()),
            Span::styled("Toggle scope", theme::bold()),
            Span::styled(
                format!("  (currently {})", app.settings.proxy_scope),
                theme::muted(),
            ),
        ]),
        Line::from(vec![
            Span::styled("  [s] ", theme::accent()),
            Span::styled("Use for this run only", theme::bold()),
            Span::styled("  (session scope, export env only)", theme::muted()),
        ]),
        Line::from(""),
        Line::from(Span::styled(
            "  Note: turning the proxy off never deletes the saved URL.",
            theme::dim(),
        )),
        Line::from(Span::styled(
            "  For URL credentials, proxy_url stays in saved config (mode 0600).",
            theme::dim(),
        )),
    ];
    frame.render_widget(Paragraph::new(actions).style(theme::base()), action_inner);
}
