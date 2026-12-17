//! Monitoring, firing alerts: which object each one is about (from its labels), what it means in plain words and what to
//! do, the worst first. What is decided is here, with its tests; `alerts_card` draws it on the Monitoring page.
//! The alerts are what the Alertmanager answers when the person asks it; nothing here reads or changes anything.

use super::dash::line;
use super::ops::{ago, obj, text};
use super::pg::{label_at, panel, pill};
use super::podxray::Go;
use super::work::said;
use super::*;

/// One firing alert, as the page keeps it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Alert {
    pub name: String,
    pub severity: String,
    pub text: String,
    pub since: Option<i64>,
    pub runbook: String,
    pub labels: Value,
}

impl Alert {
    pub fn from(a: &Value) -> Alert {
        Alert { name: text(&a["labels"]["alertname"]), severity: text(&a["labels"]["severity"]), text: a["text"].as_str().unwrap_or("").to_string(), since: pod::time_of(&a["at"]), runbook: a["runbook"].as_str().unwrap_or("").to_string(), labels: a["labels"].clone() }
    }

    /// Alerts that fire all the time on purpose, to show the way to the person works.
    pub fn on_purpose(&self) -> bool {
        matches!(self.name.as_str(), "Watchdog" | "InfoInhibitor" | "DeadMansSwitch")
    }

    pub fn tone(&self) -> Tone {
        match self.severity.as_str() {
            "critical" | "page" | "error" => Tone::Danger,
            "warning" => Tone::Warning,
            _ => Tone::Info,
        }
    }
}

/// What an alert is about.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum Target {
    Object { kind: Kind, ns: String, name: String },
    /// Nothing in its labels names one object (the cluster's own parts, or a namespace's quota).
    Cluster,
}

fn kind_word(k: Kind) -> &'static str {
    match k {
        Kind::Deployments => "Deployment",
        Kind::StatefulSets => "StatefulSet",
        Kind::DaemonSets => "DaemonSet",
        Kind::Jobs => "Job",
        Kind::CronJobs => "CronJob",
        Kind::ReplicaSets => "ReplicaSet",
        Kind::Pods => "Pod",
        Kind::Nodes => "Node",
        Kind::PersistentVolumeClaims => "Volume claim",
        Kind::Services => "Service",
        Kind::HorizontalPodAutoscalers => "Autoscaler",
        Kind::Namespaces => "Namespace",
        _ => "Object",
    }
}

impl Target {
    pub fn words(&self) -> (String, &'static str) {
        match self {
            Target::Object { kind, ns, name } if ns.is_empty() => (name.clone(), kind_word(*kind)),
            Target::Object { kind, ns, name } => (format!("{ns}/{name}"), kind_word(*kind)),
            Target::Cluster => ("The cluster itself".into(), "not one object"),
        }
    }
}

/// The workload a pod belongs to, by (namespace, pod): what the pods of the cluster say.
pub(super) fn pod_owners(pods: &[&Value]) -> HashMap<(String, String), (Kind, String)> {
    let mut m = HashMap::new();
    for p in pods {
        if let Some((_, name, Some(kind))) = nodeloss::owner_of(p) {
            m.insert((ns_of_pod(p), p["metadata"]["name"].as_str().unwrap_or("").to_string()), (kind, name));
        }
    }
    m
}

fn ns_of_pod(p: &Value) -> String {
    p["metadata"]["namespace"].as_str().unwrap_or("").to_string()
}

