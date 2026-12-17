//! Redis and Valkey (in-memory stores, run as pods): which there are, whether they're up, how they're set up and why
//! one is in trouble. Found by their image or their `redis-server` / `valkey-server` command, whether an operator
//! made them or not; how busy they are is asked of the exporter next to them (`redis_exporter`, port 9121, no login)
//! and only after the person agrees. Kubedog never connects to Redis itself and never reads a key, a value or a
//! password: only whether a password is set.
//!
//! This file finds the instances, asks the exporter, and gathers what a page needs. `judge` decides (the rules, what
//! the arguments mean, the figures), `view` draws. The page is the Redis operator's page: the instances found by their
//! pods come first, and what an operator made without a pod to show is listed under them.

use super::pg::{Check, PgId};
use super::*;

mod judge;
mod view;

use judge::{Finding, Load, Series, Svc, Verdict};

/// How many answers are kept for the charts (one every 15 seconds or so).
pub(super) const TRAIL: usize = 120;

/// Instances asked at once on the front page, and at most this many are looked after there.
const FRONT_BUSY: usize = 3;
const FRONT_MAX: usize = 12;

/// The port redis_exporter listens on when nothing says otherwise.
const EXPORTER_PORT: u16 = 9121;

/// What a pod is for in an instance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Role {
    /// A data holder whose part isn't told (a plain StatefulSet of copies).
    Server,
    Primary,
    Replica,
    Sentinel,
    Cluster,
}

/// Whether a password is set, from the pod's own settings. The password is never kept.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Password {
    /// Set, and where it comes from in words ("secret cache-auth", "its arguments").
    Set(String),
    /// Said to be empty on purpose (`ALLOW_EMPTY_PASSWORD=yes`).
    Open,
    /// None in its arguments or settings (a mounted config file isn't read).
    NotSeen,
}

/// One pod of an instance.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Pod {
    name: String,
    node: String,
    ready: bool,
    restarts: i64,
    /// Why it isn't ready, in Kubernetes' own word ("Pending", "CrashLoopBackOff", "OOMKilled"…).
    state: String,
    role: Role,
    /// The container that runs Redis (for its log).
    container: String,
    /// When it was made (seconds), when known.
    made: Option<i64>,
    /// The persistent volume claims its Redis container mounts, and whether it mounts the node's disk or a scratch
    /// folder (which a new pod doesn't keep).
    claims: Vec<String>,
    host: bool,
    scratch: bool,
    /// Its Redis was killed for memory once (and runs again).
    oom: bool,
    /// The port of the exporter in it, when there is one.
    exporter: Option<u16>,
    labels: Value,
}

/// How it's set, from its arguments as written. Never a password.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Settings {
    pub maxmemory: Option<f64>,
    pub policy: Option<String>,
    pub appendonly: Option<bool>,
    /// `--save` as written; empty means off.
    pub save: Option<String>,
    /// A config file named in its arguments (which Kubedog doesn't read).
    pub conf: Option<String>,
}

/// One instance found among the pods: the pods of one name, with their parts (primary, replicas, sentinels…).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Found {
    pub(super) id: PgId,
    valkey: bool,
    image: String,
    pods: Vec<Pod>,
    port: u16,
    /// The port of its exporter.
    exporter: Option<u16>,
    settings: Settings,
    /// The memory limit of a pod's Redis container.
    memory_limit: Option<f64>,
    password: Password,
    /// The operator's own object that made it ("RedisFailover", "cache"), when its workload says so.
    made_by: Option<(String, String)>,
    /// Each pod has a sentinel next to Redis.
    guarded: bool,
}

impl Found {
    fn name(&self) -> &'static str {
        if self.valkey { "Valkey" } else { "Redis" }
    }
}

/// Everything a container is started with, word by word: its command, its arguments and the extra flags some images
/// take from an environment variable. An empty argument stays as an empty word, and quotes round a word are gone.
fn tokens(c: &Value) -> Vec<String> {
    let mut out = vec![];
    let args = c["command"].as_array().into_iter().flatten().chain(c["args"].as_array().into_iter().flatten()).filter_map(|x| x.as_str());
    let extra = c["env"].as_array().into_iter().flatten().filter(|e| e["name"].as_str().map(|n| n.ends_with("_EXTRA_FLAGS")).unwrap_or(false)).filter_map(|e| e["value"].as_str());
    for x in args.chain(extra) {
        if x.trim().is_empty() {
            out.push(String::new());
        } else {
            out.extend(x.split_whitespace().map(|t| t.trim_matches(|c| c == '"' || c == '\'').to_string()));
        }
    }
    out
}

/// A container that is the Prometheus exporter for Redis or Valkey.
fn is_exporter(c: &Value) -> bool {
    let name = c["name"].as_str().unwrap_or("").to_lowercase();
    let img = judge::image_name(c["image"].as_str().unwrap_or(""));
    let ours = |s: &str| s.contains("redis") || s.contains("valkey");
    (img.contains("exporter") && ours(&img)) || (name.contains("exporter") && (ours(&name) || ours(&img))) || tokens(c).iter().any(|t| matches!(t.rsplit('/').next(), Some("redis_exporter" | "redis-exporter" | "valkey_exporter")))
}

/// The exporter in a pod: its container and its port.
fn exporter_of(p: &Value) -> Option<(String, u16)> {
    let c = p["spec"]["containers"].as_array()?.iter().find(|c| is_exporter(c))?;
    let w = tokens(c);
    let listen = judge::flag(&w, "--web.listen-address").or_else(|| c["env"].as_array().into_iter().flatten().find(|e| e["name"] == "REDIS_EXPORTER_WEB_LISTEN_ADDRESS").and_then(|e| e["value"].as_str().map(String::from)));
    let port = listen.and_then(|l| l.rsplit(':').next().and_then(|p| p.parse().ok())).or_else(|| {
        c["ports"].as_array().into_iter().flatten().find(|p| p["name"].as_str().map(|n| n.contains("metrics") || n.contains("exporter")).unwrap_or(false)).and_then(|p| p["containerPort"].as_u64()).map(|p| p as u16)
    });
    Some((c["name"].as_str().unwrap_or("").to_string(), port.unwrap_or(EXPORTER_PORT)))
}

/// Images that are a Redis or a Valkey server by their name (the last part of the repository), and the programs that
/// are one when an image is kept under another name.
const SERVERS: [&str; 9] = ["redis", "valkey", "redis-stack", "redis-stack-server", "redis-cluster", "redis-sentinel", "valkey-cluster", "valkey-sentinel", "valkey-bundle"];
const PROGRAMS: [&str; 4] = ["redis-server", "valkey-server", "redis-sentinel", "valkey-sentinel"];

