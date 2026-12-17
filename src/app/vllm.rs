//! vLLM (a server for large language models, run as pods): which models run where, whether they're ready, how
//! busy they are, and why one doesn't come up. Found by its image or its `vllm serve` command; health and metrics
//! are asked of its pods only after the person agrees, without a login. Prompts, answers and keys are never read.
//!
//! This file finds the servers, asks them, and gathers what a page needs. `judge` decides (verdicts, log rules,
//! what the arguments mean, the figures), `view` draws.

use super::pg::{Check, PgId};
use super::*;

mod judge;
mod view;

use judge::{Link, Load, NodeGpu, Series, Verdict};

/// How many answers are kept for the charts (one every 15 seconds or so).
pub(super) const TRAIL: usize = 180;

/// What a model server may be run by or led to by, when the cluster has the kinds: read-only, for the notice only.
const AROUND: [&str; 6] = [
    "inferenceservices.serving.kserve.io",
    "llminferenceservices.serving.kserve.io",
    "servingruntimes.serving.kserve.io",
    "clusterservingruntimes.serving.kserve.io",
    "inferencepools.inference.networking.k8s.io",
    "inferencepools.inference.networking.x-k8s.io",
];

/// Servers asked at once on the front page, and at most this many are looked after there.
const FRONT_BUSY: usize = 3;
const FRONT_MAX: usize = 12;

/// One pod of a model server.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Pod {
    name: String,
    node: String,
    ready: bool,
    restarts: i64,
    /// Why it isn't ready, in Kubernetes' own word ("Pending", "CrashLoopBackOff", "OOMKilled"…).
    state: String,
    gpus: f64,
    /// The container that runs vLLM (for its log).
    container: String,
    /// When it was made (seconds), when known.
    made: Option<i64>,
}

