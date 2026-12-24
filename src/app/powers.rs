//! Superpowers: which there are, whether each is Auto, On or Off, and finding out by itself what the
//! open clusters have.

use super::*;

/// An operator with a page of its own. `find` are the kinds that show it's in use ("plural.group", or
/// "/group/version/plural" for what isn't a custom resource); `more` are read as well.
pub(super) struct Op {
    pub id: &'static str,
    pub inventory: bool,
    pub images: &'static str,
    pub label: &'static str,
    pub find: &'static [&'static str],
    pub more: &'static [&'static str],
    /// Read only when asked for.
    pub slow: &'static [&'static str],
    pub kinds: &'static [Kind],
}

const fn op(id: &'static str, label: &'static str, find: &'static [&'static str], more: &'static [&'static str], slow: &'static [&'static str], kinds: &'static [Kind]) -> Op {
    Op { id, label, find, more, slow, kinds, inventory: false, images: "" }
}

const fn inventory(id: &'static str, label: &'static str, find: &'static [&'static str], more: &'static [&'static str]) -> Op {
    Op { inventory: true, ..op(id, label, find, more, &[], &[]) }
}

const fn images(id: &'static str, label: &'static str, images: &'static str) -> Op {
    Op { inventory: true, images, ..op(id, label, &[], &[], &[], &[Kind::Pods]) }
}

pub(super) const OPS: &[Op] = &[
    op("openshift", "OpenShift", &[openshift::VERSIONS], openshift::MORE, &[], &[Kind::Nodes, Kind::Pods, Kind::CertificateSigningRequests]),
    op("argo", "Argo CD", &["applications.argoproj.io"], &["applicationsets.argoproj.io", argo::PROJECTS], &[], &[]),
    op("secrets", "External Secrets", &["externalsecrets.external-secrets.io"], &["secretstores.external-secrets.io", "clustersecretstores.external-secrets.io", "pushsecrets.external-secrets.io"], &[], &[Kind::Pods, Kind::Deployments, Kind::StatefulSets, Kind::DaemonSets, Kind::CronJobs]),
    op("certs", "Certificates", &["certificates.cert-manager.io"], &["issuers.cert-manager.io", "clusterissuers.cert-manager.io", "gateways.gateway.networking.k8s.io"], &["certificaterequests.cert-manager.io", "orders.acme.cert-manager.io", "challenges.acme.cert-manager.io"], &[Kind::Ingresses]),
    op("keda", "KEDA", &["scaledobjects.keda.sh", "scaledjobs.keda.sh"], &["triggerauthentications.keda.sh", "clustertriggerauthentications.keda.sh"], &[], &[Kind::HorizontalPodAutoscalers]),
    op("ceph", "Ceph", &["cephclusters.ceph.rook.io"], &["cephblockpools.ceph.rook.io", "cephfilesystems.ceph.rook.io", "cephobjectstores.ceph.rook.io"], &[], &[Kind::Pods, Kind::PersistentVolumes, Kind::PersistentVolumeClaims, Kind::StorageClasses]),
    op("prom", "Monitoring", &["prometheuses.monitoring.coreos.com", "servicemonitors.monitoring.coreos.com"], &["alertmanagers.monitoring.coreos.com", "prometheusrules.monitoring.coreos.com", "podmonitors.monitoring.coreos.com"], &[], &[Kind::Services, Kind::Pods]),
    op("gateways", "Gateways", &["/networking.k8s.io/v1/ingresses", "/route.openshift.io/v1/routes", "gateways.gateway.networking.k8s.io", "virtualservices.networking.istio.io", "ingressroutes.traefik.io", "apisixroutes.apisix.apache.org"], &["httproutes.gateway.networking.k8s.io"], &[], &[Kind::Ingresses, Kind::Services, Kind::EndpointSlices]),
    op("gpu", "GPUs", &["clusterpolicies.nvidia.com"], &["nvidiadrivers.nvidia.com"], &[], &[Kind::Nodes, Kind::Pods]),
    op("backups", "Backups", &["backups.velero.io", "policies.config.kio.kasten.io"], &["schedules.velero.io", "backupstoragelocations.velero.io", "restores.velero.io", "profiles.config.kio.kasten.io"], &[], &[Kind::PersistentVolumeClaims, Kind::Namespaces]),
    op("kafka", "Kafka (Strimzi)", &["kafkas.kafka.strimzi.io"], &["kafkatopics.kafka.strimzi.io", "kafkausers.kafka.strimzi.io", "kafkaconnects.kafka.strimzi.io"], &[], &[]),
    op("redis", "Redis", &["redis.redis.redis.opstreelabs.in", "redisfailovers.databases.spotahome.com", "redisenterpriseclusters.app.redislabs.com"], &[], &[], &[Kind::Pods, Kind::Services, Kind::StatefulSets, Kind::Deployments]),
    op("mongodb", "MongoDB", &["mongodbcommunity.mongodbcommunity.mongodb.com", "perconaservermongodbs.psmdb.percona.com"], &[], &[], &[]),
    op("rabbitmq", "RabbitMQ", &["rabbitmqclusters.rabbitmq.com"], &["queues.rabbitmq.com", "users.rabbitmq.com"], &[], &[]),
    op("flux", "Flux", &[flux::KS, flux::HR], &["gitrepositories.source.toolkit.fluxcd.io", "ocirepositories.source.toolkit.fluxcd.io", "buckets.source.toolkit.fluxcd.io", "helmrepositories.source.toolkit.fluxcd.io", "helmcharts.source.toolkit.fluxcd.io"], &[], &[]),
    op("flagger", "Flagger", &[flagger::CANARIES], &["metrictemplates.flagger.app", "alertproviders.flagger.app"], &[], &[Kind::Events]),
    op("tekton", "Tekton", &["pipelineruns.tekton.dev"], &["pipelines.tekton.dev"], &[], &[]),
    op("policies", "Policies (Kyverno, Gatekeeper)", &["clusterpolicies.kyverno.io", "constrainttemplates.templates.gatekeeper.sh"], &["policies.kyverno.io"], &[], &[]),
    op("crossplane", "Crossplane", &["providers.pkg.crossplane.io"], &["compositeresourcedefinitions.apiextensions.crossplane.io", "compositions.apiextensions.crossplane.io"], &[], &[]),
    op("longhorn", "Longhorn", &["volumes.longhorn.io"], &["nodes.longhorn.io"], &[], &[]),
    op("metallb", "MetalLB", &["ipaddresspools.metallb.io"], &["l2advertisements.metallb.io", "bgppeers.metallb.io", "bgpadvertisements.metallb.io"], &[], &[Kind::Services]),
    op("keycloak", "Keycloak", &["keycloaks.k8s.keycloak.org"], &["keycloakrealmimports.k8s.keycloak.org"], &[], &[]),
    images("vault", "Vault & OpenBao", "Vault and OpenBao server images"),
    images("datastores", "Data stores", "Cassandra, CockroachDB, ClickHouse, Milvus, IndentiaDB and Fuseki"),
    images("inference", "Inference servers", "Ollama, SGLang, TEI, Triton, LMCache and llm-d"),
    images("accelerators", "NVIDIA components", "NVIDIA operators, KAI, Grove, Dynamo, DRA, CC Manager and DCGM Exporter"),
    images("netservices", "Network services", "DNS, ingress controllers, Cilium and Istio"),
    images("telemetry", "Telemetry", "OpenTelemetry, Grafana, Loki, Tempo, Jaeger and kube-state-metrics"),
    images("runtimepolicy", "Runtime security", "OPA, Trivy and Falco"),
    images("platformtools", "Platform tools", "Backstage, OpenCost and Kubecost"),
    images("rancher", "Rancher", "Rancher servers and agents"),
    images("deliverytools", "Registry & delivery", "Harbor, Spegel, vCluster and Goldilocks"),
    images("serviceplane", "Service runtimes", "Linkerd, Dapr, NATS and SPIRE"),
    inventory("kserve", "KServe", &["inferenceservices.serving.kserve.io", "llminferenceservices.serving.kserve.io"], &["servingruntimes.serving.kserve.io", "clusterservingruntimes.serving.kserve.io"]),
    inventory("inferencepools", "Inference pools", &["inferencepools.inference.networking.k8s.io", "inferencepools.inference.networking.x-k8s.io"], &[]),
    inventory("elasticstack", "Elastic observability", &["kibanas.kibana.k8s.elastic.co", "apmservers.apm.k8s.elastic.co", "agents.agent.k8s.elastic.co", "beats.beat.k8s.elastic.co", "logstashes.logstash.k8s.elastic.co"], &[]),
    inventory("kueue", "Kueue", &["clusterqueues.kueue.x-k8s.io", "localqueues.kueue.x-k8s.io"], &["resourceflavors.kueue.x-k8s.io","workloads.kueue.x-k8s.io"]),
    inventory("kuberay", "KubeRay", &["rayservices.ray.io", "rayclusters.ray.io"], &["rayjobs.ray.io"]),
    inventory("lws", "LeaderWorkerSet", &["leaderworkersets.leaderworkerset.x-k8s.io"], &[]),
    inventory("snapshots", "CSI snapshots", &["volumesnapshots.snapshot.storage.k8s.io", "volumesnapshotclasses.snapshot.storage.k8s.io"], &["volumesnapshotcontents.snapshot.storage.k8s.io"]),
    inventory("linstor", "LINSTOR (Piraeus)", &["linstorclusters.piraeus.io"], &["linstorsatelliteconfigurations.piraeus.io"]),
    inventory("trident", "Trident Operator", &["tridentorchestrators.trident.netapp.io"], &[]),
    inventory("kubevirt", "KubeVirt", &["virtualmachines.kubevirt.io", "virtualmachineinstances.kubevirt.io"], &[]),
    inventory("rollouts", "Argo Rollouts", &["rollouts.argoproj.io"], &["analysisruns.argoproj.io"]),
    inventory("knative", "Knative Serving", &["services.serving.knative.dev"], &["revisions.serving.knative.dev", "routes.serving.knative.dev"]),
];

