//! Postgres, the front: for every cluster whether it is well and why not in plain words, and whether it can be
//! restored (the newest good backup against what its schedule says, and whether the log of changes is archived), with
//! what to do. What is decided is here, apart from drawing; it reads what the cluster's own resources say.

use super::*;
use crate::app::argo::{cause, rank_of, Cause};
use crate::app::look::{look_card, worst_first, Look};
use crate::app::opbackup::{allowed_age, every_words, explain_store, schedule_every};

// ---------- can it be restored ----------

/// Whether a cluster can be brought back, in one verdict.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Restore {
    pub tone: Tone,
    /// For a card: "Restorable · backup 5h0m ago".
    pub short: String,
    /// The head is the title; then what it means, what was said, what to do.
    pub cause: Cause,
}

/// What the verdict is worked out from.
pub(super) struct RestoreIn<'a> {
    pub c: &'a Value,
    /// This cluster's backups and schedules; None when that list wasn't read (so nothing is said of it).
    pub backups: Option<&'a [&'a Value]>,
    pub schedules: Option<&'a [&'a Value]>,
    /// When the last WAL file was archived, when the live state says.
    pub archived_at: Option<i64>,
    pub now: i64,
}

fn cond<'a>(c: &'a Value, t: &str) -> Option<&'a Value> {
    c["status"]["conditions"].as_array()?.iter().find(|x| x["type"].as_str() == Some(t))
}

fn done_at(b: &Value) -> Option<i64> {
    b["status"]["stoppedAt"].as_str().and_then(kube::parse_time).or(b["status"]["startedAt"].as_str().and_then(kube::parse_time))
}

