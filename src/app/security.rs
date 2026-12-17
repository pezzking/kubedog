//! Security > Findings: what's unsafe in the clusters shown, gathered on one page, the worst namespace first, with
//! how to fix each kind of finding as text to copy, and the workloads by points (what Readiness's Security tab
//! had). Everything is read from lists Kubedog already knows how to read; secret values never. Nothing is changed
//! from here. The pod checks are Readiness's (`unsafe_bits`). The tabs of Security are in `secpage.rs`.

use super::face::{many, Face, Fact, Side};
use super::ops::{ns_of, obj, table, Item};
use super::podxray::Go;
use super::work::{name_of, said};
use super::*;

/// A kind of finding: (short name, heading, why it matters, how to fix it: text to copy).
pub(super) struct Check {
    pub id: &'static str,
    pub head: &'static str,
    pub why: &'static str,
    pub fix: &'static str,
}

pub(super) const CHECKS: [Check; 10] = [
    Check {
        id: "admin",
        head: "Accounts that may do anything",
        why: "Bound to cluster-admin: whoever has such an account, or a pod that runs under it, owns the cluster.",
        fix: "# Give it a narrower role (view, edit, or one of your own) in the namespaces it needs:\nkubectl create rolebinding NAME --clusterrole=edit --serviceaccount=NAMESPACE:ACCOUNT -n NAMESPACE\n# then take the wide one away:\nkubectl delete clusterrolebinding BINDING",
    },
    Check {
        id: "strong",
        head: "Workloads with strong rights on their node",
        why: "Privileged, the node's processes or files, or a capability like SYS_ADMIN: breaking out of such a pod means having the node.",
        fix: "# In the workload's pod template, per container; keep only what it really needs:\nsecurityContext:\n  privileged: false\n  allowPrivilegeEscalation: false\n  capabilities:\n    drop: [\"ALL\"]\n# and in the pod's spec, unless it has to:\nhostNetwork: false\nhostPID: false",
    },
    Check {
        id: "psa",
        head: "Namespaces without a Pod Security level",
        why: "Any pod made there may ask for the node's network, its files or full rights. A level refuses those.",
        fix: "# See first what would be refused (nothing changes):\nkubectl label --dry-run=server --overwrite namespace NAMESPACE pod-security.kubernetes.io/enforce=baseline\n# then set it:\nkubectl label namespace NAMESPACE pod-security.kubernetes.io/enforce=baseline",
    },
    Check {
        id: "deny",
        head: "Namespaces where every pod may be reached",
        why: "No network policy that refuses what isn't allowed: a pod that's taken over can reach every pod there.",
        fix: "# Refuse everything coming in, then allow what's needed with policies of their own:\napiVersion: networking.k8s.io/v1\nkind: NetworkPolicy\nmetadata:\n  name: default-deny-ingress\n  namespace: NAMESPACE\nspec:\n  podSelector: {}\n  policyTypes: [\"Ingress\"]",
    },
    Check {
        id: "root",
        head: "Workloads that run as root, or may",
        why: "Root inside a container is closer to root on the node when something else goes wrong.",
        fix: "# In the pod template; the image has to work as another user:\nsecurityContext:\n  runAsNonRoot: true\n  runAsUser: 10001\n  seccompProfile:\n    type: RuntimeDefault",
    },
    Check {
        id: "tls",
        head: "Ingresses without TLS",
        why: "What goes over them can be read and changed on the way.",
        fix: "# In the ingress, with a certificate in a secret (cert-manager can make it):\nspec:\n  tls:\n    - hosts: [\"HOST\"]\n      secretName: HOST-tls",
    },
    Check {
        id: "outside",
        head: "Services open to outside the cluster",
        why: "A LoadBalancer or NodePort service is reachable from outside without an ingress in front. Fine when meant; worth knowing.",
        fix: "# When it's only for inside the cluster:\nkubectl patch service NAME -n NAMESPACE -p '{\"spec\":{\"type\":\"ClusterIP\"}}'",
    },
    Check {
        id: "latest",
        head: "Images without a fixed version",
        why: "“latest” (or no tag) can become another image at any restart: nobody knows what runs.",
        fix: "# Name the version, or better the digest:\nimage: registry.example.com/app:1.4.2\nimage: registry.example.com/app@sha256:…",
    },
    Check {
        id: "token",
        head: "Pods that carry the default account's token",
        why: "A token for the Kubernetes API the app most likely never uses; whoever gets into the pod has it.",
        fix: "# In the pod template (or on the service account):\nautomountServiceAccountToken: false",
    },
    Check {
        id: "secretenv",
        head: "Secrets passed as variables",
        why: "Variables end up in crash reports, in child processes and in `env`; a mounted file doesn't.",
        fix: "# Mount the secret as a file instead:\nvolumes:\n  - name: creds\n    secret:\n      secretName: NAME\n# and in the container:\nvolumeMounts:\n  - name: creds\n    mountPath: /var/run/creds\n    readOnly: true",
    },
];

