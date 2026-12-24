//! A superpower page opened with a namespace picked that holds none of its things: the namespaces that do are
//! picked instead (one, a few, or all of them), and the earlier choice comes back on leaving.

use super::ops::ns_of;
use super::*;
use std::collections::BTreeMap;

/// More namespaces than this with things in them, and "All namespaces" is shown instead.
const FEW: usize = 4;

/// What the page keeps between frames (owned by this file).
#[derive(Default)]
pub(super) struct NsFind {
    /// A superpower page was just opened: (the page, the choice it was opened with). Looked at until its lists
    /// are read, or the choice is changed by hand.
    look: Option<(View, NsPick)>,
    /// A choice that was made here: (the page, the choice before, the one put in place).
    made: Option<(View, NsPick, NsPick)>,
}

/// The namespaces to show instead, when none of the picked ones has a thing and others do: those (most first),
/// or an empty list for all of them when there are many. `None`: keep the choice.
pub(super) fn instead(shown: usize, elsewhere: &BTreeMap<String, usize>) -> Option<Vec<String>> {
    if shown > 0 || elsewhere.is_empty() {
        return None;
    }
    if elsewhere.len() > FEW {
        return Some(vec![]);
    }
    let mut v: Vec<(&String, &usize)> = elsewhere.iter().collect();
    v.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    Some(v.into_iter().map(|x| x.0.clone()).collect())
}

/// The words for the short message: "Nothing of MetalLB in shop: showing metallb-system, where it is".
pub(super) fn words(page: &str, before: &[String], now: &[String]) -> String {
    let was = match before {
        [one] => one.clone(),
        l => format!("{} namespaces", l.len()),
    };
    match now {
        [] => format!("Nothing of {page} in {was}: showing all namespaces"),
        [one] => format!("Nothing of {page} in {was}: showing {one}, where it is"),
        l => format!("Nothing of {page} in {was}: showing {}, where it is", l.join(", ")),
    }
}

/// Whether a page is a superpower's (one that lists things by namespace).
fn superpower(v: View) -> bool {
    matches!(v, View::Op(_) | View::Postgres | View::Elastic | View::Pulsar | View::Silo | View::Vllm | View::Dex)
}

impl KubedogApp {
    fn ns_pick_now(&self) -> NsPick {
        NsPick { ns: self.ns_filter.clone(), multi: self.ns_multi.clone(), ctx: self.ns_ctx.clone() }
    }

    /// The namespaces picked, as a list.
    fn ns_picked(&self) -> Vec<String> {
        if !self.ns_multi.is_empty() { self.ns_multi.clone() } else { self.ns_filter.iter().cloned().collect() }
    }

    /// Where a superpower page's things are in the clusters shown: (how many in the picked namespaces, how many in
    /// each other namespace). `None` while something it needs isn't read yet, or when it has nothing by namespace.
    fn spread(&self, v: View) -> Option<(usize, BTreeMap<String, usize>)> {
        let ctxs: Vec<&String> = self.active.iter().filter(|c| self.ctx_shown(c)).collect();
        let mut nss: Vec<String> = vec![];
        // Which custom kinds there are, first: a kind not found yet may only not be read yet.
        for c in &ctxs {
            self.lists.get(&Self::list_key(c, Kind::CustomResourceDefinitions))?.fetched?;
        }
        let kinds = |keys: &[&str], nss: &mut Vec<String>| -> Option<()> {
            for key in keys {
                // Not in these clusters: nothing of it to count.
                let Some(k) = self.crd_index(key).and_then(|i| self.crds.get(i as usize)) else { continue };
                if !k.namespaced {
                    continue;
                }
                for c in &ctxs {
                    let l = self.lists.get(&Self::custom_list_key(c, k))?;
                    l.fetched?;
                    nss.extend(l.items.iter().map(|o| ns_of(o).to_string()));
                }
            }
            Some(())
        };
        match v {
            View::Op(i) => {
                let op = powers::OPS.get(i as usize)?;
                if !op.images.is_empty() {
                    for c in &ctxs {
                        let list = self.readable_list(c, Kind::Pods)?;
                        nss.extend(list.components(op.id).iter().map(|(i, _)| ns_of(&list.items[*i]).to_string()));
                    }
                }
                let keys: Vec<&str> = op.find.iter().chain(op.more).copied().collect();
                kinds(&keys, &mut nss)?;
            }
            View::Postgres => kinds(&[pg::CRD_CLUSTERS], &mut nss)?,
            View::Elastic => kinds(&[elastic::CRD], &mut nss)?,
            View::Pulsar | View::Silo | View::Vllm | View::Dex => {
                for c in &ctxs {
                    self.lists.get(&Self::list_key(c, Kind::Pods))?.fetched?;
                    if v == View::Pulsar {
                        nss.extend(self.pulsars(c).into_iter().map(|f| f.id.ns));
                    } else if v == View::Vllm {
                        nss.extend(self.vllms(c).into_iter().map(|f| f.id.ns));
                    } else if v == View::Dex {
                        nss.extend(self.dexes(c).into_iter().map(|f| f.id.ns));
                    } else {
                        let list = self.readable_list(c, Kind::Pods)?;
                        nss.extend(list.s3_pods().iter().map(|(i, _)| ns_of(&list.items[*i]).to_string()));
                    }
                }
            }
            _ => return None,
        }
        let mut shown = 0;
        let mut elsewhere: BTreeMap<String, usize> = BTreeMap::new();
        for n in nss.into_iter().filter(|n| !n.is_empty()) {
            if self.ns_ok(&n) {
                shown += 1;
            } else {
                *elsewhere.entry(n).or_default() += 1;
            }
        }
        Some((shown, elsewhere))
    }

