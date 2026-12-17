//! Autoscaling: per workload what scales it (an HPA, a KEDA scaled object or job), in words, with its replicas, its
//! range and each metric against its target; and the node pools against their ceiling, from the cluster
//! autoscaler's status config map and Karpenter's NodePools. Reading only, and only from inside the cluster: no
//! cloud is asked. A second tab, KEDA, is what is KEDA's own (opinfra.rs): its pods and its trigger authentications.

use super::face::{many, Face, Fact, Side};
use super::ops::{ago, ns_of, obj, table, text, worst_first, Item};
use super::podxray::Go;
use super::work::{name_of, said};
use super::*;

/// The config map the cluster autoscaler writes its status in.
pub(super) const CA_MAP: &str = "cluster-autoscaler-status";
pub(super) const SO: &str = "scaledobjects.keda.sh";
pub(super) const SJ: &str = "scaledjobs.keda.sh";
pub(super) const NODEPOOLS: &str = "nodepools.karpenter.sh";
pub(super) const TA: &str = "triggerauthentications.keda.sh";
pub(super) const CTA: &str = "clustertriggerauthentications.keda.sh";

/// The tabs of the page. KEDA is the tab of the `keda` superpower (its own Auto, On or Off); the other is
/// `autoscaling`'s.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(super) enum ScaleTab {
    #[default]
    Workloads,
    Keda,
}

impl ScaleTab {
    fn label(self) -> &'static str {
        match self {
            ScaleTab::Workloads => "Autoscalers",
            ScaleTab::Keda => "KEDA",
        }
    }
}

/// What the page remembers between frames.
#[derive(Default)]
pub(super) struct ScalingUi {
    pub tab: ScaleTab,
}

/// What an autoscaler or a node pool says, in words: how it is, and why.
#[derive(Debug, PartialEq, Clone)]
pub(super) struct Says {
    pub tone: Tone,
    pub words: String,
    pub why: String,
}

fn says(tone: Tone, words: impl Into<String>, why: impl Into<String>) -> Says {
    Says { tone, words: words.into(), why: why.into() }
}

/// "3 more nodes".
fn more(n: i64, one: &str) -> String {
    format!("{n} more {one}{}", if n == 1 { "" } else { "s" })
}

/// "FailedGetScale" → "failed get scale".
fn split_words(r: &str) -> String {
    let mut out = String::new();
    for (i, c) in r.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push(' ');
        }
        out.extend(c.to_lowercase());
    }
    out
}

fn cond_msg(c: &Value) -> String {
    c["message"].as_str().or(c["reason"].as_str()).unwrap_or("").to_string()
}

/// An HPA in words, from its conditions and numbers.
pub(super) fn hpa_says(h: &Value) -> Says {
    let (spec, st) = (&h["spec"], &h["status"]);
    let cur = st["currentReplicas"].as_i64().unwrap_or(0);
    let (min, max) = (spec["minReplicas"].as_i64().unwrap_or(1), spec["maxReplicas"].as_i64().unwrap_or(0));
    let c = |t: &str| pod::cond(h, t);
    if let Some(c) = c("ScalingActive").filter(|c| c["status"] == "False") {
        let r = c["reason"].as_str().unwrap_or("");
        if r == "ScalingDisabled" {
            return says(Tone::Muted, "scaled to zero", "its workload is at 0 replicas; the autoscaler waits until it has some");
        }
        if r.starts_with("FailedGet") || r.contains("Metric") {
            return says(Tone::Danger, "can't read its metric", cond_msg(c));
        }
        return says(Tone::Danger, format!("can't scale: {}", split_words(r)), cond_msg(c));
    }
    if let Some(c) = c("AbleToScale").filter(|c| c["status"] == "False") {
        let r = c["reason"].as_str().unwrap_or("");
        let what = match r {
            "FailedGetScale" => "can't read its workload's replicas".to_string(),
            "FailedUpdateScale" => "can't change its workload's replicas".to_string(),
            _ => split_words(r),
        };
        return says(Tone::Danger, format!("can't scale: {what}"), cond_msg(c));
    }
    if st["conditions"].as_array().map(|a| a.is_empty()).unwrap_or(true) {
        return says(Tone::Muted, "not checked yet", "the autoscaler hasn't looked at it yet");
    }
    let metrics = objects::hpa_metrics(h);
    let unread: Vec<String> = metrics.iter().filter(|m| m.1.is_none()).map(|m| m.0.clone()).collect();
    if !unread.is_empty() {
        return says(Tone::Warning, format!("can't read its metric: {}", unread.join(", ")), if unread.len() < metrics.len() { "the other metrics decide alone" } else { "" });
    }
    if let Some(l) = c("ScalingLimited").filter(|c| c["status"] == "True") {
        if l["reason"] == "TooFewReplicas" {
            return says(Tone::Success, format!("at its minimum ({min})"), "the metrics would ask for fewer");
        }
        if max > 0 && cur >= max {
            return says(Tone::Warning, format!("at its maximum ({max})"), "the metrics ask for more replicas than its maximum");
        }
    }
    if let Some(w) = st["desiredReplicas"].as_i64().filter(|w| *w != cur) {
        return says(Tone::Info, format!("scaling {} to {w}", if w > cur { "up" } else { "down" }), "");
    }
    if cur == 0 {
        return says(Tone::Muted, "scaled to zero", "");
    }
    says(Tone::Success, "within its range", if max > cur { format!("room for {}", more(max - cur, "replica")) } else { String::new() })
}

fn keda_paused(o: &Value) -> Option<String> {
    let a = &o["metadata"]["annotations"];
    let at = a["autoscaling.keda.sh/paused-replicas"].as_str();
    let on = a["autoscaling.keda.sh/paused"] == "true" || at.is_some() || pod::cond(o, "Paused").map(|c| c["status"] == "True").unwrap_or(false);
    on.then(|| at.map(|n| format!("held at {n} replicas")).unwrap_or_else(|| "it stays at the replicas it has".into()))
}

/// KEDA's Ready condition when it isn't true: None when it is.
fn keda_not_ready(o: &Value) -> Option<Says> {
    let Some(c) = pod::cond(o, "Ready") else {
        return Some(says(Tone::Muted, "not checked yet", "KEDA hasn't looked at it yet"));
    };
    if c["status"] == "True" {
        return None;
    }
    let all = format!("{} {}", c["reason"].as_str().unwrap_or(""), c["message"].as_str().unwrap_or("")).to_lowercase();
    if all.contains("metric") || all.contains("scaler") || all.contains("trigger") {
        return Some(says(Tone::Danger, "can't read its metric", cond_msg(c)));
    }
    Some(says(Tone::Danger, format!("can't scale: {}", split_words(c["reason"].as_str().unwrap_or("not ready"))), cond_msg(c)))
}

/// A KEDA scaled object in words: its own conditions, then the HPA it made. `replicas` is what its workload has
/// now, when that's known.
pub(super) fn keda_says(o: &Value, hpa: Option<&Value>, replicas: Option<i64>) -> Says {
    if let Some(why) = keda_paused(o) {
        return says(Tone::Muted, "paused", why);
    }
    if let Some(s) = keda_not_ready(o) {
        return s;
    }
    if pod::cond(o, "Fallback").map(|c| c["status"] == "True").unwrap_or(false) {
        let n = o["spec"]["fallback"]["replicas"].as_i64().map(|n| format!("held at {n} replicas until it can; ")).unwrap_or_default();
        return says(Tone::Warning, "can't read its metric: on its fallback", format!("{n}{}", pod::cond(o, "Fallback").map(cond_msg).unwrap_or_default()));
    }
    let active = pod::cond(o, "Active").map(|c| c["status"] == "True").unwrap_or(false);
    let now = replicas.or(hpa.and_then(|h| h["status"]["currentReplicas"].as_i64()));
    if !active && now == Some(0) {
        return says(Tone::Muted, "scaled to zero", "no trigger is active");
    }
    match hpa {
        Some(h) => {
            let s = hpa_says(h);
            if !active && s.tone == Tone::Success {
                return says(Tone::Success, "idle", "no trigger is active; it stays at its minimum");
            }
            s
        }
        None => says(Tone::Muted, if active { "active" } else { "idle" }, "the HPA it makes wasn't found"),
    }
}

