//! Releases: per workload, the image that runs, when it last rolled out, what manages it (Flux, Argo CD, Helm,
//! an operator, nothing) and the Git commit when something says which, as a link. Only from what Kubedog reads
//! anyway; a link leaves the computer only when it's clicked, and nothing is asked to check it.

use super::face::{many, Face, Fact, Side};
use super::look::{look_card, worst_first as looks_worst, Look};
use super::ops::{ago, ns_of, obj, table, text, Item};
use super::podxray::Go;
use super::work::{name_of, said};
use super::*;

mod gitops;
use gitops::{argo_state, flux_state, image_changes, GitOps};

const KINDS: [Kind; 3] = [Kind::Deployments, Kind::StatefulSets, Kind::DaemonSets];

/// What manages a workload: the tool, and the name of what holds it there.
#[derive(Debug, PartialEq, Clone)]
pub(super) struct Manager {
    /// "Flux", "Argo CD", "Helm", the kind of an owner (an operator's), or "" for nothing that says so.
    pub tool: String,
    /// What it's called in that tool: the Kustomization, the app, the release, the owner.
    pub name: String,
    /// Its namespace, when it has one of its own (Flux's objects, Argo CD's app, a Helm release).
    pub ns: String,
    /// Flux: "Kustomization" or "HelmRelease".
    pub kind: String,
}

impl Manager {
    pub fn words(&self) -> String {
        match self.tool.as_str() {
            "" => "none found".into(),
            "Flux" => format!("Flux {} {}", self.kind, self.name),
            "Argo CD" => format!("Argo CD app {}", self.name),
            "Helm" => format!("Helm release {}", self.name),
            k => format!("{k} {}", self.name),
        }
    }
}

/// Who manages it, from the labels and annotations the tools put on what they apply. Flux and Argo CD first: both
/// can install with Helm, and then Helm's marks are there too.
pub(super) fn manager(o: &Value) -> Manager {
    let md = &o["metadata"];
    let (l, a) = (&md["labels"], &md["annotations"]);
    let ns = ns_of(o).to_string();
    let m = |tool: &str, name: &str, ns: &str, kind: &str| Manager { tool: tool.into(), name: name.into(), ns: ns.into(), kind: kind.into() };
    for (kind, pre) in [("Kustomization", "kustomize.toolkit.fluxcd.io"), ("HelmRelease", "helm.toolkit.fluxcd.io")] {
        if let Some(n) = l[format!("{pre}/name")].as_str() {
            return m("Flux", n, l[format!("{pre}/namespace")].as_str().unwrap_or(&ns), kind);
        }
    }
    // "<app>:<group>/<kind>:<namespace>/<name>"; an app outside Argo CD's namespace is "<namespace>_<app>".
    let argo = a["argocd.argoproj.io/tracking-id"].as_str().and_then(|t| t.split_once(':')).map(|t| t.0).or(l["argocd.argoproj.io/instance"].as_str());
    if let Some(app) = argo {
        return match app.split_once('_') {
            Some((n, app)) => m("Argo CD", app, n, ""),
            None => m("Argo CD", app, "", ""),
        };
    }
    if let Some(r) = a["meta.helm.sh/release-name"].as_str() {
        return m("Helm", r, a["meta.helm.sh/release-namespace"].as_str().unwrap_or(&ns), "");
    }
    if l["app.kubernetes.io/managed-by"] == "Helm" {
        let r = l["app.kubernetes.io/instance"].as_str().or(l["release"].as_str()).unwrap_or("");
        return m("Helm", r, &ns, "");
    }
    if let Some(r) = md["ownerReferences"].as_array().into_iter().flatten().find(|r| r["controller"] == true) {
        return m(r["kind"].as_str().unwrap_or("owner"), r["name"].as_str().unwrap_or(""), &ns, "");
    }
    m("", "", "", "")
}

/// An image's tag (after the last ':' of its last part, before a digest), if it has one.
pub(super) fn tag_of(image: &str) -> Option<&str> {
    let last = image.rsplit('/').next().unwrap_or(image);
    let last = last.split('@').next().unwrap_or(last);
    last.split_once(':').map(|t| t.1).filter(|t| !t.is_empty())
}

/// An image as it's shown: its last part, with the tag (or the start of its digest).
pub(super) fn short_image(image: &str) -> String {
    let last = image.rsplit('/').next().unwrap_or(image);
    match last.split_once('@') {
        Some((n, d)) if !n.contains(':') => format!("{n}@{}", d.trim_start_matches("sha256:").chars().take(12).collect::<String>()),
        Some((n, _)) => n.to_string(),
        None => last.to_string(),
    }
}

/// A word that looks like a Git commit: 7 to 40 hex digits, with a letter and a digit among them (so a date or a
/// build number isn't taken for one).
fn is_commit(w: &str) -> bool {
    (7..=40).contains(&w.len()) && w.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()) && w.bytes().any(|b| b.is_ascii_digit()) && w.bytes().any(|b| b.is_ascii_alphabetic())
}

/// The commit in a text: the whole of it, or a part of it between - _ . / : @ or spaces ("sha-1a2b3c4", "main-1a2b3c4d").
pub(super) fn commit_in(s: &str) -> Option<String> {
    let s = s.trim();
    if is_commit(s) {
        return Some(s.into());
    }
    s.split(|c: char| matches!(c, '-' | '_' | '.' | '/' | ':' | '@' | ' ' | ',' | '(' | ')' | '=')).find(|w| is_commit(w)).map(String::from)
}

