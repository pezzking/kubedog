//! Pods running old config: a config map or secret written after a container started, which the container takes
//! in a way that doesn't follow changes (as variables, or a single file mounted by subPath). Only names, who wrote
//! and when are asked for; kubectl prints nothing of the values.

use super::face::{many, Face, Side};
use super::nodeloss::owner_of;
use super::ops::{ns_of, obj, table, worst_first, Item};
use super::podxray::Go;
use super::work::{name_of, said};
use super::*;

/// What kubectl prints for each config map or secret: namespace, name, when it was made, and for each writer when
/// it last wrote, with `=d` when it wrote the values (`data`, `binaryData`). Never the values.
const TIMES: &str = "go-template={{range .items}}{{.metadata.namespace}}{{\"\\t\"}}{{.metadata.name}}{{\"\\t\"}}{{.metadata.creationTimestamp}}{{\"\\t\"}}{{range .metadata.managedFields}}{{.time}}{{if .fieldsV1}}{{if or (index .fieldsV1 \"f:data\") (index .fieldsV1 \"f:binaryData\")}}=d{{end}}{{end}},{{end}}{{\"\\n\"}}{{end}}";

/// A container taking a config map or secret in a way that doesn't follow changes.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Use {
    pub container: String,
    /// "configmap" or "secret".
    pub kind: &'static str,
    pub name: String,
    /// The keys it takes as variables, or the file taken by subPath. Empty with `all`.
    pub keys: Vec<String>,
    /// All keys, as variables (envFrom).
    pub all: bool,
    /// As variables; otherwise as a single file (subPath).
    pub vars: bool,
}

impl Use {
    pub fn how(&self) -> String {
        if !self.vars {
            format!("as the file {} (subPath)", self.keys.join(", "))
        } else if self.all {
            "all its keys as variables".into()
        } else {
            format!("as variables: {}", self.keys.join(", "))
        }
    }
}

/// What the containers of a pod take in ways that don't follow changes.
pub(super) fn fixed_uses(p: &Value) -> Vec<Use> {
    let mut out: Vec<Use> = vec![];
    let mut add = |c: &str, kind: &'static str, name: Option<&str>, key: Option<&str>, vars: bool| {
        let Some(name) = name else { return };
        let u = match out.iter_mut().find(|u| u.container == c && u.kind == kind && u.name == name && u.vars == vars) {
            Some(u) => u,
            None => {
                out.push(Use { container: c.into(), kind, name: name.into(), keys: vec![], all: false, vars });
                out.last_mut().unwrap()
            }
        };
        match key {
            Some(k) if !u.keys.iter().any(|x| x == k) => u.keys.push(k.into()),
            Some(_) => {}
            None => u.all = true,
        }
    };
    let vols: HashMap<&str, &Value> = p["spec"]["volumes"].as_array().into_iter().flatten().filter_map(|v| Some((v["name"].as_str()?, v))).collect();
    for c in p["spec"]["containers"].as_array().into_iter().flatten() {
        let cn = c["name"].as_str().unwrap_or("");
        for e in c["env"].as_array().into_iter().flatten() {
            let (cm, s) = (&e["valueFrom"]["configMapKeyRef"], &e["valueFrom"]["secretKeyRef"]);
            add(cn, "configmap", cm["name"].as_str(), Some(cm["key"].as_str().unwrap_or("")), true);
            add(cn, "secret", s["name"].as_str(), Some(s["key"].as_str().unwrap_or("")), true);
        }
        for e in c["envFrom"].as_array().into_iter().flatten() {
            add(cn, "configmap", e["configMapRef"]["name"].as_str(), None, true);
            add(cn, "secret", e["secretRef"]["name"].as_str(), None, true);
        }
        for m in c["volumeMounts"].as_array().into_iter().flatten() {
            let Some(sub) = m["subPath"].as_str().or(m["subPathExpr"].as_str()).filter(|s| !s.is_empty()) else { continue };
            let Some(v) = m["name"].as_str().and_then(|n| vols.get(n)) else { continue };
            add(cn, "configmap", v["configMap"]["name"].as_str(), Some(sub), false);
            add(cn, "secret", v["secret"]["secretName"].as_str(), Some(sub), false);
            for s in v["projected"]["sources"].as_array().into_iter().flatten() {
                add(cn, "configmap", s["configMap"]["name"].as_str(), Some(sub), false);
                add(cn, "secret", s["secret"]["name"].as_str(), Some(sub), false);
            }
        }
    }
    out
}

