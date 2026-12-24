//! GPUs: for a pod or a device claim that waits for one, whether no device is left (all are taken) or none fits
//! (no node or device matches what it asks for). From the nodes and pods, the scheduler's own words, and where the
//! cluster has them, device claims, the devices nodes announce (resource slices) and device classes.

use super::face::many;
use super::ops::{ns_of, obj, Item};
use super::work::name_of;
use super::opinfra::gpus;
use super::podplace::against;
use super::*;

pub(super) const CLAIMS: &str = "resourceclaims.resource.k8s.io";
pub(super) const SLICES: &str = "resourceslices.resource.k8s.io";
pub(super) const CLASSES: &str = "deviceclasses.resource.k8s.io";

/// Why something waits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Wait {
    /// Some fit, but all of those are taken.
    NoneLeft,
    /// Nothing matches what it asks for.
    NoneFits,
    NotKnown,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Says {
    pub wait: Wait,
    pub why: String,
}

fn says(wait: Wait, why: impl Into<String>) -> Says {
    Says { wait, why: why.into() }
}

/// The word in the table and its tone.
pub(super) fn word(w: Wait) -> (Tone, &'static str) {
    match w {
        Wait::NoneLeft => (Tone::Warning, "none left"),
        Wait::NoneFits => (Tone::Danger, "none fits"),
        Wait::NotKnown => (Tone::Muted, "not known"),
    }
}

/// GPUs a pod asks for, by resource (containers added, an init container counts when it alone needs more).
pub(super) fn asked(p: &Value) -> Vec<(String, f64)> {
    let mut m: Vec<(String, f64)> = vec![];
    let mut add = |k: String, v: f64, max: bool| match m.iter_mut().find(|x| x.0 == k) {
        Some(x) => x.1 = if max { x.1.max(v) } else { x.1 + v },
        None => m.push((k, v)),
    };
    for c in p["spec"]["containers"].as_array().into_iter().flatten() {
        let l = gpus(&c["resources"]["limits"]);
        for (k, v) in if l.is_empty() { gpus(&c["resources"]["requests"]) } else { l } {
            add(k, v, false);
        }
    }
    for c in p["spec"]["initContainers"].as_array().into_iter().flatten() {
        for (k, v) in gpus(&c["resources"]["limits"]) {
            add(k, v, c["restartPolicy"] != "Always");
        }
    }
    m.sort_by(|a, b| a.0.cmp(&b.0));
    m
}

/// The scheduler's reasons in a pod's PodScheduled condition (or a FailedScheduling event): "0/5 nodes are
/// available: 3 Insufficient nvidia.com/gpu, 2 node(s) had untolerated taint {gpu: a100}. preemption: ..."
/// as (how many nodes, reason).
pub(super) fn sched_reasons(msg: &str) -> Vec<(i64, String)> {
    let head = msg.split("preemption:").next().unwrap_or(msg);
    let Some(rest) = head.split_once("available:").map(|x| x.1) else { return vec![] };
    rest.trim().trim_end_matches('.').split(", ").filter_map(|part| {
        let part = part.trim().trim_end_matches('.');
        let (n, r) = part.split_once(' ')?;
        Some((n.parse().ok()?, r.trim().to_string()))
    }).collect()
}

fn gpu_word(r: &str) -> bool {
    r.contains("/gpu") || r.contains("/mig-") || r.contains("gpu.intel.com/")
}

/// What the scheduler's words alone say.
pub(super) fn from_scheduler(msg: &str) -> Option<Says> {
    let rs = sched_reasons(msg);
    if rs.is_empty() {
        return None;
    }
    let list = rs.iter().map(|(n, r)| format!("{r} ({n})")).collect::<Vec<_>>().join(", ");
    let short: i64 = rs.iter().filter(|(_, r)| r.starts_with("Insufficient ") && gpu_word(r)).map(|x| x.0).sum();
    if short > 0 {
        return Some(says(Wait::NoneLeft, format!("the scheduler says the GPUs are taken on {} it may use: {list}", nodes_word(short))));
    }
    if rs.iter().any(|(_, r)| r.contains("cannot allocate all claims")) {
        return Some(says(Wait::NotKnown, format!("the scheduler found no free device that matches: {list}")));
    }
    Some(says(Wait::NoneFits, format!("the scheduler says no node fits: {list}")))
}

fn nodes_word(n: i64) -> String {
    if n == 1 { "the one node".into() } else { format!("the {n} nodes") }
}

/// A reason from `against`, without the numbers that differ per node.
fn plain_reason(r: &str) -> String {
    match r.split_once(':') {
        Some((a, _)) if a.starts_with("too little ") => a.to_string(),
        _ => r.to_string(),
    }
}

