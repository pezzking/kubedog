//! Putting an open cluster aside from the sidebar's tick box, and taking it back: a cluster that is put aside keeps
//! its row (greyed), but nothing of it is read, watched or shown until it is ticked again. `active` holds only the
//! ticked clusters, so everything that walks the open clusters sees just those; `aside` holds the rest.

use super::*;

/// The open clusters, ticked and put aside, in the order of the kubeconfig list, so a row never jumps when it is
/// ticked or unticked. Names the list doesn't know come last, as they were.
pub(super) fn rows_in_order(known: &[String], ticked: &[String], aside: &[String]) -> Vec<String> {
    let mut all: Vec<String> = ticked.iter().chain(aside.iter()).cloned().collect();
    all.dedup();
    let place = |c: &String| known.iter().position(|k| k == c).unwrap_or(usize::MAX);
    all.sort_by_key(place);
    all
}

/// One ticked cluster is put aside only while another stays ticked.
pub(super) fn may_put_aside(ticked: usize) -> bool {
    ticked > 1
}

/// The clusters chosen on the start page, split into the ticked ones and the ones put aside (those named in
/// `wanted`). Never all of them aside: then none is.
pub(super) fn split_chosen(chosen: Vec<String>, wanted: &[String]) -> (Vec<String>, Vec<String>) {
    let aside: Vec<String> = chosen.iter().filter(|c| wanted.contains(c)).cloned().collect();
    if aside.len() >= chosen.len() {
        return (chosen, vec![]);
    }
    let ticked = chosen.into_iter().filter(|c| !aside.contains(c)).collect();
    (ticked, aside)
}

/// The cluster shown alone, after the ticked ones changed: it stays only while it is ticked and there is more
/// than one to tell apart.
pub(super) fn alone_after(alone: Option<String>, ticked: &[String]) -> Option<String> {
    alone.filter(|c| ticked.len() > 1 && ticked.contains(c))
}

impl KubedogApp {
    /// Every open cluster, ticked or put aside: one row each in the sidebar.
    pub(super) fn open_rows(&self) -> Vec<String> {
        let known: Vec<String> = self.contexts.iter().map(|c| c.name.clone()).collect();
        rows_in_order(&known, &self.active, &self.aside)
    }

    /// Whether the sidebar shows a row for each cluster (more than one is open, ticked or not).
    pub(super) fn has_rows(&self) -> bool {
        self.active.len() + self.aside.len() > 1
    }

    /// Whether a message about this list came from a cluster that is put aside: it is dropped, so nothing is
    /// kept or compared for a cluster that isn't in use.
    pub(super) fn key_is_aside(&self, key: &str) -> bool {
        key.split('|').nth(1).is_some_and(|c| self.aside.iter().any(|a| a == c))
    }

    /// Open clusters kept for the next start: all of them, and which are put aside. (Not in a picture.)
    pub(super) fn keep_open_set(&mut self) {
        self.prefs.contexts = self.open_rows();
        self.prefs.contexts_aside = self.aside.clone();
        self.save();
    }

