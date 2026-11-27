//! Rendering. Every frame also records clickable regions in `app.hits`.

use crate::app::{App, Drag, FilterHit, Focus, Hits, Input, Level, Popup};
use crate::query::{LIMITS, SEVERITIES, TabKind};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Flex, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{
    Block, BorderType, Borders, Cell, Clear, HighlightSpacing, List, ListItem, Paragraph, Row,
    Sparkline, Table, Tabs, Wrap,
};

const SPINNER: &[char] = &['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
const ACCENT: Color = Color::Cyan;
const KEY: Color = Color::Yellow;
const COL_SPACING: u16 = 2;

fn border(focused: bool) -> Style {
    if focused {
        Style::new().fg(ACCENT)
    } else {
        Style::new().fg(Color::DarkGray)
    }
}

fn spinner(app: &App) -> char {
    SPINNER[app.spinner % SPINNER.len()]
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max.saturating_sub(1)).chain(['…']).collect()
    }
}

pub fn draw(f: &mut Frame, app: &mut App) {
    app.hits = Hits::default();
    let [header, body, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(0),
        Constraint::Length(1),
    ])
    .areas(f.area());
    draw_header(f, app, header);
    if app.show_sidebar {
        let w = (body.width / 4).clamp(30, 48);
        let [left, right] =
            Layout::horizontal([Constraint::Length(w), Constraint::Min(0)]).areas(body);
        draw_apps(f, app, left);
        draw_logs(f, app, right);
    } else {
        draw_logs(f, app, body);
    }
    draw_footer(f, app, footer);
    match app.popup {
        Popup::Help => draw_help(f, app),
        Popup::Detail => draw_detail(f, app),
        Popup::Facet => draw_facet(f, app),
        Popup::Filters => draw_filters_popup(f, app),
        Popup::TimeRange => draw_time_popup(f, app),
        Popup::None => {}
    }
}

fn draw_header(f: &mut Frame, app: &App, area: Rect) {
    let mut spans = vec![
        Span::styled(" az-insights ", Style::new().fg(Color::Black).bg(ACCENT).bold()),
        Span::raw(" "),
        Span::styled(
            app.user.clone().unwrap_or_else(|| "signing in…".into()),
            Style::new().fg(Color::Green),
        ),
    ];
    if app.sub_count > 0 {
        spans.push(Span::styled(
            format!("  {} subscription(s) · {} Application Insights", app.sub_count, app.apps.len()),
            Style::new().fg(Color::DarkGray),
        ));
    }
    f.render_widget(Line::from(spans), area);
    let mouse = if app.mouse_enabled { "mouse on (M)" } else { "mouse off (M)" };
    f.render_widget(
        Line::from(Span::styled(
            format!("{mouse} · times in UTC · ? help "),
            Style::new().fg(Color::DarkGray),
        ))
        .alignment(Alignment::Right),
        area,
    );
}

// --------------------------------------------------------------------- apps

fn draw_apps(f: &mut Frame, app: &mut App, area: Rect) {
    app.hits.apps_panel = area;
    let focused = app.focus == Focus::Apps;
    let vis = app.visible_apps();
    let title = if app.discovering {
        format!(" Application Insights {} ", spinner(app))
    } else {
        format!(" Application Insights ({}) ", vis.len())
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border(focused))
        .title(Span::styled(title, Style::new().bold()));
    let inner = block.inner(area);
    f.render_widget(block, area);

    let show_filter = app.input == Input::AppFilter || !app.app_filter.text.is_empty();
    let [filter_area, list_area] = Layout::vertical([
        Constraint::Length(if show_filter { 1 } else { 0 }),
        Constraint::Min(0),
    ])
    .areas(inner);
    app.hits.apps_list = list_area;
    if show_filter {
        let editing = app.input == Input::AppFilter;
        f.render_widget(
            Line::from(vec![
                Span::styled("/ ", Style::new().fg(KEY)),
                Span::styled(
                    app.app_filter.text.clone(),
                    if editing { Style::new().bold() } else { Style::new().fg(Color::Gray) },
                ),
            ]),
            filter_area,
        );
        if editing {
            let col = app.app_filter.text[..app.app_filter.cursor].chars().count() as u16;
            f.set_cursor_position((filter_area.x + 2 + col, filter_area.y));
        }
    }

    if vis.is_empty() {
        let msg = if app.discovering {
            "Discovering resources…"
        } else if app.apps.is_empty() {
            "No Application Insights found.\nPress R to reload."
        } else {
            "No match for the filter."
        };
        f.render_widget(
            Paragraph::new(msg).style(Style::new().fg(Color::DarkGray)).wrap(Wrap { trim: true }),
            list_area,
        );
        return;
    }

    let mut items = Vec::new();
    let mut map = Vec::new();
    let mut selected_item = 0;
    let mut header_before = false;
    let mut last_sub: Option<&str> = None;
    let current = app.current.as_ref().map(|c| c.id.as_str());
    for (pos, &i) in vis.iter().enumerate() {
        let a = &app.apps[i];
        let new_group = last_sub != Some(a.subscription_name.as_str());
        if new_group {
            last_sub = Some(a.subscription_name.as_str());
            items.push(ListItem::new(Line::from(Span::styled(
                format!("▾ {}", a.subscription_name),
                Style::new().fg(Color::Magenta).bold(),
            ))));
            map.push(None);
        }
        if pos == app.app_cursor {
            selected_item = items.len();
            header_before = new_group;
        }
        let marker = if current == Some(a.id.as_str()) { "● " } else { "  " };
        items.push(ListItem::new(Line::from(vec![
            Span::styled(marker, Style::new().fg(Color::Green)),
            Span::raw(a.name.clone()),
            Span::styled(format!("  {}", a.resource_group), Style::new().fg(Color::DarkGray)),
        ])));
        map.push(Some(pos));
    }
    app.hits.apps_items = map;
    let list = List::new(items).highlight_style(if focused {
        Style::new().bg(Color::DarkGray).bold()
    } else {
        Style::new().add_modifier(Modifier::BOLD)
    });
    app.app_list.select(Some(selected_item));
    // Keep the subscription header visible when its first app is selected.
    if selected_item > 0 && app.app_list.offset() == selected_item && header_before {
        *app.app_list.offset_mut() = selected_item - 1;
    }
    f.render_stateful_widget(list, list_area, &mut app.app_list);
}

