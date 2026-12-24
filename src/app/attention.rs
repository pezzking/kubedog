//! Needs a look: one page that gathers, from every superpower found in the open clusters, what needs a person,
//! the worst first, each with what is wrong, why in plain words and what to do; a click opens that superpower's
//! page on it. Reading only. It decides nothing itself: each superpower hands over its items through one small
//! function (`SOURCES`; add a line and a function to give it another), built from what that superpower's page
//! already reads and decides. A superpower that is Off is not read and not listed; one that isn't found (Auto) is
//! not listed either.

use super::argo;
use super::dash::{grid, line, tile};
use super::face::{many, Face, Side};
use super::ops::ns_of;
use super::pg::{label_at, panel, pill, PgId};
use super::podxray::Go;
use super::work::{name_of, said};
use super::*;

// ---------- what a gatherer hands over ----------

/// Where a click on an item leads.
#[derive(Clone)]
pub(super) enum Open {
    /// An object's page, or a custom object's.
    Go(Go),
    /// The Incident Room's "Why is it broken?", with the object chosen.
    Why(Selected),
    /// An operator's page (by its id in `powers.rs`), on one of its objects when given.
    Op(&'static str, Option<crds::CustomSel>),
    Pg(PgId),
    Elastic(PgId),
    Vllm(PgId),
}

/// One thing that needs a look.
#[derive(Clone)]
pub(super) struct Look {
    /// The superpower, by its id in `powers.rs`.
    pub power: &'static str,
    pub tone: Tone,
    /// Among the same tone, the bigger goes first.
    pub weight: u8,
    pub ctx: String,
    /// What it is about: "certificate shop/web-cert".
    pub what: String,
    /// What is wrong, short.
    pub title: String,
    /// What it means.
    pub why: String,
    /// What to do about it.
    pub todo: String,
    /// More, for the tip only (what the operator said).
    pub note: String,
    pub open: Option<Open>,
}

impl Look {
    pub fn new(power: &'static str, tone: Tone, what: impl Into<String>, title: impl Into<String>) -> Look {
        Look { power, tone, weight: 50, ctx: String::new(), what: what.into(), title: title.into(), why: String::new(), todo: String::new(), note: String::new(), open: None }
    }
    pub fn why(mut self, t: impl Into<String>) -> Look {
        self.why = t.into();
        self
    }
    pub fn todo(mut self, t: impl Into<String>) -> Look {
        self.todo = t.into();
        self
    }
    pub fn note(mut self, t: &str) -> Look {
        self.note = truncate(t.trim(), 400);
        self
    }
    pub fn weight(mut self, w: u8) -> Look {
        self.weight = w;
        self
    }
    pub fn at(mut self, ctx: &str) -> Look {
        self.ctx = ctx.to_string();
        self
    }
    pub fn open(mut self, o: Option<Open>) -> Look {
        self.open = o;
        self
    }
    /// Everything said about it.
    fn tip(&self, label: &str) -> String {
        let mut t = format!("{label}: {}\n{}", self.what, self.title);
        for (k, v) in [("", &self.why), ("It says: ", &self.note), ("What to do: ", &self.todo)] {
            if !v.is_empty() {
                t.push_str(&format!("\n{k}{v}"));
            }
        }
        t
    }
}

fn rank(t: Tone) -> u8 {
    match t {
        Tone::Danger => 0,
        Tone::Warning => 1,
        _ => 2,
    }
}

/// Where a superpower stands among the others, for ordering (the first is the Incident Room's).
fn place(id: &str) -> usize {
    powers::OWN.iter().position(|o| o.0 == id).or_else(|| powers::op_index(id).map(|i| powers::OWN.len() + i as usize)).unwrap_or(usize::MAX)
}

/// The superpower's name, as the sidebar has it.
pub(super) fn label_of(id: &str) -> &'static str {
    powers::OWN.iter().find(|o| o.0 == id).map(|o| o.1).or_else(|| powers::OPS.iter().find(|o| o.id == id).map(|o| o.label)).unwrap_or("")
}

/// The worst first: failing before waiting, then the heavier, then by superpower, cluster and name.
pub(super) fn order(v: &mut [Look]) {
    v.sort_by(|a, b| rank(a.tone).cmp(&rank(b.tone)).then(b.weight.cmp(&a.weight)).then(place(a.power).cmp(&place(b.power))).then(a.ctx.cmp(&b.ctx)).then(a.what.cmp(&b.what)).then(a.title.cmp(&b.title)));
}

/// The first sentence of a text: a row has room for one; the tip has all of it.
pub(super) fn first_sentence(t: &str) -> String {
    match t.find(". ") {
        Some(i) => t[..=i].to_string(),
        None => t.to_string(),
    }
}

/// "kind ns/name" (or "kind name" for what has no namespace).
fn named(kind: &str, o: &Value) -> String {
    let ns = ns_of(o);
    if ns.is_empty() { format!("{kind} {}", name_of(o)) } else { format!("{kind} {ns}/{}", name_of(o)) }
}

// ---------- the gatherers ----------

/// How a superpower is read and what it hands over.
struct Src {
    power: &'static str,
    /// Lists it needs (the ones its page reads too).
    kinds: Vec<Kind>,
    /// Custom kinds it needs, by "plural.group".
    custom: Vec<&'static str>,
    gather: Gather,
}

enum Gather {
    Fn(fn(&KubedogApp, i64) -> Vec<Look>),
    /// An operator with a page that shows its objects by their conditions: the index in `powers::OPS`.
    Generic(usize),
}

/// Operators that have a gatherer of their own, or whose objects say nothing about now (runs that finished).
const NOT_GENERIC: &[&str] = &["openshift", "argo", "secrets", "certs", "ceph", "prom", "gateways", "gpu", "backups", "tekton"];

/// Every superpower that can hand something over, in the order they are listed when equally bad. A new one is a line
/// here and a function below.
fn sources() -> Vec<Src> {
    let mut v = vec![
        Src { power: "incident", kinds: vec![Kind::Pods, Kind::Deployments, Kind::StatefulSets, Kind::DaemonSets, Kind::ReplicaSets, Kind::Events, Kind::Nodes, Kind::PersistentVolumeClaims, Kind::Services, Kind::Ingresses, Kind::EndpointSlices], custom: vec![], gather: Gather::Fn(incident_looks) },
        Src { power: "postgres", kinds: vec![Kind::Pods], custom: vec!["clusters.postgresql.cnpg.io", "backups.postgresql.cnpg.io", "scheduledbackups.postgresql.cnpg.io"], gather: Gather::Fn(postgres_looks) },
        Src { power: "elastic", kinds: vec![], custom: vec!["elasticsearches.elasticsearch.k8s.elastic.co"], gather: Gather::Fn(elastic_looks) },
        Src { power: "vllm", kinds: vec![Kind::Pods, Kind::Nodes, Kind::Services], custom: vec![], gather: Gather::Fn(vllm_looks) },
        Src { power: "argo", kinds: vec![], custom: vec![argo::APPS, argo::PROJECTS], gather: Gather::Fn(argo_looks) },
        Src { power: "certs", kinds: vec![], custom: vec![CERTS, ISSUERS[0], ISSUERS[1]], gather: Gather::Fn(cert_looks) },
        Src { power: "secrets", kinds: vec![], custom: vec![ES, STORES[0], STORES[1]], gather: Gather::Fn(secret_looks) },
        Src { power: "backups", kinds: vec![], custom: vec![VELERO, LOCATIONS], gather: Gather::Fn(backup_looks) },
        Src { power: "ceph", kinds: vec![], custom: vec![CEPH], gather: Gather::Fn(ceph_looks) },
    ];
    for (i, o) in powers::OPS.iter().enumerate() {
        if !o.inventory && !NOT_GENERIC.contains(&o.id) {
            v.push(Src { power: o.id, kinds: vec![], custom: o.find.to_vec(), gather: Gather::Generic(i) });
        }
    }
    v
}