/// A pod that asks for GPUs as a resource (nvidia.com/gpu and the like) and isn't placed. `nodes` is None when
/// they can't be read; `partial` when Kubedog sees only some namespaces (GPUs taken by pods in others aren't
/// counted then).
pub(super) fn pod_wait(p: &Value, nodes: Option<&[&Value]>, pods: &[&Value], partial: bool) -> Says {
    let want = asked(p);
    let msg = pod::cond(p, "PodScheduled").and_then(|c| c["message"].as_str()).unwrap_or("").to_string();
    let sched = || from_scheduler(&msg);
    let Some(nodes) = nodes else {
        return sched().unwrap_or(says(Wait::NotKnown, "the nodes can't be read and the scheduler hasn't said why yet"));
    };
    let carriers: Vec<&&Value> = nodes.iter().filter(|n| want.iter().all(|(k, _)| gpus(&n["status"]["allocatable"]).iter().any(|g| &g.0 == k))).collect();
    if carriers.is_empty() {
        let names = want.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(" and ");
        let mut others: Vec<String> = nodes.iter().flat_map(|n| gpus(&n["status"]["allocatable"]).into_iter().map(|g| g.0)).collect();
        others.sort();
        others.dedup();
        let more = if others.is_empty() { String::new() } else { format!("; nodes have {}", others.join(", ")) };
        return says(Wait::NoneFits, format!("no node has {names}{more}"));
    }
    let short: Vec<String> = want.iter().map(|(k, _)| format!("too little {k}")).collect();
    let (mut fits, mut full, mut held) = (vec![], vec![], vec![]);
    let mut why: Vec<(String, usize)> = vec![];
    for n in &carriers {
        let name = n["metadata"]["name"].as_str().unwrap_or("");
        let on: Vec<&Value> = pods.iter().copied().filter(|q| q["spec"]["nodeName"].as_str() == Some(name) && !matches!(q["status"]["phase"].as_str(), Some("Succeeded" | "Failed"))).collect();
        let rs: Vec<String> = against(p, n, &on).iter().map(|r| plain_reason(r)).collect();
        if rs.is_empty() {
            fits.push(name.to_string());
        } else if rs.iter().all(|r| short.contains(r)) {
            full.push(*n);
        } else {
            held.push(name.to_string());
            for r in rs.into_iter().filter(|r| !short.contains(r)) {
                match why.iter_mut().find(|x| x.0 == r) {
                    Some(x) => x.1 += 1,
                    None => why.push((r, 1)),
                }
            }
        }
    }
    if !full.is_empty() {
        let total: f64 = full.iter().flat_map(|n| gpus(&n["status"]["allocatable"])).filter(|g| want.iter().any(|w| w.0 == g.0)).map(|g| g.1).sum();
        let names = want.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(" and ");
        let n = full.len() as i64;
        let also = if held.is_empty() { String::new() } else { format!(" (another {} can't take it anyway)", if held.len() == 1 { "node".to_string() } else { format!("{} nodes", held.len()) }) };
        return says(Wait::NoneLeft, format!("all {total:.0} {names} on {} it may use are taken{also}", nodes_word(n)));
    }
    if !fits.is_empty() {
        if partial {
            return sched().filter(|s| s.wait != Wait::NoneFits).unwrap_or(says(Wait::NotKnown, "Kubedog sees only some namespaces, so GPUs taken by pods in others aren't counted"));
        }
        return sched().unwrap_or(says(Wait::NotKnown, format!("{} seems to have room for it; the scheduler hasn't said why it waits", fits[0])));
    }
    why.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let list = why.iter().map(|(r, k)| if carriers.len() > 1 { format!("{r} ({k})") } else { r.clone() }).collect::<Vec<_>>().join(", ");
    let names = want.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(" and ");
    says(Wait::NoneFits, format!("{} with {names}: {list}", if carriers.len() == 1 { "the one node".to_string() } else { format!("the {} nodes", carriers.len()) }))
}

// ---------- device claims (dynamic resource allocation) ----------

/// A device a node announces in a resource slice.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Device {
    pub driver: String,
    pub pool: String,
    pub name: String,
    pub attrs: Value,
    pub capacity: Value,
}

/// The devices of resource slices (v1 keeps attributes on the device, v1beta1 under `basic`).
pub(super) fn devices(slices: &[Value]) -> Vec<Device> {
    let mut out = vec![];
    for s in slices {
        let (driver, pool) = (s["spec"]["driver"].as_str().unwrap_or(""), s["spec"]["pool"]["name"].as_str().unwrap_or(""));
        for d in s["spec"]["devices"].as_array().into_iter().flatten() {
            let b = if d["basic"].is_object() { &d["basic"] } else { d };
            out.push(Device { driver: driver.into(), pool: pool.into(), name: d["name"].as_str().unwrap_or("").into(), attrs: b["attributes"].clone(), capacity: b["capacity"].clone() });
        }
    }
    out
}

fn assignments(cl:&Value)->impl Iterator<Item=(&str,&str,&str,&str)>{
    cl["status"]["allocation"]["devices"]["results"].as_array().into_iter().flatten().filter_map(|r|{
        Some((r["request"].as_str().unwrap_or("—"),r["driver"].as_str()?,r["pool"].as_str()?,r["device"].as_str()?))
    })
}

