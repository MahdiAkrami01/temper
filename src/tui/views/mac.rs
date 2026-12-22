// SPDX-License-Identifier: AGPL-3.0-or-later

use crate::tui::app::App;
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::theme;
use crate::tui::widgets::{
    draw_scrollbar, draw_table, loading_line, padded_inner, pane_block, render_action_bar,
    split_scrollbar, styled_value_lines, table_divider, title_with_spinner, wrap_text,
};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

fn title_for(app: &App) -> &'static str {
    match app.mac_kind {
        crate::mac::MacKind::SeLinux => "SELinux",
        crate::mac::MacKind::AppArmor => "AppArmor",
        crate::mac::MacKind::None => "SELinux / MAC",
    }
}

fn status_specs(app: &App) -> Vec<(String, Vec<Span<'static>>)> {
    match app.mac_kind {
        crate::mac::MacKind::AppArmor => {
            let st = app
                .mac
                .snapshot
                .as_ref()
                .and_then(|s| s.apparmor.as_ref())
                .cloned()
                .unwrap_or_default();
            vec![
                (
                    "Status".into(),
                    vec![Span::styled(
                        if st.active { "active" } else { "not active" },
                        if st.active {
                            theme::ok()
                        } else {
                            theme::muted()
                        },
                    )],
                ),
                (
                    "Profiles".into(),
                    vec![
                        Span::styled(format!("{} loaded", st.profiles_loaded), theme::accent()),
                        Span::styled(" · ", theme::muted()),
                        Span::styled(format!("{} enforced", st.enforced), theme::ok()),
                        Span::styled(" · ", theme::muted()),
                        Span::styled(format!("{} complain", st.complain), theme::warn()),
                        Span::styled(" · ", theme::muted()),
                        Span::styled(format!("{} unconfined", st.unconfined), theme::muted()),
                    ],
                ),
                (
                    "apparmor-utils".into(),
                    if st.utils_installed {
                        vec![Span::styled("installed", theme::ok())]
                    } else {
                        vec![Span::styled(
                            "missing — press [I] Install apparmor-utils",
                            theme::warn(),
                        )]
                    },
                ),
            ]
        }
        crate::mac::MacKind::SeLinux => {
            let st = app
                .mac
                .snapshot
                .as_ref()
                .and_then(|s| s.selinux.as_ref())
                .cloned()
                .unwrap_or_default();
            let live_style = match st.live_mode.as_str() {
                "Enforcing" => theme::ok(),
                "Permissive" => theme::warn(),
                _ => theme::err(),
            };
            let boot_style = match st.boot_mode.as_str() {
                "enforcing" => theme::ok(),
                "permissive" => theme::warn(),
                _ => theme::err(),
            };
            let mut tool_spans = Vec::new();
            if st.semanage_installed {
                tool_spans.push(Span::styled("semanage installed", theme::ok()));
            } else {
                tool_spans.push(Span::styled(
                    "semanage missing — press [I] Install policy tools",
                    theme::warn(),
                ));
            }
            tool_spans.push(Span::styled(" · ", theme::muted()));
            if st.audit2why_installed {
                tool_spans.push(Span::styled("audit2why installed", theme::ok()));
            } else {
                tool_spans.push(Span::styled("audit2why missing", theme::muted()));
            }
            vec![
                (
                    "Live Mode".into(),
                    vec![Span::styled(st.live_mode.clone(), live_style)],
                ),
                (
                    "Boot Mode (/etc/selinux/config)".into(),
                    vec![Span::styled(st.boot_mode.clone(), boot_style)],
                ),
                (
                    "Policy Type".into(),
                    vec![Span::styled(st.policy_type.clone(), theme::accent())],
                ),
                (
                    "Autorelabel Pending".into(),
                    if st.autorelabel_pending {
                        vec![Span::styled(
                            "yes — relabel scheduled for next boot",
                            theme::warn(),
                        )]
                    } else {
                        vec![Span::styled("no", theme::muted())]
                    },
                ),
                ("Policy Tools".into(), tool_spans),
                (
                    "Restorecon Path".into(),
                    vec![Span::styled(
                        "Press [R] to restore a path's SELinux context",
                        theme::accent(),
                    )],
                ),
            ]
        }
        crate::mac::MacKind::None => vec![(
            "Status".into(),
            vec![Span::styled(
                "No SELinux or AppArmor LSM detected",
                theme::muted(),
            )],
        )],
    }
}

