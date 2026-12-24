//! Inventory of services installed without a dedicated operator. Only pod status and
//! container image names are needed. Never inspect arguments, environment or credentials.
use super::ops::{ns_of, obj, table, worst_first, Item};
use super::podxray::Go;
use super::*;

pub(super) type Index = HashMap<&'static str, Vec<(usize, &'static str)>>;

pub(super) fn product(image: &str) -> Option<(&'static str, &'static str)> {
    let path = image
        .split('@')
        .next()?
        .rsplit('/')
        .next()?
        .split(':')
        .next()?;
    Some(match path {
        "vault" => ("vault", "Vault"),
        "openbao" => ("vault", "OpenBao"),
        "cassandra" => ("datastores", "Cassandra"),
        "cockroach" | "cockroachdb" => ("datastores", "CockroachDB"),
        "clickhouse-server" => ("datastores", "ClickHouse"),
        "milvus" => ("datastores", "Milvus"),
        "indentiadb" | "indentiadb-trial" => ("datastores", "IndentiaDB"),
        "fuseki" | "jena-fuseki" => ("datastores", "Jena Fuseki"),
        "llm-d-router-endpoint-picker" | "llm-d-inference-scheduler" => {
            ("inference", "llm-d endpoint picker")
        }
        "llm-d-router-disagg-sidecar" | "llm-d-routing-sidecar" => {
            ("inference", "llm-d routing sidecar")
        }
        "scheduler" if image.split('/').any(|p| p == "kai-scheduler") => {
            ("accelerators", "KAI Scheduler")
        }
        "grove-operator" => ("accelerators", "Grove operator"),
        "dynamo-operator" => ("accelerators", "Dynamo operator"),
        "ollama" => ("inference", "Ollama"),
        "sglang" => ("inference", "SGLang"),
        "text-embeddings-inference" => ("inference", "TEI"),
        "tritonserver" => ("inference", "Triton"),
        "lmcache" | "lmcache-server" => ("inference", "LMCache"),
        "dcgm-exporter" => ("accelerators", "DCGM Exporter"),
        "gpu-operator" => ("accelerators", "GPU Operator"),
        "network-operator" if image.split('/').any(|p| p == "nvidia") => {
            ("accelerators", "NVIDIA Network Operator")
        }
        "k8s-dra-driver-gpu" => ("accelerators", "NVIDIA DRA"),
        "k8s-cc-manager" => ("accelerators", "NVIDIA CC Manager"),
        "nim-operator" => ("accelerators", "NIM Operator"),
        "coredns" => ("netservices", "CoreDNS"),
        "external-dns" => ("netservices", "ExternalDNS"),
        "traefik" => ("netservices", "Traefik"),
        "nginx-ingress" | "nginx-ingress-controller" => ("netservices", "NGINX Ingress"),
        "controller" if image.split('/').any(|p| p == "ingress-nginx") => {
            ("netservices", "NGINX Ingress")
        }
        "cilium" => ("netservices", "Cilium"),
        "envoy-gateway" => ("netservices", "Envoy Gateway"),
        "pilot" if image.split('/').any(|p| p == "istio") => ("netservices", "Istio"),
        "grafana" | "grafana-enterprise" => ("telemetry", "Grafana"),
        "loki" => ("telemetry", "Loki"),
        "tempo" => ("telemetry", "Tempo"),
        "jaeger" | "jaeger-collector" | "jaeger-query" => ("telemetry", "Jaeger"),
        "otelcol"
        | "otelcol-contrib"
        | "opentelemetry-collector"
        | "opentelemetry-collector-contrib" => ("telemetry", "OpenTelemetry"),
        "opa" => ("runtimepolicy", "OPA"),
        "falco" => ("runtimepolicy", "Falco"),
        "trivy" | "trivy-operator" => ("runtimepolicy", "Trivy"),
        "opencost" => ("platformtools", "OpenCost"),
        "cost-model" if image.split('/').any(|p| p == "kubecost") => ("platformtools", "Kubecost"),
        "backstage" => ("platformtools", "Backstage"),
        "kube-state-metrics" => ("telemetry", "kube-state-metrics"),
        "spegel" => ("deliverytools", "Spegel"),
        "harbor-core" | "harbor-jobservice" | "harbor-portal" | "harbor-registryctl" => {
            ("deliverytools", "Harbor")
        }
        "vcluster" => ("deliverytools", "vCluster"),
        "goldilocks" => ("deliverytools", "Goldilocks"),
        "nats" | "nats-server" => ("serviceplane", "NATS"),
        "daprd" | "dapr" | "dapr-operator" => ("serviceplane", "Dapr"),
        "spire-server" | "spire-agent" => ("serviceplane", "SPIRE"),
        "controller" | "proxy" if image.split('/').any(|p| p == "linkerd") => {
            ("serviceplane", "Linkerd")
        }
        "rancher" => ("rancher", "Rancher server"),
        "rancher-agent" => ("rancher", "Rancher agent"),
        _ => return None,
    })
}