/// The container that runs Redis or Valkey: by its image's name, or, for an image kept under another name, by its
/// command. The exporter, an operator, a web client and the like aren't one.
fn server(p: &Value) -> Option<&Value> {
    p["spec"]["containers"].as_array().into_iter().flatten().find(|c| {
        if is_exporter(c) {
            return false;
        }
        let by_image = SERVERS.contains(&judge::image_name(c["image"].as_str().unwrap_or("")).as_str());
        by_image || tokens(c).iter().any(|t| PROGRAMS.contains(&t.rsplit('/').next().unwrap_or("")))
    })
}

/// Whether a pod has a sentinel next to its Redis.
fn guarded(p: &Value, server: &Value) -> bool {
    p["spec"]["containers"].as_array().into_iter().flatten().any(|c| {
        c["name"] != server["name"] && !is_exporter(c) && (judge::image_name(c["image"].as_str().unwrap_or("")).ends_with("sentinel") || tokens(c).iter().any(|t| t == "--sentinel" || t.rsplit('/').next().map(|b| b.ends_with("sentinel")).unwrap_or(false)))
    })
}

fn settings_of(w: &[String], env: &dyn Fn(&str) -> Option<String>) -> Settings {
    let on = |v: String| match v.to_lowercase().as_str() {
        "yes" | "true" | "1" | "on" => Some(true),
        "no" | "false" | "0" | "off" => Some(false),
        _ => None,
    };
    let save = judge::flag_rest(w, "--save").or_else(|| env("REDIS_RDB_POLICY_DISABLED").or_else(|| env("VALKEY_RDB_POLICY_DISABLED")).filter(|v| v == "yes").map(|_| String::new()));
    Settings {
        maxmemory: judge::flag(w, "--maxmemory").and_then(|m| judge::parse_memory(&m)),
        policy: judge::flag(w, "--maxmemory-policy"),
        appendonly: judge::flag(w, "--appendonly").and_then(on).or_else(|| env("REDIS_AOF_ENABLED").or_else(|| env("VALKEY_AOF_ENABLED")).and_then(on)),
        save,
        conf: w.iter().find(|t| t.ends_with(".conf") && !t.starts_with('-')).cloned(),
    }
}

fn pod_of(p: &Value, c: &Value, role: Role) -> Pod {
    let cname = c["name"].as_str().unwrap_or("");
    let statuses = p["status"]["containerStatuses"].as_array();
    let st = statuses.into_iter().flatten().find(|s| s["name"] == cname);
    let ready = p["status"]["conditions"].as_array().into_iter().flatten().any(|c| c["type"] == "Ready" && c["status"] == "True");
    let unscheduled = p["status"]["conditions"].as_array().into_iter().flatten().any(|c| c["type"] == "PodScheduled" && c["status"] == "False");
    let state = if ready {
        String::new()
    } else if unscheduled {
        "Unschedulable".to_string()
    } else {
        let own = st.map(|s| (&s["state"]["waiting"]["reason"], &s["lastState"]["terminated"]["reason"], &s["state"]["terminated"]["reason"]));
        let other = statuses.into_iter().flatten().find(|s| s["name"] != cname && s["ready"] == false).and_then(|s| s["name"].as_str());
        match own {
            // What ended the run before says more than "CrashLoopBackOff".
            Some((_, Value::String(last), _)) if last == "OOMKilled" => last.clone(),
            Some((Value::String(w), _, _)) => w.clone(),
            Some((_, _, Value::String(t))) => t.clone(),
            // Its Redis is well; another container of the pod (the exporter) isn't.
            _ if st.map(|s| s["ready"] == true).unwrap_or(false) && other.is_some() => format!("{} not ready", other.unwrap_or("")),
            _ => p["status"]["phase"].as_str().filter(|x| *x != "Running").unwrap_or("Not ready").to_string(),
        }
    };
    // Which volumes its Redis container mounts: claims it keeps data on, the node's disk, a scratch folder.
    let mounted: Vec<&str> = c["volumeMounts"].as_array().into_iter().flatten().filter_map(|m| m["name"].as_str()).collect();
    let vols: Vec<&Value> = p["spec"]["volumes"].as_array().into_iter().flatten().filter(|v| v["name"].as_str().map(|n| mounted.contains(&n)).unwrap_or(false)).collect();
    Pod {
        name: p["metadata"]["name"].as_str().unwrap_or("").into(),
        node: p["spec"]["nodeName"].as_str().unwrap_or("").into(),
        ready,
        restarts: st.and_then(|s| s["restartCount"].as_i64()).unwrap_or(0),
        state,
        role,
        container: cname.into(),
        made: p["metadata"]["creationTimestamp"].as_str().and_then(kube::parse_time),
        claims: vols.iter().filter_map(|v| v["persistentVolumeClaim"]["claimName"].as_str().map(String::from)).collect(),
        host: vols.iter().any(|v| v["hostPath"].is_object()),
        scratch: vols.iter().any(|v| v["emptyDir"].is_object() || v["ephemeral"].is_object()),
        oom: st.map(|s| s["lastState"]["terminated"]["reason"] == "OOMKilled" && s["restartCount"].as_i64().unwrap_or(0) > 0).unwrap_or(false),
        exporter: exporter_of(p).map(|e| e.1),
        labels: p["metadata"]["labels"].clone(),
    }
}

/// The operator's object that made a pod's workload (a RedisFailover, a Redis...), when it says so.
fn made_by(p: &Value, workload: &str, owners: &[&Value]) -> Option<(String, String)> {
    let outside = |o: &Value| o["kind"].as_str().is_some() && !o["apiVersion"].as_str().unwrap_or("").starts_with("apps/") && !matches!(o["kind"].as_str(), Some("Job" | "ReplicaSet"));
    let o = &p["metadata"]["ownerReferences"][0];
    if outside(o) && !o["apiVersion"].as_str().unwrap_or("").starts_with("batch/") {
        return Some((o["kind"].as_str()?.into(), o["name"].as_str()?.into()));
    }
    let ns = p["metadata"]["namespace"].as_str();
    let w = owners.iter().find(|w| w["metadata"]["name"].as_str() == Some(workload) && w["metadata"]["namespace"].as_str() == ns)?;
    w["metadata"]["ownerReferences"].as_array()?.iter().find(|o| outside(o)).and_then(|o| Some((o["kind"].as_str()?.into(), o["name"].as_str()?.into())))
}

