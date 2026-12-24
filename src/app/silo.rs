//! Silo and MinIO (S3 storage that runs in the cluster; Silo is MinIO's community-kept continuation and answers
//! the same way): whether it has its quorum, how full it is, its buckets and its drives. Health is asked without
//! a login; sizes and buckets come from its metrics, which want a token made from its root account. That account
//! is only read after the person agrees, is never shown or kept, and only ever signs a read of the metrics.

use super::pg::{bytes, check_panel, label_at, panel, pill, two, Check, PgId};
use super::*;

/// Where one half of the root account is found.
#[derive(Clone, PartialEq)]
pub(super) enum Src {
    /// Written in the pod itself.
    Plain(String),
    /// A key of a secret.
    Secret(String, String),
    /// A line of a file kept in a secret (the operator's `config.env`): (secret, key, variable).
    EnvFile(String, String, &'static str),
}

/// Never the value itself.
impl std::fmt::Debug for Src {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Src::Plain(_) => write!(f, "Plain(…)"),
            Src::Secret(s, k) => write!(f, "Secret({s}, {k})"),
            Src::EnvFile(s, k, v) => write!(f, "EnvFile({s}, {k}, {v})"),
        }
    }
}

impl Src {
    fn words(&self) -> String {
        match self {
            Src::Plain(_) => "the pod's own settings".into(),
            Src::Secret(s, _) | Src::EnvFile(s, _, _) => format!("secret {s}"),
        }
    }
}

/// One storage found among the pods.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Found {
    pub(super) id: PgId,
    /// "Silo" or "MinIO", by its image.
    pub(super) what: &'static str,
    /// All its pods, and those that are ready (only these are asked).
    pods: Vec<String>,
    up: Vec<String>,
    port: u16,
    /// Where the root account's name and password are, most likely first.
    user: Vec<Src>,
    pass: Vec<Src>,
    /// Its metrics are set to answer without a login.
    public: bool,
}

fn ready(p: &Value) -> bool {
    p["status"]["conditions"].as_array().into_iter().flatten().any(|c| c["type"] == "Ready" && c["status"] == "True")
}

/// These use their own APIs. Only inspect Kubernetes evidence for them.
pub(super) fn gateway(p: &Value, c: &Value) -> Option<&'static str> {
    let repo = c["image"].as_str()?.split('@').next()?;
    let image = repo.rsplit('/').next()?.split(':').next()?;
    let labels = &p["metadata"]["labels"];
    let name = c["name"].as_str().unwrap_or("");
    let args = || c["command"].as_array().into_iter().flatten().chain(c["args"].as_array().into_iter().flatten()).filter_map(Value::as_str);
    let s3_port = || c["ports"].as_array().into_iter().flatten().any(|port| port["name"] == "s3");
    match image {
        "minio" if repo.split('/').any(|part| part == "aistor") => Some("MinIO AIStor"),
        "cloudserver" if repo.split('/').any(|part| matches!(part, "zenko" | "scality")) => Some("Zenko CloudServer"),
        "versitygw" if !args().any(|a| matches!(a, "iam" | "admin" | "--version")) => Some("VersityGW"),
        "hyperstore-s3" | "cloudian-hyperstore-s3" => Some("Cloudian HyperStore"),
        _ if labels["kubedog.io/s3-provider"] == "cloudian-hyperstore" ||
            (matches!(labels["app.kubernetes.io/name"].as_str(), Some("cloudian-hyperstore" | "hyperstore")) &&
            (labels["app.kubernetes.io/component"] == "s3" || name == "s3" || s3_port())) => Some("Cloudian HyperStore"),
        "ceph" | "ceph-rgw" | "radosgw" if name == "rgw" || name == "radosgw" || args().any(|a| a.rsplit('/').next() == Some("radosgw")) => Some("Ceph RGW"),
        "seaweedfs" if name == "s3" || s3_port() || args().any(|a| matches!(a, "s3" | "-s3" | "-s3=true" | "-s3.enabled=true")) => Some("SeaweedFS"),
        "rustfs" => Some("RustFS"),
        "garage" if name == "garage" || s3_port() || args().any(|a| a == "server") => Some("Garage"),
        _ if name == "endpoint" && p["metadata"]["labels"]["noobaa-s3"].is_string() || name == "noobaa-endpoint" && image == "noobaa-core" => Some("NooBaa"),
        _ => None,
    }
}

