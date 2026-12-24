//! KEDA's own tab of Autoscaling (its pods, and the authentications its scalers log in with), Rook Ceph, and GPUs.

use super::face::{many, Face, Fact, Side};
use super::ops::{ago, ns_of, obj, table, text, worst_first, Item};
use super::pg::panel;
use super::podxray::Go;
use super::work::{meter, name_of, said};
use super::*;

/// The graphics cards in a list of resources: (resource, how many).
pub(super) fn gpus(v: &Value) -> Vec<(String, f64)> {
    v.as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| k.contains('/') && (k.ends_with("/gpu") || k.contains("/mig-") || k.ends_with("/gpu.shared") || k.starts_with("gpu.intel.com/")))
        .map(|(k, x)| (k.clone(), x.as_str().and_then(|t| t.parse().ok()).or(x.as_f64()).unwrap_or(0.0)))
        .filter(|x| x.1 > 0.0)
        .collect()
}

/// What a pod asks for.
fn pod_gpus(p: &Value) -> f64 {
    p["spec"]["containers"].as_array().into_iter().flatten().flat_map(|c| gpus(&c["resources"]["limits"])).map(|x| x.1).sum()
}

/// A scaler's way of logging in: the trigger authentication it names.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct AuthRef {
    /// "TriggerAuthentication" (in its own namespace) or "ClusterTriggerAuthentication".
    pub kind: &'static str,
    pub name: String,
}

/// The authentications a scaled object or scaled job names, each once.
pub(super) fn auth_refs(o: &Value) -> Vec<AuthRef> {
    let mut v: Vec<AuthRef> = vec![];
    for t in o["spec"]["triggers"].as_array().into_iter().flatten() {
        let r = &t["authenticationRef"];
        let Some(name) = r["name"].as_str().filter(|n| !n.is_empty()) else { continue };
        let a = AuthRef { kind: if r["kind"] == "ClusterTriggerAuthentication" { "ClusterTriggerAuthentication" } else { "TriggerAuthentication" }, name: name.to_string() };
        if !v.contains(&a) {
            v.push(a);
        }
    }
    v
}

fn auth_key(kind: &str, ns: &str, name: &str) -> String {
    if kind == "ClusterTriggerAuthentication" { format!("{kind}||{name}") } else { format!("{kind}|{ns}|{name}") }
}

/// Who uses each trigger authentication, and what is named but isn't there.
#[derive(Default, Debug)]
pub(super) struct AuthUse {
    /// "namespace/name" of what uses each authentication, by `auth_key`.
    pub used: HashMap<String, Vec<String>>,
    /// (the scaled object or job, what it names).
    pub missing: Vec<(String, AuthRef)>,
}

/// `namespaced` and `cluster` are the authentications that were read, None for a kind that wasn't read (nothing is
/// said to be missing then).
pub(super) fn auth_use(namespaced: Option<&[Value]>, cluster: Option<&[Value]>, users: &[&Value]) -> AuthUse {
    let mut out = AuthUse::default();
    for u in users {
        let who = format!("{}/{}{}", ns_of(u), name_of(u), if u["kind"] == "ScaledJob" { " (job)" } else { "" });
        for r in auth_refs(u) {
            let key = auth_key(r.kind, ns_of(u), &r.name);
            let list = if r.kind == "ClusterTriggerAuthentication" { cluster } else { namespaced };
            match list.map(|l| l.iter().any(|a| auth_key(r.kind, ns_of(a), name_of(a)) == key)) {
                Some(true) => out.used.entry(key).or_default().push(who.clone()),
                Some(false) => out.missing.push((who.clone(), r)),
                None => {}
            }
        }
    }
    out
}

/// "a, b and 3 more".
fn some_of(v: &[String], n: usize) -> String {
    match v.len() {
        0 => String::new(),
        l if l <= n => v.join(", "),
        l => format!("{} and {} more", v[..n].join(", "), l - n),
    }
}

/// Where a trigger authentication gets its credentials: the places and the names of what it points at, never a value.
pub(super) fn auth_source(a: &Value) -> String {
    let sp = &a["spec"];
    let names = |k: &str| -> Vec<String> {
        let mut n: Vec<String> = sp[k].as_array().into_iter().flatten().filter_map(|x| x["name"].as_str().or(x["serviceAccountName"].as_str()).map(String::from)).collect();
        n.sort();
        n.dedup();
        n
    };
    let mut v: Vec<String> = vec![];
    for (k, what) in [("secretTargetRef", "secret"), ("configMapTargetRef", "config map"), ("env", "environment variable"), ("boundServiceAccountToken", "service account token")] {
        let n = names(k);
        if !n.is_empty() {
            v.push(format!("{what} {}", some_of(&n, 3)));
        }
    }
    for (k, what) in [("hashiCorpVault", "HashiCorp Vault"), ("azureKeyVault", "Azure Key Vault"), ("awsSecretManager", "AWS Secrets Manager"), ("gcpSecretManager", "Google Secret Manager"), ("credentialsGuardian", "a credentials guardian")] {
        if sp[k].is_object() {
            v.push(what.into());
        }
    }
    if let Some(p) = sp["podIdentity"]["provider"].as_str().filter(|p| *p != "none") {
        v.push(format!("pod identity ({p})"));
    }
    if v.is_empty() { "nothing set".into() } else { v.join(", ") }
}