    /// Tick (`on`) or untick a cluster. Unticked: its lists and watches stop and are dropped, and what was seen of
    /// it by the Incident Room and the Ai-health-agent goes; ticked: it is read like a cluster just opened.
    pub(super) fn tick_cluster(&mut self, ctx: &str, on: bool) {
        if on {
            if !self.aside.iter().any(|c| c == ctx) {
                return;
            }
            let all = self.open_rows();
            self.aside.retain(|c| c != ctx);
            self.active = all.into_iter().filter(|c| !self.aside.contains(c)).collect();
            self.switch_layout();
            self.keep_open_set();
            self.list_cache = None;
            self.refresh_current(true);
            return;
        }
        if !self.active.iter().any(|c| c == ctx) || !may_put_aside(self.active.len()) {
            return;
        }
        self.rancher.remove(ctx);
        self.active.retain(|c| c != ctx);
        self.aside.push(ctx.to_string());
        self.aside = rows_in_order(&self.contexts.iter().map(|c| c.name.clone()).collect::<Vec<_>>(), &[], &self.aside);
        // What was read stops and goes, as if the cluster weren't open.
        self.live.retain(|k, _| k.split('|').nth(1) != Some(ctx));
        self.live_front.retain(|k, _| k.split('|').nth(1) != Some(ctx));
        self.live_off.retain(|k, _| k.split('|').nth(1) != Some(ctx));
        self.lists.retain(|k, _| k.split('|').nth(1) != Some(ctx));
        self.helm.remove(&format!("helm|{ctx}"));
        // What the superpowers asked of it ("kind|cluster" or "kind|cluster|namespace"): asked again when it's back.
        self.powers.answers.retain(|k, _| !k.split('|').any(|p| p == ctx));
        self.powers.asked_at.retain(|k, _| !k.split('|').any(|p| p == ctx));
        self.metrics.remove(ctx);
        self.namespaces.remove(ctx);
        scope::forget(&self.scopes, ctx);
        self.incident.forget(ctx);
        self.companion_forget(ctx);
        self.companion_stop_chat(ctx);
        self.list_cache = None;
        // What was open or picked from it.
        if self.selected.as_ref().is_some_and(|s| s.ctx == ctx) {
            self.close_detail();
        }
        self.back.retain(|n| n.selected.as_ref().is_none_or(|s| s.ctx != ctx));
        self.forward.retain(|n| n.selected.as_ref().is_none_or(|s| s.ctx != ctx));
        if self.ns_ctx.as_deref() == Some(ctx) {
            self.ns_filter = None;
            self.ns_multi.clear();
        }
        self.ns_ctx = alone_after(self.ns_ctx.take(), &self.active);
        self.split_keep_clusters();
        self.switch_layout();
        self.keep_open_set();
        self.refresh_current(false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(l: &[&str]) -> Vec<String> {
        l.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn rows_keep_the_order_of_the_list_whatever_is_ticked() {
        let known = v(&["a", "b", "c", "d"]);
        assert_eq!(rows_in_order(&known, &v(&["a", "c"]), &v(&["b"])), v(&["a", "b", "c"]));
        assert_eq!(rows_in_order(&known, &v(&["c"]), &v(&["d", "a"])), v(&["a", "c", "d"]));
        // A name the list doesn't know comes last.
        assert_eq!(rows_in_order(&known, &v(&["x", "b"]), &v(&["a"])), v(&["a", "b", "x"]));
    }

    #[test]
    fn the_last_ticked_cluster_cannot_be_put_aside() {
        assert!(!may_put_aside(1));
        assert!(!may_put_aside(0));
        assert!(may_put_aside(2));
    }

    #[test]
    fn what_was_put_aside_comes_back_only_for_clusters_that_are_chosen_and_never_all_of_them() {
        let (t, a) = split_chosen(v(&["a", "b", "c"]), &v(&["b", "gone"]));
        assert_eq!((t, a), (v(&["a", "c"]), v(&["b"])));
        // All chosen would be aside: none is.
        let (t, a) = split_chosen(v(&["a", "b"]), &v(&["a", "b"]));
        assert_eq!((t, a), (v(&["a", "b"]), vec![]));
        // Nothing was put aside.
        let (t, a) = split_chosen(v(&["a", "b"]), &[]);
        assert_eq!((t, a), (v(&["a", "b"]), vec![]));
    }

    #[test]
    fn the_cluster_shown_alone_is_reset_when_it_is_unticked_or_only_one_is_left() {
        assert_eq!(alone_after(Some("a".into()), &v(&["a", "b"])), Some("a".into()));
        assert_eq!(alone_after(Some("c".into()), &v(&["a", "b"])), None);
        assert_eq!(alone_after(Some("a".into()), &v(&["a"])), None);
        assert_eq!(alone_after(None, &v(&["a", "b"])), None);
    }

    fn app(open: &[&str]) -> KubedogApp {
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        a.contexts = open.iter().map(|n| ContextInfo { name: n.to_string(), cluster: n.to_string(), user: "u".into(), namespace: "default".into(), server: "https://192.0.2.1:6443".into(), source: "test".into() }).collect();
        a.active = v(open);
        a
    }

    fn put_list(a: &mut KubedogApp, ctx: &str) {
        a.lists.insert(KubedogApp::list_key(ctx, Kind::Pods), ListState { fetched: Some(Instant::now()), ..Default::default() });
        a.namespaces.insert(ctx.into(), v(&["default"]));
    }

    #[test]
    fn unticking_drops_what_was_read_and_keeps_the_row_and_ticking_brings_it_back() {
        let mut a = app(&["a", "b", "c"]);
        for c in ["a", "b", "c"] {
            put_list(&mut a, c);
        }
        a.ns_ctx = Some("b".into());
        a.tick_cluster("b", false);
        assert_eq!(a.active, v(&["a", "c"]));
        assert_eq!(a.aside, v(&["b"]));
        assert_eq!(a.open_rows(), v(&["a", "b", "c"]));
        assert!(a.ns_ctx.is_none(), "the cluster shown alone was unticked: all ticked ones show");
        assert!(!a.lists.keys().any(|k| k.contains("|b|")) && a.namespaces.get("b").is_none());
        assert!(a.lists.keys().any(|k| k.contains("|a|")) && a.lists.keys().any(|k| k.contains("|c|")));
        assert_eq!(a.prefs.contexts, v(&["a", "b", "c"]));
        assert_eq!(a.prefs.contexts_aside, v(&["b"]));
        // Ticked again: in its place among the open ones.
        a.tick_cluster("b", true);
        assert_eq!(a.active, v(&["a", "b", "c"]));
        assert!(a.aside.is_empty() && a.prefs.contexts_aside.is_empty());
    }

    #[test]
    fn the_last_ticked_one_stays_and_another_cluster_shown_alone_stays_too() {
        let mut a = app(&["a", "b", "c"]);
        a.ns_ctx = Some("a".into());
        a.tick_cluster("c", false);
        assert_eq!(a.ns_ctx.as_deref(), Some("a"));
        a.tick_cluster("b", false);
        assert_eq!(a.active, v(&["a"]));
        // One ticked is left: shown alone means nothing now, and it can't be unticked.
        assert!(a.ns_ctx.is_none());
        a.tick_cluster("a", false);
        assert_eq!(a.active, v(&["a"]));
        assert_eq!(a.aside, v(&["b", "c"]));
        assert!(a.has_rows());
        // A cluster that isn't open or isn't aside changes nothing.
        a.tick_cluster("zzz", false);
        a.tick_cluster("zzz", true);
        a.tick_cluster("a", true);
        assert_eq!((a.active.len(), a.aside.len()), (1, 2));
    }

    #[test]
    fn an_answer_for_a_list_of_a_cluster_put_aside_is_dropped() {
        let mut a = app(&["a", "b"]);
        a.tick_cluster("b", false);
        assert!(a.key_is_aside(&KubedogApp::list_key("b", Kind::Pods)));
        assert!(!a.key_is_aside(&KubedogApp::list_key("a", Kind::Pods)));
        a.tick_cluster("b", true);
        assert!(!a.key_is_aside(&KubedogApp::list_key("b", Kind::Pods)));
    }

    #[test]
    fn what_the_incident_room_and_the_agent_saw_of_a_cluster_goes_when_it_is_put_aside() {
        let mut a = app(&["a", "b"]);
        a.incident.changes.push_back(incident::Change { at: 1, ctx: "b".into(), kind: Kind::Deployments, ns: "shop".into(), name: "web".into(), what: vec![("replicas".into(), "1".into(), "2".into())] });
        a.incident.changes.push_back(incident::Change { at: 2, ctx: "a".into(), kind: Kind::Deployments, ns: "shop".into(), name: "web".into(), what: vec![] });
        a.companion.started.insert("b".into());
        a.powers.answers.insert("kasten|b".into(), Some(Ok(serde_json::json!({}))));
        a.powers.answers.insert("kasten|a".into(), Some(Ok(serde_json::json!({}))));
        a.tick_cluster("b", false);
        assert_eq!(a.incident.changes.len(), 1);
        assert_eq!(a.incident.changes[0].ctx, "a");
        assert!(!a.companion.started.contains("b"));
        assert!(a.powers.answers.contains_key("kasten|a") && !a.powers.answers.contains_key("kasten|b"));
    }

    #[test]
    fn ticking_contexts_restores_the_matching_menu() {
        let mut a = app(&["shop","web"]);
        a.select_layout();
        a.switches_mut().insert("dex".into(), "off".into());
        a.tick_cluster("web", false);
        assert!(!a.power_off("dex"));
        a.favorites_mut().push(("Silo".into(), "S3 storage".into()));
        a.tick_cluster("web", true);
        assert!(a.power_off("dex") && a.favorites().is_empty());
        a.tick_cluster("web", false);
        assert_eq!(a.favorites()[0].0, "Silo");
    }

    #[test]
    fn opening_the_clusters_again_brings_back_which_were_put_aside() {
        let mut a = app(&["a", "b", "c"]);
        a.active.clear();
        a.connected = false;
        a.picker = ["a", "b", "c"].iter().map(|s| s.to_string()).collect();
        // The start page's Open: everything ticked.
        a.connect();
        assert_eq!((a.active.clone(), a.aside.clone()), (v(&["a", "b", "c"]), vec![]));
        // Last time b was put aside: it starts unticked, and the open set is kept whole.
        a.disconnect();
        assert_eq!(a.picker.len(), 3);
        a.connect_with(&v(&["b"]));
        assert_eq!((a.active.clone(), a.aside.clone()), (v(&["a", "c"]), v(&["b"])));
        // Going back to the start page keeps all three in the choice, so a click on Open brings all of them.
        a.disconnect();
        assert_eq!(a.picker.len(), 3);
        // A saved choice that would leave nothing in use opens everything.
        a.connect_with(&v(&["a", "b", "c"]));
        assert_eq!((a.active.len(), a.aside.len()), (3, 0));
    }
}
