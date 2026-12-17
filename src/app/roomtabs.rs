//! The Incident Room as one page with tabs: Needs a look, Ai Agent, then the room's own (What changed, Why is it
//! broken, Errors in logs, Can A reach B, Compare clusters, Drift from Git). Each tab keeps the page it always had
//! (`View::Needs`, `View::Agent`, `View::Incident` with `incident.tab`), so every old way in still lands on it; this
//! says which tabs there are (a switch that is Off hides its tab), where the one sidebar entry opens, and draws the
//! strip the three pages share.

use super::incident::TABS as ROOM;
use super::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum RoomTab {
    /// Needs a look (switch `needs`).
    Needs,
    /// The Ai Agent (switch `incident`, as the room's own tabs).
    Agent,
    /// One of the room's own: an index into `incident::TABS`.
    Room(usize),
}

impl RoomTab {
    pub(super) fn label(self) -> &'static str {
        match self {
            RoomTab::Needs => "Needs a look",
            RoomTab::Agent => "Ai Agent",
            RoomTab::Room(i) => ROOM[i.min(ROOM.len() - 1)],
        }
    }

    /// The page that draws it.
    pub(super) fn view(self) -> View {
        match self {
            RoomTab::Needs => View::Needs,
            RoomTab::Agent => View::Agent,
            RoomTab::Room(_) => View::Incident,
        }
    }
}

/// Whether a page is one of the room's tabs.
pub(super) fn is_room(v: View) -> bool {
    matches!(v, View::Needs | View::Incident | View::Agent)
}

/// The tabs that are shown, in order, by what is switched Off: `needs` is the switch of Needs a look, `incident` the
/// one of the Ai Agent and of the room's own tabs.
pub(super) fn tabs(needs: bool, room: bool) -> Vec<RoomTab> {
    let mut v = vec![];
    if needs {
        v.push(RoomTab::Needs);
    }
    if room {
        v.push(RoomTab::Agent);
        v.extend((0..ROOM.len()).map(RoomTab::Room));
    }
    v
}

/// The tab a page is on (`room_tab` is `incident.tab`).
pub(super) fn current(v: View, room_tab: usize) -> Option<RoomTab> {
    match v {
        View::Needs => Some(RoomTab::Needs),
        View::Agent => Some(RoomTab::Agent),
        View::Incident => Some(RoomTab::Room(room_tab.min(ROOM.len() - 1))),
        _ => None,
    }
}

impl KubedogApp {
    /// The tabs that are shown now.
    pub(super) fn room_tabs(&self) -> Vec<RoomTab> {
        tabs(self.power_shown("needs"), self.power_shown("incident"))
    }

    /// The page the sidebar entry opens: the first tab that is shown (Needs a look, unless that is Off).
    pub(super) fn room_entry(&self) -> Option<View> {
        self.room_tabs().first().map(|t| t.view())
    }

