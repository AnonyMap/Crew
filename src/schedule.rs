//! Routine schedules in plain language ("weekdays at 8:30", "every 2 hours") or cron, computed in
//! the user's time zone. Like Grok Bot, schedules must be at least five minutes apart, and a
//! routine can instead be triggered by a webhook.

use anyhow::{Result, bail};
use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveTime, TimeZone, Timelike, Utc, Weekday};

pub const MIN_INTERVAL_MINUTES: u32 = 5;

#[derive(Debug, Clone, PartialEq)]
pub enum Schedule {
    Every {
        minutes: u32,
    },
    /// At a time on the given weekdays (all seven = daily).
    At {
        days: Vec<Weekday>,
        hour: u32,
        minute: u32,
    },
    Cron(Cron),
    /// Only runs when its webhook is called (or on Test).
    Webhook,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cron {
    pub expr: String,
    minutes: Vec<bool>,
    hours: Vec<bool>,
    dom: Vec<bool>,
    months: Vec<bool>,
    dow: Vec<bool>,
    dom_any: bool,
    dow_any: bool,
}

const ALL_DAYS: [Weekday; 7] = [Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri, Weekday::Sat, Weekday::Sun];
const WEEKDAYS: [Weekday; 5] = [Weekday::Mon, Weekday::Tue, Weekday::Wed, Weekday::Thu, Weekday::Fri];

fn parse_field(f: &str, lo: u32, hi: u32) -> Result<Vec<bool>> {
    let mut v = vec![false; (hi + 1) as usize];
    for part in f.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (r, s.parse::<u32>().map_err(|_| anyhow::anyhow!("bad step in '{part}'"))?),
            None => (part, 1),
        };
        if step == 0 {
            bail!("step can't be 0");
        }
        let (a, b) = if range == "*" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            (a.parse()?, b.parse()?)
        } else {
            let n: u32 = range.parse().map_err(|_| anyhow::anyhow!("'{range}' isn't a number"))?;
            (n, if part.contains('/') { hi } else { n })
        };
        if a < lo || b > hi || a > b {
            bail!("'{part}' is out of range {lo}-{hi}");
        }
        let mut i = a;
        while i <= b {
            v[i as usize] = true;
            i += step;
        }
    }
    Ok(v)
}

impl Cron {
    pub fn parse(expr: &str) -> Result<Self> {
        let f: Vec<&str> = expr.split_whitespace().collect();
        if f.len() != 5 {
            bail!("a cron schedule has five fields (minute hour day month weekday)");
        }
        let mut dow = parse_field(&f[4].replace("7", "0"), 0, 6)?;
        dow.truncate(7);
        Ok(Self {
            expr: f.join(" "),
            minutes: parse_field(f[0], 0, 59)?,
            hours: parse_field(f[1], 0, 23)?,
            dom: parse_field(f[2], 1, 31)?,
            months: parse_field(f[3], 1, 12)?,
            dow,
            dom_any: f[2] == "*",
            dow_any: f[4] == "*",
        })
    }

    fn matches_day(&self, d: NaiveDate) -> bool {
        if !self.months[d.month() as usize] {
            return false;
        }
        let dom = self.dom[d.day() as usize];
        let dow = self.dow[d.weekday().num_days_from_sunday() as usize];
        match (self.dom_any, self.dow_any) {
            (true, true) => true,
            (true, false) => dow,
            (false, true) => dom,
            (false, false) => dom || dow, // classic cron OR semantics
        }
    }
}

fn parse_time(s: &str) -> Option<(u32, u32)> {
    let s = s.trim().trim_end_matches('.').to_ascii_lowercase().replace(' ', "");
    let (body, pm, am) = if let Some(b) = s.strip_suffix("pm") {
        (b.to_string(), true, false)
    } else if let Some(b) = s.strip_suffix("am") {
        (b.to_string(), false, true)
    } else {
        (s.clone(), false, false)
    };
    if body == "noon" {
        return Some((12, 0));
    }
    if body == "midnight" {
        return Some((0, 0));
    }
    let (h, m) = match body.split_once(':') {
        Some((h, m)) => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        None => (body.parse::<u32>().ok()?, 0),
    };
    let h = match (pm, am, h) {
        (true, _, 12) => 12,
        (true, _, h) if h < 12 => h + 12,
        (_, true, 12) => 0,
        (_, _, h) => h,
    };
    (h < 24 && m < 60).then_some((h, m))
}

