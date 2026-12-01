//! Changes an AI's answer proposes, as buttons under the answer. The AI only names a verb from a fixed list and the
//! number of a fact; which object that is comes from Kubedog's own fact, never from the AI's text. A click opens
//! the usual dialog (the lock, the confirmation that says what will happen); nothing changes without it. Only
//! restart and scale: nothing that deletes or drains, since what the AI read (logs) isn't to be trusted.

use super::aifacts::Facts;
use super::podxray::Go;
use super::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Verb {
    Restart,
    Scale(i64),
}

/// One proposal that passed the checks.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Offer {
    pub verb: Verb,
    pub sel: Selected,
}

/// At most this many buttons under one answer.
const MOST: usize = 3;
/// A scale proposed by an AI stays within this: never to nothing, never to very many.
const SCALE: std::ops::RangeInclusive<i64> = 1..=50;

impl Offer {
    /// What's on the button: "Restart deployment web…".
    pub(super) fn words(&self) -> String {
        match self.verb {
            Verb::Restart => format!("Restart {} {}…", self.sel.kind.singular(), self.sel.name),
            Verb::Scale(n) => format!("Scale {} {} to {n}…", self.sel.kind.singular(), self.sel.name),
        }
    }
}

/// A line that is a proposal (`DO restart F3`, `DO scale F3 to 4`): Some(the offer, when it's a sound one).
fn line(l: &str, f: &Facts) -> Option<Option<Offer>> {
    let l = l.trim().trim_matches(|c| c == '`' || c == '*').trim();
    let l = l.strip_prefix("- ").unwrap_or(l);
    let w: Vec<&str> = l.strip_prefix("DO ")?.split_whitespace().collect();
    // Only "DO <verb> F<n> …" is a proposal; anything else that starts with DO is a sentence ("DO NOT scale down").
    let numbered = |t: &str| t.trim_matches(|c| c == '[' || c == ']').strip_prefix(['F', 'f']).map(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).unwrap_or(false);
    if !w.get(1).map(|t| numbered(t)).unwrap_or(false) {
        return None;
    }
    let target = |t: &str| -> Option<Selected> {
        let n: usize = t.trim_matches(|c| c == '[' || c == ']').strip_prefix(['F', 'f'])?.parse().ok()?;
        match &f.list.get(n.checked_sub(1)?)?.go {
            Some(Go::Object(s)) => Some(s.clone()),
            _ => None,
        }
    };
    Some(match w.as_slice() {
        ["restart", t] => target(t).filter(|s| s.kind.can_restart()).map(|sel| Offer { verb: Verb::Restart, sel }),
        ["scale", t, "to", n] => match (target(t).filter(|s| s.kind.can_scale()), n.parse::<i64>().ok().filter(|n| SCALE.contains(n))) {
            (Some(sel), Some(n)) => Some(Offer { verb: Verb::Scale(n), sel }),
            _ => None,
        },
        _ => None,
    })
}

/// An answer without its proposal lines, and the proposals that are sound: a known verb, a fact that is about a
/// workload of the right kind, a sensible number. Anything else gives no button.
pub(super) fn offers(text: &str, f: &Facts) -> (String, Vec<Offer>) {
    let mut out: Vec<Offer> = vec![];
    let mut kept: Vec<&str> = vec![];
    for l in text.lines() {
        match line(l, f) {
            Some(o) => {
                if let Some(o) = o.filter(|o| out.len() < MOST && !out.contains(o)) {
                    out.push(o);
                }
            }
            None => kept.push(l),
        }
    }
    (kept.join("\n").trim_end().to_string(), out)
}

/// Draws the buttons; returns the one clicked.
pub(super) fn buttons(ui: &mut Ui, l: &[Offer]) -> Option<Offer> {
    if l.is_empty() {
        return None;
    }
    let mut hit = None;
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        for o in l {
            if button(ui, &o.words(), false, false) {
                hit = Some(o.clone());
            }
        }
    });
    ui.add(egui::Label::new(RichText::new("Proposed by the AI. A click only opens the question: nothing changes before you confirm it there.").size(z(11.5)).color(TEXT_PLACEHOLDER())).wrap());
    hit
}

