use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};

#[derive(Debug, Default, PartialEq, Eq)]
enum State {
    #[default]
    Text,
    Escape,
    Csi,
    Osc,
    OscEscape,
    // A pty turns `\n` into `\r\n`, so a bare `\r` only starts a
    // redraw when no `\n` follows.
    CarriageReturn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Progress {
    pub percent: u8,
    pub phase: String,
}

#[derive(Debug)]
pub(crate) enum Parsed {
    Line(Line<'static>),
    Progress(Progress),
}

#[derive(Debug, Default)]
pub(crate) struct AnsiParser {
    spans: Vec<(Style, Vec<u8>)>,
    current_style: Style,
    escape_params: Vec<u8>,
    state: State,
    // Gradle's rich console floats a 2-line status area (progress bar
    // plus operation label) above the scrolling log and redraws it
    // with relative cursor moves. The cursor's row relative to the
    // log line: 0 is the log, -1 and -2 are that area.
    row_offset: i8,
}

impl AnsiParser {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn feed(&mut self, bytes: &[u8]) -> Vec<Parsed> {
        let mut out = Vec::new();
        for &byte in bytes {
            match self.state {
                State::Text => match byte {
                    0x1b => self.state = State::Escape,
                    b'\r' => self.state = State::CarriageReturn,
                    b'\n' => self.end_of_line(&mut out),
                    other => self.push_byte(other),
                },
                State::Escape => match byte {
                    b'[' => {
                        self.escape_params.clear();
                        self.state = State::Csi;
                    }
                    b']' => self.state = State::Osc,
                    _ => self.state = State::Text,
                },
                State::Csi => {
                    if (0x20..=0x3f).contains(&byte) {
                        self.escape_params.push(byte);
                    } else if (0x40..=0x7e).contains(&byte) {
                        self.apply_csi(byte, &mut out);
                        self.state = State::Text;
                    } else {
                        self.state = State::Text;
                    }
                }
                State::CarriageReturn => match byte {
                    b'\n' => {
                        self.end_of_line(&mut out);
                        self.state = State::Text;
                    }
                    0x1b => {
                        self.truncate_line();
                        self.state = State::Escape;
                    }
                    b'\r' => {}
                    other => {
                        self.truncate_line();
                        self.state = State::Text;
                        self.push_byte(other);
                    }
                },
                State::Osc => match byte {
                    0x07 => self.state = State::Text,
                    0x1b => self.state = State::OscEscape,
                    _ => {}
                },
                State::OscEscape => {
                    self.state = if byte == b'\\' {
                        State::Text
                    } else {
                        State::Osc
                    };
                }
            }
        }
        out
    }

    pub(crate) fn finish(&mut self) -> Vec<Parsed> {
        if self.spans.is_empty() {
            return Vec::new();
        }
        vec![Parsed::Line(self.take_line())]
    }

    fn apply_csi(&mut self, final_byte: u8, out: &mut Vec<Parsed>) {
        match final_byte {
            b'm' => self.apply_sgr(),
            b'A' => self.row_offset = (self.row_offset - self.csi_count(1)).max(-2),
            b'B' => self.row_offset = (self.row_offset + self.csi_count(1)).min(0),
            // A horizontal park ends a status-area redraw; the frame
            // becomes a progress event, the rest is chrome.
            b'D' => {
                if let Some(progress) = self.parse_progress() {
                    out.push(Parsed::Progress(progress));
                }
                self.truncate_line();
            }
            _ => {}
        }
    }

    fn csi_count(&self, default: i8) -> i8 {
        std::str::from_utf8(&self.escape_params)
            .ok()
            .and_then(|params| params.parse::<i8>().ok())
            .unwrap_or(default)
    }

    // Gradle also prints log lines over the status rows; those carry
    // content and still end in `\r\n`, so on the status rows only
    // non-empty lines count as log content.
    fn end_of_line(&mut self, out: &mut Vec<Parsed>) {
        if self.row_offset == 0 || !self.spans.is_empty() {
            out.push(Parsed::Line(self.take_line()));
        }
        self.row_offset = self.row_offset.min(0).saturating_add(1).min(0);
    }