/// The other superpowers: (id, name, what finds it, page).
pub(super) const OWN: &[(&str, &str, &str, View)] = &[
    ("needs", "Needs a look", "always there", View::Needs),
    ("incident", "Incident Room", "always there", View::Incident),
    ("readiness", "Readiness", "always there", View::Readiness),
    ("security", "Security", "always there", View::Security),
    ("netlab", "Network Lab", "always there", View::NetLab),
    ("shell", "Shell", "always there", View::Shells),
    ("hive", "Pod Hive", "always there", View::Hive),
    ("releases", "Releases", "always there", View::Releases),
    ("autoscaling", "Autoscaling", "always there", View::Autoscaling),
    ("grafana", "Nodes (Grafana)", "a Grafana in Settings > Special monitoring", View::Observatory),
    ("proxmox", "Proxmox", "one that is set up here, or a cluster that runs on it", View::Proxmox),
    ("aqua", "Aqua Security", "an Aqua console in Settings > Special monitoring", View::Aqua),
    ("postgres", "Postgres Clusters", "CloudNativePG clusters", View::Postgres),
    ("elastic", "Elasticsearch", "Elasticsearch run by ECK", View::Elastic),
    ("pulsar", "Pulsar", "pods that run Pulsar", View::Pulsar),
    ("silo", "S3 storage", "in-cluster S3 servers including Silo, MinIO and Ceph RGW", View::Silo),
    ("vllm", "vLLM", "pods that run vLLM", View::Vllm),
    ("dex", "Dex", "pods that run Dex", View::Dex),
];

/// Switches that are a tab of another superpower's page: (the tab's id, the superpower whose page it is). Settings
/// shows them indented under it, and what each is set to still holds for its tab alone. A tab that is an operator's
/// page has no sidebar entry of its own; its old `View` and name open the page on that tab (`keda_alias`).
pub(super) const TAB_OF: &[(&str, &str)] = &[("needs", "incident"), ("keda", "autoscaling")];

