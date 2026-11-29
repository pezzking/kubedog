//! What an account may read in a cluster, asked instead of tried: all namespaces or only the listed ones (or the context's own), and the things of the whole cluster (nodes, volumes). Kept a day.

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

/// The answers so far, per cluster. Kept across restarts for a day (in the settings of this computer), and until
/// the cluster is refreshed by hand, logged in to again or given other namespaces.
#[derive(Default)]
pub(super) struct Rights {
    clusters: Mutex<HashMap<String, Arc<Mutex<Asked>>>>,
    /// An answer came or went since the settings were last written.
    pub changed: std::sync::atomic::AtomicBool,
}

pub(super) type Known = Arc<Rights>;

/// One cluster's answers. Each cluster has its own, so one that doesn't answer keeps no other waiting.
#[derive(Default)]
pub(super) struct Asked {
    /// Per kind of thing (kubectl's name for it): whether the account may list it in the whole cluster.
    may: HashMap<String, bool>,
    /// When the first of these answers came (seconds).
    at: i64,
    /// When the cluster last gave no answer: it isn't asked again right away.
    silent: Option<Instant>,
}

/// How long a cluster that gave no answer is left alone.
const AGAIN: Duration = Duration::from_secs(30);
/// How long saved answers are believed: rights change, and someone given more should see more the next day at the latest.
const KEPT: i64 = 86400;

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
    // The list of clusters is held for a moment only; the cluster's own answers while it's asked, so it is asked
    // once however many of its reads start together.
    let one = one(known, ctx);
    let mut m = one.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(b) = m.may.get(resource) {
        return *b;
    }
    if m.silent.is_some_and(|t| t.elapsed() < AGAIN) {
        return true;
    }
    match said(&k.run(&check_args(ctx, resource))) {
        Some(b) => {
            if m.may.is_empty() {
                m.at = kube::now_secs();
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
    format!("Error from server (Forbidden): {resource} is forbidden: your account may not list it in the whole cluster (Kubedog asked the cluster about the right and didn't try)")
}

/// Asks what's needed to know where a cluster is read.
pub(super) fn of(k: &Kubectl, ctx: &str, known: &Known) -> Scope {
    let all = may_list(k, ctx, known, "pods");
    // Whoever may read nothing everywhere isn't asked about secrets.
    if all {
        Scope { all, secrets: may_list(k, ctx, known, "secrets"), namespaces: true }
    } else {
        Scope { all, secrets: false, namespaces: may_list(k, ctx, known, "namespaces") }
    }
}

/// The scope from answers that are there, without asking.
fn scope_from(may: &HashMap<String, bool>) -> Option<Scope> {
    let all = *may.get("pods")?;
    Some(if all { Scope { all, secrets: *may.get("secrets")?, namespaces: true } } else { Scope { all, secrets: false, namespaces: *may.get("namespaces")? } })
}

/// The answers as they're written in the settings. None while a cluster is being asked: written the next time.
pub(super) fn saved(known: &Known) -> Option<Value> {
    let clusters = known.clusters.try_lock().ok()?;
    let mut out = serde_json::Map::new();
    for (ctx, one) in clusters.iter() {
        let a = one.try_lock().ok()?;
        if !a.may.is_empty() {
            out.insert(ctx.clone(), serde_json::json!({"at": a.at, "may": a.may}));
        }
    }
    Some(Value::Object(out))
}

/// The answers read from the settings: those not older than a day.
pub(super) fn load(v: &Value, now: i64) -> Rights {
    let mut clusters = HashMap::new();
    for (ctx, x) in v.as_object().into_iter().flatten() {
        let at = x["at"].as_i64().unwrap_or(0);
        let may: HashMap<String, bool> = x["may"].as_object().into_iter().flatten().filter_map(|(k, b)| Some((k.clone(), b.as_bool()?))).collect();
        if now - at < KEPT && at <= now && !may.is_empty() {
            clusters.insert(ctx.clone(), Arc::new(Mutex::new(Asked { may, at, silent: None })));
        }
    }
    Rights { clusters: Mutex::new(clusters), changed: Default::default() }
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
        limit_for(of(k, ctx, &self.known), secrets, &self.own)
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
        of(k, ctx, &self.known).namespaces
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
        a.at = kube::now_secs();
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
        assert_eq!(of(&Kubectl::detect(), "shop", &k), Scope { all: false, secrets: false, namespaces: false });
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

    #[test]
    fn answers_are_kept_for_a_day() {
        let k = Known::default();
        knows(&k, "shop", &[("pods", true), ("secrets", false), ("nodes", true)]);
        let v = saved(&k).unwrap();
        let now = kube::now_secs();
        // Read again at the next start: nothing is asked for what's there.
        let again: Known = Arc::new(load(&v, now));
        assert_eq!(of(&Kubectl::detect(), "shop", &again), Scope { all: true, secrets: false, namespaces: true });
        assert!(may_list(&Kubectl::detect(), "shop", &again, "nodes"));
        // A day later they're asked anew, and so is what a broken file says.
        assert!(load(&v, now + KEPT).clusters.lock().unwrap().is_empty());
        assert!(load(&serde_json::json!({"shop": {"at": "x", "may": 3}, "web": {"at": now + 500, "may": {"pods": true}}}), now).clusters.lock().unwrap().is_empty());
        // A kind the cluster doesn't have counts as no.
        assert_eq!(said(&Err("Warning: the server doesn't have a resource type 'routes'".into())), Some(false));
        assert!(refusal("nodes").contains("orbidden"));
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
