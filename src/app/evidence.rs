//! Cross-resource evidence. Never join across clusters or infer ownership from a name prefix.
use super::ops::{ns_of, obj, table, worst_first, Item};
use super::podxray::Go;
use super::work::name_of;
use super::*;

// Stored with a single context and list generation. Build only for a page using these joins.
pub(super) type Relations = HashMap<(&'static str, String, String), Vec<usize>>;
impl ListState {
    fn related_rows(
        &self,
        field: &'static str,
        ns: &str,
        name: &str,
    ) -> impl Iterator<Item = &Value> {
        let index = self.relations.get_or_init(|| {
            let mut out = Relations::new();
            for (i, p) in self.items.iter().enumerate() {
                let labels = &p["metadata"]["labels"];
                for (field, key) in [
                    ("InferenceService", "serving.kserve.io/inferenceservice"),
                    ("LeaderWorkerSet", "leaderworkerset.sigs.k8s.io/name"),
                    ("CephObjectStore", "rook_object_store"),
                ] {
                    if field == "CephObjectStore" && labels["app"] != "rook-ceph-rgw" {
                        continue;
                    }
                    if let Some(name) = labels[key].as_str().filter(|n| !n.is_empty()) {
                        out.entry((field, ns_of(p).into(), name.into()))
                            .or_default()
                            .push(i);
                    }
                }
                if let Some(uid) = controller(p).and_then(|r| r["uid"].as_str()) {
                    out.entry(("controller", ns_of(p).into(), uid.into()))
                        .or_default()
                        .push(i);
                }
            }
            out
        });
        index
            .get(&(field, ns.into(), name.into()))
            .into_iter()
            .flatten()
            .map(|&i| &self.items[i])
    }
}
fn pool_refs(route: &Value) -> std::collections::BTreeSet<(&'static str, &str, &str)> {
    route["spec"]["rules"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|r| r["backendRefs"].as_array().into_iter().flatten())
        .filter(|b| b["kind"] == "InferencePool" && b["weight"].as_u64() != Some(0))
        .filter_map(|b| {
            let key = match b["group"].as_str()? {
                "inference.networking.k8s.io" => "inferencepools.inference.networking.k8s.io",
                "inference.networking.x-k8s.io" => "inferencepools.inference.networking.x-k8s.io",
                _ => return None,
            };
            Some((
                key,
                b["namespace"].as_str().unwrap_or_else(|| ns_of(route)),
                b["name"].as_str()?,
            ))
        })
        .collect()
}

fn recommendations(vpa: &Value, target: &Value) -> Option<String> {
    let containers = target["spec"]["template"]["spec"]["containers"].as_array()?;
    let mut notes = vec![];
    for rec in vpa["status"]["recommendation"]["containerRecommendations"].as_array()? {
        let Some(name) = rec["containerName"].as_str() else {
            continue;
        };
        let Some(container) = containers.iter().find(|c| c["name"] == name) else {
            continue;
        };
        for key in ["cpu", "memory"] {
            let Some(want) = rec["target"][key].as_str() else {
                continue;
            };
            let now = container["resources"]["requests"][key]
                .as_str()
                .unwrap_or("unset");
            notes.push(format!("{name} {key} {now} → {want}"));
        }
    }
    (!notes.is_empty()).then(|| notes.join(" · "))
}

fn rollout(work: &Value, daemon: bool) -> (Tone, String) {
    let s = &work["status"];
    if diagnostics::behind(work, s) {
        return (Tone::Warning, "stale rollout".into());
    }
    let (ready, desired) = if daemon {
        (&s["numberReady"], &s["desiredNumberScheduled"])
    } else {
        (&s["readyReplicas"], &work["spec"]["replicas"])
    };
    let Some((r, w)) = ready.as_u64().zip(desired.as_u64()) else {
        return (Tone::Muted, "replicas unknown".into());
    };
    let level = if r < w { Tone::Warning } else { Tone::Info };
    (level, format!("{r}/{w} ready"))
}

pub(super) fn topology(p: &Value, product: &str) -> String {
    let l = &p["metadata"]["labels"];
    let labels: &[(&str, &str)] = match product {
        "Cassandra" => &[
            ("cassandra.datastax.com/datacenter", "DC"),
            ("cassandra.datastax.com/rack", "Rack"),
        ],
        "ClickHouse" => &[
            ("clickhouse.altinity.com/cluster", "Cluster"),
            ("clickhouse.altinity.com/shard", "Shard"),
            ("clickhouse.altinity.com/replica", "Replica"),
        ],
        "Milvus" => &[
            ("app.kubernetes.io/component", "Component"),
            ("component", "Role"),
        ],
        "Linkerd" | "Dapr" => &[
            ("linkerd.io/control-plane-component", "Control plane"),
            ("dapr.io/app-id", "App"),
        ],
        "NATS" | "SPIRE" => &[
            ("app.kubernetes.io/instance", "Instance"),
            ("app.kubernetes.io/component", "Component"),
        ],
        "Grafana" | "Loki" | "Tempo" | "OpenTelemetry" | "Jaeger" => &[
            ("app.kubernetes.io/component", "Component"),
            ("app.kubernetes.io/instance", "Instance"),
        ],
        _ => &[],
    };
    labels
        .iter()
        .filter_map(|(key, title)| l[*key].as_str().map(|v| format!("{title} {v}")))
        .collect::<Vec<_>>()
        .join(" · ")
}

fn controller(p: &Value) -> Option<&Value> {
    p["metadata"]["ownerReferences"]
        .as_array()?
        .iter()
        .find(|r| r["controller"] == true && r["uid"].as_str().is_some_and(|id| !id.is_empty()))
}
fn owned(parent: &Value, child: &Value) -> bool {
    ns_of(parent) == ns_of(child)
        && controller(child).is_some_and(|r| r["uid"] == parent["metadata"]["uid"])
}
fn workload_evidence<'a>(
    parent: &Value,
    children: impl Iterator<Item = (&'a Value, bool)>,
) -> Option<(Tone, String)> {
    let mut notes = Vec::new();
    let mut level = Tone::Info;
    for (child, daemon) in
        children.filter(|(o, _)| owned(parent, o) && o["metadata"]["deletionTimestamp"].is_null())
    {
        let (tone, count) = rollout(child, daemon);
        if tone == Tone::Warning || (tone == Tone::Muted && level == Tone::Info) {
            level = tone
        }
        notes.push(format!("{} · {count}", name_of(child)));
    }
    (!notes.is_empty()).then(|| (level, notes.join(" · ")))
}

fn proxy(server: &str) -> Option<(&str, &str)> {
    let (base, id) = server.trim_end_matches('/').rsplit_once("/k8s/clusters/")?;
    (base.starts_with("https://")
        && !base.contains(['?', '#', '@'])
        && !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
    .then_some((base, id))
}
fn downstream<'a>(server: &str, id: &str, contexts: &'a [kube::ContextInfo]) -> Option<&'a str> {
    let (base, source) = proxy(server)?;
    if source == id {
        return None;
    }
    let mut found = contexts
        .iter()
        .filter(|c| proxy(&c.server) == Some((base, id)));
    let name = &found.next()?.name;
    found.next().is_none().then_some(name)
}
fn claim_state(o: &Value) -> (Tone, String) {
    let s = &o["status"];
    let phase = s["phase"].as_str().unwrap_or("Unknown");
    let size = s["capacity"]["storage"]
        .as_str()
        .unwrap_or("capacity unknown");
    let resize = ["Resizing", "FileSystemResizePending"]
        .into_iter()
        .find(|k| diagnostics::condition(s, k).is_some_and(|v| v["status"] == "True"));
    let tone = match phase {
        "Lost" => Tone::Danger,
        "Bound" if resize.is_none() => Tone::Success,
        "Pending" | "Bound" => Tone::Warning,
        _ => Tone::Muted,
    };
    (tone, format!("{} · {size}", resize.unwrap_or(phase)))
}
fn leader_state(total: usize, known: usize, active: usize) -> (Tone, String) {
    let tone = if active > 1 || (known == total && active == 0) {
        Tone::Warning
    } else if known < total {
        Tone::Muted
    } else {
        Tone::Info
    };
    (
        tone,
        format!("{active} active · {known}/{total} pods labelled"),
    )
}

