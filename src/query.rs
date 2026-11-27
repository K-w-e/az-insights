//! KQL generation for the built-in views and value formatting helpers.

use crate::model::{Column, QueryResult};
use crate::timerange::Window;
use serde_json::Value;

pub const LIMITS: &[usize] = &[50, 100, 200, 500, 1000, 5000];
pub const DEFAULT_LIMIT: usize = 2;

pub const SEVERITIES: &[&str] = &["Verbose", "Information", "Warning", "Error", "Critical"];

const UNION_TABLES: &str =
    "requests, dependencies, traces, exceptions, customEvents, pageViews, availabilityResults";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabKind {
    All,
    Requests,
    Traces,
    Exceptions,
    Dependencies,
    Events,
    PageViews,
    Availability,
    Metrics,
    Kql,
}

impl TabKind {
    pub const ALL: [TabKind; 10] = [
        TabKind::All,
        TabKind::Requests,
        TabKind::Traces,
        TabKind::Exceptions,
        TabKind::Dependencies,
        TabKind::Events,
        TabKind::PageViews,
        TabKind::Availability,
        TabKind::Metrics,
        TabKind::Kql,
    ];

    pub fn title(self) -> &'static str {
        match self {
            TabKind::All => "All",
            TabKind::Requests => "Requests",
            TabKind::Traces => "Traces",
            TabKind::Exceptions => "Exceptions",
            TabKind::Dependencies => "Dependencies",
            TabKind::Events => "Events",
            TabKind::PageViews => "Page views",
            TabKind::Availability => "Availability",
            TabKind::Metrics => "Metrics",
            TabKind::Kql => "KQL",
        }
    }

    pub fn table(self) -> Option<&'static str> {
        match self {
            TabKind::All | TabKind::Kql => None,
            TabKind::Requests => Some("requests"),
            TabKind::Traces => Some("traces"),
            TabKind::Exceptions => Some("exceptions"),
            TabKind::Dependencies => Some("dependencies"),
            TabKind::Events => Some("customEvents"),
            TabKind::PageViews => Some("pageViews"),
            TabKind::Availability => Some("availabilityResults"),
            TabKind::Metrics => Some("customMetrics"),
        }
    }

    /// Columns shown in the grid (all columns remain visible in the detail view).
    pub fn columns(self) -> &'static [&'static str] {
        match self {
            TabKind::All => &["timestamp", "itemType", "severityLevel", "cloud_RoleName", "details"],
            TabKind::Requests => &["timestamp", "resultCode", "duration", "name", "cloud_RoleName", "url"],
            TabKind::Traces => &["timestamp", "severityLevel", "cloud_RoleName", "message"],
            TabKind::Exceptions => &["timestamp", "cloud_RoleName", "type", "outerMessage", "operation_Name"],
            TabKind::Dependencies => &["timestamp", "type", "resultCode", "duration", "target", "name"],
            TabKind::Events => &["timestamp", "name", "cloud_RoleName", "operation_Name"],
            TabKind::PageViews => &["timestamp", "duration", "name", "url", "client_Browser"],
            TabKind::Availability => &["timestamp", "success", "duration", "location", "name", "message"],
            TabKind::Metrics => &["timestamp", "name", "value", "valueCount", "cloud_RoleName"],
            TabKind::Kql => &[],
        }
    }

    pub fn has_severity(self) -> bool {
        matches!(self, TabKind::All | TabKind::Traces | TabKind::Exceptions)
    }

    pub fn has_errors_filter(self) -> bool {
        matches!(
            self,
            TabKind::All
                | TabKind::Requests
                | TabKind::Traces
                | TabKind::Dependencies
                | TabKind::Availability
        )
    }
}

#[derive(Debug, Clone, Default)]
pub struct Filters {
    pub search: String,
    pub min_severity: Option<u8>,
    pub errors_only: bool,
    pub operation_id: Option<String>,
    pub values: Vec<ValueFilter>,
}

impl Filters {
    pub fn is_empty(&self) -> bool {
        self.search.is_empty()
            && self.min_severity.is_none()
            && !self.errors_only
            && self.operation_id.is_none()
            && self.values.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Contains,
    NotContains,
    Gt,
    Ge,
    Lt,
    Le,
}

impl Op {
    /// Longest symbols first so that parsing is unambiguous.
    const PARSE: [(&'static str, Op); 10] = [
        ("!contains", Op::NotContains),
        ("contains", Op::Contains),
        ("==", Op::Eq),
        ("!=", Op::Ne),
        (">=", Op::Ge),
        ("<=", Op::Le),
        (">", Op::Gt),
        ("<", Op::Lt),
        ("=", Op::Eq),
        ("~", Op::Contains),
    ];

    pub fn symbol(self) -> &'static str {
        match self {
            Op::Eq => "==",
            Op::Ne => "!=",
            Op::Contains => "contains",
            Op::NotContains => "!contains",
            Op::Gt => ">",
            Op::Ge => ">=",
            Op::Lt => "<",
            Op::Le => "<=",
        }
    }