// --------------------------------------------------------------------- logs

fn draw_logs(f: &mut Frame, app: &mut App, area: Rect) {
    app.hits.logs_panel = area;
    let focused = app.focus == Focus::Logs;
    let title = match &app.current {
        Some(a) => Line::from(vec![
            Span::styled(format!(" {} ", a.name), Style::new().bold()),
            Span::styled(
                format!("{} · {} · {} ", a.resource_group, a.location, a.subscription_name),
                Style::new().fg(Color::DarkGray),
            ),
        ]),
        None => Line::from(" Logs "),
    };
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(border(focused))
        .title(title);
    let inner = block.inner(area);
    f.render_widget(block, area);

    if app.current.is_none() {
        let text = Text::from(vec![
            Line::from(""),
            Line::from("Select an Application Insights resource on the left (Enter or click).").bold(),
            Line::from(""),
            Line::from("↑/↓ move · / filter · Enter open · ? help").fg(Color::DarkGray),
        ]);
        f.render_widget(Paragraph::new(text).alignment(Alignment::Center), inner);
        return;
    }

    let kind = app.kind();
    let middle = if kind == TabKind::Kql { 9 } else { 3 };
    let [tabs_area, filters_area, middle_area, table_area] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(middle),
        Constraint::Min(3),
    ])
    .areas(inner);

    draw_tabs(f, app, tabs_area);
    draw_filter_bar(f, app, filters_area);
    if kind == TabKind::Kql {
        draw_kql_editor(f, app, middle_area);
    } else {
        draw_timeline(f, app, middle_area);
    }
    draw_table(f, app, table_area);
}

fn draw_tabs(f: &mut Frame, app: &mut App, area: Rect) {
    let mut x = area.x;
    let mut titles: Vec<Line> = Vec::new();
    for (i, k) in TabKind::ALL.iter().enumerate() {
        let n = if i == 9 { 0 } else { i + 1 };
        let ts = &app.tabs[i];
        let mut spans = vec![
            Span::styled(format!("{n} "), Style::new().fg(Color::DarkGray)),
            Span::raw(k.title()),
        ];
        if ts.loading() {
            spans.push(Span::raw(format!(" {}", spinner(app))));
        } else if ts.error.is_some() {
            spans.push(Span::styled(" !", Style::new().fg(Color::Red)));
        }
        let line = Line::from(spans);
        // Tabs layout: " " + title + " " + divider
        let w = line.width() as u16 + 2;
        app.hits.tabs.push((Rect::new(x, area.y, w, 1), i));
        x += w + 1;
        titles.push(line);
    }
    f.render_widget(
        Tabs::new(titles)
            .select(app.tab)
            .highlight_style(Style::new().fg(Color::Black).bg(ACCENT).bold())
            .divider(Span::styled("│", Style::new().fg(Color::DarkGray)))
            .padding(" ", " "),
        area,
    );
}

fn key_span(k: &str) -> Span<'static> {
    Span::styled(format!("[{k}]"), Style::new().fg(KEY))
}

/// A line of spans whose groups are clickable.
struct Bar {
    spans: Vec<Span<'static>>,
    x: u16,
    y: u16,
    hits: Vec<(Rect, FilterHit)>,
}

impl Bar {
    fn push(&mut self, group: Vec<Span<'static>>, hit: Option<FilterHit>) {
        let w: u16 = group.iter().map(|s| s.width() as u16).sum();
        if let Some(h) = hit {
            self.hits.push((Rect::new(self.x, self.y, w, 1), h));
        }
        self.x += w;
        self.spans.extend(group);
    }
}