/// The instances among the pods: the pods of one name, as `base_name` reads it, in one namespace. `owners` are the
/// StatefulSets and Deployments, to see which were made by an operator (an instance an operator made is the same
/// instance, not another one).
fn find(ctx: &str, pods: &[Value], owners: &[&Value]) -> Vec<Found> {
    let mut out: Vec<Found> = vec![];
    // Whether what an instance is described by came from a sentinel: a data pod describes it better.
    let mut sentinel_made: Vec<bool> = vec![];
    for p in pods.iter().filter(|p| !matches!(p["status"]["phase"].as_str(), Some("Succeeded" | "Failed"))) {
        let Some(c) = server(p) else { continue };
        let m = &p["metadata"];
        let (ns, name) = (m["namespace"].as_str().unwrap_or(""), m["name"].as_str().unwrap_or(""));
        let o = &m["ownerReferences"][0];
        let on = o["name"].as_str().unwrap_or(name);
        let workload = match o["kind"].as_str() {
            Some("ReplicaSet") => on.rsplit_once('-').map(|x| x.0).unwrap_or(on),
            Some("Job") => continue,
            _ => on,
        };
        let w = tokens(c);
        let image = c["image"].as_str().unwrap_or("");
        let role = judge::role_of(&w, image, &m["labels"], workload);
        let id = PgId { ctx: ctx.into(), ns: ns.into(), name: judge::base_name(workload) };
        let pod = pod_of(p, c, role);
        let env = |n: &str| c["env"].as_array().into_iter().flatten().find(|e| e["name"] == n).and_then(|e| e["value"].as_str().map(String::from));
        let password = judge::password_of(p);
        let describe = |f: &mut Found| {
            f.valkey = judge::image_name(image).contains("valkey") || w.iter().any(|t| t.rsplit('/').next().map(|b| b.starts_with("valkey")).unwrap_or(false));
            f.image = image.to_string();
            f.port = judge::flag(&w, "--port").or_else(|| env("REDIS_PORT")).and_then(|p| p.parse().ok()).unwrap_or(if role == Role::Sentinel { 26379 } else { 6379 });
            f.settings = settings_of(&w, &env);
            f.memory_limit = c["resources"]["limits"]["memory"].as_str().map(resources::mem_bytes).filter(|m| *m > 0.0);
        };
        match out.iter().position(|f| f.id == id) {
            Some(i) => {
                let f = &mut out[i];
                if sentinel_made[i] && role != Role::Sentinel {
                    describe(f);
                    sentinel_made[i] = false;
                }
                f.exporter = f.exporter.or(pod.exporter);
                f.guarded &= guarded(p, c);
                if f.made_by.is_none() {
                    f.made_by = made_by(p, workload, owners);
                }
                // Set beats said-empty beats not seen.
                f.password = match (&f.password, password) {
                    (Password::Set(a), _) => Password::Set(a.clone()),
                    (_, Password::Set(b)) => Password::Set(b),
                    (Password::Open, _) | (_, Password::Open) => Password::Open,
                    _ => Password::NotSeen,
                };
                f.pods.push(pod);
            }
            None => {
                let mut f = Found {
                    id,
                    valkey: false,
                    image: String::new(),
                    port: 6379,
                    exporter: pod.exporter,
                    settings: Settings::default(),
                    memory_limit: None,
                    password,
                    made_by: made_by(p, workload, owners),
                    guarded: guarded(p, c),
                    pods: vec![pod],
                };
                describe(&mut f);
                out.push(f);
                sentinel_made.push(role == Role::Sentinel);
            }
        }
    }
    for f in &mut out {
        f.pods.sort_by(|a, b| a.name.cmp(&b.name));
    }
    out.sort_by(|a, b| (&a.id.ns, &a.id.name).cmp(&(&b.id.ns, &b.id.name)));
    out
}

/// The operator's objects that have an instance of their own (namespace, name): the operator's tables leave them
/// out, so nothing is listed twice.
fn made_ones(found: &[Found]) -> HashSet<(String, String)> {
    found.iter().filter_map(|f| f.made_by.as_ref().map(|m| (f.id.ns.clone(), m.1.clone()))).collect()
}

// ---------- what the exporter says ----------

/// What's kept of the metrics of its pods: totals where they add up, the fullest pod's memory, and a line for each
/// pod. Names are the ones oliver006's redis_exporter gives (Valkey's the same); what a version doesn't give stays
/// out ("not known"). Keys are counted, never read.
fn digest(per_pod: &[(&str, Vec<silo::Metric>)]) -> Value {
    let get = |ms: &[silo::Metric], names: &[&str]| -> Option<f64> { names.iter().find_map(|n| ms.iter().find(|m| m.0 == *n).map(|m| m.2)) };
    let text = |ms: &[silo::Metric], metric: &str, key: &str| ms.iter().find(|m| m.0 == metric).map(|m| silo::label(m, key).to_string()).filter(|s| !s.is_empty());
    let mut pods: Vec<Value> = vec![];
    for (name, ms) in per_pod {
        let keys: Vec<f64> = ms.iter().filter(|m| m.0 == "redis_db_keys").map(|m| m.2).collect();
        pods.push(serde_json::json!({
            "name": name,
            "up": get(ms, &["redis_up"]),
            "role": text(ms, "redis_instance_info", "role"),
            "version": text(ms, "redis_instance_info", "redis_version"),
            "mem": get(ms, &["redis_memory_used_bytes", "redis_used_memory_bytes"]),
            "mem_max": get(ms, &["redis_memory_max_bytes", "redis_maxmemory_bytes"]),
            "clients": get(ms, &["redis_connected_clients"]),
            "blocked": get(ms, &["redis_blocked_clients"]),
            "commands": get(ms, &["redis_commands_processed_total"]),
            "hits": get(ms, &["redis_keyspace_hits_total"]),
            "misses": get(ms, &["redis_keyspace_misses_total"]),
            "evicted": get(ms, &["redis_evicted_keys_total"]),
            "rejected": get(ms, &["redis_rejected_connections_total"]),
            "keys": (!keys.is_empty()).then(|| keys.iter().sum::<f64>()),
            "slaves": get(ms, &["redis_connected_slaves"]),
            "link": get(ms, &["redis_master_link_up"]),
            "idle": get(ms, &["redis_master_last_io_seconds_ago"]),
            "uptime": get(ms, &["redis_uptime_in_seconds"]),
            "last_save": get(ms, &["redis_rdb_last_save_timestamp_seconds"]),
            "changes": get(ms, &["redis_rdb_changes_since_last_save"]),
            "save_ok": get(ms, &["redis_rdb_last_bgsave_status"]),
            "aof_ok": get(ms, &["redis_aof_last_write_status"]),
            "aof": get(ms, &["redis_aof_enabled"]),
        }));
    }
    let num = |p: &Value, k: &str| p[k].as_f64();
    let sum = |k: &str| {
        let v: Vec<f64> = pods.iter().filter_map(|p| num(p, k)).collect();
        (!v.is_empty()).then(|| v.iter().sum::<f64>())
    };
    let biggest = |k: &str| pods.iter().filter_map(|p| num(p, k)).fold(None, |a: Option<f64>, x| Some(a.map_or(x, |a| a.max(x))));
    // The fullest pod: by its share of maxmemory when it has one, else the biggest.
    let share = |p: &&Value| match (num(p, "mem"), num(p, "mem_max")) {
        (Some(m), Some(x)) if x > 0.0 => m / x,
        (Some(m), _) => m / 1e18,
        _ => -1.0,
    };
    let fullest = pods.iter().max_by(|a, b| share(a).partial_cmp(&share(b)).unwrap_or(std::cmp::Ordering::Equal));
    let failed = pods.iter().filter(|p| p["save_ok"].as_f64() == Some(0.0) || p["aof_ok"].as_f64() == Some(0.0)).count();
    serde_json::json!({
        "mem": fullest.and_then(|p| num(p, "mem")), "mem_max": fullest.and_then(|p| num(p, "mem_max")),
        "clients": sum("clients"), "blocked": sum("blocked"), "commands": sum("commands"),
        "hits": sum("hits"), "misses": sum("misses"), "evicted": sum("evicted"), "rejected": sum("rejected"),
        "keys": biggest("keys"), "slaves": biggest("slaves"),
        "last_save": biggest("last_save"), "changes": biggest("changes"), "save_failed": failed,
        "aof": pods.iter().any(|p| p["aof"].as_f64() == Some(1.0)),
        "version": pods.iter().find_map(|p| p["version"].as_str().map(String::from)),
        "pods": pods,
    })
}

