//! Releases: how the Argo CD app or the Flux object that manages a workload is doing (synced, out of sync, failing,
//! suspended) with what to do about it, and what changed in a rollout (the image tags before and after). Decided here,
//! apart from drawing; read from the objects Kubedog reads anyway.

use super::*;
use crate::app::argo::{cause, explain, Cause};

/// How the thing that manages a workload is.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct GitOps {
    pub tone: Tone,
    /// "Synced", "Out of sync", "Failed", "Suspended"...
    pub word: String,
    /// Why, when it isn't well, and what to do.
    pub cause: Option<Cause>,
}

impl GitOps {
    pub fn needs_look(&self) -> bool {
        matches!(self.tone, Tone::Danger | Tone::Warning)
    }
}

/// An Argo CD app: its own words for how it is, and the first thing wrong with it in plain words.
pub(super) fn argo_state(app: &Value, now: i64) -> GitOps {
    let (tone, word, _) = argo::app_state(app);
    let why = argo::causes(app, None, now).into_iter().find(|c| matches!(c.tone, Tone::Danger | Tone::Warning));
    GitOps { tone, word, cause: why }
}

/// A Flux Kustomization or HelmRelease.
pub(super) fn flux_state(kind: &str, o: &Value) -> GitOps {
    let n = flux::node_of(kind, o);
    let said = n.why.clone();
    let (tone, cause) = match n.st {
        flux::St::Ready => (Tone::Success, None),
        flux::St::Working => (Tone::Info, None),
        flux::St::Unknown => (Tone::Muted, None),
        flux::St::Suspended => (Tone::Warning, Some(cause(Tone::Warning, "Flux isn't applying it", format!("This {kind} is suspended: changes in Git are not applied, and what runs may drift from Git."), "", "Resume it when it should follow Git again (flux resume)."))),
        flux::St::Waiting => (Tone::Warning, Some(cause(Tone::Warning, "Waiting for what it depends on", format!("This {kind} waits for another object (its source or something it depends on) to be ready first."), &said, "Open the chain on the Flux page: the first object that stopped is the one to fix."))),
        flux::St::Failed => (
            Tone::Danger,
            Some(match explain(&said) {
                Some((t, w, d)) => cause(Tone::Danger, t, w, &said, d),
                None => cause(Tone::Danger, "Flux couldn't apply it", format!("Flux tried this {kind} and stopped; it tries again by itself when something changes."), &said, "Open it: its conditions say what Flux ran into."),
            }),
        ),
    };
    GitOps { tone, word: n.st.word().to_string(), cause }
}

/// An image without its tag or digest: "example.com/shop/web".
fn image_name(i: &str) -> &str {
    let i = i.split('@').next().unwrap_or(i);
    match i.rsplit_once(':') {
        Some((n, t)) if !t.contains('/') => n,
        _ => i,
    }
}

/// What tells one version of an image from another: its tag, or the start of its digest, or "latest".
fn image_version(i: &str) -> String {
    match tag_of(i) {
        Some(t) => t.to_string(),
        None => match i.split_once('@') {
            Some((_, d)) => format!("@{}", d.trim_start_matches("sha256:").chars().take(12).collect::<String>()),
            None => "latest".to_string(),
        },
    }
}

