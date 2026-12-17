//! Dex (the OpenID Connect login server of dexidp/dex, run as pods): which ones run where, whether they're ready, how
//! they're set up (read from their config file, without its secrets), and why one doesn't come up. Found by its
//! image or its `dex serve` command; health, metrics, discovery and the public keys are asked of its pods only after
//! the person agrees. Nobody is logged in with it and no token is asked for.
//!
//! The secrets of a Dex (client secrets, bind passwords, password hashes, keys) are never kept: its config file is
//! read in a thread, by a reader that skips the value of every secret-looking key as it meets it (`config`), and
//! only what's left (a whitelisted summary) leaves the thread. A config kept in a Secret is read only when the person
//! clicks for it.
//!
//! This file finds the servers, asks them, and gathers what a page needs. `config` reads the file, `judge` decides
//! (verdicts, log rules, where the storage is, the figures), `view` draws.

use super::pg::PgId;
use super::*;
use std::collections::HashSet;

mod config;
mod judge;
mod view;

use config::Config;
use judge::{Load, Note, Series, Verdict, Where};

/// How many answers are kept for the charts (one every 15 seconds or so).
pub(super) const TRAIL: usize = 180;

/// Dex's own kinds, when its storage is the cluster: counted (names only, never opened) and told apart by.
const OWN_KINDS: [(&str, &str); 3] = [("oauth2clients.dex.coreos.com", "clients"), ("connectors.dex.coreos.com", "connectors"), ("refreshtokens.dex.coreos.com", "sessions")];

/// Servers asked at once on the front page, and at most this many are looked after there.
const FRONT_BUSY: usize = 3;
const FRONT_MAX: usize = 12;

/// One pod of a Dex.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Pod {
    name: String,
    node: String,
    ready: bool,
    restarts: i64,
    /// Why it isn't ready, in Kubernetes' own word ("Pending", "CrashLoopBackOff", "OOMKilled"…).
    state: String,
    /// The container that runs Dex (for its log).
    container: String,
    made: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Holder {
    ConfigMap,
    Secret,
}

/// Where its config file comes from: a key of a ConfigMap or of a Secret.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Source {
    holder: Holder,
    name: String,
    key: String,
}

/// One Dex found among the pods: the pods of one workload.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Found {
    pub(super) id: PgId,
    pods: Vec<Pod>,
    /// The image of its container (its tag is the version).
    image: String,
    /// The labels of its first pod, to see what leads to it.
    labels: Value,
    /// Its web port (5556 when nothing says), and whether it is served with TLS; whether an argument says so.
    web_port: u16,
    web_tls: bool,
    web_flag: bool,
    /// The port of its health and metrics, when an argument or a port of the container says.
    telemetry_port: Option<u16>,
    source: Option<Source>,
    /// Names of the environment variables of the container and where each comes from, in words. Never a value.
    env: Vec<(String, String)>,
    /// Config maps and secrets whose every entry becomes an environment variable, in words.
    env_from: Vec<String>,
}

fn words(c: &Value) -> Vec<String> {
    c["command"].as_array().into_iter().flatten().chain(c["args"].as_array().into_iter().flatten()).filter_map(|x| x.as_str()).flat_map(|x| x.split_whitespace()).map(String::from).collect()
}

/// The value of `--name value` or `--name=value`.
fn flag(w: &[String], name: &str) -> Option<String> {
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

fn port_of(addr: &str) -> Option<u16> {
    addr.rsplit_once(':').and_then(|x| x.1.parse().ok())
}

/// Whether a container runs Dex: by its image (dexidp/dex, bitnami/dex), or by its command (`dex serve`, or `serve`
/// of an image called dex). The login helper of dex-k8s-authenticator isn't one.
fn runs_dex(c: &Value) -> bool {
    let w = words(c);
    let serves = w.windows(2).any(|x| x[0].rsplit('/').next() == Some("dex") && x[1] == "serve");
    let img = c["image"].as_str().unwrap_or("").split('@').next().unwrap_or("");
    let repo = img.rsplit_once(':').filter(|x| !x.1.contains('/')).map(|x| x.0).unwrap_or(img);
    let name = repo.rsplit('/').next().unwrap_or("");
    let by_image = ["dexidp/dex", "bitnami/dex"].iter().any(|r| repo == *r || repo.ends_with(&format!("/{r}")));
    let bare = name == "dex" && w.iter().any(|x| x == "serve");
    !name.contains("authenticator") && (serves || by_image || bare)
}

fn server(p: &Value) -> Option<&Value> {
    p["spec"]["containers"].as_array().into_iter().flatten().find(|c| runs_dex(c))
}

fn pod_of(p: &Value, c: &Value) -> Pod {
    let cname = c["name"].as_str().unwrap_or("");
    let st = p["status"]["containerStatuses"].as_array().into_iter().flatten().find(|s| s["name"] == cname);
    let ready = p["status"]["conditions"].as_array().into_iter().flatten().any(|c| c["type"] == "Ready" && c["status"] == "True");
    let unscheduled = p["status"]["conditions"].as_array().into_iter().flatten().any(|c| c["type"] == "PodScheduled" && c["status"] == "False");
    let state = if ready {
        String::new()
    } else if unscheduled {
        "Unschedulable".to_string()
    } else {
        let s = st.map(|s| (&s["state"]["waiting"]["reason"], &s["lastState"]["terminated"]["reason"], &s["state"]["terminated"]["reason"]));
        match s {
            Some((_, Value::String(last), _)) if last == "OOMKilled" => last.clone(),
            Some((Value::String(w), _, _)) => w.clone(),
            Some((_, _, Value::String(t))) => t.clone(),
            _ => p["status"]["phase"].as_str().filter(|x| *x != "Running").unwrap_or("Not ready").to_string(),
        }
    };
    Pod {
        name: p["metadata"]["name"].as_str().unwrap_or("").into(),
        node: p["spec"]["nodeName"].as_str().unwrap_or("").into(),
        ready,
        restarts: st.and_then(|s| s["restartCount"].as_i64()).unwrap_or(0),
        state,
        container: cname.into(),
        made: p["metadata"]["creationTimestamp"].as_str().and_then(kube::parse_time),
    }
}

/// Names of the objects and keys Kubedog asks for are written as Kubernetes allows them, and nothing else.
fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 253 && !s.starts_with(['-', '.']) && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
}

fn key_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 253 && !s.starts_with('-') && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.' || c == '_')
}

/// Where the config file named in its arguments comes from: the volume mounted over its path, when that is a
/// ConfigMap or a Secret.
fn source_of(p: &Value, c: &Value) -> Option<Source> {
    let w = words(c);
    let path = w.iter().rev().find(|x| x.starts_with('/') && (x.ends_with(".yaml") || x.ends_with(".yml")))?;
    let under = |mp: &str| path == mp || path.starts_with(&format!("{}/", mp.trim_end_matches('/')));
    let m = c["volumeMounts"].as_array()?.iter().filter(|m| m["mountPath"].as_str().map(|mp| !mp.is_empty() && under(mp)).unwrap_or(false)).max_by_key(|m| m["mountPath"].as_str().map(|s| s.len()).unwrap_or(0))?;
    let mp = m["mountPath"].as_str()?.trim_end_matches('/');
    // A file of its own (subPath), or a file of the volume.
    let file = match m["subPath"].as_str().filter(|s| !s.is_empty()) {
        Some(s) => s.to_string(),
        None => path[mp.len().min(path.len())..].trim_start_matches('/').to_string(),
    };
    let vol = p["spec"]["volumes"].as_array()?.iter().find(|v| v["name"] == m["name"])?;
    let (holder, name, items) = if vol["configMap"].is_object() {
        (Holder::ConfigMap, vol["configMap"]["name"].as_str()?, &vol["configMap"]["items"])
    } else if vol["secret"].is_object() {
        (Holder::Secret, vol["secret"]["secretName"].as_str()?, &vol["secret"]["items"])
    } else {
        return None;
    };
    let key = match items.as_array().filter(|i| !i.is_empty()) {
        Some(it) => it.iter().find(|i| i["path"].as_str() == Some(file.as_str()))?["key"].as_str()?.to_string(),
        None => file,
    };
    (name_ok(name) && key_ok(&key)).then(|| Source { holder, name: name.to_string(), key })
}