pub(super) fn restore(i: &RestoreIn) -> Restore {
    let (c, now) = (i.c, i.now);
    let st = &c["status"];
    let has_store = backup_store(c);
    let backups = i.backups.unwrap_or(&[]);
    let last_ok = st["lastSuccessfulBackup"].as_str().and_then(kube::parse_time).or_else(|| backups.iter().filter(|b| b["status"]["phase"].as_str() == Some("completed")).filter_map(|b| done_at(b)).max());
    // The newest backup that failed, when nothing good came after it.
    let failed = backups
        .iter()
        .filter(|b| b["status"]["phase"].as_str() == Some("failed"))
        .filter_map(|b| Some((done_at(b)?, *b)))
        .filter(|(t, _)| last_ok.map(|o| *t > o).unwrap_or(true))
        .max_by_key(|x| x.0)
        .map(|(_, b)| text_of(&b["status"]["error"]))
        .or_else(|| {
            let (bad, ok) = (st["lastFailedBackup"].as_str().and_then(kube::parse_time), last_ok);
            bad.filter(|b| ok.map(|o| *b > o).unwrap_or(true)).map(|_| String::new())
        });
    let mk = |tone: Tone, short: String, cause: Cause| Restore { tone, short, cause };
    if !has_store && backups.is_empty() && last_ok.is_none() {
        return mk(
            Tone::Danger,
            "No backup".into(),
            cause(Tone::Danger, "Nothing to restore from", "CloudNativePG has no backup store for this cluster and archives no log of changes. If its disks are lost, so is the data.", "", "Add a backup store to the cluster (spec.backup: an object store, or a volume snapshot class) and a ScheduledBackup, then start one backup and watch that it completes."),
        );
    }
    // What is set to make the next backup (None: the list of schedules wasn't read).
    let periods: Option<Vec<Option<i64>>> = i.schedules.map(|l| l.iter().filter(|s| s["spec"]["suspend"].as_bool() != Some(true)).map(|s| schedule_every(s["spec"]["schedule"].as_str().unwrap_or(""))).collect());
    let period = periods.as_ref().and_then(|p| p.iter().flatten().min().copied());
    let none_scheduled = periods.as_ref().map(|p| p.is_empty()).unwrap_or(false);
    let Some(t) = last_ok else {
        let said = failed.clone().unwrap_or_default();
        let (title, why, todo) = match explain_store(&said) {
            Some((t, w, d)) if !said.is_empty() => (format!("No backup has finished: {}", t.to_lowercase()), w.to_string(), d.to_string()),
            _ if failed.is_some() => ("No backup has finished: the ones tried failed".to_string(), "A backup store is set up and backups were tried, but every one failed.".to_string(), "Open the backups below: the newest one's error says why. Back up now once it is fixed.".to_string()),
            _ => (
                "No backup has finished".to_string(),
                "A backup store is set up, but no finished backup is known.".to_string(),
                if none_scheduled { "Add a ScheduledBackup, or press Back up now, and watch that it completes.".to_string() } else { "Wait for the first scheduled run, or press Back up now, and watch that it completes.".to_string() },
            ),
        };
        return mk(Tone::Danger, "No backup has finished".into(), cause(Tone::Danger, title, why, &said, todo));
    };
    let age = (now - t).max(0);
    let ago = kube::human_duration(age);
    let sched = period.map(|p| format!("the schedule says {}", every_words(p)));
    // The log of changes: without it only the moment of the last backup can be restored.
    let arch = if has_store { cond(c, "ContinuousArchiving") } else { None };
    if let Some(a) = arch.filter(|a| a["status"].as_str() == Some("False")) {
        let said = text_of(&a["message"]);
        let why_todo = match explain_store(&said) {
            Some((_, _, d)) => d.to_string(),
            None => "Read the logs of the primary instance: the archive command's error says why. Until it works the log of changes piles up on the disk.".to_string(),
        };
        return mk(
            Tone::Danger,
            format!("Restorable only to the last backup, {ago} ago"),
            cause(Tone::Danger, format!("Restorable only to the last backup, {ago} ago"), "Archiving of the log of changes (WAL) is failing, so nothing written after that backup can be replayed: a restore would lose all of it.", &said, why_todo),
        );
    }
    let late = match (period, i.schedules.is_some()) {
        (Some(p), _) => age > allowed_age(Some(p)),
        (None, false) => age > 26 * 3600,
        (None, true) => false,
    };
    if late {
        let hard = match period {
            Some(p) => age > allowed_age(Some(p)) * 3 / 2,
            None => age > 48 * 3600,
        };
        let title = format!("Last backup is {ago} old{}", sched.as_ref().map(|s| format!(", {s}")).unwrap_or_default());
        let last_sched = i.schedules.and_then(|l| l.iter().filter_map(|s| s["status"]["lastScheduleTime"].as_str().and_then(kube::parse_time)).max());
        let (why, said, todo) = if let Some(m) = failed.as_ref() {
            match explain_store(m) {
                Some((t, _, d)) if !m.is_empty() => (format!("The newest backup failed: {}.", t.to_lowercase()), m.clone(), d.to_string()),
                _ => ("The newest backup failed, so the one before it is still the last that can be restored.".to_string(), m.clone(), "Open the backups below: the newest one's error says why.".to_string()),
            }
        } else if let Some(l) = last_sched.filter(|l| now - l > allowed_age(period)) {
            (format!("The schedule hasn't started a backup since {} ago: the operator may not be running, or the cluster was hibernated.", kube::human_duration((now - l).max(0))), String::new(), "Check the CloudNativePG operator's pods (usually in the namespace cnpg-system).".to_string())
        } else {
            ("Backups are started but none has finished since.".to_string(), String::new(), "Look at the newest backups below: one that is stuck running, or failing, says why.".to_string())
        };
        return mk(if hard { Tone::Danger } else { Tone::Warning }, format!("Backup {ago} old{}", period.map(|p| format!(", due {}", every_words(p))).unwrap_or_default()), cause(if hard { Tone::Danger } else { Tone::Warning }, title, why, &said, todo));
    }
    if none_scheduled {
        return mk(
            Tone::Warning,
            format!("Backup {ago} ago, none scheduled"),
            cause(Tone::Warning, format!("Last backup {ago} ago, and nothing schedules the next"), "There is no ScheduledBackup for this cluster (or it is suspended), so backups only happen when someone starts one.", "", "Add a ScheduledBackup for this cluster."),
        );
    }
    let mut why = vec![];
    if let Some(s) = &sched {
        why.push(format!("{}.", capital(s)));
    }
    match arch {
        Some(_) => why.push(match i.archived_at {
            Some(a) => format!("The log of changes is archived (the last file {} ago), so it can also be restored to a moment after that backup.", kube::human_duration((now - a).max(0))),
            None => "The log of changes is archived, so it can also be restored to a moment after that backup.".into(),
        }),
        None if has_store => {}
        None => why.push("No log of changes is archived: only the moment of a backup can be restored.".into()),
    }
    mk(Tone::Success, format!("Restorable · backup {ago} ago"), cause(Tone::Success, format!("Restorable: the last backup is {ago} old"), why.join(" "), "", ""))
}