/// One thing found.
#[derive(Clone)]
pub(super) struct Finding {
    pub check: &'static str,
    pub ctx: String,
    /// Empty for what isn't in a namespace.
    pub ns: String,
    pub name: String,
    pub what: String,
    pub points: u32,
    pub go: Option<Go>,
}

/// What's kept between frames: which "How to fix" texts are open, and what Access asks.
#[derive(Default)]
pub(super) struct SecPage {
    open: HashSet<&'static str>,
    /// Access: what's asked ("who can…", an index into its list) and the name looked for.
    pub(super) ask: usize,
    pub(super) who: String,
}

/// The cluster's own namespaces: not judged here.
pub(super) fn own_ns(ns: &str) -> bool {
    ns.starts_with("kube-") || ns.starts_with("openshift") || ns == "kube-system"
}

/// The Pod Security level a namespace enforces.
fn level(ns: &Value) -> Option<&str> {
    ns["metadata"]["labels"]["pod-security.kubernetes.io/enforce"].as_str().filter(|l| *l != "privileged")
}

/// A policy that refuses everything coming in for every pod of its namespace.
pub(super) fn denies_all(p: &Value) -> bool {
    let s = &p["spec"];
    let every = s["podSelector"]["matchLabels"].as_object().map(|m| m.is_empty()).unwrap_or(true) && s["podSelector"]["matchExpressions"].as_array().map(|a| a.is_empty()).unwrap_or(true);
    let ingress = s["policyTypes"].as_array().map(|t| t.iter().any(|x| x == "Ingress")).unwrap_or(true);
    every && ingress && s["ingress"].as_array().map(|a| a.is_empty()).unwrap_or(true)
}

/// Who a binding to cluster-admin names, without the cluster's own accounts: "service account shop/ci".
pub(super) fn admins(b: &Value) -> Vec<String> {
    if b["roleRef"]["name"] != "cluster-admin" {
        return vec![];
    }
    b["subjects"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let name = s["name"].as_str()?;
            match s["kind"].as_str() {
                Some("ServiceAccount") => {
                    let ns = s["namespace"].as_str().unwrap_or("");
                    (!own_ns(ns)).then(|| format!("service account {ns}/{name}"))
                }
                Some(k) => (!name.starts_with("system:")).then(|| format!("{} {name}", k.to_lowercase())),
                None => None,
            }
        })
        .collect()
}

/// How a service is open to outside, when it is.
pub(super) fn open_service(s: &Value) -> Option<String> {
    match s["spec"]["type"].as_str() {
        Some("LoadBalancer") => Some("a load balancer from outside".into()),
        Some("NodePort") => {
            let ports: Vec<String> = s["spec"]["ports"].as_array().into_iter().flatten().filter_map(|p| p["nodePort"].as_i64()).map(|p| p.to_string()).collect();
            Some(format!("port {} on every node", if ports.is_empty() { "?".into() } else { ports.join(", ") }))
        }
        _ => None,
    }
}

/// The hosts of an ingress that no TLS entry covers (an ingress without hosts counts as one, "any host").
pub(super) fn plain_hosts(i: &Value) -> Vec<String> {
    let tls: Vec<&str> = i["spec"]["tls"].as_array().into_iter().flatten().flat_map(|t| t["hosts"].as_array().into_iter().flatten()).filter_map(|h| h.as_str()).collect();
    // A TLS entry without hosts covers them all (the controller's default certificate).
    if i["spec"]["tls"].as_array().map(|t| t.iter().any(|x| x["hosts"].as_array().map(|h| h.is_empty()).unwrap_or(true))).unwrap_or(false) {
        return vec![];
    }
    let hosts: Vec<&str> = i["spec"]["rules"].as_array().into_iter().flatten().map(|r| r["host"].as_str().unwrap_or("")).collect();
    let covered = |h: &str| tls.iter().any(|t| *t == h || t.strip_prefix("*.").map(|d| h.split_once('.').map(|x| x.1 == d).unwrap_or(false)).unwrap_or(false));
    let mut out: Vec<String> = hosts.iter().filter(|h| !covered(h)).map(|h| if h.is_empty() { "any host".to_string() } else { h.to_string() }).collect();
    if hosts.is_empty() && tls.is_empty() {
        out.push("any host".into());
    }
    out.dedup();
    out
}