/// What the labels of an alert point at: the workload of a pod it names (or the pod when nothing makes it), else the
/// object a label of kube-state-metrics names, else the node, else the namespace.
pub(super) fn target_of(labels: &Value, owners: &HashMap<(String, String), (Kind, String)>) -> Target {
    let l = |k: &str| labels[k].as_str().filter(|s| !s.is_empty());
    let ns = l("namespace").unwrap_or("").to_string();
    let to = |kind: Kind, ns: &str, name: &str| Target::Object { kind, ns: ns.into(), name: name.into() };
    if let Some(p) = l("pod") {
        return match owners.get(&(ns.clone(), p.to_string())) {
            Some((k, n)) => to(*k, &ns, n),
            None => to(Kind::Pods, &ns, p),
        };
    }
    for (label, kind) in [("deployment", Kind::Deployments), ("statefulset", Kind::StatefulSets), ("daemonset", Kind::DaemonSets), ("cronjob", Kind::CronJobs), ("job_name", Kind::Jobs), ("horizontalpodautoscaler", Kind::HorizontalPodAutoscalers), ("persistentvolumeclaim", Kind::PersistentVolumeClaims)] {
        if let Some(n) = l(label) {
            return to(kind, &ns, n);
        }
    }
    if let Some(n) = l("node") {
        return to(Kind::Nodes, "", n);
    }
    if let Some(n) = l("service") {
        return to(Kind::Services, &ns, n);
    }
    if !ns.is_empty() {
        return to(Kind::Namespaces, "", &ns);
    }
    Target::Cluster
}