/// A KEDA scaled job in words.
pub(super) fn keda_job_says(o: &Value) -> Says {
    if let Some(why) = keda_paused(o) {
        return says(Tone::Muted, "paused", why);
    }
    if let Some(s) = keda_not_ready(o) {
        return s;
    }
    if pod::cond(o, "Active").map(|c| c["status"] == "True").unwrap_or(false) {
        says(Tone::Info, "starting jobs", "a trigger is active")
    } else {
        says(Tone::Success, "idle", "no trigger is active: no jobs are started")
    }
}

/// The metric closest to its target, for a cell: "cpu 85% / 80% of request", with how many more there are.
pub(super) fn metric_cell(m: &[(String, Option<f64>, Option<f64>, String)]) -> String {
    let share = |x: &(String, Option<f64>, Option<f64>, String)| match (x.1, x.2) {
        (Some(n), Some(a)) if a > 0.0 => n / a,
        (None, _) => f64::MAX,
        _ => 0.0,
    };
    let Some(top) = m.iter().max_by(|a, b| share(a).partial_cmp(&share(b)).unwrap_or(std::cmp::Ordering::Equal)) else { return "-".into() };
    let more = if m.len() > 1 { format!(" (+{})", m.len() - 1) } else { String::new() };
    format!("{} {}{more}", top.0, top.3)
}

/// Which of these workloads (by a key) have more than one autoscaler.
pub(super) fn doubled(keys: &[String]) -> Vec<bool> {
    keys.iter().map(|k| keys.iter().filter(|x| *x == k).count() > 1).collect()
}

// ---------- node pools ----------

/// A node pool and its ceiling.
#[derive(Debug, PartialEq, Clone, Default)]
pub(super) struct Pool {
    pub name: String,
    /// "Cluster Autoscaler" or "Karpenter".
    pub from: String,
    pub min: Option<i64>,
    pub max: Option<i64>,
    pub ready: Option<i64>,
    pub registered: Option<i64>,
    /// How many nodes the cloud is asked for.
    pub target: Option<i64>,
    pub health: String,
    pub scale_up: String,
    /// Why it backs off, when it says.
    pub note: String,
    /// Karpenter: (resource, in use, limit).
    pub limits: Vec<(String, f64, f64)>,
    /// Karpenter's Ready condition, when it isn't true: the message.
    pub not_ready: Option<String>,
}

/// The cluster autoscaler's status, as read from its config map.
#[derive(Debug, PartialEq, Clone, Default)]
pub(super) struct CaStatus {
    pub health: String,
    pub scale_up: String,
    pub pools: Vec<Pool>,
}

/// `key=number` pairs in a line of the older status ("ready=2 unready=0 (resourceUnready=0) ... (minSize=1, maxSize=5)").
fn pairs(s: &str) -> Vec<(String, i64)> {
    s.split(|c: char| !(c.is_ascii_alphanumeric() || c == '=' || c == '-'))
        .filter_map(|t| t.split_once('='))
        .filter_map(|(k, v)| Some((k.to_string(), v.parse().ok()?)))
        .collect()
}

/// The older status, plain text: "Cluster-wide:" then "NodeGroups:" with "Name:", "Health:", "ScaleUp:" per group.
fn ca_plain(t: &str) -> Option<CaStatus> {
    let mut out = CaStatus::default();
    let mut groups = false;
    let mut seen = false;
    for line in t.lines() {
        let l = line.trim();
        if l.starts_with("Cluster-wide:") {
            seen = true;
        } else if l.starts_with("NodeGroups:") {
            groups = true;
            seen = true;
        } else if let Some(n) = l.strip_prefix("Name:").filter(|_| groups) {
            out.pools.push(Pool { name: n.trim().into(), from: "Cluster Autoscaler".into(), ..Default::default() });
        } else if let Some(rest) = l.strip_prefix("Health:") {
            let word = rest.split_whitespace().next().unwrap_or("").to_string();
            match out.pools.last_mut().filter(|_| groups) {
                Some(p) => {
                    p.health = word;
                    for (k, v) in pairs(rest) {
                        match k.as_str() {
                            "ready" => p.ready = Some(v),
                            "registered" => p.registered = Some(v),
                            "cloudProviderTarget" => p.target = Some(v),
                            "minSize" => p.min = Some(v),
                            "maxSize" => p.max = Some(v),
                            _ => {}
                        }
                    }
                }
                None if !groups => out.health = word,
                None => {}
            }
        } else if let Some(rest) = l.strip_prefix("ScaleUp:") {
            let word = rest.split_whitespace().next().unwrap_or("").to_string();
            match out.pools.last_mut().filter(|_| groups) {
                Some(p) => p.scale_up = word,
                None if !groups => out.scale_up = word,
                None => {}
            }
        }
    }
    seen.then_some(out)
}

/// A small reader of block YAML as the cluster autoscaler writes it: every value with its path ("nodeGroups.0.name",
/// "clusterWide.health.status"). Lists count from 0. Flow style (`{a: 1}`) is kept as it's written.
pub(super) fn yaml_paths(t: &str) -> Vec<(String, String)> {
    // (indent, part of the path, an item of a list).
    let mut stack: Vec<(usize, String, bool)> = vec![];
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut out = vec![];
    let path = |s: &[(usize, String, bool)]| s.iter().map(|x| x.1.as_str()).collect::<Vec<_>>().join(".");
    for raw in t.lines() {
        let body = raw.trim_start();
        if body.is_empty() || body.starts_with('#') || body == "---" {
            continue;
        }
        let mut indent = raw.len() - body.len();
        let mut l = body;
        if let Some(rest) = l.strip_prefix("- ").or(if l == "-" { Some("") } else { None }) {
            while stack.last().is_some_and(|x| x.0 > indent || (x.0 == indent && x.2)) {
                stack.pop();
            }
            let p = path(&stack);
            let n = counts.entry(p.clone()).or_insert(0);
            stack.push((indent, n.to_string(), true));
            *n += 1;
            indent += 2;
            l = rest.trim_start();
            if l.is_empty() {
                continue;
            }
        } else {
            while stack.last().is_some_and(|x| x.0 >= indent) {
                stack.pop();
            }
        }
        let Some((k, v)) = l.split_once(':') else { continue };
        let (k, v) = (k.trim().trim_matches('"'), v.trim());
        if v.is_empty() {
            stack.push((indent, k.to_string(), false));
            // A new map under this key starts its list count again.
            let p = path(&stack);
            counts.remove(&p);
        } else {
            let p = path(&stack);
            let v = v.trim_matches('"').trim_matches('\'');
            out.push((if p.is_empty() { k.to_string() } else { format!("{p}.{k}") }, v.to_string()));
        }
    }
    out
}

/// The newer status, YAML (cluster autoscaler 1.30 and later).
fn ca_yaml(t: &str) -> Option<CaStatus> {
    let all = yaml_paths(t);
    let get = |p: &str| all.iter().find(|x| x.0 == p).map(|x| x.1.clone());
    let num = |p: &str| get(p).and_then(|v| v.parse::<i64>().ok());
    if !all.iter().any(|x| x.0.starts_with("clusterWide.") || x.0.starts_with("nodeGroups.") || x.0 == "autoscalerStatus") {
        return None;
    }
    let mut out = CaStatus { health: get("clusterWide.health.status").unwrap_or_default(), scale_up: get("clusterWide.scaleUp.status").unwrap_or_default(), pools: vec![] };
    let mut i = 0;
    while let Some(name) = get(&format!("nodeGroups.{i}.name")) {
        let g = |p: &str| format!("nodeGroups.{i}.{p}");
        let msg = [get(&g("scaleUp.backoffInfo.errorCode")), get(&g("scaleUp.backoffInfo.errorMessage"))].into_iter().flatten().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(": ");
        out.pools.push(Pool {
            name,
            from: "Cluster Autoscaler".into(),
            min: num(&g("health.minSize")),
            max: num(&g("health.maxSize")),
            ready: num(&g("health.nodeCounts.registered.ready")),
            registered: num(&g("health.nodeCounts.registered.total")),
            target: num(&g("health.cloudProviderTarget")),
            health: get(&g("health.status")).unwrap_or_default(),
            scale_up: get(&g("scaleUp.status")).unwrap_or_default(),
            note: msg,
            ..Default::default()
        });
        i += 1;
    }
    Some(out)
}

/// The cluster autoscaler's status in either of its forms; None when it's neither.
pub(super) fn ca_status(t: &str) -> Option<CaStatus> {
    ca_yaml(t).or_else(|| ca_plain(t))
}

