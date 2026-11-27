//! Application state, keyboard and mouse handling.

use crate::clipboard;
use crate::editor::Editor;
use crate::model::{AppInsights, QueryResult};
use crate::query::{self, DEFAULT_LIMIT, Field, Filters, LIMITS, Op, SEVERITIES, TabKind, ValueFilter};
use crate::timerange::{self, PRESETS, TimeSpec};
use crate::worker::{Command, Event, Purpose};
use chrono::{DateTime, Utc};
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use ratatui::widgets::{ListState, TableState};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const AUTO_REFRESH: Duration = Duration::from_secs(15);
const DOUBLE_CLICK: Duration = Duration::from_millis(450);
const DEFAULT_KQL: &str = "// Ctrl+R / F5 to run · Esc to leave the editor\n\
requests\n\
| summarize count = count(), failed = countif(success == false), p95_ms = percentile(duration, 95) by name\n\
| order by count desc";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Apps,
    Logs,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    None,
    AppFilter,
    Search,
    Kql,
    TimeRange,
    FilterAdd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Popup {
    None,
    Help,
    Detail,
    Facet,
    Filters,
    TimeRange,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// Clickable items of the filter bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterHit {
    Time,
    Search,
    Severity,
    Errors,
    Limit,
    Auto,
    Operation,
    Value(usize),
}

#[derive(Debug, Clone, Copy)]
pub enum Drag {
    Column { col: usize, start_x: u16, start_w: u16 },
    Timeline { x0: u16, x1: u16 },
}

/// Screen regions of the last frame, used for mouse hit-testing.
#[derive(Default)]
pub struct Hits {
    pub apps_panel: Rect,
    pub apps_list: Rect,
    /// List item -> position in `visible_apps()` (None for subscription headers).
    pub apps_items: Vec<Option<usize>>,
    pub logs_panel: Rect,
    pub tabs: Vec<(Rect, usize)>,
    pub filter_bar: Vec<(Rect, FilterHit)>,
    pub timeline: Rect,
    pub kql_editor: Rect,
    pub table_header: Rect,
    pub table_rows: Rect,
    /// Visible columns: (column index, x, width).
    pub table_cols: Vec<(usize, u16, u16)>,
    pub popup: Rect,
    /// Popup lines mapped to an item: (y, item index).
    pub popup_items: Vec<(u16, usize)>,
}

/// Most frequent values of a column.
pub struct Facet {
    pub column: String,
    pub seq: u64,
    pub items: Vec<(String, u64)>,
    pub cursor: usize,
    pub error: Option<String>,
    pub loading: bool,
    /// Computed from the loaded rows (KQL tab) instead of the server.
    pub local: bool,
}

/// Pre-rendered grid for a result (computed once per response).
#[derive(Default)]
pub struct TableView {
    /// Result column index of each grid column.
    pub cols: Vec<usize>,
    pub names: Vec<String>,
    pub headers: Vec<String>,
    pub cells: Vec<Vec<String>>,
    /// Natural (content-based) widths.
    pub widths: Vec<u16>,
}

#[derive(Default)]
pub struct TabState {
    pub result: Option<QueryResult>,
    pub view: TableView,
    pub table: TableState,
    /// First visible grid column.
    pub col_offset: usize,
    /// Selected grid column.
    pub col_cursor: usize,
    /// Widths set by the user, by column name (kept across refreshes).
    pub widths: HashMap<String, u16>,
    pub timeline: Option<Vec<u64>>,
    /// Time window of the last issued query (for timeline zoom).
    pub window: Option<(DateTime<Utc>, DateTime<Utc>)>,
    pub error: Option<String>,
    pub elapsed: Option<Duration>,
    pub rows_seq: u64,
    pub timeline_seq: u64,
    /// Identity of the last issued query (app + timespan + KQL).
    pub loaded_key: Option<String>,
    pub last_kql: String,
}

impl TabState {
    pub fn loading(&self) -> bool {
        self.rows_seq != 0 || self.timeline_seq != 0
    }

    pub fn col_width(&self, i: usize) -> u16 {
        self.view
            .names
            .get(i)
            .and_then(|n| self.widths.get(n))
            .copied()
            .unwrap_or_else(|| self.view.widths.get(i).copied().unwrap_or(10))
    }
}

pub struct App {
    pub should_quit: bool,
    pub user: Option<String>,
    pub apps: Vec<AppInsights>,
    pub sub_count: usize,
    pending_subs: usize,
    pub discovering: bool,
    pub app_filter: Editor,
    pub app_cursor: usize,
    pub app_list: ListState,
    pub current: Option<AppInsights>,
    pub focus: Focus,
    pub input: Input,
    pub popup: Popup,
    pub tab: usize,
    pub tabs: Vec<TabState>,
    pub filters: Filters,
    pub search: Editor,
    pub time: TimeSpec,
    pub limit_idx: usize,
    pub kql: Editor,
    pub kql_scroll: (u16, u16),
    // detail popup
    pub detail_fields: Vec<Field>,
    pub detail_cursor: usize,
    pub detail_scroll: u16,
    // facet / filters / time popups
    pub facet: Option<Facet>,
    pub filters_cursor: usize,
    pub filter_input: Editor,
    pub filter_error: Option<String>,
    pub time_input: Editor,
    pub time_error: Option<String>,
    time_preset: usize,
    pub auto_refresh: bool,
    last_auto: Instant,
    pub show_sidebar: bool,
    pub mouse_enabled: bool,
    pub hits: Hits,
    pub drag: Option<Drag>,
    last_click: Option<(Instant, u16)>,
    pub page_size: usize,
    status: Option<(String, Level, Instant)>,
    busy: Arc<AtomicUsize>,
    pub spinner: usize,
    next_seq: u64,
}

fn new_tabs() -> Vec<TabState> {
    TabKind::ALL.iter().map(|_| TabState::default()).collect()
}

impl App {
    pub fn new(busy: Arc<AtomicUsize>) -> (Self, Vec<Command>) {
        let app = Self {
            should_quit: false,
            user: None,
            apps: Vec::new(),
            sub_count: 0,
            pending_subs: 0,
            discovering: true,
            app_filter: Editor::default(),
            app_cursor: 0,
            app_list: ListState::default(),
            current: None,
            focus: Focus::Apps,
            input: Input::None,
            popup: Popup::None,
            tab: 0,
            tabs: new_tabs(),
            filters: Filters::default(),
            search: Editor::default(),
            time: TimeSpec::default(),
            limit_idx: DEFAULT_LIMIT,
            kql: Editor::new(DEFAULT_KQL),
            kql_scroll: (0, 0),
            detail_fields: Vec::new(),
            detail_cursor: 0,
            detail_scroll: 0,
            facet: None,
            filters_cursor: 0,
            filter_input: Editor::default(),
            filter_error: None,
            time_input: Editor::default(),
            time_error: None,
            time_preset: 1,
            auto_refresh: false,
            last_auto: Instant::now(),
            show_sidebar: true,
            mouse_enabled: true,
            hits: Hits::default(),
            drag: None,
            last_click: None,
            page_size: 20,
            status: None,
            busy,
            spinner: 0,
            next_seq: 1,
        };
        (app, vec![Command::Discover])
    }

