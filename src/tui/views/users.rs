// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::{App, UsersFocus};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, loading_line, padded_inner, render_action_bar, split_scrollbar,
    styled_value_lines, title_with_spinner, value_lines, wrap_text,
};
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

fn account_tags(a: &UserAccount) -> Vec<Span<'static>> {
    let mut spans = vec![Span::styled(format!("uid {}", a.uid), theme::muted())];
    if a.is_root {
        spans.push(Span::styled("root".to_string(), theme::accent()));
    }
    if a.is_current {
        spans.push(Span::styled("current".to_string(), theme::accent()));
    }
    if a.locked {
        spans.push(Span::styled("locked".to_string(), theme::warn()));
    }
    match a.sudo {
        SudoPolicy::None => {}
        SudoPolicy::Password => spans.push(Span::styled("sudo".to_string(), theme::accent())),
        SudoPolicy::Nopasswd => {
            spans.push(Span::styled("sudo nopasswd".to_string(), theme::warn()))
        }
    }
    let mut joined = Vec::new();
    for (i, span) in spans.into_iter().enumerate() {
        if i > 0 {
            joined.push(Span::styled("  ".to_string(), theme::base()));
        }
        joined.push(span);
    }
    joined
}

fn render_accounts(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.users.focus == UsersFocus::Accounts;
    let title = title_with_spinner(
        app,
        &format!(
            "Accounts ({}){}",
            app.users.accounts.len(),
            if app.users.show_system {
                " +system"
            } else {
                ""
            }
        ),
        app.users.rx.is_some(),
    );
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), theme::bold()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let inner = chunks[0];
    if app.users.accounts.is_empty() {
        app.hitmap.add_scroll(inner, ScrollArea::UsersAccounts);
        let line = if app.users.rx.is_some() {
            loading_line(app, "Loading accounts")
        } else {
            Line::from(Span::styled("No user accounts found.", theme::muted()))
        };
        frame.render_widget(Paragraph::new(line).style(theme::base()), inner);
        render_action_bar(
            frame,
            chunks[1],
            app,
            &[("[s] System", "s"), ("[r] Refresh", "r")],
        );
        return;
    }
    let view = inner.height as usize;
    let selected = app.users.selected.min(app.users.accounts.len() - 1);
    let build_rows = |width: usize| -> Vec<(usize, Vec<Line>)> {
        app.users
            .accounts
            .iter()
            .enumerate()
            .map(|(idx, account)| {
                let lines = styled_value_lines(
                    &account.name,
                    account_tags(account),
                    width,
                    idx == selected,
                );
                (idx, lines)
            })
            .collect()
    };
    let mut rendered = build_rows(inner.width as usize);
    let mut total: usize = rendered.iter().map(|(_, l)| l.len()).sum();
    let (mut content_rect, mut track) = split_scrollbar(inner, total, view);
    if track.is_some() && content_rect.width > 0 {
        rendered = build_rows(content_rect.width as usize);
        total = rendered.iter().map(|(_, l)| l.len()).sum();
        (content_rect, track) = split_scrollbar(inner, total, view);
    }
    let heights: Vec<usize> = rendered.iter().map(|(_, lines)| lines.len()).collect();
    let sel_start: usize = heights.iter().take(selected).sum();
    let sel_h = heights.get(selected).copied().unwrap_or(1);
    let start = (sel_start + sel_h)
        .saturating_sub(view)
        .min(total.saturating_sub(view));
    app.scroll_max
        .insert(ScrollArea::UsersAccounts, total.saturating_sub(view));
    app.hitmap
        .add_scroll(content_rect, ScrollArea::UsersAccounts);
    let mut entry_start = 0usize;
    for (idx, h) in heights.iter().enumerate() {
        let from = entry_start.max(start);
        let to = (entry_start + h).min(start + view);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (from - start) as u16,
                    content_rect.width,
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
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view);
    }
    render_action_bar(
        frame,
        chunks[1],
        app,
        &[("[s] System", "s"), ("[r] Refresh", "r")],
    );
}

