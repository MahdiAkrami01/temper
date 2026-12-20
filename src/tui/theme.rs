// SPDX-License-Identifier: AGPL-3.0-or-later

use ratatui::style::{Color, Modifier, Style};

pub const BG: Color = Color::Rgb(11, 17, 28);
pub const PANEL_BG: Color = Color::Rgb(20, 30, 46);
pub const ACCENT: Color = Color::Rgb(56, 189, 248);
pub const ACCENT_DIM: Color = Color::Rgb(14, 116, 144);
pub const TEXT: Color = Color::Rgb(226, 232, 240);
pub const MUTED: Color = Color::Rgb(148, 163, 184);
pub const OK: Color = Color::Rgb(74, 222, 128);
pub const WARN: Color = Color::Rgb(250, 204, 21);
pub const ERR: Color = Color::Rgb(248, 113, 113);
pub const SELECT_BG: Color = Color::Rgb(30, 64, 175);

pub fn base() -> Style {
    Style::default().fg(TEXT).bg(BG)
}

pub fn panel() -> Style {
    Style::default().fg(TEXT).bg(PANEL_BG)
}

pub fn border() -> Style {
    Style::default().fg(ACCENT_DIM).bg(BG)
}

pub fn border_focus() -> Style {
    Style::default()
        .fg(ACCENT)
        .bg(BG)
        .add_modifier(Modifier::BOLD)
}

pub fn bold() -> Style {
    Style::default()
        .fg(TEXT)
        .bg(BG)
        .add_modifier(Modifier::BOLD)
}

pub fn accent() -> Style {
    Style::default()
        .fg(ACCENT)
        .bg(BG)
        .add_modifier(Modifier::BOLD)
}

pub fn muted() -> Style {
    Style::default().fg(MUTED).bg(BG)
}

pub fn dim() -> Style {
    Style::default()
        .fg(MUTED)
        .bg(BG)
        .add_modifier(Modifier::DIM)
}

pub fn ok() -> Style {
    Style::default().fg(OK).bg(BG).add_modifier(Modifier::BOLD)
}

pub fn warn() -> Style {
    Style::default()
        .fg(WARN)
        .bg(BG)
        .add_modifier(Modifier::BOLD)
}

pub fn err() -> Style {
    Style::default().fg(ERR).bg(BG).add_modifier(Modifier::BOLD)
}

pub fn selected() -> Style {
    Style::default()
        .fg(Color::White)
        .bg(SELECT_BG)
        .add_modifier(Modifier::BOLD)
}

/// Semantic palette (Linux CLI conventions: `ip -c a`, `systemctl`, `btop`).
pub fn iface() -> Style {
    Style::default()
        .fg(ACCENT)
        .bg(BG)
        .add_modifier(Modifier::BOLD)
}

pub fn ipv4() -> Style {
    Style::default().fg(Color::Rgb(244, 114, 182)).bg(BG)
}

pub fn ipv6() -> Style {
    Style::default().fg(Color::Rgb(96, 165, 250)).bg(BG)
}

pub fn mac() -> Style {
    Style::default().fg(WARN).bg(BG)
}

pub fn cidr() -> Style {
    Style::default().fg(ACCENT).bg(BG)
}

pub fn badge_ok() -> Style {
    ok()
}

pub fn badge_warn() -> Style {
    warn()
}

pub fn badge_err() -> Style {
    err()
}

pub fn badge_info() -> Style {
    Style::default().fg(ACCENT).bg(BG)
}

pub fn badge_muted() -> Style {
    muted()
}

pub fn tag_docker() -> Style {
    Style::default().fg(Color::Rgb(56, 189, 248)).bg(BG)
}

pub fn tag_podman() -> Style {
    Style::default().fg(Color::Rgb(244, 114, 182)).bg(BG)
}

/// Force a style onto the modal panel surface. The highlighted row and the
/// text cursor keep their own background.
pub fn on_panel(style: Style) -> Style {
    style.bg(PANEL_BG)
}