fn draw_filter_bar(f: &mut Frame, app: &mut App, area: Rect) {
    if app.input == Input::Search {
        let label = "Search (contains, any column): ";
        f.render_widget(
            Line::from(vec![
                Span::styled(label, Style::new().fg(KEY)),
                Span::styled(app.search.text.clone(), Style::new().bold()),
            ]),
            area,
        );
        let col = app.search.text[..app.search.cursor].chars().count() as u16;
        f.set_cursor_position((area.x + label.len() as u16 + col, area.y));
        return;
    }
    let kind = app.kind();
    let on = Style::new().fg(Color::Green).bold();
    let off = Style::new().fg(Color::Gray);
    let mut bar = Bar { spans: vec![], x: area.x, y: area.y, hits: vec![] };
    bar.push(
        vec![key_span("t/d"), Span::styled(format!(" {}", app.time.label()), on)],
        Some(FilterHit::Time),
    );
    bar.push(vec![Span::raw("  ")], None);
    if kind != TabKind::Kql {
        let fl = app.filters.clone();
        let search = if fl.search.is_empty() {
            Span::styled(" search", off)
        } else {
            Span::styled(format!(" \"{}\"", truncate(&fl.search, 30)), on)
        };
        bar.push(vec![key_span("/"), search], Some(FilterHit::Search));
        bar.push(vec![Span::raw("  ")], None);
        if kind.has_severity() {
            let s = match fl.min_severity {
                Some(l) => Span::styled(format!(" sev ≥ {}", SEVERITIES[l as usize]), on),
                None => Span::styled(" any severity", off),
            };
            bar.push(vec![key_span("s"), s], Some(FilterHit::Severity));
            bar.push(vec![Span::raw("  ")], None);
        }
        if kind.has_errors_filter() {
            let s = if fl.errors_only {
                Span::styled(" errors only", Style::new().fg(Color::Red).bold())
            } else {
                Span::styled(" all outcomes", off)
            };
            bar.push(vec![key_span("f"), s], Some(FilterHit::Errors));
            bar.push(vec![Span::raw("  ")], None);
        }
        bar.push(
            vec![key_span("n"), Span::styled(format!(" limit {}", LIMITS[app.limit_idx]), off)],
            Some(FilterHit::Limit),
        );
        bar.push(vec![Span::raw("  ")], None);
        if let Some(op) = &fl.operation_id {
            bar.push(
                vec![Span::styled(
                    format!("operation {} ✕", truncate(op, 14)),
                    Style::new().fg(Color::Black).bg(Color::Magenta),
                )],
                Some(FilterHit::Operation),
            );
            bar.push(vec![Span::raw(" ")], None);
        }
        for (i, v) in fl.values.iter().enumerate() {
            bar.push(
                vec![Span::styled(
                    format!("{} ✕", v.label()),
                    Style::new().fg(Color::Black).bg(Color::LightBlue),
                )],
                Some(FilterHit::Value(i)),
            );
            bar.push(vec![Span::raw(" ")], None);
        }
        if !fl.values.is_empty() || fl.operation_id.is_some() {
            bar.push(vec![Span::raw(" ")], None);
        }
    }
    let auto = if app.auto_refresh {
        Span::styled(" auto-refresh on", on)
    } else {
        Span::styled(" auto", off)
    };
    bar.push(vec![key_span("a"), auto], Some(FilterHit::Auto));
    app.hits.filter_bar = bar.hits;
    f.render_widget(Line::from(bar.spans), area);
}

fn resample(data: &[u64], width: usize) -> Vec<u64> {
    if data.is_empty() || width == 0 {
        return Vec::new();
    }
    if data.len() <= width {
        return (0..width).map(|i| data[i * data.len() / width]).collect();
    }
    (0..width)
        .map(|i| {
            let a = i * data.len() / width;
            let b = ((i + 1) * data.len() / width).max(a + 1);
            data[a..b].iter().sum()
        })
        .collect()
}

fn draw_timeline(f: &mut Frame, app: &mut App, area: Rect) {
    let [label, chart] = Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    app.hits.timeline = chart;
    let ts = app.cur();
    let dim = Style::new().fg(Color::DarkGray);
    let step = app.time.window(chrono::Utc::now()).step;
    let mut spans = vec![Span::styled("Timeline ", Style::new().bold())];
    match &ts.timeline {
        Some(data) if !data.is_empty() && data.iter().any(|&v| v > 0) => {
            let total: u64 = data.iter().sum();
            let peak = data.iter().max().copied().unwrap_or(0);
            spans.push(Span::styled(format!("bin {step} · "), dim));
            spans.push(Span::styled(
                format!("{total} item{}", if total == 1 { "" } else { "s" }),
                Style::new().fg(ACCENT).bold(),
            ));
            spans.push(Span::styled(format!(" · peak {peak}/bin"), dim));
            let bars = resample(data, chart.width as usize);
            f.render_widget(Sparkline::default().data(&bars).style(Style::new().fg(ACCENT)), chart);
        }
        Some(_) => spans.push(Span::styled("no items in this range", dim)),
        None if ts.timeline_seq != 0 => spans.push(Span::styled(spinner(app).to_string(), dim)),
        None => {}
    }
    if let Some(Drag::Timeline { x0, x1 }) = app.drag {
        let (a, b) = (x0.min(x1), x0.max(x1));
        f.buffer_mut()
            .set_style(Rect::new(a, chart.y, b - a + 1, chart.height), Style::new().bg(Color::Blue));
        if let (Some(t0), Some(t1)) = (app.timeline_time(a), app.timeline_time(b + 1)) {
            spans.push(Span::styled(
                format!("   selection {} → {}", t0.format("%m-%d %H:%M:%S"), t1.format("%H:%M:%S")),
                Style::new().fg(KEY).bold(),
            ));
        }
    } else if ts.timeline.is_some() {
        spans.push(Span::styled("   drag to zoom · ( ) move", dim));
    }
    f.render_widget(Line::from(spans), label);
}

