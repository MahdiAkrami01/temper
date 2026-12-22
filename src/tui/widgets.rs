// SPDX-License-Identifier: AGPL-3.0-or-later

pub mod input;

use crate::sys::{hostname, metrics};
use crate::tui::app::{
    App, Overlay, PackageRow, PickerAction, PickerModal, Section, SshGuardStatus, StatusKind,
};
use crate::tui::hitmap::{HitAction, ScrollArea};
use crate::tui::meta::{self, SettingKind};
use crate::tui::theme;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph, Wrap};
use ratatui::Frame;
use std::time::{SystemTime, UNIX_EPOCH};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Shared framed meter: `[████······]` with visible muted empty track
/// glyphs (never spaces). Non-zero percentages always show at least one
/// filled cell.
pub fn meter_spans(pct: f32, width: usize, utf8: bool, fill_style: Style) -> Vec<Span<'static>> {
    let width = width.max(1);
    let pct = if pct.is_finite() {
        pct.clamp(0.0, 100.0)
    } else {
        0.0
    };
    let mut filled = ((pct / 100.0) * width as f32).round() as usize;
    filled = filled.min(width);
    if pct > 0.0 && filled == 0 {
        filled = 1;
    }
    let fill_ch = if utf8 { '█' } else { '#' };
    let empty_ch = if utf8 { '·' } else { '.' };
    let mut spans: Vec<Span<'static>> = Vec::with_capacity(5);
    spans.push(Span::styled("[", theme::muted()));
    if filled > 0 {
        spans.push(Span::styled(fill_ch.to_string().repeat(filled), fill_style));
    }
    if width > filled {
        spans.push(Span::styled(
            empty_ch.to_string().repeat(width - filled),
            theme::dim(),
        ));
    }
    spans.push(Span::styled("]", theme::muted()));
    spans
}

/// Wrap text to a terminal display width. Breaks on word boundaries when
/// possible and falls back to character boundaries for long tokens (URLs,
/// paths, hashes) so no content is ever dropped.
pub fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut out = Vec::new();
    for raw in text.lines() {
        if raw.is_empty() {
            out.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut current_w = 0usize;
        let mut last_space: Option<usize> = None;
        for ch in raw.chars() {
            let ch_w = UnicodeWidthChar::width(ch).unwrap_or(0);
            if current_w + ch_w > width && !current.is_empty() {
                if let Some(pos) = last_space {
                    let rest = current.split_off(pos);
                    if !current.is_empty() {
                        out.push(current);
                    }
                    current = rest;
                    current_w = UnicodeWidthStr::width(current.as_str());
                    last_space = current.rfind(' ');
                }
                // A wide glyph after a space can still overflow the remainder.
                if current_w + ch_w > width && !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                    current_w = 0;
                    last_space = None;
                }
            }
            current.push(ch);
            current_w += ch_w;
            if ch.is_whitespace() {
                last_space = Some(current.len());
            }
        }
        if !current.is_empty() {
            out.push(current);
        }
    }
    if out.is_empty() {
        out.push(String::new());
    }
    out
}

/// Terminal cell width of a string using the same Unicode tables ratatui uses
/// for rendering, so hitboxes and padding line up with what is on screen.
pub fn display_width(text: &str) -> usize {
    UnicodeWidthStr::width(text)
}

/// Inset a block's inner rect by uniform horizontal padding (1 cell left & right).
/// Pad a line with spaces up to `width` display columns (never truncates).
pub fn pad_to_width(text: &str, width: usize) -> String {
    let used = display_width(text);
    if used >= width {
        text.to_string()
    } else {
        format!("{}{}", text, " ".repeat(width - used))
    }
}

/// One aligned table row: each cell is clipped to its column width, padded,
/// columns joined by two spaces, and the whole row padded to `total` when
/// selected so the highlight is never a stubby pill.
pub fn table_row(
    cells: Vec<(String, Style)>,
    widths: &[usize],
    total: usize,
    selected: bool,
) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (idx, (cell, style)) in cells.into_iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled("  ", theme::base()));
        }
        let w = widths.get(idx).copied().unwrap_or(0);
        let text = format!("{:<width$}", truncate_width(&cell, w), width = w);
        spans.push(Span::styled(text, style));
    }
    if selected {
        let text: String = spans.iter().map(|s| s.content.as_ref()).collect();
        return Line::from(Span::styled(pad_to_width(&text, total), theme::selected()));
    }
    Line::from(spans)
}

/// Static column header matching [`table_row`] widths.
pub fn table_header(columns: &[(&str, usize)]) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    for (idx, (label, w)) in columns.iter().enumerate() {
        if idx > 0 {
            spans.push(Span::styled("  ", theme::dim()));
        }
        spans.push(Span::styled(
            format!("{:<width$}", truncate_width(label, *w), width = w),
            theme::bold(),
        ));
    }
    Line::from(spans)
}

/// `─` divider spanning exactly `width` cells in the border color.
pub fn table_divider(width: usize) -> Line<'static> {
    Line::from(Span::styled("─".repeat(width), theme::border()))
}

/// Resolve column widths for a table: every column keeps its declared width
/// except the last, which takes the remaining space (so it never clips under
/// the scrollbar).
pub fn table_widths(columns: &[(&str, usize)], width: usize) -> Vec<usize> {
    let mut widths: Vec<usize> = columns.iter().map(|(_, w)| *w).collect();
    let n = widths.len();
    if n > 0 {
        let used: usize = widths[..n - 1].iter().sum::<usize>() + (n - 1) * 2;
        widths[n - 1] = width.saturating_sub(used).max(8);
    }
    widths
}

/// Render a complete aligned table: header, `─` divider, 1-line semantic rows
/// and a reserved scrollbar track. Follows `selected` and returns the scroll
/// offset so the caller can store it back. Detail strips and the action bar are
/// the caller's job.
#[allow(clippy::too_many_arguments)]
pub fn draw_table(
    frame: &mut Frame,
    app: &mut App,
    body: Rect,
    columns: &[(&'static str, usize)],
    rows: &[Vec<(String, Style)>],
    selected: usize,
    scroll: usize,
    scroll_area: ScrollArea,
    hit: Option<&dyn Fn(usize) -> HitAction>,
) -> usize {
    if body.width == 0 || body.height == 0 {
        return 0;
    }
    let chunks = Layout::vertical([
        Constraint::Length(1.min(body.height)),
        Constraint::Length(1.min(body.height)),
        Constraint::Min(0),
    ])
    .split(body);
    let widths = table_widths(columns, body.width as usize);
    let header_cols: Vec<(&str, usize)> = columns
        .iter()
        .zip(widths.iter())
        .map(|((label, _), w)| (*label, *w))
        .collect();
    frame.render_widget(
        Paragraph::new(table_header(&header_cols)).style(theme::base()),
        chunks[0],
    );
    frame.render_widget(
        Paragraph::new(table_divider(body.width as usize)).style(theme::base()),
        chunks[1],
    );
    let rows_area = chunks[2];
    let view_rows = rows_area.height as usize;
    let build = |width: usize| -> Vec<Line<'static>> {
        let widths = table_widths(columns, width);
        rows.iter()
            .enumerate()
            .map(|(idx, cells)| table_row(cells.clone(), &widths, width, idx == selected))
            .collect()
    };
    let mut lines = build(rows_area.width as usize);
    let (mut content_rect, mut track) = split_scrollbar(rows_area, lines.len(), view_rows);
    if track.is_some() && content_rect.width > 0 {
        lines = build(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(rows_area, lines.len(), view_rows);
    }
    let max_scroll = lines.len().saturating_sub(view_rows);
    let mut start = scroll.min(max_scroll);
    if !rows.is_empty() && view_rows > 0 {
        if selected < start {
            start = selected;
        } else if selected >= start + view_rows {
            start = selected + 1 - view_rows;
        }
        start = start.min(max_scroll);
    }
    app.scroll_max.insert(scroll_area, max_scroll);
    app.hitmap.add_scroll(content_rect, scroll_area);
    if let Some(make) = hit {
        for rel in 0..view_rows {
            let idx = start + rel;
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
                make(idx),
            );
        }
    }
    let total = lines.len();
    let visible: Vec<Line> = lines.into_iter().skip(start).take(view_rows).collect();
    frame.render_widget(Paragraph::new(visible).style(theme::base()), content_rect);
    if let Some(track) = track {
        draw_scrollbar(frame, track, app.glyphs, start, total, view_rows);
    }
    start
}

pub fn padded_inner(block: &Block<'_>, area: Rect) -> Rect {
    let inner = block.inner(area);
    let h = if inner.width >= 4 { 1 } else { 0 };
    Rect::new(
        inner.x + h,
        inner.y,
        inner.width.saturating_sub(h * 2),
        inner.height,
    )
}

pub fn group_icon_style(group: &str) -> Style {
    match group {
        "MONITOR" => theme::accent(),
        "SYSTEM" => theme::accent(),
        "NETWORK" => theme::ipv6(),
        "SECURITY" => theme::warn(),
        "TEMPER" => theme::ipv4(),
        _ => theme::accent(),
    }
}

pub fn truncate_width(text: &str, max: usize) -> String {
    if display_width(text) <= max {
        return text.to_string();
    }
    if max <= 1 {
        return "…".chars().take(max).collect();
    }
    let mut out = String::new();
    let mut used = 0usize;
    for ch in text.chars() {
        let w = UnicodeWidthStr::width(ch.encode_utf8(&mut [0u8; 4]) as &str);
        if used + w + 1 > max {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

/// One scannable `Label ──────── Value` row. Descriptions never belong here:
/// they live in the edit / picker / inspector popup instead.
pub fn value_line(label: &str, value: &str, width: usize) -> Line<'static> {
    let width = width.max(1);
    if width < 4 {
        return Line::from(Span::styled(
            truncate_width(&format!("{} {}", label, value), width),
            theme::base(),
        ));
    }
    let label = truncate_width(label, width.saturating_sub(3));
    let label_w = display_width(&label);
    let room = width.saturating_sub(label_w + 3);
    let value = truncate_width(value, room);
    let value_w = display_width(&value);
    let fill = width.saturating_sub(label_w + value_w + 2).max(1);
    Line::from(vec![
        Span::styled(label, theme::muted()),
        Span::styled(" ", theme::border()),
        Span::styled("─".repeat(fill), theme::border()),
        Span::styled(format!(" {}", value), theme::base()),
    ])
}

fn highlight_line(line: Line<'static>) -> Line<'static> {
    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    Line::from(Span::styled(text, theme::selected()))
}

fn highlight_line_width(line: Line<'static>, width: usize) -> Line<'static> {
    let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
    Line::from(Span::styled(pad_to_width(&text, width), theme::selected()))
}

fn value_lines_inner(label: &str, value: &str, width: usize, selected: bool) -> Vec<Line<'static>> {
    let width = width.max(1);
    let label_w = display_width(label);
    if label_w + 3 + display_width(value) <= width {
        let line = value_line(label, value, width);
        return vec![if selected {
            highlight_line_width(line, width)
        } else {
            line
        }];
    }
    // Very narrow (or a label that eats the row): show the label, then the
    // value wrapped with a two-space hanging indent.
    if width < 8 || label_w + 8 > width {
        let mut lines: Vec<Line<'static>> = Vec::new();
        for part in wrap_text(label, width) {
            lines.push(Line::from(Span::styled(part, theme::muted())));
        }
        for part in wrap_text(value, width.saturating_sub(2).max(1)) {
            lines.push(Line::from(Span::styled(
                format!("  {}", part),
                theme::base(),
            )));
        }
        return lines
            .into_iter()
            .map(|l| {
                if selected {
                    highlight_line_width(l, width)
                } else {
                    l
                }
            })
            .collect();
    }
    // Hanging layout: `Label ── first chunk`, continuation aligned to the
    // value column so nothing is lost or ambiguously indented.
    let value_col = label_w + 4;
    let avail = width.saturating_sub(value_col).max(1);
    let chunks = wrap_text(value, avail);
    let mut lines = Vec::new();
    for (idx, chunk) in chunks.into_iter().enumerate() {
        let line = if idx == 0 {
            Line::from(vec![
                Span::styled(label.to_string(), theme::muted()),
                Span::styled(" ── ", theme::border()),
                Span::styled(chunk, theme::base()),
            ])
        } else {
            Line::from(Span::styled(
                format!("{}{}", " ".repeat(value_col), chunk),
                theme::base(),
            ))
        };
        lines.push(if selected {
            highlight_line_width(line, width)
        } else {
            line
        });
    }
    lines
}

/// `Label ──── Value` that wraps onto continuation lines instead of
/// truncating the value with `…`.
pub fn value_lines(label: &str, value: &str, width: usize) -> Vec<Line<'static>> {
    value_lines_inner(label, value, width, false)
}

/// Selected/highlighted variant of [`value_lines`].
pub fn value_lines_selected(label: &str, value: &str, width: usize) -> Vec<Line<'static>> {
    value_lines_inner(label, value, width, true)
}

/// Wrap styled spans by display width, preserving each span's style. Never
/// truncates with `…`.
pub fn wrap_styled_spans(spans: Vec<Span<'static>>, width: usize) -> Vec<Vec<Span<'static>>> {
    use unicode_width::UnicodeWidthChar;
    let width = width.max(1);
    let mut flat: Vec<(char, Style)> = Vec::new();
    for span in spans {
        let style = span.style;
        for ch in span.content.chars() {
            flat.push((ch, style));
        }
    }
    let mut lines: Vec<Vec<(char, Style)>> = Vec::new();
    let mut cur: Vec<(char, Style)> = Vec::new();
    let mut cur_w = 0usize;
    let mut last_space: Option<usize> = None;
    for (ch, style) in flat {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
        if cur_w + cw > width && !cur.is_empty() {
            if let Some(pos) = last_space {
                let tail = cur.split_off(pos);
                lines.push(cur);
                cur = tail
                    .into_iter()
                    .filter(|(c, _)| !c.is_whitespace())
                    .collect();
            } else {
                lines.push(cur);
                cur = Vec::new();
            }
            cur_w = cur
                .iter()
                .map(|(c, _)| UnicodeWidthChar::width(*c).unwrap_or(0))
                .sum();
            last_space = None;
        }
        if ch == ' ' {
            last_space = Some(cur.len());
        }
        cur_w += cw;
        cur.push((ch, style));
    }
    if !cur.is_empty() || lines.is_empty() {
        lines.push(cur);
    }
    lines
        .into_iter()
        .map(|line| {
            let mut out: Vec<Span<'static>> = Vec::new();
            for (ch, style) in line {
                match out.last_mut() {
                    Some(span) if span.style == style => {
                        let mut text = span.content.to_string();
                        text.push(ch);
                        span.content = text.into();
                    }
                    _ => out.push(Span::styled(ch.to_string(), style)),
                }
            }
            out
        })
        .collect()
}

/// `Label ── value` row whose value keeps per-span colors while wrapping.
pub fn styled_value_lines(
    label: &str,
    value_spans: Vec<Span<'static>>,
    width: usize,
    selected: bool,
) -> Vec<Line<'static>> {
    styled_value_lines_labeled(label, theme::muted(), value_spans, width, selected)
}

/// [`styled_value_lines`] with a caller-chosen label style.
///
/// A value that fits on one line gets the same full-width
/// `Label ──────── Value` leader as [`value_line`]; a wrapped value keeps the
/// hanging indent. Selected rows are always padded to the full `width` so the
/// highlight is never a stubby half-width pill.
pub fn styled_value_lines_labeled(
    label: &str,
    label_style: Style,
    value_spans: Vec<Span<'static>>,
    width: usize,
    selected: bool,
) -> Vec<Line<'static>> {
    let width = width.max(1);
    let label = truncate_width(label, width.saturating_sub(4).max(1));
    let label_w = display_width(&label);
    let value_w: usize = value_spans
        .iter()
        .map(|span| display_width(&span.content))
        .sum();
    if width >= 4 && label_w + 3 + value_w <= width {
        let fill = width.saturating_sub(label_w + value_w + 2).max(1);
        let mut spans = vec![
            Span::styled(label, label_style),
            Span::styled(" ".to_string(), theme::border()),
            Span::styled("─".repeat(fill), theme::border()),
            Span::styled(" ".to_string(), theme::border()),
        ];
        spans.extend(value_spans);
        let line = Line::from(spans);
        return vec![if selected { highlight_line(line) } else { line }];
    }
    let prefix = format!("{} ── ", label);
    let prefix_w = display_width(&prefix);
    let avail = width.saturating_sub(prefix_w).max(1);
    let wrapped = wrap_styled_spans(value_spans, avail);
    let mut out = Vec::new();
    for (idx, spans) in wrapped.into_iter().enumerate() {
        let mut line_spans: Vec<Span<'static>> = Vec::new();
        if idx == 0 {
            line_spans.push(Span::styled(label.clone(), label_style));
            line_spans.push(Span::styled(" ── ".to_string(), theme::border()));
        } else {
            line_spans.push(Span::styled(" ".repeat(prefix_w), theme::border()));
        }
        line_spans.extend(spans);
        if selected {
            let text: String = line_spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect();
            line_spans = vec![Span::styled(pad_to_width(&text, width), theme::selected())];
        }
        out.push(Line::from(line_spans));
    }
    out
}

/// Shared chrome frame (header, sub-tabs, telemetry): always the resting border.
pub fn chrome_block() -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(theme::border())
        .style(theme::base())
}

/// Shared content pane frame: resting border when unfocused, accent border and
/// accent title when focused.
pub fn pane_block(title: &str, focused: bool) -> Block<'static> {
    let (border, title_style) = if focused {
        (theme::border_focus(), theme::accent())
    } else {
        (theme::border(), theme::bold())
    };
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(border)
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), title_style))
}

/// Shared card frame with an explicit title style (Dashboard cards etc.).
pub fn card_block(title: &str, title_style: Style, focused: bool) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(if focused {
            theme::border_focus()
        } else {
            theme::border()
        })
        .style(theme::base())
        .title(Span::styled(format!(" {} ", title), title_style))
}