fn render_status(frame: &mut Frame, app: &mut App, body: Rect) {
    let specs = status_specs(app);
    let selected = app.mac.status_selected.min(specs.len().saturating_sub(1));
    let build = |width: usize| -> (Vec<Line<'static>>, Vec<(usize, usize, usize)>) {
        let mut lines: Vec<Line<'static>> = Vec::new();
        let mut spans: Vec<(usize, usize, usize)> = Vec::new();
        for (idx, (label, value_spans)) in specs.iter().enumerate() {
            let start = lines.len();
            let rendered = styled_value_lines(label, value_spans.clone(), width, idx == selected);
            let count = rendered.len();
            lines.extend(rendered);
            spans.push((idx, start, count));
        }
        (lines, spans)
    };
    let visible = body.height as usize;
    let row_width = body.width.max(1) as usize;
    let (mut lines, mut row_spans) = build(row_width);
    let (mut content_rect, mut track) = split_scrollbar(body, lines.len(), visible);
    if track.is_some() && content_rect.width > 0 {
        (lines, row_spans) = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, lines.len(), visible);
    }
    let visible = content_rect.height as usize;
    let total = lines.len();
    let max_scroll = total.saturating_sub(visible);
    let mut scroll = app.mac.status_scroll.min(max_scroll);
    if let Some((_, start, count)) = row_spans.get(selected).copied() {
        if start < scroll {
            scroll = start;
        } else if start + count > scroll + visible {
            scroll = (start + count).saturating_sub(visible);
        }
    }
    scroll = scroll.min(max_scroll);
    app.mac.status_scroll = scroll;
    app.scroll_max.insert(ScrollArea::MacStatus, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::MacStatus);
    for (idx, start, count) in &row_spans {
        if *start + *count <= scroll || *start >= scroll + visible {
            continue;
        }
        let rel = start.saturating_sub(scroll);
        let height = (*count)
            .min(visible.saturating_sub(rel))
            .min(content_rect.height as usize);
        app.hitmap.add(
            Rect::new(
                content_rect.x,
                content_rect.y + rel as u16,
                content_rect.width,
                height as u16,
            ),
            HitAction::MacStatusRow(*idx),
        );
    }
    let shown: Vec<Line> = lines.into_iter().skip(scroll).take(visible).collect();
    frame.render_widget(Paragraph::new(shown).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, scroll, total, visible);
    }
}

fn filter_bar(app: &App) -> Vec<Line<'static>> {
    if !(app.mac.filter_editing || !app.mac.filter.value().is_empty()) {
        return Vec::new();
    }
    let label = if app.mac.filter_editing {
        "Filter (editing): "
    } else {
        "Filter: "
    };
    vec![Line::from(vec![
        Span::styled(label, theme::accent()),
        Span::styled(app.mac.filter.value().to_string(), theme::bold()),
    ])]
}