/// Asks the exporter of each ready pod (six at most) for its metrics. Nothing is asked of Redis itself.
fn fetch(k: &Kubectl, f: &Found) -> Result<String, String> {
    let id = &f.id;
    let up: Vec<&Pod> = f.pods.iter().filter(|p| p.ready && p.exporter.is_some()).collect();
    let asked: Vec<&&Pod> = up.iter().take(6).collect();
    let answers: Vec<Result<(Option<Vec<silo::Metric>>, u16), String>> = std::thread::scope(|sc| {
        let hs: Vec<_> = asked
            .iter()
            .map(|p| {
                sc.spawn(move || {
                    let port = p.exporter.unwrap_or(EXPORTER_PORT);
                    let t = login::tunnel(k, &id.ctx, &id.ns, &format!("pod/{}", p.name), port)?;
                    let g = login::get(&login::Auth::None, &format!("http://{}:{}", p.name, port), &t, &["/metrics".to_string()], None)?;
                    let (code, body) = g.first().map(|x| (x.0, x.1.as_str())).unwrap_or((0, ""));
                    Ok(((code == 200).then(|| silo::metrics(body)), code))
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap_or_else(|_| Err("failed".into()))).collect()
    });
    let mut errors: Vec<String> = vec![];
    let mut metrics: Vec<(&str, Vec<silo::Metric>)> = vec![];
    let mut refused = None;
    for (p, a) in asked.iter().zip(answers) {
        match a {
            Ok((Some(m), _)) => metrics.push((p.name.as_str(), m)),
            Ok((None, code)) => refused = Some(code),
            Err(e) => errors.push(format!("{}: {e}", p.name)),
        }
    }
    let mut out = digest(&metrics);
    out["asked"] = asked.len().into();
    out["unasked"] = up.len().saturating_sub(asked.len()).into();
    out["got"] = metrics.len().into();
    out["refused"] = refused.into();
    out["errors"] = errors.into();
    Ok(out.to_string())
}

/// For the charts of the older kind: operations done so far, and memory in use.
pub(super) fn reading(v: &Value) -> (f64, f64) {
    (v["commands"].as_f64().unwrap_or(0.0), v["mem"].as_f64().unwrap_or(0.0))
}

// ---------- the page ----------

/// Everything a page says about one instance, gathered once so drawing borrows nothing of the app.
pub(super) struct Model {
    f: Found,
    /// Whether the exporter may be asked, and whether there is one to ask.
    allowed: bool,
    error: Option<String>,
    data: Option<Value>,
    load: Option<Load>,
    series: Series,
    found: Vec<Finding>,
    verdict: Verdict,
    reach: Reach,
}

/// The services in front of an instance.
pub(super) struct Reach {
    /// None when services aren't read.
    services: Option<Vec<Svc>>,
    refused: bool,
}

impl KubedogApp {
    pub(super) fn redises(&self, ctx: &str) -> Vec<Found> {
        let items = |k: Kind| self.lists.get(&Self::list_key(ctx, k)).map(|l| l.items.iter().collect::<Vec<_>>()).unwrap_or_default();
        let Some(pods) = self.lists.get(&Self::list_key(ctx, Kind::Pods)) else { return vec![] };
        let owners: Vec<&Value> = items(Kind::StatefulSets).into_iter().chain(items(Kind::Deployments)).collect();
        find(ctx, &pods.items, &owners)
    }

    /// Whether the open clusters have a Redis or a Valkey among their pods.
    pub(super) fn has_redis(&self) -> bool {
        let gen: u64 = self.active.iter().map(|c| self.lists.get(&Self::list_key(c, Kind::Pods)).map(|l| l.gen).unwrap_or(0)).sum::<u64>() + 1;
        let (at, yes) = self.redis_seen.get();
        if at == gen {
            return yes;
        }
        let yes = self.active.iter().any(|c| self.lists.get(&Self::list_key(c, Kind::Pods)).map(|l| l.items.iter().any(|p| server(p).is_some() && !matches!(p["status"]["phase"].as_str(), Some("Succeeded" | "Failed")))).unwrap_or(false));
        self.redis_seen.set((gen, yes));
        yes
    }

    fn redis_key(id: &PgId) -> String {
        format!("redis|{}|{}|{}", id.ctx, id.ns, id.name)
    }

    fn redis_found(&self, id: &PgId) -> Option<Found> {
        self.redises(&id.ctx).into_iter().find(|f| f.id == *id)
    }

    /// The instances the page shows (the open clusters, the namespaces and the search).
    fn redis_shown(&self) -> Vec<Found> {
        let search = self.search_words();
        let mut out = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            for f in self.redises(c) {
                if self.ns_ok(&f.id.ns) && (search.is_empty() || f.id.name.contains(&search) || f.id.ns.contains(&search) || f.name().to_lowercase().contains(&search)) {
                    out.push(f);
                }
            }
        }
        out
    }

    /// What the AI gets about the page: which instances there are and what Kubedog's checks say, in Kubedog's own
    /// words. No argument, no password, nothing of what is stored.
    pub(super) fn redis_facts(&self, shown: &[String]) -> Vec<(bool, String)> {
        let mut out = vec![];
        for c in shown {
            for x in self.redises(c) {
                if !self.ns_ok(&x.id.ns) || self.redis_sel.as_ref().map(|i| *i != x.id).unwrap_or(false) {
                    continue;
                }
                let up = x.pods.iter().filter(|p| p.ready).count();
                out.push((false, format!("{} {} in {}: {up} of {} pods ready", x.name(), x.id.name, x.id.ns, x.pods.len())));
                let m = self.redis_model(&x);
                out.push((false, format!("{} {}: {}", x.name(), x.id.name, m.verdict.state.word())));
                for ch in m.found.iter().filter(|c| matches!(c.tone, Tone::Danger | Tone::Warning)) {
                    out.push((false, format!("{} {}: {}", x.name(), x.id.name, ch.title)));
                }
            }
        }
        out
    }

    /// What a page needs of one instance.
    fn redis_model(&self, f: &Found) -> Model {
        let key = Self::redis_key(&f.id);
        let allowed = self.login_allowed(&key);
        let s = self.served.get(&key);
        let trail: &[(i64, Value)] = s.map(|s| &s.trail[..]).unwrap_or(&[]);
        let load = judge::load(trail);
        let series = judge::series(trail);
        let data = s.and_then(|s| s.data.clone());
        let reach = self.redis_reach(f);
        let found = judge::findings(f, data.as_ref(), load.as_ref(), reach.services.as_deref(), kube::now_secs());
        let verdict = judge::verdict(f, &found);
        Model { f: f.clone(), allowed, error: s.and_then(|s| s.error.clone()), data, load, series, found, verdict, reach }
    }

    /// The services whose selector picks its pods.
    fn redis_reach(&self, f: &Found) -> Reach {
        let (ctx, ns) = (&f.id.ctx, &f.id.ns);
        let services = self.refs(ctx, Kind::Services, ns);
        let refused = services.is_none() && self.refused(ctx, Kind::Services);
        let mine = services.map(|l| {
            l.into_iter()
                .filter(|s| s["spec"]["selector"].as_object().map(|m| !m.is_empty()).unwrap_or(false) && f.pods.iter().any(|p| podnet::selector_matches(&s["spec"]["selector"], &p.labels)))
                .map(|s| service_of(s, f.port))
                .collect()
        });
        Reach { services: mine, refused }
    }

    pub(super) fn refresh_redis(&mut self, force: bool) {
        // A picture asks nothing: made-up answers from a file, once.
        if self.screenshot.is_some() {
            let shown = match self.redis_sel.clone().and_then(|id| self.redis_found(&id)) {
                Some(f) => vec![f],
                None => self.redis_shown(),
            };
            self.redis_shot(&shown);
            return;
        }
        if let Some(f) = self.redis_sel.clone().and_then(|id| self.redis_found(&id)) {
            let key = Self::redis_key(&f.id);
            self.serve(&key, force, move |k| fetch(k, &f));
            return;
        }
        // The front page: every instance the person allowed, a few at a time and not too often.
        for f in self.redis_shown().into_iter().take(FRONT_MAX) {
            let key = Self::redis_key(&f.id);
            if f.exporter.is_none() || !self.login_allowed(&key) {
                continue;
            }
            let busy = self.served.iter().filter(|(k, s)| k.starts_with("redis|") && s.loading).count();
            let recent = self.served.get(&key).map(|s| s.loading || s.fetched.map(|t| t.elapsed() < Duration::from_secs(30)).unwrap_or(false)).unwrap_or(false);
            if busy >= FRONT_BUSY || (recent && !force) {
                continue;
            }
            self.serve(&key, force, move |k| fetch(k, &f));
        }
    }

    /// For a picture: made-up answers from the file in KUBEDOG_SHOT_REDIS, once per instance. The file is one answer
    /// (for the instance that's open), or `{"servers": {"<name>": {"trail": [answer, ...]}}}` with the readings of
    /// each instance, oldest first (an answer on its own is the one reading).
    fn redis_shot(&mut self, shown: &[Found]) {
        let Ok(file) = std::env::var("KUBEDOG_SHOT_REDIS") else { return };
        let Ok(text) = std::fs::read_to_string(file) else { return };
        let Ok(all) = serde_json::from_str::<Value>(&text) else { return };
        for f in shown {
            let key = Self::redis_key(&f.id);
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

    /// For a picture: whether what it waits for has come (with made-up answers, the answers).
    pub(super) fn redis_ready(&self) -> bool {
        if !self.has_redis() {
            return false;
        }
        if std::env::var("KUBEDOG_SHOT_REDIS").is_err() {
            return true;
        }
        let done = |f: &Found| {
            let key = Self::redis_key(&f.id);
            f.exporter.is_none() || !self.login_allowed(&key) || self.served.get(&key).map(|s| s.fetched.is_some()).unwrap_or(false)
        };
        match &self.redis_sel {
            Some(id) => self.redis_found(id).map(|f| done(&f)).unwrap_or(true),
            None => self.redis_shown().iter().all(done),
        }
    }

    /// The Redis page: the instances found by their pods, then the operator's own objects that have none.
    pub(super) fn redis_front(&mut self, ui: &mut Ui, op: &powers::Op) -> Option<podxray::Go> {
        let models: Vec<Model> = self.redis_shown().iter().map(|f| self.redis_model(f)).collect();
        let hidden = made_ones(&models.iter().map(|m| m.f.clone()).collect::<Vec<_>>());
        let operator = op.find.iter().any(|k| self.kind_items(k).is_some());
        if models.is_empty() {
            let why = self.active.iter().filter(|c| self.ctx_shown(c)).find_map(|c| self.missing(c, Kind::Pods)).unwrap_or_else(|| "No pod runs Redis or Valkey, in the namespaces that are shown.".into());
            work::said(ui, &why, TEXT_SUBTLE());
        }
        let multi = self.active.len() > 1;
        if !models.is_empty() {
            if let Some(id) = view::front(ui, &models, multi) {
                self.redis_sel = Some(id);
                self.refresh_current(false);
            }
        }
        if !operator {
            return None;
        }
        // The operator's objects, without the ones whose instance is a card above.
        let mut go = None;
        let mut shown = false;
        for key in op.find.iter().chain(op.more) {
            let Some((title, heads, mut items)) = self.kind_items(key) else { continue };
            items.retain(|i| !matches!(&i.go, Some(podxray::Go::Custom(c)) if hidden.contains(&(c.ns.clone(), c.name.clone()))));
            if items.is_empty() && !op.find.contains(key) {
                continue;
            }
            if !shown {
                dash::section(ui, "Made by an operator", "the operator's own objects; the ones that made an instance above are on its card");
                shown = true;
            }
            let mut items = self.op_filter(items);
            ops::worst_first(&mut items);
            let heads: Vec<(&str, f32)> = heads.iter().map(|h| (h.0.as_str(), h.1)).collect();
            let none = if hidden.is_empty() { "None.".to_string() } else { "None besides the ones shown above.".to_string() };
            if let Some(g) = ops::table(ui, &format!("{title} ({})", items.len()), "", &heads, &items, 60, &none) {
                go = Some(g);
            }
        }
        go
    }

    /// An instance's own page.
    pub(super) fn redis_detail(&mut self, ui: &mut Ui, id: &PgId) {
        if self.super_back(ui, id, "Redis") {
            self.redis_sel = None;
            return;
        }
        let Some(f) = self.redis_found(id) else {
            ui.label(RichText::new("Its pods aren't there any more, or aren't read yet.").color(TEXT_SUBTLE()));
            return;
        };
        let key = Self::redis_key(id);
        let m = self.redis_model(&f);
        let mut acts = view::Acts::default();
        let mut area = egui::ScrollArea::vertical().id_salt("redis-page").auto_shrink([false, false]);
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
            if !m.allowed && f.exporter.is_some() {
                self.login_card(ui, &key, &id.name, "Kubedog asks the exporter next to Redis (on its port, without a login) for its metrics: memory, clients, operations a second, hit rate, evicted keys, replication and the last save. It never connects to Redis itself and never reads a key, a value or a password.", false);
            }
            view::body(ui, &m, &mut acts);
            ui.add_space(16.0);
        });
        let sel = Selected { ctx: id.ctx.clone(), kind: Kind::Pods, ns: id.ns.clone(), name: f.pods.first().map(|p| p.name.clone()).unwrap_or_default() };
        if let Some(go) = acts.go.take() {
            self.follow(go, &sel);
        }
    }
}

/// A service as the page says it: where it's reached, and whether from outside the cluster too.
fn service_of(s: &Value, redis_port: u16) -> Svc {
    let name = s["metadata"]["name"].as_str().unwrap_or("").to_string();
    let ns = s["metadata"]["namespace"].as_str().unwrap_or("");
    let ports: Vec<&Value> = s["spec"]["ports"].as_array().into_iter().flatten().collect();
    let first = ports.iter().find(|p| p["port"].as_u64() == Some(redis_port as u64)).or(ports.first()).and_then(|p| p["port"].as_u64()).unwrap_or(redis_port as u64);
    let kind = s["spec"]["type"].as_str().unwrap_or("ClusterIP").to_string();
    let outside = match kind.as_str() {
        "LoadBalancer" => s["status"]["loadBalancer"]["ingress"][0]["ip"].as_str().or_else(|| s["status"]["loadBalancer"]["ingress"][0]["hostname"].as_str()).map(String::from).or(Some("address not given yet".into())),
        "NodePort" => ports.iter().find_map(|p| p["nodePort"].as_u64()).map(|n| format!("port {n} on every node")),
        _ => None,
    };
    Svc {
        address: format!("{name}.{ns}.svc:{first}"),
        ports: ports.iter().filter_map(|p| p["port"].as_u64().map(|x| x.to_string())).collect::<Vec<_>>().join(", "),
        headless: s["spec"]["clusterIP"].as_str() == Some("None"),
        name,
        kind,
        outside,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn pod(name: &str, owner: (&str, &str), containers: Vec<Value>, ready: bool) -> Value {
        let status = if ready {
            json!({ "phase": "Running", "conditions": [{ "type": "Ready", "status": "True" }], "containerStatuses": containers.iter().map(|c| json!({ "name": c["name"], "ready": true, "restartCount": 0 })).collect::<Vec<_>>() })
        } else {
            json!({ "phase": "Pending", "conditions": [{ "type": "PodScheduled", "status": "False" }] })
        };
        json!({
            "metadata": { "name": name, "namespace": "shop", "ownerReferences": [{ "kind": owner.0, "name": owner.1, "apiVersion": "apps/v1" }], "labels": { "app": "cache" } },
            "spec": { "nodeName": "node-1", "containers": containers, "volumes": [{ "name": "data", "persistentVolumeClaim": { "claimName": format!("data-{name}") } }] },
            "status": status,
        })
    }

    fn redis(image: &str) -> Value {
        json!({ "name": "redis", "image": image, "volumeMounts": [{ "name": "data", "mountPath": "/data" }] })
    }

    fn exporter() -> Value {
        json!({ "name": "exporter", "image": "oliver006/redis_exporter:v1.62.0", "ports": [{ "name": "metrics", "containerPort": 9121 }] })
    }

    #[test]
    fn finds_them_by_image_and_by_command() {
        let official = redis("redis:8.0.1-alpine");
        let valkey = json!({ "name": "valkey", "image": "valkey/valkey:9.0-alpine" });
        let bitnami = json!({ "name": "redis", "image": "docker.io/bitnami/redis:7.2.4-debian-12-r0", "env": [{ "name": "REDIS_PASSWORD", "valueFrom": { "secretKeyRef": { "name": "cache-auth", "key": "password" } } }] });
        let by_command = json!({ "name": "main", "image": "registry.example.com/team/store:3", "command": ["/usr/local/bin/redis-server", "--maxmemory", "256mb"] });
        let by_valkey_command = json!({ "name": "main", "image": "registry.example.com/team/store:3", "args": ["valkey-server", "/etc/valkey.conf"] });
        // None of these is a Redis server.
        let other = [
            json!({ "name": "exp", "image": "oliver006/redis_exporter:v1.62.0" }),
            json!({ "name": "op", "image": "quay.io/opstree/redis-operator:v0.18.0", "command": ["/operator", "manager"] }),
            json!({ "name": "ui", "image": "redis/redisinsight:2.60" }),
            json!({ "name": "web", "image": "example.com/web:1", "args": ["serve"] }),
            json!({ "name": "cli", "image": "busybox", "command": ["redis-cli", "ping"] }),
        ];
        let mut pods = vec![
            pod("cache-0", ("StatefulSet", "cache"), vec![official, exporter()], true),
            pod("sessions-0", ("StatefulSet", "sessions"), vec![valkey], true),
            pod("shop-redis-master-0", ("StatefulSet", "shop-redis-master"), vec![bitnami], true),
            pod("store-x", ("ReplicaSet", "store-7d9f"), vec![by_command], true),
            pod("vk-0", ("StatefulSet", "vk"), vec![by_valkey_command], true),
        ];
        pods.extend(other.iter().enumerate().map(|(i, c)| pod(&format!("other-{i}"), ("ReplicaSet", &format!("other{i}-1")), vec![c.clone()], true)));
        let f = find("c", &pods, &[]);
        let names: Vec<(&str, &str, &str)> = f.iter().map(|x| (x.id.name.as_str(), x.name(), x.image.as_str())).collect();
        assert_eq!(
            names,
            vec![
                ("cache", "Redis", "redis:8.0.1-alpine"),
                ("sessions", "Valkey", "valkey/valkey:9.0-alpine"),
                ("shop-redis", "Redis", "docker.io/bitnami/redis:7.2.4-debian-12-r0"),
                ("store", "Redis", "registry.example.com/team/store:3"),
                ("vk", "Valkey", "registry.example.com/team/store:3"),
            ]
        );
        let cache = &f[0];
        assert_eq!((cache.exporter, cache.pods[0].exporter, cache.pods[0].claims.clone()), (Some(9121), Some(9121), vec!["data-cache-0".to_string()]));
        assert_eq!(f[2].password, Password::Set("secret cache-auth".into()), "where it comes from, never the password");
        assert_eq!((f[3].settings.maxmemory, f[3].exporter), (Some(268435456.0), None));
        assert_eq!(f[4].settings.conf.as_deref(), Some("/etc/valkey.conf"));
        assert_eq!(f[2].pods[0].role, Role::Primary, "told by the name of its workload");
    }

    #[test]
    fn groups_the_parts_of_one_instance() {
        let sentinel = json!({ "name": "sentinel", "image": "redis:7-alpine", "command": ["redis-server", "/conf/sentinel.conf", "--sentinel"] });
        let pods = vec![
            pod("cache-master-0", ("StatefulSet", "cache-master"), vec![redis("bitnami/redis:7.2")], true),
            pod("cache-replicas-0", ("StatefulSet", "cache-replicas"), vec![redis("bitnami/redis:7.2")], true),
            pod("cache-replicas-1", ("StatefulSet", "cache-replicas"), vec![redis("bitnami/redis:7.2")], false),
            pod("cache-sentinel-abc", ("ReplicaSet", "cache-sentinel-7d9f"), vec![sentinel], true),
            // Another namespace's is another instance.
            { let mut p = pod("cache-master-0", ("StatefulSet", "cache-master"), vec![redis("redis:7")], true); p["metadata"]["namespace"] = json!("blog"); p },
            // A job's pod and a finished one aren't instances.
            pod("dump-x", ("Job", "dump"), vec![redis("redis:7")], true),
            { let mut p = pod("old-0", ("StatefulSet", "old"), vec![redis("redis:7")], true); p["status"]["phase"] = json!("Succeeded"); p },
        ];
        let f = find("c", &pods, &[]);
        assert_eq!(f.iter().map(|x| (x.id.ns.as_str(), x.id.name.as_str(), x.pods.len())).collect::<Vec<_>>(), vec![("blog", "cache", 1), ("shop", "cache", 4)]);
        let shop = &f[1];
        assert_eq!(shop.pods.iter().map(|p| p.role).collect::<Vec<_>>(), vec![Role::Primary, Role::Replica, Role::Replica, Role::Sentinel]);
        assert_eq!(judge::topology(shop), "1 primary and 2 replicas, watched by 1 sentinel");
        assert_eq!(shop.port, 6379, "what describes it is a data pod, not the sentinel");
        assert_eq!(shop.pods[2].state, "Unschedulable");
    }

    #[test]
    fn an_operators_instance_is_listed_once() {
        let own = json!({ "kind": "RedisFailover", "name": "cache", "apiVersion": "databases.example.com/v1" });
        let mut set = json!({ "metadata": { "name": "rfr-cache", "namespace": "shop", "ownerReferences": [own] } });
        let sentinel_set = json!({ "metadata": { "name": "rfs-cache", "namespace": "shop", "ownerReferences": [own] } });
        let pods = vec![
            pod("rfr-cache-0", ("StatefulSet", "rfr-cache"), vec![redis("redis:7.2-alpine")], true),
            pod("rfr-cache-1", ("StatefulSet", "rfr-cache"), vec![redis("redis:7.2-alpine")], true),
            pod("rfs-cache-7d9f-a", ("ReplicaSet", "rfs-cache-7d9f"), vec![json!({ "name": "sentinel", "image": "redis:7.2-alpine", "command": ["redis-server", "/redis/sentinel.conf", "--sentinel"] })], true),
        ];
        // Without the workloads it's still one instance, named alike; it just isn't known to be the operator's.
        let alone = find("c", &pods, &[]);
        assert_eq!((alone.len(), alone[0].id.name.as_str(), alone[0].made_by.clone()), (1, "cache", None));
        set["metadata"]["labels"] = json!({});
        let f = find("c", &pods, &[&set, &sentinel_set]);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].made_by, Some(("RedisFailover".to_string(), "cache".to_string())));
        assert!(made_ones(&f).contains(&("shop".to_string(), "cache".to_string())), "its own object is left out of the operator's table");
        // A pod an operator owns directly says so itself.
        let mut direct = pod("cache-0", ("StatefulSet", "cache"), vec![redis("redis:7")], true);
        direct["metadata"]["ownerReferences"] = json!([{ "kind": "Redis", "name": "cache", "apiVersion": "redis.example.com/v1" }]);
        assert_eq!(find("c", &[direct], &[])[0].made_by, Some(("Redis".to_string(), "cache".to_string())));
    }

    #[test]
    fn what_a_pod_says_of_itself() {
        let c = json!({
            "name": "redis", "image": "redis:7-alpine",
            "args": ["--maxmemory", "200mb", "--maxmemory-policy", "allkeys-lru", "--save", "", "--appendonly", "no", "--requirepass", "hunter2"],
            "resources": { "limits": { "memory": "256Mi" } },
        });
        let p = pod("cache-0", ("StatefulSet", "cache"), vec![c, exporter()], true);
        let f = find("c", &[p.clone()], &[]).remove(0);
        assert_eq!(f.settings, Settings { maxmemory: Some(200.0 * 1048576.0), policy: Some("allkeys-lru".into()), appendonly: Some(false), save: Some(String::new()), conf: None });
        assert_eq!(f.memory_limit, Some(256.0 * 1048576.0));
        assert_eq!(f.password, Password::Set("its arguments".into()));
        assert!(!format!("{f:?}").contains("hunter2"), "the password's value is kept nowhere");
        assert!(judge::is_cache(&f));
        // Bitnami's way: flags in an environment variable, a password said to be empty.
        let b = json!({ "name": "redis", "image": "bitnami/redis:7.2", "env": [{ "name": "REDIS_EXTRA_FLAGS", "value": "--maxmemory 1gb" }, { "name": "ALLOW_EMPTY_PASSWORD", "value": "yes" }, { "name": "REDIS_AOF_ENABLED", "value": "yes" }] });
        let f = find("c", &[pod("c-0", ("StatefulSet", "c"), vec![b], true)], &[]).remove(0);
        assert_eq!((f.settings.maxmemory, f.settings.appendonly, f.password.clone()), (Some(1073741824.0), Some(true), Password::Open));
        // The exporter's login says the password is set.
        let mut with_exporter = exporter();
        with_exporter["env"] = json!([{ "name": "REDIS_PASSWORD", "valueFrom": { "secretKeyRef": { "name": "cache-auth", "key": "p" } } }]);
        let f = find("c", &[pod("c-0", ("StatefulSet", "c"), vec![redis("redis:7"), with_exporter], true)], &[]).remove(0);
        assert_eq!(f.password, Password::Set("secret cache-auth".into()));
        // The exporter's own port.
        let mut e = exporter();
        e["args"] = json!(["--web.listen-address=:9999"]);
        assert_eq!(exporter_of(&pod("c-0", ("StatefulSet", "c"), vec![redis("redis:7"), e], true)).map(|x| x.1), Some(9999));
        // No volume mounted: a scratch folder is no persistence, and the node's disk is told apart.
        let mut bare = pod("cache-0", ("StatefulSet", "cache"), vec![redis("redis:7")], true);
        bare["spec"]["volumes"] = json!([{ "name": "data", "emptyDir": {} }]);
        let f = find("c", &[bare], &[]).remove(0);
        assert!(f.pods[0].claims.is_empty() && f.pods[0].scratch);
        // Killed for memory: said by its state when it isn't ready, and by a flag when it runs again.
        let mut killed = p.clone();
        killed["status"] = json!({ "phase": "Running", "conditions": [{ "type": "Ready", "status": "False" }], "containerStatuses": [{ "name": "redis", "ready": false, "restartCount": 3, "state": { "waiting": { "reason": "CrashLoopBackOff" } }, "lastState": { "terminated": { "reason": "OOMKilled" } } }] });
        let f = find("c", &[killed], &[]).remove(0);
        assert_eq!((f.pods[0].state.as_str(), f.pods[0].restarts, f.pods[0].oom), ("OOMKilled", 3, true));
        // Its Redis is well, the exporter isn't: the pod says which.
        let mut half = p;
        half["status"] = json!({ "phase": "Running", "conditions": [{ "type": "Ready", "status": "False" }], "containerStatuses": [{ "name": "redis", "ready": true, "restartCount": 0 }, { "name": "exporter", "ready": false, "restartCount": 0 }] });
        assert_eq!(find("c", &[half], &[]).remove(0).pods[0].state, "exporter not ready");
    }

    #[test]
    fn what_the_exporter_says() {
        let a = silo::metrics("# HELP x\nredis_up 1\nredis_instance_info{redis_version=\"8.0.1\",role=\"master\"} 1\nredis_memory_used_bytes 100000000\nredis_memory_max_bytes 268435456\nredis_connected_clients 12\nredis_commands_processed_total 5000\nredis_keyspace_hits_total 90\nredis_keyspace_misses_total 10\nredis_evicted_keys_total 3\nredis_db_keys{db=\"db0\"} 400\nredis_db_keys{db=\"db1\"} 100\nredis_connected_slaves 1\nredis_rdb_last_save_timestamp_seconds 1700000000\nredis_rdb_last_bgsave_status 1\n");
        let b = silo::metrics("redis_up 1\nredis_instance_info{redis_version=\"8.0.1\",role=\"slave\"} 1\nredis_memory_used_bytes 200000000\nredis_memory_max_bytes 268435456\nredis_connected_clients 2\nredis_commands_processed_total 700\nredis_master_link_up 0\nredis_master_last_io_seconds_ago 91\nredis_rdb_last_bgsave_status 0\n");
        let v = digest(&[("cache-0", a), ("cache-1", b)]);
        assert_eq!((v["clients"].as_f64(), v["commands"].as_f64(), v["keys"].as_f64(), v["slaves"].as_f64()), (Some(14.0), Some(5700.0), Some(500.0), Some(1.0)));
        assert_eq!((v["mem"].as_f64(), v["mem_max"].as_f64()), (Some(200000000.0), Some(268435456.0)), "the fullest pod's");
        assert_eq!((v["hits"].as_f64(), v["misses"].as_f64(), v["evicted"].as_f64()), (Some(90.0), Some(10.0), Some(3.0)));
        assert_eq!(v["pods"][1]["role"], "slave");
        assert_eq!((v["pods"][1]["link"].as_f64(), v["pods"][1]["idle"].as_f64()), (Some(0.0), Some(91.0)));
        assert_eq!(v["save_failed"], 1);
        assert_eq!(v["version"], "8.0.1");
        assert_eq!(v["rejected"], Value::Null, "not given: not known, not zero");
        // Those answers feed the rules.
        let pods = vec![
            pod("cache-master-0", ("StatefulSet", "cache-master"), vec![redis("redis:8.0.1-alpine"), exporter()], true),
            pod("cache-replicas-0", ("StatefulSet", "cache-replicas"), vec![redis("redis:8.0.1-alpine"), exporter()], true),
        ];
        let f = find("c", &pods, &[]).remove(0);
        let mut v = v;
        v["pods"][0]["name"] = "cache-master-0".into();
        v["pods"][1]["name"] = "cache-replicas-0".into();
        v["asked"] = 2.into();
        v["got"] = 2.into();
        let t: Vec<(Tone, String)> = judge::findings(&f, Some(&v), None, None, 1_700_000_000).into_iter().map(|x| (x.tone, x.title)).collect();
        assert!(t.contains(&(Tone::Danger, "A replica is not in sync".into())) && t.contains(&(Tone::Danger, "Saving to disk fails".into())), "{t:?}");
        // Services in front of it, and from outside.
        let svc = json!({ "metadata": { "name": "cache", "namespace": "shop" }, "spec": { "type": "LoadBalancer", "clusterIP": "10.0.0.5", "ports": [{ "port": 6379 }] }, "status": { "loadBalancer": { "ingress": [{ "ip": "192.0.2.10" }] } } });
        let s = service_of(&svc, 6379);
        assert_eq!((s.address.as_str(), s.kind.as_str(), s.outside.as_deref(), judge::exposed(&s)), ("cache.shop.svc:6379", "LoadBalancer", Some("192.0.2.10"), true));
    }
}
