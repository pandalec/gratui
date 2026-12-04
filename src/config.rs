use serde::{Deserialize, Serialize};
use std::io;
use xdg::BaseDirectories;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_true")]
    pub prefer_gradle_wrapper: bool,
    #[serde(default)]
    pub gradle_flags: Vec<String>,
    // The preset flags offered in the Shift-Enter modal.
    #[serde(default = "default_preset_flags")]
    pub preset_flags: Vec<String>,
    #[serde(default)]
    pub show_all_tasks: bool,
    #[serde(default = "default_flavor")]
    pub flavor: String,
    #[serde(default = "default_layout")]
    pub layout: String,
    #[serde(default = "default_strip_percent")]
    pub strip_percent: u8,
    #[serde(default = "default_true")]
    pub mouse: bool,
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default = "default_true")]
    pub cache: bool,
    #[serde(default = "default_cache_time_hours")]
    pub cache_time_hours: u64,
}

fn default_true() -> bool {
    true
}

fn default_flavor() -> String {
    "auto".to_string()
}

fn default_layout() -> String {
    "horizontal".to_string()
}

fn default_strip_percent() -> u8 {
    85
}

fn default_cache_time_hours() -> u64 {
    24
}

fn default_preset_flags() -> Vec<String> {
    [
        "--refresh-dependencies",
        "--stacktrace",
        "--rerun-tasks",
        "--offline",
        "--continue",
        "--parallel",
        "--info",
        "--dry-run",
    ]
    .into_iter()
    .map(str::to_string)
    .collect()
}

impl Default for Config {
    fn default() -> Self {
        Self {
            prefer_gradle_wrapper: default_true(),
            gradle_flags: Vec::new(),
            preset_flags: default_preset_flags(),
            show_all_tasks: false,
            flavor: default_flavor(),
            layout: default_layout(),
            strip_percent: default_strip_percent(),
            mouse: default_true(),
            theme: None,
            cache: default_true(),
            cache_time_hours: default_cache_time_hours(),
        }
    }
}

impl Config {
    // Tests share the /tmp/gradleproj directory; with the cache on
    // they would read and write each other's files.
    #[cfg(test)]
    pub(crate) fn test() -> Self {
        Self {
            cache: false,
            ..Self::default()
        }
    }

    pub fn load() -> Self {
        match BaseDirectories::with_prefix("gratui") {
            Ok(xdg_dirs) => {
                let config_path = xdg_dirs.find_config_file("config.toml");
                if let Some(path) = config_path
                    && let Ok(content) = std::fs::read_to_string(&path)
                    && let Ok(config) = toml::from_str(&content)
                {
                    return config;
                }
                let default_config = Self::default();
                if let Err(e) = default_config.save() {
                    eprintln!("Warning: Failed to save default config: {}", e);
                }
                default_config
            }
            Err(e) => {
                eprintln!("Warning: Failed to access XDG directories: {}", e);
                Config::default()
            }
        }
    }

    pub fn save(&self) -> io::Result<()> {
        let dirs = BaseDirectories::with_prefix("gratui").map_err(io::Error::other)?;
        let config_path = dirs.place_config_file("config.toml")?;

        let content = toml::to_string(self).map_err(io::Error::other)?;
        std::fs::write(config_path, content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_serializes_round_trip() {
        let config = Config::default();
        let content = toml::to_string(&config).unwrap();
        assert!(content.contains("auto"), "flavor default must serialize");
        assert!(
            !content.contains("theme"),
            "unset theme path must be omitted"
        );
        let parsed: Config = toml::from_str(&content).unwrap();
        assert_eq!(parsed.flavor, "auto");
        assert_eq!(parsed.layout, "horizontal");
        assert_eq!(parsed.strip_percent, 85);
        assert!(parsed.mouse, "mouse support defaults to on");
        assert!(parsed.theme.is_none());
    }

    #[test]
    fn layout_can_be_set_to_vertical() {
        let parsed: Config = toml::from_str("layout = \"vertical\"").unwrap();
        assert_eq!(parsed.layout, "vertical");
    }

    #[test]
    fn strip_percent_can_be_overridden() {
        let parsed: Config = toml::from_str("strip_percent = 30").unwrap();
        assert_eq!(parsed.strip_percent, 30);
    }

    #[test]
    fn theme_path_round_trip() {
        let content = r#"
flavor = "dark"
theme = "~/.config/yazi/theme.toml"
"#;
        let parsed: Config = toml::from_str(content).unwrap();
        assert_eq!(parsed.theme.as_deref(), Some("~/.config/yazi/theme.toml"));
        assert!(parsed.mouse, "mouse defaults to on when the key is absent");
    }

    #[test]
    fn mouse_can_be_disabled() {
        let parsed: Config = toml::from_str("mouse = false").unwrap();
        assert!(!parsed.mouse);
    }

    #[test]
    fn preset_flags_ship_defaults_and_can_be_replaced() {
        let config = Config::default();
        assert_eq!(
            config.preset_flags.first(),
            Some(&"--refresh-dependencies".into())
        );
        assert!(config.preset_flags.contains(&"--stacktrace".into()));

        let parsed: Config = toml::from_str("preset_flags = [\"--rerun-tasks\"]").unwrap();
        assert_eq!(parsed.preset_flags, ["--rerun-tasks"]);
    }

    #[test]
    fn cache_defaults_to_24h_and_can_be_disabled() {
        let parsed: Config = toml::from_str("").unwrap();
        assert!(parsed.cache, "cache defaults to on");
        assert_eq!(parsed.cache_time_hours, 24);

        let parsed: Config = toml::from_str("cache = false\ncache_time_hours = 1\n").unwrap();
        assert!(!parsed.cache);
        assert_eq!(parsed.cache_time_hours, 1);
    }

    #[test]
    fn missing_config_file_uses_defaults() {
        // SAFETY: XDG_CONFIG_HOME is redirected for this test only
        // and restored afterwards.
        unsafe {
            let tmp = std::env::temp_dir().join(format!("gratui-cfg-{}", std::process::id()));
            std::env::set_var("XDG_CONFIG_HOME", tmp.to_str().unwrap());

            let config = Config::load();
            assert_eq!(config.flavor, "auto");
            assert_eq!(config.layout, "horizontal");
            assert_eq!(config.strip_percent, 85);
            assert!(config.theme.is_none());
            assert!(config.prefer_gradle_wrapper);
            assert!(!config.show_all_tasks);
            assert!(config.mouse);

            std::fs::remove_dir_all(&tmp).ok();
            std::env::remove_var("XDG_CONFIG_HOME");
        }
    }
}
