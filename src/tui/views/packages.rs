// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    padded_inner, render_action_bar, value_lines, value_lines_selected, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;

fn frame_block(title: &str, app: &App) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_style(app.content_border())
        .style(theme::base())
        .title(Span::styled(
            format!(" {} ", title),
            crate::tui::theme::accent(),
        ))
}

fn message_lines(app: &App, width: usize) -> (Vec<Line<'static>>, u16) {
    let lines: Vec<Line<'static>> = app
        .packages
        .message
        .as_deref()
        .map(|msg| {
            wrap_text(msg, width)
                .into_iter()
                .take(3)
                .map(|part| Line::from(Span::styled(part, theme::ok())))
                .collect()
        })
        .unwrap_or_default();
    let h = lines.len() as u16;
    (lines, h)
}

fn build_spans(visual: &[(Option<usize>, Line)]) -> Vec<(usize, usize, usize)> {
    let mut spans: Vec<(usize, usize, usize)> = Vec::new();
    for (pos, (idx, _)) in visual.iter().enumerate() {
        let Some(idx) = idx else { continue };
        match spans.last_mut() {
            Some(last) if last.0 == *idx => last.2 += 1,
            _ => spans.push((*idx, pos, 1)),
        }
    }
    spans
}

fn selection_offset(
    spans: &[(usize, usize, usize)],
    selected: usize,
    scroll: usize,
    view_rows: usize,
    max_scroll: usize,
) -> usize {
    let mut s = scroll;
    if let Some((_, sel_start, sel_h)) = spans.iter().find(|(idx, _, _)| *idx == selected) {
        if *sel_start < s {
            s = *sel_start;
        } else if *sel_start + *sel_h > s + view_rows {
            s = (*sel_start + *sel_h).saturating_sub(view_rows);
        }
    }
    s.min(max_scroll)
}

fn register_rows(
    app: &mut App,
    rows_area: Rect,
    spans: &[(usize, usize, usize)],
    offset: usize,
    view_rows: usize,
    make: impl Fn(usize) -> HitAction,
) {
    for (idx, entry_start, h) in spans {
        let from = (*entry_start).max(offset);
        let to = (*entry_start + *h).min(offset + view_rows);
        if from < to {
            app.hitmap.add(
                Rect::new(
                    rows_area.x,
                    rows_area.y + (from - offset) as u16,
                    rows_area.width,
                    (to - from) as u16,
                ),
                make(*idx),
            );
        }
    }
}

fn render_updates(frame: &mut Frame, area: Rect, app: &mut App) {
    let updates = app.packages.updates.clone();
    let title = if app.packages.updates_loaded {
        format!("Updates ({})", updates.len())
    } else {
        "Updates".to_string()
    };
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let (msg_lines, msg_h) = message_lines(app, width);
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
    if updates.is_empty() {
        let text = if !app.packages.updates_loaded && app.packages.updates_rx.is_some() {
            "Querying package updates"
        } else {
            "No package updates available."
        };
        visual.push((None, Line::from(Span::styled(text, theme::muted()))));
    } else {
        let selected = app
            .packages
            .update_selected
            .min(updates.len().saturating_sub(1));
        for (idx, pkg) in updates.iter().enumerate() {
            let mut spans: Vec<Span> = Vec::new();
            if pkg.security {
                spans.push(Span::styled("[SECURITY] ".to_string(), theme::badge_err()));
            }
            if !pkg.current.is_empty() {
                spans.push(Span::styled(pkg.current.clone(), theme::muted()));
                spans.push(Span::styled(" -> ".to_string(), theme::dim()));
            }
            spans.push(Span::styled(pkg.candidate.clone(), theme::ok()));
            spans.push(Span::styled(
                format!("  [{}]", pkg.repo),
                theme::badge_info(),
            ));
            let lines =
                crate::tui::widgets::styled_value_lines(&pkg.name, spans, width, idx == selected);
            visual.extend(lines.into_iter().map(|line| (Some(idx), line)));
        }
    }
    let spans = build_spans(&visual);
    let view_rows = body.height as usize;
    let max_scroll = visual.len().saturating_sub(view_rows);
    let selected = app
        .packages
        .update_selected
        .min(updates.len().saturating_sub(1));
    if !updates.is_empty() && app.packages.update_last_selected != Some(selected) {
        app.packages.update_scroll = selection_offset(
            &spans,
            selected,
            app.packages.update_scroll,
            view_rows,
            max_scroll,
        );
        app.packages.update_last_selected = Some(selected);
    }
    app.packages.update_scroll = app.packages.update_scroll.min(max_scroll);
    let offset = app.packages.update_scroll;
    app.scroll_max.insert(ScrollArea::PkgUpdates, max_scroll);
    app.hitmap.add_scroll(body, ScrollArea::PkgUpdates);
    register_rows(
        app,
        body,
        &spans,
        offset,
        view_rows,
        HitAction::PkgUpdateRow,
    );
    let lines: Vec<Line> = visual
        .into_iter()
        .skip(offset)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), body);
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    render_action_bar(
        frame,
        chunks[2],
        app,
        &[
            ("[u] Upgrade", "u"),
            ("[U] All", "U"),
            ("[a] Install", "a"),
            ("[s] Search", "s"),
            ("[v] Info", "v"),
            ("[r] Refresh", "r"),
        ],
    );
}