/// Devices given to claims: (driver, pool, device).
pub(super) fn taken(claims: &[Value]) -> HashSet<(String, String, String)> {
    claims
        .iter()
        .flat_map(|c| c["status"]["allocation"]["devices"]["results"].as_array().into_iter().flatten())
        .map(|r| (r["driver"].as_str().unwrap_or("").into(), r["pool"].as_str().unwrap_or("").into(), r["device"].as_str().unwrap_or("").into()))
        .collect()
}

/// An attribute or capacity of a device by its domain and name ("gpu.nvidia.com", "productName"); a name without
/// a domain belongs to the device's driver.
fn field<'a>(map: &'a Value, driver: &str, dom: &str, name: &str) -> Option<&'a Value> {
    let m = map.as_object()?;
    m.get(&format!("{dom}/{name}")).or_else(|| (dom == driver).then(|| m.get(name)).flatten())
}

/// A small part of CEL, as device classes and claims use it: `device.driver == "x"`, an attribute compared with
/// `==` or `!=`, and `device.capacity[...].name.compareTo(quantity("40Gi")) >= 0`, joined by `&&`. None: can't
/// be told here.
pub(super) fn cel(expr: &str, d: &Device) -> Option<bool> {
    if expr.contains("||") {
        return None;
    }
    let mut all = true;
    for term in expr.split("&&") {
        let t = term.trim();
        let t = t.strip_prefix('(').and_then(|x| x.strip_suffix(')')).unwrap_or(t).trim();
        all &= cel_term(t, d)?;
    }
    Some(all)
}

fn quoted(s: &str) -> Option<&str> {
    s.trim().strip_prefix('"').and_then(|x| x.strip_suffix('"')).or_else(|| s.trim().strip_prefix('\'').and_then(|x| x.strip_suffix('\'')))
}

/// `["gpu.nvidia.com"].productName` → ("gpu.nvidia.com", "productName", what's after).
fn dom_name(s: &str) -> Option<(&str, &str, &str)> {
    let s = s.strip_prefix('[')?;
    let (dom, rest) = s.split_once(']')?;
    let rest = rest.strip_prefix('.')?;
    let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-')).unwrap_or(rest.len());
    Some((quoted(dom)?, &rest[..end], &rest[end..]))
}

fn cel_term(t: &str, d: &Device) -> Option<bool> {
    let (eq, ne) = (t.split_once("=="), t.split_once("!="));
    if let Some(rest) = t.strip_prefix("device.capacity") {
        let (dom, name, after) = dom_name(rest)?;
        let after = after.strip_prefix(".compareTo(quantity(")?;
        let (q, cmp) = after.split_once("))")?;
        let want = resources::mem_bytes(quoted(q)?);
        let have = field(&d.capacity, &d.driver, dom, name).map(|v| v["value"].as_str().or(v.as_str()).map(resources::mem_bytes).or(v["value"].as_f64()).unwrap_or(0.0));
        let Some(have) = have else { return Some(false) };
        let cmp = cmp.trim();
        let (op, zero) = ["==", ">=", "<=", "!=", ">", "<"].iter().find_map(|op| cmp.strip_prefix(op).map(|z| (*op, z.trim())))?;
        if zero != "0" {
            return None;
        }
        let o = have.partial_cmp(&want)?;
        use std::cmp::Ordering::*;
        return Some(match op { "==" => o == Equal, ">=" => o != Less, "<=" => o != Greater, "!=" => o != Equal, ">" => o == Greater, _ => o == Less });
    }
    let (lhs, rhs, same) = match (eq, ne) {
        (Some((a, b)), None) => (a.trim(), b.trim(), true),
        (None, Some((a, b))) => (a.trim(), b.trim(), false),
        _ => return None,
    };
    let have: Option<Value> = if lhs == "device.driver" {
        Some(Value::String(d.driver.clone()))
    } else if let Some(rest) = lhs.strip_prefix("device.attributes") {
        let (dom, name, after) = dom_name(rest)?;
        if !after.is_empty() {
            return None;
        }
        match field(&d.attrs, &d.driver, dom, name) {
            Some(v) => ["string", "version", "int", "bool"].iter().find_map(|k| v.get(*k).cloned()),
            // CEL stops on a missing attribute: the device isn't taken.
            None => return Some(false),
        }
    } else {
        return None;
    };
    let want: Value = if let Some(s) = quoted(rhs) {
        Value::String(s.to_string())
    } else if let Ok(n) = rhs.parse::<i64>() {
        Value::from(n)
    } else if rhs == "true" || rhs == "false" {
        Value::Bool(rhs == "true")
    } else {
        return None;
    };
    let same_value = match (&have, &want) {
        (Some(Value::Number(a)), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Some(a), b) => a == b,
        (None, _) => false,
    };
    Some(same_value == same)
}

/// Whether a device passes all these rules (selectors of a class or a request). None: a rule can't be told here.
fn passes(rules: &Value, d: &Device) -> Option<bool> {
    let mut unsure = false;
    for s in rules.as_array().into_iter().flatten() {
        match s["cel"]["expression"].as_str().map(|e| cel(e, d)) {
            Some(Some(false)) => return Some(false),
            Some(Some(true)) => {}
            _ => unsure = true,
        }
    }
    if unsure { None } else { Some(true) }
}

