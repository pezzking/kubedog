//! Argo CD, what is decided: how apps and ApplicationSets are, why one is red and what to do, its source, its last
//! sync, its history, what its generators mean. argoview.rs draws it.

use super::face::many;
use super::ops::{ns_of, obj, text};
use super::podxray::Go;
use super::work::name_of;
use super::*;

pub(super) const APPS: &str = "applications.argoproj.io";
pub(super) const PROJECTS: &str = "appprojects.argoproj.io";
pub(super) const SETS: &str = "applicationsets.argoproj.io";

/// Go's way of writing a length of time ("1h", "30m", "1h30m", "90s"), in seconds.
fn secs_of(d: &str) -> Option<i64> {
    let (mut total, mut num) = (0i64, String::new());
    for ch in d.trim().chars() {
        if ch.is_ascii_digit() {
            num.push(ch);
            continue;
        }
        let n: i64 = num.parse().ok()?;
        num.clear();
        total += n * match ch {
            'h' => 3600,
            'm' => 60,
            's' => 1,
            _ => return None,
        };
    }
    (num.is_empty() && total > 0).then_some(total)
}

/// What the sync windows of an app's project say now.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Windows {
    /// Why automatic syncs are held back now, if they are.
    pub auto_shut: Option<String>,
    /// Syncs by hand are held back too.
    pub hand_shut: bool,
    /// Windows whose times Kubedog doesn't judge.
    pub unknown: Option<String>,
}

/// One sync window of a project that applies to an app.
#[derive(Debug, PartialEq)]
pub(super) struct WindowRow {
    /// "allow" or "deny".
    pub kind: String,
    pub schedule: String,
    pub duration: String,
    pub zone: String,
    /// Open now; None when Kubedog doesn't judge its times (another time zone, or longer than two days).
    pub open: Option<bool>,
    /// A sync by hand is let through it.
    pub hand: bool,
    /// What makes it apply: this app, its namespace or its cluster.
    pub on: String,
}

impl WindowRow {
    fn words(&self) -> String {
        format!("{} \"{}\" for {}{}", self.kind, self.schedule, self.duration, if self.zone.is_empty() { String::new() } else { format!(" ({})", self.zone) })
    }
}

/// The sync windows of a project (`spec.syncWindows`) that apply to this app, judged at `now` (UTC).
pub(super) fn window_rows(app: &Value, project: &Value, now: i64) -> Vec<WindowRow> {
    let name = name_of(app);
    let dest = &app["spec"]["destination"];
    let ns = dest["namespace"].as_str().unwrap_or("");
    let clusters = [dest["server"].as_str().unwrap_or(""), dest["name"].as_str().unwrap_or("")];
    let any = |l: &Value, s: &[&str]| l.as_array().into_iter().flatten().filter_map(|p| p.as_str()).any(|p| s.iter().any(|x| !x.is_empty() && glob_match(p, x)));
    let mut out = vec![];
    for x in project["spec"]["syncWindows"].as_array().into_iter().flatten() {
        let on = if any(&x["applications"], &[name]) {
            "this app"
        } else if any(&x["namespaces"], &[ns]) {
            "its namespace"
        } else if any(&x["clusters"], &clusters) {
            "its cluster"
        } else {
            continue;
        };
        let (sched, dur) = (x["schedule"].as_str().unwrap_or(""), x["duration"].as_str().unwrap_or(""));
        let tz = x["timeZone"].as_str().unwrap_or("");
        let open = match (crate::cron::parse(sched), secs_of(dur)) {
            _ if !matches!(tz, "" | "UTC" | "Etc/UTC") => None,
            (Some(s), Some(d)) if d <= 48 * 3600 => Some(s.last_due(now).map(|t| now < t + d).unwrap_or(false)),
            _ => None,
        };
        out.push(WindowRow { kind: x["kind"].as_str().unwrap_or("").into(), schedule: sched.into(), duration: dur.into(), zone: tz.into(), open, hand: x["manualSync"] == true, on: on.into() });
    }
    out
}

/// What the windows say now: a deny window that's open holds syncs back; allow windows, when there are any, hold
/// them back while none is open.
pub(super) fn windows(app: &Value, project: &Value, now: i64) -> Windows {
    let mut w = Windows::default();
    let (mut allows, mut allow_open, mut allow_hand) = (0, false, false);
    let mut deny: Option<String> = None;
    let mut deny_hand = true;
    let mut odd = vec![];
    for x in window_rows(app, project, now) {
        let Some(open) = x.open else {
            odd.push(x.words());
            continue;
        };
        match x.kind.as_str() {
            "allow" => {
                allows += 1;
                allow_open |= open;
                allow_hand |= x.hand;
            }
            "deny" if open => {
                deny.get_or_insert(format!("a deny window (\"{}\" for {}) is open now", x.schedule, x.duration));
                deny_hand &= !x.hand;
            }
            _ => {}
        }
    }
    if deny.is_some() {
        w.auto_shut = deny;
        w.hand_shut = deny_hand;
    } else if allows > 0 && !allow_open {
        w.auto_shut = Some(format!("syncs are only allowed in {}, and none is open now", if allows == 1 { "an allow window" } else { "allow windows" }));
        w.hand_shut = !allow_hand;
    }
    if !odd.is_empty() {
        w.unknown = Some(format!("Sync windows Kubedog doesn't judge (a time zone other than UTC, or longer than two days): {}.", odd.join("; ")));
    }
    w
}

/// Will Argo CD put an out-of-sync app back by itself? A short word for a table, the answer, and what else counts.
#[derive(Debug, PartialEq)]
pub(super) struct PutBack {
    pub tone: Tone,
    pub short: &'static str,
    pub says: String,
    pub notes: Vec<String>,
}

fn revs(v: &Value) -> String {
    v["revision"].as_str().map(String::from).unwrap_or_else(|| v["revisions"].as_array().into_iter().flatten().filter_map(|r| r.as_str()).collect::<Vec<_>>().join(","))
}

/// For an app that's out of sync: whether it comes back to what Git says without anyone doing anything.
/// `project` is the app's project when its list was read (Null when it isn't in it), None when not known.
pub(super) fn put_back(o: &Value, project: Option<&Value>, now: i64) -> Option<PutBack> {
    let (spec, st) = (&o["spec"], &o["status"]);
    if st["sync"]["status"] != "OutOfSync" {
        return None;
    }
    let auto = &spec["syncPolicy"]["automated"];
    let is_auto = auto.is_object() && auto["enabled"] != false;
    let (heal, prune) = (auto["selfHeal"] == true, auto["prune"] == true);
    let op = &st["operationState"];
    let (target, synced) = (revs(&st["sync"]), revs(&op["syncResult"]));
    let tried = { let t = revs(&op["operation"]["sync"]); if t.is_empty() { synced.clone() } else { t } };
    let failed = matches!(op["phase"].as_str(), Some("Failed" | "Error"));
    let retry = spec["syncPolicy"]["retry"].is_object();
    let new_in_git = !target.is_empty() && !synced.is_empty() && target != synced;
    let mut notes = vec![];
    let w = project.map(|p| windows(o, p, now)).unwrap_or_default();
    if project.is_none() {
        notes.push("Sync windows aren't known: the app's project couldn't be read.".to_string());
    }
    if let Some(u) = &w.unknown {
        notes.push(u.clone());
    }
    let (tone, short, says) = if o["metadata"]["annotations"]["argocd.argoproj.io/skip-reconcile"] == "true" {
        (Tone::Warning, "by hand", "No. Argo CD leaves this app alone (skip-reconcile is set), so nothing is put back by itself.".to_string())
    } else if !is_auto {
        (Tone::Warning, "by hand", "No. Auto-sync is off, so it stays like this until someone syncs it (here, in Argo CD, or from a pipeline).".to_string())
    } else if let Some(why) = &w.auto_shut {
        (Tone::Warning, "window shut", format!("Not now. Auto-sync is on, but {why}; it's synced once a window allows it{}.", if heal || new_in_git { "" } else { ", and then only on a new commit in Git (self-heal is off)" }))
    } else if failed && !tried.is_empty() && tried == target && !retry {
        (Tone::Danger, "no, failed", "No. Auto-sync already tried this commit and it failed; without a retry policy it isn't tried again until there's a new commit in Git or someone syncs by hand.".to_string())
    } else if new_in_git {
        (Tone::Info, "by itself", "Yes. Git has a newer commit than the one synced, and auto-sync applies it by itself.".to_string())
    } else if heal {
        (Tone::Info, "by itself", "Yes. Self-heal is on, so Argo CD undoes changes made in the cluster by itself, within seconds.".to_string())
    } else {
        (Tone::Warning, "next commit", "Not by itself. Auto-sync is on but self-heal is off: a change made in the cluster stays until the next commit in Git, or a sync by hand.".to_string())
    };
    let gone = st["resources"].as_array().into_iter().flatten().filter(|r| r["requiresPruning"] == true).count();
    if gone > 0 && !(is_auto && prune) {
        notes.push(format!("{} in the cluster that Git no longer has: a sync doesn't remove them unless it prunes{}.", many(gone as i64, "thing"), if is_auto { " (auto-sync's prune is off)" } else { "" }));
    }
    let ignored = spec["ignoreDifferences"].as_array().map(|a| a.len()).unwrap_or(0);
    if ignored > 0 {
        notes.push(format!("{} under ignoreDifferences: changes in those fields don't count as drift, so they're never put back.", many(ignored as i64, "rule")));
    }
    if w.auto_shut.is_some() && w.hand_shut {
        notes.push("A sync by hand is held back by the window too.".to_string());
    }
    Some(PutBack { tone, short, says, notes })
}

/// The apps an app makes (app of apps): the Applications among what it manages, as (namespace, name).
pub(super) fn children(o: &Value) -> Vec<(String, String)> {
    st_resources(o).filter(|r| r["kind"] == "Application" && r["group"] == "argoproj.io").map(|r| (r["namespace"].as_str().filter(|n| !n.is_empty()).unwrap_or(ns_of(o)).to_string(), text(&r["name"]))).collect()
}

fn st_resources(o: &Value) -> impl Iterator<Item = &Value> {
    o["status"]["resources"].as_array().into_iter().flatten()
}

/// The apps that make apps, from what each manages: (namespace, name) of an app -> of the app that makes it.
pub(super) fn parent_map(apps: &[Value]) -> HashMap<(String, String), (String, String)> {
    let mut m = HashMap::new();
    for a in apps {
        for k in children(a) {
            m.entry(k).or_insert_with(|| (ns_of(a).to_string(), name_of(a).to_string()));
        }
    }
    m
}

/// The app that makes this one, from the tracking Argo CD puts on it.
pub(super) fn tracked_parent(o: &Value) -> Option<(String, String)> {
    let me = (ns_of(o).to_string(), name_of(o).to_string());
    let md = &o["metadata"];
    let by = md["annotations"]["argocd.argoproj.io/tracking-id"].as_str().and_then(|t| t.split_once(':')).filter(|(_, rest)| rest.starts_with("argoproj.io/Application:")).map(|(a, _)| a.to_string()).or_else(|| md["labels"]["argocd.argoproj.io/instance"].as_str().map(String::from))?;
    // An app outside Argo CD's own namespace is tracked as "namespace_name".
    Some(match by.split_once('_') {
        Some((n, a)) => (n.to_string(), a.to_string()),
        None => (me.0, by),
    })
}

/// The app that makes this one, from what the apps manage, or else from the tracking Argo CD puts on it.
pub(super) fn parent_of(apps: &[Value], o: &Value) -> Option<(String, String)> {
    let me = (ns_of(o).to_string(), name_of(o).to_string());
    if let Some(p) = apps.iter().find(|a| children(a).contains(&me)) {
        return Some((ns_of(p).to_string(), name_of(p).to_string()));
    }
    tracked_parent(o)
}