    // ----------------------------------------------------------------- status

    pub fn is_busy(&self) -> bool {
        self.busy.load(Ordering::SeqCst) > 0
    }

    fn set_status(&mut self, msg: impl Into<String>, level: Level) {
        self.status = Some((msg.into(), level, Instant::now()));
    }

    pub fn status_text(&self) -> Option<(&str, Level)> {
        self.status.as_ref().and_then(|(m, l, t)| {
            let ttl = if *l == Level::Info { 5 } else { 15 };
            (t.elapsed() < Duration::from_secs(ttl)).then_some((m.as_str(), *l))
        })
    }

    pub fn kind(&self) -> TabKind {
        TabKind::ALL[self.tab]
    }

    pub fn cur(&self) -> &TabState {
        &self.tabs[self.tab]
    }

    fn cur_mut(&mut self) -> &mut TabState {
        &mut self.tabs[self.tab]
    }

    // ----------------------------------------------------------------- apps

    /// Indices into `apps` matching the sidebar filter (all terms must match).
    pub fn visible_apps(&self) -> Vec<usize> {
        let terms: Vec<String> = self
            .app_filter
            .text
            .to_lowercase()
            .split_whitespace()
            .map(str::to_string)
            .collect();
        self.apps
            .iter()
            .enumerate()
            .filter(|(_, a)| {
                let hay = format!("{} {} {}", a.name, a.resource_group, a.subscription_name)
                    .to_lowercase();
                terms.iter().all(|t| hay.contains(t))
            })
            .map(|(i, _)| i)
            .collect()
    }

    fn selected_app_id(&self) -> Option<String> {
        self.visible_apps()
            .get(self.app_cursor)
            .map(|&i| self.apps[i].id.clone())
    }

    fn select_app(&mut self) -> Vec<Command> {
        let vis = self.visible_apps();
        let Some(&i) = vis.get(self.app_cursor) else {
            return vec![];
        };
        let app = self.apps[i].clone();
        if self.current.as_ref().map(|c| &c.id) != Some(&app.id) {
            self.current = Some(app);
            // Keep user column widths per tab, drop everything else.
            let widths: Vec<HashMap<String, u16>> =
                self.tabs.iter_mut().map(|t| std::mem::take(&mut t.widths)).collect();
            self.tabs = new_tabs();
            for (t, w) in self.tabs.iter_mut().zip(widths) {
                t.widths = w;
            }
            self.filters.operation_id = None;
            self.filters.values.clear();
        }
        self.focus = Focus::Logs;
        self.refresh(false)
    }

    // ----------------------------------------------------------------- queries

    fn take_seq(&mut self) -> u64 {
        let s = self.next_seq;
        self.next_seq += 1;
        s
    }

    /// Issue the queries of the current tab if inputs changed (or `force`).
    fn refresh(&mut self, force: bool) -> Vec<Command> {
        let Some(app) = self.current.clone() else {
            return vec![];
        };
        let kind = self.kind();
        let w = self.time.window(Utc::now());
        let (rows_kql, timeline_kql) = if kind == TabKind::Kql {
            let text = self.kql.text.trim().to_string();
            if strip_comments(&text).trim().is_empty() {
                return vec![];
            }
            (text, None)
        } else {
            let base = query::base(kind, &self.filters);
            (
                query::rows(kind, &base, LIMITS[self.limit_idx]),
                Some(query::timeline(&base, &w)),
            )
        };
        let key = format!("{}|{}|{}", app.app_id, w.timespan, rows_kql);
        if !force && self.cur().loaded_key.as_deref() == Some(key.as_str()) {
            return vec![];
        }
        let tab = self.tab;
        let rows_seq = self.take_seq();
        let tl_seq = self.take_seq();
        let ts = &mut self.tabs[tab];
        ts.loaded_key = Some(key);
        ts.last_kql = rows_kql.clone();
        ts.error = None;
        ts.rows_seq = rows_seq;
        ts.window = Some((w.start, w.end));
        let mut cmds = vec![Command::Query {
            tab,
            seq: rows_seq,
            purpose: Purpose::Rows,
            app: app.clone(),
            kql: rows_kql,
            timespan: w.timespan.clone(),
        }];
        match timeline_kql {
            Some(t) => {
                ts.timeline_seq = tl_seq;
                cmds.push(Command::Query {
                    tab,
                    seq: tl_seq,
                    purpose: Purpose::Timeline,
                    app,
                    kql: t,
                    timespan: w.timespan,
                });
            }
            None => {
                ts.timeline_seq = 0;
                ts.timeline = None;
            }
        }
        self.last_auto = Instant::now();
        cmds
    }

    pub fn tick(&mut self) -> Vec<Command> {
        if self.auto_refresh
            && self.input == Input::None
            && self.popup == Popup::None
            && self.last_auto.elapsed() >= AUTO_REFRESH
            && !self.cur().loading()
        {
            return self.refresh(true);
        }
        vec![]
    }

    // ----------------------------------------------------------------- backend

    pub fn on_backend(&mut self, ev: Event) -> Vec<Command> {
        match ev {
            Event::User(u) => self.user = Some(u),
            Event::Subscriptions(n) => {
                self.sub_count = n;
                self.pending_subs = n;
                if n == 0 {
                    self.discovering = false;
                    self.set_status("No enabled subscriptions for this login", Level::Warn);
                }
            }
            Event::Components { sub, result } => {
                self.pending_subs = self.pending_subs.saturating_sub(1);
                match result {
                    Ok(list) => {
                        let keep = self.selected_app_id();
                        self.apps.extend(list);
                        self.apps.sort_by_key(|a| {
                            (a.subscription_name.to_lowercase(), a.name.to_lowercase())
                        });
                        if let Some(p) = keep.and_then(|id| {
                            self.visible_apps().iter().position(|&i| self.apps[i].id == id)
                        }) {
                            self.app_cursor = p;
                        }
                    }
                    Err(e) => self.set_status(format!("{}: {e}", sub.name), Level::Warn),
                }
                if self.pending_subs == 0 {
                    self.discovering = false;
                    let warn = self.status_text().is_some_and(|(_, l)| l != Level::Info);
                    if !warn {
                        self.set_status(
                            format!(
                                "Found {} Application Insights in {} subscription(s)",
                                self.apps.len(),
                                self.sub_count
                            ),
                            Level::Info,
                        );
                    }
                }
            }
            Event::DiscoverFailed(e) => {
                self.discovering = false;
                self.set_status(e, Level::Error);
            }
            Event::QueryDone { tab, seq, purpose, result, elapsed } => {
                self.on_query_done(tab, seq, purpose, result, elapsed)
            }
        }
        vec![]
    }

