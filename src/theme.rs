use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ratatui::style::Color;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    Dark,
    Light,
}

impl Flavor {
    pub fn from_luminance(luminance: f64) -> Self {
        if luminance > 0.5 {
            Flavor::Light
        } else {
            Flavor::Dark
        }
    }

    pub fn resolve(configured: &str) -> Self {
        match configured {
            "light" => Flavor::Light,
            "dark" => Flavor::Dark,
            _ => detect(),
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Theme {
    pub primary: Color,
    pub mauve: Color,
    pub secondary: Color,
    pub accent: Color,
    pub success: Color,
    pub error: Color,
    pub warning: Color,
    pub number: Color,
    pub text: Color,
    pub dim: Color,
    pub background: Color,
    pub selected: Color,
    pub selected_text: Color,
    pub border: Color,
}

impl Theme {
    pub(crate) fn built_in(flavor: Flavor) -> Self {
        match flavor {
            Flavor::Dark => Self::mocha(),
            Flavor::Light => Self::latte(),
        }
    }

    pub(crate) fn terminal(flavor: Flavor) -> Self {
        // The selection bar uses the built-in RGB pair: the terminal's
        // own blue is unknown, so ANSI Blue with white text can end up
        // unreadable in either flavor.
        let base = Self::built_in(flavor);
        Self {
            primary: Color::Yellow,
            mauve: Color::Magenta,
            secondary: Color::Cyan,
            accent: Color::Blue,
            success: Color::Green,
            error: Color::Red,
            warning: Color::Yellow,
            number: Color::Cyan,
            text: Color::Reset,
            dim: Color::DarkGray,
            background: Color::Reset,
            selected: base.selected,
            selected_text: base.selected_text,
            border: Color::DarkGray,
        }
    }

    fn mocha() -> Self {
        Self {
            primary: Color::Rgb(249, 226, 175),
            mauve: Color::Rgb(203, 166, 247),
            secondary: Color::Rgb(116, 199, 236),
            accent: Color::Rgb(137, 180, 250),
            success: Color::Rgb(166, 227, 161),
            error: Color::Rgb(243, 139, 168),
            warning: Color::Rgb(249, 226, 175),
            number: Color::Rgb(250, 179, 135),
            text: Color::Rgb(205, 214, 244),
            dim: Color::Rgb(147, 153, 178),
            background: Color::Rgb(17, 17, 17),
            selected: Color::Rgb(137, 180, 250),
            selected_text: Color::Rgb(17, 17, 17),
            border: Color::Rgb(127, 132, 156),
        }
    }

    fn latte() -> Self {
        Self {
            primary: Color::Rgb(223, 142, 29),
            mauve: Color::Rgb(136, 57, 239),
            secondary: Color::Rgb(32, 159, 181),
            accent: Color::Rgb(30, 102, 245),
            success: Color::Rgb(64, 160, 43),
            error: Color::Rgb(210, 15, 57),
            warning: Color::Rgb(223, 142, 29),
            number: Color::Rgb(254, 100, 11),
            text: Color::Rgb(76, 79, 105),
            dim: Color::Rgb(124, 127, 147),
            background: Color::Rgb(250, 250, 251),
            selected: Color::Rgb(30, 102, 245),
            selected_text: Color::Rgb(250, 250, 251),
            border: Color::Rgb(140, 143, 161),
        }
    }

    pub(crate) fn from_yazi(content: &str, detected: Flavor) -> Result<Self, toml::de::Error> {
        // A document parses into Table; Value::from_str only takes a
        // single TOML value since toml 1.x.
        let doc: toml::Table = content.parse()?;
        let base_flavor = yazi_flavor(&doc).unwrap_or(detected);
        let mut theme = Self::built_in(base_flavor);

        if let Some(c) = field_color(&doc, "app", "overall", "bg") {
            theme.background = c;
        }
        if let Some(c) = field_color(&doc, "mgr", "border_style", "fg") {
            theme.border = c;
        }
        if let Some(c) = field_color(&doc, "tabs", "inactive", "fg") {
            theme.text = c;
        }
        if let Some(c) = field_color(&doc, "mode", "normal_alt", "fg") {
            theme.dim = c;
        }
        if let Some(c) = field_color(&doc, "mode", "normal_main", "fg") {
            theme.primary = c;
        }
        if let Some(c) = field_color(&doc, "mode", "select_main", "fg") {
            theme.mauve = c;
        }
        if let Some(c) = field_color(&doc, "mgr", "cwd", "fg") {
            theme.secondary = c;
        }
        if let Some(c) = field_color(&doc, "indicator", "current", "bg")
            .or_else(|| field_color(&doc, "mgr", "marker_selected", "fg"))
        {
            theme.accent = c;
            theme.selected = c;
        }
        if let Some(c) = field_color(&doc, "mgr", "marker_copied", "fg") {
            theme.success = c;
        }
        if let Some(c) = field_color(&doc, "mgr", "marker_cut", "fg") {
            theme.error = c;
        }
        if let Some(c) = field_color(&doc, "mgr", "find_keyword", "fg") {
            theme.warning = c;
        }

        theme.selected_text = theme.background;

        Ok(theme)
    }

    pub(crate) fn load_path(path: &Path, detected: Flavor) -> Self {
        if !path.exists() {
            return Self::terminal(detected);
        }
        let content = match std::fs::read_to_string(path) {
            Ok(content) => content,
            Err(e) => {
                eprintln!(
                    "Warning: failed to read theme '{}': {e}; using terminal colors",
                    path.display()
                );
                return Self::terminal(detected);
            }
        };

        match Self::from_yazi(&content, detected) {
            Ok(theme) => theme,
            Err(e) => {
                eprintln!(
                    "Warning: failed to parse theme '{}': {e}; using terminal colors",
                    path.display()
                );
                Self::terminal(detected)
            }
        }
    }

    pub(crate) fn file_flavor(path: &Path) -> Option<Flavor> {
        let content = std::fs::read_to_string(path).ok()?;
        let doc: toml::Table = content.parse().ok()?;
        yazi_flavor(&doc)
    }

    pub(crate) fn status_color(&self, status: &crate::runner::RunStatus) -> Color {
        match status {
            crate::runner::RunStatus::Running => self.warning,
            crate::runner::RunStatus::Finished(0) => self.success,
            crate::runner::RunStatus::Finished(_) => self.error,
            crate::runner::RunStatus::Interrupted => self.mauve,
            crate::runner::RunStatus::Terminated => self.error,
        }
    }
}

fn field_color(doc: &toml::Table, section: &str, key: &str, attr: &str) -> Option<Color> {
    parse_hex(
        doc.get(section)?
            .as_table()?
            .get(key)?
            .as_table()?
            .get(attr)?
            .as_str()?,
    )
}

fn yazi_flavor(doc: &toml::Table) -> Option<Flavor> {
    let Color::Rgb(r, g, b) = field_color(doc, "app", "overall", "bg")? else {
        return None;
    };
    let luminance = 0.2126 * f64::from(r) / 255.0
        + 0.7152 * f64::from(g) / 255.0
        + 0.0722 * f64::from(b) / 255.0;
    Some(Flavor::from_luminance(luminance))
}

fn parse_hex(value: &str) -> Option<Color> {
    let hex = value.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |range: std::ops::Range<usize>| u8::from_str_radix(&hex[range], 16).ok();
    Some(Color::Rgb(channel(0..2)?, channel(2..4)?, channel(4..6)?))
}

pub(crate) fn expand_tilde(path: &str) -> PathBuf {
    match path.strip_prefix("~/") {
        Some(rest) => match std::env::var_os("HOME") {
            Some(home) => Path::new(&home).join(rest),
            None => PathBuf::from(path),
        },
        None => PathBuf::from(path),
    }
}

const QUERY_TIMEOUT: Duration = Duration::from_millis(150);

pub fn detect() -> Flavor {
    query_background_luminance()
        .map(Flavor::from_luminance)
        .unwrap_or(Flavor::Dark)
}

fn query_background_luminance() -> Option<f64> {
    // OSC 11 background query, then a CPR cursor report as the
    // sentinel that the terminal is done answering.
    let mut stdout = io::stdout();
    let _ = stdout.write_all(b"\x1b]11;?\x1b\\\x1b[6n");
    let _ = stdout.flush();

    let fd = libc::STDIN_FILENO;
    // SAFETY: plain fcntl on the stdin fd; the flags are restored below.
    let saved_flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    unsafe { libc::fcntl(fd, libc::F_SETFL, saved_flags | libc::O_NONBLOCK) };

    let deadline = Instant::now() + QUERY_TIMEOUT;
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 64];

    let result = loop {
        let n = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
        if n > 0 {
            buf.extend_from_slice(&chunk[..n as usize]);
            if let Some(luminance) = parse_osc_11(&buf) {
                break Some(luminance);
            }
            // A CPR answer without OSC data: the terminal does not
            // support the query, so stop instead of waiting it out.
            if buf.contains(&b'R') && buf.contains(&0x1b) {
                break None;
            }
        }
        if Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(Duration::from_millis(5));
    };

    unsafe { libc::fcntl(fd, libc::F_SETFL, saved_flags) };
    result
}

pub fn parse_osc_11(bytes: &[u8]) -> Option<f64> {
    let s = std::str::from_utf8(bytes).ok()?;
    let payload_start = s.find("rgb:")? + "rgb:".len();
    let payload_end = s[payload_start..]
        .find(['\x1b', '\u{7}'])
        .map(|i| payload_start + i)?;
    let payload = &s[payload_start..payload_end];

    let channels: Vec<f64> = payload
        .split('/')
        .map(|part| {
            let part = part.trim();
            if part.is_empty() || part.len() > 4 {
                return None;
            }
            if !part.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            let max = (1u64 << (part.len() * 4)) - 1;
            let value = u32::from_str_radix(part, 16).ok()? as f64;
            Some(value / max as f64)
        })
        .collect::<Option<Vec<_>>>()?;

    match channels.as_slice() {
        [r, g, b] => Some(0.2126 * r + 0.7152 * g + 0.0722 * b),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_osc_11_responses() {
        let round = |v: Option<f64>| v.map(|x| (x * 1000.0).round() / 1000.0);
        let dark = b"\x1b]11;rgb:1111/1111/1111\x1b\\";
        assert_eq!(round(parse_osc_11(dark)), Some(0.067));
        let light = b"\x1b]11;rgb:ffff/ffff/ffff\x1b\\";
        assert_eq!(round(parse_osc_11(light)), Some(1.0));
        let bel = b"\x1b]11;rgb:fa/fa/fa\x07";
        assert_eq!(round(parse_osc_11(bel)), Some(0.980));
    }

    #[test]
    fn rejects_malformed_responses() {
        assert_eq!(parse_osc_11(b"garbage"), None);
        assert_eq!(parse_osc_11(b"\x1b]11;rgb:zz/00/00\x1b\\"), None);
        assert_eq!(parse_osc_11(b"\x1b]11;rgb:1111/1111/1111"), None);
    }

    #[test]
    fn luminance_classifies_flavor() {
        assert_eq!(Flavor::from_luminance(0.0), Flavor::Dark);
        assert_eq!(Flavor::from_luminance(0.4), Flavor::Dark);
        assert_eq!(Flavor::from_luminance(0.6), Flavor::Light);
        assert_eq!(Flavor::from_luminance(1.0), Flavor::Light);
    }

    #[test]
    fn resolves_configured_flavor() {
        assert_eq!(Flavor::resolve("dark"), Flavor::Dark);
        assert_eq!(Flavor::resolve("light"), Flavor::Light);
        assert_eq!(Flavor::resolve("auto"), Flavor::Dark);
        assert_eq!(Flavor::resolve("bogus"), Flavor::Dark);
    }

    #[test]
    fn built_in_flavors_have_distinct_palettes() {
        let dark = Theme::built_in(Flavor::Dark);
        let light = Theme::built_in(Flavor::Light);
        assert_ne!(dark.text, light.text);
        assert_ne!(dark.background, light.background);
        assert_ne!(dark.border, light.border);
        assert_ne!(dark.accent, light.accent);
        assert_ne!(dark.text, dark.background);
        assert_ne!(light.text, light.background);
    }

    const YAZI_MOCHA: &str = r##"
[app]
overall = { bg = "#111111" }

[mgr]
cwd = { fg = "#74c7ec" }
find_keyword = { fg = "#f9e2af", italic = true }
marker_copied = { fg = "#a6e3a1", bg = "#a6e3a1" }
marker_cut = { fg = "#f38ba8", bg = "#f38ba8" }
marker_selected = { fg = "#89b4fa", bg = "#89b4fa" }
border_symbol = "│"
border_style = { fg = "#7f849c" }

[tabs]
active = { fg = "#111111", bg = "#cdd6f4", bold = true }
inactive = { fg = "#cdd6f4", bg = "#45475a" }

[mode]
normal_main = { fg = "#f9e2af", bold = true }
normal_alt = { fg = "#9399b2" }
select_main = { fg = "#cba6f7", bold = true }

[indicator]
current = { fg = "#111111", bg = "#89b4fa" }
"##;

    #[test]
    fn yazi_theme_is_parsed_into_palette() {
        let theme = Theme::from_yazi(YAZI_MOCHA, Flavor::Dark).unwrap();
        assert_eq!(theme.background, Color::Rgb(17, 17, 17));
        assert_eq!(theme.border, Color::Rgb(127, 132, 156));
        assert_eq!(theme.text, Color::Rgb(205, 214, 244));
        assert_eq!(theme.dim, Color::Rgb(147, 153, 178));
        assert_eq!(theme.primary, Color::Rgb(249, 226, 175));
        assert_eq!(theme.mauve, Color::Rgb(203, 166, 247));
        assert_eq!(theme.secondary, Color::Rgb(116, 199, 236));
        assert_eq!(theme.accent, Color::Rgb(137, 180, 250));
        assert_eq!(theme.selected, Color::Rgb(137, 180, 250));
        assert_eq!(theme.success, Color::Rgb(166, 227, 161));
        assert_eq!(theme.error, Color::Rgb(243, 139, 168));
        assert_eq!(theme.warning, Color::Rgb(249, 226, 175));
    }

    #[test]
    fn yazi_theme_missing_fields_fall_back() {
        let theme =
            Theme::from_yazi("[app]\noverall = { bg = \"#ffffff\" }\n", Flavor::Dark).unwrap();
        assert_eq!(theme.background, Color::Rgb(255, 255, 255));
        assert_eq!(theme.text, Theme::built_in(Flavor::Light).text);
        assert_eq!(theme.accent, Theme::built_in(Flavor::Light).accent);
        assert_eq!(theme.number, Theme::built_in(Flavor::Light).number);
    }

    #[test]
    fn invalid_yazi_theme_is_rejected() {
        assert!(Theme::from_yazi("not [ valid toml", Flavor::Dark).is_err());
        let theme = Theme::from_yazi("[app]\noverall = { bg = \"nope\" }\n", Flavor::Dark).unwrap();
        assert_eq!(theme.background, Theme::built_in(Flavor::Dark).background);
    }

    #[test]
    fn tilde_expands_to_home() {
        let _home = crate::app::test_env::HOME.lock().unwrap();
        unsafe {
            let saved = std::env::var("HOME").ok();
            std::env::remove_var("HOME");
            assert_eq!(
                expand_tilde("~/yazi/theme.toml"),
                PathBuf::from("~/yazi/theme.toml")
            );
            assert_eq!(
                expand_tilde("/abs/theme.toml"),
                PathBuf::from("/abs/theme.toml")
            );
            std::env::set_var("HOME", "/home/tester");
            assert_eq!(
                expand_tilde("~/yazi/theme.toml"),
                PathBuf::from("/home/tester/yazi/theme.toml")
            );
            match saved {
                Some(home) => std::env::set_var("HOME", home),
                None => std::env::remove_var("HOME"),
            }
        }
    }

    #[test]
    fn file_flavor_reads_the_files_own_background() {
        let path =
            std::env::temp_dir().join(format!("gratui-theme-flavor-{}.toml", std::process::id()));
        std::fs::write(&path, "[app]\noverall = { bg = \"#fafafb\" }\n").unwrap();
        assert_eq!(Theme::file_flavor(&path), Some(Flavor::Light));
        assert_eq!(Theme::file_flavor(&path.join("missing")), None);
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn missing_theme_file_uses_terminal_colors() {
        let missing = expand_tilde("~/gratui-test-no-such-theme.toml");
        let theme = Theme::load_path(&missing, Flavor::Dark);
        assert_eq!(theme.text, Color::Reset, "text follows the terminal fg");
        assert_eq!(theme.background, Color::Reset);
        assert_eq!(theme.accent, Color::Blue);
        assert_eq!(theme.success, Color::Green);
        assert_eq!(theme.error, Color::Red);
    }

    #[test]
    fn terminal_palette_uses_ansi_presets() {
        let theme = Theme::terminal(Flavor::Dark);
        assert_eq!(theme.primary, Color::Yellow);
        assert_eq!(theme.mauve, Color::Magenta);
        assert_eq!(theme.secondary, Color::Cyan);
        assert_eq!(theme.selected, Theme::built_in(Flavor::Dark).selected);
        assert_eq!(theme.dim, Color::DarkGray);
    }

    #[test]
    fn selected_text_contrasts_with_selection() {
        let dark = Theme::built_in(Flavor::Dark);
        assert_eq!(dark.selected_text, dark.background);
        assert_ne!(dark.selected_text, dark.selected);
        let light = Theme::built_in(Flavor::Light);
        assert_eq!(light.selected_text, light.background);
        assert_ne!(light.selected_text, light.selected);
        assert_eq!(
            Theme::terminal(Flavor::Dark).selected_text,
            Theme::built_in(Flavor::Dark).selected_text
        );
        assert_eq!(
            Theme::terminal(Flavor::Light).selected_text,
            Theme::built_in(Flavor::Light).selected_text
        );
    }

    #[test]
    fn theme_file_background_decides_base_flavor() {
        let latte = "[app]\noverall = { bg = \"#fafafb\" }\n";
        let theme = Theme::from_yazi(latte, Flavor::Dark).unwrap();
        assert_eq!(theme.background, Color::Rgb(250, 250, 251));
        assert_eq!(theme.selected_text, Color::Rgb(250, 250, 251));
        assert_eq!(theme.number, Color::Rgb(254, 100, 11), "latte base");

        let mocha = "[app]\noverall = { bg = \"#111111\" }\n";
        let theme = Theme::from_yazi(mocha, Flavor::Light).unwrap();
        assert_eq!(theme.number, Color::Rgb(250, 179, 135), "mocha base");
    }

    #[test]
    fn loads_the_users_yazi_theme_files() {
        let cases = [
            (
                "~/.config/yazi/catppuccin-mocha-blue.toml",
                Color::Rgb(17, 17, 17),
                Color::Rgb(250, 179, 135),
            ),
            (
                "~/.config/yazi/catppuccin-latte-blue.toml",
                Color::Rgb(250, 250, 251),
                Color::Rgb(254, 100, 11),
            ),
        ];
        for (path, background, number) in cases {
            let expanded = expand_tilde(path);
            if std::fs::read_to_string(&expanded).is_err() {
                continue;
            }
            let theme = Theme::load_path(&expanded, Flavor::Dark);
            assert_eq!(theme.background, background, "{path}: background");
            assert_eq!(theme.number, number, "{path}: unmapped field base");
        }
    }
}
