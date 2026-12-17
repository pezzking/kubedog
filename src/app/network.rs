//! Network: one entry in the sidebar and one page, with tabs, for the Network Lab (Health), the Gateways page
//! (Ways in), MetalLB (Load balancer addresses) and Can A reach B. Each keeps its own page, its own code and its
//! own switch in Settings > Superpowers (`netlab`, `gateways`, `metallb`); they share only the entry and the tabs.

use super::incident::tab_strip;
use super::work::said;
use super::*;

pub(super) const NAME: &str = "Network";

/// The switches of the tabs, in the order of the tabs (Can A reach B is the Network Lab's, `netlab`).
pub(super) const SWITCHES: [&str; 3] = ["netlab", "gateways", "metallb"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Tab {
    Health,
    WaysIn,
    Addresses,
    Reach,
}

pub(super) const TABS: [Tab; 4] = [Tab::Health, Tab::WaysIn, Tab::Addresses, Tab::Reach];

impl Tab {
    pub(super) fn label(self) -> &'static str {
        match self {
            Tab::Health => "Health",
            Tab::WaysIn => "Ways in",
            Tab::Addresses => "Load balancer addresses",
            Tab::Reach => "Can A reach B",
        }
    }

    /// The superpower whose switch decides whether the tab is there.
    pub(super) fn power(self) -> &'static str {
        match self {
            Tab::Health | Tab::Reach => "netlab",
            Tab::WaysIn => "gateways",
            Tab::Addresses => "metallb",
        }
    }

    /// The page the tab is. Gateways and MetalLB keep their operator pages.
    pub(super) fn view(self) -> Option<View> {
        match self {
            Tab::Health => Some(View::NetLab),
            Tab::Reach => Some(View::NetReach),
            Tab::WaysIn => powers::op_index("gateways").map(View::Op),
            Tab::Addresses => powers::op_index("metallb").map(View::Op),
        }
    }
}

/// The tab a page is, when it is one of them: the old pages (`NetLab`, the operator pages of Gateways and MetalLB)
/// land on their tabs.
pub(super) fn tab_of(v: View) -> Option<Tab> {
    TABS.into_iter().find(|t| t.view() == Some(v))
}

pub(super) fn member(v: View) -> bool {
    tab_of(v).is_some()
}

/// Whether two pages are the same entry of the sidebar.
pub(super) fn same_entry(a: View, b: View) -> bool {
    a == b || (member(a) && member(b))
}

/// The pages of the sidebar and of search with the Network's in one entry: where the first of them was, opening the
/// first tab there is. None of them: nothing is added, so with every tab off or not found there is no entry.
pub(super) fn merge_pages(pages: Vec<(View, &'static str)>) -> Vec<(View, &'static str)> {
    let Some(at) = pages.iter().position(|p| member(p.0)) else { return pages };
    let entry = pages[at].0;
    let mut out = Vec::with_capacity(pages.len());
    for (i, p) in pages.into_iter().enumerate() {
        if i == at {
            out.push((entry, NAME));
        } else if !member(p.0) {
            out.push(p);
        }
    }
    out
}

/// Settings > Superpowers: the three switches together, where the Network Lab's was.
pub(super) fn group<T>(list: Vec<(&'static str, &'static str, T)>) -> Vec<(&'static str, &'static str, T)> {
    let Some(at) = list.iter().position(|l| l.0 == SWITCHES[0]) else { return list };
    let (mine, mut rest): (Vec<_>, Vec<_>) = list.into_iter().partition(|l| SWITCHES.contains(&l.0));
    let mut mine = mine;
    mine.sort_by_key(|l| SWITCHES.iter().position(|s| *s == l.0));
    let at = at.min(rest.len());
    rest.splice(at..at, mine);
    rest
}

/// What a switch is called in Settings, under the Network: the tab, then the superpower it was.
pub(super) fn switch_label(id: &str) -> Option<&'static str> {
    match id {
        "netlab" => Some("Health (Network Lab)"),
        "gateways" => Some("Ways in (Gateways)"),
        "metallb" => Some("Addresses (MetalLB)"),
        _ => None,
    }
}

