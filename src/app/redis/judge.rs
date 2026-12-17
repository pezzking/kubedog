//! Redis and Valkey: the parts that decide (no drawing): what the arguments and settings of a pod mean, the figures
//! behind the charts, the rules for why an instance is in trouble and what to do, and the verdict. Everything here is
//! pure, and tested at the bottom. Nothing is read from Redis: only what Kubernetes says of its pods and, when the
//! person agreed, what the exporter next to it says.

use super::*;

// ---------- the image ----------

/// "docker.io/bitnami/redis:7.2.4-debian-12" is "redis": the last part of the repository, in lower case.
pub(super) fn image_name(image: &str) -> String {
    let no_digest = image.split('@').next().unwrap_or("");
    let repo = no_digest.rsplit_once(':').filter(|x| !x.1.contains('/')).map(|x| x.0).unwrap_or(no_digest);
    repo.rsplit('/').next().unwrap_or("").to_lowercase()
}

/// The tag of an image as the version: "redis:8.0.1-alpine" is "8.0.1". Without a tag (or latest) it isn't pinned;
/// by digest only, not known.
pub(super) fn version_of(image: &str) -> Option<String> {
    let (no_digest, digest) = match image.split_once('@') {
        Some((a, _)) => (a, true),
        None => (image, false),
    };
    let tag = no_digest.rsplit_once(':').filter(|x| !x.1.contains('/')).map(|x| x.1);
    match tag {
        Some("latest") | None if !digest => Some("latest".into()),
        Some(t) => {
            // "8.0.1-alpine", "7-alpine", "v7.0.15", "7.2.4-debian-12-r0": the numbers at the front.
            let num: String = t.trim_start_matches('v').chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
            let num = num.trim_end_matches('.');
            Some(if num.is_empty() { t.to_string() } else { num.to_string() })
        }
        None => None,
    }
}

// ---------- arguments ----------

/// The value of `--name value` or `--name=value`; an empty value (`--save ""`) is a value.
pub(super) fn flag(w: &[String], name: &str) -> Option<String> {
    let mut it = w.iter();
    while let Some(x) = it.next() {
        if x == name {
            return it.next().filter(|v| !v.starts_with("--")).cloned();
        }
        if let Some(v) = x.strip_prefix(name).and_then(|r| r.strip_prefix('=')) {
            return Some(v.to_string());
        }
    }
    None
}

/// What follows `--name` up to the next flag, joined: `--save 900 1 300 10` is "900 1 300 10".
pub(super) fn flag_rest(w: &[String], name: &str) -> Option<String> {
    let i = w.iter().position(|x| x == name || x.starts_with(&format!("{name}=")))?;
    if let Some(v) = w[i].strip_prefix(name).and_then(|r| r.strip_prefix('=')) {
        return Some(v.to_string());
    }
    let rest: Vec<&str> = w[i + 1..].iter().take_while(|x| !x.starts_with("--")).map(|x| x.as_str()).collect();
    Some(rest.join(" ").trim().to_string())
}

/// Memory as Redis writes it: `256mb`, `1gb`, `500m`, `2g`, `1048576` (k, m and g are thousands, kb, mb and gb 1024s).
pub(super) fn parse_memory(text: &str) -> Option<f64> {
    let t = text.trim().to_lowercase();
    let at = t.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(t.len());
    let n: f64 = t[..at].parse().ok()?;
    let f = match &t[at..] {
        "" | "b" => 1.0,
        "k" => 1e3,
        "kb" => 1024.0,
        "m" => 1e6,
        "mb" => 1024.0 * 1024.0,
        "g" => 1e9,
        "gb" => 1024.0 * 1024.0 * 1024.0,
        _ => return None,
    };
    Some(n * f)
}

/// Bytes the way a person reads them: "256 Mi", "1.5 Gi".
pub(super) fn bytes(b: f64) -> String {
    let (v, u) = resources::fmt_mem(b);
    format!("{v} {u}")
}

/// What `--save` says, in words: "" turns it off.
pub(super) fn save_words(save: &str) -> String {
    let nums: Vec<&str> = save.split_whitespace().collect();
    if nums.is_empty() {
        return "off".into();
    }
    let rules: Vec<String> = nums.chunks(2).filter(|c| c.len() == 2).map(|c| format!("{} {} in {} s", c[1], if c[1] == "1" { "change" } else { "changes" }, c[0])).collect();
    format!("a snapshot after {}", rules.join(", or "))
}

// ---------- what a pod says it is ----------

/// "cache-master" and "cache-replicas" are one instance, "cache": the name without what says its part. Operators
/// that put a prefix in front (`rfr-cache`, `rfs-cache`) are read the same way.
pub(super) fn base_name(workload: &str) -> String {
    const SUFFIXES: [&str; 14] = ["-master", "-masters", "-primary", "-replica", "-replicas", "-slave", "-slaves", "-node", "-nodes", "-leader", "-follower", "-sentinel", "-sentinels", "-redis-cluster"];
    let mut name = workload;
    for p in ["rfr-", "rfs-"] {
        if let Some(rest) = name.strip_prefix(p).filter(|r| !r.is_empty()) {
            name = rest;
            break;
        }
    }
    for s in SUFFIXES {
        if let Some(rest) = name.strip_suffix(s).filter(|r| !r.is_empty()) {
            return rest.to_string();
        }
    }
    name.to_string()
}

