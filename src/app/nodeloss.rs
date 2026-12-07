//! "Can it lose a node?": for the whole cluster, whether the pods of any one node would find a place on the others,
//! which apps have all their pods on one node, and which budgets would hold up a drain. Worked out, nothing tried.

use super::face::{many, Face, Fact, Side};
use super::ops::{ns_of, obj, table, text, Item};
use super::podxray::Go;
use super::work::{name_of, said};
use super::*;

/// What runs a pod: (kind as Kubernetes names it, name, Kubedog's kind when it has one). A replica set made by a
/// deployment is the deployment.
pub(super) fn owner_of(p: &Value) -> Option<(String, String, Option<Kind>)> {
    let refs = p["metadata"]["ownerReferences"].as_array()?;
    let r = refs.iter().find(|r| r["controller"] == true).or(refs.first())?;
    let (k, n) = (r["kind"].as_str()?, r["name"].as_str()?);
    let hash = p["metadata"]["labels"]["pod-template-hash"].as_str();
    Some(match k {
        "ReplicaSet" => match hash.and_then(|h| n.strip_suffix(&format!("-{h}"))) {
            Some(d) => ("Deployment".into(), d.into(), Some(Kind::Deployments)),
            None => (k.into(), n.into(), Some(Kind::ReplicaSets)),
        },
        "StatefulSet" => (k.into(), n.into(), Some(Kind::StatefulSets)),
        "DaemonSet" => (k.into(), n.into(), Some(Kind::DaemonSets)),
        "Job" => (k.into(), n.into(), Some(Kind::Jobs)),
        _ => (k.into(), n.into(), None),
    })
}

/// An app with all its pods on one node.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct OneNode {
    pub ns: String,
    pub kind: String,
    pub name: String,
    pub to: Option<Kind>,
    pub node: String,
    pub pods: usize,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Loss {
    /// Ready nodes, each tried as the one lost.
    pub nodes: usize,
    /// Nodes whose loss leaves pods without a place: (node, [(namespace/pod, why)]), the worst first.
    pub tight: Vec<(String, Vec<(String, String)>)>,
    pub one_node: Vec<OneNode>,
    /// Budgets that allow no pod to go now: (namespace, name, how many pods it covers).
    pub budgets: Vec<(String, String, i64)>,
    /// Pods nothing makes again: namespace/name.
    pub bare: Vec<String>,
    /// After the biggest node goes: what pods ask for, as a share of what the other ready nodes can hold (cpu, memory).
    pub left: Option<(f64, f64, String)>,
}

fn ready(n: &Value) -> bool {
    n["status"]["conditions"].as_array().into_iter().flatten().any(|c| c["type"] == "Ready" && c["status"] == "True")
}

fn moves(p: &Value) -> bool {
    let mirror = !p["metadata"]["annotations"]["kubernetes.io/config.mirror"].is_null();
    let k = owner_of(p).map(|o| o.0).unwrap_or_default();
    !mirror && k != "DaemonSet" && k != "Node"
}

/// A pod that may not share a node with others of its own app (required anti-affinity by host name that matches it).
fn keeps_apart(p: &Value) -> bool {
    p["spec"]["affinity"]["podAntiAffinity"]["requiredDuringSchedulingIgnoredDuringExecution"].as_array().into_iter().flatten().any(|t| t["topologyKey"] == "kubernetes.io/hostname" && podnet::selector_matches(&t["labelSelector"], &p["metadata"]["labels"]))
}