impl KubedogApp {
    /// The tabs there are: the switch isn't Off, and what the tab shows is found (Auto) or asked for (On).
    pub(super) fn net_tabs(&self) -> Vec<Tab> {
        TABS.into_iter().filter(|t| self.power_shown(t.power())).collect()
    }

    /// Pages to find by name in search: the tabs, and the old names they were found by.
    pub(super) fn net_search_pages(&self) -> Vec<(View, String)> {
        let tabs = self.net_tabs();
        let mut v: Vec<(View, String)> = tabs.iter().filter_map(|t| Some((t.view()?, format!("{NAME} · {}", t.label())))).collect();
        for (old, t) in [("Network Lab", Tab::Health), ("Gateways", Tab::WaysIn), ("MetalLB", Tab::Addresses)] {
            if let (true, Some(view)) = (tabs.contains(&t), t.view()) {
                v.push((view, format!("{old} ({NAME} · {})", t.label())));
            }
        }
        v
    }

    /// The tabs at the top of each of the pages. The page you are on is always one of them.
    pub(super) fn net_strip(&mut self, ui: &mut Ui) {
        let here = tab_of(self.view);
        let tabs: Vec<Tab> = TABS.into_iter().filter(|t| Some(*t) == here || self.power_shown(t.power())).collect();
        let labels: Vec<&str> = tabs.iter().map(|t| t.label()).collect();
        let was = tabs.iter().position(|t| Some(*t) == here).unwrap_or(0);
        let mut at = was;
        ui.horizontal(|ui| tab_strip(ui, &labels, &mut at));
        if at != was {
            if let Some(v) = tabs[at].view() {
                self.set_view(v);
            }
        }
        ui.add_space(8.0);
    }

