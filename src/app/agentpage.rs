//! The Ai Agent page (part of the Incident Room superpower): what the Ai-health-agent found (Cases), every step it
//! took (What it did), and where it reports to (Channels).

use super::companion::Case;
use super::face::{many, Face, Side};
use super::incident::{chip_button, tab_strip};
use super::ops::Item;
use super::podxray::Go;
use super::report::{Channel, Line, Step};
use super::work::said;
use super::*;

/// The page's tabs.
/// (Investigations came last, so the numbers of the others stayed.)
pub(super) const TABS: [&str; 4] = ["Cases", "What it did", "Channels", "Investigations"];

/// The chips above the log.
pub(super) const CHIPS: [&str; 5] = ["Everything", "Cases", "AI", "Messages", "Not sent"];

/// What the page keeps while Kubedog runs (owned by this file: add fields freely).
#[derive(Default)]
pub(super) struct AgentPage {
    /// The open tab, an index into `TABS` (anything bigger is taken as the last).
    pub(super) tab: usize,
    /// The chip picked on What it did, an index into `CHIPS`.
    pub(super) chip: usize,
    /// Short names for reports while they're typed, per context (kept in prefs only once they're right).
    typing: HashMap<String, String>,
    /// Per context, why the typed name wasn't taken.
    bad: HashMap<String, String>,
    /// The made-up lines of a picture are in.
    shot: bool,
    /// The question typed in the box under the page, while it's typed.
    pub(super) ask: String,
}

/// KUBEDOG_SHOT_TAB for this page: "cases", "did", "channels", "work" (or 0, 1, 2, 3).
pub(super) fn shot_tab(v: &str) -> Option<usize> {
    match v {
        "cases" | "0" => Some(0),
        "did" | "1" => Some(1),
        "channels" | "2" => Some(2),
        "work" | "3" => Some(3),
        _ => None,
    }
}

// ---------- deciding (pure) ----------

/// What the board knows of one case.
pub(super) struct WorkFacts<'a> {
    pub(super) began: Option<i64>,
    pub(super) ended: Option<i64>,
    /// The AI looks at it now.
    pub(super) running: bool,
    pub(super) answered: bool,
    pub(super) err: Option<&'a str>,
    pub(super) old: bool,
    pub(super) gone: bool,
    /// How its cluster is watched: "watch", "ai" or not.
    pub(super) how: Option<&'a str>,
    pub(super) ai_on: bool,
}

/// One line of the board: its tone, the state in words and how long it took. `None`: the case isn't the AI's
/// (its cluster is watched without the AI and nothing was ever looked at), so it has no line.
pub(super) fn work_state(w: &WorkFacts, now: i64) -> Option<(Tone, String, String)> {
    let took = |end: i64| w.began.map(|b| super::companion::short_while(end - b)).unwrap_or("not known".into());
    if w.running {
        return Some((Tone::Info, "Running".into(), format!("{} so far", took(now))));
    }
    let done = w.ended.map(took).unwrap_or("not known".into());
    if let Some(e) = w.err {
        return Some((Tone::Warning, format!("Couldn't: {e}"), done));
    }
    if w.answered {
        return Some((Tone::Success, "Answered".into(), done));
    }
    if w.began.is_some() {
        // Its answer isn't with the case any more: it was taken on in the chat.
        return Some((Tone::Success, "Answered, and taken on in the chat".into(), done));
    }
    if w.how != Some("ai") {
        return None;
    }
    let why = if !w.ai_on {
        "Not looked at: AI is off"
    } else if w.old {
        "Not looked at: it was there when watching began"
    } else if w.gone {
        "Not looked at: it went away first"
    } else {
        "Waits its turn (one at a time, a few an hour)"
    };
    Some((Tone::Muted, why.into(), "-".into()))
}

/// The board's heading: how many of each.
pub(super) fn work_heading(states: &[Tone]) -> String {
    let n = |t: Tone| states.iter().filter(|x| **x == t).count();
    if states.is_empty() {
        return "No investigations".into();
    }
    let parts: Vec<String> = [(n(Tone::Info), "running"), (n(Tone::Success), "answered"), (n(Tone::Warning), "failed"), (n(Tone::Muted), "not looked at")].into_iter().filter(|x| x.0 > 0).map(|x| format!("{} {}", x.0, x.1)).collect();
    parts.join(", ")
}

/// The channels that report on a cluster: on, not paused by Air-gapped, and for all watched clusters or this one.
pub(super) fn reports_to<'a>(channels: &'a [Channel], ctx: &str, airgapped: bool) -> Vec<&'a Channel> {
    channels.iter().filter(|c| c.on && !report::paused(c.kind, airgapped) && (c.ctxs.is_empty() || c.ctxs.iter().any(|x| x == ctx))).collect()
}

/// How many of the channels that report on a case's cluster want its problem (`report::goes`: its preset and its
/// namespaces and names).
pub(super) fn wanting(channels: &[Channel], f: &report::Facts, airgapped: bool) -> usize {
    reports_to(channels, &f.ctx, airgapped).into_iter().filter(|c| report::goes(c, f)).count()
}

/// The last entry per channel, in the order the channels first appear (a "Send again" adds another).
fn latest(v: &[(String, i64, Result<(), String>)]) -> Vec<&(String, i64, Result<(), String>)> {
    let mut out: Vec<&(String, i64, Result<(), String>)> = vec![];
    for e in v {
        match out.iter_mut().find(|x| x.0 == e.0) {
            Some(x) if e.1 >= x.1 => *x = e,
            Some(_) => {}
            None => out.push(e),
        }
    }
    out
}

/// A channel as it's named on screen: "#ops-alerts (Slack)"; "a removed channel" for an id that's gone.
pub(super) fn chan_label(channels: &[Channel], id: &str) -> String {
    match channels.iter().find(|c| c.id == id) {
        Some(c) if c.name.trim().is_empty() => c.kind.label().to_string(),
        Some(c) => format!("{} ({})", c.name, c.kind.label()),
        None => "a removed channel".into(),
    }
}

/// The page's heading: what is, then which clusters are watched (by their names for reports, else their names
/// here, with a word that nothing is sent for them) and how many messages went out in the last day.
/// `watched` is (name here, name for reports); `first_look` when a watched cluster hasn't had its first look yet.
pub(super) fn heading(open: usize, watched: &[(String, Option<String>)], sent_day: usize, first_look: bool) -> (Tone, String, String) {
    if watched.is_empty() && open == 0 {
        return (Tone::Muted, "The Ai-health-agent is off".into(), "switch it on per cluster below with Watch: it watches workloads, nodes and volumes, and opens a case when something stays broken".into());
    }
    let names = watched.iter().map(|(here, name)| match name {
        Some(n) => n.clone(),
        None => format!("{here} (no name for reports)"),
    });
    let mut sub = if watched.is_empty() { "nothing is watched now".to_string() } else { format!("watching {}", names.collect::<Vec<_>>().join(", ")) };
    sub.push_str(&format!("; {} sent in the last 24 hours", many(sent_day as i64, "message")));
    match (open, first_look) {
        (0, true) => (Tone::Muted, "Having a first look".into(), sub),
        (0, false) => (Tone::Success, "Nothing stays broken".into(), sub),
        (n, _) => (Tone::Warning, many(n as i64, "open case"), sub),
    }
}