const CERTS: &str = "certificates.cert-manager.io";
const ISSUERS: [&str; 2] = ["issuers.cert-manager.io", "clusterissuers.cert-manager.io"];
const ES: &str = "externalsecrets.external-secrets.io";
const STORES: [&str; 2] = ["secretstores.external-secrets.io", "clustersecretstores.external-secrets.io"];
const VELERO: &str = "backups.velero.io";
const LOCATIONS: &str = "backupstoragelocations.velero.io";
const CEPH: &str = "cephclusters.ceph.rook.io";

fn incident_looks(app: &KubedogApp, _now: i64) -> Vec<Look> {
    app.wrong_now().into_iter().map(|w| {
        let known = !w.cause.is_empty();
        Look::new("incident", w.tone, format!("{} {}", w.sel.kind.singular(), if w.sel.ns.is_empty() { w.sel.name.clone() } else { format!("{}/{}", w.sel.ns, w.sel.name) }), w.head)
            .why(if known { format!("Likely cause: {}.", w.cause) } else if w.looked { "No clear cause yet.".to_string() } else { "Cause not looked for yet.".to_string() })
            .todo(w.todo)
            .weight(if w.tone == Tone::Danger { 70 } else { 40 })
            .at(&w.sel.ctx)
            .open(Some(Open::Why(w.sel)))
    }).collect()
}

fn argo_looks(app: &KubedogApp, now: i64) -> Vec<Look> {
    let idx = app.crd_index(argo::APPS).unwrap_or(0);
    app.op_items(argo::APPS)
        .into_iter()
        .filter_map(|(c, o)| {
            let project = app.argo_project(c, o);
            let why = argo::causes(o, project.as_ref(), now);
            let sel = crds::CustomSel { ctx: c.to_string(), idx, ns: ns_of(o).into(), name: name_of(o).into() };
            argo_look(o, &why).map(|l| l.at(c).open(Some(Open::Op("argo", Some(sel)))))
        })
        .collect()
}

/// An app that needs a person: its worst cause, in Argo CD's own words (what is wrong, why, what to do).
pub(super) fn argo_look(o: &Value, why: &[argo::Cause]) -> Option<Look> {
    if !argo::needs_look(why) {
        return None;
    }
    let c = why.iter().find(|c| argo::rank_of(c.tone) < 2)?;
    Some(Look::new("argo", c.tone, format!("app {}", name_of(o)), c.title.clone()).why(c.why.clone()).todo(c.todo.clone()).note(&c.said).weight(if c.tone == Tone::Danger { 60 } else { 35 }))
}

fn cert_looks(app: &KubedogApp, now: i64) -> Vec<Look> {
    let mut v = vec![];
    for (c, o) in app.op_items(CERTS) {
        if let Some(l) = cert_look(o, now) {
            v.push(l.at(c).open(app.custom_go(c, CERTS, o).map(Open::Go)));
        }
    }
    for key in ISSUERS {
        for (c, o) in app.op_items(key) {
            if let Some(l) = issuer_look(o, now) {
                v.push(l.at(c).open(app.custom_go(c, key, o).map(Open::Go)));
            }
        }
    }
    v
}

/// A certificate that isn't well, by what the Certificates page says of it.
pub(super) fn cert_look(o: &Value, now: i64) -> Option<Look> {
    let (tone, word, said) = opsec::cert_state(o, now);
    if !matches!(tone, Tone::Danger | Tone::Warning) {
        return None;
    }
    let names: Vec<String> = o["spec"]["dnsNames"].as_array().into_iter().flatten().filter_map(|n| n.as_str().map(String::from)).collect();
    let for_names = if names.is_empty() { String::new() } else { format!(" It is for {}.", some_names(&names)) };
    let by = "Open it: its Issuing condition and its issuer say what stops it.";
    let l = Look::new("certs", tone, named("certificate", o), match word.as_str() {
        "Expired" => "Certificate expired".to_string(),
        "Renewal overdue" => "Renewal is overdue".to_string(),
        "Renewal failing" => "Renewal is failing".to_string(),
        _ => "Certificate isn't ready".to_string(),
    });
    Some(match word.as_str() {
        "Expired" => l.why(format!("Whatever serves it shows clients a certificate error.{for_names}")).todo(by).weight(90),
        "Renewal overdue" => l.why(format!("cert-manager should have renewed it by now, and the old one still works for a while.{for_names}")).todo(by).weight(65),
        "Renewal failing" => l.why(format!("It is valid now, but the last tries to renew it failed.{for_names}")).todo(by).weight(60),
        _ => l.why(format!("It has not been issued, so whatever needs it has no certificate.{for_names}")).todo("Open it: the message says what the issuer waits for (a challenge, an approval or a secret that isn't there).").weight(55),
    }.note(&said))
}

/// An issuer that isn't ready: nothing it signs can be issued or renewed.
pub(super) fn issuer_look(o: &Value, now: i64) -> Option<Look> {
    let (tone, word, said) = face::generic(o);
    if !matches!(tone, Tone::Danger | Tone::Warning) || word.ends_with("not known yet") || old_enough(o, now).not() {
        return None;
    }
    Some(Look::new("certs", tone, named("issuer", o), "Issuer isn't ready").why("Certificates it signs can't be issued or renewed until it is.").todo("Open it: the message on the issuer says what is wrong (an account at the server, a secret that isn't there, or a server that can't be reached).").note(&said.join(" ")).weight(70))
}

/// New things are still starting: they are given a few minutes before they count.
fn old_enough(o: &Value, now: i64) -> bool {
    pod::time_of(&o["metadata"]["creationTimestamp"]).map(|t| now - t >= 600).unwrap_or(true)
}

trait Not {
    fn not(self) -> bool;
}
impl Not for bool {
    fn not(self) -> bool {
        !self
    }
}

