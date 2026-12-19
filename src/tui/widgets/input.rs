// SPDX-License-Identifier: AGPL-3.0-or-later

//! Real single/multi-line text input widget with a UTF-8-safe cursor.
//!
//! Supports readline-style editing keys (Ctrl+A/E/U/K/W, Ctrl+Left/Right word
//! moves), paste-at-cursor, Home/End, multiline cursor movement and horizontal
//! scrolling so the cursor always stays visible inside the given width.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_width::UnicodeWidthChar;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VisibleLine {
    /// Text before the cursor (empty when this line does not hold the cursor).
    pub before: String,
    /// The character under the cursor, or a space when at end of line.
    pub cursor: String,
    /// Text after the cursor.
    pub after: String,
    /// True when this is the line containing the cursor.
    pub active: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextInput {
    value: String,
    /// Byte index into `value`, always on a UTF-8 char boundary.
    cursor: usize,
    multiline: bool,
}

impl Default for TextInput {
    fn default() -> Self {
        Self::new("")
    }
}

impl TextInput {
    pub fn new(value: impl Into<String>) -> Self {
        let value = value.into();
        let cursor = value.len();
        Self {
            value,
            cursor,
            multiline: false,
        }
    }

    pub fn multiline(value: impl Into<String>) -> Self {
        let mut input = Self::new(value);
        input.multiline = true;
        input
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    #[cfg(test)]
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn clear(&mut self) {
        self.value.clear();
        self.cursor = 0;
    }

    pub fn insert_char(&mut self, c: char) {
        self.value.insert(self.cursor, c);
        self.cursor += c.len_utf8();
    }

    pub fn insert_str(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.value.insert_str(self.cursor, text);
        self.cursor += text.len();
    }

    pub fn handle_paste(&mut self, text: &str) {
        let cleaned = if self.multiline {
            text.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            text.replace(['\r', '\n'], " ")
        };
        self.insert_str(&cleaned);
    }

    fn prev_boundary(&self) -> Option<usize> {
        self.value[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(idx, _)| idx)
    }

    fn next_boundary(&self) -> Option<usize> {
        self.value[self.cursor..]
            .chars()
            .next()
            .map(|c| self.cursor + c.len_utf8())
    }

    pub fn backspace(&mut self) {
        if let Some(prev) = self.prev_boundary() {
            self.value.remove(prev);
            self.cursor = prev;
        }
    }

    pub fn delete(&mut self) {
        if self.next_boundary().is_some() {
            self.value.remove(self.cursor);
        }
    }

    pub fn move_left(&mut self) {
        if let Some(prev) = self.prev_boundary() {
            self.cursor = prev;
        }
    }

    pub fn move_right(&mut self) {
        if let Some(next) = self.next_boundary() {
            self.cursor = next;
        }
    }

    pub fn move_word_left(&mut self) {
        let mut idx = self.cursor;
        while idx > 0 {
            let Some((prev, ch)) = self.value[..idx].char_indices().next_back() else {
                break;
            };
            if !ch.is_whitespace() {
                break;
            }
            idx = prev;
        }
        while idx > 0 {
            let Some((prev, ch)) = self.value[..idx].char_indices().next_back() else {
                break;
            };
            if ch.is_whitespace() {
                break;
            }
            idx = prev;
        }
        self.cursor = idx;
    }

    pub fn move_word_right(&mut self) {
        let mut idx = self.cursor;
        // Skip the rest of the current word.
        while let Some(ch) = self.value[idx..].chars().next() {
            if ch.is_whitespace() {
                break;
            }
            idx += ch.len_utf8();
        }
        // Readline-style: cross the whitespace so the cursor lands on the
        // start of the next word instead of snapping back to this one.
        while let Some(ch) = self.value[idx..].chars().next() {
            if !ch.is_whitespace() {
                break;
            }
            idx += ch.len_utf8();
        }
        self.cursor = idx;
    }

    fn line_start(&self) -> usize {
        self.value[..self.cursor]
            .rfind('\n')
            .map(|idx| idx + 1)
            .unwrap_or(0)
    }

    fn line_end(&self) -> usize {
        self.value[self.cursor..]
            .find('\n')
            .map(|idx| self.cursor + idx)
            .unwrap_or(self.value.len())
    }

    pub fn home(&mut self) {
        self.cursor = self.line_start();
    }

    pub fn end(&mut self) {
        self.cursor = self.line_end();
    }

    /// Ctrl+U: delete from the start of the current line to the cursor.
    pub fn kill_to_start(&mut self) {
        let start = self.line_start();
        if start < self.cursor {
            self.value.replace_range(start..self.cursor, "");
            self.cursor = start;
        }
    }

    /// Ctrl+K: delete from the cursor to the end of the current line.
    pub fn kill_to_end(&mut self) {
        let end = self.line_end();
        if self.cursor < end {
            self.value.replace_range(self.cursor..end, "");
        }
    }

    /// Ctrl+W: delete the word before the cursor (and preceding whitespace).
    pub fn kill_word_left(&mut self) {
        let old = self.cursor;
        self.move_word_left();
        let start = self.cursor;
        if start < old {
            self.value.replace_range(start..old, "");
            self.cursor = start;
        }
    }

    pub fn move_up(&mut self) {
        if !self.multiline {
            return;
        }
        let start = self.line_start();
        if start == 0 {
            return;
        }
        let col_chars = self.value[start..self.cursor].chars().count();
        let prev_line_end = start - 1; // newline byte
        let prev_start = self.value[..prev_line_end]
            .rfind('\n')
            .map(|idx| idx + 1)
            .unwrap_or(0);
        let prev_line = &self.value[prev_start..prev_line_end];
        let byte = prev_line
            .char_indices()
            .nth(col_chars)
            .map(|(idx, _)| idx)
            .unwrap_or(prev_line.len());
        self.cursor = prev_start + byte;
    }

    pub fn move_down(&mut self) {
        if !self.multiline {
            return;
        }
        let end = self.line_end();
        if end >= self.value.len() {
            return;
        }
        let start = self.line_start();
        let col_chars = self.value[start..self.cursor].chars().count();
        let next_start = end + 1;
        let next_line = self.value[next_start..]
            .split('\n')
            .next()
            .unwrap_or_default();
        let byte = next_line
            .char_indices()
            .nth(col_chars)
            .map(|(idx, _)| idx)
            .unwrap_or(next_line.len());
        self.cursor = next_start + byte;
    }

    /// Handle editing keys. Returns `true` when the key was consumed; navigation
    /// keys the host wants to use itself (plain Enter/Esc/Tab) return `false`.
    pub fn handle_key(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let alt = key.modifiers.contains(KeyModifiers::ALT);
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Left if ctrl => {
                self.move_word_left();
                true
            }
            KeyCode::Right if ctrl => {
                self.move_word_right();
                true
            }
            KeyCode::Left => {
                self.move_left();
                true
            }
            KeyCode::Right => {
                self.move_right();
                true
            }
            KeyCode::Up if self.multiline => {
                self.move_up();
                true
            }
            KeyCode::Down if self.multiline => {
                self.move_down();
                true
            }
            KeyCode::Home => {
                self.home();
                true
            }
            KeyCode::End => {
                self.end();
                true
            }
            KeyCode::Backspace => {
                self.backspace();
                true
            }
            KeyCode::Delete => {
                self.delete();
                true
            }
            KeyCode::Enter if self.multiline && (alt || shift) => {
                self.insert_char('\n');
                true
            }
            KeyCode::Char('a') | KeyCode::Char('A') if ctrl => {
                self.home();
                true
            }
            KeyCode::Char('e') | KeyCode::Char('E') if ctrl => {
                self.end();
                true
            }
            KeyCode::Char('u') | KeyCode::Char('U') if ctrl => {
                self.kill_to_start();
                true
            }
            KeyCode::Char('k') | KeyCode::Char('K') if ctrl => {
                self.kill_to_end();
                true
            }
            KeyCode::Char('w') | KeyCode::Char('W') if ctrl => {
                self.kill_word_left();
                true
            }
            KeyCode::Char('j') | KeyCode::Char('J') if ctrl && self.multiline => {
                self.insert_char('\n');
                true
            }
            KeyCode::Char(c) if !ctrl && !alt => {
                self.insert_char(c);
                true
            }
            _ => false,
        }
    }

