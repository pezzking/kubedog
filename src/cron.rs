//! A CronJob's schedule read, to say how its last run went: when it was last due, and whether it was started then.
//! Times are UTC, as the cluster counts them unless the CronJob names a time zone (then "missed" isn't said).

use crate::kube;
use serde_json::Value;

/// How far back a time it was due is looked for. Rarer schedules than this aren't judged for a missed run.
const BACK_MINUTES: i64 = 49 * 60;
/// A run this late isn't called missed yet: the cluster may still be starting it.
const GRACE: i64 = 180;

/// The five fields as sets: minutes, hours, days of the month, months, days of the week (0 is Sunday).
#[derive(Debug, PartialEq)]
pub struct Sched {
    min: u64,
    hour: u64,
    dom: u64,
    month: u64,
    dow: u64,
    /// Both the day of the month and the day of the week are given: either one is enough.
    either_day: bool,
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
const DAYS: [&str; 7] = ["sun", "mon", "tue", "wed", "thu", "fri", "sat"];

fn number(t: &str, names: &[&str], first: u32) -> Option<u32> {
    let low = t.to_ascii_lowercase();
    names.iter().position(|n| *n == low).map(|i| i as u32 + first).or_else(|| t.parse().ok())
}

/// One field as a set of bits. `lo..=hi` is what it may hold.
fn field(t: &str, lo: u32, hi: u32, names: &[&str], first: u32) -> Option<u64> {
    let mut bits = 0u64;
    for part in t.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (r, s.parse::<u32>().ok().filter(|s| *s > 0)?),
            None => (part, 1),
        };
        let (a, b) = if range == "*" || range == "?" {
            (lo, hi)
        } else if let Some((a, b)) = range.split_once('-') {
            (number(a, names, first)?, number(b, names, first)?)
        } else {
            let a = number(range, names, first)?;
            // "5/15" means from 5 on, every 15.
            (a, if part.contains('/') { hi } else { a })
        };
        if a < lo || b > hi || a > b {
            return None;
        }
        let mut x = a;
        while x <= b {
            bits |= 1 << x;
            x += step;
        }
    }
    (bits != 0).then_some(bits)
}

/// A schedule as Kubernetes reads it: five fields, or `@hourly` and the like. None when it isn't understood, or
/// carries a time zone of its own.
pub fn parse(s: &str) -> Option<Sched> {
    let s = match s.trim() {
        "@yearly" | "@annually" => "0 0 1 1 *",
        "@monthly" => "0 0 1 * *",
        "@weekly" => "0 0 * * 0",
        "@daily" | "@midnight" => "0 0 * * *",
        "@hourly" => "0 * * * *",
        x => x,
    };
    let f: Vec<&str> = s.split_whitespace().collect();
    if f.len() != 5 {
        return None;
    }
    let mut dow = field(f[4], 0, 7, &DAYS, 0)?;
    // 7 is Sunday too.
    if dow & (1 << 7) != 0 {
        dow = (dow & !(1 << 7)) | 1;
    }
    let any = |t: &str| t.starts_with('*') || t.starts_with('?');
    Some(Sched { min: field(f[0], 0, 59, &[], 0)?, hour: field(f[1], 0, 23, &[], 0)?, dom: field(f[2], 1, 31, &[], 0)?, month: field(f[3], 1, 12, &MONTHS, 1)?, dow, either_day: !any(f[2]) && !any(f[4]) })
}

/// (month, day of the month, day of the week with Sunday as 0) of a day counted from 1970-01-01.
fn civil(days: i64) -> (u32, u32, u32) {
    let z = days + 719_468;
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (m as u32, d as u32, (days + 4).rem_euclid(7) as u32)
}

impl Sched {
    /// Whether it's due in the minute that holds this time.
    pub fn due(&self, t: i64) -> bool {
        let has = |bits: u64, x: u32| bits & (1 << x) != 0;
        let (mins, days) = (t.div_euclid(60), t.div_euclid(86_400));
        if !has(self.min, mins.rem_euclid(60) as u32) || !has(self.hour, mins.div_euclid(60).rem_euclid(24) as u32) {
            return false;
        }
        let (m, d, w) = civil(days);
        let (dom, dow) = (has(self.dom, d), has(self.dow, w));
        has(self.month, m) && if self.either_day { dom || dow } else { dom && dow }
    }