fn day_word(w: &str) -> Option<Vec<Weekday>> {
    let w = w.trim_end_matches(',').trim_end_matches('s');
    Some(match w {
        "mon" | "monday" => vec![Weekday::Mon],
        "tue" | "tues" | "tuesday" => vec![Weekday::Tue],
        "wed" | "wednesday" => vec![Weekday::Wed],
        "thu" | "thur" | "thurs" | "thursday" => vec![Weekday::Thu],
        "fri" | "friday" => vec![Weekday::Fri],
        "sat" | "saturday" => vec![Weekday::Sat],
        "sun" | "sunday" => vec![Weekday::Sun],
        "weekday" => WEEKDAYS.to_vec(),
        "weekend" => vec![Weekday::Sat, Weekday::Sun],
        "day" | "daily" | "everyday" | "night" | "morning" | "evening" | "afternoon" => ALL_DAYS.to_vec(),
        _ => return None,
    })
}

impl Schedule {
    pub fn parse(input: &str) -> Result<Self> {
        let s = input.trim().to_ascii_lowercase();
        if s.is_empty() {
            bail!("say when it should run, e.g. \"weekdays at 8:30\" or \"every 2 hours\"");
        }
        if s == "webhook" || s.starts_with("on webhook") || s.contains("webhook call") {
            return Ok(Schedule::Webhook);
        }
        if s.split_whitespace().count() == 5 && s.split_whitespace().all(|f| f.chars().all(|c| c.is_ascii_digit() || "*/,-".contains(c))) {
            let c = Cron::parse(&s)?;
            let sched = Schedule::Cron(c);
            sched.check_min_interval()?;
            return Ok(sched);
        }
        let words: Vec<&str> = s.split(|c: char| c.is_whitespace()).filter(|w| !w.is_empty()).collect();
        // Intervals: "every 15 minutes", "every hour", "hourly", "every few hours", "every 2h"
        if s == "hourly" || s == "every hour" {
            return Ok(Schedule::Every { minutes: 60 });
        }
        if let Some(rest) = s.strip_prefix("every ") {
            let rest =
                rest.replace("few", "3").replace("couple of", "2").replace("half an hour", "30 minutes").replace("half hour", "30 minutes");
            let mut it = rest.split_whitespace();
            if let Some(first) = it.next() {
                let (num, unit) = match first.find(|c: char| !c.is_ascii_digit()) {
                    Some(0) => (None, first.to_string()),
                    Some(i) => (first[..i].parse::<u32>().ok(), first[i..].to_string()),
                    None => (first.parse::<u32>().ok(), it.next().unwrap_or("").to_string()),
                };
                let n = num.unwrap_or(1);
                let unit = unit.trim_end_matches(',');
                let minutes = match unit {
                    "m" | "min" | "mins" | "minute" | "minutes" => Some(n),
                    "h" | "hr" | "hrs" | "hour" | "hours" => Some(n * 60),
                    _ => None,
                };
                if let Some(m) = minutes {
                    if m < MIN_INTERVAL_MINUTES {
                        bail!("routines must be at least {MIN_INTERVAL_MINUTES} minutes apart");
                    }
                    return Ok(Schedule::Every { minutes: m });
                }
            }
        }
        // "<days> at <time>" in many spellings.
        let mut days: Vec<Weekday> = vec![];
        let mut time: Option<(u32, u32)> = None;
        let mut default_time = None;
        for (i, w) in words.iter().enumerate() {
            match *w {
                "every" | "on" | "at" | "and" | "each" | "the" | "in" | "@" | "," => continue,
                "morning" => default_time = Some((8, 0)),
                "evening" => default_time = Some((18, 0)),
                "afternoon" => default_time = Some((14, 0)),
                "night" => default_time = Some((21, 0)),
                _ => {}
            }
            if let Some(d) = day_word(w) {
                for x in d {
                    if !days.contains(&x) {
                        days.push(x);
                    }
                }
                continue;
            }
            // "8", "8:30", "8:30am", "8 am"
            let joined =
                if let Some(next) = words.get(i + 1).filter(|n| **n == "am" || **n == "pm") { format!("{w}{next}") } else { w.to_string() };
            if *w == "am" || *w == "pm" {
                continue;
            }
            if let Some(t) = parse_time(&joined) {
                time = Some(t);
                continue;
            }
            bail!(
                "I don't understand \"{w}\" in \"{input}\". Try \"weekdays at 8:30\", \"every 2 hours\" or a cron line like \"0 9 * * 1-5\"."
            );
        }
        let time = time.or(default_time);
        match (days.is_empty(), time) {
            (_, None) => bail!("say what time, e.g. \"{input} at 9am\""),
            (true, Some((h, m))) => Ok(Schedule::At { days: ALL_DAYS.to_vec(), hour: h, minute: m }),
            (false, Some((h, m))) => {
                days.sort_by_key(|d| d.num_days_from_monday());
                Ok(Schedule::At { days, hour: h, minute: m })
            }
        }
    }