    fn on_query_done(
        &mut self,
        tab: usize,
        seq: u64,
        purpose: Purpose,
        result: Result<QueryResult, String>,
        elapsed: Duration,
    ) {
        if purpose == Purpose::Facet {
            if let Some(f) = self.facet.as_mut().filter(|f| f.seq == seq) {
                f.loading = false;
                match result {
                    Ok(r) => {
                        let (vi, ni) = (r.column_index("value"), r.column_index("n"));
                        f.items = r
                            .rows
                            .iter()
                            .map(|row| {
                                let v = vi.and_then(|i| row.get(i)).map(query::raw_value).unwrap_or_default();
                                let n = ni.and_then(|i| row.get(i)).and_then(|n| n.as_u64()).unwrap_or(0);
                                (v, n)
                            })
                            .collect();
                    }
                    Err(e) => f.error = Some(e),
                }
            }
            return;
        }
        let Some(ts) = self.tabs.get_mut(tab) else {
            return;
        };
        match purpose {
            Purpose::Rows if ts.rows_seq == seq => {
                ts.rows_seq = 0;
                ts.elapsed = Some(elapsed);
                match result {
                    Ok(r) => {
                        ts.view = build_view(TabKind::ALL[tab], &r);
                        let n = r.rows.len();
                        let sel = ts.table.selected().unwrap_or(0);
                        ts.table.select(if n == 0 { None } else { Some(sel.min(n - 1)) });
                        if n == 0 {
                            *ts.table.offset_mut() = 0;
                        }
                        let last = ts.view.names.len().saturating_sub(1);
                        ts.col_offset = ts.col_offset.min(last);
                        ts.col_cursor = ts.col_cursor.min(last);
                        ts.result = Some(r);
                    }
                    Err(e) => {
                        ts.error = Some(e);
                        ts.result = None;
                        ts.view = TableView::default();
                    }
                }
            }
            Purpose::Timeline if ts.timeline_seq == seq => {
                ts.timeline_seq = 0;
                ts.timeline = result.ok().map(|r| query::parse_timeline(&r));
            }
            _ => {}
        }
    }

    pub fn on_paste(&mut self, s: String) {
        match self.input {
            Input::AppFilter => {
                self.app_filter.insert_str(&s, false);
                self.app_cursor = 0;
            }
            Input::Search => self.search.insert_str(&s, false),
            Input::Kql => self.kql.insert_str(&s, true),
            Input::TimeRange => self.time_input.insert_str(&s, false),
            Input::FilterAdd => self.filter_input.insert_str(&s, false),
            Input::None => {}
        }
    }

    // ----------------------------------------------------------------- shared actions

    fn row_count(&self) -> usize {
        self.cur().result.as_ref().map_or(0, |r| r.rows.len())
    }

    fn move_row(&mut self, delta: isize) {
        let n = self.row_count();
        if n == 0 {
            return;
        }
        let cur = self.cur().table.selected().unwrap_or(0) as isize;
        let next = (cur.saturating_add(delta)).clamp(0, n as isize - 1) as usize;
        self.cur_mut().table.select(Some(next));
        if self.popup == Popup::Detail {
            self.load_detail();
        }
    }

    fn move_col(&mut self, delta: isize) {
        let ts = self.cur_mut();
        let n = ts.view.names.len();
        if n > 0 {
            ts.col_cursor = (ts.col_cursor as isize + delta).clamp(0, n as isize - 1) as usize;
        }
    }

    fn resize_col(&mut self, delta: i32) {
        let ts = self.cur_mut();
        let i = ts.col_cursor;
        if let Some(name) = ts.view.names.get(i).cloned() {
            let w = (ts.col_width(i) as i32 + delta).clamp(3, 400) as u16;
            ts.widths.insert(name, w);
        }
    }

    fn open_detail(&mut self) {
        if self.cur().table.selected().is_some() && self.row_count() > 0 {
            self.popup = Popup::Detail;
            self.detail_cursor = 0;
            self.detail_scroll = 0;
            self.load_detail();
        }
    }

    fn load_detail(&mut self) {
        let ts = self.cur();
        self.detail_fields = match (ts.result.as_ref(), ts.table.selected()) {
            (Some(r), Some(sel)) => query::fields(r, sel),
            _ => Vec::new(),
        };
        self.detail_cursor = self.detail_cursor.min(self.detail_fields.len().saturating_sub(1));
    }

    fn copy_row(&mut self) {
        let Some(sel) = self.cur().table.selected() else {
            return;
        };
        let Some(r) = self.cur().result.as_ref() else {
            return;
        };
        let json = query::row_json(r, sel);
        let via = clipboard::copy(&json);
        self.set_status(format!("Row copied to clipboard ({via})"), Level::Info);
    }

    fn filter_operation(&mut self) -> Vec<Command> {
        let op = self.cur().table.selected().and_then(|sel| {
            let r = self.cur().result.as_ref()?;
            let i = r.column_index("operation_Id")?;
            r.rows.get(sel)?.get(i)?.as_str().map(str::to_string)
        });
        match op.filter(|o| !o.is_empty()) {
            Some(op) => {
                self.popup = Popup::None;
                self.set_status(format!("Showing all telemetry of operation {op} — Esc to go back"), Level::Info);
                self.filters.operation_id = Some(op);
                // An operation may not match the other filters: drop them.
                self.filters.search.clear();
                self.search.set("");
                self.filters.min_severity = None;
                self.filters.errors_only = false;
                self.filters.values.clear();
                self.tab = 0;
                self.tabs[0].table.select(Some(0));
                self.refresh(false)
            }
            None => {
                self.set_status("Selected row has no operation_Id", Level::Warn);
                vec![]
            }
        }
    }

    fn switch_tab(&mut self, idx: usize) -> Vec<Command> {
        self.tab = idx % TabKind::ALL.len();
        if self.kind() == TabKind::Kql && self.cur().result.is_none() && self.cur().error.is_none() {
            self.input = Input::Kql;
            return vec![];
        }
        self.refresh(false)
    }

    fn set_time(&mut self, t: TimeSpec) -> Vec<Command> {
        self.time = t;
        self.refresh(false)
    }