    pub fn negate(self) -> Op {
        match self {
            Op::Eq => Op::Ne,
            Op::Ne => Op::Eq,
            Op::Contains => Op::NotContains,
            Op::NotContains => Op::Contains,
            Op::Gt => Op::Le,
            Op::Le => Op::Gt,
            Op::Lt => Op::Ge,
            Op::Ge => Op::Lt,
        }
    }

    fn numeric(self) -> bool {
        matches!(self, Op::Gt | Op::Ge | Op::Lt | Op::Le)
    }
}

/// `column op value`; `column` may address a key of a dynamic column
/// (`customDimensions.HTTP_METHOD`). Missing columns never cause errors.
#[derive(Debug, Clone, PartialEq)]
pub struct ValueFilter {
    pub column: String,
    pub op: Op,
    pub value: String,
}

/// Untyped column access that tolerates tables lacking the column.
fn column_raw(col: &str) -> String {
    match col.split_once('.') {
        Some((c, key)) => format!("column_ifexists({}, dynamic(null))[{}]", kql_str(c), kql_str(key)),
        None => format!("column_ifexists({}, \"\")", kql_str(col)),
    }
}

pub fn column_expr(col: &str) -> String {
    format!("tostring({})", column_raw(col))
}

impl ValueFilter {
    pub fn new(column: &str, op: Op, value: &str) -> Self {
        Self { column: column.to_string(), op, value: value.to_string() }
    }

    pub fn kql(&self) -> String {
        let v = kql_str(&self.value);
        match self.op {
            Op::Eq => format!("{} =~ {v}", column_expr(&self.column)),
            Op::Ne => format!("{} !~ {v}", column_expr(&self.column)),
            Op::Contains => format!("{} contains {v}", column_expr(&self.column)),
            Op::NotContains => format!("{} !contains {v}", column_expr(&self.column)),
            op => format!("todouble({}) {} {}", column_raw(&self.column), op.symbol(), self.value.trim()),
        }
    }

    pub fn label(&self) -> String {
        let mut v: String = self.value.chars().take(40).collect();
        if self.value.chars().count() > 40 {
            v.push('…');
        }
        let col = match self.column.split_once('.') {
            Some((c, k)) => format!("{}.{k}", header_label(c)),
            None => header_label(&self.column).to_string(),
        };
        format!("{col} {} {}", self.op.symbol(), if v.is_empty() { "\"\"".into() } else { v })
    }

    /// Parse `column op value`, e.g. `cloud_RoleName == api`, `duration > 1000`.
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let (col, rest) = s
            .split_once(char::is_whitespace)
            .map(|(c, r)| (c, r.trim_start()))
            .unwrap_or((s, ""));
        if col.is_empty() {
            return Err("expected: column op value".into());
        }
        let (sym, op) = Op::PARSE
            .iter()
            .find(|(sym, _)| rest.starts_with(sym))
            .copied()
            .ok_or("operator must be one of == != contains !contains > >= < <=")?;
        let raw = rest[sym.len()..].trim();
        let value = raw
            .strip_prefix('"')
            .and_then(|r| r.strip_suffix('"'))
            .unwrap_or(raw)
            .to_string();
        if op.numeric() && value.parse::<f64>().is_err() {
            return Err(format!("'{value}' is not a number (required by {sym})"));
        }
        Ok(Self { column: col.to_string(), op, value })
    }
}

