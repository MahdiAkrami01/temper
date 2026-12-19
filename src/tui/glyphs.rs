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

    pub fn flame(self) -> &'static str {
        if self.utf8 {
            "◆"
        } else {
            "*"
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

    pub fn module_emoji(self, module: &str) -> &'static str {
        if !self.utf8 {
            return "";
        }
        // Single-cell text glyphs only: wide color emoji break alignment.
        match module {
            "proxy" => "⇄ ",
            "system" => "⚙ ",
            "packages" => "▦ ",
            "memory" => "▤ ",
            "tuned" => "▲ ",
            "systemd" => "≡ ",
            "ssh" => "⌁ ",
            "security" => "▣ ",
            "containers" => "◉ ",
            _ => "",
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
        assert_eq!(ascii.flame(), "*");
        assert_eq!(ascii.tree_open(), "v");
        assert_eq!(ascii.branch_mid(), "|-");
        assert_eq!(ascii.radio_selected(), "(*)");
        assert_eq!(ascii.module_emoji("ssh"), "");
    }

    #[test]
    fn navigation_glyphs_are_uniformly_single_cell() {
        use crate::tui::app::Section;
        use unicode_width::UnicodeWidthStr;
        let g = Glyphs { utf8: true };
        for module in [
            "proxy",
            "system",
            "packages",
            "memory",
            "tuned",
            "systemd",
            "ssh",
            "security",
            "containers",
        ] {
            // One cell for the glyph plus one for the trailing space.
            assert_eq!(
                UnicodeWidthStr::width(g.module_emoji(module)),
                2,
                "{module}"
            );
        }
        for section in Section::ALL {
            assert!(
                UnicodeWidthStr::width(section.icon(true)) <= 1,
                "{:?}",
                section
            );
        }
        assert_eq!(UnicodeWidthStr::width(g.flame()), 1);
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