    /// From `apply_nav`, before the page changes: a choice made here is put back on leaving its page (the Argo CD
    /// page keeps its own choice anyway), and a superpower page that's opened is looked at.
    pub(super) fn ns_find_nav(&mut self, from: View, to: View) {
        if from == to {
            return;
        }
        if let Some((v, before, after)) = self.ns_find.made.take() {
            if v == from && !is_argo(from) && self.ns_pick_now() == after {
                self.set_ns_pick(before);
            }
        }
        self.ns_find.look = None;
    }

    /// After `apply_nav`, with the new page's namespace choice in place.
    pub(super) fn ns_find_start(&mut self) {
        if superpower(self.view) && self.ns_any() && !self.power_off(powers::power_of(self.view).unwrap_or("")) {
            self.ns_find.look = Some((self.view, self.ns_pick_now()));
        }
    }

    /// Every frame: once the page's lists are read, the namespaces with its things are picked when the picked
    /// ones have none. Only once per visit, and not after the choice was changed by hand.
    pub(super) fn ns_find_tick(&mut self) {
        let Some((v, at)) = self.ns_find.look.clone() else { return };
        if v != self.view || self.ns_pick_now() != at || self.selected.is_some() {
            self.ns_find.look = None;
            return;
        }
        self.sync_crds();
        let Some((shown, elsewhere)) = self.spread(v) else { return };
        self.ns_find.look = None;
        let Some(set) = instead(shown, &elsewhere) else { return };
        let before = self.ns_picked();
        self.set_ns_choice(set.clone());
        self.ns_find.made = Some((v, at, self.ns_pick_now()));
        let name = match v {
            View::Op(i) => powers::OPS.get(i as usize).map(|o| o.label),
            v => powers::OWN.iter().find(|o| o.3 == v).map(|o| o.1),
        };
        let msg = words(name.unwrap_or("this page"), &before, &set);
        self.toast(msg, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(l: &[(&str, usize)]) -> BTreeMap<String, usize> {
        l.iter().map(|(n, c)| (n.to_string(), *c)).collect()
    }

    #[test]
    fn what_is_shown_instead() {
        assert_eq!(instead(2, &m(&[("metallb-system", 3)])), None, "something is there: nothing changes");
        assert_eq!(instead(0, &m(&[])), None, "nothing anywhere: nothing changes");
        assert_eq!(instead(0, &m(&[("metallb-system", 3)])), Some(vec!["metallb-system".to_string()]));
        assert_eq!(instead(0, &m(&[("b", 1), ("a", 1), ("c", 5)])), Some(vec!["c".to_string(), "a".into(), "b".into()]));
        assert_eq!(instead(0, &m(&[("a", 1), ("b", 1), ("c", 1), ("d", 1), ("e", 1)])), Some(vec![]), "many: all namespaces");
    }

    #[test]
    fn the_message() {
        let s = |l: &[&str]| l.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(words("MetalLB", &s(&["shop"]), &s(&["metallb-system"])), "Nothing of MetalLB in shop: showing metallb-system, where it is");
        assert_eq!(words("Kafka (Strimzi)", &s(&["a", "b"]), &s(&["kafka", "events"])), "Nothing of Kafka (Strimzi) in 2 namespaces: showing kafka, events, where it is");
        assert_eq!(words("Postgres Clusters", &s(&["shop"]), &[]), "Nothing of Postgres Clusters in shop: showing all namespaces");
    }

    #[test]
    fn leaving_puts_the_choice_back() {
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        let mlb = View::Op(powers::op_index("metallb").unwrap());
        let lab = NsPick { ns: Some("shop-lab".into()), multi: vec![], ctx: None };
        // Switched by itself, then left: back to shop-lab.
        a.ns_filter = Some("metallb-system".into());
        a.ns_find.made = Some((mlb, lab.clone(), a.ns_pick_now()));
        a.ns_find_nav(mlb, View::Resource(Kind::Pods));
        assert_eq!(a.ns_filter.as_deref(), Some("shop-lab"));
        // Changed by hand on the page afterwards: that choice stays.
        a.ns_filter = Some("other".into());
        a.ns_find.made = Some((mlb, lab, NsPick { ns: Some("metallb-system".into()), multi: vec![], ctx: None }));
        a.ns_find_nav(mlb, View::Resource(Kind::Pods));
        assert_eq!(a.ns_filter.as_deref(), Some("other"));
        assert!(a.ns_find.made.is_none());
    }
}
