//! Dates the way people type them and scripts expect them.

use crate::util::now_ms;
use anyhow::{Result, bail};
use chrono::{
    DateTime, Datelike, Days, Local, Months, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta,
    TimeZone,
};

/// 2026-01-31T09:30:00.000Z
pub fn iso(ms: i64) -> String {
    let moment = DateTime::from_timestamp_millis(ms).unwrap_or_default();
    moment.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// The day where the user is, such as 2026-01-31.
pub fn day(ms: i64) -> String {
    let moment = DateTime::from_timestamp_millis(ms).unwrap_or_default();
    let moment = moment.with_timezone(&Local);
    moment.format("%Y-%m-%d").to_string()
}

/// When something was, where the user is: "14:02", or "2026-03-01 14:02" if that was not
/// today.
pub fn moment(ms: i64) -> String {
    let moment = DateTime::from_timestamp_millis(ms).unwrap_or_default();
    let moment = moment.with_timezone(&Local);
    let is_today = moment.date_naive() == Local::now().date_naive();
    let format = if is_today { "%H:%M" } else { "%Y-%m-%d %H:%M" };
    moment.format(format).to_string()
}

/// How long something is ago, roughly: "40 seconds", "3 minutes".
pub fn length(ms: i64) -> String {
    let seconds = ms.max(0) / 1000;
    let (count, unit) = match seconds {
        0..60 => (seconds.max(1), "second"),
        60..3600 => (seconds / 60, "minute"),
        3600..172_800 => (seconds / 3600, "hour"),
        _ => (seconds / 86_400, "day"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

/// Reads a date people type: "2d" for two days ago, "today", "now", or an ISO
/// date. As in JavaScript, a day alone is in UTC, and a time without a zone is
/// local. The API may also give milliseconds since 1970. at_end makes a day
/// count to its end.
pub fn parse(typed: &str, at_end: bool) -> Result<i64> {
    let text = typed.trim().to_lowercase();
    match read(&text, at_end) {
        Some(ms) => Ok(ms),
        None => bail!(
            "Invalid date {typed:?}. Use \"1h\", \"2d\", \"1w\", \"3m\" or \"1y\" for a time ago, \"today\", or a date such as 2026-01-31."
        ),
    }
}

fn read(text: &str, at_end: bool) -> Option<i64> {
    match text {
        "now" => return Some(now_ms()),
        "today" if at_end => return Some(now_ms()),
        "today" => {
            return Some(from_local(
                Local::now().date_naive().and_time(NaiveTime::MIN),
            ));
        }
        _ => {}
    }
    if text.len() >= 12
        && let Ok(ms) = text.parse()
    {
        return (0..1 << 53).contains(&ms).then_some(ms);
    }
    if let Some((at, unit)) = text.char_indices().last()
        && let Ok(amount) = text[..at].parse::<u32>()
        && let Some(ms) = time_ago(amount, unit)
    {
        return Some(ms);
    }
    if let Ok(day) = NaiveDate::parse_from_str(text, "%Y-%m-%d")
        && text.len() == 10
    {
        let last = if at_end {
            TimeDelta::days(1) - TimeDelta::milliseconds(1)
        } else {
            TimeDelta::zero()
        };
        return Some(
            (day.and_time(NaiveTime::MIN) + last)
                .and_utc()
                .timestamp_millis(),
        );
    }
    let mut full = text.to_uppercase();
    if full.as_bytes().get(10) != Some(&b'T') {
        return None;
    }
    if full.len() == 16 {
        full.push_str(":00");
    }
    if let Ok(moment) = DateTime::parse_from_rfc3339(&full) {
        return Some(moment.timestamp_millis());
    }
    let local = NaiveDateTime::parse_from_str(&full, "%Y-%m-%dT%H:%M:%S%.f").ok()?;
    Some(from_local(local))
}

fn time_ago(amount: u32, unit: char) -> Option<i64> {
    const MOST: u32 = 100_000;
    if amount > MOST {
        return None;
    }
    let now = Local::now().naive_local();
    let moment = match unit {
        'h' => return Some(now_ms() - i64::from(amount) * 3_600_000),
        'd' => now.checked_sub_days(Days::new(amount.into())),
        'w' => now.checked_sub_days(Days::new(u64::from(amount) * 7)),
        'm' => months_ago(now, amount),
        'y' => months_ago(now, amount * 12),
        _ => return None,
    };
    moment.map(from_local)
}

/// A month without that day runs over into the next one, as in JavaScript.
fn months_ago(now: NaiveDateTime, amount: u32) -> Option<NaiveDateTime> {
    now.with_day(1)?
        .checked_sub_months(Months::new(amount))?
        .checked_add_days(Days::new(now.day0().into()))
}

/// Twice a year a local time can be missing or be there twice.
fn from_local(time: NaiveDateTime) -> i64 {
    let find = |time| Local.from_local_datetime(&time).earliest();
    find(time)
        .or_else(|| find(time + TimeDelta::hours(1)))
        .map_or_else(
            || time.and_utc().timestamp_millis(),
            |moment| moment.timestamp_millis(),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_are_understood() {
        let at = |text| parse(text, false).unwrap();
        assert_eq!(at("2026-01-31"), 1_769_817_600_000);
        assert_eq!(
            parse("2026-01-31", true).unwrap(),
            1_769_817_600_000 + 86_400_000 - 1
        );
        assert_eq!(at("2026-01-31T09:30:00.250Z"), 1_769_851_800_250);
        assert_eq!(at("2026-01-31t10:30:00+01:00"), 1_769_851_800_000);
        assert_eq!(at("1769851800250"), 1_769_851_800_250);
        assert_eq!(iso(1_769_851_800_250), "2026-01-31T09:30:00.250Z");
        assert!((now_ms() - at("2h") - 7_200_000).abs() < 1000);
        let local = at("2026-01-31T09:30");
        assert_eq!(local, at("2026-01-31T09:30:00"));
        assert!((local - 1_769_851_800_000).abs() <= 14 * 3_600_000);
    }

    #[test]
    fn nonsense_is_refused() {
        for text in [
            "",
            "soon",
            "2x",
            "99999999d",
            "2026-13-01",
            "2026-02-30",
            "2026-01-31T",
            "é",
            "1.5d",
            "20é",
        ] {
            assert!(parse(text, false).is_err(), "{text:?}");
        }
    }

    #[test]
    fn a_day_the_month_does_not_have_runs_over() {
        let day = |text| {
            NaiveDate::parse_from_str(text, "%Y-%m-%d")
                .unwrap()
                .and_time(NaiveTime::MIN)
        };
        assert_eq!(months_ago(day("2026-03-31"), 1), Some(day("2026-03-03")));
        assert_eq!(months_ago(day("2026-03-15"), 12), Some(day("2025-03-15")));
    }
}