/// What an alert means and what to do, for the alerts of the usual kits (kube-prometheus, the Kubernetes mixin,
/// node-exporter, cert-manager's, Alertmanager's and Prometheus's own): (what it means, what to do).
pub(super) fn explain(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name {
        "KubePodCrashLooping" => ("A container keeps crashing and starting again.", "Open the pod's logs for the run before the last crash, and its events; “OOMKilled” means the memory limit is too low, a failing probe means the probe or the app is wrong."),
        "KubePodNotReady" => ("A pod has been not ready for a long time.", "Open the pod: its events say why (pending: no node fits; running: the readiness probe fails; waiting: image or config)."),
        "KubeContainerWaiting" => ("A container waits and doesn't start.", "Open the pod: the waiting reason (ImagePullBackOff, CreateContainerConfigError…) says what to fix."),
        "KubeDeploymentReplicasMismatch" | "KubeStatefulSetReplicasMismatch" => ("Fewer pods are ready than it asks for.", "Open its pods and see why the others aren't ready (events, logs); a stuck rollout is the usual cause."),
        "KubeDeploymentRolloutStuck" | "KubeStatefulSetUpdateNotRolledOut" | "KubeDaemonSetRolloutStuck" => ("A rollout has stopped half way.", "Open the new pods: they don't become ready (image, config, probe) or can't be placed."),
        "KubeDeploymentGenerationMismatch" | "KubeStatefulSetGenerationMismatch" => ("A change made to it hasn't been picked up.", "Look at the controller manager's pods and the workload's events."),
        "KubeDaemonSetNotScheduled" | "KubeDaemonSetMisScheduled" => ("A daemon set's pods aren't on every node they should be.", "Look at the nodes without one: a taint, a full node or a selector keeps it away."),
        "KubeJobFailed" | "KubeJobNotCompleted" => ("A job failed or runs too long.", "Open the job's pod and read its logs; remove the job once it's understood."),
        "KubeHpaMaxedOut" => ("It already runs as many pods as its autoscaler allows, and wants more.", "Raise maxReplicas if the nodes have room, or find out why the load is high."),
        "KubeHpaReplicasMismatch" => ("The autoscaler's number of pods isn't reached.", "Open the autoscaler: its conditions say why (no metrics, no room)."),
        "KubePersistentVolumeFillingUp" | "KubePersistentVolumeInodesFillingUp" => ("A volume will be full soon.", "Free space in it, or make the claim bigger (if its storage class allows it)."),
        "KubePersistentVolumeErrors" => ("A volume is in a bad state.", "Open the volume: its events say why it failed to bind or be recycled."),
        "KubeQuotaAlmostFull" | "KubeQuotaFullyUsed" | "KubeQuotaExceeded" => ("A namespace is using up its quota.", "Raise the quota or free something; new pods are refused when it's full."),
        "CPUThrottlingHigh" => ("A container is held back by its CPU limit.", "Raise its CPU limit (or take it off), or find what keeps it so busy."),
        "KubeCPUOvercommit" | "KubeMemoryOvercommit" | "KubeCPUQuotaOvercommit" | "KubeMemoryQuotaOvercommit" => ("Pods ask for more than the cluster could give if a node is lost.", "Add capacity or lower requests; Readiness > Drain shows what happens when a node goes."),
        "KubeNodeNotReady" | "KubeNodeUnreachable" | "KubeNodeReadinessFlapping" => ("A node isn't ready.", "Open the node: its conditions say why (kubelet, disk, memory, network). Its pods are moved after a few minutes."),
        "KubeletTooManyPods" => ("A node is near the most pods it may run.", "Spread the pods over more nodes, or raise the node's pod limit."),
        "NodeFilesystemSpaceFillingUp" | "NodeFilesystemAlmostFull" | "NodeFilesystemAlmostOutOfSpace" | "NodeFilesystemFilesFillingUp" | "NodeFilesystemAlmostOutOfFiles" => ("A disk of a node is filling up.", "Find what fills it (container logs, unused images, emptyDir volumes); prune images or add disk. A full node disk evicts pods."),
        "NodeClockSkewDetected" | "NodeClockNotSynchronising" => ("A node's clock is off.", "Check time synchronisation (chrony or systemd-timesyncd) on the node; certificates and logs depend on it."),
        "NodeMemoryHighUtilization" | "NodeMemoryMajorPagesFaults" => ("A node is short of memory.", "See which pods use the most (Pod Hive); lower their use or move some away."),
        "NodeNetworkReceiveErrs" | "NodeNetworkTransmitErrs" | "NodeNetworkInterfaceFlapping" => ("A node's network card reports errors.", "Look at the cable, the switch port and the driver of that node."),
        "TargetDown" => ("Prometheus can't scrape something it should.", "Check that the pods behind it run and that the metrics port answers; a network policy may block Prometheus."),
        "KubeletDown" | "KubeAPIDown" | "KubeControllerManagerDown" | "KubeSchedulerDown" | "KubeProxyDown" => ("A part of the cluster's own isn't reporting.", "Check that the component runs on its node and that Prometheus can reach its metrics port."),
        "KubeAPIErrorBudgetBurn" | "KubeAPITerminatedRequests" => ("The API server is failing or dropping too many requests.", "Check the API server's load and its logs; a misbehaving client or controller that polls too much is common."),
        "KubeClientCertificateExpiration" => ("A client certificate used against the API server expires soon.", "Renew that certificate; Readiness > Expiry lists what expires."),
        "KubeVersionMismatch" => ("Parts of the cluster run different Kubernetes versions.", "Finish the upgrade; Readiness > Upgrade shows nodes that are behind."),
        "CertManagerCertExpirySoon" | "CertManagerCertNotReady" | "CertManagerHittingRateLimits" | "CertManagerACMEClientRequestDurationSeconds" => ("A certificate is close to expiry, isn't ready, or cert-manager is limited.", "Open Certificates: it says why each one is stuck and what to do."),
        "AlertmanagerFailedReload" | "AlertmanagerMembersInconsistent" | "AlertmanagerFailedToSendAlerts" | "AlertmanagerClusterFailedToSendAlerts" | "AlertmanagerConfigInconsistent" | "AlertmanagerClusterDown" => ("Alertmanager has a problem: alerts may not reach anyone.", "Check its pods and its configuration secret (a mistake in it stops a reload), and the receivers' addresses."),
        n if n.starts_with("Prometheus") => ("Prometheus itself has a problem: monitoring may be blind.", "Open its pods and logs in the monitoring namespace."),
        n if n.starts_with("etcd") => ("etcd, the cluster's database, has trouble.", "Open the etcd pods and logs; slow disks are the usual cause, and without a majority the cluster takes no changes."),
        "Watchdog" => ("It fires on purpose all the time: it shows the way from Prometheus to the person works.", "Nothing. If it stops arriving, alerting is broken."),
        "InfoInhibitor" => ("It fires on purpose: it holds back alerts of the lowest level.", "Nothing."),
        _ => return None,
    })
}