/// Shared centered modal frame: Plain border on the panel surface, never bold.
pub fn modal_block(title: &str) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(theme::modal_border())
        .style(theme::panel())
        .title(Span::styled(
            format!(" {} ", title),
            theme::on_panel(theme::accent()),
        ))
}

pub fn render_header(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let block = chrome_block();
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let width = inner.width as usize;
    let g = app.glyphs;
    let left = format!("{} temper v{}", g.brand(), env!("CARGO_PKG_VERSION"));
    let section_title = if app.section == Section::Mac {
        match app.mac_kind {
            crate::mac::MacKind::SeLinux => "SELinux",
            crate::mac::MacKind::AppArmor => "AppArmor",
            crate::mac::MacKind::None => "SELinux/MAC",
        }
    } else {
        app.section.title()
    };
    let crumb = format!("{} › {}", app.section.group(), section_title);
    let preset = app.settings.preset_name.trim().to_string();
    let preset_pill = if preset.is_empty() {
        String::new()
    } else if g.utf8 {
        format!("🏷 {} ", preset)
    } else {
        format!("[{}] ", preset)
    };
    let preset_pill = truncate_width(&preset_pill, (width / 3).max(8));
    let about = "[i] About";
    let about_w = display_width(about);
    let target = &app.resolved_target_user;
    let target_text = if g.utf8 {
        format!("👤 {}", target.name)
    } else {
        format!("user: {}", target.name)
    };
    let target_style = if target.is_root {
        theme::warn()
    } else if target.exists {
        theme::ok()
    } else {
        theme::accent()
    };
    let target_w = display_width(&target_text);
    let update_text = app.tools.update.latest.as_ref().map(|ver| {
        let arrow = if g.utf8 { "↑" } else { "^" };
        format!("[{} v{}]", arrow, ver)
    });
    let update_w = update_text
        .as_ref()
        .map(|text| display_width(text))
        .unwrap_or(0);
    let dry = if app.dry_run { "[DRY-RUN]" } else { "" };
    let dry_w = if app.dry_run {
        display_width(dry) + 1
    } else {
        0
    };
    let left_w = display_width(&left) + dry_w + 2 + display_width(&crumb);
    let pill_w = display_width(&preset_pill);
    let mut right_w = about_w + target_w + 1;
    if pill_w > 0 {
        right_w += pill_w + 1;
    }
    if update_w > 0 {
        right_w += update_w + 1;
    }
    let gap = width.saturating_sub(left_w + right_w).max(1);
    let left_style = Style::default()
        .fg(theme::ACCENT)
        .bg(theme::BG)
        .add_modifier(Modifier::BOLD);
    let mut spans = vec![Span::styled(left, left_style)];
    if app.dry_run {
        spans.push(Span::styled(" ", theme::base()));
        spans.push(Span::styled(dry, theme::warn_pill()));
    }
    spans.push(Span::styled("  ", theme::dim()));
    spans.push(Span::styled(crumb, theme::bold()));
    spans.push(Span::styled(" ".repeat(gap), theme::base()));
    if !preset_pill.is_empty() {
        spans.push(Span::styled(
            preset_pill,
            Style::default()
                .fg(theme::BG)
                .bg(theme::ACCENT)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(" ", theme::base()));
    }
    let about_style = if app.section == Section::About {
        Style::default()
            .fg(theme::BG)
            .bg(theme::ACCENT)
            .add_modifier(Modifier::BOLD)
    } else {
        theme::accent()
    };
    let about_x = inner.x + inner.width.saturating_sub(about_w as u16);
    let target_x = about_x.saturating_sub(1 + target_w as u16);
    if let Some(text) = update_text {
        let update_x = target_x.saturating_sub(1 + update_w as u16);
        spans.push(Span::styled(text, theme::warn_pill()));
        spans.push(Span::styled(" ", theme::base()));
        app.hitmap.add(
            Rect::new(update_x, inner.y, update_w as u16, 1),
            HitAction::OpenUpdate,
        );
    }
    spans.push(Span::styled(target_text, target_style));
    spans.push(Span::styled(" ", theme::base()));
    app.hitmap.add(
        Rect::new(target_x, inner.y, target_w as u16, 1),
        HitAction::SelectTargetUser,
    );
    spans.push(Span::styled(about, about_style));
    app.hitmap.add(
        Rect::new(about_x, inner.y, about_w as u16, 1),
        HitAction::ToggleAbout,
    );
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme::base()),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
}

fn sidebar_child_prefix(g: crate::tui::glyphs::Glyphs, last: bool) -> String {
    let connector = if last {
        g.branch_last()
    } else {
        g.branch_mid()
    };
    format!("  {} ", connector)
}

pub fn render_sidebar(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let focused = app.nav_focus == crate::tui::app::NavFocus::Sidebar;
    let title = if app.sidebar_collapsed { "›" } else { "‹" };
    let block = pane_block(title, focused);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    app.hitmap.add(
        Rect::new(area.x, area.y, area.width.min(3), 1),
        HitAction::SidebarCollapse,
    );
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let g = app.glyphs;
    let height = inner.height as usize;
    app.sidebar_view_height = height;
    let width = inner.width as usize;
    let cursor_active = focused;

    let push_padded = |spans: &mut Vec<Span<'static>>, target: usize, fill: Style| {
        let used: usize = spans.iter().map(|s| display_width(&s.content)).sum();
        if used < target {
            spans.push(Span::styled(" ".repeat(target - used), fill));
        }
    };

    if app.sidebar_collapsed {
        let sections = crate::tui::app::sidebar_sections();
        let max_scroll = sections.len().saturating_sub(height);
        app.sidebar_max_scroll = max_scroll;
        app.sidebar_scroll = app.sidebar_scroll.min(max_scroll);
        app.hitmap.add_scroll(inner, ScrollArea::Sidebar);
        let start = app.sidebar_scroll;
        let mut lines = Vec::new();
        for (i, section) in sections.iter().enumerate().skip(start).take(height) {
            let cursor = cursor_active && i == app.sidebar_cursor;
            let active = *section == app.section;
            let (style, marker, marker_style, fill) = if cursor {
                (
                    theme::sidebar_cursor(),
                    theme::sidebar_cursor_glyph(g.utf8),
                    theme::sidebar_cursor_marker(),
                    theme::sidebar_cursor(),
                )
            } else if active {
                (
                    theme::sidebar_active(),
                    theme::sidebar_active_glyph(g.utf8),
                    theme::sidebar_active_marker(),
                    theme::sidebar_active(),
                )
            } else {
                (
                    theme::sidebar_item(),
                    " ",
                    theme::sidebar_item(),
                    theme::sidebar_item(),
                )
            };
            let label = format!(
                "{}{}",
                marker,
                truncate_width(section.short(), width.saturating_sub(1))
            );
            let marker_w = display_width(marker);
            let title_part = label
                .chars()
                .skip(marker.chars().count())
                .collect::<String>();
            let mut spans = vec![
                Span::styled(marker.to_string(), marker_style),
                Span::styled(title_part, style),
            ];
            push_padded(&mut spans, width, fill);
            let _ = marker_w;
            lines.push(Line::from(spans));
            app.hitmap.add(
                Rect::new(inner.x, inner.y + (i - start) as u16, inner.width, 1),
                HitAction::Section(*section),
            );
        }
        frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
        return;
    }
    let rows = app.sidebar_rows();
    let max_scroll = rows.len().saturating_sub(height);
    app.sidebar_max_scroll = max_scroll;
    app.sidebar_scroll = app.sidebar_scroll.min(max_scroll);
    app.hitmap.add_scroll(inner, ScrollArea::Sidebar);
    let start = app.sidebar_scroll;
    let has_scrollbar = rows.len() > height && inner.width > 2;
    let text_width = width.saturating_sub(if has_scrollbar { 1 } else { 0 });
    let mut lines: Vec<Line> = Vec::new();
    for (row_idx, (is_group, label, section)) in rows.iter().enumerate().skip(start).take(height) {
        let y = inner.y + (row_idx - start) as u16;
        let cursor = cursor_active && row_idx == app.sidebar_cursor;
        if *is_group {
            let collapsed = app.sidebar_groups_collapsed.contains(label);
            let arrow = if collapsed {
                g.tree_closed()
            } else {
                g.tree_open()
            };
            let icon = g.group_icon(label);
            let marker = if cursor {
                theme::sidebar_cursor_glyph(g.utf8)
            } else {
                " "
            };
            let marker_style = if cursor {
                theme::sidebar_cursor_marker()
            } else {
                theme::sidebar_group()
            };
            let style = if cursor {
                theme::sidebar_cursor()
            } else {
                theme::sidebar_group()
            };
            let icon_style = if cursor {
                style
            } else {
                Style::default()
                    .fg(group_icon_style(label).fg.unwrap_or(theme::MUTED))
                    .bg(theme::BG)
                    .add_modifier(Modifier::BOLD)
            };
            let prefix = format!("{} {} ", arrow, icon);
            let label_shown = truncate_width(
                label,
                text_width.saturating_sub(display_width(marker) + display_width(&prefix)),
            );
            let arrow_icon = format!("{} ", arrow);
            let mut spans = vec![
                Span::styled(marker.to_string(), marker_style),
                Span::styled(arrow_icon, style),
                Span::styled(format!("{} ", icon), icon_style),
                Span::styled(label_shown, style),
            ];
            push_padded(&mut spans, text_width, style);
            lines.push(Line::from(spans));
            app.hitmap.add(
                Rect::new(inner.x, y, inner.width, 1),
                HitAction::SidebarGroup(label),
            );
        } else if let Some(section) = section {
            let last_child = rows
                .get(row_idx + 1)
                .map(|(is_group, _, _)| *is_group)
                .unwrap_or(true);
            let active = *section == app.section;
            let (style, marker, marker_style, fill) = if cursor {
                (
                    theme::sidebar_cursor(),
                    theme::sidebar_cursor_glyph(g.utf8),
                    theme::sidebar_cursor_marker(),
                    theme::sidebar_cursor(),
                )
            } else if active {
                (
                    theme::sidebar_active(),
                    theme::sidebar_active_glyph(g.utf8),
                    theme::sidebar_active_marker(),
                    theme::sidebar_active(),
                )
            } else {
                (
                    theme::sidebar_item(),
                    " ",
                    theme::sidebar_item(),
                    theme::sidebar_item(),
                )
            };
            let connector_style = if cursor || active {
                style
            } else {
                Style::default().fg(theme::CONNECTOR).bg(theme::BG)
            };
            let prefix = sidebar_child_prefix(g, last_child);
            let icon = g.section_icon(*section);
            let icon_part = format!("{} ", icon);
            let section_title = if *section == Section::Mac {
                match app.mac_kind {
                    crate::mac::MacKind::SeLinux => "SELinux",
                    crate::mac::MacKind::AppArmor => "AppArmor",
                    crate::mac::MacKind::None => "SELinux/MAC",
                }
            } else {
                section.title()
            };
            let title = truncate_width(
                section_title,
                text_width.saturating_sub(
                    display_width(marker) + display_width(&prefix) + display_width(&icon_part),
                ),
            );
            let icon_style = if cursor || active {
                style
            } else {
                Style::default()
                    .fg(group_icon_style(section.group()).fg.unwrap_or(theme::MUTED))
                    .bg(theme::BG)
            };
            let mut spans = vec![
                Span::styled(marker.to_string(), marker_style),
                Span::styled(prefix, connector_style),
                Span::styled(icon_part, icon_style),
                Span::styled(title, style),
            ];
            push_padded(&mut spans, text_width, fill);
            lines.push(Line::from(spans));
            app.hitmap.add(
                Rect::new(inner.x, y, inner.width, 1),
                HitAction::Section(*section),
            );
        }
    }
    frame.render_widget(Paragraph::new(lines).style(theme::base()), inner);
    if rows.len() > height && inner.width > 1 {
        let bar = g.scrollbar(start, rows.len(), height);
        frame.render_widget(
            Paragraph::new(bar).style(theme::border()),
            Rect::new(inner.x + inner.width - 1, inner.y, 1, inner.height),
        );
    }
}

struct SubTab {
    label: String,
    active: bool,
    action: HitAction,
}

fn subtab_specs(app: &App) -> Vec<SubTab> {
    let (labels, active): (&[&str], usize) = match app.section {
        Section::Diagnostics => (&["Health", "Triage", "Hardware"], app.diagnostics_sub),
        Section::Storage => (&["Disks", "Mounts", "Swap", "Cleanup"], app.storage_sub),
        Section::Cron => (&["Cron", "Timers"], app.cron_sub),
        Section::Containers => (
            &["Stacks", "Containers", "Images", "Runtime"],
            app.containers_sub,
        ),
        Section::Packages => (&["Updates", "Installed", "Repos"], app.packages_sub),
        Section::Kernel => (&["Sysctl", "Modules", "Tuned & Limits"], app.kernel_sub),
        Section::Interfaces => (&["Interfaces", "Routes", "ARP"], app.interfaces_sub),
        Section::Ports => (&["Listening", "Connections"], app.ports_sub),
        Section::DnsHosts => (&["DNS", "Hosts"], app.dns_sub),
        Section::Ssh => (&["Config", "Logins"], app.ssh_sub),
        Section::State => (&["Config", "Manifest", "Activity"], app.state_sub),
        Section::Fail2ban => (&["Jails", "Config"], app.fail2ban_sub),
        Section::Mac => (
            if app.mac_kind == crate::mac::MacKind::AppArmor {
                &["Status", "Profiles", "Denials"][..]
            } else {
                &["Status", "Booleans", "Ports", "Denials"][..]
            },
            app.mac_sub,
        ),
        Section::Vpn => (&["Interfaces", "Peers", "Tunnels"], app.vpn_sub),
        _ => return Vec::new(),
    };
    labels
        .iter()
        .enumerate()
        .map(|(i, label)| SubTab {
            label: (*label).to_string(),
            active: active == i,
            action: HitAction::SubView(i),
        })
        .collect()
}

/// Sub-tab bar height: a single view needs no bar at all.
pub fn subtabs_height(app: &App) -> u16 {
    if subtab_specs(app).len() > 1 {
        3
    } else {
        0
    }
}

pub fn render_subtabs(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let specs = subtab_specs(app);
    if specs.len() <= 1 {
        return;
    }
    let block = chrome_block();
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let g = app.glyphs;
    let sep = if g.utf8 { " │ " } else { " | " };
    let sep_w = display_width(sep);
    let mut spans: Vec<Span> = Vec::new();
    let mut col = 0usize;
    let max_cols = inner.width as usize;
    for (idx, spec) in specs.iter().enumerate() {
        if idx > 0 {
            if col + sep_w + display_width(&spec.label) + 2 > max_cols {
                break;
            }
            spans.push(Span::styled(sep, theme::muted()));
            col += sep_w;
        }
        let label = format!(" {} ", spec.label);
        let w = display_width(&label);
        let style = if spec.active {
            theme::subtab_active()
        } else {
            theme::subtab_inactive()
        };
        if col + w > max_cols {
            let remaining = max_cols.saturating_sub(col);
            if remaining == 0 {
                break;
            }
            let shown = truncate_width(&label, remaining);
            let sw = display_width(&shown);
            app.hitmap.add(
                Rect::new(inner.x + col as u16, inner.y, sw as u16, 1),
                spec.action.clone(),
            );
            spans.push(Span::styled(shown, style));
            break;
        }
        spans.push(Span::styled(label, style));
        app.hitmap.add(
            Rect::new(inner.x + col as u16, inner.y, w as u16, 1),
            spec.action.clone(),
        );
        col += w;
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme::base()),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
}

fn status_style(kind: StatusKind) -> Style {
    match kind {
        StatusKind::Info => theme::accent(),
        StatusKind::Ok => theme::ok(),
        StatusKind::Warn => theme::warn(),
        StatusKind::Error => theme::err(),
    }
}

fn level_style(pct: f32) -> Style {
    match metrics::level(pct) {
        2 => theme::err(),
        1 => theme::warn(),
        _ => theme::ok(),
    }
}

