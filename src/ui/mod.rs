mod run;
mod tasks;

pub(crate) use run::output_top_line;

use std::{borrow::Cow, env};

use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, Clear, List, ListState, Paragraph},
};

use crate::app::{App, AppState, Focus, Layout as AppLayout};
use crate::theme::Theme;

pub(crate) fn panel<'a>(title: impl Into<Cow<'a, str>>, theme: &Theme) -> Block<'a> {
    Block::default()
        .title(Span::styled(
            title,
            Style::default().fg(theme.accent).bold(),
        ))
        .borders(ratatui::widgets::Borders::ALL)
        .border_type(ratatui::widgets::BorderType::Rounded)
        .border_style(Style::default().fg(theme.border))
}

pub(crate) fn pane_title(text: &str, hotkey: char, focused: bool, theme: &Theme) -> Line<'static> {
    let style = if focused {
        Style::default().fg(theme.accent).bold()
    } else {
        Style::default().fg(theme.dim)
    };
    Line::from(vec![
        Span::styled(format!("─[{hotkey}]─"), style),
        Span::styled(text.to_string(), style),
    ])
}

pub(crate) fn panel_line<'a>(title: Line<'a>, focused: bool, theme: &Theme) -> Block<'a> {
    Block::default()
        .title(title)
        .borders(ratatui::widgets::Borders::ALL)
        .border_type(ratatui::widgets::BorderType::Rounded)
        .border_style(if focused {
            Style::default().fg(theme.accent)
        } else {
            Style::default().fg(theme.border)
        })
}

pub(crate) fn spinner(tick: usize) -> &'static str {
    const FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
    FRAMES[tick % FRAMES.len()]
}

pub(crate) struct Panes {
    pub(crate) tasks: Rect,
    pub(crate) history: Rect,
    pub(crate) detail: Rect,
}

pub(crate) fn pane_areas(content: Rect, focus: Focus, layout: AppLayout) -> Panes {
    match layout {
        AppLayout::Horizontal { strip_percent } => {
            let strip = strip_percent.clamp(1, 99);
            let rest = 100 - strip;
            // The strip takes its configured share while the task list
            // has the cursor and flips to the remainder on the detail
            // pane: panes size by focus, not by content.
            let (lists_pane, detail_pane) = match focus {
                Focus::Tasks => (Constraint::Percentage(strip), Constraint::Percentage(rest)),
                Focus::History | Focus::Detail => {
                    (Constraint::Percentage(rest), Constraint::Percentage(strip))
                }
            };
            let rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([lists_pane, detail_pane])
                .split(content);
            let columns = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Percentage(50),
                    Constraint::Length(1),
                    Constraint::Percentage(50),
                ])
                .split(rows[0]);
            Panes {
                tasks: columns[0],
                history: columns[2],
                detail: rows[1],
            }
        }
        AppLayout::Vertical => {
            let columns = Layout::default()
                .direction(Direction::Horizontal)
                .constraints([
                    Constraint::Ratio(1, 3),
                    Constraint::Length(1),
                    Constraint::Ratio(2, 3),
                ])
                .split(content);
            let (tasks_pane, history_pane) = match focus {
                Focus::Tasks | Focus::Detail => (Constraint::Ratio(2, 3), Constraint::Ratio(1, 3)),
                Focus::History => (Constraint::Ratio(1, 3), Constraint::Ratio(2, 3)),
            };
            let rows = Layout::default()
                .direction(Direction::Vertical)
                .constraints([tasks_pane, history_pane])
                .split(columns[0]);
            Panes {
                tasks: rows[0],
                history: rows[1],
                detail: columns[2],
            }
        }
    }
}

pub fn render(frame: &mut Frame, app: &mut App) {
    let theme = app.theme().clone();
    let size = frame.area();

    // Widgets only paint the cells they cover, so a shrunk pane would
    // keep the previous frame's content; clear everything first.
    frame.render_widget(Clear, size);

    if app.gradle_check_blocked() {
        render_blocked_notice(frame, app, size, &theme);
        return;
    }

    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Min(3), Constraint::Length(1)])
        .split(size);
    let content = chunks[0];
    let statusline = chunks[1];

    let panes = pane_areas(content, app.focus, app.layout);
    // Pane sizes and scroll offsets are written back so the jump keys
    // page by the real pane height and the view keeps following the
    // cursor.
    app.tasks_height = panes.tasks.height.saturating_sub(2);
    app.history_height = panes.history.height.saturating_sub(2);
    app.detail_height = panes.detail.height.saturating_sub(2);
    app.detail_width = panes.detail.width;
    app.detail_inner = crate::app::pane_inner(panes.detail);
    app.tasks_offset = tasks::render(frame, app, panes.tasks, &theme);
    app.history_offset = run::render_history(frame, app, panes.history, &theme);
    match app.last_list {
        Focus::Tasks | Focus::Detail => tasks::render_description(frame, app, panes.detail, &theme),
        Focus::History => run::render_output(frame, app, panes.detail, &theme),
    }

    if app.help_open() {
        render_help(frame, app, content, &theme);
    }
    if app.category_menu_open() {
        render_category_menu(frame, app, content, &theme);
    }
    if app.options_modal_open() {
        render_options_modal(frame, app, content, &theme);
    }
    if app.search_prompt_open() {
        render_search_field(frame, app, content, &theme);
    }

    let output_visible = panes.detail.height.saturating_sub(2);

    render_statusline(frame, app, statusline, &theme, output_visible);
}

fn render_blocked_notice(frame: &mut Frame, app: &App, area: Rect, theme: &Theme) {
    let check = &app.gradle_check;
    let (title, detail) = if !check.is_gradle_project {
        (
            "Not a Gradle project",
            "no build.gradle or build.gradle.kts found",
        )
    } else {
        (
            "No Gradle found",
            "no gradlew in the project and no gradle on PATH",
        )
    };
    let home = env::var("HOME").unwrap_or_default();
    let lines = vec![
        Line::from(Span::styled(
            "gratui",
            Style::default().fg(theme.accent).bold(),
        )),
        Line::from(""),
        Line::from(Span::styled(title, Style::default().fg(theme.error).bold())),
        Line::from(Span::styled(
            shorten_home(&check.directory, &home),
            Style::default().fg(theme.text),
        )),
        Line::from(Span::styled(detail, Style::default().fg(theme.dim))),
        Line::from(""),
        Line::from(Span::styled("q quit", Style::default().fg(theme.dim))),
    ];
    let centered = Rect {
        y: area.y + area.height.saturating_sub(lines.len() as u16) / 2,
        height: lines.len() as u16,
        ..area
    };
    frame.render_widget(Paragraph::new(lines).alignment(Alignment::Center), centered);
}