    fn masked_char(c: char) -> char {
        if c == '\n' {
            '\n'
        } else {
            '•'
        }
    }

    fn display_chars(&self, masked: bool) -> Vec<char> {
        if masked {
            self.value.chars().map(Self::masked_char).collect()
        } else {
            self.value.chars().collect()
        }
    }

    fn char_width(c: char) -> usize {
        if c == '\n' {
            0
        } else {
            UnicodeWidthChar::width(c).unwrap_or(0).max(1)
        }
    }

    fn render_window(chars: &[char], cursor_col: Option<usize>, width: usize) -> VisibleLine {
        let width = width.max(2);
        let cursor_idx = cursor_col.unwrap_or(chars.len());
        let cols_before_cursor: usize = chars
            .iter()
            .take(cursor_idx)
            .map(|c| Self::char_width(*c))
            .sum();
        let scroll = if cursor_col.is_some() && cols_before_cursor >= width {
            cols_before_cursor + 1 - width
        } else {
            0
        };
        let mut before = String::new();
        let mut after = String::new();
        let mut cursor_char = String::new();
        let mut col = 0usize;
        let mut cursor_placed = false;
        for (idx, ch) in chars.iter().enumerate() {
            let w = Self::char_width(*ch);
            let end = col + w;
            let in_window = end > scroll && col < scroll + width;
            if in_window {
                if Some(idx) == cursor_col {
                    cursor_char.push(*ch);
                    cursor_placed = true;
                } else if cursor_col.is_some_and(|c| idx < c) || cursor_col.is_none() {
                    before.push(*ch);
                } else {
                    after.push(*ch);
                }
            }
            col = end;
        }
        if let Some(c_idx) = cursor_col {
            if !cursor_placed && c_idx >= chars.len() {
                cursor_char.push(' ');
            } else if !cursor_placed && c_idx < chars.len() {
                // Cursor char was scrolled out; place a space marker so the
                // cursor remains visible.
                cursor_char.push(' ');
            }
        }
        VisibleLine {
            before,
            cursor: cursor_char,
            after,
            active: cursor_col.is_some(),
        }
    }

