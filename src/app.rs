use std::io;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime};

use crossterm::event::{Event, KeyCode, KeyEventKind, MouseButton, MouseEventKind};
use ratatui::layout::Rect;

use crate::ansi::Progress;
use crate::cache::{self, CacheData, CachedRun};
use crate::config::Config;
use crate::fuzzy;
use crate::gradle::{GradleCheck, GradleTask, TaskLoadResult, spawn_task_loader};
use crate::runner::{Interrupt, RunEvent, RunStatus, TaskRun, spawn_run};
use crate::select::{self, Screen, Selection};
use crate::theme::{Flavor, Theme};
use ratatui::Terminal;
use ratatui::backend::Backend;

const POLL_INTERVAL: Duration = Duration::from_millis(100);

const DOUBLE_CLICK_WINDOW: Duration = Duration::from_millis(500);

// The theme file's mtime is checked every N frames, about once a
// second at the usual frame rate.
const THEME_CHECK_FRAMES: usize = 10;

pub(crate) fn pane_inner(area: Rect) -> Rect {
    Rect {
        x: area.x.saturating_add(1),
        y: area.y.saturating_add(1),
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(2),
    }
}

fn list_first_row(inner: Rect, row: u16) -> Option<usize> {
    (row >= inner.y && row < inner.y + inner.height).then(|| (row - inner.y) as usize)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Tasks,
    History,
    Detail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    Horizontal { strip_percent: u16 },
    Vertical,
}

impl Layout {
    pub fn resolve(configured: &str, strip_percent: u8) -> Self {
        match configured {
            "vertical" => Layout::Vertical,
            _ => Layout::Horizontal {
                strip_percent: strip_percent as u16,
            },
        }
    }
}

pub enum AppState {
    GradleCheck,
    Loading,
    TasksLoaded(Vec<GradleTask>),
    Error(String),
}

struct Search {
    query: String,
    prompt_open: bool,
    // The list `/` was pressed on; only that list is filtered and only
    // there the prompt renders.
    target: Focus,
}

// The Shift-Enter modal: preset flags to toggle plus a custom input.
struct OptionsModal {
    task: String,
    presets: Vec<(String, bool)>,
    selection: usize,
    input_focused: bool,
    custom: String,
}

// A held left button: `dragging` marks a move so a release without one
// still acts as a click; `selectable` records whether the press began
// inside the output pane, the only region a drag can select.
#[derive(Debug, Clone, Copy)]
struct Press {
    start: (u16, u16),
    dragging: bool,
    selectable: bool,
}

pub struct App {
    running: bool,
    pub(crate) gradle_check: GradleCheck,
    pub(crate) config: Config,
    pub(crate) working_dir: PathBuf,
    pub(crate) state: AppState,
    pub(crate) focus: Focus,
    // The list focused before the cursor moved to the detail pane; the
    // detail pane and the scroll keys act on it.
    pub(crate) last_list: Focus,
    pub(crate) layout: Layout,
    help: bool,
    // None shows all categories; the set only its members.
    active_categories: Option<std::collections::HashSet<String>>,
    category_menu: bool,
    category_menu_selection: usize,
    pub(crate) tasks_height: u16,
    pub(crate) history_height: u16,
    pub(crate) detail_height: u16,
    pub(crate) detail_width: u16,
    pub(crate) selected_task: usize,
    pub(crate) runs: Vec<TaskRun>,
    pub(crate) selected_run: usize,
    // None follows the output tail; Some is the pinned top line.
    pub(crate) output_scroll: Option<usize>,
    pub(crate) output_hscroll: u16,
    // List scroll offsets written back by the renderer each frame, so
    // the view keeps following the cursor between frames.
    pub(crate) tasks_offset: usize,
    pub(crate) history_offset: usize,
    pub(crate) detail_inner: Rect,
    last_click: Option<(Instant, u16)>,
    press: Option<Press>,
    selection: Option<Selection>,
    screen: Screen,
    note: Option<String>,
    pub(crate) tick: usize,
    base_flavor: Flavor,
    flavor: Flavor,
    // Set once `b` flipped away from the theme file's own flavor; the
    // built-in palette then stands in for flavors the file lacks.
    flavor_toggled: bool,
    theme: Theme,
    theme_file: Option<PathBuf>,
    theme_mtime: Option<SystemTime>,
    receiver: Option<Receiver<RunEvent>>,
    run_handle: Option<Interrupt>,
    interrupted: bool,
    pub(crate) live_run: Option<usize>,
    pub(crate) live_progress: Option<Progress>,
    task_loader: Option<Receiver<TaskLoadResult>>,
    // A failed refresh keeps the loaded list on screen; the
    // statusline carries this instead.
    pub(crate) load_error: Option<String>,
    search: Option<Search>,
    options_modal: Option<OptionsModal>,
}

impl App {
    // Preloaded tasks skip the background load; tests use this to
    // stay synchronous.
    pub fn new(
        gradle_check: GradleCheck,
        config: Config,
        working_dir: PathBuf,
        tasks: Option<Vec<GradleTask>>,
    ) -> Self {
        let layout = Layout::resolve(&config.layout, config.strip_percent);
        let mut app = Self {
            running: true,
            gradle_check,
            config,
            working_dir,
            state: AppState::GradleCheck,
            focus: Focus::Tasks,
            last_list: Focus::Tasks,
            layout,
            help: false,
            active_categories: None,
            category_menu: false,
            category_menu_selection: 0,
            tasks_height: 10,
            history_height: 10,
            detail_height: 10,
            detail_width: 80,
            selected_task: 0,
            runs: Vec::new(),
            selected_run: 0,
            output_scroll: None,
            output_hscroll: 0,
            tasks_offset: 0,
            history_offset: 0,
            detail_inner: Rect::default(),
            last_click: None,
            press: None,
            selection: None,
            screen: Screen::default(),
            note: None,
            tick: 0,
            base_flavor: Flavor::Dark,
            flavor: Flavor::Dark,
            flavor_toggled: false,
            theme: Theme::terminal(Flavor::Dark),
            theme_file: None,
            theme_mtime: None,
            receiver: None,
            run_handle: None,
            interrupted: false,
            live_run: None,
            live_progress: None,
            task_loader: None,
            load_error: None,
            search: None,
            options_modal: None,
        };

        match tasks {
            Some(tasks) => app.state = AppState::TasksLoaded(tasks),
            None => {
                let restored = if app.config.cache {
                    cache::load(
                        &app.working_dir,
                        app.config.show_all_tasks,
                        app.config.cache_time_hours,
                    )
                    .map(|data| {
                        app.restore_from_cache(data);
                    })
                    .is_some()
                } else {
                    false
                };
                if !restored && app.can_load_tasks() {
                    app.state = AppState::Loading;
                    app.begin_task_load();
                }
            }
        }
        app
    }

    fn restore_from_cache(&mut self, data: CacheData) {
        let task_count = data.tasks.len();
        let run_count = data.runs.len();
        self.focus = Self::focus_from_str(&data.focus);
        self.last_list = Self::focus_from_str(&data.last_list);
        self.selected_task = data.selected_task.min(task_count.saturating_sub(1));
        self.selected_run = data.selected_run.min(run_count.saturating_sub(1));
        self.runs = data
            .runs
            .iter()
            .map(|run| TaskRun {
                task: run.task.clone(),
                output: cache::ansi_to_lines(&run.output),
                started_at: Instant::now(),
                duration: Some(Duration::from_millis(run.duration_ms)),
                status: Self::status_from_cache(&run.status, run.exit_code),
            })
            .collect();
        self.state = AppState::TasksLoaded(data.tasks);
    }

