//! The companion: watches the open clusters with Kubedog's own rules, from the lists the Incident Room
//! reads anyway, and opens a case for each problem that stays. Off until it's switched on per cluster.

use super::aichat::{answer, Chat};
use super::face::many;
use super::podxray::Go;
use super::work::{name_of, said};
use super::*;
use std::collections::VecDeque;

/// Seconds a problem has to stay before it's a case: broken, and not quite right.
const STAYS: (i64, i64) = (45, 300);
/// A moment for its pods and events to be read before an AI looks at it.
const READ: i64 = 20;

/// The cause while none is named yet (see `report::named`).
pub(super) const NO_CAUSE: &str = "no clear cause yet";

type Key = (String, Kind, String, String);

pub(super) struct Case {
    pub id: u64,
    pub sel: Selected,
    pub tone: Tone,
    pub head: String,
    pub cause: String,
    pub first: i64,
    pub last: i64,
    pub gone: Option<i64>,
    /// It was there when watching began.
    pub old: bool,
    /// Put aside for reports only (`companion_pause`): open but not reported when the Incident Room was switched
    /// off or the demo shown, so it isn't sent by itself later. The AI still looks at it, and it stays new.
    pub report_old: bool,
    pub seen: bool,
    /// The AI's investigation, when there is one.
    pub chat: Option<Chat>,
    pub ai_err: Option<String>,
    /// The AI's look at it: when it began and ended, and which AI (empty when none could be chosen).
    pub work: Option<AiWork>,
    tried: bool,
    /// When its cause was last looked for.
    looked: i64,
    /// Where its problem was reported: (channel id, when, how it went). Filled by `report.rs`.
    pub sent: Vec<(String, i64, Result<(), String>)>,
    /// The same for its "solved" message.
    pub solved_sent: Vec<(String, i64, Result<(), String>)>,
}

/// One investigation by the AI, for the board on the Ai Agent page.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct AiWork {
    pub began: i64,
    pub ended: Option<i64>,
    pub by: String,
}

#[cfg(test)]
impl Case {
    /// A case for tests elsewhere (report.rs): open, not seen, never investigated.
    pub(super) fn for_test(id: u64, sel: Selected, tone: Tone, head: &str, cause: &str, first: i64, old: bool) -> Case {
        Case { id, sel, tone, head: head.into(), cause: cause.into(), first, last: first, gone: None, old, report_old: false, seen: false, chat: None, ai_err: None, work: None, tried: false, looked: first, sent: vec![], solved_sent: vec![] }
    }
}

#[derive(Default)]
pub(super) struct Companion {
    pub cases: Vec<Case>,
    /// First seen, and whether that was in the first look.
    sights: HashMap<Key, (i64, bool)>,
    /// The clusters that had their first look since watching began.
    pub(super) started: HashSet<String>,
    /// Per cluster, the watched kinds read once since watching began: what one shows at its first read is old,
    /// also when it was left out of the cluster's first look (a list that couldn't be read then).
    pub(super) started_kinds: HashSet<(String, Kind)>,
    /// Per cluster, when it last had a look (`companion_look` got all it watches), for the page's "Last look".
    pub(super) last_look: HashMap<String, i64>,
    /// An investigation that runs: (case, conversation).
    pub chat: Option<Chat>,
    case: u64,
    asked: VecDeque<i64>,
    n: u64,
    /// Whether an answer's list of facts is shown.
    pub(super) list: bool,
    /// What it did, for the Ai Agent page: the last `report::LOG_MAX` lines (`agent_log`). In memory only.
    pub log: VecDeque<report::Line>,
}

