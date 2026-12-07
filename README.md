# gratui

> [!NOTE]
> This project was developed with the help of AI tools.

This is my personal successor of my gradle.nvim plugin. Things that my neovim can't do I like to have inside a tui, e.g. lazygit or yazi. So I needed a tui for gradle which fits my needs.

A simple terminal UI for gradle tasks, written in Rust with ratatui and crossterm.

## Usage

```bash
gratui [--directory DIR]
```

Run inside a Gradle project; the task list loads in the background. Three panes: Tasks `[1]`, History `[2]`, and the Detail pane `[3]` showing the selected task's description or the selected run's output. The `layout` config key selects the arrangement: `horizontal` (default, lists above the detail pane) or `vertical` (lists left, detail right). In a directory without a usable gradle (no build file, or neither `gradlew` nor `gradle` on `PATH`) gratui shows a short status notice instead of the interface.

Runs execute on a pty, so gradle keeps its rich console. Its redrawn progress bars are stripped from the output; the current percentage and phase (`75% EXECUTING`) show in the statusline while a task runs and update live.

## Keys

| Key                         | Action                                                           |
| --------------------------- | ---------------------------------------------------------------- |
| `j`/`k`, arrows             | Move selection                                                   |
| `Enter`                     | Run the task / run the history entry again                       |
| `Shift-Enter`               | Open the flags modal and run the task with the selection (terminals without the kitty keyboard protocol: `Ctrl-J`) |
| `g`/`G`                     | First / last entry                                               |
| `1`/`2`/`3`, `h`/`l`, `Tab` | Focus Tasks / History / Detail                                   |
| `/`                         | Fuzzy filter the tasks or the history                            |
| `d`                         | Delete the selected history entry                                |
| `D`                         | Clear the whole history (and its cached copy)                    |
| `c`                         | Toggle task categories                                           |
| `Shift-h/j/k/l`             | Navigate the run output from any pane                            |
| `Ctrl-c`                    | Interrupt the running task                                       |
| `Ctrl-d`/`Ctrl-u`           | Jump half a page                                                 |
| `PgUp`/`PgDn`, `Home`/`End` | Scroll the output                                                |
| `r`                         | Refresh the task list (from any pane; keeps the list on failure) |
| `t`                         | Toggle all tasks (`gradle tasks --all`)                          |
| `b`                         | Toggle light/dark palette                                        |
| `?`                         | Keybindings for the focused pane                                 |
| `Esc`                       | Back: clear filter, then pane, then quit                         |
| `q`                         | Quit                                                             |

`/` opens a floating search field above the statusline. Results rank by match quality — prefix and contiguous hits first — and the selection follows the best match; the pane title shows `visible/total` while the filter hides entries. The filter applies only to the list it was opened on and stays active after `Enter` until `Esc` clears it.

Shift-Enter opens a flag picker over the panes: `Space` toggles the presets from `preset_flags`, `Tab` jumps to the custom-flags input, `Enter` runs the task with the checked presets and typed flags, `Esc` cancels.

Mouse (on by default): click selects a row, double-click runs a task, the wheel scrolls. Drag inside the output pane to select text; releasing the button copies the selection to the clipboard automatically (via OSC 52, so it also works over ssh). Hold `Shift` to select with the terminal itself instead.

## Configuration

`~/.config/gratui/config.toml` (defaults; written on first start):

```toml
prefer_gradle_wrapper = true
gradle_flags = []      # passed to every run
preset_flags = [       # offered in the Shift-Enter modal; pick with Space
  "--refresh-dependencies",
  "--stacktrace",
  "--rerun-tasks",
  "--offline",
  "--continue",
  "--parallel",
  "--info",
  "--dry-run",
]
show_all_tasks = false
flavor = "auto"       # auto | dark | light
layout = "horizontal" # horizontal | vertical
strip_percent = 85    # horizontal: strip share with Tasks focused
mouse = true
cache = true          # restore the last session from /tmp on start
cache_time_hours = 24 # a cache older than this is ignored
# theme = "~/.config/gratui/theme.toml"  # or "none"
```

## Cache

With `cache = true`, gratui writes its session to `/tmp/gratui-cache-<hash>.toml` (one file per project directory) when the task list loads, when a run finishes, and on quit. On the next start, a cache younger than `cache_time_hours` (default 24) restores the state at once: the task list, the history with its output, and the selections — no loading spinner. `r` refreshes the tasks from gradle as usual. `cache = false` turns the feature off.

## Arch Linux repo

The `gratui` packages live in the general pandale Arch repository ([pandalec/arch-repo](https://github.com/pandalec/arch-repo), served via GitHub Pages). Packages and databases are signed with the `pandale repo` key; its public part is published as `pandale-repo.asc`. Import it, verify its fingerprint against this README, then locally sign it:

```bash
curl -fsSLO https://pandalec.github.io/arch-repo/pandale-repo.asc
gpg --show-keys pandale-repo.asc
sudo pacman-key --add pandale-repo.asc
sudo pacman-key --lsign-key 531878C3031F546E48DC3E60919E665E0ACD3D80
```

Fingerprint: `5318 78C3 031F 546E 48DC 3E60 919E 665E 0ACD 3D80`

`/etc/pacman.conf`:

```ini
[pandale]
Server = https://pandalec.github.io/arch-repo/$arch
SigLevel = Required
```

## CI/CD

GitHub Actions (`.github/workflows/`):

- **CI** runs on every push and pull request: `cargo check`, `cargo test`, `cargo fmt --check`, `cargo clippy -D warnings`, `cargo build` (all `--locked`).
- **Release** runs on a `v*` tag: sets the tag's version in `Cargo.toml`/`Cargo.lock`, builds Linux binaries natively for amd64 (ubuntu-latest) and arm64 (ubuntu-24.04-arm), packages them as `gratui-<tag>-linux-<arch>.tar.gz` with a `checksums.txt`, and publishes the GitHub release as a draft that gains its assets before being published once — compatible with immutable releases. A follow-up job packages the release binaries as pacman packages — signed with the GPG key from the `ARCH_REPO_SIGNING_KEY` secret (and optional `ARCH_REPO_SIGNING_PASSPHRASE`) — and publishes them, their signatures, the signed databases, and the exported public key into the general [pandalec/arch-repo](https://github.com/pandalec/arch-repo) repository (pushed with the `ARCH_REPO_TOKEN` secret, served via GitHub Pages); another opens a self-merging PR that writes the released version back into `Cargo.toml` on `main`. Run `scripts/release.sh` to create one.
- **Dependabot** updates cargo dependencies and GitHub Actions daily; patch bumps auto-merge once CI passes.

## Theming

Without a theme file, the terminal's own ANSI colors are used. With `~/.config/gratui/theme.toml` (a yazi-format theme), it is merged over the built-in palette matching its background color. The file is watched; edits apply to a running gratui within about a second.

`b` toggles the palette: a theme file serves only the flavor it was written for, so the toggled flavor falls back to that flavor's built-in palette (catppuccin mocha/latte); a second press returns to the theme file. Without a theme file, the toggle swaps the terminal colors for the opposite built-in palette.