/// The alerts of one object (or of the cluster), the worst first.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Group {
    pub target: Target,
    pub tone: Tone,
    pub alerts: Vec<Alert>,
}

fn rank(t: Tone) -> u8 {
    match t {
        Tone::Danger => 0,
        Tone::Warning => 1,
        Tone::Info => 2,
        _ => 3,
    }
}

/// Alerts grouped by what they're about, the worst group first; and the names of those that fire on purpose.
pub(super) fn groups(list: &[Value], owners: &HashMap<(String, String), (Kind, String)>) -> (Vec<Group>, Vec<String>) {
    let mut by: Vec<Group> = vec![];
    let mut quiet: Vec<String> = vec![];
    for a in list.iter().map(Alert::from) {
        if a.on_purpose() {
            if !quiet.contains(&a.name) {
                quiet.push(a.name.clone());
            }
            continue;
        }
        let t = target_of(&a.labels, owners);
        match by.iter_mut().find(|g| g.target == t) {
            Some(g) => g.alerts.push(a),
            None => by.push(Group { target: t, tone: Tone::Info, alerts: vec![a] }),
        }
    }
    for g in &mut by {
        g.alerts.sort_by(|a, b| rank(a.tone()).cmp(&rank(b.tone())).then(a.since.cmp(&b.since)).then(a.name.cmp(&b.name)));
        g.tone = g.alerts.first().map(|a| a.tone()).unwrap_or(Tone::Info);
    }
    by.sort_by(|a, b| rank(a.tone).cmp(&rank(b.tone)).then(b.alerts.len().cmp(&a.alerts.len())).then(a.target.words().0.cmp(&b.target.words().0)));
    (by, quiet)
}

/// (alerts, critical ones, places they are about, the worst tone) over the groups.
pub(super) fn tally(g: &[Group]) -> (usize, usize, usize, Tone) {
    let total = g.iter().map(|g| g.alerts.len()).sum();
    let crit = g.iter().flat_map(|g| &g.alerts).filter(|a| a.tone() == Tone::Danger).count();
    (total, crit, g.len(), g.first().map(|g| g.tone).unwrap_or(Tone::Success))
}

impl KubedogApp {
    /// The groups of the alerts a manager answered with, in one cluster.
    pub(super) fn alert_groups(&self, ctx: &str, v: &Value) -> (Vec<Group>, Vec<String>) {
        let pods = self.refs(ctx, Kind::Pods, "").unwrap_or_default();
        groups(v.as_array().map(|a| a.as_slice()).unwrap_or(&[]), &pod_owners(&pods))
    }