fn detail_lines(text: &str, width: usize, extra: Option<&str>) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for part in wrap_text(text, width.max(1)) {
        out.push(Line::from(Span::styled(part, theme::base())));
    }
    if let Some(extra) = extra {
        for part in wrap_text(&format!("audit2why: {}", extra), width.max(1)) {
            out.push(Line::from(Span::styled(part, theme::muted())));
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn render_table_view(
    frame: &mut Frame,
    app: &mut App,
    body: Rect,
    columns: &[(&'static str, usize)],
    rows: Vec<Vec<(String, Style)>>,
    selected: usize,
    hit: &dyn Fn(usize) -> HitAction,
    detail: &str,
    extra: Option<&str>,
    detail_height: u16,
    show_filter: bool,
    empty_message: &str,
) {
    let filter_lines = if show_filter {
        filter_bar(app)
    } else {
        Vec::new()
    };
    let filter_h = filter_lines.len() as u16;
    let parts = Layout::vertical([
        Constraint::Length(filter_h),
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(detail_height),
    ])
    .split(body);
    if filter_h > 0 {
        frame.render_widget(Paragraph::new(filter_lines).style(theme::base()), parts[0]);
    }
    let table_area = parts[1];
    let selected = if rows.is_empty() {
        0
    } else {
        selected.min(rows.len() - 1)
    };
    let start = app.mac.list_scroll;
    let new_start = draw_table(
        frame,
        app,
        table_area,
        columns,
        &rows,
        selected,
        start,
        ScrollArea::MacList,
        Some(hit),
    );
    app.mac.list_scroll = new_start;
    if rows.is_empty() && table_area.width > 0 && table_area.height > 0 {
        let message_rect = if table_area.height > 2 {
            Rect::new(
                table_area.x,
                table_area.y + 2,
                table_area.width,
                table_area.height - 2,
            )
        } else {
            table_area
        };
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(empty_message, theme::muted())))
                .style(theme::base()),
            message_rect,
        );
    }
    frame.render_widget(
        Paragraph::new(table_divider(parts[2].width as usize)).style(theme::base()),
        parts[2],
    );
    let lines = detail_lines(detail, parts[3].width as usize, extra);
    frame.render_widget(
        Paragraph::new(lines)
            .style(theme::base())
            .wrap(ratatui::widgets::Wrap { trim: false }),
        parts[3],
    );
}

fn render_booleans(frame: &mut Frame, app: &mut App, body: Rect) {
    let booleans = app.mac_filtered_booleans();
    let selected = app
        .mac
        .booleans_selected
        .min(booleans.len().saturating_sub(1));
    let rows: Vec<Vec<(String, Style)>> = booleans
        .iter()
        .map(|b| {
            let on_style = theme::ok();
            let off_style = theme::muted();
            let live = if b.live { "on" } else { "off" };
            let persistent = if b.persistent { "on" } else { "off" };
            vec![
                (b.name.clone(), theme::accent()),
                (live.to_string(), if b.live { on_style } else { off_style }),
                (
                    persistent.to_string(),
                    if b.persistent { on_style } else { off_style },
                ),
                (
                    if b.description.is_empty() {
                        "—".into()
                    } else {
                        b.description.clone()
                    },
                    theme::base(),
                ),
            ]
        })
        .collect();
    let detail = booleans
        .get(selected)
        .map(|b| {
            format!(
                "{} — {} (live {}, persistent {})",
                b.name,
                if b.description.is_empty() {
                    "no description"
                } else {
                    &b.description
                },
                if b.live { "on" } else { "off" },
                if b.persistent { "on" } else { "off" }
            )
        })
        .unwrap_or_else(|| "No SELinux booleans found".to_string());
    let hit = |idx: usize| HitAction::MacBooleanRow(idx);
    let empty = if app.mac.filter.value().trim().is_empty() {
        "No SELinux booleans found."
    } else {
        "No SELinux booleans match the filter."
    };
    render_table_view(
        frame,
        app,
        body,
        &[
            ("BOOLEAN", 34),
            ("LIVE", 6),
            ("PERSISTENT", 10),
            ("DESCRIPTION", 20),
        ],
        rows,
        selected,
        &hit,
        &detail,
        None,
        2,
        true,
        empty,
    );
}

fn render_profiles(frame: &mut Frame, app: &mut App, body: Rect) {
    let profiles = app.mac_filtered_profiles();
    let selected = app
        .mac
        .profiles_selected
        .min(profiles.len().saturating_sub(1));
    let rows: Vec<Vec<(String, Style)>> = profiles
        .iter()
        .map(|p| {
            let style = if p.mode.starts_with("enforce") {
                theme::ok()
            } else if p.mode.starts_with("complain") {
                theme::warn()
            } else {
                theme::muted()
            };
            vec![(p.name.clone(), theme::accent()), (p.mode.clone(), style)]
        })
        .collect();
    let detail = profiles
        .get(selected)
        .map(|p| format!("{} — mode {}", p.name, p.mode))
        .unwrap_or_else(|| "No AppArmor profiles loaded".to_string());
    let hit = |idx: usize| HitAction::MacProfileRow(idx);
    let empty = if app.mac.filter.value().trim().is_empty() {
        "No AppArmor profiles loaded."
    } else {
        "No AppArmor profiles match the filter."
    };
    render_table_view(
        frame,
        app,
        body,
        &[("PROFILE", 52), ("MODE", 12)],
        rows,
        selected,
        &hit,
        &detail,
        None,
        2,
        true,
        empty,
    );
}

fn render_ports(frame: &mut Frame, app: &mut App, body: Rect) {
    let ports = app.mac_filtered_ports();
    let selected = app.mac.ports_selected.min(ports.len().saturating_sub(1));
    let rows: Vec<Vec<(String, Style)>> = ports
        .iter()
        .map(|p| {
            vec![
                (p.port_type.clone(), theme::accent()),
                (p.proto.clone(), theme::ipv4()),
                (p.ports.clone(), theme::base()),
            ]
        })
        .collect();
    let detail = ports
        .get(selected)
        .map(|p| format!("{} {} — ports {}", p.port_type, p.proto, p.ports))
        .unwrap_or_else(|| "No SELinux port labels found".to_string());
    let hit = |idx: usize| HitAction::MacPortRow(idx);
    let empty = if app.mac.filter.value().trim().is_empty() {
        "No SELinux port labels found."
    } else {
        "No SELinux port labels match the filter."
    };
    render_table_view(
        frame,
        app,
        body,
        &[("TYPE", 30), ("PROTO", 8), ("PORTS", 30)],
        rows,
        selected,
        &hit,
        &detail,
        None,
        2,
        true,
        empty,
    );
}

fn compact_context(context: &str) -> String {
    if context.is_empty() {
        return "?".into();
    }
    let parts: Vec<&str> = context.split(':').collect();
    if parts.len() >= 3 {
        parts[2].to_string()
    } else {
        context.to_string()
    }
}

fn render_denials(frame: &mut Frame, app: &mut App, body: Rect) {
    let denials = app
        .mac
        .snapshot
        .as_ref()
        .map(|s| s.denials.clone())
        .unwrap_or_default();
    let selected = app
        .mac
        .denials_selected
        .min(denials.len().saturating_sub(1));
    let rows: Vec<Vec<(String, Style)>> = denials
        .iter()
        .map(|d| {
            let time = if d.timestamp.is_empty() {
                "recent".to_string()
            } else {
                d.timestamp.clone()
            };
            let detail = format!(
                "{} → {} [{}]",
                compact_context(&d.source),
                compact_context(&d.target),
                d.perms
            );
            vec![
                (time, theme::muted()),
                (d.comm.clone(), theme::accent()),
                (d.tclass.clone(), theme::warn()),
                (detail, theme::base()),
            ]
        })
        .collect();
    let detail = denials
        .get(selected)
        .map(|d| d.raw.clone())
        .unwrap_or_else(|| "No recent MAC denials".to_string());
    let extra = app.mac.explanation.clone();
    let detail_height = if extra.is_some() { 6 } else { 4 };
    let hit = |idx: usize| HitAction::MacDenialRow(idx);
    render_table_view(
        frame,
        app,
        body,
        &[("TIME", 16), ("PROCESS", 16), ("CLASS", 14), ("DETAIL", 20)],
        rows,
        selected,
        &hit,
        &detail,
        extra.as_deref(),
        detail_height,
        false,
        "No recent MAC denials.",
    );
}

fn action_entries(app: &App) -> Vec<(&'static str, &'static str)> {
    match app.mac_sub {
        0 => match app.mac_kind {
            crate::mac::MacKind::AppArmor => {
                let installed = app
                    .mac
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.apparmor.as_ref())
                    .map(|a| a.utils_installed)
                    .unwrap_or(false);
                let mut entries = vec![("[Enter] Edit/Toggle", "Enter")];
                if !installed {
                    entries.push(("[I] Install apparmor-utils", "I"));
                }
                entries.push(("[r] Refresh", "r"));
                entries
            }
            _ => {
                let semanage = app
                    .mac
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.selinux.as_ref())
                    .map(|s| s.semanage_installed)
                    .unwrap_or(false);
                let mut entries = vec![("[Enter] Edit/Toggle", "Enter")];
                if !semanage {
                    entries.push(("[I] Install policy tools", "I"));
                }
                entries.push(("[R] Restorecon path", "R"));
                entries.push(("[r] Refresh", "r"));
                entries
            }
        },
        1 => {
            if app.mac_kind == crate::mac::MacKind::AppArmor {
                vec![
                    ("[Enter] Change mode", "Enter"),
                    ("[/] Filter", "/"),
                    ("[r] Refresh", "r"),
                ]
            } else {
                vec![
                    ("[Space] Toggle", "Space"),
                    ("[/] Filter", "/"),
                    ("[r] Refresh", "r"),
                ]
            }
        }
        2 if app.mac_kind == crate::mac::MacKind::AppArmor => vec![("[r] Refresh", "r")],
        2 => vec![
            ("[a] Add port", "a"),
            ("[x] Delete port", "x"),
            ("[/] Filter", "/"),
            ("[r] Refresh", "r"),
        ],
        _ => {
            let audit2why = app.mac_kind == crate::mac::MacKind::SeLinux
                && app
                    .mac
                    .snapshot
                    .as_ref()
                    .and_then(|s| s.selinux.as_ref())
                    .map(|s| s.audit2why_installed)
                    .unwrap_or(false);
            let mut entries = Vec::new();
            if audit2why {
                entries.push(("[w] Explain (audit2why)", "w"));
            }
            entries.push(("[r] Refresh", "r"));
            entries
        }
    }
}

