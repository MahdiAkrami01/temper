// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::modules;
use crate::sys::{hostname, kernel_release};
use crate::tui::app::{App, Screen, StatusKind};
use crate::tui::theme;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;

pub fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for raw in text.lines() {
        if raw.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut count = 0usize;
        for ch in raw.chars() {
            if count >= width {
                out.push(std::mem::take(&mut current));
                count = 0;
            }
            current.push(ch);
            count += 1;
        }
        out.push(current);
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

pub fn key_hints(screen: Screen) -> &'static str {
    match screen {
        Screen::Dashboard => {
            "←↑↓→ select card • Enter edit module • 1 Quick • 2 Custom • 3 Proxy • 4 Health • 5 Config • q Quit"
        }
        Screen::Setup => {
            "↑↓ select • Space toggle • Enter edit/toggle • Tab/→ focus • r Review & Confirm Plan • Esc back"
        }
        Screen::Quick => "↑↓ field • ←→ cycle option • Enter edit/continue • Esc back",
        Screen::Proxy => "o Turn ON • f Turn OFF • e Edit URL • t Toggle scope • s Session only • Esc back",
        Screen::Plan => "↑↓/PgUp/PgDn scroll • Enter/y Run • b/Esc Back • q Abort",
        Screen::Runner => "↑↓/PgUp/PgDn scroll log • End live tail • Home top • Ctrl+C Quit",
        Screen::Health => "↑↓/PgUp/PgDn scroll • r Refresh • Esc/q back",
        Screen::Config => "↑↓/PgUp/PgDn scroll • d Delete saved config • Esc/q back",
    }
}

fn status_style(kind: StatusKind) -> Style {
    match kind {
        StatusKind::Info => theme::accent(),
        StatusKind::Ok => theme::ok(),
        StatusKind::Warn => theme::warn(),
        StatusKind::Error => theme::err(),
    }
}

pub fn render_header(frame: &mut Frame, area: Rect, app: &App) {
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border())
        .style(theme::base());
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let os = app.env.os_label();
    let badge = modules::proxy::proxy_badge_text(&app.settings);
    let proxy_style = if modules::proxy::proxy_is_active() {
        theme::ok()
    } else {
        theme::muted()
    };
    let mut line1 = vec![
        Span::styled(" temper ", theme::accent()),
        Span::styled(format!("v{}", env!("CARGO_PKG_VERSION")), theme::bold()),
        Span::styled("  │  ", theme::dim()),
        Span::styled(os, theme::base()),
        Span::styled("  │  kernel ", theme::muted()),
        Span::styled(kernel_release(), theme::base()),
        Span::styled("  │  host ", theme::muted()),
        Span::styled(hostname(), theme::base()),
        Span::styled("  │  Proxy: ", theme::muted()),
        Span::styled(badge, proxy_style),
    ];
    if app.dry_run {
        line1.push(Span::styled("  [DRY-RUN]", theme::warn()));
    }
    let pkg = if app.env.pkg_mgr.is_empty() {
        "unknown"
    } else {
        &app.env.pkg_mgr
    };
    let line2 = vec![
        Span::styled(
            format!(
                " family={}  pkg={}  virt={}  arch={}  ",
                app.env.os_family,
                pkg,
                app.env.virt_label(),
                app.env.arch
            ),
            theme::muted(),
        ),
        Span::styled(
            if app.state_loaded {
                "saved config: loaded"
            } else {
                "saved config: defaults"
            },
            if app.state_loaded {
                theme::ok()
            } else {
                theme::dim()
            },
        ),
    ];
    let paragraph = Paragraph::new(vec![Line::from(line1), Line::from(line2)])
        .style(theme::base())
        .wrap(Wrap { trim: false });
    frame.render_widget(paragraph, inner);
}

pub fn render_footer(frame: &mut Frame, area: Rect, app: &App) {
    let hints = Line::from(Span::styled(key_hints(app.screen), theme::muted()));
    let status = match &app.status {
        Some(msg) => Line::from(Span::styled(
            format!(" {}", msg.text),
            status_style(msg.kind),
        )),
        None => Line::from(Span::styled(
            if app.dry_run {
                " dry-run: nothing will be modified"
            } else {
                ""
            },
            theme::dim(),
        )),
    };
    let paragraph = Paragraph::new(vec![hints, status]).style(theme::base());
    frame.render_widget(paragraph, area);
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    let x = area.x + (area.width.saturating_sub(width)) / 2;
    let y = area.y + (area.height.saturating_sub(height)) / 2;
    Rect::new(x, y, width, height)
}

pub fn render_input_modal(frame: &mut Frame, area: Rect, app: &App) {
    let Some(modal) = &app.modal else {
        return;
    };
    let min_width = area.width.min(40);
    let max_width = area.width.min(88).max(min_width);
    let width = area.width.saturating_sub(8).clamp(min_width, max_width);
    let inner_width = width.saturating_sub(2).max(1) as usize;
    let prompt_lines = wrap_text(&modal.prompt, inner_width);
    let mut lines: Vec<Line> = Vec::new();
    for line in prompt_lines.into_iter().take(3) {
        lines.push(Line::from(Span::styled(line, theme::muted())));
    }
    lines.push(Line::from(""));
    let shown = if modal.masked {
        "•".repeat(modal.value.chars().count())
    } else {
        modal.value.clone()
    };
    lines.push(Line::from(vec![
        Span::styled("> ", theme::accent()),
        Span::styled(shown, theme::bold()),
        Span::styled("▏", theme::accent()),
    ]));
    if let Some(msg) = &app.status {
        if matches!(msg.kind, StatusKind::Error | StatusKind::Warn) {
            lines.push(Line::from(Span::styled(
                msg.text.clone(),
                status_style(msg.kind),
            )));
        }
    }
    lines.push(Line::from(Span::styled(
        "Enter save • Esc cancel • Ctrl+U clear",
        theme::dim(),
    )));
    let height = ((lines.len() as u16) + 2)
        .max(7)
        .min(area.height.max(1))
        .min(14);
    let modal_area = centered_rect(area, width, height);
    frame.render_widget(Clear, modal_area);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(theme::border_focus())
        .style(theme::panel())
        .title(Span::styled(format!(" {} ", modal.title), theme::accent()));
    let inner = block.inner(modal_area);
    frame.render_widget(block, modal_area);
    let paragraph = Paragraph::new(lines)
        .style(theme::panel())
        .wrap(Wrap { trim: false });
    frame.render_widget(paragraph, inner);
}
