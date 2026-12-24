//! The Backups page (Velero, Kasten): which backups failed and why, which namespaces have disks and nothing that
//! backs them up (in red), how old the newest good backup of each is against what its schedule says, and what to do.
//! What is decided is here, kept apart from drawing; reading only.

use super::argo::{cause, Cause};
use super::face::{many, Side};
use super::look::{look_card, worst_first as looks_worst, Look};
use super::ops::{ns_of, obj, summary, table, text, worst_first, Item};
use super::opnet::newest;
use super::podxray::Go;
use super::work::name_of;
use super::*;

const BACKUPS: &str = "backups.velero.io";
const SCHEDULES: &str = "schedules.velero.io";
const LOCATIONS: &str = "backupstoragelocations.velero.io";
const POLICIES: &str = "policies.config.kio.kasten.io";
const ACTIONS: &str = "backupactions.actions.kio.kasten.io";

// ---------- schedules in words ----------

/// How many values a cron field matches out of `total`: "*", "*/5", "1-5", "1,15", "3". None for what isn't understood.
fn field_count(f: &str, total: u32) -> Option<u32> {
    let mut n = 0;
    for part in f.split(',') {
        let (range, step) = match part.split_once('/') {
            Some((r, s)) => (r, s.parse::<u32>().ok().filter(|s| *s > 0)?),
            None => (part, 1),
        };
        let size = if range == "*" || range == "?" {
            total
        } else if let Some((a, b)) = range.split_once('-') {
            let (a, b) = (a.parse::<u32>().ok()?, b.parse::<u32>().ok()?);
            if b < a {
                return None;
            }
            b - a + 1
        } else {
            range.parse::<u32>().ok()?;
            if part.contains('/') { total } else { 1 }
        };
        n += size.div_ceil(step).max(1);
    }
    Some(n.min(total))
}

/// "6h", "1h30m", "45s" (as `@every` takes) in seconds.
fn short_duration(s: &str) -> Option<i64> {
    let (mut total, mut num) = (0i64, String::new());
    for c in s.trim().chars() {
        if c.is_ascii_digit() {
            num.push(c);
        } else {
            let n: i64 = num.parse().ok()?;
            num.clear();
            total += n * match c {
                's' => 1,
                'm' => 60,
                'h' => 3600,
                _ => return None,
            };
        }
    }
    (num.is_empty() && total > 0).then_some(total)
}

/// How often a cron schedule runs, on average, in seconds: Velero's (five fields), CloudNativePG's (six, with the
/// seconds first) and the `@daily` words. None when it isn't understood.
pub(super) fn schedule_every(expr: &str) -> Option<i64> {
    let e = expr.trim();
    if let Some(r) = e.strip_prefix("@every ") {
        return short_duration(r);
    }
    match e {
        "@hourly" => return Some(3600),
        "@daily" | "@midnight" => return Some(86_400),
        "@weekly" => return Some(7 * 86_400),
        "@monthly" => return Some(2_629_800),
        "@yearly" | "@annually" => return Some(31_557_600),
        _ => {}
    }
    let f: Vec<&str> = e.split_whitespace().collect();
    let (sec, f) = match f.len() {
        5 => (1, f),
        6 => (field_count(f[0], 60)?, f[1..].to_vec()),
        _ => return None,
    };
    let (min, hour) = (field_count(f[0], 60)?, field_count(f[1], 24)?);
    let months = field_count(f[3], 12)? as f64;
    let (dom_all, dow_all) = (matches!(f[2], "*" | "?"), matches!(f[4], "*" | "?"));
    let days = if !dow_all && dom_all {
        (365.25 / 7.0) * field_count(f[4], 7)? as f64 * months / 12.0
    } else if !dom_all {
        months * field_count(f[2], 31)? as f64
    } else {
        365.25 * months / 12.0
    };
    let runs = (sec * min * hour) as f64 * days;
    (runs > 0.0).then(|| ((31_557_600.0 / runs) as i64).max(1))
}

/// "every 24 hours", "every 15 minutes", "every week".
pub(super) fn every_words(secs: i64) -> String {
    let plural = |n: i64, w: &str| if n == 1 { format!("every {w}") } else { format!("every {n} {w}s") };
    if secs < 3600 {
        plural((secs as f64 / 60.0).round().max(1.0) as i64, "minute")
    } else if secs < 2 * 86_400 {
        plural((secs as f64 / 3600.0).round() as i64, "hour")
    } else if secs == 7 * 86_400 {
        "every week".into()
    } else if secs < 21 * 86_400 {
        plural((secs as f64 / 86_400.0).round() as i64, "day")
    } else if secs < 60 * 86_400 {
        "every month".into()
    } else {
        plural((secs as f64 / 2_629_800.0).round() as i64, "month")
    }
}

/// How old a backup may be before it counts as late: one and a half times the period and a little more (a backup
/// takes time). Without a schedule known, two days.
pub(super) fn allowed_age(period: Option<i64>) -> i64 {
    period.map(|p| p * 3 / 2 + 3600).unwrap_or(2 * 86_400)
}

// ---------- what a message from the store means ----------

