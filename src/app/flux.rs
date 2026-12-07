//! Flux as a chain: its sources, then Kustomizations and Helm releases in the order they wait for each other;
//! where a deploy stopped, how much waits behind it, and the revision that runs next to the one that was tried.

use super::face::{many, Face, Side};
use super::ops::{ago, table, text, Item};
use super::podxray::Go;
use super::*;

pub(super) const KS: &str = "kustomizations.kustomize.toolkit.fluxcd.io";
pub(super) const HR: &str = "helmreleases.helm.toolkit.fluxcd.io";

/// Flux's kinds of the chain: their name in `kind:` and the key their list is kept under, sources first.
pub(super) const KINDS: [(&str, &str); 7] = [
    ("GitRepository", "gitrepositories.source.toolkit.fluxcd.io"),
    ("OCIRepository", "ocirepositories.source.toolkit.fluxcd.io"),
    ("Bucket", "buckets.source.toolkit.fluxcd.io"),
    ("HelmRepository", "helmrepositories.source.toolkit.fluxcd.io"),
    ("HelmChart", "helmcharts.source.toolkit.fluxcd.io"),
    ("Kustomization", KS),
    ("HelmRelease", HR),
];

fn kind_rank(kind: &str) -> usize {
    KINDS.iter().position(|k| k.0 == kind).unwrap_or(KINDS.len())
}

/// "GitRepository" → "GitRepositories", "HelmRelease" → "HelmReleases".
pub(super) fn plural(kind: &str) -> String {
    match kind.strip_suffix('y') {
        Some(stem) => format!("{stem}ies"),
        None => format!("{kind}s"),
    }
}

/// How one of them is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum St {
    Ready,
    Failed,
    /// Waits for what it depends on.
    Waiting,
    /// Being reconciled now.
    Working,
    Suspended,
    /// No status yet.
    Unknown,
}

impl St {
    pub(super) fn word(self) -> &'static str {
        match self {
            St::Ready => "Ready",
            St::Failed => "Failed",
            St::Waiting => "Waiting",
            St::Working => "In progress",
            St::Suspended => "Suspended",
            St::Unknown => "Not known",
        }
    }
    fn tone(self) -> Tone {
        match self {
            St::Ready => Tone::Success,
            St::Failed => Tone::Danger,
            St::Waiting => Tone::Warning,
            St::Working => Tone::Info,
            St::Suspended | St::Unknown => Tone::Muted,
        }
    }
}

/// Why one waits for another.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Need {
    /// Its source (a repository, a bucket, a chart).
    Source,
    /// Its `dependsOn`.
    DependsOn,
    /// The Kustomization that applies it.
    AppliedBy,
}

/// (kind, namespace, name).
pub(super) type Id = (String, String, String);

pub(super) struct Node {
    pub id: Id,
    pub st: St,
    pub why: String,
    /// The revision that runs, and the one last tried when it's another.
    pub applied: String,
    pub tried: String,
    pub since: Option<i64>,
    pub needs: Vec<(Need, Id)>,
}

/// "main@sha1:<40 hex>" → "main@0123abcd"; "sha256:<hex>" → its first 12; "1.2.3@sha256:…" → "1.2.3".
pub(super) fn short_rev(r: &str) -> String {
    let r = r.trim();
    if let Some((name, digest)) = r.split_once('@') {
        if digest.starts_with("sha256:") && !name.contains('/') && name.chars().next().map(|c| c.is_ascii_digit() || c == 'v').unwrap_or(false) {
            return name.to_string();
        }
        return format!("{name}@{}", short_rev(digest));
    }
    if let Some((algo, hex)) = r.split_once(':') {
        if matches!(algo, "sha1" | "sha256" | "sha384" | "sha512" | "blake3") {
            return hex.chars().take(if algo == "sha1" { 8 } else { 12 }).collect();
        }
    }
    if r.len() == 40 && r.bytes().all(|b| b.is_ascii_hexdigit()) {
        return r[..8].to_string();
    }
    r.to_string()
}

fn cond<'a>(o: &'a Value, t: &str) -> Option<&'a Value> {
    o["status"]["conditions"].as_array()?.iter().find(|c| c["type"] == t)
}

