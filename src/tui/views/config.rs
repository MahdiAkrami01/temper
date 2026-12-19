// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, ConfigFile};
use crate::tui::hitmap::ScrollArea;
use crate::tui::theme;
use crate::tui::widgets::wrap_text;
use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let file = app.config_view.file;
    let path = file.path();
    let title = format!(" {} — {} ", file.label(), path.display());
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border_focus())
        .style(theme::base())
        .title(Span::styled(title, theme::accent()));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let width = inner.width.saturating_sub(1).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        match file {
            ConfigFile::Config => {
                if app.state_loaded {
                    " Saved config (loaded on this run) — Tab switches to manifest.toml, d resets config"
                } else {
                    " Saved config (defaults; no saved config loaded) — Tab switches to manifest.toml, d resets config"
                }
            }
            ConfigFile::Manifest => {
                " Manifest tracking applied modules, created/modified files and installed packages — Tab switches to config.toml"
            }
        },
        theme::muted(),
    )));
    lines.push(Line::from(""));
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
    for raw in content.lines() {
        let style = if raw.trim_start().starts_with('#') {
            theme::muted()
        } else if raw.trim_start().starts_with('[') {
            theme::accent()
        } else {
            theme::base()
        };
        for part in wrap_text(raw, width) {
            lines.push(Line::from(Span::styled(part, style)));
        }
    }
    let inner_h = inner.height as usize;
    let max_scroll = lines.len().saturating_sub(inner_h);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    if app.config_view.scroll > max_scroll {
        app.config_view.scroll = max_scroll;
    }
    let paragraph = Paragraph::new(lines)
        .style(theme::base())
        .scroll((app.config_view.scroll.min(u16::MAX as usize) as u16, 0));
    frame.render_widget(paragraph, inner);
}
