//! Lists read as they download, and kept current by the changes as they happen: `kubectl get --raw`, a list and
//! then a watch from where the list ended, for the page in front. Secrets never go this way (they'd come with
//! their values), and neither does an account that reads only some namespaces: those are read as before.

use super::*;
use std::io::{BufRead, Read};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A watch is ended by the cluster after this long, and started again from where it was. Short, so a link that
/// went dead without a word is noticed soon; still a twelfth of the starts that reading every 5 seconds takes.
const WATCH_SECS: u64 = 60;

/// (Test aid: KUBEDOG_SHOT_LIVE_SECS=<seconds> makes the watches that short.)
fn watch_secs() -> u64 {
    std::env::var("KUBEDOG_SHOT_LIVE_SECS").ok().and_then(|x| x.parse::<u64>().ok()).filter(|x| *x > 0).unwrap_or(WATCH_SECS)
}

/// One that hasn't ended this long after it began hangs somewhere on the way: it is stopped, and the list read again.
fn hang_secs() -> u64 {
    let s = watch_secs();
    s + s.clamp(3, 25)
}

/// What follows when a watch has ended.
#[derive(Debug, PartialEq)]
pub(super) enum Next {
    /// The cluster ended it as agreed: go on from where it was.
    Resume,
    /// Anything else (it said it can't go on, kubectl failed, it was stopped for hanging): read the list again,
    /// which either works or says what is wrong. A watch never hides that a cluster can't be reached.
    Relist,
}

pub(super) fn next(exit_ok: bool, said_fail: bool) -> Next {
    if exit_ok && !said_fail {
        Next::Resume
    } else {
        Next::Relist
    }
}
/// A list no page in front asked for this long isn't watched any more.
const IDLE_SECS: u64 = 30;
/// Changes are put into a list at most this often, so a busy cluster doesn't rebuild every table all the time.
const APPLY_EVERY: Duration = Duration::from_millis(700);
/// The rows of a followed list are made again at least this often (seconds), for what counts time in them.
const AGES_EVERY: u64 = 5;
/// At most this many watches per cluster (each is a kubectl that keeps running).
const MOST: usize = 8;
/// After a watch couldn't be kept up, the list is read again every few seconds for this long.
const OFF_SECS: u64 = 600;
/// What an error of `read_list` begins with when the answer wasn't a list.
const NOT_A_LIST: &str = "not a list";

/// The API group and version a kind is read under, and what its objects call themselves. None: not read this way.
pub(super) fn gv(kind: Kind) -> Option<(&'static str, &'static str)> {
    use Kind::*;
    Some(match kind {
        // With their values: never.
        Secrets => return None,
        Pods => ("v1", "Pod"),
        Services => ("v1", "Service"),
        ConfigMaps => ("v1", "ConfigMap"),
        PersistentVolumeClaims => ("v1", "PersistentVolumeClaim"),
        PersistentVolumes => ("v1", "PersistentVolume"),
        Nodes => ("v1", "Node"),
        Namespaces => ("v1", "Namespace"),
        Events => ("v1", "Event"),
        ServiceAccounts => ("v1", "ServiceAccount"),
        LimitRanges => ("v1", "LimitRange"),
        ResourceQuotas => ("v1", "ResourceQuota"),
        Deployments => ("apps/v1", "Deployment"),
        StatefulSets => ("apps/v1", "StatefulSet"),
        DaemonSets => ("apps/v1", "DaemonSet"),
        ReplicaSets => ("apps/v1", "ReplicaSet"),
        Jobs => ("batch/v1", "Job"),
        CronJobs => ("batch/v1", "CronJob"),
        Ingresses => ("networking.k8s.io/v1", "Ingress"),
        NetworkPolicies => ("networking.k8s.io/v1", "NetworkPolicy"),
        IngressClasses => ("networking.k8s.io/v1", "IngressClass"),
        EndpointSlices => ("discovery.k8s.io/v1", "EndpointSlice"),
        HorizontalPodAutoscalers => ("autoscaling/v2", "HorizontalPodAutoscaler"),
        StorageClasses => ("storage.k8s.io/v1", "StorageClass"),
        VolumeAttachments => ("storage.k8s.io/v1", "VolumeAttachment"),
        CSINodes => ("storage.k8s.io/v1", "CSINode"),
        CSIDrivers => ("storage.k8s.io/v1", "CSIDriver"),
        Roles => ("rbac.authorization.k8s.io/v1", "Role"),
        RoleBindings => ("rbac.authorization.k8s.io/v1", "RoleBinding"),
        ClusterRoles => ("rbac.authorization.k8s.io/v1", "ClusterRole"),
        ClusterRoleBindings => ("rbac.authorization.k8s.io/v1", "ClusterRoleBinding"),
        CustomResourceDefinitions => ("apiextensions.k8s.io/v1", "CustomResourceDefinition"),
        Leases => ("coordination.k8s.io/v1", "Lease"),
        PriorityClasses => ("scheduling.k8s.io/v1", "PriorityClass"),
        RuntimeClasses => ("node.k8s.io/v1", "RuntimeClass"),
        MutatingWebhooks => ("admissionregistration.k8s.io/v1", "MutatingWebhookConfiguration"),
        ValidatingWebhooks => ("admissionregistration.k8s.io/v1", "ValidatingWebhookConfiguration"),
        CertificateSigningRequests => ("certificates.k8s.io/v1", "CertificateSigningRequest"),
        PodDisruptionBudgets => ("policy/v1", "PodDisruptionBudget"),
    })
}

