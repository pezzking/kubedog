//! vLLM: the parts that decide (no drawing): what a log line means, how far a start has come, what the
//! arguments mean, the figures behind the charts, the verdict and what to do, where GPUs are, and what
//! leads to a model server (KServe, an inference pool). Everything here is pure, and tested at the bottom.

use super::*;

// ---------- the log ----------

/// What a line of its log says went wrong, as one of Kubedog's own rules. Only these fixed texts are looked for,
/// and never a line that carries a request's own text.
pub(super) fn log_rule(line: &str) -> Option<&'static str> {
    let l = line.to_lowercase();
    if l.contains("received request") || (l.contains("prompt") && l.contains("request")) {
        return None;
    }
    let has = |x: &str| l.contains(x);
    if has("larger than the maximum number of tokens that can be stored in kv cache") || has("larger than the available kv cache memory") || has("estimated maximum model length is") {
        Some("model-len")
    } else if has("is greater than the derived max_model_len") {
        Some("model-len-over")
    } else if has("is larger than the number of available gpus") || (has("tensor parallel size") && has("larger than the number of")) {
        Some("tp-gpus")
    } else if has("must be divisible by tensor parallel size") || (has("must be divisible by") && has("tensor parallel")) {
        Some("tp-heads")
    } else if has("free memory on device") && has("less than desired gpu memory utilization") {
        Some("gpu-taken")
    } else if has("cuda out of memory") || has("cuda error: out of memory") || has("outofmemoryerror") || has("no available memory for the cache blocks") {
        Some("gpu-memory")
    } else if (has("no space left on device") && (has("shm") || has("shared memory"))) || has("unable to allocate shared memory") || has("unable to open shared memory object") || has("bus error") {
        Some("shm")
    } else if has("gated repo") || has("gatedrepoerror") || has("401 client error") || has("403 client error") || has("invalid user token") {
        Some("token")
    } else if has("no space left on device") {
        Some("disk")
    } else if has("repository not found") || has("repositorynotfounderror") || has("is not a valid model identifier") || has("does not appear to have a file named") {
        Some("no-model")
    } else if (has("model architectures") && has("not supported")) || (has("architecture") && has("is not supported for now")) {
        Some("arch")
    } else if has("cuda driver version is insufficient") || has("nvidia driver on your system is too old") || has("forward compatibility was attempted") || has("no kernel image is available") {
        Some("cuda-driver")
    } else if has("no cuda gpus are available") || has("found no nvidia driver") || has("failed to infer device type") {
        Some("no-gpu")
    } else if has("nccl error") || has("nccl communicator") || has("unhandled cuda error") {
        Some("nccl")
    } else if has("bfloat16 is only supported on gpus with compute capability") || has("cannot use bfloat16") {
        Some("dtype")
    } else if has("address already in use") {
        Some("port")
    } else if has("unknown quantization") || (has("quantization") && has("is not supported")) {
        Some("quant")
    } else {
        None
    }
}

/// (what is, what to do) for a rule.
pub(super) fn rule_words(rule: &str) -> (&'static str, &'static str) {
    match rule {
        "gpu-memory" => ("Out of GPU memory", "The model and its cache don't fit the GPUs it has. A lower --max-model-len, a higher --gpu-memory-utilization, more GPUs (--tensor-parallel-size) or a smaller or quantized model helps."),
        "gpu-taken" => ("Something else holds the GPU's memory", "At its start the GPU had less memory free than --gpu-memory-utilization asks for: another pod or process uses part of it. Free that GPU, or lower --gpu-memory-utilization."),
        "model-len" => ("The longest input doesn't fit its cache", "--max-model-len is more than the GPU memory left for the cache can hold. Lower it, or raise --gpu-memory-utilization."),
        "model-len-over" => ("--max-model-len is longer than the model allows", "The model was made for shorter inputs. Lower --max-model-len to what the model's config says, or set VLLM_ALLOW_LONG_MAX_MODEL_LEN=1 if you know it copes with more."),
        "tp-gpus" => ("More GPUs asked for than the pod has", "--tensor-parallel-size (times --pipeline-parallel-size) is more than the GPUs in the pod. Give the pod that many GPUs in its limits, or lower it."),
        "tp-heads" => ("The model can't be split in that many parts", "The model's attention heads must divide evenly by --tensor-parallel-size. Use a size that divides them (2, 4 or 8 usually)."),
        "shm" => ("Shared memory is too small", "GPUs of one pod talk through /dev/shm, and a pod's is small by default. Mount a memory-backed emptyDir (medium: Memory) at /dev/shm."),
        "token" => ("The model can't be downloaded: not allowed", "Hugging Face refused: the model wants a token (HF_TOKEN) of an account that accepted its terms, or the one set is wrong."),
        "disk" => ("The disk for the model is full", "No space left where the model is kept. A bigger volume for its cache, or a model that's smaller."),
        "no-model" => ("The model isn't found", "Hugging Face knows no model by this name, or the token may not see it. Check the name after `vllm serve`."),
        "arch" => ("This vLLM doesn't know the model's kind", "The model's architecture isn't supported by this version. Use a newer image tag, or check the model's name."),
        "cuda-driver" => ("The GPU driver and this image don't match", "The image's CUDA is newer than the node's driver allows, or doesn't suit the GPU. Use an image built for the node's CUDA version, or update the driver."),
        "no-gpu" => ("The pod sees no GPU", "No GPU reached the container. Check that it asks for one in its limits (nvidia.com/gpu), that the node runs NVIDIA's device plugin, and the runtime class."),
        "nccl" => ("The GPUs can't talk to each other", "NCCL, the link between GPUs, failed. Check /dev/shm, that all the GPUs are on one node, and the driver's version."),
        "dtype" => ("This GPU is too old for bfloat16", "Set --dtype half (float16), or use a newer GPU."),
        "port" => ("The port is already in use", "Something else listens on the port --port names inside the pod. Use another port, and the probes and the service with it."),
        "quant" => ("The quantization isn't supported", "This vLLM or this GPU doesn't take the --quantization named. Check its name, use a newer image, or leave it out for a model that isn't quantized."),
        _ => ("Something went wrong", "See its log."),
    }
}

/// The lines of a log that match a rule: the last one of each rule, shortened.
pub(super) fn log_findings(pod: &str, text: &str) -> Vec<Value> {
    let mut out: Vec<(&'static str, String)> = vec![];
    for line in text.lines() {
        if let Some(r) = log_rule(line) {
            out.retain(|x| x.0 != r);
            out.push((r, truncate(line.trim(), 300)));
        }
    }
    out.into_iter().map(|(r, line)| serde_json::json!({ "pod": pod, "rule": r, "line": line })).collect()
}

/// How far a start has come, from the last progress line of its log: (phase, share done, (done, of)).
/// Only numbers are taken from the line, never its text.
pub(super) fn progress_line(line: &str) -> Option<(&'static str, Option<f64>, Option<(u32, u32)>)> {
    let l = line.to_lowercase();
    // "45%|████ | 2.2G/4.9G" or "50%|███  | 2/4": the share before "%|" and the count at the end.
    let pct = l.find("%|").and_then(|i| {
        let head = &l[..i];
        let digits: String = head.chars().rev().take_while(|c| c.is_ascii_digit() || *c == '.').collect::<Vec<_>>().into_iter().rev().collect();
        digits.parse::<f64>().ok()
    });
    let of = l.rfind("| ").and_then(|i| {
        let tail = l[i + 2..].split_whitespace().next()?;
        let (a, b) = tail.split_once('/')?;
        Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))
    });
    let phase = if l.contains("loading safetensors checkpoint shards") || l.contains("loading checkpoint shards") || l.contains("loading pt checkpoint shards") {
        "weights"
    } else if pct.is_some() && (l.contains(".safetensors") || l.contains(".bin") || l.contains("fetching ") || l.contains("downloading")) {
        "download"
    } else if l.contains("loading weights took") || l.contains("model loading took") {
        "loaded"
    } else if l.contains("capturing cuda graph") || l.contains("capturing cudagraph") {
        "graphs"
    } else if l.contains("torch.compile") || l.contains("compiling a graph") || l.contains("dynamo bytecode transform") {
        "compile"
    } else if l.contains("application startup complete") || l.contains("starting vllm api server") || l.contains("uvicorn running on") {
        "up"
    } else {
        return None;
    };
    Some((phase, pct, of.filter(|_| phase == "weights" || phase == "download")))
}

/// The last progress line of a log, as one entry for the answer.
pub(super) fn log_progress(pod: &str, text: &str) -> Option<Value> {
    let (phase, pct, of) = text.lines().filter_map(progress_line).last()?;
    Some(serde_json::json!({ "pod": pod, "phase": phase, "pct": pct, "done": of.map(|x| x.0), "of": of.map(|x| x.1) }))
}

/// A progress entry in plain words, and how far (0 to 1) when it's known.
pub(super) fn progress_words(p: &Value) -> (String, Option<f64>) {
    let pct = p["pct"].as_f64().map(|x| (x / 100.0).clamp(0.0, 1.0));
    let count = match (p["done"].as_u64(), p["of"].as_u64()) {
        (Some(a), Some(b)) if b > 0 => Some(format!("{a} of {b}")),
        _ => None,
    };
    let share = pct.map(|x| format!("{:.0}%", x * 100.0));
    let tail = |a: Option<String>, b: Option<String>| a.or(b).map(|x| format!(": {x}")).unwrap_or_default();
    match p["phase"].as_str().unwrap_or("") {
        "download" => (format!("Downloading the model{}", tail(share, count)), pct),
        "weights" => (format!("Loading the weights into the GPU{}", tail(count.map(|c| format!("{c} files")), share)), pct),
        "loaded" => ("The weights are loaded, the engine is being prepared".into(), Some(0.7)),
        "compile" => ("Compiling the model for this GPU (the first start takes minutes)".into(), Some(0.8)),
        "graphs" => (format!("Preparing CUDA graphs{}", tail(share, None)), pct.map(|x| 0.85 + 0.1 * x)),
        "up" => ("The server is up, waiting for its readiness probe".into(), Some(1.0)),
        _ => ("Starting".into(), None),
    }
}

