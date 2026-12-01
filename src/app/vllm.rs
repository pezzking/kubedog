//! vLLM (a server for large language models, run as pods): which models run where, whether they're ready, how
//! busy they are, and why one doesn't come up. Found by its image or its `vllm serve` command; health and metrics
//! are asked of its pods only after the person agrees, without a login. Prompts, answers and keys are never read.

use super::pg::{check_panel, label_at, panel, pill, two, Check, PgId};
use super::*;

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
}

/// One model server found among the pods: the pods of one workload.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Found {
    pub(super) id: PgId,
    /// The model it serves, as its arguments say; empty when they don't.
    pub(super) model: String,
    pods: Vec<Pod>,
    port: u16,
    /// Arguments that decide how it runs, as written: (name, value).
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
    flag(w, "--served-model-name").or_else(|| flag(w, "--model")).or_else(|| w.iter().position(|x| x == "serve").and_then(|i| w.get(i + 1)).filter(|x| !x.starts_with('-')).cloned()).unwrap_or_default()
}

const SETTINGS: [(&[&str], &str); 8] = [
    (&["--max-model-len"], "Longest input and answer together (tokens)"),
    (&["--gpu-memory-utilization", "--device-memory-utilization"], "Share of GPU memory it takes"),
    (&["--tensor-parallel-size", "-tp"], "GPUs one copy is spread over"),
    (&["--pipeline-parallel-size", "-pp"], "Stages in a row"),
    (&["--quantization", "-q"], "Quantization"),
    (&["--dtype"], "Number type"),
    (&["--max-num-seqs"], "Requests at once"),
    (&["--enable-lora"], "LoRA adapters"),
];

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
                out.push(Found {
                    id,
                    model: model_of(&w),
                    port: flag(&w, "--port").and_then(|p| p.parse().ok()).unwrap_or(8000),
                    settings: SETTINGS.iter().filter_map(|(f, label)| flag_any(&w, f).or_else(|| w.iter().any(|x| f.contains(&x.as_str())).then(|| "on".to_string())).map(|v| (*label, v))).collect(),
                    gpus: pod.gpus,
                    gpu_kind: kinds.first().map(|k| k.0.clone()).unwrap_or_default(),
                    key: w.iter().any(|x| x == "--api-key" || x.starts_with("--api-key=")) || env("VLLM_API_KEY").is_some(),
                    token,
                    patience: patience(c),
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

/// What a line of its log says went wrong, as one of Kubedog's own rules. Only these fixed texts are looked for.
fn log_rule(line: &str) -> Option<&'static str> {
    let l = line.to_lowercase();
    let has = |x: &str| l.contains(x);
    if has("cuda out of memory") || has("outofmemoryerror") || has("no available memory for the cache blocks") {
        Some("gpu-memory")
    } else if has("larger than the maximum number of tokens that can be stored in kv cache") {
        Some("model-len")
    } else if has("gated repo") || has("gatedrepoerror") || has("401 client error") || has("403 client error") || has("invalid user token") {
        Some("token")
    } else if has("no space left on device") {
        Some("disk")
    } else if has("repository not found") || has("repositorynotfounderror") || has("is not a valid model identifier") {
        Some("no-model")
    } else {
        None
    }
}

/// (what is, what to do) for a rule.
fn rule_words(rule: &str) -> (&'static str, &'static str) {
    match rule {
        "gpu-memory" => ("Out of GPU memory", "The model and its cache don't fit the GPUs it has. A lower --max-model-len, a higher --gpu-memory-utilization, more GPUs (--tensor-parallel-size) or a smaller or quantized model helps."),
        "model-len" => ("The longest input doesn't fit its cache", "--max-model-len is more than the GPU memory left for the cache can hold. Lower it, or raise --gpu-memory-utilization."),
        "token" => ("The model can't be downloaded: not allowed", "Hugging Face refused: the model wants a token (HF_TOKEN) of an account that accepted its terms, or the one set is wrong."),
        "disk" => ("The disk for the model is full", "No space left where the model is kept. A bigger volume for its cache, or a model that's smaller."),
        "no-model" => ("The model isn't found", "Hugging Face knows no model by this name, or the token may not see it. Check the name after `vllm serve`."),
        _ => ("Something went wrong", "See its log."),
    }
}

/// The lines of a log that match a rule: the last one of each rule, shortened.
fn log_findings(pod: &str, text: &str) -> Vec<Value> {
    let mut out: Vec<(&'static str, String)> = vec![];
    for line in text.lines() {
        if let Some(r) = log_rule(line) {
            out.retain(|x| x.0 != r);
            out.push((r, truncate(line.trim(), 300)));
        }
    }
    out.into_iter().map(|(r, line)| serde_json::json!({ "pod": pod, "rule": r, "line": line })).collect()
}

/// The value below which the share `q` of what a histogram counted lies, from its buckets (upper edge, how many up
/// to it), the way Prometheus works it out. None without counts.
fn quantile(buckets: &[(f64, f64)], q: f64) -> Option<f64> {
    let mut b: Vec<(f64, f64)> = buckets.to_vec();
    b.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
    let total = b.last()?.1;
    if total <= 0.0 {
        return None;
    }
    let want = q * total;
    let (mut low, mut below) = (0.0, 0.0);
    for (le, n) in &b {
        if *n >= want {
            // Past the last real edge: that edge is all that's known.
            if le.is_infinite() {
                return Some(low);
            }
            return Some(if n - below > 0.0 { low + (le - low) * (want - below) / (n - below) } else { *le });
        }
        low = *le;
        below = *n;
    }
    None
}

/// What's kept of the metrics of its pods, added up. Names with and without `_total`, and the older name of the
/// cache gauge, are all read; what a version doesn't give stays out ("not known").
fn digest(per_pod: &[Vec<silo::Metric>]) -> Value {
    let all = || per_pod.iter().flatten();
    let named = |m: &silo::Metric, n: &str| m.0 == format!("vllm:{n}") || m.0 == format!("vllm:{n}_total");
    let sum = |n: &str| -> Option<f64> {
        let v: Vec<f64> = all().filter(|m| named(m, n)).map(|m| m.2).collect();
        (!v.is_empty()).then(|| v.iter().sum())
    };
    let kv = all().filter(|m| m.0 == "vllm:kv_cache_usage_perc" || m.0 == "vllm:gpu_cache_usage_perc").map(|m| m.2).fold(None, |a: Option<f64>, x| Some(a.map_or(x, |a| a.max(x))));
    let hist = |n: &str| -> Value {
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
        serde_json::json!({ "p50": quantile(&by, 0.5), "p95": quantile(&by, 0.95) })
    };
    let mut models: Vec<&str> = all().map(|m| silo::label(m, "model_name")).filter(|x| !x.is_empty()).collect();
    models.sort();
    models.dedup();
    serde_json::json!({
        "running": sum("num_requests_running"), "waiting": sum("num_requests_waiting"), "kv": kv,
        "generated": sum("generation_tokens"), "prompted": sum("prompt_tokens"),
        "preemptions": sum("num_preemptions"), "answered": sum("request_success"),
        "first_token": hist("time_to_first_token_seconds"), "whole": hist("e2e_request_latency_seconds"),
        "models": models,
    })
}

/// Asks its ready pods for health and metrics (six at most), and reads the last lines of the log of pods that
/// keep failing (two at most), for the fixed rules only.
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
    let mut metrics: Vec<Vec<silo::Metric>> = vec![];
    // Of the pods that answered at all: how many said they're well, and how many said so or not (a refusal says neither).
    let (mut healthy, mut said, mut refused) = (0, 0, None);
    for (p, a) in asked.iter().zip(answers) {
        match a {
            Ok((health, m, code)) => {
                healthy += (health == 200) as usize;
                said += !matches!(health, 401 | 403) as usize;
                match m {
                    Some(m) => metrics.push(m),
                    None => refused = Some(code),
                }
            }
            Err(e) => errors.push(format!("{}: {e}", p.name)),
        }
    }
    let mut out = digest(&metrics);
    let mut found: Vec<Value> = vec![];
    for p in f.pods.iter().filter(|p| !p.ready && (p.restarts > 0 || p.state == "CrashLoopBackOff" || p.state == "Error")).take(2) {
        let args = |previous: bool| {
            let mut a: Vec<String> = ["--context", &id.ctx, "-n", &id.ns, "logs", &p.name, "-c", &p.container, "--tail=300"].iter().map(|s| s.to_string()).collect();
            if previous {
                a.push("--previous".into());
            }
            a
        };
        // The run that failed: the one before, when the container has started again.
        let text = k.run_for(&args(true), Duration::from_secs(15)).ok().filter(|t| !t.trim().is_empty()).or_else(|| k.run_for(&args(false), Duration::from_secs(15)).ok());
        match text {
            Some(t) => found.extend(log_findings(&p.name, &t)),
            None => errors.push(format!("{}: its log couldn't be read", p.name)),
        }
    }
    out["asked"] = said.into();
    out["unasked"] = up.len().saturating_sub(asked.len()).into();
    out["healthy"] = healthy.into();
    out["got"] = metrics.len().into();
    out["refused"] = refused.into();
    out["errors"] = errors.into();
    out["found"] = found.into();
    Ok(out.to_string())
}

/// For the charts: tokens written and read so far.
pub(super) fn reading(v: &Value) -> (f64, f64) {
    (v["generated"].as_f64().unwrap_or(0.0), v["prompted"].as_f64().unwrap_or(0.0))
}

/// Tokens a second (written, read) between the last two readings; None when there aren't two, or a pod started
/// again in between.
fn rates(hist: &[(i64, f64, f64)]) -> Option<(f64, f64)> {
    let [.., a, b] = hist else { return None };
    let dt = (b.0 - a.0) as f64;
    (dt > 0.0 && b.1 >= a.1 && b.2 >= a.2).then(|| ((b.1 - a.1) / dt, (b.2 - a.2) / dt))
}

fn secs(s: f64) -> String {
    if s < 1.0 {
        format!("{:.0} ms", s * 1000.0)
    } else {
        format!("{s:.1} s")
    }
}

/// Look it over, worst first: from how its pods are set up and are, and (when asked) what they answered.
fn checks(f: &Found, v: Option<&Value>) -> Vec<Check> {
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
    if let Some(tp) = f.settings.iter().find(|s| s.0 == SETTINGS[2].1).and_then(|s| s.1.parse::<f64>().ok()) {
        if tp > f.gpus {
            add(Tone::Danger, "Spread over more GPUs than it has", format!("--tensor-parallel-size is {tp:.0}, and a pod asks for {:.0} GPU. It won't start like this.", f.gpus));
        }
    }
    let restarting = f.pods.iter().any(|p| !p.ready && p.restarts > 0);
    if let (true, Some((s, probe))) = (restarting, f.patience) {
        if s < 600 {
            add(Tone::Warning, "It may be restarted while the model still loads", format!("Its {probe} probe gives a pod {s} s from its start. Loading a large model often takes longer; a startup probe with more time is the usual way."));
        }
    }
    if let Some(v) = v {
        for x in v["found"].as_array().into_iter().flatten() {
            let (title, what) = rule_words(x["rule"].as_str().unwrap_or(""));
            add(Tone::Danger, title, format!("{what} In the log of {}: {}", x["pod"].as_str().unwrap_or(""), x["line"].as_str().unwrap_or("")));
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

/// The heading of a model server: "example/tiny-llm: 2 of 3 ready".
fn heading(f: &Found) -> (String, Tone) {
    let (up, all) = (f.pods.iter().filter(|p| p.ready).count(), f.pods.len());
    let tone = if up >= all { Tone::Success } else if up == 0 { Tone::Danger } else { Tone::Warning };
    (format!("{}: {up} of {all} ready", if f.model.is_empty() { "model not known" } else { &f.model }), tone)
}

impl KubedogApp {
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
                let data = self.served.get(&Self::vllm_key(&x.id)).and_then(|s| s.data.clone());
                for ch in checks(&x, data.as_ref()).iter().filter(|c| matches!(c.tone, Tone::Danger | Tone::Warning) && c.title != "Pods") {
                    out.push((false, format!("vLLM {}: {}", x.id.name, ch.title)));
                }
            }
        }
        out
    }

    pub(super) fn refresh_vllm(&mut self, force: bool) {
        if self.power_off("vllm") || self.view != View::Vllm {
            return;
        }
        let Some(f) = self.vllm_sel.clone().and_then(|id| self.vllm_found(&id)) else { return };
        let key = Self::vllm_key(&f.id);
        // A picture asks nothing: made-up answers from a file, once.
        if self.screenshot.is_some() {
            if let (Ok(file), false) = (std::env::var("KUBEDOG_SHOT_VLLM"), self.served.contains_key(&key)) {
                self.served.entry(key.clone()).or_default();
                self.on_served(&key, &std::fs::read_to_string(file).map_err(|e| e.to_string()));
            }
            return;
        }
        self.serve(&key, force, move |k| fetch(k, &f));
    }

    pub(super) fn vllm_ready(&self) -> bool {
        self.has_vllm() && self.vllm_sel.as_ref().map(|id| std::env::var("KUBEDOG_SHOT_VLLM").is_err() || self.served.get(&Self::vllm_key(id)).map(|s| s.fetched.is_some()).unwrap_or(false)).unwrap_or(true)
    }

    pub(super) fn vllm_view(&mut self, ui: &mut Ui) {
        if let Some(id) = self.vllm_sel.clone() {
            self.vllm_page(ui, &id);
            return;
        }
        let search = self.search.to_lowercase();
        let mut cards = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            for f in self.vllms(c) {
                if !self.ns_ok(&f.id.ns) || !(search.is_empty() || f.id.name.contains(&search) || f.id.ns.contains(&search) || f.model.to_lowercase().contains(&search)) {
                    continue;
                }
                let (head, tone) = heading(&f);
                let first = checks(&f, None).into_iter().find(|c| c.tone == Tone::Danger && c.title != "Pods").map(|c| c.title);
                let gpus = if f.gpus > 0.0 { format!(" · {:.0} GPU each", f.gpus) } else { String::new() };
                cards.push((f.id.clone(), tone_color(tone), vec![(head, tone_color(tone)), (first.unwrap_or_else(|| format!("{}{gpus}", face::many(f.pods.len() as i64, "pod"))), TEXT_MUTED())]));
            }
        }
        self.header(ui, true, Some(format!("{} vLLM model servers", cards.len())), true);
        ui.add_space(8.0);
        let mut open = None;
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            if cards.is_empty() {
                let why = self.active.iter().filter(|c| self.ctx_shown(c)).find_map(|c| self.missing(c, Kind::Pods)).unwrap_or_else(|| "No pod runs vLLM, in the namespaces that are shown.".into());
                ui.label(RichText::new(why).color(TEXT_SUBTLE()));
            }
            open = self.super_cards(ui, &cards);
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
        let (data, error, hist) = match self.served.get(&key) {
            Some(s) => (s.data.clone(), s.error.clone(), s.hist.iter().copied().collect::<Vec<_>>()),
            None => (None, None, vec![]),
        };
        let allowed = self.login_allowed(&key);
        let (head, tone) = heading(&f);
        let mut forget = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} /", id.ns)).size(z(20.0)).color(TEXT_SUBTLE()));
            ui.label(RichText::new(&id.name).size(z(20.0)).color(TEXT_DEFAULT()));
            pill(ui, "vLLM", INFO());
            if f.gpus > 0.0 {
                pill(ui, &format!("{:.0} GPU each", f.gpus), TEXT_MUTED());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if allowed {
                    forget = button(ui, "Stop looking", false, false);
                }
            });
        });
        ui.add(egui::Label::new(RichText::new(head).size(z(15.0)).strong().color(tone_color(tone))).wrap());
        ui.add_space(6.0);
        if forget {
            self.allow_login(&key, false);
            return;
        }
        let mut open: Option<Selected> = None;
        let mut area = egui::ScrollArea::vertical().id_salt("vllm-page").auto_shrink([false, false]);
        if self.screenshot.is_some() {
            if let Some(y) = std::env::var("KUBEDOG_SHOT_SCROLL").ok().and_then(|v| v.parse::<f32>().ok()) {
                area = area.vertical_scroll_offset(y);
            }
        }
        area.show(ui, |ui| {
            if !allowed {
                let key_note = if f.key { " It asks for a key on its API; Kubedog doesn't read that key, and asks nothing that wants it." } else { "" };
                self.login_card(ui, &key, &id.name, &format!("Kubedog asks its ready pods for their health and their metrics (how busy it is), and reads the last lines of the log of pods that keep failing, to say why. Prompts and answers are never read.{key_note}"), false);
            }
            if let Some(e) = &error {
                Frame::new().fill(WARN_BG()).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(format!("Couldn't look inside: {e}")).size(z(12.5)).color(WARNING()));
                });
                ui.add_space(8.0);
            }
            if allowed && data.is_none() && error.is_none() {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new("Asking it…").color(TEXT_SUBTLE()));
                });
            }
            let list = checks(&f, data.as_ref());
            two(ui, |ui| vllm_checks(ui, &list), |ui| vllm_load(ui, data.as_ref(), &hist, allowed));
            ui.add_space(12.0);
            two(ui, |ui| open = vllm_pods(ui, &f), |ui| vllm_settings(ui, &f, data.as_ref()));
            ui.add_space(16.0);
        });
        if let Some(sel) = open {
            self.open_object(sel);
        }
    }
}