/// When a config map or secret was last written: by a writer of its values (`data`), or when that isn't told,
/// by anyone (`data` false: perhaps only its labels).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Changed {
    pub at: i64,
    pub data: bool,
}

/// From kubectl's line: when it was made, and "time=d,time," of its writers.
pub(super) fn last_change(created: &str, writers: &str) -> Option<Changed> {
    let made = kube::parse_time(created);
    let all: Vec<(i64, bool)> = writers.split(',').filter(|w| !w.is_empty()).filter_map(|w| { let (t, d) = w.strip_suffix("=d").map(|t| (t, true)).unwrap_or((w, false)); Some((kube::parse_time(t)?, d)) }).collect();
    let data = all.iter().filter(|w| w.1).map(|w| w.0).max();
    let any = all.iter().map(|w| w.0).max();
    match (data, any) {
        (Some(t), _) => Some(Changed { at: t.max(made.unwrap_or(0)), data: true }),
        (None, Some(t)) => Some(Changed { at: t.max(made.unwrap_or(0)), data: false }),
        _ => made.map(|t| Changed { at: t, data: false }),
    }
}

/// kubectl's answer to `TIMES` as JSON: [{"k", "ns", "name", "at", "data"}].
pub(super) fn parse_times(kind: &str, text: &str) -> Vec<Value> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() < 4 || f[1].is_empty() {
                return None;
            }
            let c = last_change(f[2], f[3])?;
            Some(serde_json::json!({"k": kind, "ns": f[0], "name": f[1], "at": c.at, "data": c.data}))
        })
        .collect()
}

/// "configmap/namespace/name" → when it was last written.
pub(super) fn times_from(v: &Value) -> HashMap<String, Changed> {
    v.as_array().into_iter().flatten().filter_map(|x| Some((format!("{}/{}/{}", x["k"].as_str()?, x["ns"].as_str()?, x["name"].as_str()?), Changed { at: x["at"].as_i64()?, data: x["data"].as_bool().unwrap_or(false) }))).collect()
}

/// A container running older values than are stored now.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Stale {
    pub what: Use,
    pub changed: Changed,
    pub started: i64,
}

/// What a running pod takes that was written after its container started. Some seconds are allowed for clocks
/// that differ between the node and the API server.
pub(super) fn stale(p: &Value, times: &HashMap<String, Changed>) -> Vec<Stale> {
    let starts: HashMap<&str, i64> = p["status"]["containerStatuses"].as_array().into_iter().flatten().filter_map(|s| Some((s["name"].as_str()?, s["state"]["running"]["startedAt"].as_str().and_then(kube::parse_time)?))).collect();
    fixed_uses(p)
        .into_iter()
        .filter_map(|u| {
            let started = *starts.get(u.container.as_str())?;
            let changed = *times.get(&format!("{}/{}/{}", u.kind, ns_of(p), u.name))?;
            (changed.at > started + 10).then_some(Stale { what: u, changed, started })
        })
        .collect()
}

/// An app (or a pod of its own) with pods running old config.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Finding {
    pub ns: String,
    /// As Kubernetes names it: Deployment, StatefulSet, Pod...
    pub kind: String,
    pub name: String,
    pub to: Option<Kind>,
    /// Its pods running old config, and how many it runs.
    pub pods: Vec<String>,
    pub of: usize,
    /// (config map or secret, name, how it's taken, when it was written, whether the values were written)
    pub what: Vec<(&'static str, String, String, i64, bool)>,
}