/// One object of Flux, as the chain needs it.
pub(super) fn node_of(kind: &str, o: &Value) -> Node {
    let ns = o["metadata"]["namespace"].as_str().unwrap_or("").to_string();
    let name = o["metadata"]["name"].as_str().unwrap_or("").to_string();
    let (spec, st) = (&o["spec"], &o["status"]);
    let ready = cond(o, "Ready");
    let stalled = cond(o, "Stalled").map(|c| c["status"] == "True").unwrap_or(false);
    let state = if spec["suspend"] == true {
        St::Suspended
    } else if stalled {
        St::Failed
    } else {
        match ready.map(|c| (c["status"].as_str().unwrap_or(""), c["reason"].as_str().unwrap_or(""))) {
            None => St::Unknown,
            Some(("True", _)) => St::Ready,
            Some((_, "DependencyNotReady")) => St::Waiting,
            Some(("False", "Progressing" | "ProgressingWithRetry")) | Some(("Unknown", _)) => St::Working,
            Some(("False", _)) => St::Failed,
            Some(_) => St::Unknown,
        }
    };
    let msg = |c: Option<&Value>| c.and_then(|c| c["message"].as_str()).map(|m| truncate(m.trim(), 300)).unwrap_or_default();
    let why = if stalled { msg(cond(o, "Stalled")) } else { msg(ready) };
    let (mut applied, mut tried) = (text(&st["lastAppliedRevision"]), text(&st["lastAttemptedRevision"]));
    if kind == "HelmRelease" && applied.is_empty() {
        // Helm releases of v2 keep their history instead: the newest that was deployed runs.
        let h = st["history"].as_array().map(|a| a.as_slice()).unwrap_or(&[]);
        applied = h.iter().find(|e| e["status"] == "deployed" || e["status"] == "superseded").map(|e| text(&e["chartVersion"])).unwrap_or_default();
        if tried.is_empty() {
            tried = h.first().map(|e| text(&e["chartVersion"])).unwrap_or_default();
        }
    }
    if applied.is_empty() {
        applied = text(&st["artifact"]["revision"]);
    }
    let (applied, tried) = (short_rev(&applied), short_rev(&tried));
    let tried = if tried == applied { String::new() } else { tried };
    let mut needs = vec![];
    let id = |k: &str, n: &Value, name: &Value| -> Id { (k.to_string(), n.as_str().filter(|s| !s.is_empty()).unwrap_or(&ns).to_string(), text(name)) };
    match kind {
        "Kustomization" | "HelmRelease" => {
            if kind == "Kustomization" {
                let r = &spec["sourceRef"];
                if r["name"].is_string() {
                    needs.push((Need::Source, id(r["kind"].as_str().unwrap_or("GitRepository"), &r["namespace"], &r["name"])));
                }
            } else if spec["chartRef"]["name"].is_string() {
                let r = &spec["chartRef"];
                needs.push((Need::Source, id(r["kind"].as_str().unwrap_or("OCIRepository"), &r["namespace"], &r["name"])));
            } else if let Some((cns, cname)) = st["helmChart"].as_str().and_then(|s| s.split_once('/')) {
                needs.push((Need::Source, ("HelmChart".into(), cns.into(), cname.into())));
            } else {
                let r = &spec["chart"]["spec"]["sourceRef"];
                if r["name"].is_string() {
                    needs.push((Need::Source, id(r["kind"].as_str().unwrap_or("HelmRepository"), &r["namespace"], &r["name"])));
                }
            }
            for d in spec["dependsOn"].as_array().into_iter().flatten() {
                if d["name"].is_string() {
                    needs.push((Need::DependsOn, id(d["kind"].as_str().unwrap_or(kind), &d["namespace"], &d["name"])));
                }
            }
            let l = &o["metadata"]["labels"];
            if let (Some(n), Some(s)) = (l["kustomize.toolkit.fluxcd.io/name"].as_str(), l["kustomize.toolkit.fluxcd.io/namespace"].as_str()) {
                let by: Id = ("Kustomization".into(), s.into(), n.into());
                if by != (kind.to_string(), ns.clone(), name.clone()) {
                    needs.push((Need::AppliedBy, by));
                }
            }
        }
        "HelmChart" => {
            let r = &spec["sourceRef"];
            if r["name"].is_string() {
                needs.push((Need::Source, id(r["kind"].as_str().unwrap_or("HelmRepository"), &Value::Null, &r["name"])));
            }
        }
        _ => {}
    }
    Node { id: (kind.to_string(), ns, name), st: state, why, applied, tried, since: ready.and_then(|c| pod::time_of(&c["lastTransitionTime"])), needs }
}