/// The checks, each with its whole text: what to do is the point here, so nothing is cut.
fn vllm_checks(ui: &mut Ui, list: &[Check]) {
    let (short, long): (Vec<&Check>, Vec<&Check>) = list.iter().partition(|c| c.detail.len() <= 70);
    check_panel(ui, &short.into_iter().cloned().collect::<Vec<_>>());
    for c in long {
        ui.add_space(6.0);
        let col = tone_color(c.tone);
        Frame::new().fill(col.gamma_multiply(0.08)).stroke(Stroke::new(1.0, col.gamma_multiply(0.35))).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(&c.title).size(z(13.0)).strong().color(col));
            ui.add(egui::Label::new(RichText::new(&c.detail).size(z(12.5)).color(TEXT_MUTED())).wrap());
        });
    }
}

fn vllm_load(ui: &mut Ui, v: Option<&Value>, hist: &[(i64, f64, f64)], allowed: bool) {
    panel(ui, "How busy it is", "all its ready pods together");
    let Some(v) = v.filter(|v| v["got"].as_u64().unwrap_or(0) > 0) else {
        ui.label(RichText::new(if allowed { "Not known." } else { "Not asked." }).size(z(12.5)).color(TEXT_SUBTLE()));
        return;
    };
    let n = |k: &str| v[k].as_f64();
    let known = |x: Option<f64>| x.map(|x| format!("{x:.0}")).unwrap_or_else(|| "not known".into());
    ui.label(RichText::new(format!("{} requests running · {} waiting", known(n("running")), known(n("waiting")))).size(z(13.0)).color(TEXT_DEFAULT()));
    ui.add_space(6.0);
    match n("kv") {
        Some(kv) => {
            let used = kv.clamp(0.0, 1.0);
            let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), u(12.0)), Sense::hover());
            ui.painter().rect_filled(r, CornerRadius::same(6), BG_MUTED());
            ui.painter().rect_filled(egui::Rect::from_min_size(r.min, egui::vec2((r.width() * used as f32).max(3.0), r.height())), CornerRadius::same(6), storage::usage_color(used));
            ui.add_space(4.0);
            ui.label(RichText::new(format!("{:.0}% of the KV cache in use (the fullest pod)", used * 100.0)).size(z(12.5)).color(TEXT_MUTED()));
        }
        None => {
            ui.label(RichText::new("KV cache: not known").size(z(12.5)).color(TEXT_SUBTLE()));
        }
    }
    ui.add_space(8.0);
    panel(ui, "Tokens", "written and read");
    match rates(hist) {
        Some((out, inp)) => {
            ui.label(RichText::new(format!("{out:.0} written a second · {inp:.0} read a second")).size(z(13.0)).color(TEXT_DEFAULT()));
        }
        None => {
            ui.label(RichText::new("Measuring…").size(z(12.5)).color(TEXT_SUBTLE()));
        }
    }
    let total = |x: Option<f64>| x.map(pulsar::count).unwrap_or_else(|| "not known".into());
    ui.label(RichText::new(format!("since it started: {} written, {} read, {} requests answered", total(n("generated")), total(n("prompted")), total(n("answered")))).size(z(12.0)).color(TEXT_SUBTLE()));
    ui.add_space(8.0);
    panel(ui, "Waiting times", "since it started");
    let pair = |k: &str| match (v[k]["p50"].as_f64(), v[k]["p95"].as_f64()) {
        (Some(a), Some(b)) => format!("half within {}, 95% within {}", secs(a), secs(b)),
        _ => "not known".to_string(),
    };
    ui.label(RichText::new(format!("First token: {}", pair("first_token"))).size(z(12.5)).color(TEXT_MUTED()));
    ui.label(RichText::new(format!("Whole answer: {}", pair("whole"))).size(z(12.5)).color(TEXT_MUTED()));
    if let Some(u) = v["unasked"].as_u64().filter(|u| *u > 0) {
        ui.label(RichText::new(format!("{u} more ready pods weren't asked.")).size(z(12.0)).color(TEXT_PLACEHOLDER()));
    }
}