impl ListState {
    /// Index only positions and provider names. Never cache credentials here.
    pub(super) fn s3_pods(&self) -> &[(usize, &'static str)] {
        self.s3.get_or_init(|| self.items.iter().enumerate().filter_map(|(i,p)| {
            if p["status"]["phase"] == "Succeeded" || p["metadata"]["ownerReferences"][0]["kind"] == "Job" { return None; }
            let kind = p["spec"]["containers"].as_array()?.iter().find_map(|c| gateway(p,c))
                .or_else(|| if p["status"]["phase"] == "Failed" { None } else { server(p).map(|(_, what)| what) })?;
            Some((i, kind))
        }).collect())
    }
}

/// The server's container: by its image's name, or (an image kept under another name) by its root account and
/// its `server` argument together. Consoles, clients and operators aren't it.
pub(super) fn server(p: &Value) -> Option<(&Value, &'static str)> {
    p["spec"]["containers"].as_array().into_iter().flatten().find_map(|c| {
        if gateway(p, c).is_some() { return None; }
        let img = c["image"].as_str().unwrap_or("").split('@').next().unwrap_or("");
        let repo = img.rsplit_once(':').filter(|x| !x.1.contains('/')).map(|x| x.0).unwrap_or(img);
        match repo.rsplit('/').next() {
            Some("silo") => Some((c, "Silo")),
            Some("minio") if repo == "pgsty/minio" || repo.ends_with("/pgsty/minio") => Some((c, "Silo")),
            Some("minio") => Some((c, "MinIO")),
            _ => {
                let serves = c["command"].as_array().into_iter().flatten().chain(c["args"].as_array().into_iter().flatten()).any(|a| a == "server");
                let root = c["env"].as_array().into_iter().flatten().any(|e| matches!(e["name"].as_str(), Some("MINIO_ROOT_USER" | "MINIO_ROOT_PASSWORD")));
                (serves && root).then_some((c, if repo.contains("silo") { "Silo" } else { "MinIO" }))
            }
        }
    })
}

/// The port it listens on: `--address :9000` among its arguments, else 9000.
fn port_of(c: &Value) -> u16 {
    let words: Vec<&str> = c["command"].as_array().into_iter().flatten().chain(c["args"].as_array().into_iter().flatten()).filter_map(|x| x.as_str()).flat_map(|x| x.split_whitespace()).collect();
    let mut it = words.iter();
    while let Some(w) = it.next() {
        let v = if *w == "--address" { it.next().copied() } else { w.strip_prefix("--address=") };
        if let Some(p) = v.and_then(|v| v.rsplit(':').next()).and_then(|p| p.parse::<u16>().ok()) {
            return p;
        }
    }
    9000
}

/// Where the root account is, from how the pod is set up. Nothing is read here.
fn account(p: &Value, c: &Value) -> (Vec<Src>, Vec<Src>, bool) {
    let (mut user, mut pass) = (vec![], vec![]);
    let mut public = false;
    for e in c["env"].as_array().into_iter().flatten() {
        let into = match e["name"].as_str().unwrap_or("") {
            "MINIO_ROOT_USER" | "MINIO_ACCESS_KEY" => &mut user,
            "MINIO_ROOT_PASSWORD" | "MINIO_SECRET_KEY" => &mut pass,
            "MINIO_PROMETHEUS_AUTH_TYPE" => {
                public = e["value"].as_str() == Some("public");
                continue;
            }
            _ => continue,
        };
        let r = &e["valueFrom"]["secretKeyRef"];
        match (e["value"].as_str(), r["name"].as_str(), r["key"].as_str()) {
            (Some(v), _, _) if !v.is_empty() => into.push(Src::Plain(v.to_string())),
            (_, Some(s), Some(k)) => into.push(Src::Secret(s.to_string(), k.to_string())),
            _ => {}
        }
    }
    // A whole secret taken as environment: its keys are the variables' names.
    for s in c["envFrom"].as_array().into_iter().flatten().filter_map(|e| e["secretRef"]["name"].as_str()) {
        for (u, p) in [("MINIO_ROOT_USER", "MINIO_ROOT_PASSWORD"), ("MINIO_ACCESS_KEY", "MINIO_SECRET_KEY")] {
            user.push(Src::Secret(s.to_string(), u.into()));
            pass.push(Src::Secret(s.to_string(), p.into()));
        }
    }
    // The operator keeps them as lines of a file in a secret.
    for s in p["spec"]["volumes"].as_array().into_iter().flatten().filter_map(|v| v["secret"]["secretName"].as_str()).filter(|s| s.ends_with("-env-configuration")) {
        user.push(Src::EnvFile(s.to_string(), "config.env".into(), "MINIO_ROOT_USER"));
        pass.push(Src::EnvFile(s.to_string(), "config.env".into(), "MINIO_ROOT_PASSWORD"));
    }
    (user, pass, public)
}

fn find<'a>(ctx: &str, pods: impl IntoIterator<Item = &'a Value>) -> Vec<Found> {
    let mut out: Vec<Found> = vec![];
    // A pod that isn't running yet still belongs to it: it's counted, and not asked.
    for p in pods.into_iter().filter(|p| !matches!(p["status"]["phase"].as_str(), Some("Succeeded" | "Failed"))) {
        let Some((c, what)) = server(p) else { continue };
        let m = &p["metadata"];
        let (ns, name) = (m["namespace"].as_str().unwrap_or(""), m["name"].as_str().unwrap_or(""));
        // The operator's tenant, else what runs the pod: "silo-5f585cd8f" without the hash, or the stateful set's name.
        let o = &m["ownerReferences"][0];
        let on = o["name"].as_str().unwrap_or(name);
        let cluster = match (m["labels"]["v1.min.io/tenant"].as_str(), o["kind"].as_str()) {
            (Some(t), _) => t,
            (_, Some("ReplicaSet")) => on.rsplit_once('-').map(|x| x.0).unwrap_or(on),
            (_, Some("Job")) => continue,
            _ => on,
        };
        let id = PgId { ctx: ctx.into(), ns: ns.into(), name: cluster.into() };
        let up: Vec<String> = if ready(p) { vec![name.into()] } else { vec![] };
        match out.iter_mut().find(|f| f.id == id) {
            Some(f) => {
                f.pods.push(name.into());
                f.up.extend(up);
            }
            None => {
                let (user, pass, public) = account(p, c);
                out.push(Found { id, what, pods: vec![name.into()], up, port: port_of(c), user, pass, public });
            }
        }
    }
    for f in &mut out {
        f.pods.sort();
        f.up.sort();
    }
    out.sort_by(|a, b| (&a.id.ns, &a.id.name).cmp(&(&b.id.ns, &b.id.name)));
    out
}

/// `export NAME="value"` or `NAME=value` in a file of settings.
fn env_line(text: &str, var: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let l = l.trim().trim_start_matches("export ").trim();
        let v = l.strip_prefix(var)?.trim_start().strip_prefix('=')?.trim();
        Some(v.trim_matches(|c| c == '"' || c == '\'').to_string())
    })
}

fn resolve(k: &Kubectl, id: &PgId, l: &[Src]) -> Option<(String, String)> {
    l.iter().find_map(|s| match s {
        Src::Plain(v) => Some((v.clone(), s.words())),
        Src::Secret(n, key) => login::secret_value(k, &id.ctx, &id.ns, n, key).ok().map(|v| (v, s.words())),
        Src::EnvFile(n, key, var) => login::secret_value(k, &id.ctx, &id.ns, n, key).ok().and_then(|t| env_line(&t, var)).map(|v| (v, s.words())),
    })
}

/// The token its metrics accept: signed with the root password, for the root account's name, good for five minutes.
fn token(user: &str, pass: &str, now: i64) -> String {
    let b = |x: &[u8]| b64_encode(x).replace('+', "-").replace('/', "_").trim_end_matches('=').to_string();
    let head = b(br#"{"alg":"HS512","typ":"JWT"}"#);
    let body = b(serde_json::json!({"exp": now + 300, "sub": user, "iss": "prometheus"}).to_string().as_bytes());
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA512, pass.as_bytes());
    let sig = ring::hmac::sign(&key, format!("{head}.{body}").as_bytes());
    format!("{head}.{body}.{}", b(sig.as_ref()))
}

/// One line of metrics: (name, labels, value).
pub(super) type Metric = (String, Vec<(String, String)>, f64);

/// The text that Prometheus reads, as far as it's needed here.
pub(super) fn metrics(text: &str) -> Vec<Metric> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .filter_map(|l| {
            let (head, value) = l.rsplit_once(' ')?;
            let value: f64 = value.trim().parse().ok()?;
            let Some((name, rest)) = head.split_once('{') else { return Some((head.trim().to_string(), vec![], value)) };
            let mut labels = vec![];
            let mut rest = rest.trim_end().trim_end_matches('}');
            while let Some((k, r)) = rest.split_once("=\"") {
                // To the closing quote that isn't escaped.
                let mut end = None;
                let mut esc = false;
                for (i, ch) in r.char_indices() {
                    match ch {
                        '\\' if !esc => esc = true,
                        '"' if !esc => {
                            end = Some(i);
                            break;
                        }
                        _ => esc = false,
                    }
                }
                let e = end?;
                labels.push((k.trim_start_matches(',').trim().to_string(), r[..e].replace("\\\"", "\"").replace("\\\\", "\\")));
                rest = &r[e + 1..];
            }
            Some((name.to_string(), labels, value))
        })
        .collect()
}

pub(super) fn label<'a>(m: &'a Metric, k: &str) -> &'a str {
    m.1.iter().find(|l| l.0 == k).map(|l| l.1.as_str()).unwrap_or("")
}