impl ListState {
    pub(super) fn selected_pods(&self, pool: &Value) -> Option<(usize, usize)> {
        let key = (ns_of(pool).to_owned(), pool["spec"]["selector"].to_string());
        if let Some(counts) = self.pool_counts.borrow().get(&key) {
            return Some(*counts);
        }
        let counts = diagnostics::pool_backends(pool, &self.items)?;
        let mut cache = self.pool_counts.borrow_mut();
        if cache.len() < 1024 {
            cache.insert(key, counts);
        }
        Some(counts)
    }

    pub(super) fn component_kinds(&self, id: &str, out: &mut Vec<Kind>) {
        let pods = if id == "silo" {
            self.s3_pods()
        } else {
            self.components(id)
        };
        for &(i, _) in pods {
            for owner in self.items[i]["metadata"]["ownerReferences"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|v| v["controller"] == true)
            {
                let kinds: &[Kind] = match owner["kind"].as_str() {
                    Some("ReplicaSet") => &[Kind::ReplicaSets, Kind::Deployments],
                    Some("StatefulSet") => &[Kind::StatefulSets],
                    Some("DaemonSet") => &[Kind::DaemonSets],
                    _ => &[],
                };
                for k in kinds {
                    if !out.contains(k) {
                        out.push(*k)
                    }
                }
            }
        }
    }