impl KubedogApp {
    pub(super) fn current_custom(&self, c: &str, key: &str) -> Option<&ListState> {
        let k = self.crds.get(self.crd_index(key)? as usize)?;
        self.lists
            .get(&Self::custom_list_key(c, k))
            .filter(|l| l.error.is_none() && l.fetched.is_some())
    }
    pub(super) fn workload_signal(&self, c: &str, pod: &Value) -> Option<(Tone, String)> {
        let mut child = pod;
        let mut notes = vec![];
        let mut tone = Tone::Info;
        for _ in 0..3 {
            let Some(owner) = controller(child) else {
                break;
            };
            let Some(name) = owner["name"].as_str() else {
                break;
            };
            let kind = match owner["kind"].as_str() {
                Some("DaemonSet") => Kind::DaemonSets,
                Some("StatefulSet") => Kind::StatefulSets,
                Some("ReplicaSet") => Kind::ReplicaSets,
                Some("Deployment") => Kind::Deployments,
                Some(kind) => {
                    notes.push(format!("{kind}/{name}"));
                    break;
                }
                None => break,
            };
            let Some(work) = self
                .readable_list(c, kind)
                .filter(|l| l.error.is_none())
                .and_then(|l| l.named(ns_of(pod), name))
                .filter(|o| owned(o, child))
            else {
                break;
            };
            child = work;
            if kind == Kind::ReplicaSets
                && controller(work).is_some_and(|r| r["kind"] == "Deployment")
            {
                continue;
            }
            let (level, word) = rollout(work, kind == Kind::DaemonSets);
            if level == Tone::Warning {
                tone = level
            }
            notes.push(format!("{name} · {word}"));
        }
        (!notes.is_empty()).then(|| (tone, notes.join(" · ")))
    }
    pub(super) fn pool_routes(&self, ui: &mut Ui) -> Option<Go> {
        let key = "httproutes.gateway.networking.k8s.io";
        let mut rows = vec![];
        for (c, route) in self.op_items(key) {
            if self.current_custom(c, key).is_none() {
                continue;
            }
            let (tone, state, note) =
                diagnostics::operator("HTTPRoute", route, (Tone::Muted, String::new()));
            for (pool_key, ns, name) in pool_refs(route) {
                let target = self
                    .current_custom(c, pool_key)
                    .filter(|_| self.ns_ok(ns))
                    .and_then(|list| list.named(ns, name));
                let (tone, word) = if let Some(pool) = target {
                    let counts = self
                        .readable_list(c, Kind::Pods)
                        .filter(|l| l.error.is_none())
                        .and_then(|l| l.selected_pods(pool));
                    let count = match counts {
                        Some((ready, total)) => format!("{ready}/{total} ready"),
                        None => "pod readiness unknown".into(),
                    };
                    let level = if counts.is_some_and(|(ready, total)| total == 0 || ready < total)
                        && tone != Tone::Danger
                    {
                        Tone::Warning
                    } else {
                        tone
                    };
                    (level, format!("{ns}/{name} · {count}"))
                } else {
                    (
                        if tone == Tone::Danger {
                            tone
                        } else {
                            Tone::Muted
                        },
                        format!("{ns}/{name} · not visible"),
                    )
                };
                rows.push(
                    Item::new(
                        tone,
                        vec![self.full_name(c, route), state.clone(), word, note.clone()],
                    )
                    .go(self.custom_go(c, key, route)),
                );
            }
        }
        if rows.is_empty() {
            return None;
        }
        let mut rows = self.op_filter(rows);
        worst_first(&mut rows);
        table(ui,"Routes to inference pools","Nonzero backend weights. Ready pods match the pool selector. Parent conditions apply to the route.",&[("HTTPRoute",0.26),("State",0.20),("Pool",0.24),("Parents",0.30)],&rows,20,"No matching routes.")
    }
    pub(super) fn rancher_links(&mut self, ui: &mut Ui) {
        let key = "clusters.management.cattle.io";
        let mut switch = None;
        for (c, o) in self.op_items(key) {
            if self.current_custom(c, key).is_none() {
                continue;
            }
            let Some(source) = self.contexts.iter().find(|x| x.name == c) else {
                continue;
            };
            if let Some(target) = downstream(&source.server, name_of(o), &self.contexts) {
                if !self.active.iter().any(|a| a == target)
                    && button(
                        ui,
                        &format!(
                            "Switch from {} to {} · {}",
                            ctx_label(c),
                            ctx_label(target),
                            name_of(o)
                        ),
                        false,
                        false,
                    )
                    && self.screenshot.is_none()
                    && !self.demo
                {
                    switch = Some(target.to_owned());
                }
            }
        }
        if let Some(name) = switch {
            self.disconnect();
            self.picker = std::iter::once(name).collect();
            self.connect();
        }
    }