/// What's kept of the cluster's and the buckets' metrics.
fn digest(cluster: &[Metric], buckets: &[Metric]) -> Value {
    let one = |n: &str| cluster.iter().find(|m| m.0 == n).map(|m| m.2);
    let sum = |n: &str| cluster.iter().filter(|m| m.0 == n).map(|m| m.2).sum::<f64>();
    let mut names: Vec<&str> = buckets.iter().map(|m| label(m, "bucket")).filter(|b| !b.is_empty()).collect();
    names.sort();
    names.dedup();
    let per = |n: &str, b: &str| buckets.iter().find(|m| m.0 == n && label(m, "bucket") == b).map(|m| m.2);
    let per_sum = |n: &str, b: &str| buckets.iter().filter(|m| m.0 == n && label(m, "bucket") == b).map(|m| m.2).sum::<f64>();
    let list: Vec<Value> = names.iter().map(|b| serde_json::json!({ "name": b, "bytes": per("minio_bucket_usage_total_bytes", b), "objects": per("minio_bucket_usage_object_total", b), "quota": per("minio_bucket_quota_total_bytes", b), "requests": per_sum("minio_bucket_requests_total", b), "rx": per_sum("minio_bucket_traffic_received_bytes", b), "tx": per_sum("minio_bucket_traffic_sent_bytes", b) })).collect();
    let sets: Vec<Value> = cluster.iter().filter(|m| m.0 == "minio_cluster_health_erasure_set_status").map(|m| {
        let (pool, set) = (label(m, "pool"), label(m, "set"));
        let of = |n: &str| cluster.iter().find(|x| x.0 == n && label(x, "pool") == pool && label(x, "set") == set).map(|x| x.2);
        serde_json::json!({ "pool": pool, "set": set, "ok": m.2 >= 1.0, "online": of("minio_cluster_health_erasure_set_online_drives"), "healing": of("minio_cluster_health_erasure_set_healing_drives"), "write": of("minio_cluster_health_erasure_set_write_quorum") })
    }).collect();
    serde_json::json!({
        "version": cluster.iter().find(|m| m.0 == "minio_software_version_info").map(|m| label(m, "version").to_string()),
        "raw_total": one("minio_cluster_capacity_raw_total_bytes"), "raw_free": one("minio_cluster_capacity_raw_free_bytes"),
        "total": one("minio_cluster_capacity_usable_total_bytes"), "free": one("minio_cluster_capacity_usable_free_bytes"),
        "nodes_on": one("minio_cluster_nodes_online_total"), "nodes_off": one("minio_cluster_nodes_offline_total"),
        "drives_on": one("minio_cluster_drive_online_total"), "drives_off": one("minio_cluster_drive_offline_total"), "drives": one("minio_cluster_drive_total"),
        "healthy": one("minio_cluster_health_status").map(|x| x >= 1.0),
        "objects": one("minio_cluster_usage_object_total"), "used": one("minio_cluster_usage_total_bytes"),
        "requests": sum("minio_s3_requests_total"), "failed": sum("minio_s3_requests_5xx_errors_total"), "refused": sum("minio_s3_requests_4xx_errors_total"),
        "rx": one("minio_s3_traffic_received_bytes"), "tx": one("minio_s3_traffic_sent_bytes"),
        "buckets": list, "sets": sets,
    })
}

/// A node's drives from its own metrics.
fn drives(node: &[Metric], pod: &str) -> Vec<Value> {
    let mut names: Vec<&str> = node.iter().filter(|m| m.0 == "minio_node_drive_total_bytes").map(|m| label(m, "drive")).collect();
    names.dedup();
    let of = |n: &str, d: &str| node.iter().find(|m| m.0 == n && label(m, "drive") == d).map(|m| m.2);
    names.iter().map(|d| serde_json::json!({ "pod": pod, "drive": d, "total": of("minio_node_drive_total_bytes", d), "free": of("minio_node_drive_free_bytes", d), "used": of("minio_node_drive_used_bytes", d), "errors": of("minio_node_drive_errors_ioerror", d).unwrap_or(0.0) + of("minio_node_drive_errors_timeout", d).unwrap_or(0.0) })).collect()
}

/// Reads it through one of its ready pods; the next one when that doesn't answer.
fn fetch(k: &Kubectl, f: &Found, logged: bool) -> Result<String, String> {
    let mut last = "none of its pods is ready".to_string();
    for p in f.up.iter().take(3) {
        match fetch_via(k, f, p, logged) {
            Ok(t) => return Ok(t),
            Err(e) => last = format!("{p}: {e}"),
        }
    }
    Err(last)
}

/// `logged`: it's known to want a login, so its metrics aren't asked without one first (that would leave a refused
/// request in its log at every refresh).
fn fetch_via(k: &Kubectl, f: &Found, pod: &str, logged: bool) -> Result<String, String> {
    let id = &f.id;
    let base = format!("http://{pod}:{}", f.port);
    let t = login::tunnel(k, &id.ctx, &id.ns, &format!("pod/{pod}"), f.port)?;
    let paths: Vec<String> = ["/minio/health/live", "/minio/health/cluster", "/minio/health/cluster/read", "/minio/v2/metrics/cluster", "/minio/v2/metrics/bucket", "/minio/v2/metrics/node"].iter().map(|s| s.to_string()).collect();
    let first = if logged { &paths[..3] } else { &paths[..] };
    let mut got = login::get(&login::Auth::None, &base, &t, first, None).map_err(|e| format!("{e}. If it serves HTTPS, Kubedog can't check its certificate yet"))?;
    let code = |g: &[(u16, String)], i: usize| g.get(i).map(|x| x.0).unwrap_or(0);
    let mut who = "no login".to_string();
    let mut auth = None;
    let mut locked = None;
    // Its metrics want a login: the root account signs a token for them.
    if logged || matches!(code(&got, 3), 401 | 403) {
        match (resolve(k, id, &f.user), resolve(k, id, &f.pass)) {
            (Some((u, _)), Some((p, from))) => {
                let tok = token(&u, &p, kube::now_secs());
                let again = login::get(&login::Auth::Token(tok.clone()), &base, &t, &paths[3..], None)?;
                if code(&again, 0) == 200 {
                    who = format!("its root account from {from}");
                    got.truncate(3);
                    got.extend(again);
                    auth = Some(tok);
                } else {
                    locked = Some(format!("its metrics refused the root account from {from} ({})", code(&again, 0)));
                }
            }
            _ => locked = Some(if f.user.is_empty() || f.pass.is_empty() { "its metrics want a login, and the pod doesn't say where its root account is kept".to_string() } else { "its metrics want a login, and its root account couldn't be read: your account may not read that secret, or the secret has no such key".to_string() }),
        }
    } else if code(&got, 3) != 200 {
        locked = Some(format!("its metrics answered {}", code(&got, 3)));
    }
    let text = |g: &[(u16, String)], i: usize| g.get(i).filter(|x| x.0 == 200).map(|x| metrics(&x.1)).unwrap_or_default();
    let mut out = if locked.is_none() { digest(&text(&got, 3), &text(&got, 4)) } else { serde_json::json!({}) };
    let mut all = if locked.is_none() { drives(&text(&got, 5), pod) } else { vec![] };
    drop(t);
    // The other nodes' drives, each from its own pod.
    let mut errors: Vec<String> = vec![];
    let others: Vec<&String> = f.up.iter().filter(|p| p.as_str() != pod).collect();
    if locked.is_none() {
        let more: Vec<Result<Vec<Value>, String>> = std::thread::scope(|sc| {
            let hs: Vec<_> = others.iter().take(15).map(|p| {
                let auth = match &auth { Some(t) => login::Auth::Token(t.clone()), None => login::Auth::None };
                sc.spawn(move || -> Result<Vec<Value>, String> {
                    let t = login::tunnel(k, &id.ctx, &id.ns, &format!("pod/{p}"), f.port)?;
                    let g = login::get(&auth, &format!("http://{p}:{}", f.port), &t, &["/minio/v2/metrics/node".to_string()], None)?;
                    match g.first() {
                        Some((200, body)) => Ok(drives(&metrics(body), p)),
                        Some((c, _)) => Err(format!("it answered {c}")),
                        None => Err("no answer".into()),
                    }
                })
            }).collect();
            hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("failed".into()))).collect()
        });
        for (p, r) in others.iter().zip(more) {
            match r {
                Ok(l) => all.extend(l),
                Err(e) => errors.push(format!("{p}: {e}")),
            }
        }
    }
    out["who"] = who.into();
    out["live"] = (code(&got, 0) == 200).into();
    out["write"] = (code(&got, 1) == 200).into();
    out["read"] = (code(&got, 2) == 200).into();
    out["locked"] = locked.into();
    out["drive_list"] = all.into();
    out["drives_unasked"] = others.len().saturating_sub(15).into();
    out["errors"] = errors.into();
    Ok(out.to_string())
}