fn render_details(frame: &mut Frame, area: Rect, app: &mut App) {
    let focused = app.users.focus == UsersFocus::Details;
    let title = title_with_spinner(app, "Account Details & Controls", app.users.rx.is_some());
    let block = Block::default()
        .borders(Borders::ALL)
        .border_style(pane_border(app, focused))
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), theme::bold()));
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let view = inner.height as usize;
    let account = app.users.accounts.get(app.users.selected).cloned();
    let build_lines =
        |width: usize, show_actions: bool| -> (Vec<Line<'static>>, Vec<(usize, usize)>) {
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
                ] {
                    lines.extend(value_lines(label, &value, width));
                }
                let sudo_style = match a.sudo {
                    SudoPolicy::None => theme::muted(),
                    SudoPolicy::Password => theme::accent(),
                    SudoPolicy::Nopasswd => theme::warn(),
                };
                lines.extend(styled_value_lines(
                    "Sudo",
                    vec![Span::styled(a.sudo.label().to_string(), sudo_style)],
                    width,
                    false,
                ));
                let locked_style = if a.locked {
                    theme::warn()
                } else {
                    theme::muted()
                };
                lines.extend(styled_value_lines(
                    "Locked",
                    vec![Span::styled(
                        if a.locked { "yes" } else { "no" }.to_string(),
                        locked_style,
                    )],
                    width,
                    false,
                ));
                let linger_style = if a.linger {
                    theme::ok()
                } else {
                    theme::muted()
                };
                lines.extend(styled_value_lines(
                    "Linger",
                    vec![Span::styled(
                        if a.linger { "enabled" } else { "disabled" }.to_string(),
                        linger_style,
                    )],
                    width,
                    false,
                ));
                let (sessions_text, sessions_style) = if a.sessions.is_empty() {
                    ("(none)".to_string(), theme::muted())
                } else {
                    (a.sessions.join("; "), theme::ok())
                };
                lines.extend(styled_value_lines(
                    "Active sessions",
                    vec![Span::styled(sessions_text, sessions_style)],
                    width,
                    false,
                ));
                lines.extend(value_lines(
                    "SSH keys",
                    &format!("{} key(s)", a.keys.len()),
                    width,
                ));
                if !a.gecos.is_empty() {
                    lines.extend(value_lines("Full name", &a.gecos, width));
                }
                for key in &a.keys {
                    lines.extend(value_lines(
                        "Key",
                        &format!("{}  {}  {}", key.kind, key.fingerprint, key.comment),
                        width,
                    ));
                }
                lines.push(Line::from(""));
                lines.push(Line::from(Span::styled("Actions", theme::accent())));
            } else {
                let line = if app.users.rx.is_some() {
                    loading_line(app, "Loading accounts")
                } else {
                    Line::from(Span::styled(
                        "Select an account to inspect it.",
                        theme::muted(),
                    ))
                };
                lines.push(line);
            }
            let mut action_rows: Vec<(usize, usize)> = Vec::new();
            if show_actions {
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
            }
            if let Some(msg) = &app.users.message {
                lines.push(Line::from(""));
                for part in wrap_text(msg, width) {
                    lines.push(Line::from(Span::styled(part, theme::muted())));
                }
            }
            (lines, action_rows)
        };
    let (mut lines, mut action_rows) = build_lines(inner.width as usize, true);
    let (mut content_rect, mut track) = split_scrollbar(inner, lines.len(), view);
    if track.is_some() && content_rect.width > 0 {
        (lines, action_rows) = build_lines(content_rect.width as usize, true);
        (content_rect, track) = split_scrollbar(inner, lines.len(), view);
    }
    let max_scroll = lines.len().saturating_sub(view);
    if focused && app.users.last_action != app.users.action {
        if let Some((_, row)) = action_rows.iter().find(|(idx, _)| *idx == app.users.action) {
            if *row < app.users.detail_scroll {
                app.users.detail_scroll = *row;
            } else if row + 1 > app.users.detail_scroll + view {
                app.users.detail_scroll = row + 1 - view;
            }
            app.users.last_action = app.users.action;
        }
    }
    app.users.detail_scroll = app.users.detail_scroll.min(max_scroll);
    app.scroll_max.insert(ScrollArea::ToolsBody, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::ToolsBody);
    for (idx, row) in action_rows {
        if row >= app.users.detail_scroll && row < app.users.detail_scroll + view {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + (row - app.users.detail_scroll) as u16,
                    content_rect.width,
                    1,
                ),
                HitAction::UserAction(idx),
            );
        }
    }
    let start = app.users.detail_scroll;
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(start).take(view).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view);
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let left_w = if area.width < 90 { 26 } else { 32 };
    let chunks = Layout::horizontal([Constraint::Length(left_w), Constraint::Min(0)])
        .spacing(1)
        .split(area);
    render_accounts(frame, chunks[0], app);
    render_details(frame, chunks[1], app);
}