// ---------- the arguments ----------

/// The arguments that tell how it runs: (names it goes by, whether it's a switch). The first name is how it's kept.
pub(super) const FLAGS: &[(&[&str], bool)] = &[
    (&["--max-model-len"], false),
    (&["--gpu-memory-utilization", "--device-memory-utilization"], false),
    (&["--tensor-parallel-size", "-tp"], false),
    (&["--pipeline-parallel-size", "-pp"], false),
    (&["--data-parallel-size", "-dp"], false),
    (&["--max-num-seqs"], false),
    (&["--max-num-batched-tokens"], false),
    (&["--dtype"], false),
    (&["--quantization", "-q"], false),
    (&["--kv-cache-dtype"], false),
    (&["--enable-prefix-caching"], true),
    (&["--enable-chunked-prefill"], true),
    (&["--enable-lora"], true),
    (&["--lora-modules"], false),
    (&["--enforce-eager"], true),
    (&["--swap-space"], false),
    (&["--speculative-config", "--speculative-model"], false),
    (&["--reasoning-parser"], false),
    (&["--enable-auto-tool-choice"], true),
    (&["--tool-call-parser"], false),
    (&["--trust-remote-code"], true),
];

/// A length as written: 8192, 8k, 32K, 1m. None for "auto" and the like.
pub(super) fn parse_len(v: &str) -> Option<f64> {
    let v = v.trim().to_lowercase();
    let (num, mult) = match v.chars().last()? {
        'k' => (&v[..v.len() - 1], 1024.0),
        'm' => (&v[..v.len() - 1], 1024.0 * 1024.0),
        _ => (&v[..], 1.0),
    };
    num.parse::<f64>().ok().filter(|n| *n > 0.0).map(|n| n * mult)
}