/// Quote a string as a KQL literal.
pub fn kql_str(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Source table plus `where` clauses (no ordering/limit).
pub fn base(kind: TabKind, f: &Filters) -> String {
    let mut q = match kind.table() {
        Some(t) => t.to_string(),
        None => format!("union {UNION_TABLES}"),
    };
    if let Some(op) = &f.operation_id {
        q += &format!("\n| where operation_Id == {}", kql_str(op));
    }
    if let (true, Some(s)) = (kind.has_severity(), f.min_severity) {
        if kind == TabKind::All {
            q += &format!(
                "\n| where itemType !in (\"trace\", \"exception\") or severityLevel >= {s}"
            );
        } else {
            q += &format!("\n| where severityLevel >= {s}");
        }
    }
    if f.errors_only && kind.has_errors_filter() {
        q += match kind {
            TabKind::Traces => "\n| where severityLevel >= 3",
            TabKind::All => {
                "\n| where tostring(success) =~ \"false\" or itemType == \"exception\" or severityLevel >= 3"
            }
            _ => "\n| where tostring(success) =~ \"false\"",
        };
    }
    for v in &f.values {
        q += &format!("\n| where {}", v.kql());
    }
    let s = f.search.trim();
    if !s.is_empty() {
        q += &format!("\n| where * contains {}", kql_str(s));
    }
    q
}

pub fn rows(kind: TabKind, base: &str, limit: usize) -> String {
    let mut q = base.to_string();
    if kind == TabKind::All {
        q += "\n| extend details = case(\
            itemType == \"trace\", message, \
            itemType == \"exception\", strcat(type, \": \", coalesce(outerMessage, innermostMessage)), \
            itemType == \"request\", strcat(resultCode, \" \", name), \
            itemType == \"dependency\", strcat(type, \" \", target, \" | \", name, \" -> \", resultCode), \
            itemType == \"availabilityResult\", strcat(name, \" @ \", location, iff(tostring(success) =~ \"false\", \" FAILED\", \"\")), \
            name)";
    }
    q += &format!("\n| order by timestamp desc\n| take {limit}");
    q
}

pub fn timeline(base: &str, w: &Window) -> String {
    format!(
        "{base}\n| make-series n = count() default = 0 on timestamp from {} to {} step {}",
        w.from_kql, w.to_kql, w.step
    )
}

/// Most frequent values of `column` for the current filters.
pub fn facet(base: &str, column: &str) -> String {
    format!(
        "{base}\n| summarize n = count() by value = {}\n| top 50 by n desc",
        column_expr(column)
    )
}

/// Extract bin counts from a `make-series` result (dynamic values arrive as JSON strings).
pub fn parse_timeline(r: &QueryResult) -> Vec<u64> {
    let Some(i) = r.column_index("n") else {
        return Vec::new();
    };
    let Some(v) = r.rows.first().and_then(|row| row.get(i)) else {
        return Vec::new();
    };
    let arr = match v {
        Value::String(s) => serde_json::from_str::<Value>(s).unwrap_or(Value::Null),
        other => other.clone(),
    };
    arr.as_array()
        .map(|a| a.iter().map(|x| x.as_f64().unwrap_or(0.0).max(0.0) as u64).collect())
        .unwrap_or_default()
}

pub fn severity_label(level: i64) -> &'static str {
    match level {
        0 => "Verbose",
        1 => "Info",
        2 => "Warning",
        3 => "Error",
        4 => "Critical",
        _ => "?",
    }
}

pub fn header_label(name: &str) -> &str {
    match name {
        "severityLevel" => "severity",
        "cloud_RoleName" => "role",
        "operation_Name" => "operation",
        "resultCode" => "code",
        "itemType" => "type",
        "client_Browser" => "browser",
        other => other,
    }
}

fn format_timestamp(s: &str) -> String {
    // 2026-11-26T14:04:27.925364Z -> 2026-11-26 14:04:27.925
    if s.len() >= 19 && s.is_char_boundary(19) && s.as_bytes().get(10) == Some(&b'T') {
        let end = if s.len() >= 23 && s.as_bytes()[19] == b'.' { 23 } else { 19 };
        if s.is_char_boundary(end) {
            return format!("{} {}", &s[..10], &s[11..end]);
        }
    }
    s.to_string()
}

pub fn format_duration_ms(ms: f64) -> String {
    if ms >= 60_000.0 {
        format!("{:.1} min", ms / 60_000.0)
    } else if ms >= 1000.0 {
        format!("{:.2} s", ms / 1000.0)
    } else {
        format!("{ms:.1} ms")
    }
}

/// Single-line text for a grid cell.
pub fn cell(col: &Column, v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) if col.kind == "datetime" || col.name == "timestamp" => format_timestamp(s),
        Value::String(s) => one_line(s),
        Value::Number(n) => match col.name.as_str() {
            "severityLevel" => severity_label(n.as_i64().unwrap_or(-1)).to_string(),
            "duration" => format_duration_ms(n.as_f64().unwrap_or(0.0)),
            _ => n.to_string(),
        },
        Value::Bool(b) => b.to_string(),
        other => one_line(&other.to_string()),
    }
}