fn secret_looks(app: &KubedogApp, now: i64) -> Vec<Look> {
    let mut v = vec![];
    for (c, o) in app.op_items(ES) {
        if let Some(l) = external_secret_look(o, now) {
            v.push(l.at(c).open(app.custom_go(c, ES, o).map(Open::Go)));
        }
    }
    for key in STORES {
        for (c, o) in app.op_items(key) {
            let (tone, word, said) = face::generic(o);
            if matches!(tone, Tone::Danger | Tone::Warning) && !word.ends_with("not known yet") && old_enough(o, now) {
                v.push(Look::new("secrets", tone, named(if key == STORES[0] { "secret store" } else { "cluster secret store" }, o), "Secret store isn't ready").why("External secrets that use it can't sync, so the secrets they make stay as they were.").todo("Open it: the message says what fails (the login to the store, its address or its permissions).").note(&said.join(" ")).weight(70).at(c).open(app.custom_go(c, key, o).map(Open::Go)));
            }
        }
    }
    v
}

/// An external secret that doesn't sync, by what the External Secrets page says of it.
pub(super) fn external_secret_look(o: &Value, now: i64) -> Option<Look> {
    let (tone, word, said) = opsec::es_state(o, now);
    if !matches!(tone, Tone::Danger | Tone::Warning) {
        return None;
    }
    let l = Look::new("secrets", tone, named("external secret", o), "");
    Some(match word.as_str() {
        "Late" => Look { title: "Secret is late".into(), ..l }.why(format!("It hasn't synced in time: {said}.")).todo("Check that the operator's pods are running and that the secret store answers.").weight(40),
        "Not synced yet" => {
            if !old_enough(o, now) {
                return None;
            }
            Look { title: "Secret has not synced yet".into(), ..l }.why("It was made a while ago and the operator has not written its secret.").todo("Look at the operator's pods and at the store it uses.").weight(45)
        }
        _ => Look { title: "Secret can't sync".into(), ..l }.why("Its secret in the cluster isn't kept up to date: apps that use it keep the old value, or can't start if it was never made.").todo("Open the store it uses. The message says what it refuses: a missing key, a login that fails, or a store that is down.").note(&said).weight(75),
    })
}

fn postgres_looks(app: &KubedogApp, _now: i64) -> Vec<Look> {
    app.pg_trouble().into_iter().map(|(id, ch)| pg_look(&id, &ch).at(&id.ctx).open(Some(Open::Pg(id)))).collect()
}

/// What to do about a health check of a Postgres cluster that isn't fine.
fn pg_todo(title: &str) -> &'static str {
    match title {
        "Instances missing" => "Open the cluster: the instance that is missing shows why (a pod that can't start, a disk, a node). The operator brings it back once that is fixed.",
        "Primary is moving" => "A switch of primary is under way. If it lasts more than a few minutes, look at the pods of both instances.",
        "Replication broken" | "Replicas far behind" | "Replicas behind" => "Open the cluster: the map shows which replica is behind and its state. A replica that can't catch up may need to be rebuilt.",
        "WAL archiving fails" => "Open the cluster: the message says what the backup store refuses. While it fails, backups and point-in-time recovery stop, and WAL piles up on the disk.",
        "No backups" | "No backup has succeeded" => "Set up a backup store and a schedule. Until then the data is lost with the disks.",
        "Backup is old" | "Backup is over a day old" | "Latest backup failed" => "Open the cluster's backups: the failed one says why. Fix that and start a backup.",
        "Certificate expired" | "Certificate expires soon" => "The operator renews its certificates itself; if it did not, look at its pods and logs.",
        "Disk almost full" | "Disk filling up" => "Make the volume bigger before it fills: a full disk stops the database.",
        _ => "Open the cluster: its health checks say more.",
    }
}

/// A Postgres cluster's worst check, as something to look at.
pub(super) fn pg_look(id: &PgId, ch: &pg::Check) -> Look {
    let (title, why) = match ch.title.as_str() {
        "Instances missing" => ("Instances are missing", "Fewer instances run than were asked for"),
        "No backups" => ("No backups", "Nothing is saved outside the cluster"),
        "Backup is old" => ("Backup is old", "The newest good backup is more than two days old"),
        "Backup is over a day old" => ("Backup is over a day old", "The newest good backup is older than a day"),
        t => (t, ""),
    };
    let detail = if why.is_empty() { ch.detail.clone() } else { format!("{why}: {}", ch.detail) };
    Look::new("postgres", ch.tone, format!("Postgres cluster {}/{}", id.ns, id.name), title).why(detail).todo(pg_todo(&ch.title)).weight(if ch.tone == Tone::Danger { 80 } else { 40 })
}

fn elastic_looks(app: &KubedogApp, _now: i64) -> Vec<Look> {
    let mut v = vec![];
    for c in app.active.iter().filter(|c| app.ctx_shown(c)) {
        for o in app.es_items(c).iter().filter(|o| app.ns_ok(ns_of(o))) {
            if let Some(l) = elastic_look(o) {
                v.push(l.at(c).open(Some(Open::Elastic(PgId { ctx: c.clone(), ns: ns_of(o).into(), name: name_of(o).into() }))));
            }
        }
    }
    v
}

/// An Elasticsearch that isn't green, by the health ECK reports.
pub(super) fn elastic_look(o: &Value) -> Option<Look> {
    let l = Look::new("elastic", Tone::Warning, named("Elasticsearch", o), "");
    match o["status"]["health"].as_str()? {
        "red" => Some(Look { tone: Tone::Danger, title: "Some data isn't available".into(), ..l }.why("The health is red: at least one primary shard has no home, so searches over it miss data or fail.").todo("Open it: the checks and the space map show which shard and why. A full disk or a node that left is usual.").weight(85)),
        "yellow" => Some(Look { title: "Some copies aren't placed".into(), ..l }.why("The health is yellow: every shard has its primary, but at least one replica has no node, so one more failure could lose data.").todo("Usually too few nodes or a node out of disk: open it for the nodes and the space.").weight(35)),
        _ => None,
    }
}

fn vllm_looks(app: &KubedogApp, _now: i64) -> Vec<Look> {
    app.vllm_trouble().into_iter().map(|(id, tone, title, why, todo)| Look::new("vllm", tone, format!("model server {}/{}", id.ns, id.name), title).why(why).todo(todo).weight(if tone == Tone::Danger { 75 } else { 40 }).at(&id.ctx).open(Some(Open::Vllm(id)))).collect()
}

fn backup_looks(app: &KubedogApp, now: i64) -> Vec<Look> {
    let mut v = vec![];
    for c in app.active.iter().filter(|c| app.ctx_shown(c)) {
        let all = app.op_all(c, VELERO);
        for (i, l) in velero_looks(all, now) {
            let o = &all[i];
            if app.ns_ok(ns_of(o)) {
                v.push(l.at(c).open(app.custom_go(c, VELERO, o).map(Open::Go)));
            }
        }
    }
    for (c, o) in app.op_items(LOCATIONS) {
        if let Some(l) = location_look(o) {
            v.push(l.at(c).open(app.custom_go(c, LOCATIONS, o).map(Open::Go)));
        }
    }
    v
}