fn thousands(n: f64) -> String {
    let s = format!("{:.0}", n);
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// One argument, said: (what it is, what its value means here).
pub(super) fn describe(flag: &str, value: &str) -> (&'static str, String) {
    let num = value.parse::<f64>().ok();
    let off = value == "off";
    match flag {
        "--max-model-len" => (
            "Longest request",
            match parse_len(value) {
                Some(n) => format!("One request, its input and its answer together, may be up to {} tokens (about {} words).", thousands(n), thousands(n * 0.75)),
                None => "Taken from the model's own setting.".into(),
            },
        ),
        "--gpu-memory-utilization" => (
            "Share of GPU memory",
            match num {
                Some(n) => format!("It takes {:.0}% of each GPU's memory. What the model's weights leave over is the cache for running requests: more room means more at once.", n * 100.0),
                None => "How much of each GPU's memory it takes.".into(),
            },
        ),
        "--tensor-parallel-size" => ("GPUs per copy", format!("One copy of the model is split over {value} GPUs that work together. They all have to be on the same node.")),
        "--pipeline-parallel-size" => ("Stages in a row", format!("The model's layers are split in {value} stages, one after the other. The stages may be on different nodes.")),
        "--data-parallel-size" => ("Copies in one server", format!("{value} copies of the model run side by side inside this server.")),
        "--max-num-seqs" => ("Requests at once", format!("A pod runs up to {value} requests together; more wait in a queue. Each one takes room in the cache.")),
        "--max-num-batched-tokens" => ("Tokens a step", format!("The GPU handles up to {value} tokens in one step. More gives more throughput, less gives a quicker first token.")),
        "--dtype" => (
            "Number type",
            match value {
                "auto" => "Taken from the model's own files.".to_string(),
                "half" | "float16" => "16-bit numbers: half the memory of 32-bit, works on older GPUs.".to_string(),
                "bfloat16" => "16-bit numbers that keep the range of 32-bit; needs a GPU from the A100 on.".to_string(),
                "float32" | "float" => "32-bit numbers: twice the memory, rarely worth it.".to_string(),
                v => format!("The numbers are kept as {v}."),
            },
        ),
        "--quantization" => (
            "Quantization",
            match value {
                "awq" | "awq_marlin" => "Weights are stored in 4 bits (AWQ): fits in a quarter of the memory, a little less exact.".to_string(),
                "gptq" | "gptq_marlin" => "Weights are stored in 4 or 8 bits (GPTQ): fits in much less memory, a little less exact.".to_string(),
                "fp8" => "Weights are stored in 8 bits (FP8): half the memory, needs a GPU from the H100 or L4 on.".to_string(),
                "bitsandbytes" => "Weights are squeezed to 4 or 8 bits when loaded: less memory, slower.".to_string(),
                v => format!("Weights are stored smaller ({v}): less GPU memory, a little less exact."),
            },
        ),
        "--kv-cache-dtype" => (
            "Cache number type",
            if value.starts_with("fp8") { "The cache of running requests is stored in 8 bits: twice as many tokens fit.".to_string() } else { format!("The cache is stored as {value}.") },
        ),
        "--enable-prefix-caching" => (
            "Prefix caching",
            if off { "Off: every request is worked out from its first word.".into() } else { "Requests that start the same (a system prompt) reuse earlier work: a quicker first token.".into() },
        ),
        "--enable-chunked-prefill" => (
            "Chunked prefill",
            if off { "Off: a long prompt holds up the others until it's read.".into() } else { "Long prompts are read in pieces, so others aren't held up.".into() },
        ),
        "--enable-lora" => ("LoRA adapters", "Small add-on models (adapters) can be served next to the base model.".into()),
        "--lora-modules" => ("LoRA adapters named", format!("Adapters that clients can ask for by name: {value}.")),
        "--enforce-eager" => ("No CUDA graphs", "Starts quicker and uses less memory, but answers are slower than with CUDA graphs.".into()),
        "--swap-space" => ("Swap space", format!("{value} GiB of the node's memory per GPU to park requests that were paused.")),
        "--speculative-config" => ("Speculative decoding", "A small model guesses ahead and the big one checks: quicker answers.".into()),
        "--reasoning-parser" => ("Reasoning parser", format!("Splits the model's thinking from its answer ({value}).")),
        "--enable-auto-tool-choice" => ("Tool calls", "The model may decide to call the tools a request offers.".into()),
        "--tool-call-parser" => ("Tool call format", format!("How the model's tool calls are read ({value}).")),
        "--trust-remote-code" => ("Runs the model's own code", "Code that comes with the model is run. Only for models you trust.".into()),
        _ => ("Setting", String::new()),
    }
}

/// The arguments that tell how it runs, as written, from the words of its command: (name, value).
pub(super) fn settings_of(w: &[String]) -> Vec<(&'static str, String)> {
    let mut out = vec![];
    for (names, switch) in FLAGS {
        let key = names[0];
        let off = format!("--no-{}", key.trim_start_matches("--"));
        let value = if w.iter().any(|x| *x == off) {
            Some("off".to_string())
        } else if names[0] == "--lora-modules" {
            let at = w.iter().position(|x| x == key || x.starts_with("--lora-modules="));
            at.map(|i| {
                let first = w[i].strip_prefix("--lora-modules=").map(String::from);
                let rest = w[i + 1..].iter().take_while(|x| !x.starts_with('-'));
                let all: Vec<&str> = first.iter().map(|s| s.as_str()).chain(rest.map(|s| s.as_str())).collect();
                all.iter().filter(|a| !a.starts_with('{')).map(|a| a.split('=').next().unwrap_or(a)).collect::<Vec<_>>().join(", ")
            })
        } else if *switch {
            names.iter().find(|n| w.iter().any(|x| x == *n || x.starts_with(&format!("{n}=")))).map(|n| match flag(w, n).as_deref() {
                Some("false" | "False" | "0") => "off".to_string(),
                _ => "on".to_string(),
            })
        } else if key == "--speculative-config" {
            names.iter().find(|n| w.iter().any(|x| x == *n || x.starts_with(&format!("{n}=")))).map(|_| "on".to_string())
        } else {
            flag_any(w, names)
        };
        if let Some(v) = value.filter(|v| !v.is_empty()) {
            out.push((key, v));
        }
    }
    out
}

/// One row of the settings: (how it's named, its value, what it means here).
pub(super) struct Setting {
    pub label: &'static str,
    pub flag: &'static str,
    pub value: String,
    pub meaning: String,
}

pub(super) fn setting_rows(settings: &[(&'static str, String)]) -> Vec<Setting> {
    settings
        .iter()
        .map(|(flag, value)| {
            let (label, meaning) = describe(flag, value);
            Setting { label, flag, value: value.clone(), meaning }
        })
        .collect()
}

/// The tag of an image as the version: "vllm/vllm-openai:v0.10.2" is "v0.10.2". Without a tag it's not pinned;
/// by digest only, not known.
pub(super) fn version_of(image: &str) -> Option<String> {
    let (no_digest, digest) = match image.split_once('@') {
        Some((a, _)) => (a, true),
        None => (image, false),
    };
    let tag = no_digest.rsplit_once(':').filter(|x| !x.1.contains('/')).map(|x| x.1);
    match tag {
        Some("latest") | None if !digest => Some("latest".into()),
        Some(t) => Some(t.to_string()),
        None => None,
    }
}

// ---------- GPUs ----------

/// "NVIDIA-A100-SXM4-80GB" as "A100 80GB"; "Tesla-T4" as "T4".
pub(super) fn gpu_label(product: &str) -> String {
    let noise = ["NVIDIA", "TESLA", "GEFORCE", "SXM", "SXM4", "SXM5", "PCIE", "HBM2", "HBM2E", "HBM3", "HBM3E", "NVL", "SMX", "PG506", "SHARED"];
    let parts: Vec<&str> = product.split(['-', ' ', '_']).filter(|p| !p.is_empty() && !noise.contains(&p.to_uppercase().as_str())).collect();
    if parts.is_empty() {
        product.to_string()
    } else {
        parts.join(" ")
    }
}

/// What a node offers: the kind of GPU, how many, and how many pods already hold.
#[derive(Clone, Debug, PartialEq, Default)]
pub(super) struct NodeGpu {
    pub product: String,
    pub memory_gib: Option<f64>,
    pub total: f64,
    pub used: f64,
}

impl NodeGpu {
    pub fn free(&self) -> f64 {
        (self.total - self.used).max(0.0)
    }
    /// "A100 80GB" with the memory when the product's name doesn't say it.
    pub fn kind(&self) -> String {
        let l = gpu_label(&self.product);
        match self.memory_gib {
            Some(m) if !l.to_uppercase().contains("GB") && !l.is_empty() => format!("{l} {m:.0}GB"),
            _ if l.is_empty() => "GPU".into(),
            _ => l,
        }
    }
}

/// The GPUs of every node that has some, and how many are held by pods.
pub(super) fn node_gpus(nodes: &[&Value], pods: &[&Value]) -> HashMap<String, NodeGpu> {
    let mut out = HashMap::new();
    for n in nodes {
        let total: f64 = opinfra::gpus(&n["status"]["allocatable"]).iter().map(|g| g.1).sum();
        if total <= 0.0 {
            continue;
        }
        let name = n["metadata"]["name"].as_str().unwrap_or("").to_string();
        let l = &n["metadata"]["labels"];
        let used: f64 = pods
            .iter()
            .filter(|p| p["spec"]["nodeName"].as_str() == Some(name.as_str()) && !matches!(p["status"]["phase"].as_str(), Some("Succeeded" | "Failed")))
            .map(|p| gpuwait::asked(p).iter().map(|x| x.1).sum::<f64>())
            .sum();
        let product = ["nvidia.com/gpu.product", "amd.com/gpu.product-name", "gpu.intel.com/device-id"].iter().find_map(|k| l[k].as_str()).unwrap_or("").to_string();
        let memory_gib = l["nvidia.com/gpu.memory"].as_str().and_then(|m| m.parse::<f64>().ok()).map(|m| m / 1024.0);
        out.insert(name, NodeGpu { product, memory_gib, total, used });
    }
    out
}

/// "4 x A100 80GB" for the GPUs a model server holds; `kinds` are the nodes' GPUs where its pods run.
pub(super) fn gpu_summary(count: f64, kinds: &[String]) -> String {
    let mut k: Vec<&String> = kinds.iter().collect();
    k.sort();
    k.dedup();
    let n = format!("{count:.0}");
    match k.as_slice() {
        [] => format!("{n} GPU"),
        [one] => format!("{n} × {one}"),
        many => format!("{n} GPUs ({})", many.iter().map(|s| s.as_str()).collect::<Vec<_>>().join(", ")),
    }
}

// ---------- the figures ----------

/// How long ago, at most, a reading counts as "lately" for the latency and the rates.
pub(super) const LATELY: i64 = 300;
/// And for pauses to make room.
pub(super) const PAUSES: i64 = 600;
/// And for a rate.
pub(super) const RATE: i64 = 75;

/// Where half, 95% and 99% of what a histogram counted lies.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Quant {
    pub p50: Option<f64>,
    pub p95: Option<f64>,
    pub p99: Option<f64>,
    /// Worked out from the last minutes; else from everything since the server started.
    pub lately: bool,
}

/// The value below which the share `q` of what a histogram counted lies, from its buckets (upper edge, how many up
/// to it), the way Prometheus works it out. None without counts.
pub(super) fn quantile(buckets: &[(f64, f64)], q: f64) -> Option<f64> {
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

pub(super) fn quants(b: &[(f64, f64)]) -> Quant {
    Quant { p50: quantile(b, 0.5), p95: quantile(b, 0.95), p99: quantile(b, 0.99), lately: false }
}

/// The buckets kept in an answer: [[edge, count], ...] with the last edge written as a huge number.
pub(super) fn edges(h: &Value) -> Vec<(f64, f64)> {
    h["b"].as_array().into_iter().flatten().filter_map(|e| Some((e[0].as_f64().map(|x| if x >= 1e300 { f64::INFINITY } else { x })?, e[1].as_f64()?))).collect()
}

/// What a histogram counted between two readings; None when the edges differ or it started again in between.
pub(super) fn minus(new: &[(f64, f64)], old: &[(f64, f64)]) -> Option<Vec<(f64, f64)>> {
    if new.len() != old.len() || new.is_empty() {
        return None;
    }
    let mut out = vec![];
    for (a, b) in new.iter().zip(old) {
        if a.0 != b.0 && !(a.0.is_infinite() && b.0.is_infinite()) || a.1 < b.1 {
            return None;
        }
        out.push((a.0, a.1 - b.1));
    }
    Some(out)
}

/// The oldest reading within `span` seconds of the newest one (not the newest itself).
fn base(trail: &[(i64, Value)], span: i64) -> Option<&(i64, Value)> {
    let (last, rest) = trail.split_last()?;
    rest.iter().find(|x| last.0 - x.0 <= span)
}

/// A histogram's figures: lately when two readings a few minutes apart count something new, else since the start.
pub(super) fn quant_now(trail: &[(i64, Value)], key: &str) -> Quant {
    let Some(last) = trail.last() else { return Quant::default() };
    let now = edges(&last.1[key]);
    if let Some(b) = base(trail, LATELY) {
        if let Some(d) = minus(&now, &edges(&b.1[key])).filter(|d| d.last().map(|x| x.1 > 0.0).unwrap_or(false)) {
            return Quant { lately: true, ..quants(&d) };
        }
    }
    quants(&now)
}

/// A gauge over the readings, oldest first; readings without it are left out.
pub(super) fn gauge_series(trail: &[(i64, Value)], key: &str) -> Vec<f64> {
    trail.iter().filter_map(|x| x.1[key].as_f64()).collect()
}

/// A counter's rate per second between each two readings; a pod that started again leaves a gap, which is left out.
pub(super) fn rate_series(trail: &[(i64, Value)], key: &str) -> Vec<f64> {
    trail
        .windows(2)
        .filter_map(|w| {
            let (dt, a, b) = ((w[1].0 - w[0].0) as f64, w[0].1[key].as_f64()?, w[1].1[key].as_f64()?);
            (dt > 0.0 && b >= a).then(|| (b - a) / dt)
        })
        .collect()
}

/// What a counter gained over the readings within `span` seconds of the newest, and the seconds that covers. A pod
/// that started again leaves a gap (its counter fell), which is left out.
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

/// A rate over the last minute or so.
pub(super) fn rate_now(trail: &[(i64, Value)], key: &str) -> Option<f64> {
    let (sum, secs) = gained(trail, key, RATE);
    (secs > 0.0).then(|| sum / secs)
}

/// A percentile of a histogram over the readings: each point is the last few readings together.
pub(super) fn quant_series(trail: &[(i64, Value)], key: &str, q: f64) -> Vec<f64> {
    (1..trail.len())
        .filter_map(|i| {
            let from = i.saturating_sub(3);
            let d = minus(&edges(&trail[i].1[key]), &edges(&trail[from].1[key]))?;
            quantile(&d, q)
        })
        .collect()
}

/// What a counter gained within `span` seconds; None without two readings in it.
pub(super) fn counted(trail: &[(i64, Value)], key: &str, span: i64) -> Option<f64> {
    let (sum, secs) = gained(trail, key, span);
    (secs > 0.0).then_some(sum)
}

/// Everything the page says about how busy it is, from the readings kept.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Load {
    pub running: Option<f64>,
    pub waiting: Option<f64>,
    /// The fullest pod's cache, 0 to 1.
    pub kv: Option<f64>,
    pub kv_tokens: Option<f64>,
    pub gen_rate: Option<f64>,
    pub prompt_rate: Option<f64>,
    pub first: Quant,
    pub token: Quant,
    pub whole: Quant,
    pub queue: Quant,
    /// The share of prompt tokens found in the prefix cache, 0 to 1.
    pub prefix: Option<f64>,
    /// Pauses to make room since it started, and in the last ten minutes (None with one reading).
    pub paused: Option<f64>,
    pub paused_lately: Option<f64>,
    pub answered: Option<f64>,
    pub generated: Option<f64>,
    pub prompted: Option<f64>,
    /// Seconds the readings cover.
    pub span: i64,
}

/// None when no reading holds anything about how busy it is.
pub(super) fn load(trail: &[(i64, Value)]) -> Option<Load> {
    let last = &trail.last()?.1;
    if last["got"].as_u64().unwrap_or(0) == 0 {
        return None;
    }
    let n = |k: &str| last[k].as_f64();
    let prefix = match (counted(trail, "prefix_hits", LATELY), counted(trail, "prefix_queries", LATELY)) {
        (Some(h), Some(q)) if q > 0.0 => Some(h / q),
        _ => match (n("prefix_hits"), n("prefix_queries")) {
            (Some(h), Some(q)) if q > 0.0 => Some(h / q),
            _ => n("prefix_rate"),
        },
    };
    Some(Load {
        running: n("running"),
        waiting: n("waiting"),
        kv: n("kv"),
        kv_tokens: n("kv_tokens"),
        gen_rate: rate_now(trail, "generated"),
        prompt_rate: rate_now(trail, "prompted"),
        first: quant_now(trail, "first_token"),
        token: quant_now(trail, "token"),
        whole: quant_now(trail, "whole"),
        queue: quant_now(trail, "queue"),
        prefix,
        paused: n("preemptions"),
        paused_lately: counted(trail, "preemptions", PAUSES),
        answered: n("answered"),
        generated: n("generated"),
        prompted: n("prompted"),
        span: trail.first().map(|f| last_time(trail) - f.0).unwrap_or(0),
    })
}

fn last_time(trail: &[(i64, Value)]) -> i64 {
    trail.last().map(|x| x.0).unwrap_or(0)
}

/// Seconds as the page says them: "310 ms", "1.2 s", "14 s".
pub(super) fn secs(s: f64) -> String {
    if s < 1.0 {
        format!("{:.0} ms", s * 1000.0)
    } else if s < 10.0 {
        format!("{s:.1} s")
    } else {
        format!("{s:.0} s")
    }
}

/// A count with spaces: 12 400.
pub(super) fn spaced(n: f64) -> String {
    thousands(n)
}

/// A rate of tokens: "1 240", "86", "0.4".
pub(super) fn per_second(x: f64) -> String {
    if x >= 10.0 {
        thousands(x)
    } else if x >= 0.05 {
        format!("{x:.1}")
    } else {
        "0".into()
    }
}

/// The lines of the small charts, oldest first.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Series {
    pub running: Vec<f64>,
    pub waiting: Vec<f64>,
    pub kv: Vec<f64>,
    pub generated: Vec<f64>,
    pub prompted: Vec<f64>,
    pub first_p50: Vec<f64>,
    pub first_p95: Vec<f64>,
    pub token_p50: Vec<f64>,
    pub whole_p50: Vec<f64>,
}

pub(super) fn series(trail: &[(i64, Value)]) -> Series {
    Series {
        running: gauge_series(trail, "running"),
        waiting: gauge_series(trail, "waiting"),
        kv: gauge_series(trail, "kv"),
        generated: rate_series(trail, "generated"),
        prompted: rate_series(trail, "prompted"),
        first_p50: quant_series(trail, "first_token", 0.5),
        first_p95: quant_series(trail, "first_token", 0.95),
        token_p50: quant_series(trail, "token", 0.5),
        whole_p50: quant_series(trail, "whole", 0.5),
    }
}

// ---------- the verdict ----------

/// Where a model server stands, in a word.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum State {
    Serving,
    Near,
    Over,
    Idle,
    Starting,
    Placing,
    Partly,
    Broken,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Serving => "Serving",
            State::Near => "Near its limit",
            State::Over => "Over its limit",
            State::Idle => "Idle",
            State::Starting => "Starting",
            State::Placing => "Waiting for a GPU",
            State::Partly => "Partly down",
            State::Broken => "Broken",
        }
    }
    pub fn tone(self) -> Tone {
        match self {
            State::Serving => Tone::Success,
            State::Near | State::Placing | State::Partly => Tone::Warning,
            State::Over | State::Broken => Tone::Danger,
            State::Idle => Tone::Muted,
            State::Starting => Tone::Info,
        }
    }
}