/// "2026-12-07 09:58:49.069358 +0000 UTC" (how the autoscaler writes times) in Unix seconds.
pub(super) fn ca_time(s: &str) -> Option<i64> {
    let s = s.trim().trim_matches('"');
    let (day, rest) = s.split_once(' ')?;
    let clock = rest.split([' ', '.']).next()?;
    kube::parse_time(&format!("{day}T{clock}Z"))
}

/// A Karpenter NodePool: its limits against what it has.
pub(super) fn karpenter_pool(o: &Value) -> Pool {
    let has = &o["status"]["resources"];
    let q = |k: &str, v: &Value| -> f64 {
        let t = v.as_str().map(String::from).or(v.as_f64().map(|n| n.to_string())).unwrap_or_default();
        if k == "cpu" { resources::cpu_milli(&t) } else { resources::mem_bytes(&t) }
    };
    let mut limits: Vec<(String, f64, f64)> = o["spec"]["limits"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), q(k, &has[k.as_str()]), q(k, v))).collect();
    limits.sort_by(|a, b| a.0.cmp(&b.0));
    let nodes = has["nodes"].as_str().and_then(|n| n.parse().ok()).or(has["nodes"].as_i64());
    let not_ready = pod::cond(o, "Ready").filter(|c| c["status"] == "False").map(cond_msg);
    Pool { name: name_of(o).into(), from: "Karpenter".into(), registered: nodes, limits, not_ready, ..Default::default() }
}

/// An amount of a resource in words.
fn amount(res: &str, v: f64) -> String {
    match res {
        "cpu" => hive::cores(v),
        "memory" | "ephemeral-storage" => gib(v),
        "nodes" => many(v.round() as i64, "node"),
        _ => format!("{}", v.round() as i64),
    }
}

/// How far a pool can still grow, in words.
pub(super) fn pool_left(p: &Pool) -> String {
    if p.from == "Karpenter" {
        if p.limits.is_empty() {
            return "no limit set".into();
        }
        return p.limits.iter().map(|(r, used, lim)| if lim - used <= 0.0 { format!("{r}: none") } else { format!("{r} {}", amount(r, lim - used)) }).collect::<Vec<_>>().join(", ");
    }
    match (p.max, p.target.or(p.registered)) {
        (Some(max), Some(n)) if max > n => many(max - n, "node"),
        (Some(_), Some(_)) => "no more nodes".into(),
        _ => "not known".into(),
    }
}

/// A node pool in words.
pub(super) fn pool_says(p: &Pool) -> Says {
    if p.from == "Karpenter" {
        if let Some(m) = &p.not_ready {
            return says(Tone::Danger, "not ready", m.clone());
        }
        if p.limits.is_empty() {
            return says(Tone::Muted, "no ceiling set", "it grows as far as the cloud lets it");
        }
        let full: Vec<&str> = p.limits.iter().filter(|l| l.2 > 0.0 && l.1 >= l.2).map(|l| l.0.as_str()).collect();
        if !full.is_empty() || p.limits.iter().any(|l| l.2 <= 0.0) {
            let what = if full.is_empty() { p.limits.iter().filter(|l| l.2 <= 0.0).map(|l| l.0.as_str()).collect::<Vec<_>>().join(", ") } else { full.join(", ") };
            return says(Tone::Warning, format!("at its ceiling: {what}"), "it can't add nodes; pods that don't fit elsewhere wait");
        }
        let near: Vec<&str> = p.limits.iter().filter(|l| l.1 / l.2 >= 0.9).map(|l| l.0.as_str()).collect();
        if !near.is_empty() {
            return says(Tone::Warning, format!("near its ceiling: {}", near.join(", ")), "more than 90% of its limit is in use");
        }
        return says(Tone::Success, "room to grow", "");
    }
    let n = p.target.or(p.registered);
    if p.scale_up == "Backoff" {
        return says(Tone::Danger, "can't add nodes: backing off", if p.note.is_empty() { "a scale-up failed; the autoscaler waits before it tries again".to_string() } else { p.note.clone() });
    }
    if p.health == "Unhealthy" {
        return says(Tone::Danger, "unhealthy", format!("{} of {} nodes ready", p.ready.map(|x| x.to_string()).unwrap_or("?".into()), p.registered.map(|x| x.to_string()).unwrap_or("?".into())));
    }
    if let (Some(max), Some(n)) = (p.max, n) {
        if n >= max {
            return says(Tone::Warning, format!("at its ceiling ({max} nodes)"), "it can't add nodes; pods that don't fit elsewhere wait");
        }
    }
    if p.scale_up == "InProgress" {
        return says(Tone::Info, "adding nodes", "");
    }
    match (p.max, n) {
        (Some(max), Some(n)) => says(Tone::Success, format!("room for {}", more(max - n, "node")), ""),
        _ => says(Tone::Muted, "ceiling not known", "the status doesn't say its size"),
    }
}

/// The config maps named `cluster-autoscaler-status`, in the namespaces this account may read: their namespace,
/// status text and when it was written. Nothing else of them is kept.
fn ca_fetch(k: &Kubectl, ctx: &str, reach: &scope::Reach, seen: &[String]) -> Result<String, String> {
    let sel = format!("--field-selector=metadata.name={CA_MAP}");
    let mut found = vec![];
    for t in reach.each(k, ctx, false, seen, |ns| scope::get_args(ctx, "configmaps", ns, &[&sel, "-o", "json"]))? {
        for o in kube::parse_items(&t)? {
            found.push(serde_json::json!({ "ns": o["metadata"]["namespace"], "status": o["data"]["status"], "at": o["metadata"]["annotations"]["cluster-autoscaler.kubernetes.io/last-updated"] }));
        }
    }
    found.sort_by(|a, b| a["ns"].as_str().cmp(&b["ns"].as_str()));
    Ok(serde_json::json!({ "found": found, "some": reach.limit(k, ctx, false).is_some() }).to_string())
}

/// One line of the workloads' table.
struct Line {
    ctx: String,
    ns: String,
    /// "Deployment web".
    target: String,
    /// "HPA", "KEDA", "KEDA job".
    by: &'static str,
    name: String,
    says: Says,
    cur: Option<i64>,
    want: Option<i64>,
    min: Option<i64>,
    max: Option<i64>,
    metrics: Vec<(String, Option<f64>, Option<f64>, String)>,
    /// A scaled object's or job's trigger types ("cpu", "kafka").
    triggers: Vec<String>,
    /// More for its tip: what its triggers, authentications and conditions say.
    detail: Vec<String>,
    go: Option<Go>,
}

/// A scaled object's or job's trigger types, sorted, each once.
pub(super) fn keda_triggers(o: &Value) -> Vec<String> {
    let mut v: Vec<String> = o["spec"]["triggers"].as_array().into_iter().flatten().filter_map(|t| t["type"].as_str().map(String::from)).collect();
    v.sort();
    v.dedup();
    v
}

/// (triggers active, triggers) as KEDA's status counts them, when it says.
pub(super) fn trigger_activity(o: &Value) -> Option<(usize, usize)> {
    let act: Vec<bool> = o["status"]["triggersActivity"].as_object().into_iter().flatten().map(|(_, v)| v["isActive"] == true).collect();
    (!act.is_empty()).then(|| (act.iter().filter(|a| **a).count(), act.len()))
}

/// What a scaled object or job says besides its one line, for the tip: its triggers and which are active, when it
/// was last active, the authentications they log in with, and what its conditions say (a scaler's own error text).
pub(super) fn keda_detail(o: &Value, now: i64) -> Vec<String> {
    let mut v = vec![];
    let kinds = keda_triggers(o);
    if !kinds.is_empty() {
        v.push(format!("Triggers: {}", kinds.join(", ")));
    }
    if let Some((a, n)) = trigger_activity(o) {
        v.push(format!("{a} of {} active now", many(n as i64, "trigger")));
    }
    if let Some(t) = pod::time_of(&o["status"]["lastActiveTime"]) {
        v.push(format!("Last active {}", ago(now, Some(t))));
    }
    let auth: Vec<String> = opinfra::auth_refs(o).into_iter().map(|a| format!("{} ({})", a.name, if a.kind == "TriggerAuthentication" { "in its namespace" } else { "whole cluster" })).collect();
    if !auth.is_empty() {
        v.push(format!("Logs in with: {}", auth.join(", ")));
    }
    // The conditions that say something is wrong or held, in KEDA's own words.
    for (t, bad) in [("Ready", "False"), ("Fallback", "True"), ("Paused", "True")] {
        if let Some(c) = pod::cond(o, t).filter(|c| c["status"] == bad) {
            let m = cond_msg(c);
            if !m.is_empty() {
                v.push(format!("{t}: {}", truncate(&m, 300)));
            }
        }
    }
    v
}