    /// Visible lines for rendering, with horizontal scroll keeping the cursor
    /// in view. `width` is the text area width in terminal cells.
    pub fn visible_lines(&self, width: usize, masked: bool) -> Vec<VisibleLine> {
        let chars = self.display_chars(masked);
        let cursor_char_idx = self.value[..self.cursor].chars().count();
        if !self.multiline {
            let line: Vec<char> = chars
                .into_iter()
                .map(|c| if c == '\n' { ' ' } else { c })
                .collect();
            let clamped = cursor_char_idx.min(line.len());
            return vec![Self::render_window(&line, Some(clamped), width)];
        }
        let mut lines: Vec<Vec<char>> = Vec::new();
        let mut current = Vec::new();
        let mut cursor_line = 0usize;
        let mut cursor_col_in_line = 0usize;
        let mut seen_chars = 0usize;
        let mut found_cursor = false;
        for ch in chars {
            if ch == '\n' {
                if !found_cursor && seen_chars == cursor_char_idx {
                    cursor_line = lines.len();
                    cursor_col_in_line = current.len();
                    found_cursor = true;
                }
                lines.push(std::mem::take(&mut current));
                seen_chars += 1;
            } else {
                if !found_cursor && seen_chars == cursor_char_idx {
                    cursor_line = lines.len();
                    cursor_col_in_line = current.len();
                    found_cursor = true;
                }
                current.push(ch);
                seen_chars += 1;
            }
        }
        lines.push(current);
        if !found_cursor {
            cursor_line = lines.len().saturating_sub(1);
            cursor_col_in_line = lines[cursor_line].len();
        }
        let visible_count = 5usize;
        let start = if lines.len() > visible_count {
            (cursor_line + 1).saturating_sub(visible_count)
        } else {
            0
        };
        let mut out = Vec::new();
        for (idx, line) in lines.iter().enumerate().skip(start).take(visible_count) {
            if idx == cursor_line {
                let col = cursor_col_in_line.min(line.len());
                out.push(Self::render_window(line, Some(col), width));
            } else {
                let mut before: String = line.iter().take(width).collect();
                if before.is_empty() && line.is_empty() {
                    before = String::new();
                }
                out.push(VisibleLine {
                    before,
                    cursor: String::new(),
                    after: String::new(),
                    active: false,
                });
            }
        }
        if out.is_empty() {
            out.push(VisibleLine {
                before: String::new(),
                cursor: " ".into(),
                after: String::new(),
                active: true,
            });
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    #[test]
    fn utf8_cursor_editing_stays_on_char_boundaries() {
        let mut input = TextInput::new("héllo");
        input.move_left();
        input.move_left();
        // cursor is before the second 'l' (after "hél")
        input.insert_char('X');
        assert_eq!(input.value(), "hélXlo");
        input.backspace();
        assert_eq!(input.value(), "héllo");
        input.home();
        input.delete();
        assert_eq!(input.value(), "éllo");
        input.end();
        input.insert_char('🚀');
        assert_eq!(input.value(), "éllo🚀");
        input.backspace();
        assert_eq!(input.value(), "éllo");
        assert!(input.value().is_char_boundary(input.cursor()));
    }

    #[test]
    fn word_moves_and_readline_kills() {
        let mut input = TextInput::new("hello brave world");
        input.move_word_left();
        assert_eq!(&input.value()[input.cursor()..], "world");
        input.move_word_left();
        assert_eq!(&input.value()[input.cursor()..], "brave world");
        input.kill_word_left();
        assert_eq!(input.value(), "brave world");
        input.end();
        input.kill_word_left();
        assert_eq!(input.value(), "brave ");
        input.kill_to_start();
        assert_eq!(input.value(), "");
        input.insert_str("abc def");
        input.home();
        input.move_word_right();
        assert_eq!(&input.value()[input.cursor()..], "def");
        input.kill_to_end();
        assert_eq!(input.value(), "abc ");
        input.insert_str(" def ghi");
        input.end();
        input.home();
        input.kill_to_end();
        assert_eq!(input.value(), "");
    }

    #[test]
    fn move_word_right_crosses_whitespace_like_readline() {
        let mut input = TextInput::new("alpha beta gamma");
        input.home();
        input.move_word_right();
        assert_eq!(input.cursor(), 6);
        assert_eq!(&input.value()[input.cursor()..], "beta gamma");
        input.move_word_right();
        assert_eq!(input.cursor(), 11);
        assert_eq!(&input.value()[input.cursor()..], "gamma");
        input.move_word_right();
        assert_eq!(input.cursor(), input.value().len());
        // A second move at the end is a no-op rather than panicking.
        input.move_word_right();
        assert_eq!(input.cursor(), input.value().len());

        // Repeated words and runs of whitespace still advance one word at a time.
        let mut repeated = TextInput::new("foo   foo\tfoo");
        repeated.home();
        repeated.move_word_right();
        assert_eq!(&repeated.value()[repeated.cursor()..], "foo\tfoo");
        repeated.move_word_right();
        assert_eq!(&repeated.value()[repeated.cursor()..], "foo");
        repeated.move_word_right();
        assert_eq!(repeated.cursor(), repeated.value().len());

        // Starting on whitespace skips straight to the next word.
        let mut spaced = TextInput::new("one  two");
        spaced.home();
        spaced.move_right();
        spaced.move_word_right();
        assert_eq!(&spaced.value()[spaced.cursor()..], "two");
    }

    #[test]
    fn move_word_right_is_utf8_safe() {
        let mut input = TextInput::new("héllo wörld 🚀 end");
        input.home();
        input.move_word_right();
        assert_eq!(&input.value()[input.cursor()..], "wörld 🚀 end");
        assert!(input.value().is_char_boundary(input.cursor()));
        input.move_word_right();
        assert_eq!(&input.value()[input.cursor()..], "🚀 end");
        assert!(input.value().is_char_boundary(input.cursor()));
        input.move_word_right();
        assert_eq!(&input.value()[input.cursor()..], "end");
        input.move_word_right();
        assert_eq!(input.cursor(), input.value().len());
    }

    #[test]
    fn ctrl_a_e_and_paste_at_cursor() {
        let mut input = TextInput::new("hello world");
        assert!(input.handle_key(ctrl('a')));
        assert_eq!(input.cursor(), 0);
        assert!(input.handle_key(ctrl('e')));
        assert_eq!(input.cursor(), input.value().len());
        input.home();
        input.move_word_right();
        // Ctrl+→ crosses the space and lands on the next word.
        assert_eq!(&input.value()[input.cursor()..], "world");
        input.handle_paste("big ");
        assert_eq!(input.value(), "hello big world");
        // Newlines become spaces in single-line mode.
        let mut tail = TextInput::new("hello big world");
        tail.end();
        tail.handle_paste("\nnext\r\nline");
        assert_eq!(tail.value(), "hello big world next  line");
    }

    #[test]
    fn home_end_and_ctrl_u_k_are_line_scoped_in_multiline() {
        let mut input = TextInput::multiline("first line\nsecond line\nthird");
        input.move_up();
        input.home();
        input.insert_str("X");
        assert_eq!(input.value(), "first line\nXsecond line\nthird");
        input.end();
        input.insert_str("!");
        assert_eq!(input.value(), "first line\nXsecond line!\nthird");
        input.kill_to_start();
        assert_eq!(input.value(), "first line\n\nthird");
        input.move_up();
        input.insert_str("X");
        assert_eq!(input.value(), "Xfirst line\n\nthird");
        input.end();
        input.insert_str("!");
        assert_eq!(input.value(), "Xfirst line!\n\nthird");
        input.home();
        input.kill_to_end();
        assert_eq!(input.value(), "\n\nthird");
        input.handle_key(key(KeyCode::Down));
        input.insert_str("2");
        assert_eq!(input.value(), "\n2\nthird");
    }

    #[test]
    fn horizontal_scroll_keeps_cursor_visible() {
        let mut input = TextInput::new("abcdefghijklmnopqrstuvwxyz");
        let lines = input.visible_lines(8, false);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].active);
        // Cursor is at the end: the window scrolls right so it stays visible.
        let rendered: String = format!("{}{}{}", lines[0].before, lines[0].cursor, lines[0].after);
        assert!(rendered.contains('z'));
        assert_eq!(rendered.chars().count(), 8);
        input.home();
        let lines = input.visible_lines(8, false);
        assert_eq!(lines[0].cursor, "a");
        let rendered: String = format!("{}{}{}", lines[0].before, lines[0].cursor, lines[0].after);
        assert!(rendered.starts_with('a'));
    }

    #[test]
    fn masked_input_hides_characters_but_tracks_cursor() {
        let input = TextInput::new("secret");
        let lines = input.visible_lines(20, true);
        assert_eq!(lines[0].before, "••••••");
        assert_eq!(lines[0].cursor, " ");
        assert_eq!(lines[0].after, "");
    }

    #[test]
    fn multiline_visible_lines_show_cursor_line() {
        let input = TextInput::multiline("a\nb\nc");
        let lines = input.visible_lines(20, false);
        assert_eq!(lines.len(), 3);
        assert!(!lines[0].active);
        assert!(lines[2].active);
        assert_eq!(lines[2].cursor, " ");
    }
}