/// A pod's part, from its labels, its arguments and the name of its workload. Sentinels and clusters are told
/// first: a cluster's pods are all alike, and a sentinel is no data holder.
pub(super) fn role_of(tokens: &[String], image: &str, labels: &Value, workload: &str) -> Role {
    let name = image_name(image);
    let programs = |p: &str| tokens.iter().any(|t| t.rsplit('/').next() == Some(p));
    if programs("redis-sentinel") || programs("valkey-sentinel") || tokens.iter().any(|t| t == "--sentinel") || name.ends_with("sentinel") || tokens.iter().any(|t| t.ends_with("sentinel.conf")) {
        return Role::Sentinel;
    }
    let enabled = flag(tokens, "--cluster-enabled").map(|v| v == "yes").unwrap_or(false);
    if enabled || name.ends_with("-cluster") || labels["redis_setup_type"].as_str() == Some("cluster") {
        return Role::Cluster;
    }
    let word = |s: &str| match s.to_lowercase().as_str() {
        "master" | "primary" | "leader" => Some(Role::Primary),
        "slave" | "replica" | "replicas" | "follower" => Some(Role::Replica),
        _ => None,
    };
    for key in ["redis-role", "redisfailovers-role", "role", "app.kubernetes.io/component"] {
        if let Some(r) = labels[key].as_str().and_then(word) {
            return r;
        }
    }
    if flag(tokens, "--replicaof").is_some() || flag(tokens, "--slaveof").is_some() {
        return Role::Replica;
    }
    for (suffix, role) in [("-master", Role::Primary), ("-primary", Role::Primary), ("-leader", Role::Primary), ("-replicas", Role::Replica), ("-replica", Role::Replica), ("-slave", Role::Replica), ("-follower", Role::Replica)] {
        if workload.ends_with(suffix) {
            return role;
        }
    }
    Role::Server
}

/// Whether and from where a password is set, from the pod's own settings; the password itself is never kept.
pub(super) fn password_of(p: &Value) -> Password {
    let mut open = false;
    for c in p["spec"]["containers"].as_array().into_iter().flatten() {
        let w = tokens(c);
        let who = if super::is_exporter(c) { "the exporter's settings" } else { "its settings" };
        if flag(&w, "--requirepass").is_some() || flag(&w, "--masterauth").is_some() {
            return Password::Set("its arguments".into());
        }
        for e in c["env"].as_array().into_iter().flatten() {
            let name = e["name"].as_str().unwrap_or("");
            if matches!(name, "REDIS_PASSWORD" | "REDIS_PASS" | "REDISCLI_AUTH" | "VALKEY_PASSWORD" | "REDIS_PASSWORD_FILE" | "VALKEY_PASSWORD_FILE" | "REDIS_AUTH" | "REQUIREPASS") {
                return Password::Set(match e["valueFrom"]["secretKeyRef"]["name"].as_str() {
                    Some(s) => format!("secret {s}"),
                    None => who.to_string(),
                });
            }
            if name == "ALLOW_EMPTY_PASSWORD" && e["value"].as_str() == Some("yes") {
                open = true;
            }
        }
    }
    if open {
        Password::Open
    } else {
        Password::NotSeen
    }
}

// ---------- the figures ----------

/// How long ago, at most, a reading counts as "lately" for the rates.
pub(super) const LATELY: i64 = 300;
/// And for evictions and turned-away clients.
pub(super) const EVICTIONS: i64 = 600;
/// And for a rate.
pub(super) const RATE: i64 = 75;

/// A gauge over the readings, oldest first; readings without it are left out.
pub(super) fn gauge_series(trail: &[(i64, Value)], key: &str) -> Vec<f64> {
    trail.iter().filter_map(|x| x.1[key].as_f64()).collect()
}

/// A counter's rate per second between each two readings; a pod that started again leaves a gap, left out.
pub(super) fn rate_series(trail: &[(i64, Value)], key: &str) -> Vec<f64> {
    trail
        .windows(2)
        .filter_map(|w| {
            let (dt, a, b) = ((w[1].0 - w[0].0) as f64, w[0].1[key].as_f64()?, w[1].1[key].as_f64()?);
            (dt > 0.0 && b >= a).then(|| (b - a) / dt)
        })
        .collect()
}

/// What a counter gained over the readings within `span` seconds of the newest, and the seconds that covers.
fn gained(trail: &[(i64, Value)], key: &str, span: i64) -> (f64, f64) {
    let Some(last) = trail.last() else { return (0.0, 0.0) };
    let (mut sum, mut secs) = (0.0, 0.0);
    for w in trail.windows(2).filter(|w| last.0 - w[0].0 <= span) {
        if let (Some(a), Some(b)) = (w[0].1[key].as_f64(), w[1].1[key].as_f64()) {
            if b >= a && w[1].0 > w[0].0 {
                sum += b - a;
                secs += (w[1].0 - w[0].0) as f64;
            }
        }
    }
    (sum, secs)
}

pub(super) fn rate_now(trail: &[(i64, Value)], key: &str) -> Option<f64> {
    let (sum, secs) = gained(trail, key, RATE);
    (secs > 0.0).then(|| sum / secs)
}

/// What a counter gained within `span` seconds; None without two readings in it.
pub(super) fn counted(trail: &[(i64, Value)], key: &str, span: i64) -> Option<f64> {
    let (sum, secs) = gained(trail, key, span);
    (secs > 0.0).then_some(sum)
}

/// The share of reads that found their key, between each two readings.
pub(super) fn hit_series(trail: &[(i64, Value)]) -> Vec<f64> {
    trail
        .windows(2)
        .filter_map(|w| {
            let d = |k: &str| Some(w[1].1[k].as_f64()? - w[0].1[k].as_f64()?);
            let (h, m) = (d("hits")?, d("misses")?);
            (h >= 0.0 && m >= 0.0 && h + m > 0.0).then(|| h / (h + m))
        })
        .collect()
}

/// Everything the page says about how busy it is, from the readings kept.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Load {
    /// Operations a second, over the last minute or so.
    pub ops: Option<f64>,
    pub clients: Option<f64>,
    pub blocked: Option<f64>,
    /// The fullest pod's memory in use and its maxmemory (0: none set).
    pub mem: Option<f64>,
    pub mem_max: Option<f64>,
    /// Reads that found their key, 0 to 1: lately when there are two readings to tell, else since it started.
    pub hit: Option<f64>,
    pub hit_lately: bool,
    pub keys: Option<f64>,
    /// Keys thrown out to make room: since it started, and in the last ten minutes.
    pub evicted: Option<f64>,
    pub evicted_lately: Option<f64>,
    pub rejected_lately: Option<f64>,
    /// Seconds the readings cover.
    pub span: i64,
}

impl Load {
    /// How full the memory is, against maxmemory: None when there's none set.
    pub fn full(&self) -> Option<f64> {
        match (self.mem, self.mem_max) {
            (Some(m), Some(x)) if x > 0.0 => Some(m / x),
            _ => None,
        }
    }
}