/// The order of these superpowers with each tab right under the superpower it belongs to (the rest as they were).
pub(super) fn tabs_under(ids: &[&str]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..ids.len()).filter(|i| !TAB_OF.iter().any(|t| t.0 == ids[*i])).collect();
    for (i, id) in ids.iter().enumerate() {
        if let Some(t) = TAB_OF.iter().find(|t| t.0 == *id) {
            // After its page, and after the tabs already put there.
            let at = order.iter().rposition(|j| ids[*j] == t.1 || TAB_OF.iter().any(|x| x.0 == ids[*j] && x.1 == t.1)).map(|p| p + 1).unwrap_or(order.len());
            order.insert(at, i);
        }
    }
    order
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Choice {
    Auto,
    On,
    Off,
}

/// Whether the superpower is a tab of another's page.
pub(super) fn is_tab(id: &str) -> bool {
    TAB_OF.iter().any(|t| t.0 == id)
}

pub(super) fn op_index(id: &str) -> Option<u8> {
    OPS.iter().position(|o| o.id == id).map(|i| i as u8)
}

/// The superpower a page belongs to.
pub(super) fn power_of(v: View) -> Option<&'static str> {
    match v {
        View::Op(i) => OPS.get(i as usize).map(|o| o.id),
        View::Agent => Some("incident"),
        View::NetReach => Some("netlab"),
        View::Access => Some("security"),
        v => OWN.iter().find(|o| o.3 == v).map(|o| o.0),
    }
}

/// What was found of an operator in a cluster.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Seen {
    Yes,
    No,
    Refused,
}

#[derive(Default)]
pub(super) struct Powers {
    /// (cluster, kind) -> whether there are any.
    seen: HashMap<(String, String), Seen>,
    pub(super) asked: HashMap<String, Instant>,
    /// Lists of operators: when each was last read is in the lists themselves.
    pub bad_only: bool,
    /// Slow kinds were asked for.
    pub slow: bool,
    /// OpenShift: the tab, and the platform's own namespaces too.
    pub os_tab: usize,
    pub os_system: bool,
    /// The object whose page within an operator's page is open.
    pub sel: Option<crds::CustomSel>,
    /// Answers of things that aren't lists ("routes|ctx", "alerts|ctx|ns"...).
    pub answers: HashMap<String, Option<Result<Value, String>>>,
    pub asked_at: HashMap<String, Instant>,
    /// Argo CD's page: the chips, the grouping, the rows opened by hand.
    pub argo: argoview::ArgoUi,
    /// Monitoring's Prometheus tab is open (else Alerts, the one it opens on).
    pub mon_prom: bool,
    /// The Needs a look page: the filter and what was gathered.
    pub needs: attention::NeedsUi,
    /// Ceph's used bytes over time, per cluster.
    pub ceph: HashMap<String, std::collections::VecDeque<(f64, f64)>>,
    /// The Autoscaling page: its open tab.
    pub scaling: scaling::ScalingUi,
}

impl KubedogApp {
    /// Whether the operators of this cluster were looked for (what a picture waits for).
    pub(super) fn powers_probed(&self, ctx: &str) -> bool {
        self.powers.seen.keys().any(|k| k.0 == ctx)
    }

    pub(super) fn power_choice(&self, id: &str) -> Choice {
        match self.switches().get(id).map(|s| s.as_str()) {
            Some("on") => Choice::On,
            Some("off") => Choice::Off,
            _ => Choice::Auto,
        }
    }

    pub(super) fn power_off(&self, id: &str) -> bool {
        self.power_choice(id) == Choice::Off
    }

    /// Whether the open clusters have it.
    pub(super) fn power_found(&self, id: &str) -> bool {
        match id {
            "needs" | "incident" | "readiness" | "security" | "netlab" | "shell" | "hive" | "releases" | "autoscaling" => true,
            "grafana" => self.has_grafana(),
            "rancher" if self.active.iter().any(|c| self.prefs.rancher.contains_key(c)) => true,
            "proxmox" => self.has_proxmox(),
            "aqua" => self.has_aqua(),
            "postgres" => self.has_pg(),
            "elastic" => self.has_elastic(),
            "pulsar" => self.has_pulsar(),
            "silo" => self.has_silo(),
            "vllm" => self.has_vllm(),
            "dex" => self.has_dex(),
            _ => {
                let Some(i) = op_index(id) else { return false };
                if !OPS[i as usize].images.is_empty() {
                    return self.active.iter().any(|c| self.readable_list(c, Kind::Pods).is_some_and(|l| !l.components(id).is_empty()));
                }
                let gpu = id == "gpu" && self.active.iter().any(|c| self.refs(c, Kind::Nodes, "").unwrap_or_default().iter().any(|n| !opinfra::gpus(&n["status"]["allocatable"]).is_empty()));
                let redis = id == "redis" && self.has_redis();
                gpu || redis || OPS[i as usize].find.iter().any(|k| self.active.iter().any(|c| self.powers.seen.get(&(c.clone(), k.to_string())) == Some(&Seen::Yes)))
            }
        }
    }

    pub(super) fn power_shown(&self, id: &str) -> bool {
        match self.power_choice(id) {
            Choice::On => true,
            Choice::Off => false,
            Choice::Auto => self.power_found(id),
        }
    }

