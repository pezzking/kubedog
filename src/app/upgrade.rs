//! Readiness, the Upgrade tab: one answer to "ready to upgrade?", made from what is read already: old APIs in use,
//! budgets that would hold up a drain, nodes that can't be lost, and certificates close to expiry. Each check says
//! what it found, why that matters and what to do. What is decided is here, with its tests; `upgrade_checks`
//! gathers the data and `checks_card` draws it.

use super::certwhy::{why_block, CERTS};
use super::face::many;
use super::ops::{ns_of, text};
use super::nodeloss::{self, Loss};
use super::opsec::cert_state;
use super::pg::panel;
use super::work::{name_of, said};
use super::*;

/// What a click on a check does.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Act {
    None,
    /// Open this tab of Readiness.
    Tab(usize, &'static str),
    /// Ask the API server for the old APIs in use (a cluster).
    Apis(String),
    /// Read the TLS secrets' certificates (a cluster).
    Tls(String),
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Check {
    pub area: &'static str,
    pub tone: Tone,
    pub state: String,
    pub why: String,
    pub todo: String,
    pub act: Act,
}

impl Check {
    fn new(area: &'static str, tone: Tone, state: impl Into<String>, why: impl Into<String>, todo: impl Into<String>) -> Check {
        Check { area, tone, state: state.into(), why: why.into(), todo: todo.into(), act: Act::None }
    }
    fn act(mut self, a: Act) -> Check {
        self.act = a;
        self
    }
}

fn names(l: &[String], most: usize) -> String {
    let mut s = l.iter().take(most).cloned().collect::<Vec<_>>().join(", ");
    if l.len() > most {
        s.push_str(&format!(" and {} more", l.len() - most));
    }
    s
}

/// The minor number of a Kubernetes version: "v1.29.4" is 29.
pub(super) fn minor(v: &str) -> Option<i64> {
    v.trim_start_matches('v').split('.').nth(1).and_then(|m| m.trim_end_matches(|c: char| !c.is_ascii_digit()).parse().ok())
}

/// Old APIs in use. `answer` is what the API server's counters gave (`readiness::old_apis`), None while not asked.
/// An API that goes in the next release or the one after is the worst: that is the upgrade being planned.
pub(super) fn old_apis(answer: Option<&Result<Value, String>>, server_minor: Option<i64>, cluster: &str) -> Check {
    let area = "Old APIs";
    let asked = || Act::Apis(cluster.to_string());
    match answer {
        None => Check::new(area, Tone::Muted, "Not checked yet", "Nothing has been asked of the API server about the APIs that are still used.", "Press “Check for old APIs in use”: it reads the server's own counters, and needs wide rights.").act(asked()),
        Some(Err(e)) => Check::new(area, Tone::Muted, "Not known", format!("The API server didn't give its counters: {}", truncate(e, 160)), "It needs the right to read /metrics (usually cluster-admin). Ask someone who has it, or look at the manifests in Git for old apiVersions.").act(asked()),
        Some(Ok(v)) => {
            let l: Vec<&Value> = v.as_array().into_iter().flatten().collect();
            if l.is_empty() {
                return Check::new(area, Tone::Success, "None in use", "The API server counts no request to an API that is deprecated.", "");
            }
            let soon = |a: &&&Value| {
                let gone = minor(a["removed"].as_str().unwrap_or(""));
                matches!((gone, server_minor), (Some(g), Some(s)) if g <= s + 1) || (gone.is_some() && server_minor.is_none())
            };
            let near: Vec<String> = l.iter().filter(soon).map(|a| format!("{} {} (gone in {})", text(&a["resource"]), text(&a["version"]), text(&a["removed"]))).collect();
            let later: Vec<String> = l.iter().filter(|a| !soon(a)).map(|a| if a["removed"].as_str().unwrap_or("").is_empty() { format!("{} {}", text(&a["resource"]), text(&a["version"])) } else { format!("{} {} (gone in {})", text(&a["resource"]), text(&a["version"]), text(&a["removed"])) }).collect();
            if !near.is_empty() {
                return Check::new(area, Tone::Danger, format!("{} go in the next release", many(near.len() as i64, "API")), format!("Something still calls {}. After the upgrade those calls fail.", names(&near, 3)), "Find the caller (a chart, a manifest in Git, an old controller) and move it to the new apiVersion before upgrading. The table below lists them.");
            }
            Check::new(area, Tone::Warning, format!("{} in use will go later", many(later.len() as i64, "old API")), format!("Still called: {}. They work now.", names(&later, 3)), "Move them to the new apiVersion when you touch them; the table below lists them.")
        }
    }
}

/// Budgets that allow no pod to go now. They're what makes a drain wait for ever. `budgets` are the PodDisruptionBudgets.
pub(super) fn budgets(budgets: &[&Value]) -> Check {
    let area = "Drains";
    let mut short: Vec<String> = vec![];
    let mut strict: Vec<String> = vec![];
    let mut cnpg = 0;
    for b in budgets {
        if b["status"]["expectedPods"].as_i64().unwrap_or(0) <= 0 || b["status"]["disruptionsAllowed"].as_i64().unwrap_or(0) != 0 {
            continue;
        }
        if b["metadata"]["ownerReferences"][0]["apiVersion"].as_str().unwrap_or("").starts_with("postgresql.cnpg.io") {
            cnpg += 1;
            continue;
        }
        let n = format!("{}/{}", b["metadata"]["namespace"].as_str().unwrap_or(""), b["metadata"]["name"].as_str().unwrap_or(""));
        if b["status"]["currentHealthy"].as_i64().unwrap_or(0) < b["status"]["desiredHealthy"].as_i64().unwrap_or(0) {
            short.push(n);
        } else {
            strict.push(n);
        }
    }
    let all = short.len() + strict.len();
    if all == 0 {
        let why = if cnpg > 0 { format!("{} for Postgres clusters allow no pod to go; CloudNativePG moves the primary away first.", many(cnpg, "budget")) } else { "Every budget allows at least one pod to go now.".to_string() };
        return Check::new(area, Tone::Success, "No budget holds up a drain", why, "");
    }
    let mut why = String::new();
    if !short.is_empty() {
        why.push_str(&format!("{} {} fewer healthy pods than it needs, so no pod may go: {}. ", many(short.len() as i64, "budget"), if short.len() == 1 { "has" } else { "have" }, names(&short, 3)));
    }
    if !strict.is_empty() {
        why.push_str(&format!("{} {} so strict that no pod may ever go, even when all are healthy: {}. ", many(strict.len() as i64, "budget"), if strict.len() == 1 { "is" } else { "are" }, names(&strict, 3)));
    }
    why.push_str("A drain of a node with one of their pods waits for ever.");
    let todo = match (short.is_empty(), strict.is_empty()) {
        (false, true) => "Fix the pods that aren't healthy first (open the budget to see which); then the drain can go on.",
        (true, false) => "Run one more pod of each, or loosen minAvailable / maxUnavailable so that one may go.",
        _ => "Fix the pods that aren't healthy; for the strict budgets run one more pod or loosen minAvailable / maxUnavailable.",
    };
    Check::new(area, Tone::Danger, format!("{} would hold up a drain", many(all as i64, "budget")), why.trim_end().to_string(), todo).act(Act::Tab(1, "Open Drain"))
}

/// Whether the cluster can lose a node, from what `nodeloss` worked out. `unknown` is why it couldn't be worked out.
pub(super) fn node_loss(l: &Loss, unknown: Option<String>) -> Check {
    let area = "Nodes";
    if let Some(w) = unknown {
        return Check::new(area, Tone::Muted, "Not known", w, "Open Drain once the nodes and pods are read, or choose all namespaces.").act(Act::Tab(1, "Open Drain"));
    }
    let tone = nodeloss::verdict(l).0;
    let (word, why, todo) = if l.nodes == 0 {
        ("No ready node".to_string(), "Kubedog finds no node that is ready.".to_string(), "Look at the nodes first.".to_string())
    } else if l.nodes == 1 {
        ("Only one ready node".to_string(), "Upgrading one node at a time takes the only node away: everything stops while it is done.".to_string(), "Add a node before upgrading, or plan the stop.".to_string())
    } else if let Some((n, s)) = l.tight.first() {
        (format!("{} can't be lost", many(l.tight.len() as i64, "node")), format!("If {n} goes (an upgrade drains it), {} would have no place: {}.", many(s.len() as i64, "pod"), s.iter().take(2).map(|x| format!("{} ({})", x.0, x.1)).collect::<Vec<_>>().join("; ")), "Add capacity first, or lower the requests of the pods; a node that can't be drained can't be upgraded.".to_string())
    } else if !l.one_node.is_empty() {
        let n: Vec<String> = l.one_node.iter().map(|o| format!("{}/{}", o.ns, o.name)).collect();
        ("Fits, but some apps stop".to_string(), format!("{} would stop while their pods start again elsewhere: {}.", many(l.one_node.len() as i64, "app"), names(&n, 3)), "Run these with at least two pods, on different nodes.".to_string())
    } else {
        ("Any one node can go".to_string(), "Each node taken away in turn: its pods fit on the others.".to_string(), String::new())
    };
    let mut c = Check::new(area, tone, word, why, todo);
    if tone != Tone::Success {
        c = c.act(Act::Tab(1, "Open Drain"));
    }
    c
}

/// One certificate, as the check sees it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct CertLine {
    pub name: String,
    /// Days left (negative: expired); None when it has no end date.
    pub days: Option<i64>,
    /// Renewed by cert-manager or the platform.
    pub auto: bool,
    /// cert-manager says it is not ready or its renewal fails.
    pub stuck: bool,
}