impl KubedogApp {
    /// The tabs there are: each one's superpower is found (or On) and not Off. None: the sidebar has no entry.
    pub(super) fn scaling_tabs(&self) -> Vec<ScaleTab> {
        let mut v = vec![];
        if self.power_shown("autoscaling") {
            v.push(ScaleTab::Workloads);
        }
        if self.power_shown("keda") {
            v.push(ScaleTab::Keda);
        }
        v
    }

    /// The tab that's open: the one chosen, or the first there is when that one isn't (KEDA switched off while open).
    pub(super) fn scaling_tab(&self) -> ScaleTab {
        let tabs = self.scaling_tabs();
        if tabs.contains(&self.powers.scaling.tab) { self.powers.scaling.tab } else { tabs.first().copied().unwrap_or_default() }
    }

    /// KEDA's old page is the KEDA tab: a link, a saved page or a favourite that names it lands there.
    pub(super) fn keda_alias(&mut self, v: View) -> View {
        if powers::power_of(v) == Some("keda") {
            self.powers.scaling.tab = ScaleTab::Keda;
            return View::Autoscaling;
        }
        v
    }

    pub(super) fn scaling_kinds(&self) -> Vec<Kind> {
        match self.scaling_tab() {
            ScaleTab::Keda => if self.power_off("keda") { vec![] } else { vec![Kind::Pods] },
            ScaleTab::Workloads => if self.power_off("autoscaling") { vec![] } else { vec![Kind::HorizontalPodAutoscalers, Kind::Deployments, Kind::StatefulSets] },
        }
    }

    fn ca_key(ctx: &str) -> String {
        format!("ca|{ctx}")
    }

    /// Besides the lists: KEDA's objects (when its superpower isn't off), Karpenter's NodePools, and the cluster
    /// autoscaler's status config map.
    pub(super) fn refresh_scaling(&mut self, force: bool) {
        // A workload's own page says what scales it, KEDA's scaled objects too.
        let work = self.selected.is_some() && matches!(self.view, View::Resource(Kind::Deployments | Kind::StatefulSets));
        if work && !self.power_off("keda") {
            self.read_custom(SO, 60, force);
        }
        if self.view != View::Autoscaling {
            return;
        }
        if self.scaling_tab() == ScaleTab::Keda {
            if !self.power_off("keda") {
                for k in [SO, SJ, TA, CTA] {
                    self.read_custom(k, 60, force);
                }
            }
            return;
        }
        if self.power_off("autoscaling") {
            return;
        }
        if !self.power_off("keda") {
            self.read_custom(SO, 60, force);
            self.read_custom(SJ, 60, force);
        }
        self.read_custom(NODEPOOLS, 60, force);
        for c in self.active.clone() {
            let ctx = c.clone();
            let (reach, seen) = (self.reach(&c), self.namespaces.get(&c).cloned().unwrap_or_default());
            self.ask(&Self::ca_key(&c), 60, force, move |k| ca_fetch(k, &ctx, &reach, &seen));
        }
    }

    pub(super) fn scaling_ready(&self) -> bool {
        let crds = |c: &String| self.lists.get(&Self::list_key(c, Kind::CustomResourceDefinitions));
        let custom_done = |c: &String, key: &str| {
            let has = crds(c).map(|l| l.items.iter().any(|o| o["metadata"]["name"].as_str() == Some(key))).unwrap_or(false);
            !has || self.crd_index(key).map(|i| self.lists.get(&Self::custom_list_key(c, &self.crds[i as usize])).map(|l| l.fetched.is_some() || l.error.is_some()).unwrap_or(false)).unwrap_or(false)
        };
        let tab = self.scaling_tab();
        // The tabs depend on what the probe found.
        self.active.iter().all(|c| {
            (self.demo || self.powers_probed(c))
                && crds(c).map(|l| l.fetched.is_some() || l.error.is_some()).unwrap_or(false)
                && if tab == ScaleTab::Keda {
                    self.lists.get(&Self::list_key(c, Kind::Pods)).map(|l| l.fetched.is_some() || l.error.is_some()).unwrap_or(false) && [SO, SJ, TA, CTA].iter().all(|k| custom_done(c, k))
                } else {
                    [Kind::HorizontalPodAutoscalers, Kind::Deployments, Kind::StatefulSets].iter().all(|k| self.lists.get(&Self::list_key(c, *k)).map(|l| l.fetched.is_some() || l.error.is_some()).unwrap_or(false))
                        && self.answer(&Self::ca_key(c)).is_some()
                        && [SO, SJ, NODEPOOLS].iter().all(|k| custom_done(c, k))
                }
        })
    }

    /// Replicas a workload has now, when its list was read.
    fn replicas_of(&self, ctx: &str, ns: &str, kind: &str, name: &str) -> Option<i64> {
        let k = workload::kind_named(kind)?;
        self.refs(ctx, k, ns)?.into_iter().find(|o| name_of(o) == name).and_then(|o| o["spec"]["replicas"].as_i64().or(Some(1)))
    }