/// How an app is, and why: (tone, word, reasons).
pub(super) fn app_state(o: &Value) -> (Tone, String, Vec<String>) {
    let st = &o["status"];
    let (sync, health) = (text(&st["sync"]["status"]), text(&st["health"]["status"]));
    let op = &st["operationState"];
    let phase = text(&op["phase"]);
    let mut why = vec![];
    for c in st["conditions"].as_array().into_iter().flatten() {
        why.push(format!("{}: {}", face::spaced(c["type"].as_str().unwrap_or("")), truncate(c["message"].as_str().unwrap_or(""), 300)));
    }
    let failed = matches!(phase.as_str(), "Failed" | "Error");
    if failed {
        why.push(format!("Last sync {}: {}", phase.to_lowercase(), truncate(op["message"].as_str().unwrap_or(""), 300)));
        for r in op["syncResult"]["resources"].as_array().into_iter().flatten().filter(|r| r["status"] == "SyncFailed").take(5) {
            why.push(format!("{} {}: {}", text(&r["kind"]), text(&r["name"]), truncate(r["message"].as_str().unwrap_or(""), 200)));
        }
    }
    let off: Vec<String> = st["resources"].as_array().into_iter().flatten().filter(|r| r["status"] == "OutOfSync").map(|r| format!("{} {}", text(&r["kind"]), text(&r["name"]))).collect();
    if !off.is_empty() {
        why.push(format!("Out of sync: {}", some_names(&off)));
    }
    let ill: Vec<String> = st["resources"].as_array().into_iter().flatten().filter(|r| matches!(r["health"]["status"].as_str(), Some("Degraded" | "Missing"))).map(|r| format!("{} {} is {}", text(&r["kind"]), text(&r["name"]), text(&r["health"]["status"]).to_lowercase())).collect();
    if !ill.is_empty() {
        why.push(some_names(&ill));
    }
    let running = phase == "Running";
    match (health.as_str(), sync.as_str()) {
        _ if running => (Tone::Info, "Syncing".into(), why),
        ("Degraded", _) | ("Missing", _) => (Tone::Danger, health, why),
        _ if failed && sync != "Synced" => (Tone::Danger, "Sync failed".into(), why),
        (_, "OutOfSync") => (Tone::Warning, "Out of sync".into(), why),
        ("Progressing", _) => (Tone::Info, "Progressing".into(), why),
        ("Suspended", _) => (Tone::Muted, "Suspended".into(), why),
        (_, "Synced") => (if why.is_empty() { Tone::Success } else { Tone::Warning }, if why.is_empty() { "Synced".into() } else { "Synced, with a warning".into() }, why),
        _ => (Tone::Warning, "Unknown".into(), why),
    }
}

pub(super) fn revision(r: &str) -> String {
    if r.len() == 40 && r.bytes().all(|b| b.is_ascii_hexdigit()) { r[..8].to_string() } else { r.to_string() }
}

/// The change that asks Argo CD to sync, to a kept revision when given.
pub(super) fn sync_patch(o: &Value, back: Option<&Value>) -> String {
    let mut sync = serde_json::json!({ "prune": false });
    if o["spec"]["syncPolicy"]["syncOptions"].is_array() {
        sync["syncOptions"] = o["spec"]["syncPolicy"]["syncOptions"].clone();
    }
    if let Some(h) = back {
        sync["revision"] = h["revision"].clone();
        if h["source"].is_object() {
            sync["source"] = h["source"].clone();
        }
        for (k, v) in [("revisions", &h["revisions"]), ("sources", &h["sources"])] {
            if v.is_array() {
                sync[k] = v.clone();
            }
        }
    }
    serde_json::json!({ "operation": { "initiatedBy": { "username": "kubedog" }, "sync": sync } }).to_string()
}

pub(super) fn patch_args(ctx: &str, ns: &str, kind: &str, name: &str, patch: &str) -> Vec<String> {
    ["--context", ctx, "-n", ns, "patch", kind, name, "--type=merge", "-p", patch].iter().map(|s| s.to_string()).collect()
}

/// Where an object of an app leads: its page, when Kubedog has one.
pub(super) fn object_go(app: &KubedogApp, ctx: &str, group: &str, kind: &str, ns: &str, name: &str) -> Option<Go> {
    if name.is_empty() {
        return None;
    }
    if let Some((i, _)) = app.crds.iter().enumerate().find(|(_, k)| k.kind == kind && k.group == group) {
        return Some(Go::Custom(crds::CustomSel { ctx: ctx.into(), idx: i as u32, ns: ns.into(), name: name.into() }));
    }
    workload::kind_named(kind).map(|k| obj(ctx, k, ns, name))
}

/// The same for an entry of `status.resources`.
pub(super) fn resource_go(app: &KubedogApp, ctx: &str, r: &Value) -> Option<Go> {
    object_go(app, ctx, r["group"].as_str().unwrap_or(""), r["kind"].as_str()?, r["namespace"].as_str().unwrap_or(""), r["name"].as_str()?)
}

/// Does an app go to the cluster it was read from (so its objects can be opened here)? `ctx`, `cluster` and `server`
/// are the context's name, its cluster's name and its address.
pub(super) fn goes_here(o: &Value, ctx: &str, cluster: &str, server: &str) -> bool {
    let d = &o["spec"]["destination"];
    let (name, to) = (d["name"].as_str().unwrap_or(""), d["server"].as_str().unwrap_or("").trim_end_matches('/'));
    if !name.is_empty() {
        return name == ctx || name == cluster || name == "in-cluster";
    }
    to.is_empty() || to == "https://kubernetes.default.svc" || to == "https://kubernetes.default.svc.cluster.local" || (!server.is_empty() && to == server.trim_end_matches('/'))
}


// ---------- the front: counts, chips, groups ----------

/// The health word of an app, as Argo CD says it; anything else is "Unknown".
pub(super) fn health_of(o: &Value) -> &'static str {
    match o["status"]["health"]["status"].as_str() {
        Some("Healthy") => "Healthy",
        Some("Progressing") => "Progressing",
        Some("Degraded") => "Degraded",
        Some("Missing") => "Missing",
        Some("Suspended") => "Suspended",
        _ => "Unknown",
    }
}

/// The sync word of an app: Synced, OutOfSync, or Unknown.
pub(super) fn sync_of(o: &Value) -> &'static str {
    match o["status"]["sync"]["status"].as_str() {
        Some("Synced") => "Synced",
        Some("OutOfSync") => "OutOfSync",
        _ => "Unknown",
    }
}

/// How many apps are in each state: the big figures at the top.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Counts {
    pub total: usize,
    pub synced: usize,
    pub out_of_sync: usize,
    pub sync_unknown: usize,
    pub healthy: usize,
    pub progressing: usize,
    pub degraded: usize,
    pub missing: usize,
    pub suspended: usize,
    pub health_unknown: usize,
}

pub(super) fn counts<'a>(apps: impl IntoIterator<Item = &'a Value>) -> Counts {
    let mut c = Counts::default();
    for o in apps {
        c.total += 1;
        match sync_of(o) {
            "Synced" => c.synced += 1,
            "OutOfSync" => c.out_of_sync += 1,
            _ => c.sync_unknown += 1,
        }
        match health_of(o) {
            "Healthy" => c.healthy += 1,
            "Progressing" => c.progressing += 1,
            "Degraded" => c.degraded += 1,
            "Missing" => c.missing += 1,
            "Suspended" => c.suspended += 1,
            _ => c.health_unknown += 1,
        }
    }
    c
}

/// The chips picked on the front: one health word and one sync word at most.
#[derive(Debug, Default, Clone, PartialEq)]
pub(super) struct Pick {
    pub health: Option<&'static str>,
    pub sync: Option<&'static str>,
}

impl Pick {
    pub fn allows(&self, o: &Value) -> bool {
        self.health.map(|h| h == health_of(o)).unwrap_or(true) && self.sync.map(|s| s == sync_of(o)).unwrap_or(true)
    }
    pub fn any(&self) -> bool {
        self.health.is_some() || self.sync.is_some()
    }
}

/// How the list is grouped.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub(super) enum Grouping {
    #[default]
    None,
    Project,
    Destination,
    Set,
}