fn kql_line(l: &str) -> Line<'static> {
    if l.trim_start().starts_with("//") {
        return Line::from(Span::styled(l.to_string(), Style::new().fg(Color::DarkGray)));
    }
    let mut spans = Vec::new();
    for (i, part) in l.split('|').enumerate() {
        if i > 0 {
            spans.push(Span::styled("|", Style::new().fg(ACCENT).bold()));
        }
        spans.push(Span::raw(part.to_string()));
    }
    Line::from(spans)
}

fn draw_kql_editor(f: &mut Frame, app: &mut App, area: Rect) {
    app.hits.kql_editor = area;
    let editing = app.input == Input::Kql;
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(if editing { Style::new().fg(KEY) } else { Style::new().fg(Color::DarkGray) })
        .title(if editing {
            " KQL — editing · Ctrl+R/F5 run · Esc done "
        } else {
            " KQL — i/e or click to edit · r run "
        });
    let inner = block.inner(area);
    f.render_widget(block, area);
    let (line, col) = app.kql.line_col();
    let (h, w) = (inner.height.max(1) as usize, inner.width.max(1) as usize);
    let (mut sr, mut sc) = (app.kql_scroll.0 as usize, app.kql_scroll.1 as usize);
    if line < sr {
        sr = line;
    } else if line >= sr + h {
        sr = line + 1 - h;
    }
    if col < sc {
        sc = col;
    } else if col >= sc + w {
        sc = col + 1 - w;
    }
    app.kql_scroll = (sr as u16, sc as u16);
    let lines: Vec<Line> = app.kql.text.split('\n').map(kql_line).collect();
    f.render_widget(Paragraph::new(lines).scroll((sr as u16, sc as u16)), inner);
    if editing {
        f.set_cursor_position((inner.x + (col - sc) as u16, inner.y + (line - sr) as u16));
    }
}

fn cell_style(name: &str, v: &str) -> Style {
    match name {
        "timestamp" => Style::new().fg(Color::Gray),
        "severityLevel" => match v {
            "Verbose" => Style::new().fg(Color::DarkGray),
            "Info" => Style::new().fg(Color::Blue),
            "Warning" => Style::new().fg(Color::Yellow),
            "Error" => Style::new().fg(Color::Red),
            "Critical" => Style::new().fg(Color::Red).bold(),
            _ => Style::new(),
        },
        "resultCode" => match v.as_bytes().first() {
            Some(b'5') => Style::new().fg(Color::Red),
            Some(b'4') => Style::new().fg(Color::Yellow),
            Some(b'2') | Some(b'3') => Style::new().fg(Color::Green),
            _ => Style::new(),
        },
        "success" => match v {
            "False" | "false" => Style::new().fg(Color::Red),
            "True" | "true" => Style::new().fg(Color::Green),
            _ => Style::new(),
        },
        "itemType" => match v {
            "request" => Style::new().fg(Color::Blue),
            "dependency" => Style::new().fg(Color::Magenta),
            "exception" => Style::new().fg(Color::Red),
            "customEvent" => Style::new().fg(Color::Cyan),
            "pageView" => Style::new().fg(Color::Green),
            "availabilityResult" => Style::new().fg(Color::Yellow),
            _ => Style::new().fg(Color::Gray),
        },
        "type" | "cloud_RoleName" => Style::new().fg(Color::Gray),
        _ => Style::new(),
    }
}

fn fmt_elapsed(d: std::time::Duration) -> String {
    if d.as_millis() < 1000 {
        format!("{} ms", d.as_millis())
    } else {
        format!("{:.1} s", d.as_secs_f64())
    }
}