    /// The HPA KEDA made for a scaled object.
    fn keda_hpa<'a>(&'a self, ctx: &str, so: &Value) -> Option<&'a Value> {
        let named = so["status"]["hpaName"].as_str();
        self.refs(ctx, Kind::HorizontalPodAutoscalers, ns_of(so))?.into_iter().find(|h| Some(name_of(h)) == named || h["metadata"]["labels"]["scaledobject.keda.sh/name"].as_str() == Some(name_of(so)))
    }

    /// The one-line verdict of what scales this workload, for its own page: (what, its name, words), each autoscaler.
    pub(super) fn scalers_of(&self, ctx: &str, ns: &str, kind: &str, name: &str) -> Vec<(&'static str, String, Says, Option<Selected>)> {
        let mut out = vec![];
        let keda = !self.power_off("keda");
        let hpas = self.refs(ctx, Kind::HorizontalPodAutoscalers, ns).unwrap_or_default();
        for so in self.op_all(ctx, SO).iter().filter(|o| keda && ns_of(o) == ns) {
            let t = &so["spec"]["scaleTargetRef"];
            if t["kind"].as_str().unwrap_or("Deployment") == kind && t["name"].as_str() == Some(name) {
                let h = self.keda_hpa(ctx, so);
                let s = keda_says(so, h, self.replicas_of(ctx, ns, kind, name));
                out.push(("KEDA", name_of(so).to_string(), s, h.map(|h| Selected { ctx: ctx.into(), kind: Kind::HorizontalPodAutoscalers, ns: ns.into(), name: name_of(h).into() })));
            }
        }
        for h in hpas {
            let t = &h["spec"]["scaleTargetRef"];
            let by_keda = keda && h["metadata"]["labels"]["scaledobject.keda.sh/name"].is_string() && out.iter().any(|x| x.3.as_ref().is_some_and(|s| s.name == name_of(h)));
            if t["kind"] == kind && t["name"].as_str() == Some(name) && !by_keda {
                out.push(("HPA", name_of(h).to_string(), hpa_says(h), Some(Selected { ctx: ctx.into(), kind: Kind::HorizontalPodAutoscalers, ns: ns.into(), name: name_of(h).into() })));
            }
        }
        out
    }

    fn scaling_lines(&self) -> Vec<Line> {
        let mut out = vec![];
        let now = kube::now_secs();
        let keda = !self.power_off("keda");
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            let mut taken: HashSet<String> = HashSet::new();
            if keda {
                for so in self.op_all(c, SO).iter().filter(|o| self.ns_ok(ns_of(o))) {
                    let (spec, t) = (&so["spec"], &so["spec"]["scaleTargetRef"]);
                    let kind = t["kind"].as_str().unwrap_or("Deployment");
                    let h = self.keda_hpa(c, so);
                    if let Some(h) = h {
                        taken.insert(format!("{}/{}", ns_of(h), name_of(h)));
                    }
                    let cur = self.replicas_of(c, ns_of(so), kind, t["name"].as_str().unwrap_or("")).or(h.and_then(|h| h["status"]["currentReplicas"].as_i64()));
                    out.push(Line {
                        ctx: c.clone(),
                        ns: ns_of(so).into(),
                        target: format!("{kind} {}", text(&t["name"])),
                        by: "KEDA",
                        name: name_of(so).into(),
                        says: keda_says(so, h, cur),
                        cur,
                        want: h.and_then(|h| h["status"]["desiredReplicas"].as_i64()),
                        min: Some(spec["minReplicaCount"].as_i64().unwrap_or(0)),
                        max: Some(spec["maxReplicaCount"].as_i64().unwrap_or(100)),
                        metrics: h.map(objects::hpa_metrics).unwrap_or_default(),
                        triggers: keda_triggers(so),
                        detail: keda_detail(so, now),
                        go: self.custom_go(c, SO, so),
                    });
                }
                for sj in self.op_all(c, SJ).iter().filter(|o| self.ns_ok(ns_of(o))) {
                    out.push(Line {
                        ctx: c.clone(),
                        ns: ns_of(sj).into(),
                        target: "Jobs".into(),
                        by: "KEDA job",
                        name: name_of(sj).into(),
                        says: keda_job_says(sj),
                        cur: None,
                        want: None,
                        min: sj["spec"]["minReplicaCount"].as_i64(),
                        max: Some(sj["spec"]["maxReplicaCount"].as_i64().unwrap_or(100)),
                        metrics: vec![],
                        triggers: keda_triggers(sj),
                        detail: keda_detail(sj, now),
                        go: self.custom_go(c, SJ, sj),
                    });
                }
            }
            for h in self.refs(c, Kind::HorizontalPodAutoscalers, "").unwrap_or_default().into_iter().filter(|h| self.ns_ok(ns_of(h))) {
                if taken.contains(&format!("{}/{}", ns_of(h), name_of(h))) {
                    continue;
                }
                let (spec, st, t) = (&h["spec"], &h["status"], &h["spec"]["scaleTargetRef"]);
                out.push(Line {
                    ctx: c.clone(),
                    ns: ns_of(h).into(),
                    target: format!("{} {}", text(&t["kind"]), text(&t["name"])),
                    by: "HPA",
                    // KEDA's own objects weren't read (switched off, or not seen): say who made it.
                    name: match h["metadata"]["labels"]["scaledobject.keda.sh/name"].as_str() { Some(_) => format!("{} (made by KEDA)", name_of(h)), None => name_of(h).into() },
                    says: hpa_says(h),
                    cur: st["currentReplicas"].as_i64(),
                    want: st["desiredReplicas"].as_i64(),
                    min: Some(spec["minReplicas"].as_i64().unwrap_or(1)),
                    max: spec["maxReplicas"].as_i64(),
                    metrics: objects::hpa_metrics(h),
                    triggers: vec![],
                    detail: vec![],
                    go: Some(obj(c, Kind::HorizontalPodAutoscalers, ns_of(h), name_of(h))),
                });
            }
        }
        // Two autoscalers on one workload pull against each other.
        let keys: Vec<String> = out.iter().map(|l| if l.by == "KEDA job" { format!("job|{}|{}|{}", l.ctx, l.ns, l.name) } else { format!("{}|{}|{}", l.ctx, l.ns, l.target) }).collect();
        for (l, two) in out.iter_mut().zip(doubled(&keys)) {
            if two {
                l.says = says(Tone::Danger, "two autoscalers on one workload", format!("they pull its replicas against each other; was {}", l.says.words));
            }
        }
        out
    }

    /// Node pools per cluster, and what's said about each cluster's autoscaler: (pools, notes).
    fn scaling_pools(&self) -> (Vec<(String, Pool, Option<Go>)>, Vec<String>) {
        let mut pools = vec![];
        let mut notes = vec![];
        let multi = self.active.len() > 1;
        let now = kube::now_secs();
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            let pre = if multi { format!("{}: ", ctx_label(c)) } else { String::new() };
            let mut any = false;
            let mut limited = false;
            match self.answer(&Self::ca_key(c)) {
                Some(Ok(v)) => {
                    for f in v["found"].as_array().into_iter().flatten() {
                        any = true;
                        let ns = text(&f["ns"]);
                        let go = Some(obj(c, Kind::ConfigMaps, &ns, CA_MAP));
                        match f["status"].as_str().and_then(ca_status) {
                            Some(s) => {
                                let at = f["at"].as_str().and_then(ca_time);
                                let old = at.is_some_and(|t| now - t > 600);
                                notes.push(format!(
                                    "{pre}Cluster autoscaler in {ns}: {}{}, status written {}{}",
                                    if s.health.is_empty() { "health not said".to_string() } else { s.health.to_lowercase() },
                                    if s.scale_up.is_empty() { String::new() } else { format!(", scale-up {}", split_words(&s.scale_up)) },
                                    ago(now, at),
                                    if old { ": it may not be running" } else { "" }
                                ));
                                if s.pools.is_empty() {
                                    notes.push(format!("{pre}Its status names no node groups."));
                                }
                                pools.extend(s.pools.into_iter().map(|p| (c.clone(), p, go.clone())));
                            }
                            None => notes.push(format!("{pre}Config map {ns}/{CA_MAP} is there, but its status couldn't be read.")),
                        }
                    }
                    limited = v["found"].as_array().map(|a| a.is_empty()).unwrap_or(true) && v["some"] == true;
                }
                Some(Err(e)) => notes.push(format!("{pre}The cluster autoscaler's status couldn't be read ({}).", if is_refusal(e) { "your account can't read config maps".to_string() } else { truncate(e, 160) })),
                None => notes.push(format!("{pre}Reading the cluster autoscaler's status…")),
            }
            if let Some(i) = self.crd_index(NODEPOOLS) {
                match self.lists.get(&Self::custom_list_key(c, &self.crds[i as usize])) {
                    Some(l) if l.fetched.is_some() => {
                        for o in &l.items {
                            any = true;
                            pools.push((c.clone(), karpenter_pool(o), self.custom_go(c, NODEPOOLS, o)));
                        }
                    }
                    Some(l) if l.error.is_some() => {
                        any = true;
                        notes.push(format!("{pre}Karpenter's NodePools couldn't be read ({}).", if l.error.as_deref().map(is_refusal).unwrap_or(false) { "your account can't see them" } else { "an error" }));
                    }
                    _ => {}
                }
            }
            let asked = self.answer(&Self::ca_key(c)).is_some();
            if limited && !any {
                notes.push(format!("{pre}No node autoscaler found in the namespaces your account may read. The cluster autoscaler's status is usually in kube-system; whether there is one isn't known."));
            } else if limited {
                notes.push(format!("{pre}No cluster autoscaler status in the namespaces your account may read (it's usually in kube-system)."));
            } else if !any && asked && !matches!(self.answer(&Self::ca_key(c)), Some(Err(_))) {
                notes.push(format!("{pre}No node autoscaler found: no {CA_MAP} config map and no Karpenter NodePools. Nodes are added by hand, or by something outside the cluster that Kubedog doesn't ask."));
            }
        }
        (pools, notes)
    }

    pub(super) fn scaling_view(&mut self, ui: &mut Ui) {
        let tabs = self.scaling_tabs();
        if tabs.is_empty() {
            self.header(ui, false, None, false);
            said(ui, "Autoscaling is switched off in Settings > Superpowers.", TEXT_SUBTLE());
            return;
        }
        // For pictures: KUBEDOG_SHOT_TAB=keda (or 1) opens the KEDA tab.
        if self.screenshot.is_some() && self.view == View::Autoscaling {
            if let Some(t) = std::env::var("KUBEDOG_SHOT_TAB").ok().and_then(|t| tabs.iter().copied().find(|x| x.label().eq_ignore_ascii_case(&t) || (t == "1" && *x == ScaleTab::Keda))) {
                if self.powers.scaling.tab != t {
                    self.powers.scaling.tab = t;
                    self.refresh_current(false);
                }
            }
        }
        self.header(ui, true, Some("Autoscaling".into()), true);
        let at = self.scaling_tab();
        // One tab is no tab: the strip is only there when there are two.
        if tabs.len() > 1 {
            let labels: Vec<&str> = tabs.iter().map(|t| t.label()).collect();
            let mut i = tabs.iter().position(|t| *t == at).unwrap_or(0);
            ui.horizontal(|ui| incident::tab_strip(ui, &labels, &mut i));
            if tabs[i] != at {
                self.powers.scaling.tab = tabs[i];
                self.refresh_current(false);
            }
        }
        ui.add_space(8.0);
        match self.scaling_tab() {
            ScaleTab::Workloads => self.scaling_workloads(ui),
            ScaleTab::Keda => {
                let mut go = None;
                self.page_scroll().id_salt("autoscaling-keda").show(ui, |ui| {
                    go = self.keda_tab(ui);
                    ui.add_space(20.0);
                });
                if let Some(g) = go {
                    self.go_to(g);
                }
            }
        }
    }

    /// The Autoscalers tab: what scales each workload, and the node pools.
    fn scaling_workloads(&mut self, ui: &mut Ui) {
        let lines = self.scaling_lines();
        let (pools, pool_notes) = self.scaling_pools();
        let shown: Vec<String> = self.active.iter().filter(|c| self.ctx_shown(c)).cloned().collect();
        let multi = self.active.len() > 1;
        let mut notes = vec![];
        let mut gone: Vec<String> = shown.iter().flat_map(|c| [Kind::HorizontalPodAutoscalers].into_iter().filter_map(|k| self.missing(c, k).map(|m| if multi { format!("{} ({m})", ctx_label(c)) } else { m }))).collect();
        if !self.power_off("keda") {
            for key in [SO, SJ] {
                if let Some(m) = self.op_missing(key).filter(|m| !m.starts_with("Not installed") && !m.starts_with("Reading what")) {
                    gone.push(m);
                }
            }
        }
        gone.dedup();
        if !gone.is_empty() {
            notes.push(format!("Not all could be read, so not every autoscaler is here: {}.", gone.join("; ")));
        }
        if self.power_off("keda") {
            notes.push("KEDA is switched off in Settings > Superpowers: its scaled objects aren't read; the HPAs it makes show as plain HPAs.".into());
        }
        for c in &shown {
            if self.some_namespaces(c) {
                notes.push(format!("{}Only some namespaces are read; autoscalers in others aren't here.", if multi { format!("{}: ", ctx_label(c)) } else { String::new() }));
            }
        }
        let count = |f: &dyn Fn(&Line) -> bool| lines.iter().filter(|l| f(l)).count();
        let cant = count(&|l| l.says.tone == Tone::Danger);
        let at_max = count(&|l| l.says.words.starts_with("at its maximum"));
        let zero = count(&|l| l.says.words == "scaled to zero");
        let ceiling = pools.iter().filter(|p| pool_says(&p.1).words.starts_with("at its ceiling")).count();
        let bad_pools = pools.iter().filter(|p| pool_says(&p.1).tone == Tone::Danger).count();
        let mut parts = vec![];
        if cant > 0 {
            parts.push(format!("{} can't scale", many(cant as i64, "autoscaler")));
        }
        if at_max > 0 {
            parts.push(format!("{at_max} at {} maximum", if at_max == 1 { "its" } else { "their" }));
        }
        if bad_pools + ceiling > 0 {
            parts.push(format!("{} can't grow", many((bad_pools + ceiling) as i64, "node pool")));
        }
        let (tone, head) = if cant > 0 || bad_pools > 0 {
            (Tone::Danger, parts.join(", "))
        } else if !parts.is_empty() {
            (Tone::Warning, parts.join(", "))
        } else if lines.is_empty() && pools.is_empty() {
            (Tone::Muted, if gone.is_empty() { "No autoscalers here".to_string() } else { "No autoscalers could be read".to_string() })
        } else {
            (Tone::Success, format!("{} with room to grow", if lines.is_empty() { many(pools.len() as i64, "node pool") } else { many(lines.len() as i64, "autoscaler") }))
        };
        let facts = vec![
            Fact::new("Autoscalers", lines.len().to_string()),
            Fact::new("HPA", count(&|l| l.by == "HPA").to_string()),
            Fact::new("KEDA", count(&|l| l.by != "HPA").to_string()),
            Fact::new("At maximum", at_max.to_string()),
            Fact::new("Scaled to zero", zero.to_string()),
            Fact::new("Node pools", pools.len().to_string()),
            Fact::new("At ceiling", ceiling.to_string()),
        ];
        let mut go: Option<Go> = None;
        self.page_scroll().id_salt("autoscaling").show(ui, |ui| {
            face::show(ui, &Face { tone, head, sub: "what scales each workload and how far it can go; node pools against their ceiling".into(), notes, pills: vec![], facts }, Side::None);
            ui.add_space(10.0);
            self.bad_switch(ui);
            let any_keda = lines.iter().any(|l| l.by != "HPA");
            let mut items: Vec<Item> = lines
                .iter()
                .map(|l| {
                    let what = match l.target.split_once(' ') {
                        Some(("Deployment", n)) => n.to_string(),
                        Some((k, n)) => format!("{n} ({k})"),
                        None if l.by == "KEDA job" => format!("{} (jobs)", l.name),
                        None => l.target.clone(),
                    };
                    let full = if multi { format!("{} · {}/{what}", ctx_label(&l.ctx), l.ns) } else { format!("{}/{what}", l.ns) };
                    let reps = match (l.cur, l.want) {
                        (Some(c), Some(w)) if c != w => format!("{c} → {w}"),
                        (Some(c), _) => c.to_string(),
                        _ => "-".into(),
                    };
                    let range = match (l.min, l.max) {
                        (Some(a), Some(b)) => format!("{a}–{b}"),
                        (None, Some(b)) => format!("up to {b}"),
                        _ => "-".into(),
                    };
                    let mut tip = vec![format!("{}/{}", l.ns, l.target), format!("{} {}: {}", l.by, l.name, l.says.words)];
                    if !l.says.why.is_empty() {
                        tip.push(truncate(&l.says.why, 400));
                    }
                    tip.push(format!("Replicas now {}, wanted {}, range {range}", l.cur.map(|x| x.to_string()).unwrap_or("not known".into()), l.want.map(|x| x.to_string()).unwrap_or("not known".into())));
                    tip.extend(l.metrics.iter().map(|m| format!("{}: {}", m.0, m.3)));
                    tip.extend(l.detail.iter().cloned());
                    let mut cells = vec![full, l.says.words.clone(), format!("{} {}", l.by, l.name)];
                    // KEDA's triggers have a column when there is anything of KEDA's to show.
                    if any_keda {
                        cells.push(if l.triggers.is_empty() { "-".into() } else { l.triggers.join(", ") });
                    }
                    cells.extend([reps, range, metric_cell(&l.metrics)]);
                    Item::new(l.says.tone, cells).tip(tip.join("\n")).go(l.go.clone())
                })
                .collect();
            items = self.op_filter(items);
            worst_first(&mut items);
            let none = if gone.is_empty() { "None.".to_string() } else { format!("None that could be read: {}.", gone.join("; ")) };
            let heads: &[(&str, f32)] = if any_keda {
                &[("Workload", 0.22), ("State", 0.19), ("Autoscaler", 0.15), ("Triggers", 0.11), ("Replicas", 0.07), ("Min–max", 0.07), ("Closest metric", 0.19)]
            } else {
                &[("Workload", 0.24), ("State", 0.2), ("Autoscaler", 0.17), ("Replicas", 0.08), ("Min–max", 0.08), ("Closest metric", 0.23)]
            };
            go = table(ui, &format!("Workloads ({})", items.len()), "what needs a look first; open one for its metrics, triggers and what KEDA says", heads, &items, 400, &none).or(go.take());
            ui.add_space(10.0);
            let mut items: Vec<Item> = pools
                .iter()
                .map(|(c, p, g)| {
                    let s = pool_says(p);
                    let full = if multi { format!("{} · {}", ctx_label(c), p.name) } else { p.name.clone() };
                    let nodes = if p.from == "Karpenter" {
                        p.registered.map(|n| n.to_string()).unwrap_or("-".into())
                    } else {
                        let mut t = format!("{} of {}", p.ready.map(|x| x.to_string()).unwrap_or("?".into()), p.registered.map(|x| x.to_string()).unwrap_or("?".into()));
                        if let Some(tg) = p.target.filter(|tg| Some(*tg) != p.registered) {
                            t.push_str(&format!(", asked {tg}"));
                        }
                        t
                    };
                    let ceiling = if p.from == "Karpenter" {
                        if p.limits.is_empty() { "none".to_string() } else { p.limits.iter().map(|(r, u, l)| if *l > 0.0 { format!("{r} {:.0}% of {}", u / l * 100.0, amount(r, *l)) } else { format!("{r} 0") }).collect::<Vec<_>>().join(", ") }
                    } else {
                        match (p.min, p.max) {
                            (Some(a), Some(b)) => format!("{a}–{b} nodes"),
                            (None, Some(b)) => format!("up to {b} nodes"),
                            _ => "not known".into(),
                        }
                    };
                    let mut tip = vec![format!("{full} ({})", p.from), s.words.clone()];
                    if !s.why.is_empty() {
                        tip.push(truncate(&s.why, 400));
                    }
                    if p.from != "Karpenter" {
                        tip.push(format!("Ready {} of {} registered; the cloud is asked for {}", p.ready.map(|x| x.to_string()).unwrap_or("?".into()), p.registered.map(|x| x.to_string()).unwrap_or("?".into()), p.target.map(|x| x.to_string()).unwrap_or("not known".into())));
                    }
                    tip.push(format!("Ceiling: {ceiling}"));
                    for (r, u, l) in &p.limits {
                        tip.push(format!("{r}: {} in use of {}", amount(r, *u), amount(r, *l)));
                    }
                    tip.push(format!("Can still grow by: {}", pool_left(p)));
                    Item::new(s.tone, vec![full, s.words, p.from.clone(), nodes, ceiling, pool_left(p)]).tip(tip.join("\n")).go(g.clone())
                })
                .collect();
            items = self.op_filter(items);
            worst_first(&mut items);
            go = table(ui, &format!("Node pools ({})", items.len()), "from the cluster autoscaler's status and Karpenter; no cloud is asked", &[("Node pool", 0.2), ("State", 0.2), ("Scaled by", 0.15), ("Nodes", 0.09), ("Ceiling", 0.2), ("Can still grow by", 0.16)], &items, 200, "None.").or(go.take());
            for n in &pool_notes {
                said(ui, n, TEXT_SUBTLE());
            }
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

    fn hpa(spec: Value, st: Value) -> Value {
        json!({"metadata": {"name": "web", "namespace": "shop"}, "spec": spec, "status": st})
    }

    #[test]
    fn hpa_in_words() {
        let c = |t: &str, s: &str, r: &str| json!({"type": t, "status": s, "reason": r, "message": "the message"});
        let ok = c("AbleToScale", "True", "ReadyForNewScale");
        let active = c("ScalingActive", "True", "ValidMetricFound");
        let cpu = json!([{"type": "Resource", "resource": {"name": "cpu", "target": {"type": "Utilization", "averageUtilization": 80}}}]);
        let cur = |n: i64| json!([{"type": "Resource", "resource": {"name": "cpu", "current": {"averageUtilization": n}}}]);
        let spec = json!({"minReplicas": 2, "maxReplicas": 5, "metrics": cpu});
        let at_max = hpa(spec.clone(), json!({"currentReplicas": 5, "desiredReplicas": 5, "currentMetrics": cur(120), "conditions": [ok, active, c("ScalingLimited", "True", "TooManyReplicas")]}));
        assert_eq!(hpa_says(&at_max).words, "at its maximum (5)");
        assert_eq!(hpa_says(&at_max).tone, Tone::Warning);
        let min = hpa(spec.clone(), json!({"currentReplicas": 2, "desiredReplicas": 2, "currentMetrics": cur(10), "conditions": [ok, active, c("ScalingLimited", "True", "TooFewReplicas")]}));
        assert_eq!(hpa_says(&min), says(Tone::Success, "at its minimum (2)", "the metrics would ask for fewer"));
        let blind = hpa(spec.clone(), json!({"currentReplicas": 3, "conditions": [ok, c("ScalingActive", "False", "FailedGetResourceMetric")]}));
        assert_eq!((hpa_says(&blind).tone, hpa_says(&blind).words.as_str(), hpa_says(&blind).why.as_str()), (Tone::Danger, "can't read its metric", "the message"));
        let zero = hpa(spec.clone(), json!({"currentReplicas": 0, "conditions": [ok, c("ScalingActive", "False", "ScalingDisabled")]}));
        assert_eq!(hpa_says(&zero).words, "scaled to zero");
        let stuck = hpa(spec.clone(), json!({"currentReplicas": 3, "conditions": [c("AbleToScale", "False", "FailedGetScale"), active]}));
        assert_eq!(hpa_says(&stuck).words, "can't scale: can't read its workload's replicas");
        let odd = hpa(spec.clone(), json!({"currentReplicas": 3, "conditions": [ok, c("ScalingActive", "False", "InvalidSelector")]}));
        assert_eq!(hpa_says(&odd).words, "can't scale: invalid selector");
        let up = hpa(spec.clone(), json!({"currentReplicas": 3, "desiredReplicas": 4, "currentMetrics": cur(95), "conditions": [ok, active]}));
        assert_eq!((hpa_says(&up).tone, hpa_says(&up).words.as_str()), (Tone::Info, "scaling up to 4"));
        let fine = hpa(spec.clone(), json!({"currentReplicas": 3, "desiredReplicas": 3, "currentMetrics": cur(60), "conditions": [ok, active, c("ScalingLimited", "False", "DesiredWithinRange")]}));
        assert_eq!(hpa_says(&fine), says(Tone::Success, "within its range", "room for 2 more replicas"));
        let unread = hpa(spec, json!({"currentReplicas": 3, "desiredReplicas": 3, "conditions": [ok, active]}));
        assert_eq!(hpa_says(&unread).words, "can't read its metric: cpu");
        assert_eq!(hpa_says(&hpa(json!({}), json!({}))).words, "not checked yet");
    }

    #[test]
    fn what_a_scaler_says_besides_its_line() {
        let at = pod::time_of(&json!("2026-12-17T10:00:00Z")).unwrap();
        let so = json!({
            "kind": "ScaledObject",
            "metadata": {"name": "worker", "namespace": "shop"},
            "spec": {"triggers": [{"type": "kafka", "authenticationRef": {"name": "kafka-auth"}}, {"type": "cpu"}, {"type": "kafka"}, {"type": "prometheus", "authenticationRef": {"name": "shared", "kind": "ClusterTriggerAuthentication"}}]},
            "status": {"lastActiveTime": "2026-12-17T10:00:00Z", "triggersActivity": {"a": {"isActive": true}, "b": {"isActive": false}},
                "conditions": [{"type": "Ready", "status": "False", "message": "error getting scaler: kafka broker unreachable"}, {"type": "Fallback", "status": "True", "message": "held at 3"}, {"type": "Paused", "status": "False", "message": "not shown"}]}
        });
        assert_eq!(keda_triggers(&so), vec!["cpu", "kafka", "prometheus"]);
        assert_eq!(trigger_activity(&so), Some((1, 2)));
        assert_eq!(trigger_activity(&json!({"status": {}})), None);
        assert_eq!(
            keda_detail(&so, at + 300),
            vec![
                "Triggers: cpu, kafka, prometheus",
                "1 of 2 triggers active now",
                "Last active 5m0s ago",
                "Logs in with: kafka-auth (in its namespace), shared (whole cluster)",
                "Ready: error getting scaler: kafka broker unreachable",
                "Fallback: held at 3",
            ]
        );
        // A scaled object with nothing to say has no detail.
        assert!(keda_detail(&json!({"metadata": {"name": "x"}}), at).is_empty());
    }

    #[test]
    fn keda_in_words() {
        let so = |conds: Value, ann: Value| json!({"metadata": {"name": "worker", "namespace": "shop", "annotations": ann}, "spec": {"minReplicaCount": 0, "maxReplicaCount": 10, "fallback": {"replicas": 3}}, "status": {"conditions": conds}});
        let c = |t: &str, s: &str| json!({"type": t, "status": s, "reason": "R", "message": "m"});
        let ready = || c("Ready", "True");
        assert_eq!(keda_says(&so(json!([ready()]), json!({"autoscaling.keda.sh/paused-replicas": "2"})), None, None), says(Tone::Muted, "paused", "held at 2 replicas"));
        assert_eq!(keda_says(&so(json!([ready(), c("Active", "False")]), json!({})), None, Some(0)).words, "scaled to zero");
        assert_eq!(keda_says(&so(json!([ready(), c("Fallback", "True")]), json!({})), None, Some(3)).words, "can't read its metric: on its fallback");
        let bad = json!([{"type": "Ready", "status": "False", "reason": "ScaledObjectCheckFailed", "message": "error getting scaler: prometheus query failed"}]);
        assert_eq!(keda_says(&so(bad, json!({})), None, None).words, "can't read its metric");
        let other = json!([{"type": "Ready", "status": "False", "reason": "ScaleTargetNotFound", "message": "Deployment web not found"}]);
        assert_eq!(keda_says(&so(other, json!({})), None, None).words, "can't scale: scale target not found");
        let h = hpa(json!({"minReplicas": 1, "maxReplicas": 10}), json!({"currentReplicas": 10, "desiredReplicas": 10, "conditions": [{"type": "AbleToScale", "status": "True"}, {"type": "ScalingActive", "status": "True"}, {"type": "ScalingLimited", "status": "True", "reason": "TooManyReplicas"}]}));
        assert_eq!(keda_says(&so(json!([ready(), c("Active", "True")]), json!({})), Some(&h), Some(10)).words, "at its maximum (10)");
        let calm = hpa(json!({"minReplicas": 1, "maxReplicas": 10}), json!({"currentReplicas": 1, "desiredReplicas": 1, "conditions": [{"type": "AbleToScale", "status": "True"}, {"type": "ScalingActive", "status": "True"}]}));
        assert_eq!(keda_says(&so(json!([ready(), c("Active", "False")]), json!({})), Some(&calm), Some(1)).words, "idle");
        assert_eq!(keda_says(&so(json!([]), json!({})), None, None).words, "not checked yet");
        assert_eq!(keda_job_says(&so(json!([ready(), c("Active", "True")]), json!({}))).words, "starting jobs");
        assert_eq!(keda_job_says(&so(json!([ready()]), json!({"autoscaling.keda.sh/paused": "true"}))).words, "paused");
    }

    #[test]
    fn metric_cells_and_doubles() {
        let m = vec![("cpu".to_string(), Some(40.0), Some(80.0), "40% / 80% of request".to_string()), ("queue".to_string(), Some(900.0), Some(500.0), "900 / 500".to_string())];
        assert_eq!(metric_cell(&m), "queue 900 / 500 (+1)");
        let unread = vec![m[0].clone(), ("memory".to_string(), None, Some(1.0), "unknown / 1.0Gi per pod".to_string())];
        assert_eq!(metric_cell(&unread), "memory unknown / 1.0Gi per pod (+1)", "one that can't be read comes first");
        assert_eq!(metric_cell(&[]), "-");
        assert_eq!(doubled(&["a".into(), "b".into(), "a".into()]), vec![true, false, true]);
    }

    const PLAIN: &str = "Cluster-autoscaler status at 2026-12-07 09:58:49.069358 +0000 UTC:
Cluster-wide:
  Health:      Healthy (ready=5 unready=0 (resourceUnready=0) notStarted=0 longNotStarted=0 registered=5 longUnregistered=0)
               LastProbeTime:      2026-12-07 09:58:48.1 +0000 UTC
  ScaleUp:     NoActivity (ready=5 registered=5)
  ScaleDown:   NoCandidates (candidates=0)

NodeGroups:
  Name:        pool-a
  Health:      Healthy (ready=3 unready=0 (resourceUnready=0) notStarted=0 longNotStarted=0 registered=3 longUnregistered=0 cloudProviderTarget=3 (minSize=1, maxSize=3))
               LastProbeTime:      2026-12-07 09:58:48.1 +0000 UTC
  ScaleUp:     NoActivity (ready=3 cloudProviderTarget=3)
  ScaleDown:   NoCandidates (candidates=0)

  Name:        pool-b
  Health:      Healthy (ready=2 unready=0 (resourceUnready=0) notStarted=0 longNotStarted=0 registered=2 longUnregistered=0 cloudProviderTarget=2 (minSize=0, maxSize=10))
  ScaleUp:     Backoff (ready=2 cloudProviderTarget=2)
";

    const YAML: &str = "time: 2026-12-07 09:58:49.069358 +0000 UTC
autoscalerStatus: Running
clusterWide:
  health:
    status: Healthy
    nodeCounts:
      registered:
        total: 5
        ready: 5
  scaleUp:
    status: InProgress
nodeGroups:
- name: pool-a
  health:
    status: Healthy
    nodeCounts:
      registered:
        total: 2
        ready: 2
        notStarted: 0
        unready:
          total: 0
          resourceUnready: 0
      longUnregistered: 0
    cloudProviderTarget: 3
    minSize: 1
    maxSize: 5
    lastProbeTime: \"2026-12-07T09:58:48Z\"
  scaleUp:
    status: InProgress
  scaleDown:
    status: NoCandidates
- name: pool-b
  health:
    status: Healthy
    nodeCounts:
      registered:
        total: 4
        ready: 4
    cloudProviderTarget: 4
    minSize: 1
    maxSize: 4
  scaleUp:
    status: Backoff
    backoffInfo:
      errorCode: QuotaExceeded
      errorMessage: 'not enough quota'
";

    #[test]
    fn autoscaler_status_plain() {
        let s = ca_status(PLAIN).unwrap();
        assert_eq!((s.health.as_str(), s.scale_up.as_str(), s.pools.len()), ("Healthy", "NoActivity", 2));
        let a = &s.pools[0];
        assert_eq!((a.name.as_str(), a.min, a.max, a.ready, a.registered, a.target), ("pool-a", Some(1), Some(3), Some(3), Some(3), Some(3)));
        assert_eq!(pool_says(a).words, "at its ceiling (3 nodes)");
        assert_eq!(pool_left(a), "no more nodes");
        let b = &s.pools[1];
        assert_eq!((b.max, b.scale_up.as_str()), (Some(10), "Backoff"));
        assert_eq!(pool_says(b).tone, Tone::Danger);
        assert!(ca_status("just some text").is_none());
    }

    #[test]
    fn autoscaler_status_yaml() {
        let s = ca_status(YAML).unwrap();
        assert_eq!((s.health.as_str(), s.scale_up.as_str(), s.pools.len()), ("Healthy", "InProgress", 2));
        let a = &s.pools[0];
        assert_eq!((a.name.as_str(), a.min, a.max, a.ready, a.registered, a.target), ("pool-a", Some(1), Some(5), Some(2), Some(2), Some(3)));
        assert_eq!(pool_says(a).words, "adding nodes");
        assert_eq!(pool_left(a), "2 nodes");
        let b = &s.pools[1];
        assert_eq!(pool_says(b), says(Tone::Danger, "can't add nodes: backing off", "QuotaExceeded: not enough quota"));
        let p = yaml_paths("a:\n  b: 1\n  c:\n  - x: 1\n    y: 2\n  - x: 3\nd: \"q\"\n");
        assert_eq!(p, vec![("a.b".into(), "1".into()), ("a.c.0.x".into(), "1".into()), ("a.c.0.y".into(), "2".into()), ("a.c.1.x".into(), "3".into()), ("d".into(), "q".into())]);
        assert_eq!(ca_time("2026-12-07 09:58:49.069358 +0000 UTC"), kube::parse_time("2026-12-07T09:58:49Z"));
    }

    #[test]
    fn pools_in_words() {
        let room = Pool { name: "p".into(), from: "Cluster Autoscaler".into(), min: Some(1), max: Some(6), registered: Some(2), target: Some(2), ready: Some(2), health: "Healthy".into(), scale_up: "NoActivity".into(), ..Default::default() };
        assert_eq!(pool_says(&room), says(Tone::Success, "room for 4 more nodes", ""));
        assert_eq!(pool_says(&Pool { max: None, ..room.clone() }).words, "ceiling not known");
        let k = |limits: Value, res: Value| karpenter_pool(&json!({"metadata": {"name": "general"}, "spec": {"limits": limits}, "status": {"resources": res, "conditions": [{"type": "Ready", "status": "True"}]}}));
        let full = k(json!({"cpu": "16", "memory": "64Gi"}), json!({"cpu": "16", "memory": "32Gi", "nodes": "4"}));
        assert_eq!(full.registered, Some(4));
        assert_eq!(pool_says(&full).words, "at its ceiling: cpu");
        assert_eq!(pool_left(&full), "cpu: none, memory 32.00Gi");
        let near = k(json!({"cpu": "100"}), json!({"cpu": "95"}));
        assert_eq!(pool_says(&near).words, "near its ceiling: cpu");
        let ok = k(json!({"cpu": "100", "memory": "400Gi"}), json!({"cpu": "20", "memory": "80Gi"}));
        assert_eq!(pool_says(&ok).words, "room to grow");
        assert_eq!(pool_left(&ok), "cpu 80.0 cores, memory 320Gi");
        assert_eq!(pool_says(&k(json!({}), json!({}))).words, "no ceiling set");
        let nr = karpenter_pool(&json!({"metadata": {"name": "gpu"}, "spec": {}, "status": {"conditions": [{"type": "Ready", "status": "False", "message": "NodeClass not found"}]}}));
        assert_eq!(pool_says(&nr), says(Tone::Danger, "not ready", "NodeClass not found"));
    }
}