/// A namespace's name as it may stand in a path: nothing else is put in one.
fn name_ok(n: &str) -> bool {
    !n.is_empty() && n.len() <= 63 && n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The path of a kind's list: across the cluster, or in one namespace.
pub(super) fn path(kind: Kind, ns: Option<&str>) -> Option<String> {
    let (gv, _) = gv(kind)?;
    let plural = kind.resource().split('.').next()?;
    let root = if gv == "v1" { "/api/v1".to_string() } else { format!("/apis/{gv}") };
    match ns {
        None => Some(format!("{root}/{plural}")),
        Some(n) if kind.namespaced() && name_ok(n) => Some(format!("{root}/namespaces/{n}/{plural}")),
        Some(_) => None,
    }
}

/// Whether Kubedog reads by path at all here. Off until the app says so: a picture and a test ask a stand-in
/// kubectl by name.
static DIRECT: AtomicBool = AtomicBool::new(false);

pub(super) fn direct_set(on: bool) {
    DIRECT.store(on, Ordering::Relaxed);
}

pub(super) fn direct() -> bool {
    // A test says itself which way it asks.
    !cfg!(test) && DIRECT.load(Ordering::Relaxed)
}

/// Whether this cluster's lists may be read by path with this kubectl (see `Kubectl::raw_ok`).
pub(super) fn direct_for(k: &Kubectl, ctx: &str) -> bool {
    direct() && k.raw_ok(ctx)
}

/// How a cluster is asked for its version: by path when that works for it, else `kubectl version`. Both answers
/// are read by `version_of`.
pub(super) fn version_args(k: &Kubectl, ctx: &str) -> Vec<String> {
    let mut a: Vec<String> = vec!["--context".into(), ctx.into()];
    if direct_for(k, ctx) {
        a.extend(["get".into(), "--raw".into(), "/version".into()]);
    } else {
        a.extend(["version".into(), "-o".into(), "json".into()]);
    }
    a.push(format!("--request-timeout={}", kube::REQUEST_TIMEOUT));
    a
}

pub(super) fn version_of(v: &Value) -> String {
    v["gitVersion"].as_str().or_else(|| v["serverVersion"]["gitVersion"].as_str()).unwrap_or("").to_string()
}

/// A whole list by its path, in the cluster or one namespace. kubectl then doesn't first ask the cluster for all
/// it offers (about a hundred requests, slow through some proxies). None: not read this way (secrets, a kind
/// without a path, a cluster that doesn't know the path), so it's asked for by name as before.
pub(super) fn read_direct(k: &Kubectl, ctx: &str, kind: Kind, ns: Option<&str>, direct: bool) -> Option<Result<Vec<Value>, String>> {
    read_direct_size(k, ctx, kind, ns, direct).map(|r| r.map(|x| x.0))
}

/// The same, with how many bytes came.
pub(super) fn read_direct_size(k: &Kubectl, ctx: &str, kind: Kind, ns: Option<&str>, direct: bool) -> Option<Result<(Vec<Value>, u64), String>> {
    if !direct || path(kind, ns).is_none() {
        return None;
    }
    match read_list(k, ctx, kind, ns, |_| {}) {
        Ok((items, h)) => Some(Ok((items, h.bytes))),
        Err(e) if try_other(&e) => None,
        Err(e) => Some(Err(e)),
    }
}

/// The smallest read of a kind's list (one object at most), to learn whether the account may list it: for
/// `kind` or `kind@namespace`, in kubectl's names. None for secrets (a read would bring a value) and for kinds
/// without a path.
pub(super) fn probe_args(ctx: &str, resource: &str) -> Option<Vec<String>> {
    let (what, ns) = match resource.split_once('@') {
        Some((r, n)) => (r, Some(n)),
        None => (resource, None),
    };
    let path = match (what, ns) {
        // Not a page of its own, but asked about for the usage of nodes.
        ("nodes.metrics.k8s.io", None) => "/apis/metrics.k8s.io/v1beta1/nodes".to_string(),
        _ => path(GROUPS.iter().flat_map(|g| g.1.iter()).copied().find(|k| k.resource() == what)?, ns)?,
    };
    Some(vec!["--context".into(), ctx.into(), "get".into(), "--raw".into(), format!("{path}?limit=1"), format!("--request-timeout={}", kube::REQUEST_TIMEOUT)])
}

/// Whether a failed `read_list` is about this way of reading (an older cluster without that version, a kubectl
/// that doesn't know it), so the list is asked for the way it always was. Anything else is the cluster's answer.
pub(super) fn try_other(e: &str) -> bool {
    e.starts_with(NOT_A_LIST) || e.contains("NotFound") || e.contains("could not find the requested resource") || e.contains("unknown flag") || e.contains("unknown shorthand")
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn skip_space(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// The `resourceVersion` in a piece of a list's JSON outside its items.
fn rv_in(b: &[u8]) -> Option<String> {
    const KEY: &[u8] = b"\"resourceVersion\"";
    let mut i = skip_space(b, find(b, KEY)? + KEY.len());
    if b.get(i) != Some(&b':') {
        return None;
    }
    i = skip_space(b, i + 1);
    if b.get(i) != Some(&b'"') {
        return None;
    }
    let end = b[i + 1..].iter().position(|c| *c == b'"')?;
    let rv = std::str::from_utf8(&b[i + 1..i + 1 + end]).ok()?;
    (!rv.is_empty()).then(|| rv.to_string())
}

/// A version as it may stand in a watch's address.
fn rv_ok(rv: &str) -> bool {
    !rv.is_empty() && rv.len() <= 128 && rv.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Reads the JSON of a list while it arrives: gives the objects that are whole so far, piece by piece.
#[derive(Default)]
pub(super) struct ListRead {
    buf: Vec<u8>,
    at: usize,
    in_items: bool,
    done: bool,
    /// The version the list is of: where a watch begins.
    pub(super) rv: Option<String>,
}

impl ListRead {
    pub(super) fn feed(&mut self, more: &[u8]) -> Result<Vec<Value>, String> {
        self.buf.extend_from_slice(more);
        let mut out = vec![];
        if self.done {
            return Ok(out);
        }
        if !self.in_items {
            const KEY: &[u8] = b"\"items\"";
            let Some(i) = find(&self.buf, KEY) else {
                // What a list begins with is short: this isn't one.
                return if self.buf.len() > 256 * 1024 { Err("no items in the first part of the answer".into()) } else { Ok(out) };
            };
            let mut j = skip_space(&self.buf, i + KEY.len());
            if j >= self.buf.len() {
                return Ok(out);
            }
            if self.buf[j] != b':' {
                return Err("items isn't a list".into());
            }
            j = skip_space(&self.buf, j + 1);
            let rest = &self.buf[j..];
            if rest.first() == Some(&b'[') {
                self.rv = rv_in(&self.buf[..i]);
                self.at = j + 1;
                self.in_items = true;
            } else if rest.starts_with(b"null") {
                self.rv = rv_in(&self.buf[..i]);
                self.at = j + 4;
                self.done = true;
                return Ok(out);
            } else if rest.len() < 4 {
                return Ok(out);
            } else {
                return Err("items isn't a list".into());
            }
        }
        loop {
            let mut i = self.at;
            while i < self.buf.len() && (self.buf[i].is_ascii_whitespace() || self.buf[i] == b',') {
                i += 1;
            }
            self.at = i;
            if i >= self.buf.len() {
                break;
            }
            if self.buf[i] == b']' {
                self.at = i + 1;
                self.done = true;
                break;
            }
            let mut it = serde_json::Deserializer::from_slice(&self.buf[i..]).into_iter::<Value>();
            match it.next() {
                Some(Ok(v)) => {
                    self.at = i + it.byte_offset();
                    out.push(v);
                }
                // The rest of this object hasn't arrived yet.
                Some(Err(e)) if e.is_eof() => break,
                Some(Err(e)) => return Err(e.to_string()),
                None => break,
            }
        }
        if self.at > 1 << 20 {
            self.buf.drain(..self.at);
            self.at = 0;
        }
        Ok(out)
    }

    /// At the end of the answer: whether the list was whole.
    pub(super) fn end(&mut self) -> Result<(), String> {
        if !self.done {
            return Err("the answer ended in the middle of the list".into());
        }
        if self.rv.is_none() {
            self.rv = rv_in(&self.buf[self.at.min(self.buf.len())..]);
        }
        Ok(())
    }
}

/// What kubectl's own list gives and the API's doesn't (its kind on every object), and less of what nobody reads.
fn stamp(o: &mut Value, gv: &str, name: &str) {
    if let Some(m) = o.as_object_mut() {
        m.entry("apiVersion").or_insert_with(|| gv.into());
        m.entry("kind").or_insert_with(|| name.into());
        if let Some(md) = m.get_mut("metadata").and_then(|x| x.as_object_mut()) {
            md.remove("managedFields");
        }
    }
}

/// Reads all of a kind (in one namespace, or everywhere), handing over the objects as they arrive.
pub(super) fn read_list(k: &Kubectl, ctx: &str, kind: Kind, ns: Option<&str>, mut part: impl FnMut(&[Value])) -> Result<(Vec<Value>, kube::ListHow), String> {
    let (Some((gv, name)), Some(path)) = (gv(kind), path(kind, ns)) else { return Err(format!("{NOT_A_LIST}: no path")) };
    let args: Vec<String> = vec!["--context".into(), ctx.into(), "get".into(), "--raw".into(), path, "--request-timeout=30s".into()];
    let Some(mut c) = k.command(&args) else { return Err("kubectl was not found on this computer".into()) };
    let began = Instant::now();
    let mut child = c.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("could not start kubectl: {e}"))?;
    let err = child.stderr.take().map(|mut e| {
        std::thread::spawn(move || {
            let mut b = vec![];
            let _ = e.read_to_end(&mut b);
            String::from_utf8_lossy(&b).trim().to_string()
        })
    });
    let mut read = ListRead::default();
    let mut items: Vec<Value> = vec![];
    let mut how = kube::ListHow::default();
    let mut failed = None;
    if let Some(mut out) = child.stdout.take() {
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let n = match out.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            how.bytes += n as u64;
            match read.feed(&chunk[..n]) {
                Ok(mut new) if !new.is_empty() => {
                    if how.first_ms == 0 {
                        how.first_ms = (began.elapsed().as_millis() as u64).max(1);
                    }
                    new.iter_mut().for_each(|o| stamp(o, gv, name));
                    part(&new);
                    items.append(&mut new);
                }
                Ok(_) => {}
                Err(e) => {
                    failed = Some(e);
                    let _ = child.kill();
                    break;
                }
            }
        }
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let err = err.and_then(|t| t.join().ok()).unwrap_or_default();
    if let Some(e) = failed {
        return Err(format!("{NOT_A_LIST}: {e}"));
    }
    if !status.success() {
        return Err(if err.is_empty() { format!("kubectl exited with {status}") } else { err });
    }
    read.end().map_err(|e| format!("{NOT_A_LIST}: {e}"))?;
    how.rv = read.rv.take().filter(|r| rv_ok(r));
    how.all_ms = (began.elapsed().as_millis() as u64).max(1);
    if how.first_ms == 0 {
        how.first_ms = how.all_ms;
    }
    Ok((items, how))
}

/// One line of a watch.
pub(super) enum Ev {
    /// Made or changed.
    Put(Value),
    Gone(Value),
    /// Nothing changed; the cluster is at this version now.
    Mark(String),
    /// The watch can't go on from here: the list has to be read again.
    Fail,
    Skip,
}

pub(super) fn event(line: &str) -> Ev {
    let Ok(mut v) = serde_json::from_str::<Value>(line) else { return Ev::Skip };
    match v["type"].as_str() {
        Some("ADDED") | Some("MODIFIED") => Ev::Put(v["object"].take()),
        Some("DELETED") => Ev::Gone(v["object"].take()),
        Some("BOOKMARK") => match v["object"]["metadata"]["resourceVersion"].as_str() {
            Some(rv) => Ev::Mark(rv.to_string()),
            None => Ev::Skip,
        },
        Some("ERROR") => Ev::Fail,
        _ => Ev::Skip,
    }
}

/// What tells two objects of a kind apart.
fn id(o: &Value) -> String {
    match o["metadata"]["uid"].as_str() {
        Some(u) if !u.is_empty() => u.to_string(),
        _ => format!("{}/{}", o["metadata"]["namespace"].as_str().unwrap_or(""), o["metadata"]["name"].as_str().unwrap_or("")),
    }
}

/// Puts changes into a list (true: gone, false: made or changed), in the order they happened.
pub(super) fn apply(kind: Kind, items: &mut Vec<Value>, rows: &mut Vec<Row>, at: &mut HashMap<String, usize>, evs: Vec<(bool, Value)>) -> bool {
    if evs.is_empty() {
        return false;
    }
    if rows.len() != items.len() {
        *rows = items.iter().map(|o| make_row(kind, o)).collect();
    }
    if at.is_empty() {
        at.extend(items.iter().enumerate().map(|(i, o)| (id(o), i)));
    }
    let mut gone = HashSet::new();
    for (del, o) in evs {
        let key = id(&o);
        match (del, at.get(&key).copied()) {
            (false, Some(i)) => {
                rows[i] = make_row(kind, &o);
                items[i] = o;
            }
            (false, None) => {
                at.insert(key, items.len());
                rows.push(make_row(kind, &o));
                items.push(o);
            }
            (true, Some(i)) => {
                gone.insert(i);
                at.remove(&key);
            }
            (true, None) => {}
        }
    }
    if !gone.is_empty() {
        // Keep list order, including a delete followed by a new object with the same id.
        let mut old = 0;
        let mut next = 0;
        items.retain(|o| {
            let keep = !gone.contains(&old);
            if keep {
                if old != next {
                    at.insert(id(o), next);
                }
                next += 1;
            }
            old += 1;
            keep
        });
        let mut i = 0;
        rows.retain(|_| {
            i += 1;
            !gone.contains(&(i - 1))
        });
    }
    true
}

#[derive(Default)]
struct Got {
    evs: Vec<(bool, Value)>,
    /// When the watch that runs now began.
    began: Option<Instant>,
    /// It stopped: true when it couldn't be kept up at all, false when the list has to be read again.
    end: Option<bool>,
}

/// A watch on one list of one cluster: a kubectl that keeps running, and a thread that reads it.
pub(super) struct Live {
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<std::process::Child>>>,
    got: Arc<Mutex<Got>>,
    applied: Instant,
    started: Instant,
    /// When the rows were last made: ages and "x ago" in them go on counting though nothing is read again.
    rows_at: Instant,
}

impl Live {
    fn kill(&self) {
        if let Ok(mut c) = self.child.lock() {
            if let Some(c) = c.as_mut() {
                let _ = c.kill();
            }
        }
    }
}

impl Drop for Live {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.kill();
    }
}

fn watch_loop(k: Kubectl, ctx: String, path: String, names: (&'static str, &'static str), mut rv: String, stop: Arc<AtomicBool>, child: Arc<Mutex<Option<std::process::Child>>>, got: Arc<Mutex<Got>>, egui_ctx: egui::Context) {
    let end = |broken: bool| {
        if let Ok(mut g) = got.lock() {
            g.end = Some(broken);
            g.began = None;
        }
        egui_ctx.request_repaint();
    };
    while !stop.load(Ordering::Relaxed) {
        if !rv_ok(&rv) {
            return end(false);
        }
        let args: Vec<String> = vec!["--context".into(), ctx.clone(), "get".into(), "--raw".into(), format!("{path}?watch=1&resourceVersion={rv}&allowWatchBookmarks=true&timeoutSeconds={}", watch_secs())];
        let Some(mut c) = k.command(&args) else { return end(true) };
        let Ok(mut ch) = c.stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return end(true) };
        let out = ch.stdout.take();
        match child.lock() {
            Ok(mut slot) => *slot = Some(ch),
            Err(_) => {
                let _ = ch.kill();
                return;
            }
        }
        if let Ok(mut g) = got.lock() {
            g.began = Some(Instant::now());
        }
        let mut said_fail = false;
        // Stopped between the look above and the start: the one who stopped found no kubectl to end.
        if !stop.load(Ordering::Relaxed) {
            if let Some(out) = out {
                for line in std::io::BufReader::new(out).lines() {
                    let Ok(line) = line else { break };
                    let ev = match event(&line) {
                        Ev::Put(mut o) => {
                            stamp(&mut o, names.0, names.1);
                            (false, o)
                        }
                        Ev::Gone(o) => (true, o),
                        Ev::Mark(r) => {
                            rv = r;
                            continue;
                        }
                        Ev::Fail => {
                            said_fail = true;
                            break;
                        }
                        Ev::Skip => continue,
                    };
                    if let Some(r) = ev.1["metadata"]["resourceVersion"].as_str() {
                        rv = r.to_string();
                    }
                    if let Ok(mut g) = got.lock() {
                        g.evs.push(ev);
                    }
                    egui_ctx.request_repaint_after(APPLY_EVERY);
                }
            }
        }
        // Not ended here unless it said it can't go on: how it ended by itself is what counts below.
        let exit_ok = match child.lock().ok().and_then(|mut s| s.take()) {
            Some(mut c) => {
                if said_fail || stop.load(Ordering::Relaxed) {
                    let _ = c.kill();
                }
                c.wait().map(|s| s.success()).unwrap_or(false)
            }
            None => false,
        };
        if let Ok(mut g) = got.lock() {
            g.began = None;
        }
        if stop.load(Ordering::Relaxed) {
            return;
        }
        if next(exit_ok, said_fail) == Next::Relist {
            return end(false);
        }
    }
}

impl KubedogApp {
    /// Whether lists are read this way at all. Pictures and the demo start nothing that keeps running.
    pub(super) fn live_on(&self) -> bool {
        self.prefs.live_lists && !self.demo && (self.screenshot.is_none() || std::env::var("KUBEDOG_SHOT_LIVE").is_ok())
    }

    /// The page in front shows this list: it is worth a watch.
    pub(super) fn live_front(&mut self, key: &str) {
        match self.live_front.get_mut(key) {
            Some(t) => *t = Instant::now(),
            None => {
                self.live_front.insert(key.to_string(), Instant::now());
            }
        }
    }

    /// Whether a watch keeps this list current, so it needn't be read again.
    pub(super) fn live_has(&mut self, key: &str) -> bool {
        if !self.live.contains_key(key) {
            return false;
        }
        if let Some(st) = self.lists.get_mut(key) {
            st.fetched = Some(Instant::now());
        }
        true
    }

    // Keep the two rollout lists current between Incident Room reads. Reserve two slots
    // for navigation and give an active page priority when all slots are occupied.
    fn incident_watch(&self,kind:Kind)->bool {
        matches!(kind,Kind::Deployments|Kind::StatefulSets) && !self.power_off("incident")
    }

    fn recently_visible(&self,key:&str)->bool {
        self.live_front.get(key).is_some_and(|t|t.elapsed().as_secs()<IDLE_SECS)
    }

    /// After a list was read whole: watch it from there, when a page in front shows it.
    pub(super) fn live_start(&mut self, key: &str, ctx: &str, kind: Kind, rv: String) {
        let front=self.recently_visible(key);
        if !self.live_on() || self.live_is_off(key) || self.live.contains_key(key) || (!front && !self.incident_watch(kind)) {return}
        let (Some(path), Some(names)) = (path(kind, None), gv(kind)) else { return };
        let here = format!("list|{ctx}|");
        let used=self.live.keys().filter(|k|k.starts_with(&here)).count();
        if !front && used >= MOST-2 {return}
        if used>=MOST {
            let Some(idle)=self.live.keys().find(|k|k.starts_with(&here) && !self.recently_visible(k)).cloned() else {return};
            self.live.remove(&idle);
        }
        let w = Live { stop: Arc::new(AtomicBool::new(false)), child: Arc::new(Mutex::new(None)), got: Arc::new(Mutex::new(Got::default())), applied: Instant::now(), started: Instant::now(), rows_at: Instant::now() };
        let (k, ctx, stop, child, got, egui_ctx) = (self.kubectl.clone(), ctx.to_string(), w.stop.clone(), w.child.clone(), w.got.clone(), self.egui_ctx.clone());
        std::thread::spawn(move || watch_loop(k, ctx, path, names, rv, stop, child, got, egui_ctx));
        self.live.insert(key.to_string(), w);
    }

    /// Every frame: puts what the watches brought into their lists, and ends the ones nobody needs.
    pub(super) fn live_tick(&mut self) {
        if self.live.is_empty() {
            return;
        }
        let on = self.connected && self.live_on();
        for key in self.live.keys().cloned().collect::<Vec<_>>() {
            let ctx = key.split('|').nth(1).unwrap_or("").to_string();
            let Some(kind) = kind_from_key(&key) else {
                self.live.remove(&key);
                continue;
            };
            let front = self.recently_visible(&key) || self.incident_watch(kind);
            if !on || !front || !self.active.contains(&ctx) {
                self.live.remove(&key);
                continue;
            }
            let Some(w) = self.live.get_mut(&key) else { continue };
            let due = w.applied.elapsed() >= APPLY_EVERY;
            let started = w.started;
            let (evs, end, hung, waiting) = match w.got.lock() {
                Ok(mut g) => {
                    let evs = if due { std::mem::take(&mut g.evs) } else { vec![] };
                    (evs, g.end.take(), g.began.map(|b| b.elapsed().as_secs() > hang_secs()).unwrap_or(false), !g.evs.is_empty())
                }
                Err(_) => (vec![], Some(true), false, false),
            };
            // It hangs: ended here and not by waiting for its kubectl, whose output may stay open behind it.
            let end = if hung { Some(false) } else { end };
            if waiting {
                self.egui_ctx.request_repaint_after(APPLY_EVERY);
            }
            // Nothing is read again, so the rows are made again now and then: an age of "40s" mustn't stand still.
            let every = self.prefs.refresh_secs.max(AGES_EVERY);
            if w.rows_at.elapsed().as_secs() >= every {
                w.rows_at = Instant::now();
                if let Some(st) = self.lists.get_mut(&key) {
                    st.rows = st.items.iter().map(|o| make_row(kind, o)).collect();
                    st.gen += 1;
                }
            }
            self.egui_ctx.request_repaint_after(Duration::from_secs(every));
            let Some(w) = self.live.get_mut(&key) else { continue };
            if !evs.is_empty() {
                w.applied = Instant::now();
                let st = self.lists.entry(key.clone()).or_default();
                if apply(kind, &mut st.items, &mut st.rows, &mut st.positions, evs) {
                    st.invalidate_lookups();
                    st.gen += 1;
                    st.fetched = Some(Instant::now());
                    self.after_list(&ctx, kind);
                    self.kept_save(&key);
                }
            }
            if let Some(broken) = end {
                // One that ends right after its list was read would be read and watched over and over: that list
                // is read every few seconds for a while instead.
                let broken = broken || started.elapsed() < Duration::from_secs(10);
                self.live.remove(&key);
                if broken {
                    self.live_off.insert(key.clone(), Instant::now());
                }
                self.fetch_list(&ctx, kind);
            }
        }
    }

    /// This list isn't followed for a while: its watch ended too soon or broke, so it's read now and then.
    pub(super) fn live_is_off(&self, key: &str) -> bool {
        self.live_off.get(key).map(|t| t.elapsed().as_secs() < OFF_SECS).unwrap_or(false)
    }

    /// For Settings: the slowest of the last reads of the open clusters, and how many lists are followed now.
    pub(super) fn took_said(&self) -> Vec<String> {
        let mut all: Vec<(u64, String)> = vec![];
        for (key, l) in &self.lists {
            let (Some(kind), Some(ctx), Some(t)) = (kind_from_key(key), key.split('|').nth(1), &l.took) else { continue };
            if self.active.iter().any(|c| c == ctx) {
                all.push((t.all_ms, took_line(&if self.active.len() > 1 { format!("{} · {}", ctx_label(ctx), kind.label()) } else { kind.label().to_string() }, t, self.live.contains_key(key))));
            }
        }
        all.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let mut out: Vec<String> = all.into_iter().take(6).map(|x| x.1).collect();
        if !out.is_empty() && !self.live.is_empty() {
            out.push(format!("{} followed now", face::many(self.live.len() as i64, "list")));
        }
        out
    }
}

/// A measurement asked for in Settings: how long kubectl takes to start, and how long each open cluster takes for
/// its smallest answer. Together with the read times of the lists it says where the time goes.
#[derive(Default)]
pub(super) struct Speed {
    pub running: bool,
    /// Starting kubectl without asking any cluster, in ms.
    pub start: Option<Result<u64, String>>,
    /// Per cluster: its version asked for, in ms.
    pub asks: Vec<(String, Result<u64, String>)>,
}

/// Starting kubectl takes this long or longer: that is what's slow.
const SLOW_START_MS: u64 = 400;
/// The smallest answer takes this much longer than starting kubectl: the way to the cluster is slow.
const SLOW_WAY_MS: u64 = 700;
/// A list takes this long or longer: worth a word.
const SLOW_LIST_MS: u64 = 3000;

/// What the numbers say, when they say something: the start, the slowest smallest answer, the slowest list.
pub(super) fn speed_reading(start: Option<u64>, ask: Option<u64>, list: Option<u64>) -> Option<&'static str> {
    let start = start?;
    if start >= SLOW_START_MS {
        return Some("Starting kubectl is what takes long on this computer, and every read pays for it. A virus scanner that looks at each program as it starts is a usual cause.");
    }
    let ask = ask?;
    if ask.saturating_sub(start) >= SLOW_WAY_MS {
        return Some("kubectl starts fast, but the cluster is slow with even its smallest answer: the way there takes the time (a proxy, a VPN, or the login).");
    }
    match list {
        Some(l) if l >= SLOW_LIST_MS => Some("kubectl starts fast and the cluster answers fast: the size of the lists is what takes the time."),
        Some(_) => Some("Nothing here is slow."),
        None => None,
    }
}