/// What the page says first: a state, a line, why, and what to do.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Verdict {
    pub state: State,
    pub headline: String,
    pub why: Vec<String>,
    pub todo: Vec<String>,
}

fn requests(n: f64) -> String {
    face::many(n.round() as i64, "request")
}

fn minutes(secs: i64) -> String {
    kube::human_duration(secs.max(1))
}

/// A server's findings in its log: (pod, rule, line).
pub(super) fn findings(data: Option<&Value>) -> Vec<(String, String, String)> {
    data.map(|v| v["found"].as_array().into_iter().flatten().map(|x| (x["pod"].as_str().unwrap_or("").to_string(), x["rule"].as_str().unwrap_or("").to_string(), x["line"].as_str().unwrap_or("").to_string())).collect()).unwrap_or_default()
}

/// Whether a pod's container has started and keeps stopping.
fn crashing(state: &str) -> bool {
    matches!(state, "CrashLoopBackOff" | "Error" | "OOMKilled" | "ImagePullBackOff" | "ErrImagePull" | "CreateContainerConfigError" | "RunContainerError" | "StartError")
}

/// How the model server stands, from its pods (`f`), what was asked of them (`data`) and the figures (`load`).
/// `placing` is why a pod that can't be placed waits, when it's known.
pub(super) fn verdict(f: &Found, data: Option<&Value>, load: Option<&Load>, allowed: bool, placing: Option<&str>) -> Verdict {
    let (up, all) = (f.pods.iter().filter(|p| p.ready).count(), f.pods.len());
    let found = findings(data);
    let not_up: Vec<&Pod> = f.pods.iter().filter(|p| !p.ready).collect();
    let sets = |name: &str| f.settings.iter().find(|s| s.0 == name).map(|s| s.1.clone());
    let mut todo: Vec<String> = vec![];
    let mut why: Vec<String> = vec![];
    if up == 0 {
        if let Some((pod, rule, line)) = found.first() {
            let (title, what) = rule_words(rule);
            let _ = line;
            return Verdict { state: State::Broken, headline: format!("Not serving: {}", lower(title)), why: vec![format!("Its log, in {pod}, says so.")], todo: vec![what.to_string()] };
        }
        if not_up.iter().any(|p| crashing(&p.state)) {
            let worst = not_up.iter().find(|p| crashing(&p.state)).map(|p| p.state.as_str()).unwrap_or("");
            let restarts: i64 = not_up.iter().map(|p| p.restarts).sum();
            let mut why = vec![format!("{} {}{}.", if not_up.len() == 1 { "Its pod is" } else { "Its pods are" }, worst, if restarts > 0 { format!(", restarted {} times", restarts) } else { String::new() })];
            let mut todo = vec![];
            if worst == "OOMKilled" {
                todo.push("The node's memory (RAM) ran out while the model loaded: raise the container's memory limit.".to_string());
            } else if worst == "ImagePullBackOff" || worst == "ErrImagePull" {
                todo.push("The image can't be pulled: check its name and tag, and the pull secret. See the pod's Events.".to_string());
            } else if allowed {
                todo.push("Kubedog found no known message in its log: open a pod and read its log and events.".to_string());
            } else {
                todo.push("Let Kubedog look inside: it reads the last lines of the log of pods that aren't ready, for known error messages.".to_string());
            }
            if let (true, Some((s, probe))) = (restarts > 0, f.patience) {
                if s < 600 {
                    why.push(format!("Its {probe} probe gives a pod {s} s to start: loading a large model often takes longer."));
                    todo.push("Give it a startup probe with more time (failureThreshold times periodSeconds above 10 minutes for big models).".to_string());
                }
            }
            return Verdict { state: State::Broken, headline: format!("Not serving: 0 of {all} ready, {worst}"), why, todo };
        }
        if not_up.iter().any(|p| p.state == "Unschedulable") {
            let mut why = vec![];
            why.push(match placing {
                Some(p) if !p.is_empty() => format!("No node takes it: {}.", p.trim_end_matches('.')),
                _ if f.gpus > 0.0 => format!("Each pod asks for {:.0} GPU: no node has that many free, or its taint isn't tolerated.", f.gpus),
                _ => "No node takes the pods.".to_string(),
            });
            return Verdict {
                state: State::Placing,
                headline: format!("Not serving yet: {} to be placed on a node", if not_up.len() == 1 { "its pod waits".to_string() } else { format!("{} pods wait", not_up.len()) }),
                why,
                todo: vec!["Free a GPU, add a node with GPUs, or lower the GPUs a pod asks for. See the pod's Scheduling tab.".to_string()],
            };
        }
        // Starting: a progress, when its log gave one.
        let progress = data.and_then(|v| v["progress"].as_array()).and_then(|a| a.first()).map(progress_words);
        let mut why = vec![format!("{} of {all} {} ready; loading a large model takes minutes.", up, if all == 1 { "pod is" } else { "pods are" })];
        if let Some(s) = not_up.first().map(|p| p.state.as_str()).filter(|s| !s.is_empty() && *s != "Not ready") {
            why.push(format!("Its pod says: {s}."));
        }
        if !allowed {
            todo.push("Let Kubedog look inside to see how far the start has come.".to_string());
        }
        return Verdict { state: State::Starting, headline: format!("Starting: {}", progress.map(|p| lower(&p.0)).unwrap_or_else(|| "loading the model".into())), why, todo };
    }
    // At least one pod serves.
    if up < all {
        why.push(format!("{} of {all} pods aren't ready: {}.", all - up, { let mut s: Vec<String> = not_up.iter().map(|p| if p.state.is_empty() { "not ready".to_string() } else { p.state.clone() }).collect(); s.sort(); s.dedup(); s.join(", ") }));
    }
    let Some(l) = load else {
        todo.push(if allowed { "Its metrics didn't answer: how busy it is isn't known.".to_string() } else { "Look inside to see how busy it is.".to_string() });
        let state = if up < all { State::Partly } else { State::Serving };
        return Verdict { state, headline: format!("Serving: {up} of {all} {} ready", if all == 1 { "pod" } else { "pods" }), why, todo: if allowed { vec![] } else { todo } };
    };
    let (running, waiting, kv) = (l.running.unwrap_or(0.0), l.waiting.unwrap_or(0.0), l.kv);
    let paused = l.paused_lately.unwrap_or(0.0) > 0.0;
    if running < 0.5 && waiting < 0.5 {
        let head = match kv {
            Some(k) if k > 0.0 => format!("Idle: no request right now, cache {:.0}% full", k * 100.0),
            _ => "Idle: no request right now".to_string(),
        };
        return Verdict { state: if up < all { State::Partly } else { State::Idle }, headline: head, why, todo };
    }
    let full = kv.map(|k| k >= 0.95).unwrap_or(false);
    let nearly = kv.map(|k| k >= 0.8).unwrap_or(false);
    let slow = l.first.p95.map(|s| s > 5.0).unwrap_or(false);
    let (state, words) = if waiting >= 1.0 && (full || paused) {
        (State::Over, "over its limit")
    } else if waiting >= 1.0 || nearly || paused || full || slow {
        (State::Near, "near its limit")
    } else if kv.map(|k| k >= 0.6).unwrap_or(false) {
        (State::Serving, "busy, with room left")
    } else {
        (State::Serving, "plenty of room")
    };
    let head = format!("Serving {}, {} waiting, {}: {words}", requests(running), if waiting < 0.5 { "none".to_string() } else { format!("{waiting:.0}") }, kv.map(|k| format!("cache {:.0}% full", k * 100.0)).unwrap_or_else(|| "cache not known".to_string()));
    let seqs = sets("--max-num-seqs").and_then(|s| s.parse::<f64>().ok());
    let per_pod = running / up.max(1) as f64;
    if waiting >= 1.0 && nearly {
        why.push(format!("{} wait for room in the cache.", requests(waiting)));
        todo.push("Add a replica, or lower --max-num-seqs so fewer run at once. To give the cache more room: raise --gpu-memory-utilization, lower --max-model-len, or spread the model over more GPUs.".to_string());
    } else if waiting >= 1.0 {
        match seqs.filter(|s| per_pod >= s * 0.9) {
            Some(s) => {
                why.push(format!("Each pod runs {per_pod:.0} at once, which is its --max-num-seqs ({s:.0}); the rest wait."));
                todo.push("Raise --max-num-seqs if the GPU keeps up (the cache has room), or add a replica.".to_string());
            }
            None => {
                why.push(format!("{} wait while the cache has room: the GPU's speed is the limit.", requests(waiting)));
                todo.push("Add a replica. A smaller or quantized model answers faster on the same GPU.".to_string());
            }
        }
    }
    if paused {
        why.push(format!("{} were paused to make room in the last {}.", face::many(l.paused_lately.unwrap_or(0.0) as i64, "request"), minutes(PAUSES)));
        todo.push("Raise --gpu-memory-utilization, lower --max-model-len or --max-num-seqs, or add GPUs (--tensor-parallel-size). Each paused request is worked out again.".to_string());
    }
    if full && waiting < 1.0 && !paused {
        why.push("The cache is full: new requests will start to wait.".to_string());
        todo.push("Lower --max-num-seqs or --max-model-len, raise --gpu-memory-utilization, or add a replica.".to_string());
    }
    if slow {
        why.push(format!("The first token takes up to {} for 95% of requests.", secs(l.first.p95.unwrap_or(0.0))));
        if sets("--enable-prefix-caching").is_none() {
            todo.push("If many prompts start the same way, --enable-prefix-caching makes their first token quicker.".to_string());
        }
    }
    if up == 1 && (waiting >= 1.0 || nearly) {
        why.push("Only one replica serves.".to_string());
    }
    if up < all {
        state_down(&mut why);
    }
    Verdict { state: if up < all && state == State::Serving { State::Partly } else { state }, headline: head, why, todo }
}