/// Always-visible htop-style telemetry strip. CPU, RAM and Disk share the
/// same meter shape; OS • hostname (or a status toast) is right-aligned.
pub fn render_telemetry(frame: &mut Frame, area: Rect, app: &App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let g = app.glyphs;
    let snap = metrics::snapshot();
    let width = area.width as usize;
    let sep = if g.utf8 { " │ " } else { " | " };
    let sep_w = display_width(sep);

    // Right side: an active status message wins over the host label.
    let (right_text, right_style) = match &app.status {
        Some(msg) => (
            truncate_width(&msg.text, (width / 2).max(8)),
            status_style(msg.kind),
        ),
        None => (
            truncate_width(
                &format!("{} {} {}", app.env.os_short_label(), g.bullet(), hostname()),
                (width / 3).max(8),
            ),
            theme::muted(),
        ),
    };
    let right_w = display_width(&right_text);
    let budget = width.saturating_sub(right_w + 2);

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut used = 0usize;
    let push_seg =
        |seg: Vec<Span<'static>>, spans: &mut Vec<Span<'static>>, used: &mut usize| -> bool {
            let seg_w: usize = seg.iter().map(|s| display_width(&s.content)).sum();
            if !spans.is_empty() {
                if *used + sep_w + seg_w > budget {
                    return false;
                }
                spans.push(Span::styled(sep, theme::dim()));
                *used += sep_w;
            } else if seg_w > budget {
                return false;
            }
            spans.extend(seg);
            *used += seg_w;
            true
        };

    let cpu_style = level_style(snap.cpu_pct);
    let mut cpu = vec![Span::styled("CPU ", cpu_style)];
    cpu.extend(meter_spans(snap.cpu_pct, 6, g.utf8, cpu_style));
    cpu.push(Span::styled(format!(" {:.0}%", snap.cpu_pct), cpu_style));

    let ram_style = level_style(snap.ram_pct);
    let mut ram = vec![Span::styled("RAM ", ram_style)];
    ram.extend(meter_spans(snap.ram_pct, 6, g.utf8, ram_style));
    if snap.ram_total_mb > 0 {
        ram.push(Span::styled(
            format!(
                " {:.1}/{:.1}G {:.0}%",
                snap.ram_used_mb as f64 / 1024.0,
                snap.ram_total_mb as f64 / 1024.0,
                snap.ram_pct
            ),
            ram_style,
        ));
    } else {
        ram.push(Span::styled(format!(" {:.0}%", snap.ram_pct), ram_style));
    }

    let disk_style = level_style(snap.disk_pct);
    let mut disk = vec![Span::styled("Disk ", disk_style)];
    disk.extend(meter_spans(snap.disk_pct, 6, g.utf8, disk_style));
    if snap.disk_total_gb > 0.0 {
        disk.push(Span::styled(
            format!(
                " {:.0}/{:.0}G {:.0}%",
                snap.disk_used_gb, snap.disk_total_gb, snap.disk_pct
            ),
            disk_style,
        ));
    } else {
        disk.push(Span::styled(format!(" {:.0}%", snap.disk_pct), disk_style));
    }

    let load = format!("Load {:.2}", snap.load1);
    let net = format!(
        "↓{} ↑{}",
        metrics::format_rate(snap.rx_bps),
        metrics::format_rate(snap.tx_bps)
    );

    push_seg(cpu, &mut spans, &mut used);
    push_seg(ram, &mut spans, &mut used);
    push_seg(disk, &mut spans, &mut used);
    // Prefer throughput over load when only one of the two fits.
    let net_w = display_width(&net);
    if used + sep_w + display_width(&load) + sep_w + net_w <= budget {
        push_seg(
            vec![Span::styled(load, theme::muted())],
            &mut spans,
            &mut used,
        );
        push_seg(
            vec![Span::styled(net, theme::muted())],
            &mut spans,
            &mut used,
        );
    } else if !push_seg(
        vec![Span::styled(net, theme::muted())],
        &mut spans,
        &mut used,
    ) {
        push_seg(
            vec![Span::styled(load, theme::muted())],
            &mut spans,
            &mut used,
        );
    }

    // One background color for every span plus the filler: no two-tone tail.
    if right_w > 0 && used < width {
        let pad = width.saturating_sub(used + right_w);
        spans.push(Span::styled(" ".repeat(pad), theme::base()));
        spans.push(Span::styled(right_text, right_style));
    } else {
        spans.push(Span::styled(
            " ".repeat(width.saturating_sub(used)),
            theme::base(),
        ));
    }
    frame.render_widget(Paragraph::new(Line::from(spans)).style(theme::base()), area);
}

pub fn render_bottom(frame: &mut Frame, area: Rect, app: &mut App) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let block = chrome_block();
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    render_telemetry(frame, inner, app);
}

fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    let x = area.x + area.width.saturating_sub(width) / 2;
    let y = area.y + area.height.saturating_sub(height) / 2;
    Rect::new(x, y, width, height)
}

fn draw_modal_block(frame: &mut Frame, area: Rect, title: &str, app: &mut App) -> Rect {
    frame.render_widget(Clear, area);
    let block = modal_block(title);
    let inner = padded_inner(&block, area);
    frame.render_widget(block, area);
    // The modal body is not a backdrop: clicking it must do nothing, while a
    // click outside closes/cancels through the backdrop registered below.
    app.hitmap.add(area, HitAction::Noop);
    inner
}

fn modal_shell(frame: &mut Frame, area: Rect, app: &mut App) -> Rect {
    // Wipe whatever was behind the popup: only the modal card should remain.
    frame.render_widget(Clear, area);
    frame.render_widget(Block::default().style(theme::base()), area);
    app.hitmap
        .add(area, HitAction::FooterKey("Esc".to_string()));
    area
}

fn on_panel_line(line: Line<'static>) -> Line<'static> {
    let spans: Vec<Span<'static>> = line
        .spans
        .into_iter()
        .map(|span| {
            let keep = matches!(
                span.style.bg,
                Some(bg) if bg == theme::SELECT_BG || bg == theme::ACCENT
            );
            if keep {
                span
            } else {
                Span::styled(span.content, theme::on_panel(span.style))
            }
        })
        .collect();
    Line::from(spans).style(theme::on_panel(line.style))
}

fn on_panel_lines(lines: Vec<Line<'static>>) -> Vec<Line<'static>> {
    lines.into_iter().map(on_panel_line).collect()
}

/// Make labelled fragments of a modal's hint line clickable. `buttons` maps
/// the exact on-screen label to the key it should synthesize.
fn register_hint_buttons(
    app: &mut App,
    inner: Rect,
    line_idx: usize,
    hint: &str,
    buttons: &[(&str, &str)],
) {
    if line_idx >= inner.height as usize {
        return;
    }
    let y = inner.y + line_idx as u16;
    for (label, key) in buttons {
        let Some(pos) = hint.find(label) else {
            continue;
        };
        let x = inner.x + display_width(&hint[..pos]) as u16;
        let w = display_width(label) as u16;
        if w > 0 && x.saturating_add(w) <= inner.x.saturating_add(inner.width) {
            app.hitmap.add(
                Rect::new(x, y, w, 1),
                HitAction::FooterKey((*key).to_string()),
            );
        }
    }
}

/// Render a pinned, clickable one-line action bar. Each entry is
/// `(label, key)`; every label registers a `FooterKey` hitbox.
/// One-line sortable table header. `columns` are `(label, content_width)`;
/// the active column gets a `▲`/`▼` indicator, accent+bold styling and every
/// column registers `HitAction::SortColumn(idx)`.
pub fn render_sortable_header(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    columns: &[(&str, usize)],
    active_col: usize,
    dir: crate::tui::hitmap::SortDir,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let mut spans: Vec<Span> = Vec::new();
    let mut x = 0u16;
    for (idx, (label, content_w)) in columns.iter().enumerate() {
        if idx > 0 {
            if x + 2 > area.width {
                break;
            }
            spans.push(Span::styled("  ", theme::dim()));
            x = x.saturating_add(2);
        }
        let active = idx == active_col;
        let text = if active {
            format!("{} {}", label, dir.glyph())
        } else {
            (*label).to_string()
        };
        let width = (*content_w).max(display_width(&text)) as u16;
        if x >= area.width {
            break;
        }
        let shown_w = width.min(area.width.saturating_sub(x));
        let style = if active {
            theme::accent().add_modifier(Modifier::BOLD)
        } else {
            theme::bold()
        };
        app.hitmap.add(
            Rect::new(area.x + x, area.y, shown_w, 1),
            HitAction::SortColumn(idx),
        );
        spans.push(Span::styled(pad_to_width(&text, width as usize), style));
        x = x.saturating_add(width);
    }
    frame.render_widget(
        Paragraph::new(Line::from(spans)).style(theme::base()),
        Rect::new(area.x, area.y, area.width, 1),
    );
}

/// Reserve a scrollbar column when the content overflows: returns the content
/// rect (2 cols narrower) and the 1-col track rect on the rightmost column.
pub fn split_scrollbar(area: Rect, total: usize, visible: usize) -> (Rect, Option<Rect>) {
    if total > visible && area.width > 2 && area.height > 0 {
        let content = Rect::new(area.x, area.y, area.width - 2, area.height);
        let track = Rect::new(area.x + area.width - 1, area.y, 1, area.height);
        (content, Some(track))
    } else {
        (area, None)
    }
}

/// Draw the shared scrollbar track into an already-reserved rect, AFTER the
/// content paragraph has been rendered so it can never be overwritten.
pub fn draw_scrollbar(
    frame: &mut Frame,
    track_rect: Rect,
    glyphs: crate::tui::glyphs::Glyphs,
    pos: usize,
    total: usize,
    visible: usize,
) {
    if track_rect.width == 0 || track_rect.height == 0 || total <= visible {
        return;
    }
    let bar = glyphs.scrollbar(pos, total, visible);
    frame.render_widget(Paragraph::new(bar).style(theme::border()), track_rect);
}

/// Panel-surface variant for modals (`PANEL_BG` track).
pub fn draw_panel_scrollbar(
    frame: &mut Frame,
    track_rect: Rect,
    glyphs: crate::tui::glyphs::Glyphs,
    pos: usize,
    total: usize,
    visible: usize,
) {
    if track_rect.width == 0 || track_rect.height == 0 || total <= visible {
        return;
    }
    let bar = glyphs.scrollbar(pos, total, visible);
    frame.render_widget(
        Paragraph::new(bar).style(theme::on_panel(theme::border())),
        track_rect,
    );
}

/// Animated loading line for async panes.
pub fn loading_line(app: &App, label: &str) -> Line<'static> {
    Line::from(vec![
        Span::styled(
            format!("{} ", app.glyphs.spinner(app.tick)),
            theme::accent(),
        ),
        Span::styled(label.to_string(), theme::muted()),
    ])
}

/// Add the animated spinner to a pane title while a background job runs.
pub fn title_with_spinner(app: &App, title: &str, loading: bool) -> String {
    if loading {
        format!("{} {}", app.glyphs.spinner(app.tick), title)
    } else {
        title.to_string()
    }
}

pub fn render_action_bar(frame: &mut Frame, area: Rect, app: &mut App, entries: &[(&str, &str)]) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let mut x = 0u16;
    let mut spans: Vec<Span> = Vec::new();
    let mut joined = String::new();
    for (idx, (label, key)) in entries.iter().enumerate() {
        if idx > 0 {
            joined.push_str("  ");
            spans.push(Span::styled("  ", theme::accent()));
            x = x.saturating_add(2);
        }
        let w = display_width(label) as u16;
        if x + w > area.width {
            break;
        }
        joined.push_str(label);
        spans.push(Span::styled((*label).to_string(), theme::accent()));
        app.hitmap.add(
            Rect::new(area.x + x, area.y, w, 1),
            HitAction::FooterKey((*key).to_string()),
        );
        x = x.saturating_add(w);
    }
    let _ = joined;
    frame.render_widget(Paragraph::new(Line::from(spans)).style(theme::base()), area);
}

pub fn render_overlay(frame: &mut Frame, area: Rect, app: &mut App) {
    if app.overlay.is_none() {
        return;
    }
    modal_shell(frame, area, app);
    let Some(overlay) = app.overlay.clone() else {
        return;
    };
    match &overlay {
        Overlay::Input(modal) => render_input(frame, area, app, modal),
        Overlay::Select(modal) => render_select(frame, area, app, modal),
        Overlay::Choice(modal) => render_choice(frame, area, app, modal),
        Overlay::Presets(modal) => render_presets(frame, area, app, modal),
        Overlay::DnsPresets(modal) => render_dns_presets(frame, area, app, modal),
        Overlay::DnsMode(modal) => render_dns_mode(frame, area, app, modal),
        Overlay::Plan(modal) => render_plan(frame, area, app, modal),
        Overlay::Help(modal) => render_help(frame, area, app, modal),
        Overlay::Confirm(modal) => render_confirm(frame, area, app, modal),
        Overlay::SshGuard(modal) => render_ssh_guard(frame, area, app, modal),
        Overlay::Packages(modal) => render_packages(frame, area, app, modal),
        Overlay::Checklist(modal) => render_checklist(frame, area, app, modal),
        Overlay::Commands(modal) => render_commands(frame, area, app, modal),
        Overlay::Picker(modal) => render_picker(frame, area, app, modal),
        Overlay::ServiceWizard(modal) => render_service_wizard(frame, area, app, modal),
        Overlay::WgInterfaceWizard(modal) => render_wg_interface_wizard(frame, area, app, modal),
        Overlay::WgPeerWizard(modal) => render_wg_peer_wizard(frame, area, app, modal),
    }
}

