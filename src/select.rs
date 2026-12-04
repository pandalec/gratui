use std::io::{self, Write};
use std::ops::RangeInclusive;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;

// Screen coordinates in terminal columns/rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Selection {
    anchor: (u16, u16),
    head: (u16, u16),
}

impl Selection {
    pub(crate) fn new(anchor: (u16, u16), head: (u16, u16)) -> Self {
        Self { anchor, head }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.anchor != self.head
    }

    // Stream order like a terminal: from the earlier point to the
    // later one, with partial first and last lines and full lines
    // between them. Everything is clamped to `area`, so pane borders
    // and neighbouring panes never enter a selection.
    pub(crate) fn line_ranges(&self, area: Rect) -> Vec<(u16, RangeInclusive<u16>)> {
        if area.width == 0 || area.height == 0 {
            return Vec::new();
        }
        let (start, end) = if (self.anchor.1, self.anchor.0) <= (self.head.1, self.head.0) {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        };
        let left = area.x;
        let right = area.x + area.width - 1;
        let first_row = start.1.max(area.y);
        let last_row = end.1.min(area.y + area.height - 1);
        if first_row > last_row {
            return Vec::new();
        }
        (first_row..=last_row)
            .filter_map(|row| {
                let columns = if start.1 == end.1 {
                    let lo = start.0.min(end.0).max(left);
                    let hi = start.0.max(end.0).min(right);
                    lo..=hi
                } else if row == start.1 {
                    start.0.max(left)..=right
                } else if row == end.1 {
                    left..=end.0.min(right)
                } else {
                    left..=right
                };
                (columns.start() <= columns.end()).then_some((row, columns))
            })
            .collect()
    }
}

// The text currently on screen, kept per frame so a selection can be
// copied without re-deriving what the widgets rendered.
#[derive(Default)]
pub(crate) struct Screen {
    rows: Vec<Vec<String>>,
}

impl Screen {
    pub(crate) fn capture(buffer: &Buffer) -> Self {
        let area = buffer.area;
        let mut rows = Vec::with_capacity(area.height as usize);
        for y in 0..area.height {
            let row = (0..area.width)
                .map(|x| buffer[(x, y)].symbol().to_string())
                .collect();
            rows.push(row);
        }
        Self { rows }
    }

    pub(crate) fn text(&self, selection: &Selection, area: Rect) -> String {
        selection
            .line_ranges(area)
            .into_iter()
            .filter_map(|(row, columns)| {
                let cells = self.rows.get(row as usize)?;
                let start = *columns.start() as usize;
                let end = (*columns.end() as usize).min(cells.len() - 1);
                let line = if start <= end {
                    cells[start..=end].concat()
                } else {
                    String::new()
                };
                Some(line.trim_end().to_string())
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

// OSC 52 asks the terminal itself to own the clipboard, so it also
// works over ssh; terminals without support simply ignore it.
pub(crate) fn copy_to_clipboard(text: &str) -> io::Result<()> {
    let mut stdout = io::stdout();
    stdout.write_all(b"\x1b]52;c;")?;
    stdout.write_all(base64(text.as_bytes()).as_bytes())?;
    stdout.write_all(b"\x07")?;
    stdout.flush()
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut triple = [0u8; 3];
        triple[..chunk.len()].copy_from_slice(chunk);
        let bits =
            (u32::from(triple[0]) << 16) | (u32::from(triple[1]) << 8) | u32::from(triple[2]);
        out.push(ALPHABET[(bits >> 18 & 63) as usize] as char);
        out.push(ALPHABET[(bits >> 12 & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            ALPHABET[(bits >> 6 & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            ALPHABET[(bits & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    fn screen(rows: &[&str]) -> (Screen, Rect) {
        let mut buffer = Buffer::empty(Rect::new(0, 0, rows[0].len() as u16, rows.len() as u16));
        for (y, row) in rows.iter().enumerate() {
            for (x, symbol) in row.chars().enumerate() {
                buffer[(x as u16, y as u16)].set_symbol(&symbol.to_string());
            }
        }
        (Screen::capture(&buffer), buffer.area)
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"a"), "YQ==");
        assert_eq!(base64(b"ab"), "YWI=");
        assert_eq!(base64(b"abc"), "YWJj");
        assert_eq!(base64(b"hello world"), "aGVsbG8gd29ybGQ=");
    }

    #[test]
    fn single_line_selection_copies_the_dragged_range() {
        let (screen, area) = screen(&["build successful", "FAILED"]);
        let selection = Selection::new((6, 0), (12, 0));
        assert_eq!(screen.text(&selection, area), "success");
    }

    #[test]
    fn multi_line_selection_spans_partial_end_lines() {
        let (screen, area) = screen(&["error in foo", "and in bar", "end"]);
        let selection = Selection::new((9, 0), (2, 2));
        assert_eq!(screen.text(&selection, area), "foo\nand in bar\nend");
    }

    #[test]
    fn selection_copies_the_same_text_in_both_drag_directions() {
        let (screen, area) = screen(&["alpha", "beta", "gamma"]);
        let forward = Selection::new((0, 0), (3, 1));
        let backward = Selection::new((3, 1), (0, 0));
        assert_eq!(screen.text(&forward, area), screen.text(&backward, area));
    }

    #[test]
    fn trailing_padding_is_trimmed_but_blank_lines_are_kept() {
        let (screen, area) = screen(&["alpha   ", "        ", "gamma   "]);
        let selection = Selection::new((0, 0), (4, 2));
        assert_eq!(screen.text(&selection, area), "alpha\n\ngamma");
    }

    #[test]
    fn selection_clamps_to_the_pane_and_skips_borders() {
        let (screen, _) = screen(&["│build ok│", "│failed  │", "│done    │"]);
        let inner = Rect::new(1, 0, 8, 3);
        let selection = Selection::new((0, 0), (9, 2));
        assert_eq!(screen.text(&selection, inner), "build ok\nfailed\ndone");
    }

    #[test]
    fn selection_outside_the_pane_copies_nothing() {
        let (screen, _) = screen(&["alpha", "beta"]);
        let selection = Selection::new((0, 0), (4, 1));
        let inner = Rect::new(0, 5, 5, 2);
        assert_eq!(screen.text(&selection, inner), "");
    }

    #[test]
    fn zero_width_selection_is_inactive() {
        let selection = Selection::new((2, 1), (2, 1));
        assert!(!selection.is_active());
    }
}