    /// Can A reach B: the Network Lab's tab of its own. The page is the one of the Incident Room too (`connection`).
    pub(super) fn net_reach_view(&mut self, ui: &mut Ui) {
        if self.power_off("netlab") {
            self.header(ui, false, None, false);
            said(ui, "Network Lab is switched off in Settings > Superpowers.", TEXT_SUBTLE());
            return;
        }
        self.header(ui, true, Some(NAME.into()), true);
        self.net_strip(ui);
        let mut go = None;
        self.page_scroll().id_salt("net-reach").show(ui, |ui| {
            go = self.connection(ui);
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

    fn gw() -> View {
        View::Op(powers::op_index("gateways").unwrap())
    }
    fn mlb() -> View {
        View::Op(powers::op_index("metallb").unwrap())
    }
    fn app() -> KubedogApp {
        KubedogApp::new(egui::Context::default(), Some("none".into()))
    }

    #[test]
    fn old_pages_are_tabs() {
        assert_eq!(tab_of(View::NetLab), Some(Tab::Health));
        assert_eq!(tab_of(View::NetReach), Some(Tab::Reach));
        assert_eq!(tab_of(gw()), Some(Tab::WaysIn));
        assert_eq!(tab_of(mlb()), Some(Tab::Addresses));
        assert_eq!(tab_of(View::Op(powers::op_index("kafka").unwrap())), None);
        assert_eq!(tab_of(View::Security), None);
        assert!(same_entry(gw(), View::NetReach) && !same_entry(gw(), View::Security));
    }

    #[test]
    fn old_names_land_on_their_tabs() {
        // Saved last page, favourites, KUBEDOG_SHOT_PAGE and search all go by these names.
        for (name, tab, power) in [("NetLab", Tab::Health, "netlab"), ("op:gateways", Tab::WaysIn, "gateways"), ("op:metallb", Tab::Addresses, "metallb"), ("NetReach", Tab::Reach, "netlab")] {
            let v = view_from_name(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(tab_of(v), Some(tab), "{name}");
            assert_eq!(view_from_name(&view_name(v)), Some(v), "{name}");
            assert_eq!(powers::power_of(v), Some(power), "{name}");
        }
    }

    #[test]
    fn one_entry_in_the_sidebar() {
        let page = |v: View| (v, "x");
        let all = vec![(View::Needs, "n"), page(View::NetLab), (View::Shells, "s"), page(gw()), (View::Hive, "h"), page(mlb())];
        let m = merge_pages(all);
        assert_eq!(m.iter().map(|p| p.1).collect::<Vec<_>>(), vec!["n", NAME, "s", "h"]);
        assert_eq!(m[1].0, View::NetLab);
        // The Network Lab off: the entry opens the first tab that is there.
        let m = merge_pages(vec![(View::Needs, "n"), page(gw()), page(mlb())]);
        assert_eq!(m, vec![(View::Needs, "n"), (gw(), NAME)]);
        // None left: no entry.
        let m = merge_pages(vec![(View::Needs, "n"), (View::Shells, "s")]);
        assert_eq!(m.len(), 2);
    }

    #[test]
    fn tabs_that_are_off_or_not_found_are_hidden() {
        let mut a = app();
        // Nothing probed: the Network Lab is always there, the others aren't found.
        assert_eq!(a.net_tabs(), vec![Tab::Health, Tab::Reach]);
        assert_eq!(a.power_pages().iter().filter(|p| p.1 == NAME).count(), 1);
        assert!(!a.power_pages().iter().any(|p| matches!(tab_of(p.0), Some(_)) && p.1 != NAME));
        // On shows it without looking.
        a.prefs.powers.insert("gateways".into(), "on".into());
        a.prefs.powers.insert("metallb".into(), "on".into());
        assert_eq!(a.net_tabs(), vec![Tab::Health, Tab::WaysIn, Tab::Addresses, Tab::Reach]);
        // Off hides the tab; both of the Network Lab's go with its switch.
        a.prefs.powers.insert("netlab".into(), "off".into());
        assert_eq!(a.net_tabs(), vec![Tab::WaysIn, Tab::Addresses]);
        let pages = a.power_pages();
        assert_eq!(pages.iter().filter(|p| p.1 == NAME).map(|p| p.0).collect::<Vec<_>>(), vec![gw()]);
        // Every one off: no entry.
        a.prefs.powers.insert("gateways".into(), "off".into());
        a.prefs.powers.insert("metallb".into(), "off".into());
        assert!(a.net_tabs().is_empty());
        assert!(!a.power_pages().iter().any(|p| p.1 == NAME));
    }

    #[test]
    fn off_reads_nothing() {
        let mut a = app();
        a.view = View::NetLab;
        assert!(!a.netlab_kinds().is_empty());
        a.prefs.powers.insert("netlab".into(), "off".into());
        assert!(a.netlab_kinds().is_empty());
        a.view = View::NetReach;
        assert!(a.netlab_kinds().is_empty());
        assert!(a.view_kinds().is_empty());
        for id in ["gateways", "metallb"] {
            a.prefs.powers.insert(id.into(), "off".into());
            let o = &powers::OPS[powers::op_index(id).unwrap() as usize];
            a.view = View::Op(powers::op_index(id).unwrap());
            assert!(a.power_off(o.id));
        }
    }

    #[test]
    fn settings_group_the_three_switches() {
        let l: Vec<(&'static str, &'static str, u8)> = vec![("needs", "a", 0), ("netlab", "b", 0), ("shell", "c", 0), ("gateways", "d", 0), ("hive", "e", 0), ("metallb", "f", 0)];
        let g: Vec<&str> = group(l).iter().map(|x| x.0).collect();
        assert_eq!(g, vec!["needs", "netlab", "gateways", "metallb", "shell", "hive"]);
        assert_eq!(switch_label("gateways"), Some("Ways in (Gateways)"));
        assert_eq!(switch_label("shell"), None);
    }

    #[test]
    fn search_finds_the_old_names() {
        let mut a = app();
        a.prefs.powers.insert("gateways".into(), "on".into());
        let s = a.net_search_pages();
        let find = |n: &str| s.iter().find(|p| p.1.starts_with(n)).map(|p| p.0);
        assert_eq!(find("Gateways"), Some(gw()));
        assert_eq!(find("Network Lab"), Some(View::NetLab));
        assert_eq!(find("Network · Can A reach B"), Some(View::NetReach));
        assert_eq!(find("MetalLB"), None, "not found, so not offered");
    }
}