/// What became of the problems, from the ones seen now in the kinds that were `read`. Returns the ones that are new
/// cases. What a kind shows the first time it's read (`first`) is old; a kind not read now says nothing, so its
/// sights stay as they were.
fn sort_out(sights: &mut HashMap<Key, (i64, bool)>, ctx: &str, now: i64, first: &[Kind], read: &[Kind], seen: &[(Key, Tone)]) -> Vec<(Key, bool)> {
    sights.retain(|k, _| k.0 != ctx || !read.contains(&k.1) || seen.iter().any(|s| s.0 == *k));
    let mut out = vec![];
    for (k, t) in seen {
        let (since, old) = *sights.entry(k.clone()).or_insert((now, first.contains(&k.1)));
        let wait = if *t == Tone::Danger { STAYS.0 } else { STAYS.1 };
        if now - since >= wait {
            out.push((k.clone(), old));
        }
    }
    out
}

/// What a case is about, for the log: "deployment web".
pub(super) fn about(s: &Selected) -> String {
    format!("{} {}", s.kind.singular(), s.name)
}

/// May the AI look by itself now? Only new problems, in clusters with that switch, a few an hour.
fn may_ask(asked: &mut VecDeque<i64>, now: i64, cap: u32, how: Option<&str>, old: bool) -> bool {
    while asked.front().map(|t| now - t >= 3600).unwrap_or(false) {
        asked.pop_front();
    }
    how == Some("ai") && !old && (asked.len() as u32) < cap
}

impl KubedogApp {
    /// How a cluster is watched: "watch", "ai", or `None` when it isn't.
    pub(super) fn watched(&self, ctx: &str) -> Option<&str> {
        self.prefs.ai.watch.get(ctx).map(|s| s.as_str())
    }

    /// The case the AI looks at now.
    pub(super) fn companion_running(&self) -> Option<u64> {
        self.companion.chat.as_ref().map(|_| self.companion.case)
    }

    pub(super) fn companion_new(&self) -> usize {
        self.companion.cases.iter().filter(|c| !c.seen && !c.old && c.gone.is_none()).count()
    }

    pub(super) fn problems(&self, ctx: &str) -> Vec<(Selected, Tone, String)> {
        let now = kube::now_secs();
        let mut out = vec![];
        for k in [Kind::Nodes, Kind::Deployments, Kind::StatefulSets, Kind::DaemonSets, Kind::PersistentVolumeClaims] {
            for o in self.refs(ctx, k, "").unwrap_or_default() {
                let (t, head, _) = face::verdict(k, o, now);
                if matches!(t, Tone::Danger | Tone::Warning) {
                    out.push((Selected { ctx: ctx.into(), kind: k, ns: if k.namespaced() { ops::ns_of(o).into() } else { String::new() }, name: name_of(o).into() }, t, head));
                }
            }
        }
        out
    }