    pub(super) fn components(&self, id: &str) -> &[(usize, &'static str)] {
        let index = self.components.get_or_init(|| {
            let mut index = Index::new();
            for (i, pod) in self.items.iter().enumerate() {
                if pod["status"]["phase"] == "Succeeded" {
                    continue;
                }
                for c in pod["spec"]["containers"].as_array().into_iter().flatten() {
                    let Some((group, name)) = c["image"].as_str().and_then(product) else {
                        continue;
                    };
                    if group == "vault"
                        && matches!(c["name"].as_str(), Some("vault-agent" | "openbao-agent"))
                    {
                        continue;
                    }
                    let entries = index.entry(group).or_default();
                    if !entries
                        .iter()
                        .rev()
                        .take_while(|e| e.0 == i)
                        .any(|e| e.1 == name)
                    {
                        entries.push((i, name));
                    }
                }
            }
            index
        });
        index.get(id).map(Vec::as_slice).unwrap_or_default()
    }
}

fn snapshot_state(o: &Value) -> (Tone, &'static str) {
    let status = &o["status"];
    if !status["error"].is_null() {
        return (Tone::Danger, "Snapshot error");
    }
    match status["readyToUse"].as_bool() {
        Some(true) => (Tone::Success, "Ready to use"),
        Some(false) => (Tone::Warning, "Not ready"),
        None => (Tone::Muted, "Not reported"),
    }
}

impl KubedogApp {
    /// Keep unavailable lists separate from successful reads, including in multi-cluster views.
    pub(super) fn inventory_page(&mut self, ui: &mut Ui, op: &powers::Op) -> Option<Go> {
        self.bad_switch(ui);
        if op.id == "snapshots" {
            for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
                let Some(list) = self
                    .readable_list(c, Kind::Pods)
                    .filter(|l| l.error.is_none())
                else {
                    work::said(
                        ui,
                        &format!("{} · Snapshot controller status unavailable", ctx_label(c)),
                        TEXT_SUBTLE(),
                    );
                    continue;
                };
                let mut ready = 0;
                let mut total = 0;
                for p in list.items.iter().filter(|p| {
                    self.ns_ok(ns_of(p)) && p["metadata"]["deletionTimestamp"].is_null()
                }) {
                    if p["spec"]["containers"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .any(|c| {
                            c["image"]
                                .as_str()
                                .and_then(|i| i.rsplit('/').next())
                                .and_then(|s| s.split([':', '@']).next())
                                == Some("snapshot-controller")
                        })
                    {
                        total += 1;
                        ready += usize::from(opwhy::pod_line(p).ready);
                    }
                }
                let word = if total == 0 {
                    "No snapshot controller pods visible in this selection".into()
                } else {
                    format!("Snapshot controller · {ready}/{total} pods ready")
                };
                work::said(
                    ui,
                    &format!("{} · {word}", ctx_label(c)),
                    if ready < total {
                        WARNING()
                    } else {
                        TEXT_SUBTLE()
                    },
                );
            }
        }
        let extra = if matches!(op.id, "snapshots" | "trident" | "linstor") {
            self.storage_evidence(ui, op.id)
        } else {
            None
        };
        let routes = if op.id == "inferencepools" {
            self.pool_routes(ui)
        } else {
            None
        };
        self.diagnostic_tables(ui, op.find.iter().chain(op.more).copied(), false)
            .or(extra)
            .or(routes)
    }