/// Velero backups whose newest run (per schedule) did not work: (index in the list, what to look at).
pub(super) fn velero_looks(items: &[Value], _now: i64) -> Vec<(usize, Look)> {
    let when = |o: &Value| pod::time_of(&o["status"]["completionTimestamp"]).or_else(|| pod::time_of(&o["status"]["startTimestamp"])).or_else(|| pod::time_of(&o["metadata"]["creationTimestamp"])).unwrap_or(0);
    let mut newest: HashMap<String, usize> = HashMap::new();
    for (i, o) in items.iter().enumerate() {
        // Backups of a schedule stand for it; one made by hand stands for itself.
        let key = o["metadata"]["labels"]["velero.io/schedule-name"].as_str().map(|s| format!("schedule {s}")).unwrap_or_else(|| format!("backup {}", name_of(o)));
        if newest.get(&key).map(|j| when(&items[*j]) < when(o)).unwrap_or(true) {
            newest.insert(key, i);
        }
    }
    let mut out: Vec<(usize, Look)> = vec![];
    for (_, i) in newest {
        let o = &items[i];
        let st = &o["status"];
        let phase = st["phase"].as_str().unwrap_or("");
        let (tone, title) = match phase {
            "Failed" | "FailedValidation" => (Tone::Danger, "The last backup failed"),
            "PartiallyFailed" => (Tone::Warning, "The last backup only partly worked"),
            _ => continue,
        };
        let scheduled = o["metadata"]["labels"]["velero.io/schedule-name"].as_str();
        let errors = st["errors"].as_i64().unwrap_or(0);
        let reason = st["failureReason"].as_str().map(String::from).or_else(|| st["validationErrors"].as_array().and_then(|a| a.first()).and_then(|e| e.as_str()).map(String::from)).unwrap_or_default();
        let why = match (scheduled, errors) {
            (Some(s), _) if phase == "PartiallyFailed" => format!("The newest run of schedule {s} saved most of it, but {} went wrong: something is not in the backup.", many(errors, "error")),
            (Some(s), _) => format!("The newest run of schedule {s} did not finish, so there is no fresh backup."),
            (None, _) if phase == "PartiallyFailed" => format!("It saved most of it, but {} went wrong: something is not in the backup.", many(errors, "error")),
            (None, _) => "It did not finish, so what it was for is not saved.".to_string(),
        };
        out.push((i, Look::new("backups", tone, named("backup", o), title).why(why).todo("Open it: the errors say which objects or volumes failed. The Velero pod's log says more.").note(&reason).weight(if tone == Tone::Danger { 80 } else { 45 })));
    }
    out.sort_by(|a, b| a.1.what.cmp(&b.1.what));
    out
}

/// A place backups go that can't be reached.
pub(super) fn location_look(o: &Value) -> Option<Look> {
    if o["status"]["phase"].as_str() != Some("Unavailable") {
        return None;
    }
    Some(Look::new("backups", Tone::Danger, named("backup location", o), "Backup storage can't be reached").why("Backups can't be written to it, and none can be restored from it, until it answers.").todo("Check its address and credentials, and that the Velero pod can reach it.").note(o["status"]["message"].as_str().unwrap_or("")).weight(85))
}

fn ceph_looks(app: &KubedogApp, _now: i64) -> Vec<Look> {
    app.op_items(CEPH).into_iter().filter_map(|(c, o)| ceph_look(o).map(|l| l.at(c).open(Some(Open::Op("ceph", None))))).collect()
}

/// A Ceph cluster that isn't healthy, with what Ceph itself says about it.
pub(super) fn ceph_look(o: &Value) -> Option<Look> {
    let health = o["status"]["ceph"]["health"].as_str()?;
    let tone = match health {
        "HEALTH_ERR" => Tone::Danger,
        "HEALTH_WARN" => Tone::Warning,
        _ => return None,
    };
    let said: Vec<String> = o["status"]["ceph"]["details"].as_object().into_iter().flatten().filter_map(|(_, d)| d["message"].as_str().map(String::from)).collect();
    let all = said.join(" ");
    let todo = if all.contains("full") {
        "A disk is nearly full: add disks or remove data before writes stop."
    } else if all.contains("down") || all.contains("inactive") {
        "Open the Ceph page: the daemons and disks show which ones are down."
    } else {
        "Open the Ceph page: its daemons and disks, and what Ceph says."
    };
    Some(Look::new("ceph", tone, named("Ceph cluster", o), if tone == Tone::Danger { "Ceph reports an error" } else { "Ceph reports a warning" }).why(if said.is_empty() { "Its storage isn't fully healthy.".to_string() } else { format!("Ceph says: {}", some_names(&said)) }).todo(todo).weight(if tone == Tone::Danger { 85 } else { 45 }))
}

/// Operators that have no page of their own: an object whose conditions say it isn't working. What the operator says
/// stands in for "why" until the operator pages have their rules in words; then this body is the one place to change.
fn generic_looks(app: &KubedogApp, op: &powers::Op, now: i64) -> Vec<Look> {
    let mut v = vec![];
    for key in op.find {
        for (c, o) in app.op_items(key) {
            if let Some(l) = generic_look(op, o, now) {
                v.push(l.at(c).open(app.custom_go(c, key, o).map(Open::Go)));
            }
        }
    }
    v
}

pub(super) fn generic_look(op: &powers::Op, o: &Value, now: i64) -> Option<Look> {
    let (tone, word, said) = face::generic(o);
    // Not known yet, new, or stopped on purpose: nobody needs to look.
    if !matches!(tone, Tone::Danger | Tone::Warning) || word.ends_with("not known yet") || !old_enough(o, now) || o["spec"]["suspend"] == true {
        return None;
    }
    let kind = o["kind"].as_str().map(|k| face::spaced(k).to_lowercase()).unwrap_or_else(|| "object".into());
    let first = said.first().cloned().unwrap_or_default();
    Some(Look::new(op.id, tone, named(&kind, o), word).why(if first.is_empty() { format!("{} reports that it isn't working.", op.label) } else { first.clone() }).todo("Open it: its conditions say what the operator is waiting for or what it refused.").note(&said.join(" ")).weight(if tone == Tone::Danger { 50 } else { 30 }))
}

// ---------- the page ----------

/// What the page remembers between frames.
#[derive(Default)]
pub(super) struct NeedsUi {
    /// Only one superpower's items, by its id.
    pub only: Option<&'static str>,
    /// Every item, not only the first few.
    pub all: bool,
    /// The gathered items and when (gathered again every few seconds; always in a picture).
    cache: Option<(Instant, Vec<Look>)>,
}

const FIRST: usize = 12;

/// What was found for one superpower on the last look.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Result_ {
    Well,
    Reading,
    /// Not (all) read, and why.
    Unread(String),
}

impl KubedogApp {
    /// The superpowers that are looked at: Auto and found, or On; never Off.
    fn needs_sources(&self) -> Vec<Src> {
        if self.power_off("needs") {
            return vec![];
        }
        sources().into_iter().filter(|s| self.power_shown(s.power) || self.found_by_kind(s)).collect()
    }

    /// Postgres and Elasticsearch are found by their own lists, which are read only on their pages: here the kind
    /// being installed in a cluster is enough to read it (never when the superpower is Off).
    fn found_by_kind(&self, s: &Src) -> bool {
        matches!(s.power, "postgres" | "elastic") && self.power_choice(s.power) == powers::Choice::Auto && s.custom.first().map(|k| self.crd_index(k).is_some()).unwrap_or(false)
    }