/// Where a commit can be looked at, for the Git hosts whose addresses are known: GitHub, GitLab, Bitbucket, Gitea
/// and Codeberg, Azure DevOps. None for others: Kubedog doesn't guess an address.
pub(super) fn commit_url(repo: &str, sha: &str) -> Option<String> {
    if !is_commit(sha) {
        return None;
    }
    let r = repo.trim().trim_end_matches('/');
    let r = r.strip_suffix(".git").unwrap_or(r);
    // git@host:path, ssh://git@host[:port]/path, https://host/path.
    let (host, path) = if let Some(x) = r.strip_prefix("https://").or_else(|| r.strip_prefix("http://")) {
        x.split_once('/')?
    } else if let Some(x) = r.strip_prefix("ssh://") {
        let x = x.split_once('@').map(|p| p.1).unwrap_or(x);
        let (h, p) = x.split_once('/')?;
        (h.split(':').next().unwrap_or(h), p)
    } else if let Some((user_host, p)) = r.split_once(':') {
        (user_host.split_once('@').map(|x| x.1).unwrap_or(user_host), p)
    } else {
        return None;
    };
    let host = host.rsplit('@').next().unwrap_or(host).to_lowercase();
    let host_ok = !host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
    let path_ok = !path.is_empty() && !path.contains("..") && path.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_' | b'/' | b'~'));
    if !host_ok || !path_ok {
        return None;
    }
    let first = host.split('.').next().unwrap_or("");
    let way = match host.as_str() {
        "github.com" | "codeberg.org" => "commit",
        "gitlab.com" => "-/commit",
        "bitbucket.org" => "commits",
        "dev.azure.com" => "commit",
        _ if first == "github" || first == "gitea" || first == "forgejo" => "commit",
        _ if first == "gitlab" => "-/commit",
        _ => return None,
    };
    Some(format!("https://{host}/{path}/{way}/{sha}"))
}

/// A commit found for a workload.
#[derive(Debug, PartialEq, Clone)]
pub(super) struct Commit {
    pub sha: String,
    /// Where it was found, in words.
    pub from: String,
    pub url: Option<String>,
}

/// What the workload itself says about the code it runs: OCI labels put on it as annotations, a change cause,
/// annotations named for a commit, and image tags that are commits. `repo` is where its code is, when said.
pub(super) fn own_commits(o: &Value, ps: &Value) -> Vec<Commit> {
    let mut out: Vec<Commit> = vec![];
    let tpl = &o["spec"]["template"]["metadata"]["annotations"];
    let anns = [&o["metadata"]["annotations"], tpl];
    let get = |k: &str| anns.iter().find_map(|a| a[k].as_str());
    let repo = get("org.opencontainers.image.source").or(get("app.kubernetes.io/source"));
    let mut add = |sha: String, from: String| {
        if !out.iter().any(|c| c.sha == sha) {
            let url = repo.and_then(|r| commit_url(r, &sha));
            out.push(Commit { sha, from, url });
        }
    };
    for a in anns {
        for (k, v) in a.as_object().into_iter().flatten() {
            let last = k.rsplit('/').next().unwrap_or(k).to_lowercase();
            let named = k == "org.opencontainers.image.revision" || matches!(last.as_str(), "commit" | "git-commit" | "git_commit" | "gitcommit" | "commit-sha" | "commit_sha" | "git-sha" | "git_sha" | "gitsha" | "sha" | "git-revision" | "vcs-ref");
            if named {
                if let Some(c) = v.as_str().and_then(commit_in) {
                    add(c, format!("annotation {k}"));
                }
            }
        }
    }
    if let Some(c) = get("kubernetes.io/change-cause").and_then(commit_in) {
        add(c, "its change cause".into());
    }
    for c in ps["containers"].as_array().into_iter().flatten() {
        if let Some(sha) = c["image"].as_str().and_then(tag_of).and_then(commit_in) {
            add(sha, format!("the tag of {}", c["name"].as_str().unwrap_or("its image")));
        }
    }
    out
}

/// Where a rollout is.
#[derive(Debug, PartialEq, Clone)]
pub(super) enum Roll {
    Done,
    Rolling,
    Paused,
    /// It stopped, and why.
    Stuck(String),
}

/// Where a workload's rollout is, from the object alone.
pub(super) fn roll_of(kind: Kind, o: &Value) -> Roll {
    let (spec, st) = (&o["spec"], &o["status"]);
    let n = |v: &Value| v.as_i64().unwrap_or(0);
    let behind = n(&st["observedGeneration"]) < n(&o["metadata"]["generation"]);
    match kind {
        Kind::Deployments => {
            if spec["paused"] == true {
                return Roll::Paused;
            }
            if let Some(c) = st["conditions"].as_array().into_iter().flatten().find(|c| c["type"] == "Progressing" && c["status"] == "False") {
                return Roll::Stuck(c["message"].as_str().or(c["reason"].as_str()).unwrap_or("it stopped making progress").to_string());
            }
            let want = spec["replicas"].as_i64().unwrap_or(1);
            if behind || n(&st["updatedReplicas"]) < want || n(&st["replicas"]) > n(&st["updatedReplicas"]) {
                Roll::Rolling
            } else {
                Roll::Done
            }
        }
        Kind::StatefulSets => {
            let (cur, upd) = (st["currentRevision"].as_str().unwrap_or(""), st["updateRevision"].as_str().unwrap_or(""));
            let want = spec["replicas"].as_i64().unwrap_or(1);
            let ondelete = spec["updateStrategy"]["type"] == "OnDelete";
            if !upd.is_empty() && cur != upd && ondelete {
                Roll::Stuck("its update strategy is OnDelete: new pods come only when the old ones are deleted".into())
            } else if behind || (!upd.is_empty() && cur != upd) || n(&st["updatedReplicas"]) < want {
                Roll::Rolling
            } else {
                Roll::Done
            }
        }
        _ => {
            if behind || n(&st["updatedNumberScheduled"]) < n(&st["desiredNumberScheduled"]) {
                Roll::Rolling
            } else {
                Roll::Done
            }
        }
    }
}