/// What an error from a backup store or a backup tool means, for the cases people meet most. The first rule that fits
/// wins: (title, what it means, what to do).
pub(super) fn explain_store(msg: &str) -> Option<(&'static str, &'static str, &'static str)> {
    let m = msg.to_lowercase();
    let has = |any: &[&str]| any.iter().any(|n| m.contains(n));
    Some(if has(&["no profile found", "profile not found", "no location profile"]) {
        ("No location profile", "Kasten has no profile that says where to put the backup.", "Add a location profile in Kasten's settings and name it in the policy.")
    } else if has(&["accessdenied", "access denied", "invalidaccesskey", "signaturedoesnotmatch", "forbidden", "status code: 403", "unauthorized", "invalid credentials"]) {
        ("The store refused the credentials", "The place backups are kept answered, but not to the key it was given: it is wrong, expired or may not write there.", "Check the credentials secret of the storage location (or the profile) against what the store accepts, and that the key may write to the bucket.")
    } else if has(&["nosuchbucket", "no such bucket", "bucket does not exist", "bucket not found"]) {
        ("The bucket isn't there", "The storage location names a bucket the store doesn't have.", "Create the bucket, or correct its name in the storage location.")
    } else if has(&["x509", "certificate signed by unknown", "tls:", "certificate has expired"]) {
        ("The store's certificate isn't trusted", "The store answers with a certificate this side doesn't trust (a private authority, or one that ran out).", "Give Velero the store's CA (caCert of the location) or renew the store's certificate.")
    } else if has(&["no such host", "connection refused", "dial tcp", "i/o timeout", "connection reset", "name resolution"]) {
        ("The store can't be reached", "The address of the storage couldn't be reached from the cluster: wrong address, DNS, a firewall or the store is down.", "Check the address of the storage location, and try it from a pod in the cluster; look at network policies and egress rules.")
    } else if has(&["is unavailable", "is currently unavailable", "unavailable"]) && has(&["storage location", "backupstoragelocation", "backup storage"]) {
        ("The storage location is unavailable", "Velero checks the place backups are kept every minute and it didn't answer, so it can't write or read backups.", "Look at the storage location below: its message says why (credentials, bucket, address). Backups continue by themselves once it is fine.")
    } else if has(&["timed out", "timeout", "deadline exceeded", "context deadline"]) {
        ("It took too long", "The backup was stopped because a step ran past its time limit (a big volume, a slow store, a snapshot that didn't finish).", "See which step it was in the backup's log. Raise the time limit (itemOperationTimeout, csiSnapshotTimeout) or look at why the store or the snapshot is slow.")
    } else if has(&["volumesnapshot", "snapshot", "csi"]) {
        ("A volume snapshot failed", "The storage driver couldn't take the snapshot of a disk, so the disk isn't in the backup.", "Check that a VolumeSnapshotClass exists for the driver and that the driver's pods are running; look at the VolumeSnapshot's events.")
    } else if has(&["no space", "quota", "storage full", "entitytoolarge"]) {
        ("The store is full", "The store has no room (or no quota left) for the backup.", "Free room: delete old backups or raise the quota of the bucket.")
    } else {
        return None;
    })
}

// ---------- backups that failed ----------

/// One backup (or a run of them) that failed, and is the newest word on it: nothing later of its schedule finished.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Failure {
    /// "Velero" or "Kasten".
    pub tool: &'static str,
    /// Its schedule, policy or own name: what repeats.
    pub group: String,
    pub name: String,
    /// The namespace the object is in (Velero's own namespace, or the app's for Kasten).
    pub ns: String,
    pub at: Option<i64>,
    /// How many times in a row it failed.
    pub times: usize,
    /// The namespaces it was for; empty is all of them.
    pub covers: Vec<String>,
    pub cause: Cause,
}

fn velero_failed_phase(p: &str) -> bool {
    matches!(p, "Failed" | "PartiallyFailed" | "FailedValidation")
}

fn when_of(b: &Value) -> Option<i64> {
    let s = &b["status"];
    pod::time_of(&s["completionTimestamp"]).or(pod::time_of(&s["startTimestamp"])).or(pod::time_of(&b["metadata"]["creationTimestamp"]))
}