// Span foreground colors override the list highlight style, so the
// selected row's spans must carry the contrasting color themselves.
pub(crate) fn restyle_selected(line: &mut Line<'_>, theme: &Theme) {
    let style = Style::default().fg(theme.selected_text);
    for span in line.spans.iter_mut() {
        *span = std::mem::take(span).patch_style(style);
    }
}

pub(crate) fn highlight_selection(frame: &mut Frame, app: &App) {
    let Some(selection) = app.selection() else {
        return;
    };
    let theme = app.theme();
    let style = Style::default().fg(theme.selected_text).bg(theme.selected);
    let buffer = frame.buffer_mut();
    for (row, columns) in selection.line_ranges(app.detail_inner) {
        for column in columns {
            buffer[(column, row)].set_style(style);
        }
    }
}

pub(crate) fn render_search_field(frame: &mut Frame, app: &App, content: Rect, theme: &Theme) {
    let query = app.search_query().unwrap_or_default().to_string();
    let matches = match app.search_target() {
        Some(Focus::Tasks) => app.visible_tasks().len(),
        _ => app.visible_runs().len(),
    };
    let hint = " Enter confirm | Esc cancel ";
    let width = 60.min(content.width);
    let height = 3.min(content.height);
    let area = Rect {
        x: content.x + (content.width - width) / 2,
        y: content.bottom().saturating_sub(height),
        width,
        height,
    };

    let count = if matches == 1 {
        "1 match".to_string()
    } else {
        format!("{matches} matches")
    };
    frame.render_widget(Clear, area);
    let block = panel(format!(" Search · {count} "), theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Min(0), Constraint::Length(hint.len() as u16)])
        .split(inner);
    let input = Line::from(vec![
        Span::styled("/", Style::default().fg(theme.accent).bold()),
        Span::styled(query, Style::default().fg(theme.text)),
        Span::styled("▎", Style::default().fg(theme.accent)),
    ]);
    frame.render_widget(Paragraph::new(input), columns[0]);
    frame.render_widget(
        Paragraph::new(Span::styled(hint, Style::default().fg(theme.dim)))
            .alignment(Alignment::Right),
        columns[1],
    );
}

pub(crate) fn highlight_spans(
    text: &str,
    query: Option<&str>,
    base: Style,
    highlight: Style,
) -> Vec<Span<'static>> {
    let Some(query) = query else {
        return vec![Span::styled(text.to_owned(), base)];
    };
    let Some(positions) = crate::fuzzy::match_positions(text, query) else {
        return vec![Span::styled(text.to_owned(), base)];
    };

    let matched: std::collections::HashSet<usize> = positions.into_iter().collect();
    let mut spans = Vec::new();
    let mut current = String::new();
    let mut current_is_match = false;
    for (position, character) in text.chars().enumerate() {
        let is_match = matched.contains(&position);
        if !current.is_empty() && is_match != current_is_match {
            let style = if current_is_match { highlight } else { base };
            spans.push(Span::styled(std::mem::take(&mut current), style));
        }
        current_is_match = is_match;
        current.push(character);
    }
    if !current.is_empty() {
        let style = if current_is_match { highlight } else { base };
        spans.push(Span::styled(current, style));
    }
    spans
}

