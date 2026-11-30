//! Network policies of a namespace read together: who may talk to whom (a grid of its workloads), and what to
//! look at (no policy, no DNS, selectors that find nothing). From what the policies say, with the same deciding
//! functions as the Network Lab's path; nothing is tested, and what can't be read is never shown as fine.

use super::dash::line;
use super::face::many;
use super::netlab::{self, ANP, BANP, CALICO, CALICO_ALL, CILIUM, CILIUM_ALL, ISTIO};
use super::netpath::{gate, tiers, Gate, Other, Port, Say};
use super::objects::{policy_words, selector_words};
use super::ops::ns_of;
use super::pg::{label_at, panel, pill};
use super::podnet::selector_matches;
use super::work::{name_of, said};
use super::*;
use resources::policy_on;

/// Workloads in one grid; more are reached with the filter.
pub(super) const MOST: usize = 30;
/// Label sets of one workload that are looked at; with more, it's said to differ.
const SETS: usize = 6;

/// The pods of one workload (or a pod on its own), as policies see them.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Group {
    pub name: String,
    pub pods: usize,
    /// The label sets its pods have: mostly one.
    pub labels: Vec<Value>,
    /// Its containers' ports: (name, number, protocol).
    pub ports: Vec<(String, i64, String)>,
}

/// Pods by what runs them. Finished pods and pods on their node's own network are left out: policies aren't about them.
pub(super) fn groups(pods: &[&Value], policies: &[&Value]) -> Vec<Group> {
    let mut out: Vec<Group> = vec![];
    // A label that a policy names is who the pod is, whatever it's called.
    let named: String = policies.iter().map(|p| p["spec"].to_string()).collect();
    for p in pods {
        if p["spec"]["hostNetwork"] == true || matches!(p["status"]["phase"].as_str(), Some("Succeeded" | "Failed")) {
            continue;
        }
        let owner = p["metadata"]["ownerReferences"].as_array().and_then(|l| l.iter().find(|o| o["controller"] == true)).and_then(|o| o["name"].as_str());
        let name = rowmenu::workload_of(p, None).map(|w| w.1).or(owner.map(String::from)).unwrap_or_else(|| name_of(p).to_string());
        // What changes per pod says nothing about who it is.
        let mut labels = p["metadata"]["labels"].clone();
        if let Some(m) = labels.as_object_mut() {
            for k in ["pod-template-hash", "controller-revision-hash", "statefulset.kubernetes.io/pod-name", "apps.kubernetes.io/pod-index", "batch.kubernetes.io/controller-uid", "controller-uid", "batch.kubernetes.io/job-name", "job-name", "pod-template-generation"] {
                if !named.contains(&format!("\"{k}\"")) {
                    m.remove(k);
                }
            }
        } else {
            labels = serde_json::json!({});
        }
        let ports: Vec<(String, i64, String)> = p["spec"]["containers"].as_array().into_iter().flatten().flat_map(|c| c["ports"].as_array().into_iter().flatten()).filter_map(|x| Some((x["name"].as_str().unwrap_or("").to_string(), x["containerPort"].as_i64()?, x["protocol"].as_str().unwrap_or("TCP").to_string()))).collect();
        match out.iter_mut().find(|g| g.name == name) {
            Some(g) => {
                g.pods += 1;
                if !g.labels.contains(&labels) {
                    g.labels.push(labels);
                }
                for x in ports {
                    if !g.ports.contains(&x) {
                        g.ports.push(x);
                    }
                }
            }
            None => out.push(Group { name, pods: 1, labels: vec![labels], ports }),
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// What the policies are read against.
pub(super) struct World<'a> {
    pub ns: &'a str,
    pub policies: &'a [&'a Value],
    /// Admin policies and the baseline one, or why they aren't known.
    pub adm: Result<&'a [Value], String>,
    pub base: Result<&'a [Value], String>,
    /// The namespace's labels; None when namespaces can't be read.
    pub ns_labels: Option<Value>,
}

fn selects(p: &Value, labels: &Value) -> bool {
    let s = &p["spec"]["podSelector"];
    s.as_object().map(|m| m.is_empty()).unwrap_or(true) || selector_matches(s, labels)
}

/// Does a policy that's about these pods in this direction name namespaces by their labels?
fn names_namespaces(w: &World, inward: bool, labels: &Value) -> bool {
    let (key, side) = if inward { ("ingress", "from") } else { ("egress", "to") };
    w.policies.iter().filter(|p| policy_on(p, inward) && selects(p, labels)).any(|p| p["spec"][key].as_array().into_iter().flatten().flat_map(|r| r[side].as_array().into_iter().flatten()).any(|x| x["namespaceSelector"].as_object().map(|m| !m.is_empty()).unwrap_or(false)))
}

/// One way (out of a pod, or into one): what's said, whether no policy is about it at all, why, and by which policy.
fn way(w: &World, inward: bool, labels: &Value, o: &Other, port: &Port) -> (Say, bool, String, Option<String>) {
    let nsl = w.ns_labels.clone().unwrap_or_else(|| serde_json::json!({"kubernetes.io/metadata.name": w.ns}));
    let (say, text, by) = tiers(w.adm.clone(), Some(w.policies), w.base.clone(), inward, (&nsl, labels), o, port);
    let by = by.filter(|b| b.0 == "np").map(|b| b.1);
    let open = say == Say::Yes && gate(w.policies, inward, labels, o, port) == Gate::Open;
    // Without the namespace's labels, a rule that names namespaces by label can't be said to miss.
    if w.ns_labels.is_none() && say == Say::No && names_namespaces(w, inward, labels) {
        return (Say::Maybe, false, format!("{text}. But a rule names namespaces by their labels, and those can't be read"), by);
    }
    (say, open, text, by)
}

/// What a cell of the grid says.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Verdict {
    /// No policy is about it, either way.
    Open,
    /// Allowed on every port.
    Any,
    /// Allowed on these.
    Ports(Vec<String>),
    No,
    /// Depends on addresses or on something that can't be told from the objects.
    Unsure,
    Unknown,
    /// Its pods have different labels and the policies treat them differently.
    Differs,
}