    /// The lists the page needs, for `view_kinds`.
    pub(super) fn needs_kinds(&self) -> Vec<Kind> {
        let mut v: Vec<Kind> = vec![];
        for s in self.needs_sources() {
            for k in s.kinds {
                if !v.contains(&k) {
                    v.push(k);
                }
            }
        }
        v
    }

    /// Read what the superpowers that are shown read for their pages (from `refresh_current`).
    pub(super) fn refresh_needs(&mut self, force: bool) {
        if self.view != View::Needs || self.power_off("needs") {
            return;
        }
        self.probe_powers(false);
        self.sync_crds();
        for s in self.needs_sources() {
            for k in s.custom {
                self.read_custom(k, 60, force);
            }
        }
    }

    /// For pictures: the probe is done and what is read is in.
    pub(super) fn needs_ready(&self) -> bool {
        self.active.iter().all(|c| self.powers_probed(c))
            && self.needs_sources().iter().all(|s| {
                s.custom.iter().all(|k| {
                    self.crd_index(k).map(|i| self.active.iter().all(|c| self.lists.get(&Self::custom_list_key(c, &self.crds[i as usize])).map(|l| l.fetched.is_some() || l.error.is_some()).unwrap_or(true))).unwrap_or(true)
                })
            })
    }

    /// Everything that needs a look, the worst first.
    pub(super) fn gather_looks(&self, now: i64) -> Vec<Look> {
        let mut v: Vec<Look> = vec![];
        for s in self.needs_sources() {
            match s.gather {
                Gather::Fn(f) => v.extend(f(self, now)),
                Gather::Generic(i) => v.extend(generic_looks(self, &powers::OPS[i], now)),
            }
        }
        order(&mut v);
        v
    }

    /// What each superpower that is looked at came to: all well, still being read, or not (all) read.
    fn needs_results(&self) -> Vec<(&'static str, Result_)> {
        self.needs_sources()
            .into_iter()
            .map(|s| {
                let mut why: Vec<String> = vec![];
                let mut reading = false;
                for k in &s.kinds {
                    for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
                        match self.missing(c, *k) {
                            Some(w) if w.starts_with("reading") => reading = true,
                            Some(w) => why.push(w),
                            None => {}
                        }
                    }
                }
                for k in &s.custom {
                    match self.op_missing(k) {
                        Some(w) if w.starts_with("reading") || w.starts_with("Reading") => reading = true,
                        Some(w) if w.starts_with("Not installed") => {}
                        Some(w) => why.push(w),
                        None => {}
                    }
                }
                why.sort();
                why.dedup();
                (s.power, if !why.is_empty() { Result_::Unread(why.join("; ")) } else if reading { Result_::Reading } else { Result_::Well })
            })
            .collect()
    }

    /// Open what a click on an item leads to.
    pub(super) fn look_open(&mut self, o: Open) {
        match o {
            Open::Go(g) => self.go_to(g),
            Open::Why(sel) => {
                self.incident.sel = Some(sel);
                self.incident.tab = 1;
                self.navigate(View::Incident, None);
            }
            Open::Op(id, sel) => {
                if let Some(i) = powers::op_index(id) {
                    self.navigate(View::Op(i), None);
                    self.powers.sel = sel;
                }
            }
            Open::Pg(id) => self.open_pg(id),
            Open::Elastic(id) => {
                self.es_sel = Some(id);
                self.navigate(View::Elastic, None);
            }
            Open::Vllm(id) => {
                self.vllm_sel = Some(id);
                self.navigate(View::Vllm, None);
            }
        }
    }

    pub(super) fn needs_view(&mut self, ui: &mut Ui) {
        if self.power_off("needs") {
            self.header(ui, false, None, false);
            self.room_strip(ui);
            said(ui, "Needs a look is switched off in Settings > Superpowers.", TEXT_SUBTLE());
            return;
        }
        self.header(ui, true, Some("Incident Room".into()), true);
        self.room_strip(ui);
        if self.view != View::Needs {
            return;
        }
        let now = kube::now_secs();
        let stale = self.powers.needs.cache.as_ref().map(|c| c.0.elapsed() >= Duration::from_secs(3)).unwrap_or(true);
        if stale || self.screenshot.is_some() {
            let v = self.gather_looks(now);
            self.powers.needs.cache = Some((Instant::now(), v));
        }
        let all: Vec<Look> = self.powers.needs.cache.as_ref().map(|c| c.1.clone()).unwrap_or_default();
        let results = self.needs_results();
        let only = self.powers.needs.only.filter(|p| all.iter().any(|l| l.power == *p));
        let q = self.search_words();
        let shown: Vec<&Look> = all.iter().filter(|l| only.map(|p| l.power == p).unwrap_or(true) && (q.is_empty() || format!("{} {} {} {} {}", label_of(l.power), l.what, l.title, l.why, ctx_label(&l.ctx)).to_lowercase().contains(&q))).collect();
        let reading = results.iter().any(|r| r.1 == Result_::Reading);
        let mut open: Option<Open> = None;
        let mut pick: Option<Option<&'static str>> = None;
        let mut more: Option<bool> = None;
        self.page_scroll().id_salt("needs").show(ui, |ui| {
            ui.add_space(6.0);
            let (red, amber) = (all.iter().filter(|l| l.tone == Tone::Danger).count(), all.iter().filter(|l| l.tone == Tone::Warning).count());
            let looked = results.len();
            let (tone, head) = if !all.is_empty() && red > 0 {
                (Tone::Danger, format!("{} to look at, {} failing", all.len(), red))
            } else if !all.is_empty() {
                (Tone::Warning, format!("{} to look at", all.len()))
            } else if reading {
                (Tone::Muted, "Looking…".to_string())
            } else {
                (Tone::Success, "Nothing needs a look".to_string())
            };
            let sub = format!("looked at {} in {}", many(looked as i64, "superpower"), many(self.active.iter().filter(|c| self.ctx_shown(c)).count() as i64, "cluster"));
            face::show(ui, &Face { tone, head, sub, notes: vec![], pills: if amber > 0 && red > 0 { vec![(format!("● {red} failing"), DANGER(), String::new()), (format!("● {amber} to look at"), WARNING(), String::new())] } else { vec![] }, facts: vec![] }, Side::None);
            ui.add_space(10.0);
            // One tile per superpower that has something; a click lists only those.
            let mut tiles: Vec<(&'static str, usize, Tone)> = vec![];
            for l in &all {
                match tiles.iter_mut().find(|t| t.0 == l.power) {
                    Some(t) => {
                        t.1 += 1;
                        if l.tone == Tone::Danger {
                            t.2 = Tone::Danger;
                        }
                    }
                    None => tiles.push((l.power, 1, l.tone)),
                }
            }
            if !tiles.is_empty() {
                grid(ui, tiles.len(), u(150.0), u(70.0), 10.0, |ui, i, r| {
                    let (p, n, t) = tiles[i];
                    tile(ui, r, label_of(p), &n.to_string(), if t == Tone::Danger { "failing" } else { "to look at" }, tone_color(t));
                    if only == Some(p) {
                        ui.painter().rect_stroke(r, CornerRadius::same(8), Stroke::new(1.5, PRIMARY()), egui::StrokeKind::Inside);
                    }
                    let resp = ui.interact(r, ui.id().with(("needs-tile", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if resp.on_hover_text(format!("{n} from {}: click to list only those", label_of(p))).clicked() {
                        pick = Some(if only == Some(p) { None } else { Some(p) });
                    }
                });
                ui.add_space(12.0);
            }
            if all.is_empty() {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        pill(ui, if reading { "Still reading" } else { "All well" }, if reading { INFO() } else { SUCCESS() });
                        ui.label(RichText::new(if reading { "what the superpowers found in your clusters is still being read" } else { "nothing is failing or waiting for someone in what was looked at" }).size(z(12.5)).color(TEXT_SUBTLE()));
                    });
                });
                ui.add_space(12.0);
            } else {
                let limit = if self.powers.needs.all { 100 } else { FIRST };
                card(ui, |ui| {
                    panel(ui, &format!("Needs a look ({})", shown.len()), "worst first: what is wrong, why, and what to do");
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for l in shown.iter().take(limit) {
                        let right = if self.active.len() > 1 { format!("{} · {}", label_of(l.power), ctx_label(&l.ctx)) } else { label_of(l.power).to_string() };
                        let mid = if l.why.is_empty() { l.title.clone() } else { format!("{}. {}", l.title, first_sentence(&l.why)) };
                        let resp = row3(ui, l.tone, &l.what, &right, &mid, &first_sentence(&l.todo), truncate(&l.tip(label_of(l.power)), 1200));
                        if resp.clicked() {
                            open = l.open.clone();
                        }
                    }
                    if shown.len() > limit {
                        if button(ui, &format!("Show all {}", shown.len()), false, false) {
                            more = Some(true);
                        }
                    } else if self.powers.needs.all && shown.len() > FIRST && button(ui, "Show fewer", false, false) {
                        more = Some(false);
                    }
                });
                ui.add_space(12.0);
            }
            // What was looked at, so that "nothing" is not trusted more than it should be.
            card(ui, |ui| {
                panel(ui, "What was looked at", "the superpowers found in the open clusters; ones that are Off, or not found, are not read");
                ui.spacing_mut().item_spacing.y = 0.0;
                for (p, r) in &results {
                    let n = all.iter().filter(|l| l.power == *p).count();
                    let (word, col) = match r {
                        _ if n > 0 => (format!("{n} to look at"), tone_color(all.iter().filter(|l| l.power == *p).map(|l| l.tone).min_by_key(|t| rank(*t)).unwrap_or(Tone::Warning))),
                        Result_::Unread(w) => (format!("not all read: {w}"), WARNING()),
                        Result_::Reading => ("reading…".to_string(), TEXT_SUBTLE()),
                        Result_::Well => ("all well".to_string(), SUCCESS()),
                    };
                    let (rect, _) = line(ui, u(26.0), false);
                    ui.painter().circle_filled(egui::pos2(rect.left() + u(5.0), rect.center().y), u(4.0), col);
                    label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.center().y), label_of(p), 13.0, TEXT_DEFAULT(), rect.width() * 0.3);
                    label_at(ui, ui.painter(), egui::pos2(rect.left() + rect.width() * 0.34, rect.center().y), &word, 12.5, col, rect.width() * 0.64);
                }
            });
            ui.add_space(20.0);
        });
        if let Some(p) = pick {
            self.powers.needs.only = p;
        }
        if let Some(m) = more {
            self.powers.needs.all = m;
        }
        if let Some(o) = open {
            self.look_open(o);
        }
    }
}

