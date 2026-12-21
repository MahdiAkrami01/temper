// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, ConfigFile};
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, padded_inner, render_action_bar, split_scrollbar, title_with_spinner, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let file = app.config_view.file;
    let path = file.path();
    let loading = app.config_view.backup_rx.is_some();
    let title = format!(
        " {} ",
        title_with_spinner(
            app,
            &format!("{} — {}", file.label(), path.display()),
            loading
        )
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(title, theme::accent()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let content = if app.config_view.content.trim().is_empty() {
        match file {
            ConfigFile::Config => format!(
                "No saved config at {}.\n\nIt is created after your first confirmed run with state enabled.\nSecrets (admin_password, ssh_pubkey) are never written to it.",
                path.display()
            ),
            ConfigFile::Manifest => format!(
                "No manifest at {} yet.\n\nIt is created when modules are applied and records created/modified files, original backup paths and newly installed packages per module.",
                path.display()
            ),
        }
    } else {
        app.config_view.content.clone()
    };
    let build = |width: usize| -> Vec<Line<'static>> {
        let mut lines: Vec<Line<'static>> = Vec::new();
        for raw in content.lines() {
            let style = if raw.trim_start().starts_with('#') {
                theme::muted()
            } else if raw.trim_start().starts_with('[') {
                theme::accent()
            } else {
                theme::base()
            };
            for part in wrap_text(raw, width.max(1)) {
                lines.push(Line::from(Span::styled(part, style)));
            }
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
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
    if app.config_view.scroll > max_scroll {
        app.config_view.scroll = max_scroll;
    }
    let scroll = app.config_view.scroll;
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
        &[
            ("[b] Backup /etc", "b"),
            ("[Tab] File", "Tab"),
            ("[d] Reset", "d"),
            ("[r] Refresh", "r"),
        ],
    );
}