fn render_input(frame: &mut Frame, area: Rect, app: &mut App, modal: &crate::tui::app::InputModal) {
    let width = area.width.saturating_sub(8).min(88).max(area.width.min(44));
    let inner_w = width.saturating_sub(2).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    for line in wrap_text(&modal.prompt, inner_w).into_iter().take(3) {
        lines.push(Line::from(Span::styled(line, theme::muted())));
    }
    if let Some(env) = &modal.env {
        let default = modal.default.as_deref().unwrap_or("");
        lines.push(Line::from(Span::styled(
            format!("Env: {}  •  Default: {}", env, default),
            theme::dim(),
        )));
    }
    if let Some(hint) = &modal.hint {
        if !hint.is_empty() {
            lines.push(Line::from(Span::styled(hint.clone(), theme::dim())));
        }
    }
    lines.push(Line::from(""));
    let text_w = inner_w.saturating_sub(2).max(4);
    for (idx, vis) in modal
        .input
        .visible_lines(text_w, modal.masked)
        .iter()
        .enumerate()
    {
        if !modal.multiline && idx > 0 {
            break;
        }
        let prefix = "> ";
        let mut spans = vec![Span::styled(prefix, theme::accent())];
        spans.push(Span::styled(vis.before.clone(), theme::bold()));
        if vis.active {
            spans.push(Span::styled(
                vis.cursor.clone(),
                Style::default()
                    .fg(theme::BG)
                    .bg(theme::ACCENT)
                    .add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(vis.after.clone(), theme::bold()));
        } else {
            spans.push(Span::styled(vis.after.clone(), theme::bold()));
        }
        lines.push(Line::from(spans));
    }
    lines.push(Line::from(""));
    let hint = "[Enter] Save    [Esc] Cancel";
    let hint_idx = lines.len();
    lines.push(Line::from(Span::styled(hint, theme::dim())));
    let height = ((lines.len() as u16) + 2).max(7).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, &modal.title, app);
    register_hint_buttons(
        app,
        inner,
        hint_idx,
        hint,
        &[("[Enter] Save", "Enter"), ("[Esc] Cancel", "Esc")],
    );
    frame.render_widget(
        Paragraph::new(on_panel_lines(lines))
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn option_desc_visible(label: &str, desc: &str) -> bool {
    let desc = desc.trim();
    !desc.is_empty() && !desc.eq_ignore_ascii_case(label.trim())
}

fn render_select(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::SelectModal,
) {
    let options = match modal.meta.kind {
        SettingKind::Enum(options) | SettingKind::SelectOrCustom(options) => options,
        _ => return,
    };
    let allow_custom = matches!(modal.meta.kind, SettingKind::SelectOrCustom(_));
    let current = app.settings.get(modal.meta.key).to_string();
    let default = meta::default_value(modal.meta);
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(52), area.width.min(84));
    let inner_w = width.saturating_sub(4).max(1) as usize;
    let glyphs = app.glyphs;
    let build_lines = |w: usize| -> (Vec<Line<'static>>, Vec<(usize, usize, usize)>) {
        let w = w.max(1);
        let mut lines: Vec<Line> = Vec::new();
        for wrapped in wrap_text(modal.meta.desc, w.saturating_sub(1).max(1)) {
            lines.push(Line::from(Span::styled(
                format!(" {}", wrapped),
                theme::muted(),
            )));
        }
        lines.push(Line::from(""));
        let mut option_rows: Vec<(usize, usize, usize)> = Vec::new();
        for (idx, opt) in options.iter().enumerate() {
            let selected = idx == modal.selected;
            let radio = if selected {
                glyphs.radio_selected()
            } else {
                glyphs.radio_unselected()
            };
            let default_tag = if opt.value.eq_ignore_ascii_case(&default) {
                " (default)"
            } else {
                ""
            };
            let line_idx = lines.len();
            let text = format!("{} {}{}", radio, opt.label, default_tag);
            let style = if selected {
                theme::selected()
            } else {
                theme::base()
            };
            let text = if selected {
                pad_to_width(&text, w)
            } else {
                text
            };
            lines.push(Line::from(Span::styled(text, style)));
            let desc_lines = if option_desc_visible(opt.label, opt.desc) {
                wrap_text(opt.desc, w.saturating_sub(4).max(1))
            } else {
                Vec::new()
            };
            for wrapped in &desc_lines {
                lines.push(Line::from(Span::styled(
                    format!("    {}", wrapped),
                    theme::muted(),
                )));
            }
            let count = 1 + desc_lines.len();
            option_rows.push((idx, line_idx, count));
        }
        if allow_custom {
            let idx = options.len();
            let selected = idx == modal.selected;
            let radio = if selected {
                glyphs.radio_selected()
            } else {
                glyphs.radio_unselected()
            };
            let curated = options
                .iter()
                .any(|o| o.value.eq_ignore_ascii_case(&current));
            let label = if !current.is_empty() && !curated {
                format!("+ Custom value… (current: {})", current)
            } else {
                "+ Custom value…".to_string()
            };
            let line_idx = lines.len();
            let style = if selected {
                theme::selected()
            } else {
                theme::base()
            };
            let text = format!("{} {}", radio, label);
            let text = if selected {
                pad_to_width(&text, w)
            } else {
                text
            };
            lines.push(Line::from(Span::styled(text, style)));
            let desc_lines = wrap_text("Enter a custom value", w.saturating_sub(4).max(1));
            for wrapped in &desc_lines {
                lines.push(Line::from(Span::styled(
                    format!("    {}", wrapped),
                    theme::muted(),
                )));
            }
            option_rows.push((idx, line_idx, 1 + desc_lines.len()));
        }
        (lines, option_rows)
    };
    let (mut lines, mut option_rows) = build_lines(inner_w);
    let hint = "[Enter] Select    [Esc] Cancel";
    let height = ((lines.len() as u16) + 4).max(10).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, &modal.title, app);
    let sections = Layout::vertical([Constraint::Min(0), Constraint::Length(2)]).split(inner);
    let content = sections[0];
    let footer = sections[1];
    let visible = content.height as usize;
    let (mut content_rect, mut track) = split_scrollbar(content, lines.len(), visible);
    if track.is_some() && content_rect.width > 0 {
        (lines, option_rows) = build_lines(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(content, lines.len(), visible);
    }
    let max_scroll = lines.len().saturating_sub(visible);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.scroll_max.insert(ScrollArea::SelectList, max_scroll);
    let selected_span = option_rows
        .iter()
        .find(|(idx, _, _)| *idx == modal.selected)
        .map(|(_, line_idx, count)| (*line_idx, *count));
    let mut scroll = modal.scroll.min(max_scroll);
    if let Some((line_idx, count)) = selected_span {
        if line_idx < scroll {
            scroll = line_idx;
        } else if line_idx + count > scroll + visible {
            scroll = (line_idx + count).saturating_sub(visible).min(max_scroll);
        }
    }
    if scroll != modal.scroll {
        if let Some(Overlay::Select(m)) = app.overlay.as_mut() {
            m.scroll = scroll;
        }
    }
    let env_line = Line::from(Span::styled(
        format!("Env: {}  •  Default: {}", modal.meta.env, default),
        theme::muted(),
    ));
    let hint_line = Line::from(Span::styled(hint, theme::dim()));
    register_hint_buttons(
        app,
        footer,
        1,
        hint,
        &[("[Enter] Select", "Enter"), ("[Esc] Cancel", "Esc")],
    );
    let total = lines.len();
    let shown: Vec<Line> = lines.into_iter().skip(scroll).collect();
    app.hitmap.add_scroll(content_rect, ScrollArea::SelectList);
    for (idx, line_idx, count) in option_rows {
        if line_idx + count > scroll && line_idx < scroll + visible {
            let rel = line_idx.saturating_sub(scroll);
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + rel as u16,
                    content_rect.width,
                    (count as u16).min(content_rect.height.saturating_sub(rel as u16)),
                ),
                HitAction::SelectOption(idx),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(on_panel_lines(shown)).style(theme::panel()),
        content_rect,
    );
    frame.render_widget(
        Paragraph::new(on_panel_lines(vec![env_line, hint_line])).style(theme::panel()),
        footer,
    );
    if let Some(track) = track {
        draw_panel_scrollbar(
            frame,
            track,
            app.glyphs,
            scroll,
            total,
            content_rect.height as usize,
        );
    }
}

fn render_choice(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::ChoiceModal,
) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(52), area.width.min(84));
    let inner_w = width.saturating_sub(4).max(1) as usize;
    let glyphs = app.glyphs;
    let current = modal
        .custom_input
        .as_ref()
        .map(|i| i.value().to_string())
        .unwrap_or_default();
    let build_lines = |w: usize| -> (Vec<Line<'static>>, Vec<(usize, usize, usize)>) {
        let w = w.max(1);
        let mut lines: Vec<Line> = Vec::new();
        for wrapped in wrap_text(&modal.prompt, w.saturating_sub(1).max(1)) {
            lines.push(Line::from(Span::styled(
                format!(" {}", wrapped),
                theme::muted(),
            )));
        }
        lines.push(Line::from(""));
        let mut option_rows: Vec<(usize, usize, usize)> = Vec::new();
        for (idx, (_value, label, desc)) in modal.options.iter().enumerate() {
            let selected = idx == modal.selected;
            let radio = if selected {
                glyphs.radio_selected()
            } else {
                glyphs.radio_unselected()
            };
            let line_idx = lines.len();
            let style = if selected {
                theme::selected()
            } else {
                theme::base()
            };
            let text = format!("{} {}", radio, label);
            let text = if selected {
                pad_to_width(&text, w)
            } else {
                text
            };
            lines.push(Line::from(Span::styled(text, style)));
            let desc_lines = if option_desc_visible(label, desc) {
                wrap_text(desc, w.saturating_sub(4).max(1))
            } else {
                Vec::new()
            };
            for wrapped in &desc_lines {
                lines.push(Line::from(Span::styled(
                    format!("    {}", wrapped),
                    theme::muted(),
                )));
            }
            option_rows.push((idx, line_idx, 1 + desc_lines.len()));
        }
        if modal.allow_custom {
            let idx = modal.options.len();
            let selected = idx == modal.selected;
            let radio = if selected {
                glyphs.radio_selected()
            } else {
                glyphs.radio_unselected()
            };
            let curated = modal
                .options
                .iter()
                .any(|(v, _, _)| v.eq_ignore_ascii_case(&current));
            let base_label = if modal.target_key == "target_user" {
                "+ Custom / new user…"
            } else {
                "+ Custom value…"
            };
            let label = if !current.is_empty() && !curated {
                format!("{} (current: {})", base_label, current)
            } else {
                base_label.to_string()
            };
            let line_idx = lines.len();
            let style = if selected {
                theme::selected()
            } else {
                theme::base()
            };
            let text = format!("{} {}", radio, label);
            let text = if selected {
                pad_to_width(&text, w)
            } else {
                text
            };
            lines.push(Line::from(Span::styled(text, style)));
            let desc_lines = wrap_text("Enter a custom value", w.saturating_sub(4).max(1));
            for wrapped in &desc_lines {
                lines.push(Line::from(Span::styled(
                    format!("    {}", wrapped),
                    theme::muted(),
                )));
            }
            option_rows.push((idx, line_idx, 1 + desc_lines.len()));
        }
        (lines, option_rows)
    };
    let (mut lines, mut option_rows) = build_lines(inner_w);
    let hint = "[Enter] Select    [Esc] Cancel";
    let height = ((lines.len() as u16) + 3).max(10).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, &modal.title, app);
    let sections = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let content = sections[0];
    let footer = sections[1];
    let visible = content.height as usize;
    let (mut content_rect, mut track) = split_scrollbar(content, lines.len(), visible);
    if track.is_some() && content_rect.width > 0 {
        (lines, option_rows) = build_lines(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(content, lines.len(), visible);
    }
    let max_scroll = lines.len().saturating_sub(visible);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.scroll_max.insert(ScrollArea::ChoiceList, max_scroll);
    let selected_span = option_rows
        .iter()
        .find(|(idx, _, _)| *idx == modal.selected)
        .map(|(_, line_idx, count)| (*line_idx, *count));
    let mut scroll = modal.scroll.min(max_scroll);
    if let Some((line_idx, count)) = selected_span {
        if line_idx < scroll {
            scroll = line_idx;
        } else if line_idx + count > scroll + visible {
            scroll = (line_idx + count).saturating_sub(visible).min(max_scroll);
        }
    }
    if scroll != modal.scroll {
        if let Some(Overlay::Choice(m)) = app.overlay.as_mut() {
            m.scroll = scroll;
        }
    }
    let hint_line = Line::from(Span::styled(hint, theme::dim()));
    register_hint_buttons(
        app,
        footer,
        0,
        hint,
        &[("[Enter] Select", "Enter"), ("[Esc] Cancel", "Esc")],
    );
    let total = lines.len();
    let shown: Vec<Line> = lines.into_iter().skip(scroll).collect();
    app.hitmap.add_scroll(content_rect, ScrollArea::ChoiceList);
    for (idx, line_idx, count) in option_rows {
        if line_idx + count > scroll && line_idx < scroll + visible {
            let rel = line_idx.saturating_sub(scroll);
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + rel as u16,
                    content_rect.width,
                    (count as u16).min(content_rect.height.saturating_sub(rel as u16)),
                ),
                HitAction::ChoiceOption(idx),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(on_panel_lines(shown)).style(theme::panel()),
        content_rect,
    );
    frame.render_widget(
        Paragraph::new(on_panel_lines(vec![hint_line])).style(theme::panel()),
        footer,
    );
    if let Some(track) = track {
        draw_panel_scrollbar(
            frame,
            track,
            app.glyphs,
            scroll,
            total,
            content_rect.height as usize,
        );
    }
}

fn render_presets(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::PresetModal,
) {
    let width = area
        .width
        .saturating_sub(10)
        .clamp(area.width.min(56), area.width.min(84));
    let inner_w = width.saturating_sub(4).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    let mut offsets = Vec::new();
    for (idx, preset) in meta::PRESETS.iter().enumerate() {
        let selected = idx == modal.selected;
        let radio = if selected {
            app.glyphs.radio_selected()
        } else {
            app.glyphs.radio_unselected()
        };
        let style = if selected {
            theme::selected()
        } else {
            theme::bold()
        };
        offsets.push((idx, lines.len()));
        lines.push(Line::from(vec![
            Span::styled(format!("{} ", radio), style),
            Span::styled(preset.name, style),
        ]));
        for wrapped in wrap_text(preset.desc, inner_w.saturating_sub(4)) {
            lines.push(Line::from(Span::styled(
                format!("    {}", wrapped),
                theme::muted(),
            )));
        }
    }
    let hint = "[Enter] Load    [r] Load & Apply    [Esc] Cancel";
    let hint_idx = lines.len();
    lines.push(Line::from(Span::styled(hint, theme::dim())));
    let height = ((lines.len() as u16) + 2).max(10).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, "Presets", app);
    register_hint_buttons(
        app,
        inner,
        hint_idx,
        hint,
        &[
            ("[Enter] Load", "Enter"),
            ("[r] Load & Apply", "r"),
            ("[Esc] Cancel", "Esc"),
        ],
    );
    app.hitmap.add_scroll(inner, ScrollArea::PresetsList);
    app.scroll_max.insert(ScrollArea::PresetsList, 0);
    for (idx, line) in offsets {
        if (line as u16) < inner.height {
            app.hitmap.add(
                Rect::new(inner.x, inner.y + line as u16, inner.width, 1),
                HitAction::PresetOption(idx),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(on_panel_lines(lines))
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn render_dns_presets(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::DnsPresetModal,
) {
    let width = area
        .width
        .saturating_sub(10)
        .clamp(area.width.min(56), area.width.min(84));
    let inner_w = width.saturating_sub(4).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    let mut offsets = Vec::new();
    for (idx, preset) in crate::dns::DNS_PRESETS.iter().enumerate() {
        let selected = idx == modal.selected;
        let radio = if selected {
            app.glyphs.radio_selected()
        } else {
            app.glyphs.radio_unselected()
        };
        let style = if selected {
            theme::selected()
        } else {
            theme::bold()
        };
        offsets.push((idx, lines.len()));
        lines.push(Line::from(vec![
            Span::styled(format!("{} ", radio), style),
            Span::styled(preset.name, style),
        ]));
        for wrapped in wrap_text(preset.desc, inner_w.saturating_sub(4)) {
            lines.push(Line::from(Span::styled(
                format!("    {}", wrapped),
                theme::muted(),
            )));
        }
    }
    let hint = "[Enter] Select    [Esc] Cancel";
    let hint_idx = lines.len();
    lines.push(Line::from(Span::styled(hint, theme::dim())));
    let height = ((lines.len() as u16) + 2).max(10).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, "DNS Presets", app);
    register_hint_buttons(
        app,
        inner,
        hint_idx,
        hint,
        &[("[Enter] Select", "Enter"), ("[Esc] Cancel", "Esc")],
    );
    app.hitmap.add_scroll(inner, ScrollArea::PresetsList);
    app.scroll_max.insert(ScrollArea::PresetsList, 0);
    for (idx, line) in offsets {
        if (line as u16) < inner.height {
            app.hitmap.add(
                Rect::new(inner.x, inner.y + line as u16, inner.width, 1),
                HitAction::DnsPresetOption(idx),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(on_panel_lines(lines))
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn render_dns_mode(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::DnsModeModal,
) {
    let width = area
        .width
        .saturating_sub(10)
        .clamp(area.width.min(56), area.width.min(88));
    let options = app.dns_mode_options();
    let inner_w = width.saturating_sub(4).max(1) as usize;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(Span::styled(
        "Switch how this server resolves DNS.",
        theme::muted(),
    )));
    lines.push(Line::from(Span::styled(
        "The current upstreams are preserved when switching to a plain resolv.conf.",
        theme::muted(),
    )));
    lines.push(Line::from(""));
    let mut option_rows = Vec::new();
    for (idx, (_, _, label)) in options.iter().enumerate() {
        option_rows.push(lines.len());
        let selected = idx == modal.selected;
        let radio = if selected {
            app.glyphs.radio_selected()
        } else {
            app.glyphs.radio_unselected()
        };
        for (i, part) in wrap_text(label, inner_w.saturating_sub(3))
            .into_iter()
            .enumerate()
        {
            if i == 0 {
                let text = format!("{} {}", radio, part);
                if selected {
                    lines.push(Line::from(Span::styled(
                        pad_to_width(&text, inner_w),
                        theme::selected(),
                    )));
                } else {
                    lines.push(Line::from(vec![
                        Span::styled(format!("{} ", radio), theme::accent()),
                        Span::styled(part, theme::base()),
                    ]));
                }
            } else {
                lines.push(Line::from(Span::styled(
                    format!("   {}", part),
                    theme::muted(),
                )));
            }
        }
    }
    let hint = "[Enter] Switch    [Esc] Cancel";
    let hint_idx = lines.len();
    lines.push(Line::from(Span::styled(hint, theme::dim())));
    let height = ((lines.len() as u16) + 2).max(10).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, "DNS Mode", app);
    register_hint_buttons(
        app,
        inner,
        hint_idx,
        hint,
        &[("[Enter] Switch", "Enter"), ("[Esc] Cancel", "Esc")],
    );
    for (idx, row) in option_rows.into_iter().enumerate() {
        if (row as u16) < inner.height {
            app.hitmap.add(
                Rect::new(inner.x, inner.y + row as u16, inner.width, 1),
                HitAction::DnsModeOption(idx),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(on_panel_lines(lines))
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn render_plan(frame: &mut Frame, area: Rect, app: &mut App, modal: &crate::tui::app::PlanModal) {
    let width = area
        .width
        .saturating_sub(6)
        .clamp(area.width.min(60), area.width.min(104));
    let height = area.height.saturating_sub(4).max(10);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let inner = draw_modal_block(frame, modal_rect, "Review & Confirm Plan", app);
    let plan_text = app.plan_text();
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let build_lines = |w: usize| -> Vec<Line<'static>> {
        let w = w.max(1);
        let mut lines: Vec<Line> = Vec::new();
        for raw in plan_text.lines() {
            let style = if raw.starts_with("[x]") {
                theme::ok()
            } else if raw.starts_with("[ ]") {
                theme::dim()
            } else if raw.starts_with("Nothing has been changed") {
                theme::warn()
            } else if raw.starts_with("OS:") || raw.starts_with("Virtualization:") {
                theme::bold()
            } else if raw.starts_with("  ") {
                theme::muted()
            } else {
                theme::base()
            };
            for wrapped in wrap_text(raw, w) {
                lines.push(Line::from(Span::styled(wrapped, style)));
            }
        }
        lines
    };
    let mut lines = build_lines(body.width.max(1) as usize);
    let visible = body.height as usize;
    let (mut content_rect, mut track) = split_scrollbar(body, lines.len(), visible);
    if track.is_some() && content_rect.width > 0 {
        lines = build_lines(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, lines.len(), visible);
    }
    let hint = "[Enter] Apply Now    [Esc] Back";
    let total = lines.len();
    let max_scroll = total.saturating_sub(visible);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::Modal);
    let scroll = modal.scroll.min(max_scroll) as u16;
    register_hint_buttons(
        app,
        chunks[1],
        0,
        hint,
        &[("[Enter] Apply Now", "Enter"), ("[Esc] Back", "Esc")],
    );
    frame.render_widget(
        Paragraph::new(on_panel_lines(lines))
            .style(theme::panel())
            .scroll((scroll, 0)),
        content_rect,
    );
    if let Some(track) = track {
        draw_panel_scrollbar(frame, track, app.glyphs, scroll as usize, total, visible);
    }
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hint,
            theme::on_panel(theme::accent()),
        )))
        .style(theme::panel()),
        chunks[1],
    );
}

fn render_help(frame: &mut Frame, area: Rect, app: &mut App, modal: &crate::tui::app::HelpModal) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(56), area.width.min(88));
    let height = area.height.saturating_sub(4).max(12);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let inner = draw_modal_block(frame, modal_rect, "Keybindings Help", app);
    let lines_data = [
        "GLOBAL",
        "  Ctrl+K          Open the command palette",
        "  Ctrl+B          Collapse / expand the sidebar",
        "  Ctrl+U          Switch the global target user (header badge is clickable)",
        "  F2 / Shift+Tab  Focus the sidebar (Enter / → / Tab returns to content)",
        "  F1 / i          Toggle About (version, paths, update) and return to the page",
        "  1..7            Switch top-level views (System, Setup, Services, Network, Logs, Tools, About)",
        "  [ / ]           Previous / next top-level view",
        "  ?               Open this help overlay",
        "  q               Quit cleanly (never while typing in a field or filter)",
        "  Esc             Return focus to the sidebar (never quits)",
        "  Mouse           Click sidebar sections, sub-tabs, checkboxes, keycap hints; wheel scrolls the pane under the cursor",
        "",
        "SETUP — MODULE LIST",
        "  ↑ / ↓           Move between modules",
        "  Space           Select / deselect the highlighted module",
        "  Enter / Tab     Move focus to the settings tree",
        "  /               Filter modules or settings by name / env var",
        "  p               Open Presets (Enter loads, r loads & applies)",
        "  k               Packages checklist (TEMPER_PACKAGES)",
        "  t               Proxy Targets checklist (when on the proxy module)",
        "  a / n           Select all / no modules",
        "",
        "SETUP — SETTINGS TREE",
        "  ↑ / ↓           Move between settings and groups",
        "  Space           Toggle bool, cycle enum inline, edit text",
        "  Enter           Toggle bool, open Enum picker, edit text",
        "  ← / → / c       ← collapses an open group, or moves focus left when closed",
        "                  → expands a collapsed group",
        "  Backspace / d   Reset highlighted field to default",
        "  R               Reset current module to defaults (with confirm)",
        "  r               Review & Apply the selected modules",
        "  o / f           Proxy module: apply proxy ON / OFF immediately",
        "  Tab             Return focus to the module list",
        "  Esc             Clear filter, or return focus to modules",
        "",
        "SELECT / TEXT MODALS",
        "  ↑ / ↓ / ← / →   Choose an enum option",
        "  Enter           Save value / confirm selection",
        "  Esc             Cancel",
        "  Ctrl+A/E/U/K/W  Home / End / kill line / kill word",
        "  Ctrl+←/→        Word movement",
        "  Paste           Bracketed paste is supported (multiline keys kept)",
        "",
        "SIDEBAR VIEWS / ABOUT",
        "  Sidebar: F2 focuses; ↑↓ move, Space/←/→ collapse or expand, Enter opens",
        "  MONITOR: Dashboard, Diagnostics (Health|Triage|Hardware), Logs",
        "  SYSTEM: Host & Time, Packages (Updates|Installed|Repos), Storage (Disks|Mounts|Swap|Cleanup), Services, Schedules (Cron|Timers), Containers (Stacks|Containers|Images|Runtime), Kernel (Sysctl|Modules|Tuned & Limits)",
        "  NETWORK: Interfaces, Ports (Listening|Connections), DNS & Hosts, Proxy, VPN",
        "  SECURITY: Firewall, Fail2ban, SELinux/MAC, SSH (Config|Logins), Users, Certs, Audit",
        "  SELinux/MAC: ←/→ Status|Booleans|Ports|Denials (AppArmor: Status|Profiles|Denials); ↑↓ select, Enter/Space toggle/open, / filter, a add port, x delete port, w explain denial, R restorecon, I install tools, r refresh",
        "  TEMPER: Setup, Import/Exp (export/import), Revert, State (Config|Manifest|Activity)",
        "  Table headers: click a column to sort (▲/▼); o/O cycles & flips",
        "  Packages: ←/→ Updates|Installed|Repos; Updates: u upgrade, U all, a install, s search, v info, r refresh",
        "  Installed: / filter, a install, h hold, v info, s search, x remove, r refresh | Repos: / filter, t toggle, v view, a add, x remove, o sort, O dir, r refresh",
        "  Kernel: ←/→ Sysctl|Modules|Tuned & Limits; Sysctl: / filter, Enter edit, a add key, P presets, r refresh",
        "  Modules: / filter, l load module, r refresh | Tuned & Limits: ↑↓ select, Enter/Space edit/toggle, PgUp/PgDn scroll, r refresh",
        "  Storage: ←/→ Disks|Mounts|Swap|Cleanup; Mounts: m mount/umount, a add fstab, v virtual mounts, r refresh",
        "  Swap: a new swapfile, s on/off, r refresh | Cleanup uses Space/a/n/Enter/r",
        "  Services: / filter, f state, s start/stop, e enable/disable, R restart, m mask, o override, l logs, v unit, n new, r refresh",
        "  Host & Time: ↑↓ select, Space/Enter edit, s sync clock, R reboot, P poweroff, r refresh",
        "  Schedules: ←/→ Cron|Timers; Cron: a new, e edit, t toggle, R run now, x delete, r refresh",
        "  Timers: s start/stop, e enable/disable, R trigger, r refresh",
        "  Containers: ←/→ Stacks|Containers|Images|Runtime; s start/stop, R restart, l logs, r refresh",
        "  Images: p pull, x remove, P prune dangling, r refresh | Runtime: ↑↓ select, Enter/Space edit/toggle, PgUp/PgDn scroll, r refresh",
        "  DNS & Hosts: ←/→ DNS|Hosts; DNS: a apply, P presets, F flush, r refresh; Hosts: a add, e edit, x delete",
        "  SSH: ←/→ Config|Logins; Config: Enter/Space edit/cycle, a apply safely, t sshd -t, r refresh; Logins: r refresh",
        "  Proxy: ↑↓ select, Enter/Space toggle or edit, o ON, f OFF, u URL, n no_proxy, t targets, s scope, r refresh",
        "  Users: Tab/←/→ panes, ↑↓ select, Enter action, s system accounts, linger/sessions shown in details",
        "  Fail2ban: ←/→ Jails|Config; Jails: Tab/←/→ panes, b ban IP, u unban, r refresh; Config: ↑↓ select, Enter edit, a apply & reload, g ignore SSH IP, r reload",
        "  Logs: ↑↓ source, Tab/→ viewer, s/f severity, / search, L live follow, Esc back",
        "  Interfaces: ←/→ Interfaces|Routes|ARP; s up/down, a add IP, d del IP, r refresh",
        "  Routes: a add, x delete (default route guarded over SSH) | ARP: f flush stale, r refresh",
        "  Firewall: a add rule, d delete, b ban, u unban, t enable/disable, D default policy (deny|reject), p presets, s ping, g guard, r refresh",
        "  Ports: ←/→ Listening|Connections, a allow, x block/remove, k kill (guarded)",

        "  Import/Export: ↑↓ select, Enter run, Tab preview, n name, 1/2/3 format, t secrets, c copy, w save, p import",
        "  State: ←/→ Config|Manifest|Activity; Tab file, b backup /etc, n preset name, f filter, r refresh",
        "  VPN: ←/→ Interfaces|Peers|Tunnels; Interfaces: n new, e edit, s up/down, E boot, v view (redacted), x delete, r refresh",
        "  Peers: a add, e edit, c client cfg, x remove, g gen key, r refresh | Wizards: ↑↓ field, Enter edit/cycle, g gen key, p gen PSK, c save, Esc cancel",
        "  Certs: p probe, n issue, R renew, x delete (LE only), r rescan | Audit: f fix, r rescan | Revert: p/r/u",
        "  About: u check for updates, U update, I install/reinstall",
        "",
        "SSH VERIFICATION COUNTDOWN",
        "  Enter / y       Confirm the new SSH login manually and disarm guard",
        "  r               Roll back SSH configuration immediately",
        "  Second session  Any new successful SSH login auto-disarms the guard",
    ];
    let build_lines = |w: usize| -> Vec<Line<'static>> {
        let w = w.max(1);
        let mut lines: Vec<Line> = Vec::new();
        for raw in lines_data.iter().copied() {
            let style = if raw
                .chars()
                .next()
                .map(|c| c.is_uppercase())
                .unwrap_or(false)
                && !raw.starts_with(' ')
            {
                theme::accent()
            } else if raw.is_empty() {
                theme::dim()
            } else {
                theme::base()
            };
            for wrapped in wrap_text(raw, w) {
                lines.push(Line::from(Span::styled(wrapped, style)));
            }
        }
        lines
    };
    let chunks = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let body = chunks[0];
    let mut lines = build_lines(body.width.max(1) as usize);
    let hint = "[Esc] Close";
    let visible = body.height as usize;
    let (mut content_rect, mut track) = split_scrollbar(body, lines.len(), visible);
    if track.is_some() && content_rect.width > 0 {
        lines = build_lines(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, lines.len(), visible);
    }
    let total = lines.len();
    let max_scroll = total.saturating_sub(visible);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::Modal);
    let scroll = modal.scroll.min(max_scroll) as u16;
    register_hint_buttons(app, chunks[1], 0, hint, &[("[Esc] Close", "Esc")]);
    frame.render_widget(
        Paragraph::new(on_panel_lines(lines))
            .style(theme::panel())
            .scroll((scroll, 0))
            .wrap(Wrap { trim: false }),
        content_rect,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hint,
            theme::on_panel(theme::dim()),
        )))
        .style(theme::panel()),
        chunks[1],
    );
    if let Some(track) = track {
        draw_panel_scrollbar(frame, track, app.glyphs, scroll as usize, total, visible);
    }
}