    fn focus_as_str(focus: Focus) -> &'static str {
        match focus {
            Focus::Tasks => "tasks",
            Focus::History => "history",
            Focus::Detail => "detail",
        }
    }

    fn focus_from_str(focus: &str) -> Focus {
        match focus {
            "history" => Focus::History,
            "detail" => Focus::Detail,
            _ => Focus::Tasks,
        }
    }

    fn status_from_cache(status: &str, exit_code: i32) -> RunStatus {
        match status {
            "ok" => RunStatus::Finished(0),
            "fail" => RunStatus::Finished(exit_code),
            "interrupted" => RunStatus::Interrupted,
            _ => RunStatus::Terminated,
        }
    }

    pub fn save_cache(&self) {
        if !self.config.cache || self.load_error.is_some() {
            return;
        }
        let AppState::TasksLoaded(tasks) = &self.state else {
            return;
        };
        let runs = self
            .runs
            .iter()
            .map(|run| {
                let (status, exit_code) = match &run.status {
                    RunStatus::Running => ("killed", 0),
                    RunStatus::Finished(code) => (if *code == 0 { "ok" } else { "fail" }, *code),
                    RunStatus::Interrupted => ("interrupted", 0),
                    RunStatus::Terminated => ("killed", 0),
                };
                CachedRun {
                    task: run.task.clone(),
                    status: status.to_string(),
                    exit_code,
                    duration_ms: run.elapsed().as_millis() as u64,
                    output: cache::lines_to_ansi(&run.output),
                }
            })
            .collect();
        let _ = cache::save(
            &self.working_dir,
            CacheData {
                version: 0,
                working_dir: String::new(),
                written_at: 0,
                show_all_tasks: self.config.show_all_tasks,
                focus: Self::focus_as_str(self.focus).to_string(),
                last_list: Self::focus_as_str(self.last_list).to_string(),
                selected_task: self.selected_task,
                selected_run: self.selected_run,
                tasks: tasks.clone(),
                runs,
            },
        );
    }

    fn can_load_tasks(&self) -> bool {
        self.gradle_check.is_gradle_project && self.get_gradle_command().is_some()
    }

    // True when the directory has no usable gradle: the panes have
    // nothing to show, so the ui falls back to a plain status notice.
    pub(crate) fn gradle_check_blocked(&self) -> bool {
        matches!(self.state, AppState::GradleCheck) && !self.can_load_tasks()
    }

    pub fn get_gradle_command(&self) -> Option<&str> {
        self.gradle_check.get_command(&self.config)
    }

    pub fn is_loading(&self) -> bool {
        self.task_loader.is_some()
    }

    pub(crate) fn load_error(&self) -> Option<&str> {
        self.load_error.as_deref()
    }

    pub fn theme(&self) -> &Theme {
        &self.theme
    }

    pub fn set_flavor(&mut self, flavor: Flavor) {
        self.base_flavor = flavor;
        self.apply_theme();
    }

    pub fn set_theme_file(&mut self, path: Option<PathBuf>) {
        self.theme_file = path;
        self.apply_theme();
    }

    fn home_flavor(&self) -> Flavor {
        match &self.theme_file {
            Some(path) => Theme::file_flavor(path).unwrap_or(self.base_flavor),
            None => self.base_flavor,
        }
    }

    fn apply_theme(&mut self) {
        let home = self.home_flavor();
        // A theme file carries only its own flavor; a toggled flavor
        // it was not written for falls back to the built-in palette.
        if self.flavor_toggled && self.flavor != home {
            self.theme = Theme::built_in(self.flavor);
        } else {
            self.flavor = home;
            self.theme = match &self.theme_file {
                Some(path) => Theme::load_path(path, home),
                None => Theme::terminal(home),
            };
        }
        self.theme_mtime = self.theme_file_mtime();
    }

    fn theme_file_mtime(&self) -> Option<SystemTime> {
        let path = self.theme_file.as_ref()?;
        std::fs::metadata(path).ok()?.modified().ok()
    }

    fn reload_theme_if_changed(&mut self) {
        if self.theme_file_mtime() != self.theme_mtime {
            self.apply_theme();
        }
    }

    fn toggle_flavor(&mut self) {
        self.flavor = match self.flavor {
            Flavor::Dark => Flavor::Light,
            Flavor::Light => Flavor::Dark,
        };
        self.flavor_toggled = true;
        self.apply_theme();
    }

    pub(crate) fn search_query(&self) -> Option<&str> {
        self.search.as_ref().map(|search| search.query.as_str())
    }

    pub(crate) fn search_target(&self) -> Option<Focus> {
        self.search.as_ref().map(|search| search.target)
    }

    pub(crate) fn task_filter(&self) -> Option<&str> {
        self.search
            .as_ref()
            .filter(|search| search.target == Focus::Tasks)
            .map(|search| search.query.as_str())
    }

    pub(crate) fn history_filter(&self) -> Option<&str> {
        self.search
            .as_ref()
            .filter(|search| search.target == Focus::History)
            .map(|search| search.query.as_str())
    }

    pub(crate) fn search_prompt_open(&self) -> bool {
        self.search
            .as_ref()
            .is_some_and(|search| search.prompt_open)
    }

    pub(crate) fn options_modal_open(&self) -> bool {
        self.options_modal.is_some()
    }

    pub(crate) fn options_task(&self) -> &str {
        self.options_modal
            .as_ref()
            .map(|modal| modal.task.as_str())
            .unwrap_or_default()
    }

    pub(crate) fn options_presets(&self) -> &[(String, bool)] {
        self.options_modal
            .as_ref()
            .map(|modal| modal.presets.as_slice())
            .unwrap_or(&[])
    }

    pub(crate) fn options_selection(&self) -> usize {
        self.options_modal
            .as_ref()
            .map(|modal| modal.selection)
            .unwrap_or(0)
    }

    pub(crate) fn options_input_focused(&self) -> bool {
        self.options_modal
            .as_ref()
            .is_some_and(|modal| modal.input_focused)
    }

    pub(crate) fn options_custom(&self) -> &str {
        self.options_modal
            .as_ref()
            .map(|modal| modal.custom.as_str())
            .unwrap_or_default()
    }

    pub(crate) fn visible_tasks(&self) -> Vec<usize> {
        let AppState::TasksLoaded(tasks) = &self.state else {
            return Vec::new();
        };
        let categories = self.active_categories.as_ref();
        let mut visible: Vec<usize> = tasks
            .iter()
            .enumerate()
            .filter(|(_, task)| categories.is_none_or(|active| active.contains(&task.category)))
            .map(|(index, _)| index)
            .filter(|&index| {
                self.task_filter()
                    .is_none_or(|query| fuzzy::matches(&tasks[index].name, query))
            })
            .collect();
        // While the filter is active the best match leads the list; the
        // stable sort keeps the task order for equal scores.
        if let Some(query) = self.task_filter().filter(|query| !query.is_empty()) {
            visible.sort_by_key(|&index| {
                std::cmp::Reverse(fuzzy::score(&tasks[index].name, query).unwrap_or(0))
            });
        }
        visible
    }

    pub(crate) fn categories(&self) -> Vec<String> {
        let AppState::TasksLoaded(tasks) = &self.state else {
            return Vec::new();
        };
        let mut categories: Vec<String> = tasks
            .iter()
            .map(|task| task.category.clone())
            .collect::<std::collections::HashSet<_>>()
            .into_iter()
            .collect();
        categories.sort();
        categories
    }

    pub(crate) fn category_active(&self, category: &str) -> bool {
        self.active_categories
            .as_ref()
            .is_none_or(|active| active.contains(category))
    }

    fn toggle_category(&mut self, category: &str) {
        let all = self.categories();
        let active = self
            .active_categories
            .get_or_insert_with(|| all.into_iter().collect());
        if !active.remove(category) {
            active.insert(category.to_string());
        }
        self.snap_selection_to_visible();
    }

    pub(crate) fn category_menu_open(&self) -> bool {
        self.category_menu
    }

    pub(crate) fn category_filter_active(&self) -> bool {
        self.active_categories.is_some()
    }

    pub(crate) fn category_menu_selection(&self) -> usize {
        self.category_menu_selection
    }

    fn open_category_menu(&mut self) {
        if self.categories().is_empty() {
            return;
        }
        self.category_menu = true;
        self.category_menu_selection = 0;
    }

    fn handle_category_menu_key(&mut self, key: KeyCode) {
        let len = self.categories().len();
        match key {
            KeyCode::Char('c') | KeyCode::Esc | KeyCode::Enter => self.category_menu = false,
            KeyCode::Up | KeyCode::Char('k') => {
                self.category_menu_selection = self.category_menu_selection.saturating_sub(1);
            }
            KeyCode::Down | KeyCode::Char('j') => {
                if len > 0 {
                    self.category_menu_selection = (self.category_menu_selection + 1).min(len - 1);
                }
            }
            KeyCode::Char(' ') => {
                if let Some(category) = self.categories().get(self.category_menu_selection) {
                    let category = category.clone();
                    self.toggle_category(&category);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn visible_runs(&self) -> Vec<usize> {
        let mut visible: Vec<usize> = self
            .runs
            .iter()
            .enumerate()
            .filter(|(_, run)| {
                self.history_filter()
                    .is_none_or(|query| fuzzy::matches(&run.task, query))
            })
            .map(|(index, _)| index)
            .collect();
        if let Some(query) = self.history_filter().filter(|query| !query.is_empty()) {
            // The history renders the vec reversed, so the ascending
            // sort puts the best match on the top row.
            visible.sort_by_key(|&index| fuzzy::score(&self.runs[index].task, query).unwrap_or(0));
        }
        visible
    }

    fn open_search_prompt(&mut self) {
        let focus = self.layout_focus();
        // Refining an existing filter keeps its query; opening `/` on
        // the other list starts fresh instead of leaking the query
        // across lists.
        let query = self
            .search
            .as_ref()
            .filter(|search| search.target == focus)
            .map(|search| search.query.clone())
            .unwrap_or_default();
        self.search = Some(Search {
            query,
            prompt_open: true,
            target: focus,
        });
    }

    fn confirm_search(&mut self) {
        let query_is_empty = self
            .search
            .as_ref()
            .is_some_and(|search| search.query.is_empty());
        if query_is_empty {
            self.search = None;
        } else if let Some(search) = &mut self.search {
            search.prompt_open = false;
        }
    }

    fn cancel_search(&mut self) {
        self.search = None;
    }

    fn handle_search_input(&mut self, key: KeyCode) {
        // The history renders newest-first, so its Up is the newer
        // run: the inverse of the task list.
        let history = self
            .search
            .as_ref()
            .is_some_and(|s| s.target == Focus::History);
        match key {
            KeyCode::Char(c) => {
                if let Some(search) = &mut self.search {
                    search.query.push(c);
                }
                self.select_top_match();
            }
            KeyCode::Backspace => {
                if let Some(search) = &mut self.search {
                    search.query.pop();
                }
                self.select_top_match();
            }
            KeyCode::Enter => self.confirm_search(),
            KeyCode::Esc => self.cancel_search(),
            KeyCode::Up => self.move_selection(if history { 1 } else { -1 }),
            KeyCode::Down => self.move_selection(if history { -1 } else { 1 }),
            _ => {}
        }
    }

    fn select_top_match(&mut self) {
        let snapped = match self.focus {
            Focus::Tasks => self.visible_tasks().first().copied(),
            // The history renders newest-first: its top row is the
            // last entry of the visible list.
            Focus::History => self.visible_runs().last().copied(),
            Focus::Detail => return,
        };
        if let Some(snapped) = snapped {
            match self.focus {
                Focus::Tasks => self.selected_task = snapped,
                Focus::History => self.selected_run = snapped,
                Focus::Detail => {}
            }
        }
    }

    fn snap_selection_to_visible(&mut self) {
        let visible = match self.focus {
            Focus::Tasks => self.visible_tasks(),
            Focus::History => self.visible_runs(),
            Focus::Detail => return, // no list selection to snap
        };
        let selected = match self.focus {
            Focus::Tasks => self.selected_task,
            Focus::History => self.selected_run,
            Focus::Detail => return,
        };
        let Some(first_visible) = visible.first().copied() else {
            return; // nothing matches; keep the selection
        };
        if !visible.contains(&selected) {
            // The history renders newest-first, so its top row is the
            // last entry of the visible list.
            let snapped = match self.focus {
                Focus::History => visible.last().copied().unwrap_or(first_visible),
                _ => first_visible,
            };
            match self.focus {
                Focus::Tasks => self.selected_task = snapped,
                Focus::History => self.selected_run = snapped,
                Focus::Detail => {}
            }
        }
    }

    fn move_selection(&mut self, step: i32) {
        match self.focus {
            Focus::Tasks => {
                let visible = self.visible_tasks();
                let Some(position) = Self::position_in(&visible, self.selected_task) else {
                    return;
                };
                self.selected_task = visible[Self::step(position, step, visible.len())];
            }
            Focus::History => {
                let visible = self.visible_runs();
                let Some(position) = Self::position_in(&visible, self.selected_run) else {
                    return;
                };
                self.selected_run = visible[Self::step(position, step, visible.len())];
            }
            Focus::Detail => {}
        }
    }

    fn jump_selection(&mut self, first: bool) {
        let visible = match self.focus {
            Focus::Tasks => self.visible_tasks(),
            Focus::History => self.visible_runs(),
            Focus::Detail => return,
        };
        // The history renders newest-first, so its display ends are
        // the reverse of the run order.
        let target = match (self.focus, first) {
            (Focus::Tasks, true) | (Focus::History, false) => visible.first(),
            (Focus::Tasks, false) | (Focus::History, true) => visible.last(),
            (Focus::Detail, _) => return,
        };
        let Some(&target) = target else {
            return;
        };
        match self.focus {
            Focus::Tasks => self.selected_task = target,
            Focus::History => {
                self.selected_run = target;
                self.reset_output_view();
            }
            Focus::Detail => {}
        }
    }

    fn move_selection_half_page(&mut self, down: bool) {
        let height = match self.focus {
            Focus::Tasks => self.tasks_height,
            Focus::History => self.history_height,
            Focus::Detail => self.detail_height,
        };
        let steps = (height / 2).max(1);
        let step = if down { 1 } else { -1 };
        for _ in 0..steps {
            self.move_selection(step);
        }
    }

    fn position_in(visible: &[usize], selected: usize) -> Option<usize> {
        visible.iter().position(|index| *index == selected)
    }

    fn step(position: usize, step: i32, length: usize) -> usize {
        let moved = position as i64 + i64::from(step);
        moved.clamp(0, (length - 1) as i64) as usize
    }

    fn begin_task_load(&mut self) {
        if self.task_loader.is_some() {
            return;
        }
        let Some(cmd) = self.get_gradle_command().map(str::to_owned) else {
            return;
        };
        let all_tasks = self.config.show_all_tasks;
        self.load_error = None;
        self.task_loader = Some(spawn_task_loader(&cmd, &self.working_dir, all_tasks));
    }

    pub fn pump_task_events(&mut self) {
        let result = match &self.task_loader {
            None => return,
            Some(loader) => match loader.try_recv() {
                Ok(result) => Some(result),
                Err(mpsc::TryRecvError::Empty) => None,
                Err(mpsc::TryRecvError::Disconnected) => {
                    Some(Err(io::Error::other("task loader exited unexpectedly")))
                }
            },
        };

        if let Some(result) = result {
            match result {
                Ok(tasks) => {
                    self.selected_task = self.selected_task.min(tasks.len().saturating_sub(1));
                    if let Some(active) = &mut self.active_categories {
                        for task in &tasks {
                            active.insert(task.category.clone());
                        }
                    }
                    self.state = AppState::TasksLoaded(tasks);
                    self.save_cache();
                }
                Err(e) => {
                    if !matches!(self.state, AppState::TasksLoaded(_)) {
                        self.state = AppState::TasksLoaded(Vec::new());
                    }
                    self.load_error = Some(format!("Failed to load tasks: {e}"));
                }
            }
            self.task_loader = None;
        }
    }

    pub fn is_task_running(&self) -> bool {
        self.live_run.is_some() && self.receiver.is_some()
    }

    pub fn live_run_index(&self) -> Option<usize> {
        self.live_run
    }

    pub fn live_progress(&self) -> Option<&Progress> {
        self.live_progress.as_ref()
    }

    pub fn start_selected_task(&mut self) -> Result<(), String> {
        let task_name = match &self.state {
            AppState::TasksLoaded(tasks) => tasks.get(self.selected_task).map(|t| t.name.clone()),
            _ => None,
        };
        let Some(task_name) = task_name else {
            return Ok(());
        };
        self.start_task(&task_name)
    }

    fn interrupt_run(&mut self) {
        let Some(handle) = self.run_handle.as_ref() else {
            return;
        };
        handle.raise();
        self.interrupted = true;
        self.note = Some("interrupting".into());
    }

    fn selected_task_name(&self) -> Option<String> {
        match self.focus {
            Focus::Tasks => match &self.state {
                AppState::TasksLoaded(tasks) => {
                    tasks.get(self.selected_task).map(|task| task.name.clone())
                }
                _ => None,
            },
            Focus::History => self.runs.get(self.selected_run).map(|run| run.task.clone()),
            Focus::Detail => None,
        }
    }

    fn open_options_modal(&mut self) {
        let Some(task) = self.selected_task_name() else {
            return;
        };
        let presets = self
            .config
            .preset_flags
            .iter()
            .map(|flag| (flag.clone(), false))
            .collect();
        self.options_modal = Some(OptionsModal {
            task,
            presets,
            selection: 0,
            input_focused: false,
            custom: String::new(),
        });
    }

    fn handle_options_input(&mut self, key: KeyCode) {
        match key {
            KeyCode::Esc => self.options_modal = None,
            KeyCode::Enter => self.run_from_options_modal(),
            KeyCode::Tab => {
                if let Some(modal) = &mut self.options_modal {
                    modal.input_focused = !modal.input_focused;
                }
            }
            _ => {
                let Some(modal) = &mut self.options_modal else {
                    return;
                };
                if modal.input_focused {
                    match key {
                        KeyCode::Char(c) => modal.custom.push(c),
                        KeyCode::Backspace => {
                            modal.custom.pop();
                        }
                        KeyCode::Up | KeyCode::Down => modal.input_focused = false,
                        _ => {}
                    }
                } else {
                    match key {
                        KeyCode::Up | KeyCode::Char('k') => {
                            modal.selection = modal.selection.saturating_sub(1);
                        }
                        KeyCode::Down | KeyCode::Char('j') => {
                            if !modal.presets.is_empty() {
                                modal.selection =
                                    (modal.selection + 1).min(modal.presets.len() - 1);
                            }
                        }
                        KeyCode::Char(' ') => {
                            if let Some((_, checked)) = modal.presets.get_mut(modal.selection) {
                                *checked = !*checked;
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn run_from_options_modal(&mut self) {
        let Some(modal) = self.options_modal.take() else {
            return;
        };
        let mut flags: Vec<String> = modal
            .presets
            .into_iter()
            .filter(|(_, checked)| *checked)
            .map(|(flag, _)| flag)
            .collect();
        flags.extend(modal.custom.split_whitespace().map(str::to_string));
        if let Err(e) = self.spawn_task(&modal.task, &flags) {
            self.state = AppState::Error(e);
        }
    }

    fn start_task(&mut self, task_name: &str) -> Result<(), String> {
        self.spawn_task(task_name, &[])
    }

    fn spawn_task(&mut self, task_name: &str, extra_flags: &[String]) -> Result<(), String> {
        if self.is_task_running() {
            return Ok(());
        }
        let Some(cmd) = self.get_gradle_command().map(str::to_owned) else {
            return Err("No gradle command available".to_string());
        };
        let mut flags = self.config.gradle_flags.clone();
        flags.extend_from_slice(extra_flags);

        let (receiver, run_handle) = spawn_run(&cmd, task_name, &self.working_dir, &flags)
            .map_err(|e| format!("Failed to start task: {e}"))?;

        self.runs.push(TaskRun {
            task: task_name.to_string(),
            output: Vec::new(),
            started_at: Instant::now(),
            duration: None,
            status: RunStatus::Running,
        });
        self.live_run = Some(self.runs.len() - 1);
        self.live_progress = None;
        self.receiver = Some(receiver);
        self.run_handle = Some(run_handle);
        self.interrupted = false;
        self.selected_run = self.runs.len() - 1;
        self.output_scroll = None;
        self.set_focus(Focus::History);
        Ok(())
    }

    pub fn pump_run_events(&mut self) {
        let Some(rx) = &self.receiver else {
            return;
        };
        loop {
            match rx.try_recv() {
                Ok(RunEvent::Line(line)) => {
                    if let Some(idx) = self.live_run {
                        self.runs[idx].output.push(line);
                    }
                }
                Ok(RunEvent::Progress(progress)) => {
                    if self.live_run.is_some() {
                        self.live_progress = Some(progress);
                    }
                }
                Ok(RunEvent::Done(code)) => {
                    let was_interrupted = self.interrupted;
                    if let Some(idx) = self.live_run {
                        let run = &mut self.runs[idx];
                        run.duration = Some(run.started_at.elapsed());
                        run.status = match code {
                            _ if was_interrupted => RunStatus::Interrupted,
                            Some(c) => RunStatus::Finished(c),
                            None => RunStatus::Terminated,
                        };
                    }
                    if was_interrupted {
                        self.note = Some("run interrupted".into());
                    }
                    self.interrupted = false;
                    self.live_progress = None;
                    self.receiver = None;
                    self.run_handle = None;
                    self.live_run = None;
                    self.save_cache();
                    break;
                }
                Err(_) => break,
            }
        }
    }

    pub fn handle_key_event(&mut self, key: crossterm::event::KeyEvent) {
        if key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL)
        {
            // Overlays own the keyboard; only the run interrupt
            // stays global.
            let overlay = self.search_prompt_open()
                || self.category_menu
                || self.help
                || self.options_modal.is_some();
            match key.code {
                KeyCode::Char('c') => self.interrupt_run(),
                KeyCode::Char('d') if !overlay => self.half_page(true),
                KeyCode::Char('u') if !overlay => self.half_page(false),
                // Terminals without the kitty keyboard protocol send
                // Shift-Enter as a newline, which raw mode decodes
                // as Ctrl+J.
                KeyCode::Char('j') if !overlay => {
                    self.open_options_modal();
                }
                _ => {}
            }
            return;
        }
        if key
            .modifiers
            .contains(crossterm::event::KeyModifiers::SHIFT)
            && key.code == KeyCode::Enter
            && !self.help
            && self.options_modal.is_none()
        {
            self.open_options_modal();
            return;
        }
        if key
            .modifiers
            .contains(crossterm::event::KeyModifiers::SHIFT)
            && self.layout_focus() == Focus::History
        {
            match key.code {
                KeyCode::Left | KeyCode::Char('H') => {
                    self.scroll_output_horizontal(-10);
                    return;
                }
                KeyCode::Right | KeyCode::Char('L') => {
                    self.scroll_output_horizontal(10);
                    return;
                }
                KeyCode::Char('K') => {
                    self.scroll_output(1);
                    return;
                }
                KeyCode::Char('J') => {
                    self.scroll_output(-1);
                    return;
                }
                _ => {}
            }
        }
        self.handle_key(key.code);
    }

    fn half_page(&mut self, down: bool) {
        match self.focus {
            Focus::Tasks | Focus::History => self.move_selection_half_page(down),
            Focus::Detail => {
                if self.last_list == Focus::History {
                    let half = (self.detail_height / 2).max(1) as i32;
                    self.scroll_output(if down { -half } else { half });
                }
            }
        }
    }

    pub fn handle_key(&mut self, key: KeyCode) {
        self.selection = None;
        self.note = None;
        if self.help {
            match key {
                KeyCode::Char('?') | KeyCode::Esc => self.help = false,
                _ => {}
            }
            return;
        }
        if self.search_prompt_open() {
            self.handle_search_input(key);
            return;
        }
        if self.category_menu {
            self.handle_category_menu_key(key);
            return;
        }
        if self.options_modal.is_some() {
            self.handle_options_input(key);
            return;
        }
        match key {
            KeyCode::Tab => self.switch_pane(false),
            KeyCode::BackTab => self.switch_pane(true),
            KeyCode::Char('1') => self.set_focus(Focus::Tasks),
            KeyCode::Char('2') => self.set_focus(Focus::History),
            KeyCode::Char('3') => self.set_focus(Focus::Detail),
            KeyCode::Char('h') => self.switch_pane(true),
            KeyCode::Char('l') => self.switch_pane(false),
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('c') => self.open_category_menu(),
            KeyCode::Char('r') => self.begin_task_load(),
            KeyCode::Char('/') => {
                if self.focus != Focus::Detail {
                    self.open_search_prompt();
                }
            }
            _ => match self.focus {
                Focus::Tasks => self.handle_tasks_key(key),
                Focus::History => self.handle_history_key(key),
                Focus::Detail => self.handle_detail_key(key),
            },
        }
    }

    fn switch_pane(&mut self, back: bool) {
        let target = match (self.focus, back) {
            (Focus::Tasks, false) => Focus::History,
            (Focus::History, false) => Focus::Detail,
            (Focus::Detail, false) => Focus::Tasks,
            (Focus::Detail, true) => Focus::History,
            (Focus::History, true) => Focus::Tasks,
            (Focus::Tasks, true) => Focus::Detail,
        };
        self.set_focus(target);
    }

    pub(crate) fn layout_focus(&self) -> Focus {
        match self.focus {
            Focus::Detail => self.last_list,
            focus => focus,
        }
    }

    pub(crate) fn help_open(&self) -> bool {
        self.help
    }

    fn set_focus(&mut self, focus: Focus) {
        if self.focus == focus {
            return;
        }
        if matches!(
            (self.focus, focus),
            (Focus::Tasks, Focus::History) | (Focus::History, Focus::Tasks)
        ) {
            self.reset_output_view();
        }
        self.focus = focus;
        if focus != Focus::Detail {
            self.last_list = focus;
        }
    }

    pub fn handle_mouse(&mut self, kind: MouseEventKind, column: u16, row: u16, content: Rect) {
        match kind {
            MouseEventKind::Down(MouseButton::Left) => {
                // While a selection is up, the next click only dismisses it.
                let had_selection = self.selection.take().is_some();
                self.note = None;
                if !had_selection {
                    let point = Rect {
                        x: column,
                        y: row,
                        width: 1,
                        height: 1,
                    };
                    self.press = Some(Press {
                        start: (column, row),
                        dragging: false,
                        selectable: point.intersects(self.detail_inner),
                    });
                }
            }
            MouseEventKind::Drag(MouseButton::Left) => {
                if let Some(press) = self.press {
                    self.press = Some(Press {
                        dragging: true,
                        ..press
                    });
                    if press.selectable {
                        self.selection = Some(Selection::new(press.start, (column, row)));
                    }
                }
            }
            MouseEventKind::Up(MouseButton::Left) => {
                let Some(press) = self.press.take() else {
                    return;
                };
                if let Some(selection) = self.selection.filter(|s| s.is_active()) {
                    self.finish_selection(selection);
                } else if !press.dragging {
                    self.dispatch_click(press.start.0, press.start.1, content);
                }
            }
            MouseEventKind::ScrollUp => self.handle_wheel(true, column, row, content),
            MouseEventKind::ScrollDown => self.handle_wheel(false, column, row, content),
            _ => {}
        }
    }

    fn dispatch_click(&mut self, column: u16, row: u16, content: Rect) {
        let panes = crate::ui::pane_areas(content, self.focus, self.layout);
        let point = Rect {
            x: column,
            y: row,
            width: 1,
            height: 1,
        };

        if panes.tasks.intersects(point) {
            self.set_focus(Focus::Tasks);
            if self.select_task_at(row, panes.tasks) {
                self.run_if_double_click(row);
            } else {
                self.last_click = None; // a border click breaks the chain
            }
        } else if panes.history.intersects(point) {
            self.set_focus(Focus::History);
            self.select_run_at(row, panes.history);
        } else if panes.detail.intersects(point) {
            self.set_focus(Focus::Detail);
        }
    }

    fn handle_wheel(&mut self, up: bool, column: u16, row: u16, content: Rect) {
        let panes = crate::ui::pane_areas(content, self.focus, self.layout);
        let point = Rect {
            x: column,
            y: row,
            width: 1,
            height: 1,
        };

        if panes.tasks.intersects(point) {
            self.set_focus(Focus::Tasks);
            self.move_selection(if up { -1 } else { 1 });
        } else if panes.history.intersects(point) {
            self.set_focus(Focus::History);
            self.move_selection(if up { 1 } else { -1 });
        } else if panes.detail.intersects(point) && up {
            self.scroll_output(3);
        } else if panes.detail.intersects(point) {
            self.scroll_output(-3);
        }
    }

    fn finish_selection(&mut self, selection: Selection) {
        let text = self.screen.text(&selection, self.detail_inner);
        if text.trim().is_empty() {
            return;
        }
        let note = match select::copy_to_clipboard(&text) {
            Ok(()) => {
                let lines = text.lines().count();
                format!("copied {lines} line{}", if lines == 1 { "" } else { "s" })
            }
            Err(e) => format!("copy failed: {e}"),
        };
        self.note = Some(note);
    }

    pub(crate) fn selection(&self) -> Option<Selection> {
        self.selection
    }

    pub(crate) fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    fn select_task_at(&mut self, row: u16, area: Rect) -> bool {
        let visible = self.visible_tasks();
        let inner = pane_inner(area);
        let Some(first_row) = list_first_row(inner, row) else {
            return false;
        };
        if let Some(&task) = visible.get(self.tasks_offset + first_row) {
            self.selected_task = task;
            true
        } else {
            false
        }
    }

    fn run_if_double_click(&mut self, row: u16) {
        let now = Instant::now();
        let is_double = self.last_click.is_some_and(|(at, clicked_row)| {
            at.elapsed() <= DOUBLE_CLICK_WINDOW && clicked_row == row
        });
        self.last_click = Some((now, row));
        if is_double && let Err(e) = self.start_selected_task() {
            self.state = AppState::Error(e);
        }
    }

    fn select_run_at(&mut self, row: u16, area: Rect) {
        let visible = self.visible_runs();
        if visible.is_empty() {
            return; // nothing to select; only the focus changes
        }
        let inner = pane_inner(area);
        let Some(first_row) = list_first_row(inner, row) else {
            return;
        };
        let display_index = self.history_offset + first_row;
        if display_index < visible.len() {
            self.selected_run = visible[visible.len() - 1 - display_index];
            self.reset_output_view();
        }
    }

    fn reset_output_view(&mut self) {
        self.output_scroll = None;
        self.output_hscroll = 0;
    }

    fn delete_selected_run(&mut self) {
        if self.runs.is_empty() {
            return;
        }
        if self.live_run == Some(self.selected_run) {
            self.note = Some("cannot delete a running task".into());
            return;
        }
        let task = self.runs.remove(self.selected_run).task;
        if self.selected_run >= self.runs.len() {
            self.selected_run = self.runs.len().saturating_sub(1);
        }
        self.reset_output_view();
        self.save_cache();
        self.note = Some(format!("deleted {task}"));
    }

    fn clear_history(&mut self) {
        if self.live_run.is_some() {
            self.note = Some("cannot clear while a task runs".into());
            return;
        }
        if self.runs.is_empty() {
            return;
        }
        self.runs.clear();
        self.selected_run = 0;
        self.reset_output_view();
        self.save_cache();
        self.note = Some("history cleared".into());
    }

    fn scroll_output_to_top(&mut self) {
        if let Some(run) = self.runs.get(self.selected_run) {
            let max = run.output.len().saturating_sub(1);
            if max > 0 {
                self.output_scroll = Some(max);
            }
        }
    }

    fn scroll_output_horizontal(&mut self, step: i32) {
        if self.layout_focus() != Focus::History {
            return; // the pane shows the description, not output
        }
        let Some(run) = self.runs.get(self.selected_run) else {
            return;
        };
        let height = self.detail_height as usize;
        let start = crate::ui::output_top_line(run, self.output_scroll, height);
        let end = (start + height).min(run.output.len());
        let longest = run.output[start..end]
            .iter()
            .map(ratatui::text::Line::width)
            .max()
            .unwrap_or(0);
        let pane = self.detail_width.saturating_sub(2) as usize;
        let max = longest.saturating_sub(pane) as i64;
        let moved = i64::from(self.output_hscroll) + i64::from(step);
        self.output_hscroll = moved.clamp(0, max) as u16;
    }

    fn scroll_output(&mut self, step: i32) {
        let Some(run) = self.runs.get(self.selected_run) else {
            return;
        };
        let max = run.output.len().saturating_sub(1);
        if step > 0 {
            self.output_scroll = Some(match self.output_scroll {
                Some(scroll) => (scroll + step as usize).min(max),
                None => (step as usize).min(max),
            });
        } else if let Some(scroll) = self.output_scroll {
            let back = step.unsigned_abs() as usize;
            self.output_scroll = if scroll <= back {
                None
            } else {
                Some(scroll - back)
            };
        }
    }

    fn handle_tasks_key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Char('q') => {
                self.running = false;
            }
            KeyCode::Esc => {
                if self.task_filter().is_some() {
                    self.cancel_search();
                } else {
                    self.running = false;
                }
            }
            KeyCode::Up | KeyCode::Char('k') => self.move_selection(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_selection(1),
            KeyCode::Char('g') => self.jump_selection(true),
            KeyCode::Char('G') => self.jump_selection(false),
            KeyCode::Char('t') => {
                self.config.show_all_tasks = !self.config.show_all_tasks;
                match self.config.save() {
                    Ok(()) => self.begin_task_load(),
                    Err(e) => self.state = AppState::Error(format!("Failed to save config: {e}")),
                }
            }
            KeyCode::Char('b') => self.toggle_flavor(),
            KeyCode::Enter => {
                // A selection hidden by the filter must not run.
                if self.task_filter().is_some()
                    && !self.visible_tasks().contains(&self.selected_task)
                {
                    return;
                }
                if let Err(e) = self.start_selected_task() {
                    self.state = AppState::Error(e);
                }
            }
            _ => {}
        }
    }

    fn handle_history_key(&mut self, key: KeyCode) {
        match key {
            KeyCode::Esc => {
                if self.history_filter().is_some() {
                    self.cancel_search();
                } else {
                    self.focus = Focus::Tasks;
                }
            }
            // The history renders newest-first, so up the display is
            // the newer run: a larger index.
            KeyCode::Up | KeyCode::Char('k') => {
                self.move_selection(1);
                self.reset_output_view();
            }
            KeyCode::Down | KeyCode::Char('j') => {
                self.move_selection(-1);
                self.reset_output_view();
            }
            KeyCode::Char('g') => self.jump_selection(true),
            KeyCode::Char('G') => self.jump_selection(false),
            KeyCode::Char('d') => self.delete_selected_run(),
            KeyCode::Char('D') => self.clear_history(),
            KeyCode::Enter => {
                if self.history_filter().is_some()
                    && !self.visible_runs().contains(&self.selected_run)
                {
                    return;
                }
                if let Some(task) = self.runs.get(self.selected_run).map(|run| run.task.clone())
                    && let Err(e) = self.start_task(&task)
                {
                    self.state = AppState::Error(e);
                }
            }
            KeyCode::PageUp => self.scroll_output(10),
            KeyCode::PageDown => self.scroll_output(-10),
            KeyCode::Home => self.scroll_output_to_top(),
            KeyCode::End => {
                self.output_scroll = None;
            }
            KeyCode::Char('q') => {
                self.running = false;
            }
            KeyCode::Char('b') => self.toggle_flavor(),
            _ => {}
        }
    }

    fn handle_detail_key(&mut self, key: KeyCode) {
        let scrolls_output = self.last_list == Focus::History;
        match key {
            KeyCode::Esc => {
                if self
                    .search
                    .as_ref()
                    .is_some_and(|search| search.target == self.last_list)
                {
                    self.cancel_search();
                } else {
                    let back = self.last_list;
                    self.set_focus(back);
                }
            }
            KeyCode::Up | KeyCode::Char('k') if scrolls_output => self.scroll_output(1),
            KeyCode::Down | KeyCode::Char('j') if scrolls_output => self.scroll_output(-1),
            KeyCode::Char('g') if scrolls_output => self.scroll_output_to_top(),
            KeyCode::Char('d') if scrolls_output => self.delete_selected_run(),
            KeyCode::Char('D') if scrolls_output => self.clear_history(),
            KeyCode::Char('G') | KeyCode::End if scrolls_output => {
                self.output_scroll = None;
            }
            KeyCode::PageUp if scrolls_output => self.scroll_output(10),
            KeyCode::PageDown if scrolls_output => self.scroll_output(-10),
            KeyCode::Home if scrolls_output => self.scroll_output_to_top(),
            KeyCode::Char('q') => {
                self.running = false;
            }
            KeyCode::Char('b') => self.toggle_flavor(),
            _ => {}
        }
    }

    pub fn run<B: Backend<Error = io::Error>>(
        &mut self,
        terminal: &mut Terminal<B>,
    ) -> io::Result<()> {
        while self.running {
            self.tick = self.tick.wrapping_add(1);
            self.pump_run_events();
            self.pump_task_events();

            if self.tick.is_multiple_of(THEME_CHECK_FRAMES) && self.theme_file.is_some() {
                self.reload_theme_if_changed();
            }

            terminal.draw(|frame| {
                crate::ui::render(frame, self);
                crate::ui::highlight_selection(frame, self);
                self.screen = Screen::capture(frame.buffer_mut());
            })?;

            if crossterm::event::poll(POLL_INTERVAL)? {
                let content = match terminal.size() {
                    Ok(size) => {
                        let area = Rect::new(0, 0, size.width, size.height);
                        Rect {
                            height: area.height.saturating_sub(1),
                            ..area
                        }
                    }
                    Err(_) => Rect::default(),
                };
                loop {
                    let event = crossterm::event::read()?;
                    self.handle_event(event, content);
                    if !crossterm::event::poll(Duration::ZERO)? {
                        break;
                    }
                }
            }
        }
        Ok(())
    }

    fn handle_event(&mut self, event: Event, content: Rect) {
        match event {
            Event::Key(key) => {
                if key.kind == KeyEventKind::Press {
                    self.handle_key_event(key);
                }
            }
            Event::Mouse(mouse) => {
                self.handle_mouse(mouse.kind, mouse.column, mouse.row, content);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
// The environment is process-global, so tests that read or mutate HOME
// take this lock to stay deterministic under the parallel test runner.
pub(crate) mod test_env {
    pub(crate) static HOME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    // Cache tests share the /tmp/gradleproj cache file; without the
    // lock one test's cleanup deletes the file another test just wrote.
    pub(crate) static CACHE: std::sync::Mutex<()> = std::sync::Mutex::new(());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gradle::GradleTask;
    use ratatui::style::Color;
    use ratatui::text::Line;

    fn lines(items: &[&str]) -> Vec<Line<'static>> {
        items
            .iter()
            .map(|item| Line::from((*item).to_string()))
            .collect()
    }
    use std::fs;
    use std::thread;

    pub(super) fn test_check() -> GradleCheck {
        let _ = fs::create_dir_all("/tmp/gradleproj");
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
                category: "Build".into(),
                name: "hello".into(),
                description: None,
                deprecated: false,
            },
            GradleTask {
                category: "Test".into(),
                name: "world".into(),
                description: None,
                deprecated: false,
            },
        ]
    }

    pub(super) fn test_app() -> App {
        App::new(
            test_check(),
            Config::test(),
            "/tmp/gradleproj".into(),
            Some(test_tasks()),
        )
    }

    pub(super) fn app_with_tasks(names: &[&str]) -> App {
        let tasks = names
            .iter()
            .map(|name| GradleTask {
                category: "Test".into(),
                name: (*name).into(),
                description: None,
                deprecated: false,
            })
            .collect();
        App::new(
            test_check(),
            Config::test(),
            "/tmp/gradleproj".into(),
            Some(tasks),
        )
    }

    pub(super) fn settle(app: &mut App) {
        for _ in 0..200 {
            app.pump_task_events();
            if !app.is_loading() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.is_loading(), "background loader did not finish");
    }

    #[test]
    fn navigation_moves_selection() {
        let mut app = test_app();
        assert_eq!(app.selected_task, 0);
        app.handle_key(KeyCode::Down);
        assert_eq!(app.selected_task, 1);
        app.handle_key(KeyCode::Down);
        assert_eq!(app.selected_task, 1, "selection clamps at last task");
        app.handle_key(KeyCode::Up);
        assert_eq!(app.selected_task, 0);
        app.handle_key(KeyCode::Up);
        assert_eq!(app.selected_task, 0, "selection clamps at first task");
    }

    #[test]
    fn hjkl_navigates_like_arrow_keys() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('j'));
        assert_eq!(app.selected_task, 1, "j moves down");
        app.handle_key(KeyCode::Char('k'));
        assert_eq!(app.selected_task, 0, "k moves up");

        app.runs.push(TaskRun {
            task: "hello".into(),
            output: vec![],
            started_at: Instant::now(),
            duration: Some(Duration::from_secs(1)),
            status: RunStatus::Finished(0),
        });
        app.runs.push(TaskRun {
            task: "world".into(),
            output: vec![],
            started_at: Instant::now(),
            duration: Some(Duration::from_secs(1)),
            status: RunStatus::Finished(1),
        });
        app.focus = Focus::History;
        app.selected_run = 1;
        app.handle_key(KeyCode::Char('j'));
        assert_eq!(app.selected_run, 0, "j moves down the history display");
        app.handle_key(KeyCode::Char('k'));
        assert_eq!(app.selected_run, 1, "k moves up the history display");
    }

    #[test]
    fn keys_and_wheel_walk_the_whole_history() {
        let mut app = test_app();
        for run in 0..5 {
            app.runs.push(TaskRun {
                task: format!("task{run}"),
                output: vec![],
                started_at: Instant::now(),
                duration: Some(Duration::from_secs(1)),
                status: RunStatus::Finished(0),
            });
        }
        app.focus = Focus::History;
        app.selected_run = 4;

        let content = Rect::new(0, 0, 80, 23);
        let panes = crate::ui::pane_areas(content, app.focus, app.layout);
        let inner = pane_inner(panes.history);

        for expected in [3, 2, 1, 0, 1, 2, 3, 4] {
            let kind = if expected < app.selected_run {
                MouseEventKind::ScrollDown
            } else {
                MouseEventKind::ScrollUp
            };
            app.handle_mouse(kind, inner.x, inner.y, content);
            assert_eq!(
                app.selected_run,
                expected,
                "wheel {} must select the neighbor display row",
                if matches!(kind, MouseEventKind::ScrollUp) {
                    "up"
                } else {
                    "down"
                }
            );
        }

        app.selected_run = 4;
        for expected in [3, 2, 1, 0, 1, 2, 3, 4] {
            app.handle_key(if expected < app.selected_run {
                KeyCode::Char('j')
            } else {
                KeyCode::Char('k')
            });
            assert_eq!(app.selected_run, expected);
        }

        app.handle_key(KeyCode::Char('G'));
        assert_eq!(app.selected_run, 0, "G jumps to the oldest run");
        app.handle_key(KeyCode::Char('g'));
        assert_eq!(app.selected_run, 4, "g jumps to the newest run");
    }

    fn pushed_run(task: &str) -> TaskRun {
        TaskRun {
            task: task.into(),
            output: vec![],
            started_at: Instant::now(),
            duration: Some(Duration::from_secs(1)),
            status: RunStatus::Finished(0),
        }
    }

    #[test]
    fn d_deletes_the_selected_history_entry() {
        let _cache = crate::app::test_env::CACHE.lock().unwrap();
        let mut app = test_app();
        for task in ["build", "test", "lint"] {
            app.runs.push(pushed_run(task));
        }
        app.focus = Focus::History;
        app.config.cache = true;
        app.selected_run = 1;

        app.handle_key(KeyCode::Char('d'));
        assert_eq!(app.runs.len(), 2, "the selected run is gone");
        assert!(app.runs.iter().all(|run| run.task != "test"));
        assert_eq!(app.note.as_deref(), Some("deleted test"));

        let path = crate::cache::cache_path(&app.working_dir);
        assert!(path.exists(), "the deletion is persisted to the cache");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn d_refuses_to_delete_a_running_task() {
        let mut app = test_app();
        app.runs.push(TaskRun {
            duration: None,
            status: RunStatus::Running,
            ..pushed_run("build")
        });
        app.runs.push(pushed_run("test"));
        app.focus = Focus::History;
        app.live_run = Some(0);

        app.handle_key(KeyCode::Char('d'));
        assert_eq!(app.runs.len(), 2, "the running entry survives");
        assert_eq!(app.note.as_deref(), Some("cannot delete a running task"));
    }

    #[test]
    fn shift_d_clears_the_whole_history() {
        let _cache = crate::app::test_env::CACHE.lock().unwrap();
        let mut app = test_app();
        app.runs.push(pushed_run("build"));
        app.runs.push(pushed_run("test"));
        app.focus = Focus::History;
        app.config.cache = true;

        app.handle_key(KeyCode::Char('D'));
        assert!(app.runs.is_empty(), "every entry is gone");
        assert_eq!(app.note.as_deref(), Some("history cleared"));

        let path = crate::cache::cache_path(&app.working_dir);
        assert!(path.exists(), "the cleared history is persisted");
        let data = crate::cache::load(&app.working_dir, app.config.show_all_tasks, 24).unwrap();
        assert!(data.runs.is_empty(), "the cache holds no runs anymore");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn shift_d_refuses_to_clear_while_a_task_runs() {
        let mut app = test_app();
        app.runs.push(TaskRun {
            duration: None,
            status: RunStatus::Running,
            ..pushed_run("build")
        });
        app.focus = Focus::History;
        app.live_run = Some(0);

        app.handle_key(KeyCode::Char('D'));
        assert_eq!(app.runs.len(), 1, "the history survives");
        assert_eq!(app.note.as_deref(), Some("cannot clear while a task runs"));
    }

    #[test]
    fn delete_keys_work_in_the_detail_pane() {
        let _cache = crate::app::test_env::CACHE.lock().unwrap();
        let mut app = test_app();
        app.runs.push(pushed_run("build"));
        app.runs.push(pushed_run("test"));
        app.handle_key(KeyCode::Char('2'));
        app.handle_key(KeyCode::Char('3'));

        app.handle_key(KeyCode::Char('d'));
        assert_eq!(app.runs.len(), 1, "the viewed run is deleted");
        app.handle_key(KeyCode::Char('D'));
        assert!(app.runs.is_empty());

        let _ = std::fs::remove_file(crate::cache::cache_path(&app.working_dir));
    }

    fn ctrl_c() -> crossterm::event::KeyEvent {
        crossterm::event::KeyEvent {
            code: KeyCode::Char('c'),
            modifiers: crossterm::event::KeyModifiers::CONTROL,
            kind: crossterm::event::KeyEventKind::Press,
            state: crossterm::event::KeyEventState::NONE,
        }
    }

    #[test]
    fn ctrl_c_interrupts_the_live_run() {
        let mut app = test_app();
        // i32::MAX matches no real process; kill() just returns ESRCH.
        app.run_handle = Some(crate::runner::Interrupt { pid: i32::MAX });

        app.handle_key_event(ctrl_c());
        assert!(app.interrupted, "the run is marked interrupted");
        assert_eq!(app.note.as_deref(), Some("interrupting"));

        app.run_handle = None;
        app.interrupted = false;
        app.note = None;
        app.handle_key_event(ctrl_c());
        assert!(!app.interrupted, "without a live run Ctrl-C does nothing");
        assert!(app.note.is_none());
    }

    #[test]
    fn interrupted_runs_finish_with_the_interrupted_status() {
        let mut app = test_app();
        app.runs.push(TaskRun {
            duration: None,
            status: RunStatus::Running,
            ..pushed_run("build")
        });
        app.live_run = Some(0);
        let (tx, rx) = mpsc::channel();
        app.receiver = Some(rx);
        app.interrupted = true;

        tx.send(RunEvent::Done(Some(130))).unwrap();
        app.pump_run_events();
        assert_eq!(app.runs[0].status.label(), "INTERRUPT");
        assert_eq!(app.note.as_deref(), Some("run interrupted"));
        assert!(!app.interrupted, "the flag resets with the run");
    }

    #[test]
    fn done_without_interrupt_stays_a_normal_finish() {
        let mut app = test_app();
        app.runs.push(pushed_run("build"));
        app.live_run = Some(0);
        let (tx, rx) = mpsc::channel();
        app.receiver = Some(rx);

        tx.send(RunEvent::Done(Some(1))).unwrap();
        app.pump_run_events();
        assert_eq!(app.runs[0].status.label(), "FAIL");
    }

    #[test]
    fn interrupted_runs_survive_the_cache_round_trip() {
        let _cache = crate::app::test_env::CACHE.lock().unwrap();
        let mut app = test_app();
        app.config.cache = true;
        app.runs.push(TaskRun {
            status: RunStatus::Interrupted,
            ..pushed_run("build")
        });
        app.save_cache();

        let data = crate::cache::load(&app.working_dir, app.config.show_all_tasks, 24).unwrap();
        assert_eq!(data.runs[0].status, "interrupted");
        let restored = App::status_from_cache(&data.runs[0].status, data.runs[0].exit_code);
        assert_eq!(restored.label(), "INTERRUPT");

        let _ = std::fs::remove_file(crate::cache::cache_path(&app.working_dir));
    }

    #[test]
    fn initial_task_load_is_async() {
        let mut app = App::new(test_check(), Config::test(), "/tmp/gradleproj".into(), None);
        assert!(
            matches!(app.state, AppState::Loading),
            "state must be Loading without blocking"
        );
        assert!(app.is_loading());

        settle(&mut app);
        assert!(matches!(&app.state, AppState::TasksLoaded(tasks) if tasks.is_empty()));
    }

    #[test]
    fn cache_restores_the_previous_session_immediately() {
        let dir = std::env::temp_dir().join(format!("gratui-cache-app-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let check = GradleCheck {
            is_gradle_project: true,
            has_gradlew: false,
            has_gradle: true,
            gradlew_path: None,
            gradle_path: Some("/bin/echo".to_string()),
            directory: dir.display().to_string(),
        };

        let mut first = App::new(
            check.clone(),
            Config::default(),
            dir.clone(),
            Some(test_tasks()),
        );
        first.runs.push(TaskRun {
            task: "hello".into(),
            output: lines(&["hello"]),
            started_at: Instant::now(),
            duration: Some(Duration::from_secs(2)),
            status: RunStatus::Finished(0),
        });
        first.focus = Focus::History;
        first.selected_task = 1;
        first.save_cache();

        let second = App::new(check, Config::default(), dir.clone(), None);
        assert!(!second.is_loading());
        assert!(
            matches!(&second.state, AppState::TasksLoaded(tasks) if tasks.len() == 2),
            "the cached task list must be in place"
        );
        assert_eq!(second.runs.len(), 1);
        assert_eq!(second.runs[0].task, "hello");
        assert_eq!(second.runs[0].output, lines(&["hello"]));
        assert_eq!(second.runs[0].status.label(), "OK");
        assert_eq!(second.runs[0].elapsed_str(), "2s");
        assert_eq!(second.focus, Focus::History);
        assert_eq!(second.selected_task, 1);
        assert_eq!(second.selected_run, 0);

        let _ = std::fs::remove_file(crate::cache::cache_path(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cache_disabled_starts_the_background_load() {
        let dir = std::env::temp_dir().join(format!("gratui-cache-off-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let check = GradleCheck {
            is_gradle_project: true,
            has_gradlew: false,
            has_gradle: true,
            gradlew_path: None,
            gradle_path: Some("/bin/echo".to_string()),
            directory: dir.display().to_string(),
        };

        let first = App::new(
            check.clone(),
            Config::test(),
            dir.clone(),
            Some(test_tasks()),
        );
        first.save_cache();
        assert!(
            !crate::cache::cache_path(&dir).exists(),
            "with cache = false nothing is written"
        );

        let mut second = App::new(check, Config::test(), dir.clone(), None);
        assert!(second.is_loading(), "the load must start as before");
        settle(&mut second);

        let _ = std::fs::remove_file(crate::cache::cache_path(&dir));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn refresh_reloads_tasks_in_background() {
        let mut app = test_app();
        assert!(matches!(app.state, AppState::TasksLoaded(ref t) if t.len() == 2));

        app.handle_key(KeyCode::Char('r'));
        assert!(app.is_loading(), "refresh must not block");
        assert!(
            matches!(app.state, AppState::TasksLoaded(_)),
            "existing tasks stay visible during refresh"
        );

        settle(&mut app);
        assert!(matches!(&app.state, AppState::TasksLoaded(tasks) if tasks.is_empty()));
    }

    fn failing_check() -> GradleCheck {
        GradleCheck {
            is_gradle_project: true,
            has_gradlew: false,
            has_gradle: true,
            gradlew_path: None,
            gradle_path: Some("/bin/false".to_string()),
            directory: "/tmp/gradleproj".to_string(),
        }
    }

    #[test]
    fn refresh_failure_keeps_loaded_tasks() {
        let mut app = App::new(
            failing_check(),
            Config::test(),
            "/tmp/gradleproj".into(),
            Some(test_tasks()),
        );
        app.handle_key(KeyCode::Char('r'));
        settle(&mut app);
        assert!(
            matches!(&app.state, AppState::TasksLoaded(tasks) if tasks.len() == 2),
            "a failed refresh must keep the loaded tasks on screen"
        );
        assert!(app.load_error().is_some(), "the failure must be surfaced");

        app.handle_key(KeyCode::Char('r'));
        assert!(app.is_loading());
        assert!(app.load_error().is_none());
    }

    #[test]
    fn initial_load_failure_keeps_the_ui_and_retry_works() {
        let mut app = App::new(
            failing_check(),
            Config::test(),
            "/tmp/gradleproj".into(),
            None,
        );
        settle(&mut app);
        assert!(
            matches!(&app.state, AppState::TasksLoaded(tasks) if tasks.is_empty()),
            "a failed first load must keep the layout with an empty list"
        );
        assert!(
            app.load_error().is_some(),
            "the failure must be surfaced in the description pane"
        );

        app.handle_key(KeyCode::Char('r'));
        assert!(app.is_loading());
    }

    #[test]
    fn r_refreshes_from_any_pane() {
        let mut app = test_app();
        app.handle_key(KeyCode::Tab);
        assert_eq!(app.focus, Focus::History);
        app.handle_key(KeyCode::Char('r'));
        assert!(app.is_loading(), "r must refresh from the history pane");
        settle(&mut app);

        app.focus = Focus::Detail;
        app.handle_key(KeyCode::Char('r'));
        assert!(app.is_loading(), "r must refresh from the detail pane");
        settle(&mut app);
    }

    fn shift_enter() -> crossterm::event::KeyEvent {
        crossterm::event::KeyEvent {
            code: KeyCode::Enter,
            modifiers: crossterm::event::KeyModifiers::SHIFT,
            kind: crossterm::event::KeyEventKind::Press,
            state: crossterm::event::KeyEventState::NONE,
        }
    }

    fn ctrl_j() -> crossterm::event::KeyEvent {
        crossterm::event::KeyEvent {
            code: KeyCode::Char('j'),
            modifiers: crossterm::event::KeyModifiers::CONTROL,
            kind: crossterm::event::KeyEventKind::Press,
            state: crossterm::event::KeyEventState::NONE,
        }
    }

    fn wait_until_settled(app: &mut App) {
        for _ in 0..200 {
            app.pump_run_events();
            if !app.is_task_running() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.is_task_running(), "child did not finish");
    }

    #[test]
    fn shift_enter_opens_the_options_modal() {
        let mut app = test_app();
        app.handle_key_event(shift_enter());
        assert!(app.options_modal_open(), "Shift-Enter opens the modal");
        assert_eq!(app.options_task(), "hello");
        assert!(
            !app.options_presets().iter().any(|(_, checked)| *checked),
            "presets start unchecked"
        );
        assert_eq!(app.options_selection(), 0);
        assert!(!app.options_input_focused(), "the list starts focused");
    }

    #[test]
    fn ctrl_j_opens_the_options_modal() {
        let mut app = test_app();
        app.handle_key_event(ctrl_j());
        assert!(
            app.options_modal_open(),
            "Ctrl+J opens the modal for terminals that send Shift-Enter as a newline"
        );
    }

    #[test]
    fn options_modal_runs_with_toggled_presets() {
        let mut app = test_app();
        app.config.preset_flags = vec!["--offline".into(), "--parallel".into()];

        app.handle_key_event(shift_enter());
        app.handle_key(KeyCode::Char(' '));
        app.handle_key(KeyCode::Char('j'));
        app.handle_key(KeyCode::Char(' '));
        app.handle_key(KeyCode::Enter);
        wait_until_settled(&mut app);
        assert!(!app.options_modal_open(), "Enter closes the modal");
        assert_eq!(
            app.runs[0].output,
            lines(&["hello --offline --parallel"]),
            "both toggled presets reach the command line"
        );
    }

    #[test]
    fn options_modal_custom_input_runs_with_typed_flags() {
        let mut app = test_app();
        app.handle_key_event(shift_enter());

        app.handle_key(KeyCode::Tab);
        assert!(app.options_input_focused(), "Tab focuses the input");
        app.handle_key(KeyCode::Char('-'));
        app.handle_key(KeyCode::Char('-'));
        app.handle_key(KeyCode::Char('i'));
        app.handle_key(KeyCode::Char('n'));
        app.handle_key(KeyCode::Char('f'));
        app.handle_key(KeyCode::Char('o'));
        app.handle_key(KeyCode::Backspace);
        app.handle_key(KeyCode::Char('o'));
        app.handle_key(KeyCode::Char(' '));
        app.handle_key(KeyCode::Char('-'));
        app.handle_key(KeyCode::Char('P'));
        app.handle_key(KeyCode::Char('a'));
        app.handle_key(KeyCode::Char('='));
        app.handle_key(KeyCode::Char('1'));
        app.handle_key(KeyCode::Enter);
        wait_until_settled(&mut app);
        assert_eq!(
            app.runs[0].output,
            lines(&["hello --info -Pa=1"]),
            "the typed custom flags run with the task"
        );
    }

    #[test]
    fn options_modal_esc_cancels_without_running() {
        let mut app = test_app();
        app.handle_key_event(shift_enter());
        app.handle_key(KeyCode::Char(' '));
        app.handle_key(KeyCode::Esc);
        assert!(!app.options_modal_open(), "Esc closes the modal");
        assert!(app.runs.is_empty(), "no task may start");
    }

    #[test]
    fn options_modal_targets_the_selected_history_run() {
        let mut app = test_app();
        app.runs.push(pushed_run("build"));
        app.handle_key(KeyCode::Char('2'));
        app.handle_key_event(shift_enter());
        assert_eq!(
            app.options_task(),
            "build",
            "the modal targets the selected history entry"
        );
    }

    #[test]
    fn plain_enter_stays_free_of_preset_flags() {
        let mut app = test_app();
        app.config.preset_flags = vec!["--refresh-dependencies".into()];

        app.handle_key(KeyCode::Enter);
        wait_until_settled(&mut app);
        assert_eq!(
            app.runs[0].output,
            lines(&["hello"]),
            "Enter runs without any preset flags"
        );
    }

    #[test]
    fn enter_starts_task_and_focuses_history() {
        let mut app = test_app();
        app.handle_key(KeyCode::Enter);
        assert_eq!(app.focus, Focus::History);
        assert!(app.is_task_running());
        assert_eq!(app.runs.len(), 1);
        assert_eq!(app.runs[0].task, "hello");
        assert_eq!(app.runs[0].status.label(), "RUNNING");

        for _ in 0..200 {
            app.pump_run_events();
            if !app.is_task_running() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.is_task_running(), "child did not finish");
        assert_eq!(app.runs[0].output, lines(&["hello"]));
        assert_eq!(app.runs[0].status.label(), "OK");
        assert!(app.runs[0].duration.is_some());

        app.handle_key(KeyCode::Esc);
        assert_eq!(app.focus, Focus::Tasks);
        assert_eq!(app.runs.len(), 1);
    }

    #[test]
    fn progress_events_update_the_live_run_and_clear_on_done() {
        let mut app = test_app();
        let (tx, rx) = mpsc::channel();
        app.runs.push(TaskRun {
            task: "hello".into(),
            output: Vec::new(),
            started_at: Instant::now(),
            duration: None,
            status: RunStatus::Running,
        });
        app.live_run = Some(0);
        app.receiver = Some(rx);

        tx.send(RunEvent::Progress(Progress {
            percent: 75,
            phase: "EXECUTING".into(),
        }))
        .unwrap();
        tx.send(RunEvent::Progress(Progress {
            percent: 80,
            phase: "EXECUTING".into(),
        }))
        .unwrap();
        app.pump_run_events();
        assert_eq!(
            app.live_progress(),
            Some(&Progress {
                percent: 80,
                phase: "EXECUTING".into()
            }),
            "the newest frame wins"
        );

        tx.send(RunEvent::Done(Some(0))).unwrap();
        app.pump_run_events();
        assert!(app.live_progress().is_none(), "done clears the progress");
        assert_eq!(app.runs[0].status.label(), "OK");
    }

    #[test]
    fn second_run_is_added_to_history() {
        let mut app = test_app();
        app.handle_key(KeyCode::Enter);
        for _ in 0..200 {
            app.pump_run_events();
            if !app.is_task_running() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.is_task_running(), "first child did not finish");

        app.handle_key(KeyCode::Esc);
        app.handle_key(KeyCode::Down);
        app.handle_key(KeyCode::Enter);
        assert_eq!(app.runs.len(), 2);
        assert_eq!(app.selected_run, 1);
        for _ in 0..200 {
            app.pump_run_events();
            if !app.is_task_running() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.is_task_running(), "second child did not finish");
        assert_eq!(app.runs[1].task, "world");
        assert_eq!(app.runs[1].output, lines(&["world"]));
    }

    #[test]
    fn tab_switches_pane_focus() {
        let mut app = test_app();

        app.handle_key(KeyCode::Tab);
        assert_eq!(
            app.focus,
            Focus::History,
            "Tab moves the cursor to the history pane"
        );
        app.handle_key(KeyCode::BackTab);
        assert_eq!(app.focus, Focus::Tasks, "BackTab moves it back");

        app.handle_key(KeyCode::Tab);
        assert_eq!(app.focus, Focus::History);
        app.handle_key(KeyCode::Esc);
        assert_eq!(app.focus, Focus::Tasks, "Esc returns to the task list");
    }

    #[test]
    fn b_toggles_color_flavor() {
        let mut app = test_app();
        assert_eq!(app.flavor, Flavor::Dark, "default flavor is dark");
        assert_eq!(app.theme.text, Color::Reset);
        app.handle_key(KeyCode::Char('b'));
        assert_eq!(app.flavor, Flavor::Light);
        assert_eq!(
            app.theme.background,
            Color::Rgb(250, 250, 251),
            "the light built-in palette must be visible"
        );
        app.handle_key(KeyCode::Char('b'));
        assert_eq!(app.flavor, Flavor::Dark);
        assert_eq!(app.theme.text, Color::Reset, "back to terminal colors");
        app.runs.push(TaskRun {
            task: "hello".into(),
            output: vec![],
            started_at: Instant::now(),
            duration: Some(Duration::from_secs(1)),
            status: RunStatus::Finished(0),
        });
        app.focus = Focus::History;
        app.handle_key(KeyCode::Char('b'));
        assert_eq!(app.flavor, Flavor::Light);
        assert_eq!(
            app.theme.background,
            Color::Rgb(250, 250, 251),
            "b must toggle from the history pane too"
        );
    }

    #[test]
    fn b_swaps_a_theme_file_for_the_other_built_in_palette() {
        let path =
            std::env::temp_dir().join(format!("gratui-theme-toggle-{}.toml", std::process::id()));
        std::fs::write(&path, "[app]\noverall = { bg = \"#111111\" }\n").unwrap();

        let mut app = test_app();
        app.set_theme_file(Some(path.clone()));
        assert_eq!(app.theme.background, Color::Rgb(17, 17, 17), "file palette");
        assert_eq!(app.flavor, Flavor::Dark, "flavor follows the file");

        app.handle_key(KeyCode::Char('b'));
        assert_eq!(app.flavor, Flavor::Light);
        assert_eq!(app.theme.background, Color::Rgb(250, 250, 251));
        assert_eq!(app.theme.text, Color::Rgb(76, 79, 105), "latte palette");

        app.handle_key(KeyCode::Char('b'));
        assert_eq!(app.flavor, Flavor::Dark);
        assert_eq!(app.theme.background, Color::Rgb(17, 17, 17));

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn theme_file_change_reloads_palette() {
        let path = std::env::temp_dir().join(format!("gratui-theme-{}.toml", std::process::id()));
        std::fs::write(&path, "[app]\noverall = { bg = \"#111111\" }\n").unwrap();

        let mut app = test_app();
        app.set_theme_file(Some(path.clone()));
        assert_eq!(app.theme.background, ratatui::style::Color::Rgb(17, 17, 17));

        let before = app.theme.selected;
        app.reload_theme_if_changed();
        assert_eq!(app.theme.selected, before);

        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(
            &path,
            "[app]\noverall = { bg = \"#fafafb\" }\n\n[mgr]\ncwd = { fg = \"#209fb5\" }\n",
        )
        .unwrap();
        app.reload_theme_if_changed();
        assert_eq!(
            app.theme.background,
            ratatui::style::Color::Rgb(250, 250, 251)
        );
        assert_eq!(
            app.theme.secondary,
            ratatui::style::Color::Rgb(32, 159, 181)
        );

        app.handle_key(KeyCode::Char('b'));
        assert_eq!(app.flavor, Flavor::Dark);
        assert_eq!(
            app.theme.background,
            ratatui::style::Color::Rgb(17, 17, 17),
            "the toggle leaves the file for the dark built-in palette"
        );

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn handle_event_dispatches_presses_only() {
        use crossterm::event::{
            KeyEvent, KeyEventState, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
        };

        let mut app = test_app();
        app.handle_event(
            Event::Key(KeyEvent {
                code: KeyCode::Down,
                modifiers: KeyModifiers::NONE,
                kind: KeyEventKind::Press,
                state: KeyEventState::NONE,
            }),
            Rect::default(),
        );
        assert_eq!(app.selected_task, 1, "key presses dispatch");

        app.handle_event(
            Event::Key(KeyEvent {
                code: KeyCode::Down,
                modifiers: KeyModifiers::NONE,
                kind: KeyEventKind::Release,
                state: KeyEventState::NONE,
            }),
            Rect::default(),
        );
        assert_eq!(app.selected_task, 1, "key releases are ignored");

        let content = Rect::new(0, 0, 80, 23);
        let panes = crate::ui::pane_areas(content, app.focus, app.layout);
        let inner = pane_inner(panes.tasks);
        app.handle_event(
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Down(MouseButton::Left),
                column: inner.x,
                row: inner.y,
                modifiers: KeyModifiers::NONE,
            }),
            content,
        );
        app.handle_event(
            Event::Mouse(MouseEvent {
                kind: MouseEventKind::Up(MouseButton::Left),
                column: inner.x,
                row: inner.y,
                modifiers: KeyModifiers::NONE,
            }),
            content,
        );
        assert_eq!(app.selected_task, 0, "mouse events dispatch");
    }

    #[test]
    fn pane_hotkeys_and_hl_move_the_cursor() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('2'));
        assert_eq!(app.focus, Focus::History);
        app.handle_key(KeyCode::Char('3'));
        assert_eq!(app.focus, Focus::Detail);
        assert_eq!(
            app.last_list,
            Focus::History,
            "the detail pane follows the last list"
        );
        app.handle_key(KeyCode::Char('1'));
        assert_eq!(app.focus, Focus::Tasks);

        app.handle_key(KeyCode::Char('l'));
        assert_eq!(app.focus, Focus::History);
        app.handle_key(KeyCode::Char('l'));
        assert_eq!(app.focus, Focus::Detail);
        app.handle_key(KeyCode::Char('h'));
        assert_eq!(app.focus, Focus::History);
        app.handle_key(KeyCode::Char('h'));
        assert_eq!(app.focus, Focus::Tasks);
    }

    #[test]
    fn esc_ladder_climbs_back_the_panes() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('3'));
        app.handle_key(KeyCode::Esc);
        assert_eq!(
            app.focus,
            Focus::Tasks,
            "the detail pane returns to the last list"
        );
        app.handle_key(KeyCode::Char('2'));
        app.handle_key(KeyCode::Esc);
        assert_eq!(app.focus, Focus::Tasks);
        app.handle_key(KeyCode::Esc);
        assert!(!app.running, "Esc on Tasks quits");
    }

    #[test]
    fn enter_in_history_reruns_the_task() {
        let mut app = test_app();
        app.handle_key(KeyCode::Enter);
        for _ in 0..200 {
            app.pump_run_events();
            if !app.is_task_running() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(!app.is_task_running(), "first child did not finish");

        app.handle_key(KeyCode::Char('2'));
        app.selected_run = 0;
        app.handle_key(KeyCode::Enter);
        assert_eq!(app.runs.len(), 2, "Enter re-runs the selected entry");
        assert_eq!(app.runs[1].task, "hello");
        assert_eq!(
            app.focus,
            Focus::History,
            "the new run takes the detail pane"
        );
    }

    #[test]
    fn g_and_g_jump_the_selection() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('G'));
        assert_eq!(app.selected_task, 1, "G jumps to the last task");
        app.handle_key(KeyCode::Char('g'));
        assert_eq!(app.selected_task, 0, "g jumps back to the first");
    }

    #[test]
    fn ctrl_d_and_u_jump_half_a_pane() {
        let mut app = test_app();
        let tasks: Vec<GradleTask> = (0..20)
            .map(|i| GradleTask {
                category: "Build".into(),
                name: format!("t{i:02}"),
                description: None,
                deprecated: false,
            })
            .collect();
        app.state = AppState::TasksLoaded(tasks);
        app.tasks_height = 10;

        app.handle_key_event(crossterm::event::KeyEvent {
            code: KeyCode::Char('d'),
            modifiers: crossterm::event::KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            state: crossterm::event::KeyEventState::NONE,
        });
        assert_eq!(app.selected_task, 5, "Ctrl-d jumps half a pane down");
        app.handle_key_event(crossterm::event::KeyEvent {
            code: KeyCode::Char('u'),
            modifiers: crossterm::event::KeyModifiers::CONTROL,
            kind: KeyEventKind::Press,
            state: crossterm::event::KeyEventState::NONE,
        });
        assert_eq!(app.selected_task, 0, "Ctrl-u jumps back up");
    }

    #[test]
    fn detail_keys_scroll_the_output() {
        let mut app = test_app();
        let output: Vec<_> = (0..100)
            .map(|i| ratatui::text::Line::from(format!("line {i}")))
            .collect();
        app.runs.push(TaskRun {
            task: "build".into(),
            output,
            started_at: Instant::now(),
            duration: Some(Duration::from_secs(1)),
            status: RunStatus::Finished(0),
        });
        app.handle_key(KeyCode::Char('2'));
        app.handle_key(KeyCode::Char('3'));
        assert_eq!(app.focus, Focus::Detail);

        app.handle_key(KeyCode::Up);
        assert_eq!(app.output_scroll, Some(1), "k scrolls up");
        app.handle_key(KeyCode::Down);
        assert_eq!(app.output_scroll, None, "j scrolls back to the tail");
    }

    #[test]
    fn help_overlay_is_modal() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('?'));
        assert!(app.help_open(), "? opens the overlay");

        app.handle_key(KeyCode::Char('q'));
        assert!(app.running, "q is swallowed behind the overlay");
        assert!(app.help_open(), "the overlay stays until ? or Esc");

        app.handle_key(KeyCode::Esc);
        assert!(!app.help_open(), "Esc closes the overlay");
        app.handle_key(KeyCode::Char('q'));
        assert!(!app.running, "q works again afterwards");
    }

    #[test]
    fn category_subregister_selects_categories() {
        let mut app = test_app();
        assert_eq!(
            app.categories(),
            vec!["Build".to_string(), "Test".to_string()]
        );
        assert_eq!(
            app.visible_tasks(),
            vec![0, 1],
            "everything shows by default"
        );

        app.handle_key(KeyCode::Char('c'));
        assert!(app.category_menu_open(), "c opens the subregister");
        app.handle_key(KeyCode::Char(' '));
        assert!(app.category_menu_open());
        assert!(!app.category_active("Build"), "the first entry toggles off");
        assert_eq!(app.visible_tasks(), vec![1], "only the Test task shows");
        assert_eq!(app.selected_task, 1, "the selection snapped to visible");

        app.handle_key(KeyCode::Char('j'));
        assert_eq!(app.selected_task, 1, "j is swallowed by the menu");
        assert_eq!(app.category_menu_selection, 1, "j moves the menu cursor");

        app.handle_key(KeyCode::Enter);
        assert!(!app.category_menu_open(), "Enter closes the menu");
        assert_eq!(app.visible_tasks(), vec![1]);

        app.handle_key(KeyCode::Char('c'));
        app.handle_key(KeyCode::Char('j'));
        app.handle_key(KeyCode::Char(' '));
        assert_eq!(app.visible_tasks(), Vec::<usize>::new());
        app.handle_key(KeyCode::Esc);
        assert!(!app.category_menu_open());
    }

    #[test]
    fn shift_arrows_scroll_the_output_sideways() {
        use crossterm::event::{KeyEvent, KeyEventState, KeyModifiers};

        let mut app = test_app();
        let output: Vec<_> = std::iter::once(ratatui::text::Line::from("x".repeat(100)))
            .chain((0..9).map(|i| ratatui::text::Line::from(format!("short {i}"))))
            .collect();
        app.runs.push(TaskRun {
            task: "build".into(),
            output,
            started_at: Instant::now(),
            duration: Some(Duration::from_secs(1)),
            status: RunStatus::Finished(0),
        });
        app.focus = Focus::History;
        app.last_list = Focus::History;
        app.detail_width = 40;
        app.detail_height = 10;

        let shift = |code: KeyCode| KeyEvent {
            code,
            modifiers: KeyModifiers::SHIFT,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        };

        app.handle_key_event(shift(KeyCode::Right));
        assert_eq!(app.output_hscroll, 10);
        for _ in 0..10 {
            app.handle_key_event(shift(KeyCode::Right));
        }
        assert_eq!(app.output_hscroll, 62, "clamped at 100 - 38");
        app.handle_key_event(shift(KeyCode::Left));
        assert_eq!(app.output_hscroll, 52);
        for _ in 0..10 {
            app.handle_key_event(shift(KeyCode::Left));
        }
        assert_eq!(app.output_hscroll, 0, "clamped at the left edge");

        app.focus = Focus::Detail;
        app.last_list = Focus::Tasks;
        app.handle_key_event(shift(KeyCode::Right));
        assert_eq!(app.output_hscroll, 0);

        app.last_list = Focus::History;
        app.handle_key_event(shift(KeyCode::Right));
        assert_eq!(app.output_hscroll, 10);

        app.output_hscroll = 0;
        app.handle_key_event(shift(KeyCode::Char('L')));
        assert_eq!(app.output_hscroll, 10);
        app.handle_key_event(shift(KeyCode::Char('H')));
        assert_eq!(app.output_hscroll, 0);
        app.handle_key_event(shift(KeyCode::Char('K')));
        assert_eq!(app.output_scroll, Some(1));
        app.handle_key_event(shift(KeyCode::Char('J')));
        assert_eq!(app.output_scroll, None, "back at the tail");

        app.runs.push(TaskRun {
            task: "second".into(),
            output: vec![],
            started_at: Instant::now(),
            duration: Some(Duration::from_secs(1)),
            status: RunStatus::Finished(0),
        });
        app.focus = Focus::History;
        app.selected_run = 1;
        app.handle_key_event(shift(KeyCode::Char('G')));
        assert_eq!(
            app.selected_run, 0,
            "shift-g still jumps the history selection"
        );

        app.output_hscroll = 30;
        app.focus = Focus::History;
        app.handle_key(KeyCode::Down);
        assert_eq!(app.output_hscroll, 0, "j resets the sideways view");
    }

    #[test]
    fn config_defaults_to_auto_flavor() {
        assert_eq!(Config::default().flavor, "auto");
    }

    #[test]
    fn output_scrolling_moves_away_from_tail_and_back() {
        let mut app = test_app();
        app.focus = Focus::History;
        let output: Vec<_> = (0..100).map(|i| Line::from(format!("line {i}"))).collect();
        app.runs.push(TaskRun {
            task: "build".into(),
            output,
            started_at: Instant::now(),
            duration: Some(Duration::from_secs(1)),
            status: RunStatus::Finished(0),
        });
        app.selected_run = 0;
        assert!(app.output_scroll.is_none());
        app.handle_key(KeyCode::PageUp);
        assert!(
            app.output_scroll.is_some(),
            "PageUp leaves tail-follow mode"
        );
        app.handle_key(KeyCode::End);
        assert!(app.output_scroll.is_none(), "End returns to tail-follow");
    }
}

#[cfg(test)]
mod search_tests {
    use super::tests::*;
    use super::*;

    #[test]
    fn search_filters_tasks_and_snaps_selection() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('/'));
        assert!(app.search_prompt_open(), "prompt opens with /");
        app.handle_key(KeyCode::Char('w'));
        app.handle_key(KeyCode::Char('o'));
        assert_eq!(app.search_query(), Some("wo"));
        assert_eq!(app.visible_tasks(), vec![1], "only world matches wo");
        assert_eq!(app.selected_task, 1, "selection snapped to the match");
        app.handle_key(KeyCode::Enter);
        assert!(!app.search_prompt_open());
        assert_eq!(app.search_query(), Some("wo"));
        app.handle_key(KeyCode::Char('k'));
        assert_eq!(app.selected_task, 1, "no hidden entry above to move to");
    }

    #[test]
    fn search_cancel_restores_everything() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('w'));
        app.handle_key(KeyCode::Esc);
        assert_eq!(app.search_query(), None, "Esc cancels the search");
        assert_eq!(app.visible_tasks(), vec![0, 1]);
    }

    #[test]
    fn esc_clears_filter_before_quitting() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('w'));
        app.handle_key(KeyCode::Enter);
        app.handle_key(KeyCode::Esc);
        assert!(app.running, "Esc clears the filter, not quit");
        assert_eq!(app.search_query(), None);
        app.handle_key(KeyCode::Esc);
        assert!(!app.running, "the second Esc quits");
    }

    #[test]
    fn enter_ignores_hidden_tasks_while_filtered() {
        let mut app = test_app();
        app.selected_task = 0;
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('w'));
        app.handle_key(KeyCode::Enter);
        app.selected_task = 0;
        app.handle_key(KeyCode::Enter);
        assert!(app.runs.is_empty(), "a filtered-out task must not run");
    }

    #[test]
    fn best_match_leads_the_filtered_task_list() {
        let mut app = app_with_tasks(&["shell", "assemble", "hello"]);
        app.handle_key(KeyCode::Char('/'));
        for character in "hel".chars() {
            app.handle_key(KeyCode::Char(character));
        }
        assert_eq!(
            app.visible_tasks(),
            vec![2, 0],
            "the prefix match hello leads, the mid-word match shell follows"
        );
        assert_eq!(
            app.selected_task, 2,
            "the selection snaps to the best match"
        );
    }

    #[test]
    fn best_match_leads_the_filtered_history() {
        let mut app = test_app();
        for task in ["hello", "shell"] {
            app.runs.push(TaskRun {
                task: task.into(),
                output: vec![],
                started_at: Instant::now(),
                duration: Some(Duration::from_secs(1)),
                status: RunStatus::Finished(0),
            });
        }
        app.focus = Focus::History;
        app.handle_key(KeyCode::Char('/'));
        for character in "hel".chars() {
            app.handle_key(KeyCode::Char(character));
        }
        // The history renders its vec reversed, so the ascending order
        // ends with the best match, which becomes the top row.
        assert_eq!(app.visible_runs(), vec![1, 0]);
        assert_eq!(app.selected_run, 0, "the selection snaps to the top row");
    }

    #[test]
    fn prompt_arrows_follow_the_history_order() {
        let mut app = test_app();
        for task in ["hello", "shell"] {
            app.runs.push(TaskRun {
                task: task.into(),
                output: vec![],
                started_at: Instant::now(),
                duration: Some(Duration::from_secs(1)),
                status: RunStatus::Finished(0),
            });
        }
        app.focus = Focus::History;
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Up);
        assert_eq!(
            app.selected_run, 1,
            "Up in the history prompt selects the newer run"
        );
        app.handle_key(KeyCode::Down);
        assert_eq!(
            app.selected_run, 0,
            "Down in the history prompt selects the older run"
        );
    }

    #[test]
    fn task_filter_leaves_the_history_visible() {
        let mut app = test_app();
        app.runs.push(TaskRun {
            task: "hello".into(),
            output: vec![],
            started_at: Instant::now(),
            duration: Some(Duration::from_secs(1)),
            status: RunStatus::Finished(0),
        });
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('w'));
        app.handle_key(KeyCode::Char('o'));
        assert_eq!(app.visible_tasks(), vec![1], "only world matches wo");
        assert_eq!(
            app.visible_runs(),
            vec![0],
            "a tasks filter must not hide history entries"
        );
    }

    #[test]
    fn esc_in_the_other_list_keeps_the_filter() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('w'));
        app.handle_key(KeyCode::Char('o'));
        app.handle_key(KeyCode::Enter);
        app.handle_key(KeyCode::Char('2'));
        app.handle_key(KeyCode::Esc);
        assert_eq!(app.focus, Focus::Tasks, "history Esc only leaves the pane");
        assert_eq!(
            app.task_filter(),
            Some("wo"),
            "the tasks filter survives an Esc in the history"
        );
        app.handle_key(KeyCode::Esc);
        assert_eq!(
            app.task_filter(),
            None,
            "Esc in the tasks clears their filter"
        );
    }

    #[test]
    fn slash_on_the_other_list_starts_a_fresh_query() {
        let mut app = test_app();
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('w'));
        app.handle_key(KeyCode::Enter);
        app.handle_key(KeyCode::Char('2'));
        app.handle_key(KeyCode::Char('/'));
        assert_eq!(
            app.search_query(),
            Some(""),
            "the history prompt starts fresh, not with the tasks query"
        );
        assert_eq!(app.search_target(), Some(Focus::History));
    }

    #[test]
    fn search_filters_run_history() {
        let mut app = test_app();
        for task in ["build", "test"] {
            app.runs.push(TaskRun {
                task: task.into(),
                output: vec![],
                started_at: Instant::now(),
                duration: Some(Duration::from_secs(1)),
                status: RunStatus::Finished(0),
            });
        }
        app.focus = Focus::History;
        app.handle_key(KeyCode::Char('/'));
        app.handle_key(KeyCode::Char('t'));
        app.handle_key(KeyCode::Char('e'));
        app.handle_key(KeyCode::Char('s'));
        app.handle_key(KeyCode::Char('t'));
        assert_eq!(app.visible_runs(), vec![1], "only the test run matches");
        assert_eq!(app.selected_run, 1);
        app.handle_key(KeyCode::Esc);
        assert_eq!(app.visible_runs(), vec![0, 1]);
        app.handle_key(KeyCode::Esc);
        assert_eq!(app.focus, Focus::Tasks);
    }
}