/// For the charts: requests and bytes so far.
pub(super) fn reading(v: &Value) -> (f64, f64) {
    (v["requests"].as_f64().unwrap_or(0.0), v["rx"].as_f64().unwrap_or(0.0) + v["tx"].as_f64().unwrap_or(0.0))
}

/// Per second between the last two readings; None when there aren't two, or it started again in between.
fn rates(hist: &[(i64, f64, f64)]) -> Option<(f64, f64)> {
    let [.., a, b] = hist else { return None };
    let dt = (b.0 - a.0) as f64;
    (dt > 0.0 && b.1 >= a.1 && b.2 >= a.2).then(|| ((b.1 - a.1) / dt, (b.2 - a.2) / dt))
}

/// Look it over, worst first.
fn checks(v: Option<&Value>, pods: (usize, usize)) -> Vec<Check> {
    let mut out: Vec<Check> = vec![];
    let mut add = |tone: Tone, title: &str, detail: String| out.push(Check { tone, title: title.into(), detail });
    add(if pods.0 >= pods.1 { Tone::Success } else if pods.0 == 0 { Tone::Danger } else { Tone::Warning }, "Pods", format!("{} of {} ready", pods.0, pods.1));
    if let Some(v) = v {
        match (v["write"].as_bool(), v["read"].as_bool()) {
            (Some(true), _) => add(Tone::Success, "It can be written to", "enough drives answer (write quorum)".into()),
            (_, Some(true)) => add(Tone::Danger, "It can only be read", "too few drives answer to write (no write quorum)".into()),
            _ => add(Tone::Danger, "It can't be read or written", "too few drives answer (no quorum)".into()),
        }
        if let Some(why) = v["locked"].as_str() {
            add(Tone::Muted, "Sizes and buckets aren't known", why.to_string());
        } else {
            let n = |k: &str| v[k].as_f64();
            if let (Some(on), Some(off)) = (n("nodes_on"), n("nodes_off")) {
                add(if off > 0.0 { Tone::Danger } else { Tone::Success }, "Nodes", if off > 0.0 { format!("{off:.0} of {:.0} don't answer", on + off) } else { format!("all {on:.0} answer") });
            }
            if let (Some(on), Some(off)) = (n("drives_on"), n("drives_off")) {
                add(if off > 0.0 { Tone::Warning } else { Tone::Success }, "Drives", if off > 0.0 { format!("{off:.0} of {:.0} are offline", on + off) } else { format!("all {on:.0} online") });
            }
            let healing: f64 = v["sets"].as_array().into_iter().flatten().filter_map(|s| s["healing"].as_f64()).sum();
            if healing > 0.0 {
                add(Tone::Warning, "Healing", format!("{healing:.0} drives are being filled again"));
            }
            let broken = v["sets"].as_array().into_iter().flatten().filter(|s| s["ok"] == false).count();
            if broken > 0 {
                add(Tone::Danger, "Erasure sets without quorum", format!("{broken} of {}", v["sets"].as_array().map(|a| a.len()).unwrap_or(0)));
            }
            if let (Some(total), Some(free)) = (n("total").filter(|t| *t > 0.0), n("free")) {
                let used = (total - free) / total;
                add(if used >= 0.9 { Tone::Danger } else if used >= 0.75 { Tone::Warning } else { Tone::Success }, "Space", format!("{} free of {} ({:.0}% used)", bytes(free), bytes(total), used * 100.0));
            }
            let near: Vec<String> = v["buckets"].as_array().into_iter().flatten().filter_map(|b| Some((b["name"].as_str()?, b["bytes"].as_f64()?, b["quota"].as_f64().filter(|q| *q > 0.0)?))).filter(|x| x.1 >= x.2 * 0.9).map(|x| format!("{} ({:.0}%)", x.0, x.1 / x.2 * 100.0)).collect();
            if !near.is_empty() {
                add(Tone::Warning, "Buckets near their quota", truncate(&near.join(", "), 160));
            }
            if let Some(f) = n("failed").filter(|f| *f > 0.0) {
                add(Tone::Muted, "Requests that failed on its side", format!("{} since it started, of {}", pulsar::count(f), pulsar::count(n("requests").unwrap_or(0.0))));
            }
        }
        for e in v["errors"].as_array().into_iter().flatten().filter_map(|e| e.as_str()) {
            add(Tone::Warning, "Couldn't ask a node", e.to_string());
        }
    }
    let rank = |t: Tone| match t { Tone::Danger => 0, Tone::Warning => 1, _ => 2 };
    out.sort_by_key(|c| rank(c.tone));
    out
}

impl KubedogApp {
    pub(super) fn silos(&self, ctx: &str) -> Vec<Found> {
        let Some(list) = self.readable_list(ctx, Kind::Pods) else { return vec![] };
        find(ctx, list.s3_pods().iter().filter(|(_, what)| matches!(*what, "Silo" | "MinIO")).map(|(i, _)| &list.items[*i]))
    }

    pub(super) fn has_silo(&self) -> bool {
        self.active.iter().any(|c| self.readable_list(c, Kind::Pods).is_some_and(|l| !l.s3_pods().is_empty()))
    }

    fn silo_key(id: &PgId) -> String {
        format!("silo|{}|{}|{}", id.ctx, id.ns, id.name)
    }

    fn silo_found(&self, id: &PgId) -> Option<Found> {
        self.silos(&id.ctx).into_iter().find(|f| f.id == *id)
    }

    /// (ready, all) of its pods.
    fn silo_pods(&self, f: &Found) -> (usize, usize) {
        (f.up.len(), f.pods.len())
    }

    pub(super) fn refresh_silo(&mut self, force: bool) {
        if self.power_off("silo") || self.view != View::Silo {
            return;
        }
        if self.silo_sel.is_none() {
            for k in diagnostics::related("silo") { self.read_custom(k,60,force); }
            return;
        }
        let Some(f) = self.silo_sel.clone().and_then(|id| self.silo_found(&id)) else { return };
        let key = Self::silo_key(&f.id);
        // Once it's known to want a login, it isn't first asked without one again.
        let logged = self.served.get(&key).and_then(|s| s.data.as_ref()).and_then(|d| d["who"].as_str()).map(|w| w.starts_with("its root account")).unwrap_or(false);
        self.serve(&key, force, move |k| fetch(k, &f, logged));
    }

    pub(super) fn silo_ready(&self) -> bool {
        self.has_silo() && self.silo_sel.as_ref().map(|id| !self.login_allowed(&Self::silo_key(id)) || self.served.get(&Self::silo_key(id)).map(|s| s.fetched.is_some()).unwrap_or(false)).unwrap_or(true)
    }