    pub(super) fn diagnostic_tables(
        &self,
        ui: &mut Ui,
        keys: impl Iterator<Item = &'static str>,
        optional: bool,
    ) -> Option<Go> {
        let mut open = None;
        let mut found = false;
        for key in keys {
            if optional && self.crd_index(key).is_none() {
                continue;
            }
            if self.reading_custom(key) {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!("Loading {}…", key.split('.').next().unwrap_or(key)));
                });
                found = true;
                continue;
            }
            let Some(k) = self.crd_index(key).and_then(|i| self.crds.get(i as usize)) else {
                continue;
            };
            let mut failed = HashSet::new();
            for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
                if let Some(e) = self
                    .lists
                    .get(&Self::custom_list_key(c, k))
                    .and_then(|l| l.error.as_deref())
                {
                    let why = if is_refusal(e) {
                        "access denied"
                    } else {
                        "read failed"
                    };
                    work::said(
                        ui,
                        &format!("{} · {} · {why}", ctx_label(c), k.kind),
                        WARNING(),
                    );
                    failed.insert(c.as_str());
                }
            }
            found = true;
            let mut rows = vec![];
            for (c, o) in self.op_items(key) {
                if failed.contains(c) {
                    continue;
                }
                let (tone, state) =
                    if matches!(k.kind.as_str(), "VolumeSnapshot" | "VolumeSnapshotContent") {
                        let (tone, word) = snapshot_state(o);
                        (tone, word.to_string())
                    } else {
                        let (tone, word, _) = face::generic(o);
                        (
                            tone,
                            if word.is_empty() {
                                "Not reported".to_string()
                            } else {
                                word
                            },
                        )
                    };
                let (mut tone, mut state, mut signal) =
                    diagnostics::operator(&k.kind, o, (tone, state));
                if k.kind == "InferencePool" {
                    let list = self
                        .readable_list(c, Kind::Pods)
                        .filter(|l| l.error.is_none());
                    if let Some((ready, total)) = list.and_then(|l| l.selected_pods(o)) {
                        if signal == "—" {
                            signal.clear()
                        } else {
                            signal.push_str(" · ")
                        }
                        signal.push_str(&format!("{ready}/{total} selected pods ready"));
                        if (total == 0 || ready < total)
                            && !matches!(tone, Tone::Danger | Tone::Warning)
                        {
                            tone = Tone::Warning;
                            state = if total == 0 {
                                "No matching pods"
                            } else {
                                if ready == 0 {
                                    "No ready pods"
                                } else {
                                    "Some pods not ready"
                                }
                            }
                            .into();
                        }
                    }
                }
                if !matches!(state.as_str(), "Status out of date" | "Deleting") {
                    if let Some((level, note)) = self.linked_status(c, &k.kind, o) {
                        if level == Tone::Danger || (level == Tone::Warning && tone != Tone::Danger)
                        {
                            if key == "clusters.provisioning.cattle.io" && tone != Tone::Danger {
                                state = if level == Tone::Danger {
                                    "Disconnected"
                                } else {
                                    "Check connection"
                                }
                                .into();
                            } else if !matches!(tone, Tone::Warning | Tone::Danger) {
                                state = match k.kind.as_str() {
                                    "InferencePool" => "Check picker",
                                    "VolumeSnapshot" => "Check binding",
                                    "VirtualMachine" => "Check instance",
                                    "LeaderWorkerSet" => "Incomplete groups",
                                    "InferenceService" | "CephObjectStore" => "Check pods",
                                    _ => "Check rollout",
                                }.into();
                            }
                            tone = level;
                        }
                        if signal == "—" {
                            signal.clear()
                        } else {
                            signal.push_str(" · ")
                        }
                        signal.push_str(&note);
                    }
                }
                let tip = format!("{state} · {signal}");
                let mut cells = vec![self.full_name(c, o), state, signal];
                if !optional {
                    cells.extend(
                        k.cols
                            .iter()
                            .filter(|p| p.priority == 0)
                            .take(2)
                            .map(|p| crds::cell_of(o, p).0),
                    );
                }
                cells.push(kube::age(
                    o["metadata"]["creationTimestamp"].as_str().unwrap_or(""),
                ));
                rows.push(
                    Item::new(tone, cells)
                        .tip(tip)
                        .go(self.custom_go(c, key, o)),
                );
            }
            if rows.is_empty() && (optional || !failed.is_empty()) {
                continue;
            }
            let mut rows = self.op_filter(rows);
            worst_first(&mut rows);
            let mut heads = vec![
                ("Name", 0.26),
                ("State", 0.19),
                ("Controller signals", 0.36),
            ];
            if !optional {
                heads.extend(
                    k.cols
                        .iter()
                        .filter(|p| p.priority == 0)
                        .take(2)
                        .map(|p| (p.name.as_str(), 0.12)),
                );
            }
            let title = match key {
                "clusters.management.cattle.io" => "Rancher management clusters",
                "clusters.provisioning.cattle.io" => "Rancher provisioning clusters",
                "bundles.fleet.cattle.io" => "Fleet bundles",
                "bundledeployments.fleet.cattle.io" => "Fleet deployments",
                _ => k.kind.as_str(),
            };
            heads.push(("Age", 0.08));
            open = table(
                ui,
                &format!("{title} ({})", rows.len()),
                "",
                &heads,
                &rows,
                60,
                "None in the current selection.",
            )
            .or(open);
        }
        if !found && !optional {
            work::said(
                ui,
                "No matching resource definitions are visible to this account.",
                TEXT_SUBTLE(),
            );
        }
        open
    }

    pub(super) fn component_page(&mut self, ui: &mut Ui, op: &powers::Op) -> Option<Go> {
        let mut rows = vec![];
        self.bad_switch(ui);
        if op.id == "rancher" {
            self.rancher_panel(ui, false);
            self.rancher_links(ui);
        }
        let extra = if matches!(
            op.id,
            "datastores" | "vault" | "inference" | "telemetry" | "serviceplane" | "deliverytools"
        ) {
            self.storage_evidence(ui, op.id)
        } else {
            None
        };
        let more = self.service_checks(ui, op.id);
        let related = self
            .diagnostic_tables(ui, diagnostics::related(op.id).iter().copied(), true)
            .or(more)
            .or(extra);
        let mut totals = std::collections::BTreeMap::new();
        let mut services = vec![];
        let mut incomplete = false;
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            let list = self.readable_list(c, Kind::Pods);
            if let Some(reason) = self.missing(c, Kind::Pods).or_else(|| {
                list.filter(|l| l.error.is_some())
                    .map(|_| "pod refresh failed".into())
            }) {
                work::said(ui, &format!("{} · {reason}", ctx_label(c)), TEXT_SUBTLE());
                incomplete = true;
                continue;
            }
            let Some(list) = list else { continue };
            if op.id == "accelerators" {
                let dcgm = list
                    .components(op.id)
                    .iter()
                    .filter(|(i, name)| {
                        *name == "DCGM Exporter"
                            && self.ns_ok(ns_of(&list.items[*i]))
                            && list.items[*i]["metadata"]["deletionTimestamp"].is_null()
                    })
                    .count();
                work::said(ui,&format!("{} · {dcgm} DCGM exporter pods visible · GPU metrics unknown from pod status",ctx_label(c)),TEXT_SUBTLE());
            }
            let mut candidates: HashMap<&str, Vec<&Value>> = HashMap::new();
            for &(i, name) in list.components(op.id) {
                let p = &list.items[i];
                if !self.ns_ok(ns_of(p)) {
                    continue;
                }
                candidates.entry(ns_of(p)).or_default().push(p);
                let line = opwhy::pod_line(p);
                let (ready, total) = totals.entry(name).or_insert((0usize, 0usize));
                *total += 1;
                *ready += usize::from(line.ready);
                let tone = if line.ready {
                    Tone::Success
                } else if line.tone == Tone::Danger {
                    Tone::Danger
                } else {
                    Tone::Warning
                };
                let (signal_tone, mut signal) = p["spec"]["containers"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|c| c["image"].as_str().and_then(product) == Some((op.id, name)))
                    .map(|c| diagnostics::pod_signal(p, c, name))
                    .min_by_key(|(t, _)| match t {
                        Tone::Danger => 0,
                        Tone::Warning => 1,
                        Tone::Info => 2,
                        _ => 3,
                    })
                    .unwrap_or((Tone::Muted, "—".into()));
                if !line.ready {
                    if let Some(events) = self
                        .readable_list(c, Kind::Events)
                        .filter(|l| l.error.is_none())
                    {
                        let warnings = events
                            .warnings_by_uid
                            .get_or_init(|| diagnostics::warning_index(&events.items));
                        if let Some((at, event)) = p["metadata"]["uid"]
                            .as_str()
                            .and_then(|uid| warnings.get(uid))
                        {
                            let elapsed = kube::now_secs() - at;
                            if (0..=1800).contains(&elapsed) {
                                signal = format!(
                                    "{event} {} ago · {signal}",
                                    kube::human_duration(elapsed)
                                );
                            }
                        }
                    }
                }
                let tone = if signal_tone == Tone::Danger
                    || (signal_tone == Tone::Warning && tone != Tone::Danger)
                {
                    signal_tone
                } else {
                    tone
                };
                let mut tone = tone;
                let topology = evidence::topology(p, name);
                if !topology.is_empty() {
                    signal.push_str(&format!(" · {topology}"))
                }
                if matches!(
                    op.id,
                    "accelerators"
                        | "datastores"
                        | "telemetry"
                        | "serviceplane"
                        | "inference"
                        | "deliverytools"
                        | "platformtools"
                ) {
                    if let Some((level, word)) = self.workload_signal(c, p) {
                        signal.push_str(&format!(" · {word}"));
                        if level == Tone::Warning && tone != Tone::Danger {
                            tone = level
                        }
                    }
                }
                let node = p["spec"]["nodeName"].as_str().unwrap_or("Unassigned");
                let full = self.full_name(c, p);
                rows.push(
                    Item::new(
                        tone,
                        vec![
                            full.clone(),
                            line.status.clone(),
                            name.into(),
                            signal.clone(),
                            line.restarts.to_string(),
                            node.into(),
                        ],
                    )
                    .tip(format!(
                        "{full} · {name}\n{} · {node}\n{signal}",
                        line.status
                    ))
                    .go(Some(obj(c, Kind::Pods, &line.ns, &line.name))),
                );
            }
            self.match_services(ui, c, candidates, &mut services);
        }
        if rows.is_empty() {
            if !incomplete {
                work::said(
                    ui,
                    &format!(
                        "No matching pod images in the selected namespaces. Looking for {}.",
                        op.images
                    ),
                    TEXT_SUBTLE(),
                );
            }
            return related;
        }
        card(ui, |ui| {
            pg::panel(
                ui,
                "Pod readiness",
                "Based on container images and Kubernetes status. Application health is not checked.",
            );
            ui.horizontal_wrapped(|ui| {
                for (name, (ready, total)) in totals {
                    pg::pill(
                        ui,
                        &format!("{name}  {ready}/{total} ready"),
                        if ready == total { SUCCESS() } else { WARNING() },
                    );
                }
            });
        });
        ui.add_space(10.0);
        let mut rows = self.op_filter(rows);
        worst_first(&mut rows);
        let pod = table(
            ui,
            &format!("Matching pods ({})", rows.len()),
            "Select a row to inspect the pod",
            &[
                ("Pod", 0.26),
                ("State", 0.16),
                ("Component", 0.15),
                ("Diagnostics", 0.26),
                ("Restarts", 0.08),
                ("Node", 0.12),
            ],
            &rows,
            100,
            "No pods match these filters.",
        )
        .or(related);
        self.component_services(ui, services).or(pod)
    }

    pub(super) fn match_services(
        &self,
        ui: &mut Ui,
        c: &str,
        candidates: HashMap<&str, Vec<&Value>>,
        services: &mut Vec<Item>,
    ) {
        if candidates.is_empty() {
            return;
        }
        let Some(svcs) = self
            .readable_list(c, Kind::Services)
            .filter(|l| l.error.is_none())
        else {
            work::said(
                ui,
                &format!("{} · Service list unavailable", ctx_label(c)),
                TEXT_SUBTLE(),
            );
            return;
        };
        let slices = self
            .readable_list(c, Kind::EndpointSlices)
            .is_some_and(|l| l.error.is_none());
        for svc in &svcs.items {
            let ns = ns_of(svc);
            let Some(pods) = candidates.get(ns) else {
                continue;
            };
            let sel = &svc["spec"]["selector"];
            if !sel.as_object().is_some_and(|m| !m.is_empty())
                || !pods
                    .iter()
                    .any(|p| podnet::selector_matches(sel, &p["metadata"]["labels"]))
            {
                continue;
            }
            let name = work::name_of(svc);
            let counts = if slices {
                self.service_ready(c, ns, name)
            } else {
                None
            };
            let (tone, number, why) = diagnostics::service_signal(
                counts,
                svc["spec"]["publishNotReadyAddresses"] == true,
            );
            services.push(
                Item::new(tone, vec![self.full_name(c, svc), number, why.into()]).go(Some(obj(
                    c,
                    Kind::Services,
                    ns,
                    name,
                ))),
            );
        }
    }

    pub(super) fn component_services(&self, ui: &mut Ui, services: Vec<Item>) -> Option<Go> {
        let mut services = self.op_filter(services);
        worst_first(&mut services);
        if services.is_empty() {
            return None;
        }
        table(
            ui,
            "Services selecting these pods",
            "Counts include all endpoints of each Service",
            &[
                ("Service", 0.38),
                ("Ready endpoints", 0.18),
                ("Routing", 0.44),
            ],
            &services,
            60,
            "",
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn snapshots_need_an_explicit_ready_signal() {
        assert_eq!(snapshot_state(&json!({})).0, Tone::Muted);
        assert_eq!(
            snapshot_state(&json!({"status":{"readyToUse":false}})).0,
            Tone::Warning
        );
        assert_eq!(
            snapshot_state(&json!({"status":{"readyToUse":true}})).0,
            Tone::Success
        );
        assert_eq!(
            snapshot_state(&json!({"status":{"error":{},"readyToUse":true}})).0,
            Tone::Danger
        );
    }

    #[test]
    fn cached_results_follow_pod_changes() {
        let mut l = ListState::default();
        l.items.push(json!({"metadata":{"namespace":"shop","labels":{"role":"serve"},"ownerReferences":[{"controller":true,"kind":"StatefulSet"}]},"spec":{"containers":[{"image":"fuseki"}]}}));
        let mut kinds = vec![];
        l.component_kinds("datastores", &mut kinds);
        assert_eq!(kinds, vec![Kind::StatefulSets]);
        let mut pool =
            json!({"metadata":{"namespace":"shop"},"spec":{"selector":{"role":"serve"}}});
        assert_eq!(l.selected_pods(&pool), Some((0, 1)));
        pool["metadata"]["namespace"] = "other".into();
        assert_eq!(l.selected_pods(&pool), Some((0, 0)));
        l.items.clear();
        l.invalidate_lookups();
        pool["metadata"]["namespace"] = "shop".into();
        assert_eq!(l.selected_pods(&pool), Some((0, 0)));
    }
    #[test]
    fn exact_images_only() {
        assert_eq!(
            product("example.com/llm-d-router-endpoint-picker:1"),
            Some(("inference", "llm-d endpoint picker"))
        );
        assert_eq!(
            product("example.com/kai-scheduler/scheduler:1"),
            Some(("accelerators", "KAI Scheduler"))
        );
        assert_eq!(product("example.com/other/scheduler:1"), None);
        assert_eq!(
            product("mirror.example.com:5000/team/vault:1@sha256:abc"),
            Some(("vault", "Vault"))
        );
        assert_eq!(product("openbao/openbao:2"), Some(("vault", "OpenBao")));
        assert_eq!(
            product("indentiadb-trial:latest"),
            Some(("datastores", "IndentiaDB"))
        );
        assert_eq!(product("vault-k8s:1"), None);
        assert_eq!(product("tools/controller:v1"), None);
        assert_eq!(
            product("ingress-nginx/controller:v1"),
            Some(("netservices", "NGINX Ingress"))
        );
    }

    #[test]
    fn discovery_tracks_pod_changes_and_switches() {
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        let mut l = ListState {
            fetched: Some(Instant::now()),
            ..Default::default()
        };
        let p = json!({"spec":{"containers":[{"image":"ollama:1"},{"image":"ollama:2"}]}});
        l.items.push(p.clone());
        assert_eq!(l.components("inference"), &[(0, "Ollama")]);
        l.items[0]["status"]["phase"] = json!("Succeeded");
        l.invalidate_lookups();
        assert!(l.components("inference").is_empty());
        l.items.push(p);
        l.invalidate_lookups();
        a.active.push("shop".into());
        a.lists.insert(KubedogApp::list_key("shop", Kind::Pods), l);
        assert!(a.power_shown("inference"));
        a.prefs.powers.insert("inference".into(), "off".into());
        assert!(!a.power_shown("inference"));
        let i = powers::op_index("inference").unwrap();
        assert!(a.op_kinds(&powers::OPS[i as usize]).is_empty());
        a.active.clear();
        a.prefs.powers.insert("inference".into(), "on".into());
        assert!(a.power_shown("inference"));
    }
}