/// A revision of a workload: when it was made and the images it ran.
#[derive(Debug, PartialEq, Clone, Default)]
pub(super) struct Rev {
    pub rev: i64,
    pub at: Option<i64>,
    pub images: Vec<String>,
}

/// When the running revision rolled out, and the images of the one before it (when it's kept). For a deployment
/// from its replica sets, for the others from their controller revisions; `current` names the running one when
/// the object says (a deployment's revision number, a stateful set's update revision). Without any, a workload
/// that never changed (generation 1) rolled out when it was made.
pub(super) fn rolled_out(o: &Value, revs: &[(String, Rev)], current: Option<&str>) -> (Option<i64>, Option<Vec<String>>) {
    let mut l: Vec<&(String, Rev)> = revs.iter().collect();
    l.sort_by_key(|r| std::cmp::Reverse(r.1.rev));
    let cur = current.and_then(|c| l.iter().position(|r| r.0 == c || r.1.rev.to_string() == c)).or((!l.is_empty()).then_some(0));
    match cur {
        Some(i) => (l[i].1.at, l.iter().skip(i + 1).next().map(|r| r.1.images.clone())),
        None if o["metadata"]["generation"].as_i64() == Some(1) => (pod::time_of(&o["metadata"]["creationTimestamp"]), None),
        None => (None, None),
    }
}

fn images_of(ps: &Value) -> Vec<String> {
    ps["containers"].as_array().into_iter().flatten().filter_map(|c| c["image"].as_str().map(String::from)).collect()
}

/// The commit of the Git repository a GitOps tool applied, when it says one: (where, revision, repository).
fn gitops_commit(from: &str, rev: &str, repo: &str) -> Option<Commit> {
    // Flux: "main@sha1:<hex>", older "main/<hex>"; Argo CD: the hex alone.
    let sha = rev.rsplit(|c| c == ':' || c == '/').next().filter(|s| s.len() == 40 && is_commit(s))?;
    Some(Commit { sha: sha.into(), from: from.into(), url: commit_url(repo, sha) })
}

/// The controller revisions read for the page: (namespace, owner's uid) -> (name, revision).
type Crevs = HashMap<(String, String), Vec<(String, Rev)>>;

fn crevs_from(v: &Value) -> Crevs {
    let mut m: Crevs = HashMap::new();
    for r in v.as_array().into_iter().flatten() {
        let images = r["images"].as_array().into_iter().flatten().filter_map(|i| i.as_str().map(String::from)).collect();
        m.entry((text(&r["ns"]), text(&r["uid"]))).or_default().push((text(&r["name"]), Rev { rev: r["rev"].as_i64().unwrap_or(0), at: pod::time_of(&r["at"]), images }));
    }
    m
}

/// A line of kubectl's go-template answer for controller revisions.
fn crev_line(l: &str) -> Option<Value> {
    let f: Vec<&str> = l.split('\t').collect();
    (f.len() >= 5).then(|| serde_json::json!({"ns": f[0], "name": f[1], "uid": f[2], "rev": f[3].parse::<i64>().unwrap_or(0), "at": f[4], "images": f.get(5).map(|i| i.split_whitespace().collect::<Vec<_>>()).unwrap_or_default()}))
}

/// One line of the page.
struct Line {
    ctx: String,
    kind: Kind,
    ns: String,
    name: String,
    roll: Roll,
    at: Option<i64>,
    images: Vec<String>,
    before: Option<Vec<String>>,
    by: Manager,
    /// How the Argo CD app or Flux object that manages it is, when it was read, and where it opens.
    gitops: Option<(GitOps, Option<Go>)>,
    commits: Vec<Commit>,
}

impl KubedogApp {
    pub(super) fn releases_kinds(&self) -> Vec<Kind> {
        if self.power_off("releases") { vec![] } else { vec![Kind::Deployments, Kind::StatefulSets, Kind::DaemonSets, Kind::ReplicaSets] }
    }

    /// Besides the lists: the controller revisions (names, times and images only), and what Argo CD and Flux say
    /// when their superpowers aren't off.
    pub(super) fn refresh_releases(&mut self, force: bool) {
        if self.view != View::Releases || self.power_off("releases") {
            return;
        }
        if !self.power_off("argo") {
            self.read_custom(argo::APPS, 60, force);
        }
        if !self.power_off("flux") {
            self.read_custom(flux::KS, 60, force);
            self.read_custom(flux::HR, 60, force);
            self.read_custom("gitrepositories.source.toolkit.fluxcd.io", 120, force);
        }
        for c in self.active.clone() {
            let ctx = c.clone();
            let (reach, seen) = (self.reach(&c), self.namespaces.get(&c).cloned().unwrap_or_default());
            self.ask(&format!("crevs|{c}"), 60, force, move |k| {
                let t = "{{range .items}}{{.metadata.namespace}}\t{{.metadata.name}}\t{{range .metadata.ownerReferences}}{{.uid}}{{end}}\t{{.revision}}\t{{.metadata.creationTimestamp}}\t{{with .data}}{{with .spec}}{{with .template}}{{with .spec}}{{range .containers}}{{.image}} {{end}}{{end}}{{end}}{{end}}{{end}}\n{{end}}";
                let out = reach.each(k, &ctx, false, &seen, |ns| scope::get_args(&ctx, "controllerrevisions.apps", ns, &["-o", &format!("go-template={t}")]))?.concat();
                Ok(Value::Array(out.lines().filter_map(crev_line).collect()).to_string())
            });
        }
    }