impl Grouping {
    pub const ALL: [(Grouping, &'static str); 4] = [(Grouping::None, "All together"), (Grouping::Project, "Project"), (Grouping::Destination, "Destination"), (Grouping::Set, "ApplicationSet")];
}

/// The app's project (Argo CD's own "default" when none is written).
pub(super) fn project_of(o: &Value) -> String {
    o["spec"]["project"].as_str().filter(|p| !p.is_empty()).unwrap_or("default").to_string()
}

/// The cluster a destination names, in words: "in-cluster" for the one Argo CD runs in, else the name it was given,
/// else the address without its scheme.
pub(super) fn cluster_words(d: &Value) -> String {
    let server = d["server"].as_str().unwrap_or("");
    if let Some(n) = d["name"].as_str().filter(|n| !n.is_empty()) {
        return n.to_string();
    }
    let bare = server.trim_end_matches('/');
    if bare.is_empty() || bare == "https://kubernetes.default.svc" || bare == "https://kubernetes.default.svc.cluster.local" {
        return "in-cluster".into();
    }
    bare.split_once("://").map(|x| x.1).unwrap_or(bare).to_string()
}

pub(super) fn cluster_of(o: &Value) -> String {
    cluster_words(&o["spec"]["destination"])
}

/// Cluster and namespace an app goes to: "in-cluster / shop".
pub(super) fn destination_of(o: &Value) -> String {
    let ns = o["spec"]["destination"]["namespace"].as_str().filter(|n| !n.is_empty()).unwrap_or("(its own)");
    format!("{} / {ns}", cluster_of(o))
}

/// The ApplicationSet that made an app, from its owner.
pub(super) fn set_of(o: &Value) -> Option<String> {
    o["metadata"]["ownerReferences"].as_array()?.iter().find(|r| r["kind"] == "ApplicationSet").and_then(|r| r["name"].as_str()).map(String::from)
}

/// What the app is grouped under ("" when not grouped).
pub(super) fn group_name(g: Grouping, o: &Value) -> String {
    match g {
        Grouping::None => String::new(),
        Grouping::Project => project_of(o),
        Grouping::Destination => destination_of(o),
        Grouping::Set => set_of(o).unwrap_or_else(|| "Made by hand".into()),
    }
}

/// One group, for the tiles above the list.
#[derive(Debug, PartialEq)]
pub(super) struct GroupSum {
    pub name: String,
    pub apps: usize,
    pub red: usize,
    pub amber: usize,
}

/// The groups with their apps and how many of them are failing or need a look, the worst first.
pub(super) fn group_sums(apps: &[&Value], g: Grouping) -> Vec<GroupSum> {
    let mut v: Vec<GroupSum> = vec![];
    for o in apps {
        let name = group_name(g, o);
        let i = match v.iter().position(|x| x.name == name) {
            Some(i) => i,
            None => {
                v.push(GroupSum { name, apps: 0, red: 0, amber: 0 });
                v.len() - 1
            }
        };
        v[i].apps += 1;
        match app_state(o).0 {
            Tone::Danger => v[i].red += 1,
            Tone::Warning => v[i].amber += 1,
            _ => {}
        }
    }
    v.sort_by(|a, b| b.red.cmp(&a.red).then(b.amber.cmp(&a.amber)).then(a.name.cmp(&b.name)));
    v
}

// ---------- why an app is red, and what to do ----------

/// One thing wrong (or worth knowing) about an app, in plain words.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Cause {
    pub tone: Tone,
    /// What it is, short.
    pub title: String,
    /// What it means.
    pub why: String,
    /// What Argo CD said, cut short ("" when there is nothing more).
    pub said: String,
    /// What to do about it.
    pub todo: String,
}

pub(super) fn cause(tone: Tone, title: impl Into<String>, why: impl Into<String>, said: &str, todo: impl Into<String>) -> Cause {
    Cause { tone, title: title.into(), why: why.into(), said: truncate(said.trim(), 280), todo: todo.into() }
}

pub(super) fn has(m: &str, any: &[&str]) -> bool {
    any.iter().any(|n| m.contains(n))
}

/// What a message from Argo CD or the cluster means, for the cases people meet most. The first rule that fits wins:
/// (title, what it means, what to do).
pub(super) fn explain(msg: &str) -> Option<(&'static str, &'static str, &'static str)> {
    let m = msg.to_lowercase();
    let m = m.as_str();
    // The sync itself.
    if has(m, &["another operation is already in progress"]) {
        return Some(("Another operation is running", "Argo CD does one operation at a time on an app, and one hasn't ended.", "Wait for it to end. If it has hung, terminate the operation in Argo CD; it then starts the next."));
    }
    if has(m, &["admission webhook", "denied the request"]) {
        return Some(("A policy refused an object", "An admission webhook (a policy engine such as Kyverno or Gatekeeper) denied what Argo CD tried to apply.", "The message names the webhook and its rule: change the manifest in Git to follow it, or ask who owns the policy."));
    }
    if has(m, &["exceeded quota"]) {
        return Some(("The namespace is out of quota", "A resource quota in the namespace has no room for what the sync creates.", "Free some room or raise the quota in that namespace, then sync again."));
    }
    if has(m, &["metadata.annotations: too long", "annotations: too long"]) {
        return Some(("An object is too big to apply the usual way", "A normal apply stores a copy of the object in an annotation, and it is over the 256 KB limit (large CRDs often are).", "Turn on the sync option ServerSideApply=true for the app."));
    }
    if has(m, &["field is immutable", "is immutable"]) {
        return Some(("A field can't be changed in place", "The cluster doesn't let that field of an existing object change (a Job's template, a Service's clusterIP, a PVC's size class).", "Delete the object and sync again, or use the sync option Replace=true. Mind what the object holds."));
    }
    if has(m, &["is forbidden", "cannot create resource", "cannot patch resource", "cannot list resource", "cannot get resource"]) {
        return Some(("Argo CD isn't allowed to do that in the cluster", "The cluster's RBAC refuses Argo CD's service account for this kind or namespace.", "Give the application controller's service account the rights (a Role or ClusterRole) for it, or take the object out of the app."));
    }
    if has(m, &["already exists", "is not managed by", "not owned by"]) {
        return Some(("An object with that name already exists", "Something with the same kind and name is in the cluster and Argo CD didn't make it.", "Delete the old one so Argo CD can create it, or rename one of them. Replace=true or ServerSideApply=true can adopt it."));
    }
    if has(m, &["is invalid", "invalid value", "unknown field", "error validating", "strict decoding error", "failed to validate"]) && !m.contains("application spec") && !has(m, &["is not a valid chart repository"]) {
        return Some(("The cluster refuses an object as invalid", "An object in Git has a field the cluster doesn't accept (a typo, a wrong value, or a field the installed version doesn't have).", "The resource list under the last sync names the object and the field: fix it in Git."));
    }
    if has(m, &["waiting for healthy state", "timed out waiting for the condition", "waiting for completion of hook", "hook did not complete"]) {
        return Some(("An object didn't get healthy in time", "The sync applied everything, but something it waits for (an object or a hook) never reported ready.", "Look at the object it names (its pods, events and logs) in the list below."));
    }
    // The cluster has not got what the manifests need.
    if has(m, &["no matches for kind", "resource mapping not found", "ensure crds are installed", "make sure the crd", "the server could not find the requested resource"]) {
        return Some(("A kind isn't known to the cluster", "The manifests use a custom kind (a CRD) that isn't installed there yet, or not in that version.", "Install the CRD first (its own app, an earlier sync wave), or set the sync option SkipDryRunOnMissingResource=true."));
    }
    if m.contains("namespace") && has(m, &["not found", "does not exist"]) && !has(m, &["repository", "chart", "revision"]) {
        return Some(("The namespace isn't there", "The app goes to a namespace that doesn't exist, and nothing creates it.", "Set the sync option CreateNamespace=true, or add the Namespace to the manifests."));
    }
    // Git and charts.
    if has(m, &["x509:", "certificate signed by unknown authority", "tls: failed to verify", "certificate has expired", "certificate is not trusted"]) {
        return Some(("Argo CD doesn't trust the repository's certificate", "The server's certificate is signed by an authority Argo CD doesn't know, or it has expired.", "Add the authority in Argo CD (Settings > Certificates), or renew the certificate at the server."));
    }
    if has(m, &["authentication required", "authentication failed", "authorization failed", "could not read username", "could not read password", "permission denied (publickey)", "invalid username or password", "bad credentials", "terminal prompts disabled", "401 unauthorized", "http 401", "status code: 401", "403 forbidden"]) {
        return Some(("Argo CD can't log in to the repository", "Git (or the chart repository) refused the credentials Argo CD has for it, or it has none.", "Check the repository's credentials in Argo CD (Settings > Repositories): an expired token or a removed deploy key is the usual cause."));
    }
    if has(m, &["repository not found", "repository does not exist", "does not appear to be a git repository", "not a git repository", "404 not found", "http 404"]) {
        return Some(("The repository isn't found", "The address answers, but there is no such repository (or the account can't see it).", "Check repoURL for a typo, and that the account Argo CD uses can read it."));
    }
    if has(m, &["unable to resolve", "couldn't find remote ref", "unknown revision", "no matching revision", "reference not found", "revision not found", "failed to resolve revision"]) {
        return Some(("The target revision isn't there", "The branch, tag or commit in targetRevision doesn't exist in the repository (it may have been renamed or deleted).", "Check targetRevision against the repository's branches and tags."));
    }
    if has(m, &["app path does not exist", "path does not exist"]) {
        return Some(("The path isn't in the repository", "At that revision the folder named in path isn't there (moved, renamed, or on another branch).", "Check path, and that the folder exists at targetRevision."));
    }
    if has(m, &["no chart version found", "failed to fetch chart", "not a valid chart repository", "chart not found"]) {
        return Some(("The chart or its version isn't found", "The chart repository has no such chart at that version (or its index can't be read).", "Check chart and targetRevision (the version) against what the chart repository lists."));
    }
    if has(m, &["not permitted in project", "do not match any of the allowed destinations", "not allowed in project"]) {
        return Some(("The project doesn't allow it", "The app's project limits which repositories, clusters, namespaces or kinds its apps may use, and this isn't among them.", "Add it to the project (sourceRepos, destinations, or the kind whitelists), or move the app to a project that allows it."));
    }
    if has(m, &["unable to find destination", "no clusters with this name", "has not been added", "error getting cluster", "cluster not found", "can't have both name and server"]) {
        return Some(("The destination cluster isn't known to Argo CD", "The app's destination names a cluster that isn't registered (or both a name and a server).", "Register the cluster in Argo CD, or fix destination.server or destination.name."));
    }
    if has(m, &["kustomize"]) {
        return Some(("Kustomize can't build the folder", "kustomize build failed on the app's path: a missing file, a patch whose target isn't there, or a bad field.", "Run kustomize build on that folder on a computer; the first error line says what."));
    }
    if has(m, &["helm template", "helm.go", "error: template:", "execution error at", "yaml parse error", "error converting yaml", "failed to render", "values file", "values.yaml", "nil pointer evaluating", "coalesce.go"]) {
        return Some(("Helm can't render the chart", "The chart's templates fail with the values given. The first lines of the message say which template and why.", "Run helm template with the same chart version and values on a computer. 'required' and 'nil pointer' errors mean a value is missing."));
    }
    if has(m, &["context deadline exceeded"]) && has(m, &["manifest", "generat", "repo"]) {
        return Some(("Making the manifests took too long", "Argo CD's repo server stopped the rendering at its time limit (a big repository, a heavy chart or a slow plugin).", "Try the same render on a computer to see how long it takes; the repo server's time limit can be raised, or the repository slimmed."));
    }
    if has(m, &["dial tcp", "no such host", "i/o timeout", "connection refused", "connection reset", "tls handshake timeout", "rpc error: code = unavailable", "unable to connect"]) {
        return Some(("Argo CD can't reach the repository", "The connection to Git (or to Argo CD's own repo server) fails: DNS, a firewall or proxy, a server that's down.", "If the message names argocd-repo-server, look at its pods in the Argo CD namespace. Otherwise test the address from there (DNS, proxy, firewall)."));
    }
    if has(m, &["plugin", "cmp-server"]) {
        return Some(("The config management plugin failed", "A plugin that makes the manifests (a sidecar of the repo server) returned an error.", "Read the plugin sidecar's logs in the repo server pod."));
    }
    None
}

/// An app's condition (`status.conditions`) as a cause.
fn condition_cause(kind: &str, msg: &str) -> Cause {
    let said = msg.trim();
    if let Some((t, w, d)) = explain(said) {
        let tone = if kind.ends_with("Warning") { Tone::Warning } else { Tone::Danger };
        return cause(tone, t, w, said, d);
    }
    match kind {
        "ComparisonError" => cause(Tone::Danger, "Argo CD can't compare with Git", "Making the manifests or reading the cluster failed, so it can't tell if the app is in step.", said, "The message names the step that failed; fix that."),
        "InvalidSpecError" => cause(Tone::Danger, "The app's own settings are wrong", "The Application's spec has something Argo CD can't use (a source, a destination or a path).", said, "Fix the Application (in Git, if it is made from there)."),
        "SyncError" => cause(Tone::Danger, "The last sync reported an error", "Argo CD tried to apply the app and the cluster or a hook refused.", said, "Read the result of the last sync below, object by object."),
        "SharedResourceWarning" => cause(Tone::Warning, "An object is shared with another app", "Two apps manage the same object, so each sees the other's changes as drift.", said, "Keep the object in one app only."),
        "RepeatedResourceWarning" => cause(Tone::Warning, "The same object is listed twice", "The manifests have two objects with the same kind, namespace and name.", said, "Remove the duplicate in Git."),
        "OrphanedResourceWarning" => cause(Tone::Info, "Objects here that no app manages", "The project warns about objects in the namespace that Argo CD doesn't manage.", said, "Remove them or put them in an app, or turn the warning off in the project."),
        "ExcludedResourceWarning" => cause(Tone::Info, "Some objects are left out on purpose", "Argo CD's settings exclude some kinds from what it watches.", said, ""),
        _ => cause(Tone::Warning, face::spaced(kind), "Argo CD reports this on the app.", said, "Read the message."),
    }
}

pub(super) fn rank_of(t: Tone) -> u8 {
    match t {
        Tone::Danger => 0,
        Tone::Warning => 1,
        Tone::Info => 2,
        _ => 3,
    }
}

/// What's next to do about a kind of object that isn't healthy.
fn kind_todo(kind: &str) -> &'static str {
    match kind {
        "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" | "Rollout" => "Open it, then its pods: their state, events and logs say why they aren't ready.",
        "Pod" => "Open it: its state, events and logs say why it isn't running.",
        "Job" | "CronJob" => "Open it, then its pod's logs.",
        "Ingress" | "Route" => "Open it: it has no address yet or points at a service with nothing behind it. Check the ingress controller and the service.",
        "Service" => "It is waiting for an address (a load balancer). Check the controller that gives them (MetalLB or the cloud's).",
        "PersistentVolumeClaim" => "Open it: it isn't bound. Check the storage class and that a volume can be made.",
        "Application" => "That app is made by this one: open it.",
        _ => "Open it and read its conditions and events.",
    }
}

fn resource_name(r: &Value) -> String {
    format!("{} {}", text(&r["kind"]), text(&r["name"]))
}

