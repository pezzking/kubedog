//! Monitoring: one page, in the sidebar once, for what watches the cluster. Its tabs: the firing alerts, Prometheus
//! (the Prometheus Operator's objects) and the nodes as a Grafana sees them. The switches stay those of the two pages
//! it was made from: `prom` (Alerts and Prometheus) and `grafana` (Nodes). The old pages are the old `View`s: the
//! Prometheus Operator's page (`View::Op`) holds the Alerts and Prometheus tabs, `View::Observatory` the Nodes tab,
//! so every old way in lands on its tab.

use super::incident::tab_strip;
use super::podxray::Go;
use super::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Tab {
    Alerts,
    Prometheus,
    Nodes,
}

impl Tab {
    pub(super) fn name(self) -> &'static str {
        match self {
            Tab::Alerts => "Alerts",
            Tab::Prometheus => "Prometheus",
            Tab::Nodes => "Nodes",
        }
    }

    /// A tab by the word a picture asks for (KUBEDOG_SHOT_TAB), or its number.
    pub(super) fn shot(t: &str) -> Option<Tab> {
        match t.to_lowercase().as_str() {
            "alerts" | "0" => Some(Tab::Alerts),
            "prometheus" | "1" => Some(Tab::Prometheus),
            "nodes" | "grafana" | "2" => Some(Tab::Nodes),
            _ => None,
        }
    }
}

/// The tabs, in order. Alerts and Prometheus come with the Prometheus Operator (switch `prom`), Nodes with a
/// Grafana (switch `grafana`); a tab whose source isn't there, or is off, isn't one.
pub(super) fn tabs(prom: bool, grafana: bool) -> Vec<Tab> {
    let mut v = vec![];
    if prom {
        v.extend([Tab::Alerts, Tab::Prometheus]);
    }
    if grafana {
        v.push(Tab::Nodes);
    }
    v
}

/// The tab a page is on: the Prometheus Operator's page is Alerts or Prometheus (`prom_tab`), the Grafana page Nodes.
pub(super) fn tab_of(v: View, prom_tab: bool) -> Option<Tab> {
    match v {
        View::Observatory => Some(Tab::Nodes),
        View::Op(i) if is_prom(i) => Some(if prom_tab { Tab::Prometheus } else { Tab::Alerts }),
        _ => None,
    }
}

fn is_prom(i: u8) -> bool {
    powers::OPS.get(i as usize).map(|o| o.id) == Some("prom")
}

/// Whether a page is a part of Monitoring.
pub(super) fn is_page(v: View) -> bool {
    tab_of(v, false).is_some()
}

impl KubedogApp {
    /// The tabs there are in the open clusters.
    pub(super) fn mon_tabs(&self) -> Vec<Tab> {
        tabs(self.power_shown("prom"), self.power_shown("grafana"))
    }

    /// The page a tab is on.
    pub(super) fn mon_view(&self, t: Tab) -> View {
        match t {
            Tab::Nodes => View::Observatory,
            _ => View::Op(powers::op_index("prom").unwrap_or(0)),
        }
    }

    /// The page the sidebar entry opens: the first tab there is. None when there's no tab, so no entry.
    pub(super) fn mon_entry(&self) -> Option<View> {
        self.mon_tabs().first().map(|t| self.mon_view(*t))
    }

    /// Whether this page of Monitoring has its tab (what the favourites need).
    pub(super) fn mon_has(&self, v: View) -> bool {
        // Alerts and Prometheus come together, so the Prometheus Operator's page has its tab when Alerts is there.
        tab_of(v, false).map(|t| self.mon_tabs().contains(&t)).unwrap_or(false)
    }

    /// Whether the sidebar entry is the page that's open (the tabs are pages of their own).
    pub(super) fn mon_on(&self, entry: View) -> bool {
        self.view == entry || (is_page(entry) && is_page(self.view))
    }

    /// Open a tab.
    pub(super) fn mon_open(&mut self, t: Tab) {
        if t != Tab::Nodes {
            self.powers.mon_prom = t == Tab::Prometheus;
        }
        self.powers.sel = None;
        self.grafana.sel = None;
        let v = self.mon_view(t);
        self.set_view(v);
    }