    /// After the watched lists of a cluster were read. No reading, no AI in here.
    pub(super) fn companion_look(&mut self, ctx: &str) {
        if self.demo || self.power_off("incident") || self.watched(ctx).is_none() {
            return;
        }
        // Not before everything that's watched is there.
        if [Kind::Nodes, Kind::Deployments, Kind::StatefulSets, Kind::DaemonSets, Kind::PersistentVolumeClaims].iter().any(|k| self.refs(ctx, *k, "").is_none() && !self.refused(ctx, *k)) {
            return;
        }
        // What couldn't be read now says nothing: neither broken nor solved.
        let read: Vec<Kind> = [Kind::Nodes, Kind::Deployments, Kind::StatefulSets, Kind::DaemonSets, Kind::PersistentVolumeClaims].into_iter().filter(|k| self.lists.get(&Self::list_key(ctx, *k)).map(|l| l.error.is_none() && l.fetched.is_some()).unwrap_or(false)).collect();
        let now = kube::now_secs();
        self.companion.last_look.insert(ctx.to_string(), now);
        let l: Vec<(Selected, Tone, String)> = self.problems(ctx).into_iter().filter(|x| read.contains(&x.0.kind)).collect();
        let first = self.companion.started.insert(ctx.to_string());
        let first_kinds: Vec<Kind> = read.iter().copied().filter(|k| self.companion.started_kinds.insert((ctx.to_string(), *k))).collect();
        if first {
            let n = l.len();
            self.agent_log(report::Line { at: now, ctx: ctx.into(), step: report::Step::Watching, about: String::new(), note: if n == 0 { String::new() } else { format!("{} there already (not reported)", many(n as i64, "problem")) }, channel: None, case: None });
        }
        let key = |s: &Selected| -> Key { (s.ctx.clone(), s.kind, s.ns.clone(), s.name.clone()) };
        let seen: Vec<(Key, Tone)> = l.iter().map(|x| (key(&x.0), x.1)).collect();
        let due = sort_out(&mut self.companion.sights, ctx, now, &first_kinds, &read, &seen);
        let mut solved = vec![];
        // The made-up cases of a picture stay as they were made up, whatever the stand-in lists.
        let made_up = self.screenshot.is_some() && std::env::var("KUBEDOG_SHOT_CASES").is_ok();
        for c in self.companion.cases.iter_mut().filter(|c| c.sel.ctx == ctx && c.gone.is_none() && read.contains(&c.sel.kind) && !made_up) {
            match l.iter().find(|x| x.0 == c.sel) {
                Some((_, t, head)) => {
                    c.last = now;
                    c.tone = *t;
                    c.head = head.clone();
                }
                None => {
                    c.gone = Some(now);
                    solved.push((c.id, about(&c.sel), now - c.first));
                }
            }
        }
        for (id, what, took) in solved {
            self.agent_log(report::Line { at: now, ctx: ctx.into(), step: report::Step::Solved, about: what, note: format!("after {}", kube::human_duration(took.max(0))), channel: None, case: Some(id) });
            self.report_solved(id);
        }
        let mut news = vec![];
        for (k, old) in due {
            let Some((sel, t, head)) = l.iter().find(|x| key(&x.0) == k) else { continue };
            if self.companion.cases.iter().any(|c| c.sel == *sel && c.gone.is_none()) {
                continue;
            }
            self.companion.n += 1;
            let id = self.companion.n;
            self.companion.cases.push(Case { id, sel: sel.clone(), tone: *t, head: head.clone(), cause: String::new(), first: now, last: now, gone: None, old, report_old: false, seen: false, chat: None, ai_err: None, work: None, tried: false, looked: now, sent: vec![], solved_sent: vec![] });
            news.push((sel.clone(), old));
            self.agent_log(report::Line { at: now, ctx: ctx.into(), step: report::Step::Opened, about: about(sel), note: format!("{}{}", head, if old { " (there since watching began)" } else { "" }), channel: None, case: Some(id) });
            self.report_case(id);
        }
        // Its pods and warnings, read once, so that the cause can be named.
        if !news.is_empty() && self.screenshot.is_none() {
            for k in [Kind::Pods, Kind::Events] {
                if !self.refused(ctx, k) {
                    self.fetch_list(ctx, k);
                }
            }
        }
        match news.iter().filter(|n| !n.1).collect::<Vec<_>>().as_slice() {
            [] => {}
            [(s, _)] => self.toast(format!("Ai-health-agent: {} {} has a problem (Ai Agent)", s.kind.singular(), s.name), true),
            l => self.toast(format!("Ai-health-agent: {} new problems (Ai Agent)", l.len()), true),
        }
        // The longest gone are forgotten.
        let n = self.companion.cases.iter().filter(|c| c.gone.is_some()).count();
        if n > 100 {
            if let Some(i) = self.companion.cases.iter().position(|c| c.gone.is_some()) {
                self.companion.cases.remove(i);
            }
        }
    }

    /// The Incident Room was switched off, or the demo shown (`report_tick`, once while it lasts; never for a
    /// picture): nothing is looked at meanwhile, so when it's back what is there is a first look again (old, not
    /// reported), and the open cases that weren't reported are put aside for reports (`report_old`; the AI, the
    /// "new" pill and the words don't change). Those that were reported stay, so their "solved" still goes. Held
    /// "more problems" counts stay: they were real messages.
    pub(super) fn companion_pause(&mut self) {
        self.companion.started.clear();
        self.companion.started_kinds.clear();
        self.companion.sights.clear();
        for c in self.companion.cases.iter_mut().filter(|c| c.gone.is_none() && !c.old) {
            if !report::decided(&self.reports, c.id, c.tone) {
                c.report_old = true;
            }
        }
    }