    fn cycle_severity(&mut self) -> Vec<Command> {
        if !self.kind().has_severity() {
            return vec![];
        }
        self.filters.min_severity = match self.filters.min_severity {
            None => Some(1),
            Some(s) if (s as usize) + 1 < SEVERITIES.len() => Some(s + 1),
            Some(_) => None,
        };
        self.refresh(false)
    }

    fn toggle_errors(&mut self) -> Vec<Command> {
        if !self.kind().has_errors_filter() {
            return vec![];
        }
        self.filters.errors_only = !self.filters.errors_only;
        self.refresh(false)
    }

    fn cycle_limit(&mut self) -> Vec<Command> {
        self.limit_idx = (self.limit_idx + 1) % LIMITS.len();
        self.refresh(false)
    }

    fn toggle_auto(&mut self) {
        self.auto_refresh = !self.auto_refresh;
        self.last_auto = Instant::now();
        let msg = if self.auto_refresh {
            format!("Auto-refresh every {}s enabled", AUTO_REFRESH.as_secs())
        } else {
            "Auto-refresh disabled".to_string()
        };
        self.set_status(msg, Level::Info);
    }

    fn start_search(&mut self) {
        if self.kind() != TabKind::Kql {
            self.search.set(&self.filters.search.clone());
            self.input = Input::Search;
        }
    }

    fn commit_search(&mut self) -> Vec<Command> {
        self.input = Input::None;
        self.filters.search = self.search.text.trim().to_string();
        self.refresh(false)
    }

    fn open_time_dialog(&mut self) {
        self.time_input.set(&self.time.input_text());
        self.time_error = None;
        self.time_preset = match self.time {
            TimeSpec::Last(s) => PRESETS.iter().position(|&p| p == s).unwrap_or(1),
            TimeSpec::Between(..) => 1,
        };
        self.popup = Popup::TimeRange;
        self.input = Input::TimeRange;
    }

    fn open_filters(&mut self) {
        self.popup = Popup::Filters;
        self.filters_cursor = self.filters_cursor.min(self.filters.values.len().saturating_sub(1));
        self.filter_error = None;
        if self.filters.values.is_empty() {
            self.start_filter_input();
        }
    }

    fn start_filter_input(&mut self) {
        let ts = self.cur();
        let col = ts.view.names.get(ts.col_cursor).filter(|n| *n != "timestamp");
        self.filter_input.set(&col.map(|c| format!("{c} == ")).unwrap_or_default());
        self.filter_error = None;
        self.input = Input::FilterAdd;
    }

    /// Add a value filter (replacing a contradicting one) and refresh.
    fn add_filter(&mut self, vf: ValueFilter) -> Vec<Command> {
        if self.kind() == TabKind::Kql {
            self.set_status("Value filters apply to the built-in tables — edit the KQL query instead", Level::Warn);
            return vec![];
        }
        self.filters.values.retain(|f| {
            !(f.column == vf.column
                && (f.op == Op::Eq && vf.op == Op::Eq || f.value == vf.value && (f.op == vf.op || f.op == vf.op.negate())))
        });
        self.set_status(format!("Filter: {}", vf.label()), Level::Info);
        self.filters.values.push(vf);
        self.cur_mut().table.select(Some(0));
        self.refresh(false)
    }

    fn remove_filter(&mut self, i: usize) -> Vec<Command> {
        if i < self.filters.values.len() {
            let f = self.filters.values.remove(i);
            self.set_status(format!("Removed filter: {}", f.label()), Level::Info);
            self.filters_cursor = self.filters_cursor.min(self.filters.values.len().saturating_sub(1));
            return self.refresh(false);
        }
        vec![]
    }

    /// `=` / `!` on the selected grid cell.
    fn filter_from_cell(&mut self, op: Op) -> Vec<Command> {
        let kind = self.kind();
        let ts = self.cur();
        let (Some(sel), Some(r)) = (ts.table.selected(), ts.result.as_ref()) else {
            return vec![];
        };
        let Some(&ci) = ts.view.cols.get(ts.col_cursor) else {
            return vec![];
        };
        let col = r.columns[ci].clone();
        let Some(v) = r.rows.get(sel).and_then(|row| row.get(ci)).cloned() else {
            return vec![];
        };
        if col.name == "timestamp" || col.kind == "datetime" {
            // Zoom on ±5 minutes around this instant.
            let t = v.as_str().and_then(|s| DateTime::parse_from_rfc3339(s).ok());
            if let Some(t) = t.map(|t| t.with_timezone(&Utc)) {
                let d = chrono::Duration::minutes(5);
                let spec = TimeSpec::Between(t - d, t + d);
                self.set_status(format!("Showing ±5 minutes around this row: {}", spec.label()), Level::Info);
                return self.set_time(spec);
            }
            return vec![];
        }
        if col.kind == "dynamic" {
            self.set_status(format!("Open the row (Enter) to filter on a key of {}", col.name), Level::Warn);
            return vec![];
        }
        if kind == TabKind::All && col.name == "details" {
            self.set_status("'details' is computed — use search (/) or filter a real column", Level::Warn);
            return vec![];
        }
        self.add_filter(ValueFilter::new(&col.name, op, &query::raw_value(&v)))
    }

    fn filter_from_field(&mut self, op: Op) -> Vec<Command> {
        let Some(f) = self.detail_fields.get(self.detail_cursor).cloned() else {
            return vec![];
        };
        match f.filter {
            Some(v) => {
                self.popup = Popup::None;
                self.add_filter(ValueFilter::new(&f.path, op, &v))
            }
            None => {
                self.set_status(
                    "This field cannot be filtered (timestamps: use the time range; nested objects: use a key)",
                    Level::Warn,
                );
                vec![]
            }
        }
    }

    fn open_facet(&mut self, column: String) -> Vec<Command> {
        if column == "timestamp" {
            self.set_status("Use the timeline or the time range (d) for timestamps", Level::Warn);
            return vec![];
        }
        self.popup = Popup::Facet;
        if self.kind() == TabKind::Kql {
            let items = self.local_facet(&column);
            self.facet = Some(Facet { column, seq: 0, items, cursor: 0, error: None, loading: false, local: true });
            return vec![];
        }
        let Some(app) = self.current.clone() else {
            return vec![];
        };
        // Ignore filters on the same column, so other values can be picked.
        let mut f = self.filters.clone();
        f.values.retain(|v| v.column != column);
        let base = query::base(self.kind(), &f);
        let seq = self.take_seq();
        let kql = query::facet(&base, &column);
        self.facet = Some(Facet { column, seq, items: vec![], cursor: 0, error: None, loading: true, local: false });
        vec![Command::Query {
            tab: self.tab,
            seq,
            purpose: Purpose::Facet,
            app,
            kql,
            timespan: self.time.window(Utc::now()).timespan,
        }]
    }

