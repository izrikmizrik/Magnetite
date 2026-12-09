//! The launcher's text editor (a server's files on its Server page): lines, a cursor and a view of a few of
//! them. Plain text, monospaced, no wrapping: settings files are read line by line. Only the lines on screen
//! are handed to the drawing (`visible`), so a long log costs no more to draw than a short one.

/// What a key does to the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Key {
    Text(String),
    Enter,
    Tab,
    Backspace,
    Delete,
    Left,
    Right,
    Up,
    Down,
    Home,
    End,
    PageUp,
    PageDown,
    /// Ctrl+Home, Ctrl+End.
    Start,
    Finish,
}

/// Spaces a Tab inserts: TOML, YAML and JSON are indented with spaces.
const TAB: &str = "    ";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextEdit {
    lines: Vec<String>,
    /// The cursor: a line, and a character (not byte) in it.
    line: usize,
    col: usize,
    /// The column the cursor keeps when it moves up and down through shorter lines.
    want: usize,
    /// The first line on screen, and the first column (lines are not wrapped).
    pub top: usize,
    pub left: usize,
    /// Changed since it was opened or saved.
    pub dirty: bool,
    /// The line ending the file had, kept when it is saved.
    crlf: bool,
}

fn chars(s: &str) -> usize {
    s.chars().count()
}

/// The byte where character `col` starts.
fn byte(s: &str, col: usize) -> usize {
    s.char_indices().nth(col).map_or(s.len(), |(i, _)| i)
}

impl TextEdit {
    pub fn new(text: &str) -> Self {
        let crlf = text.contains("\r\n");
        let lines = text
            .split('\n')
            .map(|l| l.strip_suffix('\r').unwrap_or(l).to_owned())
            .collect();
        TextEdit {
            lines,
            line: 0,
            col: 0,
            want: 0,
            top: 0,
            left: 0,
            dirty: false,
            crlf,
        }
    }