/// Certificates close to the end, the ones that nothing renews first. `looked` says what was read.
pub(super) fn certificates(lines: &[CertLine], looked: &str, cluster: &str) -> Check {
    let area = "Certificates";
    if looked.is_empty() {
        return Check::new(area, Tone::Muted, "Not looked at", "Neither cert-manager's certificates nor the TLS secrets have been read.", "Look at the TLS secrets too: only the public certificate is read, never a key.").act(Act::Tls(cluster.to_string()));
    }
    let gone: Vec<String> = lines.iter().filter(|c| c.days.map(|d| d < 0).unwrap_or(false)).map(|c| c.name.clone()).collect();
    let week: Vec<String> = lines.iter().filter(|c| c.days.map(|d| (0..7).contains(&d)).unwrap_or(false)).map(|c| c.name.clone()).collect();
    let stuck: Vec<String> = lines.iter().filter(|c| c.stuck && c.days.map(|d| (7..30).contains(&d)).unwrap_or(false)).map(|c| c.name.clone()).collect();
    let hand: Vec<String> = lines.iter().filter(|c| !c.auto && !c.stuck && c.days.map(|d| (7..30).contains(&d)).unwrap_or(false)).map(|c| c.name.clone()).collect();
    let go = Act::Tab(2, "Open Expiry");
    let tail = |c: Check| if looked.starts_with("cert-manager only") { Check { why: format!("{} The TLS secrets weren't looked at.", c.why).trim().to_string(), act: if c.act == Act::None { Act::Tls(cluster.to_string()) } else { c.act }, ..c } } else { c };
    let c = if !gone.is_empty() || !week.is_empty() || !stuck.is_empty() {
        let mut why = String::new();
        if !gone.is_empty() {
            why.push_str(&format!("Expired: {}. ", names(&gone, 3)));
        }
        if !week.is_empty() {
            why.push_str(&format!("Less than a week left: {}. ", names(&week, 3)));
        }
        if !stuck.is_empty() {
            why.push_str(&format!("Not renewing, under 30 days left: {}. ", names(&stuck, 3)));
        }
        why.push_str("An upgrade restarts the control plane and takes time; a certificate that ends meanwhile adds to the trouble.");
        Check::new(area, Tone::Danger, format!("{} to deal with first", many((gone.len() + week.len() + stuck.len()) as i64, "certificate")), why, "Renew them (for cert-manager ones the Certificates page says why they are stuck) before upgrading.").act(go)
    } else if !hand.is_empty() {
        Check::new(area, Tone::Warning, format!("{} end within 30 days", many(hand.len() as i64, "certificate")), format!("Nothing renews them: {}.", names(&hand, 3)), "Renew them by hand, or let cert-manager do it.").act(go)
    } else {
        Check::new(area, Tone::Success, "None close to the end", format!("{} looked at; none ends within 30 days without being renewed.", many(lines.len() as i64, "certificate")), "")
    };
    tail(c)
}

