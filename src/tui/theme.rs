// SPDX-License-Identifier: AGPL-3.0-or-later

use ratatui::style::{Color, Modifier, Style};

pub const BG: Color = Color::Rgb(11, 17, 28);
pub const PANEL_BG: Color = Color::Rgb(20, 30, 46);
pub const ACCENT: Color = Color::Rgb(56, 189, 248);
pub const ACCENT_DIM: Color = Color::Rgb(14, 116, 144);
pub const TEXT: Color = Color::Rgb(226, 232, 240);
pub const TEXT_BRIGHT: Color = Color::Rgb(248, 250, 252);
pub const MUTED: Color = Color::Rgb(148, 163, 184);
pub const OK: Color = Color::Rgb(74, 222, 128);
pub const WARN: Color = Color::Rgb(250, 204, 21);
pub const ERR: Color = Color::Rgb(248, 113, 113);
pub const BORDER: Color = Color::Rgb(51, 65, 85);
pub const CONNECTOR: Color = Color::Rgb(71, 85, 105);
pub const SIDEBAR_ACTIVE_BG: Color = Color::Rgb(30, 41, 59);
pub const SELECT_BG: Color = Color::Rgb(37, 99, 235);

pub fn base() -> Style {
    Style::default().fg(TEXT).bg(BG)
}

pub fn panel() -> Style {
    Style::default().fg(TEXT).bg(PANEL_BG)
}

pub fn border() -> Style {
    Style::default().fg(BORDER).bg(BG)
}

pub fn border_focus() -> Style {
    Style::default().fg(ACCENT).bg(BG)
}

pub fn modal_border() -> Style {
    Style::default().fg(ACCENT).bg(PANEL_BG)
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

/// Style a status message by its semantic content.
pub fn message_style(msg: &str) -> Style {
    let lower = msg.to_ascii_lowercase();
    if ["failed", "error", "invalid", "refusing", "cannot"]
        .iter()
        .any(|needle| lower.contains(needle))
    {
        return err();
    }
    if ["warning", "already", "not installed"]
        .iter()
        .any(|needle| lower.contains(needle))
    {
        return warn();
    }
    ok()
}

pub fn selected() -> Style {
    Style::default()
        .fg(TEXT_BRIGHT)
        .bg(SELECT_BG)
        .add_modifier(Modifier::BOLD)
}

pub fn sidebar_group() -> Style {
    Style::default()
        .fg(MUTED)
        .bg(BG)
        .add_modifier(Modifier::BOLD)
}

pub fn sidebar_item() -> Style {
    Style::default().fg(TEXT).bg(BG)
}

pub fn sidebar_active() -> Style {
    Style::default()
        .fg(TEXT_BRIGHT)
        .bg(SIDEBAR_ACTIVE_BG)
        .add_modifier(Modifier::BOLD)
}

pub fn sidebar_cursor() -> Style {
    Style::default()
        .fg(TEXT_BRIGHT)
        .bg(SELECT_BG)
        .add_modifier(Modifier::BOLD)
}

pub fn sidebar_active_marker() -> Style {
    Style::default().fg(ACCENT).bg(SIDEBAR_ACTIVE_BG)
}

pub fn sidebar_cursor_marker() -> Style {
    Style::default().fg(TEXT_BRIGHT).bg(SELECT_BG)
}

pub fn sidebar_active_glyph(utf8: bool) -> &'static str {
    if utf8 {
        "▎"
    } else {
        "|"
    }
}

pub fn sidebar_cursor_glyph(utf8: bool) -> &'static str {
    if utf8 {
        "▸"
    } else {
        ">"
    }
}

pub fn subtab_active() -> Style {
    Style::default()
        .fg(TEXT_BRIGHT)
        .bg(SELECT_BG)
        .add_modifier(Modifier::BOLD)
}

pub fn subtab_inactive() -> Style {
    Style::default().fg(MUTED).bg(BG)
}

