//! Time range model: relative ("last 1h") or absolute (from .. to, UTC),
//! plus a forgiving parser for the time range dialog.

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, NaiveTime, SecondsFormat, Utc};

/// Preset durations (seconds) cycled with `t` / `T`.
pub const PRESETS: &[u64] = &[
    900,
    3600,
    4 * 3600,
    12 * 3600,
    86400,
    3 * 86400,
    7 * 86400,
    30 * 86400,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimeSpec {
    Last(u64),
    Between(DateTime<Utc>, DateTime<Utc>),
}

impl Default for TimeSpec {
    fn default() -> Self {
        TimeSpec::Last(3600)
    }
}

/// Everything a query needs to know about the selected range.
#[derive(Debug, Clone)]
pub struct Window {
    /// `timespan` parameter of the query API (ISO-8601 duration or interval).
    pub timespan: String,
    pub from_kql: String,
    pub to_kql: String,
    pub step: &'static str,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
}

const STEPS: &[(u64, &str)] = &[
    (1, "1s"),
    (5, "5s"),
    (10, "10s"),
    (15, "15s"),
    (30, "30s"),
    (60, "1m"),
    (120, "2m"),
    (300, "5m"),
    (600, "10m"),
    (900, "15m"),
    (1800, "30m"),
    (3600, "1h"),
    (7200, "2h"),
    (10800, "3h"),
    (21600, "6h"),
    (43200, "12h"),
    (86400, "1d"),
];

/// Timeline bin giving roughly 60–90 bins over `secs`.
pub fn step_for(secs: u64) -> &'static str {
    let target = secs / 90;
    STEPS
        .iter()
        .find(|(s, _)| *s >= target)
        .map(|(_, l)| *l)
        .unwrap_or("1d")
}

/// 900 -> "15m", 5400 -> "1h30m", 86400 -> "1d".
pub fn human(secs: u64) -> String {
    let units = [(86400, "d"), (3600, "h"), (60, "m"), (1, "s")];
    let mut rest = secs;
    let mut out = String::new();
    let mut parts = 0;
    for (u, l) in units {
        if rest >= u && parts < 2 {
            out += &format!("{}{l}", rest / u);
            rest %= u;
            parts += 1;
        } else if parts > 0 {
            parts = 2; // only adjacent units
        }
    }
    if out.is_empty() { "0s".into() } else { out }
}

fn iso(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn short(t: DateTime<Utc>) -> String {
    if t.format("%S").to_string() == "00" {
        t.format("%Y-%m-%d %H:%M").to_string()
    } else {
        t.format("%Y-%m-%d %H:%M:%S").to_string()
    }
}

impl TimeSpec {
    pub fn window(&self, now: DateTime<Utc>) -> Window {
        match *self {
            TimeSpec::Last(s) => Window {
                timespan: format!("PT{s}S"),
                from_kql: format!("ago({s}s)"),
                to_kql: "now()".into(),
                step: step_for(s),
                start: now - Duration::seconds(s as i64),
                end: now,
            },
            TimeSpec::Between(a, b) => Window {
                timespan: format!("{}/{}", iso(a), iso(b)),
                from_kql: format!("datetime({})", iso(a)),
                to_kql: format!("datetime({})", iso(b)),
                step: step_for((b - a).num_seconds().max(1) as u64),
                start: a,
                end: b,
            },
        }
    }

    pub fn label(&self) -> String {
        match *self {
            TimeSpec::Last(s) => format!("last {}", human(s)),
            TimeSpec::Between(a, b) => {
                let fmt = if a.date_naive() == b.date_naive() { "%H:%M:%S" } else { "%m-%d %H:%M:%S" };
                let strip = |s: String| s.strip_suffix(":00").map(str::to_string).unwrap_or(s);
                format!(
                    "{} → {}",
                    strip(a.format("%m-%d %H:%M:%S").to_string()),
                    strip(b.format(fmt).to_string())
                )
            }
        }
    }

    /// Text used to pre-fill the time range dialog.
    pub fn input_text(&self) -> String {
        match *self {
            TimeSpec::Last(s) => human(s),
            TimeSpec::Between(a, b) => format!("{} .. {}", short(a), short(b)),
        }
    }

    pub fn next_preset(&self) -> TimeSpec {
        match *self {
            TimeSpec::Last(s) => TimeSpec::Last(*PRESETS.iter().find(|&&p| p > s).unwrap_or(&PRESETS[0])),
            TimeSpec::Between(..) => TimeSpec::default(),
        }
    }

    pub fn prev_preset(&self) -> TimeSpec {
        match *self {
            TimeSpec::Last(s) => {
                TimeSpec::Last(*PRESETS.iter().rev().find(|&&p| p < s).unwrap_or(PRESETS.last().unwrap()))
            }
            TimeSpec::Between(..) => TimeSpec::default(),
        }
    }

    /// Move the window by half its length (`dir` = -1 earlier, +1 later).
    pub fn shift(&self, now: DateTime<Utc>, dir: i64) -> TimeSpec {
        let w = self.window(now);
        let len = w.end - w.start;
        let delta = len / 2 * dir as i32;
        let (mut a, mut b) = (w.start + delta, w.end + delta);
        if b > now {
            b = now;
            a = now - len;
        }
        TimeSpec::Between(a, b)
    }
}

/// "90s", "45m", "1h30m", "2d", "1w" -> seconds.
pub fn parse_duration(s: &str) -> Option<u64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut total = 0u64;
    let mut num = String::new();
    for c in s.chars() {
        if c.is_ascii_digit() {
            num.push(c);
            continue;
        }
        let n: u64 = num.parse().ok()?;
        num.clear();
        total += n * match c {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 86400,
            'w' => 7 * 86400,
            _ => return None,
        };
    }
    if !num.is_empty() || total == 0 {
        return None;
    }
    Some(total)
}