/// How many messages went out since `since` (Sent lines of the log), a try (`report::TRY_NOTE`) not counted.
pub(super) fn sent_since(log: &[&Line], since: i64) -> usize {
    log.iter().filter(|l| l.step == Step::Sent && l.at >= since && l.note != report::TRY_NOTE).count()
}

/// What a case's card says about reporting it.
pub(super) struct CaseFacts<'a> {
    pub(super) old: bool,
    /// Open but not reported when the Incident Room was switched off or the demo shown (`Case::report_old`).
    pub(super) put_aside: bool,
    pub(super) first: i64,
    pub(super) cause: &'a str,
    pub(super) gone: bool,
    pub(super) sent: &'a [(String, i64, Result<(), String>)],
    pub(super) solved_sent: &'a [(String, i64, Result<(), String>)],
    /// Its cluster has a short name for reports.
    pub(super) named: bool,
    /// How many channels want it now (`wanting`).
    pub(super) wanted: usize,
    /// The log has it held back by a channel's hour's limit.
    pub(super) held: bool,
}

/// Where a case was reported and when, or why it wasn't: lines with their tone. `chan` names a channel id;
/// `when` gives a time ("3m ago").
pub(super) fn case_lines(c: &CaseFacts, now: i64, chan: &dyn Fn(&str) -> String, when: &dyn Fn(i64) -> String) -> Vec<(Tone, String)> {
    let mut out = vec![];
    // Sent fine: one line, the problem and its "solved" together per channel.
    let (sent, solved_sent) = (latest(c.sent), latest(c.solved_sent));
    let mut ok: Vec<String> = vec![];
    for (id, at, r) in sent.iter().copied() {
        if r.is_ok() {
            let solved = solved_sent.iter().find(|s| s.0 == *id && s.2.is_ok());
            ok.push(match solved {
                Some(s) => format!("{}: problem {}, solved {}", chan(id), when(*at), when(s.1)),
                None => format!("{} {}", chan(id), when(*at)),
            });
        }
    }
    if !ok.is_empty() {
        out.push((Tone::Success, format!("Sent to {}", ok.join(", "))));
    }
    for (id, _, r) in sent.iter().copied() {
        if let Err(e) = r {
            out.push((Tone::Warning, format!("Not sent to {}: {}", chan(id), e.trim_end_matches('.'))));
        }
    }
    for (id, _, r) in solved_sent.iter().copied() {
        if let Err(e) = r {
            out.push((Tone::Warning, format!("\"Solved\" not sent to {}: {}", chan(id), e.trim_end_matches('.'))));
        }
    }
    if !c.sent.is_empty() {
        return out;
    }
    let why = if c.old {
        "Not reported: it was there when watching began."
    } else if !c.named {
        "Not reported: give this cluster a name for reports above; nothing is sent for it until then."
    } else if c.wanted == 0 {
        "Not reported: no channel wants it. On the Channels tab, add one, or pick this cluster and what to tell."
    } else if c.put_aside && !c.gone {
        "Not reported: the Incident Room was switched off, or the demo shown, before it was sent. Send again sends it now."
    } else if c.held {
        "Not reported yet: held back by the hour's limit of messages."
    } else if c.gone {
        "Not reported: it was solved before it was sent."
    } else if !report_named(c.cause) && now - c.first < report::DEADLINE {
        "Not reported yet: waiting for its cause, a minute at most."
    } else {
        "Not reported yet."
    };
    out.push((Tone::Muted, why.into()));
    out
}

/// Is a cause named (not empty, not "no clear cause yet")? (The same rule as `report::named`.)
fn report_named(cause: &str) -> bool {
    let c = cause.trim();
    !c.is_empty() && c != companion::NO_CAUSE
}

/// May "Send again" be offered for a case: open, new since watching began, its cluster has a name and a channel.
pub(super) fn may_send_again(c: &CaseFacts) -> bool {
    !c.gone && !c.old && c.named && c.wanted > 0
}

/// Does a step go under a chip (an index into `CHIPS`)?
pub(super) fn under_chip(chip: usize, step: &Step) -> bool {
    match chip {
        1 => matches!(step, Step::Watching | Step::Opened | Step::Solved),
        2 => matches!(step, Step::Investigated),
        3 => matches!(step, Step::Sent | Step::NotSent(_) | Step::Held),
        4 => matches!(step, Step::NotSent(_) | Step::Held),
        _ => true,
    }
}

/// What a log line says in the column What. `chan` names a channel id.
pub(super) fn what(l: &Line, chan: &dyn Fn(&str) -> String) -> String {
    let to = l.channel.as_deref().map(chan);
    let with = |head: &str| if l.note.is_empty() { head.to_string() } else { format!("{head}: {}", l.note) };
    match &l.step {
        Step::Watching => with("Began watching"),
        Step::Opened => with("Opened a case"),
        Step::Investigated => with("AI investigated it"),
        Step::Sent => match (to, l.note.as_str()) {
            (Some(t), "solved") => format!("Sent \"solved\" to {t}"),
            (Some(t), "") => format!("Sent to {t}"),
            (Some(t), n) => format!("Sent to {t}: {n}"),
            (None, _) => with("Sent"),
        },
        Step::NotSent(why) => {
            let what = if l.note == "solved" { "\"Solved\" not sent" } else { "Not sent" };
            match to {
                Some(t) => format!("{what} to {t}: {}", why.trim_end_matches('.')),
                None => format!("{what}: {}", why.trim_end_matches('.')),
            }
        }
        Step::Held => {
            let h = match to {
                Some(t) => format!("Held back for {t}"),
                None => "Held back".to_string(),
            };
            if l.note.is_empty() {
                format!("{h}: over the hour's limit")
            } else {
                format!("{h}: {}", l.note)
            }
        }
        Step::Solved => if l.note.is_empty() { "Solved".into() } else { format!("Solved {}", l.note) },
    }
}

