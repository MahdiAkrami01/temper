// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, pad_to_width, padded_inner, render_action_bar, split_scrollbar,
    styled_value_lines, truncate_width, wrap_text,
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
    let updating = app.packages.updates_rx.is_some() || app.packages.action_rx.is_some();
    let title = crate::tui::widgets::title_with_spinner(app, &title, updating);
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
    let selected = app
        .packages
        .update_selected
        .min(updates.len().saturating_sub(1));
    let view_rows = body.height as usize;
    let build_visual = |w: usize| -> Vec<(Option<usize>, Line)> {
        let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
        if updates.is_empty() {
            let line = if updating {
                crate::tui::widgets::loading_line(app, "Querying package updates")
            } else {
                Line::from(Span::styled(
                    "No package updates available.",
                    theme::muted(),
                ))
            };
            visual.push((None, line));
        } else {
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
                    crate::tui::widgets::styled_value_lines(&pkg.name, spans, w, idx == selected);
                visual.extend(lines.into_iter().map(|line| (Some(idx), line)));
            }
        }
        visual
    };
    let mut visual = build_visual(width);
    let mut content_rect = body;
    let mut track: Option<Rect> = None;
    if visual.len() > view_rows && body.width > 2 {
        let (cr, t) = crate::tui::widgets::split_scrollbar(body, visual.len(), view_rows);
        content_rect = cr;
        track = t;
        visual = build_visual(content_rect.width as usize);
    }
    let spans = build_spans(&visual);
    let max_scroll = visual.len().saturating_sub(view_rows);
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
    app.hitmap.add_scroll(content_rect, ScrollArea::PkgUpdates);
    register_rows(
        app,
        content_rect,
        &spans,
        offset,
        view_rows,
        HitAction::PkgUpdateRow,
    );
    let total = visual.len();
    let lines: Vec<Line> = visual
        .into_iter()
        .skip(offset)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let Some(track) = track {
        crate::tui::widgets::draw_scrollbar(frame, track, app.glyphs, offset, total, view_rows);
    }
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
    let loading = app.packages.installed_rx.is_some() || app.packages.action_rx.is_some();
    let title = crate::tui::widgets::title_with_spinner(
        app,
        &format!("Installed ({})", rows.len()),
        loading,
    );
    let block = frame_block(&title, app);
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
    let selected = app
        .packages
        .installed_selected
        .min(rows.len().saturating_sub(1));
    let view_rows = body.height as usize;
    let build_visual = |w: usize| -> Vec<(Option<usize>, Line)> {
        let mut visual: Vec<(Option<usize>, Line)> = Vec::new();
        if rows.is_empty() {
            let line = if !app.packages.installed_loaded && app.packages.installed_rx.is_some() {
                crate::tui::widgets::loading_line(app, "Querying installed packages")
            } else if !app.packages.filter.value().trim().is_empty() {
                Line::from(Span::styled("No matching packages.", theme::muted()))
            } else {
                Line::from(Span::styled(
                    "No installed packages loaded.",
                    theme::muted(),
                ))
            };
            visual.push((None, line));
        } else {
            for (idx, pkg) in rows.iter().enumerate() {
                let label = if pkg.held {
                    format!("[HELD] {}", pkg.name)
                } else {
                    pkg.name.clone()
                };
                let spans = vec![
                    Span::styled(pkg.version.clone(), theme::accent()),
                    Span::styled("  ".to_string(), theme::base()),
                    Span::styled(pkg.arch.clone(), theme::muted()),
                    Span::styled("  ".to_string(), theme::base()),
                    Span::styled(pkg.summary.clone(), theme::base()),
                ];
                let mut lines = styled_value_lines(&label, spans, w, idx == selected);
                if pkg.held && idx != selected {
                    if let Some(span) = lines.first_mut().and_then(|line| line.spans.first_mut()) {
                        span.style = theme::warn();
                    }
                }
                visual.extend(lines.into_iter().map(|line| (Some(idx), line)));
            }
        }
        visual
    };
    let mut visual = build_visual(width);
    let mut content_rect = body;
    let mut track: Option<Rect> = None;
    if visual.len() > view_rows && body.width > 2 {
        let (cr, t) = crate::tui::widgets::split_scrollbar(body, visual.len(), view_rows);
        content_rect = cr;
        track = t;
        visual = build_visual(content_rect.width as usize);
    }
    let spans = build_spans(&visual);
    let max_scroll = visual.len().saturating_sub(view_rows);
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
    app.hitmap
        .add_scroll(content_rect, ScrollArea::PkgInstalled);
    register_rows(
        app,
        content_rect,
        &spans,
        offset,
        view_rows,
        HitAction::PkgInstalledRow,
    );
    let total = visual.len();
    let lines: Vec<Line> = visual
        .into_iter()
        .skip(offset)
        .take(view_rows)
        .map(|(_, line)| line)
        .collect();
    frame.render_widget(Paragraph::new(lines).style(theme::base()), content_rect);
    if let Some(track) = track {
        crate::tui::widgets::draw_scrollbar(frame, track, app.glyphs, offset, total, view_rows);
    }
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
    let rows = app.repo_rows();
    let loading = app.packages.repos_rx.is_some() || app.packages.action_rx.is_some();
    let title = crate::tui::widgets::title_with_spinner(
        app,
        &format!("Repositories ({})", rows.len()),
        loading,
    );
    let block = frame_block(&title, app);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let width = inner.width as usize;
    let filter_active = app.packages.filter_editing || !app.packages.filter.value().is_empty();
    let filter_h = u16::from(filter_active);
    let (msg_lines, msg_h) = message_lines(app, width);
    let selected_repo = rows.get(app.packages.repo_selected).cloned();
    let file_line = match &selected_repo {
        Some(repo) => {
            let protected = crate::packages::is_protected_repo(repo);
            vec![
                Span::styled("File: ", theme::muted()),
                Span::styled(repo.source.clone(), theme::base()),
                Span::styled(
                    if protected {
                        "  [protected]"
                    } else {
                        "  [third-party]"
                    }
                    .to_string(),
                    if protected {
                        theme::warn()
                    } else {
                        theme::accent()
                    },
                ),
            ]
        }
        None => vec![Span::styled("File: (none)", theme::muted())],
    };
    let url_line = format!(
        "URL: {}",
        selected_repo
            .as_ref()
            .map(|r| r.detail.clone())
            .unwrap_or_default()
    );
    let url_parts = wrap_text(&url_line, width.max(1));
    let detail_h = 1 + (url_parts.len() as u16).max(1);
    let chunks = Layout::vertical([
        Constraint::Length(filter_h),
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
        Constraint::Length(detail_h),
        Constraint::Length(1),
    ])
    .split(inner);
    if filter_h > 0 {
        let label = if app.packages.filter_editing {
            "Filter (editing): "
        } else {
            "Filter: "
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(label, theme::accent()),
                Span::styled(app.packages.filter.value().to_string(), theme::bold()),
            ]))
            .style(theme::base()),
            chunks[0],
        );
    }
    let list_area = chunks[1];
    let header_area = Rect::new(list_area.x, list_area.y, list_area.width, 1);
    let divider_area = Rect::new(
        list_area.x,
        list_area.y + 1,
        list_area.width,
        list_area.height.min(1),
    );
    let rows_area = Rect::new(
        list_area.x,
        list_area.y + 2,
        list_area.width,
        list_area.height.saturating_sub(2),
    );
    let view_rows = rows_area.height as usize;
    let selected = app.packages.repo_selected.min(rows.len().saturating_sub(1));
    let build = |list_width: usize| -> Vec<Line<'static>> {
        let state_w = 9usize;
        let type_w = 7usize;
        let repo_w = (((list_width as f32) * 0.3) as usize)
            .clamp(16, 36)
            .min(list_width.saturating_sub(state_w + type_w + 12));
        let url_w = list_width
            .saturating_sub(state_w + type_w + repo_w + 6)
            .max(8);
        rows.iter()
            .enumerate()
            .map(|(idx, repo)| {
                let state = if repo.enabled { "enabled" } else { "disabled" };
                let state_style = if repo.enabled {
                    theme::ok()
                } else {
                    theme::muted()
                };
                let type_style = if repo.enabled {
                    theme::accent()
                } else {
                    theme::muted()
                };
                let mut spans = vec![
                    Span::styled(
                        format!("{:<state_w$}", truncate_width(state, state_w)),
                        state_style,
                    ),
                    Span::styled("  ", theme::base()),
                    Span::styled(
                        format!("{:<type_w$}", truncate_width(&repo.kind, type_w)),
                        type_style,
                    ),
                    Span::styled("  ", theme::base()),
                    Span::styled(
                        format!("{:<repo_w$}", truncate_width(&repo.name, repo_w)),
                        theme::bold(),
                    ),
                    Span::styled("  ", theme::base()),
                    Span::styled(truncate_width(&repo.detail, url_w), theme::muted()),
                ];
                if idx == selected {
                    let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
                    spans = vec![Span::styled(
                        pad_to_width(&text, list_width),
                        theme::selected(),
                    )];
                }
                Line::from(spans)
            })
            .collect()
    };
    let mut lines = build(rows_area.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(rows_area, lines.len(), view_rows);
    if track.is_some() && content_rect.width > 0 {
        lines = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(rows_area, lines.len(), view_rows);
    }
    let state_w = 9usize;
    let type_w = 7usize;
    let repo_w = (((content_rect.width as f32) * 0.3) as usize)
        .clamp(16, 36)
        .min((content_rect.width as usize).saturating_sub(state_w + type_w + 12));
    let url_w = (content_rect.width as usize)
        .saturating_sub(state_w + type_w + repo_w + 6)
        .max(8);
    let columns: Vec<(&str, usize)> = vec![
        ("STATE", state_w),
        ("TYPE", type_w),
        ("REPO", repo_w),
        ("SOURCE / URL", url_w),
    ];
    let header_rect = Rect::new(header_area.x, header_area.y, content_rect.width, 1);
    crate::tui::widgets::render_sortable_header(
        frame,
        header_rect,
        app,
        &columns,
        app.packages.repo_sort_col,
        app.packages.repo_sort_dir,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(content_rect.width as usize),
            theme::border(),
        )))
        .style(theme::base()),
        Rect::new(divider_area.x, divider_area.y, content_rect.width, 1),
    );
    let max_scroll = lines.len().saturating_sub(view_rows);
    if !rows.is_empty() && app.packages.repo_last_selected != Some(selected) {
        let scroll = if selected >= view_rows {
            selected + 1 - view_rows
        } else {
            0
        };
        app.packages.repo_selected = selected;
        app.packages.repos_scroll = scroll.min(max_scroll);
        app.packages.repo_last_selected = Some(selected);
    }
    app.packages.repos_scroll = app.packages.repos_scroll.min(max_scroll);
    let offset = app.packages.repos_scroll;
    app.scroll_max.insert(ScrollArea::PkgRepos, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::PkgRepos);
    for rel in 0..view_rows {
        let idx = offset + rel;
        if idx >= rows.len() {
            break;
        }
        app.hitmap.add(
            Rect::new(
                content_rect.x,
                content_rect.y + rel as u16,
                content_rect.width,
                1,
            ),
            HitAction::PkgRepoRow(idx),
        );
    }
    let total = lines.len();
    let visible_lines: Vec<Line> = lines.into_iter().skip(offset).take(view_rows).collect();
    if rows.is_empty() && view_rows > 0 {
        let line = if !app.packages.repos_loaded && app.packages.repos_rx.is_some() {
            crate::tui::widgets::loading_line(app, "Reading repository configuration")
        } else {
            Line::from(Span::styled(
                "No package repositories configured.",
                theme::muted(),
            ))
        };
        frame.render_widget(
            Paragraph::new(line).style(theme::base()),
            Rect::new(content_rect.x, content_rect.y, content_rect.width, 1),
        );
    } else {
        frame.render_widget(
            Paragraph::new(visible_lines).style(theme::base()),
            content_rect,
        );
    }
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, offset, total, view_rows);
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[2]);
    }
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            "─".repeat(content_rect.width as usize),
            theme::border(),
        )))
        .style(theme::base()),
        Rect::new(content_rect.x, chunks[3].y, content_rect.width, 1),
    );
    let mut detail: Vec<Line> = vec![Line::from(file_line)];
    for part in url_parts {
        detail.push(Line::from(Span::styled(part, theme::muted())));
    }
    frame.render_widget(
        Paragraph::new(detail).style(theme::base()),
        Rect::new(content_rect.x, chunks[4].y, content_rect.width, detail_h),
    );
    render_action_bar(
        frame,
        chunks[5],
        app,
        &[
            ("[/] Filter", "/"),
            ("[t] Toggle", "t"),
            ("[v] View", "v"),
            ("[a] Add", "a"),
            ("[x] Remove", "x"),
            ("[o] Sort", "o"),
            ("[r] Refresh", "r"),
        ],
    );
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    match app.packages_sub {
        0 => render_updates(frame, area, app),
        1 => render_installed(frame, area, app),
        _ => render_repos(frame, area, app),
    }
}