    /// Now and then: name causes that are known by now, and let the AI look where it may.
    pub(super) fn companion_tick(&mut self) {
        // First, whatever else returns early: deadlines, held messages and waits of the reports.
        self.report_tick();
        if self.companion.cases.is_empty() {
            return;
        }
        let now = kube::now_secs();
        if let Some(i) = self.companion.cases.iter().position(|c| c.gone.is_none() && (c.cause.is_empty() || c.cause == NO_CAUSE) && now - c.looked >= 15) {
            let sel = self.companion.cases[i].sel.clone();
            self.companion.cases[i].looked = now;
            let cause = self.investigate(&sel).into_iter().find(|c| c.weight >= 60).map(|c| c.title).unwrap_or(NO_CAUSE.into());
            let named = cause != NO_CAUSE;
            self.companion.cases[i].cause = cause;
            if named {
                let id = self.companion.cases[i].id;
                self.report_case(id);
            }
        }
        if self.companion.chat.is_some() || self.ai_gate().is_err() || self.screenshot.is_some() {
            return;
        }
        let Some(i) = self.companion.cases.iter().position(|c| !c.old && !c.tried && c.chat.is_none() && c.gone.is_none() && now - c.first >= READ && self.prefs.ai.watch.get(&c.sel.ctx).map(|w| w == "ai").unwrap_or(false)) else { return };
        if self.ai.seen.is_none() {
            self.ai_look(false);
            return;
        }
        let (sel, old) = (self.companion.cases[i].sel.clone(), self.companion.cases[i].old);
        let how = self.watched(&sel.ctx).map(String::from);
        if !may_ask(&mut self.companion.asked, now, self.prefs.ai.watch_cap, how.as_deref(), old) {
            return;
        }
        self.companion.asked.push_back(now);
        self.companion.cases[i].tried = true;
        self.companion.case = self.companion.cases[i].id;
        let f = self.object_facts(&sel);
        let mut names = aifacts::Standins::default();
        self.add_standins(&mut names, &f);
        self.companion.chat = Some(Chat::alone(f, names));
        self.as_companion(|app| app.ai_go_on());
        let by = self.companion.chat.as_ref().and_then(|c| c.to.as_ref()).map(|t| format!("{}{}", super::ai::label(t.id), if t.model.is_empty() { String::new() } else { format!(" ({})", t.model) })).unwrap_or_default();
        self.companion.cases[i].work = Some(AiWork { began: now, ended: None, by });
        self.companion_done();
    }

    /// Does something with the companion's conversation in the place of the person's.
    pub(super) fn as_companion(&mut self, f: impl FnOnce(&mut Self)) {
        std::mem::swap(&mut self.ai.chat, &mut self.companion.chat);
        f(self);
        std::mem::swap(&mut self.ai.chat, &mut self.companion.chat);
    }

    /// Puts an investigation that ended with its case.
    pub(super) fn companion_done(&mut self) {
        if self.companion.chat.as_ref().map(|c| c.busy()).unwrap_or(true) {
            return;
        }
        let Some(c) = self.companion.chat.take() else { return };
        let mut done = None;
        if let Some(x) = self.companion.cases.iter_mut().find(|x| x.id == self.companion.case) {
            if let Some(w) = x.work.as_mut() {
                w.ended = Some(kube::now_secs());
            }
            let note = match c.trouble() {
                Some(e) => {
                    x.ai_err = Some(e);
                    "it couldn't".to_string()
                }
                None => {
                    x.chat = Some(c);
                    x.seen = false;
                    "it answered".to_string()
                }
            };
            done = Some((x.id, x.sel.ctx.clone(), about(&x.sel), note));
        }
        if let Some((id, ctx, what, note)) = done {
            self.agent_log(report::Line { at: 0, ctx, step: report::Step::Investigated, about: what, note, channel: None, case: Some(id) });
            self.report_case(id);
        }
    }

