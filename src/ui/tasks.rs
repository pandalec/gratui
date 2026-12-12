use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::Style,
    text::{Line, Span, Text},
    widgets::{List, ListState, Paragraph},
};

use super::spinner;
use crate::app::{App, AppState, Focus};
use crate::gradle::GradleTask;
use crate::theme::Theme;

pub(crate) fn render(frame: &mut Frame, app: &App, area: Rect, theme: &Theme) -> usize {
    let title = match &app.state {
        AppState::TasksLoaded(tasks) => {
            let visible = app.visible_tasks().len();
            if visible < tasks.len() {
                format!("Tasks ({visible}/{})", tasks.len())
            } else {
                format!("Tasks ({})", tasks.len())
            }
        }
        _ => "Tasks".to_string(),
    };
    let block = super::panel_line(
        super::pane_title(&title, '1', app.focus == Focus::Tasks, theme),
        app.focus == Focus::Tasks,
        theme,
    );
    let block = if matches!(app.state, AppState::Error(_)) {
        block.border_style(Style::default().fg(theme.error))
    } else {
        block
    };
    let inner = block.inner(area);
    frame.render_widget(block, area);
    match &app.state {
        // Unreachable in practice: the ui replaces the whole screen
        // with a notice while the check blocks, and App::new moves a
        // usable check straight to Loading.
        AppState::GradleCheck => 0,
        AppState::Loading => {
            render_loading_content(frame, app.tick, inner, theme);
            0
        }
        AppState::TasksLoaded(tasks) => render_task_list(frame, app, tasks, inner, theme),
        AppState::Error(message) => {
            render_error_content(frame, message, inner, theme);
            0
        }
    }
}

fn render_task_list(
    frame: &mut Frame,
    app: &App,
    tasks: &[GradleTask],
    inner: Rect,
    theme: &Theme,
) -> usize {
    let query = app.task_filter();
    let visible = app.visible_tasks();

    if visible.is_empty() {
        let message = if query.is_some() {
            "No matches"
        } else {
            "No tasks found"
        };
        frame.render_widget(Paragraph::new(message), inner);
        return 0;
    }

    let row_width = inner.width.saturating_sub(2) as usize;

    let selected_position = visible
        .iter()
        .position(|&index| index == app.selected_task)
        .unwrap_or(0);

    let items: Vec<Line> = visible
        .iter()
        .enumerate()
        .map(|(position, &index)| {
            let task = &tasks[index];
            let name_style = if task.deprecated {
                Style::default().fg(theme.dim)
            } else {
                Style::default().fg(theme.text).bold()
            };
            let mut line = super::highlight_spans(
                &task.name,
                query,
                name_style,
                Style::default().fg(theme.accent).bold(),
            );
            if task.deprecated {
                line.push(Span::styled(
                    " [deprecated]",
                    Style::default().fg(theme.dim),
                ));
            }
            let used: usize = line.iter().map(Span::width).sum();
            let category = Span::styled(task.category.clone(), Style::default().fg(theme.dim));
            if used + category.width() < row_width {
                let gap = row_width - used - category.width();
                line.push(Span::raw(" ".repeat(gap)));
                line.push(category);
            }
            let mut line = Line::from(line);
            if position == selected_position {
                super::restyle_selected(&mut line, theme);
            }
            line
        })
        .collect();

    let list = List::new(items)
        .highlight_style(Style::default().bg(theme.selected).fg(theme.selected_text))
        .highlight_symbol("▍ ");

    let mut state = ListState::default();
    // Seed the offset kept from the last frame, so ratatui scrolls
    // minimally instead of pinning the selection to a pane edge.
    *state.offset_mut() = app.tasks_offset;
    state.select(Some(selected_position));
    frame.render_stateful_widget(list, inner, &mut state);

    state.offset()
}

fn render_loading_content(frame: &mut Frame, tick: usize, inner: Rect, theme: &Theme) {
    let content = Text::from(vec![
        Line::from(Span::styled(
            format!("{} Loading tasks...", spinner(tick)),
            Style::default().fg(theme.warning),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "gradle is collecting the task list",
            Style::default().fg(theme.dim),
        )),
    ]);

    let paragraph = Paragraph::new(content).alignment(Alignment::Center);
    frame.render_widget(paragraph, inner);
}

pub(crate) fn render_description(frame: &mut Frame, app: &App, area: Rect, theme: &Theme) {
    let task = match &app.state {
        AppState::TasksLoaded(tasks) => tasks.get(app.selected_task),
        _ => None,
    };
    let title = match task {
        Some(task) => task.name.clone(),
        None => "Description".to_string(),
    };
    let block = super::panel_line(
        super::pane_title(&title, '3', app.focus == Focus::Detail, theme),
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

    let mut lines: Vec<Line> = match task.and_then(|task| task.description.as_deref()) {
        Some(description) => description
            .lines()
            .map(|line| Line::from(line.to_string()))
            .collect(),
        None => vec![Line::from(Span::styled(
            if task.is_some() {
                "No description"
            } else {
                "No task selected"
            },
            Style::default().fg(theme.dim),
        ))],
    };

    if let Some(error) = app.load_error() {
        let mut report: Vec<Line> = error
            .lines()
            .map(|line| {
                Line::from(Span::styled(
                    line.to_string(),
                    Style::default().fg(theme.error),
                ))
            })
            .collect();
        report.push(Line::from(""));
        report.extend(lines);
        lines = report;
    }

    frame.render_widget(
        Paragraph::new(Text::from(lines))
            .wrap(ratatui::widgets::Wrap { trim: true })
            .style(Style::default().fg(theme.text)),
        inner,
    );
}

fn render_error_content(frame: &mut Frame, message: &str, inner: Rect, theme: &Theme) {
    let content = Text::from(vec![
        Line::from(Span::styled(message, Style::default().fg(theme.error))),
        Line::from(""),
        Line::from(Span::styled(
            "Press r to retry, q to quit",
            Style::default().fg(theme.dim),
        )),
    ]);

    let paragraph = Paragraph::new(content).alignment(Alignment::Center);
    frame.render_widget(paragraph, inner);
}