/// What the table below the checks holds besides the checks: the counts by kind of what is red or yellow there.
pub(super) fn others(rows: &[(Tone, String)]) -> Option<Check> {
    let mut by: Vec<(String, usize)> = vec![];
    let (mut bad, mut warn) = (0, 0);
    for (t, what) in rows {
        if !matches!(t, Tone::Danger | Tone::Warning) || matches!(what.as_str(), "Blocks draining" | "Old API in use" | "Old APIs") {
            continue;
        }
        if *t == Tone::Danger {
            bad += 1;
        } else {
            warn += 1;
        }
        match by.iter_mut().find(|b| b.0 == *what) {
            Some(b) => b.1 += 1,
            None => by.push((what.clone(), 1)),
        }
    }
    if bad + warn == 0 {
        return None;
    }
    let why = by.iter().map(|(w, n)| if *n > 1 { format!("{w} ×{n}") } else { w.clone() }).collect::<Vec<_>>().join(", ");
    Some(Check::new("Other things", if bad > 0 { Tone::Danger } else { Tone::Warning }, format!("{} to look at", many((bad + warn) as i64, "thing")), why, "They're listed below, each with where it is; click one to open it."))
}

/// The one answer, at the top: its tone and head.
pub(super) fn verdict(checks: &[Check]) -> (Tone, String) {
    let n = checks.len();
    let count = |t: Tone| checks.iter().filter(|c| c.tone == t).count();
    let (d, w, m) = (count(Tone::Danger), count(Tone::Warning), count(Tone::Muted));
    if d > 0 {
        (Tone::Danger, format!("Not ready: {d} of {n} checks fail"))
    } else if w > 0 {
        (Tone::Warning, format!("Nearly ready: {w} of {n} checks need a look"))
    } else if m > 0 {
        (Tone::Muted, format!("Nothing in the way so far, but {m} of {n} checks haven't been made"))
    } else {
        (Tone::Success, "Ready: nothing Kubedog can see is in the way".into())
    }
}

