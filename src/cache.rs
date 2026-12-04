use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Line;
use serde::{Deserialize, Serialize};

use crate::ansi::{AnsiParser, Parsed};
use crate::gradle::GradleTask;

pub const CACHE_VERSION: u64 = 1;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedRun {
    pub task: String,
    /// "ok" | "fail" | "interrupted" | "killed"; a quit mid-run is
    /// cached as killed.
    pub status: String,
    pub exit_code: i32,
    pub duration_ms: u64,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheData {
    #[serde(default)]
    pub version: u64,
    #[serde(default)]
    pub working_dir: String,
    #[serde(default)]
    pub written_at: u64,
    pub show_all_tasks: bool,
    pub focus: String,
    pub last_list: String,
    pub selected_task: usize,
    pub selected_run: usize,
    pub tasks: Vec<GradleTask>,
    pub runs: Vec<CachedRun>,
}

// One cache file per project directory, named by an FNV-1a hash of
// the canonical path so projects never share a file.
pub(crate) fn cache_path(dir: &Path) -> PathBuf {
    let canonical = dir.canonicalize().unwrap_or_else(|_| dir.to_path_buf());
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in canonical.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    std::env::temp_dir().join(format!("gratui-cache-{hash:016x}.toml"))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since_epoch| since_epoch.as_secs())
        .unwrap_or(0)
}

pub fn save(dir: &Path, mut data: CacheData) -> io::Result<()> {
    data.version = CACHE_VERSION;
    data.working_dir = dir
        .canonicalize()
        .unwrap_or_else(|_| dir.to_path_buf())
        .display()
        .to_string();
    data.written_at = now_secs();
    let content = toml::to_string(&data).map_err(io::Error::other)?;
    std::fs::write(cache_path(dir), content)
}

pub fn load(dir: &Path, show_all_tasks: bool, ttl_hours: u64) -> Option<CacheData> {
    let path = cache_path(dir);
    let content = std::fs::read_to_string(&path).ok()?;
    let data: CacheData = toml::from_str(&content).ok()?;
    let canonical = dir
        .canonicalize()
        .map(|path| path.display().to_string())
        .ok()?;
    let expired = now_secs().saturating_sub(data.written_at) > ttl_hours.saturating_mul(3600);
    let valid = data.version == CACHE_VERSION
        && data.working_dir == canonical
        && data.show_all_tasks == show_all_tasks
        && !expired;
    if !valid {
        if expired {
            let _ = std::fs::remove_file(&path);
        }
        return None;
    }
    Some(data)
}

pub fn ansi_to_lines(text: &str) -> Vec<Line<'static>> {
    let mut parser = AnsiParser::new();
    let mut lines: Vec<Line<'static>> = parser
        .feed(text.as_bytes())
        .into_iter()
        .filter_map(|parsed| match parsed {
            Parsed::Line(line) => Some(line),
            Parsed::Progress(_) => None,
        })
        .collect();
    lines.extend(
        parser
            .finish()
            .into_iter()
            .filter_map(|parsed| match parsed {
                Parsed::Line(line) => Some(line),
                Parsed::Progress(_) => None,
            }),
    );
    lines
}