/// None when no reading holds anything about how busy it is.
pub(super) fn load(trail: &[(i64, Value)]) -> Option<Load> {
    let last = &trail.last()?.1;
    if last["got"].as_u64().unwrap_or(0) == 0 {
        return None;
    }
    let n = |k: &str| last[k].as_f64();
    let (hits, misses) = (counted(trail, "hits", LATELY), counted(trail, "misses", LATELY));
    let (hit, hit_lately) = match (hits, misses) {
        (Some(h), Some(m)) if h + m > 0.0 => (Some(h / (h + m)), true),
        _ => match (n("hits"), n("misses")) {
            (Some(h), Some(m)) if h + m > 0.0 => (Some(h / (h + m)), false),
            _ => (None, false),
        },
    };
    Some(Load {
        ops: rate_now(trail, "commands"),
        clients: n("clients"),
        blocked: n("blocked"),
        mem: n("mem"),
        mem_max: n("mem_max"),
        hit,
        hit_lately,
        keys: n("keys"),
        evicted: n("evicted"),
        evicted_lately: counted(trail, "evicted", EVICTIONS),
        rejected_lately: counted(trail, "rejected", EVICTIONS),
        span: trail.first().map(|f| trail.last().map(|l| l.0).unwrap_or(0) - f.0).unwrap_or(0),
    })
}

/// The lines of the small charts, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Series {
    pub ops: Vec<f64>,
    pub mem: Vec<f64>,
    pub clients: Vec<f64>,
    pub hit: Vec<f64>,
    pub evicted: Vec<f64>,
}

pub(super) fn series(trail: &[(i64, Value)]) -> Series {
    Series { ops: rate_series(trail, "commands"), mem: gauge_series(trail, "mem"), clients: gauge_series(trail, "clients"), hit: hit_series(trail), evicted: rate_series(trail, "evicted") }
}

/// A rate of operations: "1 240", "86", "0.4".
pub(super) fn per_second(x: f64) -> String {
    if x >= 10.0 {
        spaced(x)
    } else if x >= 0.05 {
        format!("{x:.1}")
    } else {
        "0".into()
    }
}

/// A count with spaces: 12 400.
pub(super) fn spaced(n: f64) -> String {
    let s = format!("{:.0}", n.abs());
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(ch);
    }
    if n < 0.0 {
        format!("-{out}")
    } else {
        out
    }
}

/// "3 hours ago" for a time in seconds since 1970, when it's known.
pub(super) fn ago(at: f64, now: i64) -> String {
    let s = (now - at as i64).max(0);
    if s < 60 {
        "just now".into()
    } else {
        format!("{} ago", kube::human_duration(s))
    }
}

// ---------- the rules ----------

/// One thing worth saying about an instance: what it is, why, and what to do about it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Finding {
    pub tone: Tone,
    pub title: String,
    pub why: String,
    pub todo: String,
}

impl Finding {
    fn new(tone: Tone, title: impl Into<String>, why: impl Into<String>, todo: impl Into<String>) -> Finding {
        Finding { tone, title: title.into(), why: why.into(), todo: todo.into() }
    }
    /// The same as a line of the health checks.
    pub fn check(&self) -> Check {
        Check { tone: self.tone, title: self.title.clone(), detail: if self.todo.is_empty() { self.why.clone() } else { format!("{} {}", self.why, self.todo) } }
    }
}

/// How an instance is reached from inside and from outside the cluster.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Svc {
    pub name: String,
    /// "cache.shop.svc:6379"
    pub address: String,
    pub ports: String,
    /// ClusterIP, NodePort, LoadBalancer or ExternalName.
    pub kind: String,
    pub headless: bool,
    /// The address or name it's given from outside, when it has one.
    pub outside: Option<String>,
}

/// Whether a service is open to more than the cluster.
pub(super) fn exposed(s: &Svc) -> bool {
    matches!(s.kind.as_str(), "NodePort" | "LoadBalancer")
}

fn rank(t: Tone) -> u8 {
    match t {
        Tone::Danger => 0,
        Tone::Warning => 1,
        _ => 2,
    }
}

fn many(n: usize, one: &str) -> String {
    face::many(n as i64, one)
}

/// The pods that are held up by what Kubernetes says, by the word it says it with.
fn stuck(f: &Found, s: &str) -> usize {
    f.pods.iter().filter(|p| p.state == s).count()
}

/// Whether a pod's data sits on a volume of its own.
pub(super) fn on_volume(p: &Pod) -> bool {
    !p.claims.is_empty()
}

/// Whether saving is switched off on purpose (`--save ""` and no append-only file): a cache, not a store.
pub(super) fn is_cache(f: &Found) -> bool {
    f.settings.save.as_deref() == Some("") && f.settings.appendonly != Some(true)
}