fn utc(n: NaiveDateTime) -> DateTime<Utc> {
    DateTime::from_naive_utc_and_offset(n, Utc)
}

/// Parse a point in time. `start` is given when parsing the end of a range.
fn point(raw: &str, now: DateTime<Utc>, start: Option<DateTime<Utc>>) -> Result<DateTime<Utc>, String> {
    let mut s = raw.trim().to_string();
    if s.is_empty() {
        return Err("missing time".into());
    }
    if s == "now" {
        return Ok(now);
    }
    if let Some(r) = s.strip_prefix('-') {
        return parse_duration(r)
            .map(|d| now - Duration::seconds(d as i64))
            .ok_or_else(|| format!("invalid duration '{r}'"));
    }
    let mut day: Option<NaiveDate> = None;
    for (prefix, offset) in [("today", 0), ("yesterday", 1)] {
        if let Some(rest) = s.strip_prefix(prefix) {
            day = Some(now.date_naive() - Duration::days(offset));
            s = rest.trim().to_string();
        }
    }
    if let Some(d) = day.filter(|_| s.is_empty()) {
        return Ok(utc(d.and_time(NaiveTime::MIN)));
    }
    // Accept ISO forms: 2026-11-26t14:00:00.000z
    if s.len() > 10 && s.as_bytes()[10] == b't' {
        s.replace_range(10..11, " ");
    }
    let s = s.trim_end_matches('z');
    for fmt in ["%Y-%m-%d %H:%M:%S%.f", "%Y-%m-%d %H:%M"] {
        if let Ok(n) = NaiveDateTime::parse_from_str(s, fmt) {
            return Ok(utc(n));
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Ok(utc(d.and_time(NaiveTime::MIN)));
    }
    let time = NaiveTime::parse_from_str(s, "%H:%M:%S")
        .or_else(|_| NaiveTime::parse_from_str(s, "%H:%M"))
        .map_err(|_| format!("cannot understand '{}'", raw.trim()))?;
    Ok(match (day, start) {
        (Some(d), _) => utc(d.and_time(time)),
        // End point with time only: same day as the start, next day if earlier.
        (None, Some(st)) => {
            let t = utc(st.date_naive().and_time(time));
            if t <= st { t + Duration::days(1) } else { t }
        }
        // Start point with time only: today, or yesterday if in the future.
        (None, None) => {
            let t = utc(now.date_naive().and_time(time));
            if t > now { t - Duration::days(1) } else { t }
        }
    })
}

fn between(a: DateTime<Utc>, b: DateTime<Utc>) -> Result<TimeSpec, String> {
    if b <= a {
        return Err("the end must be after the start".into());
    }
    Ok(TimeSpec::Between(a, b))
}

/// Parse the time range dialog input. All times are UTC.
///
/// - `45m`, `6h`, `2d`                      last duration
/// - `2026-11-26 14:00 .. 2026-11-26 15:30` absolute range
/// - `2026-11-26 14:00 .. 15:30`            end on the same day
/// - `14:00 +30m`                           start + duration
/// - `yesterday 09:00 .. 18:00`, `-3h .. -1h`, `10:00` (until now)
pub fn parse(input: &str, now: DateTime<Utc>) -> Result<TimeSpec, String> {
    let s = input.trim().to_lowercase();
    if s.is_empty() {
        return Err("enter a duration or a range".into());
    }
    if let Some((a, b)) = s.split_once("..") {
        let start = point(a, now, None)?;
        let end = if b.trim().is_empty() { now } else { point(b, now, Some(start))? };
        return between(start, end);
    }
    if let Some((a, d)) = s.rsplit_once('+') {
        let start = point(a, now, None)?;
        let d = parse_duration(d).ok_or_else(|| format!("invalid duration '{}'", d.trim()))?;
        return between(start, start + Duration::seconds(d as i64));
    }
    if let Some(secs) = parse_duration(&s) {
        return Ok(TimeSpec::Last(secs));
    }
    between(point(&s, now, None)?, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 27, 10, 0, 0).unwrap()
    }
    fn at(d: u32, h: u32, m: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, d, h, m, 0).unwrap()
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration("1h30m"), Some(5400));
        assert_eq!(parse_duration("2d"), Some(172800));
        assert_eq!(parse_duration("h"), None);
        assert_eq!(parse_duration("10"), None);
        assert_eq!(human(5400), "1h30m");
        assert_eq!(human(86400), "1d");
        assert_eq!(human(90000), "1d1h");
    }

    #[test]
    fn parses_inputs() {
        let n = now();
        assert_eq!(parse("45m", n), Ok(TimeSpec::Last(2700)));
        assert_eq!(
            parse("2026-11-26 14:00 .. 2026-11-26 15:30", n),
            Ok(TimeSpec::Between(at(26, 14, 0), at(26, 15, 30)))
        );
        assert_eq!(parse("2026-11-26 14:00 .. 15:30", n), Ok(TimeSpec::Between(at(26, 14, 0), at(26, 15, 30))));
        assert_eq!(parse("2026-11-26T14:00:00.000Z .. now", n), Ok(TimeSpec::Between(at(26, 14, 0), n)));
        // Time only in the future -> yesterday.
        assert_eq!(parse("14:00 +30m", n), Ok(TimeSpec::Between(at(26, 14, 0), at(26, 14, 30))));
        assert_eq!(parse("09:00", n), Ok(TimeSpec::Between(at(27, 9, 0), n)));
        assert_eq!(parse("yesterday 09:00 .. 18:00", n), Ok(TimeSpec::Between(at(26, 9, 0), at(26, 18, 0))));
        assert_eq!(parse("22:00 .. 02:00", n), Ok(TimeSpec::Between(at(26, 22, 0), at(27, 2, 0))));
        assert_eq!(parse("-3h .. -1h", n), Ok(TimeSpec::Between(at(27, 7, 0), at(27, 9, 0))));
        assert!(parse("15:00 .. 14:00 ", n).is_ok()); // wraps to the next day
        assert!(parse("2026-11-26 15:00 .. 2026-11-26 14:00", n).is_err());
        assert!(parse("garbage", n).is_err());
    }

    #[test]
    fn windows_and_shift() {
        let n = now();
        let w = TimeSpec::Last(3600).window(n);
        assert_eq!(w.timespan, "PT3600S");
        assert_eq!(w.step, "1m");
        let w = TimeSpec::Between(at(26, 14, 0), at(26, 15, 0)).window(n);
        assert_eq!(w.timespan, "2026-11-26T14:00:00.000Z/2026-11-26T15:00:00.000Z");
        assert_eq!(w.from_kql, "datetime(2026-11-26T14:00:00.000Z)");
        let earlier = TimeSpec::Last(3600).shift(n, -1);
        assert_eq!(earlier, TimeSpec::Between(at(27, 8, 30), at(27, 9, 30)));
        // Cannot move past now.
        assert_eq!(earlier.shift(n, 1).shift(n, 1), TimeSpec::Between(at(27, 9, 0), n));
        assert_eq!(TimeSpec::Last(3600).next_preset(), TimeSpec::Last(14400));
        assert_eq!(TimeSpec::Last(900).prev_preset(), TimeSpec::Last(30 * 86400));
        assert_eq!(TimeSpec::Between(at(26, 14, 0), at(26, 15, 30)).label(), "11-26 14:00 → 15:30");
        assert_eq!(TimeSpec::Between(at(26, 14, 0), at(26, 15, 30)).input_text(), "2026-11-26 14:00 .. 2026-11-26 15:30");
    }
}