impl KubedogApp {
    /// The TLS secrets' certificates: only `tls.crt` is asked for, never a key.
    pub(super) fn ask_tls(&mut self, c: &str, force: bool) {
        let ctx = c.to_string();
        let (reach, seen) = (self.reach(c), self.namespaces.get(c).cloned().unwrap_or_default());
        self.ask(&format!("tls|{c}"), 600, force, move |k| {
            let t = reach.each(k, &ctx, true, &seen, |ns| scope::get_args(&ctx, "secrets", ns, &["--field-selector", "type=kubernetes.io/tls", "-o", "go-template={{range .items}}{{.metadata.namespace}}{{\"\\t\"}}{{.metadata.name}}{{\"\\t\"}}{{index .data \"tls.crt\"}}{{\"\\n\"}}{{end}}"]))?.concat();
            let l: Vec<Value> = t.lines().filter_map(|l| { let f: Vec<&str> = l.split('\t').collect(); let c = certs::cert_from_secret_b64(f.get(2)?).ok()?; Some(serde_json::json!({"ns": f[0], "name": f[1], "end": c.not_after, "start": c.not_before, "issuer": c.issuer, "subject": c.subject})) }).collect();
            Ok(Value::Array(l).to_string())
        });
    }

    pub(super) fn ask_apis(&mut self, c: &str) {
        let args = powers::raw_args(c, "/metrics");
        self.ask(&format!("apis|{c}"), 0, true, move |k| Ok(Value::Array(readiness::old_apis(&k.run(&args)?)).to_string()));
    }