/// Look it over, worst first: from how its pods are set up and are, and (when asked) what the exporter said.
/// `data` is the last answer, `load` the figures made of the readings, `reach` the services in front of it (None
/// when they aren't read).
pub(super) fn findings(f: &Found, data: Option<&Value>, load: Option<&Load>, reach: Option<&[Svc]>, now: i64) -> Vec<Finding> {
    let mut out: Vec<Finding> = vec![];
    let (up, all) = (f.pods.iter().filter(|p| p.ready).count(), f.pods.len());
    let limit = f.memory_limit;
    let n = stuck(f, "Unschedulable");
    if n > 0 {
        out.push(Finding::new(Tone::Danger, format!("{} can't be placed on a node", many(n, "pod")), "No node takes them: not enough memory or a taint that isn't tolerated, or its volume is in another zone.", "See the pod's Scheduling tab."));
    }
    let pulling = stuck(f, "ImagePullBackOff") + stuck(f, "ErrImagePull");
    if pulling > 0 {
        out.push(Finding::new(Tone::Danger, "Its image can't be pulled", "The registry refused it, or the name or tag is wrong.", "See the pod's Events."));
    }
    let crash = stuck(f, "CrashLoopBackOff") + stuck(f, "Error") + stuck(f, "RunContainerError") + stuck(f, "CreateContainerConfigError");
    if crash > 0 {
        out.push(Finding::new(Tone::Danger, "It keeps stopping", format!("{} start and stop again.", many(crash, "pod")), "Read the log of one: Redis says in its last lines why it stopped (a bad setting, a full disk, a file it can't write)."));
    }
    // Killed for memory: the one that bites a cache that grows.
    let oom_now = stuck(f, "OOMKilled");
    let oom_before = f.pods.iter().filter(|p| p.ready && p.oom).count();
    if oom_now > 0 || oom_before > 0 {
        let size = limit.map(|l| format!("its memory limit of {}", bytes(l))).unwrap_or_else(|| "the memory the node had for it".into());
        let what = match f.settings.maxmemory {
            Some(m) if limit.map(|l| m >= l).unwrap_or(false) => format!("Redis was told it may use {}, which is not below {size}.", bytes(m)),
            Some(m) => format!("Redis may use {} of it by its settings, and it needs more than that to save and copy (a snapshot can nearly double what it holds while it's written).", bytes(m)),
            None => format!("Redis has no maxmemory in its arguments, so it grows until it meets {size}."),
        };
        let (tone, title) = if oom_now > 0 { (Tone::Danger, "Killed for using too much memory") } else { (Tone::Warning, "It was killed for using too much memory") };
        out.push(Finding::new(tone, title, what, "Raise the pod's memory limit, and set maxmemory to about three quarters of it so Redis throws old keys out (or refuses writes) before the kernel kills it."));
    }
    // Whether the pods run at all (after what says why, so that comes first when they're equally bad).
    if up == 0 && all > 0 {
        let why = if f.pods.iter().all(|p| matches!(p.state.as_str(), "Pending" | "ContainerCreating" | "PodInitializing")) { "It is starting: no pod is ready yet." } else { "No pod answers its readiness check." };
        out.push(Finding::new(Tone::Danger, "No pod is ready", why, "Open a pod to see its events and its log."));
    } else if up < all {
        out.push(Finding::new(Tone::Warning, format!("{up} of {all} pods ready"), format!("{} aren't ready.", many(all - up, "pod")), "Open the ones that aren't to see their events and their log."));
    }
    // Memory limits and maxmemory.
    let from_metrics = load.and_then(|l| l.mem_max);
    let maxmem = from_metrics.map(|m| (m > 0.0).then_some(m)).unwrap_or(f.settings.maxmemory);
    let known = from_metrics.is_some() || f.settings.maxmemory.is_some();
    match (maxmem, limit) {
        (Some(m), Some(l)) if m >= l => out.push(Finding::new(Tone::Danger, "maxmemory isn't below the memory limit", format!("Redis may grow to {}, and the pod is killed at {}.", bytes(m), bytes(l)), "Set maxmemory to about three quarters of the memory limit.")),
        (Some(m), Some(l)) if m > l * 0.85 => out.push(Finding::new(Tone::Warning, "Little room beyond maxmemory", format!("maxmemory is {} of a {} limit. Saving and copying to replicas need memory on top of what the data takes.", bytes(m), bytes(l)), "Keep maxmemory near three quarters of the memory limit.")),
        (None, Some(l)) if known => out.push(Finding::new(Tone::Warning, "maxmemory isn't set", format!("Redis grows without a stop until the pod's {} limit kills it.", bytes(l)), "Set maxmemory (about three quarters of the limit) and a policy: allkeys-lru for a cache, noeviction for a store.")),
        (None, None) if known => out.push(Finding::new(Tone::Warning, "No memory limit and no maxmemory", "Redis may take all the memory of its node.", "Give the pod a memory limit and set maxmemory below it.")),
        (None, _) if !known => {
            let conf = if f.settings.conf.is_some() { " Its arguments name a config file, which Kubedog doesn't read." } else { " A config file in the image or a mounted one may set it." };
            out.push(Finding::new(Tone::Muted, "maxmemory isn't seen", format!("It's not in its arguments.{conf}"), "Look inside it (the exporter tells) to be sure."))
        }
        _ => {}
    }
    if let Some(l) = load {
        if let Some(full) = l.full().filter(|x| *x >= 0.9) {
            let policy = f.settings.policy.clone().unwrap_or_default();
            let what = if policy == "noeviction" || policy.is_empty() { "When it's full, writes are refused (with the default policy, noeviction)." } else { "When it's full, Redis throws keys out to make room." };
            out.push(Finding::new(if full >= 0.97 { Tone::Danger } else { Tone::Warning }, "Memory is nearly full", format!("{:.0}% of maxmemory is in use. {what}", full * 100.0), "Raise maxmemory (and the pod's memory limit), or set a TTL on keys, or find the big ones with redis-cli --bigkeys."));
        }
        if let Some(e) = l.evicted_lately.filter(|e| *e > 0.0) {
            out.push(Finding::new(Tone::Warning, "Keys are thrown out to make room", format!("{} in the last 10 minutes. The memory is full: Redis removes keys by its policy to take new ones.", spaced(e)), "Fine for a cache. If these keys are needed, raise maxmemory and the memory limit."));
        }
        if let Some(r) = l.rejected_lately.filter(|r| *r > 0.0) {
            out.push(Finding::new(Tone::Warning, "Clients are turned away", format!("{} connections refused in the last 10 minutes: it has reached maxclients.", spaced(r)), "Find who opens many connections (a missing pool), or raise maxclients."));
        }
        if let Some(b) = l.blocked.filter(|b| *b >= 10.0) {
            out.push(Finding::new(Tone::Muted, "Many clients are waiting", format!("{b:.0} clients are blocked on lists or streams."), ""));
        }
    }
    // Persistence.
    let (kept, lost): (Vec<&Pod>, Vec<&Pod>) = f.pods.iter().filter(|p| p.role != Role::Sentinel).partition(|p| on_volume(p));
    if !lost.is_empty() && !is_cache(f) {
        let (title, tone) = if kept.is_empty() { ("Its data is lost when a pod is replaced", Tone::Warning) } else { ("Some pods keep their data on no volume", Tone::Warning) };
        let which = if kept.is_empty() { String::new() } else { format!(" {}.", lost.iter().take(3).map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")) };
        out.push(Finding::new(tone, title, format!("Nothing is kept on a volume: a restart of the container keeps a scratch folder, but a new pod, a drain or a deletion starts empty.{which}"), "Give it a persistent volume (a volumeClaimTemplate), or switch saving off on purpose (--save \"\") if it only caches."));
    }
    // What the exporter said.
    if let Some(d) = data {
        let pods: Vec<&Value> = d["pods"].as_array().into_iter().flatten().collect();
        let down: Vec<&str> = pods.iter().filter(|p| p["up"].as_f64() == Some(0.0)).filter_map(|p| p["name"].as_str()).collect();
        if !down.is_empty() {
            out.push(Finding::new(Tone::Danger, "The exporter can't reach Redis", format!("{} answer, but say Redis doesn't.", down.join(", ")), "Redis may be stopped or refusing the exporter's login; look at the log of that pod."));
        }
        let unsynced: Vec<&str> = pods.iter().filter(|p| p["role"].as_str() == Some("slave") && p["link"].as_f64() == Some(0.0)).filter_map(|p| p["name"].as_str()).collect();
        if !unsynced.is_empty() {
            out.push(Finding::new(Tone::Danger, if unsynced.len() == 1 { "A replica is not in sync" } else { "Replicas are not in sync" }, format!("{} lost the link to the primary, so it serves old data.", unsynced.join(", ")), "Check that the primary is up and its service resolves, that the password matches (masterauth), and the replica's log."));
        }
        let behind: Vec<(&str, f64)> = pods.iter().filter(|p| p["role"].as_str() == Some("slave") && p["link"].as_f64() == Some(1.0)).filter_map(|p| Some((p["name"].as_str()?, p["idle"].as_f64().filter(|s| *s > 30.0)?))).collect();
        if let Some((name, s)) = behind.first() {
            out.push(Finding::new(Tone::Warning, "A replica hears little from its primary", format!("{name} heard nothing for {s:.0} s."), "A busy primary, a slow network or a stuck replica: look at both logs."));
        }
        let primaries = d["slaves"].as_f64();
        let replicas = f.pods.iter().filter(|p| p.role == Role::Replica).count();
        if let (Some(s), true) = (primaries, replicas > 0) {
            if (s as usize) < replicas && unsynced.is_empty() {
                out.push(Finding::new(Tone::Warning, "The primary sees fewer replicas than there are", format!("It has {} connected, and {} replica pods exist.", s as usize, replicas), "A replica that is starting or lost its link: open the replicas."));
            }
        }
        if d["save_failed"].as_u64().unwrap_or(0) > 0 {
            out.push(Finding::new(Tone::Danger, "Saving to disk fails", "The last snapshot or the append-only file could not be written. By default Redis then refuses writes.", "Look for a full or read-only volume, or wrong file permissions, in the log and the volume's usage."));
        }
        if let (Some(at), Some(ch)) = (d["last_save"].as_f64().filter(|a| *a > 0.0), d["changes"].as_f64()) {
            if ch > 0.0 && now - at as i64 > 3 * 86400 && !is_cache(f) && f.pods.iter().any(on_volume) {
                out.push(Finding::new(Tone::Warning, "No snapshot for a long time", format!("The last one was {}, and {} changes since aren't saved by a snapshot.", ago(at, now), spaced(ch)), "Check its save rules (--save) and that the append-only file is on."));
            }
        }
        let asked = d["asked"].as_u64().unwrap_or(0);
        if asked > 0 && d["got"].as_u64().unwrap_or(0) == 0 {
            let code = d["refused"].as_u64().map(|c| format!(" (answer {c})")).unwrap_or_default();
            out.push(Finding::new(Tone::Muted, "How busy it is isn't known", format!("The exporter's metrics weren't read{code}."), ""));
        }
        for e in d["errors"].as_array().into_iter().flatten().filter_map(|e| e.as_str()) {
            out.push(Finding::new(Tone::Warning, "Couldn't ask a pod", e.to_string(), ""));
        }
    }
    // Several of a kind that need a quorum.
    let count = |r: Role| f.pods.iter().filter(|p| p.role == r).count();
    let sentinels = count(Role::Sentinel);
    if sentinels > 0 && sentinels < 3 {
        out.push(Finding::new(Tone::Warning, format!("Only {} to vote", many(sentinels, "sentinel")), "Sentinels need a majority to choose a new primary: with fewer than three, losing one stops the failover.", "Run three (or any odd number) of sentinels on different nodes."));
    }
    let nodes = count(Role::Cluster);
    if nodes > 0 && nodes < 3 {
        out.push(Finding::new(Tone::Danger, "A cluster needs three or more pods", format!("Only {} found: Redis Cluster doesn't work with fewer than three primaries.", nodes), "Add pods, or run it as a single Redis if it need not be sharded."));
    }
    // Who can reach it, and with what.
    let open = matches!(f.password, Password::Open) || matches!(f.password, Password::NotSeen);
    if let Some(svcs) = reach {
        let outside: Vec<&Svc> = svcs.iter().filter(|s| exposed(s)).collect();
        if let (Some(s), true) = (outside.first(), open) {
            out.push(Finding::new(
                Tone::Danger,
                "Open to the network without a password",
                format!("Service {} ({}) is reachable from outside the cluster, and no password is set in its pod.", s.name, s.kind),
                "Set a password (requirepass) at once, and close the service unless something outside needs it. Redis without a password gives anyone who reaches it all its data, and often a way onto the machine.",
            ));
        }
    }
    if matches!(f.password, Password::Open) {
        out.push(Finding::new(Tone::Warning, "It has no password", "Its settings say an empty password is allowed: any pod in the cluster can read and change everything.", "Set a password from a secret, and give clients the same."));
    } else if matches!(f.password, Password::NotSeen) {
        out.push(Finding::new(Tone::Muted, "No password seen", "None in the pod's arguments or settings. One in a mounted config file wouldn't show here (Kubedog doesn't read config files).", "If it has none, set one from a secret."));
    }
    if matches!(&f.password, Password::Set(w) if w == "its arguments") {
        out.push(Finding::new(Tone::Muted, "The password is written in the pod's arguments", "Anyone who may read the pod can read it there.", "Give it from a secret (an environment variable or a mounted file) instead."));
    }
    if f.image.ends_with(":latest") || (!f.image.is_empty() && !f.image.contains(':') && !f.image.contains('@')) {
        out.push(Finding::new(Tone::Muted, "Its image isn't pinned", "The tag is latest (or none): a restart may bring a new major version of Redis.", "Name a version."));
    }
    out.sort_by_key(|c| rank(c.tone));
    out
}

// ---------- the verdict ----------

/// Where an instance stands, in a word.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum State {
    Running,
    Look,
    Partly,
    Starting,
    Broken,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Running => "Running",
            State::Look => "To look at",
            State::Partly => "Partly down",
            State::Starting => "Starting",
            State::Broken => "Down",
        }
    }
}