fn state_down(_why: &mut [String]) {}

fn lower(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        // Names such as --max-model-len and GPU stay as they are.
        Some(f) if f.is_uppercase() && !s.starts_with("GPU") && !s.starts_with("NCCL") && !s.starts_with("CUDA") => f.to_lowercase().chain(c).collect(),
        _ => s.to_string(),
    }
}

// ---------- what leads to it ----------

/// Something that sends requests to a model server, or runs it: (what it is, its name, in words, tone) and where it
/// opens (the kind's name, its namespace, its name).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Link {
    pub what: &'static str,
    pub name: String,
    pub ns: String,
    pub note: String,
    pub tone: Tone,
    /// The custom kind it opens as; None for what has no page of its own.
    pub open: Option<&'static str>,
}

fn label<'a>(labels: &'a Value, k: &str) -> Option<&'a str> {
    labels[k].as_str()
}

/// What runs or leads to the pods of a model server: KServe's services, an inference pool in front of them, and
/// what llm-d and AIBrix say about them in their labels. `kinds` pairs a kind's name with its objects.
pub(super) fn links(pod_labels: &Value, ns: &str, kinds: &[(&'static str, Vec<Value>)]) -> Vec<Link> {
    let mut out = vec![];
    for (kind, items) in kinds {
        for o in items.iter().filter(|o| o["metadata"]["namespace"].as_str().unwrap_or("") == ns || *kind == "clusterservingruntimes.serving.kserve.io") {
            let name = o["metadata"]["name"].as_str().unwrap_or("").to_string();
            match *kind {
                "inferenceservices.serving.kserve.io" | "llminferenceservices.serving.kserve.io" => {
                    let llm = *kind == "llminferenceservices.serving.kserve.io";
                    let mine = if llm { label(pod_labels, "app.kubernetes.io/name") == Some(name.as_str()) && label(pod_labels, "app.kubernetes.io/part-of").map(|p| p.contains("llminferenceservice")).unwrap_or(false) } else { label(pod_labels, "serving.kserve.io/inferenceservice") == Some(name.as_str()) };
                    if !mine {
                        continue;
                    }
                    let ready = pod::cond(o, "Ready");
                    let (tone, mut note) = match ready.map(|c| c["status"].as_str().unwrap_or("")) {
                        Some("True") => (Tone::Success, "Ready".to_string()),
                        Some(_) => (Tone::Warning, format!("Not ready{}", ready.and_then(|c| c["message"].as_str().or(c["reason"].as_str())).map(|m| format!(": {}", truncate(m, 120))).unwrap_or_default())),
                        None => (Tone::Muted, "state not known".to_string()),
                    };
                    if let Some(u) = o["status"]["url"].as_str() {
                        note.push_str(&format!(", address {u}"));
                    }
                    let runtime = o["spec"]["predictor"]["model"]["runtime"].as_str().filter(|r| !r.is_empty());
                    if let Some(r) = runtime {
                        note.push_str(&format!(", runs on the serving runtime {r}"));
                    }
                    out.push(Link { what: if llm { "KServe LLMInferenceService" } else { "KServe InferenceService" }, name, ns: ns.into(), note, tone, open: Some(if llm { "llminferenceservices.serving.kserve.io" } else { "inferenceservices.serving.kserve.io" }) });
                    // The runtime it names, when its object can be read.
                    if let Some(r) = runtime {
                        for (rk, what) in [("servingruntimes.serving.kserve.io", "KServe ServingRuntime"), ("clusterservingruntimes.serving.kserve.io", "KServe ClusterServingRuntime")] {
                            let cluster = rk.starts_with("cluster");
                            let there = kinds.iter().filter(|x| x.0 == rk).flat_map(|x| x.1.iter()).any(|x| x["metadata"]["name"].as_str() == Some(r) && (cluster || x["metadata"]["namespace"].as_str() == Some(ns)));
                            if there {
                                out.push(Link { what, name: r.to_string(), ns: if cluster { String::new() } else { ns.into() }, note: "the runtime that runs it".into(), tone: Tone::Info, open: Some(rk) });
                            }
                        }
                    }
                }
                "inferencepools.inference.networking.k8s.io" | "inferencepools.inference.networking.x-k8s.io" => {
                    let sel = if o["spec"]["selector"].is_object() { &o["spec"]["selector"] } else { continue };
                    if sel.as_object().map(|m| m.is_empty()).unwrap_or(true) || !podnet::selector_matches(sel, pod_labels) {
                        continue;
                    }
                    let picker = o["spec"]["endpointPickerRef"]["name"].as_str().or(o["spec"]["extensionRef"]["name"].as_str());
                    out.push(Link {
                        what: "Inference pool",
                        name,
                        ns: ns.into(),
                        note: format!("sends requests to these pods{}", picker.map(|p| format!(", the endpoint picker is {p}")).unwrap_or_default()),
                        tone: Tone::Info,
                        open: Some(if *kind == "inferencepools.inference.networking.k8s.io" { "inferencepools.inference.networking.k8s.io" } else { "inferencepools.inference.networking.x-k8s.io" }),
                    });
                }
                _ => {}
            }
        }
    }
    if let Some(role) = label(pod_labels, "llm-d.ai/role") {
        out.push(Link { what: "llm-d", name: role.to_string(), ns: ns.into(), note: format!("labelled by llm-d as {role}"), tone: Tone::Info, open: None });
    }
    if let Some(m) = label(pod_labels, "model.aibrix.ai/name") {
        out.push(Link { what: "AIBrix", name: m.to_string(), ns: ns.into(), note: "labelled by AIBrix as this model".into(), tone: Tone::Info, open: None });
    }
    out
}

/// The OpenAI-style address inside the cluster that a service gives: "http://chat.ml.svc:8000/v1".
pub(super) fn service_address(svc: &Value, pod_port: u16) -> Option<String> {
    let ports = svc["spec"]["ports"].as_array()?;
    let pick = ports.iter().find(|p| p["targetPort"].as_u64() == Some(pod_port as u64)).or_else(|| ports.iter().find(|p| p["port"].as_u64() == Some(pod_port as u64))).or_else(|| ports.first())?;
    let port = pick["port"].as_u64()?;
    let (name, ns) = (svc["metadata"]["name"].as_str()?, svc["metadata"]["namespace"].as_str()?);
    Some(format!("http://{name}.{ns}.svc{}/v1", if port == 80 { String::new() } else { format!(":{port}") }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn snap(t: i64, v: Value) -> (i64, Value) {
        (t, v)
    }

    fn buckets(counts: &[(f64, f64)]) -> Value {
        json!({ "b": counts.iter().map(|(le, n)| json!([if le.is_infinite() { f64::MAX } else { *le }, n])).collect::<Vec<_>>() })
    }

    #[test]
    fn the_share_below() {
        let b = [(0.1, 10.0), (0.5, 60.0), (1.0, 100.0), (f64::INFINITY, 100.0)];
        assert!((quantile(&b, 0.5).unwrap() - 0.42).abs() < 1e-9);
        assert_eq!(quantile(&b, 1.0), Some(1.0));
        assert_eq!(quantile(&[], 0.5), None);
        assert_eq!(quantile(&[(0.1, 0.0), (f64::INFINITY, 0.0)], 0.5), None, "nothing counted: not known");
        let q = quants(&b);
        assert!(q.p99.unwrap() > q.p95.unwrap() && q.p95.unwrap() > q.p50.unwrap());
    }

    #[test]
    fn quantiles_lately_and_since_the_start() {
        let h = |a: f64, b: f64, c: f64| buckets(&[(0.1, a), (1.0, b), (f64::INFINITY, c)]);
        // Since the start everything was quick; in the last minutes everything was slow.
        let trail = vec![snap(0, json!({ "first_token": h(100.0, 100.0, 100.0) })), snap(100, json!({ "first_token": h(100.0, 100.0, 100.0) })), snap(200, json!({ "first_token": h(100.0, 150.0, 150.0) }))];
        let lately = quant_now(&trail, "first_token");
        assert!(lately.lately && lately.p50.unwrap() > 0.1, "{lately:?}");
        // A pod that started again (counts fell): since the start of what's there.
        let reset = vec![snap(0, json!({ "first_token": h(100.0, 100.0, 100.0) })), snap(100, json!({ "first_token": h(10.0, 20.0, 20.0) }))];
        let q = quant_now(&reset, "first_token");
        assert!(!q.lately && q.p50.is_some());
        // Nothing new in the last minutes: what's known since the start, and said so.
        let still = vec![snap(0, json!({ "first_token": h(5.0, 9.0, 10.0) })), snap(100, json!({ "first_token": h(5.0, 9.0, 10.0) }))];
        assert!(!quant_now(&still, "first_token").lately);
        assert_eq!(quant_now(&[], "first_token"), Quant::default());
        // A number as large as the last edge is the end of the line again.
        assert!(edges(&h(1.0, 2.0, 3.0)).last().unwrap().0.is_infinite());
        assert_eq!(minus(&[(1.0, 5.0)], &[(1.0, 6.0)]), None);
    }

    #[test]
    fn rates_and_series() {
        let t = |s: i64, gen: f64| snap(s, json!({ "generated": gen, "running": s as f64 / 10.0, "got": 1 }));
        let trail = vec![t(0, 0.0), t(15, 300.0), t(30, 900.0), t(45, 50.0), t(60, 350.0)];
        // The fall at 45 is a pod that started again: no rate for it.
        assert_eq!(rate_series(&trail, "generated"), vec![20.0, 40.0, 20.0]);
        assert_eq!(gauge_series(&trail, "running"), vec![0.0, 1.5, 3.0, 4.5, 6.0]);
        assert_eq!(rate_now(&trail, "generated"), Some(1200.0 / 45.0), "the fall is left out");
        assert_eq!(rate_now(&trail[..1], "generated"), None);
        // Over the last ten minutes' worth.
        let l = load(&trail).unwrap();
        assert_eq!(l.running, Some(6.0));
        assert_eq!(counted(&trail, "generated", 100), Some(1200.0));
        assert_eq!(counted(&trail, "generated", 20), Some(300.0), "only the readings within the span");
    }

    #[test]
    fn the_lines_of_the_charts() {
        let t = |s: i64, run: f64, gen: f64| snap(s, json!({ "got": 1, "running": run, "waiting": 0.0, "kv": run / 10.0, "generated": gen, "first_token": buckets(&[(0.1, s as f64), (1.0, 2.0 * s as f64), (f64::INFINITY, 2.0 * s as f64)]) }));
        let s = series(&[t(0, 1.0, 0.0), t(15, 2.0, 150.0), t(30, 4.0, 450.0), t(45, 3.0, 600.0), t(60, 5.0, 900.0)]);
        assert_eq!(s.running, vec![1.0, 2.0, 4.0, 3.0, 5.0]);
        assert_eq!(s.kv.last(), Some(&0.5));
        assert_eq!(s.generated, vec![10.0, 20.0, 10.0, 20.0]);
        assert_eq!(s.first_p50.len(), 4);
        assert!(s.first_p95.iter().all(|x| *x <= 1.0 && *x > 0.0));
        assert!(series(&[]).running.is_empty());
    }

    #[test]
    fn prefix_hits_and_pauses() {
        let t = |s: i64, h: f64, q: f64, p: f64| snap(s, json!({ "got": 1, "prefix_hits": h, "prefix_queries": q, "preemptions": p }));
        let l = load(&[t(0, 0.0, 0.0, 2.0), t(100, 60.0, 100.0, 5.0)]).unwrap();
        assert_eq!((l.prefix, l.paused, l.paused_lately), (Some(0.6), Some(5.0), Some(3.0)));
        // One reading: since the start, and no "lately".
        let one = load(&[t(0, 30.0, 40.0, 0.0)]).unwrap();
        assert_eq!((one.prefix, one.paused_lately), (Some(0.75), None));
        assert!(load(&[snap(0, json!({ "got": 0 }))]).is_none());
        let gauge = load(&[snap(0, json!({ "got": 1, "prefix_rate": 0.4 }))]).unwrap();
        assert_eq!(gauge.prefix, Some(0.4), "the older gauge");
    }

    #[test]
    fn log_rules_old_and_new() {
        let rule = |l: &str| log_rule(l);
        assert_eq!(rule("torch.OutOfMemoryError: CUDA out of memory. Tried to allocate 2.00 GiB"), Some("gpu-memory"));
        assert_eq!(rule("ValueError: No available memory for the cache blocks. Try increasing"), Some("gpu-memory"));
        assert_eq!(rule("ValueError: Free memory on device (21.5/79.2 GiB) on startup is less than desired GPU memory utilization (0.9, 71.3 GiB)."), Some("gpu-taken"));
        assert_eq!(rule("ValueError: To serve at least one request with the models's max seq len (131072), (16.00 GiB KV cache is needed, which is larger than the available KV cache memory (8.50 GiB)."), Some("model-len"));
        assert_eq!(rule("ValueError: User-specified max_model_len (65536) is greater than the derived max_model_len (max_position_embeddings=32768)"), Some("model-len-over"));
        assert_eq!(rule("ValueError: World size (4) is larger than the number of available GPUs (1) in this node."), Some("tp-gpus"));
        assert_eq!(rule("ValueError: Total number of attention heads (32) must be divisible by tensor parallel size (3)."), Some("tp-heads"));
        assert_eq!(rule("RuntimeError: unable to open shared memory object </psm_1> in read-write mode: No space left on device (28)"), Some("shm"));
        assert_eq!(rule("OSError: [Errno 28] No space left on device"), Some("disk"));
        assert_eq!(rule("Cannot access gated repo for url https://example.com/x"), Some("token"));
        assert_eq!(rule("OSError: example/none is not a local folder and is not a valid model identifier listed on 'https://huggingface.co/models'"), Some("no-model"));
        assert_eq!(rule("ValueError: Model architectures ['FooForCausalLM'] are not supported for now."), Some("arch"));
        assert_eq!(rule("RuntimeError: The NVIDIA driver on your system is too old (found version 11040)."), Some("cuda-driver"));
        assert_eq!(rule("RuntimeError: No CUDA GPUs are available"), Some("no-gpu"));
        assert_eq!(rule("RuntimeError: NCCL error: unhandled cuda error"), Some("nccl"));
        assert_eq!(rule("ValueError: Bfloat16 is only supported on GPUs with compute capability of at least 8.0. Your Tesla T4 GPU has compute capability 7.5."), Some("dtype"));
        assert_eq!(rule("OSError: [Errno 98] error while attempting to bind on address ('0.0.0.0', 8000): address already in use"), Some("port"));
        assert_eq!(rule("ValueError: Unknown quantization method: foo"), Some("quant"));
        assert_eq!(rule("INFO: 192.0.2.7 - POST /v1/chat/completions 200"), None);
        // A line that carries a request's own text is never read, whatever else it says.
        assert_eq!(rule("INFO Received request cmpl-1: prompt: 'tell me about CUDA out of memory', params: x"), None);
        assert_eq!(rule("prompt: 'cuda out of memory' request id 5"), None);
        // Every rule has its words.
        for r in ["gpu-memory", "gpu-taken", "model-len", "model-len-over", "tp-gpus", "tp-heads", "shm", "token", "disk", "no-model", "arch", "cuda-driver", "no-gpu", "nccl", "dtype", "port", "quant"] {
            assert_ne!(rule_words(r).0, "Something went wrong", "{r}");
        }
        let f = log_findings("llm-1", "a\nCUDA out of memory\nb\nCUDA out of memory again\nNo CUDA GPUs are available\n");
        assert_eq!(f.iter().map(|x| x["rule"].as_str().unwrap()).collect::<Vec<_>>(), vec!["gpu-memory", "no-gpu"]);
        assert!(f[0]["line"].as_str().unwrap().contains("again"), "the last of each rule");
    }

    #[test]
    fn how_far_a_start_has_come() {
        let l = "model-00002-of-00004.safetensors:  45%|████▌     | 2.2G/4.9G [00:30<00:40, 60MB/s]";
        assert_eq!(progress_line(l), Some(("download", Some(45.0), None)));
        let l = "Loading safetensors checkpoint shards:  50% Completed | 2/4 [00:20<00:20, 10.1s/it]";
        // No "%|" in this form: the count says how far.
        assert_eq!(progress_line(l).map(|x| x.0), Some("weights"));
        let l = "Loading safetensors checkpoint shards:  50%|█████     | 2/4 [00:20<00:20, 10.1s/it]";
        assert_eq!(progress_line(l), Some(("weights", Some(50.0), Some((2, 4)))));
        assert_eq!(progress_line("INFO model_runner.py:1123] Loading weights took 14.2 seconds").map(|x| x.0), Some("loaded"));
        assert_eq!(progress_line("Capturing CUDA graph shapes:  40%|████      | 14/35").map(|x| (x.0, x.1)), Some(("graphs", Some(40.0))));
        assert_eq!(progress_line("INFO: Application startup complete.").map(|x| x.0), Some("up"));
        assert_eq!(progress_line("INFO: 192.0.2.7 - POST /v1/chat/completions 200"), None);
        let log = "x\nFetching 8 files:  25%|██▌       | 2/8 [00:01<00:03]\nLoading weights took 3 s\nCapturing CUDA graph shapes:  10%|█ | 3/35\n";
        let p = log_progress("llm-1", log).unwrap();
        assert_eq!(p["phase"], "graphs");
        assert_eq!(progress_words(&p), ("Preparing CUDA graphs: 10%".to_string(), Some(0.86)));
        let w = progress_words(&json!({ "phase": "weights", "pct": 50.0, "done": 2, "of": 4 }));
        assert_eq!((w.0.as_str(), w.1), ("Loading the weights into the GPU: 2 of 4 files", Some(0.5)));
        let d = progress_words(&json!({ "phase": "download", "pct": 45.0 }));
        assert_eq!(d.0, "Downloading the model: 45%");
        assert!(log_progress("p", "nothing\nhere\n").is_none());
    }

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn what_the_arguments_mean() {
        let w = words("vllm serve example/chat-7b --max-model-len 8k --gpu-memory-utilization=0.9 -tp 2 --enable-prefix-caching --no-enable-chunked-prefill --quantization awq --lora-modules a=/x/a b=/x/b --enable-lora --api-key SECRET --reasoning-parser qwen3 --speculative-config {\"model\":\"x\"}");
        let s = settings_of(&w);
        let get = |k: &str| s.iter().find(|x| x.0 == k).map(|x| x.1.as_str());
        assert_eq!(get("--max-model-len"), Some("8k"));
        assert_eq!(get("--gpu-memory-utilization"), Some("0.9"));
        assert_eq!(get("--tensor-parallel-size"), Some("2"));
        assert_eq!(get("--enable-prefix-caching"), Some("on"));
        assert_eq!(get("--enable-chunked-prefill"), Some("off"));
        assert_eq!(get("--lora-modules"), Some("a, b"), "names of adapters, not their paths");
        assert_eq!(get("--speculative-config"), Some("on"));
        assert!(get("--api-key").is_none() && !format!("{s:?}").contains("SECRET"), "the key's value is kept nowhere");
        assert!(get("--enable-lora").is_some() && get("--max-num-seqs").is_none());
        let m = |f: &str, v: &str| describe(f, v);
        assert_eq!(m("--max-model-len", "8k").1, "One request, its input and its answer together, may be up to 8 192 tokens (about 6 144 words).");
        assert!(m("--gpu-memory-utilization", "0.9").1.starts_with("It takes 90% of each GPU's memory"));
        assert!(m("--tensor-parallel-size", "4").1.starts_with("One copy of the model is split over 4 GPUs"));
        assert_eq!(m("--quantization", "awq").0, "Quantization");
        assert!(m("--dtype", "bfloat16").1.contains("A100"));
        assert!(m("--enable-prefix-caching", "off").1.starts_with("Off"));
        assert!(m("--max-num-seqs", "64").1.contains("64 requests"));
        assert_eq!(m("--max-model-len", "auto").1, "Taken from the model's own setting.");
        for (names, _) in FLAGS {
            assert_ne!(describe(names[0], "1").0, "Setting", "{}", names[0]);
        }
        assert_eq!((parse_len("32K"), parse_len("1m"), parse_len("auto"), parse_len("-1")), (Some(32768.0), Some(1048576.0), None, None));
        assert_eq!(setting_rows(&s).iter().map(|r| r.flag).next(), Some("--max-model-len"));
    }

    #[test]
    fn versions_and_gpu_names() {
        assert_eq!(version_of("vllm/vllm-openai:v0.10.2").as_deref(), Some("v0.10.2"));
        assert_eq!(version_of("registry.example.com:5000/ml/vllm").as_deref(), Some("latest"), "a registry's port isn't a tag");
        assert_eq!(version_of("vllm/vllm-openai:latest").as_deref(), Some("latest"));
        assert_eq!(version_of("example.com/vllm@sha256:abc"), None);
        assert_eq!(version_of("example.com/vllm:v1@sha256:abc").as_deref(), Some("v1"));
        for (p, l) in [("NVIDIA-A100-SXM4-80GB", "A100 80GB"), ("NVIDIA-H100-80GB-HBM3", "H100 80GB"), ("NVIDIA-L4", "L4"), ("Tesla-T4", "T4"), ("NVIDIA-GeForce-RTX-4090", "RTX 4090"), ("NVIDIA-A10G", "A10G")] {
            assert_eq!(gpu_label(p), l, "{p}");
        }
        let g = NodeGpu { product: "NVIDIA-L40S".into(), memory_gib: Some(45.0), total: 4.0, used: 3.0 };
        assert_eq!((g.kind().as_str(), g.free()), ("L40S 45GB", 1.0));
        assert_eq!(gpu_summary(4.0, &["A100 80GB".into(), "A100 80GB".into()]), "4 × A100 80GB");
        assert_eq!(gpu_summary(2.0, &[]), "2 GPU");
        assert_eq!(gpu_summary(3.0, &["A100 80GB".into(), "L4".into()]), "3 GPUs (A100 80GB, L4)");
    }

    #[test]
    fn gpus_on_the_nodes() {
        let node = |n: &str, gpus: &str, product: &str| json!({ "metadata": { "name": n, "labels": { "nvidia.com/gpu.product": product } }, "status": { "allocatable": { "nvidia.com/gpu": gpus, "cpu": "32" } } });
        let pod = |n: &str, gpus: &str, phase: &str| json!({ "metadata": { "name": "p" }, "spec": { "nodeName": n, "containers": [{ "name": "c", "resources": { "limits": { "nvidia.com/gpu": gpus } } }] }, "status": { "phase": phase } });
        let (a, b, c) = (node("gpu-1", "8", "NVIDIA-A100-SXM4-80GB"), node("cpu-1", "0", ""), pod("gpu-1", "3", "Running"));
        let done = pod("gpu-1", "4", "Succeeded");
        let m = node_gpus(&[&a, &b], &[&c, &done]);
        assert_eq!(m.len(), 1);
        assert_eq!((m["gpu-1"].total, m["gpu-1"].used, m["gpu-1"].free()), (8.0, 3.0, 5.0));
    }

    fn found(args: &[&str], gpus: f64, pods: Vec<Pod>) -> Found {
        let w: Vec<String> = args.iter().map(|s| s.to_string()).collect();
        Found {
            id: PgId { ctx: "c".into(), ns: "ml".into(), name: "chat".into() },
            model: "example/chat-7b".into(),
            served: String::new(),
            pods,
            port: 8000,
            settings: settings_of(&w),
            gpus,
            gpu_kind: "nvidia.com/gpu".into(),
            key: false,
            token: None,
            patience: None,
            image: "vllm/vllm-openai:v0.10.2".into(),
            labels: Value::Null,
        }
    }

    fn up(n: &str) -> Pod {
        Pod { name: n.into(), node: "gpu-1".into(), ready: true, restarts: 0, state: String::new(), gpus: 1.0, container: "llm".into(), made: None }
    }

    fn down(n: &str, state: &str, restarts: i64) -> Pod {
        Pod { ready: false, state: state.into(), restarts, ..up(n) }
    }

    fn l(running: f64, waiting: f64, kv: f64) -> Load {
        Load { running: Some(running), waiting: Some(waiting), kv: Some(kv), ..Default::default() }
    }

    #[test]
    fn the_verdict_in_words() {
        let f = found(&["--max-num-seqs", "16"], 1.0, vec![up("a"), up("b")]);
        let v = verdict(&f, None, Some(&l(14.0, 3.0, 0.82)), true, None);
        assert_eq!(v.headline, "Serving 14 requests, 3 waiting, cache 82% full: near its limit");
        assert_eq!(v.state, State::Near);
        assert!(v.todo[0].contains("--max-num-seqs") && v.todo[0].contains("--gpu-memory-utilization"), "{:?}", v.todo);
        // Plenty of room.
        let v = verdict(&f, None, Some(&l(2.0, 0.0, 0.2)), true, None);
        assert_eq!((v.state, v.headline.as_str()), (State::Serving, "Serving 2 requests, none waiting, cache 20% full: plenty of room"));
        assert!(v.todo.is_empty());
        // Busy with room left; a single request is "1 request".
        assert_eq!(verdict(&f, None, Some(&l(1.0, 0.0, 0.7)), true, None).headline, "Serving 1 request, none waiting, cache 70% full: busy, with room left");
        // Waiting while the cache has room: the limit is the number of requests at once.
        let v = verdict(&f, None, Some(&l(32.0, 5.0, 0.4)), true, None);
        assert_eq!(v.state, State::Near);
        assert!(v.why[0].contains("its --max-num-seqs (16)") && v.todo[0].starts_with("Raise --max-num-seqs"), "{v:?}");
        // Waiting and a full cache: over its limit.
        let v = verdict(&f, None, Some(&l(32.0, 9.0, 0.99)), true, None);
        assert_eq!(v.state, State::Over);
        // Pauses to make room, lately.
        let mut p = l(10.0, 0.0, 0.5);
        p.paused_lately = Some(4.0);
        let v = verdict(&f, None, Some(&p), true, None);
        assert_eq!(v.state, State::Near);
        assert!(v.why.iter().any(|w| w.starts_with("4 requests were paused")) && v.todo.iter().any(|t| t.contains("--gpu-memory-utilization")), "{v:?}");
        // Idle.
        let v = verdict(&f, None, Some(&l(0.0, 0.0, 0.0)), true, None);
        assert_eq!((v.state, v.headline.as_str()), (State::Idle, "Idle: no request right now"));
        // A slow first token.
        let mut s = l(3.0, 0.0, 0.3);
        s.first.p95 = Some(7.0);
        let v = verdict(&f, None, Some(&s), true, None);
        assert!(v.why[0].contains("7.0 s") && v.todo[0].contains("--enable-prefix-caching"), "{v:?}");
        // Not asked: no figure is made up.
        let v = verdict(&f, None, None, false, None);
        assert_eq!((v.state, v.headline.as_str(), v.todo.as_slice()), (State::Serving, "Serving: 2 of 2 pods ready", &["Look inside to see how busy it is.".to_string()][..]));
    }

    #[test]
    fn the_verdict_when_it_does_not_run() {
        // Broken: what its log says first.
        let f = found(&[], 1.0, vec![down("a", "CrashLoopBackOff", 4)]);
        let data = json!({ "found": log_findings("a", "CUDA out of memory\n") });
        let v = verdict(&f, Some(&data), None, true, None);
        assert_eq!((v.state, v.headline.as_str()), (State::Broken, "Not serving: out of GPU memory"));
        assert!(v.todo[0].contains("--max-model-len"));
        // Crashing with nothing known: it says what to do, by whether Kubedog may look.
        let v = verdict(&f, None, None, false, None);
        assert_eq!(v.state, State::Broken);
        assert!(v.headline.contains("crashloopbackoff") || v.headline.contains("CrashLoopBackOff"), "{}", v.headline);
        assert!(v.todo[0].starts_with("Let Kubedog look inside"));
        let mut slow = f.clone();
        slow.patience = Some((60, "liveness"));
        let v = verdict(&slow, None, None, true, None);
        assert!(v.why.iter().any(|w| w.contains("liveness probe gives a pod 60 s")) && v.todo.iter().any(|t| t.contains("startup probe")), "{v:?}");
        // The node's memory.
        let oom = found(&[], 1.0, vec![down("a", "OOMKilled", 2)]);
        assert!(verdict(&oom, None, None, true, None).todo[0].contains("memory (RAM)"));
        // Not placed.
        let lost = found(&[], 2.0, vec![down("a", "Unschedulable", 0)]);
        let v = verdict(&lost, None, None, true, Some("all 8 nvidia.com/gpu on 2 nodes it may use are taken"));
        assert_eq!(v.state, State::Placing);
        assert!(v.why[0].starts_with("No node takes it: all 8") && v.headline.starts_with("Not serving yet: its pod waits"), "{v:?}");
        let v = verdict(&lost, None, None, true, None);
        assert!(v.why[0].contains("asks for 2 GPU"));
        // Starting, with the progress of its log.
        let boot = found(&[], 1.0, vec![down("a", "Not ready", 0)]);
        let data = json!({ "progress": [{ "pod": "a", "phase": "weights", "pct": 50.0, "done": 2, "of": 4 }] });
        let v = verdict(&boot, Some(&data), None, true, None);
        assert_eq!((v.state, v.headline.as_str()), (State::Starting, "Starting: loading the weights into the GPU: 2 of 4 files"));
        assert_eq!(verdict(&boot, None, None, true, None).headline, "Starting: loading the model");
        // Some pods down, the others serve.
        let part = found(&[], 1.0, vec![up("a"), down("b", "CrashLoopBackOff", 3)]);
        let v = verdict(&part, None, Some(&l(1.0, 0.0, 0.1)), true, None);
        assert_eq!(v.state, State::Partly);
        assert!(v.why[0].starts_with("1 of 2 pods aren't ready: CrashLoopBackOff"), "{v:?}");
        // The words of a state.
        assert_eq!((State::Over.word(), State::Over.tone(), State::Starting.tone()), ("Over its limit", Tone::Danger, Tone::Info));
    }

    #[test]
    fn what_leads_to_it() {
        let pod = json!({ "serving.kserve.io/inferenceservice": "chat", "app.kubernetes.io/name": "x", "llm-d.ai/role": "decode", "model.aibrix.ai/name": "chat-7b" });
        let isvc = json!({ "metadata": { "name": "chat", "namespace": "ml" }, "spec": { "predictor": { "model": { "runtime": "vllm-runtime" } } }, "status": { "url": "https://chat.example.com", "conditions": [{ "type": "Ready", "status": "True" }] } });
        let other = json!({ "metadata": { "name": "other", "namespace": "ml" } });
        let elsewhere = json!({ "metadata": { "name": "chat", "namespace": "staging" } });
        let pool = json!({ "metadata": { "name": "pool", "namespace": "ml" }, "spec": { "selector": { "matchLabels": { "llm-d.ai/role": "decode" } }, "endpointPickerRef": { "name": "picker" } } });
        let not_mine = json!({ "metadata": { "name": "p2", "namespace": "ml" }, "spec": { "selector": { "app": "nothing" } } });
        let runtime = json!({ "metadata": { "name": "vllm-runtime", "namespace": "ml" } });
        let kinds = vec![("inferenceservices.serving.kserve.io", vec![isvc, other, elsewhere]), ("servingruntimes.serving.kserve.io", vec![runtime]), ("inferencepools.inference.networking.k8s.io", vec![pool, not_mine])];
        let l = links(&pod, "ml", &kinds);
        assert_eq!(l.iter().map(|x| (x.what, x.name.as_str())).collect::<Vec<_>>(), vec![("KServe InferenceService", "chat"), ("KServe ServingRuntime", "vllm-runtime"), ("Inference pool", "pool"), ("llm-d", "decode"), ("AIBrix", "chat-7b")]);
        assert!(l[0].note.contains("Ready") && l[0].note.contains("https://chat.example.com") && l[0].note.contains("vllm-runtime") && l[0].tone == Tone::Success, "{}", l[0].note);
        assert!(l[2].note.contains("endpoint picker is picker") && l[2].open.is_some());
        assert!(l[4].open.is_none());
        assert!(links(&Value::Null, "ml", &kinds).is_empty(), "no labels, no link");
        // A service that isn't ready says why.
        let bad = json!({ "metadata": { "name": "chat", "namespace": "ml" }, "status": { "conditions": [{ "type": "Ready", "status": "False", "message": "revision failed" }] } });
        let l = links(&pod, "ml", &[("inferenceservices.serving.kserve.io", vec![bad])]);
        assert_eq!(l[0].tone, Tone::Warning);
        assert!(l[0].note.starts_with("Not ready: revision failed"));
    }

    #[test]
    fn the_address_inside() {
        let svc = |ports: Value| json!({ "metadata": { "name": "chat", "namespace": "ml" }, "spec": { "ports": ports } });
        assert_eq!(service_address(&svc(json!([{ "port": 80, "targetPort": 8000 }])), 8000).as_deref(), Some("http://chat.ml.svc/v1"));
        assert_eq!(service_address(&svc(json!([{ "port": 9090, "targetPort": 9090 }, { "port": 8000, "targetPort": 8000 }])), 8000).as_deref(), Some("http://chat.ml.svc:8000/v1"));
        assert_eq!(service_address(&svc(json!([{ "port": 8080, "targetPort": "http" }])), 8000).as_deref(), Some("http://chat.ml.svc:8080/v1"), "a named port: the only one");
        assert_eq!(service_address(&svc(json!([])), 8000), None);
    }
}