/// A claim's rules in words: `memory of at least 80Gi`, `productName A100`; others as they are, shortened.
fn rule_words(rules: &Value) -> String {
    let mut out = vec![];
    for e in rules.as_array().into_iter().flatten().filter_map(|s| s["cel"]["expression"].as_str()) {
        for t in e.split("&&").map(|t| t.trim()) {
            let words = (|| {
                if let Some(rest) = t.strip_prefix("device.capacity") {
                    let (_, name, after) = dom_name(rest)?;
                    let (q, cmp) = after.strip_prefix(".compareTo(quantity(")?.split_once("))")?;
                    let how = match cmp.trim().split_whitespace().next()? { ">=" => "at least", ">" => "more than", "<=" => "at most", "<" => "less than", "==" => "exactly", _ => return None };
                    return Some(format!("{name} of {how} {}", quoted(q)?));
                }
                let (lhs, rhs) = t.split_once("==")?;
                let (_, name, _) = dom_name(lhs.trim().strip_prefix("device.attributes")?)?;
                Some(format!("{name} {}", quoted(rhs).unwrap_or(rhs.trim())))
            })();
            out.push(words.unwrap_or_else(|| t.to_string()));
        }
    }
    truncate(&out.join(" and "), 90)
}

/// A device claim that isn't given its devices yet.
pub(super) fn claim_wait(claim: &Value, classes: Option<&[Value]>, slices: Option<&[Value]>, claims: &[Value]) -> Says {
    let (Some(classes), Some(slices)) = (classes, slices) else {
        return says(Wait::NotKnown, "the device classes or the devices of the nodes can't be read");
    };
    let all = devices(slices);
    let gone = taken(claims);
    let mut out: Vec<Says> = vec![];
    for r in claim["spec"]["devices"]["requests"].as_array().into_iter().flatten() {
        let rname = r["name"].as_str().unwrap_or("");
        let (x, choice) = if r["exactly"].is_object() {
            (&r["exactly"], false)
        } else if let Some(first) = r["firstAvailable"].as_array().and_then(|a| a.first()) {
            (first, true)
        } else {
            (r, false)
        };
        let class = x["deviceClassName"].as_str().unwrap_or("");
        let pre = if choice { format!("{rname} (its first choice)") } else { rname.to_string() };
        let Some(cl) = classes.iter().find(|c| c["metadata"]["name"].as_str() == Some(class)) else {
            out.push(says(Wait::NoneFits, format!("{pre}: the device class {class} doesn't exist")));
            continue;
        };
        let of_class: Vec<(&Device, Option<bool>)> = all.iter().map(|d| (d, passes(&cl["spec"]["selectors"], d))).filter(|x| x.1 != Some(false)).collect();
        if of_class.is_empty() {
            out.push(says(Wait::NoneFits, format!("{pre}: no node announces a device of class {class}")));
            continue;
        }
        let fit: Vec<(&Device, bool)> = of_class.iter().filter_map(|(d, c)| { let s = passes(&x["selectors"], d); (s != Some(false)).then(|| (*d, c.is_none() || s.is_none())) }).collect();
        if fit.is_empty() {
            out.push(says(Wait::NoneFits, format!("{pre}: none of the {} of class {class} has {}", many(of_class.len() as i64, "device"), rule_words(&x["selectors"]))));
            continue;
        }
        let free: Vec<&(&Device, bool)> = fit.iter().filter(|(d, _)| !gone.contains(&(d.driver.clone(), d.pool.clone(), d.name.clone()))).collect();
        let every = x["allocationMode"] == "All";
        let need = if every { fit.len() } else { x["count"].as_u64().unwrap_or(1) as usize };
        let unsure = fit.iter().any(|f| f.1);
        let kind = if fit.len() == of_class.len() { format!("of class {class}") } else { format!("of class {class} that match") };
        if free.len() < need {
            out.push(says(Wait::NoneLeft, if free.is_empty() { format!("{pre}: all {} {kind} are taken", many(fit.len() as i64, "device")) } else { format!("{pre}: {} free, {need} asked", many(free.len() as i64, "device")) }));
        } else if unsure {
            out.push(says(Wait::NotKnown, format!("{pre}: {} {kind} may be free, but a rule of theirs can't be checked here", many(free.len() as i64, "device"))));
        } else {
            out.push(says(Wait::NotKnown, format!("{pre}: {} {kind} are free; the nodes they are on may not take the pod", many(free.len() as i64, "device"))));
        }
    }
    if out.is_empty() {
        return says(Wait::NotKnown, "it asks for no device Kubedog can read");
    }
    let wait = [Wait::NoneFits, Wait::NoneLeft, Wait::NotKnown].into_iter().find(|w| out.iter().any(|s| s.wait == *w)).unwrap_or(Wait::NotKnown);
    says(wait, out.iter().filter(|s| s.wait == wait).map(|s| s.why.clone()).collect::<Vec<_>>().join("; "))
}