/// The lines under "Measure": what was measured, in words.
pub(super) fn speed_lines(s: &Speed, many: bool) -> Vec<String> {
    let mut out = vec![];
    match &s.start {
        Some(Ok(ms)) => out.push(format!("Starting kubectl, no cluster asked: {}", secs_said(*ms))),
        Some(Err(e)) => out.push(format!("Starting kubectl didn't work: {}", truncate(e, 160))),
        None => {}
    }
    for (ctx, r) in &s.asks {
        let what = if many { format!("The smallest answer of {}", ctx_label(ctx)) } else { "The cluster's smallest answer".to_string() };
        out.push(match r {
            Ok(ms) => format!("{what}: {}", secs_said(*ms)),
            Err(e) => format!("{what}: none ({})", truncate(e, 160)),
        });
    }
    out
}

/// The answer of the measuring thread, one line each: `start <ms>` or `start ! <why>`, `ask <ctx> <ms>` or `ask <ctx> ! <why>`.
pub(super) fn speed_read(text: &str) -> Speed {
    let mut s = Speed::default();
    let one = |v: &str| match v.strip_prefix("! ") {
        Some(e) => Err(e.to_string()),
        None => v.parse::<u64>().map_err(|_| "not understood".to_string()),
    };
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("start\t") {
            s.start = Some(one(v));
        } else if let Some((ctx, v)) = line.strip_prefix("ask\t").and_then(|x| x.split_once('\t')) {
            s.asks.push((ctx.to_string(), one(v)));
        }
    }
    s
}