pub fn render(frame: &mut Frame, area: Rect, app: &mut App) {
    let loading =
        app.mac.rx.is_some() || app.mac.action_rx.is_some() || app.mac.explain_rx.is_some();
    let title = title_with_spinner(app, title_for(app), loading);
    let block = pane_block(&title, app.content_focused());
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let bar = chunks[1];
    if app.mac.snapshot.is_none() {
        if loading {
            frame.render_widget(
                Paragraph::new(loading_line(app, "Collecting SELinux / AppArmor status"))
                    .style(theme::base()),
                body,
            );
        } else {
            frame.render_widget(
                Paragraph::new(Line::from(Span::styled(
                    "No MAC snapshot available — press [r] to refresh",
                    theme::muted(),
                )))
                .style(theme::base()),
                body,
            );
        }
        let entries = [("[r] Refresh", "r")];
        render_action_bar(frame, bar, app, &entries);
        return;
    }
    match app.mac_sub {
        0 => render_status(frame, app, body),
        1 => {
            if app.mac_kind == crate::mac::MacKind::AppArmor {
                render_profiles(frame, app, body);
            } else {
                render_booleans(frame, app, body);
            }
        }
        2 => {
            if app.mac_kind == crate::mac::MacKind::AppArmor {
                render_denials(frame, app, body);
            } else {
                render_ports(frame, app, body);
            }
        }
        _ => render_denials(frame, app, body),
    }
    let entries = action_entries(app);
    render_action_bar(frame, bar, app, &entries);
}