    /// The checks of one cluster. `rows` are the (tone, what) of the table of things to know.
    pub(super) fn upgrade_checks(&mut self, c: &str, rows: &[(Tone, String)]) -> Vec<Check> {
        let now = kube::now_secs();
        let server = match self.answer(&format!("version|{c}")) {
            Some(Ok(v)) => minor(&text(&v["serverVersion"]["gitVersion"])),
            _ => None,
        };
        let mut out = vec![old_apis(self.powers.answers.get(&format!("apis|{c}")).and_then(|a| a.as_ref()), server, c)];
        // Budgets.
        out.push(match self.missing(c, Kind::PodDisruptionBudgets) {
            Some(w) => Check::new("Drains", Tone::Muted, "Not known", format!("Budgets not looked at: {w}."), "").act(Act::Tab(1, "Open Drain")),
            None => budgets(&self.refs(c, Kind::PodDisruptionBudgets, "").unwrap_or_default().into_iter().filter(|b| self.ns_ok(ns_of(b))).collect::<Vec<_>>()),
        });
        // Nodes.
        let unknown = if self.some_namespaces(c) || self.refused(c, Kind::Namespaces) {
            Some("Kubedog only sees the pods of some namespaces here, so it can't tell how full the nodes are.".to_string())
        } else {
            [Kind::Nodes, Kind::Pods].iter().find_map(|k| self.missing(c, *k)).map(|w| format!("Not read: {w}."))
        };
        let l = if unknown.is_none() {
            let fresh = self.ready.loss.get(c).map(|x| x.0.elapsed() < Duration::from_secs(30)).unwrap_or(false);
            if !fresh {
                let get = |k: Kind| self.refs(c, k, "").unwrap_or_default();
                let l = nodeloss::lose_any(&get(Kind::Nodes), &get(Kind::Pods), &get(Kind::PodDisruptionBudgets));
                self.ready.loss.insert(c.to_string(), (Instant::now(), l));
            }
            self.ready.loss.get(c).map(|x| x.1.clone()).unwrap_or_default()
        } else {
            Loss::default()
        };
        out.push(node_loss(&l, unknown));
        // Certificates: cert-manager's, and the TLS secrets when they were read.
        let mut lines: Vec<CertLine> = vec![];
        let mut looked = String::new();
        let managed: HashSet<(String, String)> = self.op_all(c, CERTS).iter().map(|o| (ns_of(o).to_string(), text(&o["spec"]["secretName"]))).collect();
        if self.crd_index(CERTS).is_some() && !self.power_off("certs") && self.op_missing(CERTS).is_none() {
            looked = "cert-manager only".into();
            for o in self.op_all(c, CERTS).into_iter().filter(|o| self.ns_ok(ns_of(o))) {
                let (tone, word, _) = cert_state(o, now);
                lines.push(CertLine { name: format!("{}/{}", ns_of(o), name_of(o)), days: pod::time_of(&o["status"]["notAfter"]).map(|t| (t - now).div_euclid(86400)), auto: true, stuck: tone != Tone::Success && tone != Tone::Info && word != "Expired" });
            }
        }
        if let Some(Ok(v)) = self.answer(&format!("tls|{c}")) {
            looked = "cert-manager and TLS secrets".into();
            for s in v.as_array().into_iter().flatten() {
                let (ns, n) = (text(&s["ns"]), text(&s["name"]));
                if !self.ns_ok(&ns) || managed.contains(&(ns.clone(), n.clone())) {
                    continue;
                }
                let system = ns.starts_with("openshift") || ns.starts_with("kube-");
                lines.push(CertLine { name: format!("{ns}/{n}"), days: s["end"].as_i64().map(|e| (e - now).div_euclid(86400)), auto: system, stuck: false });
            }
        }
        out.push(certificates(&lines, &looked, c));
        if let Some(o) = others(rows) {
            out.push(o);
        }
        out
    }