/// Its pods; a click opens one.
fn vllm_pods(ui: &mut Ui, f: &Found) -> Option<Selected> {
    panel(ui, &format!("Pods ({})", f.pods.len()), "click one for its logs and events");
    let mut open = None;
    for p in f.pods.iter().take(40) {
        let (r, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), u(26.0)), Sense::click());
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
        let painter = ui.painter();
        if resp.hovered() {
            painter.rect_filled(r, CornerRadius::same(4), BG_HOVER());
        }
        let col = if p.ready { SUCCESS() } else if p.state == "Pending" || p.state == "ContainerCreating" { WARNING() } else { DANGER() };
        painter.circle_filled(egui::pos2(r.left() + u(8.0), r.center().y), 3.5, col);
        label_at(ui, painter, egui::pos2(r.left() + u(18.0), r.center().y), &p.name, 12.5, TEXT_DEFAULT(), r.width() * 0.5);
        let mut words = if p.ready { "Ready".to_string() } else { p.state.clone() };
        if p.restarts > 0 {
            words.push_str(&format!(" · {}", face::many(p.restarts, "restart")));
        }
        if !p.node.is_empty() {
            words.push_str(&format!(" · {}", p.node));
        }
        let g = painter.layout_no_wrap(fit(ui, &words, r.width() * 0.46, z(12.0)), FontId::proportional(z(12.0)), if p.ready { TEXT_MUTED() } else { col });
        painter.galley(egui::pos2(r.right() - g.size().x - u(6.0), r.center().y - g.size().y / 2.0), g, TEXT_MUTED());
        if resp.clicked() {
            open = Some(Selected { ctx: f.id.ctx.clone(), kind: Kind::Pods, ns: f.id.ns.clone(), name: p.name.clone() });
        }
    }
    if f.pods.len() > 40 {
        ui.label(RichText::new(format!("and {} more", f.pods.len() - 40)).size(z(12.0)).color(TEXT_PLACEHOLDER()));
    }
    open
}

