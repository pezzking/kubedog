//! Read only structured controller signals. Messages, command lines and credentials stay out.
use super::*;

pub(super) fn condition<'a>(s: &'a Value, name: &str) -> Option<&'a Value> {
    s["conditions"]
        .as_array()?
        .iter()
        .find(|c| c["type"] == name)
}

pub(super) fn behind(o: &Value, status: &Value) -> bool {
    matches!((o["metadata"]["generation"].as_u64(),status["observedGeneration"].as_u64()),(Some(want),Some(seen)) if seen<want)
}

pub(super) fn operator(kind: &str, o: &Value, base: (Tone, String)) -> (Tone, String, String) {
    use Tone::*;
    let s = &o["status"];
    let spec = &o["spec"];
    let (mut tone, mut state) = base;
    let mut notes = Vec::new();
    let result = |t, w: &str, n: &str| (t, w.to_owned(), n.to_owned());
    if !o["metadata"]["deletionTimestamp"].is_null() {
        return result(Info, "Deleting", "Waiting for cleanup");
    }
    if behind(o, s)
        || s["conditions"].as_array().into_iter().flatten().any(|c| {
            matches!(
                c["type"].as_str(),
                Some("Ready" | "Available" | "Accepted" | "Active")
            ) && behind(o, c)
        })
    {
        return result(
            Warning,
            "Status out of date",
            "Controller has not observed the current generation",
        );
    }
    let count = |field: &str| s[field].as_u64();
    let ratio = |ready: &str, want: &str| count(ready).zip(spec[want].as_u64());
    match kind {
        "Restore" => {
            if let Some(name) = spec["backupName"].as_str() {
                notes.push(format!("From backup {name}"))
            }
            if let Some(err) = count("errors") {
                notes.push(format!("{err} errors"))
            }
            if let Some(w) = count("warnings") {
                notes.push(format!("{w} warnings"))
            }
            match s["phase"].as_str() {
                Some("Failed" | "FailedValidation") => {
                    tone = Danger;
                    state = "Restore failed".into()
                }
                Some("PartiallyFailed") => {
                    tone = Warning;
                    state = "Partial restore".into()
                }
                Some("Completed")
                    if count("errors").unwrap_or(0) > 0 || count("warnings").unwrap_or(0) > 0 =>
                {
                    tone = Warning;
                    state = "Review restore".into()
                }
                Some("Completed") => {
                    tone = Success;
                    state = "Restored".into()
                }
                _ => {}
            }
        }
        "HTTPRoute" => {
            let mut denied = 0;
            let mut resolved = 0;
            let mut accepted = 0;
            let mut parents = 0;
            for parent in s["parents"].as_array().into_iter().flatten() {
                parents += 1;
                for name in ["Accepted", "ResolvedRefs"] {
                    let Some(v) = condition(parent, name).filter(|v| !behind(o, v)) else {
                        continue;
                    };
                    match v["status"].as_str() {
                        Some("True") if name == "Accepted" => accepted += 1,
                        Some("True") => resolved += 1,
                        Some("False") => denied += 1,
                        _ => {}
                    }
                }
            }
            notes.push(format!(
                "{accepted}/{parents} accepted · {resolved}/{parents} resolved references"
            ));
            if denied > 0 {
                tone = Warning;
                state = "Rejected or unresolved".into()
            } else if parents == 0 || accepted < parents || resolved < parents {
                tone = Muted;
                state = "Awaiting parents".into()
            } else {
                tone = Success;
                state = "Accepted".into()
            }
        }
        "Gateway" | "NodeClaim" => {
            let fields: &[&str] = if kind == "Gateway" {
                &["Accepted", "Programmed"]
            } else {
                &["Launched", "Registered", "Initialized", "Ready"]
            };
            for &field in fields {
                let Some(v) = condition(s, field) else {
                    continue;
                };
                let status = if behind(o, v) {
                    "stale"
                } else {
                    v["status"].as_str().unwrap_or("Unknown")
                };
                notes.push(format!("{field} {status}"));
                if status != "True" && !matches!(tone, Warning | Danger) {
                    tone = Warning;
                    state = format!("Check {field}")
                }
            }
        }
        "PolicyReport" | "ClusterPolicyReport" | "VulnerabilityReport" => {
            let scan = kind == "VulnerabilityReport";
            let summary = if scan {
                &o["report"]["summary"]
            } else {
                &o["summary"]
            };
            let fields = if scan {
                ["criticalCount", "highCount", "mediumCount"]
            } else {
                ["fail", "error", "warn"]
            };
            for (i, key) in fields.iter().enumerate() {
                if let Some(n) = summary[*key].as_u64() {
                    notes.push(format!("{} {n}", key.trim_end_matches("Count")));
                    if n > 0 && tone != Danger {
                        tone = if i == 0 { Danger } else { Warning };
                        state = if scan {
                            "Scanner findings"
                        } else {
                            "Policy findings"
                        }
                        .into()
                    }
                }
            }
            if notes.is_empty() {
                tone = Muted;
                state = "Summary unavailable".into()
            }
        }
        "ClusterPolicy" => {
            if s["state"] == "notReady" {
                tone = Warning;
                state = "Not ready".into()
            }
            if let Some(conditions) = s["conditions"].as_array() {
                for v in conditions {
                    if v["status"] == "True"
                        && matches!(
                            v["type"].as_str(),
                            Some("Error" | "Degraded" | "Progressing")
                        )
                        && !behind(o, v)
                    {
                        notes.push(format!(
                            "Operator reports {}",
                            v["type"].as_str().unwrap_or("")
                        ));
                        if tone != Danger {
                            tone = Warning
                        }
                    }
                }
            }
        }
        "VolumeSnapshot" | "VolumeSnapshotContent" => {
            if !s["error"].is_null() {
                return result(
                    Danger,
                    "Snapshot error",
                    "Check the snapshot controller and CSI driver",
                );
            }
            if kind == "VolumeSnapshot" {
                notes.push(
                    if s["boundVolumeSnapshotContentName"].is_string() {
                        "Bound to content"
                    } else {
                        "Binding not reported"
                    }
                    .into(),
                );
                if !s["restoreSize"].is_null() {
                    notes.push("Restore size reported".into())
                }
            } else if let Some(policy @ ("Delete" | "Retain")) = spec["deletionPolicy"].as_str() {
                notes.push(format!("{policy} on removal"))
            }
        }
        "ClusterQueue" | "LocalQueue" => {
            for (field, label) in [
                ("pendingWorkloads", "pending"),
                ("reservingWorkloads", "reserving quota"),
                ("admittedWorkloads", "admitted"),
            ] {
                if let Some(n) = count(field) {
                    notes.push(format!("{n} {label}"))
                }
            }
            if spec["stopPolicy"] == "Hold" || spec["stopPolicy"] == "HoldAndDrain" {
                return result(Warning, "Admission stopped", "Check the queue stop policy");
            }
        }
        "RayService" => {
            for (field, label) in [
                ("activeServiceStatus", "Active"),
                ("pendingServiceStatus", "Pending"),
            ] {
                if let Some(apps) = s[field]["applicationStatuses"]
                    .as_object()
                    .filter(|a| !a.is_empty())
                {
                    let running = apps.values().filter(|a| a["status"] == "RUNNING").count();
                    notes.push(format!("{label} · {running}/{} apps running", apps.len()));
                    if apps.values().any(|a| {
                        matches!(a["status"].as_str(), Some("DEPLOY_FAILED" | "UNHEALTHY"))
                    }) {
                        tone = Danger;
                        state = "Ray Serve failure".into();
                    }
                }
            }
        }
        "RayCluster" => {
            if let Some((n, w)) = count("readyWorkerReplicas").zip(count("desiredWorkerReplicas")) {
                notes.push(format!("{n}/{w} workers ready"));
                if n < w && tone != Danger {
                    tone = Warning;
                    state = "Waiting for workers".into()
                }
            }
        }
        "RayJob" => {
            if s["jobStatus"] == "FAILED" {
                return result(Danger, "Job failed", "Inspect the Ray job and driver pod");
            }
            if s["jobStatus"] == "SUCCEEDED" {
                return result(Success, "Job succeeded", "Ray reported completion");
            }
        }
        "LeaderWorkerSet" | "Rollout" => {
            if kind == "Rollout" {
                if s["phase"] == "Degraded" {
                    return result(
                        Danger,
                        "Degraded",
                        "Check analysis runs and replica availability",
                    );
                }
                if spec["paused"] == true || s["phase"] == "Paused" {
                    return result(
                        Info,
                        "Paused",
                        "Inspect the current step and pause conditions",
                    );
                }
                if let Some(n) = count("currentStepIndex") {
                    notes.push(format!("Step {}", n.saturating_add(1)))
                }
            }
            if let Some((r, w)) = ratio("readyReplicas", "replicas") {
                let noun = if kind == "Rollout" {
                    "replicas"
                } else {
                    "groups"
                };
                notes.push(format!("{r}/{w} {noun} ready"));
                if r < w && tone != Danger {
                    tone = Warning;
                    state = "Below target".into()
                }
            }
            if let Some(n) = count("updatedReplicas") {
                notes.push(format!("{n} updated"))
            }
        }
        "AnalysisRun" => {
            if let Some(results) = s["metricResults"].as_array() {
                let failed = results
                    .iter()
                    .filter(|m| matches!(m["phase"].as_str(), Some("Failed" | "Error")))
                    .count();
                notes.push(format!("{failed} of {} metrics failed", results.len()));
                if failed > 0 {
                    tone = Danger;
                    state = "Metric failure".into()
                }
            }
            if s["phase"] == "Inconclusive" {
                tone = Warning;
                state = "Inconclusive".into()
            }
        }
        "VirtualMachine" => {
            if s["printableStatus"] == "Stopped"
                && (spec["running"] == false || spec["runStrategy"] == "Halted")
            {
                return result(Info, "Stopped", "Requested by the VM configuration");
            }
            if let Some(
                v @ ("CrashLoopBackOff" | "ErrImagePull" | "ImagePullBackOff" | "Unschedulable"
                | "DataVolumeError" | "PVCNotFound"),
            ) = s["printableStatus"].as_str()
            {
                return result(
                    Danger,
                    v,
                    "Inspect instance scheduling and attached volumes",
                );
            }
            if s["created"] == true {
                notes.push("Instance created".into())
            }
        }
        "VirtualMachineInstance" => {
            if let Some(m) = s["migrationState"].as_object() {
                if m.get("failed").and_then(Value::as_bool) == Some(true) {
                    return result(
                        Warning,
                        "Migration failed",
                        "Inspect the migration and destination node",
                    );
                }
                if m.get("completed").and_then(Value::as_bool) == Some(false) {
                    notes.push("Migration in progress".into())
                }
            }
        }
        "Service" | "Route" | "Revision" => {
            if let Some(traffic) = s["traffic"].as_array() {
                let targets = traffic
                    .iter()
                    .filter(|t| t["percent"].as_u64().unwrap_or(0) > 0)
                    .count();
                notes.push(format!("{targets} traffic targets"));
                for item in traffic
                    .iter()
                    .filter(|v| v["percent"].as_u64().unwrap_or(0) > 0)
                    .take(4)
                {
                    if let Some(rev) = item["revisionName"].as_str() {
                        notes.push(format!("{rev} {}%", item["percent"]))
                    }
                }
            }
            if let Some((r, w)) = count("actualReplicas").zip(count("desiredReplicas")) {
                notes.push(format!("{r}/{w} replicas"));
                if r == 0 && w == 0 && condition(s, "Ready").is_some_and(|c| c["status"] == "True")
                {
                    notes.push("Scaled to zero".into())
                }
            }
            if let Some((created, ready)) = s["latestCreatedRevisionName"]
                .as_str()
                .zip(s["latestReadyRevisionName"].as_str())
            {
                if created != ready {
                    notes.push("Latest revision differs from ready revision".into());
                    if tone != Danger {
                        tone = Warning;
                    }
                }
            }
        }
        "InferenceService" | "LLMInferenceService" => {
            if let Some((n, w)) = s["modelStatus"]["copies"]["totalCopies"]
                .as_u64()
                .zip(s["modelStatus"]["copies"]["failedCopies"].as_u64())
            {
                notes.push(format!("{w} of {n} model copies failed"));
                if w > 0 {
                    tone = Danger;
                    state = "Model load failures".into()
                }
            }
            if s["url"].is_string() {
                notes.push("URL published".into())
            }
        }
        "InferencePool" => {
            if let Some(parents) = s["parents"].as_array() {
                let accepted = parents
                    .iter()
                    .filter(|p| {
                        condition(p, "Accepted")
                            .is_some_and(|c| c["status"] == "True" && !behind(o, c))
                    })
                    .count();
                if parents.iter().any(|p| {
                    condition(p, "Accepted")
                        .is_some_and(|c| c["status"] == "False" && !behind(o, c))
                }) {
                    tone = Warning;
                    state = "Parent rejected pool".into()
                }
                notes.push(format!(
                    "{accepted}/{} parents report acceptance",
                    parents.len()
                ))
            }
        }
        "Kibana" | "ApmServer" | "Agent" | "Beat" | "Logstash" => {
            if let Some(n) = count("availableNodes") {
                notes.push(format!("{n} nodes available"))
            }
            if let Some(n) = count("expectedNodes") {
                notes.push(format!("{n} expected"))
            }
            match s["health"].as_str() {
                Some("red") => {
                    tone = Danger;
                    state = "Red".into()
                }
                Some("yellow") => {
                    tone = Warning;
                    state = "Yellow".into()
                }
                _ => {}
            }
            if s["elasticsearchAssociationStatus"] == "Failed" {
                return result(
                    Danger,
                    "Association failed",
                    "Check the Elasticsearch reference and permissions",
                );
            }
            if s["elasticsearchAssociationStatus"] == "Established" {
                notes.push("Elasticsearch linked".into())
            }
        }
        "TridentOrchestrator" => match s["status"].as_str() {
            Some("Failed" | "Error") => {
                return result(
                    Danger,
                    "Installation failed",
                    "Inspect the operator and CSI pods",
                )
            }
            Some("Installed") => notes.push("Driver installed".into()),
            _ => {}
        },
        "LinstorCluster" | "LinstorSatelliteConfiguration" => {
            if condition(s, "Available").is_some_and(|c| c["status"] == "False") {
                return result(
                    Warning,
                    "Unavailable",
                    "Inspect LINSTOR controller and satellite pods",
                );
            }
        }
        "Cluster" => {
            for field in ["Ready", "Connected", "Provisioned", "Updated"] {
                let Some(v) = condition(s, field) else {
                    continue;
                };
                let status = if behind(o, v) {
                    "stale"
                } else {
                    v["status"].as_str().unwrap_or("Unknown")
                };
                let age = pod::time_of(&v["lastTransitionTime"])
                    .map(|at| format!(" · {}", ops::ago(kube::now_secs(), Some(at))))
                    .unwrap_or_default();
                notes.push(format!("{field} {status}{age}"));
                match (field, status) {
                    ("Provisioned", "True") if state == "Not reported" => {
                        state = "Provisioned".into();
                        tone = Info;
                    }
                    ("Connected", "False") => {
                        tone = Danger;
                        state = "Disconnected".into();
                    }
                    (_, "False" | "stale" | "Unknown") if tone != Danger => {
                        tone = Warning;
                        state = format!("{field} {status}");
                    }
                    _ => {}
                }
            }
            if notes.is_empty() {
                tone = Muted;
                state = "Status unknown".into()
            }
        }
        "Bundle" => {
            let summary = &s["summary"];
            if let Some((r, w)) = summary["ready"]
                .as_u64()
                .zip(summary["desiredReady"].as_u64())
            {
                notes.push(format!("{r}/{w} deployments ready"));
                if r < w && tone != Danger {
                    tone = Warning;
                    state = "Rollout incomplete".into()
                }
                if w == 0 && r == 0 && tone != Danger {
                    tone = Muted;
                    state = "No targets".into()
                }
            } else if !matches!(tone, Warning | Danger) {
                tone = Muted;
                state = "Rollout unknown".into()
            }
        }
        "BundleDeployment" => {
            if let Some(ready) = s["ready"].as_bool() {
                notes.push(if ready { "Reports ready" } else { "Not ready" }.into());
                if !ready && tone != Danger {
                    tone = Warning;
                    state = "Not ready".into()
                }
            } else if !matches!(tone, Warning | Danger) {
                tone = Muted;
                state = "Readiness unknown".into()
            }
            if s["nonModified"] == false {
                notes.push("Local changes reported".into());
                if tone != Danger {
                    tone = Warning
                }
            }
            if let Some((desired, applied)) = spec["deploymentID"]
                .as_str()
                .zip(s["appliedDeploymentID"].as_str())
            {
                if desired != applied && tone != Danger {
                    tone = Warning;
                    state = "Revision pending".into()
                }
            }
        }
        "Workload" => {
            if let Some(q) = spec["queueName"].as_str() {
                notes.push(format!("Queue {q}"))
            }
            if let Some(q) = s["admission"]["clusterQueue"].as_str() {
                notes.push(format!("Quota reserved in {q}"))
            }
            for (field, word, level) in [
                ("Finished", "Finished", Info),
                ("Evicted", "Evicted", Warning),
                ("Admitted", "Admitted", Success),
                ("QuotaReserved", "Waiting for admission", Info),
            ] {
                if condition(s, field).is_some_and(|v| v["status"] == "True" && !behind(o, v)) {
                    tone = level;
                    state = word.into();
                    break;
                }
            }
            if !condition(s, "Finished").is_some_and(|v| v["status"] == "True")
                && condition(s, "QuotaReserved")
                    .is_some_and(|v| v["status"] == "False" && !behind(o, v))
            {
                if state != "Evicted" {
                    tone = Warning;
                    state = "Quota not reserved".into()
                }
                notes.push("Check ClusterQueue quota and resource flavors".into())
            }
        }
        "VerticalPodAutoscaler" => {
            if let Some(recs) = s["recommendation"]["containerRecommendations"].as_array() {
                let targets = recs.iter().filter(|r| r["target"].is_object()).count();
                notes.push(format!("{targets} container recommendations"));
            } else {
                notes.push("No recommendation yet".into())
            }
        }
        "CephCluster" => {
            let ceph = &s["ceph"];
            let capacity = &ceph["capacity"];
            if let Some((used, total)) = capacity["bytesUsed"]
                .as_u64()
                .zip(capacity["bytesTotal"].as_u64())
                .filter(|(_, t)| *t > 0)
            {
                notes.push(format!(
                    "Cluster usage · {:.1}% of {:.1} GiB",
                    100.0 * used as f64 / total as f64,
                    total as f64 / 1073741824.0
                ));
                if let Some(at) = capacity["lastUpdated"]
                    .as_str()
                    .filter(|_| pod::time_of(&capacity["lastUpdated"]).is_some())
                {
                    notes.push(format!("As of {at}"));
                } else {
                    notes.push("Sample time unknown".into())
                }
            }
            (tone, state) = match ceph["health"].as_str() {
                Some("HEALTH_ERR") => (Danger, "Ceph errors".into()),
                Some("HEALTH_WARN") => (Warning, "Ceph warnings".into()),
                Some("HEALTH_OK") if !matches!(tone, Danger | Warning) => {
                    (Info, "Ceph reports OK".into())
                }
                _ => (tone, state),
            };
        }
        "CephObjectStore" => {
            if let Some(n) = spec["gateway"]["instances"].as_u64() {
                notes.push(format!("Requested gateways · {n}"))
            }
            if ["secure", "insecure"]
                .iter()
                .any(|k| s["endpoints"][*k].as_array().is_some_and(|a| !a.is_empty()))
            {
                notes.push("Endpoint list published".into())
            }
            if s["phase"] == "Failure" {
                return result(
                    Danger,
                    "Provisioning failed",
                    "Check Rook conditions and gateway pods",
                );
            }
        }
        "NooBaa" => {
            if s["phase"] == "Rejected" {
                return result(Danger, "Rejected", "Review the NooBaa system conditions");
            }
        }
        "CiliumLoadBalancerIPPool" => {
            if condition(s, "cilium.io/PoolConflict").is_some_and(|c| c["status"] == "True") {
                return result(Danger, "Pool conflict", "Check overlapping address ranges");
            }
            if spec["disabled"] == true {
                return result(Info, "Disabled", "New address allocations disabled");
            }
        }
        "ClickHouseInstallation" => {
            if let Some(n) = count("shards") {
                notes.push(format!("{n} shards"))
            }
            if let Some(n) = count("hosts") {
                notes.push(format!("{n} hosts"))
            }
            if let Some(n) = count("hostsWithTablesCreated") {
                notes.push(format!("{n} hosts with tables"))
            }
        }
        "Milvus" => {
            if let Some(components) = s["components"].as_object() {
                for (key, v) in components {
                    if let Some((r, w)) = v["readyReplicas"].as_u64().zip(v["replicas"].as_u64()) {
                        notes.push(format!("{key} {r}/{w} ready"));
                        if r < w && tone != Danger {
                            tone = Warning;
                            state = "Component below target".into()
                        }
                    }
                }
            }
        }
        "MedusaBackup" | "MedusaBackupJob" => {
            if let Some(dc) = spec["cassandraDatacenter"].as_str() {
                notes.push(format!("Datacenter {dc}"))
            }
            let done = pod::time_of(&s["finishTime"]).is_some();
            let running = pod::time_of(&s["startTime"]).is_some() && !done;
            let n = |key: &str| s[key].as_array().map(Vec::len).unwrap_or(0);
            let mut failed = n("failed") > 0;
            let mut incomplete = false;
            if kind == "MedusaBackupJob" {
                notes.push(format!(
                    "{} finished · {} running · {} failed",
                    n("finished"),
                    n("inProgress"),
                    n("failed")
                ));
                incomplete = n("inProgress") > 0;
            } else {
                failed |= matches!(s["status"].as_str(), Some("FAILED" | "Failed" | "failed"));
                if let Some((r, w)) = count("finishedNodes").zip(count("totalNodes")) {
                    notes.push(format!("{r}/{w} nodes finished"));
                    incomplete = r < w;
                }
            }
            (tone, state) = if failed {
                (Danger, "Backup failed".into())
            } else if done && incomplete {
                (Warning, "Incomplete backup".into())
            } else if done {
                (Info, "Finished".into())
            } else if running {
                (Info, "Backup running".into())
            } else {
                (Muted, "Awaiting status".into())
            };
        }
        "CassandraDatacenter" => {
            for field in [
                "Decommissioning",
                "ScalingDown",
                "ReplacingNodes",
                "RollingRestart",
            ] {
                if condition(s, field).is_some_and(|c| c["status"] == "True" && !behind(o, c)) {
                    notes.push(format!("{field} in progress"))
                }
            }
            if let Some(n) = spec["size"].as_u64() {
                notes.push(format!("{n} nodes requested"))
            }
            if spec["stopped"] == true {
                return result(Info, "Stop requested", "Datacenter configured to stop");
            }
        }
        "OpenTelemetryCollector" => {
            if let Some(r) = s["scale"]["replicas"].as_u64() {
                notes.push(format!("{r} collector replicas"))
            }
        }
        "NicClusterPolicy" => {
            if let Some(states) = s["appliedStates"].as_array() {
                let n = states
                    .iter()
                    .filter(|v| v["state"] == "notReady" || v["state"] == "error")
                    .count();
                notes.push(format!("{n} components report not ready or error"));
                if n > 0 {
                    tone = Warning;
                    state = "Check operands".into()
                }
            }
        }
        "CrdbCluster" | "NIMService" | "PodCliqueSet" | "DynamoGraphDeployment" => {
            if kind == "CrdbCluster" {
                if let Some((r, n)) = ratio("readyNodes", "nodes") {
                    notes.push(format!("{r}/{n} nodes ready"));
                    if r < n && tone != Danger {
                        tone = Warning;
                        state = "Below node target".into()
                    }
                } else if let Some(n) = spec["nodes"].as_u64() {
                    notes.push(format!("{n} nodes requested"))
                }
            }
            if let Some((r, w)) = ratio("readyReplicas", "replicas") {
                notes.push(format!("{r}/{w} replicas ready"));
                if r < w && tone != Danger {
                    tone = Warning;
                    state = "Below target".into()
                }
            }
        }
        _ => {}
    }
    for (name, why) in [
        ("PredictorReady", "Predictor not ready"),
        ("RoutesReady", "Route not ready"),
        ("ConfigurationsReady", "Configuration not ready"),
        ("ResolvedRefs", "Unresolved reference"),
        ("Accepted", "Not accepted"),
        ("Active", "Queue inactive"),
        ("Reconciled", "Reconciliation incomplete"),
        ("Ready", "Not ready"),
        ("Available", "Unavailable"),
    ] {
        if name == "Active" && !matches!(kind, "LocalQueue" | "ClusterQueue") {
            continue;
        }
        if condition(s, name).is_some_and(|c| c["status"] == "False" && !behind(o, c)) {
            if !matches!(tone, Danger) {
                tone = Warning;
                state = why.into()
            }
            if notes.is_empty() {
                notes.push("Inspect controller conditions".into())
            }
            break;
        }
    }
    if notes.is_empty() {
        notes.push(
            if matches!(tone, Danger | Warning) {
                "Inspect controller conditions"
            } else {
                "—"
            }
            .to_owned(),
        )
    }
    (tone, state, notes.join(" · "))
}