// Every span restates its full style so no SGR state leaks between
// spans on the way back.
pub fn lines_to_ansi(lines: &[Line<'static>]) -> String {
    let mut text = String::new();
    for line in lines {
        for span in &line.spans {
            text.push_str(&style_to_sgr(&span.style));
            text.push_str(&span.content);
        }
        text.push('\n');
    }
    text
}

fn style_to_sgr(style: &Style) -> String {
    let mut codes = vec!["0".to_string()];
    if style.add_modifier.contains(Modifier::BOLD) {
        codes.push("1".into());
    }
    if style.add_modifier.contains(Modifier::ITALIC) {
        codes.push("3".into());
    }
    if style.add_modifier.contains(Modifier::UNDERLINED) {
        codes.push("4".into());
    }
    if let Some(fg) = style.fg {
        codes.push(color_code(fg, true));
    }
    if let Some(bg) = style.bg {
        codes.push(color_code(bg, false));
    }
    format!("\x1b[{}m", codes.join(";"))
}

fn color_code(color: Color, foreground: bool) -> String {
    let (base, bright_base, ext) = if foreground {
        (30, 90, 38)
    } else {
        (40, 100, 48)
    };
    match color {
        Color::Reset => (if foreground { 39 } else { 49 }).to_string(),
        Color::Black => base.to_string(),
        Color::Red => (base + 1).to_string(),
        Color::Green => (base + 2).to_string(),
        Color::Yellow => (base + 3).to_string(),
        Color::Blue => (base + 4).to_string(),
        Color::Magenta => (base + 5).to_string(),
        Color::Cyan => (base + 6).to_string(),
        Color::Gray => (base + 7).to_string(),
        Color::DarkGray => bright_base.to_string(),
        Color::LightRed => (bright_base + 1).to_string(),
        Color::LightGreen => (bright_base + 2).to_string(),
        Color::LightYellow => (bright_base + 3).to_string(),
        Color::LightBlue => (bright_base + 4).to_string(),
        Color::LightMagenta => (bright_base + 5).to_string(),
        Color::LightCyan => (bright_base + 6).to_string(),
        Color::White => (bright_base + 7).to_string(),
        Color::Indexed(n) => format!("{ext};5;{n}"),
        Color::Rgb(red, green, blue) => format!("{ext};2;{red};{green};{blue}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::text::Span;

    fn data(tasks: usize, runs: usize) -> CacheData {
        CacheData {
            version: 0,
            working_dir: String::new(),
            written_at: 0,
            show_all_tasks: false,
            focus: "tasks".into(),
            last_list: "tasks".into(),
            selected_task: 0,
            selected_run: 0,
            tasks: (0..tasks)
                .map(|index| GradleTask {
                    category: "Build".into(),
                    name: format!("task{index}"),
                    description: None,
                    deprecated: false,
                })
                .collect(),
            runs: (0..runs)
                .map(|index| CachedRun {
                    task: format!("run{index}"),
                    status: "ok".into(),
                    exit_code: 0,
                    duration_ms: 1000,
                    output: "output\n".into(),
                })
                .collect(),
        }
    }

    fn test_dir(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("gratui-cache-test-{label}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn cleanup(dir: &Path) {
        let _ = std::fs::remove_file(cache_path(dir));
        let _ = std::fs::remove_dir_all(dir);
    }

    fn span(content: &str, style: Style) -> Line<'static> {
        Line::from(Span::styled(content.to_string(), style))
    }

    #[test]
    fn output_colors_survive_the_ansi_round_trip() {
        let lines = vec![
            Line::from(vec![
                Span::styled("green", Style::new().fg(Color::Green)),
                Span::styled(" plain", Style::new()),
            ]),
            span(
                "bold red",
                Style::new()
                    .fg(Color::LightRed)
                    .add_modifier(Modifier::BOLD),
            ),
            span(
                "true color",
                Style::new()
                    .fg(Color::Rgb(10, 20, 30))
                    .bg(Color::Indexed(202)),
            ),
            span("italic", Style::new().add_modifier(Modifier::ITALIC)),
            span(
                "underlined",
                Style::new().add_modifier(Modifier::UNDERLINED),
            ),
        ];
        let back = ansi_to_lines(&lines_to_ansi(&lines));
        assert_eq!(back.len(), 5);
        assert_eq!(back[0].spans[0].content, "green");
        assert_eq!(back[0].spans[0].style.fg, Some(Color::Green));
        assert_eq!(back[0].spans[1].style.fg, None, "default resets");
        assert_eq!(back[1].spans[0].content, "bold red");
        assert_eq!(back[1].spans[0].style.fg, Some(Color::LightRed));
        assert!(back[1].spans[0].style.add_modifier.contains(Modifier::BOLD));
        assert_eq!(back[2].spans[0].style.fg, Some(Color::Rgb(10, 20, 30)));
        assert_eq!(back[2].spans[0].style.bg, Some(Color::Indexed(202)));
        assert!(
            back[3].spans[0]
                .style
                .add_modifier
                .contains(Modifier::ITALIC)
        );
        assert!(
            back[4].spans[0]
                .style
                .add_modifier
                .contains(Modifier::UNDERLINED)
        );
    }

    #[test]
    fn bold_does_not_leak_into_the_next_span() {
        let lines = vec![Line::from(vec![
            Span::styled("bold", Style::new().add_modifier(Modifier::BOLD)),
            Span::styled(" plain", Style::new()),
        ])];
        let back = ansi_to_lines(&lines_to_ansi(&lines));
        assert!(
            back[0].spans[1].style.add_modifier.is_empty(),
            "each span must restate its full style"
        );
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = test_dir("roundtrip");
        save(&dir, data(2, 1)).unwrap();

        let loaded = load(&dir, false, 24).unwrap();
        assert_eq!(loaded.version, CACHE_VERSION);
        assert_eq!(loaded.tasks.len(), 2);
        assert_eq!(loaded.runs.len(), 1);
        assert_eq!(loaded.runs[0].task, "run0");
        assert_eq!(
            loaded.working_dir,
            dir.canonicalize().unwrap().display().to_string()
        );

        assert!(load(&dir, true, 24).is_none());
        let other = test_dir("other");
        assert!(load(&other, false, 24).is_none());

        cleanup(&dir);
        cleanup(&other);
    }

    #[test]
    fn expired_cache_is_ignored_and_removed() {
        let dir = test_dir("expired");
        let mut stale = data(1, 1);
        stale.written_at = now_secs().saturating_sub(2 * 3600);
        let content = toml::to_string(&stale).unwrap();
        let path = cache_path(&dir);
        std::fs::write(&path, content).unwrap();

        assert!(load(&dir, false, 1).is_none(), "cache older than the TTL");
        assert!(!path.exists(), "an expired cache file is removed");

        save(&dir, data(1, 0)).unwrap();
        assert!(load(&dir, false, 1).is_some());

        cleanup(&dir);
    }

    #[test]
    fn cache_files_are_per_directory() {
        let one = test_dir("per-a");
        let two = test_dir("per-b");
        assert_ne!(cache_path(&one), cache_path(&two));
        save(&one, data(1, 0)).unwrap();
        assert!(load(&one, false, 24).is_some());
        assert!(load(&two, false, 24).is_none(), "no shared file");

        cleanup(&one);
        cleanup(&two);
    }
}