pub fn warn_pill() -> Style {
    Style::default()
        .fg(BG)
        .bg(WARN)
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

pub fn health_state() -> Style {
    ok()
}

pub fn optional_toggle() -> Style {
    muted()
}

/// 5-tier semantic state badge: healthy green, failure red, caution amber,
/// benign/optional off muted (never red), everything else neutral.
///
/// Matching is token-based (not blind substring) so `shutdown` / `download`
/// never match `down`, and `blocked` is only a hard block in strict mode.
pub fn state_badge(state: &str, optional_off_is_muted: bool) -> Style {
    let s = state.trim().to_ascii_lowercase();
    if s.is_empty() {
        return muted();
    }
    let tokens: Vec<&str> = s
        .split(|c: char| {
            c.is_whitespace()
                || matches!(
                    c,
                    ',' | ';' | '(' | ')' | '[' | ']' | ':' | '/' | '|' | '!' | '?'
                )
        })
        .filter(|t| !t.is_empty())
        .collect();
    let exact = |set: &[&str]| tokens.iter().any(|t| set.contains(t));
    let off_phrases = ["not installed", "not configured", "n/a"];
    let is_off = exact(&[
        "off", "disabled", "inactive", "stopped", "exited", "unused", "none",
    ]) || off_phrases.iter().any(|p| s == *p || s.contains(p));
    if optional_off_is_muted && is_off {
        return muted();
    }
    let danger = [
        "failed", "dead", "crit", "critical", "expired", "security", "deny", "reject", "down",
        "inactive",
    ];
    if exact(&danger) || s.contains("[security]") || s == "deny in" || s == "reject in" {
        return err();
    }
    if s == "blocked" {
        return if optional_off_is_muted { warn() } else { err() };
    }
    let warn_words = [
        "warn", "warning", "stale", "masked", "held", "limit", "unsaved", "expiring", "anywhere",
        "exposure", "reboot",
    ];
    if exact(&warn_words)
        || s.contains("[held]")
        || s.contains("reboot required")
        || s.contains("unsaved")
        || s.contains("limit in")
    {
        return warn();
    }
    let positive = [
        "active",
        "running",
        "up",
        "passed",
        "ok",
        "allow",
        "reachable",
        "synchronized",
        "on",
        "enabled",
        "mounted",
        "online",
        "valid",
        "success",
        "healthy",
    ];
    if exact(&positive) || s == "allow in" {
        return ok();
    }
    let muted_words = [
        "off", "disabled", "unused", "-", "stopped", "exited", "none", "unknown", "n/a", "inactive",
    ];
    if exact(&muted_words) || off_phrases.iter().any(|p| s == *p || s.contains(p)) {
        return muted();
    }
    base()
}

/// Force a style onto the modal panel surface. The highlighted row and the
/// text cursor keep their own background.
pub fn on_panel(style: Style) -> Style {
    style.bg(PANEL_BG)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn design_system_borders_and_surfaces_are_modifier_free_and_consistent() {
        for style in [border(), border_focus(), modal_border()] {
            assert!(!style.add_modifier.contains(Modifier::BOLD));
            assert!(!style.add_modifier.contains(Modifier::DIM));
        }
        assert_eq!(border(), Style::default().fg(BORDER).bg(BG));
        assert_eq!(border_focus(), Style::default().fg(ACCENT).bg(BG));
        assert_eq!(modal_border(), Style::default().fg(ACCENT).bg(PANEL_BG));
        assert_eq!(
            selected(),
            Style::default()
                .fg(TEXT_BRIGHT)
                .bg(SELECT_BG)
                .add_modifier(Modifier::BOLD)
        );
        assert_eq!(sidebar_active().bg, Some(SIDEBAR_ACTIVE_BG));
        assert_eq!(sidebar_active().fg, Some(TEXT_BRIGHT));
        assert_eq!(sidebar_group().fg, Some(MUTED));
        assert_eq!(sidebar_item().fg, Some(TEXT));
        assert_eq!(subtab_active().bg, Some(SELECT_BG));
        assert_eq!(subtab_inactive().fg, Some(MUTED));
        assert_eq!(warn_pill().bg, Some(WARN));
        assert_eq!(warn_pill().fg, Some(BG));
        assert_eq!(sidebar_active_glyph(true), "▎");
        assert_eq!(sidebar_active_glyph(false), "|");
        assert_eq!(sidebar_cursor_glyph(true), "▸");
        assert_eq!(sidebar_cursor_glyph(false), ">");
    }

    #[test]
    fn state_badge_follows_the_five_tier_policy() {
        assert_eq!(state_badge("active", false), ok());
        assert_eq!(state_badge("running", false), ok());
        assert_eq!(state_badge("UP", false), ok());
        assert_eq!(state_badge("PASSED", false), ok());
        assert_eq!(state_badge("failed", false), err());
        assert_eq!(state_badge("DOWN", false), err());
        assert_eq!(state_badge("expired", false), err());
        assert_eq!(state_badge("STALE", false), warn());
        assert_eq!(state_badge("[HELD]", false), warn());
        assert_eq!(state_badge("masked", false), warn());
        // Benign/optional off states are muted, never red.
        assert_eq!(state_badge("inactive", true), muted());
        assert_eq!(state_badge("disabled", true), muted());
        assert_eq!(state_badge("off", true), muted());
        assert_eq!(state_badge("exited", true), muted());
        assert_eq!(state_badge("Unused", true), muted());
        assert_eq!(state_badge("not installed", true), muted());
        assert_eq!(state_badge("stopped", true), muted());
        assert_eq!(state_badge("none", true), muted());
        // The same word is red when it is a hard failure (e.g. firewall).
        assert_eq!(state_badge("inactive", false), err());
        // Review phrase guards.
        assert_eq!(state_badge("allow in", false), ok());
        assert_eq!(state_badge("deny in", false), err());
        assert_eq!(state_badge("reject in", false), err());
        assert_eq!(state_badge("limit in", false), warn());
        assert_eq!(state_badge("[security]", false), err());
        assert_eq!(state_badge("reboot required", false), warn());
    }

    #[test]
    fn state_badge_avoids_substring_false_positives() {
        // `shutdown` / `download` must not match the token `down`.
        assert_ne!(state_badge("shutdown", false), err());
        assert_ne!(state_badge("download", false), err());
        assert_eq!(state_badge("shutdown", false), base());
        assert_eq!(state_badge("download", false), base());
        // `blocked` is only a hard block in strict mode; optional context is not red.
        assert_ne!(state_badge("blocked", true), err());
        assert_eq!(state_badge("blocked", true), warn());
        assert_eq!(state_badge("blocked", false), err());
        // `output` must not match `up`.
        assert_eq!(state_badge("output", false), base());
    }
}