fn one_line(s: &str) -> String {
    let mut out = String::with_capacity(s.len().min(512));
    let mut prev_space = false;
    for c in s.chars() {
        let c = if c.is_control() { ' ' } else { c };
        if c == ' ' && prev_space {
            continue;
        }
        prev_space = c == ' ';
        out.push(c);
        if out.len() > 2000 {
            out.push('…');
            break;
        }
    }
    out.trim().to_string()
}

/// Full value for the detail view: dynamic JSON is pretty-printed.
pub fn detail_value(col: &Column, v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) if s.is_empty() => None,
        Value::String(s) if col.kind == "dynamic" => Some(
            serde_json::from_str::<Value>(s)
                .ok()
                .and_then(|j| serde_json::to_string_pretty(&j).ok())
                .unwrap_or_else(|| s.clone()),
        ),
        Value::String(s) => Some(s.clone()),
        Value::Number(n) if col.name == "severityLevel" => {
            Some(format!("{n} ({})", severity_label(n.as_i64().unwrap_or(-1))))
        }
        Value::Number(n) if col.name == "duration" => {
            Some(format!("{n} ({})", format_duration_ms(n.as_f64().unwrap_or(0.0))))
        }
        other => Some(other.to_string()),
    }
}

/// A row as a JSON object (dynamic columns decoded), for copying.
pub fn row_json(r: &QueryResult, row: usize) -> String {
    let mut map = serde_json::Map::new();
    if let Some(cells) = r.rows.get(row) {
        for (c, v) in r.columns.iter().zip(cells) {
            let v = match (c.kind.as_str(), v) {
                ("dynamic", Value::String(s)) => {
                    serde_json::from_str(s).unwrap_or_else(|_| v.clone())
                }
                _ => v.clone(),
            };
            if !v.is_null() && v != Value::String(String::new()) {
                map.insert(c.name.clone(), v);
            }
        }
    }
    serde_json::to_string_pretty(&Value::Object(map)).unwrap_or_default()
}