/// What the page says first: a state, a line, why, and what to do.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Verdict {
    pub state: State,
    pub tone: Tone,
    pub headline: String,
    pub why: Vec<String>,
    pub todo: Vec<String>,
}

pub(super) fn verdict(f: &Found, found: &[Finding]) -> Verdict {
    let (up, all) = (f.pods.iter().filter(|p| p.ready).count(), f.pods.len());
    let worst = found.iter().find(|x| matches!(x.tone, Tone::Danger | Tone::Warning));
    let starting = f.pods.iter().all(|p| matches!(p.state.as_str(), "Pending" | "ContainerCreating" | "PodInitializing") || p.ready);
    let (state, tone) = if up == 0 {
        if starting { (State::Starting, Tone::Info) } else { (State::Broken, Tone::Danger) }
    } else if up < all {
        (State::Partly, if found.iter().any(|x| x.tone == Tone::Danger) { Tone::Danger } else { Tone::Warning })
    } else {
        match worst {
            Some(w) => (State::Look, w.tone),
            None => (State::Running, Tone::Success),
        }
    };
    let what = topology(f);
    let mut why: Vec<String> = vec![];
    let mut todo: Vec<String> = vec![];
    let headline = match (state, worst) {
        (State::Running, _) => format!("Running: {} ready", ready_words(up, all)),
        (State::Starting, _) => "Starting: no pod is ready yet".to_string(),
        (_, Some(w)) => {
            why.push(w.why.clone());
            if !w.todo.is_empty() {
                todo.push(w.todo.clone());
            }
            w.title.clone()
        }
        _ => format!("{} ready", ready_words(up, all)),
    };
    if state == State::Running {
        why.push(format!("{what}."));
    } else {
        // The next findings, by their titles only: the checks list has all of them.
        let more: Vec<&str> = found.iter().filter(|x| matches!(x.tone, Tone::Danger | Tone::Warning)).skip(1).take(2).map(|x| x.title.as_str()).collect();
        if !more.is_empty() {
            why.push(format!("Also: {}.", more.join("; ")));
        }
    }
    Verdict { state, tone, headline, why, todo }
}