fn draw_table(f: &mut Frame, app: &mut App, area: Rect) {
    let kind = app.kind();
    let limit = LIMITS[app.limit_idx];
    let loading_char = spinner(app);
    app.page_size = (area.height as usize).saturating_sub(3).max(1);
    let tab = app.tab;
    let ts = &mut app.tabs[tab];

    let mut left = vec![Span::raw(" ")];
    if let Some(r) = &ts.result {
        let n = r.rows.len();
        let pos = ts.table.selected().map(|s| s + 1).unwrap_or(0);
        left.push(Span::styled(format!("{pos}/{n} rows"), Style::new().bold()));
        if kind != TabKind::Kql && n == limit {
            left.push(Span::styled(" (limit reached — n raises it)", Style::new().fg(Color::Yellow)));
        }
        if let Some(e) = ts.elapsed {
            left.push(Span::styled(format!(" · {}", fmt_elapsed(e)), Style::new().fg(Color::DarkGray)));
        }
        left.push(Span::raw(" "));
    }
    if ts.rows_seq != 0 {
        left.push(Span::styled(format!("{loading_char} querying… "), Style::new().fg(ACCENT)));
    }
    let ncols = ts.view.names.len();
    let has_rows = ts.result.as_ref().is_some_and(|r| !r.rows.is_empty());
    let right = if has_rows {
        format!(" column {}/{} · </> select · +/- width · drag header edge ", ts.col_cursor + 1, ncols)
    } else {
        String::new()
    };
    let block = Block::new()
        .borders(Borders::TOP)
        .border_style(Style::new().fg(Color::DarkGray))
        .title(Line::from(left))
        .title(Line::from(Span::styled(right, Style::new().fg(Color::DarkGray))).alignment(Alignment::Right));
    let inner = block.inner(area);
    f.render_widget(block, area);

    if let Some(e) = &ts.error {
        f.render_widget(
            Paragraph::new(e.as_str()).style(Style::new().fg(Color::Red)).wrap(Wrap { trim: false }),
            inner,
        );
        return;
    }
    let Some(r) = &ts.result else {
        if ts.rows_seq == 0 && kind == TabKind::Kql {
            f.render_widget(
                Paragraph::new("Write a query and press Ctrl+R / F5 to run it.").fg(Color::DarkGray),
                inner,
            );
        }
        return;
    };
    if r.rows.is_empty() {
        f.render_widget(
            Paragraph::new("No results for the current filters and time range.").fg(Color::DarkGray),
            inner,
        );
        return;
    }

    // Horizontal layout (computed here so mouse hit-testing matches exactly).
    let avail = inner.width.saturating_sub(1); // highlight symbol column
    ts.col_cursor = ts.col_cursor.min(ncols - 1);
    if ts.col_cursor < ts.col_offset {
        ts.col_offset = ts.col_cursor;
    }
    while ts.col_offset < ts.col_cursor {
        let span: u16 = (ts.col_offset..=ts.col_cursor)
            .map(|i| ts.col_width(i) + COL_SPACING)
            .sum::<u16>()
            - COL_SPACING;
        if span <= avail {
            break;
        }
        ts.col_offset += 1;
    }
    let mut visible: Vec<(usize, u16, u16)> = Vec::new();
    let mut x = 0u16;
    for i in ts.col_offset..ncols {
        if x >= avail {
            break;
        }
        let w = ts.col_width(i).min(avail - x);
        visible.push((i, x, w));
        x = x.saturating_add(w + COL_SPACING);
    }
    if let Some(last) = visible.last_mut().filter(|l| l.0 == ncols - 1) {
        last.2 = avail - last.1;
    }
    let x0 = inner.x + 1;
    app.hits.table_cols = visible.iter().map(|&(i, x, w)| (i, x0 + x, w)).collect();
    app.hits.table_header = Rect::new(inner.x, inner.y, inner.width, 1);
    app.hits.table_rows = Rect::new(inner.x, inner.y + 1, inner.width, inner.height.saturating_sub(1));

    let cursor = ts.col_cursor;
    let widths: Vec<Constraint> = visible.iter().map(|&(_, _, w)| Constraint::Length(w)).collect();
    let header = Row::new(visible.iter().map(|&(i, _, _)| {
        let style = if i == cursor {
            Style::new().fg(KEY).bold().add_modifier(Modifier::UNDERLINED)
        } else {
            Style::new().fg(ACCENT).bold()
        };
        Cell::from(ts.view.headers[i].as_str()).style(style)
    }));
    let names = &ts.view.names;
    let rows = ts.view.cells.iter().map(|row| {
        Row::new(visible.iter().map(|&(i, _, _)| {
            let v = row[i].as_str();
            Cell::from(v).style(cell_style(&names[i], v))
        }))
    });
    let table = Table::new(rows, widths)
        .header(header)
        .column_spacing(COL_SPACING)
        .flex(Flex::Start)
        .row_highlight_style(Style::new().bg(Color::DarkGray).add_modifier(Modifier::BOLD))
        .cell_highlight_style(Style::new().fg(Color::Black).bg(ACCENT))
        .highlight_symbol("▌")
        .highlight_spacing(HighlightSpacing::Always);
    ts.table.select_column(visible.iter().position(|&(i, _, _)| i == cursor));
    f.render_stateful_widget(table, inner, &mut ts.table);
}

// --------------------------------------------------------------------- footer & popups

