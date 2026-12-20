// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, UsersFocus};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{padded_inner, value_lines, value_lines_selected};
use crate::users::{SudoPolicy, UserAccount};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn pane_border(app: &App, focused: bool) -> Style {
    if focused && app.content_focused() {
        theme::border_focus()
    } else {
        theme::border()
    }
}

fn account_tags(a: &UserAccount) -> String {
    let mut parts = vec![format!("uid {}", a.uid)];
    if a.is_root {
        parts.push("root".into());
    }
    if a.is_current {
        parts.push("current".into());
    }
    if a.locked {
        parts.push("locked".into());
    }
    match a.sudo {
        SudoPolicy::None => {}
        SudoPolicy::Password => parts.push("sudo".into()),
        SudoPolicy::Nopasswd => parts.push("sudo nopasswd".into()),
    }
    parts.join("  ")
}

fn render_accounts(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.users.focus == UsersFocus::Accounts;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(
            format!(
                " Accounts ({}){} ",
                app.users.accounts.len(),
                if app.users.show_system {
                    " +system"
                } else {
                    ""
                }
            ),
            theme::bold(),
        ));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    app.hitmap.add_scroll(inner, ScrollArea::UsersAccounts);
    if app.users.accounts.is_empty() {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Loading accounts…",
                theme::muted(),
            )))
            .style(theme::base()),
            inner,
        );
        return;
    }
    let width = inner.width as usize;
    let selected = app.users.selected.min(app.users.accounts.len() - 1);
    let rendered: Vec<(usize, Vec<Line>)> = app
        .users
        .accounts
        .iter()
        .enumerate()
        .map(|(idx, account)| {
            let tags = account_tags(account);
            let lines = if idx == selected {
                value_lines_selected(&account.name, &tags, width)
            } else {
                value_lines(&account.name, &tags, width)
            };
            (idx, lines)
        })
        .collect();
    let heights: Vec<usize> = rendered.iter().map(|(_, lines)| lines.len()).collect();
    let total: usize = heights.iter().sum();
    let view = inner.height as usize;
    let sel_start: usize = heights.iter().take(selected).sum();
    let sel_h = heights.get(selected).copied().unwrap_or(1);
    let start = (sel_start + sel_h)
        .saturating_sub(view)
        .min(total.saturating_sub(view));
    let mut entry_start = 0usize;
    for (idx, h) in heights.iter().enumerate() {
        let from = entry_start.max(start);
        let to = (entry_start + h).min(start + view);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    inner.x,
                    inner.y + (from - start) as u16,
                    inner.width,
                    (to - from) as u16,
                ),
                HitAction::AccountRow(idx),
            );
        }
        entry_start += h;
    }
    let lines: Vec<Line> = rendered
        .into_iter()
        .flat_map(|(_, lines)| lines)
        .skip(start)
        .take(view)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
}

fn render_details(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.users.focus == UsersFocus::Details;
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(" Account Details & Controls ", theme::bold()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    let width = inner.width as usize;
    let account = app.users.accounts.get(app.users.selected).cloned();
    let mut lines: Vec<Line> = Vec::new();
    if let Some(a) = &account {
        for (label, value) in [
            ("User", a.name.clone()),
            ("UID / GID", format!("{} / {}", a.uid, a.gid)),
            ("Home", a.home.clone()),
            ("Shell", a.shell.clone()),
            (
                "Groups",
                if a.groups.is_empty() {
                    "(none)".to_string()
                } else {
                    a.groups.join(", ")
                },
            ),
            ("Sudo", a.sudo.label().to_string()),
            ("Locked", if a.locked { "yes" } else { "no" }.to_string()),
            (
                "Linger",
                if a.linger { "enabled" } else { "disabled" }.to_string(),
            ),
            (
                "Active sessions",
                if a.sessions.is_empty() {
                    "(none)".to_string()
                } else {
                    a.sessions.join("; ")
                },
            ),
            ("SSH keys", format!("{} key(s)", a.keys.len())),
        ] {
            lines.extend(crate::tui::widgets::value_lines(label, &value, width));
        }
        if !a.gecos.is_empty() {
            lines.extend(crate::tui::widgets::value_lines(
                "Full name",
                &a.gecos,
                width,
            ));
        }
        for key in &a.keys {
            lines.extend(crate::tui::widgets::value_lines(
                "Key",
                &format!("{}  {}  {}", key.kind, key.fingerprint, key.comment),
                width,
            ));
        }
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled("Actions", theme::accent())));
    } else {
        lines.push(Line::from(Span::styled(
            "Select an account to inspect it.",
            theme::muted(),
        )));
    }
    let mut action_rows: Vec<(usize, usize)> = Vec::new();
    for (idx, label) in App::user_actions().iter().enumerate() {
        let active = idx == app.users.action && focused;
        action_rows.push((idx, lines.len()));
        lines.push(Line::from(Span::styled(
            format!("{} {}", if active { "›" } else { " " }, label),
            if active {
                theme::selected()
            } else {
                theme::base()
            },
        )));
    }
    if let Some(msg) = &app.users.message {
        lines.push(Line::from(""));
        for part in crate::tui::widgets::wrap_text(msg, width) {
            lines.push(Line::from(Span::styled(part, theme::muted())));
        }
    }
    let max_scroll = lines.len().saturating_sub(inner.height as usize);
    if focused && app.users.last_action != app.users.action {
        if let Some((_, row)) = action_rows.iter().find(|(idx, _)| *idx == app.users.action) {
            let height = inner.height as usize;
            if *row < app.users.detail_scroll {
                app.users.detail_scroll = *row;
            } else if row + 1 > app.users.detail_scroll + height {
                app.users.detail_scroll = row + 1 - height;
            }
            app.users.last_action = app.users.action;
        }
    }
    app.users.detail_scroll = app.users.detail_scroll.min(max_scroll);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::ToolsBody);
    for (idx, row) in action_rows {
        if row >= app.users.detail_scroll && row < app.users.detail_scroll + inner.height as usize {
            app.hitmap.add(
                Rect::new(
                    inner.x,
                    inner.y + (row - app.users.detail_scroll) as u16,
                    inner.width,
                    1,
                ),
                HitAction::UserAction(idx),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .scroll((app.users.detail_scroll.min(u16::MAX as usize) as u16, 0)),
        inner,
    );
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let left_w = if area.width < 90 { 26 } else { 32 };
    let chunks = Layout::horizontal([Constraint::Length(left_w), Constraint::Min(0)])
        .spacing(1)
        .split(area);
    render_accounts(frame, chunks[0], app);
    render_details(frame, chunks[1], app);
}