#[cfg(test)]
mod mouse_tests {
    use super::tests::*;
    use super::*;
    use crossterm::event::{MouseButton, MouseEventKind};

    fn content() -> Rect {
        Rect::new(0, 0, 80, 23)
    }

    fn click(app: &mut App, column: u16, row: u16) {
        let content = content();
        app.handle_mouse(
            MouseEventKind::Down(MouseButton::Left),
            column,
            row,
            content,
        );
        app.handle_mouse(MouseEventKind::Up(MouseButton::Left), column, row, content);
    }

    #[test]
    fn hovering_does_not_change_the_ui() {
        let mut app = test_app();
        for task in ["hello", "world"] {
            app.runs.push(TaskRun {
                task: task.into(),
                output: vec![],
                started_at: Instant::now(),
                duration: Some(Duration::from_secs(1)),
                status: RunStatus::Finished(0),
            });
        }
        let panes = crate::ui::pane_areas(content(), app.focus, app.layout);
        let history = pane_inner(panes.history);
        let detail = pane_inner(panes.detail);

        app.handle_mouse(MouseEventKind::Moved, history.x, history.y, content());
        assert_eq!(
            app.focus,
            Focus::Tasks,
            "hovering history must not focus it"
        );
        app.handle_mouse(MouseEventKind::Moved, detail.x, detail.y, content());
        app.handle_mouse(
            MouseEventKind::Drag(MouseButton::Left),
            history.x,
            history.y,
            content(),
        );
        assert_eq!(app.focus, Focus::Tasks, "dragging must not focus either");

        app.handle_mouse(MouseEventKind::ScrollDown, history.x, history.y, content());
        assert_eq!(app.focus, Focus::History, "the wheel still focuses");
    }