    /// For a picture (KUBEDOG_SHOT_CASES=1, from `maybe_screenshot`): four made-up cases in the first open cluster.
    pub(super) fn companion_shot_cases(&mut self) {
        if self.screenshot.is_some() && self.companion.cases.is_empty() && std::env::var("KUBEDOG_SHOT_CASES").is_ok() {
            let (ctx, now) = (self.active.first().cloned().unwrap_or_default(), kube::now_secs());
            // Opened when the made-up log lines say (agentpage::shot_lines): 7m, 6m40s, 39m50s and 35m ago.
            for (i, (kind, name, head, cause, ago)) in [(Kind::Deployments, "web", "0/3 pods ready", "It runs out of memory", 420), (Kind::StatefulSets, "db", "2/3 pods ready", "It can't be placed on a node", 400), (Kind::Nodes, "worker-9", "Not ready", "no clear cause yet", 2390), (Kind::PersistentVolumeClaims, "data-db-2", "Pending", "No storage class has room", 2100)].into_iter().enumerate() {
                let sel = Selected { ctx: ctx.clone(), kind, ns: if kind.namespaced() { "shop".into() } else { String::new() }, name: name.into() };
                let chat = (i == 0).then(|| Chat::made_up(&sel));
                self.companion.cases.push(Case { id: i as u64, sel, tone: if i == 1 { Tone::Warning } else { Tone::Danger }, head: head.into(), cause: cause.into(), first: now - ago, last: now, gone: (i == 3).then_some(now - 60), old: i == 2, report_old: false, seen: i > 0, chat, ai_err: (i == 1).then(|| "Its usage limit is reached. Try later.".to_string()), work: (i < 2).then(|| AiWork { began: now - ago + 25, ended: Some(now - ago + if i == 0 { 43 } else { 27 }), by: "Claude Code (made up)".into() }), tried: false, looked: now, sent: vec![], solved_sent: vec![] });
            }
        }
    }