    /// The firing alerts of one Alertmanager, by what each is about: why, and what to do.
    pub(super) fn alerts_card(&self, ui: &mut Ui, ctx: &str, ns: &str, v: &Value) -> Option<Go> {
        let now = kube::now_secs();
        let (list, quiet) = self.alert_groups(ctx, v);
        let (total, crit, places, _) = tally(&list);
        let id = ui.id().with(("alerts-all", ctx, ns));
        let all: bool = ui.data(|d| d.get_temp(id)).unwrap_or(false);
        let limit = if all { 60 } else { 5 };
        let mut go = None;
        let mut more = None;
        card(ui, |ui| {
            let title = if total == 0 { "Firing alerts".to_string() } else { format!("Firing alerts ({total}{})", if crit > 0 { format!(", {crit} critical") } else { String::new() }) };
            panel(ui, &title, &if total == 0 { ns.to_string() } else { format!("{ns}: on {}; by what each is about, the worst first", many_places(places)) });
            if list.is_empty() {
                said(ui, "Nothing fires.", TEXT_MUTED());
            }
            for g in list.iter().take(limit) {
                let (name, kind) = g.target.words();
                let col = tone_color(g.tone);
                let target = match &g.target {
                    Target::Object { kind, ns, name } => Some(obj(ctx, *kind, ns, name)),
                    Target::Cluster => None,
                };
                let (rect, resp) = line(ui, u(24.0), target.is_some());
                ui.painter().circle_filled(egui::pos2(rect.left() + u(5.0), rect.center().y), u(4.5), col);
                let rw = (rect.width() * if rect.width() < u(560.0) { 0.5 } else { 0.3 }).min(u(260.0));
                label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.center().y), &name, 13.5, TEXT_DEFAULT(), rect.width() - rw - u(40.0));
                label_at(ui, ui.painter(), egui::pos2(rect.right() - rw, rect.center().y), &format!("{kind} · {}", many_alerts(g.alerts.len())), 12.0, col, rw);
                if target.is_some() && resp.on_hover_text(format!("Open {name}")).clicked() {
                    go = target;
                }
                ui.indent(("alerts", ctx, ns, &name), |ui| {
                    for a in g.alerts.iter().take(3) {
                        ui.horizontal_wrapped(|ui| {
                            pill(ui, &a.name, tone_color(a.tone()));
                            said(ui, &format!("{}{}", if a.severity.is_empty() { String::new() } else { format!("{} · ", a.severity) }, if a.since.is_some() { format!("for {}", ago(now, a.since).replace(" ago", "")) } else { String::new() }), TEXT_SUBTLE());
                        });
                        let known = explain(&a.name);
                        match known {
                            Some((w, _)) => said(ui, w, TEXT_DEFAULT()),
                            None if !a.text.is_empty() => said(ui, &truncate(&a.text, 240), TEXT_DEFAULT()),
                            None => {}
                        }
                        if known.is_some() && !a.text.is_empty() {
                            ui.add(egui::Label::new(RichText::new(truncate(&a.text, 240)).monospace().size(z(11.5)).color(TEXT_SUBTLE())).wrap());
                        }
                        let todo = known.map(|k| k.1).unwrap_or("Open what it is about and read its events and logs; the alert's own text says what was measured.");
                        ui.add(egui::Label::new(RichText::new(format!("What to do: {todo}")).size(z(12.5)).color(PRIMARY_TEXT())).wrap());
                        if a.runbook.starts_with("https://") || a.runbook.starts_with("http://") {
                            // Only a click opens it; nothing is asked of the address before.
                            if ui.add(egui::Label::new(RichText::new("Runbook").size(z(12.5)).color(PRIMARY_TEXT())).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!("Opens {} in the browser", a.runbook)).clicked() {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(&a.runbook));
                            }
                        }
                        ui.add_space(4.0);
                    }
                    if g.alerts.len() > 3 {
                        said(ui, &format!("and {} more on it", g.alerts.len() - 3), TEXT_SUBTLE());
                    }
                });
                ui.add_space(6.0);
            }
            if list.len() > limit {
                if button(ui, &format!("Show all {}", list.len()), false, false) {
                    more = Some(true);
                }
            } else if all && list.len() > 5 && button(ui, "Show fewer", false, false) {
                more = Some(false);
            }
            if !quiet.is_empty() {
                said(ui, &format!("{} fires on purpose: it shows that the way from Prometheus to the person works. Nothing to do.", quiet.join(" and ")), TEXT_PLACEHOLDER());
            }
        });
        if let Some(m) = more {
            ui.data_mut(|d| d.insert_temp(id, m));
        }
        go
    }
}

fn many_alerts(n: usize) -> String {
    format!("{n} alert{}", if n == 1 { "" } else { "s" })
}