    fn local_facet(&self, column: &str) -> Vec<(String, u64)> {
        let Some(r) = self.cur().result.as_ref() else {
            return vec![];
        };
        let Some(i) = r.column_index(column) else {
            return vec![];
        };
        let mut counts: HashMap<String, u64> = HashMap::new();
        for row in &r.rows {
            *counts.entry(row.get(i).map(query::raw_value).unwrap_or_default()).or_default() += 1;
        }
        let mut items: Vec<(String, u64)> = counts.into_iter().collect();
        items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        items.truncate(50);
        items
    }

    fn apply_facet(&mut self, op: Op) -> Vec<Command> {
        let Some(f) = self.facet.as_ref() else {
            return vec![];
        };
        let Some((value, _)) = f.items.get(f.cursor).cloned() else {
            return vec![];
        };
        let column = f.column.clone();
        self.popup = Popup::None;
        self.facet = None;
        self.add_filter(ValueFilter::new(&column, op, &value))
    }

    fn filter_hit(&mut self, h: FilterHit) -> Vec<Command> {
        match h {
            FilterHit::Time => {
                self.open_time_dialog();
                vec![]
            }
            FilterHit::Search => {
                self.start_search();
                vec![]
            }
            FilterHit::Severity => self.cycle_severity(),
            FilterHit::Errors => self.toggle_errors(),
            FilterHit::Limit => self.cycle_limit(),
            FilterHit::Auto => {
                self.toggle_auto();
                vec![]
            }
            FilterHit::Operation => {
                self.filters.operation_id = None;
                self.refresh(false)
            }
            FilterHit::Value(i) => self.remove_filter(i),
        }
    }

    // ----------------------------------------------------------------- keys