    pub(super) fn releases_ready(&self) -> bool {
        self.active.iter().all(|c| KINDS.iter().chain([&Kind::ReplicaSets]).all(|k| self.lists.get(&Self::list_key(c, *k)).map(|l| l.fetched.is_some() || l.error.is_some()).unwrap_or(false)) && self.answer(&format!("crevs|{c}")).is_some())
    }

    /// The commit a GitOps tool applied for this workload, when its objects were read.
    fn applied_commit(&self, ctx: &str, by: &Manager) -> Option<Commit> {
        match (by.tool.as_str(), by.kind.as_str()) {
            ("Argo CD", _) => {
                let a = self.op_all(ctx, argo::APPS).iter().find(|a| name_of(a) == by.name && (by.ns.is_empty() || ns_of(a) == by.ns))?;
                let src = if a["spec"]["source"].is_object() { &a["spec"]["source"] } else { &a["spec"]["sources"][0] };
                if src["chart"].is_string() {
                    return None;
                }
                gitops_commit("the commit Argo CD synced", a["status"]["sync"]["revision"].as_str()?, src["repoURL"].as_str().unwrap_or(""))
            }
            ("Flux", "Kustomization") => {
                let ks = self.op_all(ctx, flux::KS).iter().find(|k| name_of(k) == by.name && ns_of(k) == by.ns)?;
                let r = &ks["spec"]["sourceRef"];
                let repo = (r["kind"].as_str().unwrap_or("GitRepository") == "GitRepository")
                    .then(|| self.op_all(ctx, "gitrepositories.source.toolkit.fluxcd.io").iter().find(|g| Some(name_of(g)) == r["name"].as_str() && ns_of(g) == r["namespace"].as_str().unwrap_or(&by.ns)).and_then(|g| g["spec"]["url"].as_str()))
                    .flatten()
                    .unwrap_or("");
                gitops_commit("the commit Flux applied", ks["status"]["lastAppliedRevision"].as_str()?, repo)
            }
            _ => None,
        }
    }

    /// How what manages a workload is, from the objects of Argo CD and Flux that were read. None when it isn't
    /// among them (it may live in another cluster, or the superpower is off, or the account can't see it).
    fn manager_state(&self, ctx: &str, by: &Manager, now: i64) -> Option<(GitOps, Option<Go>)> {
        match (by.tool.as_str(), by.kind.as_str()) {
            ("Argo CD", _) => {
                let a = self.op_all(ctx, argo::APPS).iter().find(|a| name_of(a) == by.name && (by.ns.is_empty() || ns_of(a) == by.ns))?;
                Some((argo_state(a, now), self.custom_go(ctx, argo::APPS, a)))
            }
            ("Flux", kind @ ("Kustomization" | "HelmRelease")) => {
                let key = if kind == "Kustomization" { flux::KS } else { flux::HR };
                let o = self.op_all(ctx, key).iter().find(|k| name_of(k) == by.name && ns_of(k) == by.ns)?;
                Some((flux_state(kind, o), self.custom_go(ctx, key, o)))
            }
            _ => None,
        }
    }