fn many_places(n: usize) -> String {
    format!("{n} place{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn alert(name: &str, sev: &str, labels: Value) -> Value {
        let mut l = labels;
        l["alertname"] = json!(name);
        l["severity"] = json!(sev);
        json!({"labels": l, "at": "2026-01-10T10:00:00Z", "text": format!("{name} fires")})
    }

    fn owners() -> HashMap<(String, String), (Kind, String)> {
        let pods = [json!({"metadata": {"name": "web-7d9f-abc", "namespace": "shop", "labels": {"pod-template-hash": "7d9f"}, "ownerReferences": [{"kind": "ReplicaSet", "name": "web-7d9f", "controller": true}]}}), json!({"metadata": {"name": "db-0", "namespace": "shop", "ownerReferences": [{"kind": "StatefulSet", "name": "db", "controller": true}]}})];
        pod_owners(&pods.iter().collect::<Vec<_>>())
    }

    #[test]
    fn what_an_alert_is_about() {
        let o = owners();
        let t = |l: Value| target_of(&l, &o);
        // A pod is its workload; a pod nothing owns here is the pod.
        assert_eq!(t(json!({"namespace": "shop", "pod": "web-7d9f-abc"})), Target::Object { kind: Kind::Deployments, ns: "shop".into(), name: "web".into() });
        assert_eq!(t(json!({"namespace": "shop", "pod": "db-0", "container": "db"})), Target::Object { kind: Kind::StatefulSets, ns: "shop".into(), name: "db".into() });
        assert_eq!(t(json!({"namespace": "shop", "pod": "gone-1"})), Target::Object { kind: Kind::Pods, ns: "shop".into(), name: "gone-1".into() });
        // Labels of kube-state-metrics.
        assert_eq!(t(json!({"namespace": "shop", "deployment": "api"})), Target::Object { kind: Kind::Deployments, ns: "shop".into(), name: "api".into() });
        assert_eq!(t(json!({"namespace": "shop", "job_name": "nightly-1"})).words(), ("shop/nightly-1".into(), "Job"));
        assert_eq!(t(json!({"node": "worker-2"})), Target::Object { kind: Kind::Nodes, ns: "".into(), name: "worker-2".into() });
        assert_eq!(t(json!({"namespace": "shop", "persistentvolumeclaim": "data"})).words().1, "Volume claim");
        // A namespace's quota, and a part of the cluster itself.
        assert_eq!(t(json!({"namespace": "shop", "resource": "pods"})).words(), ("shop".into(), "Namespace"));
        assert_eq!(t(json!({"job": "apiserver"})), Target::Cluster);
        assert_eq!(t(json!({"namespace": "", "pod": ""})), Target::Cluster);
    }

    #[test]
    fn grouped_the_worst_first() {
        let o = owners();
        let l = vec![
            alert("KubePodCrashLooping", "critical", json!({"namespace": "shop", "pod": "web-7d9f-abc"})),
            alert("KubeDeploymentReplicasMismatch", "warning", json!({"namespace": "shop", "deployment": "web"})),
            alert("CPUThrottlingHigh", "info", json!({"namespace": "shop", "pod": "db-0"})),
            alert("NodeFilesystemSpaceFillingUp", "warning", json!({"node": "worker-2"})),
            alert("etcdMembersDown", "critical", json!({"job": "etcd"})),
            alert("Watchdog", "none", json!({})),
        ];
        let (g, quiet) = groups(&l, &o);
        assert_eq!(quiet, vec!["Watchdog"]);
        let names: Vec<String> = g.iter().map(|g| g.target.words().0).collect();
        // Both of web's alerts are on one deployment, which has the most and a critical one.
        assert_eq!(names, vec!["shop/web", "The cluster itself", "worker-2", "shop/db"]);
        assert_eq!(g[0].alerts.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), vec!["KubePodCrashLooping", "KubeDeploymentReplicasMismatch"]);
        assert_eq!(tally(&g), (5, 2, 4, Tone::Danger));
        assert_eq!(tally(&[]), (0, 0, 0, Tone::Success));
    }

    #[test]
    fn words_for_the_usual_alerts() {
        assert!(explain("KubePodCrashLooping").unwrap().1.contains("OOMKilled"));
        assert!(explain("etcdHighFsyncDurations").unwrap().0.contains("database"));
        assert!(explain("PrometheusRuleFailures").is_some());
        assert!(explain("CertManagerCertNotReady").unwrap().1.contains("Certificates"));
        assert!(explain("SomethingOfOurOwn").is_none());
        let w = Alert::from(&alert("Watchdog", "none", json!({})));
        assert!(w.on_purpose());
        assert_eq!(Alert::from(&alert("X", "critical", json!({}))).tone(), Tone::Danger);
        assert_eq!(Alert::from(&alert("X", "", json!({}))).tone(), Tone::Info);
    }
}