    /// The last time it was due at or before `t`, looking back two days at most.
    pub fn last_due(&self, t: i64) -> Option<i64> {
        let start = t.div_euclid(60) * 60;
        (0..=BACK_MINUTES).map(|i| start - i * 60).find(|x| self.due(*x))
    }
}

/// How a CronJob's last run went.
#[derive(Debug, PartialEq)]
pub enum Run {
    Suspended,
    Running,
    /// Its first time hasn't come yet.
    Never,
    Good,
    /// The last one didn't succeed; when one last did, if ever.
    Bad(Option<i64>),
    /// It was due then and wasn't started.
    Missed(i64),
}

pub fn run(o: &Value, now: i64) -> Run {
    let (spec, st) = (&o["spec"], &o["status"]);
    let time = |v: &Value| v.as_str().and_then(kube::parse_time);
    if spec["suspend"] == true {
        return Run::Suspended;
    }
    if st["active"].as_array().map(|a| !a.is_empty()).unwrap_or(false) {
        return Run::Running;
    }
    let (last, good) = (time(&st["lastScheduleTime"]), time(&st["lastSuccessfulTime"]));
    // Missed: it was due a while ago, after it was made, and nothing was started for that time. Not said when
    // it counts in a time zone of its own, which isn't known here.
    let utc = spec["timeZone"].as_str().map(|z| matches!(z, "UTC" | "Etc/UTC")).unwrap_or(true);
    if let (true, Some(s), Some(made)) = (utc, spec["schedule"].as_str().and_then(parse), time(&o["metadata"]["creationTimestamp"])) {
        if let Some(due) = s.last_due(now - GRACE) {
            if due > made && last.map(|l| l + 60 <= due).unwrap_or(true) {
                return Run::Missed(due);
            }
        }
    }
    match (last, good) {
        (None, _) => Run::Never,
        (Some(l), Some(g)) if g >= l => Run::Good,
        (Some(_), g) => Run::Bad(g),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(s: &str) -> i64 {
        kube::parse_time(s).unwrap()
    }

    #[test]
    fn schedules_are_read() {
        // 2026-12-02 is a Wednesday.
        let due = |s: &str, t: &str| parse(s).unwrap().due(at(t));
        assert!(due("*/5 * * * *", "2026-12-02T10:35:20Z") && !due("*/5 * * * *", "2026-12-02T10:36:00Z"));
        assert!(due("30 2 * * *", "2026-12-02T02:30:00Z") && !due("30 2 * * *", "2026-12-02T03:30:00Z"));
        assert!(due("0 9 * * 1-5", "2026-12-02T09:00:00Z") && !due("0 9 * * 1-5", "2026-12-05T09:00:00Z"));
        assert!(due("0 9 * * mon-fri", "2026-12-04T09:00:00Z") && due("0 0 * * 7", "2026-12-06T00:00:00Z") && due("0 0 * * SUN", "2026-12-06T00:00:00Z"));
        assert!(due("0 0 1 jan *", "2027-01-01T00:00:00Z") && !due("0 0 1 jan *", "2026-12-01T00:00:00Z"));
        assert!(due("5/15 * * * *", "2026-12-02T10:20:00Z") && !due("5/15 * * * *", "2026-12-02T10:00:00Z"));
        assert!(due("0 8-18/2 * * *", "2026-12-02T12:00:00Z") && !due("0 8-18/2 * * *", "2026-12-02T13:00:00Z"));
        assert!(due("0,30 * * * *", "2026-12-02T10:30:00Z") && due("@hourly", "2026-12-02T10:00:00Z") && due("@daily", "2026-12-02T00:00:00Z"));
        // The day of the month and the day of the week both given: either is enough.
        assert!(due("0 0 13 * 5", "2026-12-13T00:00:00Z") && due("0 0 13 * 5", "2026-12-04T00:00:00Z") && !due("0 0 13 * 5", "2026-12-02T00:00:00Z"));
        // A leap day, and the end of a year.
        assert!(due("0 0 29 2 *", "2028-02-29T00:00:00Z") && due("59 23 31 12 *", "2026-12-31T23:59:00Z"));
        // Not understood: nothing is concluded.
        for s in ["", "* * * *", "61 * * * *", "* * * * * *", "@every 5m", "TZ=Europe/Amsterdam 0 9 * * *", "0 9 * * 5-1", "*/0 * * * *", "a b c d e"] {
            assert_eq!(parse(s), None, "{s}");
        }
        let s = parse("30 2 * * *").unwrap();
        assert_eq!(s.last_due(at("2026-12-02T10:00:00Z")), Some(at("2026-12-02T02:30:00Z")));
        assert_eq!(s.last_due(at("2026-12-02T02:29:59Z")), Some(at("2026-12-01T02:30:00Z")));
        // Rarer than the look back: not known.
        assert_eq!(parse("0 0 1 * *").unwrap().last_due(at("2026-12-15T00:00:00Z")), None);
    }

    #[test]
    fn how_the_last_run_went() {
        let now = at("2026-12-02T10:00:00Z");
        let cj = |spec: Value, st: Value| json!({"metadata": {"creationTimestamp": "2026-11-01T00:00:00Z"}, "spec": spec, "status": st});
        let nightly = json!({"schedule": "30 2 * * *"});
        assert_eq!(run(&cj(json!({"schedule": "30 2 * * *", "suspend": true}), json!({})), now), Run::Suspended);
        assert_eq!(run(&cj(nightly.clone(), json!({"active": [{"name": "x"}], "lastScheduleTime": "2026-11-30T02:30:00Z"})), now), Run::Running);
        assert_eq!(run(&cj(nightly.clone(), json!({"lastScheduleTime": "2026-12-02T02:30:00Z", "lastSuccessfulTime": "2026-12-02T02:31:10Z"})), now), Run::Good);
        assert_eq!(run(&cj(nightly.clone(), json!({"lastScheduleTime": "2026-12-02T02:30:00Z", "lastSuccessfulTime": "2026-12-01T02:31:10Z"})), now), Run::Bad(Some(at("2026-12-01T02:31:10Z"))));
        assert_eq!(run(&cj(nightly.clone(), json!({"lastScheduleTime": "2026-12-02T02:30:00Z"})), now), Run::Bad(None));
        // Due last night, and the last start is the night before: missed.
        assert_eq!(run(&cj(nightly.clone(), json!({"lastScheduleTime": "2026-12-01T02:30:00Z", "lastSuccessfulTime": "2026-12-01T02:31:10Z"})), now), Run::Missed(at("2026-12-02T02:30:00Z")));
        assert_eq!(run(&cj(nightly.clone(), json!({})), now), Run::Missed(at("2026-12-02T02:30:00Z")));
        // Made after it was last due: its first time hasn't come.
        assert_eq!(run(&json!({"metadata": {"creationTimestamp": "2026-12-02T09:00:00Z"}, "spec": nightly, "status": {}}), now), Run::Never);
        // Due a minute ago: the cluster may still be starting it.
        let every = cj(json!({"schedule": "*/10 * * * *"}), json!({"lastScheduleTime": "2026-12-02T09:50:00Z", "lastSuccessfulTime": "2026-12-02T09:50:30Z"}));
        assert_eq!(run(&every, at("2026-12-02T10:01:00Z")), Run::Good);
        assert_eq!(run(&every, at("2026-12-02T10:04:00Z")), Run::Missed(at("2026-12-02T10:00:00Z")));
        // A time zone of its own, or a schedule that isn't understood: missed is never said.
        assert_eq!(run(&cj(json!({"schedule": "30 2 * * *", "timeZone": "Europe/Amsterdam"}), json!({"lastScheduleTime": "2026-11-20T01:30:00Z", "lastSuccessfulTime": "2026-11-20T01:31:00Z"})), now), Run::Good);
        assert_eq!(run(&cj(json!({"schedule": "30 2 * * *", "timeZone": "Etc/UTC"}), json!({})), now), Run::Missed(at("2026-12-02T02:30:00Z")));
        assert_eq!(run(&cj(json!({"schedule": "now and then"}), json!({})), now), Run::Never);
    }
}