impl KubedogApp {
    /// A click on a proposal: the object must be there right now, in a cluster that's open; then the same dialog
    /// as the object's own Restart or Scale button, with the lock.
    pub(super) fn ai_do(&mut self, o: Offer) {
        let sel = &o.sel;
        if !self.active.contains(&sel.ctx) || self.object_of(sel).is_none() {
            self.toast(format!("{} {} isn't there any more, or isn't read", sel.kind.singular(), sel.name), true);
            return;
        }
        match o.verb {
            Verb::Restart => self.ask_restart(sel),
            Verb::Scale(n) => {
                if !self.unlocked.contains(&sel.ctx) && !self.demo {
                    self.dialog = Some(Dialog::Protected { ctx: sel.ctx.clone() });
                } else {
                    self.dialog = Some(Dialog::Scale { sel: sel.clone(), replicas: n.to_string() });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::aifacts::Class;
    use super::*;

    fn facts() -> Facts {
        let mut f = Facts { title: "t".into(), ctxs: vec!["c".into()], list: vec![] };
        let obj = |kind, name: &str| Some(Go::Object(Selected { ctx: "c".into(), kind, ns: "shop".into(), name: name.into() }));
        f.add(Class::State, "deployment web in shop: 1/2 ready", obj(Kind::Deployments, "web"));
        f.add(Class::State, "pod web-1 in shop: CrashLoopBackOff", obj(Kind::Pods, "web-1"));
        f.add(Class::State, "daemon set agent in shop", obj(Kind::DaemonSets, "agent"));
        f.add(Class::State, "2 warnings", None);
        f
    }

    #[test]
    fn only_sound_proposals_become_buttons() {
        let f = facts();
        let (text, l) = offers("It crashes [F2].\n\nDO restart F1\n`DO scale [F1] to 4`\nDone.", &f);
        assert_eq!(text, "It crashes [F2].\n\nDone.", "the proposal lines aren't shown as text");
        assert_eq!(l.iter().map(|o| o.words()).collect::<Vec<_>>(), vec!["Restart deployment web…", "Scale deployment web to 4…"]);
        assert_eq!(l[0].sel, Selected { ctx: "c".into(), kind: Kind::Deployments, ns: "shop".into(), name: "web".into() }, "the object is the fact's, not a name the AI wrote");
        let none = |t: &str| assert_eq!(offers(t, &f).1, vec![], "{t}");
        none("DO restart F2"); // a pod can't be restarted this way
        none("DO scale F3 to 2"); // a daemon set can't be scaled
        none("DO restart F4"); // a fact that isn't about an object
        none("DO restart F99"); // no such fact
        none("DO restart web"); // a name instead of a fact
        none("DO scale F1 to 0"); // never to nothing
        none("DO scale F1 to 5000");
        none("DO scale F1 to many");
        none("DO delete F1"); // not a verb there is
        none("DO drain F1");
        none("DO restart F1 --force");
        none("Please DO restart F1"); // not a line of its own
        assert_eq!(offers("DO delete F1\nx", &f).0, "x", "a refused proposal isn't shown either");
        assert_eq!(offers("DO NOT scale this down.\nDO restart web", &f).0, "DO NOT scale this down.\nDO restart web", "a sentence stays a sentence");
        // The same one twice is one button, and there are three at most.
        assert_eq!(offers("DO restart F1\nDO restart F1", &f).1.len(), 1);
        assert_eq!(offers("DO restart F1\nDO scale F1 to 2\nDO scale F1 to 3\nDO scale F1 to 4\nDO restart F3", &f).1.len(), 3);
    }

    #[test]
    fn a_click_asks_first() {
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        // Not there (nothing is read): nothing opens.
        a.ai_do(Offer { verb: Verb::Restart, sel: Selected { ctx: "c".into(), kind: Kind::Deployments, ns: "shop".into(), name: "web".into() } });
        assert!(a.dialog.is_none());
    }
}