fn draw_footer(f: &mut Frame, app: &App, area: Rect) {
    let hints: &[(&str, &str)] = match (app.input, app.popup, app.focus) {
        (Input::AppFilter, ..) => &[("Enter", "apply"), ("Esc", "clear"), ("↑↓", "move")],
        (Input::Search, ..) => &[("Enter", "apply"), ("Esc", "cancel")],
        (Input::Kql, ..) => &[("Ctrl+R/F5", "run"), ("Esc", "leave editor"), ("Ctrl+L", "clear")],
        (Input::TimeRange, ..) => &[("Enter", "apply"), ("↑↓", "presets"), ("Esc", "cancel")],
        (Input::FilterAdd, ..) => &[("Enter", "add"), ("Esc", "cancel")],
        (_, Popup::Detail, _) => &[("↑↓", "field"), ("←→", "row"), ("=", "filter"), ("!", "exclude"), ("v", "values"), ("c", "copy value"), ("o", "operation"), ("Esc", "close")],
        (_, Popup::Facet, _) => &[("↑↓", "move"), ("Enter/click", "include"), ("!", "exclude"), ("Esc", "close")],
        (_, Popup::Filters, _) => &[("a", "add"), ("d", "remove"), ("!", "negate"), ("x", "clear"), ("Esc", "close")],
        (_, Popup::Help, _) => &[("any key", "close")],
        (_, _, Focus::Apps) => &[("↑↓", "move"), ("Enter", "open"), ("/", "filter"), ("R", "reload"), ("Tab", "logs"), ("q", "quit")],
        (_, _, Focus::Logs) => &[("←→", "tab"), ("↑↓", "row"), ("<>", "column"), ("Enter", "details"), ("=/!", "filter cell"), ("v", "values"), ("F", "filters"), ("d", "time"), ("o", "operation"), ("?", "help")],
    };
    let mut spans = Vec::new();
    if app.is_busy() {
        spans.push(Span::styled(format!(" {} ", spinner(app)), Style::new().fg(ACCENT)));
    } else {
        spans.push(Span::raw(" "));
    }
    for (k, d) in hints {
        spans.push(Span::styled(*k, Style::new().fg(KEY)));
        spans.push(Span::styled(format!(" {d}  "), Style::new().fg(Color::Gray)));
    }
    f.render_widget(Line::from(spans), area);
    if let Some((msg, level)) = app.status_text() {
        let style = match level {
            Level::Info => Style::new().fg(Color::Green),
            Level::Warn => Style::new().fg(Color::Yellow),
            Level::Error => Style::new().fg(Color::Red).bold(),
        };
        let max = (area.width as usize / 2).max(20);
        f.render_widget(
            Line::from(Span::styled(format!("{} ", truncate(msg, max)), style)).alignment(Alignment::Right),
            area,
        );
    }
}

fn centered(area: Rect, pw: u16, ph: u16) -> Rect {
    let w = area.width * pw / 100;
    let h = area.height * ph / 100;
    Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h)
}

fn centered_fixed(area: Rect, w: u16, h: u16) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h)
}

fn popup_block(title: String, hints: &str) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(ACCENT))
        .title(Span::styled(title, Style::new().bold()))
        .title_bottom(Line::from(format!(" {hints} ")).fg(Color::DarkGray))
}

/// Split `s` into chunks of at most `w` chars.
fn wrap_chars(s: &str, w: usize) -> Vec<String> {
    let w = w.max(1);
    let chars: Vec<char> = s.chars().collect();
    if chars.is_empty() {
        return vec![String::new()];
    }
    chars.chunks(w).map(|c| c.iter().collect()).collect()
}

fn draw_detail(f: &mut Frame, app: &mut App) {
    let area = centered(f.area(), 90, 85);
    app.hits.popup = area;
    let (n, sel) = {
        let ts = &app.tabs[app.tab];
        (ts.result.as_ref().map_or(0, |r| r.rows.len()), ts.table.selected().unwrap_or(0))
    };
    let title = format!(" Row {}/{} · {} fields ", sel + 1, n, app.detail_fields.len());
    let block = popup_block(
        title,
        "↑↓ field · ←→ row · = filter · ! exclude · v values · c copy value · y copy row · o operation · Esc close",
    );
    let inner = block.inner(area);
    f.render_widget(Clear, area);
    f.render_widget(block, area);

    let kw = app.detail_fields.iter().map(|fl| fl.path.chars().count()).max().unwrap_or(0).min(34);
    let vw = (inner.width as usize).saturating_sub(kw + 4).max(10);
    let mut lines: Vec<(Line, usize)> = Vec::new();
    let mut starts = Vec::new();
    for (fi, fl) in app.detail_fields.iter().enumerate() {
        starts.push(lines.len());
        let selected = fi == app.detail_cursor;
        let key_style = match (selected, fl.filter.is_some()) {
            (true, _) => Style::new().fg(Color::Black).bg(ACCENT).bold(),
            (false, true) => Style::new().fg(ACCENT).bold(),
            (false, false) => Style::new().fg(Color::Gray),
        };
        let marker = if selected { "▶ " } else { "  " };
        let mut first = true;
        for raw in fl.value.split('\n') {
            for chunk in wrap_chars(raw, vw) {
                let key = if first { truncate(&fl.path, kw) } else { String::new() };
                let vstyle = if first { cell_style(&fl.path, &chunk) } else { Style::new() };
                lines.push((
                    Line::from(vec![
                        Span::styled(marker, Style::new().fg(KEY)),
                        Span::styled(format!("{key:<kw$}"), if first { key_style } else { Style::new() }),
                        Span::raw("  "),
                        Span::styled(chunk, vstyle),
                    ]),
                    fi,
                ));
                first = false;
            }
        }
    }
    // Keep the selected field visible.
    let h = inner.height as usize;
    let mut scroll = app.detail_scroll as usize;
    if let Some(&start) = starts.get(app.detail_cursor) {
        let end = starts.get(app.detail_cursor + 1).copied().unwrap_or(lines.len()).saturating_sub(1);
        if start < scroll {
            scroll = start;
        } else if end >= scroll + h {
            scroll = start.max((end + 1).saturating_sub(h));
        }
    }
    app.detail_scroll = scroll as u16;
    let visible: Vec<Line> = lines
        .iter()
        .skip(scroll)
        .take(h)
        .enumerate()
        .map(|(j, (l, fi))| {
            app.hits.popup_items.push((inner.y + j as u16, *fi));
            l.clone()
        })
        .collect();
    f.render_widget(Paragraph::new(visible), inner);
}

