//! The Ai Agent page (part of the Incident Room superpower): what the Ai-health-agent found (Cases), every step it
//! took (What it did), and where it reports to (Channels).

use super::incident::tab_strip;
use super::podxray::Go;
use super::work::said;
use super::*;

/// The page's tabs.
pub(super) const TABS: [&str; 3] = ["Cases", "What it did", "Channels"];

/// What the page keeps while Kubedog runs (owned by this file: add fields freely).
#[derive(Default)]
pub(super) struct AgentPage {
    /// The open tab, an index into `TABS` (anything bigger is taken as the last).
    pub(super) tab: usize,
}

/// KUBEDOG_SHOT_TAB for this page: "cases", "did", "channels" (or 0, 1, 2).
pub(super) fn shot_tab(v: &str) -> Option<usize> {
    match v {
        "cases" | "0" => Some(0),
        "did" | "1" => Some(1),
        "channels" | "2" => Some(2),
        _ => None,
    }
}

impl KubedogApp {
    /// The whole page.
    pub(super) fn agent_view(&mut self, ui: &mut Ui) {
        if self.power_off("incident") {
            self.header(ui, false, None, false);
            said(ui, "The Ai Agent is part of the Incident Room, which is switched off in Settings > Superpowers: nothing is watched or sent.", TEXT_SUBTLE());
            return;
        }
        self.header(ui, false, Some("Ai Agent".into()), false);
        let mut tab = self.agent.tab.min(TABS.len() - 1);
        ui.horizontal(|ui| tab_strip(ui, &TABS, &mut tab));
        self.agent.tab = tab;
        ui.add_space(8.0);
        // The Channels tab shows hosts, mail addresses and phone numbers: those are values for the AI.
        aipage::class(if tab == 2 { aifacts::Class::Value } else { aifacts::Class::State });
        let mut go: Option<Go> = None;
        self.page_scroll().id_salt(("agent", tab)).show(ui, |ui| {
            said(ui, "It watches while Kubedog is open on this computer. Cases are forgotten when Kubedog closes.", TEXT_PLACEHOLDER());
            ui.add_space(6.0);
            go = match tab {
                0 => self.agent_cases(ui),
                1 => self.agent_did(ui),
                _ => {
                    self.channels_tab(ui);
                    None
                }
            };
            ui.add_space(20.0);
        });
        if let Some(g) = go {
            self.go_to(g);
        }
    }

    /// Tab Cases: the cases, and where each was reported. Returns where to go when something was clicked.
    pub(super) fn agent_cases(&mut self, ui: &mut Ui) -> Option<Go> {
        self.companion_view(ui)
    }

    /// Inside each case's card on the Cases tab (drawn by `companion_view`), after what was found and before its
    /// buttons: where the case was reported, and "Send again" (`report_again`). Returns where to go when something
    /// was clicked. Draws nothing yet.
    pub(super) fn case_extra(&mut self, ui: &mut Ui, case_id: u64) -> Option<Go> {
        let _ = (ui, case_id);
        None
    }

    /// Tab What it did: the log (`self.companion.log`), newest first. Returns where to go when something was clicked.
    pub(super) fn agent_did(&mut self, ui: &mut Ui) -> Option<Go> {
        said(ui, &format!("{} steps so far.", self.companion.log.len()), TEXT_SUBTLE());
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_for_pictures() {
        assert_eq!((shot_tab("cases"), shot_tab("did"), shot_tab("channels"), shot_tab("2"), shot_tab("6")), (Some(0), Some(1), Some(2), Some(2), None));
        assert_eq!(TABS.len(), 3);
    }
}