/// Raw value as plain text (used for value filters).
pub fn raw_value(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// One selectable line group of the detail view.
#[derive(Debug, Clone)]
pub struct Field {
    /// Column name or `column.key` for keys of dynamic objects.
    pub path: String,
    pub value: String,
    /// Value used by `==` / `!=` filters (None = not filterable).
    pub filter: Option<String>,
}

/// Fields of a row; dynamic objects are expanded into one field per key.
pub fn fields(r: &QueryResult, row: usize) -> Vec<Field> {
    let mut out = Vec::new();
    let Some(cells) = r.rows.get(row) else {
        return out;
    };
    for (c, v) in r.columns.iter().zip(cells) {
        if c.kind == "dynamic" {
            let parsed = match v {
                Value::String(s) => serde_json::from_str::<Value>(s).unwrap_or_else(|_| v.clone()),
                other => other.clone(),
            };
            if let Value::Object(map) = &parsed {
                for (k, val) in map {
                    let scalar = !matches!(val, Value::Object(_) | Value::Array(_));
                    out.push(Field {
                        path: format!("{}.{k}", c.name),
                        value: match val {
                            Value::String(s) => s.clone(),
                            other => serde_json::to_string_pretty(other).unwrap_or_default(),
                        },
                        filter: scalar.then(|| raw_value(val)),
                    });
                }
                continue;
            }
        }
        let Some(value) = detail_value(c, v) else {
            continue;
        };
        let filterable = c.kind != "datetime" && c.name != "timestamp" && c.kind != "dynamic";
        out.push(Field { path: c.name.clone(), value, filter: filterable.then(|| raw_value(v)) });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(name: &str, kind: &str) -> Column {
        Column { name: name.into(), kind: kind.into() }
    }

    #[test]
    fn escapes_literals() {
        assert_eq!(kql_str(r#"a"b\c"#), r#""a\"b\\c""#);
    }

    #[test]
    fn base_without_filters() {
        assert_eq!(base(TabKind::Requests, &Filters::default()), "requests");
        assert!(base(TabKind::All, &Filters::default()).starts_with("union requests"));
    }

    #[test]
    fn base_with_filters() {
        let f = Filters {
            search: " timeout ".into(),
            min_severity: Some(2),
            errors_only: true,
            operation_id: Some("abc".into()),
            values: vec![],
        };
        let q = base(TabKind::Traces, &f);
        assert_eq!(
            q,
            "traces\n| where operation_Id == \"abc\"\n| where severityLevel >= 2\n| where severityLevel >= 3\n| where * contains \"timeout\""
        );
        // Severity is not applicable to requests.
        let q = base(TabKind::Requests, &f);
        assert!(!q.contains("severityLevel"));
        assert!(q.contains("tostring(success) =~ \"false\""));
        // No errors filter on custom events.
        assert!(!base(TabKind::Events, &f).contains("success"));
    }

    #[test]
    fn rows_and_timeline() {
        let r = rows(TabKind::Traces, "traces", 100);
        assert_eq!(r, "traces\n| order by timestamp desc\n| take 100");
        assert!(rows(TabKind::All, "union x", 10).contains("extend details"));
        let w = crate::timerange::TimeSpec::Last(3600).window(chrono::Utc::now());
        let t = timeline("traces", &w);
        assert!(t.ends_with("from ago(3600s) to now() step 1m"));
    }

    #[test]
    fn parses_timeline_from_dynamic_string() {
        let r = QueryResult {
            columns: vec![col("n", "dynamic"), col("timestamp", "dynamic")],
            rows: vec![vec![Value::String("[1,0,3]".into()), Value::String("[]".into())]],
        };
        assert_eq!(parse_timeline(&r), vec![1, 0, 3]);
        assert!(parse_timeline(&QueryResult::default()).is_empty());
    }

    #[test]
    fn formats_cells() {
        let ts = col("timestamp", "datetime");
        assert_eq!(cell(&ts, &Value::String("2026-11-26T14:04:27.925364Z".into())), "2026-11-26 14:04:27.925");
        assert_eq!(cell(&ts, &Value::String("2026-11-26T14:04:27Z".into())), "2026-11-26 14:04:27");
        assert_eq!(cell(&col("severityLevel", "int"), &serde_json::json!(3)), "Error");
        assert_eq!(cell(&col("duration", "real"), &serde_json::json!(1234.5)), "1.23 s");
        assert_eq!(cell(&col("message", "string"), &Value::String("a\n\n  b".into())), "a b");
    }

    #[test]
    fn detail_pretty_prints_dynamic() {
        let v = detail_value(&col("customDimensions", "dynamic"), &Value::String("{\"a\":1}".into()));
        assert_eq!(v.unwrap(), "{\n  \"a\": 1\n}");
        assert!(detail_value(&col("x", "string"), &Value::String(String::new())).is_none());
    }

    #[test]
    fn value_filters() {
        let f = ValueFilter::parse("cloud_RoleName == \"my api\"").unwrap();
        assert_eq!(f, ValueFilter::new("cloud_RoleName", Op::Eq, "my api"));
        assert_eq!(f.kql(), "tostring(column_ifexists(\"cloud_RoleName\", \"\")) =~ \"my api\"");
        let f = ValueFilter::parse("customDimensions.HTTP_METHOD != GET").unwrap();
        assert_eq!(
            f.kql(),
            "tostring(column_ifexists(\"customDimensions\", dynamic(null))[\"HTTP_METHOD\"]) !~ \"GET\""
        );
        let f = ValueFilter::parse("duration >= 1000").unwrap();
        assert_eq!(f.kql(), "todouble(column_ifexists(\"duration\", \"\")) >= 1000");
        assert!(ValueFilter::parse("duration > abc").is_err());
        assert!(ValueFilter::parse("name ?? x").is_err());
        assert_eq!(ValueFilter::parse("message contains time out").unwrap().value, "time out");
        assert_eq!(Op::Contains.negate(), Op::NotContains);
        let mut filters = Filters::default();
        filters.values.push(ValueFilter::new("resultCode", Op::Ne, "200"));
        assert!(base(TabKind::Requests, &filters).contains("| where tostring(column_ifexists(\"resultCode\", \"\")) !~ \"200\""));
        assert!(facet("requests", "name").contains("summarize n = count() by value = tostring("));
    }

    #[test]
    fn expands_dynamic_fields() {
        let r = QueryResult {
            columns: vec![col("timestamp", "datetime"), col("customDimensions", "dynamic"), col("name", "string")],
            rows: vec![vec![
                Value::String("2026-11-26T14:00:00Z".into()),
                Value::String("{\"a\":\"x\",\"b\":{\"c\":1}}".into()),
                Value::String("GET /".into()),
            ]],
        };
        let f = fields(&r, 0);
        assert_eq!(f.len(), 4);
        assert!(f[0].filter.is_none()); // timestamp
        assert_eq!((f[1].path.as_str(), f[1].filter.as_deref()), ("customDimensions.a", Some("x")));
        assert!(f[2].filter.is_none()); // nested object
        assert_eq!(f[3].filter.as_deref(), Some("GET /"));
    }
}
