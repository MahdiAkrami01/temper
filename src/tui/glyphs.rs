// SPDX-License-Identifier: AGPL-3.0-or-later

#[derive(Debug, Clone, Copy)]
pub struct Glyphs {
    pub utf8: bool,
}

impl Glyphs {
    pub fn detect() -> Self {
        let locale = std::env::var("LC_ALL")
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| std::env::var("LC_CTYPE").ok().filter(|v| !v.is_empty()))
            .or_else(|| std::env::var("LANG").ok().filter(|v| !v.is_empty()))
            .unwrap_or_default()
            .to_ascii_lowercase();
        let utf8 = locale.contains("utf-8") || locale.contains("utf8");
        Self { utf8 }
    }

    pub fn flame(self) -> &'static str {
        if self.utf8 {
            "🔥"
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

    pub fn tab_emoji(self, idx: usize) -> &'static str {
        if !self.utf8 {
            return "";
        }
        match idx {
            0 => "🛠️ ",
            1 => "💻 ",
            2 => "🩺 ",
            3 => "♻️ ",
            4 => "💾 ",
            5 => "ℹ️ ",
            _ => "",
        }
    }

    pub fn module_emoji(self, module: &str) -> &'static str {
        if !self.utf8 {
            return "";
        }
        match module {
            "proxy" => "🌐 ",
            "system" => "⚙️ ",
            "packages" => "📦 ",
            "memory" => "⚡ ",
            "tuned" => "🚀 ",
            "systemd" => "📜 ",
            "ssh" => "🔐 ",
            "security" => "🛡️ ",
            "containers" => "🐳 ",
            _ => "",
        }
    }

    pub fn scrollbar(self, pos: usize, total: usize, visible: usize) -> String {
        if total <= visible || visible == 0 {
            return String::new();
        }
        let mut out = String::new();
        for i in 0..visible {
            if i == pos.min(visible.saturating_sub(1)) {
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
}