fn render_confirm(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::ConfirmModal,
) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(50), area.width.min(80));
    let is_user_delete = matches!(
        modal.action,
        crate::tui::app::ConfirmAction::UserDelete { .. }
    );
    let delete_home = app.delete_home;
    let box_checked = app.glyphs.box_checked();
    let box_unchecked = app.glyphs.box_unchecked();
    let build_lines = |w: usize| -> (Vec<Line<'static>>, Option<(usize, String)>) {
        let w = w.max(1);
        let mut lines: Vec<Line> = Vec::new();
        for raw in &modal.lines {
            for wrapped in wrap_text(raw, w) {
                lines.push(Line::from(Span::styled(wrapped, theme::base())));
            }
        }
        let mut home_hint: Option<(usize, String)> = None;
        if is_user_delete {
            let mark = if delete_home {
                box_checked
            } else {
                box_unchecked
            };
            let text = format!("{} Remove home directory", mark);
            home_hint = Some((lines.len(), text.clone()));
            lines.push(Line::from(Span::styled(text, theme::warn())));
        }
        (lines, home_hint)
    };
    let initial_w = width.saturating_sub(4).max(1) as usize;
    let (mut lines, mut home_hint) = build_lines(initial_w);
    let height = ((lines.len() as u16) + 3)
        .max(8)
        .min(area.height.saturating_sub(4).max(8));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, &modal.title, app);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    // The action hint is pinned on the bottom row and stays clickable even
    // when long output scrolls.
    let split = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let content_area = split[0];
    let hint_area = split[1];
    let noop = matches!(modal.action, crate::tui::app::ConfirmAction::Noop);
    let hint = if noop {
        "[Esc] Close"
    } else {
        "[Enter] Confirm    [Esc] Cancel"
    };
    let visible = content_area.height as usize;
    let (body_rect, track) = split_scrollbar(content_area, lines.len(), visible);
    if track.is_some() && body_rect.width > 0 {
        (lines, home_hint) = build_lines(body_rect.width as usize);
    }
    let total = lines.len();
    let max_scroll = total.saturating_sub(visible);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.hitmap.add_scroll(body_rect, ScrollArea::Modal);
    let scroll = modal.scroll.min(max_scroll) as u16;
    let buttons: &[(&str, &str)] = if noop {
        &[("[Esc] Close", "Esc")]
    } else {
        &[("[Enter] Confirm", "Enter"), ("[Esc] Cancel", "Esc")]
    };
    register_hint_buttons(app, hint_area, 0, hint, buttons);
    if let Some((idx, text)) = home_hint {
        register_hint_buttons(
            app,
            body_rect,
            idx.saturating_sub(scroll as usize),
            &text,
            &[("Remove home directory", "Space")],
        );
    }
    frame.render_widget(
        Paragraph::new(on_panel_lines(lines))
            .style(theme::panel())
            .scroll((scroll, 0)),
        body_rect,
    );
    if let Some(track) = track {
        draw_panel_scrollbar(frame, track, app.glyphs, scroll as usize, total, visible);
    }
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(hint, theme::accent()))).style(theme::panel()),
        hint_area,
    );
}

fn render_ssh_guard(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::SshGuardModal,
) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(56), area.width.min(78));
    let title = match modal.status {
        SshGuardStatus::Active => "SSH Verification Required",
        SshGuardStatus::ConfirmedAuto => "SSH Verified — Guard Disarmed",
        SshGuardStatus::ConfirmedManual => "SSH Confirmed — Guard Disarmed",
        SshGuardStatus::RolledBack => "SSH Configuration Rolled Back",
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let remaining = modal.deadline_epoch.saturating_sub(now);
    let mm = remaining / 60;
    let ss = remaining % 60;
    let mut lines: Vec<Line> = Vec::new();
    lines.push(Line::from(vec![
        Span::styled("New SSH port: ", theme::muted()),
        Span::styled(modal.port.clone(), theme::bold()),
        Span::styled("    User: ", theme::muted()),
        Span::styled(modal.user.clone(), theme::bold()),
    ]));
    lines.push(Line::from(""));
    let hint_idx: Option<usize>;
    match modal.status {
        SshGuardStatus::Active => {
            lines.push(Line::from(Span::styled(
                format!("Rollback in {:02}:{:02}", mm, ss),
                Style::default()
                    .fg(theme::WARN)
                    .add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::from(Span::styled(
                "Log in from a second terminal now to verify the new SSH port.",
                theme::base(),
            )));
            lines.push(Line::from(Span::styled(
                "A successful login disarms the guard automatically (green).",
                theme::muted(),
            )));
            lines.push(Line::from(Span::styled(
                "If no login is verified before 00:00, the old SSH config is restored.",
                theme::muted(),
            )));
            lines.push(Line::from(""));
            hint_idx = Some(lines.len());
            lines.push(Line::from(Span::styled(
                "[Enter] Confirm    [r] Rollback",
                theme::accent(),
            )));
        }
        SshGuardStatus::ConfirmedAuto | SshGuardStatus::ConfirmedManual => {
            lines.push(Line::from(Span::styled(modal.message.clone(), theme::ok())));
            lines.push(Line::from(Span::styled(
                "The temporary watchdog, timer/cron job and confirm binary were removed.",
                theme::muted(),
            )));
            lines.push(Line::from(""));
            hint_idx = Some(lines.len());
            lines.push(Line::from(Span::styled("[Enter] Close", theme::dim())));
        }
        SshGuardStatus::RolledBack => {
            lines.push(Line::from(Span::styled(
                modal.message.clone(),
                theme::err(),
            )));
            lines.push(Line::from(Span::styled(
                "The previous SSH configuration was restored and the old port reopened.",
                theme::muted(),
            )));
            hint_idx = Some(lines.len());
            lines.push(Line::from(Span::styled("[Enter] Close", theme::dim())));
        }
    }
    let height = ((lines.len() as u16) + 2).max(11).min(area.height.max(1));
    let modal_rect = centered_rect(area, width.min(area.width), height);
    let inner = draw_modal_block(frame, modal_rect, title, app);
    if let Some(idx) = hint_idx {
        match modal.status {
            SshGuardStatus::Active => register_hint_buttons(
                app,
                inner,
                idx,
                "[Enter] Confirm    [r] Rollback",
                &[("[Enter] Confirm", "Enter"), ("[r] Rollback", "r")],
            ),
            _ => register_hint_buttons(
                app,
                inner,
                idx,
                "[Enter] Close",
                &[("[Enter] Close", "Enter")],
            ),
        }
    }
    frame.render_widget(
        Paragraph::new(on_panel_lines(lines))
            .style(theme::panel())
            .wrap(Wrap { trim: false }),
        inner,
    );
}

fn render_packages(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::PackagesModal,
) {
    let rows = modal.rows();
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(54), area.width.min(92));
    let height = (rows.len() as u16 + 5)
        .min(area.height.saturating_sub(4))
        .max(10);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let inner = draw_modal_block(
        frame,
        modal_rect,
        "Packages — checkbox tree (TEMPER_PACKAGES)",
        app,
    );
    let body = Rect::new(
        inner.x,
        inner.y,
        inner.width,
        inner.height.saturating_sub(1),
    );
    // The drawable rows are the body minus nothing: the hint line is already
    // outside `body`, so a one-row overflow must still show the scrollbar.
    let visible = body.height as usize;
    let (content_rect, track) = split_scrollbar(body, rows.len(), visible);
    let inner_w = content_rect.width.max(1) as usize;
    let max_scroll = rows.len().saturating_sub(visible);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.scroll_max.insert(ScrollArea::PackageList, max_scroll);
    let offset = if modal.cursor >= visible {
        modal.cursor + 1 - visible
    } else {
        0
    }
    .min(max_scroll);
    let g = app.glyphs;
    let mut lines: Vec<Line> = Vec::new();
    let mut line_rows: Vec<(usize, bool)> = Vec::new();
    for (idx, row) in rows.iter().enumerate().skip(offset).take(visible) {
        let focused = idx == modal.cursor;
        let is_add_custom = matches!(row, PackageRow::AddCustom);
        if is_add_custom && modal.adding_custom {
            let mut spans = vec![Span::styled(
                "+ Add custom package: ",
                if focused {
                    theme::selected()
                } else {
                    theme::accent()
                },
            )];
            let vis = modal
                .new_custom
                .visible_lines(inner_w.saturating_sub(29).max(4), false);
            if let Some(line) = vis.first() {
                spans.push(Span::styled(line.before.clone(), theme::bold()));
                spans.push(Span::styled(
                    line.cursor.clone(),
                    Style::default()
                        .fg(theme::BG)
                        .bg(theme::ACCENT)
                        .add_modifier(Modifier::BOLD),
                ));
                spans.push(Span::styled(line.after.clone(), theme::bold()));
            }
            lines.push(Line::from(spans));
            line_rows.push((idx, true));
            continue;
        }
        let (text, style) = match row {
            PackageRow::Group(gi) => {
                let group = &crate::pkglist::GROUPS[*gi];
                let selected_n = group.selected_count(&modal.selected);
                let installed_n = group
                    .items
                    .iter()
                    .filter(|i| modal.installed.contains(i.name))
                    .count();
                let all_on = group.items.iter().all(|i| modal.selected.contains(i.name));
                let mark = if all_on {
                    g.box_checked()
                } else {
                    g.box_unchecked()
                };
                (
                    format!(
                        "{} {} {}  ({}/{} selected, {} installed)",
                        g.tree_open(),
                        mark,
                        group.title,
                        selected_n,
                        group.items.len(),
                        installed_n
                    ),
                    if focused {
                        theme::selected()
                    } else {
                        theme::accent().add_modifier(Modifier::BOLD)
                    },
                )
            }
            PackageRow::Item(gi, ii) => {
                let group = &crate::pkglist::GROUPS[*gi];
                let item = &group.items[*ii];
                let on = modal.selected.contains(item.name);
                let installed = modal.installed.contains(item.name);
                let mark = if on {
                    g.box_checked()
                } else {
                    g.box_unchecked()
                };
                let badge = if installed { "  [installed]" } else { "" };
                let connector = if ii + 1 == group.items.len() {
                    g.branch_last()
                } else {
                    g.branch_mid()
                };
                let text = format!(
                    "  {} {} {:<16} {}{}",
                    connector, mark, item.name, item.label, badge
                );
                let style = if focused {
                    theme::selected()
                } else if on {
                    theme::base()
                } else {
                    theme::muted()
                };
                (text, style)
            }
            PackageRow::AddCustom => {
                let text = if modal.adding_custom {
                    format!("+ Add custom package: {}", modal.new_custom.value())
                } else {
                    "+ Add custom package…".to_string()
                };
                (
                    text,
                    if focused {
                        theme::selected()
                    } else {
                        theme::accent()
                    },
                )
            }
            PackageRow::Custom(name) => {
                let more = rows
                    .get(idx + 1)
                    .map(|r| matches!(r, PackageRow::Custom(_)))
                    .unwrap_or(false);
                let connector = if more {
                    g.branch_mid()
                } else {
                    g.branch_last()
                };
                let text = format!("  {} {} {}  [custom]", connector, g.box_checked(), name);
                (
                    text,
                    if focused {
                        theme::selected()
                    } else {
                        theme::warn()
                    },
                )
            }
        };
        let text = truncate_width(&text, inner_w);
        lines.push(Line::from(Span::styled(text, style)));
        line_rows.push((idx, is_add_custom));
    }
    app.hitmap.add_scroll(content_rect, ScrollArea::PackageList);
    for (line_y, (row_idx, add_custom)) in line_rows.iter().enumerate() {
        if (line_y as u16) < content_rect.height {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + line_y as u16,
                    content_rect.width,
                    1,
                ),
                if *add_custom {
                    HitAction::PackageAddCustom
                } else {
                    HitAction::PackageRow(*row_idx)
                },
            );
        }
    }
    frame.render_widget(
        Paragraph::new(on_panel_lines(lines)).style(theme::panel()),
        content_rect,
    );
    if let Some(track) = track {
        draw_panel_scrollbar(
            frame,
            track,
            app.glyphs,
            offset,
            rows.len(),
            content_rect.height as usize,
        );
    }
    let hint = Rect::new(
        inner.x,
        inner.y + inner.height.saturating_sub(1),
        inner.width,
        1,
    );
    let (hint_text, action_label) = if modal.adding_custom {
        ("[Enter] Add    [Esc] Cancel", "[Enter] Add")
    } else if modal.install_on_confirm {
        (
            "[a] All  [n] None  [d] Remove  [Enter] Install  [Esc] Cancel",
            "[Enter] Install",
        )
    } else {
        (
            "[a] All  [n] None  [d] Remove  [Enter] Save  [Esc] Cancel",
            "[Enter] Save",
        )
    };
    let hint_keys = if modal.adding_custom {
        vec![("[Enter] Add", "Enter"), ("[Esc] Cancel", "Esc")]
    } else {
        vec![
            ("[a] All", "a"),
            ("[n] None", "n"),
            ("[d] Remove", "d"),
            (action_label, "Enter"),
            ("[Esc] Cancel", "Esc"),
        ]
    };
    register_hint_buttons(
        app,
        inner,
        inner.height.saturating_sub(1) as usize,
        hint_text,
        &hint_keys,
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hint_text,
            theme::on_panel(theme::dim()),
        )))
        .style(theme::panel())
        .wrap(Wrap { trim: false }),
        hint,
    );
}