fn velero_cause(b: &Value) -> Cause {
    let st = &b["status"];
    let phase = st["phase"].as_str().unwrap_or("");
    let verrs: Vec<&str> = st["validationErrors"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
    let said = if verrs.is_empty() { text(&st["failureReason"]) } else { verrs.join("; ") };
    let name = name_of(b);
    if let Some((t, w, d)) = explain_store(&said) {
        return cause(if phase == "PartiallyFailed" { Tone::Warning } else { Tone::Danger }, t, w, &said, d);
    }
    match phase {
        "FailedValidation" => cause(Tone::Danger, "Velero refused the backup before it started", "It checked the backup's settings and found a problem, so nothing was saved.", &said, "Read the message: fix the backup, or the template of its schedule."),
        "PartiallyFailed" => {
            let (e, w) = (st["errors"].as_i64().unwrap_or(0), st["warnings"].as_i64().unwrap_or(0));
            cause(
                Tone::Warning,
                format!("Finished with {}", if e > 0 { many(e, "error") } else { "errors".to_string() }),
                format!("Most of it was saved, but some items or volumes weren't{}. A restore would miss them.", if w > 0 { format!(" ({})", many(w, "warning")) } else { String::new() }),
                &said,
                format!("Read what failed: velero backup logs {name}. Often a volume that couldn't be snapshotted or an item the cluster refused."),
            )
        }
        _ => cause(Tone::Danger, "The backup failed", "Velero stopped before it finished, so this run saved nothing complete.", &said, format!("Read why: velero backup logs {name}, and look at the storage location below.")),
    }
}

/// The Velero backups that failed and that nothing later of their schedule has made good, one per schedule (or per
/// backup made by hand, for two days), the newest first.
pub(super) fn velero_failures(backups: &[Value], now: i64) -> Vec<Failure> {
    let mut groups: HashMap<String, Vec<&Value>> = HashMap::new();
    for b in backups {
        let g = b["metadata"]["labels"]["velero.io/schedule-name"].as_str().map(String::from).unwrap_or_else(|| name_of(b).to_string());
        groups.entry(g).or_default().push(b);
    }
    let mut out = vec![];
    for (group, list) in groups {
        let good = list.iter().filter(|b| b["status"]["phase"] == "Completed").filter_map(|b| when_of(b)).max();
        let mut bad: Vec<(i64, &Value)> = list.iter().filter(|b| velero_failed_phase(b["status"]["phase"].as_str().unwrap_or(""))).filter_map(|b| Some((when_of(b)?, *b))).filter(|(t, _)| good.map(|g| *t > g).unwrap_or(true)).collect();
        bad.sort_by_key(|x| std::cmp::Reverse(x.0));
        let by_hand = !list[0]["metadata"]["labels"]["velero.io/schedule-name"].is_string();
        let Some((t, b)) = bad.first().copied() else { continue };
        if by_hand && now - t > 2 * 86_400 {
            continue;
        }
        let covers = b["spec"]["includedNamespaces"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).filter(|x| x != "*").collect();
        out.push(Failure { tool: "Velero", group, name: name_of(b).into(), ns: ns_of(b).into(), at: Some(t), times: bad.len(), covers, cause: velero_cause(b) });
    }
    out.sort_by(|a, b| b.at.cmp(&a.at).then(a.group.cmp(&b.group)));
    out
}

/// Kasten's failed actions as read for the page: `{ns, name, at, policy, message}`; the ones nothing later of that
/// namespace's restore points has made good, one per policy (or namespace), the newest first.
pub(super) fn kasten_failures(failed: &[Value], points: &[Value]) -> Vec<Failure> {
    let mut groups: HashMap<String, Vec<&Value>> = HashMap::new();
    for f in failed {
        let g = f["policy"].as_str().filter(|p| !p.is_empty()).map(String::from).unwrap_or_else(|| text(&f["ns"]));
        groups.entry(g).or_default().push(f);
    }
    let mut out = vec![];
    for (group, list) in groups {
        let good = |ns: &str| points.iter().filter(|p| p["ns"].as_str() == Some(ns)).filter_map(|p| pod::time_of(&p["at"])).max();
        let mut bad: Vec<(i64, &Value)> = list.iter().filter_map(|f| Some((pod::time_of(&f["at"])?, *f))).filter(|(t, f)| good(f["ns"].as_str().unwrap_or("")).map(|g| *t > g).unwrap_or(true)).collect();
        bad.sort_by_key(|x| std::cmp::Reverse(x.0));
        let Some((t, f)) = bad.first().copied() else { continue };
        let said = text(&f["message"]);
        let c = match explain_store(&said) {
            Some((t, w, d)) => cause(Tone::Danger, t, w, &said, d),
            None => cause(Tone::Danger, "The backup failed", "Kasten tried the backup and one of its steps failed for good.", &said, "Open the action in Kasten's dashboard: each step and its error are listed there."),
        };
        let mut covers: Vec<String> = bad.iter().map(|(_, f)| text(&f["ns"])).collect();
        covers.sort();
        covers.dedup();
        out.push(Failure { tool: "Kasten", group, name: text(&f["name"]), ns: text(&f["ns"]), at: Some(t), times: bad.len(), covers, cause: c });
    }
    out.sort_by(|a, b| b.at.cmp(&a.at).then(a.group.cmp(&b.group)));
    out
}

// ---------- storage locations and schedules ----------

/// A Velero storage location that can't be used: the reason people want first, since every backup depends on it.
pub(super) fn location_cause(l: &Value) -> Option<Cause> {
    if l["status"]["phase"].as_str() != Some("Unavailable") {
        return None;
    }
    let said = text(&l["status"]["message"]);
    Some(match explain_store(&said) {
        Some((t, w, d)) => cause(Tone::Danger, t, w, &said, d),
        None => cause(Tone::Danger, "The storage location is unavailable", "Velero checks the place backups are kept every minute and it didn't answer, so nothing can be written or read there.", &said, "Read its message; check the address, the bucket and the credentials secret of the location."),
    })
}

/// A Velero schedule that doesn't do its job: paused, refused, or silent for longer than it should be.
pub(super) fn schedule_cause(s: &Value, now: i64) -> Option<Cause> {
    let name = name_of(s);
    if s["spec"]["paused"] == true {
        return Some(cause(Tone::Warning, "Paused", format!("Schedule {name} is paused, so it starts no backups."), "", format!("Resume it when backups should run again: velero schedule unpause {name}.")));
    }
    let verrs: Vec<&str> = s["status"]["validationErrors"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
    if s["status"]["phase"] == "FailedValidation" || !verrs.is_empty() {
        return Some(cause(Tone::Danger, "Refused by Velero", format!("Velero checked schedule {name} and found a problem, so it starts no backups."), &verrs.join("; "), "Fix what the message says (often the cron expression or the template)."));
    }
    let period = schedule_every(s["spec"]["schedule"].as_str().unwrap_or(""))?;
    let last = pod::time_of(&s["status"]["lastBackup"]);
    let made = pod::time_of(&s["metadata"]["creationTimestamp"]);
    let silent = match (last, made) {
        (Some(t), _) => (now - t > allowed_age(Some(period)) * 2).then(|| format!("It started its last backup {} ago; it should run {}.", kube::human_duration(now - t), every_words(period))),
        (None, Some(m)) => (now - m > allowed_age(Some(period)) * 2).then(|| format!("It has never started a backup in the {} since it was made; it should run {}.", kube::human_duration(now - m), every_words(period))),
        _ => None,
    }?;
    Some(cause(Tone::Warning, "It has gone quiet", silent, "", "Look at Velero's pods and its log: a schedule that stops firing usually means the controller isn't running."))
}

// ---------- what covers a namespace ----------

/// Does a Velero backup or schedule spec take this namespace in?
pub(super) fn velero_covers(spec: &Value, ns: &str) -> bool {
    let list = |k: &str| -> Vec<&str> { spec[k].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect() };
    let (inc, exc) = (list("includedNamespaces"), list("excludedNamespaces"));
    (inc.is_empty() || inc.contains(&"*") || inc.contains(&ns)) && !exc.contains(&ns)
}

/// Does a Kasten policy name this namespace (by its `k10.kasten.io/appNamespace` selector)?
pub(super) fn kasten_covers(p: &Value, ns: &str) -> bool {
    let sel = &p["spec"]["selector"];
    sel["matchExpressions"].as_array().into_iter().flatten().any(|e| e["key"] == "k10.kasten.io/appNamespace" && e["operator"] == "In" && e["values"].as_array().into_iter().flatten().any(|v| v.as_str() == Some(ns))) || sel["matchLabels"]["k10.kasten.io/appNamespace"].as_str() == Some(ns)
}

/// What the cover of a namespace is worked out from.
pub(super) struct Sources<'a> {
    pub velero: &'a [Value],
    pub schedules: &'a [Value],
    /// Kasten's restore points: `{ns, name, at}`.
    pub points: &'a [Value],
    pub policies: &'a [Value],
    pub failures: &'a [Failure],
}

/// What backs up a namespace and how it is doing.
#[derive(Debug, PartialEq)]
pub(super) struct Cover {
    pub tone: Tone,
    /// The newest good backup, short ("3 hours old", "no backup").
    pub word: String,
    /// What made it ("Velero daily").
    pub by: String,
    /// What is set to make the next ("daily, every 24 hours", "nothing").
    pub runs: String,
    /// Nothing at all backs it up, and nothing ever did.
    pub uncovered: bool,
    /// Its cause is a failed backup (which is listed with its reason in the first card already).
    pub failing: bool,
    /// Why it is not well, and what to do (None when it is).
    pub cause: Option<Cause>,
}

pub(super) fn cover(ns: &str, s: &Sources, now: i64) -> Cover {
    // What is set to make backups of it.
    let mut runs: Vec<(String, Option<i64>, bool)> = vec![];
    for x in s.schedules.iter().filter(|x| velero_covers(&x["spec"]["template"], ns)) {
        runs.push((format!("Velero {}", name_of(x)), schedule_every(x["spec"]["schedule"].as_str().unwrap_or("")), x["spec"]["paused"] == true));
    }
    for p in s.policies.iter().filter(|p| kasten_covers(p, ns)) {
        let f = p["spec"]["frequency"].as_str().unwrap_or("");
        if f != "@onDemand" {
            runs.push((format!("Kasten {}", name_of(p)), schedule_every(f), false));
        }
    }
    let live: Vec<&(String, Option<i64>, bool)> = runs.iter().filter(|r| !r.2).collect();
    let period = live.iter().filter_map(|r| r.1).min();
    let runs_words = if runs.is_empty() {
        "nothing".to_string()
    } else {
        runs.iter().map(|r| format!("{}{}", r.0, if r.2 { " (paused)" } else { "" })).collect::<Vec<_>>().join(", ") + &period.map(|p| format!(", {}", every_words(p))).unwrap_or_default()
    };
    let good = newest(ns, s.velero.iter(), s.points);
    let failing = s.failures.iter().filter(|f| f.covers.is_empty() || f.covers.iter().any(|c| c == ns)).filter(|f| f.tool == "Kasten" || velero_covers(&serde_json::json!({"includedNamespaces": f.covers}), ns)).find(|f| match (&good, f.at) {
        (Some(g), Some(t)) => t > g.0,
        _ => true,
    });
    let (word, by) = match &good {
        Some((t, by)) => (format!("{} old", kube::human_duration((now - t).max(0))), by.clone()),
        None => ("no backup".to_string(), String::new()),
    };
    let mk = |tone: Tone, cause: Option<Cause>| Cover { tone, word: word.clone(), by: by.clone(), runs: runs_words.clone(), uncovered: false, failing: false, cause };
    match good {
        Some((t, _)) => {
            let age = now - t;
            let allowed = allowed_age(period);
            if let Some(f) = failing {
                let mut c = f.cause.clone();
                c.title = format!("{}, and the newest backup is {} old", c.title, kube::human_duration(age.max(0)));
                Cover { failing: true, ..mk(if age > allowed { Tone::Danger } else { Tone::Warning }, Some(c)) }
            } else if period.is_some() && age > allowed * 3 / 2 {
                mk(Tone::Danger, Some(cause(Tone::Danger, format!("The newest backup is {} old", kube::human_duration(age)), late_why(period, &runs, runs_words.as_str()), "", late_todo(runs.is_empty()))))
            } else if age > allowed {
                mk(Tone::Warning, Some(cause(Tone::Warning, format!("The newest backup is {} old", kube::human_duration(age)), late_why(period, &runs, runs_words.as_str()), "", late_todo(runs.is_empty()))))
            } else {
                mk(Tone::Success, None)
            }
        }
        None => {
            // A one-off backup that failed (nothing set to repeat it) doesn't make a namespace "covered".
            if let (Some(f), false) = (failing, runs.is_empty()) {
                Cover { failing: true, ..mk(Tone::Danger, Some(f.cause.clone())) }
            } else if runs.is_empty() {
                Cover { uncovered: true, ..mk(Tone::Danger, Some(cause(Tone::Danger, "Nothing backs it up", "No Velero schedule or Kasten policy takes this namespace in, and no backup of it exists.", "", "Add it to a Velero schedule (includedNamespaces) or to a Kasten policy, then check that the first backup finishes."))) }
            } else if live.is_empty() {
                mk(Tone::Danger, Some(cause(Tone::Danger, "Its schedule is paused", format!("{} would back it up but is paused, so nothing runs and no backup exists.", runs[0].0), "", "Resume the schedule when backups should run again.")))
            } else {
                mk(Tone::Warning, Some(cause(Tone::Warning, "No backup has finished yet", format!("It is set to be backed up ({runs_words}), but no finished backup of it is known."), "", "Wait for the first run, or start one by hand and watch that it finishes.")))
            }
        }
    }
}

fn late_why(period: Option<i64>, runs: &[(String, Option<i64>, bool)], words: &str) -> String {
    match (period, runs.is_empty()) {
        (Some(p), _) => format!("It is set to run {} ({words}), so a newer one is overdue.", every_words(p)),
        (None, true) => "Nothing is set to make the next one: backups of it only happen when someone starts one.".to_string(),
        (None, false) => format!("{words} is set to make it, but its schedule isn't known to Kubedog, so two days is taken as late."),
    }
}

fn late_todo(none: bool) -> &'static str {
    if none {
        "Add a schedule (Velero) or a policy (Kasten) that takes it in."
    } else {
        "Look at the schedule: paused, failing, or the controller not running. A failed backup below says why."
    }
}