/// Running pods with old config, by what runs them.
pub(super) fn findings(pods: &[&Value], times: &HashMap<String, Changed>) -> Vec<Finding> {
    let mut out: Vec<Finding> = vec![];
    for p in pods.iter().filter(|p| p["status"]["phase"] == "Running") {
        let (kind, name, to) = owner_of(p).unwrap_or(("Pod".into(), name_of(p).into(), Some(Kind::Pods)));
        let s = stale(p, times);
        let f = match out.iter_mut().position(|f| f.ns == ns_of(p) && f.kind == kind && f.name == name) {
            Some(i) => &mut out[i],
            None => {
                out.push(Finding { ns: ns_of(p).into(), kind, name, to, pods: vec![], of: 0, what: vec![] });
                out.last_mut().unwrap()
            }
        };
        f.of += 1;
        if s.is_empty() {
            continue;
        }
        f.pods.push(name_of(p).into());
        for x in s {
            let how = x.what.how();
            match f.what.iter_mut().find(|w| w.0 == x.what.kind && w.1 == x.what.name && w.2 == how) {
                Some(w) => w.3 = w.3.max(x.changed.at),
                None => f.what.push((x.what.kind, x.what.name, how, x.changed.at, x.changed.data)),
            }
        }
    }
    out.retain(|f| !f.pods.is_empty());
    for f in &mut out {
        f.pods.sort();
        f.what.sort_by(|a, b| a.0.cmp(b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    }
    out.sort_by(|a, b| a.ns.cmp(&b.ns).then(a.name.cmp(&b.name)));
    out
}

fn label(k: &str) -> &'static str {
    if k == "secret" { "secret" } else { "config map" }
}

/// What it uses, in words: "config map web-env (as variables: LOG_LEVEL), written 3h ago".
pub(super) fn what_words(f: &Finding, now: i64) -> String {
    f.what.iter().map(|w| format!("{} {} ({}), {} {} ago", label(w.0), w.1, w.2, if w.4 { "changed" } else { "written" }, kube::human_duration((now - w.3).max(0)))).collect::<Vec<_>>().join("; ")
}

/// What to do about it.
pub(super) fn todo(f: &Finding) -> &'static str {
    match f.to {
        Some(Kind::Deployments | Kind::StatefulSets | Kind::DaemonSets) => "restart it to take the new values",
        Some(Kind::Jobs) => "a new run takes the new values",
        Some(Kind::Pods) => "nothing makes this pod again: delete it and make it again",
        _ => "its pods take the new values when they start again",
    }
}

/// What to do, short, for a table.
pub(super) fn todo_short(f: &Finding) -> &'static str {
    match f.to {
        Some(Kind::Deployments | Kind::StatefulSets | Kind::DaemonSets) => "restart it",
        Some(Kind::Jobs) => "the next run takes them",
        Some(Kind::Pods) => "delete it, make it again",
        _ => "taken when they start again",
    }
}

/// The pods in words: "2 of 3 pods", "its pod".
pub(super) fn pods_words(f: &Finding) -> String {
    if f.of == 1 { "its pod".into() } else if f.pods.len() == f.of { format!("all {} pods", f.of) } else { format!("{} of {} pods", f.pods.len(), f.of) }
}