    fn parse_progress(&self) -> Option<Progress> {
        let text = self.plain_text();
        let percent_at = text.find('%')?;
        let before = &text[..percent_at];
        let start = before
            .char_indices()
            .rev()
            .find(|(_, ch)| !ch.is_ascii_digit())
            .map_or(0, |(index, _)| index + 1);
        let percent = before[start..].parse().ok()?;
        let phase: String = text[percent_at + 1..]
            .trim_start()
            .chars()
            .take_while(|ch| ch.is_ascii_alphanumeric() || *ch == '-')
            .collect();
        (!phase.is_empty()).then_some(Progress { percent, phase })
    }

    fn plain_text(&self) -> String {
        let mut text = String::new();
        for (_, buffer) in &self.spans {
            text.push_str(&String::from_utf8_lossy(buffer));
        }
        text
    }

    fn push_byte(&mut self, byte: u8) {
        match self.spans.last_mut() {
            Some((style, buffer)) if *style == self.current_style => buffer.push(byte),
            _ => self.spans.push((self.current_style, vec![byte])),
        }
    }

    fn truncate_line(&mut self) {
        self.spans.clear();
    }

    fn take_line(&mut self) -> Line<'static> {
        let spans = std::mem::take(&mut self.spans);
        Line::from(
            spans
                .into_iter()
                .map(|(style, buffer)| {
                    Span::styled(String::from_utf8_lossy(&buffer).into_owned(), style)
                })
                .collect::<Vec<_>>(),
        )
    }