    #[test]
    fn click_selects_the_task_under_the_cursor() {
        let mut app = test_app();
        let panes = crate::ui::pane_areas(content(), app.focus, app.layout);
        let inner = pane_inner(panes.tasks);
        click(&mut app, inner.x, inner.y + 1);
        assert_eq!(app.selected_task, 1, "the second row selects world");
        assert_eq!(app.focus, Focus::Tasks);

        click(&mut app, panes.tasks.x, panes.tasks.y);
        assert_eq!(app.selected_task, 1);
    }

    #[test]
    fn click_in_empty_history_only_moves_the_cursor() {
        let mut app = test_app();
        let panes = crate::ui::pane_areas(content(), app.focus, app.layout);
        let inner = pane_inner(panes.history);
        click(&mut app, inner.x, inner.y);
        assert_eq!(app.focus, Focus::History);
        assert!(app.runs.is_empty());
        assert!(app.running, "the app must not quit");
    }

    #[test]
    fn double_click_runs_the_task() {
        let mut app = test_app();
        let panes = crate::ui::pane_areas(content(), app.focus, app.layout);
        let inner = pane_inner(panes.tasks);
        click(&mut app, inner.x, inner.y + 1);
        assert_eq!(app.selected_task, 1);
        assert!(app.runs.is_empty(), "a single click only selects");
        click(&mut app, inner.x, inner.y + 1);
        assert_eq!(app.runs.len(), 1, "double click runs the task");
        assert_eq!(app.runs[0].task, "world");
        assert_eq!(app.focus, Focus::History);
    }