// ---------- the page ----------

impl KubedogApp {
    /// Kasten's restore points and its failed actions, per cluster. A Velero-only cluster asks nothing.
    pub(super) fn ask_kasten(&mut self, force: bool) {
        if self.crd_index(POLICIES).is_none() {
            return;
        }
        let actions = self.crd_index(ACTIONS).is_some();
        for c in self.active.clone() {
            let ctx = c.clone();
            let (reach, seen) = (self.reach(&c), self.namespaces.get(&c).cloned().unwrap_or_default());
            self.ask(&format!("kasten|{c}"), 60, force, move |k| {
                let mut items = vec![];
                for j in reach.each(k, &ctx, false, &seen, |ns| scope::get_args(&ctx, "restorepoints.apps.kio.kasten.io", ns, &["-o", "json"]))? {
                    items.extend(kube::parse_items(&j)?);
                }
                let points: Vec<Value> = items.iter().map(|o| serde_json::json!({"ns": o["metadata"]["namespace"], "name": o["metadata"]["name"], "at": o["metadata"]["creationTimestamp"]})).collect();
                // The actions that failed: only a few facts of each (no spec, no details).
                let (mut failed, mut why) = (vec![], Value::Null);
                if actions {
                    match reach.each(k, &ctx, false, &seen, |ns| scope::get_args(&ctx, ACTIONS, ns, &["-o", "json"])) {
                        Ok(list) => {
                            for j in list {
                                for o in kube::parse_items(&j)? {
                                    if o["status"]["state"] == "Failed" {
                                        failed.push(serde_json::json!({
                                            "ns": o["metadata"]["namespace"], "name": o["metadata"]["name"], "policy": o["metadata"]["labels"]["k10.kasten.io/policyName"],
                                            "at": o["status"]["endTime"].as_str().or(o["status"]["startTime"].as_str()).or(o["metadata"]["creationTimestamp"].as_str()),
                                            "message": o["status"]["error"]["message"],
                                        }));
                                    }
                                }
                            }
                        }
                        Err(e) => why = Value::String(e),
                    }
                }
                Ok(serde_json::json!({"points": points, "failed": failed, "failed_error": why}).to_string())
            });
        }
    }