    /// The pages in the sidebar and in search, in order.
    pub(super) fn power_pages(&self) -> Vec<(View, &'static str)> {
        let mut v: Vec<(View, &'static str)> = vec![];
        for o in OWN.iter().filter(|o| (self.power_shown(o.0) || self.tab_shown_on(o.0)) && o.0 != "grafana") {
            v.push((o.3, o.1));
        }
        // Needs a look, the Incident Room and the Ai Agent are tabs of one entry (roomtabs.rs).
        self.room_merge(&mut v);
        for (i, o) in OPS.iter().enumerate() {
            if o.id == "prom" {
                // Monitoring: one entry for its tabs (Alerts, Prometheus, and the Nodes of a Grafana).
                v.extend(self.mon_entry().map(|e| (e, "Monitoring")));
            } else if !is_tab(o.id) && self.power_shown(o.id) {
                v.push((View::Op(i as u8), o.label));
            }
        }
        // Security's tabs (Findings, Access, Images, Policies) are one entry.
        self.security_fold(network::merge_pages(v))
    }

    /// Whether a tab of this page's is shown: the page is in the sidebar for it even when its own switch is Off.
    pub(super) fn tab_shown_on(&self, page: &str) -> bool {
        TAB_OF.iter().any(|t| t.1 == page && op_index(t.0).is_some() && self.power_shown(t.0))
    }

    /// The tabs of the pages, as places to go to in search: ("Autoscaling: KEDA").
    pub(super) fn tab_pages(&self) -> Vec<(View, String)> {
        TAB_OF
            .iter()
            .filter(|t| self.power_shown(t.0))
            .filter_map(|t| {
                let page = OWN.iter().find(|o| o.0 == t.1)?;
                let op = op_index(t.0).map(|i| (View::Op(i), OPS[i as usize].label))?;
                Some((op.0, format!("{}: {}", page.1, op.1)))
            })
            .collect()
    }

    /// Once per cluster (and again when asked): is there at least one of each operator's kinds?
    pub(super) fn probe_powers(&mut self, force: bool) {
        if self.demo {
            return;
        }
        self.sync_crds();
        for c in self.active.clone() {
            if !force && self.powers.asked.contains_key(&c) {
                continue;
            }
            if self.lists.get(&Self::list_key(&c, Kind::CustomResourceDefinitions)).map(|l| l.fetched.is_none()).unwrap_or(true) {
                continue;
            }
            self.powers.asked.insert(c.clone(), Instant::now());
            let mut paths: Vec<(String, String, String, bool)> = vec![];
            let available = self.crds_of(&c);
            for o in OPS.iter().filter(|o| !self.power_off(o.id)) {
                for f in o.find {
                    if let Some(rest) = f.strip_prefix('/') {
                        let mut p = rest.split('/');
                        if let (Some(g), Some(v), Some(pl)) = (p.next(), p.next(), p.next()) {
                            paths.push((f.to_string(), format!("/apis/{g}/{v}"), pl.to_string(), true));
                        }
                    } else if let Some(k) = available.iter().find(|k| k.key == *f) {
                        paths.push((f.to_string(), format!("/apis/{}/{}", k.group, k.version), k.plural.clone(), k.namespaced));
                    }
                }
            }
            let own = self.default_ns(&c);
            let reach = self.reach(&c);
            let known = self.namespaces.get(&c).cloned().unwrap_or_default();
            let ctx = c.clone();
            self.spawn(move |k| {
                let limited = reach.limit(k, &ctx, false);
                let names = |k: &Kubectl| match &limited {
                    Some(p) => expand_namespaces(k, &ctx, p, &known).unwrap_or_default(),
                    None => visible_namespaces(k, &ctx).unwrap_or_default(),
                };
                let mut spaces: Option<Vec<String>> = None;
                let mut out = serde_json::Map::new();
                for (key, base, plural, namespaced) in paths {
                    let get = |p: String| k.run(&raw_args(&ctx, &p)).and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string())).map(|v| v["items"].as_array().map(|a| !a.is_empty()).unwrap_or(false));
                    // kubectl's name for the kind, to ask about the right before trying.
                    let what = match base.split('/').nth(2).filter(|_| base.starts_with("/apis/")) {
                        Some(group) => format!("{plural}.{group}"),
                        None => plural.clone(),
                    };
                    let mut r = if (limited.is_some() && namespaced) || !reach.may_list(k, &ctx, &what) { Err("forbidden".into()) } else { get(format!("{base}/{plural}?limit=1")) };
                    if namespaced && r.as_ref().err().map(|e: &String| is_refusal(e) || e == "forbidden").unwrap_or(false) {
                        let list = spaces.get_or_insert_with(|| {
                            let v = names(k);
                            if v.is_empty() { vec![own.clone()] } else { v }
                        });
                        for n in list.iter().take(20) {
                            let x = if reach.may_list_in(k, &ctx, &what, n) { get(format!("{base}/namespaces/{n}/{plural}?limit=1")) } else { Err("forbidden".into()) };
                            let found = x == Ok(true);
                            if x.is_ok() || r.is_err() {
                                r = x;
                            }
                            if found {
                                break;
                            }
                        }
                    }
                    let word = match r { Ok(true) => "yes", Ok(false) => "no", Err(e) if is_refusal(&e) => "refused", Err(_) => "no" };
                    out.insert(key, Value::String(word.into()));
                }
                Msg::Text { key: format!("powers|{ctx}"), result: Ok(Value::Object(out).to_string()) }
            });
        }
    }

    /// The custom kinds one cluster has.
    fn crds_of(&self, ctx: &str) -> Vec<crds::CrdKind> {
        let Some(l) = self.lists.get(&Self::list_key(ctx, Kind::CustomResourceDefinitions)) else { return vec![] };
        let names: HashSet<&str> = l.items.iter().filter_map(|o| o["metadata"]["name"].as_str()).collect();
        self.crds.iter().filter(|k| names.contains(k.key.as_str())).cloned().collect()
    }

    /// What was found in a cluster, by the names it's kept under.
    pub(super) fn powers_yes(&self, ctx: &str) -> Vec<String> {
        let mut v: Vec<String> = self.powers.seen.iter().filter(|((c, _), s)| c == ctx && **s == Seen::Yes).map(|((_, k), _)| k.clone()).collect();
        v.sort();
        v
    }

    /// What a cluster had last time, until it has been asked: only where nothing is known yet. It shows the entry
    /// in the sidebar and nothing more: no list is read from it, and the cluster's own answer replaces it.
    pub(super) fn powers_assume(&mut self, ctx: &str, had: &[String]) {
        if self.powers.asked.contains_key(ctx) {
            return;
        }
        for k in had {
            self.powers.seen.entry((ctx.to_string(), k.clone())).or_insert(Seen::Yes);
        }
    }

    pub(super) fn on_powers(&mut self, key: &str, result: &Result<String, String>) -> bool {
        if let Some(ctx) = key.strip_prefix("powers|") {
            if let Some(Value::Object(m)) = result.as_ref().ok().and_then(|t| serde_json::from_str(t).ok()) {
                for (k, v) in m {
                    let s = match v.as_str() { Some("yes") => Seen::Yes, Some("refused") => Seen::Refused, _ => Seen::No };
                    self.powers.seen.insert((ctx.to_string(), k), s);
                }
            }
            return true;
        }
        if let Some(k) = key.strip_prefix("answer|") {
            let v = result.as_ref().map_err(|e| e.clone()).and_then(|t| serde_json::from_str(t).map_err(|e| e.to_string()));
            self.powers.answers.insert(k.to_string(), Some(v));
            return true;
        }
        false
    }

    /// Ask something once (or again after `every`): the answer is JSON, kept under `key`.
    pub(super) fn ask(&mut self, key: &str, every: u64, force: bool, f: impl FnOnce(&Kubectl) -> Result<String, String> + Send + 'static) {
        if self.demo || matches!(self.powers.answers.get(key), Some(None)) {
            return;
        }
        if !force && self.powers.asked_at.get(key).map(|t| t.elapsed() < Duration::from_secs(every)).unwrap_or(false) {
            return;
        }
        self.powers.asked_at.insert(key.to_string(), Instant::now());
        // An answer that's there stays until the new one comes.
        if !self.powers.answers.contains_key(key) {
            self.powers.answers.insert(key.to_string(), None);
        }
        let key = format!("answer|{key}");
        self.spawn(move |k| Msg::Text { key, result: f(k) });
    }

    pub(super) fn answer(&self, key: &str) -> Option<&Result<Value, String>> {
        self.powers.answers.get(key).and_then(|a| a.as_ref())
    }

    /// Read the kinds of the operator whose page is open.
    pub(super) fn refresh_op(&mut self, force: bool) {
        self.probe_powers(false);
        let View::Op(i) = self.view else { return };
        let Some(o) = OPS.get(i as usize) else { return };
        if self.power_off(o.id) {
            return;
        }
        self.sync_crds();
        for k in diagnostics::related(o.id) { self.read_custom(k, 60, force); }
        for k in o.find {
            self.read_custom(k, 20, force);
        }
        for k in o.more {
            self.read_custom(k, 60, force);
        }
        if self.powers.slow {
            for k in o.slow {
                self.read_custom(k, 120, force);
            }
        }
        self.refresh_op_extra(o.id, force);
    }

    /// Read a custom kind in every open cluster that has it, at most every so many seconds.
    pub(super) fn read_custom(&mut self, key: &str, every: u64, force: bool) {
        let Some(i) = self.crd_index(key) else { return };
        for c in self.active.clone() {
            let l = self.lists.get(&Self::custom_list_key(&c, &self.crds[i as usize]));
            let has = self.lists.get(&Self::list_key(&c, Kind::CustomResourceDefinitions)).map(|l| l.items.iter().any(|o| o["metadata"]["name"].as_str() == Some(key))).unwrap_or(false);
            let refused = l.and_then(|l| l.error.as_deref()).map(is_refusal).unwrap_or(false);
            let stale = l.and_then(|l| l.fetched).map(|t| t.elapsed() >= Duration::from_secs(every)).unwrap_or(true);
            if has && (force || (stale && !refused)) {
                self.fetch_custom(&c, i);
            }
        }
    }

    /// The kinds read besides its own while an operator's page is open. Argo CD's page shows an app's pods under its
    /// workloads, so those are read once an app is open.
    pub(super) fn op_kinds(&self, o: &Op) -> Vec<Kind> {
        // An open page can be switched off in Settings.
        if self.power_off(o.id) {
            return vec![];
        }
        let mut k = o.kinds.to_vec();
        if matches!(o.id,"inferencepools"|"kserve"|"lws"|"kuberay"|"snapshots") { k.push(Kind::Pods); }
        if matches!(o.id,"accelerators"|"datastores"|"telemetry"|"serviceplane"|"inference"|"deliverytools"|"platformtools"){
            if o.id=="deliverytools" && self.crd_index("verticalpodautoscalers.autoscaling.k8s.io").is_some(){
                k.extend([Kind::Deployments,Kind::StatefulSets,Kind::DaemonSets]);
            }
            for c in self.active.iter().filter(|c|self.ctx_shown(c)){
                if let Some(list)=self.readable_list(c,Kind::Pods).filter(|l|l.error.is_none()){list.component_kinds(o.id,&mut k);}
            }
        }
        if matches!(o.id,"netservices"|"deliverytools"){k.push(Kind::Ingresses);}
        if matches!(o.id,"datastores"|"accelerators"|"telemetry") && diagnostics::related(o.id).iter().any(|key|self.crd_index(key).is_some()) {
            for kind in [Kind::Deployments,Kind::StatefulSets,Kind::DaemonSets] {
                if !k.contains(&kind){k.push(kind)}
            }
        }
        if o.id=="rollouts" { k.push(Kind::ReplicaSets); }
        if matches!(o.id,"trident"|"linstor"){k.push(Kind::StorageClasses);}
        if o.id=="inferencepools" { k.extend([Kind::Services,Kind::EndpointSlices]); }
        if matches!(o.id,"datastores"|"vault"|"inference"|"telemetry"|"serviceplane"|"deliverytools"|"snapshots"|"linstor"|"trident") { k.push(Kind::PersistentVolumeClaims); }
        if !o.images.is_empty() { k.extend([Kind::Services, Kind::EndpointSlices, Kind::Events]); }
        if o.id == "argo" && self.powers.sel.is_some() {
            k.extend([Kind::Pods, Kind::Deployments, Kind::StatefulSets, Kind::DaemonSets, Kind::Jobs]);
        }
        // The pods behind each object of the generic pages (opwhyview.rs).
        if !self.power_off(o.id) && opwhyview::wants_pods(o.id) && !k.contains(&Kind::Pods) {
            k.push(Kind::Pods);
        }
        k
    }

    /// Are the lists of the operator's page still being read for the first time?
    pub(super) fn op_loading(&self) -> bool {
        let View::Op(i) = self.view else { return false };
        let Some(o) = OPS.get(i as usize) else { return false };
        if !o.images.is_empty() || self.power_off(o.id) { return false; }
        let crds = |c: &String| self.lists.get(&Self::list_key(c, Kind::CustomResourceDefinitions));
        if self.active.iter().any(|c| crds(c).map(|l| l.fetched.is_none() && l.error.is_none()).unwrap_or(true)) {
            return true;
        }
        let first = |c: &String, k: &str| -> bool {
            let has = crds(c).map(|l| l.items.iter().any(|o| o["metadata"]["name"].as_str() == Some(k))).unwrap_or(false);
            has && self.crd_index(k).map(|i| self.lists.get(&Self::custom_list_key(c, &self.crds[i as usize])).map(|l| l.fetched.is_none() && l.error.is_none()).unwrap_or(true)).unwrap_or(true)
        };
        o.find.iter().chain(o.more).any(|k| self.active.iter().any(|c| first(c, k))) || self.powers.answers.values().any(|a| a.is_none())
    }

    /// Settings > Superpowers.
    pub(super) fn settings_powers(&mut self, ui: &mut Ui) {
        settings::title(ui, "Superpowers", "Auto shows detected pages. On keeps a page visible. Off hides it and stops its own reads.");
        ui.label(RichText::new(self.layout_label()).color(TEXT_MUTED()));
        let mut change: Option<(String, Choice)> = None;
        let mut again = false;
        // For pictures.
        if self.screenshot.is_some() && std::env::var("KUBEDOG_SHOT_SETUP").is_ok() {
            self.proxmox.setup = std::env::var("KUBEDOG_SHOT_SETUP").as_deref() != Ok("netlab");
            self.netlab.setup = !self.proxmox.setup;
        }
        ui.horizontal(|ui| {
            again = button(ui, "Look again", false, false);
            for (t, c) in [("All Auto", Choice::Auto), ("All Off", Choice::Off)] {
                if button(ui, t, false, false) {
                    change = Some((String::new(), c));
                }
            }
        });
        ui.add_space(8.0);
        let list: Vec<(&str, &str, String)> = network::group(OWN.iter().map(|o| (o.0, o.1, o.2.to_string())).chain(OPS.iter().map(|o| (o.id, o.label, if !o.images.is_empty() { o.images.to_string() } else { o.find.iter().map(|f| f.split('/').next_back().unwrap_or(f).split('.').next().unwrap_or(f)).collect::<Vec<_>>().join(", ") + if o.id == "redis" { ", pods that run Redis or Valkey" } else { "" } }))).collect());
        let list: Vec<(&str, &str, String)> = tabs_under(&list.iter().map(|l| l.0).collect::<Vec<_>>()).into_iter().map(|i| list[i].clone()).collect();
        // Security's tabs (Images, Policies) sit under it, indented.
        let mut list = secpage::tabs_under_security(list);
        // Monitoring is one superpower with the switches of its tabs under it: Alerts and Prometheus, and the Nodes of a Grafana.
        if let (Some(g), Some(p)) = (list.iter().position(|l| l.0 == "grafana"), list.iter().position(|l| l.0 == "prom")) {
            let g = list.remove(g);
            let p = list.iter().position(|l| l.0 == "prom").unwrap_or(p);
            list.insert(p + 1, g);
            list.insert(p, ("monitoring", "Monitoring", String::new()));
        }
        card(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for (j, (id, label, finds)) in list.iter().enumerate() {
                // Superpowers that are tabs of one page: its name, and the switches of the tabs indented under it.
                if *id == network::SWITCHES[0] {
                    self.settings_merged(ui, network::NAME, &network::SWITCHES, j > 0);
                }
                let indent = if network::SWITCHES.contains(id) || TAB_OF.iter().any(|t| t.0 == *id) || secpage::is_tab(id) { u(18.0) } else { 0.0 };
                let label = network::switch_label(id).unwrap_or(label);
                let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), u(40.0)), Sense::hover());
                if j > 0 {
                    ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, BORDER_SUBTLE()));
                }
                // The merged superpower itself has no switch: the switches of its tabs are the rows under it.
                if *id == "monitoring" {
                    ui.painter().circle_filled(egui::pos2(r.left() + u(6.0), r.center().y), u(4.5), if self.mon_entry().is_some() { SUCCESS() } else { BORDER_DEFAULT() });
                    pg::label_at(ui, ui.painter(), egui::pos2(r.left() + u(20.0), r.center().y), label, 14.0, TEXT_DEFAULT(), u(220.0));
                    pg::label_at(ui, ui.painter(), egui::pos2(r.left() + u(250.0), r.center().y), "the alerts, Prometheus and the nodes: one page with a tab for each, switched here", 12.0, TEXT_PLACEHOLDER(), (r.width() - u(250.0) - u(20.0)).max(10.0));
                    continue;
                }
                let (label, left) = match *id {
                    "prom" => ("Alerts and Prometheus", u(18.0)),
                    "grafana" => ("Nodes (Grafana)", u(18.0)),
                    _ => (label, 0.0),
                };
                let found = self.power_found(id);
                let choice = self.power_choice(id);
                let shown = self.power_shown(id);
                ui.painter().circle_filled(egui::pos2(r.left() + (indent + left) + u(6.0), r.center().y), u(4.5), if shown { SUCCESS() } else { BORDER_DEFAULT() });
                pg::label_at(ui, ui.painter(), egui::pos2(r.left() + (indent + left) + u(20.0), r.center().y), label, 14.0, if choice == Choice::Off { TEXT_SUBTLE() } else { TEXT_DEFAULT() }, u(220.0) - (indent + left));
                let words = if *finds == "always there" {
                    String::new()
                } else if found {
                    "found".to_string()
                } else if op_index(id).map(|i| OPS[i as usize].find.iter().any(|k| self.active.iter().any(|c| self.powers.seen.get(&(c.clone(), k.to_string())) == Some(&Seen::Refused)))).unwrap_or(false) {
                    format!("your account can't see {finds}")
                } else if self.active.is_empty() || !self.connected {
                    format!("looks for {finds}")
                } else {
                    if op_index(id).is_some_and(|i| !OPS[i as usize].images.is_empty()) { format!("looks for {finds}") } else if op_index(id).is_some() && !self.active.iter().all(|c| self.powers.seen.keys().any(|k| k.0 == *c)) { "looking…".into() } else { format!("not found ({finds})") }
                };
                pg::label_at(ui, ui.painter(), egui::pos2(r.left() + u(250.0), r.center().y), &words, 12.0, if found { SUCCESS() } else { TEXT_PLACEHOLDER() }, (r.width() - u(250.0) - u(if matches!(*id, "proxmox" | "grafana" | "aqua" | "netlab" | "rancher") { 330.0 } else { 230.0 })).max(10.0));
                if matches!(*id, "proxmox" | "grafana" | "aqua" | "netlab" | "rancher") {
                    let open = match *id { "proxmox" => self.proxmox.setup, "netlab" => self.netlab.setup, _ => false };
                    let b = egui::Rect::from_min_size(egui::pos2(r.right() - u(304.0), r.center().y - u(13.0)), egui::vec2(u(88.0), u(26.0)));
                    let resp = ui.interact(b, ui.id().with(("power-set", id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    ui.painter().rect(b, CornerRadius::same(6), if resp.hovered() { BG_HOVER() } else { Color32::TRANSPARENT }, Stroke::new(1.0, BORDER_DEFAULT()), egui::StrokeKind::Inside);
                    ui.painter().text(b.center(), egui::Align2::CENTER_CENTER, if open { "Close" } else { "Settings" }, FontId::proportional(z(12.5)), PRIMARY_TEXT());
                    if resp.clicked() {
                        if *id == "rancher" {
                            self.settings_section = "Rancher";
                        } else if *id == "netlab" {
                            self.settings_section = "Helpers";
                        } else if *id == "proxmox" {
                            self.proxmox.setup = !open;
                        } else {
                            self.settings_section = "Special monitoring";
                        }
                    }
                }
                let mut x = r.right() - u(204.0);
                for (c, t) in [(Choice::Auto, "Auto"), (Choice::On, "On"), (Choice::Off, "Off")] {
                    let b = egui::Rect::from_min_size(egui::pos2(x, r.center().y - u(13.0)), egui::vec2(u(66.0), u(26.0)));
                    let resp = ui.interact(b, ui.id().with(("power", id, t)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    let on = choice == c;
                    ui.painter().rect_filled(b, CornerRadius::same(6), if on { PRIMARY() } else if resp.hovered() { BG_HOVER() } else { BG_MUTED() });
                    ui.painter().text(b.center(), egui::Align2::CENTER_CENTER, t, FontId::proportional(z(12.5)), if on { Color32::WHITE } else { TEXT_MUTED() });
                    if resp.clicked() {
                        change = Some((id.to_string(), c));
                    }
                    x += u(69.0);
                }
                // Its settings, under it.
                if *id == "netlab" && self.netlab.setup {
                    Frame::new().inner_margin(Margin { left: 20, right: 0, top: 4, bottom: 14 }).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.set_width(ui.available_width());
                        self.settings_netlab(ui);
                    });
                }
                if *id == "proxmox" && self.proxmox.setup {
                    Frame::new().inner_margin(Margin { left: 20, right: 0, top: 4, bottom: 14 }).show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 6.0;
                        ui.set_width(ui.available_width());
                        self.settings_proxmox(ui);
                    });
                }
            }
        });
        if let Some((id, c)) = change {
            let ids: Vec<String> = if id.is_empty() { list.iter().filter(|l| l.0 != "monitoring").map(|l| l.0.to_string()).collect() } else { vec![id] };
            for id in ids {
                if id == "rancher" && c == Choice::Off { self.rancher.clear(); }
                match c {
                    Choice::Auto => self.switches_mut().remove(&id),
                    Choice::On => self.switches_mut().insert(id, "on".into()),
                    Choice::Off => self.switches_mut().insert(id, "off".into()),
                };
            }
            self.save();
            again = c != Choice::Off;
        }
        if again {
            self.probe_powers(true);
        }
    }
}