/// The hooks of the last sync that failed, as (type, kind, name, message).
fn failed_hooks(op: &Value) -> Vec<(String, String, String, String)> {
    op["syncResult"]["resources"].as_array().into_iter().flatten().filter(|r| r["hookType"].is_string() && (matches!(r["hookPhase"].as_str(), Some("Failed" | "Error")) || r["status"] == "SyncFailed")).map(|r| (text(&r["hookType"]), text(&r["kind"]), text(&r["name"]), text(&r["message"]))).collect()
}

/// Why an app is how it is, and what to do about each thing: the worst first. For an app that's well there is
/// nothing (or only what's worth knowing).
pub(super) fn causes(o: &Value, project: Option<&Value>, now: i64) -> Vec<Cause> {
    let (spec, st) = (&o["spec"], &o["status"]);
    let mut out: Vec<Cause> = vec![];
    if o["metadata"]["deletionTimestamp"].is_string() {
        out.push(cause(Tone::Warning, "It is being deleted", "The app has been asked to go and Argo CD is removing what it made first.", "", "If it stays like this, something it made can't be removed: look at what's left in the list below, and at the finalizers on the app."));
    }
    for c in st["conditions"].as_array().into_iter().flatten() {
        out.push(condition_cause(c["type"].as_str().unwrap_or(""), c["message"].as_str().unwrap_or("")));
    }
    let op = &st["operationState"];
    let phase = op["phase"].as_str().unwrap_or("");
    let said = op["message"].as_str().unwrap_or("");
    if matches!(phase, "Failed" | "Error") {
        let hooks = failed_hooks(op);
        if let Some((t, k, n, m)) = hooks.first() {
            out.push(cause(Tone::Danger, format!("The {t} hook {k} {n} failed"), "A hook runs before, during or after the sync; when it fails the sync stops there and the app stays as it was.", if m.is_empty() { said } else { m }, "Open that job and its pod's logs and events; fix it, then sync again."));
        } else if let Some((t, w, d)) = explain(said) {
            out.push(cause(Tone::Danger, t, w, said, d));
        } else {
            let first = op["syncResult"]["resources"].as_array().into_iter().flatten().find(|r| r["status"] == "SyncFailed");
            let (title, hint) = match first {
                Some(r) => (format!("The last sync failed on {}", resource_name(r)), format!("{} {}", text(&r["message"]), said)),
                None => ("The last sync failed".to_string(), said.to_string()),
            };
            out.push(cause(Tone::Danger, title, "Argo CD applied what Git says and the cluster or a hook answered with an error.", hint.trim(), "The result of the last sync below lists each object; the failing one has the reason."));
        }
        // A sync that fails by itself, again and again.
        if let Some(n) = op["retryCount"].as_i64().filter(|n| *n > 0) {
            let limit = spec["syncPolicy"]["retry"]["limit"].as_i64();
            out.push(cause(Tone::Info, format!("Retried {n} time{}", if n == 1 { "" } else { "s" }), match limit { Some(l) if l >= 0 => format!("Its retry policy tries up to {l} times."), _ => "Its retry policy keeps trying.".into() }, "", ""));
        }
    }
    if phase == "Running" {
        if let Some(started) = pod::time_of(&op["startedAt"]) {
            if now - started > 15 * 60 {
                out.push(cause(Tone::Warning, format!("A sync has been running for {}", kube::human_duration(now - started)), "Most syncs take seconds. One this long is waiting for something: a hook, or an object that isn't becoming healthy.", said, "Look at the objects in the list below that aren't healthy, and at the message. The operation can be ended in Argo CD."));
            }
        }
    }
    let resources: Vec<&Value> = st["resources"].as_array().into_iter().flatten().collect();
    let missing: Vec<String> = resources.iter().filter(|r| r["health"]["status"] == "Missing" && r["hook"] != true).map(|r| resource_name(r)).collect();
    if !missing.is_empty() {
        let title = if missing.len() == 1 { format!("{} isn't in the cluster", missing[0]) } else { format!("{} aren't in the cluster", many(missing.len() as i64, "object")) };
        let todo = if sync_of(o) == "Synced" { "Something removed them after the sync. Sync again to bring them back." } else { "A sync creates them. If one already ran, its result below says what stopped it." };
        out.push(cause(Tone::Danger, title, "Git has them and the cluster doesn't.", &some_names(&missing), todo));
    }
    let degraded: Vec<&&Value> = resources.iter().filter(|r| r["health"]["status"] == "Degraded").collect();
    for r in degraded.iter().take(3) {
        let m = r["health"]["message"].as_str().unwrap_or("");
        out.push(cause(Tone::Danger, format!("{} is degraded", resource_name(r)), "Argo CD's health check for this kind says it isn't working.", m, kind_todo(r["kind"].as_str().unwrap_or(""))));
    }
    if degraded.len() > 3 {
        out.push(cause(Tone::Danger, format!("And {} more objects are degraded", degraded.len() - 3), "", "", "They are in the list below, worst first."));
    }
    if health_of(o) == "Degraded" && degraded.is_empty() && missing.is_empty() && st["health"]["message"].is_string() {
        out.push(cause(Tone::Danger, "The app is degraded", "Argo CD's health check for the app says so.", st["health"]["message"].as_str().unwrap_or(""), "Open the objects below; the one that isn't healthy has the reason."));
    }
    if health_of(o) == "Progressing" && phase != "Running" {
        let waiting: Vec<String> = resources.iter().filter(|r| r["health"]["status"] == "Progressing").map(|r| resource_name(r)).collect();
        let since = pod::time_of(&st["health"]["lastTransitionTime"]);
        let long = since.map(|t| now - t > 10 * 60).unwrap_or(false);
        out.push(cause(
            if long { Tone::Warning } else { Tone::Info },
            if waiting.is_empty() { "Waiting for the app to become healthy".to_string() } else { format!("Waiting for {}", some_names(&waiting)) },
            if long { format!("It has not been healthy for {}: a rollout that is stuck (an image that can't be pulled, a pod that can't start) stays like this.", kube::human_duration(now - since.unwrap_or(now))) } else { "Something it made is still starting. This is usual just after a sync.".to_string() },
            "",
            if long { "Open the objects that are progressing: their pods' state, events and logs." } else { "" },
        ));
    }
    // Out of step with Git: whether it will be put back is its own answer.
    if let Some(b) = put_back(o, project, now) {
        let off: Vec<String> = resources.iter().filter(|r| r["status"] == "OutOfSync" && r["hook"] != true).map(|r| resource_name(r)).collect();
        let said = if off.is_empty() { String::new() } else { some_names(&off) };
        let (tone, todo) = match b.short {
            "by itself" => (Tone::Info, ""),
            "no, failed" => (Tone::Danger, "Fix what made the last sync fail (see above), then sync again or push a new commit."),
            "window shut" => (Tone::Warning, "Wait for the window to open, or sync by hand if the window lets that through."),
            "next commit" => (Tone::Warning, "Sync it by hand to undo the change now. To have such changes undone by themselves, turn on self-heal in the app's sync policy."),
            _ => (Tone::Warning, "Sync it (here, in Argo CD, or from a pipeline) or turn on auto-sync in its sync policy. If the change in the cluster is wanted, put it in Git."),
        };
        out.push(cause(tone, "Out of step with Git", b.says, &said, todo));
    } else if sync_of(o) == "Unknown" && o["metadata"]["annotations"]["argocd.argoproj.io/skip-reconcile"] != "true" && st["conditions"].as_array().map(|c| c.is_empty()).unwrap_or(true) && !matches!(phase, "Running") {
        out.push(cause(Tone::Info, "Argo CD hasn't compared it yet", "There is no sync status. It is new, or Argo CD hasn't got to it.", "", "Wait a minute. If it stays, look at Argo CD's application controller pods."));
    }
    // Left behind: Git no longer has them and a sync won't remove them.
    let gone: Vec<String> = resources.iter().filter(|r| r["requiresPruning"] == true).map(|r| resource_name(r)).collect();
    let auto = &spec["syncPolicy"]["automated"];
    if !gone.is_empty() && !(auto.is_object() && auto["enabled"] != false && auto["prune"] == true) {
        out.push(cause(Tone::Warning, format!("{} left that Git no longer has", many(gone.len() as i64, "object")), "They are still in the cluster and a sync doesn't remove them, because pruning is off.", &some_names(&gone), "Delete them by hand, or sync with prune, or turn on prune in the app's sync policy."));
    }
    if o["metadata"]["annotations"]["argocd.argoproj.io/skip-reconcile"] == "true" {
        out.push(cause(Tone::Info, "Argo CD leaves it alone", "The annotation skip-reconcile is set, so nothing about this app is compared or synced.", "", "Remove the annotation to let Argo CD look at it again."));
    } else if let Some(t) = pod::time_of(&st["reconciledAt"]).filter(|t| now - t > 24 * 3600) {
        out.push(cause(Tone::Info, format!("Not compared for {}", kube::human_duration(now - t)), "Argo CD normally compares an app every few minutes. This one hasn't been looked at for a long time.", "", "Check that Argo CD's application controller is running."));
    }
    // The same thing twice (a condition and the failed sync say it alike): once.
    let mut seen: Vec<(String, String)> = vec![];
    out.retain(|c| {
        let k = (c.title.clone(), c.said.clone());
        if seen.contains(&k) {
            return false;
        }
        seen.push(k);
        true
    });
    out.sort_by_key(|c| rank_of(c.tone));
    out
}

/// Does any of it need a person?
pub(super) fn needs_look(c: &[Cause]) -> bool {
    c.iter().any(|c| matches!(c.tone, Tone::Danger | Tone::Warning))
}

// ---------- source and revision ----------

/// One source of an app, in words.
#[derive(Debug, PartialEq)]
pub(super) struct Source {
    pub repo: String,
    /// "chart nginx", "folder apps/shop", "values for the other sources".
    pub what: String,
    pub target: String,
    /// The revision that was compared (the commit, short).
    pub deployed: String,
    pub extras: Vec<String>,
}

/// The sources of an app (one, or several), each with the revision that was compared.
pub(super) fn sources(o: &Value) -> Vec<Source> {
    let spec = &o["spec"];
    let list: Vec<&Value> = if spec["source"].is_object() { vec![&spec["source"]] } else { spec["sources"].as_array().into_iter().flatten().collect() };
    let rev = &o["status"]["sync"];
    let revs: Vec<String> = if rev["revisions"].is_array() { rev["revisions"].as_array().into_iter().flatten().map(|r| revision(r.as_str().unwrap_or(""))).collect() } else { vec![revision(rev["revision"].as_str().unwrap_or(""))] };
    list.iter()
        .enumerate()
        .map(|(i, s)| {
            let what = if let Some(c) = s["chart"].as_str() {
                format!("chart {c}")
            } else if let Some(p) = s["path"].as_str().filter(|p| !p.is_empty()) {
                if p == "." { "the top folder".to_string() } else { format!("folder {p}") }
            } else if s["ref"].is_string() {
                format!("files for the others, as {}", text(&s["ref"]))
            } else {
                "the whole repository".to_string()
            };
            let mut extras = vec![];
            let h = &s["helm"];
            let files: Vec<&str> = h["valueFiles"].as_array().into_iter().flatten().filter_map(|f| f.as_str()).collect();
            if !files.is_empty() {
                extras.push(format!("Helm values from {}", files.join(", ")));
            }
            let n = h["parameters"].as_array().map(|a| a.len()).unwrap_or(0) + h["fileParameters"].as_array().map(|a| a.len()).unwrap_or(0);
            if n > 0 {
                extras.push(format!("{} set in the app itself", many(n as i64, "Helm value")));
            }
            if h["values"].as_str().map(|v| !v.trim().is_empty()).unwrap_or(false) || h["valuesObject"].is_object() {
                extras.push("Helm values written in the app".into());
            }
            if let Some(n) = h["releaseName"].as_str() {
                extras.push(format!("release name {n}"));
            }
            if s["kustomize"].is_object() {
                extras.push("built with Kustomize".into());
            }
            if s["directory"]["recurse"] == true {
                extras.push("plain YAML, folders included".into());
            }
            Source { repo: text(&s["repoURL"]), what, target: s["targetRevision"].as_str().filter(|t| !t.is_empty()).unwrap_or("HEAD").to_string(), deployed: revs.get(i).cloned().unwrap_or_default(), extras }
        })
        .collect()
}