fn ready_words(up: usize, all: usize) -> String {
    format!("{up} of {all} pods")
}

/// What it is, in words: "Standalone", "1 primary and 2 replicas", "3 sentinels", "Cluster of 6".
pub(super) fn topology(f: &Found) -> String {
    let n = |r: Role| f.pods.iter().filter(|p| p.role == r).count();
    let data = f.pods.len() - n(Role::Sentinel);
    let mut s = if n(Role::Cluster) > 0 {
        format!("Cluster of {}", n(Role::Cluster))
    } else if data == 0 {
        String::new()
    } else if n(Role::Primary) > 0 || n(Role::Replica) > 0 {
        let (p, r, rest) = (n(Role::Primary), n(Role::Replica), n(Role::Server));
        if rest == 0 && r == 0 && p == 1 {
            "Standalone".to_string()
        } else if rest == 0 {
            format!("{} and {}", if p == 1 { "1 primary".to_string() } else { format!("{p} primaries") }, many(r, "replica"))
        } else {
            format!("{data} pods; the part of {rest} isn't told")
        }
    } else if data == 1 {
        "Standalone".to_string()
    } else {
        format!("{data} copies; which one is the primary isn't told")
    };
    let sentinels = n(Role::Sentinel);
    if sentinels > 0 {
        let t = many(sentinels, "sentinel");
        s = if s.is_empty() { t } else { format!("{s}, watched by {t}") };
    } else if f.guarded {
        s = format!("{s}, with a sentinel in each pod");
    }
    if s.is_empty() {
        "Not known".into()
    } else {
        s
    }
}

/// The role a pod really has when the exporter told it: "primary", "replica", else what the pod's own part says.
pub(super) fn role_word(p: &Pod, told: Option<&str>) -> &'static str {
    match told {
        Some("master") => "primary",
        Some("slave") => "replica",
        Some("sentinel") => "sentinel",
        _ => match p.role {
            Role::Primary => "primary",
            Role::Replica => "replica",
            Role::Sentinel => "sentinel",
            Role::Cluster => "cluster node",
            Role::Server => "not told",
        },
    }
}