/// A need that isn't among what was read: whether it could have been seen (then it isn't there).
pub(super) struct Missing {
    pub need: Need,
    pub id: Id,
    pub seen: bool,
}

/// The objects in order, and where the chain stopped.
pub(super) struct Chain {
    /// Step in the chain, from 0 (what waits for nothing).
    pub depth: Vec<usize>,
    /// Indices, in the order of the chain.
    pub order: Vec<usize>,
    /// In a loop of `dependsOn`, which Flux never gets out of.
    pub looped: Vec<bool>,
    pub missing: Vec<Vec<Missing>>,
    /// Where it stopped, with what waits behind each (every one that waits for it, directly or not).
    pub stops: Vec<(usize, Vec<usize>)>,
}

impl Chain {
    pub(super) fn broken(&self, i: usize, nodes: &[Node]) -> bool {
        matches!(nodes[i].st, St::Failed | St::Suspended) || self.looped[i] || self.lacks(i).is_some()
    }

    /// What it needs that isn't there, where it could have been seen. The Kustomization that applied it being gone
    /// doesn't count: what it applied stays.
    pub(super) fn lacks(&self, i: usize) -> Option<&Missing> {
        self.missing[i].iter().find(|m| m.seen && m.need != Need::AppliedBy)
    }
}

/// Works out the chain. `seen(kind, namespace)`: whether that kind in that namespace was read, so that what isn't
/// among them is really not there.
pub(super) fn chain(nodes: &[Node], seen: &dyn Fn(&str, &str) -> bool) -> Chain {
    let n = nodes.len();
    let at: HashMap<&Id, usize> = nodes.iter().enumerate().map(|(i, x)| (&x.id, i)).collect();
    let mut up: Vec<Vec<(Need, usize)>> = vec![vec![]; n];
    let mut down: Vec<Vec<usize>> = vec![vec![]; n];
    let mut missing: Vec<Vec<Missing>> = (0..n).map(|_| vec![]).collect();
    for (i, x) in nodes.iter().enumerate() {
        for (need, id) in &x.needs {
            match at.get(id) {
                Some(&j) if j != i => {
                    if !up[i].iter().any(|u| u.1 == j) {
                        up[i].push((*need, j));
                        down[j].push(i);
                    }
                }
                Some(_) => {}
                None => missing[i].push(Missing { need: *need, id: id.clone(), seen: seen(&id.0, &id.1) }),
            }
        }
    }
    // Steps: one more than the furthest of what it waits for; a loop is cut where it's met.
    fn depth_of(i: usize, up: &[Vec<(Need, usize)>], memo: &mut [Option<usize>], on: &mut [bool]) -> usize {
        if let Some(d) = memo[i] {
            return d;
        }
        if on[i] {
            return 0;
        }
        on[i] = true;
        let d = up[i].iter().map(|u| depth_of(u.1, up, memo, on) + 1).max().unwrap_or(0);
        on[i] = false;
        memo[i] = Some(d);
        d
    }
    let mut memo = vec![None; n];
    let mut on = vec![false; n];
    let depth: Vec<usize> = (0..n).map(|i| depth_of(i, &up, &mut memo, &mut on)).collect();
    // Loops of dependsOn: one that comes back to itself.
    let looped: Vec<bool> = (0..n)
        .map(|i| {
            let mut seen_ = vec![false; n];
            let mut stack: Vec<usize> = up[i].iter().filter(|u| u.0 == Need::DependsOn).map(|u| u.1).collect();
            while let Some(j) = stack.pop() {
                if j == i {
                    return true;
                }
                if !std::mem::replace(&mut seen_[j], true) {
                    stack.extend(up[j].iter().filter(|u| u.0 == Need::DependsOn).map(|u| u.1));
                }
            }
            false
        })
        .collect();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| (depth[a], kind_rank(&nodes[a].id.0), &nodes[a].id.1, &nodes[a].id.2).cmp(&(depth[b], kind_rank(&nodes[b].id.0), &nodes[b].id.1, &nodes[b].id.2)));
    let mut c = Chain { depth, order, looped, missing, stops: vec![] };
    let behind = |i: usize| -> Vec<usize> {
        let mut seen_ = vec![false; n];
        seen_[i] = true;
        let mut out = vec![];
        let mut stack = down[i].clone();
        while let Some(j) = stack.pop() {
            if !std::mem::replace(&mut seen_[j], true) {
                out.push(j);
                stack.extend(down[j].iter().copied());
            }
        }
        out.sort_by_key(|j| c.order.iter().position(|o| o == j));
        out
    };
    // Broken, with nothing broken before it.
    let broken: Vec<bool> = (0..n).map(|i| c.broken(i, nodes)).collect();
    let before_broken = |i: usize| -> bool {
        let mut seen_ = vec![false; n];
        seen_[i] = true;
        let mut stack: Vec<usize> = up[i].iter().map(|u| u.1).collect();
        while let Some(j) = stack.pop() {
            if broken[j] {
                return true;
            }
            if !std::mem::replace(&mut seen_[j], true) {
                stack.extend(up[j].iter().map(|u| u.1));
            }
        }
        false
    };
    let mut stops: Vec<(usize, Vec<usize>)> = c.order.iter().copied().filter(|&i| broken[i] && !before_broken(i)).map(|i| (i, behind(i))).collect();
    // A loop has no first: its first in the order stands for it.
    for &i in &c.order {
        if broken[i] && !stops.iter().any(|s| s.0 == i || s.1.contains(&i)) {
            stops.push((i, behind(i)));
        }
    }
    c.stops = stops;
    c
}

