//! What an account may read in a cluster, asked instead of tried: all namespaces or only the listed ones (or the context's own), and the things of the whole cluster (nodes, volumes). Kept until the kubeconfig says something else about the cluster.

use super::*;
use std::sync::{Arc, Mutex};

/// What the account may list across the whole cluster.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Scope {
    /// Pods in all namespaces: stands for "may read all namespaces".
    pub all: bool,
    /// Secrets in all namespaces. The usual "view" role may read everything everywhere but these.
    pub secrets: bool,
    /// The namespaces themselves.
    pub namespaces: bool,
}

/// The answers so far, per cluster. Kept across restarts (in the settings of this computer) for as long as the
/// kubeconfig says the same about the cluster, and until it's refreshed by hand, logged in to again or given other
/// namespaces.
#[derive(Default)]
pub(super) struct Rights {
    clusters: Mutex<HashMap<String, Arc<Mutex<Asked>>>>,
    /// Per cluster, the mark of what the kubeconfig says about it now (`mark`).
    marks: Mutex<HashMap<String, String>>,
    /// An answer came or went since the settings were last written.
    pub changed: std::sync::atomic::AtomicBool,
}

pub(super) type Known = Arc<Rights>;

/// One cluster's answers. Each cluster has its own, so one that doesn't answer keeps no other waiting.
#[derive(Default)]
pub(super) struct Asked {
    /// Per kind of thing (kubectl's name for it): whether the account may list it in the whole cluster.
    may: HashMap<String, bool>,
    /// The mark of the kubeconfig's entry these answers were given for.
    mark: String,
    /// When the cluster last gave no answer: it isn't asked again right away.
    silent: Option<Instant>,
    /// One per question that's being asked, so each is asked once however many reads start together, and a slow
    /// question keeps no other waiting.
    asking: HashMap<String, Arc<Mutex<()>>>,
}

/// The way the saved answers are written; answers saved another way are asked again.
const SAVED_V: u64 = 2;

/// How long a cluster that gave no answer is left alone.
const AGAIN: Duration = Duration::from_secs(30);

/// A mark of what the kubeconfig says about a cluster: where it is and who logs in. Another address or another
/// user is another account, so its answers are asked anew. No password, token or key goes into it.
pub(super) fn mark(c: &kube::ContextInfo) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (&c.cluster, &c.server, &c.user).hash(&mut h);
    format!("{:016x}", h.finish())
}

/// What the kubeconfig says now: answers given for something else, or for a cluster that's gone, are dropped.
pub(super) fn checked(known: &Known, contexts: &[kube::ContextInfo]) {
    let now: HashMap<String, String> = contexts.iter().map(|c| (c.name.clone(), mark(c))).collect();
    let mut clusters = known.clusters.lock().unwrap_or_else(|e| e.into_inner());
    let before = clusters.len();
    // One that's being asked right now is left: its answers get the new mark's check the next time.
    clusters.retain(|ctx, one| one.try_lock().map(|a| !a.asking.is_empty() || now.get(ctx) == Some(&a.mark)).unwrap_or(true));
    if clusters.len() != before {
        changed(known);
    }
    *known.marks.lock().unwrap_or_else(|e| e.into_inner()) = now;
}

fn one(known: &Known, ctx: &str) -> Arc<Mutex<Asked>> {
    known.clusters.lock().unwrap_or_else(|e| e.into_inner()).entry(ctx.to_string()).or_default().clone()
}