/// Which part of KEDA a pod is, by its labels.
pub(super) fn keda_role(p: &Value) -> Option<&'static str> {
    let l = &p["metadata"]["labels"];
    match l["app.kubernetes.io/name"].as_str().or(l["app"].as_str()).unwrap_or("") {
        "keda-operator" => Some("operator"),
        "keda-operator-metrics-apiserver" | "keda-metrics-apiserver" => Some("metrics server"),
        "keda-admission-webhooks" | "keda-admission" => Some("admission webhooks"),
        _ if l["app.kubernetes.io/part-of"] == "keda-operator" => Some("KEDA"),
        _ => None,
    }
}

/// KEDA's health in a sentence. `pods` are its own pods (part, how well), None when they weren't all read;
/// `no_operator` is how many clusters have KEDA's objects but no operator pod.
pub(super) fn keda_verdict(pods: Option<&[(&'static str, Tone)]>, no_operator: usize, so_bad: usize, missing: usize) -> (Tone, String) {
    let mut parts: Vec<String> = vec![];
    let mut tone = Tone::Success;
    if no_operator > 0 {
        parts.push(if no_operator == 1 { "KEDA's operator has no pod".to_string() } else { format!("KEDA's operator has no pod in {no_operator} clusters") });
        tone = Tone::Danger;
    }
    if let Some(p) = pods {
        let bad = p.iter().filter(|x| matches!(x.1, Tone::Danger | Tone::Warning)).count();
        if bad > 0 {
            parts.push(format!("{bad} of {} KEDA pods not well", p.len()));
            if tone != Tone::Danger {
                tone = if p.iter().any(|x| x.1 == Tone::Danger) { Tone::Danger } else { Tone::Warning };
            }
        }
        if no_operator == 0 && !p.is_empty() && !p.iter().any(|x| x.0 == "metrics server") {
            parts.push("no metrics server pod".into());
            if tone == Tone::Success {
                tone = Tone::Warning;
            }
        }
    }
    if so_bad > 0 {
        parts.push(format!("{} can't scale", many(so_bad as i64, "scaled object")));
        tone = Tone::Danger;
    }
    if missing > 0 {
        parts.push(format!("{} named and not there", many(missing as i64, "trigger authentication")));
        tone = Tone::Danger;
    }
    if !parts.is_empty() {
        return (tone, parts.join(", "));
    }
    match pods {
        None => (Tone::Muted, "KEDA's own pods aren't known".into()),
        Some([]) => (Tone::Muted, "KEDA's own pods weren't found".into()),
        Some(_) => (Tone::Success, "KEDA is running".into()),
    }
}

impl KubedogApp {
    /// A custom kind's items in one cluster, when the list was read.
    fn read_custom_list(&self, ctx: &str, key: &str) -> Option<&[Value]> {
        let k = self.crd_index(key).and_then(|i| self.crds.get(i as usize))?;
        let l = self.lists.get(&Self::custom_list_key(ctx, k))?;
        l.fetched?;
        Some(l.items.as_slice())
    }

    /// The KEDA tab of Autoscaling: what is KEDA's own. Its scaled objects and jobs are in the workloads' table of the
    /// other tab, one line for each workload they scale.
    pub(super) fn keda_tab(&mut self, ui: &mut Ui) -> Option<Go> {
        let mut go = None;
        let now = kube::now_secs();
        let multi = self.active.len() > 1;
        let shown: Vec<String> = self.active.iter().filter(|c| self.ctx_shown(c)).cloned().collect();
        let name_in = |c: &str, o: &Value| -> String {
            let n = if ns_of(o).is_empty() { name_of(o).to_string() } else { format!("{}/{}", ns_of(o), name_of(o)) };
            if multi { format!("{} · {n}", ctx_label(c)) } else { n }
        };
        // Its own pods.
        let mut pods: Vec<(&'static str, Tone)> = vec![];
        let mut pod_items: Vec<Item> = vec![];
        let mut unread: Vec<String> = vec![];
        let mut no_operator = 0;
        for c in &shown {
            let own: Vec<(&Value, &'static str)> = match self.refs(c, Kind::Pods, "") {
                Some(l) => l.into_iter().filter_map(|p| keda_role(p).map(|r| (p, r))).collect(),
                None => {
                    let w = self.missing(c, Kind::Pods).unwrap_or_else(|| "pods weren't read".into());
                    unread.push(if multi { format!("{}: {w}", ctx_label(c)) } else { w });
                    continue;
                }
            };
            let has_objects = [scaling::SO, scaling::SJ].iter().any(|k| !self.op_all(c, k).is_empty());
            if !own.iter().any(|x| x.1 == "operator") && (has_objects || !own.is_empty()) {
                no_operator += 1;
            }
            for (p, role) in own {
                let (tone, word, notes) = pod::verdict(p, now);
                pods.push((role, tone));
                let restarts: i64 = p["status"]["containerStatuses"].as_array().into_iter().flatten().filter_map(|s| s["restartCount"].as_i64()).sum();
                let version = p["metadata"]["labels"]["app.kubernetes.io/version"].as_str().map(String::from).or_else(|| p["spec"]["containers"][0]["image"].as_str().and_then(|i| i.rsplit_once(':')).map(|x| x.1.to_string())).unwrap_or_else(|| "-".into());
                if !self.ns_ok(ns_of(p)) {
                    continue;
                }
                pod_items.push(Item::new(tone, vec![name_in(c, p), word.clone(), role.into(), restarts.to_string(), version, kube::age(p["metadata"]["creationTimestamp"].as_str().unwrap_or(""))]).tip(format!("{}\n{word}\n{}", name_in(c, p), notes.join("\n"))).go(Some(obj(c, Kind::Pods, ns_of(p), name_of(p)))));
            }
        }
        // Its authentications, and who uses them.
        let users_unknown = [scaling::SO, scaling::SJ].iter().any(|k| self.op_missing(k).is_some_and(|m| !m.starts_with("Not installed")));
        let mut auth_items: Vec<Item> = vec![];
        let (mut auth_n, mut unused, mut missing) = (0, 0, 0);
        for c in &shown {
            let (tas, ctas) = (self.read_custom_list(c, scaling::TA), self.read_custom_list(c, scaling::CTA));
            let users: Vec<&Value> = self.op_all(c, scaling::SO).iter().chain(self.op_all(c, scaling::SJ)).collect();
            let used = auth_use(tas, ctas, &users);
            for (key, list, scope) in [(scaling::TA, tas, "namespace"), (scaling::CTA, ctas, "whole cluster")] {
                for a in list.unwrap_or_default().iter().filter(|a| scope == "whole cluster" || self.ns_ok(ns_of(a))) {
                    let by = used.used.get(&auth_key(if scope == "namespace" { "TriggerAuthentication" } else { "ClusterTriggerAuthentication" }, ns_of(a), name_of(a))).cloned().unwrap_or_default();
                    auth_n += 1;
                    let (tone, by_words) = if !by.is_empty() {
                        (Tone::Success, some_of(&by, 2))
                    } else if users_unknown {
                        (Tone::Muted, "not known yet".to_string())
                    } else {
                        unused += 1;
                        (Tone::Muted, "nothing here".to_string())
                    };
                    let source = auth_source(a);
                    auth_items.push(
                        Item::new(tone, vec![name_in(c, a), scope.to_string(), source.clone(), by_words])
                            .tip(format!("{}\nTakes its credentials from: {source}\nUsed by: {}\nKubedog doesn't read the secrets it names, so whether they are there isn't checked.", name_in(c, a), if by.is_empty() { "no scaled object or job it could read".to_string() } else { by.join(", ") }))
                            .go(self.custom_go(c, key, a)),
                    );
                }
            }
            for (who, r) in used.missing.iter().filter(|m| m.0.split('/').next().map(|n| self.ns_ok(n)).unwrap_or(true)) {
                missing += 1;
                auth_items.push(Item::new(Tone::Danger, vec![if multi { format!("{} · {}", ctx_label(c), r.name) } else { r.name.clone() }, "not there".into(), format!("{} is named, but there is none", r.kind), who.clone()]).tip(format!("{who} names the {} {}, and there is none{}. Its scaler can't log in to what it reads: create it or fix the name.", r.kind, r.name, if r.kind == "TriggerAuthentication" { " in its namespace" } else { "" })));
            }
        }
        // What the scaled objects say, for the heading.
        let objects = self.op_items(scaling::SO);
        let jobs = self.op_items(scaling::SJ);
        let so_bad = objects.iter().filter(|(_, o)| scaling::keda_says(o, None, None).tone == Tone::Danger).count();
        let known: Option<&[(&'static str, Tone)]> = if unread.is_empty() { Some(&pods) } else { None };
        let (tone, head) = keda_verdict(known, no_operator, so_bad, missing);
        let mut notes: Vec<String> = unread.iter().map(|w| format!("KEDA's own pods aren't known: {w}.")).collect();
        if unread.is_empty() && pods.is_empty() {
            notes.push("No pod labelled as KEDA's was found in the namespaces your account may read; KEDA may run where it can't see.".into());
        }
        if missing > 0 {
            notes.push("A scaler that names an authentication that isn't there can't log in to what it reads: create it or fix the name.".into());
        }
        if self.active.iter().any(|c| self.some_namespaces(c)) {
            notes.push("Only some namespaces are read; what uses an authentication elsewhere isn't known.".into());
        }
        let ready = pods.iter().filter(|p| p.1 == Tone::Success).count();
        let facts = vec![
            Fact::new("KEDA pods", if unread.is_empty() { format!("{ready} of {} well", pods.len()) } else { "not known".to_string() }),
            Fact::new("Scaled objects", objects.len().to_string()),
            Fact::new("Scaled jobs", jobs.len().to_string()),
            Fact::new("Authentications", auth_n.to_string()),
            Fact::new("Not used", if users_unknown { "not known".to_string() } else { unused.to_string() }),
            Fact::new("Named, not there", missing.to_string()),
        ];
        face::show(ui, &Face { tone, head, sub: "KEDA's own pods and the authentications its scalers log in with".into(), notes, pills: vec![], facts }, Side::None);
        ui.add_space(10.0);
        self.bad_switch(ui);
        let none = if unread.is_empty() { "None found.".to_string() } else { format!("Not known: {}.", unread.join("; ")) };
        let mut items = self.op_filter(pod_items);
        worst_first(&mut items);
        go = table(ui, &format!("KEDA's own pods ({})", items.len()), "the operator watches the scaled objects, the metrics server answers the autoscalers, the webhooks check what is created", &[("Pod", 0.3), ("State", 0.24), ("Part", 0.15), ("Restarts", 0.08), ("Version", 0.1), ("Age", 0.1)], &items, 40, &none).or(go);
        ui.add_space(10.0);
        let mut items = self.op_filter(auth_items);
        worst_first(&mut items);
        let none = self.op_missing(scaling::TA).filter(|m| !m.starts_with("Not installed")).unwrap_or_else(|| "None.".into());
        go = table(ui, &format!("Trigger authentications ({})", items.len()), "how its scalers log in to what they read; one that nothing uses can go, one that is named and not there stops its scaler", &[("Authentication", 0.24), ("Where", 0.12), ("Takes its credentials from", 0.32), ("Used by", 0.32)], &items, 200, &none).or(go);
        if !self.power_off("autoscaling") {
            ui.add_space(6.0);
            said(ui, "The scaled objects and scaled jobs are in the other tab, one line for each workload they scale.", TEXT_SUBTLE());
        }
        go
    }

    pub(super) fn ceph_page(&mut self, ui: &mut Ui) -> Option<Go> {
        let mut go = None;
        let clusters: Vec<(String, Value)> = self.op_items("cephclusters.ceph.rook.io").into_iter().map(|(c, o)| (c.to_string(), o.clone())).collect();
        if clusters.is_empty() {
            said(ui, &self.op_missing("cephclusters.ceph.rook.io").unwrap_or("None here.".into()), TEXT_SUBTLE());
        }
        for (c, o) in &clusters {
            let ceph = &o["status"]["ceph"];
            let health = text(&ceph["health"]);
            let (tone, head) = match health.as_str() {
                "HEALTH_OK" => (Tone::Success, "Healthy"),
                "HEALTH_WARN" => (Tone::Warning, "Warnings"),
                "HEALTH_ERR" => (Tone::Danger, "Errors"),
                _ => (Tone::Muted, "Unknown"),
            };
            let cap = &ceph["capacity"];
            let (used, total) = (cap["bytesUsed"].as_f64().unwrap_or(0.0), cap["bytesTotal"].as_f64().unwrap_or(0.0));
            let share = if total > 0.0 { used / total } else { 0.0 };
            let at = pod::time_of(&cap["lastUpdated"]).unwrap_or(0) as f64;
            let h = self.powers.ceph.entry(format!("{c}|{}", name_of(o))).or_default();
            if h.back().map(|x| x.0 < at).unwrap_or(at > 0.0) {
                h.push_back((at, used));
                while h.len() > 500 {
                    h.pop_front();
                }
            }
            let pts: Vec<(f64, f64)> = h.iter().copied().collect();
            let span = pts.last().map(|x| x.0).unwrap_or(0.0) - pts.first().map(|x| x.0).unwrap_or(0.0);
            // A forecast needs a while of watching.
            let full = if span >= 1800.0 { podplace::slope(&pts).filter(|s| s.0 > 0.0).map(|s| (total * 0.85 - used) / s.0) } else { None };
            let ns = ns_of(o).to_string();
            let now = kube::now_secs();
            let f = Face {
                tone,
                head: format!("{head}: {}", name_of(o)),
                sub: format!("checked {}", ago(now, pod::time_of(&ceph["lastChecked"]))),
                notes: ceph["details"].as_object().into_iter().flatten().map(|(k, d)| format!("{k}: {}", truncate(d["message"].as_str().unwrap_or(""), 300))).collect(),
                pills: vec![],
                facts: vec![
                    Fact::new("Used", format!("{} of {}", gib(used), gib(total))),
                    Fact::new("Free", gib(cap["bytesAvailable"].as_f64().unwrap_or(0.0))),
                    Fact::new("Reaches 85%", match full { Some(s) if s > 0.0 => format!("in about {}", kube::human_duration(s as i64)), Some(_) => "already".into(), None if share >= 0.85 => "already".into(), None => "not known: watch for half an hour".into() }),
                    Fact::new("Version", text(&o["spec"]["cephVersion"]["image"]).rsplit(':').next().unwrap_or("").to_string()),
                    Fact::new("Namespace", ns.clone()),
                ],
            };
            face::show(ui, &f, Side::Ring(share, format!("{:.0}%", share * 100.0), "of raw space used".into()));
            ui.add_space(12.0);
            // Daemons, from their pods.
            let pods: Vec<&Value> = self.refs(c, Kind::Pods, &ns).unwrap_or_default();
            let mut osds: Vec<Item> = vec![];
            let mut parts: Vec<(&str, usize, usize)> = vec![];
            for (app, what) in [("rook-ceph-mon", "Monitors"), ("rook-ceph-mgr", "Managers"), ("rook-ceph-osd", "Disks (OSD)"), ("rook-ceph-mds", "File servers"), ("rook-ceph-rgw", "Object gateways")] {
                let mine: Vec<&&Value> = pods.iter().filter(|p| p["metadata"]["labels"]["app"].as_str() == Some(app)).collect();
                if mine.is_empty() {
                    continue;
                }
                let ok = mine.iter().filter(|p| pod::cond(p, "Ready").map(|c| c["status"] == "True").unwrap_or(false)).count();
                parts.push((what, ok, mine.len()));
                if app == "rook-ceph-osd" {
                    for p in mine {
                        let v = pod::verdict(p, now);
                        let l = &p["metadata"]["labels"];
                        osds.push(Item::new(v.0, vec![format!("osd.{}", l["ceph-osd-id"].as_str().or(l["osd"].as_str()).unwrap_or("?")), v.1, text(&p["spec"]["nodeName"]), text(&l["device-class"]), name_of(p).to_string()]).go(Some(obj(c, Kind::Pods, &ns, name_of(p)))));
                    }
                }
            }
            card(ui, |ui| {
                panel(ui, "Daemons", "");
                if parts.is_empty() {
                    said(ui, &self.missing(c, Kind::Pods).unwrap_or("None found.".into()), TEXT_SUBTLE());
                }
                for (what, ok, n) in &parts {
                    meter(ui, what, *ok as f64, *n as f64, &format!("{ok} of {n} ready"), if ok == n { SUCCESS() } else { DANGER() });
                }
            });
            ui.add_space(12.0);
            worst_first(&mut osds);
            go = table(ui, &format!("Disks ({})", osds.len()), "", &[("OSD", 0.12), ("State", 0.25), ("Node", 0.23), ("Class", 0.1), ("Pod", 0.3)], &osds, 60, "None found.").or(go);
            // What sits on it.
            let copies = self.op_all(c, "cephblockpools.ceph.rook.io").iter().chain(self.op_all(c, "cephfilesystems.ceph.rook.io").iter().flat_map(|f| f["spec"]["dataPools"].as_array().into_iter().flatten())).filter_map(|p| p["spec"]["replicated"]["size"].as_i64().or(p["replicated"]["size"].as_i64())).min();
            let classes: HashSet<&str> = self.refs(c, Kind::StorageClasses, "").unwrap_or_default().into_iter().filter(|s| s["provisioner"].as_str().unwrap_or("").contains("ceph")).map(name_of).collect();
            let claims: Vec<&Value> = self.refs(c, Kind::PersistentVolumeClaims, "").unwrap_or_default().into_iter().filter(|p| p["spec"]["storageClassName"].as_str().map(|s| classes.contains(s)).unwrap_or(false)).collect();
            let hint = match copies {
                Some(n) if n > 1 => format!("the pools keep {n} copies: one failing disk loses nothing, but these wait while it's rebuilt"),
                Some(_) => "a pool keeps one copy: a failing disk loses data".into(),
                None => String::new(),
            };
            let mut l: Vec<Item> = claims
                .iter()
                .map(|p| {
                    let use_ = self.claim_usage(c, ns_of(p), name_of(p));
                    let share = use_.as_ref().map(|x| x.used / x.capacity.max(1.0)).unwrap_or(0.0);
                    let t = if share >= 0.9 { Tone::Danger } else if share >= 0.75 { Tone::Warning } else { Tone::Success };
                    Item::new(t, vec![self.full_name(c, p), use_.map(|x| format!("{:.0}% full", x.used / x.capacity.max(1.0) * 100.0)).unwrap_or("-".into()), text(&p["status"]["capacity"]["storage"]), text(&p["spec"]["storageClassName"])]).go(Some(obj(c, Kind::PersistentVolumeClaims, ns_of(p), name_of(p))))
                })
                .collect();
            worst_first(&mut l);
            let l = self.op_filter(l);
            go = table(ui, &format!("Claims on it ({})", l.len()), &hint, &[("Claim", 0.5), ("Use", 0.15), ("Size", 0.15), ("Class", 0.2)], &l, 30, &self.missing(c, Kind::PersistentVolumeClaims).unwrap_or("None.".into())).or(go);
        }
        for k in ["cephblockpools.ceph.rook.io", "cephfilesystems.ceph.rook.io", "cephobjectstores.ceph.rook.io"] {
            go = self.kind_table(ui, k).or(go);
        }
        go
    }

    pub(super) fn gpu_page(&mut self, ui: &mut Ui) -> Option<Go> {
        let mut go = None;
        let now = kube::now_secs();
        let mut nodes: Vec<Item> = vec![];
        let mut holders: Vec<Item> = vec![];
        let (mut total, mut asked) = (0.0, 0.0);
        let mut shared = false;
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            let pods = self.refs(c, Kind::Pods, "").unwrap_or_default();
            for p in pods.iter().filter(|p| !matches!(p["status"]["phase"].as_str(), Some("Succeeded" | "Failed"))) {
                let n = pod_gpus(p);
                if n > 0.0 {
                    let v = pod::verdict(p, now);
                    let use_ = self.metrics.get(c).and_then(|m| m.pods.get(&(ns_of(p).to_string(), name_of(p).to_string()))).map(|x| format!("{} CPU, {}", hive::cores(x.0), gib(x.1))).unwrap_or("-".into());
                    holders.push(Item::new(v.0, vec![self.full_name(c, p), v.1, format!("{n:.0}"), text(&p["spec"]["nodeName"]), use_]).go(Some(obj(c, Kind::Pods, ns_of(p), name_of(p)))));
                }
            }
            for n in self.refs(c, Kind::Nodes, "").unwrap_or_default() {
                let g = gpus(&n["status"]["allocatable"]);
                if g.is_empty() {
                    continue;
                }
                let have: f64 = g.iter().map(|x| x.1).sum();
                let want: f64 = pods.iter().filter(|p| p["spec"]["nodeName"].as_str() == Some(name_of(n)) && !matches!(p["status"]["phase"].as_str(), Some("Succeeded" | "Failed"))).map(|p| pod_gpus(p)).sum();
                total += have;
                asked += want;
                let l = &n["metadata"]["labels"];
                let share = text(&l["nvidia.com/gpu.sharing-strategy"]);
                let real = text(&l["nvidia.com/gpu.count"]);
                let split = !share.is_empty() && share != "none";
                shared |= split;
                let v = face::verdict(Kind::Nodes, n, now);
                nodes.push(Item::new(v.0, vec![self.full_name(c, n), v.1, text(&l["nvidia.com/gpu.product"]), g.iter().map(|x| format!("{:.0} {}", x.1, x.0)).collect::<Vec<_>>().join(", "), format!("{want:.0} of {have:.0}"), if split { format!("{} shared ({share})", if real.is_empty() { "cards".into() } else { many(real.parse().unwrap_or(1), "card") }) } else { "no".into() }, l["nvidia.com/gpu.memory"].as_str().and_then(|m| m.parse::<f64>().ok()).map(|m| gib(m * 1048576.0)).unwrap_or("-".into())]).go(Some(obj(c, Kind::Nodes, "", name_of(n)))));
            }
        }
        let pol: Vec<Item> = self.op_items("clusterpolicies.nvidia.com").into_iter().map(|(c, o)| { let st = text(&o["status"]["state"]); Item::new(if st == "ready" { Tone::Success } else { Tone::Danger }, vec![self.full_name(c, o), st]) }).collect();
        // The operator's own pods.
        let mut own: Vec<Item> = vec![];
        for (c, o) in self.op_items("clusterpolicies.nvidia.com") {
            for p in self.refs(c, Kind::Pods, o["status"]["namespace"].as_str().unwrap_or("gpu-operator")).unwrap_or_default() {
                let v = pod::verdict(p, now);
                own.push(Item::new(v.0, vec![self.full_name(c, p), v.1, text(&p["metadata"]["labels"]["app"]), text(&p["spec"]["nodeName"])]).go(Some(obj(c, Kind::Pods, ns_of(p), name_of(p)))));
            }
        }
        let ill = own.iter().filter(|i| i.bad()).count() + pol.iter().filter(|i| i.bad()).count();
        let (waits, wait_notes) = self.gpu_waits();
        let mut notes = vec![];
        if !waits.is_empty() {
            let n = |w: gpuwait::Wait| waits.iter().filter(|i| i.cells[1] == gpuwait::word(w).1).count();
            let mut why = vec![];
            for (w, words) in [(gpuwait::Wait::NoneLeft, "none is left"), (gpuwait::Wait::NoneFits, "none fits"), (gpuwait::Wait::NotKnown, "it isn't known why")] {
                if n(w) > 0 {
                    why.push(format!("{} because {words}", n(w)));
                }
            }
            notes.push(format!("{} for a GPU: {}.", if waits.len() == 1 { "1 waits".to_string() } else { format!("{} wait", waits.len()) }, why.join(", ")));
        }
        if ill > 0 {
            notes.push(format!("{} of the GPU operator need a look.", many(ill as i64, "part")));
        }
        let f = Face {
            tone: if ill > 0 || waits.iter().any(|i| i.bad()) { Tone::Warning } else if total > 0.0 { Tone::Success } else { Tone::Muted },
            head: if total > 0.0 { format!("{asked:.0} of {total:.0} requested") } else { self.active.iter().find_map(|c| self.missing(c, Kind::Nodes)).unwrap_or("No GPUs found".into()) },
            sub: if shared { "some cards are shared, so there are more to ask for than cards".into() } else { "by what pods ask for; how busy a card is isn't known here".into() },
            notes,
            pills: vec![],
            facts: vec![Fact::new("Not requested", format!("{:.0}", (total - asked).max(0.0))), Fact::new("Nodes", nodes.len().to_string()), Fact::new("Pods with one", holders.len().to_string()), Fact::new("Operator", pol.first().map(|p| p.cells[1].clone()).unwrap_or("-".into()))],
        };
        let share = if total > 0.0 { asked / total } else { 0.0 };
        face::show(ui, &f, Side::Ring(share, format!("{:.0}%", share * 100.0), "requested".into()));
        ui.add_space(12.0);
        self.bad_switch(ui);
        let allocations=self.op_filter(self.allocated_devices());
        if !allocations.is_empty(){
            go=table(ui,"Allocated devices","From ResourceClaims. Allocation does not measure utilisation.",&[("Claim",0.26),("Request",0.14),("Driver",0.21),("Pool",0.2),("Device",0.19)],&allocations,40,"").or(go);
        }
        if !waits.is_empty() || !wait_notes.is_empty() {
            let hint = "none left: the GPUs it may use are all taken; none fits: no node or device matches what it asks for";
            go = table(ui, &format!("Waiting for a GPU ({})", waits.len()), hint, &[("Pod or claim", 0.24), ("Why", 0.1), ("In words", 0.53), ("Asks", 0.13)], &self.op_filter(waits), 60, "Nothing waits for a GPU.").or(go);
            for n in &wait_notes {
                said(ui, n, TEXT_SUBTLE());
            }
            if !wait_notes.is_empty() {
                ui.add_space(12.0);
            }
        }
        go = table(ui, "Nodes", "", &[("Node", 0.18), ("State", 0.16), ("Card", 0.22), ("Allocatable", 0.14), ("Requested", 0.1), ("Shared", 0.12), ("Memory", 0.08)], &self.op_filter(nodes), 40, "None.").or(go);
        worst_first(&mut holders);
        go = table(ui, &format!("Pods with a GPU ({})", holders.len()), "", &[("Pod", 0.4), ("State", 0.18), ("GPUs", 0.08), ("Node", 0.16), ("Uses", 0.18)], &self.op_filter(holders), 60, "No pod asks for one.").or(go);
        worst_first(&mut own);
        go = table(ui, &format!("The operator's pods ({})", own.len()), "drivers, device plugins and the like", &[("Pod", 0.4), ("State", 0.2), ("Part", 0.24), ("Node", 0.16)], &self.op_filter(own), 40, "None found.").or(go);
        go
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gpu_cards() {
        assert_eq!(gpus(&json!({"cpu": "4", "nvidia.com/gpu": "3", "nvidia.com/mig-1g.5gb": "2", "memory": "1Gi", "example.com/gpus-none": "1"})).iter().map(|x| x.1).sum::<f64>(), 5.0);
        assert!(gpus(&json!({"nvidia.com/gpu": "0"})).is_empty());
        assert_eq!(pod_gpus(&json!({"spec": {"containers": [{"resources": {"limits": {"nvidia.com/gpu": "1"}}}, {}]}})), 1.0);
    }

    fn scaler(triggers: Value) -> Value {
        json!({"kind": "ScaledObject", "metadata": {"name": "worker", "namespace": "shop"}, "spec": {"triggers": triggers}})
    }

    fn auth(kind: &str, ns: &str, name: &str, spec: Value) -> Value {
        let mut m = json!({"name": name});
        if !ns.is_empty() {
            m["namespace"] = json!(ns);
        }
        json!({"kind": kind, "metadata": m, "spec": spec})
    }

    #[test]
    fn what_a_scaler_logs_in_with() {
        let so = scaler(json!([
            {"type": "kafka", "authenticationRef": {"name": "kafka-auth"}},
            {"type": "kafka", "authenticationRef": {"name": "kafka-auth"}},
            {"type": "prometheus", "authenticationRef": {"name": "shared", "kind": "ClusterTriggerAuthentication"}},
            {"type": "cpu"}
        ]));
        assert_eq!(auth_refs(&so), vec![AuthRef { kind: "TriggerAuthentication", name: "kafka-auth".into() }, AuthRef { kind: "ClusterTriggerAuthentication", name: "shared".into() }]);
        assert!(auth_refs(&json!({"spec": {}})).is_empty());
    }

    #[test]
    fn who_uses_what_and_what_is_missing() {
        let so = scaler(json!([{"type": "kafka", "authenticationRef": {"name": "kafka-auth"}}, {"type": "prometheus", "authenticationRef": {"name": "shared", "kind": "ClusterTriggerAuthentication"}}]));
        let mut job = scaler(json!([{"type": "rabbitmq", "authenticationRef": {"name": "kafka-auth"}}]));
        job["kind"] = json!("ScaledJob");
        job["metadata"]["name"] = json!("mailer");
        let tas = vec![auth("TriggerAuthentication", "shop", "kafka-auth", json!({})), auth("TriggerAuthentication", "other", "kafka-auth", json!({}))];
        let ctas = vec![auth("ClusterTriggerAuthentication", "", "shared", json!({}))];
        let u = auth_use(Some(&tas), Some(&ctas), &[&so, &job]);
        assert_eq!(u.used.get("TriggerAuthentication|shop|kafka-auth").unwrap(), &vec!["shop/worker".to_string(), "shop/mailer (job)".to_string()]);
        assert_eq!(u.used.get("ClusterTriggerAuthentication||shared").unwrap().len(), 1);
        assert!(!u.used.contains_key("TriggerAuthentication|other|kafka-auth"), "an authentication in another namespace isn't used by this one");
        assert!(u.missing.is_empty());
        // The namespace's own isn't there: named and missing, though another namespace has one of that name.
        let u = auth_use(Some(&tas[1..]), Some(&ctas), &[&so]);
        assert_eq!(u.missing, vec![("shop/worker".to_string(), AuthRef { kind: "TriggerAuthentication", name: "kafka-auth".into() })]);
        // What wasn't read is never said to be missing.
        let u = auth_use(None, None, &[&so]);
        assert!(u.missing.is_empty() && u.used.is_empty());
        let u = auth_use(Some(&tas), Some(&[]), &[&so]);
        assert_eq!(u.missing.len(), 1);
        assert_eq!(u.missing[0].1.kind, "ClusterTriggerAuthentication");
    }

    #[test]
    fn where_an_authentication_gets_its_credentials() {
        assert_eq!(auth_source(&auth("TriggerAuthentication", "shop", "a", json!({"secretTargetRef": [{"parameter": "password", "name": "kafka-pass", "key": "p"}, {"parameter": "ca", "name": "kafka-ca", "key": "ca"}, {"parameter": "x", "name": "kafka-pass", "key": "q"}]}))), "secret kafka-ca, kafka-pass");
        assert_eq!(auth_source(&auth("TriggerAuthentication", "shop", "a", json!({"podIdentity": {"provider": "aws"}, "hashiCorpVault": {"address": "https://vault.example.com"}}))), "HashiCorp Vault, pod identity (aws)");
        assert_eq!(auth_source(&auth("TriggerAuthentication", "shop", "a", json!({"podIdentity": {"provider": "none"}}))), "nothing set");
        // The address of a vault and every other value stay out of the words.
        assert!(!auth_source(&auth("TriggerAuthentication", "shop", "a", json!({"hashiCorpVault": {"address": "https://vault.example.com", "credential": {"token": "s3cret"}}}))).contains("s3cret"));
        let many: Vec<Value> = (1..=5).map(|i| json!({"name": format!("s{i}")})).collect();
        assert_eq!(auth_source(&auth("TriggerAuthentication", "shop", "a", json!({"secretTargetRef": many}))), "secret s1, s2, s3 and 2 more");
    }

    #[test]
    fn keda_s_own_pods_and_health() {
        let pod = |name: &str| json!({"metadata": {"labels": {"app.kubernetes.io/name": name}}});
        assert_eq!(keda_role(&pod("keda-operator")), Some("operator"));
        assert_eq!(keda_role(&pod("keda-operator-metrics-apiserver")), Some("metrics server"));
        assert_eq!(keda_role(&pod("keda-admission-webhooks")), Some("admission webhooks"));
        assert_eq!(keda_role(&json!({"metadata": {"labels": {"app": "keda-operator"}}})), Some("operator"));
        assert_eq!(keda_role(&json!({"metadata": {"labels": {"app.kubernetes.io/part-of": "keda-operator"}}})), Some("KEDA"));
        assert_eq!(keda_role(&pod("web")), None);
        let well = [("operator", Tone::Success), ("metrics server", Tone::Success), ("admission webhooks", Tone::Success)];
        assert_eq!(keda_verdict(Some(&well), 0, 0, 0), (Tone::Success, "KEDA is running".into()));
        let down = [("operator", Tone::Danger), ("metrics server", Tone::Success)];
        assert_eq!(keda_verdict(Some(&down), 0, 0, 0), (Tone::Danger, "1 of 2 KEDA pods not well".into()));
        let slow = [("operator", Tone::Success), ("metrics server", Tone::Warning)];
        assert_eq!(keda_verdict(Some(&slow), 0, 0, 0).0, Tone::Warning);
        assert_eq!(keda_verdict(Some(&[("operator", Tone::Success)]), 0, 0, 0), (Tone::Warning, "no metrics server pod".into()));
        assert_eq!(keda_verdict(Some(&[("metrics server", Tone::Success)]), 1, 0, 0), (Tone::Danger, "KEDA's operator has no pod".into()));
        assert_eq!(keda_verdict(Some(&well), 0, 2, 1), (Tone::Danger, "2 scaled objects can't scale, 1 trigger authentication named and not there".into()));
        // Nothing found, or not read: not known, never "running" or "fine".
        assert_eq!(keda_verdict(Some(&[]), 0, 0, 0), (Tone::Muted, "KEDA's own pods weren't found".into()));
        assert_eq!(keda_verdict(None, 0, 0, 0), (Tone::Muted, "KEDA's own pods aren't known".into()));
    }
}