impl KubedogApp {
    /// Measures it now (reading only: kubectl's own version, and each open cluster's version).
    pub(super) fn speed_measure(&mut self) {
        if self.speed.running || self.demo || self.screenshot.is_some() {
            return;
        }
        self.speed.running = true;
        let ctxs = self.active.clone();
        self.spawn(move |k| {
            let timed = |args: &[String]| {
                let t = Instant::now();
                match k.run(args) {
                    Ok(_) => t.elapsed().as_millis().to_string(),
                    Err(e) => format!("! {}", e.lines().next().unwrap_or("")),
                }
            };
            let mut out = format!("start\t{}\n", timed(&["version".into(), "--client".into(), "-o".into(), "json".into()]));
            for c in ctxs {
                out.push_str(&format!("ask\t{c}\t{}\n", timed(&version_args(k, &c))));
            }
            Msg::Text { key: "speed".into(), result: Ok(out) }
        });
    }

    pub(super) fn on_speed(&mut self, result: &Result<String, String>) {
        self.speed = speed_read(result.as_deref().unwrap_or(""));
    }

    /// Each row uses one context only. Omit names, addresses and error text from copied timings.
    pub(super) fn timing_summary(&self) -> String {
        let ms=|v:Option<u64>|v.map(secs_said).unwrap_or_else(||"unknown".into());
        let start=self.speed.start.as_ref().and_then(|r|r.as_ref().ok()).copied();
        let mut lines=vec![format!("kubectl start · {}",ms(start))];
        for (i,c) in self.active.iter().enumerate(){
            let ask=self.speed.asks.iter().find(|(ctx,_)|ctx==c).and_then(|(_,r)|r.as_ref().ok()).copied();
            let prefix=format!("list|{c}|");
            let watches=self.live.keys().filter(|k|k.starts_with(&prefix)).count();
            let mut line=format!("Cluster {} · version {} · watches {watches}/{MOST}",i+1,ms(ask));
            let mut longest=None;
            for k in [Kind::Pods,Kind::Deployments,Kind::Events]{
                let Some(t)=self.lists.get(&Self::list_key(c,k)).filter(|l|l.error.is_none()).and_then(|l|l.took.as_ref()) else{continue};
                longest=longest.max(Some(t.all_ms));
                let mode=if self.live.contains_key(&Self::list_key(c,k)){"watching"}else{"list"};
                line.push_str(&format!(" · {} {} (first {}, remaining {}, {} bytes, {mode})",k.label(),secs_said(t.all_ms),secs_said(t.first_ms),secs_said(t.all_ms.saturating_sub(t.first_ms)),t.bytes));
            }
            lines.push(line);
            if let Some(word)=speed_reading(start,ask,longest){lines.push(word.into())}
        }
        lines.join("\n")
    }

}

