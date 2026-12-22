// SPDX-License-Identifier: AGPL-3.0-or-later

#[derive(Debug, Clone, Copy)]
pub struct Glyphs {
    pub utf8: bool,
}

impl Glyphs {
    pub fn detect() -> Self {
        Self {
            utf8: crate::sys::unicode_locale(),
        }
    }

    pub fn box_checked(self) -> &'static str {
        if self.utf8 {
            "[✓]"
        } else {
            "[x]"
        }
    }

    pub fn box_unchecked(self) -> &'static str {
        "[ ]"
    }

    pub fn tree_closed(self) -> &'static str {
        if self.utf8 {
            "▸"
        } else {
            ">"
        }
    }

    pub fn tree_open(self) -> &'static str {
        if self.utf8 {
            "▼"
        } else {
            "v"
        }
    }

    pub fn branch_mid(self) -> &'static str {
        if self.utf8 {
            "├─"
        } else {
            "|-"
        }
    }

    pub fn branch_last(self) -> &'static str {
        if self.utf8 {
            "└─"
        } else {
            "`-"
        }
    }

    pub fn bullet(self) -> &'static str {
        if self.utf8 {
            "•"
        } else {
            "*"
        }
    }

    pub fn spinner(self, tick: u64) -> &'static str {
        let frame = (tick / 2) as usize;
        if self.utf8 {
            const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
            FRAMES[frame % FRAMES.len()]
        } else {
            const FRAMES: [&str; 4] = ["|", "/", "-", "\\"];
            FRAMES[frame % FRAMES.len()]
        }
    }

    pub fn brand(self) -> &'static str {
        if self.utf8 {
            "◆"
        } else {
            "*"
        }
    }

    /// One-cell group icon for the sidebar headers.
    pub fn group_icon(self, group: &str) -> &'static str {
        if self.utf8 {
            match group {
                "MONITOR" => "◉",
                "SYSTEM" => "⚙",
                "NETWORK" => "⇄",
                "SECURITY" => "◈",
                "TEMPER" => "✦",
                _ => "•",
            }
        } else {
            match group {
                "MONITOR" => "@",
                "SYSTEM" => "#",
                "NETWORK" => "~",
                "SECURITY" => "!",
                "TEMPER" => "*",
                _ => "-",
            }
        }
    }

    /// One-cell icon for a sidebar destination.
    pub fn section_icon(self, section: crate::tui::app::Section) -> &'static str {
        use crate::tui::app::Section;
        if self.utf8 {
            match section {
                Section::Dashboard => "◉",
                Section::Diagnostics => "✚",
                Section::Logs => "≡",
                Section::Host => "⌂",
                Section::Packages => "▣",
                Section::Storage => "▤",
                Section::Services => "⚙",
                Section::Cron => "◷",
                Section::Containers => "▦",
                Section::Kernel => "✦",
                Section::Interfaces => "⇄",
                Section::Ports => "⇌",
                Section::DnsHosts => "⌘",
                Section::Proxy => "⇢",
                Section::Vpn => "◇",
                Section::Firewall => "▥",
                Section::Fail2ban => "⊘",
                Section::Mac => "◈",
                Section::Ssh => "⌁",
                Section::Users => "☺",
                Section::Certs => "✿",
                Section::Audit => "✓",
                Section::Setup => "✎",
                Section::Presets => "⇵",
                Section::Revert => "↺",
                Section::State => "▧",
                Section::About => "ⓘ",
            }
        } else {
            match section {
                Section::Dashboard => "*",
                Section::Diagnostics => "+",
                Section::Logs => "=",
                Section::Host => "h",
                Section::Packages => "p",
                Section::Storage => "s",
                Section::Services => "&",
                Section::Cron => "c",
                Section::Containers => "o",
                Section::Kernel => "k",
                Section::Interfaces => "i",
                Section::Ports => ":",
                Section::DnsHosts => "d",
                Section::Proxy => "x",
                Section::Vpn => "v",
                Section::Firewall => "f",
                Section::Fail2ban => "w",
                Section::Mac => "M",
                Section::Ssh => "b",
                Section::Users => "u",
                Section::Certs => "e",
                Section::Audit => "a",
                Section::Setup => "t",
                Section::Presets => "g",
                Section::Revert => "r",
                Section::State => "z",
                Section::About => "?",
            }
        }
    }

    pub fn modified_dot(self) -> &'static str {
        if self.utf8 {
            "●"
        } else {
            "*"
        }
    }

    pub fn radio_selected(self) -> &'static str {
        if self.utf8 {
            "●"
        } else {
            "(*)"
        }
    }

    pub fn radio_unselected(self) -> &'static str {
        if self.utf8 {
            "○"
        } else {
            "( )"
        }
    }

    pub fn scrollbar(self, pos: usize, total: usize, visible: usize) -> String {
        if total <= visible || visible == 0 {
            return String::new();
        }
        let max_scroll = total - visible;
        let pos = pos.min(max_scroll);
        // Thumb length is proportional to the visible fraction (at least one
        // cell), and it travels across the remaining cells as pos advances.
        let thumb = ((visible * visible) / total).max(1).min(visible);
        let travel = visible - thumb;
        let start = (pos * travel + max_scroll / 2)
            .checked_div(max_scroll)
            .unwrap_or(0);
        let mut out = String::new();
        for i in 0..visible {
            if i >= start && i < start + thumb {
                out.push_str(if self.utf8 { "█\n" } else { "#\n" });
            } else {
                out.push_str(if self.utf8 { "░\n" } else { ".\n" });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glyphs_have_ascii_fallback() {
        let ascii = Glyphs { utf8: false };
        assert_eq!(ascii.tree_open(), "v");
        assert_eq!(ascii.branch_mid(), "|-");
        assert_eq!(ascii.radio_selected(), "(*)");
    }

    #[test]
    fn spinner_cycles_utf8_and_ascii_frames() {
        let g = Glyphs { utf8: true };
        assert_eq!(g.spinner(0), "⠋");
        assert_eq!(g.spinner(1), "⠋");
        assert_eq!(g.spinner(2), "⠙");
        assert_eq!(g.spinner(18), "⠏");
        assert_eq!(g.spinner(20), "⠋");
        let a = Glyphs { utf8: false };
        assert_eq!(a.spinner(0), "|");
        assert_eq!(a.spinner(2), "/");
        assert_eq!(a.spinner(4), "-");
        assert_eq!(a.spinner(6), "\\");
        assert_eq!(a.spinner(8), "|");
    }

    #[test]
    fn semantic_icons_are_single_cell() {
        use unicode_width::UnicodeWidthStr;
        for g in [Glyphs { utf8: true }, Glyphs { utf8: false }] {
            assert_eq!(UnicodeWidthStr::width(g.brand()), 1);
            for group in ["MONITOR", "SYSTEM", "NETWORK", "SECURITY", "TEMPER"] {
                assert_eq!(
                    UnicodeWidthStr::width(g.group_icon(group)),
                    1,
                    "group {} utf8={}",
                    group,
                    g.utf8
                );
            }
            for section in crate::tui::app::Section::ALL {
                assert_eq!(
                    UnicodeWidthStr::width(g.section_icon(section)),
                    1,
                    "section {:?} utf8={}",
                    section,
                    g.utf8
                );
            }
        }
    }

    #[test]
    fn tree_glyphs_are_uniformly_single_cell() {
        use unicode_width::UnicodeWidthStr;
        let g = Glyphs { utf8: true };
        assert_eq!(UnicodeWidthStr::width(g.tree_open()), 1);
        assert_eq!(UnicodeWidthStr::width(g.tree_closed()), 1);
        assert_eq!(UnicodeWidthStr::width(g.branch_mid()), 2);
        assert_eq!(UnicodeWidthStr::width(g.branch_last()), 2);
    }

    fn thumb_range(bar: &str, width: usize) -> (usize, usize) {
        let cells: Vec<bool> = bar
            .chars()
            .filter(|c| *c != '\n')
            .map(|c| c == '█')
            .collect();
        assert_eq!(cells.len(), width, "one cell per visible row");
        let start = cells.iter().position(|on| *on).unwrap_or(0);
        let len = cells.iter().filter(|on| **on).count();
        (start, len)
    }

    #[test]
    fn scrollbar_thumb_is_proportional_and_travels() {
        let g = Glyphs { utf8: true };
        assert_eq!(g.scrollbar(0, 10, 10), "");
        assert_eq!(g.scrollbar(0, 10, 0), "");
        // Half the list visible: a five-cell thumb over five cells of travel.
        let top = g.scrollbar(0, 20, 10);
        let bottom = g.scrollbar(10, 20, 10);
        assert_eq!(thumb_range(&top, 10), (0, 5));
        assert_eq!(thumb_range(&bottom, 10), (5, 5));
        assert_eq!(thumb_range(&g.scrollbar(5, 20, 10), 10), (3, 5));
        // A huge list gets a one-cell thumb pinned to the ends.
        assert_eq!(thumb_range(&g.scrollbar(0, 1_000, 10), 10).0, 0);
        assert_eq!(thumb_range(&g.scrollbar(990, 1_000, 10), 10).0, 9);
        // Out-of-range positions clamp instead of scrolling past the end.
        assert_eq!(
            g.scrollbar(usize::MAX, 1_000, 10),
            g.scrollbar(990, 1_000, 10)
        );
    }
}