/// A line of three: what it is and who says so, what is wrong and why, and what to do.
pub(super) fn row3(ui: &mut Ui, tone: Tone, head: &str, right: &str, mid: &str, todo: &str, tip: String) -> egui::Response {
    let (rect, resp) = line(ui, u(62.0), true);
    let col = tone_color(tone);
    ui.painter().circle_filled(egui::pos2(rect.left() + u(5.0), rect.top() + u(14.0)), u(4.5), col);
    let room = rect.width() - u(30.0);
    // The source sits at the right; the name gets the rest.
    let sw = (room * 0.34).min(u(260.0));
    label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.top() + u(14.0)), head, 13.5, TEXT_DEFAULT(), room - sw - u(10.0));
    label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0) + room - sw, rect.top() + u(14.0)), right, 12.0, col, sw);
    label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.top() + u(33.0)), mid, 12.5, TEXT_MUTED(), room);
    if !todo.is_empty() {
        label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.top() + u(49.0)), &format!("→ {todo}"), 12.0, PRIMARY_TEXT(), room);
    }
    resp.on_hover_text(tip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000;

    fn iso(ago: i64) -> String {
        let t = NOW - ago;
        let (days, rem) = (t.div_euclid(86400), t.rem_euclid(86400));
        let z = days + 719468;
        let era = z.div_euclid(146097);
        let doe = z - era * 146097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let y = if m <= 2 { y + 1 } else { y };
        format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
    }

    fn look(power: &'static str, tone: Tone, weight: u8, what: &str) -> Look {
        Look::new(power, tone, what, "t").weight(weight)
    }

    #[test]
    fn the_worst_comes_first() {
        let mut v = vec![
            look("certs", Tone::Warning, 90, "b"),
            look("backups", Tone::Danger, 10, "z"),
            look("argo", Tone::Danger, 60, "a"),
            look("incident", Tone::Danger, 60, "m"),
            look("argo", Tone::Danger, 60, "b"),
            look("kafka", Tone::Info, 99, "i"),
            look("certs", Tone::Warning, 20, "a"),
        ];
        order(&mut v);
        let w: Vec<String> = v.iter().map(|l| format!("{}:{}", l.power, l.what)).collect();
        // Failing before waiting; among the failing the heavier; equals by superpower (the Incident Room, then the
        // operators in the order of the list), then by name.
        assert_eq!(w, vec!["incident:m", "argo:a", "argo:b", "backups:z", "certs:b", "certs:a", "kafka:i"]);
        assert!(place("incident") < place("postgres") && place("postgres") < place("argo") && place("nothing") == usize::MAX);
        assert_eq!(label_of("argo"), "Argo CD");
    }

    #[test]
    fn every_source_is_a_known_superpower_once() {
        let s = sources();
        let ids: Vec<&str> = s.iter().map(|s| s.power).collect();
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());
        assert!(ids.iter().all(|i| place(i) != usize::MAX && !label_of(i).is_empty()), "{ids:?}");
        // What is read for the generic operators is what their page reads.
        for s in &s {
            if let Gather::Generic(i) = s.gather {
                assert_eq!(s.custom, powers::OPS[i].find.to_vec());
                assert!(!NOT_GENERIC.contains(&powers::OPS[i].id));
            }
        }
        // Every operator is either handled here by its own function, generic, or left out on purpose.
        for o in powers::OPS {
            assert!(o.inventory || ids.contains(&o.id) || NOT_GENERIC.contains(&o.id), "{}", o.id);
        }
    }

    #[test]
    fn argo_says_its_worst() {
        let app = json!({"metadata": {"name": "shop-web", "namespace": "argocd"}, "spec": {"project": "shop"}, "status": {"health": {"status": "Degraded"}, "sync": {"status": "Synced"}, "resources": [{"kind": "Deployment", "name": "web", "namespace": "shop", "status": "Synced", "health": {"status": "Degraded", "message": "does not have minimum availability"}}]}});
        let why = argo::causes(&app, None, NOW);
        let l = argo_look(&app, &why).unwrap();
        assert_eq!((l.power, l.tone, l.what.as_str()), ("argo", Tone::Danger, "app shop-web"));
        assert!(l.title.contains("is degraded") && !l.todo.is_empty() && l.weight == 60);
        let well = json!({"metadata": {"name": "shop"}, "spec": {"project": "shop"}, "status": {"health": {"status": "Healthy"}, "sync": {"status": "Synced"}}});
        assert!(argo_look(&well, &argo::causes(&well, None, NOW)).is_none());
    }

    #[test]
    fn certificates() {
        let cert = |ready: &str, end: i64| json!({"metadata": {"name": "web-tls", "namespace": "shop"}, "spec": {"dnsNames": ["shop.example.com", "www.example.com"]}, "status": {"notAfter": iso(-end), "conditions": [{"type": "Ready", "status": ready, "message": "issuing certificate as Secret does not exist"}]}});
        let l = cert_look(&cert("False", -3600), NOW).unwrap();
        assert_eq!((l.tone, l.title.as_str(), l.weight), (Tone::Danger, "Certificate expired", 90));
        assert!(l.why.contains("shop.example.com, www.example.com") && l.what == "certificate shop/web-tls" && l.note.contains("Secret does not exist"));
        let l = cert_look(&cert("False", 86400 * 30), NOW).unwrap();
        assert_eq!((l.tone, l.title.as_str()), (Tone::Warning, "Certificate isn't ready"));
        assert!(cert_look(&cert("True", 86400 * 30), NOW).is_none());
        // An issuer that isn't ready is told, a new one is given time.
        let issuer = |ago: i64| json!({"kind": "ClusterIssuer", "metadata": {"name": "letsencrypt", "creationTimestamp": iso(ago)}, "status": {"conditions": [{"type": "Ready", "status": "False", "message": "Failed to register ACME account"}]}});
        let l = issuer_look(&issuer(86400), NOW).unwrap();
        assert_eq!((l.tone, l.what.as_str(), l.weight), (Tone::Warning, "issuer letsencrypt", 70));
        assert!(l.note.contains("ACME account"));
        assert!(issuer_look(&issuer(60), NOW).is_none());
    }

    #[test]
    fn external_secrets() {
        let es = |ready: &str, reason: &str, last: i64| json!({"metadata": {"name": "db-login", "namespace": "shop", "creationTimestamp": iso(86400)}, "spec": {"refreshInterval": "1h"}, "status": {"refreshTime": iso(last), "conditions": [{"type": "Ready", "status": ready, "reason": reason, "message": "could not get secret data from provider: key not found"}]}});
        let l = external_secret_look(&es("False", "SecretSyncedError", 60), NOW).unwrap();
        assert_eq!((l.tone, l.title.as_str()), (Tone::Danger, "Secret can't sync"));
        assert!(l.note.contains("key not found") && l.todo.contains("store"));
        let l = external_secret_look(&es("True", "SecretSynced", 5 * 3600), NOW).unwrap();
        assert_eq!((l.tone, l.title.as_str()), (Tone::Warning, "Secret is late"));
        assert!(external_secret_look(&es("True", "SecretSynced", 60), NOW).is_none());
    }

    #[test]
    fn databases_and_search() {
        let id = PgId { ctx: "c".into(), ns: "shop".into(), name: "db".into() };
        let l = pg_look(&id, &pg::Check { tone: Tone::Danger, title: "No backups".into(), detail: "CNPG has no backup store for it".into() });
        assert_eq!((l.tone, l.what.as_str(), l.title.as_str(), l.weight), (Tone::Danger, "Postgres cluster shop/db", "No backups", 80));
        assert!(l.why.starts_with("Nothing is saved outside the cluster") && l.todo.contains("backup store"));
        let l = pg_look(&id, &pg::Check { tone: Tone::Warning, title: "Something new".into(), detail: "d".into() });
        assert_eq!((l.title.as_str(), l.why.as_str(), l.todo.as_str(), l.weight), ("Something new", "d", "Open the cluster: its health checks say more.", 40));
        let es = |h: &str| json!({"metadata": {"name": "logs", "namespace": "obs"}, "status": {"health": h}});
        assert_eq!(elastic_look(&es("red")).map(|l| (l.tone, l.weight)), Some((Tone::Danger, 85)));
        assert_eq!(elastic_look(&es("yellow")).map(|l| l.tone), Some(Tone::Warning));
        assert!(elastic_look(&es("green")).is_none() && elastic_look(&es("unknown")).is_none() && elastic_look(&json!({})).is_none());
    }

    #[test]
    fn backups_that_did_not_work() {
        let b = |name: &str, sched: Option<&str>, phase: &str, ago: i64| {
            let mut o = json!({"metadata": {"name": name, "namespace": "velero", "creationTimestamp": iso(ago)}, "status": {"phase": phase, "completionTimestamp": iso(ago), "errors": 3, "failureReason": "volume snapshot failed"}});
            if let Some(s) = sched {
                o["metadata"]["labels"] = json!({"velero.io/schedule-name": s});
            }
            o
        };
        // A schedule whose newest run worked is fine, even when an older one failed; one whose newest run failed is not.
        let items = vec![b("daily-1", Some("daily"), "Failed", 3 * 86400), b("daily-2", Some("daily"), "Completed", 2 * 86400), b("hourly-1", Some("hourly"), "Completed", 7200), b("hourly-2", Some("hourly"), "PartiallyFailed", 3600), b("by-hand", None, "Failed", 400), b("by-hand-ok", None, "Completed", 300)];
        let v = velero_looks(&items, NOW);
        assert_eq!(v.iter().map(|(i, l)| (*i, l.what.as_str(), l.tone)).collect::<Vec<_>>(), vec![(4, "backup velero/by-hand", Tone::Danger), (3, "backup velero/hourly-2", Tone::Warning)]);
        assert!(v[1].1.why.contains("schedule hourly") && v[1].1.why.contains("3 errors") && v[1].1.note.contains("snapshot"));
        let l = location_look(&json!({"metadata": {"name": "default", "namespace": "velero"}, "status": {"phase": "Unavailable", "message": "bucket not found"}})).unwrap();
        assert_eq!((l.tone, l.title.as_str(), l.note.as_str()), (Tone::Danger, "Backup storage can't be reached", "bucket not found"));
        assert!(location_look(&json!({"status": {"phase": "Available"}})).is_none());
    }

    #[test]
    fn ceph_in_its_own_words() {
        let c = |h: &str, details: Value| json!({"metadata": {"name": "rook-ceph", "namespace": "rook-ceph"}, "status": {"ceph": {"health": h, "details": details}}});
        let l = ceph_look(&c("HEALTH_WARN", json!({"OSD_NEARFULL": {"severity": "HEALTH_WARN", "message": "1 nearfull osd(s)"}}))).unwrap();
        assert_eq!((l.tone, l.title.as_str()), (Tone::Warning, "Ceph reports a warning"));
        assert!(l.why.contains("1 nearfull osd(s)") && l.todo.contains("nearly full"));
        assert_eq!(ceph_look(&c("HEALTH_ERR", json!({}))).map(|l| l.tone), Some(Tone::Danger));
        assert!(ceph_look(&c("HEALTH_OK", json!({}))).is_none() && ceph_look(&json!({})).is_none());
    }

    #[test]
    fn operators_by_their_conditions() {
        let op = &powers::OPS[powers::op_index("kafka").unwrap() as usize];
        let kafka = |status: &str, ago: i64| json!({"kind": "Kafka", "metadata": {"name": "events", "namespace": "shop", "creationTimestamp": iso(ago)}, "status": {"conditions": [{"type": "Ready", "status": status, "message": "Kafka cluster is not ready: broker 2 is not running"}]}});
        let l = generic_look(op, &kafka("False", 86400), NOW).unwrap();
        assert_eq!((l.power, l.tone, l.what.as_str(), l.title.as_str()), ("kafka", Tone::Warning, "kafka shop/events", "Not ready"));
        assert!(l.why.contains("broker 2") && l.weight == 30);
        assert!(generic_look(op, &kafka("True", 86400), NOW).is_none());
        // New, not known yet, or stopped on purpose: nobody needs to look.
        assert!(generic_look(op, &kafka("False", 120), NOW).is_none());
        assert!(generic_look(op, &kafka("Unknown", 86400), NOW).is_none());
        let mut paused = kafka("False", 86400);
        paused["spec"] = json!({"suspend": true});
        assert!(generic_look(op, &paused, NOW).is_none());
        // A state word that says failed is a failure.
        let c = json!({"kind": "Canary", "metadata": {"name": "web", "namespace": "shop"}, "status": {"phase": "Failed"}});
        let flagger = &powers::OPS[powers::op_index("flagger").unwrap() as usize];
        assert_eq!(generic_look(flagger, &c, NOW).map(|l| (l.tone, l.weight)), Some((Tone::Danger, 50)));
    }

    #[test]
    fn the_page_gathers_only_what_is_shown() {
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        // Auto: only what is always there (the operators are not found: nothing was probed).
        let shown: Vec<&str> = a.needs_sources().iter().map(|s| s.power).collect();
        assert_eq!(shown, vec!["incident"]);
        assert!(a.needs_kinds().contains(&Kind::Deployments) && a.needs_kinds().contains(&Kind::Nodes));
        // On shows one that isn't found; Off drops it, and with it what it reads.
        a.prefs.powers.insert("argo".into(), "on".into());
        assert!(a.needs_sources().iter().any(|s| s.power == "argo"));
        a.prefs.powers.insert("incident".into(), "off".into());
        assert!(!a.needs_sources().iter().any(|s| s.power == "incident") && !a.needs_kinds().contains(&Kind::Deployments));
        a.prefs.powers.insert("incident".into(), "on".into());
        a.prefs.powers.insert("needs".into(), "off".into());
        assert!(a.needs_sources().is_empty() && a.needs_kinds().is_empty() && a.gather_looks(NOW).is_empty());
        assert!(!a.power_pages().iter().any(|p| p.0 == View::Needs));
        a.prefs.powers.remove("needs");
        assert_eq!(a.power_pages().first().map(|p| p.0), Some(View::Needs));
        assert_eq!(view_from_name(&view_name(View::Needs)), Some(View::Needs));
    }

    #[test]
    fn what_is_wrong_now_goes_worst_first_with_what_to_do() {
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        a.active = vec!["c".into()];
        let web = json!({"metadata": {"name": "web", "namespace": "shop", "generation": 1}, "spec": {"replicas": 3}, "status": {"observedGeneration": 1, "replicas": 3, "updatedReplicas": 3, "readyReplicas": 0}});
        let node = json!({"metadata": {"name": "node-2"}, "status": {"conditions": [{"type": "Ready", "status": "False", "reason": "KubeletNotReady", "message": "container runtime is down"}]}});
        for (k, items) in [(Kind::Nodes, vec![node]), (Kind::Deployments, vec![web]), (Kind::StatefulSets, vec![]), (Kind::DaemonSets, vec![]), (Kind::PersistentVolumeClaims, vec![])] {
            a.lists.insert(KubedogApp::list_key("c", k), ListState { items, fetched: Some(Instant::now()), ..Default::default() });
        }
        let w = a.wrong_now();
        assert!(!w.is_empty() && w.iter().all(|x| x.looked && !x.todo.is_empty()));
        assert!(w.windows(2).all(|p| rank(p[0].tone) <= rank(p[1].tone)));
        assert!(w.iter().any(|x| x.sel.kind == Kind::Deployments && x.sel.name == "web") && w.iter().any(|x| x.sel.kind == Kind::Nodes && x.sel.name == "node-2"));
        // The start page lists them under the Incident Room, with a click that opens "Why is it broken".
        let l = a.gather_looks(NOW);
        let mine: Vec<&Look> = l.iter().filter(|l| l.power == "incident").collect();
        assert_eq!(mine.len(), w.len());
        assert!(mine.iter().all(|l| matches!(l.open, Some(Open::Why(_)))));
        // The cause is the open case's, else the first clue of "Why is it broken": the same words the room's old
        // "What is wrong now" card had, and what to do comes from the same clue.
        let say = |l: &Look| format!("{}. {} -> {}", l.title, l.why, l.todo);
        let before: Vec<String> = mine.iter().map(|l| say(l)).collect();
        assert!(before.iter().all(|t| t.contains("Likely cause: ") || t.contains("No clear cause yet.")), "{before:?}");
        let sel = w.iter().find(|x| x.sel.name == "web").unwrap().sel.clone();
        a.companion.cases.push(companion::Case::for_test(1, sel.clone(), Tone::Danger, "Deployment is down", "the image can't be pulled", NOW, false));
        let l = a.gather_looks(NOW);
        let web = l.iter().find(|l| l.power == "incident" && l.what.ends_with("shop/web")).unwrap();
        assert!(web.why.contains("Likely cause: the image can't be pulled."), "{}", web.why);
        assert!(matches!(&web.open, Some(Open::Why(s)) if *s == sel));
        // Off: nothing is gathered for it.
        a.prefs.powers.insert("incident".into(), "off".into());
        assert!(a.gather_looks(NOW).iter().all(|l| l.power != "incident"));
    }
}