impl KubedogApp {
    /// The row of a merged superpower in Settings > Superpowers: its name, with nothing to switch (each tab's
    /// switch is its own row under it).
    fn settings_merged(&self, ui: &mut Ui, name: &str, ids: &[&str], line: bool) {
        let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), u(34.0)), Sense::hover());
        if line {
            ui.painter().hline(r.x_range(), r.top(), Stroke::new(1.0, BORDER_SUBTLE()));
        }
        let shown = ids.iter().any(|id| self.power_shown(id));
        ui.painter().circle_filled(egui::pos2(r.left() + u(6.0), r.center().y), u(4.5), if shown { SUCCESS() } else { BORDER_DEFAULT() });
        pg::label_at(ui, ui.painter(), egui::pos2(r.left() + u(20.0), r.center().y), name, 14.0, TEXT_DEFAULT(), u(220.0));
        pg::label_at(ui, ui.painter(), egui::pos2(r.left() + u(250.0), r.center().y), "one page in the sidebar; each tab below has its own switch", 12.0, TEXT_PLACEHOLDER(), (r.width() - u(260.0)).max(10.0));
    }
}

/// Reading one address of the API, as it is.
pub(super) fn raw_args(ctx: &str, path: &str) -> Vec<String> {
    ["--context", ctx, "get", "--raw", path, &format!("--request-timeout={}", kube::REQUEST_TIMEOUT)].iter().map(|s| s.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_unique() {
        let ids: Vec<&str> = OWN.iter().map(|o| o.0).chain(OPS.iter().map(|o| o.id)).collect();
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());
        assert!(OPS.iter().all(|o| o.find.is_empty() != o.images.is_empty() && o.find.iter().all(|f| f.contains('.'))));
        for (i, o) in OPS.iter().enumerate() {
            assert_eq!(power_of(View::Op(i as u8)), Some(o.id));
            assert_eq!(view_from_name(&view_name(View::Op(i as u8))), Some(View::Op(i as u8)));
        }
        assert_eq!(power_of(View::Hive), Some("hive"));
        assert_eq!(power_of(View::Agent), Some("incident"));
        assert_eq!(view_from_name(&view_name(View::Agent)), Some(View::Agent));
        assert_eq!(power_of(View::Helm), None);
        assert_eq!(view_from_name("op:nothing"), None);
        assert_eq!(raw_args("c", "/apis/x?limit=1")[..4].join(" "), "--context c get --raw");
        // Every tab names a page and a superpower that are there.
        for (tab, page) in TAB_OF {
            assert!(OWN.iter().any(|o| o.0 == *page) && (OWN.iter().any(|o| o.0 == *tab) || op_index(tab).is_some()), "{tab} on {page}");
        }
    }

    #[test]
    fn keda_is_a_tab_of_autoscaling() {
        use scaling::ScaleTab::{Keda, Workloads};
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        let keda = View::Op(op_index("keda").unwrap());
        let in_sidebar = |a: &KubedogApp, v: View| a.power_pages().iter().any(|p| p.0 == v);
        // Not found: the page has the one tab, and KEDA has no place of its own.
        assert_eq!(a.scaling_tabs(), vec![Workloads]);
        assert!(in_sidebar(&a, View::Autoscaling) && !in_sidebar(&a, keda));
        assert!(a.tab_pages().is_empty());
        // Found by itself: a second tab, still one entry in the sidebar and in search under its page.
        a.active.push("c".into());
        a.powers.seen.insert(("c".into(), "scaledobjects.keda.sh".into()), Seen::Yes);
        assert_eq!(a.scaling_tabs(), vec![Workloads, Keda]);
        assert_eq!(a.power_pages().iter().filter(|p| p.0 == View::Autoscaling).count(), 1);
        assert!(!in_sidebar(&a, keda) && !a.power_pages().iter().any(|p| p.1 == "KEDA"));
        assert_eq!(a.tab_pages(), vec![(keda, "Autoscaling: KEDA".to_string())]);
        // The old page, its saved name and a link to it land on the KEDA tab.
        assert_eq!(power_of(keda), Some("keda"));
        assert_eq!(view_from_name("op:keda"), Some(keda));
        assert_eq!(a.keda_alias(View::Autoscaling), View::Autoscaling);
        a.powers.scaling.tab = Workloads;
        a.navigate(keda, None);
        assert_eq!((a.view, a.scaling_tab()), (View::Autoscaling, Keda));
        assert!(a.back.last().map(|n| n.view != keda).unwrap_or(true), "the old view never gets into the way back");
        // Off: the tab is gone and the page falls back to the other; nothing is read for KEDA.
        a.prefs.powers.insert("keda".into(), "off".into());
        assert_eq!(a.scaling_tabs(), vec![Workloads]);
        assert_eq!(a.scaling_tab(), Workloads);
        assert!(a.tab_pages().is_empty() && !in_sidebar(&a, keda));
        assert_eq!(a.scaling_kinds(), vec![Kind::HorizontalPodAutoscalers, Kind::Deployments, Kind::StatefulSets]);
        // On, with Autoscaling Off: the entry stays for the KEDA tab alone, and Autoscaling's own reads stop.
        a.prefs.powers.insert("keda".into(), "on".into());
        a.prefs.powers.insert("autoscaling".into(), "off".into());
        assert_eq!(a.scaling_tabs(), vec![Keda]);
        assert_eq!(a.scaling_tab(), Keda);
        assert!(in_sidebar(&a, View::Autoscaling));
        assert_eq!(a.scaling_kinds(), vec![Kind::Pods]);
        // Both Off: no tab, no entry, and nothing read.
        a.prefs.powers.insert("keda".into(), "off".into());
        assert!(a.scaling_tabs().is_empty() && a.scaling_kinds().is_empty());
        assert!(!in_sidebar(&a, View::Autoscaling) && !in_sidebar(&a, keda));
    }

    #[test]
    fn settings_lists_a_tab_under_its_page() {
        let ids: Vec<&str> = OWN.iter().map(|o| o.0).chain(OPS.iter().map(|o| o.id)).collect();
        let list: Vec<&str> = tabs_under(&ids).into_iter().map(|i| ids[i]).collect();
        let (page, tab) = (list.iter().position(|l| *l == "autoscaling").unwrap(), list.iter().position(|l| *l == "keda").unwrap());
        assert_eq!(tab, page + 1);
        // Nothing else moved, nothing was lost.
        let mut rest = list.clone();
        rest.retain(|l| !is_tab(l));
        let mut was = ids.clone();
        was.retain(|l| !is_tab(l));
        assert_eq!(rest, was);
    }

    #[test]
    fn a_tab_is_listed_under_its_superpower_and_keeps_its_own_switch() {
        let ids: Vec<&str> = OWN.iter().map(|o| o.0).chain(OPS.iter().map(|o| o.id)).collect();
        let order = tabs_under(&ids);
        let named: Vec<&str> = order.iter().map(|i| ids[*i]).collect();
        // Every one is listed once, Needs a look right under the Incident Room, the rest as they were.
        assert_eq!(named.len(), ids.len());
        assert_eq!(named.iter().collect::<HashSet<_>>().len(), ids.len());
        let p = named.iter().position(|i| *i == "incident").unwrap();
        assert_eq!(named[p + 1], "needs");
        let rest: Vec<&str> = named.iter().copied().filter(|i| !is_tab(i)).collect();
        assert_eq!(rest, ids.iter().copied().filter(|i| !is_tab(i)).collect::<Vec<_>>());
        // The ids are the ones saved choices already use: Off for one reads nothing for it, and only for it.
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        a.prefs.powers.insert("needs".into(), "off".into());
        assert!(a.power_off("needs") && !a.power_off("incident"));
        assert!(a.gather_looks(0).is_empty() && a.needs_kinds().is_empty());
        a.prefs.powers.remove("needs");
        a.prefs.powers.insert("incident".into(), "off".into());
        assert!(!a.power_off("needs") && a.power_shown("needs") && !a.power_shown("incident"));
        // A page that isn't a tab has no parent.
        assert!(!TAB_OF.iter().any(|t| t.0 == "readiness"));
    }
}
