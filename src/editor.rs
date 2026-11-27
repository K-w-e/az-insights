//! Minimal text editor used by the single-line inputs and the KQL editor.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Clone, Default)]
pub struct Editor {
    pub text: String,
    /// Byte offset, always on a char boundary.
    pub cursor: usize,
}

impl Editor {
    pub fn new(s: &str) -> Self {
        Self { text: s.to_string(), cursor: s.len() }
    }

    pub fn set(&mut self, s: &str) {
        self.text = s.to_string();
        self.cursor = self.text.len();
    }

    pub fn insert_str(&mut self, s: &str, multiline: bool) {
        let s: String = if multiline {
            s.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            s.replace(['\r', '\n'], " ")
        };
        self.text.insert_str(self.cursor, &s);
        self.cursor += s.len();
    }

    fn prev_boundary(&self) -> usize {
        self.text[..self.cursor]
            .chars()
            .next_back()
            .map(|c| self.cursor - c.len_utf8())
            .unwrap_or(0)
    }

    fn next_boundary(&self) -> usize {
        self.text[self.cursor..]
            .chars()
            .next()
            .map(|c| self.cursor + c.len_utf8())
            .unwrap_or(self.cursor)
    }

    fn line_start(&self) -> usize {
        self.text[..self.cursor].rfind('\n').map(|i| i + 1).unwrap_or(0)
    }

    fn line_end(&self) -> usize {
        self.text[self.cursor..]
            .find('\n')
            .map(|i| self.cursor + i)
            .unwrap_or(self.text.len())
    }

    /// (line, column) of the cursor, column counted in chars.
    pub fn line_col(&self) -> (usize, usize) {
        let before = &self.text[..self.cursor];
        let line = before.matches('\n').count();
        let col = before[self.line_start()..].chars().count();
        (line, col)
    }

    fn move_to(&mut self, line: usize, col: usize) {
        let mut offset = 0;
        for (i, l) in self.text.split('\n').enumerate() {
            if i == line {
                let byte = l.char_indices().nth(col).map(|(b, _)| b).unwrap_or(l.len());
                self.cursor = offset + byte;
                return;
            }
            offset += l.len() + 1;
        }
    }

    fn delete_word_back(&mut self) {
        let before = &self.text[..self.cursor];
        let trimmed = before.trim_end();
        let start = trimmed
            .rfind(|c: char| c.is_whitespace() || c == '|')
            .map(|i| i + 1)
            .unwrap_or(0);
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
    }

    /// Apply an editing key. Returns `true` when the key was consumed.
    pub fn handle_key(&mut self, k: KeyEvent, multiline: bool) -> bool {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        match k.code {
            KeyCode::Char('a') if ctrl => self.cursor = self.line_start(),
            KeyCode::Char('e') if ctrl => self.cursor = self.line_end(),
            KeyCode::Char('u') if ctrl => {
                let s = self.line_start();
                self.text.replace_range(s..self.cursor, "");
                self.cursor = s;
            }
            KeyCode::Char('w') if ctrl => self.delete_word_back(),
            KeyCode::Char(_) if ctrl => return false,
            KeyCode::Char(c) => {
                self.text.insert(self.cursor, c);
                self.cursor += c.len_utf8();
            }
            KeyCode::Enter if multiline => {
                // Keep the indentation of the current line.
                let indent: String = self.text[self.line_start()..]
                    .chars()
                    .take_while(|c| *c == ' ')
                    .collect();
                self.insert_str(&format!("\n{indent}"), true);
            }
            KeyCode::Tab if multiline => self.insert_str("    ", true),
            KeyCode::Backspace => {
                let p = self.prev_boundary();
                self.text.replace_range(p..self.cursor, "");
                self.cursor = p;
            }
            KeyCode::Delete => {
                let n = self.next_boundary();
                self.text.replace_range(self.cursor..n, "");
            }
            KeyCode::Left => self.cursor = self.prev_boundary(),
            KeyCode::Right => self.cursor = self.next_boundary(),
            KeyCode::Home => self.cursor = self.line_start(),
            KeyCode::End => self.cursor = self.line_end(),
            KeyCode::Up if multiline => {
                let (l, c) = self.line_col();
                if l > 0 {
                    self.move_to(l - 1, c);
                }
            }
            KeyCode::Down if multiline => {
                let (l, c) = self.line_col();
                if l + 1 < self.text.split('\n').count() {
                    self.move_to(l + 1, c);
                }
            }
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    #[test]
    fn edits_multibyte_and_lines() {
        let mut e = Editor::new("héllo");
        e.handle_key(key(KeyCode::Backspace), false);
        e.handle_key(key(KeyCode::Left), false);
        e.handle_key(key(KeyCode::Char('ß')), false);
        assert_eq!(e.text, "hélßl");
        let mut e = Editor::new("ab\ncdef");
        assert_eq!(e.line_col(), (1, 4));
        e.handle_key(key(KeyCode::Up), true);
        assert_eq!(e.line_col(), (0, 2));
        e.handle_key(key(KeyCode::Down), true);
        assert_eq!(e.line_col(), (1, 2));
    }

    #[test]
    fn deletes_word() {
        let mut e = Editor::new("traces | where x");
        e.handle_key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL), false);
        assert_eq!(e.text, "traces | where ");
    }
}