fn draw_facet(f: &mut Frame, app: &mut App) {
    let area = centered(f.area(), 70, 75);
    app.hits.popup = area;
    let spin = spinner(app);
    let Some(facet) = app.facet.as_ref() else {
        return;
    };
    let title = format!(
        " Top values of {}{} ",
        facet.column,
        if facet.local { " (loaded rows only)" } else { " (current filters & time range)" }
    );
    let block = popup_block(title, "↑↓ move · Enter/click include · ! exclude · Esc close");
    let inner = block.inner(area);
    f.render_widget(Clear, area);
    f.render_widget(block, area);
    if facet.loading {
        f.render_widget(Paragraph::new(format!("{spin} counting values…")).fg(Color::DarkGray), inner);
        return;
    }
    if let Some(e) = &facet.error {
        f.render_widget(Paragraph::new(e.as_str()).fg(Color::Red).wrap(Wrap { trim: false }), inner);
        return;
    }
    if facet.items.is_empty() {
        f.render_widget(Paragraph::new("No values.").fg(Color::DarkGray), inner);
        return;
    }
    let max = facet.items.iter().map(|(_, n)| *n).max().unwrap_or(1).max(1);
    let total: u64 = facet.items.iter().map(|(_, n)| *n).sum();
    let h = inner.height as usize;
    let offset = facet.cursor.saturating_sub(h.saturating_sub(1));
    let vw = (inner.width as usize).saturating_sub(40).max(10);
    let mut lines = Vec::new();
    for (j, (i, (v, n))) in facet.items.iter().enumerate().skip(offset).take(h).enumerate() {
        let selected = i == facet.cursor;
        let bar_len = ((*n as f64 / max as f64) * 16.0).ceil() as usize;
        let pct = *n as f64 * 100.0 / total.max(1) as f64;
        let value = if v.is_empty() {
            Span::styled("(empty)", Style::new().fg(Color::DarkGray).italic())
        } else {
            Span::raw(truncate(&v.replace('\n', " "), vw))
        };
        let line = Line::from(vec![
            Span::styled(if selected { "▶ " } else { "  " }, Style::new().fg(KEY)),
            Span::styled(format!("{n:>9} "), Style::new().bold()),
            Span::styled(format!("{pct:>5.1}% "), Style::new().fg(Color::DarkGray)),
            Span::styled(format!("{:<16} ", "█".repeat(bar_len)), Style::new().fg(ACCENT)),
            value,
        ]);
        lines.push(if selected { line.style(Style::new().bg(Color::DarkGray)) } else { line });
        app.hits.popup_items.push((inner.y + j as u16, i));
    }
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_filters_popup(f: &mut Frame, app: &mut App) {
    let area = centered_fixed(f.area(), 90, 18);
    app.hits.popup = area;
    let block = popup_block(
        format!(" Value filters ({}) ", app.filters.values.len()),
        "a add · d remove · ! negate · x clear all · Esc close",
    );
    let inner = block.inner(area);
    f.render_widget(Clear, area);
    f.render_widget(block, area);
    let [list_area, input_area] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(5)]).areas(inner);
    let mut lines = Vec::new();
    if app.filters.values.is_empty() {
        lines.push(Line::from(Span::styled("  No value filters.", Style::new().fg(Color::DarkGray))));
    }
    for (i, v) in app.filters.values.iter().enumerate().take(list_area.height as usize) {
        let selected = i == app.filters_cursor && app.input != Input::FilterAdd;
        let line = Line::from(vec![
            Span::styled(if selected { "▶ " } else { "  " }, Style::new().fg(KEY)),
            Span::raw(v.label()),
            Span::styled(format!("    {}", v.kql()), Style::new().fg(Color::DarkGray)),
        ]);
        lines.push(if selected { line.style(Style::new().bg(Color::DarkGray)) } else { line });
        app.hits.popup_items.push((list_area.y + i as u16, i));
    }
    f.render_widget(Paragraph::new(lines), list_area);

    let dim = Style::new().fg(Color::DarkGray);
    let mut help = vec![
        Line::from(Span::styled("─".repeat(input_area.width as usize), dim)),
    ];
    if app.input == Input::FilterAdd {
        let label = "Add filter: ";
        help.push(Line::from(vec![
            Span::styled(label, Style::new().fg(KEY)),
            Span::styled(app.filter_input.text.clone(), Style::new().bold()),
        ]));
        let col = app.filter_input.text[..app.filter_input.cursor].chars().count() as u16;
        f.set_cursor_position((input_area.x + label.len() as u16 + col, input_area.y + 1));
    } else {
        help.push(Line::from(vec![Span::styled("[a]", Style::new().fg(KEY)), Span::raw(" add a filter")]));
    }
    match &app.filter_error {
        Some(e) => help.push(Line::from(Span::styled(e.clone(), Style::new().fg(Color::Red)))),
        None => help.push(Line::from("")),
    }
    help.push(Line::from(Span::styled(
        "Syntax: column op value · ops: == != contains !contains > >= < <= (numbers)",
        dim,
    )));
    help.push(Line::from(Span::styled(
        "e.g. cloud_RoleName == api · resultCode != 200 · duration > 1000 · customDimensions.HTTP_METHOD == GET",
        dim,
    )));
    f.render_widget(Paragraph::new(help), input_area);
}