fn changed(known: &Known) {
    known.changed.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Takes a cluster's answers out, so it's asked again (a refresh by hand, another login, other namespaces listed).
pub(super) fn forget(known: &Known, ctx: &str) {
    if known.clusters.lock().unwrap_or_else(|e| e.into_inner()).remove(ctx).is_some() {
        changed(known);
    }
}

/// The question itself. It asks the cluster about a right; it lists nothing and nothing is refused.
pub(super) fn check_args(ctx: &str, resource: &str) -> Vec<String> {
    // "kind@namespace" asks about one namespace. Otherwise always the whole cluster: without saying so the question
    // would be about the context's namespace only.
    let (what, place) = match resource.split_once('@') {
        Some((r, ns)) => (r, vec!["-n", ns]),
        None => (resource, vec!["--all-namespaces"]),
    };
    ["--context", ctx, "auth", "can-i", "list", what].iter().chain(place.iter()).chain(["--request-timeout=15s"].iter()).map(|s| s.to_string()).collect()
}

/// kubectl's answer: yes, no, or not known (no connection, a login that ended). Only a plain "no" counts as no:
/// kubectl prints it and ends with an error that has no text of its own. A kind the cluster doesn't have is a no too.
pub(super) fn said(answer: &Result<String, String>) -> Option<bool> {
    match answer {
        Ok(t) if t.trim() == "no" => Some(false),
        Ok(_) => Some(true),
        // "exit status: 1" (or "exit code: 1" on Windows) and nothing else.
        Err(e) if e.trim() == "no" || (e.starts_with("kubectl exited with") && e.trim_end().ends_with(": 1")) => Some(false),
        Err(e) if e.contains("doesn't have a resource type") => Some(false),
        Err(_) => None,
    }
}

/// Whether the account may list this kind of thing in the whole cluster: asks, or gives the answer there already
/// is. An answer that isn't known isn't kept and counts as "may": the read then goes as before and says itself what
/// was refused.
pub(super) fn may_list(k: &Kubectl, ctx: &str, known: &Known, resource: &str) -> bool {
    may_list_how(k, ctx, known, resource, live::direct_for(k, ctx))
}

/// What the smallest read of a list says about the right: it came, it was refused in the cluster's own plain
/// words, or (None) nothing can be said from it and kubectl is asked the question.
pub(super) fn probed(answer: &Result<String, String>) -> Option<Option<bool>> {
    match answer {
        Ok(_) => Some(Some(true)),
        Err(e) if e.contains("is forbidden") => Some(Some(false)),
        // A cluster or kubectl that doesn't know this path.
        Err(e) if live::try_other(e) => None,
        // No connection, a login that ended: not known.
        Err(_) => Some(None),
    }
}

/// `direct`: asked with the smallest read of the list by its path where the kind has one, which kubectl answers
/// without first asking the cluster for all it offers. Never for secrets.
pub(super) fn may_list_how(k: &Kubectl, ctx: &str, known: &Known, resource: &str, direct: bool) -> bool {
    // The cluster's answers are held for a moment only, never while it's asked: a question kubectl is slow with
    // (it first asks the cluster for all it offers) keeps no other read waiting.
    let one = one(known, ctx);
    let wait = {
        let mut m = one.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(b) = m.may.get(resource) {
            return *b;
        }
        if m.silent.is_some_and(|t| t.elapsed() < AGAIN) {
            return true;
        }
        m.asking.entry(resource.to_string()).or_default().clone()
    };
    let _mine = wait.lock().unwrap_or_else(|e| e.into_inner());
    // Answered while this one waited for the same question, or the cluster gave no answer to it.
    {
        let m = one.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(b) = m.may.get(resource) {
            return *b;
        }
        if m.silent.is_some_and(|t| t.elapsed() < AGAIN) {
            return true;
        }
    }
    let probe = if direct { live::probe_args(ctx, resource).and_then(|a| probed(&k.run(&a))) } else { None };
    let answer = probe.unwrap_or_else(|| said(&k.run(&check_args(ctx, resource))));
    let mut m = one.lock().unwrap_or_else(|e| e.into_inner());
    m.asking.remove(resource);
    match answer {
        Some(b) => {
            if m.may.is_empty() {
                m.mark = known.marks.lock().unwrap_or_else(|e| e.into_inner()).get(ctx).cloned().unwrap_or_default();
            }
            m.may.insert(resource.to_string(), b);
            changed(known);
            b
        }
        None => {
            m.silent = Some(Instant::now());
            true
        }
    }
}

/// What a read gets instead of trying, when the account may not list this kind in the whole cluster. Worded as the
/// cluster's own refusal, so every page says what it says for one.
pub(super) fn refusal(resource: &str) -> String {
    format!("Error from server (Forbidden): {resource} is forbidden: your account may not list it in the whole cluster (Kubedog asked the cluster about the right and didn't try; Refresh asks again)")
}

/// Asks what's needed to know where a cluster is read.
/// Secrets are asked about only for a read of secrets (`secrets`): that question can't go by a path, and no
/// other page should wait for it.
pub(super) fn of(k: &Kubectl, ctx: &str, known: &Known, secrets: bool) -> Scope {
    let all = may_list(k, ctx, known, "pods");
    // Whoever may read nothing everywhere isn't asked about secrets.
    if all {
        Scope { all, secrets: !secrets || may_list(k, ctx, known, "secrets"), namespaces: true }
    } else {
        Scope { all, secrets: false, namespaces: may_list(k, ctx, known, "namespaces") }
    }
}

/// The scope from answers that are there, without asking.
fn scope_from(may: &HashMap<String, bool>) -> Option<Scope> {
    let all = *may.get("pods")?;
    // Secrets not asked about yet: nothing is held back as far as is known.
    Some(if all { Scope { all, secrets: may.get("secrets").copied().unwrap_or(true), namespaces: true } } else { Scope { all, secrets: false, namespaces: *may.get("namespaces")? } })
}

/// In words, what these answers say the account may not read; empty when nothing is held back. Only what Kubedog
/// has pages for: a kind of some operator that the cluster doesn't even have would only confuse.
pub(super) fn restricted(may: &HashMap<String, bool>) -> Vec<String> {
    let no = |k: &str| may.get(k) == Some(&false);
    let mut out = vec![];
    if no("pods") {
        out.push("all namespaces".to_string());
    } else if no("secrets") {
        out.push("secrets in all namespaces".to_string());
    }
    if no("namespaces") {
        out.push("the list of namespaces".to_string());
    }
    let mut kinds: Vec<String> = GROUPS.iter().flat_map(|g| g.1.iter()).filter(|k| !k.namespaced() && **k != Kind::Namespaces && no(k.resource())).map(|k| match k.label().to_lowercase().as_str() {
        "crds" => "custom resource definitions".to_string(),
        "persistent volume" => "persistent volumes".to_string(),
        l => l.to_string(),
    }).collect();
    kinds.sort();
    kinds.dedup();
    out.extend(kinds);
    if no("nodes.metrics.k8s.io") {
        out.push("node usage".to_string());
    }
    let mut spaces: Vec<&str> = may.iter().filter(|(k, b)| !**b && k.starts_with("secrets@")).filter_map(|(k, _)| k.split_once('@').map(|x| x.1)).collect();
    spaces.sort();
    out.extend(spaces.into_iter().map(|n| format!("secrets in {n}")));
    out
}

/// What the account may not read in this cluster, as far as it was asked. Nothing is asked here.
pub(super) fn restricted_in(known: &Known, ctx: &str) -> Vec<String> {
    known.clusters.try_lock().ok().and_then(|m| m.get(ctx).cloned()).and_then(|one| one.try_lock().ok().map(|a| restricted(&a.may))).unwrap_or_default()
}

/// The answers as they're written in the settings. None while a cluster is being asked: written the next time.
pub(super) fn saved(known: &Known) -> Option<Value> {
    let clusters = known.clusters.try_lock().ok()?;
    let mut out = serde_json::Map::new();
    for (ctx, one) in clusters.iter() {
        let a = one.try_lock().ok()?;
        if !a.may.is_empty() {
            out.insert(ctx.clone(), serde_json::json!({"v": SAVED_V, "of": a.mark, "may": a.may}));
        }
    }
    Some(Value::Object(out))
}

/// The answers read from the settings. `checked` then drops those the kubeconfig no longer fits.
pub(super) fn load(v: &Value) -> Rights {
    let mut clusters = HashMap::new();
    for (ctx, x) in v.as_object().into_iter().flatten() {
        // Answers kept by 0.16.0 may be wrong (asked of a proxy instead of the cluster): those are asked again.
        if x["v"].as_u64() != Some(SAVED_V) {
            continue;
        }
        let mark = x["of"].as_str().unwrap_or("").to_string();
        let may: HashMap<String, bool> = x["may"].as_object().into_iter().flatten().filter_map(|(k, b)| Some((k.clone(), b.as_bool()?))).collect();
        if !mark.is_empty() && !may.is_empty() {
            clusters.insert(ctx.clone(), Arc::new(Mutex::new(Asked { may, mark, silent: None, asking: Default::default() })));
        }
    }
    Rights { clusters: Mutex::new(clusters), marks: Default::default(), changed: Default::default() }
}

/// What a read needs to decide where it reads; made on the window's side, used by the thread that reads.
#[derive(Clone)]
pub(super) struct Reach {
    /// The namespaces listed for the cluster in its settings.
    pub set: Option<Vec<String>>,
    /// The namespace of the cluster's context.
    pub own: String,
    pub known: Known,
}

impl Reach {
    /// The namespaces to read in, as names or patterns; None for the whole cluster.
    pub(super) fn limit(&self, k: &Kubectl, ctx: &str, secrets: bool) -> Option<Vec<String>> {
        if let Some(l) = &self.set {
            return Some(l.clone());
        }
        limit_for(of(k, ctx, &self.known, secrets), secrets, &self.own)
    }

    /// kubectl's answers to one read, made where this cluster is read: one answer for the whole cluster, or one per
    /// namespace. `args` gets the namespace, or None for all of them. An error only when every read failed.
    pub(super) fn each(&self, k: &Kubectl, ctx: &str, secrets: bool, seen: &[String], args: impl Fn(Option<&str>) -> Vec<String>) -> Result<Vec<String>, String> {
        let Some(patterns) = self.limit(k, ctx, secrets) else { return k.run(&args(None)).map(|t| vec![t]) };
        let mut names = expand_namespaces(k, ctx, &patterns, seen)?;
        if secrets {
            names = self.secrets_in(k, ctx, names)?;
        }
        let (mut out, mut err) = (vec![], None);
        for n in &names {
            match k.run(&args(Some(n))) {
                Ok(t) => out.push(t),
                Err(e) => {
                    err.get_or_insert(e);
                }
            }
        }
        match err {
            Some(e) if out.is_empty() => Err(e),
            _ => Ok(out),
        }
    }

    /// Whether this kind of thing may be listed in the whole cluster (nodes, volumes, kinds of the cluster itself).
    pub(super) fn may_list(&self, k: &Kubectl, ctx: &str, resource: &str) -> bool {
        may_list(k, ctx, &self.known, resource)
    }

    /// Of these namespaces, the ones whose secrets the account may list; a refusal when there are none. So a
    /// namespace that may be read, but not its secrets, isn't asked for them.
    pub(super) fn secrets_in(&self, k: &Kubectl, ctx: &str, names: Vec<String>) -> Result<Vec<String>, String> {
        let may: Vec<String> = names.into_iter().filter(|n| self.may_list_in(k, ctx, "secrets", n)).collect();
        if may.is_empty() { Err(refusal("secrets")) } else { Ok(may) }
    }

    /// Whether this kind of thing may be listed in one namespace.
    pub(super) fn may_list_in(&self, k: &Kubectl, ctx: &str, resource: &str, ns: &str) -> bool {
        may_list(k, ctx, &self.known, &format!("{resource}@{ns}"))
    }

    /// Whether the namespaces themselves may be listed. With namespaces listed in the settings and no * among them
    /// it isn't asked: the names are known.
    pub(super) fn may_list_namespaces(&self, k: &Kubectl, ctx: &str) -> bool {
        of(k, ctx, &self.known, false).namespaces
    }
}

/// The arguments of a `kubectl get` in one namespace or in all: `before` and `after` around where that is said.
pub(super) fn get_args(ctx: &str, what: &str, ns: Option<&str>, more: &[&str]) -> Vec<String> {
    let mut a: Vec<String> = ["--context", ctx, "get", what].iter().map(|s| s.to_string()).collect();
    match ns {
        Some(n) => a.extend(["-n".to_string(), n.to_string()]),
        None => a.push("--all-namespaces".into()),
    }
    a.extend(more.iter().map(|s| s.to_string()));
    a.push(format!("--request-timeout={}", kube::REQUEST_TIMEOUT));
    a
}

/// Nothing listed for the cluster: the whole of it when the account may, otherwise its context's namespace.
pub(super) fn limit_for(s: Scope, secrets: bool, own: &str) -> Option<Vec<String>> {
    (!s.all || (secrets && !s.secrets)).then(|| vec![own.to_string()])
}

impl KubedogApp {
    /// In a cluster's settings: what the account may not read there, as the cluster answered, and a button to ask
    /// again. Nothing at all when nothing is held back.
    pub(super) fn rights_status(&mut self, ui: &mut Ui, ctx: &str) {
        let Some(list) = self.scopes.clusters.try_lock().ok().and_then(|m| m.get(ctx).cloned()).and_then(|one| one.try_lock().ok().map(|a| restricted(&a.may))) else { return };
        if list.is_empty() {
            return;
        }
        let mut again = false;
        ui.horizontal_top(|ui| {
            left_cell(ui, [z(130.0), z(20.0)], egui::Label::new(RichText::new("Restricted").color(TEXT_SUBTLE())));
            ui.vertical(|ui| {
                ui.add(egui::Label::new(RichText::new(format!("Your account may not read: {}.", list.join(", "))).color(WARNING())).wrap());
                ui.add(egui::Label::new(RichText::new("The cluster said so when Kubedog asked, and Kubedog doesn't try these. It's remembered until the kubeconfig changes for this cluster.").size(z(11.5)).color(TEXT_PLACEHOLDER())).wrap());
                again = ui.small_button("Check again").on_hover_text("Forget this and ask the cluster again what your account may read").clicked();
            });
        });
        if again {
            forget(&self.scopes, ctx);
            if self.connected && self.active.iter().any(|c| c == ctx) {
                self.refresh_current(true);
                self.toast(format!("{}: asking again what your account may read", ctx_label(ctx)), false);
            } else {
                self.toast(format!("{}: asked again when it's opened", ctx_label(ctx)), false);
            }
        }
    }

    /// A refresh by hand: what the account may read is asked again.
    pub(super) fn rights_again(&mut self) {
        for c in self.active.clone() {
            forget(&self.scopes, &c);
        }
    }

    /// Writes new answers to the settings of this computer, so the next start needn't ask.
    pub(super) fn rights_keep(&mut self) {
        use std::sync::atomic::Ordering;
        if !self.scopes.changed.swap(false, Ordering::Relaxed) {
            return;
        }
        match saved(&self.scopes) {
            Some(v) => {
                self.prefs.rights = v;
                self.save();
            }
            // Being asked right now: next time.
            None => self.scopes.changed.store(true, Ordering::Relaxed),
        }
    }

    pub(super) fn reach(&self, ctx: &str) -> Reach {
        Reach { set: self.prefs.ctx_namespaces.get(ctx).cloned(), own: self.default_ns(ctx), known: self.scopes.clone() }
    }

    /// The answer for a cluster, when there is one. Never waits: a read that's asking right now holds it.
    pub(super) fn scope(&self, ctx: &str) -> Option<Scope> {
        let one = self.scopes.clusters.try_lock().ok()?.get(ctx)?.clone();
        let s = scope_from(&one.try_lock().ok()?.may);
        s
    }

    /// Kubedog reads only some namespaces of this cluster: they're listed in its settings, or the account may not
    /// read all. What's worked out from everything in a cluster (how full a node is) can't be trusted then.
    pub(super) fn some_namespaces(&self, ctx: &str) -> bool {
        self.prefs.ctx_namespaces.contains_key(ctx) || self.scope(ctx).is_some_and(|s| !s.all)
    }

    /// The namespaces every look-up of the AI is kept to, per cluster: those listed, and the context's own where the
    /// account may not read all.
    pub(super) fn limits(&self) -> HashMap<String, Vec<String>> {
        let mut m = self.prefs.ctx_namespaces.clone();
        for c in &self.active {
            if !m.contains_key(c) && self.scope(c).is_some_and(|s| !s.all) {
                m.insert(c.clone(), vec![self.default_ns(c)]);
            }
        }
        m
    }

    /// Whether `scope_note` has something to say for this cluster.
    pub(super) fn scope_noted(&self, ctx: &str, secrets: bool) -> bool {
        !self.prefs.ctx_namespaces.contains_key(ctx) && self.scope(ctx).is_some_and(|s| limit_for(s, secrets, "").is_some())
    }

    /// Nothing is listed for this cluster and the account may not read all namespaces: says what is read, with the
    /// box to list more. `secrets` for the page of secrets, where the right may be missing on its own.
    pub(super) fn scope_note(&mut self, ui: &mut Ui, ctx: &str, secrets: bool) {
        if !self.scope_noted(ctx, secrets) {
            return;
        }
        let Some(s) = self.scope(ctx) else { return };
        let (own, what) = (self.default_ns(ctx), if s.all { "secrets in all namespaces" } else { "all namespaces" });
        card(ui, |ui| {
            ui.label(RichText::new(format!("{}: your account may not read {what}", ctx_label(ctx))).color(WARNING()).strong());
            ui.add(egui::Label::new(RichText::new(format!("Kubedog reads only the namespace of this cluster's context here: {own}. List the namespaces you may read to see them too.")).color(TEXT_MUTED())).wrap());
            self.namespaces_field(ui, ctx, false);
        });
        ui.add_space(6.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_right_is_asked_by_the_smallest_read() {
        let raw = |p: &str| vec!["--context".to_string(), "shop".into(), "get".into(), "--raw".into(), p.into(), "--request-timeout=15s".into()];
        assert_eq!(live::probe_args("shop", "pods"), Some(raw("/api/v1/pods?limit=1")));
        assert_eq!(live::probe_args("shop", "pods@web"), Some(raw("/api/v1/namespaces/web/pods?limit=1")));
        assert_eq!(live::probe_args("shop", "nodes"), Some(raw("/api/v1/nodes?limit=1")));
        assert_eq!(live::probe_args("shop", "deployments.apps"), Some(raw("/apis/apps/v1/deployments?limit=1")));
        // A read of secrets would bring a value: that question stays kubectl's. So do kinds without a path.
        assert_eq!(live::probe_args("shop", "secrets"), None);
        assert_eq!(live::probe_args("shop", "secrets@web"), None);
        assert_eq!(live::probe_args("shop", "nodes.metrics.k8s.io"), Some(raw("/apis/metrics.k8s.io/v1beta1/nodes?limit=1")));
        assert_eq!(live::probe_args("shop", "routes.route.openshift.io"), None);
        assert_eq!(live::probe_args("shop", "pods@Not a name"), None);
        assert_eq!(probed(&Ok("{}".into())), Some(Some(true)));
        assert_eq!(probed(&Err("Error from server (Forbidden): pods is forbidden: User \"dev\" cannot list resource \"pods\" in API group \"\" at the cluster scope".into())), Some(Some(false)));
        // Not the cluster's plain refusal: not known, and never a no.
        assert_eq!(probed(&Err("Unable to connect to the server: dial tcp 192.0.2.1:6443: i/o timeout".into())), Some(None));
        assert_eq!(probed(&Err("error: You must be logged in to the server (Unauthorized)".into())), Some(None));
        assert_eq!(probed(&Err("Forbidden".into())), Some(None));
        // The path isn't known there: kubectl is asked the question as before.
        assert_eq!(probed(&Err("Error from server (NotFound): the server could not find the requested resource".into())), None);
    }

    /// The first rows of Pods come without one call by name: every such call makes kubectl first ask the cluster
    /// for all it offers, which takes seconds through some proxies. Here a call by name leaves a mark and fails.
    #[cfg(unix)]
    #[test]
    fn pods_are_read_without_a_call_by_name() {
        use std::os::unix::fs::PermissionsExt;
        let list = r#"{"kind":"PodList","apiVersion":"v1","metadata":{"resourceVersion":"5"},"items":[{"metadata":{"name":"web-1","namespace":"shop"}}]}"#;
        let no = r#"Error from server (Forbidden): pods is forbidden: User \"dev\" cannot list resource \"pods\" in API group \"\" at the cluster scope"#;
        for limited in [false, true] {
            let p = std::env::temp_dir().join(format!("kubedog-direct-{}-{limited}", std::process::id()));
            let mark = p.with_extension("named");
            let _ = std::fs::remove_file(&mark);
            let refused = if limited { format!("*'--raw /api/v1/pods'*|*'--raw /api/v1/namespaces?'*) echo \"{no}\" >&2; exit 1;;") } else { String::new() };
            std::fs::write(&p, format!("#!/bin/sh\ncase \"$*\" in {refused} *--raw*) echo '{list}';; *) echo \"$*\" >> '{}'; exit 1;; esac\n", mark.display())).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            let k = Kubectl { bin: Some(p.clone()), kubeconfig: None, helm: None, cnpg: None, wsl: None };
            let known: Known = Default::default();
            assert_eq!(may_list_how(&k, "shop", &known, "pods", true), !limited);
            let items = if limited {
                assert!(!may_list_how(&k, "shop", &known, "namespaces", true));
                assert_eq!(limit_for(scope_from(&one(&known, "shop").lock().unwrap().may).unwrap(), false, "shop"), Some(vec!["shop".to_string()]));
                get_in_namespaces_how(&k, "shop", Kind::Pods, &["shop".to_string()], true).unwrap().0
            } else {
                assert_eq!(scope_from(&one(&known, "shop").lock().unwrap().may).map(|s| (s.all, s.secrets)), Some((true, true)));
                live::read_direct(&k, "shop", Kind::Pods, None, true).unwrap().unwrap()
            };
            assert_eq!(items[0]["metadata"]["name"], "web-1");
            let named = std::fs::read_to_string(&mark).unwrap_or_default();
            assert_eq!(named, "", "asked by name");
            let _ = std::fs::remove_file(&p);
        }
    }

    /// A question kubectl is slow with (here: three seconds) keeps no other question of the cluster waiting.
    #[cfg(unix)]
    #[test]
    fn a_slow_question_holds_no_other() {
        use std::os::unix::fs::PermissionsExt;
        let p = std::env::temp_dir().join(format!("kubedog-slow-{}", std::process::id()));
        std::fs::write(&p, "#!/bin/sh\ncase \"$*\" in *--raw*) echo '{}';; *) sleep 3; echo yes;; esac\n").unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        let k = Kubectl { bin: Some(p.clone()), kubeconfig: None, helm: None, cnpg: None, wsl: None };
        let known: Known = Default::default();
        std::thread::scope(|sc| {
            let slow = sc.spawn(|| may_list_how(&k, "shop", &known, "routes.route.openshift.io", true));
            std::thread::sleep(Duration::from_millis(300));
            let began = Instant::now();
            assert!(may_list_how(&k, "shop", &known, "pods", true));
            assert!(began.elapsed() < Duration::from_secs(2), "waited for the slow one");
            assert!(slow.join().unwrap());
        });
        assert_eq!(one(&known, "shop").lock().unwrap().may.len(), 2);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn only_a_plain_no_is_no() {
        assert_eq!(said(&Ok("yes\n".into())), Some(true));
        assert_eq!(said(&Ok("no\n".into())), Some(false));
        // kubectl says "no" and ends with an error without text.
        assert_eq!(said(&Err("kubectl exited with exit status: 1".into())), Some(false));
        assert_eq!(said(&Err("kubectl exited with exit code: 1".into())), Some(false));
        // Ended some other way: not an answer.
        assert_eq!(said(&Err("kubectl exited with signal: 9 (SIGKILL)".into())), None);
        assert_eq!(said(&Err("kubectl exited with exit status: 137".into())), None);
        // Not known: no connection, a login that ended.
        assert_eq!(said(&Err("Unable to connect to the server: dial tcp 192.0.2.1:6443: i/o timeout".into())), None);
        assert_eq!(said(&Err("error: You must be logged in to the server (Unauthorized)".into())), None);
        // A stand-in kubectl that answers something else changes nothing.
        assert_eq!(said(&Ok("{\"items\":[]}".into())), Some(true));
    }

    #[test]
    fn the_question_lists_nothing() {
        assert_eq!(check_args("shop", "pods"), ["--context", "shop", "auth", "can-i", "list", "pods", "--all-namespaces", "--request-timeout=15s"]);
        assert_eq!(check_args("shop", "routes.route.openshift.io@web"), ["--context", "shop", "auth", "can-i", "list", "routes.route.openshift.io", "-n", "web", "--request-timeout=15s"]);
        assert_eq!(check_args("shop", "namespaces"), ["--context", "shop", "auth", "can-i", "list", "namespaces", "--all-namespaces", "--request-timeout=15s"]);
    }

    fn knows(known: &Known, ctx: &str, may: &[(&str, bool)]) {
        let one = one(known, ctx);
        let mut a = one.lock().unwrap();
        a.may = may.iter().map(|(k, b)| (k.to_string(), *b)).collect();
        a.mark = mark(&info(ctx, "dev"));
    }

    #[test]
    fn a_cluster_that_doesnt_answer_holds_no_other() {
        let k = Known::default();
        let dead = one(&k, "dead");
        // Someone is asking the dead cluster: its answers are held.
        let held = dead.lock().unwrap();
        // Another cluster's answers can be put in and read meanwhile, and the window's side never waits.
        knows(&k, "shop", &[("pods", false), ("namespaces", false), ("nodes", false)]);
        assert!(k.clusters.try_lock().is_ok() && dead.try_lock().is_err());
        assert_eq!(of(&Kubectl::detect(), "shop", &k, true), Scope { all: false, secrets: false, namespaces: false });
        assert!(!may_list(&Kubectl::detect(), "shop", &k, "nodes"));
        // While it's held nothing is written, and it's tried again later.
        assert!(saved(&k).is_none());
        drop(held);
        // No answer a moment ago: not asked again, and read as before.
        dead.lock().unwrap().silent = Some(Instant::now());
        assert!(may_list(&Kubectl::detect(), "dead", &k, "nodes"));
        forget(&k, "shop");
        assert!(!k.clusters.lock().unwrap().contains_key("shop") && k.changed.load(std::sync::atomic::Ordering::Relaxed));
    }

    fn info(name: &str, user: &str) -> kube::ContextInfo {
        kube::ContextInfo { name: name.into(), cluster: name.into(), user: user.into(), namespace: "web".into(), server: "https://192.0.2.10:6443".into(), source: String::new() }
    }

    #[test]
    fn answers_are_kept_while_the_kubeconfig_says_the_same() {
        let k = Known::default();
        knows(&k, "shop", &[("pods", true), ("secrets", false), ("nodes", true)]);
        knows(&k, "gone", &[("pods", true), ("secrets", true)]);
        let v = saved(&k).unwrap();
        // Read again at the next start, however much later: nothing is asked for what's there.
        let again: Known = Arc::new(load(&v));
        checked(&again, &[info("shop", "dev")]);
        assert_eq!(of(&Kubectl::detect(), "shop", &again, true), Scope { all: true, secrets: false, namespaces: true });
        assert!(may_list(&Kubectl::detect(), "shop", &again, "nodes"));
        // A cluster that's no longer in the kubeconfig is dropped, and that is written.
        assert!(!again.clusters.lock().unwrap().contains_key("gone") && again.changed.load(std::sync::atomic::Ordering::Relaxed));
        // Another namespace in the context changes nothing; another user or address is asked anew.
        let mut other = info("shop", "dev");
        other.namespace = "db".into();
        assert_eq!(mark(&other), mark(&info("shop", "dev")));
        checked(&again, &[other]);
        assert!(again.clusters.lock().unwrap().contains_key("shop"));
        checked(&again, &[info("shop", "admin")]);
        assert!(again.clusters.lock().unwrap().is_empty());
        let mut moved = info("shop", "dev");
        moved.server = "https://192.0.2.20:6443".into();
        assert_ne!(mark(&moved), mark(&info("shop", "dev")));
        // What a broken file says is asked anew.
        assert!(load(&serde_json::json!({"shop": {"of": 3, "may": 3}, "web": {"may": {"pods": true}}})).clusters.lock().unwrap().is_empty());
        // A kind the cluster doesn't have counts as no.
        assert_eq!(said(&Err("Warning: the server doesn't have a resource type 'routes'".into())), Some(false));
        assert!(refusal("nodes").contains("orbidden"));
    }

    #[test]
    fn what_is_held_back_in_words() {
        let m = |l: &[(&str, bool)]| -> HashMap<String, bool> { l.iter().map(|(k, b)| (k.to_string(), *b)).collect() };
        // Nothing held back: nothing to show.
        assert!(restricted(&m(&[("pods", true), ("secrets", true), ("nodes", true)])).is_empty());
        assert!(restricted(&m(&[])).is_empty());
        // All but secrets.
        assert_eq!(restricted(&m(&[("pods", true), ("secrets", false)])), ["secrets in all namespaces"]);
        // A limited account. A kind of an operator the cluster doesn't have isn't named.
        let l = restricted(&m(&[("pods", false), ("namespaces", false), ("nodes", false), ("persistentvolumes", false), ("routes.route.openshift.io@shop", false), ("secrets@db", false), ("secrets@shop", true)]));
        assert_eq!(l[..2], ["all namespaces", "the list of namespaces"]);
        assert!(l.contains(&"nodes".to_string()) && l.contains(&"persistent volumes".to_string()) && l.last().map(String::as_str) == Some("secrets in db"));
        assert!(!l.iter().any(|x| x.contains("route") || x.contains("shop")), "{l:?}");
    }

    #[test]
    fn a_read_in_one_namespace_or_all() {
        assert_eq!(get_args("shop", "secrets", None, &["-o", "json"])[..7], ["--context", "shop", "get", "secrets", "--all-namespaces", "-o", "json"]);
        let one = get_args("shop", "secrets", Some("web"), &["-o", "json"]);
        assert_eq!(one[..8], ["--context", "shop", "get", "secrets", "-n", "web", "-o", "json"]);
        assert!(!one.iter().any(|a| a == "--all-namespaces"));
    }

    #[test]
    fn where_a_cluster_is_read() {
        let (may, view, own) = (Scope { all: true, secrets: true, namespaces: true }, Scope { all: true, secrets: false, namespaces: true }, Scope { all: false, secrets: false, namespaces: false });
        // May read all: the whole cluster, secrets too.
        assert_eq!((limit_for(may, false, "shop"), limit_for(may, true, "shop")), (None, None));
        // All but secrets: secrets only in the context's namespace.
        assert_eq!((limit_for(view, false, "shop"), limit_for(view, true, "shop")), (None, Some(vec!["shop".to_string()])));
        // Not all: everything in the context's namespace only.
        assert_eq!((limit_for(own, false, "shop"), limit_for(own, true, "shop")), (Some(vec!["shop".to_string()]), Some(vec!["shop".to_string()])));
        // Namespaces listed in the settings go first, and nothing is asked for them.
        let k = Known::default();
        let r = Reach { set: Some(vec!["web".into(), "team-*".into()]), own: "shop".into(), known: k.clone() };
        assert_eq!(r.limit(&Kubectl::detect(), "shop", true), Some(vec!["web".to_string(), "team-*".to_string()]));
        assert!(k.clusters.lock().unwrap().is_empty());
    }
}
