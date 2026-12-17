//! Security as one superpower with four tabs and one place in the sidebar: Findings (`View::Security`), Access
//! (`View::Access`), Images (Aqua, `View::Aqua`) and Policies (Kyverno and Gatekeeper, the operator page `policies`).
//! Each tab is still its own page with its own switch in Settings > Superpowers (`security` for Findings and
//! Access, `aqua`, `policies`), so saved choices, old names, links and search land where they did; what this adds
//! is the strip of tabs at the top of each of them and the single entry in the sidebar.

use super::incident::tab_strip;
use super::*;

/// The page a view belongs to: the views of Security's tabs are all Security.
pub(super) fn page_of(v: View) -> View {
    match v {
        View::Access | View::Aqua => View::Security,
        View::Op(i) if powers::OPS.get(i as usize).map(|o| o.id) == Some("policies") => View::Security,
        v => v,
    }
}

/// The switches in Settings > Superpowers that are tabs of Security, not entries of their own.
const SWITCHES: [&str; 2] = ["aqua", "policies"];

pub(super) fn is_tab(id: &str) -> bool {
    SWITCHES.contains(&id)
}

/// The list of switches with Security's tabs right after Security.
pub(super) fn tabs_under_security(list: Vec<(&'static str, &'static str, String)>) -> Vec<(&'static str, &'static str, String)> {
    let (tabs, mut rest): (Vec<_>, Vec<_>) = list.into_iter().partition(|l| is_tab(l.0));
    let at = rest.iter().position(|l| l.0 == "security").map(|i| i + 1).unwrap_or(rest.len());
    for (k, t) in SWITCHES.iter().filter_map(|s| tabs.iter().find(|t| t.0 == *s)).enumerate() {
        rest.insert(at + k, t.clone());
    }
    rest
}

impl KubedogApp {
    /// The tabs to show, in order: (page, name). A tab whose source isn't found, or is Off, isn't there.
    pub(super) fn security_tabs(&self) -> Vec<(View, &'static str)> {
        let mut v = vec![];
        if self.power_shown("security") {
            v.push((View::Security, "Findings"));
            v.push((View::Access, "Access"));
        }
        if self.power_shown("aqua") {
            v.push((View::Aqua, "Images"));
        }
        if let Some(i) = powers::op_index("policies").filter(|_| self.power_shown("policies")) {
            v.push((View::Op(i), "Policies"));
        }
        v
    }

