// SPDX-License-Identifier: AGPL-3.0-or-later
#![allow(dead_code)]

//! Safe edits of fail2ban configuration files. The only rule that matters:
//! updating `bantime` must never clobber `bantime.increment`, `bantime.factor`
//! or any other dotted sibling key.

fn is_section(line: &str) -> bool {
    let t = line.trim();
    t.starts_with('[') && t.ends_with(']')
}

fn key_of(line: &str) -> Option<&str> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') || t.starts_with(';') || is_section(t) {
        return None;
    }
    t.split_once('=').map(|(k, _)| k.trim())
}

/// Replace the value of every plain `bantime = …` key, leaving
/// `bantime.increment`, `bantime.factor` and comments byte-for-byte intact.
pub fn set_bantime(text: &str, value: &str) -> String {
    let trailing_newline = text.ends_with('\n');
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut replaced = false;
    for line in lines.iter_mut() {
        if key_of(line) == Some("bantime") {
            let indent: String = line.chars().take_while(|c| c.is_whitespace()).collect();
            *line = format!("{}bantime = {}", indent, value);
            replaced = true;
        }
    }
    if !replaced {
        // Insert under the first section (or at the top when none exists).
        let mut insert_at = 0usize;
        if let Some(pos) = lines.iter().position(|l| is_section(l)) {
            insert_at = pos + 1;
        }
        lines.insert(insert_at, format!("bantime = {}", value));
    }
    let mut out = lines.join("\n");
    if trailing_newline || text.is_empty() {
        out.push('\n');
    }
    out
}

/// Read the effective plain `bantime` value, if present.
pub fn current_bantime(text: &str) -> Option<String> {
    for line in text.lines() {
        if key_of(line) == Some("bantime") {
            let (_, v) = line.split_once('=')?;
            return Some(v.trim().to_string());
        }
    }
    None
}

/// True when the text declares `bantime.increment`.
pub fn has_increment(text: &str) -> bool {
    text.lines().any(|l| key_of(l) == Some("bantime.increment"))
}

/// Preferred jail files in the order fail2ban reads them.
pub fn candidate_files() -> [&'static str; 3] {
    [
        "/etc/fail2ban/jail.d/99-temper.local",
        "/etc/fail2ban/jail.local",
        "/etc/fail2ban/jail.conf",
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "[DEFAULT]\nbackend = systemd\nbantime = 1h\nbantime.increment = true\nbantime.factor = 1\nfindtime = 10m\nmaxretry = 5\n\n[sshd]\nenabled = true\nbantime = 1h\n";

    #[test]
    fn updating_bantime_preserves_increment_and_factor() {
        let out = set_bantime(SAMPLE, "24h");
        assert!(out.contains("bantime = 24h\nbantime.increment = true\nbantime.factor = 1"));
        assert_eq!(out.matches("bantime = 24h").count(), 2);
        assert!(has_increment(&out));
        assert_eq!(current_bantime(&out).as_deref(), Some("24h"));
    }

    #[test]
    fn non_bantime_keys_and_comments_are_untouched() {
        let text = "# bantime = 1h\n[DEFAULT]\n# bantime.increment = false\nbantime = 10m\nbantime.increment = false\n";
        let out = set_bantime(text, "2h");
        assert!(out.contains("# bantime = 1h"));
        assert!(out.contains("# bantime.increment = false"));
        assert!(out.contains("\nbantime.increment = false\n"));
        assert!(out.contains("\nbantime = 2h\n"));
        assert_eq!(current_bantime(&out).as_deref(), Some("2h"));
    }

    #[test]
    fn inserts_when_missing() {
        let out = set_bantime("[DEFAULT]\nmaxretry = 5\n", "1h");
        assert!(out.contains("[DEFAULT]\nbantime = 1h\nmaxretry = 5"));
        assert_eq!(set_bantime("", "1h"), "bantime = 1h\n");
        assert_eq!(current_bantime("no key here"), None);
    }
}