    /// The text as it is saved, with the file's own line endings.
    pub fn text(&self) -> String {
        self.lines.join(if self.crlf { "\r\n" } else { "\n" })
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// The cursor: line and character.
    pub fn cursor(&self) -> (usize, usize) {
        (self.line, self.col)
    }

    /// Up to `rows` lines from the top, with their numbers, each cut to `cols` characters from the left.
    pub fn visible(&self, rows: usize, cols: usize) -> Vec<(usize, String)> {
        self.lines
            .iter()
            .enumerate()
            .skip(self.top)
            .take(rows)
            .map(|(i, l)| (i, l.chars().skip(self.left).take(cols).collect()))
            .collect()
    }

    /// Keeps the cursor on screen: `rows` lines, `cols` characters.
    pub fn follow(&mut self, rows: usize, cols: usize) {
        let (rows, cols) = (rows.max(1), cols.max(4));
        if self.line < self.top {
            self.top = self.line;
        } else if self.line >= self.top + rows {
            self.top = self.line + 1 - rows;
        }
        if self.col < self.left {
            self.left = self.col.saturating_sub(cols / 4);
        } else if self.col >= self.left + cols {
            self.left = self.col + 1 + cols / 4 - cols;
        }
    }

    /// Scrolls by `lines` (down: positive), the cursor left where it is.
    pub fn scroll(&mut self, lines: isize, rows: usize) {
        let max = self.lines.len().saturating_sub(rows.max(1));
        self.top = (self.top as isize + lines).clamp(0, max as isize) as usize;
    }

    /// A click on the screen's `row` (from the top line), at character `col` (from the left one).
    pub fn click(&mut self, row: usize, col: usize) {
        self.line = (self.top + row).min(self.lines.len() - 1);
        self.col = (self.left + col).min(chars(&self.lines[self.line]));
        self.want = self.col;
    }

    fn set_col(&mut self, col: usize) {
        self.col = col;
        self.want = col;
    }

    /// Applies a key; `rows` is the page's height for Page Up and Down. Answers whether the text changed.
    pub fn key(&mut self, key: Key, rows: usize) -> bool {
        let len = chars(&self.lines[self.line]);
        let changed = match key {
            Key::Text(text) => {
                self.insert(&text);
                true
            }
            Key::Tab => {
                self.insert(TAB);
                true
            }
            Key::Enter => {
                let line = &mut self.lines[self.line];
                let rest = line.split_off(byte(line, self.col));
                let indent: String = line.chars().take_while(|c| *c == ' ').collect();
                self.line += 1;
                self.lines.insert(self.line, format!("{indent}{rest}"));
                self.set_col(chars(&indent));
                true
            }
            Key::Backspace if self.col > 0 => {
                let line = &mut self.lines[self.line];
                let at = byte(line, self.col - 1);
                line.remove(at);
                self.set_col(self.col - 1);
                true
            }
            Key::Backspace if self.line > 0 => {
                let line = self.lines.remove(self.line);
                self.line -= 1;
                let col = chars(&self.lines[self.line]);
                self.lines[self.line].push_str(&line);
                self.set_col(col);
                true
            }
            Key::Delete if self.col < len => {
                let line = &mut self.lines[self.line];
                let at = byte(line, self.col);
                line.remove(at);
                true
            }
            Key::Delete if self.line + 1 < self.lines.len() => {
                let next = self.lines.remove(self.line + 1);
                self.lines[self.line].push_str(&next);
                true
            }
            Key::Backspace | Key::Delete => false,
            Key::Left if self.col > 0 => {
                self.set_col(self.col - 1);
                false
            }
            Key::Left if self.line > 0 => {
                self.line -= 1;
                self.set_col(chars(&self.lines[self.line]));
                false
            }
            Key::Right if self.col < len => {
                self.set_col(self.col + 1);
                false
            }
            Key::Right if self.line + 1 < self.lines.len() => {
                self.line += 1;
                self.set_col(0);
                false
            }
            Key::Left | Key::Right => false,
            Key::Up => self.go(self.line.saturating_sub(1)),
            Key::Down => self.go(self.line + 1),
            Key::PageUp => self.go(self.line.saturating_sub(rows.max(1))),
            Key::PageDown => self.go(self.line + rows.max(1)),
            Key::Home => {
                // Home goes to the indentation first, then to the line's start.
                let indent = self.lines[self.line]
                    .chars()
                    .take_while(|c| c.is_whitespace())
                    .count();
                self.set_col(if self.col == indent { 0 } else { indent });
                false
            }
            Key::End => {
                self.set_col(len);
                false
            }
            Key::Start => {
                self.line = 0;
                self.set_col(0);
                false
            }
            Key::Finish => {
                self.line = self.lines.len() - 1;
                self.set_col(chars(&self.lines[self.line]));
                false
            }
        };
        self.dirty |= changed;
        changed
    }

    fn go(&mut self, line: usize) -> bool {
        self.line = line.min(self.lines.len() - 1);
        self.col = self.want.min(chars(&self.lines[self.line]));
        false
    }

    /// Typed or pasted text: its line breaks make new lines; other control characters are dropped.
    fn insert(&mut self, text: &str) {
        let text = text.replace("\r\n", "\n").replace('\t', TAB);
        let mut parts = text.split('\n');
        let first: String = parts
            .next()
            .unwrap_or_default()
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        let line = &mut self.lines[self.line];
        let at = byte(line, self.col);
        let rest = line.split_off(at);
        line.push_str(&first);
        let mut col = self.col + chars(&first);
        for part in parts {
            let part: String = part.chars().filter(|c| !c.is_control()).collect();
            self.line += 1;
            col = chars(&part);
            self.lines.insert(self.line, part);
        }
        self.lines[self.line].push_str(&rest);
        self.set_col(col);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_comes_back_as_it_was_with_its_line_endings() {
        for text in ["", "a", "a\nb\n", "a\r\nб\r\n", "x\n\n"] {
            assert_eq!(TextEdit::new(text).text(), text);
        }
    }

    #[test]
    fn typing_and_deleting_work_on_characters_not_bytes() {
        let mut t = TextEdit::new("привет");
        t.key(Key::End, 10);
        t.key(Key::Backspace, 10);
        t.key(Key::Text("ы!".into()), 10);
        assert_eq!(t.text(), "привеы!");
        t.key(Key::Home, 10);
        t.key(Key::Delete, 10);
        assert_eq!(t.text(), "ривеы!");
        assert!(t.dirty);
    }

    #[test]
    fn enter_keeps_the_indentation_and_backspace_joins_lines() {
        let mut t = TextEdit::new("[gpu]\n    enabled = true");
        t.key(Key::Down, 10);
        t.key(Key::End, 10);
        t.key(Key::Enter, 10);
        t.key(Key::Text("ram_mb = 0".into()), 10);
        assert_eq!(t.text(), "[gpu]\n    enabled = true\n    ram_mb = 0");
        t.key(Key::Home, 10);
        t.key(Key::Home, 10);
        t.key(Key::Backspace, 10);
        assert_eq!(t.text(), "[gpu]\n    enabled = true    ram_mb = 0");
        assert_eq!(t.cursor(), (1, 18));
    }

    #[test]
    fn a_paste_makes_its_lines_and_the_cursor_ends_after_it() {
        let mut t = TextEdit::new("ab");
        t.key(Key::Right, 10);
        t.key(Key::Text("1\r\n2\n3".into()), 10);
        assert_eq!(t.text(), "a1\n2\n3b");
        assert_eq!(t.cursor(), (2, 1));
    }

    #[test]
    fn moving_up_and_down_keeps_the_column() {
        let mut t = TextEdit::new("long line\nx\nlong line");
        t.key(Key::End, 10);
        t.key(Key::Down, 10);
        assert_eq!(t.cursor(), (1, 1));
        t.key(Key::Down, 10);
        assert_eq!(t.cursor(), (2, 9));
    }

    #[test]
    fn only_the_lines_on_screen_are_drawn_and_the_cursor_stays_on_it() {
        let text: Vec<String> = (0..100).map(|i| format!("line {i}")).collect();
        let mut t = TextEdit::new(&text.join("\n"));
        t.key(Key::PageDown, 20);
        t.key(Key::PageDown, 20);
        t.follow(20, 40);
        assert_eq!(t.cursor().0, 40);
        let shown = t.visible(20, 40);
        assert_eq!(shown.len(), 20);
        assert_eq!(shown.last().unwrap().0, 40);
        t.click(0, 3);
        assert_eq!(t.cursor(), (21, 3));
        t.scroll(500, 20);
        assert_eq!(t.top, 80);
    }
}