    /// The sidebar's pages with Security's in one entry, which opens the first tab there is. It stands where Security
    /// stands (or would stand, in the order of `powers::OWN`, when Security itself is Off); with none of the tabs
    /// shown there's no entry.
    pub(super) fn security_fold(&self, mut pages: Vec<(View, &'static str)>) -> Vec<(View, &'static str)> {
        let own = |id: &str| powers::OWN.iter().position(|o| o.0 == id).unwrap_or(powers::OWN.len());
        let mine = pages.iter().position(|p| p.0 == View::Security);
        pages.retain(|p| page_of(p.0) != View::Security);
        let at = mine.or_else(|| pages.iter().position(|p| powers::power_of(p.0).map(|id| own(id) > own("security")).unwrap_or(false))).unwrap_or(pages.len());
        if let Some(first) = self.security_tabs().first() {
            pages.insert(at.min(pages.len()), (first.0, "Security"));
        }
        pages
    }

    /// What search finds besides the one entry: the other tabs, by their own names.
    pub(super) fn security_search(&self) -> Vec<(View, String)> {
        let names = |v: View| match v {
            View::Access => "Security: Access (who may do what)",
            View::Aqua => "Security: Images (Aqua Security)",
            View::Op(_) => "Security: Policies (Kyverno, Gatekeeper)",
            _ => "Security: Findings",
        };
        self.security_tabs().into_iter().skip(1).map(|t| (t.0, names(t.0).to_string())).collect()
    }

    /// The tabs at the top of each page of Security; a click opens that page. Not drawn when there's only one.
    pub(super) fn security_strip(&mut self, ui: &mut Ui) {
        let tabs = self.security_tabs();
        if tabs.len() < 2 || page_of(self.view) != View::Security {
            return;
        }
        let was = tabs.iter().position(|t| t.0 == self.view).unwrap_or(usize::MAX);
        let mut at = was;
        let names: Vec<&str> = tabs.iter().map(|t| t.1).collect();
        ui.horizontal(|ui| tab_strip(ui, &names, &mut at));
        if at != was {
            self.set_view(tabs[at].0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> KubedogApp {
        KubedogApp::new(egui::Context::default(), Some("none".into()))
    }

    fn policies() -> View {
        View::Op(powers::op_index("policies").unwrap())
    }

    fn set(a: &mut KubedogApp, id: &str, how: &str) {
        a.prefs.powers.insert(id.into(), how.into());
    }

    #[test]
    fn old_names_and_views_land_on_their_tab() {
        for v in [View::Security, View::Access, View::Aqua, policies()] {
            assert_eq!(page_of(v), View::Security, "{v:?}");
            // A saved last page, a star in Favorites and KUBEDOG_SHOT_PAGE names still stand for the same tab.
            assert_eq!(view_from_name(&view_name(v)), Some(v), "{v:?}");
        }
        assert_eq!(view_from_name("op:policies"), Some(policies()));
        assert_eq!(view_from_name("Aqua"), Some(View::Aqua));
        assert_eq!(view_from_name("Security"), Some(View::Security));
        assert_eq!(view_from_name("Access"), Some(View::Access));
        // Other pages are their own.
        for v in [View::Readiness, View::Incident, View::NetLab, View::Op(powers::op_index("prom").unwrap())] {
            assert_eq!(page_of(v), v);
        }
        // The switches of the old ids stay the switches of the tabs.
        assert_eq!(powers::power_of(View::Security), Some("security"));
        assert_eq!(powers::power_of(View::Access), Some("security"));
        assert_eq!(powers::power_of(View::Aqua), Some("aqua"));
        assert_eq!(powers::power_of(policies()), Some("policies"));
    }

    #[test]
    fn a_tab_that_isnt_found_or_is_off_isnt_shown() {
        let mut a = app();
        let names = |a: &KubedogApp| a.security_tabs().into_iter().map(|t| t.1).collect::<Vec<_>>();
        // Auto: what's always there; Aqua isn't set up and no policy engine is found.
        assert_eq!(names(&a), vec!["Findings", "Access"]);
        // On shows one that isn't found.
        set(&mut a, "aqua", "on");
        set(&mut a, "policies", "on");
        assert_eq!(names(&a), vec!["Findings", "Access", "Images", "Policies"]);
        assert_eq!(a.security_tabs()[3].0, policies());
        // Off drops it.
        set(&mut a, "aqua", "off");
        assert_eq!(names(&a), vec!["Findings", "Access", "Policies"]);
        // Security Off takes Findings and Access; the others stay.
        set(&mut a, "security", "off");
        assert_eq!(names(&a), vec!["Policies"]);
        // None left: no entry in the sidebar.
        set(&mut a, "policies", "off");
        assert!(names(&a).is_empty());
        assert!(!a.power_pages().iter().any(|p| page_of(p.0) == View::Security));
        assert!(a.security_search().is_empty());
    }

    #[test]
    fn one_entry_in_the_sidebar_and_in_search() {
        let mut a = app();
        set(&mut a, "aqua", "on");
        set(&mut a, "policies", "on");
        let pages = a.power_pages();
        assert_eq!(pages.iter().filter(|p| page_of(p.0) == View::Security).count(), 1);
        let at = pages.iter().position(|p| p.0 == View::Security).unwrap();
        assert_eq!(pages[at], (View::Security, "Security"));
        // It stays where Security was: after Readiness, before the Network Lab.
        assert_eq!((pages[at - 1].0, pages[at + 1].0), (View::Readiness, View::NetLab));
        // Search finds the other tabs by their own names, besides the one entry.
        let found: Vec<(View, String)> = a.security_search();
        assert_eq!(found.iter().map(|f| f.0).collect::<Vec<_>>(), vec![View::Access, View::Aqua, policies()]);
        assert!(found.iter().any(|f| f.1.contains("Kyverno")) && found.iter().any(|f| f.1.contains("Aqua")));
        // With Security itself Off, the entry opens the first tab there is.
        set(&mut a, "security", "off");
        let pages = a.power_pages();
        assert_eq!(pages.iter().filter(|p| p.1 == "Security").map(|p| p.0).collect::<Vec<_>>(), vec![View::Aqua]);
        // ... and stands in the same place.
        let at = pages.iter().position(|p| p.1 == "Security").unwrap();
        assert_eq!((pages[at - 1].0, pages[at + 1].0), (View::Readiness, View::NetLab));
    }

    #[test]
    fn off_reads_nothing() {
        let mut a = app();
        assert!(a.security_kinds().contains(&Kind::Pods) && a.access_kinds().contains(&Kind::ClusterRoleBindings));
        set(&mut a, "security", "off");
        assert!(a.security_kinds().is_empty() && a.access_kinds().is_empty());
        // The policies page reads its pods only while it isn't Off; Aqua the same.
        let op = &powers::OPS[powers::op_index("policies").unwrap() as usize];
        assert!(a.op_kinds(op).contains(&Kind::Pods));
        set(&mut a, "policies", "off");
        assert!(a.op_kinds(op).is_empty());
        a.view = View::Aqua;
        assert!(a.view_kinds().contains(&Kind::Pods));
        set(&mut a, "aqua", "off");
        assert!(a.view_kinds().is_empty());
        a.view = View::Access;
        assert!(a.view_kinds().is_empty());
    }

    #[test]
    fn settings_has_the_tabs_under_security() {
        let list: Vec<(&'static str, &'static str, String)> = powers::OWN.iter().map(|o| (o.0, o.1, o.2.to_string())).chain(powers::OPS.iter().map(|o| (o.id, o.label, String::new()))).collect();
        let n = list.len();
        let out = tabs_under_security(list);
        assert_eq!(out.len(), n, "nothing lost or doubled");
        let at = out.iter().position(|l| l.0 == "security").unwrap();
        assert_eq!((out[at + 1].0, out[at + 2].0), ("aqua", "policies"));
        assert!(is_tab("aqua") && is_tab("policies") && !is_tab("security"));
        // The rest keeps its order.
        let rest: Vec<&str> = out.iter().map(|l| l.0).filter(|i| !is_tab(i)).collect();
        let before: Vec<&str> = powers::OWN.iter().map(|o| o.0).chain(powers::OPS.iter().map(|o| o.id)).filter(|i| !is_tab(i)).collect();
        assert_eq!(rest, before);
    }

    #[test]
    fn every_tab_draws_with_the_strip() {
        let mut a = app();
        a.connected = true;
        set(&mut a, "aqua", "on");
        set(&mut a, "policies", "on");
        for v in [View::Security, View::Access, View::Aqua, policies()] {
            a.view = v;
            let ctx = egui::Context::default();
            let mut out = ctx.run_ui(Default::default(), |ui| {
                egui::CentralPanel::default().show_inside(ui, |ui| match v {
                    View::Security => a.security_view(ui),
                    View::Access => a.access_view(ui),
                    View::Aqua => a.aqua_view(ui),
                    View::Op(i) => a.op_view(ui, i),
                    _ => {}
                });
            });
            out.textures_delta.clear();
            let _ = (a.page_name(), a.page_noun());
        }
    }
}