/// One read of the device kinds, as kept: the items, "absent" when the cluster has no such kind, or the error.
pub(super) fn dra_part(r: Result<Vec<String>, String>) -> Value {
    match r {
        Ok(texts) => {
            let mut items = vec![];
            for t in texts {
                match kube::parse_items(&t) {
                    Ok(v) => items.extend(v),
                    Err(e) => return serde_json::json!({ "error": e }),
                }
            }
            serde_json::json!({ "items": items })
        }
        Err(e) if e.contains("doesn't have a resource type") || e.contains("could not find the requested resource") || e.contains("the server could not find") => serde_json::json!({ "absent": true }),
        Err(e) => serde_json::json!({ "error": e }),
    }
}

/// Device claims (in the namespaces the account may read), resource slices and device classes of a cluster.
pub(super) fn dra_fetch(k: &Kubectl, ctx: &str, reach: &scope::Reach, seen: &[String]) -> Result<String, String> {
    let claims = reach.each(k, ctx, false, seen, |ns| scope::get_args(ctx, CLAIMS, ns, &["-o", "json"]));
    let whole = |what: &str| -> Result<Vec<String>, String> {
        if !reach.may_list(k, ctx, what) {
            return Err(scope::refusal(what));
        }
        let a: Vec<String> = ["--context", ctx, "get", what, "-o", "json", &format!("--request-timeout={}", kube::REQUEST_TIMEOUT)].iter().map(|s| s.to_string()).collect();
        k.run(&a).map(|t| vec![t])
    };
    Ok(serde_json::json!({
        "claims": dra_part(claims),
        "slices": dra_part(whole(SLICES)),
        "classes": dra_part(whole(CLASSES)),
        "some": reach.limit(k, ctx, false).is_some(),
    })
    .to_string())
}

impl KubedogApp {
    fn dra_key(ctx: &str) -> String {
        format!("dra|{ctx}")
    }

    /// Device claims, slices and classes of the open clusters, for the GPU page.
    pub(super) fn ask_dra(&mut self, force: bool) {
        for c in self.active.clone() {
            let ctx = c.clone();
            let (reach, seen) = (self.reach(&c), self.namespaces.get(&c).cloned().unwrap_or_default());
            self.ask(&Self::dra_key(&c), 60, force, move |k| dra_fetch(k, &ctx, &reach, &seen));
        }
    }

    pub(super) fn allocated_devices(&self)->Vec<Item>{
        let mut rows=vec![];
        for c in self.active.iter().filter(|c|self.ctx_shown(c)){
            let Some(Ok(v))=self.answer(&Self::dra_key(c)) else{continue};
            let Some(claims)=v["claims"]["items"].as_array() else{continue};
            for cl in claims.iter().filter(|cl|self.ns_ok(ns_of(cl))){
                for (request,driver,pool,device) in assignments(cl){
                    rows.push(Item::new(Tone::Info,vec![self.full_name(c,cl),request.into(),driver.into(),pool.into(),device.into()]));
                }
            }
        }
        rows
    }