    pub(super) fn companion_view(&mut self, ui: &mut Ui) -> Option<Go> {
        // The heading and the switch per cluster are the Ai Agent page's (agentpage.rs `agent_cases`), above this.
        let mut go = None;
        let now = kube::now_secs();
        if self.companion.cases.iter().any(|c| c.gone.is_some()) && button(ui, "Forget what's solved", false, false) {
            self.companion.cases.retain(|c| c.gone.is_none());
        }
        if self.power_off("incident") {
            said(ui, "The Incident Room is off in Settings > Superpowers, so nothing is watched.", WARNING());
        }
        if self.prefs.ai.on {
            said(ui, &format!("\"Let AI investigate\" sends facts without asking each time: for new problems, at most {} an hour, following Settings > AI.", self.prefs.ai.watch_cap), INFO());
        }
        ui.add_space(10.0);
        let mut order: Vec<usize> = (0..self.companion.cases.len()).collect();
        order.sort_by_key(|i| {
            let c = &self.companion.cases[*i];
            (c.gone.is_some(), c.old, c.tone != Tone::Danger, std::cmp::Reverse(c.first))
        });
        let mut explain: Option<usize> = None;
        let mut take: Option<usize> = None;
        let mut why: Option<Selected> = None;
        let running = self.companion.chat.is_some().then_some(self.companion.case);
        let mut list = self.companion.list;
        for i in order {
            let id = self.companion.cases[i].id;
            card(ui, |ui| {
                let c = &self.companion.cases[i];
                ui.horizontal(|ui| {
                    let (d, _) = ui.allocate_exact_size(egui::vec2(u(12.0), u(12.0)), Sense::hover());
                    ui.painter().circle_filled(d.center(), u(5.0), if c.gone.is_some() { SUCCESS() } else { tone_color(c.tone) });
                    ui.label(RichText::new(format!("{} {}", c.sel.kind.singular(), c.sel.name)).size(z(15.0)).color(TEXT_DEFAULT()));
                    if !c.sel.ns.is_empty() {
                        ui.label(RichText::new(format!("in {}", c.sel.ns)).size(z(13.0)).color(TEXT_SUBTLE()));
                    }
                    if !c.seen && !c.old && c.gone.is_none() {
                        pg::pill(ui, "new", PRIMARY_TEXT());
                    }
                    let t = match c.gone {
                        Some(g) => format!("solved {} ago", short_while(now - g)),
                        None if c.old => "there since watching began".into(),
                        None => format!("opened {} ago", short_while(now - c.first)),
                    };
                    ui.label(RichText::new(t).size(z(12.5)).color(TEXT_PLACEHOLDER()));
                });
                said(ui, &format!("{}{}", c.head, if c.cause.is_empty() { String::new() } else { format!("; {}", channels::lower_first(&c.cause)) }), if c.gone.is_some() { TEXT_SUBTLE() } else { TEXT_MUTED() });
                if let Some(x) = &c.chat {
                    if let Some(t) = x.last_answer() {
                        ui.add_space(6.0);
                        if let Some(g) = answer(ui, &aido::offers(t, &x.facts).0, &x.facts, &mut list) {
                            go = Some(g);
                        }
                        said(ui, "Investigated by AI, by itself: it can be wrong.", TEXT_PLACEHOLDER());
                    }
                }
                if let Some(e) = &c.ai_err {
                    said(ui, &format!("The AI couldn't investigate it: {}", channels::lower_first(e)), WARNING());
                }
                // Where it was reported, and what can be done about that (agentpage.rs).
                if let Some(g) = self.case_extra(ui, id) {
                    go = Some(g);
                }
                let c = &self.companion.cases[i];
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if button(ui, "Open it", false, false) {
                        go = Some(Go::Object(c.sel.clone()));
                    }
                    if button(ui, "Why is it broken?", false, false) {
                        why = Some(c.sel.clone());
                    }
                    if running == Some(c.id) {
                        ui.spinner();
                        ui.label(RichText::new("The AI is looking at it…").size(z(12.5)).color(TEXT_SUBTLE()));
                    } else if c.chat.is_some() {
                        if button(ui, "Go on in the chat", false, false) {
                            take = Some(i);
                        }
                    } else if self.ai_button(ui) {
                        explain = Some(i);
                    }
                });
            });
            ui.add_space(8.0);
        }
        self.companion.list = list;
        // (In a picture they stay new, so the sidebar's count can be seen.)
        if self.screenshot.is_none() {
            for c in &mut self.companion.cases {
                c.seen = true;
            }
        }
        if let Some(i) = explain {
            let f = self.object_facts(&self.companion.cases[i].sel.clone());
            self.ai_explain(f);
        }
        if let Some(i) = take {
            if let Some(mut c) = self.companion.cases[i].chat.take() {
                c.by_hand();
                self.ai.chat = Some(c);
                self.ai.hidden = false;
            }
        }
        if let Some(s) = why {
            self.incident.tab = 1;
            self.incident.sel = Some(s);
            if self.view != View::Incident {
                self.navigate(View::Incident, None);
            }
            self.refresh_current(false);
        }
        go
    }

    pub(super) fn companion_set(&mut self, ctx: &str, how: Option<&str>) {
        match how {
            Some(h) => {
                self.prefs.ai.watch.insert(ctx.to_string(), h.to_string());
            }
            None => {
                self.prefs.ai.watch.remove(ctx);
                self.companion_forget(ctx);
            }
        }
        if how != Some("ai") {
            self.companion_stop_chat(ctx);
        }
        self.save();
    }

    /// What was seen of a cluster, and its cases, are dropped (its watching stops, or it is put aside): when it
    /// is watched again its first look counts everything as old.
    pub(super) fn companion_forget(&mut self, ctx: &str) {
        self.companion.started.remove(ctx);
        self.companion.started_kinds.retain(|k| k.0 != ctx);
        self.companion.last_look.remove(ctx);
        self.companion.sights.retain(|k, _| k.0 != ctx);
        self.companion.cases.retain(|c| c.sel.ctx != ctx);
    }

    /// The AI's look at a problem in this cluster ends.
    pub(super) fn companion_stop_chat(&mut self, ctx: &str) {
        if self.companion.chat.as_ref().map(|c| c.facts.ctxs.iter().any(|x| x == ctx)).unwrap_or(false) {
            self.companion.chat = None;
        }
    }
}