    pub fn on_key(&mut self, k: KeyEvent) -> Vec<Command> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && k.code == KeyCode::Char('c') {
            self.should_quit = true;
            return vec![];
        }
        match self.input {
            Input::AppFilter => return self.key_app_filter(k),
            Input::Search => return self.key_search(k),
            Input::Kql => return self.key_kql(k),
            Input::TimeRange => return self.key_time(k),
            Input::FilterAdd => return self.key_filter_add(k),
            Input::None => {}
        }
        match self.popup {
            Popup::Help => {
                self.popup = Popup::None;
                return vec![];
            }
            Popup::Detail => return self.key_detail(k),
            Popup::Facet => return self.key_facet(k),
            Popup::Filters => return self.key_filters(k),
            Popup::TimeRange | Popup::None => {}
        }
        match k.code {
            KeyCode::Char('q') => {
                self.should_quit = true;
                return vec![];
            }
            KeyCode::Char('?') => {
                self.popup = Popup::Help;
                return vec![];
            }
            KeyCode::Char('M') => {
                self.mouse_enabled = !self.mouse_enabled;
                self.set_status(
                    if self.mouse_enabled {
                        "Mouse enabled (hold Shift/Option to select text)"
                    } else {
                        "Mouse disabled — native text selection available"
                    },
                    Level::Info,
                );
                return vec![];
            }
            KeyCode::Tab | KeyCode::BackTab => {
                self.focus = match self.focus {
                    Focus::Apps if self.current.is_some() => Focus::Logs,
                    _ => Focus::Apps,
                };
                self.show_sidebar = true;
                return vec![];
            }
            KeyCode::Char('z') => {
                self.show_sidebar = !self.show_sidebar;
                if !self.show_sidebar && self.current.is_some() {
                    self.focus = Focus::Logs;
                }
                return vec![];
            }
            _ => {}
        }
        match self.focus {
            Focus::Apps => self.key_apps(k),
            Focus::Logs => self.key_logs(k),
        }
    }

    fn key_apps(&mut self, k: KeyEvent) -> Vec<Command> {
        let n = self.visible_apps().len();
        match k.code {
            KeyCode::Down | KeyCode::Char('j') => {
                if n > 0 {
                    self.app_cursor = (self.app_cursor + 1).min(n - 1);
                }
            }
            KeyCode::Up | KeyCode::Char('k') => self.app_cursor = self.app_cursor.saturating_sub(1),
            KeyCode::PageDown => self.app_cursor = (self.app_cursor + 10).min(n.saturating_sub(1)),
            KeyCode::PageUp => self.app_cursor = self.app_cursor.saturating_sub(10),
            KeyCode::Home | KeyCode::Char('g') => self.app_cursor = 0,
            KeyCode::End | KeyCode::Char('G') => self.app_cursor = n.saturating_sub(1),
            KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => return self.select_app(),
            KeyCode::Char('/') => self.input = Input::AppFilter,
            KeyCode::Esc if !self.app_filter.text.is_empty() => {
                self.app_filter.set("");
                self.app_cursor = 0;
            }
            KeyCode::Char('R') if !self.discovering => {
                self.apps.clear();
                self.app_cursor = 0;
                self.discovering = true;
                self.set_status("Reloading Application Insights list…", Level::Info);
                return vec![Command::Discover];
            }
            _ => {}
        }
        vec![]
    }

    fn key_app_filter(&mut self, k: KeyEvent) -> Vec<Command> {
        match k.code {
            KeyCode::Esc => {
                self.app_filter.set("");
                self.input = Input::None;
            }
            KeyCode::Enter => {
                self.input = Input::None;
                if self.visible_apps().len() == 1 {
                    self.app_cursor = 0;
                    return self.select_app();
                }
            }
            KeyCode::Down => {
                let n = self.visible_apps().len();
                if n > 0 {
                    self.app_cursor = (self.app_cursor + 1).min(n - 1);
                }
            }
            KeyCode::Up => self.app_cursor = self.app_cursor.saturating_sub(1),
            _ => {
                if self.app_filter.handle_key(k, false) {
                    self.app_cursor = 0;
                }
            }
        }
        vec![]
    }

    fn key_search(&mut self, k: KeyEvent) -> Vec<Command> {
        match k.code {
            KeyCode::Esc => self.input = Input::None,
            KeyCode::Enter => return self.commit_search(),
            _ => {
                self.search.handle_key(k, false);
            }
        }
        vec![]
    }

    fn key_kql(&mut self, k: KeyEvent) -> Vec<Command> {
        let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        match k.code {
            KeyCode::Esc => self.input = Input::None,
            KeyCode::F(5) => return self.refresh(true),
            KeyCode::Char('r') if ctrl => return self.refresh(true),
            KeyCode::Enter if alt || ctrl => return self.refresh(true),
            KeyCode::Char('l') if ctrl => self.kql.set(""),
            _ => {
                self.kql.handle_key(k, true);
            }
        }
        vec![]
    }

    fn key_time(&mut self, k: KeyEvent) -> Vec<Command> {
        match k.code {
            KeyCode::Esc => {
                self.input = Input::None;
                self.popup = Popup::None;
            }
            KeyCode::Enter => match timerange::parse(&self.time_input.text, Utc::now()) {
                Ok(spec) => {
                    self.input = Input::None;
                    self.popup = Popup::None;
                    return self.set_time(spec);
                }
                Err(e) => self.time_error = Some(e),
            },
            KeyCode::Up | KeyCode::Down => {
                let n = PRESETS.len();
                self.time_preset = if k.code == KeyCode::Down {
                    (self.time_preset + 1) % n
                } else {
                    (self.time_preset + n - 1) % n
                };
                self.time_input.set(&timerange::human(PRESETS[self.time_preset]));
                self.time_error = None;
            }
            _ => {
                if self.time_input.handle_key(k, false) {
                    self.time_error = None;
                }
            }
        }
        vec![]
    }

    fn key_filter_add(&mut self, k: KeyEvent) -> Vec<Command> {
        match k.code {
            KeyCode::Esc => {
                self.input = Input::None;
                if self.filters.values.is_empty() {
                    self.popup = Popup::None;
                }
            }
            KeyCode::Enter => match ValueFilter::parse(&self.filter_input.text) {
                Ok(vf) => {
                    self.input = Input::None;
                    let cmds = self.add_filter(vf);
                    self.filters_cursor = self.filters.values.len().saturating_sub(1);
                    return cmds;
                }
                Err(e) => self.filter_error = Some(e),
            },
            _ => {
                if self.filter_input.handle_key(k, false) {
                    self.filter_error = None;
                }
            }
        }
        vec![]
    }

    fn key_filters(&mut self, k: KeyEvent) -> Vec<Command> {
        let n = self.filters.values.len();
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('F') => self.popup = Popup::None,
            KeyCode::Down | KeyCode::Char('j') => {
                self.filters_cursor = (self.filters_cursor + 1).min(n.saturating_sub(1))
            }
            KeyCode::Up | KeyCode::Char('k') => self.filters_cursor = self.filters_cursor.saturating_sub(1),
            KeyCode::Char('d') | KeyCode::Delete | KeyCode::Backspace => {
                return self.remove_filter(self.filters_cursor);
            }
            KeyCode::Char('!') | KeyCode::Char(' ') => {
                if let Some(f) = self.filters.values.get_mut(self.filters_cursor) {
                    f.op = f.op.negate();
                    return self.refresh(false);
                }
            }
            KeyCode::Char('a') | KeyCode::Char('i') | KeyCode::Char('+') | KeyCode::Enter => {
                self.start_filter_input()
            }
            KeyCode::Char('x') if n > 0 => {
                self.filters.values.clear();
                self.set_status("Value filters cleared", Level::Info);
                return self.refresh(false);
            }
            _ => {}
        }
        vec![]
    }

    fn key_facet(&mut self, k: KeyEvent) -> Vec<Command> {
        let n = self.facet.as_ref().map_or(0, |f| f.items.len());
        let page = self.page_size;
        let Some(f) = self.facet.as_mut() else {
            self.popup = Popup::None;
            return vec![];
        };
        match k.code {
            KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('v') => {
                self.popup = Popup::None;
                self.facet = None;
            }
            KeyCode::Down | KeyCode::Char('j') => f.cursor = (f.cursor + 1).min(n.saturating_sub(1)),
            KeyCode::Up | KeyCode::Char('k') => f.cursor = f.cursor.saturating_sub(1),
            KeyCode::PageDown => f.cursor = (f.cursor + page).min(n.saturating_sub(1)),
            KeyCode::PageUp => f.cursor = f.cursor.saturating_sub(page),
            KeyCode::Enter | KeyCode::Char('=') => return self.apply_facet(Op::Eq),
            KeyCode::Char('!') => return self.apply_facet(Op::Ne),
            _ => {}
        }
        vec![]
    }

    fn key_detail(&mut self, k: KeyEvent) -> Vec<Command> {
        let n = self.detail_fields.len();
        match k.code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => self.popup = Popup::None,
            KeyCode::Down | KeyCode::Char('j') => {
                self.detail_cursor = (self.detail_cursor + 1).min(n.saturating_sub(1))
            }
            KeyCode::Up | KeyCode::Char('k') => self.detail_cursor = self.detail_cursor.saturating_sub(1),
            KeyCode::PageDown | KeyCode::Char(' ') => {
                self.detail_cursor = (self.detail_cursor + self.page_size / 2).min(n.saturating_sub(1))
            }
            KeyCode::PageUp => self.detail_cursor = self.detail_cursor.saturating_sub(self.page_size / 2),
            KeyCode::Home | KeyCode::Char('g') => self.detail_cursor = 0,
            KeyCode::End | KeyCode::Char('G') => self.detail_cursor = n.saturating_sub(1),
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Char('n') => self.move_row(1),
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('p') => self.move_row(-1),
            KeyCode::Char('=') => return self.filter_from_field(Op::Eq),
            KeyCode::Char('!') => return self.filter_from_field(Op::Ne),
            KeyCode::Char('v') => {
                if let Some(f) = self.detail_fields.get(self.detail_cursor) {
                    let path = f.path.clone();
                    return self.open_facet(path);
                }
            }
            KeyCode::Char('c') => {
                if let Some(f) = self.detail_fields.get(self.detail_cursor) {
                    let (path, value) = (f.path.clone(), f.value.clone());
                    let via = clipboard::copy(&value);
                    self.set_status(format!("{path} copied ({via})"), Level::Info);
                }
            }
            KeyCode::Char('y') => self.copy_row(),
            KeyCode::Char('o') => return self.filter_operation(),
            _ => {}
        }
        vec![]
    }

    fn key_logs(&mut self, k: KeyEvent) -> Vec<Command> {
        if self.current.is_none() {
            if matches!(k.code, KeyCode::Esc | KeyCode::Left) {
                self.focus = Focus::Apps;
            }
            return vec![];
        }
        let n_tabs = TabKind::ALL.len();
        let kind = self.kind();
        match k.code {
            KeyCode::Esc => {
                if self.filters.operation_id.is_some() {
                    self.filters.operation_id = None;
                    return self.refresh(false);
                }
                self.focus = Focus::Apps;
                self.show_sidebar = true;
            }
            KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(']') => {
                return self.switch_tab(self.tab + 1);
            }
            KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('[') => {
                return self.switch_tab(self.tab + n_tabs - 1);
            }
            KeyCode::Char(c @ '0'..='9') => {
                let idx = if c == '0' { 9 } else { c as usize - '1' as usize };
                if idx < n_tabs {
                    return self.switch_tab(idx);
                }
            }
            KeyCode::Down | KeyCode::Char('j') => self.move_row(1),
            KeyCode::Up | KeyCode::Char('k') => self.move_row(-1),
            KeyCode::PageDown => self.move_row(self.page_size as isize),
            KeyCode::PageUp => self.move_row(-(self.page_size as isize)),
            KeyCode::Home | KeyCode::Char('g') => self.move_row(isize::MIN / 2),
            KeyCode::End | KeyCode::Char('G') => self.move_row(isize::MAX / 2),
            KeyCode::Char('>') | KeyCode::Char('.') => self.move_col(1),
            KeyCode::Char('<') | KeyCode::Char(',') => self.move_col(-1),
            KeyCode::Char('+') => self.resize_col(4),
            KeyCode::Char('-') | KeyCode::Char('_') => self.resize_col(-4),
            KeyCode::Char('w') => {
                self.cur_mut().widths.clear();
                self.set_status("Column widths reset", Level::Info);
            }
            KeyCode::Enter => {
                if self.row_count() > 0 {
                    self.open_detail();
                } else if kind == TabKind::Kql {
                    self.input = Input::Kql;
                }
            }
            KeyCode::Char('=') => return self.filter_from_cell(Op::Eq),
            KeyCode::Char('!') => return self.filter_from_cell(Op::Ne),
            KeyCode::Char('v') => {
                let ts = self.cur();
                if let Some(name) = ts.view.names.get(ts.col_cursor).cloned() {
                    return self.open_facet(name);
                }
            }
            KeyCode::Char('F') => self.open_filters(),
            KeyCode::Char('i') if kind == TabKind::Kql => self.input = Input::Kql,
            KeyCode::Char('e') => {
                if kind == TabKind::Kql {
                    self.input = Input::Kql;
                } else {
                    let base = query::base(kind, &self.filters);
                    let q = query::rows(kind, &base, LIMITS[self.limit_idx]);
                    self.kql.set(&q);
                    self.tab = TabKind::ALL.len() - 1;
                    self.input = Input::Kql;
                    self.set_status("Query copied to the KQL editor — Ctrl+R / F5 to run", Level::Info);
                }
            }
            KeyCode::Char('/') => self.start_search(),
            KeyCode::Char('t') => return self.set_time(self.time.next_preset()),
            KeyCode::Char('T') => return self.set_time(self.time.prev_preset()),
            KeyCode::Char('d') => self.open_time_dialog(),
            KeyCode::Char('(') => return self.set_time(self.time.shift(Utc::now(), -1)),
            KeyCode::Char(')') => return self.set_time(self.time.shift(Utc::now(), 1)),
            KeyCode::Char('n') if kind != TabKind::Kql => return self.cycle_limit(),
            KeyCode::Char('s') => return self.cycle_severity(),
            KeyCode::Char('f') => return self.toggle_errors(),
            KeyCode::Char('o') => return self.filter_operation(),
            KeyCode::Char('x') => {
                if !self.filters.is_empty() {
                    self.filters = Filters::default();
                    self.search.set("");
                    self.set_status("Filters cleared", Level::Info);
                    return self.refresh(false);
                }
            }
            KeyCode::Char('r') | KeyCode::F(5) => return self.refresh(true),
            KeyCode::Char('a') => self.toggle_auto(),
            KeyCode::Char('y') => self.copy_row(),
            KeyCode::Char('Y') => {
                let q = self.cur().last_kql.clone();
                if !q.is_empty() {
                    let via = clipboard::copy(&q);
                    self.set_status(format!("Query copied to clipboard ({via})"), Level::Info);
                }
            }
            _ => {}
        }
        vec![]
    }

    // ----------------------------------------------------------------- mouse

    pub fn on_mouse(&mut self, m: MouseEvent) -> Vec<Command> {
        let (x, y) = (m.column, m.row);
        let shift = m.modifiers.contains(KeyModifiers::SHIFT);
        match m.kind {
            MouseEventKind::Down(MouseButton::Left) => self.click(x, y),
            MouseEventKind::Drag(MouseButton::Left) => {
                self.drag_to(x);
                vec![]
            }
            MouseEventKind::Up(MouseButton::Left) => self.drag_end(x),
            MouseEventKind::ScrollDown => {
                self.wheel(x, y, 3, shift);
                vec![]
            }
            MouseEventKind::ScrollUp => {
                self.wheel(x, y, -3, shift);
                vec![]
            }
            MouseEventKind::ScrollRight => {
                self.move_col(1);
                vec![]
            }
            MouseEventKind::ScrollLeft => {
                self.move_col(-1);
                vec![]
            }
            _ => vec![],
        }
    }

    fn wheel(&mut self, x: u16, y: u16, delta: isize, shift: bool) {
        let p = Position::new(x, y);
        let step = |cur: usize, n: usize| (cur as isize + delta).clamp(0, n.saturating_sub(1) as isize) as usize;
        match self.popup {
            Popup::Detail => self.detail_cursor = step(self.detail_cursor, self.detail_fields.len()),
            Popup::Facet => {
                if let Some(f) = self.facet.as_mut() {
                    f.cursor = step(f.cursor, f.items.len());
                }
            }
            Popup::Filters => self.filters_cursor = step(self.filters_cursor, self.filters.values.len()),
            Popup::Help | Popup::TimeRange => {}
            Popup::None => {
                if self.show_sidebar && self.hits.apps_panel.contains(p) {
                    self.app_cursor = step(self.app_cursor, self.visible_apps().len());
                } else if self.hits.logs_panel.contains(p) {
                    if shift {
                        self.move_col(delta.signum());
                    } else {
                        self.move_row(delta);
                    }
                }
            }
        }
    }

    fn click(&mut self, x: u16, y: u16) -> Vec<Command> {
        let p = Position::new(x, y);
        let double = self
            .last_click
            .is_some_and(|(t, ly)| t.elapsed() < DOUBLE_CLICK && ly == y);
        self.last_click = Some((Instant::now(), y));

        if self.popup != Popup::None {
            let inside = self.hits.popup.contains(p);
            let item = self
                .hits
                .popup_items
                .iter()
                .find(|(iy, _)| *iy == y)
                .map(|(_, i)| *i)
                .filter(|_| inside);
            match self.popup {
                Popup::Help => self.popup = Popup::None,
                Popup::Detail if !inside => self.popup = Popup::None,
                Popup::Detail => {
                    if let Some(i) = item {
                        self.detail_cursor = i;
                        if double {
                            return self.filter_from_field(Op::Eq);
                        }
                    }
                }
                Popup::Facet if !inside => {
                    self.popup = Popup::None;
                    self.facet = None;
                }
                Popup::Facet => {
                    if let (Some(i), Some(f)) = (item, self.facet.as_mut()) {
                        f.cursor = i;
                        return self.apply_facet(Op::Eq);
                    }
                }
                Popup::Filters if !inside => {
                    self.input = Input::None;
                    self.popup = Popup::None;
                }
                Popup::Filters => {
                    if let Some(i) = item {
                        self.filters_cursor = i;
                    }
                }
                Popup::TimeRange if !inside => {
                    self.input = Input::None;
                    self.popup = Popup::None;
                }
                Popup::TimeRange | Popup::None => {}
            }
            return vec![];
        }

        let mut cmds = Vec::new();
        match self.input {
            Input::Search => cmds = self.commit_search(),
            Input::AppFilter => self.input = Input::None,
            Input::Kql if !self.hits.kql_editor.contains(p) => self.input = Input::None,
            _ => {}
        }

        if self.show_sidebar && self.hits.apps_panel.contains(p) {
            self.focus = Focus::Apps;
            if self.hits.apps_list.contains(p) {
                let idx = self.app_list.offset() + (y - self.hits.apps_list.y) as usize;
                if let Some(Some(pos)) = self.hits.apps_items.get(idx).copied() {
                    self.app_cursor = pos;
                    cmds.extend(self.select_app());
                }
            }
            return cmds;
        }
        if !self.hits.logs_panel.contains(p) || self.current.is_none() {
            return cmds;
        }
        self.focus = Focus::Logs;
        if let Some(&(_, i)) = self.hits.tabs.iter().find(|(r, _)| r.contains(p)) {
            cmds.extend(self.switch_tab(i));
            return cmds;
        }
        if let Some(&(_, h)) = self.hits.filter_bar.iter().find(|(r, _)| r.contains(p)) {
            cmds.extend(self.filter_hit(h));
            return cmds;
        }
        if self.kind() != TabKind::Kql && self.hits.timeline.contains(p) {
            self.drag = Some(Drag::Timeline { x0: x, x1: x });
            return cmds;
        }
        if self.kind() == TabKind::Kql && self.hits.kql_editor.contains(p) {
            self.input = Input::Kql;
            return cmds;
        }
        if self.hits.table_header.contains(p) {
            for &(ci, cx, cw) in &self.hits.table_cols {
                let edge = cx + cw;
                if x + 1 >= edge && x <= edge + 1 {
                    let start_w = self.cur().col_width(ci);
                    self.drag = Some(Drag::Column { col: ci, start_x: x, start_w });
                    return cmds;
                }
            }
            if let Some(&(ci, ..)) = self.hits.table_cols.iter().find(|(_, cx, cw)| x >= *cx && x < cx + cw) {
                self.cur_mut().col_cursor = ci;
            }
            return cmds;
        }
        if self.hits.table_rows.contains(p) {
            let row = self.cur().table.offset() + (y - self.hits.table_rows.y) as usize;
            if row < self.row_count() {
                self.cur_mut().table.select(Some(row));
                if let Some(&(ci, ..)) = self.hits.table_cols.iter().find(|(_, cx, cw)| x >= *cx && x < cx + cw) {
                    self.cur_mut().col_cursor = ci;
                }
                if double {
                    self.open_detail();
                }
            }
        }
        cmds
    }

    fn drag_to(&mut self, x: u16) {
        match self.drag {
            Some(Drag::Column { col, start_x, start_w }) => {
                let w = (start_w as i32 + x as i32 - start_x as i32).clamp(3, 400) as u16;
                let ts = self.cur_mut();
                if let Some(name) = ts.view.names.get(col).cloned() {
                    ts.widths.insert(name, w);
                }
            }
            Some(Drag::Timeline { x0, .. }) => {
                let r = self.hits.timeline;
                let x1 = x.clamp(r.x, (r.x + r.width).saturating_sub(1));
                self.drag = Some(Drag::Timeline { x0, x1 });
            }
            None => {}
        }
    }

    /// Time at column `px` of the timeline.
    pub fn timeline_time(&self, px: u16) -> Option<DateTime<Utc>> {
        let (s, e) = self.cur().window?;
        let r = self.hits.timeline;
        if r.width == 0 {
            return None;
        }
        let frac = (px.saturating_sub(r.x)) as f64 / r.width as f64;
        let ms = ((e - s).num_milliseconds() as f64 * frac) as i64;
        Some(s + chrono::Duration::milliseconds(ms))
    }

    fn drag_end(&mut self, x: u16) -> Vec<Command> {
        match self.drag.take() {
            Some(Drag::Timeline { x0, x1 }) => {
                let (a, b) = (x0.min(x1), x0.max(x1));
                if a == b {
                    return vec![];
                }
                let (Some(from), Some(to)) = (self.timeline_time(a), self.timeline_time(b + 1)) else {
                    return vec![];
                };
                let spec = TimeSpec::Between(from, to);
                self.set_status(
                    format!("Zoomed to {} — ( ) move, d edit, t presets", spec.label()),
                    Level::Info,
                );
                self.set_time(spec)
            }
            Some(Drag::Column { col, start_x, .. }) => {
                if x == start_x {
                    self.cur_mut().col_cursor = col;
                }
                vec![]
            }
            None => vec![],
        }
    }
}

fn strip_comments(s: &str) -> String {
    s.lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn build_view(kind: TabKind, r: &QueryResult) -> TableView {
    let mut cols: Vec<usize> = kind
        .columns()
        .iter()
        .filter_map(|c| r.column_index(c))
        .collect();
    if cols.is_empty() {
        cols = (0..r.columns.len()).collect();
    }
    let names: Vec<String> = cols.iter().map(|&i| r.columns[i].name.clone()).collect();
    let headers: Vec<String> = names.iter().map(|n| query::header_label(n).to_string()).collect();
    let cells: Vec<Vec<String>> = r
        .rows
        .iter()
        .map(|row| {
            cols.iter()
                .map(|&i| row.get(i).map(|v| query::cell(&r.columns[i], v)).unwrap_or_default())
                .collect()
        })
        .collect();
    let widths = (0..cols.len())
        .map(|c| {
            let max = cells
                .iter()
                .take(500)
                .map(|row| row[c].chars().count())
                .max()
                .unwrap_or(0)
                .max(headers[c].chars().count());
            max.clamp(3, 60) as u16
        })
        .collect();
    TableView { cols, names, headers, cells, widths }
}