    pub(super) fn backups_page(&mut self, ui: &mut Ui) -> Option<Go> {
        let mut go = None;
        let now = kube::now_secs();
        let mut items: Vec<Item> = vec![];
        let mut notes = vec![];
        // The lines of the two cards: what failed or went quiet, and the disks nothing backs up.
        let mut trouble: Vec<Look> = vec![];
        let mut bare: Vec<Look> = vec![];
        let multi = self.active.len() > 1;
        let named = |c: &str, n: String| if multi { format!("{} · {n}", ctx_label(c)) } else { n };
        for c in self.active.clone().iter().filter(|c| self.ctx_shown(c)) {
            let velero = self.op_all(c, BACKUPS).to_vec();
            let (schedules, locations, policies) = (self.op_all(c, SCHEDULES).to_vec(), self.op_all(c, LOCATIONS).to_vec(), self.op_all(c, POLICIES).to_vec());
            let (mut points, mut failed): (Vec<Value>, Vec<Value>) = (vec![], vec![]);
            match self.answer(&format!("kasten|{c}")) {
                Some(Ok(Value::Array(l))) => points = l.clone(),
                Some(Ok(v)) => {
                    points = v["points"].as_array().cloned().unwrap_or_default();
                    failed = v["failed"].as_array().cloned().unwrap_or_default();
                    if let Some(e) = v["failed_error"].as_str() {
                        notes.push(format!("{}Kasten's failed actions couldn't be read: {}", if multi { format!("{}: ", ctx_label(c)) } else { String::new() }, if is_refusal(e) { "your account can't see them".to_string() } else { truncate(e, 160) }));
                    }
                }
                Some(Err(e)) => notes.push(format!("{}: Kasten's restore points couldn't be read: {}", ctx_label(c), truncate(e, 160))),
                _ => {}
            }
            let mut fails = velero_failures(&velero, now);
            fails.extend(kasten_failures(&failed, &points));
            fails.sort_by(|a, b| b.at.cmp(&a.at));
            for l in &locations {
                if let Some(cz) = location_cause(l) {
                    trouble.push(Look { tone: cz.tone, name: named(c, format!("Storage location {}", name_of(l))), state: "unavailable".into(), cause: cz, tip: String::new(), go: self.custom_go(c, LOCATIONS, l) });
                }
            }
            for f in &fails {
                let (key, probe) = if f.tool == "Velero" { (BACKUPS, serde_json::json!({"metadata": {"name": f.name, "namespace": f.ns}})) } else { (ACTIONS, serde_json::json!({"metadata": {"name": f.name, "namespace": f.ns}})) };
                let what = if f.tool == "Velero" && f.group != f.name { format!("{} backups of schedule {}", f.tool, f.group) } else if f.tool == "Kasten" && !f.group.is_empty() && f.group != f.ns { format!("{} backups of policy {}", f.tool, f.group) } else { format!("{} backup {}", f.tool, f.name) };
                let state = format!("{}{}", if f.times > 1 { format!("failed {}×, ", f.times) } else { "failed ".to_string() }, super::ops::ago(now, f.at));
                let tip = format!("Newest: {} {}{}", f.name, super::ops::ago(now, f.at), if f.covers.is_empty() { String::new() } else { format!("\nFor: {}", some_names(&f.covers)) });
                trouble.push(Look { tone: f.cause.tone, name: named(c, what), state, cause: f.cause.clone(), tip, go: self.custom_go(c, key, &probe) });
            }
            for s in &schedules {
                if let Some(cz) = schedule_cause(s, now) {
                    let mut cz = cz;
                    cz.title = format!("Schedule {}: {}", name_of(s), cz.title.to_lowercase());
                    trouble.push(Look { tone: cz.tone, name: named(c, format!("Velero schedule {}", name_of(s))), state: String::new(), cause: cz, tip: String::new(), go: self.custom_go(c, SCHEDULES, s) });
                }
            }
            let mut by: HashMap<&str, (usize, f64)> = HashMap::new();
            for p in self.refs(c, Kind::PersistentVolumeClaims, "").unwrap_or_default() {
                let e = by.entry(ns_of(p)).or_default();
                e.0 += 1;
                e.1 += resources::mem_bytes(p["status"]["capacity"]["storage"].as_str().unwrap_or(""));
            }
            let src = Sources { velero: &velero, schedules: &schedules, points: &points, policies: &policies, failures: &fails };
            for (ns, (n, size)) in by.into_iter().filter(|x| self.ns_ok(x.0)) {
                let cv = cover(ns, &src, now);
                let name = named(c, ns.to_string());
                let tip = cv.cause.as_ref().map(|c| format!("{}\n{}\nWhat to do: {}", c.title, c.why, c.todo)).unwrap_or_default();
                let go_ns = Some(obj(c, Kind::Namespaces, "", ns));
                if cv.uncovered {
                    let mut cz = cv.cause.clone().unwrap();
                    cz.why = format!("It has {} ({}) and {}", many(n as i64, "disk"), gib(size), cz.why.replacen("No ", "no ", 1));
                    bare.push(Look { tone: Tone::Danger, name: name.clone(), state: "no backup".into(), cause: cz, tip: String::new(), go: go_ns.clone() });
                } else if let Some(cz) = cv.cause.clone().filter(|_| !cv.failing) {
                    // Old or not started: a failing one is in the first card already, with its reason.
                    trouble.push(Look { tone: cz.tone, name: name.clone(), state: cv.word.clone(), cause: cz, tip: String::new(), go: go_ns.clone() });
                }
                items.push(Item::new(cv.tone, vec![name, cv.word.clone(), cv.by.clone(), cv.runs.clone(), many(n as i64, "claim"), gib(size)]).tip(tip).go(go_ns));
            }
        }
        let none = [BACKUPS, POLICIES].iter().all(|k| self.crd_index(k).is_none());
        let mut f = summary(&items, "namespace");
        if none {
            f.tone = Tone::Muted;
            f.head = "Neither Velero nor Kasten is here".into();
            f.pills.clear();
        } else {
            let failed = trouble.iter().filter(|t| t.state.starts_with("failed")).count();
            if failed > 0 {
                f.pills.push((format!("● {} failing", many(failed as i64, "backup source")), DANGER(), "Backups or schedules that failed and nothing later made good".into()));
            }
            if !bare.is_empty() {
                f.pills.push((format!("● {} with no backup", many(bare.len() as i64, "namespace")), DANGER(), "Namespaces with disks that nothing backs up".into()));
            }
            if !bare.is_empty() && f.tone != Tone::Danger {
                f.tone = Tone::Danger;
                f.head = format!("{} with disks and no backup", many(bare.len() as i64, "namespace"));
            }
        }
        f.notes = notes;
        face::show(ui, &f, Side::None);
        ui.add_space(10.0);
        self.bad_switch(ui);
        if !none {
            looks_worst(&mut trouble);
            looks_worst(&mut bare);
            let q = self.search_words();
            let keep = |l: &Look| q.is_empty() || l.name.to_lowercase().contains(&q) || l.cause.title.to_lowercase().contains(&q);
            trouble.retain(|l| keep(l));
            bare.retain(|l| keep(l));
            go = look_card(ui, "Failed, paused or late", "the worst first: why, and what to do", &trouble, 6).or(go);
            go = look_card(ui, "Disks nobody backs up", "namespaces with claims that no schedule or policy takes in", &bare, 6).or(go);
            let mut items = self.op_filter(items);
            worst_first(&mut items);
            go = table(ui, "What's covered", "namespaces with disks: their newest good backup, and what is set to make the next", &[("Namespace", 0.22), ("Newest", 0.14), ("By", 0.2), ("Next ones", 0.28), ("Claims", 0.08), ("Size", 0.08)], &items, 100, &self.active.iter().find_map(|c| self.missing(c, Kind::PersistentVolumeClaims)).unwrap_or("None have disks.".into())).or(go);
        }
        go=self.diagnostic_tables(ui, std::iter::once("restores.velero.io"),true).or(go);
        for k in [SCHEDULES, BACKUPS, LOCATIONS, POLICIES, "profiles.config.kio.kasten.io"] {
            go = self.kind_table(ui, k).or(go);
        }
        go
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000;

    fn at(ago: i64) -> String {
        let t = NOW - ago;
        // civil date from days since the epoch
        let (days, rem) = (t.div_euclid(86_400), t.rem_euclid(86_400));
        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = yoe + era * 400 + (m <= 2) as i64;
        format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
    }

    fn velero(name: &str, schedule: Option<&str>, phase: &str, ago: i64, spec: Value) -> Value {
        let labels = schedule.map(|s| json!({"velero.io/schedule-name": s})).unwrap_or(json!({}));
        json!({"metadata": {"name": name, "namespace": "velero", "labels": labels}, "spec": spec, "status": {"phase": phase, "completionTimestamp": at(ago)}})
    }

    #[test]
    fn how_often_a_schedule_runs() {
        assert_eq!(schedule_every("0 0 2 * * *"), Some(86_400), "CloudNativePG: with seconds");
        assert_eq!(schedule_every("0 1 * * *"), Some(86_400), "Velero");
        assert_eq!(schedule_every("0 */6 * * *"), Some(21_600));
        assert_eq!(schedule_every("*/15 * * * *"), Some(900));
        assert_eq!(schedule_every("0 0 */15 * * *"), Some(43_200), "twice a day: 0 and 15");
        assert_eq!(schedule_every("0 3 * * 0"), Some(604_800));
        assert_eq!(schedule_every("0 3 * * 1-5").map(|s| s / 3600), Some(33), "five days a week: a little over a day");
        assert_eq!(schedule_every("0 0 1 * *").map(|s| s / 86_400), Some(30));
        assert_eq!(schedule_every("@daily"), Some(86_400));
        assert_eq!(schedule_every("@every 6h"), Some(21_600));
        assert_eq!(schedule_every("@every 1h30m"), Some(5400));
        assert_eq!(schedule_every("@onDemand"), None);
        assert_eq!(schedule_every("sometimes"), None);
        assert_eq!(schedule_every("0 0 L * *"), None, "what isn't understood is not guessed");
        assert_eq!(every_words(86_400), "every 24 hours");
        assert_eq!(every_words(900), "every 15 minutes");
        assert_eq!(every_words(3600), "every hour");
        assert_eq!(every_words(604_800), "every week");
        assert_eq!(every_words(3 * 86_400), "every 3 days");
        assert_eq!(every_words(2_629_800), "every month");
        assert_eq!(allowed_age(Some(86_400)), 86_400 * 3 / 2 + 3600);
        assert_eq!(allowed_age(None), 2 * 86_400);
    }

    #[test]
    fn what_the_store_said() {
        let t = |m: &str| explain_store(m).map(|x| x.0);
        assert_eq!(t("operation error S3: PutObject, https response error StatusCode: 403, api error AccessDenied: Access Denied"), Some("The store refused the credentials"));
        assert_eq!(t("NoSuchBucket: The specified bucket does not exist"), Some("The bucket isn't there"));
        assert_eq!(t("Get \"https://s3.example.com/\": x509: certificate signed by unknown authority"), Some("The store's certificate isn't trusted"));
        assert_eq!(t("dial tcp: lookup s3.example.com: no such host"), Some("The store can't be reached"));
        assert_eq!(t("backup storage location is currently unavailable"), Some("The storage location is unavailable"));
        assert_eq!(t("context deadline exceeded"), Some("It took too long"));
        assert_eq!(t("failed to create VolumeSnapshot"), Some("A volume snapshot failed"));
        assert_eq!(t("No profile found"), Some("No location profile"));
        assert_eq!(t("something nobody has met"), None);
        assert!(explain_store("").is_none());
    }

    #[test]
    fn failed_backups_are_listed_until_a_later_one_is_good() {
        let all = json!({});
        let b = vec![
            velero("daily-1", Some("daily"), "Completed", 4 * 86_400, all.clone()),
            velero("daily-2", Some("daily"), "Failed", 3 * 86_400, all.clone()),
            velero("daily-3", Some("daily"), "PartiallyFailed", 86_400, json!({"includedNamespaces": ["shop"]})),
            velero("weekly-1", Some("weekly"), "Failed", 2 * 86_400, all.clone()),
            velero("weekly-0", Some("weekly"), "Completed", 3 * 86_400, all.clone()),
            velero("old-by-hand", None, "Failed", 9 * 86_400, all.clone()),
            velero("by-hand", None, "Failed", 3600, all),
        ];
        let f = velero_failures(&b, NOW);
        let names: Vec<(&str, usize)> = f.iter().map(|f| (f.group.as_str(), f.times)).collect();
        assert_eq!(names, vec![("by-hand", 1), ("daily", 2), ("weekly", 1)], "{f:?}");
        let daily = f.iter().find(|f| f.group == "daily").unwrap();
        assert_eq!(daily.name, "daily-3");
        assert_eq!(daily.covers, vec!["shop".to_string()]);
        assert_eq!(daily.cause.tone, Tone::Warning, "partly failed: most was saved");
        assert!(daily.cause.todo.contains("velero backup logs daily-3"));
        // A later good one clears the schedule.
        let mut b = b;
        b.push(velero("daily-4", Some("daily"), "Completed", 3600, json!({})));
        assert!(velero_failures(&b, NOW).iter().all(|f| f.group != "daily"));
    }

    #[test]
    fn why_a_backup_failed_in_words() {
        let mut b = velero("daily-2", Some("daily"), "Failed", 3600, json!({}));
        b["status"]["failureReason"] = json!("error getting a backup store: AccessDenied: Access Denied");
        let c = velero_cause(&b);
        assert_eq!((c.tone, c.title.as_str()), (Tone::Danger, "The store refused the credentials"));
        assert!(c.said.contains("AccessDenied") && c.todo.contains("credentials"));
        let mut v = velero("x", None, "FailedValidation", 10, json!({}));
        v["status"]["validationErrors"] = json!(["includedNamespaces and excludedNamespaces overlap"]);
        let c = velero_cause(&v);
        assert_eq!(c.title, "Velero refused the backup before it started");
        assert!(c.said.contains("overlap"));
        let mut p = velero("p", None, "PartiallyFailed", 10, json!({}));
        p["status"]["errors"] = json!(3);
        assert_eq!(velero_cause(&p).title, "Finished with 3 errors");
    }

    #[test]
    fn kasten_failures_and_locations() {
        let failed = vec![
            json!({"ns": "shop", "name": "backup-a", "policy": "daily", "at": at(86_400), "message": "No profile found"}),
            json!({"ns": "shop", "name": "backup-b", "policy": "daily", "at": at(2 * 86_400), "message": "No profile found"}),
            json!({"ns": "blog", "name": "backup-c", "policy": "daily", "at": at(5 * 86_400), "message": "x"}),
        ];
        let points = vec![json!({"ns": "blog", "name": "rp", "at": at(86_400)})];
        let f = kasten_failures(&failed, &points);
        assert_eq!(f.len(), 1, "blog has a newer restore point: {f:?}");
        assert_eq!((f[0].times, f[0].cause.title.as_str(), f[0].tool), (2, "No location profile", "Kasten"));
        let l = json!({"metadata": {"name": "default"}, "status": {"phase": "Unavailable", "message": "rpc error: dial tcp 192.0.2.9:9000: connect: connection refused"}});
        let c = location_cause(&l).unwrap();
        assert_eq!(c.title, "The store can't be reached");
        assert!(location_cause(&json!({"status": {"phase": "Available"}})).is_none());
    }

    #[test]
    fn schedules_that_stop() {
        let s = |extra: Value| {
            let mut v = json!({"metadata": {"name": "daily", "creationTimestamp": at(40 * 86_400)}, "spec": {"schedule": "0 1 * * *"}, "status": {"phase": "Enabled", "lastBackup": at(3600)}});
            for (k, x) in extra.as_object().unwrap() {
                match k.as_str() {
                    "paused" => v["spec"]["paused"] = x.clone(),
                    "last" => v["status"]["lastBackup"] = x.clone(),
                    "phase" => v["status"]["phase"] = x.clone(),
                    _ => {}
                }
            }
            v
        };
        assert!(schedule_cause(&s(json!({})), NOW).is_none());
        assert_eq!(schedule_cause(&s(json!({"paused": true})), NOW).unwrap().title, "Paused");
        assert_eq!(schedule_cause(&s(json!({"phase": "FailedValidation"})), NOW).unwrap().title, "Refused by Velero");
        let quiet = schedule_cause(&s(json!({"last": at(6 * 86_400)})), NOW).unwrap();
        assert_eq!(quiet.title, "It has gone quiet");
        assert!(quiet.why.contains("every 24 hours"), "{}", quiet.why);
        assert!(schedule_cause(&s(json!({"last": at(30 * 3600)})), NOW).is_none(), "a day and a bit is on time");
    }

    fn sched(name: &str, cron: &str, include: Value, paused: bool) -> Value {
        json!({"metadata": {"name": name}, "spec": {"schedule": cron, "paused": paused, "template": {"includedNamespaces": include}}})
    }

    fn run(ns: &str, velero: Vec<Value>, schedules: Vec<Value>, failures: Vec<Failure>) -> Cover {
        cover(ns, &Sources { velero: &velero, schedules: &schedules, points: &[], policies: &[], failures: &failures }, NOW)
    }

    #[test]
    fn what_covers_a_namespace() {
        let good = |ago: i64| velero("daily-1", Some("daily"), "Completed", ago, json!({"includedNamespaces": ["shop"]}));
        let daily = || vec![sched("daily", "0 1 * * *", json!(["shop"]), false)];
        let c = run("shop", vec![good(5 * 3600)], daily(), vec![]);
        assert_eq!((c.tone, c.word.as_str(), c.by.as_str()), (Tone::Success, "5h0m old", "Velero daily-1"));
        assert!(c.runs.contains("Velero daily") && c.runs.contains("every 24 hours"), "{}", c.runs);
        assert!(c.cause.is_none() && !c.uncovered);
        // A namespace nothing takes in.
        let c = run("blog", vec![good(5 * 3600)], daily(), vec![]);
        assert_eq!((c.tone, c.uncovered, c.word.as_str(), c.runs.as_str()), (Tone::Danger, true, "no backup", "nothing"));
        assert_eq!(c.cause.as_ref().unwrap().title, "Nothing backs it up");
        // Scheduled, nothing finished yet.
        let c = run("shop", vec![], daily(), vec![]);
        assert_eq!((c.tone, c.uncovered), (Tone::Warning, false));
        assert_eq!(c.cause.unwrap().title, "No backup has finished yet");
        // Only a paused schedule.
        let c = run("shop", vec![], vec![sched("daily", "0 1 * * *", json!(["shop"]), true)], vec![]);
        assert_eq!((c.tone, c.cause.unwrap().title.as_str()), (Tone::Danger, "Its schedule is paused"));
        // A good backup that is too old for its schedule, and one that is only late.
        let c = run("shop", vec![good(3 * 86_400)], daily(), vec![]);
        assert_eq!((c.tone, c.word.as_str()), (Tone::Danger, "3d0h old"));
        let why = c.cause.unwrap();
        assert!(why.why.contains("every 24 hours") && why.title.contains("3d0h old"), "{why:?}");
        assert_eq!(run("shop", vec![good(40 * 3600)], daily(), vec![]).tone, Tone::Warning, "40 hours: late, not yet worrying");
        // No schedule known: two days is the line.
        let c = run("shop", vec![velero("manual", None, "Completed", 3 * 86_400, json!({}))], vec![], vec![]);
        assert_eq!(c.tone, Tone::Warning);
        assert!(c.cause.unwrap().why.contains("only happen when someone starts one"));
        // A failure that nothing later made good.
        let fail = || vec![Failure { tool: "Velero", group: "daily".into(), name: "daily-2".into(), ns: "velero".into(), at: Some(NOW - 3600), times: 2, covers: vec!["shop".into()], cause: cause(Tone::Danger, "The bucket isn't there", "x", "", "Create it") }];
        let c = run("shop", vec![], daily(), fail());
        assert_eq!((c.tone, c.failing, c.cause.as_ref().unwrap().title.as_str()), (Tone::Danger, true, "The bucket isn't there"));
        assert!(run("blog", vec![], vec![], fail()).uncovered, "a failure for other namespaces says nothing of this one");
        // A failed one-off backup of everything doesn't make an unscheduled namespace covered.
        let manual = vec![Failure { tool: "Velero", group: "manual".into(), name: "manual".into(), ns: "velero".into(), at: Some(NOW - 3600), times: 1, covers: vec![], cause: cause(Tone::Danger, "It took too long", "x", "", "Raise the limit") }];
        assert!(run("blog", vec![], vec![], manual).uncovered);
    }

    #[test]
    fn kasten_policies_name_namespaces() {
        let p = json!({"metadata": {"name": "daily"}, "spec": {"frequency": "@daily", "selector": {"matchExpressions": [{"key": "k10.kasten.io/appNamespace", "operator": "In", "values": ["shop", "blog"]}]}}});
        assert!(kasten_covers(&p, "shop") && !kasten_covers(&p, "other"));
        let l = json!({"spec": {"selector": {"matchLabels": {"k10.kasten.io/appNamespace": "shop"}}}});
        assert!(kasten_covers(&l, "shop"));
        let pols = [p];
        let s = Sources { velero: &[], schedules: &[], points: &[json!({"ns": "shop", "name": "rp", "at": at(3600)})], policies: &pols, failures: &[] };
        let c = cover("shop", &s, NOW);
        assert_eq!((c.tone, c.by.as_str()), (Tone::Success, "Kasten rp"));
        assert!(c.runs.contains("Kasten daily") && c.runs.contains("every 24 hours"));
        let on_demand = [json!({"metadata": {"name": "manual"}, "spec": {"frequency": "@onDemand", "selector": {"matchLabels": {"k10.kasten.io/appNamespace": "shop"}}}})];
        let s = Sources { velero: &[], schedules: &[], points: &[], policies: &on_demand, failures: &[] };
        assert!(cover("shop", &s, NOW).uncovered, "a policy that runs only when asked backs nothing up by itself");
    }
}