fn render_checklist(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::ChecklistModal,
) {
    let entries = modal.entries(&app.settings);
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(54), area.width.min(92));
    let height = (entries.len() as u16 + 7)
        .min(area.height.saturating_sub(4))
        .max(9);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let inner = draw_modal_block(frame, modal_rect, modal.title(), app);
    let visible = inner.height.saturating_sub(4) as usize;
    let list_h = visible.min(inner.height.saturating_sub(4) as usize) as u16;
    let list_rect = Rect::new(inner.x, inner.y, inner.width, list_h);
    let (content_rect, track) = split_scrollbar(list_rect, entries.len(), list_h as usize);
    let inner_w = content_rect.width.max(1) as usize;
    let max_scroll = entries.len().saturating_sub(visible);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.scroll_max.insert(ScrollArea::ChecklistList, max_scroll);
    let offset = if modal.cursor >= visible {
        modal.cursor + 1 - visible
    } else {
        0
    }
    .min(max_scroll);
    let g = app.glyphs;
    let mut lines: Vec<Line> = Vec::new();
    for (idx, entry) in entries.iter().enumerate().skip(offset).take(visible) {
        let focused = idx == modal.cursor;
        let mark = if entry.checked {
            g.box_checked()
        } else {
            g.box_unchecked()
        };
        let text = format!(
            "{} {:<20} {}",
            mark,
            truncate_width(&entry.label, 20),
            truncate_width(&entry.detail, inner_w.saturating_sub(28))
        );
        let style = if focused {
            theme::selected()
        } else if entry.checked {
            theme::ok()
        } else {
            theme::base()
        };
        lines.push(Line::from(Span::styled(
            truncate_width(&text, inner_w),
            style,
        )));
    }
    for (i, _) in entries
        .iter()
        .enumerate()
        .skip(offset)
        .take(visible)
        .enumerate()
    {
        let y = inner.y + i as u16;
        if i < list_h as usize {
            app.hitmap.add(
                Rect::new(content_rect.x, y, content_rect.width, 1),
                HitAction::ChecklistRow(offset + i),
            );
        }
    }
    app.hitmap
        .add_scroll(content_rect, ScrollArea::ChecklistList);
    frame.render_widget(
        Paragraph::new(on_panel_lines(lines)).style(theme::panel()),
        content_rect,
    );
    if let Some(track) = track {
        draw_panel_scrollbar(
            frame,
            track,
            app.glyphs,
            offset,
            entries.len(),
            content_rect.height as usize,
        );
    }
    if let Some(entry) = entries.get(modal.cursor) {
        let desc_y = inner.y + inner.height.saturating_sub(3);
        let desc = format!("{} — {}", entry.label, entry.desc);
        let desc_w = inner.width.saturating_sub(1) as usize;
        frame.render_widget(
            Paragraph::new(on_panel_line(Line::from(Span::styled(
                truncate_width(&desc, desc_w),
                theme::bold(),
            ))))
            .style(theme::panel()),
            Rect::new(inner.x, desc_y, inner.width, 1),
        );
    }
    let hint = Rect::new(
        inner.x,
        inner.y + inner.height.saturating_sub(1),
        inner.width,
        1,
    );
    let hint_text = "[Esc] Close";
    register_hint_buttons(
        app,
        inner,
        inner.height.saturating_sub(1) as usize,
        hint_text,
        &[("[Esc] Close", "Esc")],
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hint_text,
            theme::on_panel(theme::dim()),
        )))
        .style(theme::panel()),
        hint,
    );
}

fn render_service_wizard(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::ServiceWizardModal,
) {
    use crate::tui::app::ServiceWizardModal;

    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(60), area.width.min(110));
    let height = area.height.saturating_sub(4).max(12);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let inner = draw_modal_block(frame, modal_rect, "New systemd Service", app);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let layout = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let wide = layout[0].width >= 84;
    let mut preview_area = None;
    let fields_area;
    if wide {
        let panes = Layout::horizontal([
            Constraint::Length(42),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .spacing(1)
        .split(layout[0]);
        fields_area = panes[0];
        preview_area = Some(panes[2]);
        let divider: Vec<Line> = (0..panes[1].height)
            .map(|_| Line::from(Span::styled("│", theme::on_panel(theme::dim()))))
            .collect();
        frame.render_widget(Paragraph::new(divider).style(theme::panel()), panes[1]);
    } else {
        fields_area = layout[0];
    }
    let left_w = fields_area.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    let mut rows: Vec<(usize, u16, u16)> = Vec::new();
    for idx in 0..ServiceWizardModal::field_count() {
        let selected = idx == modal.selected;
        let label = ServiceWizardModal::field_label(idx);
        let start = lines.len() as u16;
        if selected {
            if let Some(input) = modal.editing.as_ref() {
                let vis =
                    input.visible_lines(left_w.saturating_sub(display_width(label) + 2), false);
                let mut spans = vec![Span::styled(format!("{}: ", label), theme::accent())];
                if let Some(v) = vis.first() {
                    spans.push(Span::styled(v.before.clone(), theme::bold()));
                    spans.push(Span::styled(
                        v.cursor.clone(),
                        Style::default()
                            .fg(theme::BG)
                            .bg(theme::ACCENT)
                            .add_modifier(ratatui::style::Modifier::BOLD),
                    ));
                    spans.push(Span::styled(v.after.clone(), theme::bold()));
                }
                lines.push(Line::from(spans));
                rows.push((idx, start, lines.len() as u16 - start));
                continue;
            }
        }
        let mut value = modal.value(idx);
        if idx == 7 {
            value = format!(
                "{} {}",
                if modal.enable_now {
                    app.glyphs.box_checked()
                } else {
                    app.glyphs.box_unchecked()
                },
                if modal.enable_now {
                    "enabled"
                } else {
                    "disabled"
                }
            );
        } else if value.trim().is_empty() {
            value = match idx {
                0 | 2 => "(required)",
                1 | 3 | 4 | 6 => "(optional)",
                _ => "",
            }
            .to_string();
        }
        let row = if selected {
            crate::tui::widgets::value_lines_selected(label, &value, left_w)
        } else {
            crate::tui::widgets::value_lines(label, &value, left_w)
        };
        lines.extend(row);
        rows.push((idx, start, lines.len() as u16 - start));
    }
    if let Some(err) = &modal.error {
        lines.push(Line::from(Span::styled(err.clone(), theme::err())));
    }
    frame.render_widget(
        Paragraph::new(on_panel_lines(lines)).style(theme::panel()),
        fields_area,
    );
    for (idx, y, h) in rows {
        if y < fields_area.height {
            app.hitmap.add(
                Rect::new(fields_area.x, fields_area.y + y, fields_area.width, h),
                HitAction::WizardRow(idx),
            );
        }
    }
    if let Some(preview_area) = preview_area {
        let chunks =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(preview_area);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Unit preview",
                theme::on_panel(theme::bold()),
            )))
            .style(theme::panel()),
            chunks[0],
        );
        let unit = crate::services::render_unit_file(&modal.spec());
        let mut preview: Vec<Line> = Vec::new();
        for raw in unit.lines() {
            for part in wrap_text(raw, chunks[1].width as usize) {
                preview.push(Line::from(Span::styled(part, theme::base())));
            }
        }
        frame.render_widget(
            Paragraph::new(on_panel_lines(preview)).style(theme::panel()),
            chunks[1],
        );
    }
    let (hint, buttons): (&str, [(&str, HitAction); 2]) = if modal.editing.is_some() {
        (
            "[Enter] Apply    [Esc] Done",
            [
                ("[Enter] Apply", HitAction::FooterKey("Enter".to_string())),
                ("[Esc] Done", HitAction::FooterKey("Esc".to_string())),
            ],
        )
    } else {
        (
            "[c] Create    [Esc] Cancel",
            [
                ("[c] Create", HitAction::WizardCreate),
                ("[Esc] Cancel", HitAction::FooterKey("Esc".to_string())),
            ],
        )
    };
    let hint_y = inner.y + inner.height - 1;
    for (label, action) in buttons {
        if let Some(pos) = hint.find(label) {
            app.hitmap.add(
                Rect::new(
                    inner.x + display_width(&hint[..pos]) as u16,
                    hint_y,
                    display_width(label) as u16,
                    1,
                ),
                action,
            );
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hint,
            theme::on_panel(theme::accent()),
        )))
        .style(theme::panel()),
        Rect::new(inner.x, hint_y, inner.width, 1),
    );
}

fn render_wg_interface_wizard(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::WgInterfaceWizardModal,
) {
    use crate::tui::app::WgInterfaceWizardModal;

    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(60), area.width.min(110));
    let height = area.height.saturating_sub(4).max(15);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let title = if modal.editing_existing {
        "Edit WireGuard Interface"
    } else {
        "New WireGuard Interface"
    };
    let inner = draw_modal_block(frame, modal_rect, title, app);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let layout = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let wide = layout[0].width >= 86;
    let mut preview_area = None;
    let fields_area;
    if wide {
        let panes = Layout::horizontal([
            Constraint::Length(44),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .spacing(1)
        .split(layout[0]);
        fields_area = panes[0];
        preview_area = Some(panes[2]);
        let divider: Vec<Line> = (0..panes[1].height)
            .map(|_| Line::from(Span::styled("│", theme::on_panel(theme::dim()))))
            .collect();
        frame.render_widget(Paragraph::new(divider).style(theme::panel()), panes[1]);
    } else {
        fields_area = layout[0];
    }
    let left_w = fields_area.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    let mut rows: Vec<(usize, u16, u16)> = Vec::new();
    for idx in 0..WgInterfaceWizardModal::field_count() {
        let selected = idx == modal.selected;
        let label = WgInterfaceWizardModal::field_label(idx);
        let start = lines.len() as u16;
        if selected {
            if let Some(input) = modal.editing.as_ref() {
                let vis =
                    input.visible_lines(left_w.saturating_sub(display_width(label) + 2), false);
                let mut spans = vec![Span::styled(format!("{}: ", label), theme::accent())];
                if let Some(v) = vis.first() {
                    spans.push(Span::styled(v.before.clone(), theme::bold()));
                    spans.push(Span::styled(
                        v.cursor.clone(),
                        Style::default()
                            .fg(theme::BG)
                            .bg(theme::ACCENT)
                            .add_modifier(ratatui::style::Modifier::BOLD),
                    ));
                    spans.push(Span::styled(v.after.clone(), theme::bold()));
                }
                lines.push(Line::from(spans));
                rows.push((idx, start, lines.len() as u16 - start));
                continue;
            }
        }
        let mut value = modal.value(idx);
        if idx == 11 || idx == 12 {
            let checked = if idx == 11 {
                modal.save_config
            } else {
                modal.enable_start
            };
            value = format!(
                "{} {}",
                if checked {
                    app.glyphs.box_checked()
                } else {
                    app.glyphs.box_unchecked()
                },
                if checked { "enabled" } else { "disabled" }
            );
        } else if idx == 3 {
            value = if modal.private_key.trim().is_empty() {
                "(auto-generate — press g or Enter to paste)".to_string()
            } else {
                "(set — press Enter to replace)".to_string()
            };
        } else if idx == 0 && modal.editing_existing {
            value = format!("{} (read-only)", modal.name);
        } else if value.trim().is_empty() {
            value = match idx {
                1 => "(required)",
                4..=10 => "(optional)",
                _ => "",
            }
            .to_string();
        }
        let row = if selected {
            crate::tui::widgets::value_lines_selected(label, &value, left_w)
        } else {
            crate::tui::widgets::value_lines(label, &value, left_w)
        };
        lines.extend(row);
        rows.push((idx, start, lines.len() as u16 - start));
    }
    if let Some(err) = &modal.error {
        lines.push(Line::from(Span::styled(err.clone(), theme::err())));
    }
    frame.render_widget(
        Paragraph::new(on_panel_lines(lines)).style(theme::panel()),
        fields_area,
    );
    for (idx, y, h) in rows {
        if y < fields_area.height {
            app.hitmap.add(
                Rect::new(fields_area.x, fields_area.y + y, fields_area.width, h),
                HitAction::WgIfaceWizardRow(idx),
            );
        }
    }
    if let Some(preview_area) = preview_area {
        let chunks =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(preview_area);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Config preview (redacted)",
                theme::on_panel(theme::bold()),
            )))
            .style(theme::panel()),
            chunks[0],
        );
        let cfg = modal.to_config();
        let text = crate::vpn::render_wg_config_redacted(&cfg);
        let mut preview: Vec<Line> = Vec::new();
        for raw in text.lines() {
            for part in wrap_text(raw, chunks[1].width as usize) {
                preview.push(Line::from(Span::styled(part, theme::base())));
            }
        }
        frame.render_widget(
            Paragraph::new(on_panel_lines(preview)).style(theme::panel()),
            chunks[1],
        );
    }
    let hint_y = inner.y + inner.height - 1;
    let (hint, buttons): (&str, Vec<(&str, HitAction)>) = if modal.editing.is_some() {
        (
            "[Enter] Apply    [Esc] Done",
            vec![
                ("[Enter] Apply", HitAction::FooterKey("Enter".to_string())),
                ("[Esc] Done", HitAction::FooterKey("Esc".to_string())),
            ],
        )
    } else {
        (
            "[g] Generate keypair    [c] Save    [Esc] Cancel",
            vec![
                (
                    "[g] Generate keypair",
                    HitAction::FooterKey("g".to_string()),
                ),
                ("[c] Save", HitAction::WgIfaceWizardSave),
                ("[Esc] Cancel", HitAction::FooterKey("Esc".to_string())),
            ],
        )
    };
    for (label, action) in buttons {
        if let Some(pos) = hint.find(label) {
            let x = inner.x + display_width(&hint[..pos]) as u16;
            let w = display_width(label) as u16;
            if w > 0 && x.saturating_add(w) <= inner.x.saturating_add(inner.width) {
                app.hitmap.add(Rect::new(x, hint_y, w, 1), action);
            }
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hint,
            theme::on_panel(theme::accent()),
        )))
        .style(theme::panel()),
        Rect::new(inner.x, hint_y, inner.width, 1),
    );
}