    pub(super) fn silo_view(&mut self, ui: &mut Ui) {
        if let Some(id) = self.silo_sel.clone() {
            self.silo_page(ui, &id);
            return;
        }
        let search = self.search_words();
        let mut cards = vec![];
        let mut rows = vec![];
        let mut missing = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            if let Some(reason) = self.missing(c, Kind::Pods) {
                missing.push(format!("{} · {reason}", ctx_label(c)));
                continue;
            }
            let Some(list) = self.readable_list(c, Kind::Pods) else { continue };
            if list.error.is_some() {
                missing.push(format!("{} · Could not refresh pods", ctx_label(c)));
                continue;
            }
            for &(i, what) in list.s3_pods() {
                if matches!(what, "Silo" | "MinIO") { continue; }
                let p = &list.items[i];
                let full = self.full_name(c, p);
                if !self.ns_ok(ops::ns_of(p)) || !(search.is_empty() || full.to_lowercase().contains(&search) || what.to_lowercase().contains(&search)) { continue; }
                let line = opwhy::pod_line(p);
                let node = p["spec"]["nodeName"].as_str().unwrap_or("Unassigned");
                let (t,mut signal)=p["spec"]["containers"].as_array().into_iter().flatten().find(|c|gateway(p,c)==Some(what))
                    .map(|c|diagnostics::pod_signal(p,c,what)).unwrap_or((Tone::Muted,"—".into()));
                let mut tone=if t==Tone::Danger || (t==Tone::Warning && line.tone!=Tone::Danger){t}else{line.tone};
                if let Some((level,count))=self.workload_signal(c,p) {
                    signal.push_str(&format!(" · {count}"));
                    if level==Tone::Warning && tone!=Tone::Danger {tone=level}
                }
                rows.push(ops::Item::new(tone, vec![full, line.status, what.into(),signal.clone(), line.restarts.to_string(), node.into()]).tip(signal)
                    .go(Some(ops::obj(c, Kind::Pods, &line.ns, &line.name))));
            }
            for f in self.silos(c) {
                if !self.ns_ok(&f.id.ns) || !(search.is_empty() || f.what.to_lowercase().contains(&search) || f.id.name.contains(&search) || f.id.ns.contains(&search)) {
                    continue;
                }
                let (r, t) = self.silo_pods(&f);
                let tone = if t==0 {Tone::Muted} else if r >= t { Tone::Success } else if r == 0 { Tone::Danger } else { Tone::Warning };
                cards.push((f.id.clone(), tone_color(tone), vec![(if t==0 {"No server pods visible".to_string()} else if r >= t { "Every pod is ready".to_string() } else { "Not every pod is ready".to_string() }, tone_color(tone)), (format!("{} · {r}/{t} pods", f.what), TEXT_MUTED())]));
            }
        }
        self.header(ui, true, Some("S3 storage".into()), true);
        ui.add_space(8.0);
        let mut open = None;
        let mut go = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for reason in &missing {
                ui.label(RichText::new(reason).color(TEXT_SUBTLE()));
            }
            if cards.is_empty() && rows.is_empty() && missing.is_empty() {
                if search.is_empty() {
                    ui.label("No supported S3 server pods found in the selected namespaces.");
                } else if button(ui, "Clear filter", false, false) {
                    self.search.clear();
                }
            }
            if !cards.is_empty() {
                panel(ui, "MinIO and Silo", "Select a store for quorum, capacity and bucket details");
                open = self.super_cards(ui, &cards);
            }
            go=self.diagnostic_tables(ui,diagnostics::related("silo").iter().copied(),true);
            go=self.storage_evidence(ui,"silo").or(go.take());
            let mut services=vec![];
            for c in self.active.iter().filter(|c|self.ctx_shown(c)){
                let Some(list)=self.readable_list(c,Kind::Pods).filter(|l|l.error.is_none()) else{continue};
                let mut candidates:HashMap<&str,Vec<&Value>>=HashMap::new();
                for &(i,_) in list.s3_pods(){
                    let pod=&list.items[i];
                    let ns=ops::ns_of(pod);
                    if self.ns_ok(ns){candidates.entry(ns).or_default().push(pod);}
                }
                self.match_services(ui,c,candidates,&mut services);
            }
            go=self.component_services(ui,services).or(go.take());
            if !rows.is_empty() {
                ops::worst_first(&mut rows);
                go = ops::table(ui, "S3 server pods", "Kubernetes status only. Select a pod to inspect it.",
                    &[("Pod", 0.29), ("State", 0.14), ("Provider", 0.14), ("Diagnostics",0.23), ("Restarts", 0.09), ("Node", 0.12)], &rows, 100, "").or(go.take());
            }
        });
        if let Some(g) = go { self.go_to(g); }
        if open.is_some() {
            self.silo_sel = open;
            self.refresh_current(false);
        }
    }

    fn silo_page(&mut self, ui: &mut Ui, id: &PgId) {
        if self.super_back(ui, id, "S3 storage") {
            self.silo_sel = None;
            return;
        }
        let Some(f) = self.silo_found(id) else {
            ui.spinner();
            return;
        };
        let key = Self::silo_key(id);
        let (data, error, hist) = match self.served.get(&key) {
            Some(s) => (s.data.clone(), s.error.clone(), s.hist.iter().copied().collect::<Vec<_>>()),
            None => (None, None, vec![]),
        };
        let pods = self.silo_pods(&f);
        let allowed = self.login_allowed(&key);
        let needs_login = !f.public;
        let mut forget = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} /", id.ns)).size(z(20.0)).color(TEXT_SUBTLE()));
            ui.label(RichText::new(&id.name).size(z(20.0)).color(TEXT_DEFAULT()));
            let version = data.as_ref().and_then(|d| d["version"].as_str()).filter(|v| !v.is_empty()).map(|v| format!(" {v}")).unwrap_or_default();
            pill(ui, &format!("{}{version}", f.what), INFO());
            pill(ui, &format!("{}/{} pods", pods.0, pods.1), if pods.0 >= pods.1 { SUCCESS() } else { WARNING() });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if allowed {
                    forget = button(ui, if needs_login { "Log out" } else { "Stop looking" }, false, false);
                    if let Some(w) = data.as_ref().and_then(|d| d["who"].as_str()) {
                        ui.label(RichText::new(format!("reading with {w}")).size(z(12.0)).color(TEXT_SUBTLE()));
                    }
                }
            });
        });
        ui.add_space(6.0);
        if forget {
            self.allow_login(&key, false);
            return;
        }
        let mut area = egui::ScrollArea::vertical().id_salt("silo-page").auto_shrink([false, false]);
        if self.screenshot.is_some() {
            if let Some(y) = std::env::var("KUBEDOG_SHOT_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
                area = area.vertical_scroll_offset(y);
            }
        }
        area.show(ui, |ui| {
            if !allowed {
                let how = if f.public {
                    "Its health and its metrics answer without a login.".to_string()
                } else {
                    match f.pass.first() {
                        Some(s) => format!("Its health answers without a login. Sizes and buckets come from its metrics, which want a token signed with its root account, kept in {}. That account may change everything in the storage, so Kubedog only makes a token for reading the metrics with it, good for five minutes.", s.words()),
                        None => "Its health answers without a login. Sizes and buckets come from its metrics, which want its root account; the pod doesn't say where that's kept, so only health will show.".to_string(),
                    }
                };
                self.login_card(ui, &key, &id.name, &how, needs_login && !f.pass.is_empty());
            }
            if let Some(e) = &error {
                Frame::new().fill(WARN_BG()).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(format!("Couldn't look inside: {e}")).size(z(12.5)).color(WARNING()));
                });
                ui.add_space(8.0);
            }
            let list = checks(data.as_ref(), pods);
            let Some(v) = &data else {
                if allowed && error.is_none() {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Asking it…").color(TEXT_SUBTLE()));
                    });
                }
                card(ui, |ui| check_panel(ui, &list));
                return;
            };
            if v["locked"].is_string() {
                card(ui, |ui| check_panel(ui, &list));
                return;
            }
            two(ui, |ui| check_panel(ui, &list), |ui| silo_space(ui, v, &hist));
            ui.add_space(12.0);
            two(ui, |ui| silo_buckets(ui, v), |ui| silo_drives(ui, v));
            ui.add_space(16.0);
        });
    }
}