impl KubedogApp {
    /// Ask for the times of config maps (or secrets) of a namespace, or of the whole cluster (`ns` empty).
    pub(super) fn ask_config_times(&mut self, ctx: &str, ns: &str, kind: &'static str, force: bool) {
        let key = format!("cfgtimes|{ctx}|{ns}|{kind}");
        let (c, n) = (ctx.to_string(), ns.to_string());
        let secrets = kind == "secret";
        let (reach, seen) = (self.reach(ctx), self.namespaces.get(ctx).cloned().unwrap_or_default());
        self.ask(&key, 120, force, move |k| {
            let more = ["--show-managed-fields", "-o", TIMES];
            let res = if secrets { "secrets" } else { "configmaps" };
            let t = if n.is_empty() { reach.each(k, &c, secrets, &seen, |ns| scope::get_args(&c, res, ns, &more))?.concat() } else { k.run(&scope::get_args(&c, res, Some(&n), &more))? };
            Ok(Value::Array(parse_times(kind, &t)).to_string())
        });
    }

    /// The times known for a namespace (or the whole cluster): those of the namespace first, then of the cluster.
    /// Err when they couldn't be read, None while reading.
    pub(super) fn config_times(&self, ctx: &str, ns: &str, kind: &str) -> Option<Result<HashMap<String, Changed>, String>> {
        let mut keys = vec![format!("cfgtimes|{ctx}|{ns}|{kind}")];
        if !ns.is_empty() {
            keys.push(format!("cfgtimes|{ctx}||{kind}"));
        }
        let mut err = None;
        for k in keys {
            match self.answer(&k) {
                Some(Ok(v)) => return Some(Ok(times_from(v))),
                Some(Err(e)) => err = Some(e.clone()),
                None => {}
            }
        }
        err.map(Err)
    }

    /// Whether the person asked for secrets' times here (a click; secrets are never asked by themselves).
    fn secret_times_on(&self, ctx: &str, ns: &str) -> bool {
        self.ready.secret_times.contains(&format!("{ctx}|{ns}")) || self.ready.secret_times.contains(&format!("{ctx}|"))
    }

    /// For a workload's page: what's asked, before drawing.
    pub(super) fn old_config_ask(&mut self, sel: &Selected, o: &Value) {
        let uses = fixed_uses(&work::sample(sel.kind, o));
        if uses.iter().any(|u| u.kind == "configmap") {
            self.ask_config_times(&sel.ctx, &sel.ns, "configmap", false);
        }
        if uses.iter().any(|u| u.kind == "secret") && self.secret_times_on(&sel.ctx, &sel.ns) {
            self.ask_config_times(&sel.ctx, &sel.ns, "secret", false);
        }
    }

    /// Whether a picture of a workload's page may be taken: the times it needs are there.
    pub(super) fn old_config_ready(&self) -> bool {
        let Some(sel) = &self.selected else { return true };
        let Some(o) = self.lists.get(&Self::list_key(&sel.ctx, sel.kind)).and_then(|l| l.items.iter().find(|x| name_of(x) == sel.name && ns_of(x) == sel.ns)) else { return true };
        !fixed_uses(&work::sample(sel.kind, o)).iter().any(|u| u.kind == "configmap") || self.config_times(&sel.ctx, &sel.ns, "configmap").is_some()
    }