/// What the AI gets about the Ai-health-agent, for questions asked on its page: which clusters are watched, the
/// cases and the last steps it took, only in Kubedog's own words. Which channel a message went to and why one
/// didn't go stay out (a channel's name or its answer could hold an address); so does a case's earlier AI answer.
/// `watched` is (context, how) per open cluster, `how` as `watched()` gives it.
pub(super) fn agent_facts(cases: &[&Case], watched: &[(String, Option<String>)], log: &[&Line], now: i64, label: &dyn Fn(&str) -> String) -> Vec<(String, Option<Go>)> {
    let mut out: Vec<(String, Option<Go>)> = vec![];
    for (c, how) in watched {
        out.push((match how.as_deref() {
            Some("ai") => format!("Cluster {}: watched, and AI investigates new cases by itself", label(c)),
            Some(_) => format!("Cluster {}: watched with Kubedog's own rules", label(c)),
            None => format!("Cluster {}: not watched", label(c)),
        }, None));
    }
    let open = cases.iter().filter(|c| c.gone.is_none()).count();
    out.push((format!("{open} open case{}, {} solved since Kubedog started", if open == 1 { "" } else { "s" }, cases.len() - open), None));
    // Open ones first, newest first.
    let mut order: Vec<&Case> = cases.to_vec();
    order.sort_by_key(|c| (c.gone.is_some(), -c.first));
    for c in order.into_iter().take(40) {
        let s = &c.sel;
        let at = if s.ns.is_empty() { String::new() } else { format!(" in {}", s.ns) };
        let state = match c.gone {
            Some(g) => format!("solved {}", ops::ago(now, Some(g))),
            None => format!("open since {}", ops::ago(now, Some(c.first))),
        };
        let mut t = format!("Case on {}: {} {}{at}, {state}: {}; likely cause: {}", label(&s.ctx), s.kind.singular(), s.name, c.head, c.cause);
        if c.old {
            t.push_str(" (it was there when watching began)");
        }
        if c.chat.is_some() {
            t.push_str(" (AI investigated it)");
        } else if c.ai_err.is_some() {
            t.push_str(" (AI couldn't investigate it)");
        }
        out.push((t, Some(Go::Object(s.clone()))));
    }
    for l in log.iter().take(40) {
        let what = match &l.step {
            Step::Watching => "began watching".to_string(),
            Step::Opened => format!("opened a case ({})", l.note),
            Step::Investigated => format!("AI investigated it ({})", l.note),
            Step::Sent if l.note == "solved" => "a \"solved\" message went out".to_string(),
            Step::Sent => "a message went out".to_string(),
            Step::NotSent(_) => "a message didn't go out".to_string(),
            Step::Held => "a message was held back over the hour's limit".to_string(),
            Step::Solved => if l.note.is_empty() { "solved".to_string() } else { format!("solved ({})", l.note) },
        };
        let on = if l.ctx.is_empty() { String::new() } else { format!(" on {}", label(&l.ctx)) };
        out.push((format!("Step at {}{on}: {what}{}", utc(l.at), if l.about.is_empty() { String::new() } else { format!(", about {}", l.about) }), None));
    }
    out
}

/// A time as "2026-11-29 10:32 UTC" (the text copied has times that stay right when read later).
pub(super) fn utc(t: i64) -> String {
    let s = t.rem_euclid(86400);
    format!("{} {:02}:{:02} UTC", netmap::iso_date(t), s / 3600, s % 3600 / 60)
}

/// The log as text, for "Copy as text": one line per step, newest first as shown, with only what a `Line` holds.
pub(super) fn log_text(lines: &[&Line], label: &dyn Fn(&str) -> String, chan: &dyn Fn(&str) -> String) -> String {
    let mut out = String::from("When\tCluster\tWhat\tAbout\n");
    for l in lines {
        let c = if l.ctx.is_empty() { "-".to_string() } else { label(&l.ctx) };
        let a = if l.about.is_empty() { "-" } else { &l.about };
        out.push_str(&format!("{}\t{}\t{}\t{}\n", utc(l.at), c, what(l, chan).replace(['\t', '\n'], " "), a));
    }
    out
}

/// Made-up log lines for a picture (KUBEDOG_SHOT_CASES=1), oldest first, about the made-up cases (`companion_shot_cases`
/// in `ctx`) and the given channel ids.
pub(super) fn shot_lines(ctx: &str, now: i64, ch: &[String]) -> Vec<Line> {
    let c0 = ch.first().cloned();
    let c1 = ch.get(1).cloned().or(c0.clone());
    let l = |ago: i64, step: Step, about: &str, note: &str, channel: Option<String>, case: Option<u64>| Line { at: now - ago, ctx: ctx.into(), step, about: about.into(), note: note.into(), channel, case };
    vec![
        l(2400, Step::Watching, "", "1 problem there already (not reported)", None, None),
        l(2390, Step::Opened, "node worker-9", "Not ready (there since watching began)", None, Some(2)),
        l(2100, Step::Opened, "volume claim data-db-2", "Pending", None, Some(3)),
        l(2040, Step::Sent, "volume claim data-db-2", "", c0.clone(), Some(3)),
        l(1500, Step::Held, "4 cases", "more than 10 messages this hour", c1.clone(), None),
        l(420, Step::Opened, "deployment web", "0/3 pods ready", None, Some(0)),
        l(400, Step::Opened, "stateful set db", "2/3 pods ready", None, Some(1)),
        l(360, Step::Investigated, "deployment web", "it answered", None, Some(0)),
        l(355, Step::Sent, "deployment web", "", c0.clone(), Some(0)),
        l(355, Step::Sent, "deployment web", "", c1.clone(), Some(0)),
        l(340, Step::NotSent("nothing answers at that address".into()), "stateful set db", "", c0.clone(), Some(1)),
        l(60, Step::Solved, "volume claim data-db-2", "after 34m", None, Some(3)),
        l(58, Step::Sent, "volume claim data-db-2", "solved", c0, Some(3)),
    ]
}

impl KubedogApp {
    /// The whole page.
    pub(super) fn agent_view(&mut self, ui: &mut Ui) {
        if self.power_off("incident") {
            self.header(ui, false, None, false);
            self.room_strip(ui);
            said(ui, "The Ai Agent is part of the Incident Room, which is switched off in Settings > Superpowers: nothing is watched or sent.", TEXT_SUBTLE());
            return;
        }
        self.agent_shot();
        self.header(ui, false, Some("Incident Room".into()), false);
        self.room_strip(ui);
        if self.view != View::Agent {
            return;
        }
        let mut tab = self.agent.tab.min(TABS.len() - 1);
        ui.horizontal(|ui| tab_strip(ui, &TABS, &mut tab));
        self.agent.tab = tab;
        ui.add_space(8.0);
        // The Channels tab shows hosts, mail addresses and phone numbers: those are values for the AI.
        aipage::class(if tab == 2 { aifacts::Class::Value } else { aifacts::Class::State });
        let mut go: Option<Go> = None;
        // The box for questions stays at the bottom, as high as it needs; the page scrolls above it.
        egui::Panel::bottom("agent-ask").frame(Frame::new()).resizable(false).show_inside(ui, |ui| {
            aipage::class(aifacts::Class::State);
            self.agent_ask(ui);
        });
        aipage::class(if tab == 2 { aifacts::Class::Value } else { aifacts::Class::State });
        self.page_scroll().id_salt(("agent", tab)).show(ui, |ui| {
            go = match tab {
                0 => self.agent_cases(ui),
                1 => self.agent_did(ui),
                3 => self.agent_work(ui),
                _ => {
                    said(ui, "It watches while Kubedog is open on this computer. Cases are forgotten when Kubedog closes.", TEXT_PLACEHOLDER());
                    ui.add_space(6.0);
                    self.channels_tab(ui);
                    None
                }
            };
            ui.add_space(20.0);
        });
        aipage::class(aifacts::Class::State);
        if let Some(g) = go {
            self.go_to(g);
        }
    }