/// What changed between the images of the revision before and now, in words: "web 1.4.1 → 1.4.2".
pub(super) fn image_changes(before: Option<&[String]>, now: &[String]) -> Vec<String> {
    let Some(before) = before else {
        return vec!["the revision before it isn't kept".into()];
    };
    let short = |i: &str| image_name(i).rsplit('/').next().unwrap_or("").to_string();
    let mut out = vec![];
    for n in now {
        match before.iter().find(|b| image_name(b) == image_name(n)) {
            Some(b) if image_version(b) != image_version(n) => out.push(format!("{} {} → {}", short(n), image_version(b), image_version(n))),
            Some(_) => {}
            None => out.push(format!("{} added ({})", short(n), image_version(n))),
        }
    }
    for b in before.iter().filter(|b| !now.iter().any(|n| image_name(n) == image_name(b))) {
        out.push(format!("{} removed", short(b)));
    }
    if out.is_empty() {
        out.push("same images: its settings changed".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: i64 = 1_800_000_000;

    #[test]
    fn an_argo_app_in_words() {
        let app = json!({"metadata": {"name": "shop"}, "spec": {}, "status": {"sync": {"status": "Synced"}, "health": {"status": "Healthy"}}});
        let g = argo_state(&app, NOW);
        assert_eq!((g.tone, g.word.as_str(), g.cause.is_none()), (Tone::Success, "Synced", true));
        let off = json!({"metadata": {"name": "shop"}, "spec": {}, "status": {"sync": {"status": "OutOfSync"}, "health": {"status": "Healthy"}, "resources": [{"kind": "Deployment", "name": "web", "status": "OutOfSync"}]}});
        let g = argo_state(&off, NOW);
        assert_eq!((g.tone, g.word.as_str()), (Tone::Warning, "Out of sync"));
        assert!(g.needs_look() && g.cause.is_some(), "{g:?}");
        let bad = json!({"metadata": {"name": "shop"}, "spec": {}, "status": {"sync": {"status": "OutOfSync"}, "health": {"status": "Degraded"}, "conditions": [{"type": "ComparisonError", "message": "rpc error: code = Unknown desc = authentication required"}]}});
        let g = argo_state(&bad, NOW);
        assert_eq!((g.tone, g.word.as_str()), (Tone::Danger, "Degraded"));
        assert!(g.cause.unwrap().todo.len() > 10);
    }

    fn ks(ready: &str, reason: &str, message: &str, suspend: bool) -> Value {
        json!({"metadata": {"name": "apps", "namespace": "flux-system"}, "spec": {"suspend": suspend, "sourceRef": {"kind": "GitRepository", "name": "fleet"}}, "status": {"conditions": [{"type": "Ready", "status": ready, "reason": reason, "message": message}]}})
    }

    #[test]
    fn a_flux_object_in_words() {
        let g = flux_state("Kustomization", &ks("True", "ReconciliationSucceeded", "Applied revision main@sha1:0a1b2c3d", false));
        assert_eq!((g.tone, g.word.as_str(), g.cause.is_none()), (Tone::Success, "Ready", true));
        let g = flux_state("Kustomization", &ks("False", "BuildFailed", "kustomize build failed: accumulating resources: no such file", false));
        assert_eq!((g.tone, g.word.as_str()), (Tone::Danger, "Failed"));
        assert!(g.cause.as_ref().unwrap().said.contains("kustomize build failed"));
        assert!(g.needs_look());
        let g = flux_state("HelmRelease", &ks("False", "DependencyNotReady", "dependency 'flux-system/infra' is not ready", false));
        assert_eq!((g.tone, g.cause.unwrap().title.as_str()), (Tone::Warning, "Waiting for what it depends on"));
        let g = flux_state("Kustomization", &ks("True", "", "", true));
        assert_eq!((g.tone, g.word.as_str(), g.cause.unwrap().title.as_str()), (Tone::Warning, "Suspended", "Flux isn't applying it"));
        let g = flux_state("Kustomization", &ks("Unknown", "Progressing", "Reconciliation in progress", false));
        assert_eq!((g.tone, g.needs_look()), (Tone::Info, false));
    }

    #[test]
    fn what_changed_in_a_rollout() {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(image_changes(Some(&v(&["example.com/shop/web:1.4.1"])), &v(&["example.com/shop/web:1.4.2"])), vec!["web 1.4.1 → 1.4.2"]);
        assert_eq!(image_changes(Some(&v(&["example.com/shop/web:1.4.1", "example.com/proxy:2"])), &v(&["example.com/shop/web:1.4.2", "example.com/proxy:2"])), vec!["web 1.4.1 → 1.4.2"]);
        assert_eq!(image_changes(Some(&v(&["web:1"])), &v(&["web:1", "sidecar:3"])), vec!["sidecar added (3)"]);
        assert_eq!(image_changes(Some(&v(&["web:1", "sidecar:3"])), &v(&["web:1"])), vec!["sidecar removed"]);
        assert_eq!(image_changes(Some(&v(&["web:1"])), &v(&["web:1"])), vec!["same images: its settings changed"]);
        assert_eq!(image_changes(None, &v(&["web:1"])), vec!["the revision before it isn't kept"]);
        assert_eq!(image_changes(Some(&v(&["registry.example.com:5000/web"])), &v(&["registry.example.com:5000/web@sha256:0123456789abcdef"])), vec!["web latest → @0123456789ab"], "a registry with a port is not a tag");
        assert_eq!(image_name("registry.example.com:5000/shop/web:1.4"), "registry.example.com:5000/shop/web");
    }
}