/// A pod under the default account that takes its token along.
pub(super) fn default_token(p: &Value) -> bool {
    let s = &p["spec"];
    matches!(s["serviceAccountName"].as_str(), None | Some("default")) && s["automountServiceAccountToken"] != false
}

/// What a pod's unsafe bits (Readiness's) mean here: (check, points, words) per check that has some.
pub(super) fn pod_checks(bits: &[(u32, String)]) -> Vec<(&'static str, u32, String)> {
    let mut out: Vec<(&'static str, u32, String)> = vec![];
    let mut add = |check: &'static str, w: u32, t: &str| match out.iter_mut().find(|o| o.0 == check) {
        Some(o) => {
            o.1 = o.1.max(w);
            o.2 = format!("{}, {t}", o.2);
        }
        None => out.push((check, w, t.to_string())),
    };
    for (w, t) in bits {
        if t.ends_with("uses “latest”") {
            add("latest", 2, t);
        } else if t.ends_with("takes secrets as variables") {
            add("secretenv", 1, t);
        } else if t.contains("root") {
            add("root", *w, t);
        } else if *w >= 6 {
            add("strong", *w, t);
        }
    }
    out
}

/// The workload a pod belongs to: (kind, name).
fn workload_of(p: &Value) -> (Kind, String) {
    let o = &p["metadata"]["ownerReferences"][0];
    let n = o["name"].as_str().unwrap_or("").to_string();
    match o["kind"].as_str().unwrap_or("") {
        "ReplicaSet" => (Kind::Deployments, n.rsplit_once('-').map(|x| x.0.to_string()).unwrap_or(n)),
        k => match workload::kind_named(k) {
            Some(k) => (k, n),
            None => (Kind::Pods, name_of(p).to_string()),
        },
    }
}