fn render_wg_peer_wizard(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::WgPeerWizardModal,
) {
    use crate::tui::app::WgPeerWizardModal;

    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(60), area.width.min(110));
    let height = area.height.saturating_sub(4).max(13);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let title = if modal.original_pubkey.is_some() {
        "Edit WireGuard Peer"
    } else {
        "Add WireGuard Peer"
    };
    let inner = draw_modal_block(frame, modal_rect, title, app);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let layout = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).split(inner);
    let wide = layout[0].width >= 86;
    let mut preview_area = None;
    let fields_area;
    if wide {
        let panes = Layout::horizontal([
            Constraint::Length(44),
            Constraint::Length(1),
            Constraint::Min(0),
        ])
        .spacing(1)
        .split(layout[0]);
        fields_area = panes[0];
        preview_area = Some(panes[2]);
        let divider: Vec<Line> = (0..panes[1].height)
            .map(|_| Line::from(Span::styled("│", theme::on_panel(theme::dim()))))
            .collect();
        frame.render_widget(Paragraph::new(divider).style(theme::panel()), panes[1]);
    } else {
        fields_area = layout[0];
    }
    let left_w = fields_area.width as usize;
    let mut lines: Vec<Line> = Vec::new();
    let mut rows: Vec<(usize, u16, u16)> = Vec::new();
    for idx in 0..WgPeerWizardModal::field_count() {
        let selected = idx == modal.selected;
        let label = WgPeerWizardModal::field_label(idx);
        let start = lines.len() as u16;
        if selected {
            if let Some(input) = modal.editing.as_ref() {
                let vis =
                    input.visible_lines(left_w.saturating_sub(display_width(label) + 2), false);
                let mut spans = vec![Span::styled(format!("{}: ", label), theme::accent())];
                if let Some(v) = vis.first() {
                    spans.push(Span::styled(v.before.clone(), theme::bold()));
                    spans.push(Span::styled(
                        v.cursor.clone(),
                        Style::default()
                            .fg(theme::BG)
                            .bg(theme::ACCENT)
                            .add_modifier(ratatui::style::Modifier::BOLD),
                    ));
                    spans.push(Span::styled(v.after.clone(), theme::bold()));
                }
                lines.push(Line::from(spans));
                rows.push((idx, start, lines.len() as u16 - start));
                continue;
            }
        }
        let mut value = modal.value(idx);
        if idx == 0 && modal.interfaces.len() > 1 {
            value = format!("{} (Enter to cycle)", modal.interface());
        } else if idx == 2 && modal.public_key.trim().is_empty() {
            value = "(required — press g to generate a client keypair)".to_string();
        } else if idx == 3 && modal.preshared_key.trim().is_empty() {
            value = "(optional — press p to generate a PSK)".to_string();
        } else if idx == 3 {
            value = "(set — press Enter to replace)".to_string();
        } else if value.trim().is_empty() {
            value = match idx {
                1 | 5 => "(optional)",
                4 => "(required — e.g. 10.8.0.2/32)",
                6 => "25",
                _ => "",
            }
            .to_string();
        }
        let row = if selected {
            crate::tui::widgets::value_lines_selected(label, &value, left_w)
        } else {
            crate::tui::widgets::value_lines(label, &value, left_w)
        };
        lines.extend(row);
        rows.push((idx, start, lines.len() as u16 - start));
    }
    if let Some(err) = &modal.error {
        lines.push(Line::from(Span::styled(err.clone(), theme::err())));
    }
    frame.render_widget(
        Paragraph::new(on_panel_lines(lines)).style(theme::panel()),
        fields_area,
    );
    for (idx, y, h) in rows {
        if y < fields_area.height {
            app.hitmap.add(
                Rect::new(fields_area.x, fields_area.y + y, fields_area.width, h),
                HitAction::WgPeerWizardRow(idx),
            );
        }
    }
    if let Some(preview_area) = preview_area {
        let chunks =
            Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).split(preview_area);
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "Config preview (redacted)",
                theme::on_panel(theme::bold()),
            )))
            .style(theme::panel()),
            chunks[0],
        );
        let mut cfg = crate::vpn::WgInterfaceConfig {
            name: modal.interface(),
            ..Default::default()
        };
        let peer = modal.to_peer();
        if !peer.public_key.is_empty() || !peer.allowed_ips.is_empty() {
            cfg.peers.push(peer);
        }
        let text = crate::vpn::render_wg_config_redacted(&cfg);
        let mut preview: Vec<Line> = Vec::new();
        for raw in text.lines() {
            for part in wrap_text(raw, chunks[1].width as usize) {
                preview.push(Line::from(Span::styled(part, theme::base())));
            }
        }
        frame.render_widget(
            Paragraph::new(on_panel_lines(preview)).style(theme::panel()),
            chunks[1],
        );
    }
    let hint_y = inner.y + inner.height - 1;
    let (hint, buttons): (&str, Vec<(&str, HitAction)>) = if modal.editing.is_some() {
        (
            "[Enter] Apply    [Esc] Done",
            vec![
                ("[Enter] Apply", HitAction::FooterKey("Enter".to_string())),
                ("[Esc] Done", HitAction::FooterKey("Esc".to_string())),
            ],
        )
    } else {
        (
            "[g] Gen key  [p] Gen PSK  [c] Save  [Esc] Cancel",
            vec![
                ("[g] Gen key", HitAction::FooterKey("g".to_string())),
                ("[p] Gen PSK", HitAction::FooterKey("p".to_string())),
                ("[c] Save", HitAction::WgPeerWizardSave),
                ("[Esc] Cancel", HitAction::FooterKey("Esc".to_string())),
            ],
        )
    };
    for (label, action) in buttons {
        if let Some(pos) = hint.find(label) {
            let x = inner.x + display_width(&hint[..pos]) as u16;
            let w = display_width(label) as u16;
            if w > 0 && x.saturating_add(w) <= inner.x.saturating_add(inner.width) {
                app.hitmap.add(Rect::new(x, hint_y, w, 1), action);
            }
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hint,
            theme::on_panel(theme::accent()),
        )))
        .style(theme::panel()),
        Rect::new(inner.x, hint_y, inner.width, 1),
    );
}

fn render_picker(frame: &mut Frame, area: Rect, app: &mut App, modal: &PickerModal) {
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(50), area.width.min(88));
    let height = (modal.items.len() as u16 + 5)
        .min(area.height.saturating_sub(4))
        .max(9);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let inner = draw_modal_block(frame, modal_rect, &modal.title, app);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let view = inner.height.saturating_sub(1) as usize;
    let g = app.glyphs;
    let build_all = |width: usize| -> (Vec<Line<'static>>, Vec<(usize, usize, usize)>) {
        let mut all: Vec<Line> = Vec::new();
        let mut spans_meta: Vec<(usize, usize, usize)> = Vec::new();
        for (idx, item) in modal.items.iter().enumerate() {
            let focused = idx == modal.selected;
            let mark = match modal.action {
                PickerAction::Groups => {
                    if modal.checked.get(idx).copied().unwrap_or(false) {
                        g.box_checked()
                    } else {
                        g.box_unchecked()
                    }
                }
                PickerAction::Shell | PickerAction::Sudo => {
                    if focused {
                        g.radio_selected()
                    } else {
                        g.radio_unselected()
                    }
                }
                PickerAction::Keys => {
                    if focused {
                        "›"
                    } else {
                        " "
                    }
                }
            };
            let prefix = format!("{} ", mark);
            let prefix_w = crate::tui::widgets::display_width(&prefix);
            let style = if focused {
                theme::selected()
            } else {
                theme::base()
            };
            let start = all.len();
            for (i, chunk) in wrap_text(item, width.saturating_sub(prefix_w).max(1))
                .into_iter()
                .enumerate()
            {
                let text = if i == 0 {
                    format!("{}{}", prefix, chunk)
                } else {
                    format!("{}{}", " ".repeat(prefix_w), chunk)
                };
                all.push(Line::from(Span::styled(text, style)));
            }
            spans_meta.push((idx, start, all.len() - start));
        }
        if modal.items.is_empty() {
            all.push(Line::from(Span::styled(
                match modal.action {
                    PickerAction::Keys => "No keys yet.",
                    _ => "No entries available.",
                },
                theme::muted(),
            )));
        }
        (all, spans_meta)
    };
    let (mut all, mut spans_meta) = build_all(inner.width as usize);
    let body = Rect::new(inner.x, inner.y, inner.width, view as u16);
    let (mut content_rect, mut track) = split_scrollbar(body, all.len(), view);
    if track.is_some() && content_rect.width > 0 {
        (all, spans_meta) = build_all(content_rect.width as usize);
        (content_rect, track) = split_scrollbar(body, all.len(), view);
    }
    let max_scroll = all.len().saturating_sub(view);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.scroll_max.insert(ScrollArea::PickerList, max_scroll);
    app.hitmap.add_scroll(content_rect, ScrollArea::PickerList);
    let (sel_start, sel_h) = spans_meta
        .iter()
        .find(|(idx, _, _)| *idx == modal.selected)
        .map(|(_, start, h)| (*start, *h))
        .unwrap_or((0, 1));
    let start = if sel_h >= view {
        sel_start
    } else {
        (sel_start + sel_h).saturating_sub(view).min(max_scroll)
    };
    for (idx, entry_start, h) in spans_meta {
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
                HitAction::PickerRow(idx),
            );
        }
    }
    let total = all.len();
    let visible: Vec<Line> = all.into_iter().skip(start).take(view).collect();
    frame.render_widget(
        Paragraph::new(on_panel_lines(visible)).style(theme::panel()),
        content_rect,
    );
    if let Some(track) = track {
        draw_panel_scrollbar(
            frame,
            track,
            app.glyphs,
            start,
            total,
            content_rect.height as usize,
        );
    }
    let hint = match modal.action {
        PickerAction::Groups => "[a] All  [n] None  [Enter] Apply  [Esc] Cancel",
        PickerAction::Keys => "[a] Add  [d] Remove  [Esc] Close",
        _ => "[Enter] Apply    [Esc] Cancel",
    };
    register_hint_buttons(
        app,
        inner,
        inner.height as usize - 1,
        hint,
        match modal.action {
            PickerAction::Groups => &[
                ("[a] All", "a"),
                ("[n] None", "n"),
                ("[Enter] Apply", "Enter"),
                ("[Esc] Cancel", "Esc"),
            ],
            PickerAction::Keys => &[
                ("[a] Add", "a"),
                ("[d] Remove", "d"),
                ("[Esc] Close", "Esc"),
            ],
            _ => &[("[Enter] Apply", "Enter"), ("[Esc] Cancel", "Esc")],
        },
    );
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hint,
            theme::on_panel(theme::dim()),
        )))
        .style(theme::panel()),
        Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
    );
}

