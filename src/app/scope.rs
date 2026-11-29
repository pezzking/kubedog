//! Which namespaces a cluster is read in: asked once per cluster whether the account may read all of them; if not, only the ones listed for the cluster, or its context's own.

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

/// The answers so far, per cluster. Kept for as long as Kubedog runs, or until the cluster's data is forgotten.
pub(super) type Known = Arc<Mutex<HashMap<String, Arc<Mutex<Asked>>>>>;

/// One cluster's answer. Each cluster has its own, so one that doesn't answer keeps no other waiting.
#[derive(Default)]
pub(super) struct Asked {
    scope: Option<Scope>,
    /// When the cluster last gave no answer: it isn't asked again right away.
    silent: Option<Instant>,
}

/// How long a cluster that gave no answer is left alone.
const AGAIN: Duration = Duration::from_secs(30);

/// Takes a cluster's answer out, so it's asked again (another login, other namespaces listed).
pub(super) fn forget(known: &Known, ctx: &str) {
    known.lock().unwrap_or_else(|e| e.into_inner()).remove(ctx);
}

/// The question itself. It asks the cluster about a right; it lists nothing and nothing is refused.
pub(super) fn check_args(ctx: &str, resource: &str) -> Vec<String> {
    // Always for the whole cluster: without it the question is about the context's namespace only.
    ["--context", ctx, "auth", "can-i", "list", resource, "--all-namespaces", "--request-timeout=15s"].iter().map(|s| s.to_string()).collect()
}

/// kubectl's answer: yes, no, or not known (no connection, a login that ended). Only a plain "no" counts as no:
/// kubectl prints it and ends with an error that has no text of its own.
pub(super) fn said(answer: &Result<String, String>) -> Option<bool> {
    match answer {
        Ok(t) if t.trim() == "no" => Some(false),
        Ok(_) => Some(true),
        // "exit status: 1" (or "exit code: 1" on Windows) and nothing else.
        Err(e) if e.trim() == "no" || (e.starts_with("kubectl exited with") && e.trim_end().ends_with(": 1")) => Some(false),
        Err(_) => None,
    }
}

/// Asks, or gives the answer there already is. An answer that isn't known isn't kept and counts as "may":
/// the reads then go as before and say themselves what was refused.
pub(super) fn of(k: &Kubectl, ctx: &str, known: &Known) -> Scope {
    let may = Scope { all: true, secrets: true, namespaces: true };
    // The list of clusters is held for a moment only; the cluster's own answer while it's asked, so it is asked
    // once however many of its reads start together.
    let one = known.lock().unwrap_or_else(|e| e.into_inner()).entry(ctx.to_string()).or_default().clone();
    let mut m = one.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = m.scope {
        return s;
    }
    if m.silent.is_some_and(|t| t.elapsed() < AGAIN) {
        return may;
    }
    let ask = |resource: &str| said(&k.run(&check_args(ctx, resource)));
    let all = ask("pods");
    // Whoever may read nothing everywhere isn't asked the rest.
    let (secrets, namespaces) = if all == Some(false) { (Some(false), ask("namespaces")) } else { (ask("secrets"), Some(true)) };
    let s = Scope { all: all.unwrap_or(may.all), secrets: secrets.unwrap_or(may.secrets), namespaces: namespaces.unwrap_or(may.namespaces) };
    if all.is_some() && secrets.is_some() && namespaces.is_some() {
        m.scope = Some(s);
    } else {
        m.silent = Some(Instant::now());
    }
    s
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
        let names = expand_namespaces(k, ctx, &patterns, seen)?;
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
    pub(super) fn reach(&self, ctx: &str) -> Reach {
        Reach { set: self.prefs.ctx_namespaces.get(ctx).cloned(), own: self.default_ns(ctx), known: self.scopes.clone() }
    }

    /// The answer for a cluster, when there is one. Never waits: a read that's asking right now holds it.
    pub(super) fn scope(&self, ctx: &str) -> Option<Scope> {
        let one = self.scopes.try_lock().ok()?.get(ctx)?.clone();
        let s = one.try_lock().ok()?.scope;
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
        assert_eq!(check_args("shop", "namespaces"), ["--context", "shop", "auth", "can-i", "list", "namespaces", "--all-namespaces", "--request-timeout=15s"]);
    }

    #[test]
    fn a_cluster_that_doesnt_answer_holds_no_other() {
        let k = Known::default();
        let dead = k.lock().unwrap().entry("dead".to_string()).or_default().clone();
        // Someone is asking the dead cluster: its answer is held.
        let held = dead.lock().unwrap();
        // Another cluster's answer can be put in and read meanwhile, and the window's side never waits.
        k.lock().unwrap().entry("shop".to_string()).or_default().lock().unwrap().scope = Some(Scope { all: false, secrets: false, namespaces: false });
        assert!(k.try_lock().is_ok() && dead.try_lock().is_err());
        assert_eq!(of(&Kubectl::detect(), "shop", &k), Scope { all: false, secrets: false, namespaces: false });
        drop(held);
        // No answer a moment ago: not asked again, and read as before.
        dead.lock().unwrap().silent = Some(Instant::now());
        assert_eq!(of(&Kubectl::detect(), "dead", &k), Scope { all: true, secrets: true, namespaces: true });
        forget(&k, "shop");
        assert!(!k.lock().unwrap().contains_key("shop"));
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
        assert!(k.lock().unwrap().is_empty());
    }
}