impl Verdict {
    pub fn word(&self) -> String {
        match self {
            Verdict::Open => "open".into(),
            Verdict::Any => "any port".into(),
            Verdict::Ports(l) if l.len() > 2 => format!("{}, {} +{}", l[0], l[1], l.len() - 2),
            Verdict::Ports(l) => l.join(", "),
            Verdict::No => "no".into(),
            Verdict::Unsure => "depends".into(),
            Verdict::Unknown => "not known".into(),
            Verdict::Differs => "differs".into(),
        }
    }
    pub fn tone(&self) -> Tone {
        match self {
            Verdict::Open => Tone::Warning,
            Verdict::Any | Verdict::Ports(_) => Tone::Success,
            Verdict::No => Tone::Danger,
            Verdict::Unsure | Verdict::Differs => Tone::Info,
            Verdict::Unknown => Tone::Muted,
        }
    }
    /// In a sentence, after "a → b: ".
    pub fn words(&self) -> String {
        match self {
            Verdict::Open => "open: no network policy is about it, either way".into(),
            Verdict::Any => "allowed, on every port".into(),
            Verdict::Ports(l) => format!("allowed on {}", l.join(", ")),
            Verdict::No => "not allowed".into(),
            Verdict::Unsure => "it depends on something that can't be told from the policies alone".into(),
            Verdict::Unknown => "not known".into(),
            Verdict::Differs => "its pods have different labels, and the policies treat them differently".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Cell {
    pub verdict: Verdict,
    /// Why, out of the one and into the other (empty for outside the cluster).
    pub out: String,
    pub inn: String,
    /// The policies that decide.
    pub by: Vec<String>,
}

fn port_word(n: i64, proto: &str) -> String {
    if proto == "TCP" { n.to_string() } else { format!("{n}/{proto}") }
}

/// The ports named by the policies that are about this pair: out of the one, into the other. A range counts by
/// its first port.
fn named_ports(policies: &[&Value], a: Option<&Value>, b: Option<&Value>) -> Vec<(i64, String)> {
    let mut v = vec![];
    for p in policies {
        for (key, me) in [("ingress", b), ("egress", a)] {
            if !me.map(|l| selects(p, l)).unwrap_or(false) {
                continue;
            }
            for x in p["spec"][key].as_array().into_iter().flatten().flat_map(|r| r["ports"].as_array().into_iter().flatten()) {
                if let Some(n) = x["port"].as_i64() {
                    let e = (n, x["protocol"].as_str().unwrap_or("TCP").to_string());
                    if !v.contains(&e) {
                        v.push(e);
                    }
                }
            }
        }
    }
    v
}

/// A port that no policy names, to see what happens to "any other port".
fn probe(policies: &[&Value]) -> i64 {
    let named = |n: i64| policies.iter().any(|p| ["ingress", "egress"].iter().any(|key| p["spec"][*key].as_array().into_iter().flatten().flat_map(|r| r["ports"].as_array().into_iter().flatten()).any(|x| x["port"].as_i64().map(|a| a <= n && n <= x["endPort"].as_i64().unwrap_or(a)).unwrap_or(false))));
    [1, 2, 3, 4, 65535, 65534, 6, 8].into_iter().find(|n| !named(*n)).unwrap_or(1)
}

/// From one set of labels to another (None: outside the cluster), on one port.
fn pair_on(w: &World, a: Option<&Value>, b: Option<&Value>, names: &[(String, i64)], n: i64, proto: &str) -> (Say, bool, String, String, Vec<String>) {
    let port = Port { n, proto, names };
    let nsl = w.ns_labels.clone().unwrap_or_else(|| serde_json::json!({"kubernetes.io/metadata.name": w.ns}));
    let other = |l: Option<&Value>| match l {
        Some(l) => Other { ns: w.ns.to_string(), ns_labels: nsl.clone(), labels: l.clone(), ip: None, pod: true, node: None },
        None => Other::default(),
    };
    let out = a.map(|a| way(w, false, a, &other(b), &port));
    let inn = b.map(|b| way(w, true, b, &other(a), &port));
    let both: Vec<&(Say, bool, String, Option<String>)> = out.iter().chain(inn.iter()).collect();
    let has = |s: Say| both.iter().any(|x| x.0 == s);
    let say = if has(Say::No) {
        Say::No
    } else if has(Say::Unknown) {
        Say::Unknown
    } else if has(Say::Maybe) {
        Say::Maybe
    } else {
        Say::Yes
    };
    let mut by: Vec<String> = both.iter().filter_map(|x| x.3.clone()).collect();
    by.dedup();
    (say, both.iter().all(|x| x.1), out.map(|x| x.2).unwrap_or_default(), inn.map(|x| x.2).unwrap_or_default(), by)
}

/// From one set of labels to another, over the ports that matter.
fn pair(w: &World, a: Option<&Value>, b: Option<&Value>, b_ports: &[(String, i64, String)]) -> Cell {
    let names: Vec<(String, i64)> = b_ports.iter().filter(|p| !p.0.is_empty()).map(|p| (p.0.clone(), p.1)).collect();
    let cell = |verdict, r: (Say, bool, String, String, Vec<String>)| Cell { verdict, out: r.2, inn: r.3, by: r.4 };
    // A port that no policy names: when that's let through, every port is.
    let first = pair_on(w, a, b, &names, probe(w.policies), "TCP");
    if first.0 == Say::Yes {
        return cell(if first.1 { Verdict::Open } else { Verdict::Any }, first);
    }
    let mut tries: Vec<(i64, String)> = b_ports.iter().map(|p| (p.1, p.2.clone())).collect();
    for p in named_ports(w.policies, a, b) {
        if !tries.contains(&p) {
            tries.push(p);
        }
    }
    tries.sort();
    let mut yes: Vec<String> = vec![];
    let mut why = None;
    // Every port of another protocol than TCP.
    for proto in ["UDP", "SCTP"] {
        let r = pair_on(w, a, b, &names, probe(w.policies), proto);
        if r.0 == Say::Yes {
            yes.push(format!("any/{proto}"));
            tries.retain(|t| t.1 != proto);
            why.get_or_insert(r);
        }
    }
    let mut worst = first.0;
    let mut kept = first;
    for (n, proto) in &tries {
        let r = pair_on(w, a, b, &names, *n, proto);
        match r.0 {
            Say::Yes => {
                yes.push(port_word(*n, proto));
                why.get_or_insert(r);
            }
            // What isn't known, or depends, counts before a plain no.
            Say::Unknown if worst != Say::Unknown => {
                worst = Say::Unknown;
                kept = r;
            }
            Say::Maybe if worst == Say::No => {
                worst = Say::Maybe;
                kept = r;
            }
            _ => {}
        }
    }
    match why {
        Some(r) => cell(Verdict::Ports(yes), r),
        None => cell(match worst { Say::Unknown => Verdict::Unknown, Say::Maybe => Verdict::Unsure, _ => Verdict::No }, kept),
    }
}

/// From one group to another: every label set of the one against every one of the other.
fn between(w: &World, a: Option<&Group>, b: Option<&Group>) -> Cell {
    let sets = |g: Option<&Group>| -> Vec<Option<Value>> { g.map(|g| g.labels.iter().take(SETS).cloned().map(Some).collect()).unwrap_or_else(|| vec![None]) };
    let ports = b.map(|g| g.ports.as_slice()).unwrap_or(&[]);
    let differs = Cell { verdict: Verdict::Differs, out: String::new(), inn: String::new(), by: vec![] };
    if a.map(|g| g.labels.len() > SETS).unwrap_or(false) || b.map(|g| g.labels.len() > SETS).unwrap_or(false) {
        return differs;
    }
    let mut first: Option<Cell> = None;
    for x in sets(a) {
        for y in sets(b) {
            let c = pair(w, x.as_ref(), y.as_ref(), ports);
            match &first {
                None => first = Some(c),
                Some(f) if f.verdict != c.verdict => return differs,
                _ => {}
            }
        }
    }
    first.unwrap_or(Cell { verdict: Verdict::Unknown, out: String::new(), inn: String::new(), by: vec![] })
}

/// The grid: a row and a column per group, and one more of each for outside the cluster.
pub(super) fn grid(w: &World, g: &[Group]) -> Vec<Vec<Cell>> {
    let ends: Vec<Option<&Group>> = g.iter().map(Some).chain([None]).collect();
    ends.iter().map(|a| ends.iter().map(|b| if a.is_none() && b.is_none() { Cell { verdict: Verdict::Unknown, out: String::new(), inn: String::new(), by: vec![] } } else { between(w, *a, *b) }).collect()).collect()
}

// ---------- what to look at ----------

fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut last = row[0];
        row[0] = i;
        for j in 1..=b.len() {
            let now = row[j];
            row[j] = if a[i - 1] == b[j - 1] { last } else { 1 + last.min(row[j]).min(row[j - 1]) };
            last = now;
        }
    }
    row[b.len()]
}

/// A label that pods do have and that's nearly what a selector asks for.
fn near(sel: &Value, pods: &[&Value]) -> Option<String> {
    let ml = if sel["matchLabels"].is_object() { &sel["matchLabels"] } else { sel };
    for (k, v) in ml.as_object()?.iter().filter_map(|(k, v)| Some((k, v.as_str()?))) {
        if pods.iter().any(|p| p["metadata"]["labels"][k].as_str() == Some(v)) {
            continue;
        }
        let mut best: Option<(usize, String, String)> = None;
        for p in pods {
            for (k2, v2) in p["metadata"]["labels"].as_object().into_iter().flatten().filter_map(|(k2, v2)| Some((k2, v2.as_str()?))) {
                let d = if k2 == k { distance(v2, v) } else if v2 == v { distance(k2, k) } else { continue };
                if (1..=2).contains(&d) && best.as_ref().map(|b| d < b.0).unwrap_or(true) {
                    best = Some((d, k2.clone(), v2.to_string()));
                }
            }
        }
        if let Some((_, k2, v2)) = best {
            let n = pods.iter().filter(|p| p["metadata"]["labels"][&k2].as_str() == Some(&v2)).count();
            return Some(format!("Did you mean {k2}={v2} ({})?", many(n as i64, "pod")));
        }
    }
    None
}

/// Does an egress rule let port 53 through, to anyone?
fn lets_dns(rule: &Value) -> bool {
    match rule["ports"].as_array().filter(|a| !a.is_empty()) {
        None => true,
        Some(l) => l.iter().any(|p| match (&p["port"], p["endPort"].as_i64()) {
            (Value::Null, _) => true,
            (Value::Number(n), e) => n.as_i64().map(|n| n <= 53 && 53 <= e.unwrap_or(n)).unwrap_or(false),
            // A port by name: DNS when its name says so.
            (Value::String(n), _) => n.to_lowercase().contains("dns"),
            _ => false,
        }),
    }
}

/// One thing to look at: how much to mind, what, and more about it.
pub(super) type Finding = (Tone, String, String);

/// What stands out in a namespace's policies. `pods` are the running pods of the namespace.
pub(super) fn findings(policies: &[&Value], pods: &[&Value], g: &[Group]) -> Vec<Finding> {
    let mut out: Vec<Finding> = vec![];
    if policies.is_empty() {
        if !g.is_empty() {
            out.push((Tone::Warning, "No network policies in this namespace".into(), "Every pod here may reach every other and be reached from anywhere, unless an admin policy or the network itself says otherwise.".into()));
        }
        return out;
    }
    let about = |g: &Group, inward: bool| -> Vec<&Value> { policies.iter().filter(|p| policy_on(p, inward) && g.labels.iter().any(|l| selects(p, l))).copied().collect() };
    for x in g {
        let (i, e) = (about(x, true), about(x, false));
        if i.is_empty() && e.is_empty() {
            out.push((Tone::Warning, format!("{} has no network policy", x.name), format!("Everything may reach it and it may reach everything. {}.", many(x.pods as i64, "pod"))));
        } else if !e.is_empty() && !e.iter().any(|p| p["spec"]["egress"].as_array().into_iter().flatten().any(lets_dns)) {
            out.push((Tone::Warning, format!("{} can't look up names", x.name), format!("What it may send is limited by {}, and no rule lets port 53 (DNS) through.", e.iter().map(|p| name_of(p)).collect::<Vec<_>>().join(", "))));
        }
    }
    for p in policies {
        let sel = &p["spec"]["podSelector"];
        if !pods.iter().any(|x| selects(p, &x["metadata"]["labels"])) {
            let hint = near(sel, pods);
            out.push((if hint.is_some() { Tone::Warning } else { Tone::Normal }, format!("{} selects no pod right now", name_of(p)), format!("No pod here has {}.{}", selector_words(sel), hint.map(|h| format!(" {h}")).unwrap_or_default())));
        }
        for (inward, key, side, word) in [(true, "ingress", "from", "from"), (false, "egress", "to", "to")] {
            if !policy_on(p, inward) {
                continue;
            }
            // Only peers in this namespace: the pods of others may not be readable.
            for x in p["spec"][key].as_array().into_iter().flatten().flat_map(|r| r[side].as_array().into_iter().flatten()).filter(|x| x["namespaceSelector"].is_null() && x["ipBlock"].is_null()) {
                let s = &x["podSelector"];
                let w = selector_words(s);
                if w.is_empty() || pods.iter().any(|q| selector_matches(s, &q["metadata"]["labels"])) {
                    continue;
                }
                let hint = near(s, pods);
                let f = (if hint.is_some() { Tone::Warning } else { Tone::Normal }, format!("{} allows {word} a label no pod has right now", name_of(p)), format!("Pods with {w}: none here.{}", hint.map(|h| format!(" {h}")).unwrap_or_default()));
                if !out.contains(&f) {
                    out.push(f);
                }
            }
        }
    }
    out.sort_by_key(|f| match f.0 { Tone::Danger => 0, Tone::Warning => 1, _ => 2 });
    out
}

/// Rules about other namespaces and about addresses: these don't fit a grid of one namespace.
pub(super) fn beyond(policies: &[&Value]) -> Vec<String> {
    let mut out = vec![];
    for p in policies {
        for inward in [true, false] {
            for (who, ports) in policy_words(p, inward).unwrap_or_default() {
                if who.starts_with("addresses") || (who.contains("namespace") && !who.contains("in this namespace")) {
                    let l = format!("{}: {} {who}, {ports}", name_of(p), if inward { "in from" } else { "out to" });
                    if !out.contains(&l) {
                        out.push(l);
                    }
                }
            }
        }
    }
    out
}

/// A namespace's page as it was worked out last.
pub(super) struct Page {
    ctx: String,
    ns: String,
    groups: Vec<Group>,
    /// Workloads that the filter or the limit left out.
    more: usize,
    cells: Vec<Vec<Cell>>,
    findings: Vec<Finding>,
    beyond: Vec<String>,
    notes: Vec<String>,
    policies: usize,
}

/// The page, what it was last checked against (the lists' versions) and a mark of what it was made from.
pub(super) type Kept = Option<(String, u64, std::rc::Rc<Page>)>;

impl KubedogApp {
    /// What the grid needs besides the lists: the admin policies and the cluster's network.
    pub(super) fn refresh_netpol(&mut self, force: bool) {
        if self.view != View::Resource(Kind::NetworkPolicies) || !self.prefs.netpol_grid || self.demo {
            return;
        }
        self.sync_crds();
        for k in [netlab::NETS, ANP, BANP, CILIUM, CILIUM_ALL, CALICO, CALICO_ALL, ISTIO] {
            self.read_custom(k, 60, force);
        }
    }