    fn apply_sgr(&mut self) {
        let params = String::from_utf8_lossy(&self.escape_params).into_owned();
        let mut codes = params
            .split(';')
            .map(|part| part.parse::<u16>().unwrap_or(0));
        self.current_style = apply_sgr(self.current_style, &mut codes);
    }
}

fn apply_sgr(mut style: Style, codes: &mut dyn Iterator<Item = u16>) -> Style {
    match codes.next() {
        // An empty sequence resets.
        None => return Style::default(),
        Some(code) => {
            style = apply_sgr_code(style, code, codes);
        }
    }
    while let Some(code) = codes.next() {
        style = apply_sgr_code(style, code, codes);
    }
    style
}

fn apply_sgr_code(mut style: Style, code: u16, codes: &mut dyn Iterator<Item = u16>) -> Style {
    match code {
        0 => Style::default(),
        1 => {
            style.add_modifier |= Modifier::BOLD;
            style
        }
        3 => {
            style.add_modifier |= Modifier::ITALIC;
            style
        }
        4 => {
            style.add_modifier |= Modifier::UNDERLINED;
            style
        }
        22 => {
            style.add_modifier &= !Modifier::BOLD;
            style
        }
        23 => {
            style.add_modifier &= !Modifier::ITALIC;
            style
        }
        24 => {
            style.add_modifier &= !Modifier::UNDERLINED;
            style
        }
        39 => style.fg(Color::Reset),
        49 => style.bg(Color::Reset),
        // 38;5;n and 38;2;r;g;b consume extra parameters (48... for
        // the background).
        38 | 48 => match extended_color(codes) {
            Some(color) if code == 38 => style.fg(color),
            Some(color) => style.bg(color),
            None => style,
        },
        _ => match basic_color(code) {
            Some(color) if (30..=37).contains(&code) || (90..=97).contains(&code) => {
                style.fg(color)
            }
            Some(color) => style.bg(color),
            None => style,
        },
    }
}

fn extended_color(codes: &mut dyn Iterator<Item = u16>) -> Option<Color> {
    match codes.next() {
        Some(5) => codes
            .next()
            .and_then(|n| u8::try_from(n).ok())
            .map(Color::Indexed),
        Some(2) => {
            let red = codes.next()?;
            let green = codes.next()?;
            let blue = codes.next()?;
            Some(Color::Rgb(
                u8::try_from(red).ok()?,
                u8::try_from(green).ok()?,
                u8::try_from(blue).ok()?,
            ))
        }
        _ => None,
    }
}

fn basic_color(code: u16) -> Option<Color> {
    let color = match code {
        30 | 40 => Color::Black,
        31 | 41 => Color::Red,
        32 | 42 => Color::Green,
        33 | 43 => Color::Yellow,
        34 | 44 => Color::Blue,
        35 | 45 => Color::Magenta,
        36 | 46 => Color::Cyan,
        37 | 47 => Color::Gray,
        90 | 100 => Color::DarkGray,
        91 | 101 => Color::LightRed,
        92 | 102 => Color::LightGreen,
        93 | 103 => Color::LightYellow,
        94 | 104 => Color::LightBlue,
        95 | 105 => Color::LightMagenta,
        96 | 106 => Color::LightCyan,
        97 | 107 => Color::White,
        _ => return None,
    };
    Some(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_all(bytes: &[u8]) -> Vec<Parsed> {
        let mut parser = AnsiParser::new();
        let mut events = parser.feed(bytes);
        events.extend(parser.finish());
        events
    }

    fn parse_lines(bytes: &[u8]) -> Vec<Line<'static>> {
        parse_all(bytes)
            .into_iter()
            .filter_map(|event| match event {
                Parsed::Line(line) => Some(line),
                Parsed::Progress(_) => None,
            })
            .collect()
    }

    fn plain(line: &Line<'static>) -> String {
        line.spans
            .iter()
            .map(|span| span.content.to_string())
            .collect()
    }

    fn progress(bytes: &[u8]) -> Vec<Progress> {
        parse_all(bytes)
            .into_iter()
            .filter_map(|event| match event {
                Parsed::Progress(progress) => Some(progress),
                Parsed::Line(_) => None,
            })
            .collect()
    }

    #[test]
    fn plain_lines_pass_through() {
        let lines = parse_lines(b"line one\nline two\n");
        assert_eq!(plain(&lines[0]), "line one");
        assert_eq!(plain(&lines[1]), "line two");
        assert_eq!(lines[0].spans.len(), 1);
    }

    #[test]
    fn sgr_colors_become_span_styles() {
        let lines = parse_lines(b"\x1b[32mgreen\x1b[0m plain\n");
        let line = &lines[0];
        assert_eq!(line.spans.len(), 2);
        assert_eq!(line.spans[0].content, "green");
        assert_eq!(line.spans[0].style.fg, Some(Color::Green));
        assert_eq!(line.spans[1].style.fg, None, "reset restores the default");
    }

    #[test]
    fn combined_and_extended_colors() {
        let lines = parse_lines(b"\x1b[1;38;5;202mbold orange\n");
        let span = &lines[0].spans[0];
        assert!(span.style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(span.style.fg, Some(Color::Indexed(202)));
        let lines = parse_lines(b"\x1b[38;2;10;20;30mtrue color\n");
        assert_eq!(lines[0].spans[0].style.fg, Some(Color::Rgb(10, 20, 30)));
    }

    #[test]
    fn carriage_return_keeps_only_the_final_redraw() {
        let lines = parse_lines(b"\rprogress 1%\rprogress 100%\ndone\n");
        assert_eq!(plain(&lines[0]), "progress 100%");
        assert_eq!(plain(&lines[1]), "done");
    }

    #[test]
    fn crlf_line_endings_are_not_treated_as_redraws() {
        let lines = parse_lines(b"hello\r\nworld\r\n");
        assert_eq!(plain(&lines[0]), "hello");
        assert_eq!(plain(&lines[1]), "world");
    }

    #[test]
    fn non_sgr_and_osc_sequences_are_skipped() {
        let lines = parse_lines(b"\x1b[2Kcursor\x1b[?25h stays\n\x1b]0;title\x07after osc\n");
        assert_eq!(plain(&lines[0]), "cursor stays");
        assert_eq!(plain(&lines[1]), "after osc");
    }

    #[test]
    fn style_survives_across_lines() {
        let lines = parse_lines(b"\x1b[31mred one\nred two\x1b[0m\n");
        assert_eq!(lines[0].spans[0].style.fg, Some(Color::Red));
        assert_eq!(lines[1].spans[0].style.fg, Some(Color::Red));
    }

    #[test]
    fn utf8_split_across_feeds_is_preserved() {
        let mut parser = AnsiParser::new();
        let mut events = parser.feed(b"gr\xC3");
        assert!(events.is_empty());
        events.extend(parser.feed(&[0xBC, b'n', b'\n']));
        let line = events.pop().expect("the utf8 line arrives");
        match line {
            Parsed::Line(line) => assert_eq!(plain(&line), "grün"),
            Parsed::Progress(_) => panic!("no status area was drawn"),
        }
    }

    #[test]
    fn bright_and_background_colors() {
        let lines = parse_lines(b"\x1b[93;44mwarn\n");
        let style = lines[0].spans[0].style;
        assert_eq!(style.fg, Some(Color::LightYellow));
        assert_eq!(style.bg, Some(Color::Blue));
    }

    #[test]
    fn gradle_status_area_frames_become_progress_events() {
        let bytes = b"\x1b[2A\x1b[1m\xe2\x94\x86\xe2\x96\x88\xe2\x96\x88\xe2\x96\x91\xc2\xb7\xc2\xb7\xe2\x94\x86\x1b[0;39;1m 75% EXECUTING [18s]\x1b[m\x1b[28D\x1b[1B\x1b[1m> :installAnsibleVenv\x1b[m\x1b[12D\x1b[1B\x1b[2A\x1b[1m\xe2\x94\x86\xe2\x96\x88\xe2\x96\x88\xe2\x96\x91\xc2\xb7\xc2\xb7\xe2\x94\x86\x1b[0;39;1m 77% EXECUTING [51s]\x1b[m\x1b[28D";
        let lines = parse_lines(bytes);
        assert!(lines.is_empty(), "the status area holds no log lines");
        let progress = progress(bytes);
        assert_eq!(progress.len(), 2);
        assert_eq!(
            progress[0],
            Progress {
                percent: 75,
                phase: "EXECUTING".into()
            }
        );
        assert_eq!(
            progress[1],
            Progress {
                percent: 77,
                phase: "EXECUTING".into()
            }
        );
    }

    #[test]
    fn gradle_task_line_written_over_the_status_area() {
        let bytes = b"\x1b[28D\x1b[2B\x1b[2A\x1b[0K\r\n\x1b[1m> Task :probeTask\x1b[m\x1b[0K\r\nstep 1 of probe\r\n";
        let lines = parse_lines(bytes);
        assert_eq!(lines.len(), 2);
        assert_eq!(plain(&lines[0]), "> Task :probeTask");
        assert_eq!(plain(&lines[1]), "step 1 of probe");
    }

    #[test]
    fn gradle_log_line_written_on_the_progress_row() {
        let bytes = b"\x1b[12D\x1b[1B\x1b[2Astep 3 of probe\x1b[0K\r\n\x1b[1B\x1b[0K\r\n\x1b[2A";
        let lines = parse_lines(bytes);
        assert_eq!(lines.len(), 2);
        assert_eq!(plain(&lines[0]), "step 3 of probe");
        assert_eq!(plain(&lines[1]), "", "the blank line stays blank");
    }

    #[test]
    fn gradle_waiting_frame_parses_as_progress() {
        let bytes =
            b"\x1b[2A\x1b[1m\xe2\x94\x86\xc2\xb7\xc2\xb7\xc2\xb7\xe2\x94\x86\x1b[0;39;1m 0% WAITING\x1b[m\x1b[28D\x1b[1B\x1b[1m> :probeTask\x1b[m\x1b[12D";
        assert_eq!(
            progress(bytes),
            vec![Progress {
                percent: 0,
                phase: "WAITING".into()
            }]
        );
        assert!(parse_lines(bytes).is_empty());
    }

    #[test]
    fn gradle_area_management_emits_nothing() {
        let bytes = b"\x1b[2B\x1b[2A\x1b[0K\r\n\x1b[32;1mBUILD SUCCESSFUL in 7s\x1b[0K\r\n";
        let lines = parse_lines(bytes);
        assert_eq!(lines.len(), 1);
        assert_eq!(plain(&lines[0]), "BUILD SUCCESSFUL in 7s");
    }
}