    /// On a workload's page, under its sentence: pods running old config, with a restart through the lock. Nothing
    /// is drawn when it takes nothing that doesn't follow changes.
    pub(super) fn old_config_card(&self, ui: &mut Ui, sel: &Selected, o: &Value, pods: &[&Value], restart: &mut bool, check: &mut bool) {
        let uses = fixed_uses(&work::sample(sel.kind, o));
        if uses.is_empty() || matches!(sel.kind, Kind::CronJobs) {
            return;
        }
        let now = kube::now_secs();
        let mut times: HashMap<String, Changed> = HashMap::new();
        let mut unknown: Vec<String> = vec![];
        let secrets = uses.iter().any(|u| u.kind == "secret");
        for kind in ["configmap", "secret"].into_iter().filter(|k| uses.iter().any(|u| u.kind == *k)) {
            match self.config_times(&sel.ctx, &sel.ns, kind) {
                Some(Ok(t)) => times.extend(t),
                Some(Err(e)) => unknown.push(format!("{}s couldn't be read ({})", label(kind), truncate(&e, 120))),
                None if kind == "secret" && !self.secret_times_on(&sel.ctx, &sel.ns) => {}
                None => unknown.push(format!("reading the {}s' times…", label(kind))),
            }
        }
        let found = findings(pods, &times);
        let f = found.first();
        let asked = !secrets || self.secret_times_on(&sel.ctx, &sel.ns);
        if f.is_none() && unknown.is_empty() && asked {
            return;
        }
        let tone = if f.is_some() { Tone::Warning } else { Tone::Muted };
        Frame::new().fill(BG_CARD()).stroke(Stroke::new(1.0, if f.is_some() { WARNING().gamma_multiply(0.45) } else { BORDER_DEFAULT() })).corner_radius(CornerRadius::same(12)).inner_margin(Margin::symmetric(18, 12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            match f {
                Some(f) => {
                    ui.label(RichText::new(format!("Runs old config: {} started before it changed", pods_words(f))).size(z(15.0)).color(tone_color(tone)));
                    said(ui, &format!("{}. Variables and single files by subPath don't follow changes, so {}.", what_words(f, now), todo(f)), TEXT_MUTED());
                    said(ui, &format!("Pods: {}", truncate(&f.pods.join(", "), 300)), TEXT_SUBTLE());
                    if !f.what.iter().all(|w| w.4) {
                        said(ui, "“Written” means Kubernetes doesn't say whether the values changed or only, for example, a label.", TEXT_PLACEHOLDER());
                    }
                    if sel.kind.can_restart() {
                        ui.add_space(4.0);
                        if button(ui, "Restart", false, false) {
                            *restart = true;
                        }
                    }
                }
                None => {
                    ui.label(RichText::new("Whether its pods run old config").size(z(14.0)).color(TEXT_DEFAULT()));
                }
            }
            for w in &unknown {
                said(ui, &format!("Not known: {w}"), TEXT_SUBTLE());
            }
            if !asked {
                ui.horizontal_wrapped(|ui| {
                    said(ui, "It takes secrets as variables or single files; whether they changed since isn't checked.", TEXT_SUBTLE());
                    if button(ui, "Check the secrets' times", false, false) {
                        *check = true;
                    }
                });
            }
        });
        ui.add_space(12.0);
    }