/// Whether the cluster takes the loss of any one node. Each ready node is taken away in turn and its pods are put,
/// the biggest first, on the other node with the most memory left that they may run on and fit. Looked at: requests
/// (cpu, memory, number of pods), taints, node selectors, required node affinity and pods that must keep apart
/// from their own app. Not looked at: other pod affinity, even spreading, where disks can be attached.
pub(super) fn lose_any(nodes: &[&Value], pods: &[&Value], budgets: &[&Value]) -> Loss {
    let mut out = Loss::default();
    let live: Vec<&Value> = pods.iter().filter(|p| !matches!(p["status"]["phase"].as_str(), Some("Succeeded" | "Failed")) && p["spec"]["nodeName"].is_string()).copied().collect();
    let idx: HashMap<&str, usize> = nodes.iter().enumerate().map(|(i, n)| (name_of(n), i)).collect();
    // What each node can hold, and what's asked of it now.
    let alloc: Vec<[f64; 3]> = nodes
        .iter()
        .map(|n| {
            let a = &n["status"]["allocatable"];
            [resources::cpu_milli(a["cpu"].as_str().unwrap_or("0")), resources::mem_bytes(a["memory"].as_str().unwrap_or("0")), a["pods"].as_str().and_then(|s| s.parse().ok()).unwrap_or(110.0)]
        })
        .collect();
    let mut used = vec![[0.0f64; 3]; nodes.len()];
    let asks: Vec<[f64; 3]> = live.iter().map(|p| { let r = resources::requests(Kind::Pods, p); [r[0], r[2], 1.0] }).collect();
    let app = |p: &Value| owner_of(p).map(|o| format!("{}/{}/{}", ns_of(p), o.0, o.1));
    let mut apps_on: Vec<HashSet<String>> = vec![HashSet::new(); nodes.len()];
    for (i, p) in live.iter().enumerate() {
        if let Some(&n) = p["spec"]["nodeName"].as_str().and_then(|n| idx.get(n)) {
            for k in 0..3 {
                used[n][k] += asks[i][k];
            }
            if let Some(a) = app(p) {
                apps_on[n].insert(a);
            }
        }
    }
    // Whether a pod may run on a node at all, apart from room: kept per kind of pod (pods of one app are alike).
    let mut rules: HashMap<(String, usize), Option<String>> = HashMap::new();
    let sig = |p: &Value| serde_json::json!([p["spec"]["nodeSelector"], p["spec"]["affinity"]["nodeAffinity"], p["spec"]["tolerations"]]).to_string();
    let mut may = |p: &Value, n: usize| -> Option<String> {
        rules
            .entry((sig(p), n))
            .or_insert_with(|| {
                let no: Vec<String> = podplace::against(p, nodes[n], &[]).into_iter().filter(|w| !w.starts_with("too little") && w != "full of pods").collect();
                no.into_iter().next()
            })
            .clone()
    };
    for (l, lost) in nodes.iter().enumerate() {
        if !ready(lost) {
            continue;
        }
        out.nodes += 1;
        let mut free: Vec<[f64; 3]> = (0..nodes.len()).map(|n| [alloc[n][0] - used[n][0], alloc[n][1] - used[n][1], alloc[n][2] - used[n][2]]).collect();
        let mut apps = apps_on.clone();
        let mut go: Vec<usize> = (0..live.len()).filter(|&i| live[i]["spec"]["nodeName"].as_str() == Some(name_of(lost)) && moves(live[i]) && owner_of(live[i]).is_some()).collect();
        go.sort_by(|a, b| asks[*b][1].partial_cmp(&asks[*a][1]).unwrap_or(std::cmp::Ordering::Equal).then(asks[*b][0].partial_cmp(&asks[*a][0]).unwrap_or(std::cmp::Ordering::Equal)));
        let mut stuck: Vec<(String, String)> = vec![];
        for i in go {
            let p = live[i];
            let apart = keeps_apart(p).then(|| app(p)).flatten();
            let mut best: Option<usize> = None;
            let mut why: HashMap<String, usize> = HashMap::new();
            for n in (0..nodes.len()).filter(|&n| n != l) {
                if let Some(w) = may(p, n) {
                    *why.entry(w).or_default() += 1;
                    continue;
                }
                if apart.as_ref().map(|a| apps[n].contains(a)).unwrap_or(false) {
                    *why.entry("won't share a node with its own pods".into()).or_default() += 1;
                    continue;
                }
                let short = ["cpu", "memory", "room for pods"].iter().enumerate().find(|(k, _)| asks[i][*k] > 0.0 && asks[i][*k] > free[n][*k] + 0.5).map(|x| x.1);
                if let Some(s) = short {
                    *why.entry(format!("too little {s} left")).or_default() += 1;
                    continue;
                }
                if best.map(|b| free[n][1] > free[b][1]).unwrap_or(true) {
                    best = Some(n);
                }
            }
            match best {
                Some(n) => {
                    for k in 0..3 {
                        free[n][k] -= asks[i][k];
                    }
                    if let Some(a) = app(p) {
                        apps[n].insert(a);
                    }
                }
                None => {
                    let mut w: Vec<(String, usize)> = why.into_iter().collect();
                    w.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
                    let words = if w.is_empty() { "no other node".to_string() } else { w.into_iter().take(2).map(|(w, n)| format!("{w} ({})", many(n as i64, "node"))).collect::<Vec<_>>().join(", ") };
                    stuck.push((format!("{}/{}", ns_of(p), name_of(p)), words));
                }
            }
        }
        if !stuck.is_empty() {
            stuck.sort();
            out.tight.push((name_of(lost).to_string(), stuck));
        }
    }
    out.tight.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    // Apps with all their pods on one node.
    let mut by: HashMap<(String, String, String), (Option<Kind>, HashSet<String>, usize)> = HashMap::new();
    for p in live.iter().filter(|p| moves(p)) {
        let Some((k, n, to)) = owner_of(p) else {
            out.bare.push(format!("{}/{}", ns_of(p), name_of(p)));
            continue;
        };
        if k == "Job" {
            continue;
        }
        let e = by.entry((ns_of(p).to_string(), k, n)).or_insert((to, HashSet::new(), 0));
        e.1.insert(text(&p["spec"]["nodeName"]));
        e.2 += 1;
    }
    out.one_node = by.into_iter().filter(|(_, v)| v.1.len() == 1).map(|((ns, kind, name), (to, on, pods))| OneNode { ns, kind, name, to, node: on.into_iter().next().unwrap_or_default(), pods }).collect();
    out.one_node.sort_by(|a, b| b.pods.cmp(&a.pods).then(a.ns.cmp(&b.ns)).then(a.name.cmp(&b.name)));
    out.bare.sort();
    for b in budgets {
        let (all, may) = (b["status"]["expectedPods"].as_i64().unwrap_or(0), b["status"]["disruptionsAllowed"].as_i64().unwrap_or(0));
        if all > 0 && may == 0 {
            out.budgets.push((ns_of(b).into(), name_of(b).into(), all));
        }
    }
    out.budgets.sort();
    // The biggest ready node gone: what's asked against what's left.
    let ready_n: Vec<usize> = (0..nodes.len()).filter(|&n| ready(nodes[n])).collect();
    if ready_n.len() >= 2 {
        let big = *ready_n.iter().max_by(|a, b| alloc[**a][1].partial_cmp(&alloc[**b][1]).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(&0);
        let (mut c, mut m) = (0.0, 0.0);
        for &n in ready_n.iter().filter(|&&n| n != big) {
            c += alloc[n][0];
            m += alloc[n][1];
        }
        let (ac, am): (f64, f64) = live.iter().enumerate().filter(|(_, p)| p["spec"]["nodeName"].as_str().and_then(|n| idx.get(n)).map(|&n| ready(nodes[n])).unwrap_or(false)).fold((0.0, 0.0), |s, (i, _)| (s.0 + asks[i][0], s.1 + asks[i][1]));
        if c > 0.0 && m > 0.0 {
            out.left = Some((ac / c, am / m, name_of(nodes[big]).to_string()));
        }
    }
    out
}

/// The answer in one sentence, with its colour.
pub(super) fn verdict(l: &Loss) -> (Tone, String) {
    if l.nodes == 0 {
        return (Tone::Muted, "No ready node to look at".into());
    }
    if l.nodes == 1 {
        return (Tone::Danger, "No: there's only one ready node".into());
    }
    if let Some((n, s)) = l.tight.first() {
        let more = l.tight.len() - 1;
        return (Tone::Danger, format!("No: if {n} goes, {} would have no place{}", many(s.len() as i64, "pod"), if more > 0 { format!(" ({} more {} the same)", more, if more == 1 { "node is" } else { "nodes are" }) } else { String::new() }));
    }
    if !l.one_node.is_empty() {
        return (Tone::Warning, format!("Yes, but {} would stop for a while: all their pods are on one node", many(l.one_node.len() as i64, "app")));
    }
    (Tone::Success, "Yes: any one node can go, and its pods fit on the others".into())
}

fn pct(x: f64) -> String {
    format!("{:.0}%", x * 100.0)
}

impl KubedogApp {
    /// The cluster-wide answer, at the top of the Drain tab of Readiness. Worked out again every half a minute.
    pub(super) fn lose_a_node(&mut self, ui: &mut Ui) -> Option<Go> {
        let mut go = None;
        let many_ctx = self.active.len() > 1;
        let shown: Vec<String> = self.active.iter().filter(|c| self.ctx_shown(c)).cloned().collect();
        for c in &shown {
            let pre = if many_ctx { format!("{}: ", ctx_label(c)) } else { String::new() };
            let title = format!("{pre}Can it lose a node?");
            let not = if self.some_namespaces(c) || self.refused(c, Kind::Namespaces) {
                Some("Not known: Kubedog only sees the pods of some namespaces here, so it can't tell how full the nodes are.".to_string())
            } else {
                [Kind::Nodes, Kind::Pods].iter().find_map(|k| self.missing(c, *k)).map(|w| if w.starts_with("reading") { format!("{}{}", w[..1].to_uppercase(), &w[1..]) } else { format!("Not known: {w}.") })
            };
            if let Some(w) = not {
                face::show(ui, &Face { tone: Tone::Muted, head: title, sub: w, notes: vec![], pills: vec![], facts: vec![] }, Side::None);
                ui.add_space(10.0);
                continue;
            }
            let fresh = self.ready.loss.get(c).map(|x| x.0.elapsed() < Duration::from_secs(30)).unwrap_or(false);
            if !fresh {
                let get = |k: Kind| self.refs(c, k, "").unwrap_or_default();
                let l = lose_any(&get(Kind::Nodes), &get(Kind::Pods), &get(Kind::PodDisruptionBudgets));
                self.ready.loss.insert(c.clone(), (Instant::now(), l));
            }
            let l = self.ready.loss.get(c).map(|x| x.1.clone()).unwrap_or_default();
            let (tone, head) = verdict(&l);
            let mut notes = vec![];
            if let Some((cpu, mem, big)) = &l.left {
                notes.push(format!("Without its biggest node ({big}), pods ask for {} of the CPU and {} of the memory the others can give.", pct(*cpu), pct(*mem)));
            }
            if !l.budgets.is_empty() {
                notes.push(format!("A node that fails takes its pods with it; a drain, though, waits for {} that {} no pod to go now.", many(l.budgets.len() as i64, "budget"), if l.budgets.len() == 1 { "allows" } else { "allow" }));
            }
            if !l.bare.is_empty() {
                notes.push(format!("{} not made again by anything: lost with their node.", many(l.bare.len() as i64, "pod")));
            }
            if let Some(w) = self.missing(c, Kind::PodDisruptionBudgets) {
                notes.push(format!("Budgets not looked at: {w}."));
            }
            let facts = vec![
                Fact::new("Ready nodes", l.nodes.to_string()),
                Fact::new("Can't be lost", l.tight.len().to_string()).col(if l.tight.is_empty() { TEXT_DEFAULT() } else { DANGER() }),
                Fact::new("Apps on one node", l.one_node.len().to_string()).col(if l.one_node.is_empty() { TEXT_DEFAULT() } else { WARNING() }),
                Fact::new("Budgets at zero", l.budgets.len().to_string()),
            ];
            face::show(ui, &Face { tone, head: format!("{pre}{head}"), sub: "Can it lose a node? Each node taken away in turn; what its pods ask for against what the others can hold. A guess, not a promise.".into(), notes, pills: vec![], facts }, Side::None);
            ui.add_space(8.0);
            if !l.tight.is_empty() {
                let items: Vec<Item> = l.tight.iter().map(|(n, s)| Item::new(Tone::Danger, vec![n.clone(), many(s.len() as i64, "pod"), s.iter().take(3).map(|x| format!("{}: {}", x.0, x.1)).collect::<Vec<_>>().join("; ")]).tip(s.iter().map(|x| format!("{}: {}", x.0, x.1)).collect::<Vec<_>>().join("\n")).go(Some(obj(c, Kind::Nodes, "", n)))).collect();
                go = table(ui, &format!("Nodes that can't be lost ({})", items.len()), "their pods would have nowhere to go", &[("Node", 0.2), ("Without a place", 0.14), ("Which, and why", 0.66)], &self.op_filter(items), 50, "").or(go);
            }
            if !l.one_node.is_empty() {
                let items: Vec<Item> = l.one_node.iter().filter(|o| self.ns_ok(&o.ns)).map(|o| Item::new(Tone::Warning, vec![format!("{}/{}", o.ns, o.name), o.kind.clone(), o.node.clone(), if o.pods == 1 { "its only pod".into() } else { format!("all {} pods", o.pods) }]).go(o.to.map(|k| obj(c, k, &o.ns, &o.name)))).collect();
                go = table(ui, &format!("All pods on one node ({})", items.len()), "down while their pods start again elsewhere", &[("App", 0.4), ("Kind", 0.14), ("Node", 0.26), ("Pods", 0.2)], &self.op_filter(items), 60, "None in the namespaces chosen.").or(go);
            }
            if !l.budgets.is_empty() {
                let items: Vec<Item> = l.budgets.iter().filter(|b| self.ns_ok(&b.0)).map(|(ns, n, all)| Item::new(Tone::Warning, vec![format!("{ns}/{n}"), format!("allows none of its {} to go now", many(*all, "pod"))]).go(Some(obj(c, Kind::PodDisruptionBudgets, ns, n)))).collect();
                go = table(ui, &format!("Budgets that would hold up a drain ({})", items.len()), "", &[("Budget", 0.45), ("", 0.55)], &self.op_filter(items), 40, "None in the namespaces chosen.").or(go);
            }
            said(ui, "Looked at: requests, taints, node selectors, required node affinity, and pods that must keep apart from their own. Not looked at: other affinity, even spreading, where disks can be attached, and nodes an autoscaler would add.", TEXT_PLACEHOLDER());
            ui.add_space(14.0);
        }
        go
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(name: &str, cpu: &str, mem: &str) -> Value {
        json!({"metadata": {"name": name, "labels": {"kubernetes.io/hostname": name}}, "spec": {}, "status": {"conditions": [{"type": "Ready", "status": "True"}], "allocatable": {"cpu": cpu, "memory": mem, "pods": "110"}}})
    }

    fn pod(name: &str, on: &str, app: &str, cpu: &str, mem: &str) -> Value {
        json!({"metadata": {"name": name, "namespace": "shop", "uid": name, "labels": {"app": app, "pod-template-hash": "abc12"}, "ownerReferences": [{"kind": "ReplicaSet", "name": format!("{app}-abc12"), "controller": true}]}, "spec": {"nodeName": on, "containers": [{"name": "a", "resources": {"requests": {"cpu": cpu, "memory": mem}}}]}, "status": {"phase": "Running"}})
    }

    #[test]
    fn owners() {
        let p = pod("web-abc12-x", "n1", "web", "1", "1Gi");
        assert_eq!(owner_of(&p), Some(("Deployment".into(), "web".into(), Some(Kind::Deployments))));
        let mut s = p.clone();
        s["metadata"]["ownerReferences"] = json!([{"kind": "StatefulSet", "name": "db"}]);
        assert_eq!(owner_of(&s).unwrap().2, Some(Kind::StatefulSets));
        s["metadata"]["ownerReferences"] = json!([{"kind": "Cluster", "name": "pg"}]);
        assert_eq!(owner_of(&s), Some(("Cluster".into(), "pg".into(), None)));
        s["metadata"].as_object_mut().unwrap().remove("ownerReferences");
        assert_eq!(owner_of(&s), None);
    }

    #[test]
    fn room_on_the_others() {
        let ns = [node("n1", "4", "10Gi"), node("n2", "4", "8Gi"), node("n3", "4", "8Gi")];
        let ps = [pod("web-1", "n1", "web", "1", "2Gi"), pod("web-2", "n2", "web", "1", "2Gi"), pod("api-1", "n3", "api", "1", "2Gi")];
        let l = lose_any(&ns.iter().collect::<Vec<_>>(), &ps.iter().collect::<Vec<_>>(), &[]);
        assert_eq!(l.nodes, 3);
        assert!(l.tight.is_empty());
        // api has its one pod on n3.
        assert_eq!(l.one_node.len(), 1);
        assert_eq!((l.one_node[0].name.as_str(), l.one_node[0].node.as_str(), l.one_node[0].pods), ("api", "n3", 1));
        assert_eq!(verdict(&l).0, Tone::Warning);
        let (cpu, mem, big) = l.left.clone().unwrap();
        assert!((cpu - 3000.0 / 8000.0).abs() < 1e-9 && (mem - 6.0 / 16.0).abs() < 1e-9);
        assert_eq!(big, "n1");
    }

    #[test]
    fn too_full() {
        let ns = [node("n1", "4", "8Gi"), node("n2", "4", "8Gi")];
        let ps = [pod("a-1", "n1", "a", "1", "6Gi"), pod("b-1", "n2", "b", "1", "6Gi")];
        let l = lose_any(&ns.iter().collect::<Vec<_>>(), &ps.iter().collect::<Vec<_>>(), &[]);
        assert_eq!(l.tight.len(), 2);
        assert!(l.tight[0].1[0].1.contains("too little memory"), "{:?}", l.tight);
        let (t, head) = verdict(&l);
        assert_eq!(t, Tone::Danger);
        assert!(head.starts_with("No: if n1 goes, 1 pod would have no place (1 more node is the same)"), "{head}");
    }

    #[test]
    fn taints_daemons_and_apart() {
        let mut n3 = node("n3", "8", "16Gi");
        n3["spec"]["taints"] = json!([{"key": "gpu", "effect": "NoSchedule"}]);
        let ns = [node("n1", "8", "16Gi"), node("n2", "8", "16Gi"), n3];
        let mut a1 = pod("web-1", "n1", "web", "1", "1Gi");
        let mut a2 = pod("web-2", "n2", "web", "1", "1Gi");
        for p in [&mut a1, &mut a2] {
            p["spec"]["affinity"] = json!({"podAntiAffinity": {"requiredDuringSchedulingIgnoredDuringExecution": [{"topologyKey": "kubernetes.io/hostname", "labelSelector": {"matchLabels": {"app": "web"}}}]}});
        }
        let mut ds = pod("log-1", "n1", "log", "8", "16Gi");
        ds["metadata"]["ownerReferences"] = json!([{"kind": "DaemonSet", "name": "log", "controller": true}]);
        let mut bare = pod("debug", "n2", "x", "1m", "1Mi");
        bare["metadata"].as_object_mut().unwrap().remove("ownerReferences");
        let ps = [a1, a2, ds, bare];
        let l = lose_any(&ns.iter().collect::<Vec<_>>(), &ps.iter().collect::<Vec<_>>(), &[]);
        // web-1 can't go to n2 (its own pod is there) nor n3 (tainted); the daemon set's pod doesn't move.
        assert_eq!(l.tight.len(), 2, "{:?}", l.tight);
        let w = &l.tight.iter().find(|t| t.0 == "n1").unwrap().1[0].1;
        assert!(w.contains("won't share a node with its own pods") && w.contains("reserved (gpu)"), "{w}");
        assert_eq!(l.bare, vec!["shop/debug"]);
        assert!(l.one_node.is_empty());
    }

    #[test]
    fn budgets_and_one_node() {
        let ns = [node("n1", "4", "8Gi")];
        let b = json!({"metadata": {"name": "db", "namespace": "shop"}, "status": {"expectedPods": 2, "disruptionsAllowed": 0}});
        let ok = json!({"metadata": {"name": "web", "namespace": "shop"}, "status": {"expectedPods": 2, "disruptionsAllowed": 1}});
        let l = lose_any(&ns.iter().collect::<Vec<_>>(), &[], &[&b, &ok]);
        assert_eq!(l.budgets, vec![("shop".to_string(), "db".to_string(), 2)]);
        assert_eq!(verdict(&l), (Tone::Danger, "No: there's only one ready node".into()));
        assert_eq!(verdict(&Loss::default()).0, Tone::Muted);
    }
}