/// Everything found in one cluster, from its lists (None: not read). `ok` says which namespaces are shown.
#[allow(clippy::too_many_arguments)]
pub(super) fn findings(ctx: &str, openshift: bool, ok: &dyn Fn(&str) -> bool, namespaces: Option<&[&Value]>, pods: Option<&[&Value]>, policies: Option<&[&Value]>, services: Option<&[&Value]>, ingresses: Option<&[&Value]>, bindings: Option<&[&Value]>) -> Vec<Finding> {
    let mut out: Vec<Finding> = vec![];
    let shown = |ns: &str| !own_ns(ns) && ok(ns);
    for b in bindings.into_iter().flatten() {
        for who in admins(b) {
            out.push(Finding { check: "admin", ctx: ctx.into(), ns: String::new(), name: who, what: format!("through the binding {}", name_of(b)), points: 8, go: Some(obj(ctx, Kind::ClusterRoleBindings, "", name_of(b))) });
        }
    }
    // Namespaces that have pods running: an empty one isn't a risk yet.
    let mut used: Vec<&str> = pods.into_iter().flatten().filter(|p| p["status"]["phase"] == "Running").map(|p| ns_of(p)).filter(|n| shown(n)).collect();
    used.sort();
    used.dedup();
    if !openshift {
        for n in namespaces.into_iter().flatten().filter(|n| shown(name_of(n)) && used.contains(&name_of(n)) && level(n).is_none()) {
            out.push(Finding { check: "psa", ctx: ctx.into(), ns: name_of(n).into(), name: name_of(n).into(), what: "no level is enforced".into(), points: 4, go: Some(obj(ctx, Kind::Namespaces, "", name_of(n))) });
        }
    }
    if let Some(l) = policies {
        for ns in &used {
            let own: Vec<&&Value> = l.iter().filter(|p| ns_of(p) == *ns).collect();
            if !own.iter().any(|p| denies_all(p)) {
                let what = if own.is_empty() { "no network policy at all".to_string() } else { format!("{}, none that refuses the rest", many(own.len() as i64, "policy").replace("policys", "policies")) };
                out.push(Finding { check: "deny", ctx: ctx.into(), ns: ns.to_string(), name: ns.to_string(), what, points: 3, go: Some(obj(ctx, Kind::Namespaces, "", ns)) });
            }
        }
    }
    // Pods, gathered per workload.
    let mut seen: HashSet<(String, &'static str, String)> = HashSet::new();
    for p in pods.into_iter().flatten().filter(|p| p["status"]["phase"] == "Running" && shown(ns_of(p))) {
        let (kind, name) = workload_of(p);
        let mut l = pod_checks(&readiness::unsafe_bits(p));
        if default_token(p) {
            l.push(("token", 1, "the default service account, with its token".into()));
        }
        for (check, points, what) in l {
            if seen.insert((ns_of(p).to_string(), check, format!("{kind:?}/{name}"))) {
                out.push(Finding { check, ctx: ctx.into(), ns: ns_of(p).into(), name: format!("{} {name}", kind.singular()), what, points, go: Some(obj(ctx, kind, ns_of(p), &name)) });
            }
        }
    }
    for s in services.into_iter().flatten().filter(|s| shown(ns_of(s))) {
        if let Some(how) = open_service(s) {
            out.push(Finding { check: "outside", ctx: ctx.into(), ns: ns_of(s).into(), name: format!("service {}", name_of(s)), what: how, points: 2, go: Some(obj(ctx, Kind::Services, ns_of(s), name_of(s))) });
        }
    }
    for i in ingresses.into_iter().flatten().filter(|i| shown(ns_of(i))) {
        let hosts = plain_hosts(i);
        if !hosts.is_empty() {
            out.push(Finding { check: "tls", ctx: ctx.into(), ns: ns_of(i).into(), name: format!("ingress {}", name_of(i)), what: format!("no TLS for {}", truncate(&hosts.join(", "), 120)), points: 3, go: Some(obj(ctx, Kind::Ingresses, ns_of(i), name_of(i))) });
        }
    }
    out
}

/// Namespaces by their points, most first: (cluster, namespace, points, findings, the worst kind's heading).
pub(super) fn by_namespace(l: &[Finding]) -> Vec<(String, String, u32, usize, &'static str)> {
    let mut by: Vec<(String, String, u32, usize, (u32, &'static str))> = vec![];
    for f in l.iter().filter(|f| !f.ns.is_empty()) {
        let head = CHECKS.iter().find(|c| c.id == f.check).map(|c| c.head).unwrap_or("");
        match by.iter_mut().find(|b| b.0 == f.ctx && b.1 == f.ns) {
            Some(b) => {
                b.2 += f.points;
                b.3 += 1;
                if f.points > b.4 .0 {
                    b.4 = (f.points, head);
                }
            }
            None => by.push((f.ctx.clone(), f.ns.clone(), f.points, 1, (f.points, head))),
        }
    }
    by.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| (&a.0, &a.1).cmp(&(&b.0, &b.1))));
    by.into_iter().map(|b| (b.0, b.1, b.2, b.3, b.4 .1)).collect()
}

/// The most points first, and those with as many by name: gathered from a map, they would otherwise be in
/// another order each time the page is drawn.
fn by_points(l: &mut [(u32, Item)]) {
    l.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cells.cmp(&b.1.cells)));
}

fn tone_of(points: u32) -> Tone {
    if points >= 7 {
        Tone::Danger
    } else if points >= 3 {
        Tone::Warning
    } else {
        Tone::Info
    }
}

const KINDS: [Kind; 6] = [Kind::Pods, Kind::Namespaces, Kind::NetworkPolicies, Kind::Services, Kind::Ingresses, Kind::ClusterRoleBindings];

impl KubedogApp {
    pub(super) fn security_kinds(&self) -> Vec<Kind> {
        if self.power_off("security") { vec![] } else { KINDS.to_vec() }
    }

    /// The list that says whether a cluster is OpenShift was read (and not refused).
    fn crds_read(&self, c: &str) -> bool {
        self.lists.get(&Self::list_key(c, Kind::CustomResourceDefinitions)).map(|l| l.fetched.is_some()).unwrap_or(false) && self.missing(c, Kind::CustomResourceDefinitions).is_none()
    }