    /// Pods and device claims that wait for a GPU, with why; and what couldn't be read or looked at.
    pub(super) fn gpu_waits(&self) -> (Vec<Item>, Vec<String>) {
        let (mut items, mut notes) = (vec![], vec![]);
        let multi = self.active.len() > 1;
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            let pre = if multi { format!("{}: ", ctx_label(c)) } else { String::new() };
            let partial = self.some_namespaces(c);
            let pods = self.refs(c, Kind::Pods, "");
            let nodes = self.refs(c, Kind::Nodes, "");
            if let Some(m) = self.missing(c, Kind::Nodes) {
                notes.push(format!("{pre}nodes: {m}, so only the scheduler's own words say why a pod waits."));
            }
            if let Some(m) = self.missing(c, Kind::Pods) {
                notes.push(format!("{pre}pods: {m}, so pods that wait for a GPU aren't known."));
            }
            let all_pods = pods.clone().unwrap_or_default();
            for p in all_pods.iter().filter(|p| self.ns_ok(ns_of(p)) && p["status"]["phase"] == "Pending" && p["spec"]["nodeName"].is_null()) {
                let want = asked(p);
                if want.is_empty() {
                    continue;
                }
                let s = pod_wait(p, nodes.as_deref(), &all_pods, partial);
                let (tone, w) = word(s.wait);
                let msg = pod::cond(p, "PodScheduled").and_then(|c| c["message"].as_str()).unwrap_or("");
                let tip = format!("{}\n{w}: {}{}", self.full_name(c, p), s.why, if msg.is_empty() { String::new() } else { format!("\nThe scheduler: {msg}") });
                let asks = want.iter().map(|(k, v)| format!("{v:.0} {k}")).collect::<Vec<_>>().join(", ");
                items.push(Item::new(tone, vec![self.full_name(c, p), w.into(), s.why, asks]).tip(tip).go(Some(obj(c, Kind::Pods, ns_of(p), name_of(p)))));
            }
            if partial {
                notes.push(format!("{pre}Kubedog reads only some namespaces: pods and claims elsewhere aren't here, and GPUs they hold aren't counted."));
            }
            // Device claims, where the cluster has them.
            let Some(Ok(v)) = self.answer(&Self::dra_key(c)) else { continue };
            if v["claims"]["absent"] == true {
                continue;
            }
            let part = |k: &str| v[k]["items"].as_array().map(|a| a.as_slice());
            for k in ["claims", "slices", "classes"] {
                if let Some(e) = v[k]["error"].as_str() {
                    let what = match k { "claims" => "device claims", "slices" => "the devices nodes announce (resource slices)", _ => "device classes" };
                    notes.push(format!("{pre}{what} {}.", if is_refusal(e) { "can't be seen by your account" } else { "couldn't be read" }));
                }
            }
            let Some(claims) = part("claims") else { continue };
            for cl in claims.iter().filter(|o| self.ns_ok(ns_of(o)) && o["status"]["allocation"].is_null()) {
                let s = claim_wait(cl, part("classes"), part("slices"), claims);
                let (tone, w) = word(s.wait);
                let user = all_pods.iter().find(|p| ns_of(p) == ns_of(cl) && (p["spec"]["resourceClaims"].as_array().into_iter().flatten().any(|r| r["resourceClaimName"].as_str() == Some(name_of(cl))) || p["status"]["resourceClaimStatuses"].as_array().into_iter().flatten().any(|r| r["resourceClaimName"].as_str() == Some(name_of(cl)))));
                let asks = cl["spec"]["devices"]["requests"].as_array().into_iter().flatten().map(|r| { let x = if r["exactly"].is_object() { &r["exactly"] } else { r }; format!("{} {}", x["count"].as_u64().unwrap_or(1), x["deviceClassName"].as_str().unwrap_or("device")) }).collect::<Vec<_>>().join(", ");
                let what = format!("claim {}", self.full_name(c, cl));
                let tip = format!("{what}{}\n{w}: {}", user.map(|p| format!(", for the pod {}", name_of(p))).unwrap_or_default(), s.why);
                let go = user.map(|p| obj(c, Kind::Pods, ns_of(p), name_of(p)));
                items.push(Item::new(tone, vec![what, w.into(), s.why, asks]).tip(tip).go(go));
            }
            if part("slices").is_some() && !claims.is_empty() {
                notes.push("For device claims, simple rules are checked (driver, attributes, capacity); other rules, and which nodes may take the pod, are left to the scheduler.".into());
            }
        }
        notes.dedup();
        super::ops::worst_first(&mut items);
        (items, notes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(name: &str, gpus: &str, taints: Value, labels: Value) -> Value {
        json!({"metadata": {"name": name, "labels": labels}, "spec": {"taints": taints}, "status": {"allocatable": {"cpu": "16", "memory": "64Gi", "pods": "110", "nvidia.com/gpu": gpus}, "conditions": [{"type": "Ready", "status": "True"}]}})
    }

    fn pod(name: &str, node: &str, gpus: i64, extra: Value) -> Value {
        let mut p = json!({"metadata": {"name": name, "namespace": "ml", "uid": name}, "spec": {"containers": [{"name": "c", "resources": {"limits": {"nvidia.com/gpu": gpus.to_string()}}}]}, "status": {"phase": if node.is_empty() { "Pending" } else { "Running" }}});
        if !node.is_empty() {
            p["spec"]["nodeName"] = json!(node);
        }
        for (k, v) in extra.as_object().into_iter().flatten() {
            p["spec"][k] = v.clone();
        }
        p
    }

    #[test]
    fn the_schedulers_words() {
        let m = "0/5 nodes are available: 3 Insufficient nvidia.com/gpu, 2 node(s) had untolerated taint {gpu: a100}. preemption: 0/5 nodes are available: 3 No preemption victims found for incoming pod, 2 Preemption is not helpful for scheduling.";
        assert_eq!(sched_reasons(m), vec![(3, "Insufficient nvidia.com/gpu".to_string()), (2, "node(s) had untolerated taint {gpu: a100}".to_string())]);
        assert_eq!(from_scheduler(m).unwrap().wait, Wait::NoneLeft);
        let fits = from_scheduler("0/2 nodes are available: 2 node(s) didn't match Pod's node affinity/selector. preemption: 0/2 nodes are available: 2 Preemption is not helpful for scheduling.").unwrap();
        assert_eq!(fits.wait, Wait::NoneFits);
        assert!(fits.why.contains("didn't match Pod's node affinity/selector (2)"), "{}", fits.why);
        assert_eq!(from_scheduler("0/1 nodes are available: 1 cannot allocate all claims. preemption: x").unwrap().wait, Wait::NotKnown);
        assert!(from_scheduler("").is_none());
        // Short of memory only isn't a GPU shortage.
        assert_eq!(from_scheduler("0/1 nodes are available: 1 Insufficient memory.").unwrap().wait, Wait::NoneFits);
    }

    #[test]
    fn all_taken_or_none_fits() {
        let n1 = node("gpu-1", "2", json!([]), json!({}));
        let n2 = node("gpu-2", "2", json!([{"key": "team", "value": "vision", "effect": "NoSchedule"}]), json!({}));
        let cpu = json!({"metadata": {"name": "cpu-1"}, "status": {"allocatable": {"cpu": "8", "memory": "32Gi", "pods": "110"}, "conditions": [{"type": "Ready", "status": "True"}]}});
        let a = pod("a", "gpu-1", 2, json!({}));
        let waits = pod("w", "", 1, json!({}));
        let nodes = [&n1, &n2, &cpu];
        let pods = [&a, &waits];
        // gpu-1 is full, gpu-2 is reserved for another team: none left on the one it may use.
        let s = pod_wait(&waits, Some(&nodes), &pods, false);
        assert_eq!(s.wait, Wait::NoneLeft, "{}", s.why);
        assert!(s.why.contains("all 2 nvidia.com/gpu on the one node it may use are taken"), "{}", s.why);
        // With a free card on gpu-2, which it may not use: none fits.
        let s = pod_wait(&waits, Some(&[&n2, &cpu]), &pods, false);
        assert_eq!(s, says(Wait::NoneFits, "the one node with nvidia.com/gpu: reserved (team=vision)"));
        // Asks for a model no node has.
        let picky = pod("p", "", 1, json!({"nodeSelector": {"nvidia.com/gpu.product": "H100"}}));
        let n3 = node("gpu-3", "1", json!([]), json!({"nvidia.com/gpu.product": "A100"}));
        let s = pod_wait(&picky, Some(&[&n1, &n3]), &[&a], false);
        assert_eq!(s.wait, Wait::NoneFits);
        assert!(s.why.starts_with("the 2 nodes with nvidia.com/gpu: lacks the label nvidia.com/gpu.product=H100 (2)"), "{}", s.why);
        // A resource no node has, with what they do have.
        let mig = json!({"metadata": {"name": "m"}, "spec": {"containers": [{"resources": {"limits": {"nvidia.com/mig-1g.5gb": "1"}}}]}, "status": {"phase": "Pending"}});
        assert_eq!(pod_wait(&mig, Some(&nodes), &pods, false), says(Wait::NoneFits, "no node has nvidia.com/mig-1g.5gb; nodes have nvidia.com/gpu"));
        // Room on a node: the scheduler's words, or not known; seen in some namespaces only, not known.
        let free = node("gpu-4", "4", json!([]), json!({}));
        assert_eq!(pod_wait(&waits, Some(&[&free]), &pods, false).wait, Wait::NotKnown);
        assert!(pod_wait(&waits, Some(&[&free]), &pods, true).why.contains("only some namespaces"));
        // Nodes not readable: the scheduler's words.
        let mut said = waits.clone();
        said["status"]["conditions"] = json!([{"type": "PodScheduled", "status": "False", "message": "0/3 nodes are available: 3 Insufficient nvidia.com/gpu."}]);
        assert_eq!(pod_wait(&said, None, &pods, false).wait, Wait::NoneLeft);
        assert_eq!(pod_wait(&waits, None, &pods, false).wait, Wait::NotKnown);
        // A shortage seen in some namespaces only is real: there can only be more taken.
        assert_eq!(pod_wait(&waits, Some(&nodes), &pods, true).wait, Wait::NoneLeft);
        assert_eq!(asked(&json!({"spec": {"containers": [{"resources": {"limits": {"nvidia.com/gpu": "1"}}}, {"resources": {"requests": {"nvidia.com/gpu": "1"}}}], "initContainers": [{"resources": {"limits": {"nvidia.com/gpu": "3"}}}]}})), vec![("nvidia.com/gpu".to_string(), 3.0)]);
    }

    fn slice(node: &str, devs: Value) -> Value {
        json!({"spec": {"driver": "gpu.example.com", "nodeName": node, "pool": {"name": node}, "devices": devs}})
    }

    #[test]
    fn rules_of_devices() {
        let d = Device { driver: "gpu.example.com".into(), pool: "n1".into(), name: "gpu-0".into(), attrs: json!({"model": {"string": "A100"}, "gpu.example.com/index": {"int": 0}, "other.io/fast": {"bool": true}}), capacity: json!({"memory": {"value": "40Gi"}}) };
        assert_eq!(cel(r#"device.driver == "gpu.example.com""#, &d), Some(true));
        assert_eq!(cel(r#"device.driver == 'other'"#, &d), Some(false));
        assert_eq!(cel(r#"device.attributes["gpu.example.com"].model == "A100""#, &d), Some(true));
        assert_eq!(cel(r#"device.attributes["gpu.example.com"].model != "A100""#, &d), Some(false));
        assert_eq!(cel(r#"device.attributes["gpu.example.com"].index == 0 && device.attributes["other.io"].fast == true"#, &d), Some(true));
        assert_eq!(cel(r#"device.attributes["gpu.example.com"].missing == "x""#, &d), Some(false));
        assert_eq!(cel(r#"device.capacity["gpu.example.com"].memory.compareTo(quantity("80Gi")) >= 0"#, &d), Some(false));
        assert_eq!(cel(r#"device.capacity["gpu.example.com"].memory.compareTo(quantity("16Gi")) >= 0"#, &d), Some(true));
        assert_eq!(cel(r#"device.driver == "a" || device.driver == "b""#, &d), None);
        assert_eq!(cel(r#"device.attributes["gpu.example.com"].model.startsWith("A")"#, &d), None);
    }

    #[test]
    fn assigned_devices_keep_request_and_driver(){
        let claim=json!({"status":{"allocation":{"devices":{"results":[{"request":"gpu","driver":"gpu.example.com","pool":"node-1","device":"card-1"},{"device":"unknown"}]}}}});
        assert_eq!(assignments(&claim).collect::<Vec<_>>(),[("gpu","gpu.example.com","node-1","card-1")]);
        assert_eq!(assignments(&json!({})).count(),0);
    }
    #[test]
    fn claims_that_wait() {
        let class = json!({"metadata": {"name": "gpu.example.com"}, "spec": {"selectors": [{"cel": {"expression": "device.driver == \"gpu.example.com\""}}]}});
        let slices = vec![
            slice("n1", json!([{"name": "gpu-0", "attributes": {"model": {"string": "A100"}}, "capacity": {"memory": {"value": "40Gi"}}}, {"name": "gpu-1", "attributes": {"model": {"string": "A100"}}, "capacity": {"memory": {"value": "40Gi"}}}])),
            slice("n2", json!([{"name": "gpu-0", "basic": {"attributes": {"model": {"string": "L4"}}, "capacity": {"memory": {"value": "24Gi"}}}}])),
        ];
        let used = |pool: &str, dev: &str| json!({"status": {"allocation": {"devices": {"results": [{"driver": "gpu.example.com", "pool": pool, "device": dev}]}}}});
        let req = |sel: Value| json!({"spec": {"devices": {"requests": [{"name": "gpu", "exactly": {"deviceClassName": "gpu.example.com", "selectors": sel}}]}}});
        let classes = vec![class.clone()];
        // An A100 when both are taken: none left.
        let a100 = req(json!([{"cel": {"expression": "device.attributes[\"gpu.example.com\"].model == \"A100\""}}]));
        let all = vec![used("n1", "gpu-0"), used("n1", "gpu-1")];
        assert_eq!(claim_wait(&a100, Some(&classes), Some(&slices), &all), says(Wait::NoneLeft, "gpu: all 2 devices of class gpu.example.com that match are taken"));
        // 80Gi of memory: no device has it.
        let big = req(json!([{"cel": {"expression": "device.capacity[\"gpu.example.com\"].memory.compareTo(quantity(\"80Gi\")) >= 0"}}]));
        let s = claim_wait(&big, Some(&classes), Some(&slices), &[]);
        assert_eq!(s.wait, Wait::NoneFits);
        assert_eq!(s.why, "gpu: none of the 3 devices of class gpu.example.com has memory of at least 80Gi");
        // A class that isn't there, a class no node has.
        let other = json!({"spec": {"devices": {"requests": [{"name": "x", "deviceClassName": "fpga"}]}}});
        assert_eq!(claim_wait(&other, Some(&classes), Some(&slices), &[]), says(Wait::NoneFits, "x: the device class fpga doesn't exist"));
        let nic = json!({"metadata": {"name": "nic"}, "spec": {"selectors": [{"cel": {"expression": "device.driver == \"nic.example.com\""}}]}});
        let wants_nic = json!({"spec": {"devices": {"requests": [{"name": "n", "exactly": {"deviceClassName": "nic"}}]}}});
        assert_eq!(claim_wait(&wants_nic, Some(&[nic]), Some(&slices), &[]).wait, Wait::NoneFits);
        // Free and readable: not known why it waits; a rule that can't be read: not known either.
        assert_eq!(claim_wait(&a100, Some(&classes), Some(&slices), &[]).wait, Wait::NotKnown);
        let odd = req(json!([{"cel": {"expression": "device.attributes[\"gpu.example.com\"].model.startsWith(\"A\")"}}]));
        assert!(claim_wait(&odd, Some(&classes), Some(&slices), &[]).why.contains("can't be checked"));
        // Two asked, one free.
        let two = json!({"spec": {"devices": {"requests": [{"name": "g", "exactly": {"deviceClassName": "gpu.example.com", "count": 2}}]}}});
        assert_eq!(claim_wait(&two, Some(&classes), Some(&slices), &[used("n1", "gpu-0"), used("n2", "gpu-0")]), says(Wait::NoneLeft, "g: 1 device free, 2 asked"));
        // Not readable.
        assert_eq!(claim_wait(&two, None, Some(&slices), &[]).wait, Wait::NotKnown);
    }

    #[test]
    fn reads_of_device_kinds() {
        assert_eq!(dra_part(Err("error: the server doesn't have a resource type \"resourceclaims\"".into())), json!({"absent": true}));
        assert_eq!(dra_part(Err("Forbidden".into())), json!({"error": "Forbidden"}));
        assert_eq!(dra_part(Ok(vec![r#"{"items":[{"a":1}]}"#.into(), r#"{"items":[{"b":2}]}"#.into()])), json!({"items": [{"a": 1}, {"b": 2}]}));
    }
}