    #[test]
    fn slow_or_moved_clicks_do_not_run_a_task() {
        let mut app = test_app();
        let panes = crate::ui::pane_areas(content(), app.focus, app.layout);
        let inner = pane_inner(panes.tasks);
        click(&mut app, inner.x, inner.y);
        click(&mut app, inner.x, inner.y + 1);
        assert!(app.runs.is_empty(), "clicks on different rows do not run");
        let (at, _) = app.last_click.as_mut().expect("click recorded");
        *at -= DOUBLE_CLICK_WINDOW + Duration::from_millis(1);
        click(&mut app, inner.x, inner.y + 1);
        assert!(app.runs.is_empty(), "clicks past the window do not run");
    }

    #[test]
    fn drag_selects_and_copies_on_release() {
        let mut app = test_app();
        let mut buffer = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 20, 5));
        for (x, symbol) in "build passed".chars().enumerate() {
            buffer[(x as u16, 0)].set_symbol(&symbol.to_string());
        }
        app.screen = Screen::capture(&buffer);
        app.detail_inner = Rect::new(0, 0, 20, 5);

        app.handle_mouse(MouseEventKind::Down(MouseButton::Left), 6, 0, content());
        assert!(app.selection.is_none(), "the press alone selects nothing");
        app.handle_mouse(MouseEventKind::Drag(MouseButton::Left), 11, 0, content());
        assert!(
            app.selection.is_some_and(|selection| selection.is_active()),
            "the drag drags out a selection"
        );
        app.handle_mouse(MouseEventKind::Up(MouseButton::Left), 11, 0, content());

        assert!(app.selection.is_some(), "the selection stays on screen");
        assert_eq!(app.note.as_deref(), Some("copied 1 line"));
    }

    #[test]
    fn a_drag_never_acts_as_a_click() {
        let mut app = test_app();
        let panes = crate::ui::pane_areas(content(), app.focus, app.layout);
        let inner = pane_inner(panes.tasks);
        app.handle_mouse(
            MouseEventKind::Down(MouseButton::Left),
            inner.x,
            inner.y + 1,
            content(),
        );
        app.handle_mouse(
            MouseEventKind::Drag(MouseButton::Left),
            inner.x + 2,
            inner.y + 1,
            content(),
        );
        app.handle_mouse(
            MouseEventKind::Up(MouseButton::Left),
            inner.x + 2,
            inner.y + 1,
            content(),
        );
        assert_eq!(app.selected_task, 0, "a drag does not select a row");
        assert_eq!(app.focus, Focus::Tasks, "a drag does not move the focus");
        assert!(
            app.selection.is_none(),
            "a drag outside the output pane selects nothing"
        );
    }

    #[test]
    fn a_drag_from_outside_the_output_pane_selects_nothing() {
        let mut app = test_app();
        app.detail_inner = Rect::new(40, 10, 20, 5);
        app.handle_mouse(MouseEventKind::Down(MouseButton::Left), 0, 0, content());
        app.handle_mouse(MouseEventKind::Drag(MouseButton::Left), 5, 0, content());
        app.handle_mouse(MouseEventKind::Up(MouseButton::Left), 5, 0, content());
        assert!(app.selection.is_none());
        assert!(app.note.is_none());
    }

    #[test]
    fn click_after_a_selection_only_dismisses_it() {
        let mut app = test_app();
        app.selection = Some(Selection::new((1, 1), (3, 3)));
        app.note = Some("copied 3 lines".to_string());
        let panes = crate::ui::pane_areas(content(), app.focus, app.layout);
        let inner = pane_inner(panes.tasks);

        click(&mut app, inner.x, inner.y + 1);
        assert!(app.selection.is_none(), "the click dismisses");
        assert!(app.note.is_none(), "the note goes with it");
        assert_eq!(
            app.selected_task, 0,
            "the dismissing click does not also select a row"
        );

        click(&mut app, inner.x, inner.y + 1);
        assert_eq!(app.selected_task, 1, "the next click behaves as before");
    }

    #[test]
    fn any_key_dismisses_the_selection() {
        let mut app = test_app();
        app.selection = Some(Selection::new((1, 1), (3, 3)));
        app.note = Some("copied 3 lines".to_string());
        app.handle_key(KeyCode::Char('b'));
        assert!(app.selection.is_none());
        assert!(app.note.is_none());
    }

    #[test]
    fn click_selects_history_entry_and_moves_the_cursor() {
        let mut app = test_app();
        for task in ["hello", "world"] {
            app.runs.push(TaskRun {
                task: task.into(),
                output: vec![],
                started_at: Instant::now(),
                duration: Some(Duration::from_secs(1)),
                status: RunStatus::Finished(0),
            });
        }
        let panes = crate::ui::pane_areas(content(), app.focus, app.layout);
        let inner = pane_inner(panes.history);
        click(&mut app, inner.x, inner.y);
        assert_eq!(app.focus, Focus::History, "clicking history focuses it");
        assert_eq!(
            app.selected_run, 1,
            "the first row is the newest run (world)"
        );
    }

    #[test]
    fn wheel_moves_the_selection_of_the_pane_below() {
        let mut app = test_app();
        for task in ["hello", "world"] {
            app.runs.push(TaskRun {
                task: task.into(),
                output: vec![],
                started_at: Instant::now(),
                duration: Some(Duration::from_secs(1)),
                status: RunStatus::Finished(0),
            });
        }
        app.focus = Focus::History;
        app.selected_run = 1;

        let panes = crate::ui::pane_areas(content(), app.focus, app.layout);
        let inner = pane_inner(panes.history);
        app.handle_mouse(MouseEventKind::ScrollDown, inner.x, inner.y, content());
        assert_eq!(
            app.selected_run, 0,
            "wheel down moves down the newest-first display"
        );
        app.handle_mouse(MouseEventKind::ScrollUp, inner.x, inner.y, content());
        assert_eq!(app.selected_run, 1, "wheel up moves back up");

        let panes = crate::ui::pane_areas(content(), app.focus, app.layout);
        let inner = pane_inner(panes.tasks);
        app.handle_mouse(MouseEventKind::ScrollDown, inner.x, inner.y, content());
        assert_eq!(app.focus, Focus::Tasks);
        assert_eq!(app.selected_task, 1);
    }

    #[test]
    fn wheel_over_the_detail_pane_scrolls_output() {
        let mut app = test_app();
        let output: Vec<_> = (0..100)
            .map(|i| ratatui::text::Line::from(format!("line {i}")))
            .collect();
        app.runs.push(TaskRun {
            task: "build".into(),
            output,
            started_at: Instant::now(),
            duration: Some(Duration::from_secs(1)),
            status: RunStatus::Finished(0),
        });
        app.focus = Focus::History;
        app.selected_run = 0;

        let panes = crate::ui::pane_areas(content(), app.focus, app.layout);
        app.handle_mouse(
            MouseEventKind::ScrollUp,
            panes.detail.x,
            panes.detail.y,
            content(),
        );
        assert_eq!(app.output_scroll, Some(3), "the wheel scrolls by 3 lines");
        app.handle_mouse(
            MouseEventKind::ScrollDown,
            panes.detail.x,
            panes.detail.y,
            content(),
        );
        assert_eq!(app.output_scroll, None, "back at the tail it follows again");
    }
}