/// The environment of the container, as names and where each comes from. A value written in the pod is never taken.
fn env_of(c: &Value) -> (Vec<(String, String)>, Vec<String>) {
    let env = c["env"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let name = e["name"].as_str()?.to_string();
            let v = &e["valueFrom"];
            let from = if let Some(s) = v["secretKeyRef"]["name"].as_str() {
                format!("secret {s}")
            } else if let Some(m) = v["configMapKeyRef"]["name"].as_str() {
                format!("config map {m}")
            } else if v.is_object() {
                "the pod's own details".to_string()
            } else {
                "a setting of the pod".to_string()
            };
            Some((name, from))
        })
        .take(60)
        .collect();
    let from = c["envFrom"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| match (e["secretRef"]["name"].as_str(), e["configMapRef"]["name"].as_str()) {
            (Some(s), _) => Some(format!("secret {s}")),
            (_, Some(m)) => Some(format!("config map {m}")),
            _ => None,
        })
        .collect();
    (env, from)
}

fn find(ctx: &str, pods: &[Value]) -> Vec<Found> {
    let mut out: Vec<Found> = vec![];
    for p in pods.iter().filter(|p| !matches!(p["status"]["phase"].as_str(), Some("Succeeded" | "Failed"))) {
        let Some(c) = server(p) else { continue };
        let m = &p["metadata"];
        let (ns, name) = (m["namespace"].as_str().unwrap_or(""), m["name"].as_str().unwrap_or(""));
        let o = &m["ownerReferences"][0];
        let on = o["name"].as_str().unwrap_or(name);
        let group = match o["kind"].as_str() {
            Some("ReplicaSet") => on.rsplit_once('-').map(|x| x.0).unwrap_or(on),
            Some("Job") => continue,
            _ => on,
        };
        let id = PgId { ctx: ctx.into(), ns: ns.into(), name: group.into() };
        let pod = pod_of(p, c);
        match out.iter_mut().find(|f| f.id == id) {
            Some(f) => f.pods.push(pod),
            None => {
                let w = words(c);
                let ports: Vec<(&str, u16)> = c["ports"].as_array().into_iter().flatten().filter_map(|x| Some((x["name"].as_str().unwrap_or(""), u16::try_from(x["containerPort"].as_u64()?).ok()?))).collect();
                let named = |names: &[&str]| ports.iter().find(|x| names.contains(&x.0)).map(|x| x.1);
                let web_flag = flag(&w, "--web-http-addr").or_else(|| flag(&w, "--web-https-addr"));
                let web_tls = flag(&w, "--web-http-addr").is_none() && flag(&w, "--web-https-addr").is_some();
                let (env, env_from) = env_of(c);
                out.push(Found {
                    id,
                    web_port: web_flag.as_deref().and_then(port_of).or_else(|| named(&["http", "web"])).unwrap_or(5556),
                    web_tls,
                    web_flag: web_flag.is_some(),
                    telemetry_port: flag(&w, "--telemetry-addr").as_deref().and_then(port_of).or_else(|| named(&["telemetry", "metrics"])).or_else(|| ports.iter().find(|x| x.1 == 5558).map(|x| x.1)),
                    source: source_of(p, c),
                    env,
                    env_from,
                    image: c["image"].as_str().unwrap_or("").to_string(),
                    labels: m["labels"].clone(),
                    pods: vec![pod],
                });
            }
        }
    }
    for f in &mut out {
        f.pods.sort_by(|a, b| a.name.cmp(&b.name));
    }
    out.sort_by(|a, b| (&a.id.ns, &a.id.name).cmp(&(&b.id.ns, &b.id.name)));
    out
}

/// The ports to ask by: its telemetry (health and metrics) and its web server (and whether that is TLS), from the
/// arguments first and then from the config, when it's known.
fn ports(f: &Found, cfg: Option<&Config>) -> (Option<u16>, Option<(u16, bool)>) {
    let telemetry = f.telemetry_port.or_else(|| cfg.and_then(|c| c.telemetry_port()));
    let web = if f.web_flag { Some((f.web_port, f.web_tls)) } else { cfg.and_then(|c| c.web_port()).or(Some((f.web_port, f.web_tls))) };
    (telemetry, web)
}

// ---------- reading the config ----------

/// The arguments that read one key of a ConfigMap or Secret, and only that one. None when a name isn't one that
/// Kubernetes allows.
fn config_args(ctx: &str, ns: &str, s: &Source) -> Option<Vec<String>> {
    if !name_ok(ns) || !name_ok(&s.name) || !key_ok(&s.key) {
        return None;
    }
    let kind = match s.holder {
        Holder::ConfigMap => "configmap",
        Holder::Secret => "secret",
    };
    Some(["--context", ctx, "-n", ns, "get", kind, &s.name, "-o", &format!("jsonpath={{.data.{}}}", s.key.replace('.', "\\.")), &format!("--request-timeout={}", kube::REQUEST_TIMEOUT)].iter().map(|x| x.to_string()).collect())
}

/// Reads the config file and answers with its summary only: what's read (and what a Secret hands over, decoded)
/// stays in this function, and the reader never makes a string of a secret's value.
fn read_config(k: &Kubectl, ctx: &str, ns: &str, s: &Source) -> Result<String, String> {
    let args = config_args(ctx, ns, s).ok_or("the name of its config isn't one Kubedog can ask for")?;
    let got = k.run(&args)?;
    let text = match s.holder {
        Holder::ConfigMap => got,
        Holder::Secret => {
            if got.trim().is_empty() {
                return Err(format!("secret {} has no file {}", s.name, s.key));
            }
            b64_decode(got.trim()).and_then(|b| String::from_utf8(b).ok()).ok_or("the file in the secret isn't text")?
        }
    };
    if text.trim().is_empty() {
        return Err(match s.holder {
            Holder::ConfigMap => format!("config map {} has no file {}, or it is empty", s.name, s.key),
            Holder::Secret => format!("file {} in secret {} is empty", s.key, s.name),
        });
    }
    config::read(&text).map(|v| v.to_string())
}

// ---------- asking ----------

/// What is asked of one Dex.
struct Ask {
    f: Found,
    telemetry: Option<u16>,
    /// The web port to ask for discovery and keys, when it isn't served with TLS.
    web: Option<u16>,
    issuer_path: String,
    /// Count Dex's own kinds (its storage is the cluster).
    kinds: bool,
}

/// The first part of a handler's path: "/token" and "/token/x" are "token".
fn handler_of(m: &silo::Metric) -> &str {
    silo::label(m, "handler").trim_start_matches('/').split('/').next().unwrap_or("")
}