fn render_options_modal(frame: &mut Frame, app: &App, content: Rect, theme: &Theme) {
    let presets = app.options_presets();
    let custom = app.options_custom();
    let hint = " Space toggle | Tab custom | Enter run | Esc cancel ";

    let list_width = presets
        .iter()
        .map(|(flag, _)| flag.len() + 6)
        .max()
        .unwrap_or(6)
        .max(custom.len() + 10)
        .max(hint.len());
    let width = (list_width as u16 + 2).min(content.width);
    let height = (presets.len() as u16 + 4).min(content.height);
    let area = Rect {
        x: content.x + (content.width - width) / 2,
        y: content.y + (content.height - height) / 2,
        width,
        height,
    };

    frame.render_widget(Clear, area);
    let block = panel(format!(" Run {} ", app.options_task()), theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let list_area = Rect {
        height: inner.height.saturating_sub(2),
        ..inner
    };
    let selection = if app.options_input_focused() {
        None
    } else {
        Some(app.options_selection())
    };
    let items: Vec<Line> = presets
        .iter()
        .enumerate()
        .map(|(position, (flag, checked))| {
            let mut line = Line::from(vec![
                Span::styled(
                    if *checked { "[x] " } else { "[ ] " },
                    if *checked {
                        Style::default().fg(theme.success).bold()
                    } else {
                        Style::default().fg(theme.dim)
                    },
                ),
                Span::styled(flag.clone(), Style::default().fg(theme.text)),
            ]);
            if Some(position) == selection {
                restyle_selected(&mut line, theme);
            }
            line
        })
        .collect();
    let list = List::new(items)
        .highlight_style(Style::default().bg(theme.selected).fg(theme.selected_text))
        .highlight_symbol("▍ ");
    let mut state = ListState::default();
    if let Some(selection) = selection {
        state.select(Some(selection));
    }
    frame.render_stateful_widget(list, list_area, &mut state);

    let custom_area = Rect {
        y: list_area.bottom(),
        height: 1,
        ..inner
    };
    let mut custom_line = Line::from(vec![
        Span::styled("flags ", Style::default().fg(theme.dim)),
        Span::styled(custom, Style::default().fg(theme.text)),
        Span::styled("▎", Style::default().fg(theme.accent)),
    ]);
    let focus_style = if app.options_input_focused() {
        restyle_selected(&mut custom_line, theme);
        Style::default().bg(theme.selected).fg(theme.selected_text)
    } else {
        Style::default()
    };
    frame.render_widget(Paragraph::new(custom_line).style(focus_style), custom_area);

    let hint_area = Rect {
        y: custom_area.bottom(),
        height: 1,
        ..inner
    };
    frame.render_widget(
        Paragraph::new(Span::styled(hint, Style::default().fg(theme.dim))),
        hint_area,
    );
}

// A home of "" or "/" would match nearly everything, and the prefix
// must end at a path boundary so /home/testerer does not half-match
// /home/tester.
fn shorten_home(path: &str, home: &str) -> String {
    let matches = home.len() > 1
        && path.starts_with(home)
        && (path.len() == home.len() || path[home.len()..].starts_with('/'));
    if matches {
        format!("~{}", &path[home.len()..])
    } else {
        path.to_string()
    }
}

fn help_entries(app: &App) -> Vec<(&'static str, &'static str)> {
    let mut entries = match app.focus {
        Focus::Tasks => vec![
            ("j/k, arrows", "move selection"),
            ("Enter", "run the task"),
            ("Shift-Enter", "choose flags and run"),
            ("g / G", "first / last task"),
            ("/", "filter tasks"),
            ("t", "toggle all tasks"),
        ],
        Focus::History => vec![
            ("j/k, arrows", "move selection"),
            ("Enter", "run the task again"),
            ("Shift-Enter", "choose flags and run"),
            ("g / G", "first / last run"),
            ("/", "filter the history"),
            ("d", "delete the run"),
            ("D", "clear the history"),
            ("PgUp/PgDn Home/End", "scroll the output"),
        ],
        Focus::Detail => {
            let mut entries = vec![
                ("j/k, arrows", "scroll the output"),
                ("g / G", "top / tail of the output"),
                ("PgUp/PgDn Home/End", "scroll the output"),
            ];
            if app.layout_focus() == Focus::History {
                entries.push(("d", "delete the run"));
                entries.push(("D", "clear the history"));
            }
            entries
        }
    };
    entries.extend([
        ("Ctrl-d / Ctrl-u", "jump half a page"),
        ("Shift-hjkl/arrows", "navigate the run output"),
        ("r", "refresh the task list"),
        ("c", "choose task categories"),
        ("1 / 2 / 3", "focus Tasks / History / Detail"),
        ("h / l, Tab", "previous / next pane"),
        ("b", "toggle light/dark"),
        ("Esc", "back / clear filter"),
        ("q", "quit"),
    ]);
    entries
}

fn wrapped_lines(line: &str, width: usize) -> usize {
    if width == 0 {
        return 1;
    }
    let mut count = 1;
    let mut current = 0;
    for word in line.split(' ') {
        let word_width = word.chars().count();
        let separator = usize::from(current > 0);
        if current > 0 && current + separator + word_width > width {
            count += 1;
            current = word_width;
        } else {
            current += separator + word_width;
        }
    }
    count
}

fn render_help(frame: &mut Frame, app: &App, content: Rect, theme: &Theme) {
    let entries = help_entries(app);
    let key_width = entries
        .iter()
        .map(|(key, _)| Span::from(*key).width())
        .max()
        .unwrap_or(10)
        .max(10);
    let text_width = key_width
        + 2
        + entries
            .iter()
            .map(|(_, description)| Span::from(*description).width())
            .max()
            .unwrap_or(20);
    let width = (text_width as u16 + 4).min(content.width);
    let inner_width = width.saturating_sub(2) as usize;

    let lines: Vec<Line> = entries
        .iter()
        .map(|(key, description)| {
            Line::from(vec![
                Span::styled(
                    format!("{key:<width$}", width = key_width + 2),
                    Style::default().fg(theme.accent).bold(),
                ),
                Span::styled(*description, Style::default().fg(theme.text)),
            ])
        })
        .collect();
    let paragraph = Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: true });
    let wrapped = entries
        .iter()
        .map(|(key, description)| {
            wrapped_lines(
                &format!("{key:<width$}{description}", width = key_width + 2),
                inner_width,
            )
        })
        .sum::<usize>();
    let height = (wrapped as u16 + 2).min(content.height);
    let area = Rect {
        x: content.x + (content.width - width) / 2,
        y: content.y + (content.height - height) / 2,
        width,
        height,
    };

    frame.render_widget(Clear, area);
    let block = panel(" Keybindings ", theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    frame.render_widget(paragraph, inner);
}

fn render_category_menu(frame: &mut Frame, app: &App, content: Rect, theme: &Theme) {
    let categories = app.categories();
    let text_width = categories.iter().map(String::len).max().unwrap_or(0) as u16;
    let width = text_width.saturating_add(10).min(content.width);
    let height = (categories.len() as u16 + 2).min(content.height);
    let area = Rect {
        x: content.x + (content.width - width) / 2,
        y: content.y + (content.height - height) / 2,
        width,
        height,
    };

    frame.render_widget(Clear, area);
    let block = panel(" Categories ", theme);
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let selection = app.category_menu_selection();
    let items: Vec<Line> = categories
        .iter()
        .enumerate()
        .map(|(position, category)| {
            let checked = app.category_active(category);
            let mut line = Line::from(vec![
                Span::styled(
                    if checked { "[x] " } else { "[ ] " },
                    if checked {
                        Style::default().fg(theme.success).bold()
                    } else {
                        Style::default().fg(theme.dim)
                    },
                ),
                Span::styled(category.clone(), Style::default().fg(theme.text)),
            ]);
            if position == selection {
                restyle_selected(&mut line, theme);
            }
            line
        })
        .collect();
    let list = List::new(items)
        .highlight_style(Style::default().bg(theme.selected).fg(theme.selected_text))
        .highlight_symbol("▍ ");
    let mut state = ListState::default();
    state.select(Some(selection));
    frame.render_stateful_widget(list, inner, &mut state);
}

fn join_statusline_elements(elements: Vec<Span<'static>>) -> Vec<Span<'static>> {
    let mut spans = vec![Span::raw("  ")];
    for (index, element) in elements.into_iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw("  "));
        }
        spans.push(element);
    }
    spans.push(Span::raw("  "));
    spans
}

fn render_statusline(frame: &mut Frame, app: &App, area: Rect, theme: &Theme, output_visible: u16) {
    let mut left = Vec::new();

    let (label, color) = match app.focus {
        Focus::Tasks => ("TASKS", theme.primary),
        Focus::History => ("HISTORY", theme.mauve),
        Focus::Detail => ("DETAIL", theme.secondary),
    };
    left.push(Span::styled(label, Style::default().fg(color).bold()));

    let dir = app.working_dir.display().to_string();
    let (parent, file) = match dir.rsplit_once('/') {
        Some((parent, file)) => (parent.to_string(), file.to_string()),
        None => (String::new(), dir),
    };
    if !parent.is_empty() {
        let home = env::var("HOME").unwrap_or_default();
        let parent = shorten_home(&parent, &home);
        left.push(Span::styled(
            format!("  {parent}/"),
            Style::default().fg(theme.dim),
        ));
    }
    left.push(Span::styled(file, Style::default().fg(theme.accent).bold()));

    let right = join_statusline_elements(statusline_right(app, theme, output_visible));
    let right_width: u16 = right.iter().map(|span| span.width() as u16).sum();

    let columns = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([
            Constraint::Min(0),
            Constraint::Length(right_width.min(area.width)),
        ])
        .split(area);

    frame.render_widget(
        Paragraph::new(Line::from(join_statusline_elements(left))),
        columns[0],
    );
    frame.render_widget(
        Paragraph::new(Line::from(right)).alignment(Alignment::Right),
        columns[1],
    );
}