// ---------- the last sync, and the history ----------

/// One object in the result of a sync.
#[derive(Debug, PartialEq)]
pub(super) struct SyncRow {
    pub tone: Tone,
    pub kind: String,
    pub name: String,
    pub ns: String,
    /// "Synced", "Pruned", "SyncFailed"..., with the hook's type when it is a hook.
    pub word: String,
    pub message: String,
}

/// The current (or last) operation, in words.
#[derive(Debug, PartialEq)]
pub(super) struct OpInfo {
    pub tone: Tone,
    pub phase: String,
    pub started: Option<i64>,
    pub finished: Option<i64>,
    pub message: String,
    pub by: String,
    /// "sync to 1a2b3c4d, prune, replace".
    pub what: String,
    pub retry: String,
    /// A sync that was asked for and hasn't begun.
    pub waiting: bool,
    pub rows: Vec<SyncRow>,
}

pub(super) fn operation(o: &Value) -> Option<OpInfo> {
    let op = &o["status"]["operationState"];
    let waiting = o["operation"].is_object() && !matches!(op["phase"].as_str(), Some("Running"));
    if !op.is_object() && !waiting {
        return None;
    }
    let phase = op["phase"].as_str().unwrap_or(if waiting { "Waiting" } else { "" }).to_string();
    let tone = match phase.as_str() {
        "Succeeded" => Tone::Success,
        "Failed" | "Error" => Tone::Danger,
        "Running" | "Terminating" => Tone::Info,
        _ => Tone::Warning,
    };
    let sync = if op["operation"]["sync"].is_object() { &op["operation"]["sync"] } else { &o["operation"]["sync"] };
    let target = revs(sync);
    let mut what: Vec<String> = vec![];
    what.push(if target.is_empty() { "sync".to_string() } else { format!("sync to {}", target.split(',').map(revision).collect::<Vec<_>>().join(", ")) });
    if sync["prune"] == true {
        what.push("prune".into());
    }
    if sync["dryRun"] == true {
        what.push("dry run".into());
    }
    for x in sync["syncOptions"].as_array().into_iter().flatten().filter_map(|x| x.as_str()) {
        what.push(x.trim_end_matches("=true").to_lowercase());
    }
    let init = if op["operation"]["initiatedBy"].is_object() { &op["operation"]["initiatedBy"] } else { &o["operation"]["initiatedBy"] };
    let by = if init["automated"] == true { "auto-sync".to_string() } else { init["username"].as_str().filter(|u| !u.is_empty()).unwrap_or("not recorded").to_string() };
    let retry = match (op["retryCount"].as_i64().filter(|n| *n > 0), o["spec"]["syncPolicy"]["retry"]["limit"].as_i64().filter(|l| *l > 0)) {
        (Some(n), Some(l)) => format!("retry {n} of {l}"),
        (Some(n), None) => format!("retry {n}"),
        _ => String::new(),
    };
    let mut rows: Vec<SyncRow> = op["syncResult"]["resources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["status"] != "Synced" || r["hookType"].is_string())
        .map(|r| {
            let status = text(&r["status"]);
            let hook = r["hookType"].as_str();
            let hp = r["hookPhase"].as_str().unwrap_or("");
            let tone = if status == "SyncFailed" || matches!(hp, "Failed" | "Error") { Tone::Danger } else if matches!(hp, "Running" | "Terminating") { Tone::Info } else if matches!(status.as_str(), "Pruned" | "Synced") || hp == "Succeeded" { Tone::Success } else { Tone::Warning };
            let word = match hook {
                Some(h) => format!("{h} hook, {}", if hp.is_empty() { status.to_lowercase() } else { hp.to_lowercase() }),
                None => face::spaced(&status),
            };
            SyncRow { tone, kind: text(&r["kind"]), name: text(&r["name"]), ns: text(&r["namespace"]), word, message: truncate(r["message"].as_str().unwrap_or(""), 300) }
        })
        .collect();
    rows.sort_by_key(|r| rank_of(r.tone));
    Some(OpInfo { tone, phase, started: pod::time_of(&op["startedAt"]), finished: pod::time_of(&op["finishedAt"]), message: op["message"].as_str().unwrap_or("").to_string(), by, what: what.join(", "), retry, waiting, rows })
}

/// A deployment in the app's history.
#[derive(Debug, PartialEq)]
pub(super) struct Deployed {
    pub id: i64,
    pub revision: String,
    /// What was deployed: the repository's folder or chart, short.
    pub what: String,
    pub at: Option<i64>,
    /// How long the deployment took.
    pub took: String,
    pub by: String,
}

/// `status.history`, the latest first.
pub(super) fn history(o: &Value) -> Vec<Deployed> {
    o["status"]["history"]
        .as_array()
        .into_iter()
        .flatten()
        .rev()
        .map(|e| {
            let src = if e["source"].is_object() { &e["source"] } else { &e["sources"][0] };
            let at = pod::time_of(&e["deployedAt"]);
            let began = pod::time_of(&e["deployStartedAt"]);
            Deployed {
                id: e["id"].as_i64().unwrap_or(0),
                revision: revision(e["revision"].as_str().or(e["revisions"][0].as_str()).unwrap_or("")),
                what: src["chart"].as_str().map(|c| format!("chart {c}")).or_else(|| src["path"].as_str().filter(|p| !p.is_empty() && *p != ".").map(|p| format!("folder {p}"))).unwrap_or_default(),
                at,
                took: match (began, at) {
                    (Some(b), Some(a)) if a >= b => kube::human_duration(a - b),
                    _ => String::new(),
                },
                by: if e["initiatedBy"]["automated"] == true { "auto-sync".into() } else { e["initiatedBy"]["username"].as_str().filter(|u| !u.is_empty()).unwrap_or("not recorded").to_string() },
            }
        })
        .collect()
}

// ---------- what's in it ----------

/// One object an app manages.
#[derive(Debug, PartialEq)]
pub(super) struct Res {
    pub tone: Tone,
    pub group: String,
    pub kind: String,
    pub ns: String,
    pub name: String,
    pub sync: String,
    pub health: String,
    pub message: String,
    pub prune: bool,
    pub hook: bool,
}

impl Res {
    /// "OutOfSync, Degraded".
    pub fn word(&self) -> String {
        match (self.sync.as_str(), self.health.as_str()) {
            (a, "") => a.to_string(),
            ("", b) => b.to_string(),
            (a, b) => format!("{a}, {b}"),
        }
    }
}

fn kind_weight(k: &str) -> u8 {
    match k {
        "Application" | "ApplicationSet" => 0,
        "Deployment" | "StatefulSet" | "DaemonSet" | "Rollout" | "CronJob" | "Job" => 1,
        "Service" | "Ingress" | "Route" | "HTTPRoute" => 2,
        "ConfigMap" | "Secret" | "ExternalSecret" | "PersistentVolumeClaim" => 3,
        "Namespace" | "CustomResourceDefinition" => 5,
        _ => 4,
    }
}

/// The objects an app manages, the ones that aren't well first.
pub(super) fn app_objects(o: &Value) -> Vec<Res> {
    let mut v: Vec<Res> = st_resources(o)
        .map(|r| {
            let (sy, h) = (text(&r["status"]), text(&r["health"]["status"]));
            let tone = match (h.as_str(), sy.as_str()) {
                ("Degraded" | "Missing", _) => Tone::Danger,
                (_, "OutOfSync") => Tone::Warning,
                ("Progressing", _) => Tone::Info,
                (_, "Synced") => Tone::Success,
                _ => Tone::Muted,
            };
            Res { tone, group: text(&r["group"]), kind: text(&r["kind"]), ns: text(&r["namespace"]), name: text(&r["name"]), sync: sy, health: h, message: truncate(r["health"]["message"].as_str().unwrap_or(""), 200), prune: r["requiresPruning"] == true, hook: r["hook"] == true }
        })
        .collect();
    v.sort_by(|a, b| rank_of(a.tone).cmp(&rank_of(b.tone)).then(kind_weight(&a.kind).cmp(&kind_weight(&b.kind))).then(a.kind.cmp(&b.kind)).then(a.name.cmp(&b.name)));
    v
}

/// The pods a workload made, from the pods read in its cluster: by its selector, or by owner for a Job.
pub(super) fn pods_of<'a>(kind: &str, w: &Value, pods: &[&'a Value]) -> Vec<&'a Value> {
    let ns = w["metadata"]["namespace"].as_str().unwrap_or("");
    pods.iter()
        .filter(|p| p["metadata"]["namespace"].as_str().unwrap_or("") == ns)
        .filter(|p| match kind {
            "Deployment" | "StatefulSet" | "DaemonSet" | "ReplicaSet" => w["spec"]["selector"].is_object() && podnet::selector_matches(&w["spec"]["selector"], &p["metadata"]["labels"]),
            "Job" => p["metadata"]["ownerReferences"].as_array().into_iter().flatten().any(|r| r["kind"] == "Job" && r["name"] == w["metadata"]["name"]),
            _ => false,
        })
        .copied()
        .collect()
}

// ---------- ApplicationSets ----------

