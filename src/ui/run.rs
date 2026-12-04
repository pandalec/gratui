use ratatui::{
    Frame,
    layout::Rect,
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::{List, ListState, Paragraph},
};

use crate::app::{App, Focus};
use crate::runner::TaskRun;
use crate::theme::Theme;

// `scroll` is the offset from the tail; `None` follows the newest
// lines. Shared with the statusline's position indicator.
pub(crate) fn output_top_line(run: &TaskRun, scroll: Option<usize>, visible: usize) -> usize {
    match scroll {
        None => run.output.len().saturating_sub(visible),
        Some(offset) => run.output.len().saturating_sub(visible + offset),
    }
}

pub(crate) fn render_history(frame: &mut Frame, app: &App, area: Rect, theme: &Theme) -> usize {
    let visible_count = app.visible_runs().len();
    let title = if app.history_filter().is_some() && visible_count < app.runs.len() {
        format!("History ({}/{})", visible_count, app.runs.len())
    } else {
        format!("History ({})", app.runs.len())
    };
    let block = super::panel_line(
        super::pane_title(&title, '2', app.focus == Focus::History, theme),
        app.focus == Focus::History,
        theme,
    );

    if app.runs.is_empty() {
        frame.render_widget(Paragraph::new("No runs yet").block(block), area);
        return 0;
    }

    let query = app.history_filter();
    let visible = app.visible_runs();
    if visible.is_empty() {
        frame.render_widget(Paragraph::new("No matches").block(block), area);
        return 0;
    }

    let display: Vec<usize> = visible.iter().rev().copied().collect();
    let items: Vec<Line> = display
        .iter()
        .map(|&index| history_entry_line(&app.runs[index], query, theme))
        .collect();

    let list = List::new(items)
        .block(block)
        .highlight_style(Style::default().bg(theme.selected).fg(theme.background))
        .highlight_symbol("▍ ");

    let mut state = ListState::default();
    let selected_position = display
        .iter()
        .position(|&index| index == app.selected_run)
        .unwrap_or(0);
    // Seed the offset kept from the last frame, so ratatui scrolls
    // minimally instead of pinning the selection to a pane edge.
    *state.offset_mut() = app.history_offset;
    state.select(Some(selected_position));

    frame.render_stateful_widget(list, area, &mut state);

    state.offset()
}

fn history_entry_line(run: &TaskRun, query: Option<&str>, theme: &Theme) -> Line<'static> {
    let status_style = Style::default().fg(theme.status_color(&run.status)).bold();
    let mut spans = Vec::new();
    spans.extend(vec![Span::styled(
        format!("{:<10} ", run.status.label()),
        status_style,
    )]);
    spans.extend(super::highlight_spans(
        &run.task,
        query,
        Style::default().fg(theme.text),
        Style::default().fg(theme.accent).bold(),
    ));
    spans.push(Span::styled(
        format!(" - {}", run.elapsed_str()),
        Style::default().fg(theme.dim),
    ));
    Line::from(spans)
}