    /// The box under the page: a question about the cases and what the agent did. It goes to the chat that
    /// follows the page (the panel on the right), so the same rules hold as for every other question.
    fn agent_ask(&mut self, ui: &mut Ui) {
        if self.screenshot.is_some() && self.agent.ask.is_empty() {
            self.agent.ask = std::env::var("KUBEDOG_SHOT_TYPED").unwrap_or_default();
        }
        if !self.prefs.ai.on {
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                said(ui, "Turn AI on to ask about the cases here.", TEXT_SUBTLE());
                if button(ui, "Settings > AI", false, false) {
                    self.settings_section = "AI";
                    self.navigate(View::Settings, None);
                }
            });
            return;
        }
        // Which AIs are on this computer, so the box can say who answers. For pictures: made up, nothing is looked at.
        if self.screenshot.is_some() && self.ai.seen.is_none() && std::env::var("KUBEDOG_SHOT_AI").is_ok() {
            self.ai.seen = Some(ai::made_up());
        }
        self.ai_look(false);
        let wait = self.ai_here_waits();
        let mut text = std::mem::take(&mut self.agent.ask);
        let hint = wait.unwrap_or("Ask about the cases: what broke, why it keeps coming back, what to check");
        if wait.is_some() && self.ai.hidden {
            ui.horizontal(|ui| {
                said(ui, wait.unwrap_or(""), TEXT_SUBTLE());
                if button(ui, "Show the chat", false, false) {
                    self.ai.hidden = false;
                }
            });
        }
        ui.add_space(6.0);
        let go = ui.add_enabled_ui(wait.is_none(), |ui| aichat::ask_box(ui, "agent-ask", &mut text, hint, u(1150.0), |ui| self.agent_answers(ui))).inner;
        ui.add_space(8.0);
        if go && wait.is_none() {
            self.ai_ask_here(text.trim().to_string());
        } else {
            self.agent.ask = text;
        }
    }

    /// In the question box: the AI that will answer and its model, to choose as in the chat's panel (the same
    /// choice, kept the same way: Settings > AI shows it too). What may be sent there is still decided, and shown,
    /// before anything goes. Drawn from right to left.
    fn agent_answers(&mut self, ui: &mut Ui) {
        if self.ai.seen.is_none() {
            return;
        }
        // The clusters a question from here is about, as `ai_go_on` takes them: the page's, and those of the chat
        // it would go on in. So the box names the AI the question really goes to.
        let mut shown: Vec<String> = self.active.iter().filter(|c| self.ctx_shown(c)).cloned().collect();
        for x in self.ai.chat.iter().filter(|c| c.work() != ai::Work::Agent).flat_map(|c| &c.facts.ctxs) {
            if !shown.contains(x) {
                shown.push(x.clone());
            }
        }
        match self.ai_route(&shown, ai::Work::Chat) {
            Ok(t) => {
                if t.id != "command" && self.prefs.ai.cluster_model(&shown) {
                    ui.add(egui::Label::new(RichText::new(&t.model).size(z(13.0)).color(TEXT_DEFAULT())).truncate()).on_hover_text("This cluster's own model: chosen in Settings > AI, under Per cluster.");
                } else if t.id != "command" {
                    let was = self.prefs.ai.model_for(t.id, ai::Work::Chat);
                    let mut m = was.clone();
                    let list = self.ai_models(t.id);
                    let w = (ui.available_width() - u(120.0)).clamp(u(90.0), u(230.0));
                    if self.model_menu(ui, "agent", t.id, &mut m, &list, w) {
                        self.ai_fetch(t.id);
                    }
                    if m != was {
                        self.prefs.ai.set_model_for(t.id, ai::Work::Chat, &m);
                        self.save();
                    }
                }
                ui.label(RichText::new(ai::label(t.id)).size(z(13.0)).color(TEXT_MUTED())).on_hover_text("Answers the questions asked here. Which AI is used is chosen in Settings > AI.");
            }
            Err(e) => {
                ui.add(egui::Label::new(RichText::new(&e).size(z(12.5)).color(TEXT_SUBTLE())).truncate()).on_hover_text(e);
            }
        }
    }

    /// The channel ids' names, for the log and the cards.
    fn chan_names(&self) -> impl Fn(&str) -> String + '_ {
        |id: &str| chan_label(&self.prefs.channels, id)
    }

    /// Tab Cases: the heading, a row per open cluster, the cases and where each was reported. Returns where to go
    /// when something was clicked.
    pub(super) fn agent_cases(&mut self, ui: &mut Ui) -> Option<Go> {
        let now = kube::now_secs();
        let airgapped = self.airgapped();
        let watched: Vec<(String, Option<String>)> = self.active.iter().filter(|c| self.watched(c).is_some()).map(|c| (ctx_label(c), report::short_name(&self.prefs.report_names, c))).collect();
        let open = self.companion.cases.iter().filter(|c| c.gone.is_none()).count();
        let first_look = self.active.iter().any(|c| self.watched(c).is_some() && !self.companion.started.contains(c));
        let log: Vec<&Line> = self.companion.log.iter().collect();
        let (tone, head, sub) = heading(open, &watched, sent_since(&log, now - 86400), first_look);
        face::show(ui, &Face { tone, head, sub, notes: vec![], pills: vec![], facts: vec![] }, Side::None);
        ui.add_space(8.0);
        card(ui, |ui| {
            pg::panel(ui, "Clusters", "how each open cluster is watched, and where it reports to");
            for (i, c) in self.active.clone().into_iter().enumerate() {
                if i > 0 {
                    ui.separator();
                }
                self.agent_cluster(ui, &c, now, airgapped);
            }
            if self.active.is_empty() {
                said(ui, "No cluster is open.", TEXT_SUBTLE());
            }
        });
        ui.add_space(6.0);
        said(ui, "It watches while Kubedog is open on this computer. Cases are forgotten when Kubedog closes.", TEXT_PLACEHOLDER());
        ui.add_space(6.0);
        self.companion_view(ui)
    }

    /// One open cluster: its switch, its short name for reports, its last look, its open cases and its channels.
    fn agent_cluster(&mut self, ui: &mut Ui, c: &str, now: i64, airgapped: bool) {
        let how = self.watched(c).map(String::from);
        ui.horizontal_wrapped(|ui| {
            let (d, _) = ui.allocate_exact_size(egui::vec2(u(8.0), u(8.0)), Sense::hover());
            ui.painter().circle_filled(d.center(), u(3.5), context_color(c));
            ui.label(RichText::new(ctx_label(c)).size(z(13.5)).color(TEXT_DEFAULT()));
            ui.add_space(8.0);
            for (t, v) in [("Off", None), ("Watch", Some("watch")), ("Watch, and let AI investigate", Some("ai"))] {
                if v == Some("ai") && !self.prefs.ai.on {
                    continue;
                }
                if chip_button(ui, t, how.as_deref() == v) && self.screenshot.is_none() {
                    self.companion_set(c, v);
                }
            }
        });
        // The short name for reports: typed here, kept only once it's right. Never filled in from the context.
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Name for reports").size(z(12.5)).color(TEXT_SUBTLE()));
            let kept = self.prefs.report_names.get(c).cloned().unwrap_or_default();
            let mut t = self.agent.typing.get(c).cloned().unwrap_or_else(|| kept.clone());
            let r = ui.add(egui::TextEdit::singleline(&mut t).hint_text("like shop-prod").font(FontId::proportional(z(13.0))).desired_width(u(160.0)));
            if r.changed() {
                self.agent.typing.insert(c.to_string(), t.clone());
                self.agent.bad.remove(c);
            }
            if r.lost_focus() && self.screenshot.is_none() {
                match report::name_ok(&t, c) {
                    Ok(n) => {
                        self.agent.typing.remove(c);
                        if n != kept {
                            if n.is_empty() {
                                self.prefs.report_names.remove(c);
                            } else {
                                self.prefs.report_names.insert(c.to_string(), n);
                            }
                            self.save();
                        }
                    }
                    Err(e) => {
                        self.agent.bad.insert(c.to_string(), e);
                    }
                }
            }
            // A name kept from before (prefs.json, a settings file) is checked the same way as one typed.
            let unusable = report::name_ok(&kept, c).err();
            if let Some(e) = self.agent.bad.get(c).or(unusable.as_ref()) {
                ui.label(RichText::new(e).size(z(12.5)).color(WARNING()));
            } else if kept.is_empty() {
                ui.label(RichText::new("give this cluster a name for reports: nothing is sent for it").size(z(12.5)).color(WARNING()));
            } else {
                ui.label(RichText::new("only this name goes out, never the cluster's address or account").size(z(12.0)).color(TEXT_PLACEHOLDER()));
            }
        });
        let open = self.companion.cases.iter().filter(|x| x.sel.ctx == c && x.gone.is_none()).count();
        let look = match (how.is_some(), self.companion.last_look.get(c)) {
            (false, _) => "not watched".to_string(),
            (true, Some(t)) => format!("last look {}", ops::ago(now, Some(*t))),
            (true, None) => "no look yet".to_string(),
        };
        let to: Vec<String> = reports_to(&self.prefs.channels, c, airgapped).iter().map(|ch| chan_label(&self.prefs.channels, &ch.id)).collect();
        let to = if to.is_empty() { "no channel".to_string() } else { to.join(", ") };
        // Channel names can be mail addresses: values for the AI.
        aipage::class(aifacts::Class::Value);
        said(ui, &format!("{look}; {}; reports to {to}", many(open as i64, "open case")), TEXT_MUTED());
        aipage::class(aifacts::Class::State);
    }

    /// Inside each case's card on the Cases tab (drawn by `companion_view`), after what was found and before its
    /// buttons: where the case was reported, or why it wasn't, and "Send again" (`report_again`). Returns where to
    /// go when something was clicked.
    pub(super) fn case_extra(&mut self, ui: &mut Ui, case_id: u64) -> Option<Go> {
        let airgapped = self.airgapped();
        let Some(c) = self.companion.cases.iter().find(|c| c.id == case_id) else { return None };
        let ctx = c.sel.ctx.clone();
        let held = c.sent.is_empty() && self.companion.log.iter().any(|l| l.case == Some(case_id) && l.step == Step::Held);
        let f = CaseFacts { old: c.old, put_aside: c.report_old, first: c.first, cause: &c.cause, gone: c.gone.is_some(), sent: &c.sent, solved_sent: &c.solved_sent, named: report::short_name(&self.prefs.report_names, &ctx).is_some(), wanted: wanting(&self.prefs.channels, &report::facts(c), airgapped), held };
        let now = kube::now_secs();
        let names = self.chan_names();
        let lines = case_lines(&f, now, &names, &|t| ops::ago(now, Some(t)));
        let again = may_send_again(&f);
        drop(names);
        ui.add_space(4.0);
        aipage::class(aifacts::Class::Value);
        let col = |t: &Tone| match t {
            Tone::Success => TEXT_MUTED(),
            Tone::Warning => WARNING(),
            _ => TEXT_PLACEHOLDER(),
        };
        let n = lines.len();
        for (t, text) in lines.iter().take(n.saturating_sub(1)) {
            said(ui, text, col(t));
        }
        // The last line, with "Send again" next to it.
        let mut click = false;
        ui.horizontal_wrapped(|ui| {
            if let Some((t, text)) = lines.last() {
                ui.add(egui::Label::new(RichText::new(text).size(z(12.5)).color(col(t))).wrap());
            }
            if again {
                click = button(ui, "Send again", false, false);
            }
        });
        aipage::class(aifacts::Class::State);
        if click && self.screenshot.is_none() {
            self.report_again(case_id);
        }
        None
    }

    /// Tab What it did: the log (`self.companion.log`), newest first, with its chips and "Copy as text". Returns
    /// where to go when something was clicked.
    pub(super) fn agent_did(&mut self, ui: &mut Ui) -> Option<Go> {
        said(ui, "It watches while Kubedog is open on this computer. Cases are forgotten when Kubedog closes.", TEXT_PLACEHOLDER());
        ui.add_space(6.0);
        let chip = self.agent.chip.min(CHIPS.len() - 1);
        let mut copy = false;
        ui.horizontal_wrapped(|ui| {
            for (i, t) in CHIPS.iter().enumerate() {
                if chip_button(ui, t, chip == i) {
                    self.agent.chip = i;
                }
            }
            ui.add_space(12.0);
            copy = button(ui, "Copy as text", false, false);
        });
        ui.add_space(6.0);
        let now = kube::now_secs();
        let lines: Vec<&Line> = self.companion.log.iter().rev().filter(|l| under_chip(chip, &l.step)).collect();
        let names = self.chan_names();
        if copy {
            ui.ctx().copy_text(log_text(&lines, &|c| ctx_label(c), &names));
        }
        let items: Vec<Item> = lines
            .iter()
            .map(|l| {
                let tone = match l.step {
                    Step::NotSent(_) | Step::Held => Tone::Warning,
                    // (Not Danger: the table colours a bad row's second column, the cluster.)
                    Step::Opened => Tone::Info,
                    Step::Solved | Step::Sent => Tone::Success,
                    _ => Tone::Muted,
                };
                let c = if l.ctx.is_empty() { "-".to_string() } else { ctx_label(&l.ctx) };
                let w = what(l, &names);
                Item::new(tone, vec![ops::ago(now, Some(l.at)), c.clone(), w.clone(), if l.about.is_empty() { "-".into() } else { l.about.clone() }]).tip(format!("{}\n{c}\n{w}\n{}", utc(l.at), l.about))
            })
            .collect();
        drop(names);
        let none = if self.companion.log.is_empty() { "Nothing yet: it begins when a cluster is watched." } else { "Nothing under this chip." };
        // Channel names can be mail addresses: values for the AI.
        aipage::class(aifacts::Class::Value);
        let go = ops::table(ui, "What it did", "newest first", &[("When", 0.9), ("Cluster", 1.2), ("What", 4.0), ("About", 1.7)], &items, report::LOG_MAX, none);
        aipage::class(aifacts::Class::State);
        said(ui, "Kept while Kubedog is open; the last 500 lines.", TEXT_PLACEHOLDER());
        go
    }

    /// The board: every look the AI took at a case, newest first. Nothing is read or asked for it.
    fn agent_work(&mut self, ui: &mut Ui) -> Option<Go> {
        let now = kube::now_secs();
        let (running, ai_on) = (self.companion_running(), self.prefs.ai.on);
        let mut rows: Vec<(i64, Item)> = vec![];
        let mut tones = vec![];
        for c in &self.companion.cases {
            let w = WorkFacts { began: c.work.as_ref().map(|w| w.began), ended: c.work.as_ref().and_then(|w| w.ended), running: running == Some(c.id), answered: c.chat.is_some(), err: c.ai_err.as_deref(), old: c.old, gone: c.gone.is_some(), how: self.watched(&c.sel.ctx), ai_on };
            let Some((tone, state, took)) = work_state(&w, now) else { continue };
            let by = c.work.as_ref().map(|w| if w.by.is_empty() { "not known".to_string() } else { w.by.clone() }).unwrap_or("-".into());
            let at = w.began.unwrap_or(c.first);
            let about = super::companion::about(&c.sel);
            let cl = ctx_label(&c.sel.ctx);
            let mut it = Item::new(tone, vec![ops::ago(now, Some(at)), cl.clone(), about.clone(), state.clone(), took.clone(), by.clone()]).tip(format!("{}\n{cl}\n{about}\n{state}\nTook: {took}\nAI: {by}", utc(at)));
            it.go = Some(Go::Object(c.sel.clone()));
            tones.push(tone);
            rows.push((at, it));
        }
        rows.sort_by_key(|r| std::cmp::Reverse(r.0));
        let items: Vec<Item> = rows.into_iter().map(|r| r.1).collect();
        said(ui, "Every look the AI took at a case by itself. Questions you ask are in the chat, not here.", TEXT_PLACEHOLDER());
        ui.add_space(6.0);
        let none = if !ai_on {
            "AI is off (Settings > AI), so nothing is investigated."
        } else if !self.prefs.ai.watch.values().any(|w| w == "ai") {
            "No cluster is watched with the AI: choose \"Watch, and let AI investigate\" for a cluster on the Cases tab."
        } else {
            "Nothing yet: the AI looks at a new problem once it has stayed for 20 seconds."
        };
        // An AI's own words for why it couldn't, and model names: values for the AI that reads this page.
        aipage::class(aifacts::Class::Value);
        let go = ops::table(ui, "Investigations", &work_heading(&tones), &[("When", 1.0), ("Cluster", 1.0), ("About", 1.6), ("State", 2.8), ("Took", 0.8), ("AI", 1.4)], &items, 200, none);
        aipage::class(aifacts::Class::State);
        said(ui, "Kept while Kubedog is open.", TEXT_PLACEHOLDER());
        go
    }

    /// For a picture (KUBEDOG_SHOT_CASES=1): once the made-up cases are there, the rest of what the page shows,
    /// in memory only: the first cluster watched with a name for reports, a last look, where the cases went, and
    /// log lines. Two made-up channels when there are none yet. Nothing is saved, nothing sent, no keychain.
    fn agent_shot(&mut self) {
        if self.agent.shot || self.screenshot.is_none() || std::env::var("KUBEDOG_SHOT_CASES").is_err() || self.companion.cases.is_empty() {
            return;
        }
        self.agent.shot = true;
        let (ctx, now) = (self.companion.cases[0].sel.ctx.clone(), kube::now_secs());
        self.prefs.ai.watch.entry(ctx.clone()).or_insert_with(|| "watch".into());
        self.prefs.report_names.entry(ctx.clone()).or_insert_with(|| "shop".into());
        self.companion.started.insert(ctx.clone());
        self.companion.last_look.insert(ctx.clone(), now - 40);
        if self.prefs.channels.is_empty() {
            let mk = |id: &str, kind, name: &str, host: &str| Channel { id: id.into(), kind, name: name.into(), host: host.into(), ..Default::default() };
            self.prefs.channels = vec![mk("shot-a", report::ChannelKind::Slack, "#ops-alerts", "hooks.slack.com"), mk("shot-b", report::ChannelKind::Email, "ops@example.com", "mail.example.com")];
            self.prefs.channels[0].minor = true;
        }
        let ids: Vec<String> = self.prefs.channels.iter().map(|c| c.id.clone()).collect();
        let (a, b) = (ids[0].clone(), ids.get(1).cloned().unwrap_or(ids[0].clone()));
        for c in self.companion.cases.iter_mut() {
            match c.id {
                0 => c.sent = vec![(a.clone(), now - 355, Ok(())), (b.clone(), now - 355, Ok(()))],
                1 => c.sent = vec![(a.clone(), now - 340, Err("nothing answers at that address.".into()))],
                3 => {
                    c.sent = vec![(a.clone(), now - 2040, Ok(()))];
                    c.solved_sent = vec![(a.clone(), now - 58, Ok(()))];
                }
                _ => {}
            }
        }
        if self.companion.log.is_empty() {
            for l in shot_lines(&ctx, now, &ids) {
                self.agent_log(l);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_for_pictures() {
        assert_eq!((shot_tab("cases"), shot_tab("did"), shot_tab("channels"), shot_tab("2"), shot_tab("6")), (Some(0), Some(1), Some(2), Some(2), None));
        assert_eq!((shot_tab("work"), shot_tab("3"), TABS.len()), (Some(3), Some(3), 4));
    }

    #[test]
    fn the_board_of_the_ais_work() {
        let base = WorkFacts { began: None, ended: None, running: false, answered: false, err: None, old: false, gone: false, how: Some("ai"), ai_on: true };
        // Running: how long so far.
        let s = work_state(&WorkFacts { began: Some(100), running: true, ..base }, 112).unwrap();
        assert_eq!((s.0, s.1.as_str(), s.2.as_str()), (Tone::Info, "Running", "12s so far"));
        // Answered and failed, with how long it took.
        let s = work_state(&WorkFacts { began: Some(100), ended: Some(118), answered: true, ..base }, 900).unwrap();
        assert_eq!((s.0, s.1.as_str(), s.2.as_str()), (Tone::Success, "Answered", "18s"));
        let s = work_state(&WorkFacts { began: Some(100), ended: Some(102), err: Some("Its usage limit is reached."), ..base }, 900).unwrap();
        assert_eq!((s.0, s.2.as_str()), (Tone::Warning, "2s"));
        assert!(s.1.starts_with("Couldn't: Its usage"));
        // A time that isn't known is said so, never made up.
        assert_eq!(work_state(&WorkFacts { answered: true, ..base }, 900).unwrap().2, "not known");
        // Taken on in the chat: still on the board.
        assert!(work_state(&WorkFacts { began: Some(1), ended: Some(5), ..base }, 900).unwrap().1.contains("taken on"));
        // Not looked at, and why.
        assert!(work_state(&base, 900).unwrap().1.starts_with("Waits its turn"));
        assert!(work_state(&WorkFacts { old: true, ..base }, 900).unwrap().1.contains("when watching began"));
        assert!(work_state(&WorkFacts { gone: true, ..base }, 900).unwrap().1.contains("went away"));
        assert!(work_state(&WorkFacts { ai_on: false, ..base }, 900).unwrap().1.contains("AI is off"));
        // A cluster watched without the AI has no line, unless the AI did look once.
        assert!(work_state(&WorkFacts { how: Some("watch"), ..base }, 900).is_none());
        assert!(work_state(&WorkFacts { how: None, began: Some(1), ended: Some(2), answered: true, ..base }, 900).is_some());
        assert_eq!(work_heading(&[Tone::Info, Tone::Success, Tone::Success, Tone::Warning, Tone::Muted]), "1 running, 2 answered, 1 failed, 1 not looked at");
        assert_eq!(work_heading(&[]), "No investigations");
    }

    #[test]
    fn names_for_reports() {
        let name_ok = |t: &str| report::name_ok(t, "admin@shop.192.0.2.10:6443");
        assert_eq!(name_ok(" shop-prod "), Ok("shop-prod".into()));
        assert_eq!(name_ok("web_1.v2"), Ok("web_1.v2".into()));
        assert_eq!(name_ok("eu-1.prod"), Ok("eu-1.prod".into()));
        assert_eq!(name_ok("2024"), Ok("2024".into()));
        assert_eq!(name_ok("  "), Ok(String::new()));
        // Never an address or an account.
        for bad in ["admin@shop-prod", "192.0.2.10:6443", "https://192.0.2.10", "shop prod", "shop/prod", "shöp", &"a".repeat(33)] {
            assert!(name_ok(bad).is_err(), "{bad}");
        }
        assert!(name_ok(&"a".repeat(32)).is_ok());
        // Nor what looks like a host or an IP address, nor the context's own name.
        for bad in ["192.0.2.10", "10.0.0", "shop.example.com", "web.example.edu", "web_1.eu", "API.Shop.IO", "kube.internal", "nas.local"] {
            assert!(name_ok(bad).unwrap_err().contains("host"), "{bad}");
        }
        assert!(report::name_ok("shop-prod", "shop-prod").unwrap_err().contains("context"));
        assert!(report::name_ok("Shop-Prod", "shop-prod").is_err());
        let mut kept = HashMap::new();
        kept.insert("shop-prod".to_string(), "shop-prod".to_string());
        assert_eq!(report::short_name(&kept, "shop-prod"), None);
        // A name kept from before (prefs.json, an imported file) is checked the same way when it's used.
        let mut kept = HashMap::new();
        kept.insert("ctx".to_string(), "admin@shop-prod".to_string());
        assert_eq!(report::short_name(&kept, "ctx"), None);
        kept.insert("ctx".to_string(), "a".repeat(33));
        assert_eq!(report::short_name(&kept, "ctx"), None);
        kept.insert("ctx".to_string(), " shop-prod ".to_string());
        assert_eq!(report::short_name(&kept, "ctx").as_deref(), Some("shop-prod"));
    }

    fn ch(id: &str, on: bool, ctxs: &[&str], kind: report::ChannelKind) -> Channel {
        Channel { id: id.into(), kind, name: format!("#{id}"), on, ctxs: ctxs.iter().map(|s| s.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn where_a_cluster_reports() {
        use report::ChannelKind::*;
        let l = vec![ch("all", true, &[], Slack), ch("off", false, &[], Slack), ch("prod", true, &["shop-prod"], Email), ch("test", true, &["shop-test"], Mattermost), ch("sig", true, &[], Signal)];
        let ids = |v: Vec<&Channel>| v.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(reports_to(&l, "shop-prod", false)), vec!["all", "prod", "sig"]);
        assert_eq!(ids(reports_to(&l, "shop-test", false)), vec!["all", "test", "sig"]);
        // Paused by Air-gapped: not where it reports to.
        assert_eq!(ids(reports_to(&l, "shop-prod", true)), vec!["all", "prod"]);
        // Not quite right only for channels that tell about it.
        let f = |tone: Tone, head: &str, ns: &str| report::Facts { id: 1, ctx: "shop-prod".into(), tone, old: false, put_aside: false, first: 0, gone: None, cause: String::new(), kind: Kind::Deployments, ns: ns.into(), name: "web".into(), head: head.into() };
        let (broken, short, paused) = (f(Tone::Danger, "0/3 pods ready", "shop"), f(Tone::Warning, "2/3 pods ready", "shop"), f(Tone::Warning, "3/3 pods ready", "shop"));
        assert_eq!(wanting(&l, &broken, false), 3);
        assert_eq!(wanting(&l, &short, false), 0);
        let mut m = l.clone();
        m[0].minor = true;
        m[2].broken = false;
        assert_eq!((wanting(&m, &short, false), wanting(&m, &broken, false)), (1, 2));
        // Critical and availability: what runs short, not a paused rollout with all ready; namespaces count.
        m[0].avail = true;
        assert_eq!((wanting(&m, &short, false), wanting(&m, &paused, false)), (1, 0));
        m[0].ns = vec!["!shop".into()];
        assert_eq!(wanting(&m, &short, false), 0);
        assert_eq!(wanting(&m, &f(Tone::Warning, "2/3 pods ready", "data"), false), 1);
        assert_eq!(chan_label(&l, "prod"), "#prod (Email)");
        assert_eq!(chan_label(&l, "gone"), "a removed channel");
    }

    #[test]
    fn the_heading() {
        let w = vec![("admin@192.0.2.10".to_string(), None), ("shop-test-ctx".to_string(), Some("shop-test".to_string()))];
        let (t, h, s) = heading(2, &w, 3, false);
        assert_eq!((t, h.as_str()), (Tone::Warning, "2 open cases"));
        assert_eq!(s, "watching admin@192.0.2.10 (no name for reports), shop-test; 3 messages sent in the last 24 hours");
        assert_eq!(heading(0, &[], 0, false).1, "The Ai-health-agent is off");
        assert_eq!(heading(0, &w, 0, true).1, "Having a first look");
        assert_eq!(heading(0, &w, 1, false).0, Tone::Success);
        let l = shot_lines("c", 10_000, &["a".into()]);
        let r: Vec<&Line> = l.iter().collect();
        assert_eq!(sent_since(&r, 10_000 - 400), 3);
    }

    #[test]
    fn what_a_card_says() {
        let chan = |id: &str| format!("#{id}");
        let when = |t: i64| format!("at {t}");
        let ok: Vec<(String, i64, Result<(), String>)> = vec![("a".into(), 100, Ok(())), ("b".into(), 101, Ok(())), ("c".into(), 102, Err("nothing answers at that address.".into()))];
        let solved = vec![("a".to_string(), 200, Ok(()))];
        let base = CaseFacts { old: false, put_aside: false, first: 50, cause: "", gone: false, sent: &[], solved_sent: &[], named: true, wanted: 1, held: false };
        let f = CaseFacts { sent: &ok, solved_sent: &solved, ..base };
        assert_eq!(case_lines(&f, 300, &chan, &when), vec![(Tone::Success, "Sent to #a: problem at 100, solved at 200, #b at 101".into()), (Tone::Warning, "Not sent to #c: nothing answers at that address".into())]);
        // Sent again: only the last try per channel counts.
        let again: Vec<(String, i64, Result<(), String>)> = vec![("a".into(), 100, Err("it answered 404.".into())), ("b".into(), 101, Ok(())), ("a".into(), 150, Ok(()))];
        assert_eq!(case_lines(&CaseFacts { sent: &again, ..base }, 300, &chan, &when), vec![(Tone::Success, "Sent to #a at 150, #b at 101".into())]);
        let worse: Vec<(String, i64, Result<(), String>)> = vec![("a".into(), 100, Ok(())), ("a".into(), 150, Err("it answered 404.".into()))];
        assert_eq!(case_lines(&CaseFacts { sent: &worse, ..base }, 300, &chan, &when), vec![(Tone::Warning, "Not sent to #a: it answered 404".into())]);
        let why = |f: CaseFacts, now: i64| case_lines(&f, now, &chan, &when)[0].1.clone();
        let base = || CaseFacts { old: false, put_aside: false, first: 50, cause: "", gone: false, sent: &[], solved_sent: &[], named: true, wanted: 1, held: false };
        assert!(why(CaseFacts { old: true, named: false, ..base() }, 60).contains("there when watching began"));
        assert!(why(CaseFacts { named: false, ..base() }, 60).contains("give this cluster a name for reports"));
        assert!(why(CaseFacts { wanted: 0, ..base() }, 60).contains("no channel wants it"));
        assert!(why(CaseFacts { held: true, ..base() }, 60).contains("hour's limit"));
        assert!(why(base(), 60).contains("waiting for its cause"));
        assert!(why(CaseFacts { cause: companion::NO_CAUSE, ..base() }, 60).contains("waiting for its cause"));
        assert_eq!(why(CaseFacts { cause: "It runs out of memory", ..base() }, 60), "Not reported yet.");
        assert_eq!(why(base(), 50 + report::DEADLINE), "Not reported yet.");
        // Send again: only for an open, new case that can go somewhere.
        assert!(may_send_again(&base()));
        assert!(!may_send_again(&CaseFacts { old: true, ..base() }) && !may_send_again(&CaseFacts { gone: true, ..base() }));
        assert!(!may_send_again(&CaseFacts { named: false, ..base() }) && !may_send_again(&CaseFacts { wanted: 0, ..base() }));
    }

    #[test]
    fn chips() {
        let all = [Step::Watching, Step::Opened, Step::Investigated, Step::Sent, Step::NotSent("x".into()), Step::Held, Step::Solved];
        let under = |c: usize| all.iter().filter(|s| under_chip(c, s)).cloned().collect::<Vec<_>>();
        assert_eq!(under(0), all.to_vec());
        assert_eq!(under(1), vec![Step::Watching, Step::Opened, Step::Solved]);
        assert_eq!(under(2), vec![Step::Investigated]);
        assert_eq!(under(3), vec![Step::Sent, Step::NotSent("x".into()), Step::Held]);
        assert_eq!(under(4), vec![Step::NotSent("x".into()), Step::Held]);
        assert_eq!(CHIPS.len(), 5);
    }

    #[test]
    fn the_log_as_text() {
        let chan = |id: &str| format!("#{id} (Slack)");
        let label = |c: &str| format!("[{c}]");
        let mk = |at, step, about: &str, note: &str, channel: Option<&str>| Line { at, ctx: "shop-prod".into(), step, about: about.into(), note: note.into(), channel: channel.map(String::from), case: None };
        let l = [
            mk(1_764_412_320, Step::Sent, "volume claim data-db-2", "solved", Some("a")),
            mk(1_764_412_320, Step::NotSent("nothing answers at that address.".into()), "stateful set db", "", Some("a")),
            mk(1_764_412_260, Step::Opened, "deployment web", "0/3 pods ready", None),
            Line { at: 0, ctx: String::new(), step: Step::Held, about: String::new(), note: String::new(), channel: Some("b".into()), case: None },
        ];
        let r: Vec<&Line> = l.iter().collect();
        assert_eq!(
            log_text(&r, &label, &chan),
            "When\tCluster\tWhat\tAbout\n\
             2025-11-29 10:32 UTC\t[shop-prod]\tSent \"solved\" to #a (Slack)\tvolume claim data-db-2\n\
             2025-11-29 10:32 UTC\t[shop-prod]\tNot sent to #a (Slack): nothing answers at that address\tstateful set db\n\
             2025-11-29 10:31 UTC\t[shop-prod]\tOpened a case: 0/3 pods ready\tdeployment web\n\
             1970-01-01 00:00 UTC\t-\tHeld back for #b (Slack): over the hour's limit\t-\n"
        );
        assert_eq!(what(&mk(0, Step::Watching, "", "", None), &chan), "Began watching");
        assert_eq!(what(&mk(0, Step::Solved, "", "after 34m", None), &chan), "Solved after 34m");
        assert_eq!(what(&mk(0, Step::Investigated, "", "it answered", None), &chan), "AI investigated it: it answered");
        assert_eq!(what(&mk(0, Step::Sent, "", "", Some("a")), &chan), "Sent to #a (Slack)");
    }

    #[test]
    fn made_up_lines_for_a_picture() {
        let l = shot_lines("c", 10_000, &["a".into(), "b".into()]);
        assert!(l.windows(2).all(|w| w[0].at <= w[1].at));
        assert!(l.iter().all(|x| x.ctx == "c"));
        for c in 0..CHIPS.len() {
            assert!(l.iter().any(|x| under_chip(c, &x.step)), "chip {c}");
        }
    }

    #[test]
    fn what_the_ai_gets_about_the_agent() {
        let sel = |name: &str, ns: &str| Selected { ctx: "shop-prod".into(), kind: Kind::Deployments, ns: ns.into(), name: name.into() };
        let mut solved = Case::for_test(1, sel("cache", "shop"), Tone::Danger, "0/1 pods ready", "It runs out of memory", 100, false);
        solved.gone = Some(900);
        let open = Case::for_test(2, sel("web", "shop"), Tone::Danger, "0/3 pods ready", "no clear cause yet", 400, true);
        let cases = [&solved, &open];
        let watched = vec![("shop-prod".to_string(), Some("ai".to_string())), ("lab".to_string(), None)];
        let mk = |at, step, note: &str, channel: Option<&str>| Line { at, ctx: "shop-prod".into(), step, about: "deployment web".into(), note: note.into(), channel: channel.map(String::from), case: Some(2) };
        let log = [mk(950, Step::NotSent("nothing answers at hooks.example.com.".into()), "", Some("ops")), mk(940, Step::Sent, "", Some("ops")), mk(400, Step::Opened, "0/3 pods ready", None)];
        let log: Vec<&Line> = log.iter().collect();
        let f = agent_facts(&cases, &watched, &log, 1000, &|c: &str| format!("[{c}]"));
        let all: Vec<&str> = f.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(all[0], "Cluster [shop-prod]: watched, and AI investigates new cases by itself");
        assert_eq!(all[1], "Cluster [lab]: not watched");
        assert_eq!(all[2], "1 open case, 1 solved since Kubedog started");
        // Open ones first.
        assert!(all[3].starts_with("Case on [shop-prod]: deployment web in shop, open since 10m ago: 0/3 pods ready; likely cause: no clear cause yet") && all[3].contains("there when watching began"), "{}", all[3]);
        assert!(all[4].contains("cache in shop, solved 1m 40s ago") || all[4].contains("cache in shop, solved"), "{}", all[4]);
        assert!(matches!(&f[3].1, Some(Go::Object(s)) if s.name == "web"));
        assert!(all.contains(&"Step at 1970-01-01 00:15 UTC on [shop-prod]: a message didn't go out, about deployment web"), "{all:?}");
        assert!(all.iter().any(|t| t.contains("opened a case (0/3 pods ready)")));
        // A channel's name and its answer never go along.
        assert!(!all.iter().any(|t| t.contains("ops") || t.contains("example.com")), "{all:?}");
        assert_eq!(f.len(), 3 + 2 + 3);
    }
}