/// One model server found among the pods: the pods of one workload.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Found {
    pub(super) id: PgId,
    /// The model it serves, as its arguments say (the name clients use when it's renamed); empty when they don't.
    pub(super) model: String,
    /// What the weights are called, when the model is served under another name.
    served: String,
    pods: Vec<Pod>,
    port: u16,
    /// Arguments that decide how it runs, as written: (the argument's name, value). Never a key.
    settings: Vec<(&'static str, String)>,
    /// GPUs one pod asks for, and of which kind.
    gpus: f64,
    gpu_kind: String,
    /// It asks for a key on its API (the key itself is never read).
    key: bool,
    /// Where its Hugging Face token comes from, in words; never the token.
    token: Option<String>,
    /// Seconds a starting pod has before its probe has it restarted, and which probe that is.
    patience: Option<(i64, &'static str)>,
    /// The image of its container (its tag is the version).
    image: String,
    /// The labels of its first pod, to see what leads to it.
    labels: Value,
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

/// The same, by any of its names (`--tensor-parallel-size`, `-tp`).
fn flag_any(w: &[String], names: &[&str]) -> Option<String> {
    names.iter().find_map(|n| flag(w, n))
}

/// The container that runs vLLM: by its image's name (`vllm-openai`, `vllm-cpu`…), or, for an image kept under
/// another name, by its command (`vllm serve`, or the API server's module). A router in front of them isn't one.
fn server(p: &Value) -> Option<&Value> {
    p["spec"]["containers"].as_array().into_iter().flatten().find(|c| {
        let w = words(c);
        let serves = w.windows(2).any(|x| x[0].rsplit('/').next() == Some("vllm") && x[1] == "serve") || w.iter().any(|x| x == "vllm.entrypoints.openai.api_server");
        let img = c["image"].as_str().unwrap_or("").split('@').next().unwrap_or("");
        let repo = img.rsplit_once(':').filter(|x| !x.1.contains('/')).map(|x| x.0).unwrap_or(img);
        let name = repo.rsplit('/').next().unwrap_or("");
        serves || (name == "vllm" || name.starts_with("vllm-")) && !name.contains("router") && !name.contains("operator")
    })
}

/// The model's name: the name it's served under, else `--model`, else what follows `serve`.
fn model_of(w: &[String]) -> String {
    flag(w, "--served-model-name").or_else(|| weights_of(w)).unwrap_or_default()
}

/// What the weights are called: `--model`, else what follows `serve`.
fn weights_of(w: &[String]) -> Option<String> {
    flag(w, "--model").or_else(|| w.iter().position(|x| x == "serve").and_then(|i| w.get(i + 1)).filter(|x| !x.starts_with('-')).cloned())
}

/// Seconds a container has from its start before a probe has it restarted.
fn patience(c: &Value) -> Option<(i64, &'static str)> {
    let of = |p: &Value| p.is_object().then(|| p["initialDelaySeconds"].as_i64().unwrap_or(0) + p["failureThreshold"].as_i64().unwrap_or(3) * p["periodSeconds"].as_i64().unwrap_or(10));
    of(&c["startupProbe"]).map(|s| (s, "startup")).or_else(|| of(&c["livenessProbe"]).map(|s| (s, "liveness")))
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
            // What ended the run before says more than "CrashLoopBackOff".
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
        gpus: opinfra::gpus(&c["resources"]["limits"]).iter().map(|x| x.1).sum(),
        container: cname.into(),
        made: p["metadata"]["creationTimestamp"].as_str().and_then(kube::parse_time),
    }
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
                let kinds = opinfra::gpus(&c["resources"]["limits"]);
                let env = |n: &str| c["env"].as_array().into_iter().flatten().find(|e| e["name"] == n);
                let token = ["HF_TOKEN", "HUGGING_FACE_HUB_TOKEN"].iter().find_map(|n| env(n)).map(|e| match e["valueFrom"]["secretKeyRef"]["name"].as_str() {
                    Some(s) => format!("secret {s}"),
                    None => "the pod's own settings".to_string(),
                });
                let model = model_of(&w);
                out.push(Found {
                    id,
                    served: weights_of(&w).filter(|x| *x != model).unwrap_or_default(),
                    model,
                    port: flag(&w, "--port").and_then(|p| p.parse().ok()).unwrap_or(8000),
                    settings: judge::settings_of(&w),
                    gpus: pod.gpus,
                    gpu_kind: kinds.first().map(|k| k.0.clone()).unwrap_or_default(),
                    key: w.iter().any(|x| x == "--api-key" || x.starts_with("--api-key=")) || env("VLLM_API_KEY").is_some(),
                    token,
                    patience: patience(c),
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

/// What's kept of the metrics of its pods, added up. Names with and without `_total`, and the older name of the
/// cache gauge, are all read; what a version doesn't give stays out ("not known"). Histograms keep their buckets
/// (the last edge written as a huge number: JSON has no infinity), so later readings can be taken apart.
fn digest(per_pod: &[(&str, Vec<silo::Metric>)]) -> Value {
    let all = || per_pod.iter().flat_map(|p| p.1.iter());
    let named = |m: &silo::Metric, n: &str| m.0 == format!("vllm:{n}") || m.0 == format!("vllm:{n}_total");
    let sum_of = |ms: &mut dyn Iterator<Item = &silo::Metric>, n: &str| -> Option<f64> {
        let v: Vec<f64> = ms.filter(|m| named(m, n)).map(|m| m.2).collect();
        (!v.is_empty()).then(|| v.iter().sum())
    };
    let sum = |n: &str| sum_of(&mut all(), n);
    let first = |names: &[&str]| names.iter().find_map(|n| sum(n));
    let gauge = |ms: &[silo::Metric], names: &[&str]| ms.iter().filter(|m| names.iter().any(|n| m.0 == format!("vllm:{n}"))).map(|m| m.2).fold(None, |a: Option<f64>, x| Some(a.map_or(x, |a| a.max(x))));
    let kv_names = ["kv_cache_usage_perc", "gpu_cache_usage_perc"];
    let kv = per_pod.iter().filter_map(|p| gauge(&p.1, &kv_names)).fold(None, |a: Option<f64>, x| Some(a.map_or(x, |a| a.max(x))));
    let hist = |names: &[&str]| -> Value {
        for n in names {
            let mut by: Vec<(f64, f64)> = vec![];
            for m in all().filter(|m| m.0 == format!("vllm:{n}_bucket")) {
                let le = match silo::label(m, "le") {
                    "+Inf" => f64::INFINITY,
                    x => match x.parse::<f64>() {
                        Ok(v) => v,
                        Err(_) => continue,
                    },
                };
                match by.iter_mut().find(|b| b.0 == le) {
                    Some(b) => b.1 += m.2,
                    None => by.push((le, m.2)),
                }
            }
            if by.is_empty() {
                continue;
            }
            by.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
            let q = judge::quants(&by);
            let b: Vec<Value> = by.iter().map(|(le, n)| serde_json::json!([if le.is_infinite() { f64::MAX } else { *le }, n])).collect();
            return serde_json::json!({ "p50": q.p50, "p95": q.p95, "p99": q.p99, "b": b });
        }
        Value::Null
    };
    let mut models: Vec<&str> = all().map(|m| silo::label(m, "model_name")).filter(|x| !x.is_empty()).collect();
    models.sort();
    models.dedup();
    // The cache's size in tokens: blocks times the tokens in a block, of the biggest pod.
    let kv_tokens = all().filter(|m| m.0 == "vllm:cache_config_info").filter_map(|m| Some(silo::label(m, "num_gpu_blocks").parse::<f64>().ok()? * silo::label(m, "block_size").parse::<f64>().ok()?)).fold(None, |a: Option<f64>, x| Some(a.map_or(x, |a| a.max(x))));
    let pods: Vec<Value> = per_pod
        .iter()
        .map(|(name, ms)| {
            let one = |n: &str| sum_of(&mut ms.iter(), n);
            serde_json::json!({ "name": name, "running": one("num_requests_running"), "waiting": one("num_requests_waiting"), "kv": gauge(ms, &kv_names) })
        })
        .collect();
    serde_json::json!({
        "running": sum("num_requests_running"), "waiting": sum("num_requests_waiting"), "kv": kv, "kv_tokens": kv_tokens,
        "generated": sum("generation_tokens"), "prompted": sum("prompt_tokens"),
        "preemptions": sum("num_preemptions"), "answered": sum("request_success"),
        "prefix_hits": first(&["prefix_cache_hits", "gpu_prefix_cache_hits"]), "prefix_queries": first(&["prefix_cache_queries", "gpu_prefix_cache_queries"]),
        "prefix_rate": gauge(&all().cloned().collect::<Vec<_>>(), &["gpu_prefix_cache_hit_rate"]),
        "first_token": hist(&["time_to_first_token_seconds"]), "whole": hist(&["e2e_request_latency_seconds"]),
        "token": hist(&["inter_token_latency_seconds", "time_per_output_token_seconds"]), "queue": hist(&["request_queue_time_seconds"]),
        "models": models, "pods": pods,
    })
}

/// Pods whose log is worth reading: started, and not ready (a pod that waits for a node or an image has none).
fn log_worthy(p: &Pod) -> bool {
    !p.ready && !p.node.is_empty() && !matches!(p.state.as_str(), "Unschedulable" | "Pending" | "ContainerCreating" | "PodInitializing" | "ImagePullBackOff" | "ErrImagePull" | "CreateContainerConfigError" | "InvalidImageName")
}

/// Asks its ready pods for health and metrics (six at most), and reads the last lines of the log of pods that
/// aren't ready (two at most), for the fixed rules and for how far loading has come. Nothing else of a log is kept.
fn fetch(k: &Kubectl, f: &Found) -> Result<String, String> {
    let id = &f.id;
    let up: Vec<&Pod> = f.pods.iter().filter(|p| p.ready).collect();
    let asked: Vec<&&Pod> = up.iter().take(6).collect();
    let answers: Vec<Result<(u16, Option<Vec<silo::Metric>>, u16), String>> = std::thread::scope(|sc| {
        let hs: Vec<_> = asked
            .iter()
            .map(|p| {
                sc.spawn(move || {
                    let t = login::tunnel(k, &id.ctx, &id.ns, &format!("pod/{}", p.name), f.port)?;
                    let g = login::get(&login::Auth::None, &format!("http://{}:{}", p.name, f.port), &t, &["/health".to_string(), "/metrics".to_string()], None)?;
                    let code = |i: usize| g.get(i).map(|x| x.0).unwrap_or(0);
                    Ok((code(0), g.get(1).filter(|x| x.0 == 200).map(|x| silo::metrics(&x.1)), code(1)))
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("failed".into()))).collect()
    });
    let mut errors: Vec<String> = vec![];
    let mut metrics: Vec<(&str, Vec<silo::Metric>)> = vec![];
    // Of the pods that answered at all: how many said they're well, and how many said so or not (a refusal says neither).
    let (mut healthy, mut said, mut refused) = (0, 0, None);
    for (p, a) in asked.iter().zip(answers) {
        match a {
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
    let (mut found, mut progress): (Vec<Value>, Vec<Value>) = (vec![], vec![]);
    for p in f.pods.iter().filter(|p| log_worthy(p)).take(2) {
        let args = |previous: bool| {
            let mut a: Vec<String> = ["--context", &id.ctx, "-n", &id.ns, "logs", &p.name, "-c", &p.container, "--tail=300"].iter().map(|s| s.to_string()).collect();
            if previous {
                a.push("--previous".into());
            }
            a
        };
        // The run that failed: the one before, when the container has started again; how far this run has come.
        let before = (p.restarts > 0 || p.state == "CrashLoopBackOff").then(|| k.run_for(&args(true), Duration::from_secs(15)).ok().filter(|t| !t.trim().is_empty())).flatten();
        let now = k.run_for(&args(false), Duration::from_secs(15)).ok();
        if before.is_none() && now.is_none() {
            errors.push(format!("{}: its log couldn't be read", p.name));
        }
        if let Some(t) = before.as_ref().or(now.as_ref()) {
            found.extend(judge::log_findings(&p.name, t));
        }
        if let Some(pr) = now.as_deref().and_then(|t| judge::log_progress(&p.name, t)) {
            progress.push(pr);
        }
    }
    out["asked"] = said.into();
    out["unasked"] = up.len().saturating_sub(asked.len()).into();
    out["healthy"] = healthy.into();
    out["got"] = metrics.len().into();
    out["refused"] = refused.into();
    out["errors"] = errors.into();
    out["found"] = found.into();
    out["progress"] = progress.into();
    Ok(out.to_string())
}

/// For the charts of the older kind: tokens written and read so far.
pub(super) fn reading(v: &Value) -> (f64, f64) {
    (v["generated"].as_f64().unwrap_or(0.0), v["prompted"].as_f64().unwrap_or(0.0))
}

/// Look it over, worst first: from how its pods are set up and are, and (when asked) what they answered. The log's
/// findings are left out when the page shows them on their own (`log`).
fn checks(f: &Found, v: Option<&Value>, log: bool) -> Vec<Check> {
    let mut out: Vec<Check> = vec![];
    let mut add = |tone: Tone, title: &str, detail: String| out.push(Check { tone, title: title.into(), detail });
    let (up, all) = (f.pods.iter().filter(|p| p.ready).count(), f.pods.len());
    add(if up >= all { Tone::Success } else if up == 0 { Tone::Danger } else { Tone::Warning }, "Pods", format!("{up} of {all} ready"));
    let stuck = |s: &str| f.pods.iter().filter(|p| p.state == s).count();
    let n = stuck("Unschedulable");
    if n > 0 {
        let what = if f.gpus > 0.0 { format!("each asks for {:.0} GPU ({}): no node has that many free, or its taint isn't tolerated. See the pod's Scheduling tab.", f.gpus, f.gpu_kind) } else { "no node takes them. See the pod's Scheduling tab.".to_string() };
        add(Tone::Danger, &format!("{} can't be placed on a node", face::many(n as i64, "pod")), what);
    }
    if stuck("OOMKilled") > 0 {
        add(Tone::Danger, "Killed for using too much memory", "The node's memory (RAM), not the GPU's: the container's memory limit is too low for loading this model.".into());
    }
    let pulling = stuck("ImagePullBackOff") + stuck("ErrImagePull");
    if pulling > 0 {
        add(Tone::Danger, "Its image can't be pulled", "See the pod's Events.".into());
    }
    let setting = |name: &str| f.settings.iter().find(|s| s.0 == name).and_then(|s| s.1.parse::<f64>().ok());
    if let Some(tp) = setting("--tensor-parallel-size") {
        let pp = setting("--pipeline-parallel-size").unwrap_or(1.0);
        if tp * pp > f.gpus && f.gpus > 0.0 {
            add(Tone::Danger, "Spread over more GPUs than it has", format!("--tensor-parallel-size is {tp:.0}{}, and a pod asks for {:.0} GPU. It won't start like this.", if pp > 1.0 { format!(" with --pipeline-parallel-size {pp:.0}") } else { String::new() }, f.gpus));
        }
    }
    let restarting = f.pods.iter().any(|p| !p.ready && p.restarts > 0);
    if let (true, Some((s, probe))) = (restarting, f.patience) {
        if s < 600 {
            add(Tone::Warning, "It may be restarted while the model still loads", format!("Its {probe} probe gives a pod {s} s from its start. Loading a large model often takes longer; a startup probe with more time is the usual way."));
        }
    }
    if f.image.ends_with(":latest") || (!f.image.is_empty() && !f.image.contains(':') && !f.image.contains('@')) {
        add(Tone::Muted, "Its image isn't pinned", "The tag is latest (or none): a restart may bring a newer vLLM with other defaults. Name a version.".into());
    }
    if let Some(v) = v {
        if log {
            for x in v["found"].as_array().into_iter().flatten() {
                let (title, what) = judge::rule_words(x["rule"].as_str().unwrap_or(""));
                add(Tone::Danger, title, format!("{what} In the log of {}: {}", x["pod"].as_str().unwrap_or(""), x["line"].as_str().unwrap_or("")));
            }
        }
        let (asked, healthy) = (v["asked"].as_u64().unwrap_or(0), v["healthy"].as_u64().unwrap_or(0));
        if asked > 0 {
            add(if healthy >= asked { Tone::Success } else { Tone::Danger }, "Health", if healthy >= asked { "every ready pod answers /health".to_string() } else { format!("{} of {asked} ready pods don't answer /health: the engine inside may have stopped", asked - healthy) });
        }
        if let (0, Some(code)) = (v["got"].as_u64().unwrap_or(0), v["refused"].as_u64()) {
            add(Tone::Muted, "How busy it is isn't known", format!("its metrics answered {code}"));
        }
        let n = |k: &str| v[k].as_f64();
        if let Some(w) = n("waiting").filter(|w| *w >= 1.0) {
            add(Tone::Warning, "Requests are waiting", format!("{w:.0} wait while {:.0} run: it gets more than it can take. More replicas, or a higher --max-num-seqs if the GPU has room.", n("running").unwrap_or(0.0)));
        }
        if let Some(kv) = n("kv").filter(|k| *k >= 0.95) {
            add(Tone::Warning, "Its cache is full", format!("{:.0}% of the KV cache is used: requests get paused to make room. Fewer at once, shorter inputs or more GPU memory.", kv * 100.0));
        }
        if let Some(p) = n("preemptions").filter(|p| *p > 0.0) {
            add(Tone::Muted, "Requests paused to make room", format!("{} since it started", pulsar::count(p)));
        }
        for e in v["errors"].as_array().into_iter().flatten().filter_map(|e| e.as_str()) {
            add(Tone::Warning, "Couldn't ask a pod", e.to_string());
        }
    }
    let rank = |t: Tone| match t {
        Tone::Danger => 0,
        Tone::Warning => 1,
        _ => 2,
    };
    out.sort_by_key(|c| rank(c.tone));
    out
}

/// Everything a page says about one model server, gathered once so drawing borrows nothing of the app.
pub(super) struct Model {
    f: Found,
    allowed: bool,
    error: Option<String>,
    data: Option<Value>,
    load: Option<Load>,
    series: Series,
    verdict: Verdict,
    /// The GPUs of every node there is, by node.
    nodes: HashMap<String, NodeGpu>,
    /// GPUs its scheduled pods hold, and how they're called ("2 × A100 80GB").
    held: f64,
    gpu_text: String,
    /// Why each pod that can't be placed waits.
    waits: HashMap<String, String>,
    /// How it's reached; read on a model's page only.
    reach: Option<Reach>,
    /// What runs or leads to it, with the index of the kind to open it by.
    links: Vec<(Link, Option<u32>)>,
}

/// How a model server is reached: the services in front of its pods, and the ways in from outside.
pub(super) struct Reach {
    /// (service, address inside the cluster, ports in words); None when services aren't read.
    services: Option<Vec<(String, String, String)>>,
    services_refused: bool,
    ways: Option<Vec<(String, podxray::Entry)>>,
    ingresses_refused: bool,
    /// The Gateway API's routes, as a kind that can be opened, when the cluster has them.
    http_route: Option<u32>,
}

impl KubedogApp {
    pub(super) fn vllm_kinds(&self) -> Vec<Kind> {
        if self.power_off("vllm") {
            vec![]
        } else {
            vec![Kind::Pods, Kind::Nodes, Kind::Services, Kind::Ingresses]
        }
    }

    pub(super) fn vllms(&self, ctx: &str) -> Vec<Found> {
        self.lists.get(&Self::list_key(ctx, Kind::Pods)).map(|l| find(ctx, &l.items)).unwrap_or_default()
    }

    pub(super) fn has_vllm(&self) -> bool {
        let gen: u64 = self.active.iter().map(|c| self.lists.get(&Self::list_key(c, Kind::Pods)).map(|l| l.gen).unwrap_or(0)).sum::<u64>() + 1;
        let (at, yes) = self.vllm_seen.get();
        if at == gen {
            return yes;
        }
        let yes = self.active.iter().any(|c| !self.vllms(c).is_empty());
        self.vllm_seen.set((gen, yes));
        yes
    }

    fn vllm_key(id: &PgId) -> String {
        format!("vllm|{}|{}|{}", id.ctx, id.ns, id.name)
    }

    fn vllm_found(&self, id: &PgId) -> Option<Found> {
        self.vllms(&id.ctx).into_iter().find(|f| f.id == *id)
    }

    /// The model servers the front page shows (the open clusters, the namespaces and the search).
    fn vllm_shown(&self) -> Vec<Found> {
        let search = self.search_words();
        let mut out = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            for f in self.vllms(c) {
                if self.ns_ok(&f.id.ns) && (search.is_empty() || f.id.name.contains(&search) || f.id.ns.contains(&search) || f.model.to_lowercase().contains(&search) || f.served.to_lowercase().contains(&search)) {
                    out.push(f);
                }
            }
        }
        out
    }

    /// For Needs a look: the model servers whose verdict is a failure or a warning, as (which, tone, what is wrong,
    /// why, what to do). Starting and idle servers are not trouble.
    pub(super) fn vllm_trouble(&self) -> Vec<(PgId, Tone, String, String, String)> {
        let mut out = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            for f in self.vllms(c).into_iter().filter(|f| self.ns_ok(&f.id.ns)) {
                let v = self.vllm_model(&f, false).verdict;
                if matches!(v.state.tone(), Tone::Danger | Tone::Warning) {
                    out.push((f.id.clone(), v.state.tone(), v.headline.clone(), v.why.join(" "), v.todo.first().cloned().unwrap_or_default()));
                }
            }
        }
        out
    }

    /// What the AI gets about the page: which servers there are and what Kubedog's checks say, in Kubedog's own
    /// words. The model's name as a value; no log line, no argument.
    pub(super) fn vllm_facts(&self, shown: &[String]) -> Vec<(bool, String)> {
        let mut out = vec![];
        for c in shown {
            for x in self.vllms(c) {
                if !self.ns_ok(&x.id.ns) || self.vllm_sel.as_ref().map(|i| *i != x.id).unwrap_or(false) {
                    continue;
                }
                let up = x.pods.iter().filter(|p| p.ready).count();
                out.push((false, format!("vLLM {} in {}: {up} of {} pods ready", x.id.name, x.id.ns, x.pods.len())));
                if !x.model.is_empty() {
                    out.push((true, format!("vLLM {} serves the model {}", x.id.name, x.model)));
                }
                let m = self.vllm_model(&x, false);
                out.push((false, format!("vLLM {}: {}", x.id.name, m.verdict.state.word())));
                for ch in checks(&x, m.data.as_ref(), true).iter().filter(|c| matches!(c.tone, Tone::Danger | Tone::Warning) && c.title != "Pods") {
                    out.push((false, format!("vLLM {}: {}", x.id.name, ch.title)));
                }
            }
        }
        out
    }

    /// What a page needs of one model server. `full` also gathers how it's reached and what leads to it (the model's
    /// page); the cards of the front page don't need them.
    fn vllm_model(&self, f: &Found, full: bool) -> Model {
        let key = Self::vllm_key(&f.id);
        let ctx = &f.id.ctx;
        let allowed = self.login_allowed(&key);
        let s = self.served.get(&key);
        let trail: &[(i64, Value)] = s.map(|s| &s.trail[..]).unwrap_or(&[]);
        let load = judge::load(trail);
        let series = judge::series(trail);
        let data = s.and_then(|s| s.data.clone());
        let nodes_list = self.refs(ctx, Kind::Nodes, "");
        let pods_list = self.refs(ctx, Kind::Pods, "");
        let nodes = match (&nodes_list, &pods_list) {
            (Some(n), Some(p)) => judge::node_gpus(n, p),
            _ => HashMap::new(),
        };
        let scheduled: Vec<&Pod> = f.pods.iter().filter(|p| !p.node.is_empty()).collect();
        let held: f64 = if scheduled.is_empty() { 0.0 } else { scheduled.iter().map(|p| p.gpus).sum() };
        let kinds: Vec<String> = scheduled.iter().filter_map(|p| nodes.get(&p.node)).map(|g| g.kind()).collect();
        let gpu_text = if held > 0.0 { judge::gpu_summary(held, &kinds) } else if f.gpus > 0.0 { format!("{:.0} GPU each, not placed yet", f.gpus) } else { "no GPU asked for".to_string() };
        // Why a pod that can't be placed waits.
        let mut waits = HashMap::new();
        for p in f.pods.iter().filter(|p| p.state == "Unschedulable") {
            let raw = pods_list.as_ref().and_then(|l| l.iter().find(|o| o["metadata"]["name"].as_str() == Some(p.name.as_str()) && o["metadata"]["namespace"].as_str() == Some(f.id.ns.as_str())));
            if let (Some(raw), Some(all)) = (raw, &pods_list) {
                let says = gpuwait::pod_wait(raw, nodes_list.as_deref(), all, self.some_namespaces(ctx));
                waits.insert(p.name.clone(), says.why);
            }
        }
        let placing = waits.values().next().cloned();
        let verdict = judge::verdict(f, data.as_ref(), load.as_ref(), allowed, placing.as_deref());
        let (mut reach, mut links) = (None, vec![]);
        if full {
            reach = Some(self.vllm_reach(f));
            let mut kinds: Vec<(&'static str, Vec<Value>)> = vec![];
            for k in AROUND {
                if let Some(i) = self.crd_index(k) {
                    if let Some(l) = self.lists.get(&Self::custom_list_key(ctx, &self.crds[i as usize])) {
                        kinds.push((k, l.items.iter().filter(|o| o["metadata"]["namespace"].as_str().map(|n| n == f.id.ns).unwrap_or(true)).cloned().collect()));
                    }
                }
            }
            links = judge::links(&f.labels, &f.id.ns, &kinds).into_iter().map(|l| {
                let i = l.open.and_then(|k| self.crd_index(k));
                (l, i)
            }).collect();
        }
        Model { f: f.clone(), allowed, error: s.and_then(|s| s.error.clone()), data, load, series, verdict, nodes, held, gpu_text, waits, reach, links }
    }

    /// The services that send a model server traffic, and the ingresses and routes to them.
    fn vllm_reach(&self, f: &Found) -> Reach {
        let ctx = &f.id.ctx;
        let ns = &f.id.ns;
        let services = self.refs(ctx, Kind::Services, ns);
        let services_refused = services.is_none() && self.refused(ctx, Kind::Services);
        let mine: Option<Vec<(String, String, String)>> = services.as_ref().map(|l| {
            l.iter()
                .filter(|s| s["spec"]["selector"].as_object().map(|m| !m.is_empty()).unwrap_or(false) && podnet::selector_matches(&s["spec"]["selector"], &f.labels))
                .map(|s| {
                    let ports = s["spec"]["ports"].as_array().into_iter().flatten().filter_map(|p| p["port"].as_u64().map(|x| x.to_string())).collect::<Vec<_>>().join(", ");
                    (s["metadata"]["name"].as_str().unwrap_or("").to_string(), judge::service_address(s, f.port).unwrap_or_default(), ports)
                })
                .collect()
        });
        let pod = self.refs(ctx, Kind::Pods, ns).and_then(|l| f.pods.first().and_then(|p| l.into_iter().find(|o| o["metadata"]["name"].as_str() == Some(p.name.as_str())).cloned()));
        let routes = self.answer(&format!("vllm-routes|{ctx}|{ns}")).and_then(|r| r.as_ref().ok()).and_then(|v| podxray::unpack(&v.to_string())).map(|x| x.0).unwrap_or_default();
        let sel = Selected { ctx: ctx.clone(), kind: Kind::Pods, ns: ns.clone(), name: f.pods.first().map(|p| p.name.clone()).unwrap_or_default() };
        let ways = pod.and_then(|o| self.ways_in_with(&sel, &o, &routes));
        Reach { services: mine, services_refused, ways, ingresses_refused: self.refused(ctx, Kind::Ingresses), http_route: self.crd_index("httproutes.gateway.networking.k8s.io") }
    }

    pub(super) fn refresh_vllm(&mut self, force: bool) {
        if self.power_off("vllm") || self.view != View::Vllm {
            return;
        }
        // The kinds that run or lead to it, when the cluster has them.
        self.sync_crds();
        for k in AROUND {
            self.read_custom(k, 60, force);
        }
        let sel = self.vllm_sel.clone().and_then(|id| self.vllm_found(&id));
        // A picture asks nothing: made-up answers from a file, once.
        if self.screenshot.is_some() {
            let shown = match &sel {
                Some(f) => vec![f.clone()],
                None => self.vllm_shown(),
            };
            self.vllm_shot(&shown);
            return;
        }
        if let Some(f) = &sel {
            // The routes of its namespace (OpenShift's and the Gateway API's), once a minute.
            let (ctx, ns) = (f.id.ctx.clone(), f.id.ns.clone());
            let key = format!("vllm-routes|{ctx}|{ns}");
            let openshift = !matches!(self.answer(&key), Some(Ok(v)) if v["known"] == false);
            let http = self.crd_index("httproutes.gateway.networking.k8s.io").is_some();
            if openshift || http {
                self.ask(&key, 60, force, move |k| {
                    let (list, known) = podxray::read_routes(k, &ctx, &ns, openshift, http);
                    Ok(podxray::pack(&list, known || !openshift))
                });
            }
            let f = f.clone();
            let key = Self::vllm_key(&f.id);
            self.serve(&key, force, move |k| fetch(k, &f));
            return;
        }
        // The front page: every server the person allowed, a few at a time and not too often.
        for f in self.vllm_shown().into_iter().take(FRONT_MAX) {
            let key = Self::vllm_key(&f.id);
            if !self.login_allowed(&key) {
                continue;
            }
            let busy = self.served.iter().filter(|(k, s)| k.starts_with("vllm|") && s.loading).count();
            let recent = self.served.get(&key).map(|s| s.loading || s.fetched.map(|t| t.elapsed() < Duration::from_secs(30)).unwrap_or(false)).unwrap_or(false);
            if busy >= FRONT_BUSY || (recent && !force) {
                continue;
            }
            self.serve(&key, force, move |k| fetch(k, &f));
        }
    }

    /// For a picture: made-up answers from the file in KUBEDOG_SHOT_VLLM, once per server. The file is one answer
    /// (for the server that's open), or `{"servers": {"<workload>": {"trail": [answer, ...]}}}` with the readings of
    /// each server, oldest first (an answer on its own is the one reading).
    fn vllm_shot(&mut self, shown: &[Found]) {
        let Ok(file) = std::env::var("KUBEDOG_SHOT_VLLM") else { return };
        let Ok(text) = std::fs::read_to_string(file) else { return };
        let Ok(all) = serde_json::from_str::<Value>(&text) else { return };
        for f in shown {
            let key = Self::vllm_key(&f.id);
            if self.served.contains_key(&key) {
                continue;
            }
            let mine = if all["servers"].is_object() { all["servers"].get(&f.id.name) } else { Some(&all) };
            let Some(mine) = mine else { continue };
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

    pub(super) fn vllm_ready(&self) -> bool {
        if !self.has_vllm() {
            return false;
        }
        if std::env::var("KUBEDOG_SHOT_VLLM").is_err() {
            return true;
        }
        let done = |f: &Found| {
            let key = Self::vllm_key(&f.id);
            !self.login_allowed(&key) || self.served.get(&key).map(|s| s.fetched.is_some()).unwrap_or(false)
        };
        match &self.vllm_sel {
            Some(id) => self.vllm_found(id).map(|f| done(&f)).unwrap_or(true),
            None => self.vllm_shown().iter().all(done),
        }
    }

    pub(super) fn vllm_view(&mut self, ui: &mut Ui) {
        if let Some(id) = self.vllm_sel.clone() {
            self.vllm_page(ui, &id);
            return;
        }
        let models: Vec<Model> = self.vllm_shown().iter().map(|f| self.vllm_model(f, false)).collect();
        self.header(ui, true, Some(format!("{} vLLM model servers", models.len())), true);
        ui.add_space(8.0);
        let why = if models.is_empty() { Some(self.active.iter().filter(|c| self.ctx_shown(c)).find_map(|c| self.missing(c, Kind::Pods)).unwrap_or_else(|| "No pod runs vLLM, in the namespaces that are shown.".into())) } else { None };
        let multi = self.active.len() > 1;
        let mut open = None;
        egui::ScrollArea::vertical().id_salt("vllm-front").auto_shrink([false, false]).show(ui, |ui| {
            match &why {
                Some(why) => {
                    ui.label(RichText::new(why).color(TEXT_SUBTLE()));
                }
                None => open = view::front(ui, &models, multi),
            }
            ui.add_space(16.0);
        });
        if open.is_some() {
            self.vllm_sel = open;
            self.refresh_current(false);
        }
    }

    fn vllm_page(&mut self, ui: &mut Ui, id: &PgId) {
        if self.super_back(ui, id, "vLLM") {
            self.vllm_sel = None;
            return;
        }
        let Some(f) = self.vllm_found(id) else {
            ui.label(RichText::new("Its pods aren't there any more, or aren't read yet.").color(TEXT_SUBTLE()));
            return;
        };
        let key = Self::vllm_key(id);
        let m = self.vllm_model(&f, true);
        let mut acts = view::Acts::default();
        let mut area = egui::ScrollArea::vertical().id_salt("vllm-page").auto_shrink([false, false]);
        if self.screenshot.is_some() {
            if let Some(y) = std::env::var("KUBEDOG_SHOT_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
                area = area.vertical_scroll_offset(y);
            }
        }
        view::top(ui, &m, &mut acts);
        if acts.forget {
            self.allow_login(&key, false);
            return;
        }
        ui.add_space(6.0);
        area.show(ui, |ui| {
            if !m.allowed {
                let key_note = if f.key { " It asks for a key on its API; Kubedog doesn't read that key, and asks nothing that wants it." } else { "" };
                self.login_card(ui, &key, &id.name, &format!("Kubedog asks its ready pods for their health and their metrics (how busy it is), and reads the last lines of the log of pods that aren't ready, for known error messages and how far loading has come. Prompts and answers are never read.{key_note}"), false);
            }
            view::body(ui, &m, &checks(&f, m.data.as_ref(), false), &mut acts);
            ui.add_space(16.0);
        });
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

    fn pod(name: &str, owner: &str, container: Value, status: Value) -> Value {
        json!({
            "metadata": { "name": name, "namespace": "shop", "ownerReferences": [{ "kind": "ReplicaSet", "name": owner }], "labels": { "app": "llm" } },
            "spec": { "nodeName": "node-1", "containers": [container] },
            "status": status,
        })
    }

    fn ready() -> Value {
        json!({ "phase": "Running", "conditions": [{ "type": "Ready", "status": "True" }], "containerStatuses": [{ "name": "llm", "ready": true, "restartCount": 0 }] })
    }

    #[test]
    fn finds_them() {
        let by_image = json!({ "name": "llm", "image": "vllm/vllm-openai:v0.9.1", "args": ["--model", "example/tiny-llm", "--port", "8080", "--tensor-parallel-size=2", "--max-model-len", "8192", "--api-key", "x"], "resources": { "limits": { "nvidia.com/gpu": "2" } }, "env": [{ "name": "HF_TOKEN", "valueFrom": { "secretKeyRef": { "name": "hf", "key": "token" } } }] });
        let by_command = json!({ "name": "llm", "image": "registry.example.com/ml/serving:1", "command": ["vllm", "serve", "example/other-llm", "--served-model-name", "chat"] });
        let module = json!({ "name": "llm", "image": "registry.example.com/ml/serving:1", "command": ["python3", "-m", "vllm.entrypoints.openai.api_server", "--model=example/third"] });
        let router = json!({ "name": "router", "image": "example.com/vllm-router:1" });
        let other = json!({ "name": "web", "image": "example.com/web:1", "args": ["serve"] });
        let pods = vec![
            pod("llm-7d9f-a", "llm-7d9f", by_image.clone(), ready()),
            pod("llm-7d9f-b", "llm-7d9f", by_image, json!({ "phase": "Pending", "conditions": [{ "type": "PodScheduled", "status": "False" }] })),
            pod("chat-1-x", "chat-1", by_command, ready()),
            pod("third-1-x", "third-1", module, ready()),
            pod("router-1-x", "router-1", router, ready()),
            pod("web-1-x", "web-1", other, ready()),
        ];
        let f = find("c", &pods);
        assert_eq!(f.iter().map(|x| (x.id.name.as_str(), x.model.as_str())).collect::<Vec<_>>(), vec![("chat", "chat"), ("llm", "example/tiny-llm"), ("third", "example/third")]);
        assert_eq!(f[0].served, "example/other-llm", "the weights, when the model is served under another name");
        let llm = &f[1];
        assert_eq!((llm.pods.len(), llm.port, llm.gpus, llm.gpu_kind.as_str(), llm.key), (2, 8080, 2.0, "nvidia.com/gpu", true));
        assert_eq!(llm.token.as_deref(), Some("secret hf"), "where the token comes from, never the token");
        assert_eq!(llm.pods[1].state, "Unschedulable");
        assert_eq!((llm.image.as_str(), llm.labels["app"].as_str()), ("vllm/vllm-openai:v0.9.1", Some("llm")));
        assert!(llm.settings.contains(&("--tensor-parallel-size", "2".into())) && llm.settings.contains(&("--max-model-len", "8192".into())));
        assert_eq!((f[0].port, f[0].key, f[0].token.clone(), f[0].served.as_str()), (8000, false, None, "example/other-llm"));
        assert!(!format!("{llm:?}").contains("\"x\""), "the key's value is kept nowhere");
    }

    #[test]
    fn why_it_is_broken() {
        let c = json!({ "name": "llm", "image": "vllm/vllm-openai:v0.9.1", "args": ["--model", "example/tiny-llm", "--tensor-parallel-size", "4"], "resources": { "limits": { "nvidia.com/gpu": "1" } }, "livenessProbe": { "initialDelaySeconds": 30, "periodSeconds": 10 } });
        let crash = json!({ "phase": "Running", "containerStatuses": [{ "name": "llm", "ready": false, "restartCount": 5, "state": { "waiting": { "reason": "CrashLoopBackOff" } }, "lastState": { "terminated": { "reason": "Error", "exitCode": 1 } } }] });
        let f = find("c", &[pod("llm-1-a", "llm-1", c.clone(), crash)]).remove(0);
        assert_eq!(f.patience, Some((60, "liveness")));
        let titles = |v: Option<&Value>, log: bool| checks(&f, v, log).into_iter().map(|c| c.title).collect::<Vec<_>>();
        let t = titles(None, true);
        assert!(t.contains(&"Spread over more GPUs than it has".to_string()) && t.contains(&"It may be restarted while the model still loads".to_string()), "{t:?}");
        // What its log says, by the fixed rules only.
        let log = "INFO loading weights\ntorch.OutOfMemoryError: CUDA out of memory. Tried to allocate 2.00 GiB\nsomething else\n";
        let found = judge::log_findings("llm-1-a", log);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["rule"], "gpu-memory");
        let v = json!({ "found": found, "asked": 0 });
        assert!(titles(Some(&v), true).contains(&"Out of GPU memory".to_string()));
        assert!(!titles(Some(&v), false).contains(&"Out of GPU memory".to_string()), "the page shows them on their own");
        // Killed for the node's memory, and not placed.
        let oom = json!({ "phase": "Running", "containerStatuses": [{ "name": "llm", "ready": false, "restartCount": 2, "state": { "waiting": { "reason": "CrashLoopBackOff" } }, "lastState": { "terminated": { "reason": "OOMKilled" } } }] });
        let pending = json!({ "phase": "Pending", "conditions": [{ "type": "PodScheduled", "status": "False" }] });
        let f2 = find("c", &[pod("llm-1-a", "llm-1", c.clone(), oom), pod("llm-1-b", "llm-1", c, pending)]).remove(0);
        let t: Vec<String> = checks(&f2, None, true).into_iter().map(|c| c.title).collect();
        assert!(t.contains(&"Killed for using too much memory".to_string()) && t.contains(&"1 pod can't be placed on a node".to_string()), "{t:?}");
        // The log of a pod is read when it has started and isn't ready; not when it waits for a node.
        assert!(log_worthy(&f2.pods[0]) && !log_worthy(&f2.pods[1]));
        assert!(!log_worthy(&Pod { node: String::new(), ..f2.pods[0].clone() }));
    }

    #[test]
    fn metrics_old_and_new() {
        let new = silo::metrics(
            "# HELP x\nvllm:num_requests_running{model_name=\"example/tiny-llm\"} 3\nvllm:num_requests_waiting{model_name=\"example/tiny-llm\"} 2\nvllm:kv_cache_usage_perc{model_name=\"example/tiny-llm\"} 0.97\nvllm:generation_tokens_total{model_name=\"example/tiny-llm\"} 5000\nvllm:prompt_tokens_total{model_name=\"example/tiny-llm\"} 9000\nvllm:prefix_cache_hits_total{model_name=\"example/tiny-llm\"} 600\nvllm:prefix_cache_queries_total{model_name=\"example/tiny-llm\"} 1000\nvllm:cache_config_info{block_size=\"16\",num_gpu_blocks=\"4000\",model_name=\"example/tiny-llm\"} 1\nvllm:time_to_first_token_seconds_bucket{le=\"0.1\",model_name=\"example/tiny-llm\"} 50\nvllm:time_to_first_token_seconds_bucket{le=\"0.5\",model_name=\"example/tiny-llm\"} 90\nvllm:time_to_first_token_seconds_bucket{le=\"+Inf\",model_name=\"example/tiny-llm\"} 100\nvllm:inter_token_latency_seconds_bucket{le=\"0.05\",model_name=\"example/tiny-llm\"} 10\nvllm:inter_token_latency_seconds_bucket{le=\"+Inf\",model_name=\"example/tiny-llm\"} 10\n",
        );
        let old = silo::metrics("vllm:num_requests_running 1\nvllm:gpu_cache_usage_perc 0.4\nvllm:generation_tokens 1000\nvllm:time_per_output_token_seconds_bucket{le=\"0.1\"} 4\nvllm:time_per_output_token_seconds_bucket{le=\"+Inf\"} 4\nvllm:gpu_prefix_cache_hit_rate 0.5\n");
        let v = digest(&[("a", new), ("b", old)]);
        assert_eq!((v["running"].as_f64(), v["waiting"].as_f64(), v["kv"].as_f64()), (Some(4.0), Some(2.0), Some(0.97)));
        assert_eq!((v["generated"].as_f64(), v["prompted"].as_f64()), (Some(6000.0), Some(9000.0)));
        assert_eq!(v["models"], json!(["example/tiny-llm"]));
        assert_eq!(v["preemptions"], Value::Null, "not given: not known, not zero");
        assert_eq!(v["first_token"]["p50"].as_f64(), Some(0.1));
        assert!((v["first_token"]["p95"].as_f64().unwrap() - 0.5).abs() < 1e-9, "past the last edge: that edge");
        assert_eq!(v["whole"], Value::Null);
        assert_eq!((v["prefix_hits"].as_f64(), v["prefix_queries"].as_f64(), v["kv_tokens"].as_f64(), v["prefix_rate"].as_f64()), (Some(600.0), Some(1000.0), Some(64000.0), Some(0.5)));
        // Either name of the time per token; buckets are kept, the last edge as a huge number.
        assert_eq!(v["token"]["b"].as_array().map(|b| b.len()), Some(2), "the newer name is read first");
        assert!(v["first_token"]["b"][2][0].as_f64().unwrap() > 1e300);
        assert_eq!(judge::edges(&v["first_token"]).len(), 3);
        // What each pod said.
        assert_eq!((v["pods"][0]["name"].as_str(), v["pods"][0]["running"].as_f64(), v["pods"][1]["kv"].as_f64()), (Some("a"), Some(3.0), Some(0.4)));
        // Waiting and a full cache are warnings.
        let c = json!({ "name": "llm", "image": "vllm/vllm-openai:v1" });
        let f = find("c", &[pod("llm-1-a", "llm-1", c, ready())]).remove(0);
        let mut v = v;
        v["asked"] = 1.into();
        v["healthy"] = 1.into();
        v["got"] = 1.into();
        let t: Vec<(Tone, String)> = checks(&f, Some(&v), true).into_iter().map(|c| (c.tone, c.title)).collect();
        // Nothing answered (no right to forward a port): nothing is said about its health.
        let none = json!({ "asked": 0, "healthy": 0, "got": 0, "errors": ["llm-1-a: forbidden"] });
        let t0: Vec<String> = checks(&f, Some(&none), true).into_iter().map(|c| c.title).collect();
        assert!(!t0.contains(&"Health".to_string()) && t0.contains(&"Couldn't ask a pod".to_string()), "{t0:?}");
        assert!(t.contains(&(Tone::Warning, "Requests are waiting".into())) && t.contains(&(Tone::Warning, "Its cache is full".into())) && t.contains(&(Tone::Success, "Health".into())), "{t:?}");
    }
}