/// Optional controller resources. Only the open page requests installed kinds.
pub(super) fn related(id: &str) -> &'static [&'static str] {
    match id {
        "rancher" => &[
            "clusters.management.cattle.io",
            "clusters.provisioning.cattle.io",
            "bundles.fleet.cattle.io",
            "bundledeployments.fleet.cattle.io",
        ],
        "datastores" => &[
            "cassandradatacenters.cassandra.datastax.com",
            "medusabackupjobs.medusa.k8ssandra.io",
            "medusabackups.medusa.k8ssandra.io",
            "clickhouseinstallations.clickhouse.altinity.com",
            "milvuses.milvus.io",
            "crdbclusters.crdb.cockroachlabs.com",
        ],
        "accelerators" => &[
            "clusterpolicies.nvidia.com",
            "nicclusterpolicies.mellanox.com",
            "nimservices.apps.nvidia.com",
            "dynamographdeployments.nvidia.com",
            "podcliquesets.grove.io",
        ],
        "netservices" => &[
            "ciliumloadbalancerippools.cilium.io",
            "gateways.gateway.networking.k8s.io",
            "httproutes.gateway.networking.k8s.io",
        ],
        "runtimepolicy" => &[
            "policyreports.wgpolicyk8s.io",
            "clusterpolicyreports.wgpolicyk8s.io",
            "vulnerabilityreports.aquasecurity.github.io",
        ],
        "inference" => &["nodeclaims.karpenter.sh"],
        "inferencepools" => &["httproutes.gateway.networking.k8s.io"],

        "telemetry" => &[
            "opentelemetrycollectors.opentelemetry.io",
            "lokistacks.loki.grafana.com",
            "tempostacks.tempo.grafana.com",
        ],
        "deliverytools" => &["verticalpodautoscalers.autoscaling.k8s.io"],
        "silo" => &[
            "cephobjectstores.ceph.rook.io",
            "cephclusters.ceph.rook.io",
            "noobaas.noobaa.io",
        ],
        _ => &[],
    }
}