/// A while in one unit, for a case card: "40s", "7m", "3h", "2d".
pub(super) fn short_while(s: i64) -> String {
    let s = s.max(0);
    if s < 60 {
        format!("{s}s")
    } else if s < 2 * 3600 {
        format!("{}m", s / 60)
    } else if s < 2 * 86_400 {
        format!("{}h", s / 3600)
    } else {
        format!("{}d", s / 86_400)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_while_in_one_unit() {
        let w: Vec<String> = [-5, 40, 420, 421, 7199, 7200, 86_400 * 2 - 1, 86_400 * 3].into_iter().map(short_while).collect();
        assert_eq!(w, ["0s", "40s", "7m", "7m", "119m", "2h", "47h", "3d"]);
        assert_eq!(channels::lower_first("Its usage limit is reached. Try later."), "its usage limit is reached. Try later.");
    }

    #[test]
    fn only_what_stays() {
        let k = |n: &str| -> Key { ("c".into(), Kind::Deployments, "ns".into(), n.into()) };
        let mut s = HashMap::new();
        let (d, all) = (&[Kind::Deployments][..], &[Kind::Deployments][..]);
        // There at the first look: an old one.
        assert!(sort_out(&mut s, "c", 100, d, all, &[(k("a"), Tone::Danger)]).is_empty());
        assert_eq!(sort_out(&mut s, "c", 160, &[], all, &[(k("a"), Tone::Danger), (k("b"), Tone::Danger), (k("w"), Tone::Warning)]), vec![(k("a"), true)]);
        // A new one, when it stays; a blip is forgotten; not quite right takes longer.
        assert_eq!(sort_out(&mut s, "c", 220, &[], all, &[(k("b"), Tone::Danger), (k("w"), Tone::Warning)]), vec![(k("b"), false)]);
        assert!(sort_out(&mut s, "c", 230, &[], all, &[(k("a"), Tone::Danger), (k("w"), Tone::Warning)]).is_empty());
        assert_eq!(sort_out(&mut s, "c", 470, &[], all, &[(k("w"), Tone::Warning)]), vec![(k("w"), false)]);
        // Another cluster's are left alone.
        sort_out(&mut s, "d", 480, d, all, &[]);
        assert!(s.contains_key(&k("w")));
        // A kind that wasn't read now: its sights stay as they were.
        assert!(sort_out(&mut s, "c", 490, &[], &[Kind::Nodes], &[]).is_empty());
        assert!(s.contains_key(&k("w")));
    }

    #[test]
    fn a_kind_left_out_of_the_first_look_is_old_when_its_first_read_comes() {
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        a.prefs.powers.insert("incident".into(), "on".into());
        a.prefs.ai.watch.insert("c".into(), "watch".into());
        let watched = [Kind::Nodes, Kind::Deployments, Kind::StatefulSets, Kind::DaemonSets, Kind::PersistentVolumeClaims];
        let web = serde_json::json!({"metadata": {"name": "web", "namespace": "shop", "generation": 1}, "spec": {"replicas": 3}, "status": {"observedGeneration": 1, "replicas": 3, "updatedReplicas": 3, "readyReplicas": 0}});
        // Deployments' last refresh failed (older items still there): the first look leaves them out.
        for k in watched {
            let (items, error) = if k == Kind::Deployments { (vec![web.clone()], Some("timed out".to_string())) } else { (vec![], None) };
            a.lists.insert(KubedogApp::list_key("c", k), ListState { items, error, fetched: Some(Instant::now()), ..Default::default() });
        }
        a.companion_look("c");
        assert!(a.companion.started.contains("c") && !a.companion.started_kinds.contains(&("c".to_string(), Kind::Deployments)));
        // Read well later: web was broken before, so it's old, and its case (when it stays) is old: not reported.
        a.lists.insert(KubedogApp::list_key("c", Kind::Deployments), ListState { items: vec![web], fetched: Some(Instant::now()), ..Default::default() });
        a.companion_look("c");
        let key = ("c".to_string(), Kind::Deployments, "shop".to_string(), "web".to_string());
        assert_eq!(a.companion.sights.get(&key).map(|s| s.1), Some(true));
        a.companion.sights.get_mut(&key).unwrap().0 -= 100;
        a.companion_look("c");
        assert_eq!(a.companion.cases.len(), 1);
        assert!(a.companion.cases[0].old);
    }

    #[test]
    fn the_log_of_a_case() {
        use report::Step;
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        a.prefs.powers.insert("incident".into(), "on".into());
        a.prefs.ai.watch.insert("c".into(), "watch".into());
        let watched = [Kind::Nodes, Kind::Deployments, Kind::StatefulSets, Kind::DaemonSets, Kind::PersistentVolumeClaims];
        let set = |a: &mut KubedogApp, deps: Vec<Value>| {
            for k in watched {
                let items = if k == Kind::Deployments { deps.clone() } else { vec![] };
                a.lists.insert(KubedogApp::list_key("c", k), ListState { items, fetched: Some(Instant::now()), ..Default::default() });
            }
        };
        let web = serde_json::json!({"metadata": {"name": "web", "namespace": "shop", "generation": 1}, "spec": {"replicas": 3}, "status": {"observedGeneration": 1, "replicas": 3, "updatedReplicas": 3, "readyReplicas": 0}});
        // The first look: watching begins, nothing was there.
        set(&mut a, vec![]);
        a.companion_look("c");
        // Broken for a while now (as if seen 100 seconds ago, after the first look): a case.
        a.companion.sights.insert(("c".into(), Kind::Deployments, "shop".into(), "web".into()), (kube::now_secs() - 100, false));
        set(&mut a, vec![web]);
        a.companion_look("c");
        assert_eq!(a.companion.cases.len(), 1);
        assert!(!a.companion.cases[0].old && a.companion.cases[0].gone.is_none());
        // Fine again: solved.
        set(&mut a, vec![]);
        a.companion_look("c");
        assert!(a.companion.cases[0].gone.is_some());
        let steps: Vec<&Step> = a.companion.log.iter().map(|l| &l.step).collect();
        assert_eq!(steps, vec![&Step::Watching, &Step::Opened, &Step::Solved]);
        let l = &a.companion.log[1];
        assert_eq!((l.ctx.as_str(), l.about.as_str(), l.note.as_str(), l.case), ("c", "deployment web", "0/3 pods ready", Some(a.companion.cases[0].id)));
        // The log keeps its last lines only.
        for _ in 0..report::LOG_MAX + 5 {
            a.agent_log(report::Line { at: 1, ctx: "c".into(), step: Step::Held, about: String::new(), note: String::new(), channel: None, case: None });
        }
        assert_eq!(a.companion.log.len(), report::LOG_MAX);
    }

    #[test]
    fn the_ai_by_itself() {
        let mut q = VecDeque::new();
        assert!(!may_ask(&mut q, 0, 3, None, false) && !may_ask(&mut q, 0, 3, Some("watch"), false));
        assert!(!may_ask(&mut q, 0, 3, Some("ai"), true) && !may_ask(&mut q, 0, 0, Some("ai"), false));
        for t in [0, 10, 20] {
            assert!(may_ask(&mut q, t, 3, Some("ai"), false));
            q.push_back(t);
        }
        assert!(!may_ask(&mut q, 3000, 3, Some("ai"), false));
        assert!(may_ask(&mut q, 3601, 3, Some("ai"), false));
    }
}