    fn check_min_interval(&self) -> Result<()> {
        if let Schedule::Cron(_) = self {
            let start = Utc.with_ymd_and_hms(2030, 1, 7, 0, 0, 0).unwrap();
            let mut t = start;
            for _ in 0..6 {
                let Some(n1) = self.next_after(t, &Utc) else { return Ok(()) };
                let Some(n2) = self.next_after(n1, &Utc) else { return Ok(()) };
                if n2 - n1 < Duration::minutes(MIN_INTERVAL_MINUTES as i64) {
                    bail!("routines must be at least {MIN_INTERVAL_MINUTES} minutes apart");
                }
                t = n2;
            }
        }
        Ok(())
    }

    pub fn describe(&self) -> String {
        match self {
            Schedule::Every { minutes } if minutes % 60 == 0 => {
                let h = minutes / 60;
                if h == 1 { "Every hour".into() } else { format!("Every {h} hours") }
            }
            Schedule::Every { minutes } => format!("Every {minutes} minutes"),
            Schedule::At { days, hour, minute } => {
                let when = if days.len() == 7 {
                    "Every day".to_string()
                } else if days == &WEEKDAYS {
                    "Weekdays".into()
                } else if days == &[Weekday::Sat, Weekday::Sun] {
                    "Weekends".into()
                } else {
                    days.iter().map(|d| format!("{d}")).collect::<Vec<_>>().join(", ")
                };
                format!("{when} at {hour:02}:{minute:02}")
            }
            Schedule::Cron(c) => format!("cron: {}", c.expr),
            Schedule::Webhook => "When its webhook is called".into(),
        }
    }

    /// Next run strictly after `after`, evaluated in `tz`.
    pub fn next_after<Z: TimeZone>(&self, after: DateTime<Utc>, tz: &Z) -> Option<DateTime<Utc>> {
        match self {
            Schedule::Webhook => None,
            Schedule::Every { minutes } => Some(after + Duration::minutes(*minutes as i64)),
            Schedule::At { days, hour, minute } => {
                let local = after.with_timezone(tz);
                let today = local.date_naive();
                for offset in 0..9 {
                    let d = today + Duration::days(offset);
                    if !days.contains(&d.weekday()) {
                        continue;
                    }
                    let naive = d.and_time(NaiveTime::from_hms_opt(*hour, *minute, 0)?);
                    // DST gap: skip a time that doesn't exist; overlap: take the first.
                    if let Some(t) = tz.from_local_datetime(&naive).earliest() {
                        let u = t.with_timezone(&Utc);
                        if u > after {
                            return Some(u);
                        }
                    }
                }
                None
            }
            Schedule::Cron(c) => {
                let local = after.with_timezone(tz);
                let mut naive = local.naive_local().with_second(0)?.with_nanosecond(0)? + Duration::minutes(1);
                let limit = naive + Duration::days(366 * 2);
                while naive < limit {
                    if !c.matches_day(naive.date()) {
                        naive = (naive.date() + Duration::days(1)).and_hms_opt(0, 0, 0)?;
                        continue;
                    }
                    if !c.hours[naive.hour() as usize] {
                        naive = naive.with_minute(0)? + Duration::hours(1);
                        continue;
                    }
                    if c.minutes[naive.minute() as usize]
                        && let Some(t) = tz.from_local_datetime(&naive).earliest()
                    {
                        let u = t.with_timezone(&Utc);
                        if u > after {
                            return Some(u);
                        }
                    }
                    naive += Duration::minutes(1);
                }
                None
            }
        }
    }
}

