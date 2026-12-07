//! Argo CD: which apps are out of step and why, what's in each, its history; sync and roll back.

use super::dash::line;
use super::face::{many, Face, Fact, Side};
use super::ops::{ago, ns_of, obj, summary, table, text, worst_first, Item};
use super::pg::{label_at, panel, pill};
use super::podxray::Go;
use super::work::{name_of, said};
use super::*;

pub(super) const APPS: &str = "applications.argoproj.io";
pub(super) const PROJECTS: &str = "appprojects.argoproj.io";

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

/// The sync windows of a project (`spec.syncWindows`) that apply to this app, judged at `now` (UTC). A deny window
/// that's open holds syncs back; allow windows, when there are any, hold them back while none is open.
pub(super) fn windows(app: &Value, project: &Value, now: i64) -> Windows {
    let name = name_of(app);
    let dest = &app["spec"]["destination"];
    let ns = dest["namespace"].as_str().unwrap_or("");
    let clusters = [dest["server"].as_str().unwrap_or(""), dest["name"].as_str().unwrap_or("")];
    let any = |l: &Value, s: &[&str]| l.as_array().into_iter().flatten().filter_map(|p| p.as_str()).any(|p| s.iter().any(|x| !x.is_empty() && glob_match(p, x)));
    let mut w = Windows::default();
    let (mut allows, mut allow_open, mut allow_hand) = (0, false, false);
    let mut deny: Option<String> = None;
    let mut deny_hand = true;
    let mut odd = vec![];
    for x in project["spec"]["syncWindows"].as_array().into_iter().flatten() {
        if !(any(&x["applications"], &[name]) || any(&x["namespaces"], &[ns]) || any(&x["clusters"], &clusters)) {
            continue;
        }
        let (kind, sched, dur) = (x["kind"].as_str().unwrap_or(""), x["schedule"].as_str().unwrap_or(""), x["duration"].as_str().unwrap_or(""));
        let tz = x["timeZone"].as_str().unwrap_or("");
        let open = match (crate::cron::parse(sched), secs_of(dur)) {
            _ if !matches!(tz, "" | "UTC" | "Etc/UTC") => None,
            (Some(s), Some(d)) if d <= 48 * 3600 => Some(s.last_due(now).map(|t| now < t + d).unwrap_or(false)),
            _ => None,
        };
        let Some(open) = open else {
            odd.push(format!("{kind} \"{sched}\" for {dur}{}", if tz.is_empty() { String::new() } else { format!(" ({tz})") }));
            continue;
        };
        match kind {
            "allow" => {
                allows += 1;
                if open {
                    allow_open = true;
                }
                allow_hand |= x["manualSync"] == true;
            }
            "deny" if open => {
                deny.get_or_insert(format!("a deny window (\"{sched}\" for {dur}) is open now"));
                deny_hand &= x["manualSync"] != true;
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

/// The app that makes this one, from what the apps manage, or else from the tracking Argo CD puts on it.
pub(super) fn parent_of(apps: &[Value], o: &Value) -> Option<(String, String)> {
    let me = (ns_of(o).to_string(), name_of(o).to_string());
    if let Some(p) = apps.iter().find(|a| children(a).contains(&me)) {
        return Some((ns_of(p).to_string(), name_of(p).to_string()));
    }
    let md = &o["metadata"];
    let by = md["annotations"]["argocd.argoproj.io/tracking-id"].as_str().and_then(|t| t.split_once(':')).filter(|(_, rest)| rest.starts_with("argoproj.io/Application:")).map(|(a, _)| a.to_string()).or_else(|| md["labels"]["argocd.argoproj.io/instance"].as_str().map(String::from))?;
    // An app outside Argo CD's own namespace is tracked as "namespace_name".
    Some(match by.split_once('_') {
        Some((n, a)) => (n.to_string(), a.to_string()),
        None => (me.0, by),
    })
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

fn revision(r: &str) -> String {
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

/// Where a resource of an app leads: its page, when Kubedog has one.
pub(super) fn resource_go(app: &KubedogApp, ctx: &str, r: &Value) -> Option<Go> {
    let (kind, ns, name) = (r["kind"].as_str()?, r["namespace"].as_str().unwrap_or(""), r["name"].as_str()?);
    let group = r["group"].as_str().unwrap_or("");
    if let Some((i, _)) = app.crds.iter().enumerate().find(|(_, k)| k.kind == kind && k.group == group) {
        return Some(Go::Custom(crds::CustomSel { ctx: ctx.into(), idx: i as u32, ns: ns.into(), name: name.into() }));
    }
    workload::kind_named(kind).map(|k| obj(ctx, k, ns, name))
}

impl KubedogApp {
    /// An app's project as read (Null when it isn't among them), None when the projects weren't read.
    fn argo_project(&self, ctx: &str, o: &Value) -> Option<Value> {
        let k = self.crds.get(self.crd_index(PROJECTS)? as usize)?;
        let l = self.lists.get(&Self::custom_list_key(ctx, k)).filter(|l| l.fetched.is_some() && l.error.is_none())?;
        let p = o["spec"]["project"].as_str().unwrap_or("default");
        Some(l.items.iter().find(|x| name_of(x) == p).cloned().unwrap_or(Value::Null))
    }

    pub(super) fn argo_page(&mut self, ui: &mut Ui) -> Option<Go> {
        // For pictures: KUBEDOG_SHOT_OBJ=<app> opens that app's page, once it's read.
        if self.screenshot.is_some() && !self.shot_opened {
            if let Ok(n) = std::env::var("KUBEDOG_SHOT_OBJ") {
                if let Some((c, o)) = self.op_items(APPS).into_iter().find(|(_, o)| name_of(o) == n) {
                    let sel = crds::CustomSel { ctx: c.to_string(), idx: self.crd_index(APPS).unwrap_or(0), ns: ns_of(o).into(), name: n };
                    self.powers.sel = Some(sel);
                    self.shot_opened = true;
                }
            }
        }
        if let Some(s) = self.powers.sel.clone() {
            return self.argo_app(ui, &s);
        }
        let now = kube::now_secs();
        let apps: Vec<(String, Value)> = self.op_items(APPS).into_iter().map(|(c, o)| (c.to_string(), o.clone())).collect();
        let mut sels: Vec<crds::CustomSel> = vec![];
        let idx = self.crd_index(APPS).unwrap_or(0);
        let items: Vec<Item> = apps
            .iter()
            .map(|(c, o)| {
                let (t, w, why) = app_state(o);
                let back = put_back(o, self.argo_project(c, o).as_ref(), now);
                let all = self.op_all(c, APPS);
                let family = match (parent_of(all, o), children(o).len()) {
                    (_, n) if n > 0 => many(n as i64, "app"),
                    (Some(p), _) => format!("of {}", p.1),
                    _ => String::new(),
                };
                let st = &o["status"];
                let src = if o["spec"]["source"].is_object() { &o["spec"]["source"] } else { &o["spec"]["sources"][0] };
                let sel = crds::CustomSel { ctx: c.clone(), idx, ns: ns_of(o).into(), name: name_of(o).into() };
                let cells = vec![
                    self.full_name(c, o),
                    w,
                    why.first().cloned().unwrap_or_default(),
                    back.as_ref().map(|b| b.short.to_string()).unwrap_or_default(),
                    family,
                    text(&o["spec"]["destination"]["namespace"]),
                    format!("{}{}", text(&src["path"]), src["chart"].as_str().unwrap_or("")),
                    revision(st["sync"]["revision"].as_str().unwrap_or("")),
                    ago(now, pod::time_of(&st["operationState"]["finishedAt"])),
                ];
                sels.push(sel.clone());
                Item::new(t, cells).tip(format!("{} (project {})\n{}{}", self.full_name(c, o), text(&o["spec"]["project"]), why.join("\n"), back.map(|b| format!("\nPut back by itself? {}", b.says)).unwrap_or_default())).go(Some(Go::Custom(sel)))
            })
            .collect();
        face::show(ui, &{ let mut f = summary(&items, "app"); let sets = self.op_items("applicationsets.argoproj.io").len(); if sets > 0 { f.sub = format!("{}, {}", f.sub, many(sets as i64, "application set")); } f }, Side::None);
        ui.add_space(10.0);
        self.bad_switch(ui);
        let mut items = self.op_filter(items);
        worst_first(&mut items);
        let none = self.op_missing(APPS).unwrap_or("None.".into());
        let g = table(ui, &format!("Applications ({})", items.len()), "click one for what's in it, its history and syncing", &[("App", 0.17), ("State", 0.1), ("Why", 0.21), ("Put back", 0.1), ("App of apps", 0.09), ("Namespace", 0.09), ("Path", 0.08), ("Revision", 0.08), ("Synced", 0.08)], &items, 200, &none);
        let mut go = None;
        match g {
            // Opens here, with its tree and history.
            Some(Go::Custom(s)) => self.powers.sel = Some(s),
            g => go = g,
        }
        let sets: Vec<Item> = self.op_items("applicationsets.argoproj.io").into_iter().map(|(c, o)| {
            let err = o["status"]["conditions"].as_array().into_iter().flatten().find(|x| x["type"] == "ErrorOccurred" && x["status"] == "True");
            let (t, w) = match err { Some(e) => (Tone::Danger, truncate(e["message"].as_str().unwrap_or(""), 200)), None => (Tone::Success, "Generating".into()) };
            Item::new(t, vec![self.full_name(c, o), w, many(o["status"]["resourcesCount"].as_i64().unwrap_or(0), "app")]).go(self.custom_go(c, "applicationsets.argoproj.io", o))
        }).collect();
        if !sets.is_empty() {
            let sets = self.op_filter(sets);
            go = table(ui, &format!("Application sets ({})", sets.len()), "", &[("Set", 0.4), ("State", 0.4), ("Makes", 0.2)], &sets, 60, "None.").or(go);
        }
        go
    }

    /// One app: what's in it, what the last sync said, and its history.
    fn argo_app(&mut self, ui: &mut Ui, s: &crds::CustomSel) -> Option<Go> {
        let mut go = None;
        let id = pg::PgId { ctx: s.ctx.clone(), ns: s.ns.clone(), name: s.name.clone() };
        if self.super_back(ui, &id, "Argo CD") {
            self.powers.sel = None;
            return None;
        }
        let Some(o) = self.op_all(&s.ctx, APPS).iter().find(|o| name_of(o) == s.name && ns_of(o) == s.ns).cloned() else {
            said(ui, "This app is no longer there.", TEXT_SUBTLE());
            return None;
        };
        let now = kube::now_secs();
        let (tone, head, why) = app_state(&o);
        let (spec, st) = (&o["spec"], &o["status"]);
        let src = if spec["source"].is_object() { &spec["source"] } else { &spec["sources"][0] };
        let auto = &spec["syncPolicy"]["automated"];
        let is_auto = auto.is_object() && auto["enabled"] != false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(&s.name).size(z(20.0)).color(TEXT_DEFAULT()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Sync", true, false) {
                    let body = format!("Ask Argo CD to sync “{}” now? It applies what's in Git; nothing is pruned.", s.name);
                    self.request(Action::Run { sel: Selected { ctx: s.ctx.clone(), kind: Kind::Pods, ns: s.ns.clone(), name: s.name.clone() }, args: patch_args(&s.ctx, &s.ns, APPS, &s.name, &sync_patch(&o, None)), what: format!("Sync of {} asked for", s.name) }, "Sync".into(), body, "Sync", false);
                }
                if button(ui, "Compare again", false, false) {
                    let args = ["--context", &s.ctx, "-n", &s.ns, "annotate", APPS, &s.name, "argocd.argoproj.io/refresh=normal", "--overwrite"].iter().map(|x| x.to_string()).collect();
                    self.request(Action::Run { sel: Selected { ctx: s.ctx.clone(), kind: Kind::Pods, ns: s.ns.clone(), name: s.name.clone() }, args, what: format!("{} is compared with Git again", s.name) }, "Compare again".into(), format!("Ask Argo CD to compare “{}” with Git again? It sets an annotation; nothing is synced by it, unless auto-sync is on.", s.name), "Compare", false);
                }
                if button(ui, "Object page", false, false) {
                    go = Some(Go::Custom(s.clone()));
                }
            });
        });
        ui.add_space(6.0);
        let f = Face {
            tone,
            head,
            sub: format!("last sync {}", ago(now, pod::time_of(&st["operationState"]["finishedAt"]))),
            notes: why,
            pills: vec![],
            facts: vec![
                Fact::new("Project", text(&spec["project"])),
                Fact::new("Source", text(&src["repoURL"])),
                Fact::new("Path", format!("{}{}", text(&src["path"]), src["chart"].as_str().unwrap_or(""))),
                Fact::new("Target revision", text(&src["targetRevision"])),
                Fact::new("Synced revision", revision(st["sync"]["revision"].as_str().unwrap_or(""))),
                Fact::new("Namespace", text(&spec["destination"]["namespace"])),
                Fact::new("Auto-sync", if is_auto { format!("on{}{}", if auto["prune"] == true { ", prunes" } else { "" }, if auto["selfHeal"] == true { ", heals itself" } else { "" }) } else { "off".into() }),
                Fact::new("Health", text(&st["health"]["status"])),
                Fact::new("Sync", text(&st["sync"]["status"])),
            ],
        };
        face::show(ui, &f, Side::None);
        ui.add_space(12.0);
        if let Some(b) = put_back(&o, self.argo_project(&s.ctx, &o).as_ref(), now) {
            card(ui, |ui| {
                panel(ui, "Will Argo CD put it back by itself?", "from its sync policy and its project's sync windows");
                ui.horizontal(|ui| pill(ui, b.short, tone_color(b.tone)));
                ui.add_space(4.0);
                said(ui, &b.says, TEXT_DEFAULT());
                for n in &b.notes {
                    said(ui, n, TEXT_SUBTLE());
                }
            });
            ui.add_space(12.0);
        }
        // App of apps: the one that makes this app, and those it makes.
        let all = self.op_all(&s.ctx, APPS).to_vec();
        let idx = self.crd_index(APPS).unwrap_or(0);
        let row = |role: &str, ns: &str, name: &str| -> Item {
            match all.iter().find(|a| ns_of(a) == ns && name_of(a) == name) {
                Some(a) => {
                    let (t, w, _) = app_state(a);
                    Item::new(t, vec![name.to_string(), w, role.to_string(), ns.to_string()]).go(Some(Go::Custom(crds::CustomSel { ctx: s.ctx.clone(), idx, ns: ns.into(), name: name.into() })))
                }
                None => Item::new(Tone::Muted, vec![name.to_string(), "not seen".into(), role.to_string(), ns.to_string()]).tip(format!("{name}: not among the apps read here (another namespace, or not made yet)")),
            }
        };
        let mut fam: Vec<Item> = parent_of(&all, &o).map(|(ns, n)| row("makes this app", &ns, &n)).into_iter().collect();
        let mut kids: Vec<Item> = children(&o).iter().map(|(ns, n)| row("made by this app", ns, n)).collect();
        worst_first(&mut kids);
        fam.extend(kids);
        if !fam.is_empty() {
            match table(ui, "App of apps", "the app that makes this one, and the apps it makes", &[("App", 0.36), ("State", 0.2), ("", 0.24), ("Namespace", 0.2)], &fam, 100, "") {
                Some(Go::Custom(c)) => {
                    self.powers.sel = Some(c);
                    return None;
                }
                g => go = g.or(go),
            }
        }
        self.bad_switch(ui);
        let mut items: Vec<Item> = st["resources"].as_array().into_iter().flatten().map(|r| {
            let (sy, h) = (text(&r["status"]), text(&r["health"]["status"]));
            let t = match (h.as_str(), sy.as_str()) { ("Degraded" | "Missing", _) => Tone::Danger, (_, "OutOfSync") => Tone::Warning, ("Progressing", _) => Tone::Info, (_, "Synced") => Tone::Success, _ => Tone::Muted };
            let word = match (sy.as_str(), h.as_str()) { (a, "") => a.to_string(), (a, b) => format!("{a}, {b}") };
            Item::new(t, vec![text(&r["name"]), word, text(&r["kind"]), text(&r["namespace"]), truncate(r["health"]["message"].as_str().unwrap_or(""), 200)]).go(resource_go(self, &s.ctx, r))
        }).collect();
        items = self.op_filter(items);
        worst_first(&mut items);
        match table(ui, &format!("What's in it ({})", items.len()), "", &[("Name", 0.34), ("State", 0.18), ("Kind", 0.16), ("Namespace", 0.14), ("Message", 0.18)], &items, 200, "Nothing.") {
            // An app it makes opens here, as the apps of the list do.
            Some(Go::Custom(c)) if c.idx == idx => {
                self.powers.sel = Some(c);
                return None;
            }
            g => go = g.or(go),
        }
        // History.
        let mut back: Option<Value> = None;
        card(ui, |ui| {
            panel(ui, "History", if is_auto { "auto-sync is on, so an older revision would be replaced at once: switch it off in Git first" } else { "" });
            ui.spacing_mut().item_spacing.y = 0.0;
            let h: Vec<&Value> = st["history"].as_array().into_iter().flatten().rev().collect();
            if h.is_empty() {
                said(ui, "None kept.", TEXT_SUBTLE());
            }
            for (i, e) in h.iter().enumerate().take(15) {
                let (r, _) = line(ui, u(30.0), false);
                let t = pod::time_of(&e["deployedAt"]);
                label_at(ui, ui.painter(), r.left_center(), &format!("#{}", e["id"]), 12.5, TEXT_SUBTLE(), u(50.0));
                label_at(ui, ui.painter(), egui::pos2(r.left() + u(60.0), r.center().y), &revision(e["revision"].as_str().or(e["revisions"][0].as_str()).unwrap_or("")), 13.0, TEXT_DEFAULT(), u(160.0));
                label_at(ui, ui.painter(), egui::pos2(r.left() + u(230.0), r.center().y), &format!("{}{}", ago(now, t), t.map(|t| format!(", {}", pod::when(t))).unwrap_or_default()), 12.5, TEXT_MUTED(), u(280.0));
                label_at(ui, ui.painter(), egui::pos2(r.left() + u(530.0), r.center().y), if e["initiatedBy"]["automated"] == true { "automatic" } else { e["initiatedBy"]["username"].as_str().unwrap_or("") }, 12.5, TEXT_SUBTLE(), u(140.0));
                if i == 0 {
                    label_at(ui, ui.painter(), egui::pos2(r.right() - u(80.0), r.center().y), "current", 12.0, SUCCESS(), u(80.0));
                } else if !is_auto {
                    let b = egui::Rect::from_min_size(egui::pos2(r.right() - u(96.0), r.top() + 2.0), egui::vec2(u(96.0), u(26.0)));
                    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(b).layout(Layout::right_to_left(Align::Center)));
                    if button(&mut c, "Roll back", false, false) {
                        back = Some((*e).clone());
                    }
                }
            }
        });
        if let Some(h) = back {
            let body = format!("Roll “{}” back to #{} ({})? Argo CD applies that revision; nothing is pruned.", s.name, h["id"], revision(h["revision"].as_str().unwrap_or("")));
            self.request(Action::Run { sel: Selected { ctx: s.ctx.clone(), kind: Kind::Pods, ns: s.ns.clone(), name: s.name.clone() }, args: patch_args(&s.ctx, &s.ns, APPS, &s.name, &sync_patch(&o, Some(&h))), what: format!("Rollback of {} asked for", s.name) }, "Roll back".into(), body, "Roll back", false);
        }
        go
    }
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
}