    /// The checks, one after the other, each with what to do. Returns what a button of a check asked for.
    pub(super) fn checks_card(&self, ui: &mut Ui, checks: &[Check]) -> Act {
        let mut act = Act::None;
        card(ui, |ui| {
            panel(ui, "Checks", "what's in the way of an upgrade, the worst first");
            let mut order: Vec<&Check> = checks.iter().collect();
            order.sort_by_key(|c| match c.tone {
                Tone::Danger => 0,
                Tone::Warning => 1,
                Tone::Muted => 2,
                _ => 3,
            });
            for c in order {
                ui.label(RichText::new(c.area).size(z(13.5)).strong().color(TEXT_DEFAULT()));
                why_block(ui, c.tone, &c.state, &c.why, "", &c.todo);
                let label = match &c.act {
                    Act::None => None,
                    Act::Tab(_, l) => Some(l.to_string()),
                    Act::Apis(_) => Some("Check for old APIs in use".to_string()),
                    Act::Tls(_) => Some("Look at TLS secrets too".to_string()),
                };
                if let Some(l) = label {
                    if button(ui, &l, false, false) {
                        act = c.act.clone();
                    }
                    ui.add_space(6.0);
                }
            }
            said(ui, "Looked at: what's read already, and the API server's own counters when you ask for them. Not looked at: add-ons' own version needs, the kubelet and runtime versions' skew limits, and things Kubedog has no right to read.", TEXT_PLACEHOLDER());
        });
        act
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pdb(ns: &str, n: &str, expected: i64, allowed: i64, healthy: i64, desired: i64, owner: &str) -> Value {
        json!({"metadata": {"namespace": ns, "name": n, "ownerReferences": [{"apiVersion": owner}]}, "status": {"expectedPods": expected, "disruptionsAllowed": allowed, "currentHealthy": healthy, "desiredHealthy": desired}})
    }

    #[test]
    fn versions() {
        assert_eq!(minor("v1.29.4"), Some(29));
        assert_eq!(minor("v1.30.2+k3s1"), Some(30));
        assert_eq!(minor("v1.28.9-eks-1"), Some(28));
        assert_eq!(minor(""), None);
    }

    #[test]
    fn old_apis_by_how_soon() {
        // Not asked, and not answered.
        let c = old_apis(None, Some(29), "prod");
        assert_eq!((c.tone, c.act.clone()), (Tone::Muted, Act::Apis("prod".into())));
        assert!(c.todo.contains("Check for old APIs"));
        let e: Result<Value, String> = Err("forbidden".into());
        assert_eq!(old_apis(Some(&e), Some(29), "prod").tone, Tone::Muted);
        // None in use.
        let none: Result<Value, String> = Ok(json!([]));
        assert_eq!(old_apis(Some(&none), Some(29), "prod").tone, Tone::Success);
        // One goes in the next release (the server is 1.29, the removal 1.30).
        let l: Result<Value, String> = Ok(json!([{"resource": "flowschemas", "version": "flowcontrol.apiserver.k8s.io/v1beta3", "removed": "1.32"}, {"resource": "cronjobs", "version": "batch/v1beta1", "removed": "1.30"}]));
        let c = old_apis(Some(&l), Some(29), "prod");
        assert_eq!(c.tone, Tone::Danger);
        assert!(c.state.starts_with("1 API") && c.why.contains("cronjobs batch/v1beta1 (gone in 1.30)") && !c.why.contains("flowschemas"), "{c:?}");
        // Later removals only: a yellow one.
        let l: Result<Value, String> = Ok(json!([{"resource": "flowschemas", "version": "flowcontrol.apiserver.k8s.io/v1beta3", "removed": "1.32"}]));
        assert_eq!(old_apis(Some(&l), Some(29), "prod").tone, Tone::Warning);
        // Without a server version, every removal counts as near.
        assert_eq!(old_apis(Some(&l), None, "prod").tone, Tone::Danger);
    }

    #[test]
    fn budgets_that_hold_up_a_drain() {
        let ok = pdb("shop", "web", 3, 1, 3, 2, "apps/v1");
        assert_eq!(budgets(&[&ok]).tone, Tone::Success);
        // Short of healthy pods, and a strict one.
        let short = pdb("shop", "api", 3, 0, 1, 2, "apps/v1");
        let strict = pdb("shop", "cache", 1, 0, 1, 1, "apps/v1");
        let c = budgets(&[&ok, &short, &strict]);
        assert_eq!(c.tone, Tone::Danger);
        assert!(c.state.starts_with("2 budgets") && c.why.contains("shop/api") && c.why.contains("shop/cache") && c.why.contains("waits for ever"), "{c:?}");
        assert_eq!(c.act, Act::Tab(1, "Open Drain"));
        assert!(budgets(&[&short]).todo.starts_with("Fix the pods"));
        assert!(budgets(&[&strict]).todo.contains("minAvailable"));
        // Postgres clusters move their primary first, and a budget with no pods says nothing.
        let pg = pdb("db", "main", 2, 0, 2, 2, "postgresql.cnpg.io/v1");
        let empty = pdb("shop", "none", 0, 0, 0, 0, "apps/v1");
        let c = budgets(&[&pg, &empty]);
        assert_eq!(c.tone, Tone::Success);
        assert!(c.why.contains("CloudNativePG"));
    }

    #[test]
    fn nodes_that_cant_go() {
        let mut l = Loss { nodes: 3, ..Loss::default() };
        assert_eq!(node_loss(&l, None).tone, Tone::Success);
        l.one_node = vec![nodeloss::OneNode { ns: "shop".into(), kind: "Deployment".into(), name: "web".into(), to: Some(Kind::Deployments), node: "worker-1".into(), pods: 2 }];
        let c = node_loss(&l, None);
        assert_eq!(c.tone, Tone::Warning);
        assert!(c.why.contains("shop/web") && c.todo.contains("two pods"));
        l.tight = vec![("worker-2".into(), vec![("shop/db-0".into(), "memory".into())])];
        let c = node_loss(&l, None);
        assert_eq!(c.tone, Tone::Danger);
        assert!(c.why.contains("worker-2") && c.why.contains("shop/db-0"), "{c:?}");
        assert_eq!(node_loss(&Loss { nodes: 1, ..Loss::default() }, None).state, "Only one ready node");
        let c = node_loss(&l, Some("pods not read".into()));
        assert_eq!(c.tone, Tone::Muted);
    }

    fn line(n: &str, days: Option<i64>, auto: bool, stuck: bool) -> CertLine {
        CertLine { name: n.into(), days, auto, stuck }
    }

    #[test]
    fn certificates_near_the_end() {
        // Nothing was read.
        let c = certificates(&[], "", "prod");
        assert_eq!((c.tone, c.act.clone()), (Tone::Muted, Act::Tls("prod".into())));
        // Fine, and renewed by themselves.
        let c = certificates(&[line("shop/web", Some(60), true, false), line("shop/api", Some(10), true, false)], "cert-manager and TLS secrets", "prod");
        assert_eq!(c.tone, Tone::Success);
        // Expired, and one a week away: red.
        let c = certificates(&[line("shop/old", Some(-3), true, false), line("shop/soon", Some(4), true, false)], "cert-manager and TLS secrets", "prod");
        assert_eq!(c.tone, Tone::Danger);
        assert!(c.why.contains("Expired: shop/old") && c.why.contains("shop/soon"), "{c:?}");
        // One stuck with 20 days left is red; one nobody renews with 20 days left is yellow.
        assert_eq!(certificates(&[line("shop/stuck", Some(20), true, true)], "cert-manager only", "prod").tone, Tone::Danger);
        let c = certificates(&[line("shop/hand", Some(20), false, false)], "cert-manager and TLS secrets", "prod");
        assert_eq!(c.tone, Tone::Warning);
        assert!(c.why.contains("shop/hand"));
        // Only cert-manager's were read: it says so and offers the rest.
        let c = certificates(&[line("shop/web", Some(60), true, false)], "cert-manager only", "prod");
        assert!(c.why.contains("TLS secrets weren't looked at") && c.act == Act::Tls("prod".into()));
    }

    #[test]
    fn the_one_answer() {
        let ok = Check::new("a", Tone::Success, "", "", "");
        let mut m = Check::new("b", Tone::Muted, "", "", "");
        let w = Check::new("c", Tone::Warning, "", "", "");
        let d = Check::new("d", Tone::Danger, "", "", "");
        assert_eq!(verdict(&[ok.clone(), ok.clone()]).0, Tone::Success);
        let (t, h) = verdict(&[ok.clone(), m.clone()]);
        assert_eq!(t, Tone::Muted);
        assert!(h.contains("1 of 2 checks haven't been made"), "{h}");
        assert_eq!(verdict(&[m.clone(), w.clone()]).1, "Nearly ready: 1 of 2 checks need a look");
        m.tone = Tone::Success;
        assert_eq!(verdict(&[d, w, m, ok]), (Tone::Danger, "Not ready: 1 of 4 checks fail".to_string()));
    }

    #[test]
    fn the_rest_of_the_table() {
        assert!(others(&[(Tone::Success, "x".into()), (Tone::Info, "Single replica".into()), (Tone::Danger, "Blocks draining".into())]).is_none());
        let c = others(&[(Tone::Warning, "Node behind".into()), (Tone::Warning, "Node behind".into()), (Tone::Danger, "Webhook without an answer".into()), (Tone::Danger, "Old API in use".into())]).unwrap();
        assert_eq!(c.tone, Tone::Danger);
        assert_eq!(c.state, "3 things to look at");
        assert_eq!(c.why, "Node behind ×2, Webhook without an answer");
    }
}