/// A generator of an ApplicationSet, in plain words: what the apps are made from.
pub(super) fn generator_words(g: &Value) -> String {
    let sel = |s: &Value| -> String {
        let mut p: Vec<String> = s["matchLabels"].as_object().into_iter().flatten().map(|(k, v)| format!("{k}={}", v.as_str().unwrap_or(""))).collect();
        p.extend(s["matchExpressions"].as_array().into_iter().flatten().map(|e| format!("{} {}", text(&e["key"]), text(&e["operator"]).to_lowercase())));
        p.join(", ")
    };
    if g["list"].is_object() {
        let n = g["list"]["elements"].as_array().map(|a| a.len()).unwrap_or(0);
        let keys: Vec<String> = g["list"]["elements"].as_array().and_then(|a| a.first()).and_then(|e| e.as_object()).map(|m| m.keys().take(4).cloned().collect()).unwrap_or_default();
        return format!("a fixed list of {}{}", many(n as i64, "item"), if keys.is_empty() { String::new() } else { format!(", each with {}", keys.join(", ")) });
    }
    if g["clusters"].is_object() {
        let s = sel(&g["clusters"]["selector"]);
        return if s.is_empty() { "every cluster Argo CD knows".into() } else { format!("every cluster Argo CD knows that has {s}") };
    }
    if g["git"].is_object() {
        let x = &g["git"];
        let (repo, rev) = (text(&x["repoURL"]), x["revision"].as_str().filter(|r| !r.is_empty()).unwrap_or("HEAD"));
        let dirs: Vec<String> = x["directories"].as_array().into_iter().flatten().map(|d| if d["exclude"] == true { format!("not {}", text(&d["path"])) } else { text(&d["path"]) }).collect();
        let files: Vec<String> = x["files"].as_array().into_iter().flatten().map(|f| text(&f["path"])).collect();
        return if !files.is_empty() { format!("one app per file {} in {repo} at {rev}", files.join(", ")) } else { format!("one app per folder {} in {repo} at {rev}", if dirs.is_empty() { "(any)".into() } else { dirs.join(", ") }) };
    }
    if g["pullRequest"].is_object() {
        let x = &g["pullRequest"];
        for (host, what) in [("github", "GitHub"), ("gitlab", "GitLab"), ("gitea", "Gitea"), ("bitbucket", "Bitbucket"), ("bitbucketServer", "Bitbucket Server"), ("azuredevops", "Azure DevOps")] {
            if x[host].is_object() {
                let r = &x[host];
                let repo = [r["owner"].as_str(), r["repo"].as_str(), r["project"].as_str(), r["workspace"].as_str()].iter().flatten().copied().collect::<Vec<_>>().join("/");
                return format!("one app per open pull request of {repo} on {what}");
            }
        }
        return "one app per open pull request".into();
    }
    if g["scmProvider"].is_object() {
        let x = &g["scmProvider"];
        for (host, what, key) in [("github", "GitHub", "organization"), ("gitlab", "GitLab", "group"), ("gitea", "Gitea", "owner"), ("bitbucket", "Bitbucket", "owner"), ("bitbucketServer", "Bitbucket Server", "project"), ("azureDevOps", "Azure DevOps", "organization")] {
            if x[host].is_object() {
                return format!("one app per repository of {} on {what}", x[host][key].as_str().unwrap_or("an account"));
            }
        }
        return "one app per repository of a Git host".into();
    }
    if g["clusterDecisionResource"].is_object() {
        let x = &g["clusterDecisionResource"];
        return format!("the clusters a decision resource picks ({})", x["name"].as_str().or(x["configMapRef"].as_str()).unwrap_or("not named"));
    }
    if g["plugin"].is_object() {
        return format!("whatever a plugin answers (config map {})", g["plugin"]["configMapRef"]["name"].as_str().unwrap_or("not named"));
    }
    if g["matrix"].is_object() || g["merge"].is_object() {
        let (k, head) = if g["matrix"].is_object() { ("matrix", "every combination of") } else { ("merge", "merged by key") };
        let inner: Vec<String> = g[k]["generators"].as_array().into_iter().flatten().map(generator_words).collect();
        let keys: Vec<&str> = g[k]["mergeKeys"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
        let mid = if k == "merge" && !keys.is_empty() { format!(" {}", keys.join(", ")) } else { String::new() };
        return format!("{head}{mid}: ({})", inner.join(") and ("));
    }
    let name = g.as_object().and_then(|m| m.keys().find(|k| !matches!(k.as_str(), "selector" | "requeueAfterSeconds" | "template"))).cloned().unwrap_or_default();
    if name.is_empty() { "nothing written".into() } else { format!("a {name} generator") }
}

pub(super) fn generators(set: &Value) -> Vec<String> {
    set["spec"]["generators"].as_array().into_iter().flatten().map(generator_words).collect()
}

/// What an ApplicationSet's own message means (beyond what `explain` knows of Git and charts).
fn set_explain(msg: &str) -> Option<(&'static str, &'static str, &'static str)> {
    let m = msg.to_lowercase();
    let m = m.as_str();
    if has(m, &["map has no entry for key", "can't evaluate field", "function \"", "unexpected \"", "template:"]) && !has(m, &["helm"]) {
        return Some(("The template uses a value the generators don't give", "A {{name}} in the template has no matching field in what the generators produce.", "Compare the names in the template with the fields the generators give (see above); mind the spelling."));
    }
    if has(m, &["application spec is invalid", "applicationset spec is invalid"]) {
        return Some(("The apps it would make are invalid", "The template, once filled in, gives an Application Argo CD refuses.", "The message names the app and the field: fix the template (project, source, destination)."));
    }
    if has(m, &["rate limit", "429", "too many requests"]) {
        return Some(("The Git host is limiting requests", "The generator asks the host's API too often for what it allows.", "Give the set a token, or make requeueAfterSeconds longer."));
    }
    if has(m, &["cluster"]) && has(m, &["not found", "no cluster", "unable to"]) {
        return Some(("A cluster it names isn't registered", "The generator or template points at a cluster Argo CD doesn't know.", "Register the cluster in Argo CD, or fix the name."));
    }
    explain(msg)
}

/// What the pods of a workload are doing, for those that aren't well: "2 are CrashLoopBackOff, 1 is Pending".
pub(super) fn pod_words(statuses: &[String]) -> String {
    let mut c: Vec<(String, usize)> = vec![];
    for s in statuses.iter().filter(|s| !matches!(s.as_str(), "Running" | "Completed" | "Succeeded")) {
        match c.iter_mut().find(|x| x.0 == *s) {
            Some(x) => x.1 += 1,
            None => c.push((s.clone(), 1)),
        }
    }
    c.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    c.iter().map(|(s, n)| format!("{n} {} {s}", if *n == 1 { "is" } else { "are" })).collect::<Vec<_>>().join(", ")
}

/// How an ApplicationSet is and why: (tone, word, causes).
pub(super) fn set_state(set: &Value) -> (Tone, String, Vec<Cause>) {
    let mut why = vec![];
    let conditions = set["status"]["conditions"].as_array().map(|c| c.len()).unwrap_or(0);
    let err = set["status"]["conditions"].as_array().into_iter().flatten().any(|c| c["type"] == "ErrorOccurred" && c["status"] == "True");
    for c in set["status"]["conditions"].as_array().into_iter().flatten() {
        let (t, st, msg) = (c["type"].as_str().unwrap_or(""), c["status"].as_str().unwrap_or(""), c["message"].as_str().unwrap_or(""));
        if !((t == "ErrorOccurred" && st == "True") || (matches!(t, "ParametersGenerated" | "ResourcesUpToDate") && st == "False")) {
            continue;
        }
        let title = match t {
            "ErrorOccurred" => "The set has an error",
            "ParametersGenerated" => "The generators gave no result",
            _ => "The apps aren't all up to date",
        };
        // "No result" and "not up to date" follow from an error: the error says it.
        if err && t != "ErrorOccurred" {
            continue;
        }
        why.push(match set_explain(msg) {
            Some((t, w, d)) => cause(Tone::Danger, t, w, msg, d),
            None => cause(if err { Tone::Danger } else { Tone::Warning }, title, "The ApplicationSet controller reports this on the set.", msg, "The message says which generator or app it concerns."),
        });
    }
    why.sort_by_key(|c| rank_of(c.tone));
    let (tone, word) = match (why.is_empty(), err, conditions) {
        (_, true, _) => (Tone::Danger, "Error"),
        (false, _, _) => (Tone::Warning, "Not up to date"),
        (true, _, 0) => (Tone::Muted, "No status yet"),
        _ => (Tone::Success, "Up to date"),
    };
    (tone, word.into(), why)
}

/// What the template of a set makes, as facts.
pub(super) fn template_facts(set: &Value) -> Vec<(String, String)> {
    let t = &set["spec"]["template"];
    let src = if t["spec"]["source"].is_object() { &t["spec"]["source"] } else { &t["spec"]["sources"][0] };
    let mut v = vec![];
    if let Some(n) = t["metadata"]["name"].as_str() {
        v.push(("App names".to_string(), n.to_string()));
    }
    if let Some(p) = t["spec"]["project"].as_str() {
        v.push(("Project".into(), p.into()));
    }
    if let Some(r) = src["repoURL"].as_str() {
        v.push(("Source".into(), format!("{r}{}", src["path"].as_str().map(|p| format!(" · {p}")).or(src["chart"].as_str().map(|c| format!(" · chart {c}"))).unwrap_or_default())));
    }
    let d = &t["spec"]["destination"];
    if d.is_object() {
        v.push(("Goes to".into(), format!("{} / {}", cluster_words(d), d["namespace"].as_str().unwrap_or("?"))));
    }
    if let Some(s) = set["spec"]["strategy"]["type"].as_str() {
        v.push(("Roll-out".into(), if s == "RollingSync" { "one step at a time (progressive sync)".into() } else { s.into() }));
    }
    if set["spec"]["syncPolicy"]["preserveResourcesOnDeletion"] == true {
        v.push(("If the set is deleted".into(), "what its apps made stays".into()));
    }
    v
}

/// The apps a set made, from their owner.
pub(super) fn apps_of_set<'a>(set: &Value, apps: &'a [Value]) -> Vec<&'a Value> {
    apps.iter().filter(|a| set_of(a).as_deref() == set["metadata"]["name"].as_str() && ns_of(a) == ns_of(set)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn states() {
        let s = |sync: &str, health: &str, phase: &str| app_state(&json!({"status": {"sync": {"status": sync}, "health": {"status": health}, "operationState": {"phase": phase, "message": "m"}, "resources": [{"kind": "Service", "name": "web", "status": sync}]}}));
        assert_eq!(s("Synced", "Healthy", "Succeeded").0, Tone::Success);
        let o = s("OutOfSync", "Healthy", "Succeeded");
        assert_eq!((o.0, o.1.as_str(), o.2[0].as_str()), (Tone::Warning, "Out of sync", "Out of sync: Service web"));
        assert_eq!(s("OutOfSync", "Healthy", "Failed").1, "Sync failed");
        assert_eq!(s("Synced", "Degraded", "Succeeded").0, Tone::Danger);
        assert_eq!(s("OutOfSync", "Missing", "Running").0, Tone::Info);
        assert_eq!(s("", "", "").0, Tone::Warning);
    }

    #[test]
    fn asking() {
        let o = json!({"spec": {"syncPolicy": {"syncOptions": ["CreateNamespace=true"]}}});
        let p: Value = serde_json::from_str(&sync_patch(&o, None)).unwrap();
        assert_eq!(p["operation"]["sync"], json!({"prune": false, "syncOptions": ["CreateNamespace=true"]}));
        let b: Value = serde_json::from_str(&sync_patch(&o, Some(&json!({"id": 3, "revision": "abc", "source": {"path": "x"}})))).unwrap();
        assert_eq!((&b["operation"]["sync"]["revision"], &b["operation"]["sync"]["source"]["path"]), (&json!("abc"), &json!("x")));
        assert_eq!(patch_args("c", "n", APPS, "a", "{}").join(" "), "--context c -n n patch applications.argoproj.io a --type=merge -p {}");
        assert_eq!(revision("0123456789abcdef0123456789abcdef01234567"), "01234567");
        assert_eq!(revision("v1.2"), "v1.2");
    }

    fn out(policy: Value, extra: Value) -> Value {
        let mut o = json!({"metadata": {"namespace": "argocd", "name": "shop"}, "spec": {"project": "default", "destination": {"namespace": "shop", "server": "https://kubernetes.default.svc"}, "syncPolicy": policy},
            "status": {"sync": {"status": "OutOfSync", "revision": "aaaa111"}, "operationState": {"phase": "Succeeded", "operation": {"sync": {"revision": "aaaa111"}}, "syncResult": {"revision": "aaaa111"}}}});
        if let Some(m) = extra.as_object() {
            for (k, v) in m {
                o["status"][k] = v.clone();
            }
        }
        o
    }

    #[test]
    fn put_back_or_not() {
        let none = json!(null);
        let p = |o: &Value| put_back(o, Some(&none), 0).unwrap();
        assert_eq!(p(&out(json!({}), json!({}))).short, "by hand");
        assert_eq!(p(&out(json!({"automated": {"selfHeal": true}}), json!({}))).short, "by itself");
        assert_eq!(p(&out(json!({"automated": {}}), json!({}))).short, "next commit");
        assert_eq!(p(&out(json!({"automated": {"enabled": false, "selfHeal": true}}), json!({}))).short, "by hand", "switched off");
        // A newer commit in Git is applied by auto-sync without self-heal.
        let newer = out(json!({"automated": {}}), json!({"sync": {"status": "OutOfSync", "revision": "bbbb222"}}));
        assert_eq!(p(&newer).short, "by itself");
        // A commit that failed isn't tried again, unless there's a retry policy.
        let mut failed = newer.clone();
        failed["status"]["operationState"] = json!({"phase": "Failed", "operation": {"sync": {"revision": "bbbb222"}}, "syncResult": {"revision": "aaaa111"}});
        assert_eq!(p(&failed).short, "no, failed");
        failed["spec"]["syncPolicy"]["retry"] = json!({"limit": 5});
        assert_eq!(p(&failed).short, "by itself");
        // Synced: nothing to say. Projects not read: said.
        let mut synced = out(json!({}), json!({}));
        synced["status"]["sync"]["status"] = json!("Synced");
        assert!(put_back(&synced, None, 0).is_none());
        assert!(put_back(&out(json!({}), json!({})), None, 0).unwrap().notes[0].contains("aren't known"));
        // What's left over and what's ignored.
        let mut o = out(json!({"automated": {"selfHeal": true}}), json!({"resources": [{"kind": "Service", "name": "old", "requiresPruning": true}]}));
        o["spec"]["ignoreDifferences"] = json!([{"kind": "Deployment", "jsonPointers": ["/spec/replicas"]}]);
        let n = p(&o).notes;
        assert!(n[0].contains("1 thing") && n[0].contains("prune is off") && n[1].contains("1 rule"), "{n:?}");
        let mut skip = out(json!({"automated": {"selfHeal": true}}), json!({}));
        skip["metadata"]["annotations"] = json!({"argocd.argoproj.io/skip-reconcile": "true"});
        assert_eq!(p(&skip).short, "by hand");
    }

    #[test]
    fn sync_windows() {
        // 2026-12-07 10:30 UTC, a Monday.
        let now = 1_796_639_400 - 1_796_639_400 % 86_400 + 10 * 3600 + 1800;
        let app = out(json!({"automated": {"selfHeal": true}}), json!({}));
        let proj = |w: Value| json!({"spec": {"syncWindows": w}});
        let w = windows(&app, &proj(json!([{"kind": "deny", "schedule": "0 10 * * *", "duration": "1h", "applications": ["sh*"]}])), now);
        assert!(w.auto_shut.unwrap().contains("deny window") && w.hand_shut);
        let w = windows(&app, &proj(json!([{"kind": "deny", "schedule": "0 10 * * *", "duration": "1h", "applications": ["sh*"], "manualSync": true}])), now);
        assert!(!w.hand_shut);
        assert_eq!(windows(&app, &proj(json!([{"kind": "deny", "schedule": "0 8 * * *", "duration": "1h", "namespaces": ["shop"]}])), now), Windows::default(), "closed again");
        assert_eq!(windows(&app, &proj(json!([{"kind": "deny", "schedule": "0 10 * * *", "duration": "1h", "applications": ["other"]}])), now), Windows::default(), "another app");
        let w = windows(&app, &proj(json!([{"kind": "allow", "schedule": "0 22 * * *", "duration": "2h", "clusters": ["*"]}])), now);
        assert!(w.auto_shut.unwrap().contains("allow window") && w.hand_shut);
        assert_eq!(windows(&app, &proj(json!([{"kind": "allow", "schedule": "0 9 * * *", "duration": "3h", "clusters": ["*"]}])), now).auto_shut, None);
        let w = windows(&app, &proj(json!([{"kind": "deny", "schedule": "0 10 * * *", "duration": "1h", "applications": ["*"], "timeZone": "Europe/Paris"}])), now);
        assert!(w.auto_shut.is_none() && w.unknown.unwrap().contains("Europe/Paris"));
        let held = put_back(&app, Some(&proj(json!([{"kind": "deny", "schedule": "0 10 * * *", "duration": "90m", "applications": ["*"]}]))), now).unwrap();
        assert_eq!(held.short, "window shut");
        assert_eq!((secs_of("1h30m"), secs_of("45s"), secs_of("2d"), secs_of("")), (Some(5400), Some(45), None, None));
    }

    #[test]
    fn app_of_apps() {
        let root = json!({"metadata": {"namespace": "argocd", "name": "root"}, "status": {"resources": [
            {"group": "argoproj.io", "kind": "Application", "namespace": "argocd", "name": "shop"},
            {"group": "argoproj.io", "kind": "Application", "name": "web"},
            {"group": "", "kind": "Service", "namespace": "argocd", "name": "x"}]}});
        assert_eq!(children(&root), vec![("argocd".to_string(), "shop".to_string()), ("argocd".into(), "web".into())]);
        let shop = json!({"metadata": {"namespace": "argocd", "name": "shop"}});
        assert_eq!(parent_of(&[root.clone(), shop.clone()], &shop), Some(("argocd".into(), "root".into())));
        // Only the tracking on it: the parent isn't among the apps read.
        let tracked = json!({"metadata": {"namespace": "argocd", "name": "lab", "annotations": {"argocd.argoproj.io/tracking-id": "root:argoproj.io/Application:argocd/lab"}}});
        assert_eq!(parent_of(&[], &tracked), Some(("argocd".into(), "root".into())));
        let other_ns = json!({"metadata": {"namespace": "team", "name": "lab", "annotations": {"argocd.argoproj.io/tracking-id": "team_root:argoproj.io/Application:team/lab"}}});
        assert_eq!(parent_of(&[], &other_ns), Some(("team".into(), "root".into())));
        let not_app = json!({"metadata": {"namespace": "argocd", "name": "lab", "annotations": {"argocd.argoproj.io/tracking-id": "root:apps/Deployment:argocd/lab"}}});
        assert_eq!(parent_of(&[], &not_app), None);
        assert_eq!(parent_of(&[], &shop), None);
    }

    fn app(sync: &str, health: &str) -> Value {
        json!({"metadata": {"namespace": "argocd", "name": "shop"}, "spec": {"project": "shop", "destination": {"server": "https://kubernetes.default.svc", "namespace": "shop"}}, "status": {"sync": {"status": sync}, "health": {"status": health}}})
    }

    fn titles(c: &[Cause]) -> Vec<String> {
        c.iter().map(|c| c.title.clone()).collect()
    }

    #[test]
    fn front_counts_and_picks() {
        let apps = [app("Synced", "Healthy"), app("OutOfSync", "Degraded"), app("", ""), app("Synced", "Missing"), app("Synced", "Suspended"), app("Synced", "Progressing")];
        let c = counts(apps.iter());
        assert_eq!((c.total, c.synced, c.out_of_sync, c.sync_unknown), (6, 4, 1, 1));
        assert_eq!((c.healthy, c.degraded, c.missing, c.suspended, c.progressing, c.health_unknown), (1, 1, 1, 1, 1, 1));
        let p = Pick { health: Some("Degraded"), sync: None };
        assert!(p.any() && p.allows(&apps[1]) && !p.allows(&apps[0]));
        let both = Pick { health: Some("Healthy"), sync: Some("OutOfSync") };
        assert!(!apps.iter().any(|a| both.allows(a)));
        assert!(!Pick::default().any() && Pick::default().allows(&apps[2]));
    }

    #[test]
    fn grouping() {
        let mut a = app("Synced", "Healthy");
        assert_eq!((project_of(&a), cluster_of(&a), destination_of(&a)), ("shop".to_string(), "in-cluster".to_string(), "in-cluster / shop".to_string()));
        assert_eq!(group_name(Grouping::Set, &a), "Made by hand");
        a["metadata"]["ownerReferences"] = json!([{"kind": "ApplicationSet", "name": "shop-envs"}]);
        assert_eq!(set_of(&a).as_deref(), Some("shop-envs"));
        a["spec"]["destination"] = json!({"server": "https://192.0.2.7:6443/", "namespace": ""});
        a["spec"]["project"] = json!("");
        assert_eq!((project_of(&a), destination_of(&a)), ("default".to_string(), "192.0.2.7:6443 / (its own)".to_string()));
        a["spec"]["destination"] = json!({"name": "edge-1", "namespace": "web"});
        assert_eq!(cluster_of(&a), "edge-1");
        // The worst group first, then the bigger count of amber, then by name.
        let (ok, bad, warn) = (app("Synced", "Healthy"), app("Synced", "Degraded"), app("OutOfSync", "Healthy"));
        let mut other = ok.clone();
        other["spec"]["project"] = json!("infra");
        let mut other2 = warn.clone();
        other2["spec"]["project"] = json!("a-team");
        let sums = group_sums(&[&ok, &other, &bad, &other2], Grouping::Project);
        assert_eq!(sums.iter().map(|g| (g.name.as_str(), g.apps, g.red, g.amber)).collect::<Vec<_>>(), vec![("shop", 2, 1, 0), ("a-team", 1, 0, 1), ("infra", 1, 0, 0)]);
    }

    #[test]
    fn explain_the_usual_messages() {
        let t = |m: &str| explain(m).map(|x| x.0).unwrap_or("-");
        assert_eq!(t("rpc error: code = Unknown desc = failed to list refs: dial tcp: i/o timeout"), "Argo CD can't reach the repository");
        assert_eq!(t("app is not allowed in project: application repo https://git.example.com/shop.git is not permitted in project 'shop'"), "The project doesn't allow it");
        assert_eq!(t("Error: template: shop/templates/x.yaml: nil pointer evaluating interface {}.name (helm template failed)"), "Helm can't render the chart");
        assert!(explain("everything is fine").is_none());
        // The words of an app whose message is long keep their first lines only.
        let c = condition_cause("ComparisonError", "rpc error: authentication required");
        assert_eq!(c.tone, Tone::Danger);
    }

    #[test]
    fn why_red_failed_hook() {
        let mut o = app("OutOfSync", "Healthy");
        o["status"]["operationState"] = json!({"phase": "Failed", "message": "one or more synchronization tasks completed unsuccessfully", "syncResult": {"resources": [
            {"group": "batch", "kind": "Job", "namespace": "shop", "name": "migrate", "status": "SyncFailed", "hookType": "PreSync", "hookPhase": "Failed", "message": "Job has reached the specified backoff limit"}]}});
        let c = causes(&o, None, 1_000_000);
        assert!(c[0].tone == Tone::Danger && c[0].title.contains("PreSync") && c[0].title.contains("migrate"), "{:?}", titles(&c));
        assert!(c[0].said.contains("backoff"));
        assert!(needs_look(&c));
    }

    #[test]
    fn why_red_missing_and_degraded() {
        let mut o = app("OutOfSync", "Degraded");
        o["status"]["resources"] = json!([
            {"group": "apps", "kind": "Deployment", "namespace": "shop", "name": "web", "status": "Synced", "health": {"status": "Degraded", "message": "does not have minimum availability"}},
            {"kind": "Service", "namespace": "shop", "name": "web", "status": "OutOfSync", "health": {"status": "Missing"}}]);
        let c = causes(&o, None, 1_000_000);
        let t = titles(&c);
        assert!(t.iter().any(|x| x.contains("Deployment web is degraded")), "{t:?}");
        assert!(t.iter().any(|x| x.contains("Service web isn't in the cluster")), "{t:?}");
        assert!(c.windows(2).all(|w| rank_of(w[0].tone) <= rank_of(w[1].tone)), "worst first");
        // Many degraded: three, then how many more.
        let mut many = app("Synced", "Degraded");
        many["status"]["resources"] = json!((0..5).map(|i| json!({"kind": "Deployment", "name": format!("d{i}"), "health": {"status": "Degraded"}})).collect::<Vec<_>>());
        assert!(titles(&causes(&many, None, 0)).contains(&"And 2 more objects are degraded".to_string()));
    }

    #[test]
    fn why_well_apps_have_nothing() {
        let mut o = app("Synced", "Healthy");
        o["status"]["reconciledAt"] = json!("2026-12-17T10:00:00Z");
        let now = pod::time_of(&o["status"]["reconciledAt"]).unwrap() + 60;
        assert!(causes(&o, None, now).is_empty());
        assert!(!needs_look(&causes(&o, None, now)));
        // Not looked at for days: worth knowing, not red.
        let late = now + 3 * 24 * 3600;
        let c = causes(&o, None, late);
        assert_eq!(c.len(), 1);
        assert!(c[0].title.starts_with("Not compared for") && !needs_look(&c));
    }

    #[test]
    fn why_no_sync_status_and_skip_reconcile() {
        let o = app("", "Healthy");
        assert!(titles(&causes(&o, None, 0)).contains(&"Argo CD hasn't compared it yet".to_string()));
        let mut s = app("", "Healthy");
        s["metadata"]["annotations"] = json!({"argocd.argoproj.io/skip-reconcile": "true"});
        let t = titles(&causes(&s, None, 0));
        assert_eq!(t, vec!["Argo CD leaves it alone".to_string()]);
    }

    #[test]
    fn why_leftovers_need_prune() {
        let mut o = app("Synced", "Healthy");
        o["status"]["resources"] = json!([{"kind": "ConfigMap", "name": "old", "namespace": "shop", "status": "OutOfSync", "requiresPruning": true}]);
        let c = causes(&o, None, 0);
        assert!(c.iter().any(|c| c.tone == Tone::Warning && c.title.contains("left that Git no longer has")), "{:?}", titles(&c));
        o["spec"]["syncPolicy"] = json!({"automated": {"prune": true}});
        assert!(!titles(&causes(&o, None, 0)).iter().any(|t| t.contains("left that Git")));
    }

    #[test]
    fn why_progressing_for_long() {
        let mut o = app("Synced", "Progressing");
        o["status"]["health"]["lastTransitionTime"] = json!("2026-12-17T10:00:00Z");
        let t0 = pod::time_of(&o["status"]["health"]["lastTransitionTime"]).unwrap();
        assert_eq!(causes(&o, None, t0 + 60)[0].tone, Tone::Info);
        assert_eq!(causes(&o, None, t0 + 3600)[0].tone, Tone::Warning);
    }

    #[test]
    fn source_in_words() {
        let mut o = app("Synced", "Healthy");
        o["spec"]["source"] = json!({"repoURL": "https://git.example.com/shop.git", "targetRevision": "main", "path": "apps/shop"});
        o["status"]["sync"]["revision"] = json!("1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b");
        let s = sources(&o);
        assert_eq!(s.len(), 1);
        assert_eq!((s[0].what.as_str(), s[0].target.as_str(), s[0].deployed.as_str()), ("folder apps/shop", "main", "1a2b3c4d"));
        o["spec"]["source"] = Value::Null;
        o["spec"]["sources"] = json!([{"repoURL": "https://charts.example.com", "chart": "web", "targetRevision": "1.2.3"}, {"repoURL": "https://git.example.com/values.git", "ref": "values"}]);
        o["status"]["sync"]["revisions"] = json!(["1.2.3", "9f8e7d6c5b4a"]);
        let s = sources(&o);
        assert_eq!(s.len(), 2);
        assert_eq!((s[0].what.as_str(), s[0].deployed.as_str()), ("chart web", "1.2.3"));
    }

    #[test]
    fn operation_and_history() {
        let mut o = app("Synced", "Healthy");
        assert!(operation(&o).is_none());
        o["status"]["operationState"] = json!({"phase": "Succeeded", "message": "successfully synced (all tasks run)", "startedAt": "2026-12-17T10:00:00Z", "finishedAt": "2026-12-17T10:00:09Z",
            "operation": {"initiatedBy": {"automated": true}, "sync": {"revision": "1a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b", "prune": true}},
            "syncResult": {"resources": [{"kind": "Deployment", "name": "web", "namespace": "shop", "status": "Synced", "message": "deployment.apps/web configured"}]}});
        let op = operation(&o).unwrap();
        assert_eq!((op.tone, op.phase.as_str(), op.by.as_str()), (Tone::Success, "Succeeded", "auto-sync"));
        assert!(op.what.contains("1a2b3c4d") && op.what.contains("prune"), "{}", op.what);
        // Only what isn't plainly synced is listed.
        assert_eq!(op.rows.len(), 0);
        assert_eq!(op.finished.unwrap() - op.started.unwrap(), 9);
        // Asked for, not begun.
        let mut w = app("OutOfSync", "Healthy");
        w["operation"] = json!({"sync": {}});
        assert!(operation(&w).unwrap().waiting);
        o["status"]["history"] = json!([
            {"id": 1, "revision": "aaaaaaaa1111", "deployedAt": "2026-12-17T09:00:09Z", "deployStartedAt": "2026-12-17T09:00:00Z", "source": {"path": "apps/shop"}, "initiatedBy": {"username": "ann"}},
            {"id": 2, "revision": "bbbbbbbb2222", "deployedAt": "2026-12-17T10:00:09Z", "initiatedBy": {"automated": true}}]);
        let h = history(&o);
        assert_eq!(h.iter().map(|d| d.id).collect::<Vec<_>>(), vec![2, 1]);
        assert_eq!((h[1].by.as_str(), h[1].what.as_str(), h[1].took.as_str()), ("ann", "folder apps/shop", "9s"));
        assert_eq!(h[0].by, "auto-sync");
    }

    #[test]
    fn objects_worst_first_and_their_pods() {
        let mut o = app("OutOfSync", "Degraded");
        o["status"]["resources"] = json!([
            {"kind": "Service", "name": "web", "status": "Synced", "health": {"status": "Healthy"}},
            {"kind": "ConfigMap", "name": "cfg", "status": "OutOfSync"},
            {"group": "apps", "kind": "Deployment", "name": "web", "status": "Synced", "health": {"status": "Degraded", "message": "no minimum availability"}}]);
        let r = app_objects(&o);
        assert_eq!(r.iter().map(|r| r.kind.as_str()).collect::<Vec<_>>(), vec!["Deployment", "ConfigMap", "Service"]);
        assert_eq!(r[0].word(), "Synced, Degraded");
        assert_eq!(r[1].word(), "OutOfSync");
        let w = json!({"metadata": {"namespace": "shop", "name": "web"}, "spec": {"selector": {"matchLabels": {"app": "web"}}}});
        let (p1, p2, p3) = (json!({"metadata": {"namespace": "shop", "name": "a", "labels": {"app": "web"}}}), json!({"metadata": {"namespace": "other", "name": "b", "labels": {"app": "web"}}}), json!({"metadata": {"namespace": "shop", "name": "c", "labels": {"app": "db"}}}));
        let got = pods_of("Deployment", &w, &[&p1, &p2, &p3]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0]["metadata"]["name"], "a");
        let job = json!({"metadata": {"namespace": "shop", "name": "mig"}});
        let jp = json!({"metadata": {"namespace": "shop", "name": "mig-x", "ownerReferences": [{"kind": "Job", "name": "mig"}]}});
        assert_eq!(pods_of("Job", &job, &[&jp, &p1]).len(), 1);
        assert!(pods_of("Service", &w, &[&p1]).is_empty());
    }

    #[test]
    fn pods_that_arent_well() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(pod_words(&s(&["Running", "Running"])), "");
        assert_eq!(pod_words(&s(&["CrashLoopBackOff", "Running", "CrashLoopBackOff", "Pending"])), "2 are CrashLoopBackOff, 1 is Pending");
    }

    #[test]
    fn generators_in_words() {
        let w = |v: Value| generator_words(&v);
        assert_eq!(w(json!({"list": {"elements": [{"env": "dev", "url": "x"}, {"env": "prod", "url": "y"}]}})), "a fixed list of 2 items, each with env, url");
        assert_eq!(w(json!({"clusters": {}})), "every cluster Argo CD knows");
        assert_eq!(w(json!({"clusters": {"selector": {"matchLabels": {"env": "prod"}}}})), "every cluster Argo CD knows that has env=prod");
        assert_eq!(w(json!({"git": {"repoURL": "https://git.example.com/shop.git", "revision": "main", "directories": [{"path": "apps/*"}, {"path": "apps/old", "exclude": true}]}})), "one app per folder apps/*, not apps/old in https://git.example.com/shop.git at main");
        assert_eq!(w(json!({"pullRequest": {"github": {"owner": "example-org", "repo": "shop"}}})), "one app per open pull request of example-org/shop on GitHub");
        let m = w(json!({"matrix": {"generators": [{"clusters": {}}, {"list": {"elements": [{"a": 1}]}}]}}));
        assert!(m.starts_with("every combination of: (every cluster Argo CD knows) and (a fixed list of 1 item"), "{m}");
        assert_eq!(w(json!({})), "nothing written");
        assert_eq!(w(json!({"somethingNew": {}})), "a somethingNew generator");
    }

    #[test]
    fn sets_say_what_is_wrong() {
        let mut set = json!({"metadata": {"name": "team-previews", "namespace": "argocd"}, "status": {"conditions": [
            {"type": "ErrorOccurred", "status": "True", "message": "error listing repos: GET https://api.example.com/x: 403 API rate limit exceeded"},
            {"type": "ParametersGenerated", "status": "False", "message": "error generating params"},
            {"type": "ResourcesUpToDate", "status": "False", "message": "not up to date"}]}});
        let (tone, word, why) = set_state(&set);
        assert_eq!((tone, word.as_str()), (Tone::Danger, "Error"));
        assert_eq!(why.len(), 1, "{:?}", titles(&why));
        set["status"]["conditions"] = json!([{"type": "ErrorOccurred", "status": "False"}, {"type": "ParametersGenerated", "status": "True"}, {"type": "ResourcesUpToDate", "status": "True"}]);
        let (tone, word, why) = set_state(&set);
        assert_eq!((tone, word.as_str(), why.len()), (Tone::Success, "Up to date", 0));
        set["status"]["conditions"] = json!([{"type": "ResourcesUpToDate", "status": "False", "message": "waiting"}]);
        assert_eq!(set_state(&set).0, Tone::Warning);
        set["status"] = json!({});
        assert_eq!(set_state(&set).1, "No status yet");
    }

    #[test]
    fn apps_of_a_set_and_the_template() {
        let mut a = app("Synced", "Healthy");
        a["metadata"]["ownerReferences"] = json!([{"kind": "ApplicationSet", "name": "shop-envs"}]);
        let b = app("Synced", "Healthy");
        let apps = [a, b];
        let set = json!({"metadata": {"namespace": "argocd", "name": "shop-envs"}, "spec": {"template": {"metadata": {"name": "shop-{{env}}"}, "spec": {"project": "shop", "source": {"repoURL": "https://git.example.com/shop.git", "path": "apps/{{env}}"}, "destination": {"server": "https://kubernetes.default.svc", "namespace": "shop-{{env}}"}}}}});
        assert_eq!(apps_of_set(&set, &apps).len(), 1);
        let f = template_facts(&set);
        assert!(f.iter().any(|x| x.0 == "App names" && x.1 == "shop-{{env}}"));
        assert!(f.iter().any(|x| x.0 == "Goes to" && x.1 == "in-cluster / shop-{{env}}"), "{f:?}");
    }

    #[test]
    fn windows_in_rows() {
        let project = json!({"spec": {"syncWindows": [{"kind": "deny", "schedule": "0 0 * * *", "duration": "24h", "applications": ["shop"]}, {"kind": "allow", "schedule": "0 0 * * *", "duration": "1h", "applications": ["other"]}]}});
        let rows = window_rows(&app("Synced", "Healthy"), &project, 1_800_000_000);
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn same_cluster() {
        let o = app("", "");
        assert!(goes_here(&o, "prod-eu", "prod-eu", "https://192.0.2.10:6443"));
        let mut r = app("", "");
        r["spec"]["destination"] = json!({"name": "edge-1"});
        assert!(!goes_here(&r, "prod-eu", "prod-eu", "https://192.0.2.10:6443"));
        r["spec"]["destination"] = json!({"name": "prod-eu"});
        assert!(goes_here(&r, "prod-eu", "prod-eu", "https://192.0.2.10:6443"));
        r["spec"]["destination"] = json!({"server": "https://192.0.2.10:6443"});
        assert!(goes_here(&r, "prod-eu", "prod-eu", "https://192.0.2.10:6443"));
    }

    #[test]
    fn parents_by_owner_list() {
        let root = json!({"metadata": {"namespace": "argocd", "name": "root"}, "status": {"resources": [{"group": "argoproj.io", "kind": "Application", "namespace": "argocd", "name": "shop"}]}});
        let m = parent_map(&[root]);
        assert_eq!(m.get(&("argocd".to_string(), "shop".to_string())), Some(&("argocd".to_string(), "root".to_string())));
    }
}
