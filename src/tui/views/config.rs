// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::config;
use crate::tui::app::App;
use crate::tui::theme;
use crate::tui::widgets::wrap_text;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let path = config::default_state_path();
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border_focus())
        .style(theme::base())
        .title(Span::styled(" Saved Config ", theme::accent()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled(" File: ", theme::muted()),
        Span::styled(path.display().to_string(), theme::bold()),
    ]));
    lines.push(Line::from(Span::styled(
        if app.state_loaded {
            " Status: loaded on this run"
        } else {
            " Status: defaults (no saved config loaded)"
        },
        if app.state_loaded {
            theme::ok()
        } else {
            theme::muted()
        },
    )));
    if app.config_view.confirm_reset {
        lines.push(Line::from(Span::styled(
            " Delete this saved config? Press y to confirm, n/Esc to cancel.",
            theme::err(),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            " Press d to delete the saved config (next run starts from defaults).",
            theme::dim(),
        )));
    }
    lines.push(Line::from(""));
    let content = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => format!(
            "No saved config at {}.\n\nIt is created after your first confirmed run with state enabled.\nSecrets (admin_password, ssh_pubkey) are never written to this file.",
            path.display()
        ),
    };
    for raw in content.lines() {
        let style = if raw.trim_start().starts_with('#') {
            theme::muted()
        } else {
            theme::base()
        };
        for part in wrap_text(raw, width) {
            lines.push(Line::from(Span::styled(part, style)));
        }
    }
    let inner_h = inner.height as usize;
    let max_scroll = lines.len().saturating_sub(inner_h);
    if app.config_view.scroll > max_scroll {
        app.config_view.scroll = max_scroll;
    }
    let paragraph = Paragraph::new(lines)
        .style(theme::base())
        .scroll((app.config_view.scroll.min(u16::MAX as usize) as u16, 0));
    frame.render_widget(paragraph, inner);
}