    /// How many pods a policy is about, for the list. Not read or refused is said, never "no pods".
    pub(super) fn netpol_applies(&self, ctx: &str, ns: &str, name: &str) -> (Tone, String) {
        let Some(pods) = self.refs(ctx, Kind::Pods, ns) else { return (Tone::Muted, self.missing(ctx, Kind::Pods).unwrap_or_else(|| "not known".into())) };
        let Some(p) = self.lists.get(&Self::list_key(ctx, Kind::NetworkPolicies)).and_then(|l| l.items.iter().find(|o| name_of(o) == name && ns_of(o) == ns)) else { return (Tone::Muted, "not known".into()) };
        let live: Vec<&&Value> = pods.iter().filter(|x| !matches!(x["status"]["phase"].as_str(), Some("Succeeded" | "Failed"))).collect();
        let n = live.iter().filter(|x| selects(p, &x["metadata"]["labels"])).count();
        let whole = p["spec"]["podSelector"].as_object().map(|m| m.is_empty()).unwrap_or(true);
        match n {
            0 => (Tone::Warning, "no pod right now".into()),
            n if whole => (Tone::Normal, format!("all {}", many(n as i64, "pod"))),
            n => (Tone::Normal, many(n as i64, "pod")),
        }
    }

    /// List or the grid, above the network policies.
    pub(super) fn netpol_switch(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            for (word, on) in [("List", false), ("Who may talk to whom", true)] {
                if button(ui, word, self.prefs.netpol_grid == on, false) && self.prefs.netpol_grid != on {
                    self.prefs.netpol_grid = on;
                    self.save();
                }
            }
            ui.label(RichText::new(if self.prefs.netpol_grid { "all policies of a namespace, read together" } else { "" }).size(z(12.0)).color(TEXT_PLACEHOLDER()));
        });
        ui.add_space(6.0);
    }

    /// The namespaces the grid can be of: those with policies or pods, in the clusters and namespaces shown.
    fn netpol_places(&self) -> Vec<(String, String)> {
        let mut v: Vec<(String, String)> = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            for k in [Kind::NetworkPolicies, Kind::Pods] {
                for o in self.lists.get(&Self::list_key(c, k)).map(|l| l.items.as_slice()).unwrap_or(&[]) {
                    let e = (c.clone(), ns_of(o).to_string());
                    if self.ns_ok(&e.1) && !v.contains(&e) {
                        v.push(e);
                    }
                }
            }
        }
        // Namespaces with policies first: that's where there's something to see.
        let has = |e: &(String, String)| self.lists.get(&Self::list_key(&e.0, Kind::NetworkPolicies)).map(|l| l.items.iter().any(|o| ns_of(o) == e.1)).unwrap_or(false);
        v.sort_by_key(|e| (!has(e), e.0.clone(), e.1.clone()));
        v
    }

    fn netpol_build(&self, ctx: &str, ns: &str) -> Page {
        let policies = self.refs(ctx, Kind::NetworkPolicies, ns).unwrap_or_default();
        let pods = self.refs(ctx, Kind::Pods, ns).unwrap_or_default();
        let live: Vec<&Value> = pods.iter().filter(|x| !matches!(x["status"]["phase"].as_str(), Some("Succeeded" | "Failed"))).copied().collect();
        let all = groups(&live, &policies);
        let q = self.search.to_lowercase();
        let mut shown: Vec<Group> = all.iter().filter(|g| q.is_empty() || g.name.to_lowercase().contains(&q)).cloned().collect();
        let more = all.len() - shown.len().min(MOST);
        shown.truncate(MOST);
        let ns_labels = self.refs(ctx, Kind::Namespaces, "").and_then(|l| l.into_iter().find(|o| name_of(o) == ns).map(|o| o["metadata"]["labels"].clone()));
        let mut notes = vec![];
        // Admin policies go before network policies. Where they can't be seen (a limited account, mostly), the grid
        // would say "not known" everywhere: it shows what the network policies say, and says so.
        let (adm, base) = (self.kind_known(ctx, ANP), self.kind_known(ctx, BANP));
        if let Some(e) = adm.as_ref().err().or(base.as_ref().err()) {
            notes.push(if e == netlab::READING { "Admin policies are still being read: this is only what the network policies say.".into() } else { format!("Admin policies go before network policies, and {e}: this is only what the network policies say.") });
        }
        let w = World { ns, policies: &policies, adm: Ok(adm.unwrap_or(&[])), base: Ok(base.unwrap_or(&[])), ns_labels };
        let net = self.net_name(ctx);
        match netlab::keeps_policies(net.as_deref()) {
            Some(false) => notes.push(format!("{} doesn't keep to network policies: this is what they say, not what happens.", net.as_deref().unwrap_or("This network"))),
            None => notes.push("Whether this cluster's network keeps to network policies isn't known: this is what they say.".into()),
            _ => {}
        }
        if w.ns_labels.is_none() {
            notes.push("The namespace's labels can't be read: where a rule names namespaces by label, it says \"depends\".".into());
        }
        for (key, what, all_ns) in [(CILIUM, "Cilium policies", false), (CILIUM_ALL, "Cilium cluster policies", true), (CALICO, "Calico policies", false), (CALICO_ALL, "Calico global policies", true), (ISTIO, "Istio authorization policies", false)] {
            match self.kind_known(ctx, key) {
                Ok(l) => {
                    let n = l.iter().filter(|x| all_ns || ns_of(x) == ns || (key == ISTIO && ns_of(x) == "istio-system")).count();
                    if n > 0 {
                        notes.push(format!("{n} {what} may change this; they aren't looked at here."));
                    }
                }
                Err(e) if e.contains("which kinds") => {}
                Err(e) if e == netlab::READING => {}
                Err(e) => notes.push(format!("{what}: {e}.")),
            }
        }
        if self.kind_known(ctx, CILIUM).is_err_and(|e| e.contains("which kinds")) {
            notes.push("Whether the network has policies of its own kind (Cilium, Calico, Istio) can't be seen with your account either.".into());
        }
        Page { ctx: ctx.into(), ns: ns.into(), cells: grid(&w, &shown), findings: findings(&policies, &live, &all), beyond: beyond(&policies), groups: shown, more, notes, policies: policies.len() }
    }

    fn netpol_kept(&mut self, ctx: &str, ns: &str) -> std::rc::Rc<Page> {
        let gens: Vec<u64> = [Kind::NetworkPolicies, Kind::Pods, Kind::Namespaces, Kind::DaemonSets, Kind::CustomResourceDefinitions].iter().map(|k| self.lists.get(&Self::list_key(ctx, *k)).map(|l| l.gen + l.fetched.is_some() as u64 * 7 + l.error.is_some() as u64 * 13).unwrap_or(0)).collect();
        // The admin policies and the network's own come from lists of their own: how many there are, or why not.
        let own: Vec<String> = [ANP, BANP, CILIUM, CILIUM_ALL, CALICO, CALICO_ALL, ISTIO, netlab::NETS].iter().map(|k| match self.kind_known(ctx, k) { Ok(l) => format!("{}:{}", l.len(), l.iter().map(|o| o["metadata"]["resourceVersion"].as_str().unwrap_or("")).collect::<Vec<_>>().join(",")), Err(e) => e }).collect();
        let key = format!("{ctx}|{ns}|{}|{gens:?}|{own:?}", self.search);
        if let Some((k, _, v)) = &self.netpol_kept {
            if *k == key {
                return v.clone();
            }
        }
        // A list that was read again mostly says the same: the grid is only worked out anew when what it's made
        // from changed (the policies, and of the pods their labels, ports and state).
        let mark = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            key.split('|').take(3).collect::<Vec<_>>().hash(&mut h);
            own.hash(&mut h);
            for p in self.refs(ctx, Kind::NetworkPolicies, ns).unwrap_or_default() {
                (name_of(p), p["spec"].to_string()).hash(&mut h);
            }
            for p in self.refs(ctx, Kind::Pods, ns).unwrap_or_default() {
                (name_of(p), p["metadata"]["labels"].to_string(), p["metadata"]["ownerReferences"].to_string(), p["status"]["phase"].as_str(), p["spec"]["hostNetwork"] == true).hash(&mut h);
                for c in p["spec"]["containers"].as_array().into_iter().flatten() {
                    c["ports"].to_string().hash(&mut h);
                }
            }
            self.refs(ctx, Kind::Namespaces, "").map(|l| l.into_iter().find(|o| name_of(o) == ns).map(|o| o["metadata"]["labels"].to_string())).hash(&mut h);
            self.net_name(ctx).hash(&mut h);
            [Kind::NetworkPolicies, Kind::Pods].map(|k| self.missing(ctx, k)).hash(&mut h);
            h.finish()
        };
        let page = match self.netpol_kept.take() {
            Some((_, m, v)) if m == mark => v,
            _ => std::rc::Rc::new(self.netpol_build(ctx, ns)),
        };
        self.netpol_kept = Some((key, mark, page.clone()));
        page
    }

    /// Who may talk to whom, in one namespace.
    pub(super) fn netpol_page(&mut self, ui: &mut Ui) {
        let places = self.netpol_places();
        let at = self.netpol_at.clone().filter(|e| places.contains(e)).or_else(|| places.first().cloned());
        let Some((ctx, ns)) = at else {
            // Nothing to show: say why, never "none" while it isn't read.
            let why = self.active.iter().filter(|c| self.ctx_shown(c)).find_map(|c| self.missing(c, Kind::NetworkPolicies).or_else(|| self.missing(c, Kind::Pods))).unwrap_or_else(|| "No policies and no pods, in the namespaces that are shown.".into());
            said(ui, &why, TEXT_SUBTLE());
            return;
        };
        let many_ctx = self.active.len() > 1;
        let label = |e: &(String, String)| if many_ctx { format!("{} · {}", ctx_label(&e.0), e.1) } else { e.1.clone() };
        let mut pick = None;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Namespace").size(z(13.0)).color(TEXT_SUBTLE()));
            if places.len() > 1 {
                egui::ComboBox::from_id_salt("netpol-ns").selected_text(label(&(ctx.clone(), ns.clone()))).height(u(420.0)).show_ui(ui, |ui| {
                    for e in &places {
                        if ui.selectable_label(*e == (ctx.clone(), ns.clone()), label(e)).clicked() {
                            pick = Some(e.clone());
                        }
                    }
                });
            } else {
                ui.label(RichText::new(label(&(ctx.clone(), ns.clone()))).size(z(13.5)).color(TEXT_DEFAULT()));
            }
        });
        if let Some(e) = pick {
            self.netpol_at = Some(e);
            self.netpol_sel = None;
            return;
        }
        ui.add_space(6.0);
        // Not read, or refused: nothing is drawn from it.
        for k in [Kind::NetworkPolicies, Kind::Pods] {
            if let Some(why) = self.missing(&ctx, k) {
                said(ui, &format!("Who may talk to whom isn't known: {why}."), WARNING());
                return;
            }
        }
        let page = self.netpol_kept(&ctx, &ns);
        let mut open: Option<Selected> = None;
        let mut sel = self.netpol_sel.clone();
        self.page_scroll().show(ui, |ui| {
            // What to look at.
            card(ui, |ui| {
                panel(ui, "What to look at", "found by Kubedog's own rules, from the policies and the pods' labels");
                if page.findings.is_empty() {
                    said(ui, "Nothing stands out.", TEXT_SUBTLE());
                }
                for (t, head, more) in &page.findings {
                    ui.horizontal_wrapped(|ui| {
                        let col = if *t == Tone::Normal { TEXT_SUBTLE() } else { tone_color(*t) };
                        ui.label(RichText::new("●").size(z(11.0)).color(col));
                        ui.label(RichText::new(head).size(z(13.5)).strong().color(TEXT_DEFAULT()));
                        ui.label(RichText::new(more).size(z(13.0)).color(TEXT_MUTED()));
                    });
                }
            });
            ui.add_space(10.0);
            // The grid.
            card(ui, |ui| {
                panel(ui, "Who may talk to whom", &format!("{}, {} · from ↓ to →", many(page.groups.len() as i64, "workload"), many(page.policies as i64, "policy").replace("policys", "policies")));
                for n in &page.notes {
                    said(ui, n, WARNING());
                }
                if page.groups.is_empty() {
                    said(ui, if page.more > 0 { "No workload with this filter." } else { "No running pods in this namespace." }, TEXT_SUBTLE());
                    return;
                }
                let names: Vec<String> = page.groups.iter().map(|g| g.name.clone()).chain(["outside the cluster".to_string()]).collect();
                let (head, cw, ch, gap) = (u(190.0), u(84.0), u(26.0), u(3.0));
                egui::ScrollArea::horizontal().id_salt("netpol-grid").show(ui, |ui| {
                    let size = egui::vec2(head + (cw + gap) * names.len() as f32, (ch + gap) * (names.len() + 1) as f32);
                    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                    let p = ui.painter_at(r);
                    for (j, n) in names.iter().enumerate() {
                        let x = r.left() + head + (cw + gap) * j as f32;
                        label_at(ui, &p, egui::pos2(x + u(4.0), r.top() + ch / 2.0), if j + 1 == names.len() { "outside" } else { n }, 12.0, TEXT_SUBTLE(), cw - u(6.0));
                        ui.interact(egui::Rect::from_min_size(egui::pos2(x, r.top()), egui::vec2(cw, ch)), ui.id().with(("np-col", j)), Sense::hover()).on_hover_text(format!("to {n}"));
                    }
                    for (i, a) in names.iter().enumerate() {
                        let y = r.top() + (ch + gap) * (i + 1) as f32;
                        label_at(ui, &p, egui::pos2(r.left(), y + ch / 2.0), a, 13.0, TEXT_DEFAULT(), head - u(8.0));
                        let pods = page.groups.get(i).map(|g| format!("\n{}", many(g.pods as i64, "pod"))).unwrap_or_default();
                        ui.interact(egui::Rect::from_min_size(egui::pos2(r.left(), y), egui::vec2(head - gap, ch)), ui.id().with(("np-row", i)), Sense::hover()).on_hover_text(format!("from {a}{pods}"));
                        for (j, b) in names.iter().enumerate() {
                            if i + 1 == names.len() && j + 1 == names.len() {
                                continue;
                            }
                            let c = &page.cells[i][j];
                            let rect = egui::Rect::from_min_size(egui::pos2(r.left() + head + (cw + gap) * j as f32, y), egui::vec2(cw, ch));
                            let col = if c.verdict == Verdict::Unknown { TEXT_SUBTLE() } else { tone_color(c.verdict.tone()) };
                            p.rect_filled(rect, CornerRadius::same(5), col.gamma_multiply(0.16));
                            let here = sel.as_ref() == Some(&(a.clone(), b.clone()));
                            let resp = ui.interact(rect, ui.id().with(("np-cell", i, j)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                            if here || resp.hovered() {
                                p.rect_stroke(rect, CornerRadius::same(5), Stroke::new(if here { 2.0 } else { 1.0 }, PRIMARY()), egui::StrokeKind::Inside);
                            }
                            let g = p.layout_no_wrap(fit(ui, &c.verdict.word(), cw - u(6.0), z(12.0)), FontId::proportional(z(12.0)), col);
                            p.galley(rect.center() - g.size() / 2.0, g, col);
                            if resp.on_hover_text(format!("{a} → {b}: {}\nClick for why", c.verdict.words())).clicked() {
                                sel = if here { None } else { Some((a.clone(), b.clone())) };
                            }
                        }
                    }
                });
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    for (v, what) in [(Verdict::Any, "allowed (its ports)"), (Verdict::No, "not allowed"), (Verdict::Open, "open: no network policy is about it"), (Verdict::Unsure, "depends, or differs per pod"), (Verdict::Unknown, "not known")] {
                        pill(ui, what, if v == Verdict::Unknown { TEXT_SUBTLE() } else { tone_color(v.tone()) });
                    }
                });
                if page.more > 0 {
                    said(ui, &format!("{} more: type in the filter to see them.", many(page.more as i64, "workload")), TEXT_PLACEHOLDER());
                }
                said(ui, "Read from the policies and the pods' labels; nothing is sent to try it. \"Can A reach B\" in Network Lab follows one way step by step.", TEXT_PLACEHOLDER());
                // Why, for the cell that's clicked.
                if let Some((a, b)) = &sel {
                    let at = |n: &String| names.iter().position(|x| x == n);
                    if let (Some(i), Some(j)) = (at(a), at(b)) {
                        let c = &page.cells[i][j];
                        ui.add_space(8.0);
                        Frame::new().stroke(Stroke::new(1.0, BORDER_DEFAULT())).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(12, 10)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(format!("{a} → {b}: {}", c.verdict.words())).size(z(14.0)).strong().color(TEXT_DEFAULT()));
                            for (side, t) in [(format!("Out of {a}"), &c.out), (format!("Into {b}"), &c.inn)] {
                                if !t.is_empty() {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new(format!("{side}:")).size(z(13.0)).color(TEXT_SUBTLE()));
                                        ui.label(RichText::new(t).size(z(13.0)).color(TEXT_MUTED()));
                                    });
                                }
                            }
                            if let Verdict::Ports(l) = &c.verdict {
                                said(ui, &format!("Tried: the ports of its containers and the ports the policies name. The reasons are those for port {}.", l[0]), TEXT_PLACEHOLDER());
                            }
                            if !c.by.is_empty() {
                                ui.horizontal_wrapped(|ui| {
                                    for n in &c.by {
                                        if button(ui, &format!("Open policy {n}"), false, false) {
                                            open = Some(Selected { ctx: page.ctx.clone(), kind: Kind::NetworkPolicies, ns: page.ns.clone(), name: n.clone() });
                                        }
                                    }
                                });
                            }
                        });
                    }
                }
            });
            if !page.beyond.is_empty() {
                ui.add_space(10.0);
                card(ui, |ui| {
                    panel(ui, "Other namespaces and addresses", "rules that reach beyond this namespace; the grid shows them only as \"outside the cluster\"");
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for l in page.beyond.iter().take(60) {
                        let (r, _) = line(ui, u(24.0), false);
                        label_at(ui, ui.painter(), egui::pos2(r.left(), r.center().y), l, 13.0, TEXT_MUTED(), r.width());
                    }
                });
            }
        });
        self.netpol_sel = sel;
        if open.is_some() {
            self.pending_open = open;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pod(name: &str, app: &str, port: i64) -> Value {
        json!({"metadata": {"name": name, "namespace": "shop", "labels": {"app": app, "pod-template-hash": "abc12"}, "ownerReferences": [{"controller": true, "kind": "ReplicaSet", "name": format!("{app}-abc12")}]},
            "spec": {"containers": [{"ports": [{"name": "main", "containerPort": port}]}]}, "status": {"phase": "Running"}})
    }

    fn np(name: &str, spec: Value) -> Value {
        json!({"metadata": {"name": name, "namespace": "shop"}, "spec": spec})
    }

    fn shop() -> (Vec<Value>, Vec<Value>) {
        let pods = vec![pod("web-1", "web", 8080), pod("web-2", "web", 8080), pod("api-1", "api", 8080), pod("db-1", "db", 5432), pod("worker-1", "worker", 9000)];
        let policies = vec![
            np("db-only-api", json!({"podSelector": {"matchLabels": {"app": "db"}}, "ingress": [{"from": [{"podSelector": {"matchLabels": {"app": "api"}}}], "ports": [{"port": 5432}]}]})),
            np("api-egress", json!({"podSelector": {"matchLabels": {"app": "api"}}, "policyTypes": ["Egress"], "egress": [{"to": [{"podSelector": {"matchLabels": {"app": "db"}}}], "ports": [{"port": 5432}]}, {"ports": [{"port": 53, "protocol": "UDP"}]}]})),
            np("web-in", json!({"podSelector": {"matchLabels": {"app": "web"}}, "ingress": [{}]})),
            np("web-out", json!({"podSelector": {"matchLabels": {"app": "web"}}, "policyTypes": ["Egress"], "egress": [{"to": [{"podSelector": {"matchLabels": {"app": "api"}}}], "ports": [{"port": "main"}]}]})),
        ];
        (pods, policies)
    }

    fn world<'a>(policies: &'a [&'a Value]) -> World<'a> {
        World { ns: "shop", policies, adm: Ok(&[]), base: Ok(&[]), ns_labels: Some(json!({"kubernetes.io/metadata.name": "shop"})) }
    }

    #[test]
    fn pods_by_workload() {
        let (pods, _) = shop();
        let mut l: Vec<Value> = pods.clone();
        l.push(json!({"metadata": {"name": "done", "labels": {"app": "job"}}, "status": {"phase": "Succeeded"}}));
        l.push(json!({"metadata": {"name": "agent", "labels": {"app": "agent"}}, "spec": {"hostNetwork": true}}));
        l.push(json!({"metadata": {"name": "lonely"}, "spec": {}}));
        let g = groups(&l.iter().collect::<Vec<_>>(), &[]);
        assert_eq!(g.iter().map(|g| (g.name.as_str(), g.pods)).collect::<Vec<_>>(), vec![("api", 1), ("db", 1), ("lonely", 1), ("web", 2), ("worker", 1)]);
        // The template's hash isn't who a pod is: two pods of one workload are one set of labels.
        assert_eq!(g[3].labels, vec![json!({"app": "web"})]);
        assert_eq!(g[1].ports, vec![("main".to_string(), 5432, "TCP".to_string())]);
    }

    #[test]
    fn who_may_talk_to_whom() {
        let (pods, policies) = shop();
        let (pods, policies): (Vec<&Value>, Vec<&Value>) = (pods.iter().collect(), policies.iter().collect());
        let g = groups(&pods, &policies);
        let w = world(&policies);
        let cells = grid(&w, &g);
        let at = |a: &str, b: &str| {
            let i = |n: &str| g.iter().position(|x| x.name == n).unwrap_or(g.len());
            cells[i(a)][i(b)].verdict.clone()
        };
        // Both gates count: out of api (its egress policy) and into db (its ingress policy).
        assert_eq!(at("api", "db"), Verdict::Ports(vec!["5432".into()]));
        // db has no egress policy, but api isn't limited inward either: nothing is about it, so open.
        assert_eq!(at("db", "api"), Verdict::Open);
        // Into db only api may come.
        assert_eq!(at("worker", "db"), Verdict::No);
        assert_eq!(at("web", "db"), Verdict::No);
        // web may only send to api, on the port named "main" (8080 there).
        assert_eq!(at("web", "api"), Verdict::Ports(vec!["8080".into()]));
        assert_eq!(at("web", "worker"), Verdict::No);
        // Into web everything may; out of api only its DNS rule is for everyone, so that's the one port.
        assert_eq!(at("api", "web"), Verdict::Ports(vec!["53/UDP".into()]));
        assert_eq!(at("api", "worker"), Verdict::Ports(vec!["53/UDP".into()]));
        // worker has no egress policy and web lets everything in: allowed on every port, by a policy.
        assert_eq!(at("worker", "web"), Verdict::Any);
        // worker has no policy at all.
        assert_eq!(at("worker", "worker"), Verdict::Open);
        // Outside the cluster: api may only send DNS anywhere; nothing gets into db.
        assert_eq!(at("api", "outside"), Verdict::Ports(vec!["53/UDP".into()]));
        assert_eq!(at("outside", "db"), Verdict::No);
        assert_eq!(at("outside", "web"), Verdict::Any);
        assert_eq!(at("outside", "worker"), Verdict::Open);
        let c = &cells[g.iter().position(|x| x.name == "api").unwrap()][g.iter().position(|x| x.name == "db").unwrap()];
        assert!(c.out.contains("api-egress") && c.inn.contains("db-only-api"), "{c:?}");
        assert_eq!(c.by, vec!["api-egress".to_string(), "db-only-api".to_string()]);
    }

    /// The grid and the Network Lab's path must say the same about the same pair and port.
    #[test]
    fn the_same_as_the_path() {
        let (pods, policies) = shop();
        let (pods, policies): (Vec<&Value>, Vec<&Value>) = (pods.iter().collect(), policies.iter().collect());
        let g = groups(&pods, &policies);
        let w = world(&policies);
        let nsl = json!({"kubernetes.io/metadata.name": "shop"});
        for a in &g {
            for b in &g {
                let names: Vec<(String, i64)> = b.ports.iter().map(|p| (p.0.clone(), p.1)).collect();
                for n in [5432, 8080, 53, 9000, 1] {
                    let port = Port { n, proto: "TCP", names: &names };
                    let other = |x: &Group| Other { ns: "shop".into(), ns_labels: nsl.clone(), labels: x.labels[0].clone(), ip: None, pod: true, node: None };
                    let out = tiers(Ok(&[]), Some(&policies), Ok(&[]), false, (&nsl, &a.labels[0]), &other(b), &port).0;
                    let inn = tiers(Ok(&[]), Some(&policies), Ok(&[]), true, (&nsl, &b.labels[0]), &other(a), &port).0;
                    let want = if out == Say::No || inn == Say::No { Say::No } else if out == Say::Maybe || inn == Say::Maybe { Say::Maybe } else { Say::Yes };
                    assert_eq!(pair_on(&w, Some(&a.labels[0]), Some(&b.labels[0]), &names, n, "TCP").0, want, "{} → {} on {n}", a.name, b.name);
                }
            }
        }
    }

    #[test]
    fn not_known_is_never_fine() {
        let pods = [pod("web-1", "web", 8080), pod("db-1", "db", 5432)];
        let pods: Vec<&Value> = pods.iter().collect();
        let g = groups(&pods, &[]);
        // A rule that names namespaces by a label, and the namespace's labels can't be read: it depends.
        let p = [np("db-in", json!({"podSelector": {"matchLabels": {"app": "db"}}, "ingress": [{"from": [{"namespaceSelector": {"matchLabels": {"team": "shop"}}}]}]}))];
        let p: Vec<&Value> = p.iter().collect();
        let blind = World { ns: "shop", policies: &p, adm: Ok(&[]), base: Ok(&[]), ns_labels: None };
        assert_eq!(grid(&blind, &g)[1][0].verdict, Verdict::Unsure);
        let seen = World { ns_labels: Some(json!({"team": "shop"})), ..world(&p) };
        assert_eq!(grid(&seen, &g)[1][0].verdict, Verdict::Any);
        let other = World { ns_labels: Some(json!({"team": "lab"})), ..world(&p) };
        assert_eq!(grid(&other, &g)[1][0].verdict, Verdict::No);
        // Admin policies that can't be read go before everything: nothing is said to be allowed or open.
        let hidden = World { adm: Err("your account can't see adminnetworkpolicies".into()), ..world(&p) };
        let cells = grid(&hidden, &g);
        assert!(cells.iter().flatten().all(|c| !matches!(c.verdict, Verdict::Open | Verdict::Any | Verdict::Ports(_))), "{cells:?}");
        // An address range can't be told for a pod: it depends.
        let r = [np("db-in", json!({"podSelector": {"matchLabels": {"app": "db"}}, "ingress": [{"from": [{"ipBlock": {"cidr": "10.0.0.0/8"}}]}]}))];
        let r: Vec<&Value> = r.iter().collect();
        assert_eq!(grid(&world(&r), &g)[1][0].verdict, Verdict::Unsure);
        // Pods of one workload with different labels that the policies treat differently.
        let mut odd = pod("db-2", "db", 5432);
        odd["metadata"]["labels"]["role"] = json!("replica");
        let q = [np("replica-open", json!({"podSelector": {"matchLabels": {"role": "replica"}}, "ingress": [{}]})), np("db-closed", json!({"podSelector": {"matchLabels": {"app": "db"}}, "ingress": []}))];
        let q: Vec<&Value> = q.iter().collect();
        let both = [pod("web-1", "web", 8080), pod("db-1", "db", 5432), odd];
        let g2 = groups(&both.iter().collect::<Vec<_>>(), &q);
        assert_eq!(grid(&world(&q), &g2)[1][0].verdict, Verdict::Differs);
    }

    #[test]
    fn what_stands_out() {
        let (pods, mut policies) = shop();
        policies.push(np("cache-allow", json!({"podSelector": {"matchLabels": {"app": "wbe"}}, "ingress": [{"from": [{"podSelector": {"matchLabels": {"tier": "search"}}}, {"podSelector": {"matchLabels": {"app": "apii"}}}, {"namespaceSelector": {}, "podSelector": {"matchLabels": {"app": "nobody"}}}]}]})));
        let (pods, policies): (Vec<&Value>, Vec<&Value>) = (pods.iter().collect(), policies.iter().collect());
        let g = groups(&pods, &policies);
        let f = findings(&policies, &pods, &g);
        let heads: Vec<&str> = f.iter().map(|x| x.1.as_str()).collect();
        assert!(heads.contains(&"worker has no network policy"), "{heads:?}");
        // web's egress is limited and nothing lets 53 through; api has a rule for it.
        assert!(heads.contains(&"web can't look up names") && !heads.contains(&"api can't look up names"), "{heads:?}");
        let sel = f.iter().find(|x| x.1 == "cache-allow selects no pod right now").unwrap();
        assert_eq!((sel.0, sel.2.as_str()), (Tone::Warning, "No pod here has app=wbe. Did you mean app=web (2 pods)?"));
        let peers: Vec<&Finding> = f.iter().filter(|x| x.1 == "cache-allow allows from a label no pod has right now").collect();
        // The peer in other namespaces isn't judged; the one without a near label is said without a warning.
        assert_eq!(peers.len(), 2, "{f:?}");
        assert!(peers.iter().any(|x| x.0 == Tone::Normal && x.2 == "Pods with tier=search: none here."));
        assert!(peers.iter().any(|x| x.0 == Tone::Warning && x.2.ends_with("Did you mean app=api (1 pod)?")));
        // A separate policy that allows DNS counts.
        let more = [np("deny-out", json!({"podSelector": {}, "policyTypes": ["Egress"]})), np("allow-dns", json!({"podSelector": {}, "policyTypes": ["Egress"], "egress": [{"ports": [{"port": 53, "protocol": "UDP"}]}]}))];
        let f = findings(&more.iter().collect::<Vec<_>>(), &pods, &g);
        assert!(f.is_empty(), "{f:?}");
        let f = findings(&[&more[0]], &pods, &g);
        assert_eq!(f.len(), g.len());
        // No policies at all is one line, not one per workload.
        let f = findings(&[], &pods, &g);
        assert_eq!(f.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), vec!["No network policies in this namespace"]);
        assert!(findings(&[], &[], &[]).is_empty());
    }

    #[test]
    fn many_ports_and_named_labels() {
        // More ports in the namespace's policies than anyone would try one by one: the pair's own still count.
        let mut pods = vec![];
        let mut policies = vec![];
        for i in 0..40 {
            pods.push(pod(&format!("a{i}-1"), &format!("a{i}"), 9000 + i));
            policies.push(np(&format!("p{i}"), json!({"podSelector": {"matchLabels": {"app": format!("a{i}")}}, "ingress": [{"from": [{"podSelector": {"matchLabels": {"app": format!("a{}", (i + 1) % 40)}}}], "ports": [{"port": 9000 + i}]}]})));
        }
        let (pods, policies): (Vec<&Value>, Vec<&Value>) = (pods.iter().collect(), policies.iter().collect());
        let g = groups(&pods, &policies);
        let cells = grid(&world(&policies), &g);
        let at = |a: &str, b: &str| cells[g.iter().position(|x| x.name == a).unwrap()][g.iter().position(|x| x.name == b).unwrap()].verdict.clone();
        assert_eq!(at("a39", "a38"), Verdict::Ports(vec!["9038".into()]));
        assert_eq!(at("a1", "a0"), Verdict::Ports(vec!["9000".into()]));
        assert_eq!(at("a0", "a1"), Verdict::No);
        // Every UDP port, and nothing else.
        let u = [np("udp", json!({"podSelector": {}, "ingress": [{"ports": [{"protocol": "UDP"}]}]}))];
        let u: Vec<&Value> = u.iter().collect();
        let two = [pod("web-1", "web", 8080), pod("db-1", "db", 5432)];
        let two: Vec<&Value> = two.iter().collect();
        assert_eq!(grid(&world(&u), &groups(&two, &u))[1][0].verdict, Verdict::Ports(vec!["any/UDP".into()]));
        // A label that's dropped as "per pod" stays when a policy names it.
        let mut j = pod("job-1", "job", 8080);
        j["metadata"]["labels"]["job-name"] = json!("nightly");
        let by_job = [np("job-closed", json!({"podSelector": {"matchLabels": {"job-name": "nightly"}}, "ingress": []}))];
        let by_job: Vec<&Value> = by_job.iter().collect();
        let l = [j, pod("web-1", "web", 8080)];
        let l: Vec<&Value> = l.iter().collect();
        let g = groups(&l, &by_job);
        assert_eq!(grid(&world(&by_job), &g)[1][0].verdict, Verdict::No);
        assert!(findings(&by_job, &l, &g).iter().all(|f| !f.1.starts_with("job has no")));
        // More label sets in one workload than are looked at: it's said to differ, not guessed.
        let mut many: Vec<Value> = (0..8).map(|i| { let mut p = pod(&format!("web-{i}"), "web", 8080); p["metadata"]["labels"]["shard"] = json!(i.to_string()); p }).collect();
        many.push(pod("db-1", "db", 5432));
        let many: Vec<&Value> = many.iter().collect();
        assert_eq!(grid(&world(&u), &groups(&many, &u))[0][1].verdict, Verdict::Differs);
    }

    #[test]
    fn rules_beyond_the_namespace() {
        let p = [np("in", json!({"podSelector": {}, "ingress": [{"from": [{"namespaceSelector": {"matchLabels": {"team": "front"}}}, {"podSelector": {"matchLabels": {"app": "api"}}}]}], "egress": [{"to": [{"ipBlock": {"cidr": "192.0.2.0/24"}}], "ports": [{"port": 443}]}]}))];
        let l = beyond(&p.iter().collect::<Vec<_>>());
        assert_eq!(l.len(), 2, "{l:?}");
        assert!(l[0].starts_with("in: in from ") && l[0].contains("team=front"));
        assert_eq!(l[1], "in: out to addresses 192.0.2.0/24, port 443");
    }

    #[test]
    fn near_misses() {
        assert_eq!((distance("cache", "cahce"), distance("web", "web"), distance("api", "apii"), distance("db", "cache")), (2, 0, 1, 5));
    }
}