    /// What the search box offers: the page and each of its tabs.
    pub(super) fn mon_search(&self) -> Vec<(Tab, String)> {
        let tabs = self.mon_tabs();
        let Some(first) = tabs.first() else { return vec![] };
        let mut v = vec![(*first, "Monitoring".to_string())];
        for t in tabs {
            v.push((t, format!("{} (Monitoring)", if t == Tab::Nodes { "Nodes from Grafana" } else { t.name() })));
        }
        v
    }

    /// The page: its name, its tabs, and the tab that's open.
    pub(super) fn monitoring_view(&mut self, ui: &mut Ui) {
        let (prom_off, grafana_off) = (self.power_off("prom"), self.power_off("grafana"));
        if prom_off && grafana_off {
            self.header(ui, false, None, false);
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Monitoring is switched off.").color(TEXT_SUBTLE()));
                if button(ui, "Settings", false, false) {
                    self.settings_section = "Superpowers";
                    self.set_view(View::Settings);
                }
            });
            return;
        }
        // A picture of one tab: KUBEDOG_SHOT_PAGE=monitoring with KUBEDOG_SHOT_TAB=alerts|prometheus|nodes.
        if self.screenshot.is_some() && std::env::var("KUBEDOG_SHOT_PAGE").as_deref() == Ok("monitoring") {
            if let Some(t) = std::env::var("KUBEDOG_SHOT_TAB").ok().and_then(|t| Tab::shot(&t)) {
                if tab_of(self.view, self.powers.mon_prom) != Some(t) {
                    self.mon_open(t);
                }
            }
        }
        // Nothing found, and not switched off (an old way in): the tabs that aren't off.
        let mut shown = self.mon_tabs();
        if shown.is_empty() {
            shown = tabs(!prom_off, !grafana_off);
        }
        let mut cur = tab_of(self.view, self.powers.mon_prom).unwrap_or(Tab::Alerts);
        // A way in to a tab that isn't there (found by nobody, or off): the first tab there is.
        if !shown.contains(&cur) && !(cur == Tab::Prometheus && shown.contains(&Tab::Alerts)) {
            let t = shown[0];
            if t != Tab::Nodes {
                self.powers.mon_prom = t == Tab::Prometheus;
            }
            self.view = self.mon_view(t);
            cur = t;
        }
        self.header(ui, cur != Tab::Nodes, Some("Monitoring".into()), true);
        let names: Vec<&str> = shown.iter().map(|t| t.name()).collect();
        let mut at = shown.iter().position(|t| *t == cur).unwrap_or(0);
        let was = at;
        ui.horizontal(|ui| tab_strip(ui, &names, &mut at));
        if at != was {
            self.mon_open(shown[at]);
            self.refresh_current(false);
            return;
        }
        ui.add_space(8.0);
        let mut go: Option<Go> = None;
        let idx = cur as usize;
        match cur {
            Tab::Nodes => self.observatory_tab(ui),
            _ => {
                self.page_scroll().id_salt(("monitoring", idx)).show(ui, |ui| {
                    ui.add_space(6.0);
                    go = if cur == Tab::Alerts { self.prom_alerts(ui) } else { self.prom_page(ui) };
                    ui.add_space(20.0);
                });
            }
        }
        if let Some(g) = go {
            self.go_to(g);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> KubedogApp {
        KubedogApp::new(egui::Context::default(), Some("none".into()))
    }

    fn draw(a: &mut KubedogApp, ctx: &egui::Context) {
        let mut out = ctx.run_ui(Default::default(), |ui| {
            egui::CentralPanel::default().show_inside(ui, |ui| a.monitoring_view(ui));
        });
        out.textures_delta.clear();
    }

    #[test]
    fn tabs_follow_what_is_found() {
        assert_eq!(tabs(true, true), [Tab::Alerts, Tab::Prometheus, Tab::Nodes]);
        assert_eq!(tabs(true, false), [Tab::Alerts, Tab::Prometheus]);
        // A cluster with a Grafana and no Prometheus Operator: Monitoring with only the Nodes tab.
        assert_eq!(tabs(false, true), [Tab::Nodes]);
        assert!(tabs(false, false).is_empty());
    }

    #[test]
    fn old_pages_land_on_their_tab() {
        let prom = View::Op(powers::op_index("prom").unwrap());
        assert_eq!(tab_of(prom, false), Some(Tab::Alerts));
        assert_eq!(tab_of(prom, true), Some(Tab::Prometheus));
        assert_eq!(tab_of(View::Observatory, true), Some(Tab::Nodes));
        assert_eq!(tab_of(View::Op(powers::op_index("flux").unwrap()), false), None);
        assert_eq!(tab_of(View::Needs, false), None);
        // The names saved in the settings file, and the ones a picture or a link uses.
        assert_eq!(view_from_name("op:prom"), Some(prom));
        assert_eq!(view_from_name("Observatory"), Some(View::Observatory));
        assert_eq!(view_name(prom), "op:prom");
        assert_eq!(powers::power_of(prom), Some("prom"));
        assert_eq!(powers::power_of(View::Observatory), Some("grafana"));
        assert!(is_page(prom) && is_page(View::Observatory) && !is_page(View::Hive));
        assert_eq!(Tab::shot("Prometheus"), Some(Tab::Prometheus));
        assert_eq!(Tab::shot("2"), Some(Tab::Nodes));
        assert_eq!(Tab::shot("6"), None);
    }

    #[test]
    fn one_entry_in_the_sidebar() {
        let mut a = app();
        let prom = View::Op(powers::op_index("prom").unwrap());
        let entries = |a: &KubedogApp| a.power_pages().into_iter().filter(|p| is_page(p.0)).collect::<Vec<_>>();
        // Nothing found: no entry.
        assert!(entries(&a).is_empty());
        // Only the Prometheus Operator's page, or only a Grafana: one entry each.
        a.prefs.powers.insert("prom".into(), "on".into());
        assert_eq!(entries(&a), [(prom, "Monitoring")]);
        a.prefs.powers.insert("grafana".into(), "on".into());
        assert_eq!(entries(&a), [(prom, "Monitoring")]);
        a.prefs.powers.insert("prom".into(), "off".into());
        assert_eq!(entries(&a), [(View::Observatory, "Monitoring")]);
        assert_eq!(a.mon_tabs(), [Tab::Nodes]);
        // Both off: Off reads nothing and shows nothing.
        a.prefs.powers.insert("grafana".into(), "off".into());
        assert!(entries(&a).is_empty() && a.mon_tabs().is_empty() && a.mon_entry().is_none());
        // The search box offers the page and each of its tabs.
        a.prefs.powers.insert("prom".into(), "on".into());
        a.prefs.powers.insert("grafana".into(), "on".into());
        let s = a.mon_search();
        assert_eq!(s.len(), 4);
        assert_eq!((s[0].0, s[0].1.as_str()), (Tab::Alerts, "Monitoring"));
        assert_eq!(s[3].0, Tab::Nodes);
        // A favourite of an old page stays while its tab is there.
        assert!(a.mon_has(prom) && a.mon_has(View::Observatory));
        a.prefs.powers.insert("grafana".into(), "off".into());
        assert!(a.mon_has(prom) && !a.mon_has(View::Observatory));
        a.prefs.powers.insert("prom".into(), "off".into());
        assert!(!a.mon_has(prom));
    }

    #[test]
    fn the_sidebar_entry_is_on_for_every_tab() {
        let mut a = app();
        let prom = View::Op(powers::op_index("prom").unwrap());
        a.view = View::Observatory;
        assert!(a.mon_on(prom) && a.mon_on(View::Observatory));
        a.view = prom;
        assert!(a.mon_on(prom) && a.mon_on(View::Observatory));
        a.view = View::Hive;
        assert!(!a.mon_on(prom) && !a.mon_on(View::Observatory));
    }

    #[test]
    fn a_tab_that_is_not_there_falls_to_the_first_one() {
        let mut a = app();
        a.connected = true;
        let prom = View::Op(powers::op_index("prom").unwrap());
        // The Prometheus Operator is off and a Grafana is on: the old page's address opens the Nodes tab.
        a.prefs.powers.insert("prom".into(), "off".into());
        a.prefs.powers.insert("grafana".into(), "on".into());
        a.view = prom;
        let ctx = egui::Context::default();
        draw(&mut a, &ctx);
        assert_eq!(a.view, View::Observatory);
        // And the other way round.
        a.prefs.powers.insert("prom".into(), "on".into());
        a.prefs.powers.insert("grafana".into(), "off".into());
        draw(&mut a, &ctx);
        assert_eq!(a.view, prom);
        // Both off: the page says so.
        a.prefs.powers.insert("prom".into(), "off".into());
        a.prefs.powers.insert("grafana".into(), "off".into());
        draw(&mut a, &ctx);
        assert!(a.mon_tabs().is_empty());
    }
}