    pub(super) fn storage_evidence(&self, ui: &mut Ui, id: &str) -> Option<Go> {
        let mut rows = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            let read = |k| {
                self.readable_list(c, k)
                    .filter(|l| l.error.is_none() && l.fetched.is_some())
            };
            let mut claims = std::collections::BTreeSet::new();
            if id == "snapshots" {
                if let Some(l) = self.current_custom(c, "volumesnapshots.snapshot.storage.k8s.io") {
                    for o in l.items.iter().filter(|o| self.ns_ok(ns_of(o))) {
                        if let Some(name) =
                            o["spec"]["source"]["persistentVolumeClaimName"].as_str()
                        {
                            claims.insert((ns_of(o), name));
                        }
                    }
                }
            } else if matches!(id, "linstor" | "trident") {
                if let Some((classes, pvcs)) =
                    read(Kind::StorageClasses).zip(read(Kind::PersistentVolumeClaims))
                {
                    let driver = if id == "linstor" {
                        "linstor.csi.linbit.com"
                    } else {
                        "csi.trident.netapp.io"
                    };
                    let names: HashSet<_> = classes
                        .items
                        .iter()
                        .filter(|s| s["provisioner"] == driver)
                        .map(name_of)
                        .collect();
                    for o in pvcs.items.iter().filter(|o| {
                        self.ns_ok(ns_of(o))
                            && o["spec"]["storageClassName"]
                                .as_str()
                                .is_some_and(|v| names.contains(v))
                    }) {
                        claims.insert((ns_of(o), name_of(o)));
                    }
                }
            } else if let Some(l) = read(Kind::Pods) {
                let mut leaders = std::collections::BTreeMap::new();
                let entries = if id == "silo" {
                    l.s3_pods()
                } else {
                    l.components(id)
                };
                for &(i, product) in entries {
                    let p = &l.items[i];
                    if !self.ns_ok(ns_of(p)) || !p["metadata"]["deletionTimestamp"].is_null() {
                        continue;
                    }
                    let mounts: HashSet<_> = p["spec"]["containers"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|c| {
                            if id == "silo" {
                                silo::gateway(p, c) == Some(product)
                                    || (matches!(product, "MinIO" | "Silo")
                                        && silo::server(p)
                                            .is_some_and(|(server, _)| std::ptr::eq(server, *c)))
                            } else {
                                c["image"].as_str().and_then(components::product)
                                    == Some((id, product))
                            }
                        })
                        .flat_map(|c| {
                            ["volumeMounts", "volumeDevices"]
                                .into_iter()
                                .flat_map(move |key| c[key].as_array().into_iter().flatten())
                        })
                        .filter_map(|m| m["name"].as_str())
                        .collect();
                    for v in p["spec"]["volumes"].as_array().into_iter().flatten() {
                        if !v["name"].as_str().is_some_and(|n| mounts.contains(n)) {
                            continue;
                        }
                        if let Some(name) = v["persistentVolumeClaim"]["claimName"].as_str() {
                            claims.insert((ns_of(p), name));
                        }
                    }
                    if id != "vault" {
                        continue;
                    }
                    let Some(owner) = controller(p).filter(|r| r["kind"] == "StatefulSet") else {
                        continue;
                    };
                    let key = if product == "OpenBao" {
                        "openbao-active"
                    } else {
                        "vault-active"
                    };
                    let label = p["metadata"]["labels"][key].as_str();
                    let entry = leaders
                        .entry((
                            ns_of(p),
                            owner["uid"].as_str()?,
                            owner["name"].as_str().unwrap_or("—"),
                            product,
                        ))
                        .or_insert((0, 0, 0));
                    entry.0 += 1;
                    entry.1 += usize::from(matches!(label, Some("true" | "false")));
                    entry.2 += usize::from(label == Some("true"));
                }
                for ((ns, _, name, product), (total, known, active)) in leaders {
                    let (tone, state) = leader_state(total, known, active);
                    rows.push(Item::new(
                        tone,
                        vec![
                            format!("{ns}/{name}"),
                            format!("{product} active labels"),
                            state,
                            ctx_label(c),
                        ],
                    ));
                }
            }
            let pvcs = read(Kind::PersistentVolumeClaims);
            for (ns, name) in claims {
                let pvc = pvcs.and_then(|l| l.named(ns, name));
                let (tone, state) = pvc.map(claim_state).unwrap_or_else(|| {
                    (
                        Tone::Muted,
                        if pvcs.is_none() {
                            "Claim list unavailable"
                        } else {
                            "Claim not visible"
                        }
                        .into(),
                    )
                });
                rows.push(
                    Item::new(
                        tone,
                        vec![
                            format!("{ns}/{name}"),
                            pvc.and_then(|o| o["spec"]["storageClassName"].as_str())
                                .unwrap_or("Storage claim")
                                .into(),
                            state,
                            ctx_label(c),
                        ],
                    )
                    .go(pvc.map(|_| obj(c, Kind::PersistentVolumeClaims, ns, name))),
                );
            }
        }
        if rows.is_empty() {
            return None;
        }
        let mut rows = self.op_filter(rows);
        worst_first(&mut rows);
        table(
            ui,
            "Related resources",
            if id == "vault" {
                "Active labels do not establish quorum."
            } else {
                "Capacity is provisioned storage, not free space."
            },
            &[
                ("Resource", 0.30),
                ("Source", 0.23),
                ("Reported state", 0.32),
                ("Cluster", 0.15),
            ],
            &rows,
            10,
            "No matches.",
        )
    }

    pub(super) fn linked_status(&self, c: &str, kind: &str, o: &Value) -> Option<(Tone, String)> {
        let ns = ns_of(o);
        let name = name_of(o);
        let read = |k| {
            self.readable_list(c, k)
                .filter(|l| l.error.is_none() && l.fetched.is_some())
        };
        let s = &o["status"];
        match kind {
            "CassandraDatacenter"
            | "ClickHouseInstallation"
            | "Milvus"
            | "CrdbCluster"
            | "NIMService"
            | "DynamoGraphDeployment"
            | "PodCliqueSet"
            | "NooBaa"
            | "OpenTelemetryCollector"
            | "TempoStack"
            | "LokiStack" => {
                let uid = o["metadata"]["uid"].as_str()?;
                let children = [Kind::Deployments, Kind::StatefulSets, Kind::DaemonSets]
                    .into_iter()
                    .filter_map(|k| Some((read(k)?, k == Kind::DaemonSets)))
                    .flat_map(|(list, daemon)| {
                        list.related_rows("controller", ns, uid)
                            .map(move |v| (v, daemon))
                    });
                return workload_evidence(o, children);
            }
            "VolumeSnapshot" => {
                let class = o["spec"]["volumeSnapshotClassName"].as_str()?;
                let classes =
                    self.current_custom(c, "volumesnapshotclasses.snapshot.storage.k8s.io")?;
                let Some(driver) = classes.named("", class).and_then(|v| v["driver"].as_str())
                else {
                    return Some((Tone::Muted, "Snapshot class or driver not visible".into()));
                };
                if let Some(content) =
                    s["boundVolumeSnapshotContentName"]
                        .as_str()
                        .and_then(|key| {
                            self.current_custom(
                                c,
                                "volumesnapshotcontents.snapshot.storage.k8s.io",
                            )?
                            .named("", key)
                        })
                {
                    if let Some((uid, reference)) = o["metadata"]["uid"]
                        .as_str()
                        .zip(content["spec"]["volumeSnapshotRef"]["uid"].as_str())
                    {
                        if uid != reference {
                            return Some((
                                Tone::Warning,
                                "Content refers to a different snapshot UID".into(),
                            ));
                        }
                    }
                    if content["spec"]["driver"]
                        .as_str()
                        .is_some_and(|d| d != driver)
                    {
                        return Some((
                            Tone::Warning,
                            "Snapshot class and content drivers differ".into(),
                        ));
                    }
                }
                return Some((Tone::Info, format!("Driver {driver}")));
            }
            "VerticalPodAutoscaler" => {
                let target = &o["spec"]["targetRef"];
                if target["apiVersion"] != "apps/v1" {
                    return None;
                }
                let k = match target["kind"].as_str()? {
                    "Deployment" => Kind::Deployments,
                    "StatefulSet" => Kind::StatefulSets,
                    "DaemonSet" => Kind::DaemonSets,
                    _ => return None,
                };
                let object = read(k)?.named(ns, target["name"].as_str()?)?;
                let note = recommendations(o, object)?;
                return Some((Tone::Info, format!("Requests → recommendation · {note}")));
            }
            "PolicyReport" | "VulnerabilityReport" => {
                let reference = &o["scope"];
                let (kind, name) = if let Some(r) = controller(o) {
                    (r["kind"].as_str()?, r["name"].as_str()?)
                } else {
                    (reference["kind"].as_str()?, reference["name"].as_str()?)
                };
                return Some((Tone::Info, format!("{kind}/{name}")));
            }
            "InferencePool" => {
                let spec = &o["spec"];
                let picker = spec["endpointPickerRef"]
                    .as_object()
                    .or_else(|| spec["extensionRef"].as_object())?;
                if picker.get("kind").is_some_and(|k| k != "Service")
                    || picker.get("group").is_some_and(|g| g != "")
                {
                    return None;
                }
                let name = picker.get("name")?.as_str()?;
                if read(Kind::Services)?.named(ns, name).is_none() {
                    return Some((Tone::Warning, format!("Picker service {name} not visible")));
                }
                let counts =
                    read(Kind::EndpointSlices).and_then(|_| self.service_ready(c, ns, name));
                let (tone, count, _) = diagnostics::service_signal(counts, false);
                return Some((tone, format!("Picker {name} · {count}")));
            }
            "VirtualMachine" => {
                let instances = self.current_custom(c, "virtualmachineinstances.kubevirt.io")?;
                let child = instances
                    .related_rows("controller", ns, o["metadata"]["uid"].as_str()?)
                    .find(|v| owned(o, v))?;
                let phase = child["status"]["phase"].as_str().unwrap_or("unknown");
                let blocked = diagnostics::condition(&child["status"], "PodScheduled")
                    .is_some_and(|x| x["reason"] == "Unschedulable" && x["status"] == "False");
                return Some(if blocked {
                    (Tone::Warning, "Instance unschedulable".into())
                } else {
                    (Tone::Info, format!("Instance · {phase}"))
                });
            }
            "RayService" => {
                let key = s["activeServiceStatus"]["rayClusterName"].as_str()?;
                let cluster = self.current_custom(c, "rayclusters.ray.io")?.named(ns, key);
                return Some((
                    Tone::Info,
                    format!(
                        "Active cluster {key} · {}",
                        cluster
                            .and_then(|x| x["status"]["state"].as_str())
                            .unwrap_or("state unknown")
                    ),
                ));
            }
            "Cluster" => {
                let key = s["clusterName"].as_str()?;
                let management = self
                    .current_custom(c, "clusters.management.cattle.io")?
                    .named("", key)?;
                let status = diagnostics::condition(&management["status"], "Connected")
                    .filter(|v| {
                        !diagnostics::behind(management, &management["status"])
                            && !diagnostics::behind(management, v)
                    })
                    .and_then(|v| v["status"].as_str())
                    .unwrap_or("Unknown");
                return Some((
                    match status {
                        "False" => Tone::Danger,
                        "True" => Tone::Info,
                        _ => Tone::Warning,
                    },
                    format!("Management {key} · Connected {status}"),
                ));
            }
            "Rollout" => {
                let mut replicas = vec![];
                for rs in read(Kind::ReplicaSets)?
                    .related_rows("controller", ns, o["metadata"]["uid"].as_str()?)
                    .filter(|v| owned(o, v))
                {
                    let hash = rs["metadata"]["labels"]["rollouts-pod-template-hash"].as_str()?;
                    let role = if s["stableRS"] == hash {
                        "Stable"
                    } else if s["currentPodHash"] == hash {
                        "Current"
                    } else {
                        continue;
                    };
                    replicas.push(format!("{role} {}", name_of(rs)));
                }
                return (!replicas.is_empty()).then(|| (Tone::Info, replicas.join(" · ")));
            }
            "InferenceService" | "CephObjectStore" | "LeaderWorkerSet" => {}
            _ => return None,
        }
        let pods = read(Kind::Pods)?;
        let mut total = 0;
        let mut ready = 0;
        let mut groups = HashMap::new();
        let field = match kind {
            "InferenceService" => "InferenceService",
            "CephObjectStore" => "CephObjectStore",
            _ => "LeaderWorkerSet",
        };
        for p in pods.related_rows(field, ns, name) {
            if !p["metadata"]["deletionTimestamp"].is_null()
                || matches!(p["status"]["phase"].as_str(), Some("Succeeded" | "Failed"))
            {
                continue;
            }
            let l = &p["metadata"]["labels"];
            total += 1;
            ready += usize::from(opwhy::pod_line(p).ready);
            if let Some(group) = l["leaderworkerset.sigs.k8s.io/group-index"].as_str() {
                *groups.entry(group).or_insert(0u64) += 1;
            }
        }
        if total == 0 {
            return Some((Tone::Muted, "No labelled pods visible".into()));
        }
        let mut note = format!("{ready}/{total} labelled pods ready");
        if kind == "CephObjectStore" {
            if let Some(owner) = controller(o).filter(|r| r["kind"] == "CephCluster") {
                if let Some(cluster) = self
                    .current_custom(c, "cephclusters.ceph.rook.io")
                    .and_then(|l| l.named(ns, owner["name"].as_str()?))
                    .filter(|cluster| owned(cluster, o))
                {
                    note.push_str(&format!(" · Backend {}", name_of(cluster)));
                }
            }
        }
        let mut warn = ready < total;
        if kind == "LeaderWorkerSet" && !groups.is_empty() {
            if let Some(size) = o["spec"]["leaderWorkerTemplate"]["size"].as_u64() {
                let short = groups.values().filter(|n| **n < size).count();
                note.push_str(&format!(" · {short} incomplete groups"));
                warn |= short > 0;
            }
        }
        Some((if warn { Tone::Warning } else { Tone::Info }, note))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn workload_counts_require_an_exact_controller() {
        let parent = json!({"metadata":{"namespace":"shop","uid":"one"}});
        let mut child = json!({"metadata":{"name":"rack-a","namespace":"shop","ownerReferences":[{"controller":true,"uid":"one"}]},"spec":{"replicas":3},"status":{"readyReplicas":2}});
        let check = |v: &Value| workload_evidence(&parent, std::iter::once((v, false)));
        let (t, n) = check(&child).unwrap();
        assert_eq!(t, Tone::Warning);
        assert!(n.contains("rack-a") && n.contains("2/3"));
        child["metadata"]["ownerReferences"][0]["uid"] = json!("two");
        assert!(check(&child).is_none());
    }
    #[test]
    fn pool_refs_keep_group_and_namespace_and_skip_zero_weight() {
        let route = json!({"metadata":{"namespace":"shop"},"spec":{"rules":[{"backendRefs":[
            {"kind":"InferencePool","name":"web","group":"inference.networking.k8s.io"},
            {"kind":"InferencePool","namespace":"other","name":"web","group":"inference.networking.x-k8s.io"},
            {"kind":"InferencePool","name":"unused","group":"inference.networking.k8s.io","weight":0},
            {"kind":"InferencePool","name":"wrong","group":"example.com"}
        ]}]}});
        let refs = pool_refs(&route);
        assert_eq!(refs.len(), 2);
        assert!(refs.contains(&("inferencepools.inference.networking.k8s.io", "shop", "web")));
        assert!(refs.contains(&(
            "inferencepools.inference.networking.x-k8s.io",
            "other",
            "web"
        )));
    }
    #[test]
    fn match_recommendations_by_container() {
        let vpa = json!({"status":{"recommendation":{"containerRecommendations":[{"containerName":"web","target":{"cpu":"2"}}]}}});
        let target = json!({"spec":{"template":{"spec":{"containers":[{"name":"proxy","resources":{"requests":{"cpu":"5"}}},{"name":"web","resources":{"requests":{"cpu":"1"}}}]}}}});
        assert_eq!(
            recommendations(&vpa, &target).as_deref(),
            Some("web cpu 1 → 2")
        );
        assert_eq!(recommendations(&vpa, &json!({})), None);
    }
    #[test]
    fn relations_do_not_cross_namespaces_or_lists() {
        let mut a = ListState::default();
        a.items = vec![
            json!({"metadata":{"namespace":"shop","labels":{"serving.kserve.io/inferenceservice":"web"}}}),
        ];
        assert_eq!(a.related_rows("InferenceService", "shop", "web").count(), 1);
        assert_eq!(
            a.related_rows("InferenceService", "other", "web").count(),
            0
        );
        assert_eq!(
            ListState::default()
                .related_rows("InferenceService", "shop", "web")
                .count(),
            0
        );
    }
    #[test]
    fn ids_and_namespaces_must_agree() {
        let a = json!({"metadata":{"uid":"one","namespace":"shop"}});
        let mut b = json!({"metadata":{"namespace":"shop","ownerReferences":[{"controller":true,"uid":"one"}]}});
        assert!(owned(&a, &b));
        b["metadata"]["namespace"] = "other".into();
        assert!(!owned(&a, &b));
        b["metadata"]["namespace"] = "shop".into();
        b["metadata"]["ownerReferences"][0]["uid"] = "two".into();
        assert!(!owned(&a, &b));
    }
    #[test]
    fn only_unambiguous_proxy_links() {
        let context = |name: &str, url: &str| kube::ContextInfo {
            name: name.into(),
            server: url.into(),
            cluster: String::new(),
            user: String::new(),
            namespace: String::new(),
            source: String::new(),
        };
        let base = "https://example.com/team/k8s/clusters/local";
        let url = "https://example.com/team/k8s/clusters/c-1";
        let mut all = vec![
            context("shop", url),
            context("other", "https://example.com/k8s/clusters/c-1"),
        ];
        assert_eq!(downstream(base, "c-1", &all), Some("shop"));
        assert_eq!(downstream(base, "c-2", &all), None);
        all.push(context("duplicate", url));
        assert_eq!(downstream(base, "c-1", &all), None);
    }
    #[test]
    fn topology_and_rollout_need_explicit_evidence() {
        let p = json!({"metadata":{"labels":{"clickhouse.altinity.com/shard":"2","clickhouse.altinity.com/replica":"1"}}});
        assert_eq!(topology(&p, "ClickHouse"), "Shard 2 · Replica 1");
        assert_eq!(topology(&p, "Cassandra"), "");
        assert_eq!(
            rollout(&json!({"spec":{"replicas":3}}), false).0,
            Tone::Muted
        );
        assert_eq!(
            rollout(
                &json!({"spec":{"replicas":3},"status":{"readyReplicas":2}}),
                false
            )
            .0,
            Tone::Warning
        );
        assert_eq!(rollout(&json!({"metadata":{"generation":2},"status":{"observedGeneration":1,"numberReady":3,"desiredNumberScheduled":3}}),true).0,Tone::Warning);
    }
    #[test]
    fn partial_leader_labels_are_unknown() {
        assert_eq!(leader_state(3, 2, 0).0, Tone::Muted);
        assert_eq!(leader_state(3, 3, 0).0, Tone::Warning);
        assert_eq!(leader_state(3, 3, 2).0, Tone::Warning);
        assert_eq!(
            claim_state(&json!({"status":{"phase":"Lost"}})).0,
            Tone::Danger
        );
    }
}