/// A Kubernetes container check never asserts application availability.
pub(super) fn pod_signal(p: &Value, c: &Value, product: &str) -> (Tone, String) {
    use Tone::*;
    let labels = &p["metadata"]["labels"];
    if !p["metadata"]["deletionTimestamp"].is_null() {
        return (Info, "Terminating".into());
    }
    if matches!(product, "Vault" | "OpenBao") {
        for prefix in ["vault", "openbao"] {
            let label = |suffix: &str| {
                labels
                    .get(format!("{prefix}-{suffix}"))
                    .and_then(Value::as_str)
            };
            if label("initialized") == Some("false") {
                return (Warning, "Label reports uninitialized".into());
            }
            if label("sealed") == Some("true") {
                return (Danger, "Label reports sealed".into());
            }
        }
    }
    if condition(&p["status"], "PodScheduled")
        .is_some_and(|x| x["reason"] == "Unschedulable" && x["status"] == "False")
    {
        return (Warning, "Unschedulable · check events".into());
    }
    let status = p["status"]["containerStatuses"]
        .as_array()
        .and_then(|a| a.iter().find(|x| x["name"] == c["name"]));
    if let Some(st) = status {
        let wait = &st["state"]["waiting"]["reason"];
        if wait == "ImagePullBackOff" || wait == "ErrImagePull" {
            return (Danger, "Image pull failed · check registry".into());
        }
        if wait == "CreateContainerConfigError" {
            return (Danger, "Check referenced configuration".into());
        }
        if st["state"]["terminated"]["reason"] == "OOMKilled" {
            return (Danger, "Out of memory · check limit".into());
        }
        if wait == "CrashLoopBackOff" {
            return (
                Danger,
                if st["lastState"]["terminated"]["reason"] == "OOMKilled" {
                    "Crash loop · last exit out of memory"
                } else {
                    "Crash loop · inspect previous logs"
                }
                .into(),
            );
        }
        if st["ready"] == false && st["state"]["running"].is_object() {
            return (
                Warning,
                if st["started"] == false {
                    "Waiting for startup"
                } else {
                    "Container not ready · check probe"
                }
                .into(),
            );
        }
        if st["lastState"]["terminated"]["reason"] == "OOMKilled" {
            return (Warning, "Last exit out of memory".into());
        }
    }
    if matches!(product, "Vault" | "OpenBao") {
        for prefix in ["vault", "openbao"] {
            let flag = |name: &str| {
                labels
                    .get(format!("{prefix}-{name}"))
                    .and_then(Value::as_str)
            };
            if flag("sealed") == Some("false") {
                return (
                    Info,
                    match flag("active") {
                        Some("true") => "Unsealed · active label",
                        Some("false") => "Unsealed · inactive label",
                        _ => "Unsealed label",
                    }
                    .into(),
                );
            }
        }
        return (Muted, "Seal status not reported".into());
    }
    if p["spec"]["schedulerName"] == "kai-scheduler"
        && p["spec"]["nodeName"].as_str().unwrap_or("").is_empty()
    {
        return (Warning, "Waiting for KAI placement".into());
    }
    let gpu = opinfra::gpus(&c["resources"]["limits"]);
    if !gpu.is_empty() {
        return (
            Info,
            format!(
                "GPU limits · {}",
                gpu.iter()
                    .map(|(k, n)| format!("{n} {}", k.split('/').next_back().unwrap_or("")))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        );
    }
    let pvc = c["volumeMounts"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| {
            p["spec"]["volumes"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|v| v["name"] == m["name"] && v["persistentVolumeClaim"].is_object())
        })
        .count();
    if pvc > 0 {
        return (Info, format!("PVC mounts · {pvc}"));
    }
    let image = c["image"]
        .as_str()
        .unwrap_or("")
        .split('@')
        .next()
        .unwrap_or("")
        .rsplit('/')
        .next()
        .unwrap_or("");
    let role = match image.split(':').next().unwrap_or("") {
        "spire-server" => "SPIRE server",
        "spire-agent" => "Node agent",
        "daprd" => "Dapr runtime",
        "dapr-operator" => "Dapr operator",
        "harbor-jobservice" => "Job service",
        "harbor-core" => "Core API",
        "harbor-portal" => "Portal",
        "harbor-registryctl" => "Registry controller",
        "proxy" if product == "Linkerd" => "Linkerd proxy",
        "controller" if product == "Linkerd" => "Control plane",
        "jaeger-query" => "Query service",
        "jaeger-collector" => "Trace collector",
        "trivy-operator" => "Scan operator",
        _ => "",
    };
    if !role.is_empty() {
        return (Info, role.into());
    }
    if let Some(st) = status {
        if st["ready"] == true
            && condition(&p["status"], "Ready").is_some_and(|r| r["status"] == "False")
        {
            return (
                Info,
                "Container ready · check other containers and gates".into(),
            );
        }
    }
    let probe = &c["readinessProbe"];
    let how = if probe["httpGet"].is_object() {
        "HTTP"
    } else if probe["grpc"].is_object() {
        "gRPC"
    } else if probe["tcpSocket"].is_object() {
        "TCP"
    } else if probe["exec"].is_object() {
        "command"
    } else {
        return (Muted, "No readiness probe".into());
    };
    (Info, format!("Readiness probe · {how}"))
}

pub(super) fn pool_backends(pool: &Value, pods: &[Value]) -> Option<(usize, usize)> {
    let sel = &pool["spec"]["selector"];
    let labels = sel.get("matchLabels").unwrap_or(sel).as_object()?;
    if labels.is_empty()
        || labels.values().any(|v| !v.is_string())
        || sel.get("matchExpressions").is_some()
    {
        return None;
    }
    let mut total = 0;
    let mut ready = 0;
    for pod in pods {
        if ops::ns_of(pool) != ops::ns_of(pod)
            || !pod["metadata"]["deletionTimestamp"].is_null()
            || matches!(
                pod["status"]["phase"].as_str(),
                Some("Succeeded" | "Failed")
            )
            || !podnet::selector_matches(sel, &pod["metadata"]["labels"])
        {
            continue;
        }
        total += 1;
        if condition(&pod["status"], "Ready").is_some_and(|c| c["status"] == "True") {
            ready += 1
        }
    }
    Some((ready, total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn check(kind: &str, v: Value) -> (Tone, String, String) {
        let (tone, state, _) = face::generic(&v);
        operator(kind, &v, (tone, state))
    }
    #[test]
    fn object_store_is_separate_from_cluster_health() {
        let (t, _, e) = check(
            "CephCluster",
            json!({"status":{"ceph":{"health":"HEALTH_ERR","capacity":{"bytesUsed":5,"bytesTotal":10}}}}),
        );
        assert_eq!(t, Tone::Danger);
        assert!(e.contains("50.0%") && e.contains("time unknown"));
        assert!(!check(
            "CephCluster",
            json!({"status":{"ceph":{"capacity":{"bytesTotal":1}}}})
        )
        .2
        .contains("0.0%"));
        assert_eq!(
            check(
                "DynamoGraphDeployment",
                json!({"spec":{"replicas":3},"status":{"readyReplicas":1,"replicas":3}})
            )
            .0,
            Tone::Warning
        );
    }
    #[test]
    fn denied_routes_and_report_counts() {
        assert_eq!(
            check(
                "Restore",
                json!({"spec":{"backupName":"shop"},"status":{"phase":"PartiallyFailed"}})
            )
            .0,
            Tone::Warning
        );
        assert_eq!(check("HTTPRoute",json!({"status":{"parents":[{"conditions":[{"type":"ResolvedRefs","status":"False"}]}]}})).0,Tone::Warning);
        assert_eq!(check("HTTPRoute",json!({"metadata":{"generation":4},"status":{"parents":[{"conditions":[{"type":"Accepted","status":"True","observedGeneration":2}]}]}})).0,Tone::Muted);
        assert_eq!(
            check(
                "VulnerabilityReport",
                json!({"report":{"summary":{"criticalCount":2}}})
            )
            .0,
            Tone::Danger
        );
        assert_eq!(
            check("PolicyReport", json!({"summary":{"fail":2}})).0,
            Tone::Danger
        );
    }
    #[test]
    fn backup_failures_override_finish_times() {
        let job = check(
            "MedusaBackupJob",
            json!({"status":{"finishTime":"2026-01-01T10:00:00Z","failed":["private-node"]}}),
        );
        assert_eq!(job.0, Tone::Danger);
        assert!(!job.2.contains("private-node"));
        assert_eq!(check("MedusaBackup",json!({"status":{"finishTime":"2026-01-01T10:00:00Z","totalNodes":3,"finishedNodes":2}})).0,Tone::Warning);
        assert_eq!(check("MedusaBackup", json!({})).0, Tone::Muted);
    }
    #[test]
    fn fleet_and_queue_status_are_independent() {
        assert_eq!(
            check(
                "Bundle",
                json!({"status":{"summary":{"ready":1,"desiredReady":2}}})
            )
            .0,
            Tone::Warning
        );
        assert_eq!(check("BundleDeployment",json!({"spec":{"deploymentID":"a"},"status":{"ready":true,"appliedDeploymentID":"b"}})).1,"Revision pending");
        assert_eq!(
            check(
                "Workload",
                json!({"status":{"conditions":[{"type":"QuotaReserved","status":"False"}]}})
            )
            .1,
            "Quota not reserved"
        );
        assert_eq!(check("Cluster",json!({"metadata":{"generation":2},"status":{"conditions":[{"type":"Connected","observedGeneration":1,"status":"True"}]}})).0,Tone::Warning);
    }
    #[test]
    fn stale_success_and_failed_dependencies_are_not_green() {
        let mut service = json!({"metadata":{"generation":4},"status":{"observedGeneration":3,"conditions":[{"type":"Ready","status":"True"},{"type":"PredictorReady","status":"False","message":"private detail"}]}});
        assert_eq!(
            check("InferenceService", service.clone()).1,
            "Status out of date"
        );
        service["status"]["observedGeneration"] = json!(4);
        let (t, state, why) = check("InferenceService", service);
        assert_eq!((t, state.as_str()), (Tone::Warning, "Predictor not ready"));
        assert!(!why.contains("private detail"));
        assert_eq!(check("Cluster",json!({"status":{"conditions":[{"type":"Ready","status":"True"},{"type":"Connected","status":"False"}]}})).0,Tone::Danger);
    }
    #[test]
    fn pools_exclude_cross_namespace_terminating_and_unmatched_pods() {
        let pool = json!({"metadata":{"namespace":"shop"},"spec":{"selector":{"matchLabels":{"role":"serve"}}}});
        let pod = json!({"metadata":{"namespace":"shop","labels":{"role":"serve"}},"status":{"conditions":[{"type":"Ready","status":"True"}]}});
        let mut other = pod.clone();
        other["metadata"]["namespace"] = json!("web");
        let mut gone = pod.clone();
        gone["metadata"]["deletionTimestamp"] = json!("now");
        let mut wrong = pod.clone();
        wrong["metadata"]["labels"]["role"] = json!("train");
        let mut waiting = pod.clone();
        waiting["status"]["conditions"][0]["status"] = json!("False");
        assert_eq!(
            pool_backends(&pool, &[pod, other, gone, wrong, waiting]),
            Some((1, 2))
        );
        assert_eq!(pool_backends(&json!({"spec":{"selector":{}}}), &[]), None);
    }
    #[test]
    fn intentional_stops_and_backlog_are_distinct_from_failures() {
        assert_eq!(
            check(
                "VirtualMachine",
                json!({"spec":{"runStrategy":"Halted"},"status":{"printableStatus":"Stopped"}})
            )
            .0,
            Tone::Info
        );
        assert_eq!(
            check(
                "Rollout",
                json!({"spec":{"paused":true,"replicas":3},"status":{"readyReplicas":1}})
            )
            .0,
            Tone::Info
        );
        assert_eq!(
            check(
                "AnalysisRun",
                json!({"status":{"metricResults":[{"phase":"Failed"}]}})
            )
            .0,
            Tone::Danger
        );
        assert!(
            check("ClusterQueue", json!({"status":{"pendingWorkloads":4}}))
                .2
                .contains("4 pending")
        );
        assert_eq!(check("RayService",json!({"status":{"activeServiceStatus":{"applicationStatuses":{"web":{"status":"DEPLOY_FAILED"}}}}})).0,Tone::Danger);
        assert_eq!(
            check(
                "LeaderWorkerSet",
                json!({"spec":{"replicas":3},"status":{"readyReplicas":1}})
            )
            .0,
            Tone::Warning
        );
        assert!(check("Revision",json!({"status":{"actualReplicas":0,"desiredReplicas":0,"conditions":[{"type":"Ready","status":"True"}]}})).2.contains("Scaled to zero"));
    }
    #[test]
    fn server_signals_are_scoped_to_the_matching_container() {
        let c = json!({"name":"server","resources":{"limits":{"nvidia.com/gpu":"2"}}});
        let mut pod = json!({"metadata":{"labels":{"vault-sealed":"true"}},"status":{"containerStatuses":[{"name":"proxy","state":{"waiting":{"reason":"CrashLoopBackOff"}}}]}});
        assert_eq!(pod_signal(&pod, &c, "Vault").0, Tone::Danger);
        assert_eq!(pod_signal(&pod, &c, "Ollama").1, "GPU limits · 2 gpu");
        pod["status"]["containerStatuses"][0]["name"] = json!("server");
        pod["status"]["containerStatuses"][0]["lastState"] =
            json!({"terminated":{"reason":"OOMKilled"}});
        assert!(pod_signal(&pod, &c, "Ollama").1.contains("memory"));
        assert_eq!(pod_signal(&json!({}), &c, "OpenBao").0, Tone::Muted);
    }
}

pub(super) fn service_signal(
    counts: Option<(usize, usize)>,
    publish_all: bool,
) -> (Tone, String, &'static str) {
    match counts {
        None => (Tone::Muted, "Unknown".into(), "EndpointSlices unavailable"),
        Some((_, 0)) => (
            Tone::Warning,
            "0".into(),
            "No endpoints · check selector and target port",
        ),
        Some((r, t)) if publish_all => (
            Tone::Info,
            format!("{r}/{t}"),
            "Publishes unready addresses · verify pod readiness",
        ),
        Some((0, t)) => (
            Tone::Danger,
            format!("0/{t}"),
            "No ready endpoints · check pod conditions",
        ),
        Some((r, t)) if r < t => (
            Tone::Warning,
            format!("{r}/{t}"),
            "Some endpoints are not ready",
        ),
        Some((r, t)) => (
            Tone::Success,
            format!("{r}/{t}"),
            "All endpoints marked ready",
        ),
    }
}

#[test]
fn unavailable_endpoints_are_distinct_from_empty_or_unready() {
    assert_eq!(service_signal(None, false).0, Tone::Muted);
    assert_eq!(service_signal(Some((0, 0)), false).0, Tone::Warning);
    assert_eq!(service_signal(Some((0, 2)), false).0, Tone::Danger);
    assert_eq!(service_signal(Some((2, 2)), true).0, Tone::Info);
}

/// Index only recognised Kubernetes reasons, never event messages or object names.
pub(super) type Warnings = HashMap<String, (i64, &'static str)>;
pub(super) fn warning_index(events: &[Value]) -> Warnings {
    let mut index = Warnings::new();
    for e in events {
        let target = &e["involvedObject"];
        if e["type"] != "Warning" || target["kind"] != "Pod" {
            continue;
        }
        let Some(uid) = target["uid"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let Some(at) = pod::time_of(&e["series"]["lastObservedTime"])
            .or_else(|| pod::time_of(&e["lastTimestamp"]))
            .or_else(|| pod::time_of(&e["eventTime"]))
        else {
            continue;
        };
        let what = match e["reason"].as_str() {
            Some("FailedMount") => mount_reason(e["message"].as_str().unwrap_or("")),
            Some("FailedAttachVolume") => "Volume attachment failed",
            Some("FailedScheduling") => "Scheduling failed",
            Some("FailedCreatePodSandBox") => "Pod sandbox creation failed",
            Some("Unhealthy") => "Probe failed",
            Some("FailedCreate") => "Creation failed",
            Some("BackOff") => "Back-off",
            Some("Evicted") => "Eviction",
            _ => continue,
        };
        if index.get(uid).is_none_or(|(t, _)| *t < at) {
            index.insert(uid.to_owned(), (at, what));
        }
    }
    index
}

#[test]
fn events_are_bound_to_uid_and_latest_known_reason() {
    use serde_json::json;
    let e = json!({"involvedObject":{"uid":"123","kind":"Pod"},"type":"Warning","reason":"FailedMount","lastTimestamp":"2026-01-01T10:00:00Z","message":"private"});
    let mut later = e.clone();
    later["series"]["lastObservedTime"] = json!("2026-01-01T10:10:00Z");
    later["reason"] = json!("FailedAttachVolume");
    let index = warning_index(&[later, e]);
    assert_eq!(index["123"].1, "Volume attachment failed");
    assert!(!index.contains_key("456"));
}

fn mount_reason(message: &str) -> &'static str {
    let lower = message.to_ascii_lowercase();
    for (marker, word) in [
        ("secret \"", "Required Secret missing"),
        ("configmap \"", "Required ConfigMap missing"),
        ("persistentvolumeclaim \"", "Claim not found"),
    ] {
        if lower
            .split_once(marker)
            .and_then(|(_, tail)| tail.split_once('"'))
            .is_some_and(|(key, tail)| !key.is_empty() && tail.starts_with(" not found"))
        {
            return word;
        }
    }
    if lower.contains("permission denied") || lower.contains("access denied") {
        return "Mount access denied";
    }
    if lower.contains("timed out") || lower.contains("deadline exceeded") {
        return "Mount timed out";
    }
    "Mount failed"
}
#[test]
fn mount_details_stay_private() {
    assert_eq!(
        mount_reason(r#"MountVolume.SetUp failed for volume "keys" : secret "example" not found"#),
        "Required Secret missing"
    );
    assert_eq!(mount_reason("secret projection failed"), "Mount failed");
}