/// How full it is, what's in it and how busy it is.
fn silo_space(ui: &mut Ui, v: &Value, hist: &[(i64, f64, f64)]) {
    panel(ui, "Space", "what can be stored, after what it keeps extra to survive lost drives");
    let n = |k: &str| v[k].as_f64();
    if let (Some(total), Some(free)) = (n("total").filter(|t| *t > 0.0), n("free")) {
        let used = ((total - free) / total).clamp(0.0, 1.0);
        let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), u(12.0)), Sense::hover());
        ui.painter().rect_filled(r, CornerRadius::same(6), BG_MUTED());
        ui.painter().rect_filled(egui::Rect::from_min_size(r.min, egui::vec2((r.width() * used as f32).max(3.0), r.height())), CornerRadius::same(6), storage::usage_color(used));
        ui.add_space(4.0);
        ui.label(RichText::new(format!("{} used of {} · {} free", bytes(total - free), bytes(total), bytes(free))).size(z(13.0)).color(TEXT_DEFAULT()));
        if let Some(raw) = n("raw_total").filter(|r| *r > total * 1.01) {
            ui.label(RichText::new(format!("{} of drives in all", bytes(raw))).size(z(12.0)).color(TEXT_SUBTLE()));
        }
    } else {
        ui.label(RichText::new("Not known.").size(z(12.5)).color(TEXT_SUBTLE()));
    }
    ui.add_space(8.0);
    let buckets = v["buckets"].as_array().map(|a| a.len()).unwrap_or(0);
    // Counted by its scanner, a while after it starts: not known isn't none.
    let objects = n("objects").map(pulsar::count).unwrap_or_else(|| "not counted yet".into());
    ui.label(RichText::new(format!("{} · {objects} objects{}", face::many(buckets as i64, "bucket"), n("used").map(|u| format!(" · {} of data", bytes(u))).unwrap_or_default())).size(z(13.0)).color(TEXT_MUTED()));
    ui.add_space(8.0);
    panel(ui, "Traffic", "over S3");
    match rates(hist) {
        Some((req, by)) => {
            ui.label(RichText::new(format!("{req:.1} requests a second · {} a second", bytes(by))).size(z(13.0)).color(TEXT_DEFAULT()));
        }
        None => {
            ui.label(RichText::new("Measuring…").size(z(12.5)).color(TEXT_SUBTLE()));
        }
    }
    ui.label(RichText::new(format!("since it started: {} requests, {} in, {} out{}", pulsar::count(n("requests").unwrap_or(0.0)), bytes(n("rx").unwrap_or(0.0)), bytes(n("tx").unwrap_or(0.0)), n("refused").filter(|x| *x > 0.0).map(|x| format!(", {} turned down", pulsar::count(x))).unwrap_or_default())).size(z(12.0)).color(TEXT_SUBTLE()));
}

fn silo_buckets(ui: &mut Ui, v: &Value) {
    let mut all: Vec<&Value> = v["buckets"].as_array().into_iter().flatten().collect();
    panel(ui, &format!("Buckets ({})", all.len()), "largest first; sizes are counted by its scanner, so they run a little behind");
    if all.is_empty() {
        ui.label(RichText::new("None yet, or none that was used since it started.").size(z(12.5)).color(TEXT_SUBTLE()));
        return;
    }
    all.sort_by(|a, b| b["bytes"].as_f64().unwrap_or(-1.0).partial_cmp(&a["bytes"].as_f64().unwrap_or(-1.0)).unwrap_or(std::cmp::Ordering::Equal));
    let max = all.iter().filter_map(|b| b["bytes"].as_f64()).fold(1.0, f64::max);
    for b in all.iter().take(40) {
        let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), u(26.0)), Sense::hover());
        let p = ui.painter();
        let size = b["bytes"].as_f64();
        let quota = b["quota"].as_f64().filter(|q| *q > 0.0);
        let full = size.zip(quota).map(|(s, q)| s / q);
        let col = match full { Some(x) if x >= 0.9 => WARNING(), _ => PRIMARY() };
        if let Some(s) = size {
            p.rect_filled(egui::Rect::from_min_size(r.min, egui::vec2((r.width() * (s / max) as f32).max(3.0), r.height() - 3.0)), CornerRadius::same(4), col.gamma_multiply(0.18));
        }
        let name = b["name"].as_str().unwrap_or("");
        label_at(ui, p, r.left_center() + egui::vec2(8.0, -1.5), name, 12.5, TEXT_DEFAULT(), r.width() * 0.5);
        let objects = b["objects"].as_f64().map(|o| format!("{} {} · ", pulsar::count(o), if o == 1.0 { "object" } else { "objects" })).unwrap_or_default();
        let words = match (size, quota) {
            (Some(s), Some(q)) => format!("{objects}{} of {} ({:.0}%)", bytes(s), bytes(q), s / q * 100.0),
            (Some(s), None) => format!("{objects}{}", bytes(s)),
            _ => "not counted yet".to_string(),
        };
        p.text(r.right_center() - egui::vec2(8.0, 1.5), egui::Align2::RIGHT_CENTER, words, FontId::proportional(z(12.5)), if size.is_some() { TEXT_MUTED() } else { TEXT_SUBTLE() });
        resp.on_hover_text(format!("{name}\n{} requests, {} in, {} out since it started", pulsar::count(b["requests"].as_f64().unwrap_or(0.0)), bytes(b["rx"].as_f64().unwrap_or(0.0)), bytes(b["tx"].as_f64().unwrap_or(0.0))));
    }
    if all.len() > 40 {
        ui.label(RichText::new(format!("and {} more", all.len() - 40)).size(z(12.0)).color(TEXT_PLACEHOLDER()));
    }
}