/// Next run in the configured zone (or this computer's).
pub fn next_run(s: &Schedule, after: DateTime<Utc>, tz: Option<chrono_tz::Tz>) -> Option<DateTime<Utc>> {
    match tz {
        Some(z) => s.next_after(after, &z),
        None => s.next_after(after, &chrono::Local),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::America::New_York;

    fn ny(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
        New_York.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap().with_timezone(&Utc)
    }

    #[test]
    fn plain_language() {
        assert_eq!(Schedule::parse("every 15 minutes").unwrap(), Schedule::Every { minutes: 15 });
        assert_eq!(Schedule::parse("Every 2 hours").unwrap(), Schedule::Every { minutes: 120 });
        assert_eq!(Schedule::parse("every few hours").unwrap(), Schedule::Every { minutes: 180 });
        assert_eq!(Schedule::parse("hourly").unwrap(), Schedule::Every { minutes: 60 });
        assert_eq!(Schedule::parse("every 30m").unwrap(), Schedule::Every { minutes: 30 });
        assert!(Schedule::parse("every 2 minutes").is_err(), "five-minute floor");
        assert_eq!(Schedule::parse("weekdays at 8:30").unwrap(), Schedule::At { days: WEEKDAYS.to_vec(), hour: 8, minute: 30 });
        assert_eq!(Schedule::parse("every weekday at 8:30am").unwrap(), Schedule::At { days: WEEKDAYS.to_vec(), hour: 8, minute: 30 });
        assert_eq!(Schedule::parse("daily at 9pm").unwrap(), Schedule::At { days: ALL_DAYS.to_vec(), hour: 21, minute: 0 });
        assert_eq!(Schedule::parse("every morning").unwrap(), Schedule::At { days: ALL_DAYS.to_vec(), hour: 8, minute: 0 });
        assert_eq!(
            Schedule::parse("Mondays and Thursdays at 5 pm").unwrap(),
            Schedule::At { days: vec![Weekday::Mon, Weekday::Thu], hour: 17, minute: 0 }
        );
        assert_eq!(
            Schedule::parse("at noon on weekends").unwrap(),
            Schedule::At { days: vec![Weekday::Sat, Weekday::Sun], hour: 12, minute: 0 }
        );
        assert_eq!(Schedule::parse("12am daily").unwrap(), Schedule::At { days: ALL_DAYS.to_vec(), hour: 0, minute: 0 });
        assert_eq!(Schedule::parse("webhook").unwrap(), Schedule::Webhook);
        assert!(Schedule::parse("whenever it feels right").is_err());
        assert!(Schedule::parse("mondays").is_err(), "needs a time");
        assert!(Schedule::parse("").is_err());
    }

    #[test]
    fn cron_lines() {
        let s = Schedule::parse("0 9 * * 1-5").unwrap();
        assert_eq!(s.describe(), "cron: 0 9 * * 1-5");
        assert!(Schedule::parse("* * * * *").is_err(), "every minute is too frequent");
        assert!(Schedule::parse("*/5 * * * *").is_ok());
        assert!(Schedule::parse("*/3 * * * *").is_err());
        assert!(Schedule::parse("61 * * * *").is_err());
        // Friday 2026-12-04 10:00 NY → next weekday 9:00 is Monday 12-07
        assert_eq!(s.next_after(ny(2026, 12, 4, 10, 0), &New_York), Some(ny(2026, 12, 7, 9, 0)));
        let sunday7 = Schedule::parse("30 6 * * 7").unwrap();
        assert_eq!(sunday7.next_after(ny(2026, 12, 4, 10, 0), &New_York), Some(ny(2026, 12, 6, 6, 30)));
    }

    #[test]
    fn next_runs_in_zone_and_across_dst() {
        let s = Schedule::parse("weekdays at 8:30").unwrap();
        // Friday 9:00 → Monday 8:30
        assert_eq!(s.next_after(ny(2026, 12, 4, 9, 0), &New_York), Some(ny(2026, 12, 7, 8, 30)));
        // Friday 8:00 → same day
        assert_eq!(s.next_after(ny(2026, 12, 4, 8, 0), &New_York), Some(ny(2026, 12, 4, 8, 30)));
        // DST starts 2027-03-14 at 2:00 in New York: a 2:30 daily run skips that day.
        let d = Schedule::parse("daily at 2:30").unwrap();
        let n = d.next_after(ny(2027, 3, 13, 3, 0), &New_York).unwrap();
        assert_eq!(n, ny(2027, 3, 15, 2, 30));
        let every = Schedule::Every { minutes: 90 };
        let t = ny(2026, 12, 4, 9, 0);
        assert_eq!(every.next_after(t, &New_York), Some(t + Duration::minutes(90)));
        assert_eq!(Schedule::Webhook.next_after(t, &New_York), None);
        assert_eq!(s.describe(), "Weekdays at 08:30");
        assert_eq!(Schedule::Every { minutes: 120 }.describe(), "Every 2 hours");
    }
}