pub(crate) fn render_output(frame: &mut Frame, app: &App, area: Rect, theme: &Theme) {
    let Some(run) = app.runs.get(app.selected_run) else {
        let block = super::panel_line(
            super::pane_title("Output", '3', app.focus == Focus::Detail, theme),
            app.focus == Focus::Detail,
            theme,
        );
        frame.render_widget(block, area);
        let inner = Rect {
            x: area.x.saturating_add(1),
            y: area.y.saturating_add(1),
            width: area.width.saturating_sub(2),
            height: area.height.saturating_sub(2),
        };
        frame.render_widget(Paragraph::new("No run selected"), inner);
        return;
    };

    let status_style = Style::default().fg(theme.status_color(&run.status)).bold();
    let mut title = super::pane_title(
        &format!(
            "Output - {} [{}] ({})",
            run.task,
            run.status.label(),
            run.elapsed_str()
        ),
        '3',
        app.focus == Focus::Detail,
        theme,
    );
    if let Some(span) = title.spans.get_mut(1) {
        span.style = status_style;
    }
    let block = super::panel_line(title, app.focus == Focus::Detail, theme);

    let inner = block.inner(area);
    frame.render_widget(block, area);

    let visible_height = inner.height as usize;
    let total = run.output.len();
    let start = output_top_line(run, app.output_scroll, visible_height);

    let end = (start + visible_height).min(total);
    let lines: Vec<Line> = run.output[start..end].to_vec();
    let paragraph = Paragraph::new(lines)
        .scroll((0, app.output_hscroll))
        .style(Style::default().fg(theme.text));
    frame.render_widget(paragraph, inner);

    if let Some(offset) = app.output_scroll {
        let indicator = format!(
            " {} / {} ",
            total.saturating_sub(visible_height + offset),
            total
        );
        let popup = Rect {
            x: area.right().saturating_sub(indicator.len() as u16 + 2),
            y: area.bottom().saturating_sub(1),
            width: indicator.len() as u16 + 1,
            height: 1,
        };
        frame.render_widget(
            Paragraph::new(Span::styled(
                indicator,
                Style::default().fg(theme.background).bg(theme.selected),
            )),
            popup,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::super::render;
    use crate::app::{App, Focus};
    use crate::config::Config;
    use crate::gradle::{GradleCheck, GradleTask};
    use crate::runner::{RunStatus, TaskRun};
    use ratatui::{
        Terminal,
        backend::TestBackend,
        style::{Color, Style},
        text::{Line, Span},
    };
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

    fn app_with_output(output: Vec<Line<'static>>) -> App {
        let mut app = App::new(
            test_check(),
            Config::test(),
            "/tmp/gradleproj".into(),
            Some(vec![GradleTask {
                category: "Test".into(),
                name: "build".into(),
                description: None,
                deprecated: false,
            }]),
        );
        app.focus = Focus::History;
        app.last_list = Focus::History;
        app.runs.push(TaskRun {
            task: "build".into(),
            output,
            started_at: Instant::now(),
            duration: Some(Duration::from_secs(2)),
            status: RunStatus::Finished(0),
        });
        app.selected_run = 0;
        app
    }

    fn plain_lines(lines: &[&str]) -> Vec<Line<'static>> {
        lines
            .iter()
            .map(|line| Line::from((*line).to_string()))
            .collect()
    }

    fn line_fg(app: &mut App, needle: &str) -> Option<Color> {
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|f| render(f, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        for y in 0..24 {
            let row: String = (0..80)
                .map(|x| buffer[(x, y)].symbol().chars().next().unwrap_or(' '))
                .collect();
            let Some(byte_offset) = row.find(needle) else {
                continue;
            };
            let column = row[..byte_offset].chars().count() as u16;
            return Some(buffer[(column, y)].fg);
        }
        None
    }

    #[test]
    fn gradle_colors_are_passed_through() {
        let styled = Line::from(vec![
            Span::styled("> Task".to_string(), Style::default().fg(Color::Green)),
            Span::from(" :build"),
        ]);
        let mut app = app_with_output(vec![styled]);
        assert_eq!(
            line_fg(&mut app, "> Task"),
            Some(Color::Green),
            "kept style"
        );
        assert_eq!(line_fg(&mut app, ":build"), Some(app.theme().text));
    }

    #[test]
    fn unstyled_lines_use_the_theme_text_color() {
        let mut app = app_with_output(plain_lines(&["BUILD SUCCESSFUL in 2s"]));
        assert_eq!(
            line_fg(&mut app, "BUILD SUCCESSFUL"),
            Some(app.theme().text)
        );
    }

    #[test]
    fn interrupted_history_entry_keeps_a_gap_before_the_task_name() {
        let mut app = app_with_output(plain_lines(&["BUILD SUCCESSFUL in 3s"]));
        app.runs[0].task = "downloadDependencies".into();
        app.runs[0].duration = Some(Duration::from_secs(3));
        app.runs[0].status = RunStatus::Interrupted;
        let screen = super::super::tests::render_to_string(&mut app, 120, 24);
        assert!(
            screen.contains("INTERRUPT  downloadDependencies - 3s"),
            "the longest status label must not touch the task name, got:\n{screen}"
        );
    }
}