/// "Kustomization shop/apps".
pub(super) fn id_name(id: &Id) -> String {
    if id.1.is_empty() { format!("{} {}", id.0, id.2) } else { format!("{} {}/{}", id.0, id.1, id.2) }
}

/// Why one is where it is, in words: what it needs that isn't there first.
pub(super) fn why_of(c: &Chain, nodes: &[Node], i: usize) -> String {
    if let Some(m) = c.lacks(i) {
        return match m.need {
            Need::Source => format!("its source {} isn't there", id_name(&m.id)),
            _ => format!("depends on {}, which isn't there", id_name(&m.id)),
        };
    }
    if c.looped[i] {
        return "its dependsOn comes back to itself: Flux waits for ever".into();
    }
    if nodes[i].st == St::Suspended {
        return "suspended: Flux doesn't apply it until it's resumed".into();
    }
    if nodes[i].why.is_empty() {
        if let Some(m) = c.missing[i].iter().find(|m| !m.seen && m.need != Need::AppliedBy) {
            return format!("waits for {}, which Kubedog can't see", id_name(&m.id));
        }
    }
    nodes[i].why.clone()
}

/// The sentence above the page: (tone, words).
pub(super) fn headline(stops: &[(&Node, usize, bool)], states: &[St]) -> (Tone, String) {
    let n = states.len();
    let count = |s: St| states.iter().filter(|x| **x == s).count();
    let hard = stops.iter().any(|s| s.2);
    match stops {
        [] if n == 0 => (Tone::Muted, "No Flux objects here".into()),
        [] if count(St::Working) + count(St::Waiting) > 0 => (Tone::Info, format!("{} being applied", many((count(St::Working) + count(St::Waiting)) as i64, "object"))),
        [] if count(St::Ready) == 0 => (Tone::Muted, format!("{} not reconciled yet", many(n as i64, "object"))),
        [] if count(St::Unknown) > 0 => (Tone::Success, format!("{} of {n} ready, the rest not reconciled yet", count(St::Ready))),
        [] => (Tone::Success, format!("All {n} ready")),
        [(x, behind, _)] => (
            if hard { Tone::Danger } else { Tone::Warning },
            format!("Stopped at {}{}", id_name(&x.id), match behind { 0 => String::new(), 1 => ": 1 waits behind it".into(), b => format!(": {b} wait behind it") }),
        ),
        s => (if hard { Tone::Danger } else { Tone::Warning }, format!("Stopped in {} places", s.len())),
    }
}

impl KubedogApp {
    /// Whether this kind in this namespace was read in a cluster (or the cluster doesn't have the kind at all).
    fn flux_seen(&self, ctx: &str, kind: &str, ns: &str, limits: &HashMap<String, Vec<String>>) -> bool {
        let Some(key) = KINDS.iter().find(|k| k.0 == kind).map(|k| k.1) else { return false };
        let crds = self.lists.get(&Self::list_key(ctx, Kind::CustomResourceDefinitions));
        let installed = crds.map(|l| l.items.iter().any(|o| o["metadata"]["name"].as_str() == Some(key)));
        match self.crd_index(key).and_then(|i| self.lists.get(&Self::custom_list_key(ctx, &self.crds[i as usize]))) {
            Some(l) if l.fetched.is_some() && l.error.is_none() => limits.get(ctx).map(|v| v.iter().any(|n| n == ns)).unwrap_or(true),
            Some(_) => false,
            // Not read: known not there only when the cluster's kinds were read and it isn't among them.
            None => crds.map(|l| l.fetched.is_some()).unwrap_or(false) && installed == Some(false),
        }
    }