fn vllm_settings(ui: &mut Ui, f: &Found, v: Option<&Value>) {
    panel(ui, "How it's set up", "from its arguments, as written");
    let mut rows: Vec<(String, String)> = vec![("Model".into(), if f.model.is_empty() { "not known".into() } else { f.model.clone() })];
    let served: Vec<&str> = v.into_iter().flat_map(|v| v["models"].as_array().into_iter().flatten()).filter_map(|m| m.as_str()).filter(|m| *m != f.model).collect();
    if !served.is_empty() {
        rows.push(("Its metrics name it".into(), served.join(", ")));
    }
    rows.push(("Port".into(), f.port.to_string()));
    if f.gpus > 0.0 {
        rows.push(("GPUs a pod asks for".into(), format!("{:.0} ({})", f.gpus, f.gpu_kind)));
    } else {
        rows.push(("GPUs a pod asks for".into(), "none".into()));
    }
    rows.extend(f.settings.iter().map(|s| (s.0.to_string(), s.1.clone())));
    rows.push(("Key on its API".into(), if f.key { "asked for (never read here)".into() } else { "none".into() }));
    rows.push(("Hugging Face token".into(), f.token.clone().map(|t| format!("from {t}")).unwrap_or_else(|| "none set".into())));
    if let Some((s, probe)) = f.patience {
        rows.push(("Time to start".into(), format!("{s} s, then its {probe} probe has it restarted")));
    }
    for (k, val) in rows {
        let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), u(24.0)), Sense::hover());
        let p = ui.painter();
        label_at(ui, p, egui::pos2(r.left(), r.center().y), &k, 12.5, TEXT_MUTED(), r.width() * 0.5);
        let g = p.layout_no_wrap(fit(ui, &val, r.width() * 0.48, z(12.5)), FontId::proportional(z(12.5)), TEXT_DEFAULT());
        p.galley(egui::pos2(r.right() - g.size().x, r.center().y - g.size().y / 2.0), g, TEXT_DEFAULT());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pod(name: &str, owner: &str, container: Value, status: Value) -> Value {
        json!({
            "metadata": { "name": name, "namespace": "shop", "ownerReferences": [{ "kind": "ReplicaSet", "name": owner }] },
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
        let llm = &f[1];
        assert_eq!((llm.pods.len(), llm.port, llm.gpus, llm.gpu_kind.as_str(), llm.key), (2, 8080, 2.0, "nvidia.com/gpu", true));
        assert_eq!(llm.token.as_deref(), Some("secret hf"), "where the token comes from, never the token");
        assert_eq!(llm.pods[1].state, "Unschedulable");
        assert!(llm.settings.contains(&("GPUs one copy is spread over", "2".into())) && llm.settings.contains(&("Longest input and answer together (tokens)", "8192".into())));
        assert_eq!((f[0].port, f[0].key, f[0].token.clone()), (8000, false, None));
        assert!(!format!("{llm:?}").contains("\"x\""), "the key's value is kept nowhere");
    }

    #[test]
    fn why_it_is_broken() {
        let c = json!({ "name": "llm", "image": "vllm/vllm-openai:v0.9.1", "args": ["--model", "example/tiny-llm", "--tensor-parallel-size", "4"], "resources": { "limits": { "nvidia.com/gpu": "1" } }, "livenessProbe": { "initialDelaySeconds": 30, "periodSeconds": 10 } });
        let crash = json!({ "phase": "Running", "containerStatuses": [{ "name": "llm", "ready": false, "restartCount": 5, "state": { "waiting": { "reason": "CrashLoopBackOff" } }, "lastState": { "terminated": { "reason": "Error", "exitCode": 1 } } }] });
        let f = find("c", &[pod("llm-1-a", "llm-1", c.clone(), crash)]).remove(0);
        assert_eq!(f.patience, Some((60, "liveness")));
        let titles = |v: Option<&Value>| checks(&f, v).into_iter().map(|c| c.title).collect::<Vec<_>>();
        let t = titles(None);
        assert!(t.contains(&"Spread over more GPUs than it has".to_string()) && t.contains(&"It may be restarted while the model still loads".to_string()), "{t:?}");
        // What its log says, by the fixed rules only.
        let log = "INFO loading weights\ntorch.OutOfMemoryError: CUDA out of memory. Tried to allocate 2.00 GiB\nsomething else\n";
        let found = log_findings("llm-1-a", log);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["rule"], "gpu-memory");
        let v = json!({ "found": found, "asked": 0 });
        assert!(titles(Some(&v)).contains(&"Out of GPU memory".to_string()));
        assert_eq!(log_rule("Cannot access gated repo for url https://example.com/x"), Some("token"));
        assert_eq!(log_rule("OSError: [Errno 28] No space left on device"), Some("disk"));
        assert_eq!(log_rule("ValueError: The model's max seq len (32768) is larger than the maximum number of tokens that can be stored in KV cache (9000)"), Some("model-len"));
        assert_eq!(log_rule("INFO: 192.0.2.7 - POST /v1/chat/completions 200"), None);
        // Killed for the node's memory, and not placed.
        let oom = json!({ "phase": "Running", "containerStatuses": [{ "name": "llm", "ready": false, "restartCount": 2, "state": { "waiting": { "reason": "CrashLoopBackOff" } }, "lastState": { "terminated": { "reason": "OOMKilled" } } }] });
        let pending = json!({ "phase": "Pending", "conditions": [{ "type": "PodScheduled", "status": "False" }] });
        let f2 = find("c", &[pod("llm-1-a", "llm-1", c.clone(), oom), pod("llm-1-b", "llm-1", c, pending)]).remove(0);
        let t: Vec<String> = checks(&f2, None).into_iter().map(|c| c.title).collect();
        assert!(t.contains(&"Killed for using too much memory".to_string()) && t.contains(&"1 pod can't be placed on a node".to_string()), "{t:?}");
        assert_eq!(heading(&f2), ("example/tiny-llm: 0 of 2 ready".to_string(), Tone::Danger));
    }

    #[test]
    fn metrics_old_and_new() {
        let new = silo::metrics(
            "# HELP x\nvllm:num_requests_running{model_name=\"example/tiny-llm\"} 3\nvllm:num_requests_waiting{model_name=\"example/tiny-llm\"} 2\nvllm:kv_cache_usage_perc{model_name=\"example/tiny-llm\"} 0.97\nvllm:generation_tokens_total{model_name=\"example/tiny-llm\"} 5000\nvllm:prompt_tokens_total{model_name=\"example/tiny-llm\"} 9000\nvllm:time_to_first_token_seconds_bucket{le=\"0.1\",model_name=\"example/tiny-llm\"} 50\nvllm:time_to_first_token_seconds_bucket{le=\"0.5\",model_name=\"example/tiny-llm\"} 90\nvllm:time_to_first_token_seconds_bucket{le=\"+Inf\",model_name=\"example/tiny-llm\"} 100\n",
        );
        let old = silo::metrics("vllm:num_requests_running 1\nvllm:gpu_cache_usage_perc 0.4\nvllm:generation_tokens 1000\n");
        let v = digest(&[new, old]);
        assert_eq!((v["running"].as_f64(), v["waiting"].as_f64(), v["kv"].as_f64()), (Some(4.0), Some(2.0), Some(0.97)));
        assert_eq!((v["generated"].as_f64(), v["prompted"].as_f64()), (Some(6000.0), Some(9000.0)));
        assert_eq!(v["models"], json!(["example/tiny-llm"]));
        assert_eq!(v["preemptions"], Value::Null, "not given: not known, not zero");
        assert_eq!(v["first_token"]["p50"].as_f64(), Some(0.1));
        assert!((v["first_token"]["p95"].as_f64().unwrap() - 0.5).abs() < 1e-9, "past the last edge: that edge");
        assert_eq!(v["whole"]["p50"], Value::Null);
        // Waiting and a full cache are warnings.
        let c = json!({ "name": "llm", "image": "vllm/vllm-openai:v1" });
        let f = find("c", &[pod("llm-1-a", "llm-1", c, ready())]).remove(0);
        let mut v = v;
        v["asked"] = 1.into();
        v["healthy"] = 1.into();
        v["got"] = 1.into();
        let t: Vec<(Tone, String)> = checks(&f, Some(&v)).into_iter().map(|c| (c.tone, c.title)).collect();
        // Nothing answered (no right to forward a port): nothing is said about its health.
        let none = json!({ "asked": 0, "healthy": 0, "got": 0, "errors": ["llm-1-a: forbidden"] });
        let t0: Vec<String> = checks(&f, Some(&none)).into_iter().map(|c| c.title).collect();
        assert!(!t0.contains(&"Health".to_string()) && t0.contains(&"Couldn't ask a pod".to_string()), "{t0:?}");
        assert!(t.contains(&(Tone::Warning, "Requests are waiting".into())) && t.contains(&(Tone::Warning, "Its cache is full".into())) && t.contains(&(Tone::Success, "Health".into())), "{t:?}");
    }

    #[test]
    fn the_share_below() {
        let b = [(0.1, 10.0), (0.5, 60.0), (1.0, 100.0), (f64::INFINITY, 100.0)];
        assert!((quantile(&b, 0.5).unwrap() - 0.42).abs() < 1e-9);
        assert_eq!(quantile(&b, 1.0), Some(1.0));
        assert_eq!(quantile(&[], 0.5), None);
        assert_eq!(quantile(&[(0.1, 0.0), (f64::INFINITY, 0.0)], 0.5), None, "nothing counted: not known");
        assert_eq!(rates(&[(0, 100.0, 50.0), (10, 300.0, 150.0)]), Some((20.0, 10.0)));
        assert_eq!(rates(&[(0, 100.0, 50.0), (10, 30.0, 150.0)]), None, "it started again");
    }
}