    fn release_lines(&self) -> Vec<Line> {
        let now = kube::now_secs();
        let mut out = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            let crevs = match self.answer(&format!("crevs|{c}")) {
                Some(Ok(v)) => crevs_from(v),
                _ => Crevs::new(),
            };
            let sets = self.refs(c, Kind::ReplicaSets, "").unwrap_or_default();
            for kind in KINDS {
                for o in self.refs(c, kind, "").unwrap_or_default().into_iter().filter(|o| self.ns_ok(ns_of(o))) {
                    let ps = workload::pod_spec(kind, o);
                    let uid = o["metadata"]["uid"].as_str().unwrap_or("");
                    let (at, before) = if kind == Kind::Deployments {
                        let revs: Vec<(String, Rev)> = sets
                            .iter()
                            .filter(|r| r["metadata"]["ownerReferences"].as_array().into_iter().flatten().any(|x| x["uid"].as_str() == Some(uid)))
                            .map(|r| (name_of(r).to_string(), Rev { rev: r["metadata"]["annotations"]["deployment.kubernetes.io/revision"].as_str().and_then(|x| x.parse().ok()).unwrap_or(0), at: pod::time_of(&r["metadata"]["creationTimestamp"]), images: images_of(&r["spec"]["template"]["spec"]) }))
                            .collect();
                        rolled_out(o, &revs, o["metadata"]["annotations"]["deployment.kubernetes.io/revision"].as_str())
                    } else {
                        let revs = crevs.get(&(ns_of(o).to_string(), uid.to_string())).cloned().unwrap_or_default();
                        rolled_out(o, &revs, o["status"]["updateRevision"].as_str())
                    };
                    let by = manager(o);
                    let mut commits = own_commits(o, ps);
                    commits.extend(self.applied_commit(c, &by));
                    let gitops = self.manager_state(c, &by, now);
                    out.push(Line { ctx: c.clone(), kind, ns: ns_of(o).into(), name: name_of(o).into(), roll: roll_of(kind, o), at, images: images_of(ps), before, by, gitops, commits });
                }
            }
        }
        // What's stuck, then what's rolling out, then the newest.
        let rank = |r: &Roll| match r {
            Roll::Stuck(_) => 0,
            Roll::Rolling => 1,
            Roll::Paused => 2,
            Roll::Done => 3,
        };
        out.sort_by(|a, b| rank(&a.roll).cmp(&rank(&b.roll)).then(b.at.cmp(&a.at)).then((&a.ns, &a.name).cmp(&(&b.ns, &b.name))));
        out
    }

    pub(super) fn releases_view(&mut self, ui: &mut Ui) {
        if self.power_off("releases") {
            self.header(ui, false, None, false);
            said(ui, "Releases is switched off in Settings > Superpowers.", TEXT_SUBTLE());
            return;
        }
        self.header(ui, true, Some("Releases".into()), true);
        ui.add_space(8.0);
        let now = kube::now_secs();
        let lines = self.release_lines();
        let shown: Vec<String> = self.active.iter().filter(|c| self.ctx_shown(c)).cloned().collect();
        let multi = self.active.len() > 1;
        let mut notes = vec![];
        let mut gone: Vec<String> = shown.iter().flat_map(|c| KINDS.iter().chain([&Kind::ReplicaSets]).filter_map(|k| self.missing(c, *k).map(|m| if multi { format!("{} ({m})", ctx_label(c)) } else { m }))).collect();
        gone.dedup();
        if !gone.is_empty() {
            notes.push(format!("Not all could be read, so not every workload is here: {}.", gone.join("; ")));
        }
        for c in &shown {
            if let Some(Err(e)) = self.answer(&format!("crevs|{c}")) {
                let why = if is_refusal(e) { "your account can't see them".to_string() } else { truncate(e, 160) };
                notes.push(format!("{}Controller revisions couldn't be read ({why}): when stateful sets and daemon sets rolled out isn't known.", if multi { format!("{}: ", ctx_label(c)) } else { String::new() }));
            }
            if self.some_namespaces(c) {
                notes.push(format!("{}Only some namespaces are read; workloads in others aren't here.", if multi { format!("{}: ", ctx_label(c)) } else { String::new() }));
            }
        }
        let (stuck, rolling) = (lines.iter().filter(|l| matches!(l.roll, Roll::Stuck(_))).count(), lines.iter().filter(|l| l.roll == Roll::Rolling).count());
        let today = lines.iter().filter(|l| l.at.is_some_and(|t| now - t < 86_400)).count();
        let newest = lines.iter().filter_map(|l| l.at).max();
        let (tone, head) = if stuck > 0 {
            (Tone::Danger, format!("{} stopped", many(stuck as i64, "rollout")))
        } else if rolling > 0 {
            (Tone::Info, format!("{} rolling out now", many(rolling as i64, "workload")))
        } else if lines.is_empty() {
            (Tone::Muted, if gone.is_empty() { "No workloads here".to_string() } else { "No workloads could be read".to_string() })
        } else {
            (Tone::Success, format!("{} rolled out{}", many(lines.len() as i64, "workload"), newest.map(|t| format!(", the newest {}", ago(now, Some(t)))).unwrap_or_default()))
        };
        let count = |t: &str| lines.iter().filter(|l| l.by.tool == t).count().to_string();
        let others = lines.iter().filter(|l| !matches!(l.by.tool.as_str(), "" | "Flux" | "Argo CD" | "Helm")).count();
        let mut facts = vec![Fact::new("Workloads", lines.len().to_string()), Fact::new("Rolled out today", today.to_string()), Fact::new("Flux", count("Flux")), Fact::new("Argo CD", count("Argo CD")), Fact::new("Helm", count("Helm"))];
        if others > 0 {
            facts.push(Fact::new("Operators", others.to_string()));
        }
        facts.push(Fact::new("With a commit", lines.iter().filter(|l| !l.commits.is_empty()).count().to_string()));
        // The Argo CD apps and Flux objects that manage them and aren't well: one line each, however many workloads.
        let mut looks: Vec<Look> = vec![];
        let mut mine: Vec<Vec<String>> = vec![];
        let mut seen: HashMap<String, usize> = HashMap::new();
        for l in &lines {
            let Some((g, go)) = l.gitops.as_ref().filter(|(g, _)| g.needs_look()) else { continue };
            let key = format!("{}|{}|{}|{}|{}", l.ctx, l.by.tool, l.by.kind, l.by.ns, l.by.name);
            if let Some(i) = seen.get(&key) {
                mine[*i].push(format!("{}/{}", l.ns, l.name));
                continue;
            }
            seen.insert(key, looks.len());
            mine.push(vec![format!("{}/{}", l.ns, l.name)]);
            let name = if multi { format!("{} · {}", ctx_label(&l.ctx), l.by.words()) } else { l.by.words() };
            let why = g.cause.clone().unwrap_or_else(|| argo::cause(g.tone, g.word.clone(), "It is not as Git says.", "", "Open it: its page says what differs."));
            looks.push(Look { tone: g.tone, name, state: g.word.clone(), cause: why, tip: String::new(), go: go.clone() });
        }
        for (k, names) in looks.iter_mut().zip(&mine) {
            k.tip = format!("Manages {} here: {}", many(names.len() as i64, "workload"), some_names(names));
        }
        looks_worst(&mut looks);
        if !looks.is_empty() {
            facts.push(Fact::new("GitOps to look at", looks.len().to_string()));
        }
        let mut go: Option<Go> = None;
        self.page_scroll().id_salt("releases").show(ui, |ui| {
            face::show(ui, &Face { tone, head, sub: "the image each workload runs, when it rolled out, what manages it and its commit, the newest first".into(), notes, pills: vec![], facts }, Side::None);
            ui.add_space(10.0);
            self.bad_switch(ui);
            let items: Vec<Item> = lines
                .iter()
                .map(|l| {
                    let (mut t, when) = match &l.roll {
                        Roll::Stuck(_) => (Tone::Danger, "stopped".to_string()),
                        Roll::Rolling => (Tone::Info, "rolling out".to_string()),
                        Roll::Paused => (Tone::Muted, "paused".to_string()),
                        Roll::Done => (Tone::Success, if l.at.is_some() { ago(now, l.at) } else { "not known".into() }),
                    };
                    // A rollout that is done is still a row to look at when what manages it isn't well.
                    if let Some((g, _)) = l.gitops.as_ref().filter(|(g, _)| g.needs_look()) {
                        if t == Tone::Success || t == Tone::Muted {
                            t = g.tone;
                        }
                    }
                    let by_words = match &l.gitops {
                        Some((g, _)) => format!("{} · {}", l.by.words(), g.word.to_lowercase()),
                        None => l.by.words(),
                    };
                    let imgs: Vec<String> = l.images.iter().map(|i| short_image(i)).collect();
                    let img = match imgs.as_slice() {
                        [] => "-".to_string(),
                        [one] => one.clone(),
                        [one, rest @ ..] => format!("{one} +{}", rest.len()),
                    };
                    // A commit with an address first, then one of the code before one of the configuration.
                    let pick = l.commits.iter().find(|c| c.url.is_some()).or(l.commits.first());
                    let commit = pick.map(|c| c.sha.chars().take(7).collect::<String>()).unwrap_or_else(|| "-".into());
                    let full = if multi { format!("{} · {}/{}", ctx_label(&l.ctx), l.ns, l.name) } else { format!("{}/{}", l.ns, l.name) };
                    let mut tip = vec![format!("{} {full}", l.kind.singular())];
                    match &l.roll {
                        Roll::Stuck(m) => tip.push(format!("The rollout stopped: {}", truncate(m, 300))),
                        Roll::Rolling => tip.push("Rolling out now.".into()),
                        Roll::Paused => tip.push("Its rollout is paused.".into()),
                        Roll::Done => {}
                    }
                    if let Some(t) = l.at {
                        tip.push(format!("This revision since {}, {}", ago(now, Some(t)), pod::when(t)));
                    }
                    tip.extend(l.images.iter().map(|i| format!("Image {i}")));
                    if let Some(b) = l.before.as_ref().filter(|b| **b != l.images) {
                        tip.push(format!("Before: {}", b.iter().map(|i| short_image(i)).collect::<Vec<_>>().join(", ")));
                    }
                    tip.push(format!("Managed by {}", by_words));
                    if let Some(c) = l.gitops.as_ref().and_then(|(g, _)| g.cause.as_ref()).filter(|c| matches!(c.tone, Tone::Danger | Tone::Warning)) {
                        tip.push(format!("{}. {}", c.title, c.why));
                        if !c.todo.is_empty() {
                            tip.push(format!("What to do: {}", c.todo));
                        }
                    }
                    for c in &l.commits {
                        tip.push(format!("Commit {} from {}{}", c.sha, c.from, if c.url.is_some() { "" } else { " (where its repository is isn't said)" }));
                    }
                    if pick.and_then(|c| c.url.as_ref()).is_some() {
                        tip.push("Click the commit to open it in the browser.".into());
                    }
                    Item::new(t, vec![full, when, img, by_words, commit]).tip(tip.join("\n")).go(Some(obj(&l.ctx, l.kind, &l.ns, &l.name))).link(4, pick.and_then(|c| c.url.clone()))
                })
                .collect();
            go = look_card(ui, "GitOps to look at", "what manages these workloads isn't well: why, and what to do", &looks, 5).or(go.take());
            let mut day: Vec<&Line> = lines.iter().filter(|l| l.at.is_some_and(|t| now - t < 86_400)).collect();
            day.sort_by(|a, b| b.at.cmp(&a.at));
            let changed: Vec<Item> = day
                .iter()
                .map(|l| {
                    let what = image_changes(l.before.as_deref(), &l.images);
                    let full = if multi { format!("{} · {}/{}", ctx_label(&l.ctx), l.ns, l.name) } else { format!("{}/{}", l.ns, l.name) };
                    let by = match &l.gitops {
                        Some((g, _)) => format!("{} · {}", l.by.words(), g.word.to_lowercase()),
                        None => l.by.words(),
                    };
                    let t = match &l.roll {
                        Roll::Stuck(_) => Tone::Danger,
                        Roll::Rolling => Tone::Info,
                        _ => Tone::Success,
                    };
                    Item::new(t, vec![full, ago(now, l.at), what.join("; "), by]).tip(format!("{} since {}\n{}", l.kind.singular(), l.at.map(pod::when).unwrap_or_default(), what.join("\n"))).go(Some(obj(&l.ctx, l.kind, &l.ns, &l.name)))
                })
                .collect();
            let changed = self.op_filter(changed);
            go = table(ui, &format!("Changed in the last day ({})", changed.len()), "the image tags before and after, the newest first", &[("Workload", 0.28), ("Rolled out", 0.12), ("What changed", 0.36), ("Managed by", 0.24)], &changed, 12, "Nothing rolled out in the last day.").or(go.take());
            ui.add_space(12.0);
            let items = self.op_filter(items);
            let none = if gone.is_empty() { "None.".to_string() } else { format!("None that could be read: {}.", gone.join("; ")) };
            go = table(ui, &format!("Workloads ({})", items.len()), "what's stopped or rolling out first, then the newest", &[("Workload", 0.27), ("Rolled out", 0.13), ("Image", 0.23), ("Managed by", 0.25), ("Commit", 0.12)], &items, 400, &none).or(go.take());
            said(ui, "A commit is taken from an image tag, a change cause, OCI labels put on the workload as annotations, or what Argo CD or Flux applied. Its link opens only when clicked; nothing is asked to check that it exists.", TEXT_PLACEHOLDER());
            ui.add_space(20.0);
        });
        if let Some(g) = go {
            self.go_to(g);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn who_manages_it() {
        let w = |labels: Value, ann: Value| manager(&json!({"metadata": {"namespace": "shop", "name": "web", "labels": labels, "annotations": ann}}));
        let f = w(json!({"kustomize.toolkit.fluxcd.io/name": "apps", "kustomize.toolkit.fluxcd.io/namespace": "flux-system", "app.kubernetes.io/managed-by": "Helm"}), json!({}));
        assert_eq!((f.tool.as_str(), f.kind.as_str(), f.name.as_str(), f.ns.as_str()), ("Flux", "Kustomization", "apps", "flux-system"));
        let h = w(json!({"helm.toolkit.fluxcd.io/name": "web", "helm.toolkit.fluxcd.io/namespace": "shop"}), json!({"meta.helm.sh/release-name": "web"}));
        assert_eq!(h.words(), "Flux HelmRelease web");
        assert_eq!(w(json!({}), json!({"argocd.argoproj.io/tracking-id": "shop:apps/Deployment:shop/web"})).words(), "Argo CD app shop");
        let a = w(json!({}), json!({"argocd.argoproj.io/tracking-id": "team_shop:apps/Deployment:shop/web"}));
        assert_eq!((a.name.as_str(), a.ns.as_str()), ("shop", "team"));
        assert_eq!(w(json!({"argocd.argoproj.io/instance": "shop"}), json!({})).words(), "Argo CD app shop");
        assert_eq!(w(json!({"app.kubernetes.io/managed-by": "Helm"}), json!({"meta.helm.sh/release-name": "web", "meta.helm.sh/release-namespace": "shop"})).words(), "Helm release web");
        assert_eq!(w(json!({"app.kubernetes.io/managed-by": "Helm", "app.kubernetes.io/instance": "web"}), json!({})).words(), "Helm release web");
        let op = manager(&json!({"metadata": {"name": "pg-1", "ownerReferences": [{"kind": "Cluster", "name": "pg", "controller": true}]}}));
        assert_eq!(op.words(), "Cluster pg");
        assert_eq!(w(json!({}), json!({})).words(), "none found");
    }

    #[test]
    fn images_and_commits() {
        assert_eq!(tag_of("registry.example.com:5000/shop/web:1.4.2"), Some("1.4.2"));
        assert_eq!(tag_of("registry.example.com:5000/shop/web"), None);
        assert_eq!(tag_of("web:sha-1a2b3c4@sha256:abcd"), Some("sha-1a2b3c4"));
        assert_eq!(short_image("example.com/shop/web@sha256:0123456789abcdef0123"), "web@0123456789ab");
        assert_eq!(short_image("example.com/shop/web:1.4"), "web:1.4");
        assert_eq!(commit_in("1a2b3c4d").as_deref(), Some("1a2b3c4d"));
        assert_eq!(commit_in("sha-1a2b3c4").as_deref(), Some("1a2b3c4"));
        assert_eq!(commit_in("main-9f8e7d6c5b"), Some("9f8e7d6c5b".into()));
        assert_eq!(commit_in("20261201"), None, "a date");
        assert_eq!(commit_in("1.4.2"), None);
        assert_eq!(commit_in("deadbeef"), None, "no digit");
        assert_eq!(commit_in("ABCDEF12"), None, "Git writes them small");
        assert_eq!(commit_in("kubectl set image deploy/web web=example.com/web:0a1b2c3d4e").as_deref(), Some("0a1b2c3d4e"));
    }

    #[test]
    fn commit_addresses() {
        let sha = "0a1b2c3d4e5f60718293a4b5c6d7e8f901234567";
        assert_eq!(commit_url("https://github.com/example/shop.git", sha).unwrap(), format!("https://github.com/example/shop/commit/{sha}"));
        assert_eq!(commit_url("git@github.com:example/shop.git", sha).unwrap(), format!("https://github.com/example/shop/commit/{sha}"));
        assert_eq!(commit_url("ssh://git@gitlab.example.com:2222/team/shop.git", sha).unwrap(), format!("https://gitlab.example.com/team/shop/-/commit/{sha}"));
        assert_eq!(commit_url("https://bitbucket.org/example/shop", "1a2b3c4").unwrap(), "https://bitbucket.org/example/shop/commits/1a2b3c4");
        assert_eq!(commit_url("https://git.example.com/shop.git", sha), None, "a host whose addresses aren't known");
        assert_eq!(commit_url("https://github.com/example/shop", "1.4.2"), None);
        assert_eq!(commit_url("https://github.com/../x", sha), None);
        assert_eq!(commit_url("https://github.com/example/shop?x=1", sha), None);
        assert_eq!(commit_url("shop", sha), None);
    }

    #[test]
    fn commits_found() {
        let o = json!({"metadata": {"annotations": {"kubernetes.io/change-cause": "release 1a2b3c4d", "org.opencontainers.image.source": "https://github.com/example/web"}},
            "spec": {"template": {"metadata": {"annotations": {"org.opencontainers.image.revision": "0a1b2c3d4e5f60718293a4b5c6d7e8f901234567"}}}}});
        let ps = json!({"containers": [{"name": "web", "image": "example.com/web:sha-1a2b3c4d"}, {"name": "proxy", "image": "example.com/proxy:1.25"}]});
        let c = own_commits(&o, &ps);
        assert_eq!(c.len(), 2, "{c:?}");
        assert_eq!(c[0].from, "annotation org.opencontainers.image.revision");
        assert!(c[0].url.as_deref().unwrap().starts_with("https://github.com/example/web/commit/0a1b"));
        assert_eq!((c[1].sha.as_str(), c[1].from.as_str()), ("1a2b3c4d", "its change cause"));
        let plain = own_commits(&json!({}), &json!({"containers": [{"name": "web", "image": "example.com/web:9f8e7d6"}]}));
        assert_eq!((plain[0].from.as_str(), plain[0].url.clone()), ("the tag of web", None));
        assert!(own_commits(&json!({}), &json!({"containers": [{"name": "web", "image": "example.com/web:1.4"}]})).is_empty());
        let g = gitops_commit("x", "main@sha1:0a1b2c3d4e5f60718293a4b5c6d7e8f901234567", "https://github.com/example/fleet").unwrap();
        assert!(g.url.unwrap().ends_with("/commit/0a1b2c3d4e5f60718293a4b5c6d7e8f901234567"));
        assert!(gitops_commit("x", "1.2.3@sha256:0a1b", "").is_none());
    }

    #[test]
    fn rollouts() {
        let d = |spec: Value, st: Value| json!({"metadata": {"generation": 3}, "spec": spec, "status": st});
        assert_eq!(roll_of(Kind::Deployments, &d(json!({"replicas": 2}), json!({"observedGeneration": 3, "replicas": 2, "updatedReplicas": 2}))), Roll::Done);
        assert_eq!(roll_of(Kind::Deployments, &d(json!({"replicas": 2}), json!({"observedGeneration": 3, "replicas": 3, "updatedReplicas": 2}))), Roll::Rolling, "an old pod is left");
        assert_eq!(roll_of(Kind::Deployments, &d(json!({"replicas": 2}), json!({"observedGeneration": 2, "replicas": 2, "updatedReplicas": 2}))), Roll::Rolling, "not seen yet");
        assert_eq!(roll_of(Kind::Deployments, &d(json!({"paused": true}), json!({}))), Roll::Paused);
        let stuck = d(json!({}), json!({"conditions": [{"type": "Progressing", "status": "False", "reason": "ProgressDeadlineExceeded", "message": "web-2 has timed out progressing."}]}));
        assert_eq!(roll_of(Kind::Deployments, &stuck), Roll::Stuck("web-2 has timed out progressing.".into()));
        assert_eq!(roll_of(Kind::StatefulSets, &d(json!({"replicas": 2}), json!({"observedGeneration": 3, "currentRevision": "db-1", "updateRevision": "db-2", "updatedReplicas": 1}))), Roll::Rolling);
        assert!(matches!(roll_of(Kind::StatefulSets, &d(json!({"replicas": 2, "updateStrategy": {"type": "OnDelete"}}), json!({"observedGeneration": 3, "currentRevision": "db-1", "updateRevision": "db-2"}))), Roll::Stuck(_)));
        assert_eq!(roll_of(Kind::StatefulSets, &d(json!({"replicas": 2}), json!({"observedGeneration": 3, "currentRevision": "db-2", "updateRevision": "db-2", "updatedReplicas": 2}))), Roll::Done);
        assert_eq!(roll_of(Kind::DaemonSets, &d(json!({}), json!({"observedGeneration": 3, "desiredNumberScheduled": 3, "updatedNumberScheduled": 1}))), Roll::Rolling);
        assert_eq!(roll_of(Kind::DaemonSets, &d(json!({}), json!({"observedGeneration": 3, "desiredNumberScheduled": 3, "updatedNumberScheduled": 3}))), Roll::Done);
    }

    #[test]
    fn when_it_rolled_out() {
        let r = |n: &str, rev: i64, at: i64, img: &str| (n.to_string(), Rev { rev, at: Some(at), images: vec![img.into()] });
        let revs = vec![r("web-a", 1, 100, "web:1"), r("web-c", 3, 300, "web:3"), r("web-b", 2, 200, "web:2")];
        let o = json!({"metadata": {"generation": 4}});
        assert_eq!(rolled_out(&o, &revs, Some("3")), (Some(300), Some(vec!["web:2".to_string()])));
        assert_eq!(rolled_out(&o, &revs, Some("web-b")), (Some(200), Some(vec!["web:1".to_string()])), "by name, as a stateful set says");
        assert_eq!(rolled_out(&o, &revs, None), (Some(300), Some(vec!["web:2".to_string()])), "the newest");
        assert_eq!(rolled_out(&o, &[], None), (None, None));
        let made = json!({"metadata": {"generation": 1, "creationTimestamp": "2026-12-01T10:00:00Z"}});
        assert_eq!(rolled_out(&made, &[], None).0, pod::time_of(&json!("2026-12-01T10:00:00Z")));
        let l = crev_line("shop\tdb-7f9\tuid-1\t2\t2026-12-01T10:00:00Z\texample.com/db:15 example.com/exporter:1 ").unwrap();
        assert_eq!((l["rev"].as_i64(), l["images"].as_array().map(|a| a.len())), (Some(2), Some(2)));
        let m = crevs_from(&json!([l]));
        assert_eq!(m[&("shop".to_string(), "uid-1".to_string())][0].0, "db-7f9");
        assert!(crev_line("broken").is_none());
    }
}