    /// Readiness > Old config: every app with pods running old config.
    pub(super) fn old_config_tab(&mut self, ui: &mut Ui) -> Option<Go> {
        let now = kube::now_secs();
        let mut items: Vec<Item> = vec![];
        let mut notes: Vec<String> = vec![];
        let mut waiting = false;
        let mut uncheck: Vec<String> = vec![];
        let mut count = 0;
        let many_ctx = self.active.len() > 1;
        for c in self.active.clone().iter().filter(|c| self.ctx_shown(c)) {
            let pre = if many_ctx { format!("{} · ", ctx_label(c)) } else { String::new() };
            if let Some(w) = self.missing(c, Kind::Pods) {
                notes.push(format!("{pre}not known: {w}."));
                continue;
            }
            let pods: Vec<&Value> = self.refs(c, Kind::Pods, "").unwrap_or_default().into_iter().filter(|p| self.ns_ok(ns_of(p))).collect();
            let mut times: HashMap<String, Changed> = HashMap::new();
            match self.config_times(c, "", "configmap") {
                Some(Ok(t)) => times.extend(t),
                Some(Err(e)) => notes.push(format!("{pre}not known for config maps: they couldn't be read ({}).", truncate(&e, 160))),
                None => waiting = true,
            }
            let use_secrets = pods.iter().any(|p| fixed_uses(p).iter().any(|u| u.kind == "secret"));
            if self.secret_times_on(c, "") {
                match self.config_times(c, "", "secret") {
                    Some(Ok(t)) => times.extend(t),
                    Some(Err(e)) => notes.push(format!("{pre}not known for secrets: they couldn't be read ({}).", truncate(&e, 160))),
                    None => waiting = true,
                }
            } else if use_secrets {
                uncheck.push(c.clone());
            }
            if self.some_namespaces(c) {
                notes.push(format!("{pre}only the namespaces Kubedog can read here are looked at."));
            }
            for f in findings(&pods, &times) {
                count += 1;
                items.push(Item::new(Tone::Warning, vec![format!("{pre}{}/{}", f.ns, f.name), f.kind.clone(), pods_words(&f), what_words(&f, now), todo_short(&f).into()]).tip(format!("{}/{}\npods: {}\n{}", f.ns, f.name, f.pods.join(", "), what_words(&f, now))).go(f.to.map(|k| obj(c, k, &f.ns, &f.name))));
            }
        }
        if !uncheck.is_empty() {
            notes.push("Secrets aren't checked yet: some pods take them as variables or single files.".into());
        }
        let head = if count > 0 { format!("{} {} old config", many(count as i64, "app"), if count == 1 { "runs" } else { "run" }) } else if waiting { "Reading when config maps were written…".into() } else if notes.iter().any(|n| n.contains("not known")) { "Not known".into() } else if uncheck.is_empty() { "No pod runs older config than what's stored".into() } else { "No pod runs an older config map than what's stored".into() };
        let tone = if count > 0 { Tone::Warning } else if waiting || head == "Not known" { Tone::Muted } else { Tone::Success };
        face::show(ui, &Face { tone, head, sub: "Config maps and secrets written after a container started, taken as variables or a single file (subPath), which don't follow changes.".into(), notes, pills: vec![], facts: vec![] }, Side::None);
        ui.add_space(8.0);
        if !uncheck.is_empty() {
            ui.horizontal_wrapped(|ui| {
                if button(ui, "Check the secrets' times too", false, false) {
                    for c in &uncheck {
                        self.ready.secret_times.insert(format!("{c}|"));
                    }
                    self.refresh_current(true);
                }
                said(ui, "asks who wrote each secret and when; kubectl shows Kubedog nothing of the values", TEXT_PLACEHOLDER());
            });
            ui.add_space(6.0);
        }
        let mut l = self.op_filter(items);
        worst_first(&mut l);
        let go = table(ui, &format!("Old config ({})", l.len()), "click one to open it and restart it there", &[("App", 0.2), ("Kind", 0.11), ("Pods", 0.1), ("What changed after they started", 0.45), ("To do", 0.14)], &l, 200, "None.");
        said(ui, "Only names and times are read, never values. Kubernetes keeps who wrote a config map or secret and when, not what: a write that kept the same values counts too. A container that started again since has the new values.", TEXT_PLACEHOLDER());
        go
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pod(name: &str, started: &str) -> Value {
        json!({
            "metadata": {"name": name, "namespace": "shop", "labels": {"pod-template-hash": "abc12"}, "ownerReferences": [{"kind": "ReplicaSet", "name": "web-abc12", "controller": true}]},
            "spec": {
                "containers": [{"name": "app",
                    "env": [{"name": "LEVEL", "valueFrom": {"configMapKeyRef": {"name": "web-env", "key": "LOG_LEVEL"}}}, {"name": "PW", "valueFrom": {"secretKeyRef": {"name": "web-db", "key": "password"}}}],
                    "envFrom": [{"configMapRef": {"name": "common"}}],
                    "volumeMounts": [{"name": "conf", "mountPath": "/etc/nginx/nginx.conf", "subPath": "nginx.conf"}, {"name": "live", "mountPath": "/etc/live"}]}],
                "volumes": [{"name": "conf", "configMap": {"name": "web-files"}}, {"name": "live", "configMap": {"name": "web-live"}}]
            },
            "status": {"phase": "Running", "containerStatuses": [{"name": "app", "state": {"running": {"startedAt": started}}}]}
        })
    }

    #[test]
    fn uses() {
        let u = fixed_uses(&pod("web-1", "2026-12-01T10:00:00Z"));
        let names: Vec<(&str, &str, bool)> = u.iter().map(|u| (u.kind, u.name.as_str(), u.vars)).collect();
        // The folder that follows changes (web-live) isn't there.
        assert_eq!(names, vec![("configmap", "web-env", true), ("secret", "web-db", true), ("configmap", "common", true), ("configmap", "web-files", false)]);
        assert_eq!(u[0].how(), "as variables: LOG_LEVEL");
        assert_eq!(u[2].how(), "all its keys as variables");
        assert_eq!(u[3].how(), "as the file nginx.conf (subPath)");
    }

    #[test]
    fn times() {
        assert_eq!(last_change("2026-12-01T09:00:00Z", "2026-12-01T09:00:00Z=d,2026-12-02T09:00:00Z,"), Some(Changed { at: kube::parse_time("2026-12-01T09:00:00Z").unwrap(), data: true }));
        assert_eq!(last_change("2026-12-01T09:00:00Z", "2026-12-02T09:00:00Z,").unwrap().data, false);
        // Made again later than its writers say: the making counts.
        assert_eq!(last_change("2026-12-03T09:00:00Z", "2026-12-01T09:00:00Z=d,").unwrap().at, kube::parse_time("2026-12-03T09:00:00Z").unwrap());
        assert_eq!(last_change("2026-12-01T09:00:00Z", "").unwrap(), Changed { at: kube::parse_time("2026-12-01T09:00:00Z").unwrap(), data: false });
        assert_eq!(last_change("", ""), None);
        let v = Value::Array(parse_times("configmap", "shop\tweb-env\t2026-12-01T09:00:00Z\t2026-12-02T09:00:00Z=d,\n\tbad\n"));
        let t = times_from(&v);
        assert_eq!(t.len(), 1);
        assert!(t["configmap/shop/web-env"].data);
    }

    #[test]
    fn found() {
        let at = |s: &str| kube::parse_time(s).unwrap();
        let mut times = HashMap::new();
        times.insert("configmap/shop/web-env".to_string(), Changed { at: at("2026-12-02T09:00:00Z"), data: true });
        times.insert("configmap/shop/web-files".to_string(), Changed { at: at("2026-12-02T09:00:00Z"), data: false });
        // Before both started: nothing.
        times.insert("configmap/shop/common".to_string(), Changed { at: at("2026-11-30T09:00:00Z"), data: true });
        // Changed only seconds after the start: clocks, not a change.
        times.insert("secret/shop/web-db".to_string(), Changed { at: at("2026-12-01T10:00:05Z"), data: true });
        let old = pod("web-1", "2026-12-01T10:00:00Z");
        let new = pod("web-2", "2026-12-03T10:00:00Z");
        let s = stale(&old, &times);
        assert_eq!(s.iter().map(|s| s.what.name.as_str()).collect::<Vec<_>>(), vec!["web-env", "web-files"]);
        assert!(stale(&new, &times).is_empty());
        let f = findings(&[&old, &new], &times);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].kind.as_str(), f[0].name.as_str(), f[0].to, f[0].of), ("Deployment", "web", Some(Kind::Deployments), 2));
        assert_eq!(pods_words(&f[0]), "1 of 2 pods");
        let now = at("2026-12-02T12:00:00Z");
        assert_eq!(what_words(&f[0], now), "config map web-env (as variables: LOG_LEVEL), changed 3h0m ago; config map web-files (as the file nginx.conf (subPath)), written 3h0m ago");
        assert_eq!(todo(&f[0]), "restart it to take the new values");
        // A pod that isn't running yet takes what's there when it starts.
        let mut waiting = old.clone();
        waiting["status"]["containerStatuses"][0]["state"] = json!({"waiting": {"reason": "ContainerCreating"}});
        assert!(findings(&[&waiting], &times).is_empty());
    }
}