/// What's kept of the metrics of its pods, added up. Names with or without a `dex_` in front are read; what a
/// version doesn't give stays out ("not known"). Only the web server's handlers count that are about signing in
/// (not health, metrics or files). The histogram keeps its buckets (the last edge as a huge number: JSON has no
/// infinity), so later readings can be taken apart.
fn digest(per_pod: &[(&str, Vec<silo::Metric>)]) -> Value {
    let all = || per_pod.iter().flat_map(|p| p.1.iter());
    let base = |m: &silo::Metric| m.0.strip_prefix("dex_").unwrap_or(&m.0).to_string();
    let counted = |m: &silo::Metric| judge::handler_words(silo::label(m, "handler")).is_some();
    let reqs: Vec<&silo::Metric> = all().filter(|m| base(m) == "http_requests_total" && counted(m)).collect();
    let sum = |f: &dyn Fn(&silo::Metric) -> bool| -> Option<f64> { (!reqs.is_empty()).then(|| reqs.iter().filter(|m| f(m)).map(|m| m.2).sum()) };
    let code = |m: &silo::Metric, d: char| silo::label(m, "code").starts_with(d);
    // By handler: how many, and how many refused or failed.
    let mut by: std::collections::BTreeMap<String, (f64, f64, f64)> = Default::default();
    for m in &reqs {
        let e = by.entry(truncate(silo::label(m, "handler"), 60)).or_default();
        e.0 += m.2;
        e.1 += code(m, '4') as u8 as f64 * m.2;
        e.2 += code(m, '5') as u8 as f64 * m.2;
    }
    let mut handlers: Vec<(String, (f64, f64, f64))> = by.into_iter().collect();
    handlers.sort_by(|a, b| b.1 .0.partial_cmp(&a.1 .0).unwrap_or(std::cmp::Ordering::Equal));
    let handlers: Vec<Value> = handlers.into_iter().take(12).map(|(h, (n, e4, e5))| serde_json::json!({ "h": h, "n": n, "e4": e4, "e5": e5 })).collect();
    let mut buckets: Vec<(f64, f64)> = vec![];
    for m in all().filter(|m| base(m) == "http_request_duration_seconds_bucket" && counted(m)) {
        let le = match silo::label(m, "le") {
            "+Inf" => f64::INFINITY,
            x => match x.parse::<f64>() {
                Ok(v) => v,
                Err(_) => continue,
            },
        };
        match buckets.iter_mut().find(|b| b.0 == le) {
            Some(b) => b.1 += m.2,
            None => buckets.push((le, m.2)),
        }
    }
    buckets.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let duration = if buckets.is_empty() { Value::Null } else { serde_json::json!({ "b": buckets.iter().map(|(le, n)| serde_json::json!([if le.is_infinite() { f64::MAX } else { *le }, n])).collect::<Vec<_>>() }) };
    serde_json::json!({
        "requests": sum(&|_| true), "e4": sum(&|m| code(m, '4')), "e5": sum(&|m| code(m, '5')),
        "tokens": sum(&|m| handler_of(m) == "token" && code(m, '2')),
        "signins": sum(&|m| handler_of(m) == "callback" && (code(m, '2') || code(m, '3'))),
        "handlers": handlers, "duration": duration,
    })
}

/// Pods whose log is worth reading: started, and not ready (a pod that waits for a node or an image has none).
fn log_worthy(p: &Pod) -> bool {
    !p.ready && !p.node.is_empty() && !matches!(p.state.as_str(), "Unschedulable" | "Pending" | "ContainerCreating" | "PodInitializing" | "ImagePullBackOff" | "ErrImagePull" | "CreateContainerConfigError" | "InvalidImageName")
}

