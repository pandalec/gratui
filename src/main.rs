use std::io;
use std::path::Path;

use clap::Parser;
use crossterm::ExecutableCommand;
use crossterm::event::{
    DisableMouseCapture, EnableMouseCapture, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
    PushKeyboardEnhancementFlags,
};
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::{Terminal, backend::CrosstermBackend};

mod ansi;
mod app;
mod cache;
mod config;
mod fuzzy;
mod gradle;
mod runner;
mod select;
mod theme;
mod ui;

use app::App;
use config::Config;
use gradle::check_gradle;
use theme::Flavor;

#[derive(Parser, Debug)]
#[command(author, version, about, long_about = None)]
struct Args {
    #[arg(short, long, value_name = "DIR", default_value = ".")]
    directory: String,
}

struct TerminalGuard;

impl TerminalGuard {
    fn enter(mouse: bool) -> io::Result<Self> {
        io::stdout().execute(EnterAlternateScreen)?;
        enable_raw_mode()?;
        // Without this, most terminals report Shift-Enter as a plain
        // Enter with no modifiers.
        io::stdout().execute(PushKeyboardEnhancementFlags(
            KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES,
        ))?;
        if mouse {
            io::stdout().execute(EnableMouseCapture)?;
        }
        Ok(Self)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        // A no-op when capture never came on; never leaks into the shell.
        let _ = io::stdout().execute(DisableMouseCapture);
        let _ = io::stdout().execute(PopKeyboardEnhancementFlags);
        let _ = disable_raw_mode();
        let _ = io::stdout().execute(LeaveAlternateScreen);
    }
}

fn default_theme_path() -> Option<std::path::PathBuf> {
    xdg::BaseDirectories::with_prefix("gratui")
        .ok()?
        .place_config_file("theme.toml")
        .ok()
}

fn main() -> io::Result<()> {
    let args = Args::parse();

    let dir = Path::new(&args.directory);
    if !dir.exists() {
        eprintln!("Error: Directory '{}' does not exist", dir.display());
        std::process::exit(1);
    }

    let config = Config::load();
    let gradle_check = check_gradle(dir);

    let _guard = TerminalGuard::enter(config.mouse)?;
    let backend = CrosstermBackend::new(io::stdout());
    let mut terminal = Terminal::new(backend)?;

    // Flavor detection queries the terminal; it needs raw mode and
    // must run before the event loop takes over stdin.
    let mut app = App::new(gradle_check, config.clone(), dir.to_path_buf(), None);
    let theme_path = match config.theme.as_deref() {
        Some("none") | Some("") => None,
        Some(path) => Some(theme::expand_tilde(path)),
        None => default_theme_path(),
    };
    app.set_flavor(Flavor::resolve(&config.flavor));
    app.set_theme_file(theme_path);
    let res = app.run(&mut terminal);
    app.save_cache();

    drop(_guard);

    if let Err(err) = res {
        println!("Error: {err:?}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_theme_path_is_gratuis_own_theme_toml() {
        let path = default_theme_path().expect("xdg dirs must resolve");
        assert!(path.ends_with("theme.toml"));
        assert!(
            path.to_string_lossy().contains("gratui"),
            "the theme file must live in gratui's config dir, got {path:?}"
        );
    }
}