fn text_of(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

// ---------- is it well ----------

/// What CloudNativePG says it is doing (`status.phase` and `status.phaseReason`), in words and what to do. None for
/// healthy.
pub(super) fn phase_cause(phase: &str, reason: &str) -> Option<Cause> {
    let p = phase.to_lowercase();
    let has = |any: &[&str]| any.iter().any(|n| p.contains(n));
    if p.is_empty() || p.contains("healthy") {
        return None;
    }
    Some(if has(&["failing over", "failover"]) {
        cause(Tone::Warning, "Failing over", "The primary was lost and the operator is promoting a replica. Writes stop until that is done.", reason, "It takes under a minute as a rule. If it stays, open the instances: the one that was the primary says why in its logs and events.")
    } else if has(&["switchover"]) {
        cause(Tone::Info, "Switching the primary", "The primary is being moved to another instance (a rolling update, or someone asked for it). Connections break for a moment.", reason, "Wait for it to finish.")
    } else if has(&["user action"]) {
        cause(Tone::Danger, "The operator waits for a person", "CloudNativePG stopped because it can't go on by itself.", reason, "Read what it said, fix that (a missing secret, storage, a wrong setting), and the operator goes on.")
    } else if has(&["unrecoverable"]) {
        cause(Tone::Danger, "It can't recover by itself", "CloudNativePG gave up on bringing this cluster back as it is.", reason, "Restore from a backup into a new cluster (the Backups panel says what can be restored).")
    } else if has(&["upgrad"]) {
        cause(Tone::Info, "Upgrading", "The instances are being updated one after the other (Postgres, the operator or the image).", reason, "Wait for it to finish; each instance restarts in turn.")
    } else if has(&["setting up", "creating", "joining", "waiting for the instances", "applying", "restoring", "recovery", "bootstrap", "initializ"]) {
        cause(Tone::Info, "Getting ready", format!("CloudNativePG reports: {phase}."), reason, "Wait. If it takes long, open the instances: their events and logs say what they wait for.")
    } else if has(&["unable", "cannot", "can't", "fail", "error", "invalid"]) {
        cause(Tone::Danger, phase.trim(), "CloudNativePG could not do what it is set to do.", reason, "Open it: the instances' events and logs, and the operator's log, say what it ran into.")
    } else {
        cause(Tone::Warning, phase.trim(), "CloudNativePG reports that it is not in a healthy state.", reason, "Open it: the instances, their events and logs say what it waits for.")
    })
}

/// Why a cluster is not well, worst first, from the cluster object alone: what it says it is doing, instances that
/// aren't ready, certificates that run out. Backups are the restore verdict's.
pub(super) fn state_causes(c: &Value, now: i64) -> Vec<Cause> {
    let st = &c["status"];
    let mut out: Vec<Cause> = vec![];
    if c["metadata"]["annotations"]["cnpg.io/hibernation"].as_str() == Some("on") {
        return out;
    }
    let (want, ready) = (c["spec"]["instances"].as_i64().unwrap_or(0), st["readyInstances"].as_i64().unwrap_or(0));
    let phase = phase_cause(st["phase"].as_str().unwrap_or(""), st["phaseReason"].as_str().unwrap_or(""));
    let busy = phase.as_ref().map(|p| matches!(p.tone, Tone::Info)).unwrap_or(false);
    let phase_said = phase.as_ref().map(|p| p.tone != Tone::Info).unwrap_or(false);
    out.extend(phase);
    if want > 0 && ready < want && !busy {
        let healthy: Vec<&str> = st["instancesStatus"]["healthy"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
        let down: Vec<String> = st["instanceNames"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).filter(|n| !healthy.contains(n)).map(String::from).collect();
        let tone = if ready == 0 { Tone::Danger } else { Tone::Warning };
        // The phase already says what it is doing; this adds which instances.
        if !(phase_said && out.len() == 1 && ready > 0) || !down.is_empty() {
            out.push(cause(
                tone,
                format!("{ready} of {want} instances ready"),
                if ready == 0 { "No instance is ready: the database is down.".to_string() } else if down.is_empty() { "Some instances aren't ready.".to_string() } else { format!("{} {} ready.", some_names(&down), if down.len() == 1 { "isn't" } else { "aren't" }) },
                "",
                "Open the instance's pod: its events and logs say why (a disk that can't attach, a node that is gone, a crash).",
            ));
        }
    }
    if want == 1 && ready == 1 {
        out.push(cause(Tone::Info, "No standby", "One instance only: if its pod or node fails, the database is down until it is back.", "", "Raise spec.instances to 2 or more if it must stay up."));
    }
    let soonest = st["certificates"]["expirations"].as_object().into_iter().flatten().filter_map(|(k, v)| Some((go_time(v.as_str()?)?, k.clone()))).min();
    if let Some((t, name)) = soonest {
        let days = (t - now) / 86400;
        if t < now {
            out.push(cause(Tone::Danger, "A certificate has expired", format!("{name} ran out; instances and clients may refuse to connect."), "", "Check that the operator is running: it renews the certificates by itself. Or delete the secret named in the certificate so that it is made again."));
        } else if days < 7 {
            out.push(cause(Tone::Warning, "A certificate runs out soon", format!("{name} expires in {days} days. The operator renews it in time as a rule."), "", "If it isn't renewed a day before, check that the operator is running."));
        }
    }
    out.sort_by_key(|c| rank_of(c.tone));
    out
}

/// Everything that is to be said of a cluster: its state, then its restore verdict when that isn't fine.
pub(super) fn all_causes(c: &Value, r: &Restore, now: i64) -> Vec<Cause> {
    let mut v = state_causes(c, now);
    if r.tone != Tone::Success {
        v.push(r.cause.clone());
    }
    v.sort_by_key(|c| rank_of(c.tone));
    v
}

// ---------- drawing ----------

impl KubedogApp {
    /// Whether this kind's list was read without an error (so that "none" can be believed).
    fn pg_read(&self, ctx: &str, crd: &str) -> bool {
        let Some(k) = self.crd_index(crd).and_then(|i| self.crds.get(i as usize)) else { return false };
        self.lists.get(&Self::custom_list_key(ctx, k)).map(|l| l.fetched.is_some() && l.error.is_none()).unwrap_or(false)
    }

    /// Whether a cluster can be restored, from its resources.
    pub(super) fn pg_restore(&self, id: &PgId, c: &Value) -> Restore {
        let (backups, schedules) = (self.pg_owned(id, CRD_BACKUPS), self.pg_owned(id, CRD_SCHEDULES));
        let archived_at = self.pg_state.get(&id.key()).and_then(|s| s.live.as_ref()).and_then(|l| l.last_archived_at);
        restore(&RestoreIn { c, backups: self.pg_read(&id.ctx, CRD_BACKUPS).then_some(backups.as_slice()), schedules: self.pg_read(&id.ctx, CRD_SCHEDULES).then_some(schedules.as_slice()), archived_at, now: kube::now_secs() })
    }

    pub(super) fn pg_causes(&self, id: &PgId, c: &Value) -> Vec<Cause> {
        all_causes(c, &self.pg_restore(id, c), kube::now_secs())
    }

    /// The clusters that need a look, each with the worst thing about it and what to do. Returns the one clicked.
    pub(super) fn pg_attention(&self, ui: &mut Ui, all: &[(PgId, Value)]) -> Option<PgId> {
        let multi = self.active.len() > 1;
        let mut rows: Vec<Look<PgId>> = vec![];
        for (id, c) in all {
            let causes = self.pg_causes(id, c);
            let Some(first) = causes.iter().find(|c| matches!(c.tone, Tone::Danger | Tone::Warning)).cloned() else { continue };
            let more: Vec<String> = causes.iter().filter(|x| matches!(x.tone, Tone::Danger | Tone::Warning) && x.title != first.title).map(|x| format!("Also: {}", x.title)).collect();
            let name = if multi { format!("{} · {}/{}", ctx_label(&id.ctx), id.ns, id.name) } else { format!("{}/{}", id.ns, id.name) };
            // At the right: what it is doing, or (when the worst is about backups) the restore verdict.
            let verdict = self.pg_restore(id, c);
            let state = if first.title == verdict.cause.title { verdict.short.clone() } else { c["status"]["phase"].as_str().unwrap_or("").to_string() };
            rows.push(Look { tone: first.tone, name, state, cause: first, tip: more.join("\n"), go: Some(id.clone()) });
        }
        worst_first(&mut rows);
        look_card(ui, "Needs a look", "the worst first: why, and what to do", &rows, 6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000;

    fn iso(ago: i64) -> String {
        let t = NOW - ago;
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

    fn cluster(last_ok: Option<i64>, archiving: Option<(&str, &str)>) -> Value {
        let mut conds = vec![];
        if let Some((s, m)) = archiving {
            conds.push(json!({"type": "ContinuousArchiving", "status": s, "message": m}));
        }
        let mut c = json!({"spec": {"instances": 3, "backup": {"barmanObjectStore": {"destinationPath": "s3://backups/shop"}}}, "status": {"phase": "Cluster in healthy state", "readyInstances": 3, "conditions": conds}});
        if let Some(a) = last_ok {
            c["status"]["lastSuccessfulBackup"] = json!(iso(a));
        }
        c
    }

    fn sched(cron: &str, suspend: bool) -> Value {
        json!({"spec": {"schedule": cron, "suspend": suspend}, "status": {}})
    }

    fn verdict(c: &Value, backups: Option<Vec<Value>>, schedules: Option<Vec<Value>>) -> Restore {
        let (b, s): (Option<Vec<&Value>>, Option<Vec<&Value>>) = (backups.as_ref().map(|l| l.iter().collect()), schedules.as_ref().map(|l| l.iter().collect()));
        restore(&RestoreIn { c, backups: b.as_deref(), schedules: s.as_deref(), archived_at: None, now: NOW })
    }

    #[test]
    fn fine_when_fresh_and_scheduled() {
        let r = verdict(&cluster(Some(5 * 3600), Some(("True", ""))), Some(vec![]), Some(vec![sched("0 0 2 * * *", false)]));
        assert_eq!((r.tone, r.short.as_str()), (Tone::Success, "Restorable · backup 5h0m ago"));
        assert!(r.cause.why.contains("every 24 hours") && r.cause.why.contains("restored to a moment after"), "{}", r.cause.why);
    }

    #[test]
    fn late_against_its_schedule() {
        let c = cluster(Some(3 * 86_400), Some(("True", "")));
        let r = verdict(&c, Some(vec![]), Some(vec![sched("0 0 2 * * *", false)]));
        assert_eq!(r.tone, Tone::Danger);
        assert_eq!(r.cause.title, "Last backup is 3d0h old, the schedule says every 24 hours");
        assert_eq!(r.short, "Backup 3d0h old, due every 24 hours");
        assert!(r.cause.why.contains("none has finished"), "no failed backup and no sign of the schedule: {}", r.cause.why);
        // A weekly schedule makes the same age fine.
        let r = verdict(&c, Some(vec![]), Some(vec![sched("0 0 2 * * 0", false)]));
        assert_eq!(r.tone, Tone::Success, "{}", r.cause.title);
        // The newest backup failed: that is the reason.
        let bad = json!({"metadata": {"creationTimestamp": iso(3600)}, "status": {"phase": "failed", "stoppedAt": iso(3600), "error": "AccessDenied: Access Denied (status code: 403)"}});
        let r = verdict(&cluster(Some(40 * 3600), Some(("True", ""))), Some(vec![bad]), Some(vec![sched("0 0 2 * * *", false)]));
        assert_eq!(r.tone, Tone::Warning, "40 hours: late, not yet worrying");
        assert!(r.cause.why.starts_with("The newest backup failed: the store refused the credentials"), "{}", r.cause.why);
        assert!(r.cause.todo.contains("credentials"));
        // The schedule has not fired.
        let mut s = sched("0 0 2 * * *", false);
        s["status"]["lastScheduleTime"] = json!(iso(5 * 86_400));
        let r = verdict(&c, Some(vec![]), Some(vec![s]));
        assert!(r.cause.why.contains("hasn't started a backup"), "{}", r.cause.why);
        assert!(r.cause.todo.contains("operator"));
    }

    #[test]
    fn nothing_scheduled_or_nothing_to_restore_from() {
        let r = verdict(&cluster(Some(3600), Some(("True", ""))), Some(vec![]), Some(vec![sched("0 0 2 * * *", true)]));
        assert_eq!((r.tone, r.short.as_str()), (Tone::Warning, "Backup 60m ago, none scheduled"), "a suspended schedule is none");
        // Schedules not read: no claim about them.
        assert_eq!(verdict(&cluster(Some(3600), Some(("True", ""))), Some(vec![]), None).tone, Tone::Success);
        // And without them 26 hours is late, 48 is worse.
        assert_eq!(verdict(&cluster(Some(30 * 3600), None), None, None).tone, Tone::Warning);
        assert_eq!(verdict(&cluster(Some(50 * 3600), None), None, None).tone, Tone::Danger);
        let mut bare = cluster(None, None);
        bare["spec"]["backup"] = json!(null);
        let r = verdict(&bare, Some(vec![]), Some(vec![]));
        assert_eq!((r.tone, r.cause.title.as_str(), r.short.as_str()), (Tone::Danger, "Nothing to restore from", "No backup"));
        // A store, but nothing finished.
        let r = verdict(&cluster(None, None), Some(vec![]), Some(vec![sched("0 0 2 * * *", false)]));
        assert_eq!((r.tone, r.cause.title.as_str()), (Tone::Danger, "No backup has finished"));
        assert!(r.cause.todo.contains("first scheduled run"));
        let failing = json!({"metadata": {}, "status": {"phase": "failed", "stoppedAt": iso(60), "error": "NoSuchBucket: The specified bucket does not exist"}});
        let r = verdict(&cluster(None, None), Some(vec![failing]), Some(vec![]));
        assert_eq!(r.cause.title, "No backup has finished: the bucket isn't there");
    }

    #[test]
    fn archiving_that_fails_limits_the_restore() {
        let r = verdict(&cluster(Some(3600), Some(("False", "AccessDenied while archiving 000000010000000000000007"))), Some(vec![]), Some(vec![sched("0 0 2 * * *", false)]));
        assert_eq!(r.tone, Tone::Danger);
        assert_eq!(r.short, "Restorable only to the last backup, 60m ago");
        assert!(r.cause.why.contains("would lose all of it") && r.cause.todo.contains("credentials"), "{}", r.cause.why);
        assert!(r.cause.said.starts_with("AccessDenied"));
        // Without a store CloudNativePG calls archiving fine and archives nothing: not a verdict on it.
        let mut c = cluster(Some(3600), Some(("False", "x")));
        c["spec"]["backup"] = json!(null);
        let r = verdict(&c, Some(vec![json!({"status": {"phase": "completed", "stoppedAt": iso(3600)}})]), Some(vec![sched("0 0 2 * * *", false)]));
        assert_eq!(r.tone, Tone::Success);
        assert!(r.cause.why.contains("No log of changes is archived"));
    }

    #[test]
    fn phases_in_words() {
        assert!(phase_cause("Cluster in healthy state", "").is_none());
        assert!(phase_cause("", "").is_none());
        let p = phase_cause("Failing over", "").unwrap();
        assert_eq!((p.tone, p.title.as_str()), (Tone::Warning, "Failing over"));
        assert_eq!(phase_cause("Waiting for user action", "Cluster has no secret named x").unwrap().said, "Cluster has no secret named x");
        assert_eq!(phase_cause("Waiting for user action", "").unwrap().tone, Tone::Danger);
        assert_eq!(phase_cause("Switchover in progress", "").unwrap().tone, Tone::Info);
        assert_eq!(phase_cause("Upgrading cluster", "").unwrap().title, "Upgrading");
        assert_eq!(phase_cause("Setting up primary", "").unwrap().title, "Getting ready");
        assert_eq!(phase_cause("Unable to create required cluster objects", "boom").unwrap().tone, Tone::Danger);
        let other = phase_cause("Something new", "").unwrap();
        assert_eq!((other.tone, other.title.as_str()), (Tone::Warning, "Something new"));
    }

    #[test]
    fn state_in_words() {
        let mut c = json!({"metadata": {}, "spec": {"instances": 3}, "status": {"phase": "Cluster in healthy state", "readyInstances": 3}});
        assert!(state_causes(&c, NOW).is_empty());
        c["status"] = json!({"phase": "Failing over", "readyInstances": 2, "instanceNames": ["db-1", "db-2", "db-3"], "instancesStatus": {"healthy": ["db-2", "db-3"]}});
        let v = state_causes(&c, NOW);
        assert_eq!(v[0].title, "Failing over");
        assert!(v.iter().any(|x| x.why.contains("db-1 isn't ready")), "{v:?}");
        // Ready 0 is down, whatever the phase.
        c["status"] = json!({"phase": "Setting up primary", "readyInstances": 0});
        let v = state_causes(&c, NOW);
        assert!(v.iter().all(|x| x.tone != Tone::Danger) || v[0].tone == Tone::Danger, "{v:?}");
        // One instance is said, quietly.
        let one = json!({"metadata": {}, "spec": {"instances": 1}, "status": {"phase": "Cluster in healthy state", "readyInstances": 1}});
        let v = state_causes(&one, NOW);
        assert_eq!((v.len(), v[0].title.as_str(), v[0].tone), (1, "No standby", Tone::Info));
        // Hibernated by choice: nothing to say.
        let mut h = c.clone();
        h["metadata"]["annotations"] = json!({"cnpg.io/hibernation": "on"});
        assert!(state_causes(&h, NOW).is_empty());
        // A certificate.
        let mut cert = json!({"metadata": {}, "spec": {"instances": 3}, "status": {"phase": "Cluster in healthy state", "readyInstances": 3, "certificates": {"expirations": {"shop-server": "2027-01-01 00:00:00 +0000 UTC"}}}});
        let soon = format!("{} 00:00:00 +0000 UTC", &iso(-3 * 86_400)[..10]);
        cert["status"]["certificates"]["expirations"]["shop-server"] = json!(soon);
        let v = state_causes(&cert, NOW);
        assert_eq!((v[0].tone, v[0].title.as_str()), (Tone::Warning, "A certificate runs out soon"));
        let gone = format!("{} 00:00:00 +0000 UTC", &iso(3 * 86_400)[..10]);
        cert["status"]["certificates"]["expirations"]["shop-server"] = json!(gone);
        assert_eq!(state_causes(&cert, NOW)[0].tone, Tone::Danger);
    }

    #[test]
    fn put_together() {
        let c = json!({"metadata": {}, "spec": {"instances": 3}, "status": {"phase": "Cluster in healthy state", "readyInstances": 3}});
        let fine = Restore { tone: Tone::Success, short: String::new(), cause: cause(Tone::Success, "Restorable", "", "", "") };
        assert!(all_causes(&c, &fine, NOW).is_empty(), "a cluster that is well and can be restored has nothing to say");
        let bad = Restore { tone: Tone::Danger, short: String::new(), cause: cause(Tone::Danger, "Nothing to restore from", "", "", "") };
        let v = all_causes(&c, &bad, NOW);
        assert_eq!(v.len(), 1);
        let mut down = c.clone();
        down["status"] = json!({"phase": "Failing over", "readyInstances": 2});
        assert_eq!(all_causes(&down, &bad, NOW).len(), 2, "what it is doing, and the restore verdict");
        assert_eq!(all_causes(&down, &bad, NOW)[0].tone, Tone::Danger, "the worst first");
    }
}