fn silo_drives(ui: &mut Ui, v: &Value) {
    let all: Vec<&Value> = v["drive_list"].as_array().into_iter().flatten().collect();
    panel(ui, &format!("Drives ({})", all.len()), "per pod, as each sees its own");
    if all.is_empty() {
        ui.label(RichText::new("Not known.").size(z(12.5)).color(TEXT_SUBTLE()));
        return;
    }
    if let Some(n) = v["drives_unasked"].as_u64().filter(|n| *n > 0) {
        ui.label(RichText::new(format!("{n} more pods weren't asked for theirs.")).size(z(12.0)).color(TEXT_PLACEHOLDER()));
    }
    for d in all.iter().take(64) {
        let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), u(26.0)), Sense::hover());
        let p = ui.painter();
        let w = r.width();
        label_at(ui, p, egui::pos2(r.left(), r.center().y), &format!("{} · {}", d["pod"].as_str().unwrap_or(""), d["drive"].as_str().unwrap_or("")), 12.5, TEXT_DEFAULT(), w * 0.46);
        let (total, free) = (d["total"].as_f64().unwrap_or(0.0), d["free"].as_f64().unwrap_or(0.0));
        if total > 0.0 {
            let used = ((total - free) / total).clamp(0.0, 1.0);
            let bar = egui::Rect::from_min_size(egui::pos2(r.left() + w * 0.48, r.center().y - 3.5), egui::vec2(w * 0.22, 7.0));
            p.rect_filled(bar, CornerRadius::same(3), BG_MUTED());
            p.rect_filled(egui::Rect::from_min_size(bar.min, egui::vec2((bar.width() * used as f32).max(2.0), 7.0)), CornerRadius::same(3), storage::usage_color(used));
            let errors = d["errors"].as_f64().unwrap_or(0.0);
            let words = if errors > 0.0 { format!("{} errors · {} free of {}", pulsar::count(errors), bytes(free), bytes(total)) } else { format!("{} free of {}", bytes(free), bytes(total)) };
            p.text(egui::pos2(r.right(), r.center().y), egui::Align2::RIGHT_CENTER, words, FontId::proportional(z(12.0)), if errors > 0.0 { WARNING() } else { TEXT_MUTED() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pod(name: &str, image: &str, extra: Value) -> Value {
        let mut c = json!({"name": "server", "image": image});
        for (k, v) in extra.as_object().into_iter().flatten() {
            c[k] = v.clone();
        }
        json!({"metadata": {"name": name, "namespace": "shop", "ownerReferences": [{"kind": "StatefulSet", "name": name.rsplit_once('-').map(|x| x.0).unwrap_or(name)}]}, "spec": {"containers": [c]}, "status": {"phase": "Running", "conditions": [{"type": "Ready", "status": "True"}]}})
    }

    #[test]
    fn s3_gateways_are_distinct_from_minio_and_storage_workers() {
        let mut list = ListState::default();
        list.items = vec![
            pod("gateway-0", "mirror.example.com:5000/ceph/ceph:v1", json!({"name":"rgw"})),
            pod("disk-0", "ceph/ceph:v1", json!({"name":"osd"})),
            pod("weed-0", "seaweedfs@sha256:abc", json!({"args":["s3"]})),
            pod("volume-0", "seaweedfs", json!({"args":["volume"]})),
            pod("rust-0", "rustfs/rustfs:latest", json!({"args":["server"],"env":[{"name":"MINIO_ROOT_USER"}]})),
            pod("garage-0", "dxflrs/garage:v1", json!({"args":["server"]})),
            pod("endpoint-0", "noobaa-core", json!({"name":"noobaa-endpoint"})),
        ];
        let mut endpoint = pod("endpoint-1", "example.com/mirror:v1", json!({"name":"endpoint"}));
        endpoint["metadata"]["labels"]["noobaa-s3"] = json!("noobaa");
        assert_eq!(gateway(&endpoint, &endpoint["spec"]["containers"][0]), Some("NooBaa"));
        assert_eq!(list.s3_pods(), &[(0,"Ceph RGW"),(2,"SeaweedFS"),(4,"RustFS"),(5,"Garage"),(6,"NooBaa")]);
        assert!(find("shop", &list.items).is_empty());
        list.items.clear();
        list.invalidate_lookups();
        assert!(list.s3_pods().is_empty());
    }

    #[test]
    fn vendor_images_and_legacy_silo() {
        let mut list = ListState::default();
        list.items = vec![
            pod("enterprise-0", "quay.io/minio/aistor/minio:latest", json!({"args":["server"],"env":[{"name":"MINIO_ROOT_USER"}]})),
            pod("zenko-0", "zenko/cloudserver:latest", json!({})),
            pod("gateway-0", "ghcr.io/versity/versitygw:latest", json!({"args":["posix","/data"]})),
            pod("identity-0", "versity/versitygw:latest", json!({"args":["iam"]})),
            pod("store-0", "mirror.example.com/private:v1", json!({"name":"s3"})),
            pod("old-0", "docker.io/pgsty/minio:latest", json!({})),
            pod("other-0", "other/cloudserver:latest", json!({})),
        ];
        list.items[4]["metadata"]["labels"]["app.kubernetes.io/name"] = json!("hyperstore");
        assert_eq!(list.s3_pods(), &[(0,"MinIO AIStor"),(1,"Zenko CloudServer"),(2,"VersityGW"),(4,"Cloudian HyperStore"),(5,"Silo")]);
        let stores = find("shop", &list.items);
        assert_eq!(stores.len(), 1);
        assert_eq!(stores[0].what, "Silo");
    }

    #[test]
    fn finds_them() {
        let pods = vec![
            pod("silo-0", "docker.io/pgsty/silo:RELEASE.2026-11-12T00-00-00Z", json!({"args": ["server", "--address", ":9100", "/export"], "env": [{"name": "MINIO_ROOT_USER", "valueFrom": {"secretKeyRef": {"name": "silo", "key": "rootUser"}}}, {"name": "MINIO_ROOT_PASSWORD", "valueFrom": {"secretKeyRef": {"name": "silo", "key": "rootPassword"}}}]})),
            pod("silo-1", "docker.io/pgsty/silo:RELEASE.2026-11-12T00-00-00Z", json!({})),
            pod("old-0", "registry.example.com:5000/minio/minio@sha256:abc", json!({"envFrom": [{"secretRef": {"name": "old-env"}}], "env": [{"name": "MINIO_PROMETHEUS_AUTH_TYPE", "value": "public"}]})),
            pod("plain-0", "quay.io/minio/minio:latest", json!({"command": ["minio", "server", "--address=0.0.0.0:9005", "/data"], "env": [{"name": "MINIO_ROOT_USER", "value": "admin"}, {"name": "MINIO_ROOT_PASSWORD", "value": "made-up-password"}]})),
            // Not servers: the console, the client, the operator.
            pod("console-0", "pgsty/silo-console:v2.7.2", json!({})),
            pod("mc-0", "pgsty/mc:latest", json!({})),
            pod("operator-0", "quay.io/minio/operator:v7.1.1", json!({})),
        ];
        let f = find("c", &pods);
        assert_eq!(f.iter().map(|f| (f.id.name.as_str(), f.what, f.pods.len(), f.port, f.public)).collect::<Vec<_>>(), vec![("old", "MinIO", 1, 9000, true), ("plain", "MinIO", 1, 9005, false), ("silo", "Silo", 2, 9100, false)]);
        // A pod that isn't running or ready yet is counted, and not asked.
        let mut waiting = pod("silo-2", "docker.io/pgsty/silo:RELEASE.2026-11-12T00-00-00Z", json!({}));
        waiting["status"] = json!({"phase": "Pending"});
        let mut all = pods.clone();
        all.push(waiting);
        let g = find("c", &all);
        assert_eq!((g[2].pods.len(), g[2].up.clone()), (3, vec!["silo-0".to_string(), "silo-1".to_string()]));
        // An image kept under another name: found by its root account and its "server" argument together.
        let mirrored = pod("s3-0", "registry.example.com/mirror/object-store:1", json!({"args": ["server", "/data"], "env": [{"name": "MINIO_ROOT_USER", "value": "admin"}]}));
        let client = pod("init-0", "registry.example.com/mirror/tools:1", json!({"args": ["mb", "x"], "env": [{"name": "MINIO_ROOT_USER", "value": "admin"}]}));
        assert_eq!(find("c", &[mirrored, client]).iter().map(|f| f.id.name.as_str()).collect::<Vec<_>>(), vec!["s3"]);
        assert_eq!(f[2].pass, vec![Src::Secret("silo".into(), "rootPassword".into())]);
        assert_eq!(f[0].user, vec![Src::Secret("old-env".into(), "MINIO_ROOT_USER".into()), Src::Secret("old-env".into(), "MINIO_ACCESS_KEY".into())]);
        // A password written in the pod is used, and never printed.
        assert_eq!(format!("{:?}", f[1].pass), "[Plain(…)]");
        assert!(!format!("{:?}", f[1]).contains("made-up-password"));
        // The operator's tenant: its name from the label, its account from a file in a secret.
        let mut t = pod("shop-pool-0-0", "quay.io/minio/minio:latest", json!({}));
        t["metadata"]["labels"] = json!({"v1.min.io/tenant": "shop"});
        t["spec"]["volumes"] = json!([{"name": "cfg", "secret": {"secretName": "shop-env-configuration"}}]);
        let f = find("c", &[t]);
        assert_eq!((f[0].id.name.as_str(), &f[0].pass), ("shop", &vec![Src::EnvFile("shop-env-configuration".into(), "config.env".into(), "MINIO_ROOT_PASSWORD")]));
        assert_eq!(env_line("export MINIO_ROOT_USER=\"admin\"\nexport MINIO_ROOT_PASSWORD='made up'\n", "MINIO_ROOT_PASSWORD").as_deref(), Some("made up"));
        assert_eq!(env_line("MINIO_ROOT_USER=admin", "MINIO_ROOT_USER").as_deref(), Some("admin"));
        assert_eq!(env_line("MINIO_ROOT_USERS=x", "MINIO_ROOT_USER"), None);
    }

    #[test]
    fn a_token_for_the_metrics() {
        // Checked against a running Silo: this is the shape it accepts.
        let t = token("admin", "made-up-password", 1_800_000_000);
        let parts: Vec<&str> = t.split('.').collect();
        assert_eq!(parts.len(), 3);
        assert_eq!(parts[0], "eyJhbGciOiJIUzUxMiIsInR5cCI6IkpXVCJ9");
        assert!(!t.contains('=') && !t.contains('+') && !t.contains('/'));
        let body = String::from_utf8(b64_decode(&format!("{}==", parts[1].replace('-', "+").replace('_', "/"))[..parts[1].len() + (4 - parts[1].len() % 4) % 4]).unwrap()).unwrap();
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!((v["sub"].as_str(), v["iss"].as_str(), v["exp"].as_i64()), (Some("admin"), Some("prometheus"), Some(1_800_000_300)));
        // Another password signs differently; the password itself is nowhere in it.
        assert_ne!(t, token("admin", "another", 1_800_000_000));
        assert!(!t.contains("made-up-password"));
    }

    const CLUSTER: &str = "# HELP x\nminio_cluster_capacity_usable_total_bytes{server=\"a:9000\"} 1e+12\nminio_cluster_capacity_usable_free_bytes{server=\"a:9000\"} 5e+10\nminio_cluster_capacity_raw_total_bytes{server=\"a:9000\"} 2e+12\nminio_cluster_nodes_online_total{server=\"a:9000\"} 3\nminio_cluster_nodes_offline_total{server=\"a:9000\"} 1\nminio_cluster_drive_online_total{server=\"a:9000\"} 14\nminio_cluster_drive_offline_total{server=\"a:9000\"} 2\nminio_cluster_health_erasure_set_status{pool=\"0\",server=\"a:9000\",set=\"0\"} 1\nminio_cluster_health_erasure_set_healing_drives{pool=\"0\",server=\"a:9000\",set=\"0\"} 1\nminio_s3_requests_total{api=\"putobject\",server=\"a:9000\"} 30\nminio_s3_requests_total{api=\"getobject\",server=\"a:9000\"} 70\nminio_s3_traffic_received_bytes{server=\"a:9000\"} 1000\nminio_s3_traffic_sent_bytes{server=\"a:9000\"} 500\nminio_software_version_info{server=\"a:9000\",version=\"2026-11-12T00:00:00Z\"} 0\n";
    const BUCKETS: &str = "minio_bucket_usage_total_bytes{bucket=\"uploads\",server=\"a:9000\"} 9.5e+08\nminio_bucket_quota_total_bytes{bucket=\"uploads\",server=\"a:9000\"} 1e+09\nminio_bucket_usage_object_total{bucket=\"uploads\",server=\"a:9000\"} 1200\nminio_bucket_requests_total{api=\"putobject\",bucket=\"uploads\",server=\"a:9000\"} 4\nminio_bucket_requests_total{api=\"putobject\",bucket=\"new, \\\"odd\\\" one\",server=\"a:9000\"} 2\n";

    #[test]
    fn metrics_and_checks() {
        let m = metrics(BUCKETS);
        assert_eq!(m.len(), 5);
        assert_eq!(label(&m[4], "bucket"), "new, \"odd\" one");
        assert_eq!((m[0].0.as_str(), m[0].2), ("minio_bucket_usage_total_bytes", 9.5e8));
        assert_eq!(metrics("plain_one 4\n\nbroken line\n").len(), 1);
        let mut v = digest(&metrics(CLUSTER), &m);
        assert_eq!((v["version"].as_str(), v["requests"].as_f64(), v["total"].as_f64()), (Some("2026-11-12T00:00:00Z"), Some(100.0), Some(1e12)));
        // A bucket that was only asked about, not yet counted: its size isn't known, not zero.
        let b = v["buckets"].as_array().unwrap();
        assert_eq!(b.len(), 2);
        assert!(b[0]["bytes"].is_null() && b[0]["name"] == "new, \"odd\" one");
        assert_eq!(reading(&v), (100.0, 1500.0));
        v["write"] = json!(true);
        v["read"] = json!(true);
        let c = checks(Some(&v), (3, 4));
        let of = |t: &str| c.iter().find(|x| x.title == t).map(|x| (x.tone, x.detail.as_str()));
        assert_eq!(of("Nodes"), Some((Tone::Danger, "1 of 4 don't answer")));
        assert_eq!(of("Drives"), Some((Tone::Warning, "2 of 16 are offline")));
        assert_eq!(of("Space").map(|x| x.0), Some(Tone::Danger));
        assert_eq!(of("Buckets near their quota"), Some((Tone::Warning, "uploads (95%)")));
        assert_eq!(of("Healing").map(|x| x.0), Some(Tone::Warning));
        assert_eq!(of("Pods"), Some((Tone::Warning, "3 of 4 ready")));
        assert_eq!(c[0].tone, Tone::Danger);
        // No write quorum; and what isn't known for lack of a login is said, not shown as fine.
        let lost = json!({"write": false, "read": true, "locked": "its metrics want a login"});
        let c = checks(Some(&lost), (4, 4));
        assert!(c.iter().any(|x| x.title == "It can only be read" && x.tone == Tone::Danger));
        assert!(c.iter().any(|x| x.title == "Sizes and buckets aren't known"));
        assert!(!c.iter().any(|x| x.title == "Space" || x.title == "Nodes"));
        assert!(checks(Some(&json!({"write": false, "read": false})), (0, 4)).iter().any(|x| x.title == "It can't be read or written"));
    }

    #[test]
    fn drives_and_rates() {
        let node = metrics("minio_node_drive_total_bytes{drive=\"/export\",server=\"a:9000\"} 100\nminio_node_drive_free_bytes{drive=\"/export\",server=\"a:9000\"} 25\nminio_node_drive_errors_timeout{drive=\"/export\",server=\"a:9000\"} 3\n");
        let d = drives(&node, "silo-0");
        assert_eq!(d.len(), 1);
        assert_eq!((d[0]["pod"].as_str(), d[0]["free"].as_f64(), d[0]["errors"].as_f64()), (Some("silo-0"), Some(25.0), Some(3.0)));
        assert_eq!(rates(&[(100, 10.0, 1000.0), (110, 60.0, 3000.0)]), Some((5.0, 200.0)));
        // One reading, or counters that went back (it started again): nothing is said.
        assert_eq!(rates(&[(100, 10.0, 1000.0)]), None);
        assert_eq!(rates(&[(100, 60.0, 1000.0), (110, 5.0, 10.0)]), None);
    }
}