    fn security_findings(&self) -> Vec<Finding> {
        let mut out = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            let r = |k: Kind| self.refs(c, k, "");
            let (ns, pods, pol, svc, ing, crb) = (r(Kind::Namespaces), r(Kind::Pods), r(Kind::NetworkPolicies), r(Kind::Services), r(Kind::Ingresses), r(Kind::ClusterRoleBindings));
            // Not known whether it's OpenShift (its custom kinds aren't read): Pod Security levels aren't judged.
            let openshift = self.is_openshift(c) || !self.crds_read(c);
            out.extend(findings(c, openshift, &|n| self.ns_ok(n), ns.as_deref(), pods.as_deref(), pol.as_deref(), svc.as_deref(), ing.as_deref(), crb.as_deref()));
        }
        out
    }

    /// Every workload with something unsafe about its pods, with its points: the most first. It counts what
    /// Readiness's `unsafe_bits` do, all of it, small things too, where the findings are the larger kinds.
    fn workload_points(&self) -> Vec<(u32, Item)> {
        let mut by: HashMap<(String, String, String), (Vec<(u32, String)>, usize, Selected)> = HashMap::new();
        for c in self.active.clone().iter().filter(|c| self.ctx_shown(c)) {
            for p in self.refs(c, Kind::Pods, "").unwrap_or_default().into_iter().filter(|p| self.ns_ok(ns_of(p)) && p["status"]["phase"] == "Running") {
                let (kind, n) = workload_of(p);
                let e = by.entry((c.clone(), ns_of(p).to_string(), format!("{kind:?}|{n}"))).or_insert_with(|| (readiness::unsafe_bits(p), 0, Selected { ctx: c.clone(), kind, ns: ns_of(p).into(), name: n }));
                e.1 += 1;
            }
        }
        let many_ctx = self.active.len() > 1;
        let mut list: Vec<(u32, Item)> = by
            .into_iter()
            .filter(|(_, v)| !v.0.is_empty())
            .map(|((c, ns, _), (bits, n, s))| {
                let score: u32 = bits.iter().map(|b| b.0).sum();
                let top = bits.iter().map(|b| b.0).max().unwrap_or(0);
                let system = own_ns(&ns);
                let t = if system { Tone::Muted } else { tone_of(top) };
                let mut words = bits;
                words.sort_by(|a, b| b.0.cmp(&a.0));
                let w: Vec<String> = words.iter().map(|b| b.1.clone()).collect();
                (score, Item::new(t, vec![format!("{}{ns}/{}", if many_ctx { format!("{} · ", ctx_label(&c)) } else { String::new() }, s.name), format!("{score}"), w.iter().take(3).cloned().collect::<Vec<_>>().join(", "), s.kind.singular().into(), many(n as i64, "pod")]).tip(w.join("\n")).go(Some(Go::Object(s))))
            })
            .collect();
        by_points(&mut list);
        list
    }

    pub(super) fn security_ready(&self) -> bool {
        self.active.iter().all(|c| KINDS.iter().all(|k| self.lists.get(&Self::list_key(c, *k)).map(|l| l.fetched.is_some()).unwrap_or(false)))
    }

    pub(super) fn security_view(&mut self, ui: &mut Ui) {
        if self.power_off("security") {
            self.header(ui, false, None, false);
            said(ui, "Security is switched off in Settings > Superpowers.", TEXT_SUBTLE());
            return;
        }
        self.header(ui, true, Some("Security".into()), true);
        self.security_strip(ui);
        ui.add_space(8.0);
        let all = self.security_findings();
        let multi = self.active.len() > 1;
        let pre = |c: &str| if multi { format!("{} · ", ctx_label(c)) } else { String::new() };
        let mut gone: Vec<String> = self.active.iter().filter(|c| self.ctx_shown(c)).flat_map(|c| KINDS.iter().filter_map(|k| self.missing(c, *k))).collect();
        gone.sort();
        gone.dedup();
        let mut notes = vec![];
        if !gone.is_empty() {
            notes.push(format!("Not looked at, so nothing is said about it: {}.", gone.join("; ")));
        }
        if self.active.iter().any(|c| self.ctx_shown(c) && !self.is_openshift(c) && !self.crds_read(c)) {
            notes.push("Pod Security levels weren't judged: the custom resource definitions aren't read, so it isn't known whether this is OpenShift.".into());
        }
        if self.active.iter().any(|c| self.ctx_shown(c) && self.is_openshift(c)) {
            notes.push("On OpenShift the rights a pod may have come from its SCC, not from a Pod Security level: see OpenShift > Security.".into());
        }
        let ns = by_namespace(&all);
        let (bad, warn) = (all.iter().filter(|f| f.points >= 7).count(), all.iter().filter(|f| (3..7).contains(&f.points)).count());
        let head = if bad > 0 {
            format!("{} with a high risk", many(bad as i64, "finding"))
        } else if warn > 0 {
            format!("{} to look at", many(warn as i64, "finding"))
        } else if all.is_empty() && gone.is_empty() {
            "Nothing that stands out".to_string()
        } else if all.is_empty() {
            "Nothing found in what could be read".to_string()
        } else {
            format!("{}, none of them urgent", many(all.len() as i64, "small finding"))
        };
        let mut go: Option<Go> = None;
        self.page_scroll().id_salt("security").show(ui, |ui| {
            face::show(
                ui,
                &Face {
                    tone: if bad > 0 { Tone::Danger } else if warn > 0 { Tone::Warning } else if gone.is_empty() { Tone::Success } else { Tone::Muted },
                    head,
                    sub: "from what Kubedog reads itself; the cluster's own namespaces (kube-, openshift) are left out".into(),
                    notes,
                    pills: vec![],
                    facts: vec![Fact::new("Findings", all.len().to_string()), Fact::new("Namespaces with some", ns.len().to_string()), Fact::new("Kinds of finding", CHECKS.iter().filter(|c| all.iter().any(|f| f.check == c.id)).count().to_string())],
                },
                Side::None,
            );
            ui.add_space(10.0);
            let rows: Vec<Item> = ns.iter().map(|(c, n, points, count, worst)| Item::new(tone_of((*points).min(if *points >= 12 { 7 } else { 6 })), vec![format!("{}{n}", pre(c)), points.to_string(), many(*count as i64, "finding"), worst.to_string()]).go(Some(obj(c, Kind::Namespaces, "", n)))).collect();
            let rows = self.op_filter(rows);
            go = table(ui, &format!("Namespaces by risk ({})", rows.len()), "points added up; the most first", &[("Namespace", 0.3), ("Points", 0.1), ("", 0.15), ("Worst", 0.45)], &rows, 30, "None with a finding.").or(go.take());
            // Every workload with something unsafe, small things too (this was Readiness's Security tab).
            let mut ws = self.workload_points().into_iter().map(|x| x.1).collect::<Vec<_>>();
            // Stable: within a colour the highest score stays first.
            ws.sort_by_key(|i| match i.tone { Tone::Danger => 0, Tone::Warning => 1, Tone::Info => 2, _ => 3 });
            let ws = self.op_filter(ws);
            ui.add_space(10.0);
            go = table(ui, &format!("Workloads by points ({})", ws.len()), "everything unsafe about a workload's pods, small things too; hover for all of it", &[("Workload", 0.32), ("Points", 0.07), ("Why", 0.41), ("Kind", 0.1), ("", 0.1)], &ws, 30, "None.").or(go.take());
            for ch in CHECKS.iter() {
                let mut l: Vec<&Finding> = all.iter().filter(|f| f.check == ch.id).collect();
                if l.is_empty() {
                    continue;
                }
                l.sort_by(|a, b| b.points.cmp(&a.points).then_with(|| (&a.ctx, &a.ns, &a.name).cmp(&(&b.ctx, &b.ns, &b.name))));
                let items: Vec<Item> = l.iter().map(|f| Item::new(tone_of(f.points), vec![format!("{}{}", pre(&f.ctx), if f.ns.is_empty() || f.ns == f.name { f.name.clone() } else { format!("{}/{}", f.ns, f.name) }), f.what.clone()]).tip(f.what.clone()).go(f.go.clone())).collect();
                let items = self.op_filter(items);
                if items.is_empty() {
                    continue;
                }
                ui.add_space(10.0);
                go = table(ui, &format!("{} ({})", ch.head, items.len()), ch.why, &[("Where", 0.42), ("What", 0.58)], &items, 60, "").or(go.take());
                let mut open = self.security.open.contains(ch.id) || (self.screenshot.is_some() && std::env::var("KUBEDOG_SHOT_FIX").is_ok());
                let was = open;
                ui.add_space(2.0);
                aichat::fold(ui, "How to fix", &mut open);
                if open {
                    aichat::block(ui, ch.fix);
                }
                if open != was {
                    if open {
                        self.security.open.insert(ch.id);
                    } else {
                        self.security.open.remove(ch.id);
                    }
                }
            }
            ui.add_space(12.0);
            said(ui, "Not looked at here: known vulnerabilities of images, the nodes themselves (the CIS benchmark) and results of scanners in the cluster. Who may do what is in the Access tab.", TEXT_PLACEHOLDER());
            ui.add_space(20.0);
        });
        if let Some(g) = go {
            self.go_to(g);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pod(ns: &str, name: &str, owner: &str, spec: Value) -> Value {
        json!({ "metadata": { "namespace": ns, "name": name, "ownerReferences": [{ "kind": "ReplicaSet", "name": owner }] }, "spec": spec, "status": { "phase": "Running" } })
    }

    #[test]
    fn workloads_keep_their_place() {
        // From a map like on the page, many times: always the same order.
        let order = || {
            let m: HashMap<String, u32> = (0..60).map(|i| (format!("shop/app-{i:02}"), i % 3)).collect();
            let mut l: Vec<(u32, Item)> = m.into_iter().map(|(n, p)| (p, Item::new(Tone::Warning, vec![n, p.to_string()]))).collect();
            by_points(&mut l);
            l.into_iter().map(|x| x.1.cells[0].clone()).collect::<Vec<_>>()
        };
        let first = order();
        assert_eq!(&first[..2], &["shop/app-02".to_string(), "shop/app-05".into()]);
        assert!((0..20).all(|_| order() == first));
    }

    #[test]
    fn single_checks() {
        // A policy that refuses everything coming in, and ones that don't.
        assert!(denies_all(&json!({ "spec": { "podSelector": {}, "policyTypes": ["Ingress"] } })));
        assert!(denies_all(&json!({ "spec": { "podSelector": {}, "ingress": [] } })), "no types given: ingress is meant");
        assert!(!denies_all(&json!({ "spec": { "podSelector": { "matchLabels": { "app": "web" } }, "policyTypes": ["Ingress"] } })), "only some pods");
        assert!(!denies_all(&json!({ "spec": { "podSelector": {}, "policyTypes": ["Ingress"], "ingress": [{}] } })), "it allows everything");
        assert!(!denies_all(&json!({ "spec": { "podSelector": {}, "policyTypes": ["Egress"] } })));
        // cluster-admin, without the cluster's own.
        let b = json!({ "metadata": { "name": "ci-admin" }, "roleRef": { "name": "cluster-admin" }, "subjects": [{ "kind": "ServiceAccount", "namespace": "shop", "name": "ci" }, { "kind": "Group", "name": "system:masters" }, { "kind": "User", "name": "pat" }, { "kind": "ServiceAccount", "namespace": "kube-system", "name": "x" }] });
        assert_eq!(admins(&b), vec!["service account shop/ci", "user pat"]);
        assert_eq!(admins(&json!({ "roleRef": { "name": "view" }, "subjects": [{ "kind": "User", "name": "pat" }] })), Vec::<String>::new());
        // Services and ingresses.
        assert_eq!(open_service(&json!({ "spec": { "type": "NodePort", "ports": [{ "nodePort": 30080 }] } })).as_deref(), Some("port 30080 on every node"));
        assert_eq!(open_service(&json!({ "spec": { "type": "ClusterIP" } })), None);
        let ing = |tls: Value| json!({ "spec": { "rules": [{ "host": "shop.example.com" }, { "host": "api.example.com" }], "tls": tls } });
        assert_eq!(plain_hosts(&ing(json!(null))), vec!["shop.example.com", "api.example.com"]);
        assert_eq!(plain_hosts(&ing(json!([{ "hosts": ["shop.example.com"] }]))), vec!["api.example.com"]);
        assert_eq!(plain_hosts(&ing(json!([{ "hosts": ["*.example.com"] }]))), Vec::<String>::new());
        assert_eq!(plain_hosts(&ing(json!([{ "secretName": "all" }]))), Vec::<String>::new(), "a certificate for every host");
        assert_eq!(plain_hosts(&json!({ "spec": { "defaultBackend": {} } })), vec!["any host"]);
        // The default account's token.
        assert!(default_token(&json!({ "spec": {} })) && !default_token(&json!({ "spec": { "automountServiceAccountToken": false } })) && !default_token(&json!({ "spec": { "serviceAccountName": "web" } })));
    }

    #[test]
    fn a_cluster_looked_over() {
        let ns = |n: &str, labels: Value| json!({ "metadata": { "name": n, "labels": labels } });
        let safe = json!({ "serviceAccountName": "web", "containers": [{ "name": "web", "image": "example.com/web:1.4", "securityContext": { "runAsNonRoot": true, "allowPrivilegeEscalation": false }, "resources": { "limits": { "memory": "64Mi" } } }] });
        let wild = json!({ "hostPID": true, "containers": [{ "name": "agent", "image": "example.com/agent", "securityContext": { "privileged": true }, "env": [{ "name": "KEY", "valueFrom": { "secretKeyRef": { "name": "s", "key": "k" } } }] }] });
        let pods = [pod("shop", "web-1-a", "web-1", safe.clone()), pod("shop", "web-1-b", "web-1", safe.clone()), pod("lab", "agent-9-x", "agent-9", wild), pod("kube-system", "dns-1-x", "dns-1", json!({ "hostNetwork": true, "containers": [] })), pod("hidden", "x-1-a", "x-1", safe)];
        let namespaces = [ns("shop", json!({ "pod-security.kubernetes.io/enforce": "restricted" })), ns("lab", json!({})), ns("kube-system", json!({})), ns("empty", json!({})), ns("hidden", json!({}))];
        let policies = [json!({ "metadata": { "namespace": "shop", "name": "deny" }, "spec": { "podSelector": {}, "policyTypes": ["Ingress"] } })];
        fn r(l: &[Value]) -> Vec<&Value> {
            l.iter().collect()
        }
        let (p, n, pol) = (r(&pods), r(&namespaces), r(&policies));
        let ok = |ns: &str| ns != "hidden";
        let f = findings("c", false, &ok, Some(&n), Some(&p), Some(&pol), Some(&[]), Some(&[]), Some(&[]));
        let got: Vec<(&str, &str, &str)> = f.iter().map(|x| (x.check, x.ns.as_str(), x.name.as_str())).collect();
        assert!(got.contains(&("psa", "lab", "lab")) && got.contains(&("deny", "lab", "lab")), "{got:?}");
        assert!(got.contains(&("strong", "lab", "deployment agent")) && got.contains(&("latest", "lab", "deployment agent")) && got.contains(&("secretenv", "lab", "deployment agent")) && got.contains(&("token", "lab", "deployment agent")), "{got:?}");
        assert!(!got.iter().any(|g| g.1 == "shop"), "shop is in order: {got:?}");
        assert!(!got.iter().any(|g| matches!(g.1, "kube-system" | "empty" | "hidden")), "the cluster's own, an empty one and one that isn't shown stay out: {got:?}");
        assert_eq!(f.iter().filter(|x| x.check == "token").count(), 1, "once per workload, not per pod");
        let strong = f.iter().find(|x| x.check == "strong").unwrap();
        assert_eq!(strong.points, 10);
        assert!(matches!(&strong.go, Some(Go::Object(s)) if *s == Selected { ctx: "c".into(), kind: Kind::Deployments, ns: "lab".into(), name: "agent".into() }));
        // By namespace, and on OpenShift no word about Pod Security levels.
        let by = by_namespace(&f);
        assert_eq!((by.len(), by[0].1.as_str(), by[0].4), (1, "lab", "Workloads with strong rights on their node"));
        assert_eq!(by[0].2, f.iter().map(|x| x.points).sum::<u32>());
        assert!(!findings("c", true, &ok, Some(&n), Some(&p), Some(&pol), None, None, None).iter().any(|x| x.check == "psa"));
        // Policies not read: nothing is said about them (not "none").
        assert!(!findings("c", false, &ok, Some(&n), Some(&p), None, None, None, None).iter().any(|x| x.check == "deny"));
        // Every check has its words.
        for x in &f {
            assert!(CHECKS.iter().any(|c| c.id == x.check), "{}", x.check);
        }
        assert!(CHECKS.iter().all(|c| !c.fix.is_empty() && !c.why.is_empty()));
    }
}