fn draw_time_popup(f: &mut Frame, app: &mut App) {
    let area = centered_fixed(f.area(), 76, 18);
    app.hits.popup = area;
    let block = popup_block(" Time range (UTC) ".into(), "Enter apply · ↑↓ presets · Esc cancel");
    let inner = block.inner(area);
    f.render_widget(Clear, area);
    f.render_widget(block, area);
    let dim = Style::new().fg(Color::DarkGray);
    let ex = |a: &str, b: &str| {
        Line::from(vec![Span::styled(format!("   {a:<34}"), Style::new().fg(ACCENT)), Span::styled(b.to_string(), dim)])
    };
    let lines = vec![
        Line::from(vec![Span::styled("Current: ", dim), Span::raw(app.time.label())]),
        Line::from(""),
        Line::from(vec![
            Span::styled("> ", Style::new().fg(KEY).bold()),
            Span::styled(app.time_input.text.clone(), Style::new().bold()),
        ]),
        match &app.time_error {
            Some(e) => Line::from(Span::styled(format!("  {e}"), Style::new().fg(Color::Red))),
            None => Line::from(""),
        },
        Line::from(Span::styled("Examples", Style::new().bold())),
        ex("45m · 6h · 2d", "last duration"),
        ex("2026-11-26 14:00 .. 2026-11-26 15:30", "absolute range"),
        ex("2026-11-26 14:00 .. 15:30", "end on the same day"),
        ex("14:00 +30m", "start + duration"),
        ex("yesterday 09:00 .. 18:00", "today / yesterday"),
        ex("-3h .. -1h", "relative to now"),
        ex("10:00", "from 10:00 until now"),
        Line::from(""),
        Line::from(Span::styled(
            "Tip: drag on the timeline to zoom · ( ) move the window · = on a timestamp: ±5 min",
            dim,
        )),
    ];
    let col = app.time_input.text[..app.time_input.cursor].chars().count() as u16;
    f.set_cursor_position((inner.x + 2 + col, inner.y + 2));
    f.render_widget(Paragraph::new(lines), inner);
}

fn draw_help(f: &mut Frame, app: &mut App) {
    let area = centered(f.area(), 80, 92);
    app.hits.popup = area;
    let section = |t: &str| Line::from(Span::styled(t.to_string(), Style::new().fg(Color::Magenta).bold()));
    let row = |k: &str, d: &str| {
        Line::from(vec![Span::styled(format!("  {k:<20}"), Style::new().fg(KEY)), Span::raw(d.to_string())])
    };
    let left = vec![
        section("General"),
        row("Tab", "switch focus resources ↔ logs"),
        row("z", "hide/show the resource sidebar"),
        row("M", "toggle mouse (off = native text selection)"),
        row("? / q / Ctrl+C", "help / quit"),
        Line::from(""),
        section("Resources (left)"),
        row("↑↓ j k g G", "move"),
        row("Enter / → / click", "open the Application Insights"),
        row("/", "filter by name, resource group, subscription"),
        row("R", "reload the list"),
        Line::from(""),
        section("Navigation (right)"),
        row("← → h l [ ] 1…0", "change table (0 = KQL)"),
        row("↑↓ j k PgUp PgDn", "select row (wheel too)"),
        row("< > , . / Shift+wheel", "select column"),
        row("+ / - / w", "widen / narrow column / reset widths"),
        row("drag header edge", "resize column with the mouse"),
        row("Enter / double-click", "row details"),
        row("o", "operation: all telemetry of the same"),
        row("", "operation_Id (request + deps + traces…)"),
        row("Esc", "leave the operation view"),
        row("r / F5 · a", "refresh · auto-refresh (15 s)"),
        row("y / Y", "copy row JSON / copy query"),
        row("e", "open the query in the KQL editor"),
    ];
    let right = vec![
        section("Time"),
        row("t / T", "next / previous preset"),
        row("d", "custom range (absolute or relative)"),
        row("( / )", "move the window earlier / later"),
        row("drag on timeline", "zoom on the selected interval"),
        row("= on a timestamp", "±5 minutes around that row"),
        Line::from(""),
        section("Filters"),
        row("/", "full-text search (any column)"),
        row("s · f · n", "severity · errors only · row limit"),
        row("= / !", "keep / exclude the selected cell value"),
        row("v", "top values of the column → pick one"),
        row("F", "manage value filters (add/remove/negate)"),
        row("click a chip ✕", "remove that filter"),
        row("x", "clear all filters"),
        Line::from(""),
        section("Row details"),
        row("↑↓ · ←→", "select field · previous/next row"),
        row("= / ! / v", "filter on the field / exclude / values"),
        row("c / y", "copy field value / copy row"),
        Line::from(""),
        section("KQL editor"),
        row("i / e / click", "edit · Ctrl+R / F5 run · Esc stop"),
    ];
    let block = popup_block(" Help ".into(), "any key closes");
    let inner = block.inner(area);
    f.render_widget(Clear, area);
    f.render_widget(block, area);
    let [l, r] = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)]).areas(inner);
    f.render_widget(Paragraph::new(left), l);
    f.render_widget(Paragraph::new(right), r);
}