/// Asks its ready pods for health and metrics (six at most), the first one for its discovery document and public
/// keys, reads the last lines of the log of pods that aren't ready (two at most) for the fixed rules, and counts its
/// own kinds when its storage is the cluster. Nothing of a log is kept but the lines of the rules, cleaned.
fn fetch(k: &Kubectl, a: &Ask) -> Result<String, String> {
    let (f, id) = (&a.f, &a.f.id);
    let up: Vec<&Pod> = f.pods.iter().filter(|p| p.ready).collect();
    let asked: Vec<&&Pod> = if a.telemetry.is_some() { up.iter().take(6).collect() } else { vec![] };
    let answers: Vec<Result<(u16, Option<Vec<silo::Metric>>, u16), String>> = std::thread::scope(|sc| {
        let hs: Vec<_> = asked
            .iter()
            .map(|p| {
                sc.spawn(move || {
                    let port = a.telemetry.unwrap_or(5558);
                    let t = login::tunnel(k, &id.ctx, &id.ns, &format!("pod/{}", p.name), port)?;
                    let g = login::get(&login::Auth::None, &format!("http://{}:{}", p.name, port), &t, &["/healthz".to_string(), "/metrics".to_string()], None)?;
                    let code = |i: usize| g.get(i).map(|x| x.0).unwrap_or(0);
                    Ok((code(0), g.get(1).filter(|x| x.0 == 200).map(|x| silo::metrics(&x.1)), code(1)))
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("failed".into()))).collect()
    });
    let mut errors: Vec<String> = vec![];
    let mut metrics: Vec<(&str, Vec<silo::Metric>)> = vec![];
    let (mut healthy, mut said, mut refused) = (0, 0, None);
    for (p, r) in asked.iter().zip(answers) {
        match r {
            Ok((health, m, code)) => {
                healthy += (health == 200) as usize;
                said += !matches!(health, 401 | 403) as usize;
                match m {
                    Some(m) => metrics.push((p.name.as_str(), m)),
                    None => refused = Some(code),
                }
            }
            Err(e) => errors.push(format!("{}: {e}", p.name)),
        }
    }
    let mut out = digest(&metrics);
    // Discovery and the public keys, from the first ready pod, when its web server isn't TLS.
    if let (Some(p), Some(port)) = (up.first(), a.web) {
        let asked_for = [format!("{}/.well-known/openid-configuration", a.issuer_path), format!("{}/keys", a.issuer_path)];
        match login::tunnel(k, &id.ctx, &id.ns, &format!("pod/{}", p.name), port).and_then(|t| login::get(&login::Auth::None, &format!("http://{}:{}", p.name, port), &t, &asked_for, None)) {
            Ok(g) => {
                out["discovery"] = g.first().filter(|x| x.0 == 200).and_then(|x| judge::discovery_of(&x.1)).unwrap_or(Value::Null);
                out["keys"] = g.get(1).filter(|x| x.0 == 200).and_then(|x| judge::keys_of(&x.1)).unwrap_or(Value::Null);
            }
            Err(e) => errors.push(format!("{}: {e}", p.name)),
        }
    }
    let mut found: Vec<Value> = vec![];
    for p in f.pods.iter().filter(|p| log_worthy(p)).take(2) {
        let args = |previous: bool| {
            let mut x: Vec<String> = ["--context", &id.ctx, "-n", &id.ns, "logs", &p.name, "-c", &p.container, "--tail=300"].iter().map(|s| s.to_string()).collect();
            if previous {
                x.push("--previous".into());
            }
            x
        };
        // The run that failed: the one before, when the container has started again.
        let before = (p.restarts > 0 || p.state == "CrashLoopBackOff").then(|| k.run_for(&args(true), Duration::from_secs(15)).ok().filter(|t| !t.trim().is_empty())).flatten();
        let now = k.run_for(&args(false), Duration::from_secs(15)).ok();
        if before.is_none() && now.is_none() {
            errors.push(format!("{}: its log couldn't be read", p.name));
        }
        if let Some(t) = before.as_ref().or(now.as_ref()) {
            found.extend(judge::log_findings(&p.name, t));
        }
    }
    if a.kinds {
        let mut counts = serde_json::Map::new();
        for (kind, what) in OWN_KINDS {
            // Names only: what is inside an object of these kinds (client secrets) is never read.
            let args: Vec<String> = ["--context", &id.ctx, "-n", &id.ns, "get", kind, "-o", "name", &format!("--request-timeout={}", kube::REQUEST_TIMEOUT)].iter().map(|s| s.to_string()).collect();
            if let Ok(t) = k.run(&args) {
                counts.insert(what.into(), t.lines().filter(|l| !l.trim().is_empty()).count().into());
            }
        }
        out["crd"] = Value::Object(counts);
    }
    out["asked"] = said.into();
    out["unasked"] = (if a.telemetry.is_some() { up.len().saturating_sub(asked.len()) } else { 0 }).into();
    out["healthy"] = healthy.into();
    out["got"] = metrics.len().into();
    out["refused"] = refused.into();
    out["errors"] = errors.into();
    out["found"] = found.into();
    out["telemetry"] = a.telemetry.is_some().into();
    Ok(out.to_string())
}

/// For the older kind of chart: requests and failed requests so far.
pub(super) fn reading(v: &Value) -> (f64, f64) {
    (v["requests"].as_f64().unwrap_or(0.0), v["e5"].as_f64().unwrap_or(0.0))
}

// ---------- the model of a page ----------

/// What the page can say of its config.
pub(super) enum CfgState {
    Read,
    /// Nothing in the pod says where the file comes from, or it isn't from a ConfigMap or a Secret.
    NoSource,
    /// In a Secret: read only when the person clicks.
    NeedsClick(Source),
    /// In a ConfigMap: read once the person has agreed to look inside.
    NeedsLook(Source),
    Reading,
    Failed(String),
}

/// How a Dex is reached: the services in front of its pods, and the ways in from outside.
pub(super) struct Reach {
    /// (service, address inside the cluster, ports in words); None when services aren't read.
    services: Option<Vec<(String, String, String)>>,
    services_refused: bool,
    ways: Option<Vec<(String, podxray::Entry)>>,
    ingresses_refused: bool,
    http_route: Option<u32>,
}

/// Everything a page says about one Dex, gathered once so drawing borrows nothing of the app.
pub(super) struct Model {
    f: Found,
    allowed: bool,
    error: Option<String>,
    data: Option<Value>,
    load: Option<Load>,
    series: Series,
    cfg: Option<Config>,
    cfg_state: CfgState,
    storage: Option<Where>,
    notes: Vec<Note>,
    verdict: Verdict,
    keys_changed: Option<i64>,
    reach: Option<Reach>,
}

/// What the Dex pages keep in memory (nothing of it is saved).
#[derive(Default)]
pub(super) struct Dex {
    pub(super) sel: Option<PgId>,
    pub(super) seen: std::cell::Cell<(u64, bool)>,
    /// The configs kept in a Secret that the person has clicked to read.
    read: HashSet<String>,
}

/// What the AI gets about the page: which Dex there is and what Kubedog's checks say, in Kubedog's own words. The
/// issuer's host and the kinds of its connectors count as values; no log line, no setting, no name of a connector or
/// client.
fn facts_of(f: &Found, state: &str, notes: &[Note], cfg: Option<&Config>) -> Vec<(bool, String)> {
    let mut out = vec![];
    let up = f.pods.iter().filter(|p| p.ready).count();
    out.push((false, format!("Dex {} in {}: {up} of {} pods ready", f.id.name, f.id.ns, f.pods.len())));
    out.push((false, format!("Dex {}: {state}", f.id.name)));
    if let Some(c) = cfg {
        if !c.issuer.is_empty() {
            out.push((true, format!("Dex {} has the issuer host {}", f.id.name, config::host_of(&c.issuer))));
        }
        let mut kinds: Vec<String> = c.connectors.iter().map(|k| judge::kind_name(&k.kind)).collect();
        kinds.sort();
        kinds.dedup();
        if !kinds.is_empty() {
            out.push((true, format!("Dex {} signs people in with {}", f.id.name, kinds.join(", "))));
        }
        if !c.storage.kind.is_empty() {
            out.push((false, format!("Dex {} keeps its state in {}", f.id.name, judge::storage_name(&c.storage.kind))));
        }
    }
    for n in notes.iter().filter(|n| matches!(n.tone, Tone::Danger | Tone::Warning) && n.title != "Pods") {
        // A connector's name is the person's own word.
        let t = if n.title.starts_with("Connector ") { "a connector has a problem" } else { n.title.as_str() };
        out.push((false, format!("Dex {}: {t}", f.id.name)));
    }
    out
}

impl KubedogApp {
    pub(super) fn dex_kinds(&self) -> Vec<Kind> {
        if self.power_off("dex") {
            vec![]
        } else {
            vec![Kind::Pods, Kind::Services, Kind::Ingresses]
        }
    }

    pub(super) fn dexes(&self, ctx: &str) -> Vec<Found> {
        self.lists.get(&Self::list_key(ctx, Kind::Pods)).map(|l| find(ctx, &l.items)).unwrap_or_default()
    }

    pub(super) fn has_dex(&self) -> bool {
        let gen: u64 = self.active.iter().map(|c| self.lists.get(&Self::list_key(c, Kind::Pods)).map(|l| l.gen).unwrap_or(0)).sum::<u64>() + 1;
        let (at, yes) = self.dex.seen.get();
        if at == gen {
            return yes;
        }
        let yes = self.active.iter().any(|c| !self.dexes(c).is_empty());
        self.dex.seen.set((gen, yes));
        yes
    }

    fn dex_key(id: &PgId) -> String {
        format!("dex|{}|{}|{}", id.ctx, id.ns, id.name)
    }

    fn dex_cfg_key(id: &PgId) -> String {
        format!("dexcfg|{}|{}|{}", id.ctx, id.ns, id.name)
    }

    fn dex_found(&self, id: &PgId) -> Option<Found> {
        self.dexes(&id.ctx).into_iter().find(|f| f.id == *id)
    }

    /// The Dex the front page shows (the open clusters, the namespaces and the search).
    fn dex_shown(&self) -> Vec<Found> {
        let search = self.search_words();
        let mut out = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            for f in self.dexes(c) {
                if self.ns_ok(&f.id.ns) && (search.is_empty() || f.id.name.contains(&search) || f.id.ns.contains(&search)) {
                    out.push(f);
                }
            }
        }
        out
    }

    pub(super) fn dex_facts(&self, shown: &[String]) -> Vec<(bool, String)> {
        let mut out = vec![];
        for c in shown {
            for x in self.dexes(c) {
                if !self.ns_ok(&x.id.ns) || self.dex.sel.as_ref().map(|i| *i != x.id).unwrap_or(false) {
                    continue;
                }
                let m = self.dex_model(&x, false);
                out.extend(facts_of(&x, m.verdict.state.word(), &m.notes, m.cfg.as_ref()));
            }
        }
        out
    }

    /// What a page needs of one Dex. `full` also gathers how it's reached (the Dex's own page); the cards of the
    /// front page don't need it.
    fn dex_model(&self, f: &Found, full: bool) -> Model {
        let key = Self::dex_key(&f.id);
        let ctx = &f.id.ctx;
        let allowed = self.login_allowed(&key);
        let s = self.served.get(&key);
        let trail: &[(i64, Value)] = s.map(|s| &s.trail[..]).unwrap_or(&[]);
        let load = judge::load(trail);
        let series = judge::series(trail);
        let data = s.and_then(|s| s.data.clone());
        // Its config: what the reader left of it.
        let cfg_key = Self::dex_cfg_key(&f.id);
        let (cfg, cfg_state) = match self.answer(&cfg_key) {
            Some(Ok(v)) => (Some(Config::from_value(v)), CfgState::Read),
            Some(Err(e)) => (None, CfgState::Failed(e.clone())),
            None => match &f.source {
                None => (None, CfgState::NoSource),
                Some(s) if s.holder == Holder::Secret => (None, if self.dex.read.contains(&cfg_key) { CfgState::Reading } else { CfgState::NeedsClick(s.clone()) }),
                Some(s) => (None, if allowed { CfgState::Reading } else { CfgState::NeedsLook(s.clone()) }),
            },
        };
        let reach = full.then(|| self.dex_reach(f));
        let hosts: Option<Vec<String>> = reach.as_ref().and_then(|r| r.ways.as_ref()).map(|w| w.iter().map(|x| x.1.host.clone()).collect());
        // Where its storage is: the services and pods it may name, when they're read.
        let storage = cfg.as_ref().map(|c| {
            let own = judge::service_of(&c.storage.host, &f.id.ns).map(|x| x.0).unwrap_or_default();
            let partial = self.some_namespaces(ctx) && own != f.id.ns;
            let services = if partial { None } else { self.refs(ctx, Kind::Services, "") };
            let pods = if partial { None } else { self.refs(ctx, Kind::Pods, "") };
            let own_kinds = (!self.crds.is_empty()).then(|| self.crd_index(OWN_KINDS[0].0).is_some());
            judge::storage_where(c, f.pods.len(), &f.id.ns, services.as_deref(), pods.as_deref(), self.pg_list(ctx, pg::CRD_CLUSTERS), own_kinds)
        });
        let input = judge::Input { f, cfg: cfg.as_ref(), data: data.as_ref(), load: load.as_ref(), storage: storage.as_ref(), hosts: hosts.as_deref(), allowed };
        let verdict = judge::verdict(&input);
        let notes = judge::notes(&input, false);
        let keys_changed = judge::keys_changed(trail);
        Model { f: f.clone(), allowed, error: s.and_then(|s| s.error.clone()), data, load, series, cfg, cfg_state, storage, notes, verdict, keys_changed, reach }
    }

    /// The services that send a Dex traffic, and the ingresses and routes to them.
    fn dex_reach(&self, f: &Found) -> Reach {
        let ctx = &f.id.ctx;
        let ns = &f.id.ns;
        let services = self.refs(ctx, Kind::Services, ns);
        let services_refused = services.is_none() && self.refused(ctx, Kind::Services);
        let mine: Option<Vec<(String, String, String)>> = services.as_ref().map(|l| {
            l.iter()
                .filter(|s| s["spec"]["selector"].as_object().map(|m| !m.is_empty()).unwrap_or(false) && podnet::selector_matches(&s["spec"]["selector"], &f.labels))
                .map(|s| {
                    let name = s["metadata"]["name"].as_str().unwrap_or("").to_string();
                    let ports = s["spec"]["ports"].as_array().into_iter().flatten().filter_map(|p| p["port"].as_u64().map(|x| x.to_string())).collect::<Vec<_>>();
                    (name.clone(), format!("{name}.{ns}.svc:{}", ports.first().cloned().unwrap_or_default()), ports.join(", "))
                })
                .collect()
        });
        let pod = self.refs(ctx, Kind::Pods, ns).and_then(|l| f.pods.first().and_then(|p| l.into_iter().find(|o| o["metadata"]["name"].as_str() == Some(p.name.as_str())).cloned()));
        let routes = self.answer(&format!("dex-routes|{ctx}|{ns}")).and_then(|r| r.as_ref().ok()).and_then(|v| podxray::unpack(&v.to_string())).map(|x| x.0).unwrap_or_default();
        let sel = Selected { ctx: ctx.clone(), kind: Kind::Pods, ns: ns.clone(), name: f.pods.first().map(|p| p.name.clone()).unwrap_or_default() };
        let ways = pod.and_then(|o| self.ways_in_with(&sel, &o, &routes));
        Reach { services: mine, services_refused, ways, ingresses_refused: self.refused(ctx, Kind::Ingresses), http_route: self.crd_index("httproutes.gateway.networking.k8s.io") }
    }

    /// What is asked of a Dex, from what is known of its ports.
    fn dex_ask(&self, f: &Found) -> Ask {
        let cfg = self.answer(&Self::dex_cfg_key(&f.id)).and_then(|r| r.as_ref().ok()).map(Config::from_value);
        let (telemetry, web) = ports(f, cfg.as_ref());
        let path = cfg.as_ref().map(|c| c.issuer_path()).unwrap_or_default();
        let kinds = cfg.as_ref().map(|c| c.storage.kind == "kubernetes").unwrap_or(false);
        Ask { f: f.clone(), telemetry, web: web.filter(|w| !w.1).map(|w| w.0), issuer_path: path, kinds }
    }

    /// Reads the config of a Dex, when the person has agreed (a ConfigMap) or clicked (a Secret).
    fn dex_ask_config(&mut self, f: &Found) {
        let Some(src) = f.source.clone() else { return };
        let key = Self::dex_cfg_key(&f.id);
        if !self.login_allowed(&Self::dex_key(&f.id)) || (src.holder == Holder::Secret && !self.dex.read.contains(&key)) {
            return;
        }
        let (ctx, ns) = (f.id.ctx.clone(), f.id.ns.clone());
        self.ask(&key, 3600, false, move |k| read_config(k, &ctx, &ns, &src));
    }

    /// Forgets what was read of a config (and the click for it).
    fn dex_forget_config(&mut self, id: &PgId) {
        let key = Self::dex_cfg_key(id);
        self.dex.read.remove(&key);
        self.powers.answers.remove(&key);
        self.powers.asked_at.remove(&key);
    }

    pub(super) fn refresh_dex(&mut self, force: bool) {
        if self.power_off("dex") || self.view != View::Dex {
            return;
        }
        self.sync_crds();
        let sel = self.dex.sel.clone().and_then(|id| self.dex_found(&id));
        // A picture asks nothing: made-up answers from a file, once.
        if self.screenshot.is_some() {
            let shown = match &sel {
                Some(f) => vec![f.clone()],
                None => self.dex_shown(),
            };
            self.dex_shot(&shown);
            return;
        }
        if let Some(f) = &sel {
            let (ctx, ns) = (f.id.ctx.clone(), f.id.ns.clone());
            let key = format!("dex-routes|{ctx}|{ns}");
            let openshift = !matches!(self.answer(&key), Some(Ok(v)) if v["known"] == false);
            let http = self.crd_index("httproutes.gateway.networking.k8s.io").is_some();
            if openshift || http {
                self.ask(&key, 60, force, move |k| {
                    let (list, known) = podxray::read_routes(k, &ctx, &ns, openshift, http);
                    Ok(podxray::pack(&list, known || !openshift))
                });
            }
            self.dex_ask_config(f);
            let a = self.dex_ask(f);
            self.serve(&Self::dex_key(&f.id), force, move |k| fetch(k, &a));
            return;
        }
        // The front page: every Dex the person allowed, a few at a time and not too often.
        for f in self.dex_shown().into_iter().take(FRONT_MAX) {
            let key = Self::dex_key(&f.id);
            if !self.login_allowed(&key) {
                continue;
            }
            self.dex_ask_config(&f);
            let busy = self.served.iter().filter(|(k, s)| k.starts_with("dex|") && s.loading).count();
            let recent = self.served.get(&key).map(|s| s.loading || s.fetched.map(|t| t.elapsed() < Duration::from_secs(30)).unwrap_or(false)).unwrap_or(false);
            if busy >= FRONT_BUSY || (recent && !force) {
                continue;
            }
            let a = self.dex_ask(&f);
            self.serve(&key, force, move |k| fetch(k, &a));
        }
    }

    /// For a picture: made-up answers from the file in KUBEDOG_SHOT_DEX, once per server. The file is
    /// `{"servers": {"<namespace>/<workload>": {"config": "<a made-up config file>", "trail": [answer, ...]}}}`, or one such
    /// object for the server that's open. The config goes through the same reader as a real one, and its presence
    /// stands for a click on a Secret.
    fn dex_shot(&mut self, shown: &[Found]) {
        let Ok(file) = std::env::var("KUBEDOG_SHOT_DEX") else { return };
        let Ok(text) = std::fs::read_to_string(file) else { return };
        let Ok(all) = serde_json::from_str::<Value>(&text) else { return };
        for f in shown {
            let key = Self::dex_key(&f.id);
            if self.served.contains_key(&key) {
                continue;
            }
            let mine = if all["servers"].is_object() { all["servers"].get(format!("{}/{}", f.id.ns, f.id.name)).or_else(|| all["servers"].get(&f.id.name)) } else { Some(&all) };
            let Some(mine) = mine else { continue };
            if let Some(Ok(v)) = mine["config"].as_str().map(config::read) {
                self.powers.answers.insert(Self::dex_cfg_key(&f.id), Some(Ok(v)));
            }
            let trail: Vec<Value> = match mine["trail"].as_array() {
                Some(t) => t.clone(),
                None => vec![mine.clone()],
            };
            self.served.entry(key.clone()).or_default();
            for v in &trail {
                self.on_served(&key, &Ok(v.to_string()));
            }
            // Fifteen seconds apart, the last one now.
            if let Some(s) = self.served.get_mut(&key) {
                let (now, n) = (kube::now_secs(), s.trail.len() as i64);
                for (i, t) in s.trail.iter_mut().enumerate() {
                    t.0 = now - (n - 1 - i as i64) * 15;
                }
            }
        }
    }

    pub(super) fn dex_ready(&self) -> bool {
        if !self.has_dex() {
            return false;
        }
        if std::env::var("KUBEDOG_SHOT_DEX").is_err() {
            return true;
        }
        let done = |f: &Found| {
            let key = Self::dex_key(&f.id);
            !self.login_allowed(&key) || self.served.get(&key).map(|s| s.fetched.is_some()).unwrap_or(false)
        };
        match &self.dex.sel {
            Some(id) => self.dex_found(id).map(|f| done(&f)).unwrap_or(true),
            None => self.dex_shown().iter().all(done),
        }
    }

    pub(super) fn dex_view(&mut self, ui: &mut Ui) {
        if let Some(id) = self.dex.sel.clone() {
            self.dex_page(ui, &id);
            return;
        }
        let models: Vec<Model> = self.dex_shown().iter().map(|f| self.dex_model(f, false)).collect();
        self.header(ui, true, Some(format!("{} Dex login servers", models.len())), true);
        ui.add_space(8.0);
        let why = if models.is_empty() { Some(self.active.iter().filter(|c| self.ctx_shown(c)).find_map(|c| self.missing(c, Kind::Pods)).unwrap_or_else(|| if self.crd_index(OWN_KINDS[0].0).is_some() { "No pod runs Dex in the namespaces that are shown, though the cluster has Dex's own kinds (dex.coreos.com).".into() } else { "No pod runs Dex, in the namespaces that are shown.".into() })) } else { None };
        let multi = self.active.len() > 1;
        let mut open = None;
        egui::ScrollArea::vertical().id_salt("dex-front").auto_shrink([false, false]).show(ui, |ui| {
            match &why {
                Some(why) => {
                    ui.label(RichText::new(why).color(TEXT_SUBTLE()));
                }
                None => open = view::front(ui, &models, multi),
            }
            ui.add_space(16.0);
        });
        if open.is_some() {
            self.dex.sel = open;
            self.refresh_current(false);
        }
    }

    fn dex_page(&mut self, ui: &mut Ui, id: &PgId) {
        if self.super_back(ui, id, "Dex") {
            self.dex.sel = None;
            return;
        }
        let Some(f) = self.dex_found(id) else {
            ui.label(RichText::new("Its pods aren't there any more, or aren't read yet.").color(TEXT_SUBTLE()));
            return;
        };
        let key = Self::dex_key(id);
        let cfg_key = Self::dex_cfg_key(id);
        let m = self.dex_model(&f, true);
        let mut acts = view::Acts::default();
        let mut area = egui::ScrollArea::vertical().id_salt("dex-page").auto_shrink([false, false]);
        if self.screenshot.is_some() {
            if let Some(y) = std::env::var("KUBEDOG_SHOT_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
                area = area.vertical_scroll_offset(y);
            }
        }
        view::top(ui, &m, &mut acts);
        if acts.forget {
            self.allow_login(&key, false);
            self.dex_forget_config(id);
            return;
        }
        ui.add_space(6.0);
        area.show(ui, |ui| {
            if !m.allowed {
                self.login_card(ui, &key, &id.name, "Kubedog asks its ready pods for their health and metrics (how much it's used), asks one of them for its discovery document and public signing keys, reads the last lines of the log of pods that aren't ready, for known error messages (with names, addresses and tokens taken out), and reads its config file, with every secret in it left out as it's read. Nobody is logged in with Dex, and no token is asked for.", false);
            }
            view::body(ui, &m, &mut acts);
            ui.add_space(16.0);
        });
        if acts.read_secret {
            self.dex.read.insert(cfg_key.clone());
            self.dex_ask_config(&f);
        }
        if acts.read_again {
            self.powers.asked_at.remove(&cfg_key);
            self.dex_ask_config(&f);
        }
        if acts.forget_config {
            self.dex_forget_config(id);
        }
        let sel = Selected { ctx: id.ctx.clone(), kind: Kind::Pods, ns: id.ns.clone(), name: f.pods.first().map(|p| p.name.clone()).unwrap_or_default() };
        if let Some(go) = acts.go.take() {
            self.follow(go, &sel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pod(name: &str, owner: &str, container: Value, status: Value, volumes: Value) -> Value {
        json!({
            "metadata": { "name": name, "namespace": "auth", "ownerReferences": [{ "kind": "ReplicaSet", "name": owner }], "labels": { "app.kubernetes.io/name": "dex" } },
            "spec": { "nodeName": "node-1", "containers": [container], "volumes": volumes },
            "status": status,
        })
    }

    fn ready() -> Value {
        json!({ "phase": "Running", "conditions": [{ "type": "Ready", "status": "True" }], "containerStatuses": [{ "name": "dex", "ready": true, "restartCount": 0 }] })
    }

    /// What the Helm chart makes: the config is a Secret mounted at /etc/dex.
    fn helm() -> (Value, Value) {
        let c = json!({
            "name": "dex", "image": "ghcr.io/dexidp/dex:v2.41.1",
            "args": ["dex", "serve", "--web-http-addr", "0.0.0.0:5556", "--telemetry-addr", "0.0.0.0:5558", "/etc/dex/config.yaml"],
            "ports": [{ "name": "http", "containerPort": 5556 }, { "name": "telemetry", "containerPort": 5558 }],
            "volumeMounts": [{ "name": "config", "mountPath": "/etc/dex" }],
            "env": [{ "name": "GITHUB_CLIENT_SECRET", "valueFrom": { "secretKeyRef": { "name": "dex-github", "key": "secret" } } }, { "name": "LDAP_BIND_PW", "value": "made-up-bind-password" }, { "name": "POD_IP", "valueFrom": { "fieldRef": { "fieldPath": "status.podIP" } } }],
            "envFrom": [{ "secretRef": { "name": "dex-more" } }],
        });
        let vols = json!([{ "name": "config", "secret": { "secretName": "dex" } }]);
        (c, vols)
    }

    #[test]
    fn finds_them() {
        let (c, vols) = helm();
        let by_command = json!({ "name": "dex", "image": "registry.example.com/mirror/login:1", "command": ["/usr/local/bin/dex", "serve", "/etc/dex/cfg/config.yml"], "volumeMounts": [{ "name": "cfg", "mountPath": "/etc/dex/cfg" }] });
        let bare = json!({ "name": "dex", "image": "registry.example.com/mirror/dex:v2", "args": ["serve", "/etc/dex/config.yaml"] });
        let auth = json!({ "name": "auth", "image": "ghcr.io/mintel/dex-k8s-authenticator:v1", "args": ["--config", "/app/config.yaml"] });
        let bitnami = json!({ "name": "dex", "image": "docker.io/bitnami/dex:2.41" });
        let other = json!({ "name": "web", "image": "example.com/web:1", "args": ["serve"] });
        let pods = vec![
            pod("dex-7d9f-a", "dex-7d9f", c.clone(), ready(), vols.clone()),
            pod("dex-7d9f-b", "dex-7d9f", c, json!({ "phase": "Pending", "conditions": [{ "type": "PodScheduled", "status": "False" }] }), vols),
            pod("login-1-x", "login-1", by_command, ready(), json!([{ "name": "cfg", "configMap": { "name": "login-config", "items": [{ "key": "settings", "path": "config.yml" }] } }])),
            pod("bare-1-x", "bare-1", bare, ready(), json!([])),
            pod("auth-1-x", "auth-1", auth, ready(), json!([])),
            pod("bn-1-x", "bn-1", bitnami, ready(), json!([])),
            pod("web-1-x", "web-1", other, ready(), json!([])),
        ];
        let f = find("c", &pods);
        assert_eq!(f.iter().map(|x| x.id.name.as_str()).collect::<Vec<_>>(), vec!["bare", "bn", "dex", "login"]);
        let dex = &f[2];
        assert_eq!((dex.pods.len(), dex.web_port, dex.telemetry_port, dex.web_flag, dex.web_tls), (2, 5556, Some(5558), true, false));
        assert_eq!(dex.pods[1].state, "Unschedulable");
        assert_eq!(dex.source, Some(Source { holder: Holder::Secret, name: "dex".into(), key: "config.yaml".into() }));
        // A config map with a key that isn't the file's name.
        assert_eq!(f[3].source, Some(Source { holder: Holder::ConfigMap, name: "login-config".into(), key: "settings".into() }));
        assert_eq!(f[0].source, None, "a file from the image");
        assert_eq!((f[0].web_port, f[0].telemetry_port), (5556, None));
        // The environment: names and where they come from. A value written in the pod is never kept.
        assert_eq!(dex.env.iter().map(|e| e.0.as_str()).collect::<Vec<_>>(), vec!["GITHUB_CLIENT_SECRET", "LDAP_BIND_PW", "POD_IP"]);
        assert_eq!(dex.env[0].1, "secret dex-github");
        assert_eq!(dex.env[1].1, "a setting of the pod");
        assert_eq!(dex.env_from, vec!["secret dex-more".to_string()]);
        let shown = format!("{dex:?}");
        assert!(!shown.contains("made-up-bind-password"), "no value of the environment is kept: {shown}");
    }

    #[test]
    fn the_file_a_config_comes_from() {
        let mount = |p: &str, vols: Value, extra: Value| {
            let mut c = json!({ "name": "dex", "image": "ghcr.io/dexidp/dex:v2", "args": ["dex", "serve", p], "volumeMounts": [{ "name": "v", "mountPath": "/etc/dex" }] });
            if let Some(m) = extra.as_object() {
                for (k, v) in m {
                    c["volumeMounts"][0][k] = v.clone();
                }
            }
            source_of(&pod("dex-1-a", "dex-1", c.clone(), ready(), vols), &c)
        };
        let cm = |items: Value| json!([{ "name": "v", "configMap": { "name": "dex-config", "items": items } }]);
        // The file of the volume, as the key.
        assert_eq!(mount("/etc/dex/config.yaml", cm(json!(null)), json!({})).map(|s| s.key), Some("config.yaml".into()));
        // A file of its own over the path, its key given by subPath.
        assert_eq!(mount("/etc/dex/config.yaml", cm(json!(null)), json!({ "mountPath": "/etc/dex/config.yaml", "subPath": "dex.yaml" })).map(|s| s.key), Some("dex.yaml".into()));
        // An item that maps another key to the path.
        assert_eq!(mount("/etc/dex/config.yaml", cm(json!([{ "key": "main", "path": "config.yaml" }])), json!({})).map(|s| s.key), Some("main".into()));
        assert_eq!(mount("/etc/dex/other.yaml", cm(json!([{ "key": "main", "path": "config.yaml" }])), json!({})), None, "not among the items");
        // Not a config map or a secret (a volume of the node, or the image's own): nothing to read.
        assert_eq!(mount("/etc/dex/config.yaml", json!([{ "name": "v", "emptyDir": {} }]), json!({})), None);
        assert_eq!(mount("/other/config.yaml", cm(json!(null)), json!({})), None, "no volume over that path");
        // A name that Kubernetes wouldn't allow isn't asked for.
        let bad = json!([{ "name": "v", "secret": { "secretName": "x;y" } }]);
        assert_eq!(mount("/etc/dex/config.yaml", bad, json!({})), None);
    }

    #[test]
    fn a_secret_is_read_by_one_key_only() {
        let s = Source { holder: Holder::Secret, name: "dex".into(), key: "config.yaml".into() };
        let a = config_args("shop", "auth", &s).unwrap();
        assert_eq!(&a[..9], ["--context", "shop", "-n", "auth", "get", "secret", "dex", "-o", "jsonpath={.data.config\\.yaml}"]);
        // Never the whole secret, never as JSON or YAML, never another key.
        for x in &a {
            assert!(!x.contains("-o json") && !x.contains("yaml") || x == "jsonpath={.data.config\\.yaml}", "{x}");
        }
        assert!(!a.iter().any(|x| x == "json" || x == "yaml" || x == "describe" || x == "--all-namespaces"));
        let cm = config_args("shop", "auth", &Source { holder: Holder::ConfigMap, ..s.clone() }).unwrap();
        assert_eq!(cm[5], "configmap");
        // What can't be a name or a key is refused, so nothing can be added to the arguments.
        for (ns, name, key) in [("auth", "dex'; x", "config.yaml"), ("auth", "dex", "a'] b['c"), ("a b", "dex", "config.yaml"), ("auth", "-dex", "config.yaml"), ("auth", "", "config.yaml"), ("auth", "dex", "")] {
            assert!(config_args("shop", ns, &Source { holder: Holder::Secret, name: name.into(), key: key.into() }).is_none(), "{ns} {name} {key}");
        }
    }

    #[test]
    fn the_config_has_no_secret_when_it_leaves_the_reader() {
        // What a Secret hands over: the whole file, decoded. Only the summary comes out.
        let file = "issuer: https://login.example.com/dex\nstorage:\n  type: postgres\n  config:\n    host: db.example.com\n    user: dex\n    password: made-up-db-password\nstaticClients:\n- id: grafana\n  secret: made-up-client-secret\n  redirectURIs: ['https://grafana.example.com/login']\nconnectors:\n- type: ldap\n  id: ldap\n  config:\n    host: ldap.example.com:636\n    bindDN: cn=svc,dc=example,dc=com\n    bindPW: made-up-bind-pw\nstaticPasswords:\n- email: jane@example.com\n  hash: \"$2a$10$madeUpHashMadeUpHashMadeUpHashMadeUpHashMadeUpHashMad\"\n";
        let v = config::read(file).unwrap();
        let cfg = Config::from_value(&v);
        let kept = format!("{v}{cfg:?}");
        for s in ["made-up-db-password", "made-up-client-secret", "made-up-bind-pw", "madeUpHash", "jane@example.com"] {
            assert!(!kept.contains(s), "{s} kept: {kept}");
        }
        assert_eq!((cfg.issuer.as_str(), cfg.storage.kind.as_str(), cfg.connectors.len(), cfg.clients.len(), cfg.static_passwords), ("https://login.example.com/dex", "postgres", 1, 1, 1));
    }

    #[test]
    fn metrics_of_the_web_server() {
        let m = silo::metrics(
            "# HELP http_requests_total Count\nhttp_requests_total{code=\"200\",handler=\"/token\",method=\"post\"} 90\nhttp_requests_total{code=\"400\",handler=\"/token\",method=\"post\"} 10\nhttp_requests_total{code=\"302\",handler=\"/callback\",method=\"get\"} 30\nhttp_requests_total{code=\"500\",handler=\"/callback\",method=\"get\"} 2\nhttp_requests_total{code=\"200\",handler=\"/healthz\",method=\"get\"} 5000\nhttp_requests_total{code=\"200\",handler=\"/metrics\",method=\"get\"} 100\nhttp_request_duration_seconds_bucket{handler=\"/token\",le=\"0.1\"} 80\nhttp_request_duration_seconds_bucket{handler=\"/token\",le=\"+Inf\"} 100\nhttp_request_duration_seconds_bucket{handler=\"/healthz\",le=\"0.1\"} 5000\nhttp_request_duration_seconds_bucket{handler=\"/healthz\",le=\"+Inf\"} 5000\n",
        );
        let v = digest(&[("a", m.clone()), ("b", m)]);
        // Health and metrics aren't requests to sign in.
        assert_eq!((v["requests"].as_f64(), v["e4"].as_f64(), v["e5"].as_f64()), (Some(264.0), Some(20.0), Some(4.0)));
        assert_eq!((v["tokens"].as_f64(), v["signins"].as_f64()), (Some(180.0), Some(60.0)));
        assert_eq!(v["handlers"][0]["h"], "/token");
        assert_eq!(v["handlers"][0]["n"].as_f64(), Some(200.0));
        assert_eq!(v["handlers"].as_array().map(|a| a.len()), Some(2));
        let b = judge::edges(&v["duration"]);
        assert_eq!(b.len(), 2);
        assert_eq!((b[0].1, b[1].1), (160.0, 200.0), "the health handler's buckets aren't in it");
        // Not given: not known, not zero.
        let none = digest(&[("a", silo::metrics("go_goroutines 7\n"))]);
        assert_eq!((none["requests"].clone(), none["duration"].clone()), (Value::Null, Value::Null));
        // A name with dex_ in front is read too.
        let prefixed = digest(&[("a", silo::metrics("dex_http_requests_total{code=\"200\",handler=\"/auth\"} 3\n"))]);
        assert_eq!(prefixed["requests"].as_f64(), Some(3.0));
    }

    #[test]
    fn ports_by_argument_then_by_config() {
        let (c, vols) = helm();
        let f = find("c", &[pod("dex-1-a", "dex-1", c, ready(), vols)]).remove(0);
        let cfg = Config::from_value(&config::read("web:\n  http: 0.0.0.0:8080\ntelemetry:\n  http: 0.0.0.0:9000\n").unwrap());
        assert_eq!(ports(&f, Some(&cfg)), (Some(5558), Some((5556, false))), "the arguments win");
        let bare = find("c", &[pod("dex-1-a", "dex-1", json!({ "name": "dex", "image": "ghcr.io/dexidp/dex:v2", "args": ["dex", "serve", "/etc/dex/config.yaml"] }), ready(), json!([]))]).remove(0);
        assert_eq!(ports(&bare, Some(&cfg)), (Some(9000), Some((8080, false))));
        assert_eq!(ports(&bare, None), (None, Some((5556, false))), "no telemetry known: nothing is asked of it");
    }

    #[test]
    fn what_the_ai_gets() {
        let (c, vols) = helm();
        let f = find("c", &[pod("dex-1-a", "dex-1", c, ready(), vols)]).remove(0);
        let cfg = Config::from_value(&config::read("issuer: https://login.example.com/dex\nstorage:\n  type: memory\nconnectors:\n- type: ldap\n  id: corp-directory\n  config:\n    host: ldap.example.com:389\n    insecureNoSSL: true\n    bindPW: made-up-bind-pw\n").unwrap());
        let st = judge::storage_where(&cfg, 1, "auth", None, None, &[], None);
        let input = judge::Input { f: &f, cfg: Some(&cfg), data: None, load: None, storage: Some(&st), hosts: None, allowed: false };
        let notes = judge::notes(&input, false);
        let facts = facts_of(&f, "To look at", &notes, Some(&cfg));
        let all: String = facts.iter().map(|x| x.1.clone()).collect::<Vec<_>>().join("\n");
        assert!(all.contains("1 of 1 pods ready") && all.contains("keeps its state in Memory"), "{all}");
        // What the person named or wrote is a value; nothing else is.
        assert!(facts.iter().any(|x| x.0 && x.1.contains("login.example.com")) && facts.iter().any(|x| x.0 && x.1.contains("LDAP")));
        assert!(facts.iter().filter(|x| !x.0).all(|x| !x.1.contains("login.example.com") && !x.1.contains("corp-directory") && !x.1.contains("ldap.example.com")), "{facts:?}");
        for s in ["made-up-bind-pw", "corp-directory", "GITHUB_CLIENT_SECRET", "made-up-bind-password"] {
            assert!(!all.contains(s), "{s} given: {all}");
        }
    }

    #[test]
    fn off_reads_nothing() {
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        a.prefs.powers.insert("dex".into(), "off".into());
        assert!(a.dex_kinds().is_empty());
        a.view = View::Dex;
        a.refresh_dex(true);
        assert!(a.served.is_empty() && a.powers.answers.is_empty() && a.powers.asked_at.is_empty(), "nothing was asked");
        a.prefs.powers.insert("dex".into(), "on".into());
        assert_eq!(a.dex_kinds(), vec![Kind::Pods, Kind::Services, Kind::Ingresses]);
    }
}