fn statusline_right(app: &App, theme: &Theme, visible: u16) -> Vec<Span<'static>> {
    let mut spans = Vec::new();

    if app.is_loading() {
        spans.push(Span::styled(
            format!("{} loading", spinner(app.tick)),
            Style::default().fg(theme.warning),
        ));
    }

    if let Some(note) = app.note() {
        spans.push(Span::styled(
            note.to_string(),
            Style::default().fg(theme.success),
        ));
    }

    match app.get_gradle_command() {
        Some(cmd) => {
            let name = cmd.rsplit('/').next().unwrap_or(cmd);
            spans.push(Span::styled(
                name.to_string(),
                Style::default().fg(theme.success),
            ));
        }
        None => {
            spans.push(Span::styled("no gradle", Style::default().fg(theme.error)));
        }
    }

    // While the prompt is open, its field shows query and count.
    if let Some(query) = app.search_query().filter(|_| !app.search_prompt_open()) {
        let (visible, total) = if app.search_target() == Some(Focus::Tasks) {
            (
                app.visible_tasks().len(),
                match &app.state {
                    AppState::TasksLoaded(tasks) => tasks.len(),
                    _ => 0,
                },
            )
        } else {
            (app.visible_runs().len(), app.runs.len())
        };
        spans.push(Span::styled(
            format!("/{query}"),
            Style::default().fg(theme.accent),
        ));
        spans.push(Span::styled(
            format!("   {visible}"),
            Style::default().fg(theme.number).bold(),
        ));
        spans.push(Span::styled(
            format!("/ {total}"),
            Style::default().fg(theme.dim),
        ));
    }

    match app.layout_focus() {
        Focus::Tasks | Focus::Detail => {
            if let Some(run) = app.live_run_index().and_then(|idx| app.runs.get(idx)) {
                spans.push(Span::styled(
                    format!("● {}", run.task),
                    Style::default().fg(theme.warning).bold(),
                ));
            }
            if let Some(progress) = app.live_progress() {
                spans.push(Span::styled(
                    format!(" {}% {}", progress.percent, progress.phase),
                    Style::default().fg(theme.warning).bold(),
                ));
            }
            if app.category_filter_active() {
                let categories = app.categories();
                let enabled = categories
                    .iter()
                    .filter(|category| app.category_active(category))
                    .count();
                spans.push(Span::styled(
                    format!("{enabled}"),
                    Style::default().fg(theme.number).bold(),
                ));
                spans.push(Span::styled(
                    format!("/ {} cats", categories.len()),
                    Style::default().fg(theme.dim),
                ));
            }
            if let AppState::TasksLoaded(tasks) = &app.state
                && !tasks.is_empty()
            {
                spans.push(Span::styled(
                    (app.selected_task + 1).to_string(),
                    Style::default().fg(theme.number).bold(),
                ));
                spans.push(Span::styled(
                    format!("/ {}", tasks.len()),
                    Style::default().fg(theme.dim),
                ));
            }
        }
        Focus::History => {
            if let Some(run) = app.runs.get(app.selected_run) {
                spans.push(Span::styled(
                    run.status.label().to_string(),
                    Style::default().fg(theme.status_color(&run.status)).bold(),
                ));
                spans.push(Span::styled(
                    run.elapsed_str(),
                    Style::default().fg(theme.dim),
                ));
                if app
                    .live_run_index()
                    .is_some_and(|idx| idx == app.selected_run)
                    && let Some(progress) = app.live_progress()
                {
                    spans.push(Span::styled(
                        format!(" {}% {}", progress.percent, progress.phase),
                        Style::default().fg(theme.warning).bold(),
                    ));
                }
                if app.output_hscroll > 0 {
                    spans.push(Span::styled(
                        format!("col {}", app.output_hscroll),
                        Style::default().fg(theme.dim),
                    ));
                }

                let total = run.output.len();
                let visible = visible as usize;
                let top = run::output_top_line(run, app.output_scroll, visible);
                if total == 0 || visible >= total {
                    spans.push(Span::styled("All", Style::default().fg(theme.dim)));
                } else if app.output_scroll.is_none() {
                    spans.push(Span::styled("Bot", Style::default().fg(theme.dim)));
                } else {
                    let pct = (top * 100) / (total - visible).max(1);
                    spans.push(Span::styled(
                        format!("{pct}%"),
                        Style::default().fg(theme.dim),
                    ));
                }
                spans.push(Span::styled(
                    (if total == 0 { 0 } else { top + 1 }).to_string(),
                    Style::default().fg(theme.number).bold(),
                ));
                spans.push(Span::styled(
                    format!("/ {total}"),
                    Style::default().fg(theme.dim),
                ));
            }
        }
    }

    spans
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::gradle::{GradleCheck, GradleTask};
    use crate::runner::{RunStatus, TaskRun};
    use crossterm::event::KeyCode;
    use ratatui::{Terminal, backend::TestBackend};
    use std::time::{Duration, Instant};

    fn test_check() -> GradleCheck {
        GradleCheck {
            is_gradle_project: true,
            has_gradlew: false,
            has_gradle: true,
            gradlew_path: None,
            gradle_path: Some("/bin/echo".to_string()),
            directory: "/tmp/gradleproj".to_string(),
        }
    }

    pub(super) fn test_tasks() -> Vec<GradleTask> {
        vec![
            GradleTask {
                category: "Test".into(),
                name: "build".into(),
                description: Some("Assembles the project".into()),
                deprecated: false,
            },
            GradleTask {
                category: "Test".into(),
                name: "clean".into(),
                description: None,
                deprecated: false,
            },
        ]
    }

    pub(super) fn test_app(tasks: Vec<GradleTask>) -> App {
        let config = crate::config::Config::test();
        App::new(test_check(), config, "/tmp/gradleproj".into(), Some(tasks))
    }

    pub(super) fn render_to_string(app: &mut App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        let mut out = String::new();
        let buffer = terminal.backend().buffer().clone();
        for y in 0..height {
            for x in 0..width {
                out.push(buffer[(x, y)].symbol().chars().next().unwrap_or(' '));
            }
            out.push('\n');
        }
        out
    }

    pub(super) fn finished_run(lines: Vec<String>, status_code: i32) -> TaskRun {
        TaskRun {
            task: "build".into(),
            output: lines.into_iter().map(ratatui::text::Line::from).collect(),
            started_at: Instant::now(),
            duration: Some(Duration::from_secs(1)),
            status: if status_code == 0 {
                RunStatus::Finished(0)
            } else {
                RunStatus::Finished(status_code)
            },
        }
    }

    #[test]
    fn notice_shortens_the_home_directory() {
        let _home = crate::app::test_env::HOME.lock().unwrap();
        unsafe { std::env::set_var("HOME", "/home/tester") };
        let check = GradleCheck {
            is_gradle_project: false,
            has_gradlew: false,
            has_gradle: true,
            gradlew_path: None,
            gradle_path: Some("/usr/bin/gradle".into()),
            directory: "/home/tester/somewhere".into(),
        };
        let mut app = App::new(
            check,
            crate::config::Config::test(),
            "/tmp/nope".into(),
            None,
        );
        let screen = render_to_string(&mut app, 80, 24);
        assert!(
            screen.contains("~/somewhere"),
            "home shortens to ~: got\n{screen}"
        );
    }

    #[test]
    fn non_gradle_directory_shows_a_notice_without_panes() {
        let check = GradleCheck {
            is_gradle_project: false,
            has_gradlew: false,
            has_gradle: true,
            gradlew_path: None,
            gradle_path: Some("/usr/bin/gradle".into()),
            directory: "/tmp/nope".into(),
        };
        let mut app = App::new(
            check,
            crate::config::Config::test(),
            "/tmp/nope".into(),
            None,
        );
        let screen = render_to_string(&mut app, 80, 24);
        assert!(
            screen.contains("Not a Gradle project"),
            "title: got\n{screen}"
        );
        assert!(screen.contains("/tmp/nope"), "directory shows");
        assert!(
            screen.contains("no build.gradle or build.gradle.kts found"),
            "reason shows"
        );
        assert!(!screen.contains("[1]"), "no panes render: got\n{screen}");
        assert!(!screen.contains("History"), "no history pane");
        assert!(!screen.contains("TASKS"), "no statusline");
        assert!(screen.contains("q quit"), "quit hint shows");
    }

    #[test]
    fn gradle_without_a_command_shows_the_reason() {
        let check = GradleCheck {
            is_gradle_project: true,
            has_gradlew: false,
            has_gradle: false,
            gradlew_path: None,
            gradle_path: None,
            directory: "/tmp/gradleproj".into(),
        };
        let mut app = App::new(
            check,
            crate::config::Config::test(),
            "/tmp/gradleproj".into(),
            None,
        );
        let screen = render_to_string(&mut app, 80, 24);
        assert!(screen.contains("No Gradle found"), "title: got\n{screen}");
        assert!(
            screen.contains("no gradlew in the project and no gradle on PATH"),
            "reason shows"
        );
        assert!(!screen.contains("TASKS"), "no statusline");
    }

    #[test]
    fn overview_shows_tasks_history_and_description() {
        let mut app = test_app(test_tasks());
        let screen = render_to_string(&mut app, 80, 24);
        assert!(screen.contains("Tasks (2)"), "task list title missing");
        assert!(screen.contains("build"));
        assert!(screen.contains("clean"));
        assert!(
            screen.contains("Assembles the project"),
            "description pane missing"
        );
        assert!(screen.contains("History (0)"), "history pane missing");
        assert!(screen.contains("TASKS"), "statusline mode label missing");
        assert!(screen.contains("gradleproj"), "statusline path missing");
        assert!(screen.contains("echo"), "statusline gradle segment missing");
    }

    #[test]
    fn tasks_pane_hotkey_renders_in_every_state() {
        let mut app = App::new(
            test_check(),
            crate::config::Config::test(),
            "/tmp/gradleproj".into(),
            None,
        );
        let screen = render_to_string(&mut app, 80, 24);
        assert!(
            screen.contains("[1]"),
            "the loading state shows the tasks pane hotkey"
        );

        app.state = crate::app::AppState::Error("boom".into());
        let screen = render_to_string(&mut app, 80, 24);
        assert!(
            screen.contains("[1]"),
            "the error state shows the tasks pane hotkey"
        );
        assert!(screen.contains("boom"), "the error message renders");
    }

    #[test]
    fn refresh_error_shows_in_description_pane() {
        let mut app = test_app(Vec::new());
        let screen = render_to_string(&mut app, 80, 24);
        assert!(
            screen.contains("[3]"),
            "the description pane shows its hotkey without a selection"
        );
        assert!(screen.contains("No task selected"));

        let mut app = test_app(test_tasks());
        app.load_error = Some("Failed to load tasks: gradlew boom".to_string());
        let screen = render_to_string(&mut app, 80, 40);
        assert!(
            screen.contains("Failed to load tasks: gradlew boom"),
            "the refresh error must show in the description pane"
        );
        assert!(
            screen.contains("Assembles the project"),
            "the description stays below the error"
        );
    }

    #[test]
    fn history_focus_shows_output_in_detail_pane() {
        let mut app = test_app(test_tasks());
        app.runs.push(finished_run(
            vec!["compiling module 1...".into(), "BUILD SUCCESSFUL".into()],
            0,
        ));
        app.selected_run = 0;
        app.focus = Focus::History;
        app.last_list = Focus::History;
        let screen = render_to_string(&mut app, 80, 24);
        assert!(screen.contains("History (1)"), "history pane missing");
        assert!(screen.contains("OK"));
        assert!(screen.contains("compiling module 1..."));
        assert!(screen.contains("BUILD SUCCESSFUL"));
        assert!(screen.contains("HISTORY"), "statusline mode label missing");
        assert!(
            screen.contains("All"),
            "vim-style position indicator missing"
        );
    }

    #[test]
    fn horizontal_layout_places_lists_side_by_side() {
        let mut app = test_app(test_tasks());
        assert_eq!(
            app.layout,
            crate::app::Layout::Horizontal { strip_percent: 85 },
            "horizontal is the default layout"
        );
        app.runs.push(finished_run(vec!["out".into()], 0));
        let screen = render_to_string(&mut app, 100, 28);

        let tasks = screen
            .lines()
            .find(|row| row.contains("Tasks (2)"))
            .expect("tasks pane");
        let history = screen
            .lines()
            .find(|row| row.contains("History (1)"))
            .expect("history pane");
        let tasks_row = screen
            .lines()
            .position(|row| row.contains("Tasks (2)"))
            .expect("tasks pane");
        let history_row = screen
            .lines()
            .position(|row| row.contains("History (1)"))
            .expect("history pane");
        assert_eq!(tasks_row, history_row, "the lists sit on the same row");
        let tasks_column = tasks.find("Tasks").unwrap();
        let history_column = history.find("History").unwrap();
        assert!(
            history_column > tasks_column + 20,
            "the history sits right of the task list"
        );

        let description_row = screen
            .lines()
            .position(|row| row.contains("Assembles the project"))
            .expect("description pane");
        assert!(
            description_row > tasks_row + 5,
            "the detail pane is below the lists"
        );
        let description = screen.lines().nth(description_row).unwrap();
        assert_eq!(
            description.matches('│').count(),
            2,
            "the detail pane is the only pane on its rows: {description:?}"
        );
    }

    #[test]
    fn vertical_layout_resizes_the_focused_list_pane() {
        let mut app = test_app(test_tasks());
        app.layout = crate::app::Layout::Vertical;
        app.runs.push(finished_run(vec!["out".into()], 0));

        app.focus = Focus::Tasks;
        let screen = render_to_string(&mut app, 80, 24);
        let tasks_row = screen
            .lines()
            .position(|row| row.contains("Tasks (2)"))
            .expect("tasks pane");
        let history_row = screen
            .lines()
            .position(|row| row.contains("History (1)"))
            .expect("history pane");
        assert!(
            history_row - tasks_row > 12,
            "focused task list must take 2/3 of the column"
        );

        app.focus = Focus::History;
        app.last_list = Focus::History;
        let screen = render_to_string(&mut app, 80, 24);
        let tasks_row = screen
            .lines()
            .position(|row| row.contains("Tasks (2)"))
            .expect("tasks pane");
        let history_row = screen
            .lines()
            .position(|row| row.contains("History (1)"))
            .expect("history pane");
        assert!(
            history_row - tasks_row < 12,
            "focused history must take 2/3 of the column"
        );
    }

    #[test]
    fn run_screen_follows_output_tail() {
        let mut app = test_app(test_tasks());
        app.focus = Focus::History;
        app.last_list = Focus::History;
        let output: Vec<_> = (0..50).map(|i| format!("line {i}")).collect();
        app.runs.push(finished_run(output, 0));
        app.selected_run = 0;
        let screen = render_to_string(&mut app, 80, 24);
        assert!(screen.contains("line 49"), "tail not followed");
        assert!(
            !screen.contains("line 0\n"),
            "expected top lines scrolled out"
        );
        assert!(screen.contains("Bot"), "tail position indicator missing");
    }

    #[test]
    fn task_list_shows_categories_as_a_column() {
        let tasks = vec![
            GradleTask {
                category: "Build".into(),
                name: "build".into(),
                description: None,
                deprecated: false,
            },
            GradleTask {
                category: "Verification".into(),
                name: "test".into(),
                description: None,
                deprecated: false,
            },
            GradleTask {
                category: "Verification".into(),
                name: "withAVeryLongName".into(),
                description: None,
                deprecated: false,
            },
        ];
        let mut app = test_app(tasks);
        let screen = render_to_string(&mut app, 100, 28);
        let row = screen
            .lines()
            .find(|row| row.contains("test"))
            .expect("test task row");
        assert!(
            row.contains("Verification"),
            "the category rides on the task's row: {row:?}"
        );
        assert!(
            row.contains("Verification│"),
            "the column right-aligns against the pane border: {row:?}"
        );

        app.layout = crate::app::Layout::Vertical;
        let screen = render_to_string(&mut app, 80, 24);
        let row = screen
            .lines()
            .find(|row| row.contains("withAVeryLongName"))
            .expect("long task row");
        assert!(
            !row.contains("Verification"),
            "no room for the category column: {row:?}"
        );
    }

    #[test]
    fn shorten_home_only_matches_a_real_prefix() {
        assert_eq!(shorten_home("/home/tester/proj", "/home/tester"), "~/proj");
        assert_eq!(shorten_home("/home/tester", "/home/tester"), "~");
        assert_eq!(
            shorten_home("/home/testerer/proj", "/home/tester"),
            "/home/testerer/proj",
            "a longer name must not half-match"
        );
        assert_eq!(
            shorten_home("/data/home/tester/proj", "/home/tester"),
            "/data/home/tester/proj",
            "the home inside a path stays as-is"
        );
        assert_eq!(shorten_home("/tmp/proj", "/home/tester"), "/tmp/proj");
        assert_eq!(shorten_home("/proj", ""), "/proj");
        assert_eq!(shorten_home("/proj", "/"), "/proj");
    }

    #[test]
    fn moving_up_from_the_fold_scrolls_the_view_up() {
        let tasks: Vec<GradleTask> = (0..20)
            .map(|i| GradleTask {
                category: "Build".into(),
                name: format!("task{i:02}"),
                description: None,
                deprecated: false,
            })
            .collect();
        let mut app = test_app(tasks);
        app.layout = crate::app::Layout::Horizontal { strip_percent: 66 };

        for _ in 0..19 {
            app.handle_key(KeyCode::Down);
        }
        let screen = render_to_string(&mut app, 100, 28);
        assert!(screen.contains("▍ task19"), "the selection is task19");
        let paginated = app.tasks_offset;
        assert!(paginated > 0, "the list must have paginated");

        app.handle_key(KeyCode::Up);
        let screen = render_to_string(&mut app, 100, 28);
        assert_eq!(app.selected_task, 18);
        assert_eq!(app.tasks_offset, paginated, "the window stays put");
        assert!(
            screen.contains("▍ task18") && screen.contains("task19"),
            "the selection moved up, the row below stays visible"
        );

        for _ in 0..15 {
            app.handle_key(KeyCode::Up);
        }
        render_to_string(&mut app, 100, 28);
        assert_eq!(app.selected_task, 3);
        assert_eq!(
            app.tasks_offset, 3,
            "the view scrolled up along with the selection"
        );
    }

    #[test]
    fn pane_titles_show_their_hotkeys_and_help_renders() {
        let mut app = test_app(test_tasks());
        app.runs.push(finished_run(vec!["out".into()], 0));
        let screen = render_to_string(&mut app, 100, 28);
        assert!(screen.contains("[1]"), "the tasks pane shows its hotkey");
        assert!(screen.contains("[2]"), "the history pane shows its hotkey");
        assert!(screen.contains("[3]"), "the detail pane shows its hotkey");

        app.handle_key(KeyCode::Char('?'));
        let screen = render_to_string(&mut app, 100, 28);
        assert!(screen.contains("Keybindings"), "the overlay renders");
        assert!(
            screen.contains("run the task"),
            "the tasks bindings are listed"
        );
        assert!(
            screen.contains("Shift-hjkl/arrows  navigate the run output"),
            "long keys keep their gap to the description: {screen:?}"
        );
    }

    #[test]
    fn category_subregister_overlay_renders() {
        let tasks = vec![
            GradleTask {
                category: "Build".into(),
                name: "build".into(),
                description: None,
                deprecated: false,
            },
            GradleTask {
                category: "Verification".into(),
                name: "test".into(),
                description: None,
                deprecated: false,
            },
        ];
        let mut app = test_app(tasks);
        app.handle_key(KeyCode::Char('c'));
        let screen = render_to_string(&mut app, 100, 28);
        assert!(screen.contains("Categories"), "the subregister renders");
        assert!(screen.contains("[x]"), "entries start checked: {screen:?}");

        app.handle_key(KeyCode::Char(' '));
        let screen = render_to_string(&mut app, 100, 28);
        assert!(screen.contains("[ ]"), "the entry unchecked");
        assert!(!screen.contains("▍ build"), "the Build group is hidden");
        assert!(screen.contains("test"), "the Verification group shows");
    }

    #[test]
    fn horizontal_layout_resizes_the_strip_by_focus() {
        let content = Rect::new(0, 0, 100, 27);
        let panes = pane_areas(
            content,
            crate::app::Focus::Tasks,
            crate::app::Layout::Horizontal { strip_percent: 85 },
        );
        assert!(
            panes.tasks.height > panes.detail.height,
            "the strip grows for the task list"
        );
        let panes = pane_areas(
            content,
            crate::app::Focus::History,
            crate::app::Layout::Horizontal { strip_percent: 85 },
        );
        assert!(
            panes.tasks.height < panes.detail.height,
            "the output takes the strip's share"
        );
        let panes = pane_areas(
            content,
            crate::app::Focus::Detail,
            crate::app::Layout::Horizontal { strip_percent: 85 },
        );
        assert!(
            panes.tasks.height < panes.detail.height,
            "the focused detail pane grows whatever it shows"
        );
    }

    #[test]
    fn detail_pane_resizes_when_focused() {
        let mut app = test_app(test_tasks());
        let small = Rect::new(0, 0, 100, 27);
        let panes = pane_areas(small, app.focus, app.layout);
        let unfocused_detail = panes.detail.height;

        app.handle_key(KeyCode::Char('3'));
        assert_eq!(app.focus, Focus::Detail);
        let panes = pane_areas(small, app.focus, app.layout);
        assert!(
            panes.detail.height > unfocused_detail,
            "focusing the description pane grows it, content or not"
        );
    }

    #[test]
    fn output_pane_hotkey_renders_without_a_run() {
        let mut app = test_app(test_tasks());
        app.focus = Focus::History;
        app.last_list = Focus::History;
        let screen = render_to_string(&mut app, 80, 24);
        assert!(
            screen.contains("[3]"),
            "the output pane shows its hotkey without a run"
        );
        assert!(screen.contains("No run selected"));
    }

    #[test]
    fn statusline_shows_the_live_gradle_progress() {
        use crate::runner::{RunStatus, TaskRun};

        let mut app = test_app(test_tasks());
        app.focus = Focus::History;
        app.last_list = Focus::History;
        app.runs.push(TaskRun {
            task: "hello".into(),
            output: Vec::new(),
            started_at: std::time::Instant::now(),
            duration: None,
            status: RunStatus::Running,
        });
        app.live_run = Some(0);
        app.live_progress = Some(crate::ansi::Progress {
            percent: 75,
            phase: "EXECUTING".into(),
        });

        let screen = render_to_string(&mut app, 80, 24);
        assert!(
            screen.contains("RUNNING"),
            "the history statusline labels the live run"
        );
        assert!(
            screen.contains("75% EXECUTING"),
            "the statusline carries the gradle progress"
        );

        app.live_run = None;
        app.live_progress = None;
        let screen = render_to_string(&mut app, 80, 24);
        assert!(!screen.contains("EXECUTING"));
    }

    #[test]
    fn output_scrolls_horizontally_into_the_clipped_part() {
        let mut app = test_app(test_tasks());
        app.focus = Focus::History;
        app.last_list = Focus::History;
        app.runs
            .push(finished_run(vec![format!("{}MIDDLE", "x".repeat(100))], 0));
        app.selected_run = 0;

        let screen = render_to_string(&mut app, 100, 28);
        assert!(
            !screen.contains("MIDDLE"),
            "the line clips at the pane border"
        );
        app.handle_key_event(crossterm::event::KeyEvent {
            code: KeyCode::Right,
            modifiers: crossterm::event::KeyModifiers::SHIFT,
            kind: crossterm::event::KeyEventKind::Press,
            state: crossterm::event::KeyEventState::NONE,
        });
        let screen = render_to_string(&mut app, 100, 28);
        assert!(screen.contains("MIDDLE"), "the sideways scroll reveals it");
        assert!(screen.contains("col "), "the statusline shows the column");
    }

    #[test]
    fn options_modal_renders_presets_custom_input_and_hint() {
        let mut app = test_app(test_tasks());
        app.handle_key_event(crossterm::event::KeyEvent {
            code: KeyCode::Enter,
            modifiers: crossterm::event::KeyModifiers::SHIFT,
            kind: crossterm::event::KeyEventKind::Press,
            state: crossterm::event::KeyEventState::NONE,
        });
        assert!(app.options_modal_open());

        let screen = render_to_string(&mut app, 80, 24);
        assert!(screen.contains("Run build"), "the modal names the task");
        assert!(
            screen.contains("--refresh-dependencies"),
            "the config presets are listed"
        );
        assert!(screen.contains("flags "), "the custom input row renders");
        assert!(screen.contains("Space toggle"), "the key hint renders");
    }

    #[test]
    fn help_wraps_and_fits_on_narrow_screens() {
        let mut app = test_app(test_tasks());
        app.handle_key(KeyCode::Char('?'));
        let screen = render_to_string(&mut app, 40, 28);
        assert!(screen.contains("Keybindings"), "the overlay renders");
        assert!(
            screen.contains("Detail"),
            "long descriptions wrap instead of clipping"
        );
        assert!(screen.contains("quit"), "every entry fits the height");
    }

    #[test]
    fn wrapped_lines_counts_greedy_word_folds() {
        assert_eq!(wrapped_lines("one two three", 20), 1);
        assert_eq!(wrapped_lines("one two three", 8), 2);
        assert_eq!(wrapped_lines("one two three", 3), 3, "one word per fold");
        assert_eq!(wrapped_lines("a", 0), 1, "a zero-width pane folds once");
    }

    #[test]
    fn loading_state_shows_spinner_panel() {
        let mut app = App::new(
            test_check(),
            crate::config::Config::test(),
            "/tmp/gradleproj".into(),
            None,
        );
        assert!(app.is_loading(), "initial load must be in flight");
        app.tick = 3;
        let screen = render_to_string(&mut app, 80, 24);
        assert!(screen.contains("Loading tasks"), "loading panel missing");
        assert!(
            screen.contains("loading"),
            "statusline loading indicator missing"
        );
        while app.is_loading() {
            app.pump_task_events();
        }
    }

    #[test]
    fn borders_use_rounded_float_style() {
        let mut app = test_app(test_tasks());
        let screen = render_to_string(&mut app, 80, 24);
        assert!(screen.contains('╭'), "rounded float-style border missing");
        assert!(screen.contains('─'), "horizontal border edge missing");
        assert!(
            !screen.contains('┌'),
            "plain border corners should not be used"
        );
        assert!(
            !screen.contains("││"),
            "borders must not use barbed-wire horizontal edges"
        );
    }

    #[test]
    fn task_filter_renders_one_prompt_and_match_counts() {
        let mut app = test_app(test_tasks());
        app.runs.push(finished_run(vec!["done".into()], 0));
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('c'));
        app.handle_key(KeyCode::Char('l'));
        let screen = render_to_string(&mut app, 150, 24);
        assert_eq!(
            screen.matches("Enter confirm").count(),
            1,
            "the prompt renders only in the filtered pane"
        );
        assert!(screen.contains("Tasks (1/2)"), "title shows visible/total");
        assert!(
            screen.contains("History (1)"),
            "history title stays unfiltered"
        );
        assert!(screen.contains("build"), "the history entry stays visible");
    }

    #[test]
    fn history_filter_keeps_the_tasks_list_whole() {
        let mut app = test_app(test_tasks());
        app.runs.push(finished_run(vec!["done".into()], 0));
        app.focus = Focus::History;
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('c'));
        app.handle_key(KeyCode::Char('l'));
        let screen = render_to_string(&mut app, 150, 40);
        assert_eq!(
            screen.matches("Enter confirm").count(),
            1,
            "the prompt renders only in the history pane"
        );
        assert!(
            screen.contains("History (0/1)"),
            "title shows visible/total: got:\n{screen}"
        );
        assert!(
            screen.contains("No matches"),
            "history shows no matches: got:\n{screen}"
        );
        assert!(screen.contains("Tasks (2)"), "the tasks title stays whole");
        assert!(screen.contains("clean"), "the task list stays unfiltered");
    }

    #[test]
    fn search_field_renders_query_count_and_hint() {
        let mut app = test_app(test_tasks());
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('c'));
        app.handle_key(KeyCode::Char('l'));
        let screen = render_to_string(&mut app, 150, 40);
        assert!(
            screen.contains("Search · 1 match"),
            "field title: got\n{screen}"
        );
        assert!(screen.contains("/cl"), "field shows the query");
        assert!(screen.contains("Enter confirm"), "field shows the hint");
        let field_row = screen
            .lines()
            .position(|row| row.contains("Enter confirm"))
            .expect("search field row");
        let statusline_row = screen
            .lines()
            .position(|row| row.contains("TASKS"))
            .expect("statusline row");
        assert!(
            field_row < statusline_row,
            "the field sits above the statusline"
        );
    }

    #[test]
    fn search_prompt_filters_the_task_list() {
        let mut app = test_app(test_tasks());
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('c'));
        app.handle_key(KeyCode::Char('l'));
        assert!(app.search_prompt_open());
        let screen = render_to_string(&mut app, 150, 24);
        assert!(screen.contains("/cl"), "prompt shows the query");
        assert!(screen.contains("clean"));
        assert!(!screen.contains("build"), "non-matching task is hidden");

        let prompt_row = screen
            .lines()
            .position(|row| row.contains("Enter confirm"))
            .expect("prompt row inside the panel");
        let statusline_row = screen
            .lines()
            .position(|row| row.contains("TASKS"))
            .expect("statusline row");
        assert!(
            prompt_row < statusline_row,
            "the prompt is inside the panel, above the statusline"
        );
        let statusline = screen.lines().nth(statusline_row).unwrap();
        assert!(
            !statusline.contains("/cl"),
            "the open prompt is not duplicated in the statusline: {statusline:?}"
        );

        app.handle_key(KeyCode::Enter);
        let screen = render_to_string(&mut app, 150, 24);
        assert!(!app.search_prompt_open());
        assert!(screen.contains("/cl"), "statusline shows the active filter");
        assert!(screen.contains("clean"));
        assert!(!screen.contains("build"));
    }

    fn terminal_row(terminal: &mut Terminal<TestBackend>, row: u16, width: u16) -> String {
        let buffer = terminal.backend().buffer().clone();
        (0..width)
            .map(|x| buffer[(x, row)].symbol().chars().next().unwrap_or(' '))
            .collect()
    }

    #[test]
    fn prompt_inside_the_panel_does_not_move_the_statusline() {
        let mut app = test_app(test_tasks());
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let bottom = terminal_row(&mut terminal, 23, 80);
        assert!(bottom.contains("TASKS"), "statusline at the bottom");

        app.handle_key(KeyCode::Char('/'));
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let bottom = terminal_row(&mut terminal, 23, 80);
        assert!(
            bottom.contains("TASKS"),
            "the statusline stays the bottom bar: {bottom:?}"
        );
        assert!(
            !bottom.contains("Enter confirm"),
            "prompt leftovers in the statusline row: {bottom:?}"
        );

        app.handle_key(KeyCode::Esc);
        terminal.draw(|f| render(f, &mut app)).unwrap();
        let panel_bottom = terminal_row(&mut terminal, 22, 80);
        let bottom = terminal_row(&mut terminal, 23, 80);
        assert!(bottom.contains("TASKS"), "the statusline is the bottom bar");
        assert!(
            !panel_bottom.contains('/') && !panel_bottom.contains("Enter confirm"),
            "prompt leftovers inside the panel: {panel_bottom:?}"
        );
    }
}