    /// The sidebar entry, in place of the pages that are its tabs: where the first of them stood.
    pub(super) fn room_merge(&self, pages: &mut Vec<(View, &'static str)>) {
        let at = pages.iter().position(|p| is_room(p.0));
        pages.retain(|p| !is_room(p.0));
        if let (Some(at), Some(v)) = (at, self.room_entry()) {
            pages.insert(at.min(pages.len()), (v, "Incident Room"));
        }
    }

    /// What search offers besides the entry: the tabs that have a page of their own.
    pub(super) fn room_search_pages(&self) -> Vec<(View, String)> {
        self.room_tabs().into_iter().filter(|t| matches!(t, RoomTab::Needs | RoomTab::Agent)).map(|t| (t.view(), t.label().to_string())).collect()
    }

    /// Open a tab: its page, and for the room's own its tab.
    pub(super) fn room_open(&mut self, t: RoomTab) {
        if let RoomTab::Room(i) = t {
            self.incident.tab = i;
        }
        if self.view != t.view() {
            self.navigate(t.view(), None);
        }
        self.refresh_current(false);
    }

    /// The strip at the top of the three pages. A tab that is Off is not in it.
    pub(super) fn room_strip(&mut self, ui: &mut Ui) {
        let tabs = self.room_tabs();
        let at = current(self.view, self.incident.tab);
        let new = if self.power_shown("incident") { self.companion_new() } else { 0 };
        let mut pick = None;
        ui.horizontal_wrapped(|ui| {
            for t in &tabs {
                let on = Some(*t) == at;
                let col = if on { TEXT_DEFAULT() } else { TEXT_SUBTLE() };
                let mut job = egui::text::LayoutJob::default();
                job.append(t.label(), 0.0, egui::TextFormat { font_id: FontId::proportional(z(14.0)), color: col, ..Default::default() });
                if *t == RoomTab::Agent && new > 0 {
                    job.append(&format!("  {new} new"), 0.0, egui::TextFormat { font_id: FontId::proportional(z(11.0)), color: PRIMARY_TEXT(), ..Default::default() });
                }
                let b = egui::Button::new(job).fill(if on { BG_MUTED() } else { Color32::TRANSPARENT }).stroke(Stroke::NONE);
                if ui.add(b).clicked() {
                    pick = Some(*t);
                }
            }
        });
        ui.add_space(8.0);
        if let Some(t) = pick {
            self.room_open(t);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(v: &[RoomTab]) -> Vec<&'static str> {
        v.iter().map(|t| t.label()).collect()
    }

    #[test]
    fn the_tabs_are_in_order_and_follow_the_switches() {
        assert_eq!(labels(&tabs(true, true)), vec!["Needs a look", "Ai Agent", "What changed", "Why is it broken", "Errors in logs", "Can A reach B", "Compare clusters", "Drift from Git"]);
        // `needs` Off hides only its tab; `incident` Off hides the Ai Agent and the room's own.
        assert_eq!(labels(&tabs(false, true))[0], "Ai Agent");
        assert_eq!(tabs(false, true).len(), 7);
        assert_eq!(labels(&tabs(true, false)), vec!["Needs a look"]);
        assert!(tabs(false, false).is_empty());
    }

    #[test]
    fn old_pages_land_on_their_tab() {
        assert_eq!(current(View::Needs, 3), Some(RoomTab::Needs));
        assert_eq!(current(View::Agent, 3), Some(RoomTab::Agent));
        assert_eq!(current(View::Incident, 3), Some(RoomTab::Room(3)));
        // A tab number from before, past the last, is the last one.
        assert_eq!(current(View::Incident, 9), Some(RoomTab::Room(5)));
        assert_eq!(current(View::Helm, 0), None);
        for v in [View::Needs, View::Agent, View::Incident] {
            assert!(is_room(v));
            assert_eq!(view_from_name(&view_name(v)), Some(v));
        }
        assert!(!is_room(View::Readiness));
        for t in tabs(true, true) {
            assert_eq!(current(t.view(), if let RoomTab::Room(i) = t { i } else { 0 }), Some(t));
        }
    }

    fn app() -> KubedogApp {
        KubedogApp::new(egui::Context::default(), Some("none".into()))
    }

    #[test]
    fn one_entry_in_the_sidebar_that_opens_needs_a_look() {
        let mut a = app();
        let pages = a.power_pages();
        let room: Vec<&(View, &str)> = pages.iter().filter(|p| is_room(p.0)).collect();
        assert_eq!(room.len(), 1);
        assert_eq!(*room[0], (View::Needs, "Incident Room"));
        // It stays where Needs a look stood: the first.
        assert_eq!(pages[0], (View::Needs, "Incident Room"));
        // Search finds the tabs that have a page of their own, under their old names.
        assert_eq!(a.room_search_pages(), vec![(View::Needs, "Needs a look".to_string()), (View::Agent, "Ai Agent".to_string())]);
        // Needs a look Off: the entry opens on the next tab, and Needs a look is not offered.
        a.prefs.powers.insert("needs".into(), "off".into());
        let pages = a.power_pages();
        assert_eq!(pages.iter().filter(|p| is_room(p.0)).collect::<Vec<_>>(), vec![&(View::Agent, "Incident Room")]);
        assert_eq!(a.room_search_pages(), vec![(View::Agent, "Ai Agent".to_string())]);
        assert!(a.room_tabs().iter().all(|t| *t != RoomTab::Needs));
        // The Incident Room Off as well: no entry at all.
        a.prefs.powers.insert("incident".into(), "off".into());
        assert!(!a.power_pages().iter().any(|p| is_room(p.0)));
        assert!(a.room_entry().is_none() && a.room_search_pages().is_empty());
        // Only Needs a look left: the entry is its page.
        a.prefs.powers.remove("needs");
        assert_eq!(a.room_entry(), Some(View::Needs));
        assert_eq!(a.room_tabs(), vec![RoomTab::Needs]);
    }

    #[test]
    fn a_saved_favourite_or_last_page_opens_the_tab_only_while_it_is_shown() {
        let mut a = app();
        for n in ["Needs", "Incident", "Agent"] {
            assert!(a.fav_view(n).is_some(), "{n}");
        }
        a.prefs.powers.insert("needs".into(), "off".into());
        assert!(a.fav_view("Needs").is_none() && a.fav_view("Agent").is_some() && a.fav_view("Incident").is_some());
        a.prefs.powers.insert("incident".into(), "off".into());
        assert!(a.fav_view("Agent").is_none() && a.fav_view("Incident").is_none());
    }

    #[test]
    fn a_click_on_a_tab_opens_its_page() {
        let mut a = app();
        a.connected = true;
        a.view = View::Needs;
        a.room_open(RoomTab::Room(3));
        assert_eq!((a.view, a.incident.tab), (View::Incident, 3));
        a.room_open(RoomTab::Room(1));
        assert_eq!((a.view, a.incident.tab), (View::Incident, 1));
        a.room_open(RoomTab::Agent);
        assert_eq!(a.view, View::Agent);
        a.room_open(RoomTab::Needs);
        assert_eq!(a.view, View::Needs);
        // Back goes to where it came from.
        a.back_pressed();
        assert_eq!(a.view, View::Agent);
    }

    #[test]
    fn every_page_of_the_room_draws_with_each_switch_off_in_turn() {
        let mut a = app();
        a.connected = true;
        let ctx = egui::Context::default();
        let run = |a: &mut KubedogApp, v: View| {
            a.view = v;
            let mut out = ctx.run_ui(Default::default(), |ui| {
                egui::CentralPanel::default().show_inside(ui, |ui| match v {
                    View::Needs => a.needs_view(ui),
                    View::Agent => a.agent_view(ui),
                    _ => a.incident_view(ui),
                });
            });
            out.textures_delta.clear();
        };
        // Every page of the room draws its strip without a crash, with each switch Off in turn.
        for (needs, room) in [("auto", "auto"), ("off", "auto"), ("auto", "off"), ("off", "off")] {
            for (id, s) in [("needs", needs), ("incident", room)] {
                if s == "off" {
                    a.prefs.powers.insert(id.into(), "off".into());
                } else {
                    a.prefs.powers.remove(id);
                }
            }
            for v in [View::Needs, View::Agent, View::Incident] {
                run(&mut a, v);
            }
        }
    }
}