fn render_commands(
    frame: &mut Frame,
    area: Rect,
    app: &mut App,
    modal: &crate::tui::app::CommandModal,
) {
    let filtered = modal.filtered();
    let width = area
        .width
        .saturating_sub(8)
        .clamp(area.width.min(56), area.width.min(92));
    let height = (filtered.len() as u16 + 6)
        .min(area.height.saturating_sub(4))
        .max(10);
    let modal_rect = centered_rect(area, width.min(area.width), height.min(area.height));
    let inner = draw_modal_block(frame, modal_rect, "Command Palette — Ctrl+K", app);
    let inner_w = inner.width.saturating_sub(2).max(1) as usize;
    if inner.height == 0 {
        return;
    }
    // Query header row + divider.
    let query_w = inner_w.saturating_sub(2).max(4);
    let vis = modal.query.visible_lines(query_w, false);
    if let Some(line) = vis.first() {
        let mut spans = vec![Span::styled("> ", theme::accent())];
        spans.push(Span::styled(line.before.clone(), theme::bold()));
        spans.push(Span::styled(
            line.cursor.clone(),
            Style::default()
                .fg(theme::BG)
                .bg(theme::ACCENT)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(line.after.clone(), theme::bold()));
        frame.render_widget(
            Paragraph::new(on_panel_line(Line::from(spans))).style(theme::panel()),
            Rect::new(inner.x, inner.y, inner.width, 1),
        );
    }
    if inner.height >= 2 {
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                "─".repeat(inner.width as usize),
                theme::on_panel(theme::border()),
            )))
            .style(theme::panel()),
            Rect::new(inner.x, inner.y + 1, inner.width, 1),
        );
    }
    let list_top = inner.y.saturating_add(2);
    let hint_y = inner.y + inner.height - 1;
    let list_h = hint_y.saturating_sub(list_top);
    let list_area = Rect::new(inner.x, list_top, inner.width, list_h);
    let visible = list_h as usize;
    let max_scroll = filtered.len().saturating_sub(visible);
    app.scroll_max.insert(ScrollArea::Modal, max_scroll);
    app.scroll_max.insert(ScrollArea::CommandList, max_scroll);
    let offset = if modal.selected >= visible && visible > 0 {
        modal.selected + 1 - visible
    } else {
        0
    }
    .min(max_scroll);
    let (content_rect, track) = split_scrollbar(list_area, filtered.len(), visible);
    app.hitmap.add_scroll(content_rect, ScrollArea::CommandList);
    let mut lines: Vec<Line> = Vec::new();
    let mut hit_rows = Vec::new();
    for (idx, cmd) in filtered.iter().enumerate().skip(offset).take(visible) {
        let selected = idx == modal.selected;
        let style = if selected {
            theme::selected()
        } else {
            theme::base()
        };
        let text = format!(
            "{:<38} {:<10} {}",
            truncate_width(&cmd.label(), 38),
            cmd.hint(),
            truncate_width(cmd.desc(), inner_w.saturating_sub(52))
        );
        lines.push(Line::from(Span::styled(
            truncate_width(&text, content_rect.width.saturating_sub(1) as usize),
            style,
        )));
        hit_rows.push((idx, lines.len() - 1));
    }
    if filtered.is_empty() {
        lines.push(Line::from(Span::styled(
            " No matching commands",
            theme::muted(),
        )));
    }
    frame.render_widget(
        Paragraph::new(on_panel_lines(lines)).style(theme::panel()),
        content_rect,
    );
    if let Some(track) = track {
        draw_panel_scrollbar(frame, track, app.glyphs, offset, filtered.len(), visible);
    }
    let hint = "[Enter] Run    [Esc] Close";
    register_hint_buttons(
        app,
        inner,
        inner.height.saturating_sub(1) as usize,
        hint,
        &[("[Enter] Run", "Enter"), ("[Esc] Close", "Esc")],
    );
    for (idx, line_y) in hit_rows {
        if (line_y as u16) < content_rect.height {
            app.hitmap.add(
                Rect::new(
                    content_rect.x,
                    content_rect.y + line_y as u16,
                    content_rect.width,
                    1,
                ),
                HitAction::CommandRow(idx),
            );
        }
    }
    frame.render_widget(
        Paragraph::new(Line::from(Span::styled(
            hint,
            theme::on_panel(theme::dim()),
        )))
        .style(theme::panel()),
        Rect::new(inner.x, hint_y, inner.width, 1),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::{Command, NavFocus};
    use crate::tui::glyphs::Glyphs;
    use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    fn test_app() -> App {
        let ctx = crate::sys::Ctx::new(crate::config::Settings::default(), false, true, false);
        App::new(
            ctx,
            crate::tui::TuiOptions {
                dry_run: true,
                verbose: false,
                no_state: true,
                state_loaded: false,
                config_set_proxy_url: false,
            },
        )
    }

    fn line_text(line: &Line) -> String {
        line.spans
            .iter()
            .map(|s| s.content.as_ref())
            .collect::<String>()
    }

    fn line_width(line: &Line) -> usize {
        line.spans
            .iter()
            .map(|s| display_width(s.content.as_ref()))
            .sum()
    }

    #[test]
    fn display_width_handles_wide_glyphs() {
        assert_eq!(display_width("abc"), 3);
        assert!(display_width("🔥 temper") > "🔥 temper".chars().count());
        assert_eq!(truncate_width("abcdef", 4), "abc…");
    }

    #[test]
    fn value_rows_are_label_then_value_at_fixed_width() {
        for width in [20usize, 40, 80] {
            let line = value_line("Hostname", "web-01", width);
            assert_eq!(line_width(&line), width);
            let text = line_text(&line);
            assert!(text.starts_with("Hostname"), "{text}");
            assert!(text.ends_with("web-01"), "{text}");
            assert!(text.contains('─'), "{text}");
        }
        // An over-long label/value pair truncates inside the row.
        let long = "x".repeat(100);
        let line = value_line("Very long label that does not fit", &long, 20);
        assert_eq!(line_width(&line), 20);
    }

    #[test]
    fn styled_value_lines_fill_width_and_pad_selected_rows() {
        // Single line: full-width leader, exactly `width`.
        let line = styled_value_lines(
            "Status",
            vec![Span::styled("active".to_string(), theme::ok())],
            40,
            false,
        )
        .remove(0);
        assert_eq!(line_width(&line), 40);
        let text = line_text(&line);
        assert!(text.starts_with("Status"), "{text}");
        assert!(text.ends_with("active"), "{text}");
        assert!(text.contains('─'), "{text}");

        // Selected single line: one full-width SELECT_BG pill.
        let line = styled_value_lines(
            "Status",
            vec![Span::styled("active".to_string(), theme::ok())],
            40,
            true,
        )
        .remove(0);
        assert_eq!(line_width(&line), 40);
        assert!(line
            .spans
            .iter()
            .all(|span| span.style.bg == Some(theme::SELECT_BG)));

        // Selected wrapped rows: every continuation is padded to `width`.
        let lines = styled_value_lines(
            "Long",
            vec![Span::styled("y".repeat(120), theme::base())],
            32,
            true,
        );
        assert!(lines.len() > 1, "{lines:?}");
        for line in &lines {
            assert_eq!(line_width(line), 32);
            assert!(line
                .spans
                .iter()
                .all(|span| span.style.bg == Some(theme::SELECT_BG)));
        }
    }

    #[test]
    fn sidebar_tree_uses_indented_connectors() {
        let g = Glyphs { utf8: true };
        assert_eq!(sidebar_child_prefix(g, false), "  ├─ ");
        assert_eq!(sidebar_child_prefix(g, true), "  └─ ");
    }

    #[test]
    fn keyboard_first_flow_opens_sections_and_esc_returns() {
        let mut app = test_app();
        // Startup focus is the sidebar, so ↑/↓ work immediately.
        assert_eq!(app.nav_focus, NavFocus::Sidebar);
        let rows = app.sidebar_rows();
        assert!(
            matches!(
                rows[app.sidebar_cursor],
                (false, _, Some(Section::Dashboard))
            ),
            "cursor starts on Dashboard"
        );
        app.handle_key(KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.section, Section::Diagnostics);
        assert_eq!(app.nav_focus, NavFocus::Content);
        // ← at the left edge of a single-pane view also returns to the sidebar.
        app.handle_key(KeyEvent::new(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(app.nav_focus, NavFocus::Sidebar);
        // Esc walks back to the sidebar and must not quit.
        app.handle_key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.nav_focus, NavFocus::Content);
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.nav_focus, NavFocus::Sidebar);
        assert!(!app.should_quit);
        app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE));
        assert!(app.should_quit);
    }

    #[test]
    fn sidebar_groups_collapse_and_expand_from_the_keyboard() {
        let mut app = test_app();
        app.sidebar_cursor = 0;
        let before = app.sidebar_rows().len();
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert!(app.sidebar_rows().len() < before);
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        assert_eq!(app.sidebar_rows().len(), before);
    }

    #[test]
    fn about_is_reachable_without_a_sidebar_group() {
        let mut app = test_app();
        app.handle_key(KeyEvent::new(KeyCode::F(1), KeyModifiers::NONE));
        assert_eq!(app.section, Section::About);
        app.switch_section(Section::Dashboard);
        app.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
        assert_eq!(app.section, Section::About);
        assert!(Command::ALL.contains(&Command::Section(Section::About)));
    }

    #[test]
    fn single_view_sections_hide_the_subtab_bar() {
        let mut app = test_app();
        for section in [
            Section::Dashboard,
            Section::Setup,
            Section::Services,
            Section::Firewall,
            Section::Host,
            Section::Revert,
            Section::Audit,
            Section::About,
            Section::Logs,
        ] {
            app.switch_section(section);
            assert_eq!(subtabs_height(&app), 0, "{:?}", section);
        }
        for section in [
            Section::Diagnostics,
            Section::Storage,
            Section::Cron,
            Section::Ports,
            Section::DnsHosts,
            Section::State,
            Section::Containers,
            Section::Packages,
            Section::Kernel,
            Section::Interfaces,
            Section::Ssh,
            Section::Fail2ban,
            Section::Vpn,
        ] {
            app.switch_section(section);
            assert_eq!(subtabs_height(&app), 3, "{:?}", section);
        }
        app.switch_section(Section::Dashboard);
        assert_eq!(subtabs_height(&app), 0);
    }

    #[test]
    fn packages_and_kernel_sit_in_system_with_three_subtabs() {
        let mut app = test_app();
        let system = crate::tui::app::SIDEBAR_GROUPS
            .iter()
            .find(|(title, _)| *title == "SYSTEM")
            .unwrap()
            .1;
        let host_pos = system.iter().position(|s| *s == Section::Host).unwrap();
        let pk_pos = system.iter().position(|s| *s == Section::Packages).unwrap();
        assert_eq!(pk_pos, host_pos + 1);
        let ctr_pos = system
            .iter()
            .position(|s| *s == Section::Containers)
            .unwrap();
        let kn_pos = system.iter().position(|s| *s == Section::Kernel).unwrap();
        assert_eq!(kn_pos, ctr_pos + 1);
        for section in [Section::Packages, Section::Kernel] {
            assert!(display_width(section.title()) <= 11, "{:?}", section);
            assert_eq!(section.group(), "SYSTEM", "{:?}", section);
        }
        assert_eq!(Section::Packages.short(), "Pk");
        assert_eq!(Section::Kernel.short(), "Kn");
        app.switch_section(Section::Packages);
        assert_eq!(subtabs_height(&app), 3);
        let labels: Vec<String> = subtab_specs(&app)
            .into_iter()
            .map(|spec| spec.label)
            .collect();
        assert_eq!(labels, vec!["Updates", "Installed", "Repos"]);
        app.switch_section(Section::Kernel);
        assert_eq!(subtabs_height(&app), 3);
        let labels: Vec<String> = subtab_specs(&app)
            .into_iter()
            .map(|spec| spec.label)
            .collect();
        assert_eq!(labels, vec!["Sysctl", "Modules", "Tuned & Limits"]);
    }

    #[test]
    fn storage_has_four_subtabs_and_files_is_gone() {
        let mut app = test_app();
        let system = crate::tui::app::SIDEBAR_GROUPS
            .iter()
            .find(|(title, _)| *title == "SYSTEM")
            .unwrap()
            .1;
        let st_pos = system.iter().position(|s| *s == Section::Storage).unwrap();
        let sv_pos = system.iter().position(|s| *s == Section::Services).unwrap();
        assert_eq!(sv_pos, st_pos + 1);
        assert_eq!(Section::from_id("files"), None);
        app.switch_section(Section::Storage);
        assert_eq!(subtabs_height(&app), 3);
        let labels: Vec<String> = subtab_specs(&app)
            .into_iter()
            .map(|spec| spec.label)
            .collect();
        assert_eq!(labels, vec!["Disks", "Mounts", "Swap", "Cleanup"]);
    }

    #[test]
    fn interfaces_has_three_subtabs() {
        let mut app = test_app();
        app.switch_section(Section::Interfaces);
        assert_eq!(subtabs_height(&app), 3);
        let labels: Vec<String> = subtab_specs(&app)
            .into_iter()
            .map(|spec| spec.label)
            .collect();
        assert_eq!(labels, vec!["Interfaces", "Routes", "ARP"]);
    }

    #[test]
    fn cron_and_ssh_have_two_subtabs_each() {
        let mut app = test_app();
        app.switch_section(Section::Cron);
        assert_eq!(subtabs_height(&app), 3);
        let labels: Vec<String> = subtab_specs(&app)
            .into_iter()
            .map(|spec| spec.label)
            .collect();
        assert_eq!(labels, vec!["Cron", "Timers"]);
        app.switch_section(Section::Ssh);
        assert_eq!(subtabs_height(&app), 3);
        let labels: Vec<String> = subtab_specs(&app)
            .into_iter()
            .map(|spec| spec.label)
            .collect();
        assert_eq!(labels, vec!["Config", "Logins"]);
    }

    #[test]
    fn containers_has_four_subtabs_and_fail2ban_sits_in_security() {
        let mut app = test_app();
        app.switch_section(Section::Containers);
        assert_eq!(subtabs_height(&app), 3);
        let labels: Vec<String> = subtab_specs(&app)
            .into_iter()
            .map(|spec| spec.label)
            .collect();
        assert_eq!(labels, vec!["Stacks", "Containers", "Images", "Runtime"]);
        let system = crate::tui::app::SIDEBAR_GROUPS
            .iter()
            .find(|(title, _)| *title == "SYSTEM")
            .unwrap()
            .1;
        assert!(system.contains(&Section::Containers));
        assert!(display_width(Section::Fail2ban.title()) <= 11);
        let security = crate::tui::app::SIDEBAR_GROUPS
            .iter()
            .find(|(title, _)| *title == "SECURITY")
            .unwrap()
            .1;
        let pos = security
            .iter()
            .position(|s| *s == Section::Fail2ban)
            .unwrap();
        assert_eq!(security[pos - 1], Section::Firewall);
    }

    #[test]
    fn telemetry_renders_uniform_bars_and_right_aligned_host() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let app = test_app();
        let backend = TestBackend::new(120, 1);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| {
                render_telemetry(f, f.area(), &app);
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row: String = buffer.content().iter().map(|c| c.symbol()).collect();
        assert!(row.contains("CPU ["), "{row}");
        assert!(row.contains("RAM ["), "{row}");
        assert!(row.contains("Disk ["), "{row}");
        let host = crate::sys::hostname();
        assert!(row.trim_end().ends_with(&host), "{row}");
        let os = app.env.os_short_label();
        assert!(row.contains(os.as_str()), "{row}");
        // Every cell shares one background: no dark-text/light-tail split.
        assert!(
            buffer.content().iter().all(|c| c.bg == theme::BG),
            "telemetry background must be uniform"
        );
    }

    #[test]
    fn sidebar_renders_tree_and_header_shows_about() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = test_app();
        let backend = TestBackend::new(90, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| {
                render_header(f, Rect::new(0, 0, 90, 3), &mut app);
            })
            .unwrap();
        let header: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(header.contains("[i] About"), "{header}");
        assert!(
            !header.contains('•'),
            "OS • hostname belongs in telemetry: {header}"
        );
        let os = app.env.os_short_label();
        assert!(!header.contains(os.as_str()), "{header}");
        // The header About entry is clickable through the hit map.
        let about_w = display_width("[i] About") as u16;
        let about_x = 2 + (90 - 4) - about_w;
        assert_eq!(app.hitmap.hit(about_x, 1), Some(&HitAction::ToggleAbout));

        terminal
            .draw(|f| {
                render_sidebar(f, f.area(), &mut app);
            })
            .unwrap();
        let sidebar: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(sidebar.contains("MONITOR"), "{sidebar}");
        assert!(sidebar.contains("▼ ◉ MONITOR"), "{sidebar}");
        assert!(sidebar.contains("├─ ◉ Dashboard"), "{sidebar}");
        assert!(sidebar.contains("├─"), "{sidebar}");
        assert!(sidebar.contains("└─"), "{sidebar}");
        assert!(sidebar.contains("⚙ SYSTEM"), "{sidebar}");
        assert!(!sidebar.contains("Navigation"), "{sidebar}");
    }

    #[test]
    fn sidebar_rows_include_all_sections_and_respect_collapse() {
        let app = test_app();
        let rows = app.sidebar_rows();
        assert_eq!(
            rows.iter().filter(|(g, _, _)| !*g).count(),
            crate::tui::app::sidebar_sections().len()
        );
        assert_eq!(crate::tui::app::SIDEBAR_GROUPS.len(), 5);
        assert!(!crate::tui::app::SIDEBAR_GROUPS
            .iter()
            .any(|(_, sections)| sections.contains(&Section::About)));
    }
    #[test]
    fn wrap_text_uses_display_width_and_loses_nothing() {
        let text = "alpha beta gamma delta-epsilon-zeta-eta-theta";
        let lines = wrap_text(text, 12);
        assert!(lines.len() > 1);
        for line in &lines {
            assert!(display_width(line) <= 12, "{line:?}");
        }
        let kept: String = lines.iter().flat_map(|l| l.chars()).collect();
        assert_eq!(kept, text);
        // Wide glyphs count as two cells.
        let wide = wrap_text("漢字漢字漢字", 4);
        assert!(wide.iter().all(|l| display_width(l) <= 4), "{wide:?}");
        // A long token with no spaces splits at char boundaries, not lost.
        let url = format!("https://example.com/{}", "a".repeat(80));
        let parts = wrap_text(&url, 20);
        assert!(parts.iter().all(|l| display_width(l) <= 20));
        assert_eq!(parts.concat(), url);
    }

    #[test]
    fn value_lines_wrap_without_ellipsis() {
        let value = format!("very-long-value-{}", "x".repeat(120));
        let lines = value_lines("Label", &value, 40);
        assert!(lines.len() > 1);
        let text: String = lines
            .iter()
            .flat_map(|l| l.spans.iter().map(|s| s.content.as_ref()))
            .collect();
        assert!(!text.contains('…'), "{text}");
        assert!(lines.iter().all(|l| line_width(l) <= 40));
        let kept: String = text
            .chars()
            .filter(|c| !c.is_whitespace() && *c != '─')
            .collect();
        let want: String = format!("Label{}", value)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert_eq!(kept, want);
        let selected = value_lines_selected("Label", &value, 40);
        assert!(selected
            .iter()
            .all(|l| l.spans.iter().all(|s| s.style.bg == Some(theme::SELECT_BG))));
    }

    #[test]
    fn modal_lines_use_one_panel_background() {
        let line = Line::from(vec![
            Span::styled("plain", theme::base()),
            Span::styled("active", theme::selected()),
            Span::styled("cursor", Style::default().bg(theme::ACCENT)),
        ]);
        let out = on_panel_line(line);
        assert_eq!(out.spans[0].style.bg, Some(theme::PANEL_BG));
        assert_eq!(out.spans[1].style.bg, Some(theme::SELECT_BG));
        assert_eq!(out.spans[2].style.bg, Some(theme::ACCENT));
    }

    #[test]
    fn modal_backdrop_clears_previous_view() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = test_app();
        let backend = TestBackend::new(80, 24);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| {
                f.render_widget(
                    Paragraph::new(Span::styled("LEAKING BACKGROUND TEXT", theme::base())),
                    f.area(),
                );
            })
            .unwrap();
        app.overlay = Some(Overlay::Help(crate::tui::app::HelpModal::default()));
        terminal
            .draw(|f| {
                render_overlay(f, f.area(), &mut app);
            })
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(!text.contains("LEAKING"), "{text}");
        assert!(text.contains("Keybindings Help"), "{text}");
        // Interior text rows sit on one seamless PANEL_BG surface.
        let width = terminal.backend().buffer().area.width as usize;
        let rows: Vec<Vec<&ratatui::buffer::Cell>> = terminal
            .backend()
            .buffer()
            .content()
            .chunks(width)
            .map(|r| r.iter().collect())
            .collect();
        let row = rows
            .iter()
            .find(|r| {
                r.iter()
                    .map(|c| c.symbol())
                    .collect::<String>()
                    .contains("GLOBAL")
            })
            .expect("help content row");
        assert!(
            row.iter()
                .filter(|c| c.symbol().chars().any(|ch| ch.is_alphanumeric()))
                .all(|c| c.bg == theme::PANEL_BG),
            "patchy modal background"
        );
    }

    #[test]
    fn input_modal_renders_concise_clickable_hint() {
        use ratatui::backend::TestBackend;
        use ratatui::Terminal;

        let mut app = test_app();
        app.overlay = Some(Overlay::Input(crate::tui::app::InputModal {
            title: "Edit value".into(),
            prompt: "Value".into(),
            input: crate::tui::widgets::input::TextInput::new("abc"),
            masked: false,
            multiline: false,
            key: "test".into(),
            env: None,
            default: None,
            hint: None,
        }));
        let backend = TestBackend::new(80, 20);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal
            .draw(|f| {
                render_overlay(f, f.area(), &mut app);
            })
            .unwrap();
        let text: String = terminal
            .backend()
            .buffer()
            .content()
            .iter()
            .map(|c| c.symbol())
            .collect();
        assert!(text.contains("[Enter] Save"), "{text}");
        assert!(text.contains("[Esc] Cancel"), "{text}");
        assert!(!text.contains("Home/End"), "{text}");
        assert!(!text.contains("Ctrl+A/E/U/K/W"), "{text}");
    }

    #[test]
    fn about_toggles_back_to_previous_section_and_focus() {
        let mut app = test_app();
        app.switch_section(Section::Logs);
        app.toggle_about();
        assert_eq!(app.section, Section::About);
        app.toggle_about();
        assert_eq!(app.section, Section::Logs);
        assert_eq!(app.nav_focus, NavFocus::Content);
        // Esc on About restores the page too.
        app.switch_section(Section::Setup);
        app.toggle_about();
        app.handle_key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.section, Section::Setup);
        // Sidebar focus is preserved across the toggle as well.
        app.focus_sidebar();
        app.toggle_about();
        app.toggle_about();
        assert_eq!(app.nav_focus, NavFocus::Sidebar);
    }

    #[test]
    fn quick_space_activates_selected_field() {
        let mut app = test_app();
        app.switch_section(Section::Host);
        app.handle_key(KeyEvent::new(KeyCode::Char(' '), KeyModifiers::NONE));
        match &app.overlay {
            Some(Overlay::Input(modal)) => assert_eq!(modal.key, "quick:hostname"),
            other => panic!("expected the hostname editor, got {other:?}"),
        }
    }
    #[test]
    fn dismissing_overlay_keeps_previous_focus() {
        let mut app = test_app();
        assert_eq!(app.nav_focus, NavFocus::Sidebar);
        app.overlay = Some(Overlay::Help(crate::tui::app::HelpModal::default()));
        app.handle_hit(HitAction::FooterKey("Esc".to_string()));
        assert!(app.overlay.is_none());
        assert_eq!(app.nav_focus, NavFocus::Sidebar);
    }
    #[test]
    fn about_keyboard_toggle_restores_logs_and_focus() {
        for key in [KeyCode::Char('i'), KeyCode::F(1)] {
            let mut app = test_app();
            app.switch_section(Section::Logs);
            app.handle_key(KeyEvent::new(key, KeyModifiers::NONE));
            assert_eq!(app.section, Section::About);
            app.handle_key(KeyEvent::new(key, KeyModifiers::NONE));
            assert_eq!(app.section, Section::Logs);
            assert_eq!(app.nav_focus, NavFocus::Content);
        }
        // Focus on the sidebar is restored just the same.
        let mut app = test_app();
        app.focus_sidebar();
        app.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
        app.handle_key(KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE));
        assert_eq!(app.nav_focus, NavFocus::Sidebar);
    }
    #[test]
    fn wrap_text_keeps_wide_glyphs_within_width_after_space() {
        let lines = wrap_text(" 漢漢", 3);
        assert!(lines.iter().all(|l| display_width(l) <= 3), "{lines:?}");
        assert_eq!(lines.concat(), " 漢漢");
    }
    #[test]
    fn every_section_except_about_is_in_the_sidebar() {
        let listed = crate::tui::app::sidebar_sections();
        for section in Section::ALL {
            if section == Section::About {
                assert!(!listed.contains(&section));
                continue;
            }
            assert!(listed.contains(&section), "{:?} is missing", section);
            let group = crate::tui::app::SIDEBAR_GROUPS
                .iter()
                .find(|(_, sections)| sections.contains(&section))
                .map(|(title, _)| *title)
                .expect("section group");
            assert_eq!(group, section.group(), "{:?}", section);
        }
        assert!(crate::tui::app::SIDEBAR_GROUPS
            .iter()
            .find(|(title, _)| *title == "SECURITY")
            .unwrap()
            .1
            .contains(&Section::Audit));
        assert!(crate::tui::app::SIDEBAR_GROUPS
            .iter()
            .find(|(title, _)| *title == "SECURITY")
            .unwrap()
            .1
            .contains(&Section::Certs));
        for section in Section::ALL {
            assert!(
                display_width(section.title()) <= 11,
                "{:?} title is too wide",
                section
            );
        }
        assert_eq!(crate::tui::app::SIDEBAR_GROUPS.len(), 5);
    }
}
