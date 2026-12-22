// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, draw_table, pad_to_width, padded_inner, render_action_bar, split_scrollbar,
    table_divider, truncate_width, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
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
            let style = theme::message_style(msg);
            wrap_text(msg, width)
                .into_iter()
                .take(3)
                .map(|part| Line::from(Span::styled(part, style)))
                .collect()
        })
        .unwrap_or_default();
    let h = lines.len() as u16;
    (lines, h)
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
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .split(inner);
    let selected = app
        .packages
        .update_selected
        .min(updates.len().saturating_sub(1));
    let columns: Vec<(&'static str, usize)> = vec![
        ("PACKAGE", 26),
        ("CURRENT", 16),
        ("CANDIDATE", 16),
        ("REPO", 16),
    ];
    let cells: Vec<Vec<(String, Style)>> = updates
        .iter()
        .map(|pkg| {
            vec![
                (
                    if pkg.security {
                        format!("[SECURITY] {}", pkg.name)
                    } else {
                        pkg.name.clone()
                    },
                    if pkg.security {
                        theme::err()
                    } else {
                        theme::bold()
                    },
                ),
                (pkg.current.clone(), theme::muted()),
                (pkg.candidate.clone(), theme::ok()),
                (pkg.repo.clone(), theme::accent()),
            ]
        })
        .collect();
    if updates.is_empty() {
        let line = if updating {
            crate::tui::widgets::loading_line(app, "Querying package updates")
        } else {
            Line::from(Span::styled(
                "No package updates available.",
                theme::muted(),
            ))
        };
        app.hitmap.add_scroll(chunks[0], ScrollArea::PkgUpdates);
        app.scroll_max.insert(ScrollArea::PkgUpdates, 0);
        frame.render_widget(Paragraph::new(line).style(theme::base()), chunks[0]);
    } else {
        let start = draw_table(
            frame,
            app,
            chunks[0],
            &columns,
            &cells,
            selected,
            app.packages.update_scroll,
            ScrollArea::PkgUpdates,
            Some(&|idx| HitAction::PkgUpdateRow(idx)),
        );
        app.packages.update_scroll = start;
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[1]);
    }
    frame.render_widget(
        Paragraph::new(table_divider(width)).style(theme::base()),
        chunks[2],
    );
    let detail = match updates.get(selected) {
        Some(pkg) => format!(
            "{}  {} -> {}  [{}]",
            pkg.name, pkg.current, pkg.candidate, pkg.repo
        ),
        None => "(no update selected)".to_string(),
    };
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(detail, theme::muted()))).style(theme::base()),
        chunks[3],
    );
    let mut actions: Vec<(&str, &str)> = vec![
        ("[u] Upd", "u"),
        ("[U] All", "U"),
        ("[a] Add", "a"),
        ("[s] Search", "s"),
        ("[v] Info", "v"),
        ("[r] Ref", "r"),
        ("[k] Curated", "k"),
        ("[A] Auto", "A"),
    ];
    if app.env.os_family == "rhel" {
        actions.push(("[E] EPEL", "E"));
    }
    render_action_bar(frame, chunks[4], app, &actions);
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
    let filter_h = u16::from(filter_active);
    let (msg_lines, msg_h) = message_lines(app, width);
    let chunks = Layout::vertical([
        Constraint::Length(filter_h),
        Constraint::Min(0),
        Constraint::Length(msg_h),
        Constraint::Length(1),
        Constraint::Length(2),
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
    let selected = app
        .packages
        .installed_selected
        .min(rows.len().saturating_sub(1));
    let columns: Vec<(&'static str, usize)> = vec![
        ("PACKAGE", 15),
        ("VERSION", 12),
        ("ARCH", 5),
        ("SUMMARY", 24),
    ];
    let cells: Vec<Vec<(String, Style)>> = rows
        .iter()
        .map(|pkg| {
            vec![
                (
                    if pkg.held {
                        format!("[HELD] {}", pkg.name)
                    } else {
                        pkg.name.clone()
                    },
                    if pkg.held {
                        theme::warn()
                    } else {
                        theme::bold()
                    },
                ),
                (pkg.version.clone(), theme::accent()),
                (pkg.arch.clone(), theme::muted()),
                (pkg.summary.clone(), theme::base()),
            ]
        })
        .collect();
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
        app.hitmap.add_scroll(chunks[1], ScrollArea::PkgInstalled);
        app.scroll_max.insert(ScrollArea::PkgInstalled, 0);
        frame.render_widget(Paragraph::new(line).style(theme::base()), chunks[1]);
    } else {
        let start = draw_table(
            frame,
            app,
            chunks[1],
            &columns,
            &cells,
            selected,
            app.packages.installed_scroll,
            ScrollArea::PkgInstalled,
            Some(&|idx| HitAction::PkgInstalledRow(idx)),
        );
        app.packages.installed_scroll = start;
    }
    if msg_h > 0 {
        frame.render_widget(Paragraph::new(msg_lines).style(theme::base()), chunks[2]);
    }
    frame.render_widget(
        Paragraph::new(table_divider(width)).style(theme::base()),
        chunks[3],
    );
    let current = rows.get(selected);
    let summary = current
        .map(|pkg| format!("Summary: {}", pkg.summary))
        .unwrap_or_else(|| "Summary: (none)".to_string());
    let held = current.map(|pkg| pkg.held).unwrap_or(false);
    let id = current
        .map(|pkg| format!("Package: {} {} ({})", pkg.name, pkg.version, pkg.arch))
        .unwrap_or_default();
    let second = if held {
        format!("Status: HELD  •  {}", id)
    } else {
        id
    };
    frame.render_widget(
        Paragraph::new(vec![
            Line::from(Span::styled(summary, theme::base())),
            Line::from(Span::styled(second, theme::muted())),
        ])
        .style(theme::base()),
        chunks[4],
    );
    let held_selected = current.map(|pkg| pkg.held).unwrap_or(false);
    let mut actions: Vec<(&str, &str)> = vec![
        ("[/] Filter", "/"),
        ("[a] Add", "a"),
        (
            if held_selected {
                "[h] Unhold"
            } else {
                "[h] Hold"
            },
            "h",
        ),
        ("[v] Info", "v"),
        ("[s] Search", "s"),
        ("[x] Del", "x"),
        ("[r] Ref", "r"),
        ("[k] Curated", "k"),
        ("[A] Auto", "A"),
    ];
    if app.env.os_family == "rhel" {
        actions.push(("[E] EPEL", "E"));
    }
    render_action_bar(frame, chunks[5], app, &actions);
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
    let selected = app.packages.repo_selected.min(rows.len().saturating_sub(1));
    let selected_repo = rows.get(selected).cloned();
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
    let list_chunks = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(0),
    ])
    .split(list_area);
    let header_area = list_chunks[0];
    let divider_area = list_chunks[1];
    let rows_area = list_chunks[2];
    let view_rows = rows_area.height as usize;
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
            ("[r] Ref", "r"),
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