/// How it keeps its data, in words, from the pods' volumes and the saving settings.
pub(super) fn persistence_words(f: &Found) -> (String, Tone) {
    let data: Vec<&Pod> = f.pods.iter().filter(|p| p.role != Role::Sentinel).collect();
    let kept = data.iter().filter(|p| on_volume(p)).count();
    if data.is_empty() {
        return ("not known".into(), Tone::Muted);
    }
    if kept == data.len() {
        let claims: Vec<&str> = data.iter().flat_map(|p| p.claims.iter().map(|c| c.as_str())).take(3).collect();
        let more = if data.len() > 3 { ", …" } else { "" };
        return (format!("on a volume ({}{more})", claims.join(", ")), Tone::Success);
    }
    if is_cache(f) {
        return ("none, saving is off: a cache".into(), Tone::Muted);
    }
    if kept == 0 {
        let host = data.iter().any(|p| p.host);
        return (if host { "on the node's disk (hostPath): gone if a pod moves to another node" } else { "none: its data is lost when a pod is replaced" }.into(), Tone::Warning);
    }
    (format!("{kept} of {} pods have a volume", data.len()), Tone::Warning)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn images_and_versions() {
        assert_eq!(image_name("docker.io/bitnami/redis:7.2.4-debian-12"), "redis");
        assert_eq!(image_name("localhost:5000/valkey"), "valkey");
        assert_eq!(image_name("oliver006/redis_exporter:v1.62.0"), "redis_exporter");
        assert_eq!(version_of("redis:8.0.1-alpine").as_deref(), Some("8.0.1"));
        assert_eq!(version_of("valkey/valkey:9.0-alpine").as_deref(), Some("9.0"));
        assert_eq!(version_of("redis:7-alpine").as_deref(), Some("7"));
        assert_eq!(version_of("quay.io/opstree/redis:v7.0.15").as_deref(), Some("7.0.15"));
        assert_eq!(version_of("redis").as_deref(), Some("latest"));
        assert_eq!(version_of("redis:latest").as_deref(), Some("latest"));
        assert_eq!(version_of("redis@sha256:abc"), None);
    }

    #[test]
    fn memory_and_saving_as_redis_writes_them() {
        assert_eq!(parse_memory("256mb"), Some(256.0 * 1048576.0));
        assert_eq!(parse_memory("1GB"), Some(1073741824.0));
        assert_eq!(parse_memory("500m"), Some(500e6));
        assert_eq!(parse_memory("1048576"), Some(1048576.0));
        assert_eq!(parse_memory("lots"), None);
        let w = |s: &str| s.split(' ').map(String::from).collect::<Vec<_>>();
        assert_eq!(flag_rest(&w("--save 900 1 300 10 --port 1"), "--save").as_deref(), Some("900 1 300 10"));
        assert_eq!(flag_rest(&["--save".into(), "".into()], "--save").as_deref(), Some(""));
        assert_eq!(save_words(""), "off");
        assert_eq!(save_words("900 1 300 10"), "a snapshot after 1 change in 900 s, or 10 changes in 300 s");
        assert_eq!(flag(&["--save".into(), "".into()], "--save").as_deref(), Some(""));
    }

    #[test]
    fn parts_by_name_and_by_label() {
        let w = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let none = json!({});
        assert_eq!(base_name("cache-master"), "cache");
        assert_eq!(base_name("cache-replicas"), "cache");
        assert_eq!(base_name("rfr-cache"), "cache");
        assert_eq!(base_name("rfs-cache"), "cache");
        assert_eq!(base_name("cache"), "cache");
        assert_eq!(base_name("master"), "master");
        assert_eq!(role_of(&w("redis-server /conf/sentinel.conf --sentinel"), "redis:7", &none, "cache-sentinel"), Role::Sentinel);
        assert_eq!(role_of(&w("--cluster-enabled yes"), "redis:7", &none, "cache"), Role::Cluster);
        assert_eq!(role_of(&[], "bitnami/redis-cluster:7", &none, "cache"), Role::Cluster);
        assert_eq!(role_of(&[], "redis:7", &json!({ "app.kubernetes.io/component": "replica" }), "cache-x"), Role::Replica);
        assert_eq!(role_of(&[], "redis:7", &json!({ "redisfailovers-role": "master" }), "rfr-cache"), Role::Primary);
        assert_eq!(role_of(&w("--replicaof cache-master 6379"), "redis:7", &none, "cache"), Role::Replica);
        assert_eq!(role_of(&[], "redis:7", &none, "cache-replicas"), Role::Replica);
        assert_eq!(role_of(&[], "redis:7", &none, "cache"), Role::Server);
    }

    fn pod(name: &str, role: Role) -> Pod {
        Pod { name: name.into(), node: "node-1".into(), ready: true, restarts: 0, state: String::new(), role, container: "redis".into(), made: None, claims: vec![format!("data-{name}")], host: false, scratch: false, oom: false, exporter: None, labels: json!({}) }
    }

    fn found(pods: Vec<Pod>) -> Found {
        Found {
            id: PgId { ctx: "c".into(), ns: "shop".into(), name: "cache".into() },
            valkey: false,
            image: "redis:8.0.1-alpine".into(),
            pods,
            port: 6379,
            exporter: None,
            settings: Settings { maxmemory: Some(256.0 * 1048576.0), policy: Some("allkeys-lru".into()), appendonly: None, save: None, conf: None },
            memory_limit: Some(512.0 * 1048576.0),
            password: Password::Set("secret cache-auth".into()),
            made_by: None,
            guarded: false,
        }
    }

    fn titles(f: &Found, data: Option<&Value>, load: Option<&Load>, reach: Option<&[Svc]>) -> Vec<(Tone, String)> {
        findings(f, data, load, reach, 1_000_000).into_iter().map(|x| (x.tone, x.title)).collect()
    }

    #[test]
    fn the_red_rules() {
        // Fine: nothing to say.
        let f = found(vec![pod("cache-0", Role::Server)]);
        assert_eq!(titles(&f, None, None, None), vec![]);
        assert_eq!(verdict(&f, &findings(&f, None, None, None, 0)).state, State::Running);
        // Killed for memory, with no maxmemory.
        let mut oom = f.clone();
        oom.settings.maxmemory = None;
        oom.pods[0].ready = false;
        oom.pods[0].state = "OOMKilled".into();
        let t = titles(&oom, None, None, None);
        assert!(t.contains(&(Tone::Danger, "Killed for using too much memory".into())) && t.contains(&(Tone::Danger, "No pod is ready".into())), "{t:?}");
        let said = &findings(&oom, None, None, None, 0).into_iter().find(|x| x.title.starts_with("Killed")).unwrap();
        assert!(said.why.contains("no maxmemory") && said.todo.contains("three quarters"), "{said:?}");
        // It was killed once and runs again: a warning.
        let mut before = f.clone();
        before.pods[0].oom = true;
        assert!(titles(&before, None, None, None).contains(&(Tone::Warning, "It was killed for using too much memory".into())));
        // No volume: the data goes with the pod, unless it is meant as a cache.
        let mut bare = f.clone();
        bare.pods[0].claims.clear();
        assert!(titles(&bare, None, None, None).contains(&(Tone::Warning, "Its data is lost when a pod is replaced".into())));
        bare.settings.save = Some("".into());
        assert!(titles(&bare, None, None, None).is_empty(), "a cache that doesn't save is no problem");
        assert_eq!(persistence_words(&bare).0, "none, saving is off: a cache");
        // maxmemory against the limit.
        let mut big = f.clone();
        big.settings.maxmemory = Some(512.0 * 1048576.0);
        assert!(titles(&big, None, None, None).contains(&(Tone::Danger, "maxmemory isn't below the memory limit".into())));
        big.settings.maxmemory = Some(450.0 * 1048576.0);
        assert!(titles(&big, None, None, None).contains(&(Tone::Warning, "Little room beyond maxmemory".into())));
        // Not told at all: said softly, not as a problem.
        let mut unknown = f.clone();
        unknown.settings.maxmemory = None;
        assert_eq!(titles(&unknown, None, None, None), vec![(Tone::Muted, "maxmemory isn't seen".into())]);
        // The exporter says there's none: that is a warning.
        let l = Load { mem: Some(1e8), mem_max: Some(0.0), ..Default::default() };
        assert_eq!(titles(&unknown, None, Some(&l), None), vec![(Tone::Warning, "maxmemory isn't set".into())]);
        // Full memory and evictions, from the figures.
        let l = Load { mem: Some(250.0 * 1048576.0), mem_max: Some(256.0 * 1048576.0), evicted_lately: Some(1200.0), ..Default::default() };
        let t = titles(&f, None, Some(&l), None);
        assert!(t.contains(&(Tone::Danger, "Memory is nearly full".into())) && t.contains(&(Tone::Warning, "Keys are thrown out to make room".into())), "{t:?}");
        // A replica that lost its primary.
        let two = found(vec![pod("cache-master-0", Role::Primary), pod("cache-replicas-0", Role::Replica)]);
        let d = json!({ "asked": 2, "got": 2, "pods": [{ "name": "cache-master-0", "role": "master", "up": 1.0 }, { "name": "cache-replicas-0", "role": "slave", "up": 1.0, "link": 0.0 }] });
        let t = titles(&two, Some(&d), None, None);
        assert!(t.contains(&(Tone::Danger, "A replica is not in sync".into())), "{t:?}");
        // Saving fails.
        let d = json!({ "asked": 1, "got": 1, "save_failed": 1, "pods": [] });
        assert!(titles(&f, Some(&d), None, None).contains(&(Tone::Danger, "Saving to disk fails".into())));
        // Open to the network without a password.
        let mut open = f.clone();
        open.password = Password::NotSeen;
        let lb = [Svc { name: "cache".into(), address: "cache.shop.svc:6379".into(), ports: "6379".into(), kind: "LoadBalancer".into(), headless: false, outside: None }];
        let t = titles(&open, None, None, Some(&lb));
        assert_eq!(t[0], (Tone::Danger, "Open to the network without a password".into()), "{t:?}");
        assert!(!titles(&f, None, None, Some(&lb)).iter().any(|x| x.0 == Tone::Danger), "with a password, a load balancer isn't this alarm");
        // Sentinels need three; a cluster needs three.
        let mut s = found(vec![pod("cache-sentinel-0", Role::Sentinel), pod("cache-sentinel-1", Role::Sentinel), pod("cache-0", Role::Primary)]);
        s.settings.maxmemory = Some(1.0);
        assert!(titles(&s, None, None, None).contains(&(Tone::Warning, "Only 2 sentinels to vote".into())));
        // Worst first.
        let all = titles(&oom, None, None, None);
        assert!(all.windows(2).all(|w| rank(w[0].0) <= rank(w[1].0)), "{all:?}");
    }

    #[test]
    fn what_it_is() {
        let one = found(vec![pod("cache-0", Role::Server)]);
        assert_eq!(topology(&one), "Standalone");
        let set = found(vec![pod("cache-master-0", Role::Primary), pod("cache-replicas-0", Role::Replica), pod("cache-replicas-1", Role::Replica), pod("cache-sentinel-0", Role::Sentinel), pod("cache-sentinel-1", Role::Sentinel), pod("cache-sentinel-2", Role::Sentinel)]);
        assert_eq!(topology(&set), "1 primary and 2 replicas, watched by 3 sentinels");
        let cluster = found((0..6).map(|i| pod(&format!("cache-{i}"), Role::Cluster)).collect());
        assert_eq!(topology(&cluster), "Cluster of 6");
        let three = found(vec![pod("cache-0", Role::Server), pod("cache-1", Role::Server), pod("cache-2", Role::Server)]);
        assert_eq!(topology(&three), "3 copies; which one is the primary isn't told");
        assert_eq!(role_word(&one.pods[0], Some("slave")), "replica");
        assert_eq!(role_word(&one.pods[0], None), "not told");
    }

    #[test]
    fn the_figures() {
        let r = |t: i64, cmds: f64, hits: f64, misses: f64, evicted: f64| (t, json!({ "got": 1, "commands": cmds, "hits": hits, "misses": misses, "evicted": evicted, "mem": 1e8, "mem_max": 2e8, "clients": 5.0 }));
        let trail = vec![r(0, 0.0, 0.0, 0.0, 0.0), r(15, 1500.0, 90.0, 10.0, 0.0), r(30, 3000.0, 180.0, 20.0, 40.0)];
        let l = load(&trail).unwrap();
        assert_eq!(l.ops, Some(100.0));
        assert_eq!((l.hit.map(|h| (h * 100.0).round()), l.hit_lately), (Some(90.0), true));
        assert_eq!((l.evicted_lately, l.full()), (Some(40.0), Some(0.5)));
        assert_eq!(series(&trail).ops, vec![100.0, 100.0]);
        assert_eq!(series(&trail).hit.len(), 2);
        // A restart (the counter fell) leaves a gap, not a negative rate.
        let restarted = vec![r(0, 5000.0, 0.0, 0.0, 0.0), r(15, 100.0, 0.0, 0.0, 0.0)];
        assert!(rate_series(&restarted, "commands").is_empty());
        // Nothing read: nothing said.
        assert_eq!(load(&[(0, json!({ "got": 0 }))]), None);
        assert_eq!(spaced(12400.0), "12 400");
        assert_eq!(per_second(1240.0), "1 240");
        assert_eq!(per_second(0.4), "0.4");
        assert_eq!(per_second(0.0), "0");
    }
}