    pub(super) fn flux_page(&mut self, ui: &mut Ui, op: &powers::Op) -> Option<Go> {
        let mut go = None;
        let now = kube::now_secs();
        let limits = self.limits();
        // Per cluster: its objects and their chain.
        let mut all: Vec<(String, Vec<Node>, Chain)> = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            let nodes: Vec<Node> = KINDS.iter().flat_map(|(kind, key)| self.op_all(c, key).iter().map(|o| node_of(kind, o))).collect();
            let ch = chain(&nodes, &|k, ns| self.flux_seen(c, k, ns, &limits));
            all.push((c.clone(), nodes, ch));
        }
        let several = self.active.len() > 1;
        let label = |c: &str, id: &Id| if several { format!("{} · {}", ctx_label(c), id_name(id)) } else { id_name(id) };
        let shown = |id: &Id| id.1.is_empty() || self.ns_ok(&id.1);
        let go_of = |c: &str, id: &Id| -> Option<Go> {
            let key = KINDS.iter().find(|k| k.0 == id.0)?.1;
            let idx = self.crd_index(key)?;
            Some(Go::Custom(crds::CustomSel { ctx: c.into(), idx, ns: id.1.clone(), name: id.2.clone() }))
        };
        // The sentence.
        let mut heads: Vec<(&Node, usize, bool)> = vec![];
        let mut states: Vec<St> = vec![];
        let mut kinds: Vec<(&str, usize)> = vec![];
        for (_, nodes, ch) in &all {
            for (i, b) in &ch.stops {
                if shown(&nodes[*i].id) || b.iter().any(|j| shown(&nodes[*j].id)) {
                    heads.push((&nodes[*i], b.len(), nodes[*i].st != St::Suspended || ch.looped[*i] || ch.lacks(*i).is_some()));
                }
            }
            for x in nodes.iter().filter(|x| shown(&x.id)) {
                states.push(x.st);
                match kinds.iter_mut().find(|k| k.0 == x.id.0) {
                    Some(k) => k.1 += 1,
                    None => kinds.push((KINDS.iter().find(|k| k.0 == x.id.0).map(|k| k.0).unwrap_or(""), 1)),
                }
            }
        }
        let (tone, head) = headline(&heads, &states);
        kinds.sort_by_key(|k| kind_rank(k.0));
        let mut notes: Vec<String> = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c) && self.some_namespaces(c)) {
            notes.push(format!("{}: Kubedog reads only some namespaces here; what waits for something outside them is said, not guessed.", ctx_label(c)));
        }
        // What couldn't be read: not in the chain, and never taken for none.
        let unread: Vec<String> = KINDS.iter().filter_map(|k| self.op_missing(k.1).filter(|m| m.starts_with("your account") || m.ends_with("couldn't be read"))).collect();
        if !unread.is_empty() {
            notes.push(format!("Not in the chain: {}.", unread.join("; ")));
        }
        let mut pills = vec![];
        for s in [St::Ready, St::Working, St::Waiting, St::Failed, St::Suspended, St::Unknown] {
            let k = states.iter().filter(|x| **x == s).count();
            if k > 0 {
                pills.push((format!("● {k} {}", s.word().to_lowercase()), if matches!(s.tone(), Tone::Muted) { TEXT_SUBTLE() } else { tone_color(s.tone()) }, String::new()));
            }
        }
        let sub = if kinds.is_empty() { "sources, then Kustomizations and Helm releases in the order they wait for each other".to_string() } else { kinds.iter().map(|k| format!("{} {}", k.1, if k.1 == 1 { k.0.to_string() } else { plural(k.0) })).collect::<Vec<_>>().join(", ") };
        face::show(ui, &Face { tone, head, sub, notes, pills, facts: vec![] }, Side::None);
        ui.add_space(10.0);
        // Where it stopped.
        let mut stops: Vec<Item> = vec![];
        for (c, nodes, ch) in &all {
            for (i, b) in &ch.stops {
                let x = &nodes[*i];
                if !(shown(&x.id) || b.iter().any(|j| shown(&nodes[*j].id))) {
                    continue;
                }
                let names: Vec<String> = b.iter().map(|j| id_name(&nodes[*j].id)).collect();
                let tone = if x.st == St::Suspended && !ch.looped[*i] && !ch.lacks(*i).is_some() { Tone::Warning } else { Tone::Danger };
                let behind = if b.is_empty() { "nothing".to_string() } else { format!("{}: {}", b.len(), some_names(&names)) };
                let tip = format!("{}\n{}\n\nWaits behind it:\n{}", label(c, &x.id), why_of(ch, nodes, *i), if names.is_empty() { "nothing".into() } else { names.join("\n") });
                stops.push(Item::new(tone, vec![label(c, &x.id), why_of(ch, nodes, *i), behind, if x.applied.is_empty() { "-".into() } else { x.applied.clone() }, if x.tried.is_empty() { "-".into() } else { x.tried.clone() }]).tip(tip).go(go_of(c, &x.id)));
            }
        }
        // The chain, in order.
        let mut items: Vec<Item> = vec![];
        for (c, nodes, ch) in &all {
            for &i in &ch.order {
                let x = &nodes[i];
                if !shown(&x.id) {
                    continue;
                }
                let stop = ch.stops.iter().any(|s| s.0 == i);
                let tone = if stop && x.st == St::Suspended { Tone::Warning } else if ch.broken(i, nodes) { Tone::Danger } else { x.st.tone() };
                let word = if stop { "Stopped".to_string() } else if ch.lacks(i).is_some() { "Missing a need".into() } else { x.st.word().into() };
                let waits: Vec<String> = x.needs.iter().map(|(n, id)| format!("{}{}", match n { Need::Source => "source: ", Need::DependsOn => "depends on: ", Need::AppliedBy => "applied by: " }, id_name(id))).collect();
                let tip = format!("{}\n{}{}{}", label(c, &x.id), why_of(ch, nodes, i), if waits.is_empty() { String::new() } else { format!("\n\n{}", waits.join("\n")) }, if x.tried.is_empty() { String::new() } else { format!("\n\nRuns {}; tried {}", x.applied, x.tried) });
                items.push(
                    Item::new(tone, vec![(ch.depth[i] + 1).to_string(), label(c, &x.id).replacen(&format!("{} ", x.id.0), "", 1), x.id.0.clone(), word, why_of(ch, nodes, i), if x.applied.is_empty() { "-".into() } else { x.applied.clone() }, if x.tried.is_empty() { "-".into() } else { x.tried.clone() }, ago(now, x.since)])
                        .tip(tip)
                        .go(go_of(c, &x.id)),
                );
            }
        }
        for c in self.active.clone() {
            if self.ctx_shown(&c) {
                self.scope_note(ui, &c, false);
            }
        }
        if !stops.is_empty() {
            go = table(ui, &format!("Where it stopped ({})", stops.len()), "fix these first: what waits behind them follows by itself", &[("Stopped at", 0.24), ("Why", 0.3), ("Waits behind it", 0.22), ("Runs", 0.12), ("Tried", 0.12)], &stops, 40, "").or(go);
        }
        self.bad_switch(ui);
        let items = self.op_filter(items);
        let none = KINDS.iter().find_map(|k| self.op_missing(k.1).filter(|_| [KS, HR].contains(&k.1))).unwrap_or("None.".into());
        go = table(ui, &format!("The chain, in order ({})", items.len()), "step 1 waits for nothing; each later step waits for one before it", &[("Step", 0.05), ("Name", 0.19), ("Kind", 0.11), ("State", 0.1), ("Why", 0.24), ("Runs", 0.12), ("Tried", 0.1), ("Since", 0.09)], &items, 300, &none).or(go);
        // Flux's other kinds (alerts, image automation...), by their own columns.
        go = self.other_kinds(ui, op).or(go);
        go
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ready(status: &str, reason: &str, msg: &str) -> Value {
        json!([{"type": "Ready", "status": status, "reason": reason, "message": msg, "lastTransitionTime": "2026-12-01T10:00:00Z"}])
    }

    fn ks(ns: &str, name: &str, src: &str, deps: &[&str], st: Value) -> Value {
        json!({"metadata": {"namespace": ns, "name": name}, "spec": {"sourceRef": {"kind": "GitRepository", "name": src, "namespace": "flux-system"}, "dependsOn": deps.iter().map(|d| json!({"name": d})).collect::<Vec<_>>()}, "status": {"conditions": st}})
    }

    #[test]
    fn revisions_are_short() {
        assert_eq!(short_rev("main@sha1:0123456789abcdef0123456789abcdef01234567"), "main@01234567");
        assert_eq!(short_rev("sha256:aabbccddeeff00112233"), "aabbccddeeff");
        assert_eq!(short_rev("6.5.0@sha256:aabbccddeeff00112233"), "6.5.0");
        assert_eq!(short_rev("0123456789abcdef0123456789abcdef01234567"), "01234567");
        assert_eq!(short_rev("1.2.3"), "1.2.3");
        assert_eq!(short_rev(""), "");
        assert_eq!((plural("GitRepository"), plural("Kustomization")), ("GitRepositories".to_string(), "Kustomizations".to_string()));
    }

    #[test]
    fn states_and_revisions() {
        let mut o = ks("apps", "web", "shop", &[], ready("False", "BuildFailed", "kustomize build failed"));
        o["status"]["lastAppliedRevision"] = json!("main@sha1:1111111111111111111111111111111111111111");
        o["status"]["lastAttemptedRevision"] = json!("main@sha1:2222222222222222222222222222222222222222");
        let n = node_of("Kustomization", &o);
        assert_eq!((n.st, n.applied.as_str(), n.tried.as_str(), n.why.as_str()), (St::Failed, "main@11111111", "main@22222222", "kustomize build failed"));
        assert_eq!(n.needs, vec![(Need::Source, ("GitRepository".into(), "flux-system".into(), "shop".into()))]);
        // The same revision tried as runs: nothing to say.
        o["status"]["lastAttemptedRevision"] = o["status"]["lastAppliedRevision"].clone();
        assert_eq!(node_of("Kustomization", &o).tried, "");
        assert_eq!(node_of("Kustomization", &ks("a", "b", "s", &[], ready("False", "DependencyNotReady", ""))).st, St::Waiting);
        assert_eq!(node_of("Kustomization", &ks("a", "b", "s", &[], ready("Unknown", "Progressing", ""))).st, St::Working);
        assert_eq!(node_of("Kustomization", &ks("a", "b", "s", &[], json!([]))).st, St::Unknown);
        let mut s = ks("a", "b", "s", &[], ready("True", "ReconciliationSucceeded", ""));
        s["spec"]["suspend"] = json!(true);
        assert_eq!(node_of("Kustomization", &s).st, St::Suspended);
        // A Helm release of v2: what runs from its history; its chart, applied by a Kustomization.
        let hr = json!({"metadata": {"namespace": "web", "name": "shop", "labels": {"kustomize.toolkit.fluxcd.io/name": "apps", "kustomize.toolkit.fluxcd.io/namespace": "flux-system"}},
            "spec": {"chart": {"spec": {"chart": "shop", "sourceRef": {"kind": "HelmRepository", "name": "charts"}}}, "dependsOn": [{"name": "db", "namespace": "data"}]},
            "status": {"helmChart": "flux-system/web-shop", "lastAttemptedRevision": "1.4.0", "history": [{"chartVersion": "1.4.0", "status": "failed"}, {"chartVersion": "1.3.2", "status": "deployed"}], "conditions": ready("False", "UpgradeFailed", "upgrade failed")}});
        let n = node_of("HelmRelease", &hr);
        assert_eq!((n.applied.as_str(), n.tried.as_str()), ("1.3.2", "1.4.0"));
        assert_eq!(
            n.needs,
            vec![
                (Need::Source, ("HelmChart".into(), "flux-system".into(), "web-shop".into())),
                (Need::DependsOn, ("HelmRelease".into(), "data".into(), "db".into())),
                (Need::AppliedBy, ("Kustomization".into(), "flux-system".into(), "apps".into())),
            ]
        );
        // The Kustomization that applies itself doesn't wait for itself.
        let mut me = ks("flux-system", "flux-system", "flux-system", &[], ready("True", "", ""));
        me["metadata"]["labels"] = json!({"kustomize.toolkit.fluxcd.io/name": "flux-system", "kustomize.toolkit.fluxcd.io/namespace": "flux-system"});
        assert_eq!(node_of("Kustomization", &me).needs.len(), 1);
    }

    fn src(name: &str, st: Value) -> Node {
        node_of("GitRepository", &json!({"metadata": {"namespace": "flux-system", "name": name}, "status": {"conditions": st, "artifact": {"revision": "main@sha1:3333333333333333333333333333333333333333"}}}))
    }

    #[test]
    fn order_and_where_it_stopped() {
        let ok = || ready("True", "ReconciliationSucceeded", "");
        let nodes = vec![
            node_of("Kustomization", &ks("flux-system", "apps", "shop", &["infra"], ready("False", "DependencyNotReady", "dependency 'flux-system/infra' is not ready"))),
            node_of("Kustomization", &ks("flux-system", "infra", "shop", &[], ready("False", "BuildFailed", "kustomize build failed"))),
            src("shop", ok()),
            node_of("Kustomization", &ks("flux-system", "web", "shop", &["apps"], ready("False", "DependencyNotReady", ""))),
            node_of("Kustomization", &ks("flux-system", "lone", "shop", &[], ok())),
        ];
        let c = chain(&nodes, &|_, _| true);
        let names: Vec<&str> = c.order.iter().map(|&i| nodes[i].id.2.as_str()).collect();
        assert_eq!(names, vec!["shop", "infra", "lone", "apps", "web"]);
        assert_eq!(c.depth, vec![2, 1, 0, 3, 1]);
        // Infra is broken; apps and web wait behind it. Nothing else stopped.
        assert_eq!(c.stops.len(), 1);
        assert_eq!(nodes[c.stops[0].0].id.2, "infra");
        assert_eq!(c.stops[0].1.iter().map(|&i| nodes[i].id.2.as_str()).collect::<Vec<_>>(), vec!["apps", "web"]);
        let (t, h) = headline(&[(&nodes[1], 2, true)], &nodes.iter().map(|n| n.st).collect::<Vec<_>>());
        assert_eq!((t, h.as_str()), (Tone::Danger, "Stopped at Kustomization flux-system/infra: 2 wait behind it"));
        // A broken source: the first stop; the Kustomization that fails because of it is behind it.
        let nodes2 = vec![src("shop", ready("False", "GitOperationFailed", "auth failed")), node_of("Kustomization", &ks("flux-system", "infra", "shop", &[], ready("False", "ArtifactFailed", "no artifact")))];
        let c2 = chain(&nodes2, &|_, _| true);
        assert_eq!(c2.stops.iter().map(|s| (s.0, s.1.clone())).collect::<Vec<_>>(), vec![(0, vec![1])]);
    }

    #[test]
    fn missing_loops_and_what_cant_be_seen() {
        let ok = || ready("True", "", "");
        // Depends on one that isn't there: there where it could be seen, not where it couldn't.
        let nodes = vec![src("shop", ok()), node_of("Kustomization", &ks("flux-system", "apps", "shop", &["gone"], ready("False", "DependencyNotReady", "")))];
        let c = chain(&nodes, &|_, _| true);
        assert_eq!(c.stops.len(), 1);
        assert_eq!(why_of(&c, &nodes, 1), "depends on Kustomization flux-system/gone, which isn't there");
        let c = chain(&nodes, &|_, ns| ns != "flux-system");
        assert!(c.stops.is_empty());
        assert!(!c.missing[1][0].seen);
        // A loop: one stop stands for it, the other is behind it.
        let nodes = vec![src("shop", ok()), node_of("Kustomization", &ks("flux-system", "a", "shop", &["b"], ready("False", "DependencyNotReady", ""))), node_of("Kustomization", &ks("flux-system", "b", "shop", &["a"], ready("False", "DependencyNotReady", "")))];
        let c = chain(&nodes, &|_, _| true);
        assert!(c.looped[1] && c.looped[2] && !c.looped[0]);
        assert_eq!(c.stops.len(), 1);
        assert_eq!(c.stops[0].1.len(), 1);
        assert!(why_of(&c, &nodes, 1).contains("comes back to itself"));
        // All well.
        let st = [St::Ready, St::Ready];
        assert_eq!(headline(&[], &st), (Tone::Success, "All 2 ready".into()));
        assert_eq!(headline(&[], &[]).1, "No Flux objects here");
        assert_eq!(headline(&[], &[St::Ready, St::Working]).0, Tone::Info);
        let sus = src("x", ok());
        assert_eq!(headline(&[(&sus, 0, false)], &[St::Suspended]), (Tone::Warning, "Stopped at GitRepository flux-system/x".into()));
    }
}