fn render_installed(frame: &mut Frame, area: Rect, app: &mut App) {
    let rows = app.installed_rows();
    let block = frame_block(&format!("Installed ({})", rows.len()), app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let filter_active = app.packages.filter_editing || !app.packages.filter.value().is_empty();
    let filter_lines: Vec<Line> = if filter_active {
        let label = if app.packages.filter_editing {
            "Filter (editing): "
        } else {
            "Filter: "
        };
        vec![Line::from(vec![
            Span::styled(label, theme::accent()),
            Span::styled(app.packages.filter.value().to_string(), theme::bold()),
        ])]
    } else {
        Vec::new()
    };
    let (msg_lines, msg_h) = message_lines(app, width);
    let filter_h = filter_lines.len() as u16;
    let chunks = Layout::vertical([
        Constraint::Length(filter_h),
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
    ])
    .split(inner);
    if filter_h > 0 {
        frame.render_widget(Paragraph::new(filter_lines).style(theme::base()), chunks[0]);
    }
    let body = chunks[1];
    let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
    if rows.is_empty() {
        let text = if !app.packages.installed_loaded && app.packages.installed_rx.is_some() {
            "Querying installed packages"
        } else if !app.packages.filter.value().trim().is_empty() {
            "No matching packages."
        } else {
            "No installed packages loaded."
        };
        visual.push((None, Line::from(Span::styled(text, theme::muted()))));
    } else {
        let selected = app
            .packages
            .installed_selected
            .min(rows.len().saturating_sub(1));
        for (idx, pkg) in rows.iter().enumerate() {
            let label = if pkg.held {
                format!("[HELD] {}", pkg.name)
            } else {
                pkg.name.clone()
            };
            let value = format!("{}  {}  {}", pkg.version, pkg.arch, pkg.summary);
            let lines = if idx == selected {
                value_lines_selected(&label, &value, width)
            } else {
                value_lines(&label, &value, width)
            };
            visual.extend(lines.into_iter().map(|line| (Some(idx), line)));
        }
    }
    let spans = build_spans(&visual);
    let view_rows = body.height as usize;
    let max_scroll = visual.len().saturating_sub(view_rows);
    let selected = app
        .packages
        .installed_selected
        .min(rows.len().saturating_sub(1));
    if !rows.is_empty() && app.packages.installed_last_selected != Some(selected) {
        app.packages.installed_scroll = selection_offset(
            &spans,
            selected,
            app.packages.installed_scroll,
            view_rows,
            max_scroll,
        );
        app.packages.installed_last_selected = Some(selected);
    }
    app.packages.installed_scroll = app.packages.installed_scroll.min(max_scroll);
    let offset = app.packages.installed_scroll;
    app.scroll_max.insert(ScrollArea::PkgInstalled, max_scroll);
    app.hitmap.add_scroll(body, ScrollArea::PkgInstalled);
    register_rows(
        app,
        body,
        &spans,
        offset,
        view_rows,
        HitAction::PkgInstalledRow,
    );
    let lines: Vec<Line> = visual
        .into_iter()
        .skip(offset)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), body);
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[2]);
    }
    let held = rows.get(selected).map(|pkg| pkg.held).unwrap_or(false);
    render_action_bar(
        frame,
        chunks[3],
        app,
        &[
            ("[/] Filter", "/"),
            ("[a] Install", "a"),
            (if held { "[h] Unhold" } else { "[h] Hold" }, "h"),
            ("[v] Info", "v"),
            ("[s] Search", "s"),
            ("[x] Del", "x"),
            ("[r] Refresh", "r"),
        ],
    );
}

fn render_repos(frame: &mut Frame, area: Rect, app: &mut App) {
    let repos = app.packages.repos.clone();
    let block = frame_block(&format!("Repositories ({})", repos.len()), app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let (msg_lines, msg_h) = message_lines(app, width);
    let chunks = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
    ])
    .split(inner);
    let body = chunks[0];
    let mut visual: Vec<Line> = Vec::new();
    if repos.is_empty() {
        let text = if !app.packages.repos_loaded && app.packages.repos_rx.is_some() {
            "Reading repository configuration"
        } else {
            "No package repositories configured."
        };
        visual.push(Line::from(Span::styled(text, theme::muted())));
    } else {
        for repo in &repos {
            let state = if repo.enabled { "enabled" } else { "disabled" };
            let label = format!("{}  [{}]  {}", repo.kind, state, repo.name);
            let value = if repo.detail.is_empty() {
                format!("({})", repo.source)
            } else {
                format!("{}  ({})", repo.detail, repo.source)
            };
            visual.extend(value_lines(&label, &value, width));
        }
    }
    let view_rows = body.height as usize;
    let max_scroll = visual.len().saturating_sub(view_rows);
    app.packages.repos_scroll = app.packages.repos_scroll.min(max_scroll);
    app.scroll_max.insert(ScrollArea::PkgRepos, max_scroll);
    app.hitmap.add_scroll(body, ScrollArea::PkgRepos);
    let offset = app.packages.repos_scroll;
    let lines: Vec<Line> = visual.into_iter().skip(offset).take(view_rows).collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), body);
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    render_action_bar(frame, chunks[2], app, &[("[r] Refresh", "r")]);
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.packages_sub {
        0 => render_updates(frame, area, app),
        1 => render_installed(frame, area, app),
        _ => render_repos(frame, area, app),
    }
}