fn secs_said(ms: u64) -> String {
    if ms < 1000 {
        format!("{ms} ms")
    } else {
        format!("{:.1} s", ms as f64 / 1000.0)
    }
}

/// "Pods: 2.4 s (first rows after 300 ms), 4.1 MB, followed".
pub(super) fn took_line(what: &str, t: &kube::ListHow, followed: bool) -> String {
    let mut s = format!("{what}: {}", secs_said(t.all_ms));
    if t.first_ms + 100 < t.all_ms {
        s.push_str(&format!(" (first rows after {})", secs_said(t.first_ms)));
    }
    s.push_str(&if t.bytes >= 1_000_000 { format!(", {:.1} MB", t.bytes as f64 / 1e6) } else { format!(", {} KB", t.bytes.div_ceil(1000)) });
    if followed {
        s.push_str(", followed");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_measurement_says() {
        // A slow start explains everything else.
        assert!(speed_reading(Some(900), Some(1200), Some(8000)).unwrap().starts_with("Starting kubectl"));
        // A fast start and a slow smallest answer: the way to the cluster.
        assert!(speed_reading(Some(80), Some(1500), Some(8000)).unwrap().contains("the way there"));
        // Both fast: the lists, or nothing.
        assert!(speed_reading(Some(80), Some(200), Some(8000)).unwrap().contains("size of the lists"));
        assert_eq!(speed_reading(Some(80), Some(200), Some(400)), Some("Nothing here is slow."));
        // Not measured, or no cluster answered: nothing is concluded.
        assert_eq!(speed_reading(None, Some(200), Some(8000)), None);
        assert_eq!(speed_reading(Some(80), None, Some(8000)), None);
        assert_eq!(speed_reading(Some(80), Some(200), None), None);
        let s = speed_read("start\t120\nask\tshop\t340\nask\tbank\t! Unable to connect to the server\nrubbish\n");
        assert_eq!(s.start, Some(Ok(120)));
        assert_eq!(s.asks, vec![("shop".to_string(), Ok(340)), ("bank".to_string(), Err("Unable to connect to the server".to_string()))]);
        let l = speed_lines(&s, true);
        assert_eq!(l[0], "Starting kubectl, no cluster asked: 120 ms");
        assert!(l[1].ends_with(": 340 ms") && l[2].contains("none (Unable to connect"));
        assert_eq!(speed_lines(&speed_read("start\t! not found"), false), vec!["Starting kubectl didn't work: not found".to_string()]);
    }
    use serde_json::json;

    #[test]
    fn a_list_is_read_while_it_arrives() {
        let text = br#"{"kind":"PodList","apiVersion":"v1","metadata":{"resourceVersion":"435"},"items":[{"metadata":{"name":"web-1","namespace":"shop"}},{"metadata":{"name":"web-2","namespace":"shop","labels":{"a":"]}"}}}]}"#;
        // Whatever the size of the pieces, the same objects come out, each once.
        for size in [1usize, 7, 40, 1000] {
            let mut r = ListRead::default();
            let mut names = vec![];
            for piece in text.chunks(size) {
                names.extend(r.feed(piece).unwrap().iter().map(|o| o["metadata"]["name"].as_str().unwrap().to_string()));
            }
            r.end().unwrap();
            assert_eq!(names, ["web-1", "web-2"], "pieces of {size}");
            assert_eq!(r.rv.as_deref(), Some("435"));
        }
        // The first object is there before the second has arrived.
        let mut r = ListRead::default();
        let cut = find(text, b"web-2").unwrap();
        assert_eq!(r.feed(&text[..cut]).unwrap().len(), 1);
        assert!(r.end().is_err(), "half a list isn't a list");
        // No items at all, the way Go writes an empty list, and one that is written out over lines.
        let mut r = ListRead::default();
        assert!(r.feed(br#"{"kind":"PodList","metadata":{"resourceVersion":"9"},"items":null}"#).unwrap().is_empty());
        assert!(r.end().is_ok() && r.rv.as_deref() == Some("9"));
        let mut r = ListRead::default();
        assert_eq!(r.feed(b"{\n \"items\": [\n  {\"a\": 1},\n  {\"a\": 2}\n ],\n \"metadata\": {\"resourceVersion\": \"12\"}\n}\n").unwrap().len(), 2);
        assert!(r.end().is_ok() && r.rv.as_deref() == Some("12"), "the version may come after the items");
        // Something that isn't a list.
        let mut r = ListRead::default();
        assert!(r.feed(br#"{"items":"x"}"#).is_err());
        let mut r = ListRead::default();
        assert!(r.feed(b"hello").unwrap().is_empty() && r.end().is_err());
    }

    #[test]
    fn a_version_said_either_way() {
        assert_eq!(version_of(&json!({"gitVersion": "v1.35.0"})), "v1.35.0");
        assert_eq!(version_of(&json!({"clientVersion": {"gitVersion": "v1.28.4"}, "serverVersion": {"gitVersion": "v1.35.0"}})), "v1.35.0");
    }

    #[test]
    fn where_a_kind_is_read() {
        assert_eq!(path(Kind::Pods, None).as_deref(), Some("/api/v1/pods"));
        assert_eq!(path(Kind::Deployments, Some("shop")).as_deref(), Some("/apis/apps/v1/namespaces/shop/deployments"));
        assert_eq!(path(Kind::Ingresses, None).as_deref(), Some("/apis/networking.k8s.io/v1/ingresses"));
        // Secrets never, a node has no namespace, and nothing odd goes into a path.
        assert_eq!(path(Kind::Secrets, None), None);
        assert_eq!(path(Kind::Nodes, Some("shop")), None);
        assert_eq!(path(Kind::Pods, Some("shop/../x")), None);
        assert_eq!(path(Kind::Pods, Some("a?watch=1")), None);
        assert!(rv_ok("435") && !rv_ok("") && !rv_ok("1&x=2"));
        // Only what's about this way of reading goes back to the old way.
        assert!(try_other("Error from server (NotFound): the server could not find the requested resource"));
        assert!(!try_other("Error from server (Forbidden): pods is forbidden: User \"dev\" cannot list resource"));
        assert!(!try_other("Unable to connect to the server: dial tcp 192.0.2.1:6443: i/o timeout"));
    }

    #[test]
    fn changes_go_into_the_list() {
        let pod = |name: &str, uid: &str, phase: &str| json!({"metadata": {"name": name, "namespace": "shop", "uid": uid}, "status": {"phase": phase}});
        let mut items = vec![pod("web-1", "a", "Running"), pod("web-2", "b", "Running")];
        let mut rows: Vec<Row> = items.iter().map(|o| make_row(Kind::Pods, o)).collect();
        let mut at = HashMap::new();
        assert!(!apply(Kind::Pods, &mut items, &mut rows, &mut at, vec![]));
        // One changes, one goes, one comes, and the one that came changes again: the last word counts.
        let evs = vec![(false, pod("web-1", "a", "Failed")), (true, pod("web-2", "b", "Running")), (false, pod("web-3", "c", "Pending")), (false, pod("web-3", "c", "Running"))];
        assert!(apply(Kind::Pods, &mut items, &mut rows, &mut at, evs));
        let seen: Vec<(String, String)> = items.iter().map(|o| (o["metadata"]["name"].as_str().unwrap().to_string(), o["status"]["phase"].as_str().unwrap().to_string())).collect();
        assert_eq!(seen, [("web-1".to_string(), "Failed".to_string()), ("web-3".to_string(), "Running".to_string())]);
        assert_eq!(rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["web-1", "web-3"], "the rows follow the objects");
        // Gone and made again under the same name is a new object; something unknown that goes changes nothing.
        let evs = vec![(true, pod("web-1", "a", "Failed")), (false, pod("web-1", "z", "Pending")), (true, pod("nobody", "q", ""))];
        apply(Kind::Pods, &mut items, &mut rows, &mut at, evs);
        assert_eq!(items.len(), 2);
        assert_eq!(at["c"], 0);
        assert_eq!(at["z"], 1);
        apply(Kind::Pods, &mut items, &mut rows, &mut at, vec![(false, pod("web-3", "c", "Failed"))]);
        assert_eq!(items[0]["status"]["phase"], "Failed");
        assert!(items.iter().any(|o| o["metadata"]["uid"] == "z") && !items.iter().any(|o| o["metadata"]["uid"] == "a"));
    }

    #[test]
    fn lines_of_a_watch() {
        assert!(matches!(event(r#"{"type":"ADDED","object":{"metadata":{"name":"web-1"}}}"#), Ev::Put(o) if o["metadata"]["name"] == "web-1"));
        assert!(matches!(event(r#"{"type":"DELETED","object":{"metadata":{"name":"web-1"}}}"#), Ev::Gone(_)));
        assert!(matches!(event(r#"{"type":"BOOKMARK","object":{"metadata":{"resourceVersion":"77"}}}"#), Ev::Mark(r) if r == "77"));
        assert!(matches!(event(r#"{"type":"ERROR","object":{"code":410,"reason":"Expired"}}"#), Ev::Fail));
        assert!(matches!(event(r#"{"type":"ADDED","object":{"metadata":{"na"#), Ev::Skip), "a line cut off is left out");
        // Only a watch the cluster ended as agreed goes on. A kubectl that failed (the cluster can't be reached)
        // or one that was stopped means the list is read again, and that read says what is wrong.
        assert_eq!(next(true, false), Next::Resume);
        assert_eq!(next(false, false), Next::Relist);
        assert_eq!(next(true, true), Next::Relist);
        // What kubectl's own list adds is added, and the long record of who changed what is dropped.
        let mut o = json!({"metadata": {"name": "web-1", "managedFields": [{"manager": "x"}]}});
        stamp(&mut o, "v1", "Pod");
        assert_eq!(o, json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": "web-1"}}));
        assert_eq!(took_line("Pods", &kube::ListHow { rv: None, first_ms: 300, all_ms: 2400, bytes: 4_100_000 }, true), "Pods: 2.4 s (first rows after 300 ms), 4.1 MB, followed");
        assert_eq!(took_line("Nodes", &kube::ListHow { rv: None, first_ms: 80, all_ms: 80, bytes: 900 }, false), "Nodes: 80 ms, 1 KB");
    }
}
