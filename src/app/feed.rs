//! The feed: what changed and what needs you, behind the bell at the top. Made only from what Kubedog already
//! knows (nothing is read for it), kept in memory while Kubedog is open, never given to an AI or a channel.

use super::*;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// As many lines as are kept; the oldest go first.
pub(super) const MAX: usize = 200;

/// Where a line leads.
#[derive(Clone, PartialEq, Debug)]
pub(super) enum To {
    /// The Ai Agent's cases.
    Cases,
    /// Settings > Clusters (logins).
    Clusters,
    /// Settings > Doctor (does each cluster answer).
    Doctor,
    /// Settings > About (the new version).
    About,
    /// A list in a cluster.
    List(String, Kind),
}

/// What is known at one moment. Two of these, one after the other, give the lines.
#[derive(Clone, Default, PartialEq, Debug)]
pub(super) struct Snap {
    /// The open clusters that gave at least one answer (or error) to a read. One that hadn't yet gives no lines:
    /// what a cluster shows first isn't a change.
    pub(super) open: BTreeSet<String>,
    /// The cases that aren't old: id -> (cluster, what it's about with its state, gone).
    pub(super) cases: BTreeMap<u64, (String, String, bool)>,
    /// Clusters whose login has ended.
    pub(super) out: BTreeSet<String>,
    /// Clusters that don't answer (not: that refuse).
    pub(super) silent: BTreeSet<String>,
    /// Lists that can't be followed and are read now and then instead: (cluster, kind).
    pub(super) reading: BTreeSet<(String, String)>,
    /// A newer Kubedog.
    pub(super) newer: Option<String>,
}

/// Does this error say the cluster couldn't be reached? A refusal ("forbidden") or an ended login is an answer.
pub(super) fn unreachable(e: &str) -> bool {
    let l = e.to_lowercase();
    !relogin::logged_out(e) && ["unable to connect to the server", "connection refused", "i/o timeout", "no such host", "tls handshake timeout", "network is unreachable", "context deadline exceeded"].iter().any(|w| l.contains(w))
}

/// Reads older than this say nothing about now.
pub(super) const RECENT: u64 = 60;

/// Of the last read of each of a cluster's lists (how many seconds ago, its error): it doesn't answer when every
/// read of the last minute couldn't reach it, and there is one. One slow list among good answers isn't that.
pub(super) fn none_reached(answers: impl Iterator<Item = (u64, Option<String>)>) -> bool {
    let recent: Vec<Option<String>> = answers.filter(|a| a.0 <= RECENT).map(|a| a.1).collect();
    !recent.is_empty() && recent.iter().all(|e| e.as_deref().is_some_and(unreachable))
}

/// The lines for what changed from `a` to `b`: only changes, so something that stays wrong is said once.
/// `label` gives a cluster's short name.
pub(super) fn changes(a: &Snap, b: &Snap, label: &dyn Fn(&str) -> String) -> Vec<(Tone, String, To)> {
    let mut out = vec![];
    let was_open = |c: &str| a.open.contains(c);
    for (id, (ctx, what, gone)) in &b.cases {
        match a.cases.get(id) {
            None if !gone => out.push((Tone::Danger, format!("New problem in {}: {what}", label(ctx)), To::Cases)),
            Some((_, _, false)) if *gone => out.push((Tone::Success, format!("Solved in {}: {what}", label(ctx)), To::Cases)),
            _ => {}
        }
    }
    for c in b.open.iter().filter(|c| was_open(c)) {
        match (a.out.contains(c), b.out.contains(c)) {
            (false, true) => out.push((Tone::Warning, format!("The login for {} has ended", label(c)), To::Clusters)),
            (true, false) => out.push((Tone::Success, format!("Logged in to {} again", label(c)), To::Clusters)),
            _ => {}
        }
        match (a.silent.contains(c), b.silent.contains(c)) {
            (false, true) => out.push((Tone::Danger, format!("{} stopped answering", label(c)), To::Doctor)),
            (true, false) if !b.out.contains(c) => out.push((Tone::Success, format!("{} answers again", label(c)), To::Doctor)),
            _ => {}
        }
    }
    for (c, kind) in b.reading.iter().filter(|x| was_open(&x.0) && !a.reading.contains(*x)) {
        let to = GROUPS.iter().flat_map(|g| g.1.iter().copied()).find(|k| k.label() == kind).map(|k| To::List(c.clone(), k)).unwrap_or(To::Doctor);
        out.push((Tone::Warning, format!("{} in {} can't be followed: read every few seconds instead", kind, label(c)), to));
    }
    if let Some(v) = b.newer.as_ref().filter(|v| a.newer.as_ref() != Some(*v)) {
        out.push((Tone::Info, format!("Kubedog {v} is there"), To::About));
    }
    out
}

pub(super) struct Entry {
    pub(super) n: u64,
    pub(super) at: i64,
    pub(super) tone: Tone,
    pub(super) text: String,
    pub(super) to: To,
}

#[derive(Default)]
pub(super) struct Feed {
    pub(super) lines: VecDeque<Entry>,
    before: Snap,
    n: u64,
    /// Lines up to this number were looked at.
    seen: u64,
    pub(super) open: bool,
    looked: Option<Instant>,
    shot: bool,
    /// Lists that were said to be read instead of followed: said once per cluster and kind, however often it breaks.
    reading: BTreeSet<(String, String)>,
}

impl Feed {
    pub(super) fn add(&mut self, at: i64, l: Vec<(Tone, String, To)>) {
        for (tone, text, to) in l {
            self.n += 1;
            self.lines.push_front(Entry { n: self.n, at, tone, text, to });
        }
        self.lines.truncate(MAX);
    }

    /// How many weren't looked at yet.
    pub(super) fn unseen(&self) -> usize {
        self.lines.iter().filter(|e| e.n > self.seen).count()
    }

    fn look(&mut self) {
        self.seen = self.n;
    }
}

/// A bell, for the top bar.
fn draw_bell(p: &egui::Painter, c: egui::Pos2, col: Color32) {
    let s = Stroke::new(1.5, col);
    let top = c + egui::vec2(0.0, -7.0);
    let mut pts = vec![c + egui::vec2(-7.0, 4.5), c + egui::vec2(-5.0, 2.5)];
    for i in 0..=12 {
        let a = std::f32::consts::PI * (1.0 + i as f32 / 12.0);
        pts.push(egui::pos2(c.x + a.cos() * 5.0, top.y + 5.0 + a.sin() * 5.0));
    }
    pts.extend([c + egui::vec2(5.0, 2.5), c + egui::vec2(7.0, 4.5)]);
    p.add(egui::Shape::closed_line(pts, s));
    p.line_segment([c + egui::vec2(-1.8, 7.0), c + egui::vec2(1.8, 7.0)], s);
}

impl KubedogApp {
    fn feed_snap(&self) -> Snap {
        let mut s = Snap { newer: self.update_there(), ..Default::default() };
        for c in self.companion.cases.iter().filter(|c| !c.old) {
            s.cases.insert(c.id, (c.sel.ctx.clone(), format!("{}, {}", companion::about(&c.sel), c.head), c.gone.is_some()));
        }
        s.out = self.logged_out_clusters().into_iter().collect();
        s.reading = self.feed.reading.clone();
        for c in &self.active {
            let pre = format!("list|{c}|");
            let reads: Vec<(u64, Option<String>)> = self.lists.iter().filter(|(k, _)| k.starts_with(&pre)).filter_map(|(_, l)| Some((l.fetched?.elapsed().as_secs(), l.error.clone()))).collect();
            if !reads.is_empty() {
                s.open.insert(c.clone());
            }
            if none_reached(reads.into_iter()) {
                s.silent.insert(c.clone());
            }
        }
        for key in self.live_off.keys() {
            if let (Some(c), Some(k)) = (key.split('|').nth(1), kind_from_key(key)) {
                if self.live_is_off(key) {
                    s.reading.insert((c.to_string(), k.label().to_string()));
                }
            }
        }
        s
    }

    /// Once a second: what changed since the last look goes in the feed. Never for a picture.
    pub(super) fn feed_tick(&mut self) {
        if self.screenshot.is_some() {
            if !self.feed.shot && !self.active.is_empty() && std::env::var("KUBEDOG_SHOT_FEED").is_ok() {
                self.feed.shot = true;
                let now = kube::now_secs();
                let c = self.active.first().cloned().unwrap_or_default();
                self.feed.add(now - 1500, vec![(Tone::Info, "Kubedog 9.9.9 is there".into(), To::About)]);
                self.feed.add(now - 600, vec![(Tone::Warning, format!("Pods in {} can't be followed: read every few seconds instead", ctx_label(&c)), To::List(c.clone(), Kind::Pods))]);
                self.feed.add(now - 420, vec![(Tone::Danger, format!("New problem in {}: deployment web, 0/3 pods ready", ctx_label(&c)), To::Cases)]);
                self.feed.look();
                self.feed.add(now - 60, vec![(Tone::Success, format!("Solved in {}: volume claim data-db-2, Pending", ctx_label(&c)), To::Cases)]);
                self.feed.add(now - 20, vec![(Tone::Warning, format!("The login for {} has ended", ctx_label(&c)), To::Clusters)]);
                self.feed.open = true;
            }
            return;
        }
        if self.feed.looked.is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
            return;
        }
        self.feed.looked = Some(Instant::now());
        let now = self.feed_snap();
        self.feed.reading = now.reading.clone();
        if now != self.feed.before {
            let l = changes(&self.feed.before, &now, &|c| ctx_label(c));
            self.feed.add(kube::now_secs(), l);
            self.feed.before = now;
        }
    }

    /// The bell in the top bar: only when there's something in the feed.
    pub(super) fn feed_top(&mut self, ui: &mut Ui) {
        if self.feed.lines.is_empty() {
            return;
        }
        let n = self.feed.unseen();
        let r = columns::top_icon(ui, self.feed.open, draw_bell).on_hover_text(if n > 0 { format!("What changed: {n} new") } else { "What changed".to_string() });
        if n > 0 {
            ui.painter().circle_filled(r.rect.right_top() + egui::vec2(-7.0, 7.0), 4.0, WARNING());
        }
        if r.clicked() {
            self.feed.open = !self.feed.open;
        }
    }

    /// The list under the bell. A click on a line goes to what it's about.
    pub(super) fn feed_window(&mut self, ctx: &egui::Context) {
        if !self.feed.open {
            return;
        }
        let now = kube::now_secs();
        let (mut go, mut close, mut clear) = (None, false, false);
        let seen = self.feed.seen;
        let w = u(440.0).min(ctx.content_rect().width() - 24.0);
        egui::Window::new("feed").title_bar(false).resizable(false).fade_in(false).fade_out(false).anchor(egui::Align2::RIGHT_TOP, egui::vec2(-12.0, 44.0)).min_width(w).max_width(w).frame(Frame::new().fill(BG_CARD()).stroke(Stroke::new(1.0, BORDER_DEFAULT())).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(14, 12))).show(ctx, |ui| {
            ui.set_width(w - 28.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("What changed").size(z(15.0)).strong().color(TEXT_DEFAULT()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add(egui::Button::new(RichText::new("Close").size(z(12.5)).color(TEXT_MUTED())).frame(false)).clicked() {
                        close = true;
                    }
                    if ui.add(egui::Button::new(RichText::new("Clear").size(z(12.5)).color(TEXT_MUTED())).frame(false)).clicked() {
                        clear = true;
                    }
                });
            });
            ui.label(RichText::new("Since Kubedog opened, newest first. A click goes to what a line is about.").size(z(12.5)).color(TEXT_SUBTLE()));
            ui.add_space(6.0);
            egui::ScrollArea::vertical().max_height(u(380.0)).auto_shrink([false, true]).show(ui, |ui| {
                ui.set_width(ui.available_width());
                for e in &self.feed.lines {
                    let col = match e.tone {
                        Tone::Danger => DANGER(),
                        Tone::Warning => WARNING(),
                        Tone::Success => SUCCESS(),
                        _ => TEXT_SUBTLE(),
                    };
                    let r = ui.horizontal_top(|ui| {
                        let (d, _) = ui.allocate_exact_size(egui::vec2(10.0, z(18.0)), Sense::hover());
                        ui.painter().circle_filled(d.center(), 3.5, col);
                        ui.allocate_ui(egui::vec2((ui.available_width() - u(70.0)).max(u(120.0)), 0.0), |ui| {
                            ui.add(egui::Label::new(RichText::new(&e.text).size(z(13.5)).color(if e.n > seen { TEXT_DEFAULT() } else { TEXT_MUTED() })).wrap().sense(Sense::click()))
                        })
                        .inner
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                        .then(|| go = Some(e.to.clone()));
                        ui.with_layout(Layout::right_to_left(Align::Min), |ui| ui.label(RichText::new(ops::ago(now, Some(e.at))).size(z(12.0)).color(TEXT_PLACEHOLDER())));
                    });
                    let _ = r;
                    ui.add_space(2.0);
                }
            });
        });
        // Looked at once it's closed, so the new ones stand out while it's open.
        if close || go.is_some() {
            self.feed.open = false;
            self.feed.look();
        }
        if clear {
            self.feed.lines.clear();
            self.feed.open = false;
            self.feed.look();
        }
        match go {
            Some(To::Cases) if self.power_shown("incident") => {
                self.agent.tab = 0;
                self.navigate(View::Agent, None);
            }
            Some(To::Cases) => {}
            Some(To::Clusters) => self.feed_settings("Clusters"),
            Some(To::Doctor) => self.feed_settings("Doctor"),
            Some(To::About) => self.feed_settings("About"),
            Some(To::List(c, k)) => {
                if self.active.contains(&c) {
                    self.navigate(View::Resource(k), None);
                }
            }
            None => {}
        }
    }

    fn feed_settings(&mut self, section: &'static str) {
        self.settings_section = section;
        self.navigate(View::Settings, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(l: &[&str]) -> BTreeSet<String> {
        l.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn only_changes_give_lines() {
        let label = |c: &str| c.to_string();
        let open = Snap { open: set(&["shop"]), ..Default::default() };
        // Nothing changed: nothing said.
        assert!(changes(&open, &open, &label).is_empty());
        // It stops answering: once, however long it stays so.
        let down = Snap { silent: set(&["shop"]), ..open.clone() };
        let l = changes(&open, &down, &label);
        assert_eq!(l.len(), 1);
        assert_eq!((l[0].0, l[0].1.as_str(), &l[0].2), (Tone::Danger, "shop stopped answering", &To::Doctor));
        assert!(changes(&down, &down, &label).is_empty());
        assert_eq!(changes(&down, &open, &label)[0].1, "shop answers again");
        // A login that ended, and came back.
        let out = Snap { out: set(&["shop"]), ..open.clone() };
        assert_eq!(changes(&open, &out, &label)[0].1, "The login for shop has ended");
        assert_eq!(changes(&out, &open, &label)[0].1, "Logged in to shop again");
        // From not answering to an ended login isn't "answers again".
        assert_eq!(changes(&down, &out, &label).iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), vec!["The login for shop has ended"]);
    }

    #[test]
    fn opening_a_cluster_says_nothing() {
        let label = |c: &str| c.to_string();
        // What a cluster shows when it's opened isn't a change: no line for its ended login, its silence or its lists.
        let mut first = Snap { open: set(&["shop"]), out: set(&["shop"]), silent: set(&["shop"]), ..Default::default() };
        first.reading.insert(("shop".into(), "Pods".into()));
        assert!(changes(&Snap::default(), &first, &label).is_empty());
        // As it goes in the app: opened (nothing read yet, so not in `open`), then its first read fails. No line;
        // and none while it stays so.
        let nothing_yet = Snap::default();
        let failed = Snap { open: set(&["shop"]), silent: set(&["shop"]), ..Default::default() };
        assert!(changes(&nothing_yet, &failed, &label).is_empty() && changes(&failed, &failed, &label).is_empty());
        // When it answers after all, that is said.
        assert_eq!(changes(&failed, &Snap { open: set(&["shop"]), ..Default::default() }, &label)[0].1, "shop answers again");
        // A newer Kubedog known at the start is said, once.
        let v = Snap { newer: Some("9.9.9".into()), ..Default::default() };
        assert_eq!(changes(&Snap::default(), &v, &label)[0].1, "Kubedog 9.9.9 is there");
        assert!(changes(&v, &v, &label).is_empty());
    }

    #[test]
    fn cases_and_lists() {
        let label = |c: &str| format!("<{c}>");
        let open = Snap { open: set(&["shop"]), ..Default::default() };
        let mut one = open.clone();
        one.cases.insert(7, ("shop".into(), "deployment web, 0/3 pods ready".into(), false));
        let l = changes(&open, &one, &label);
        assert_eq!((l[0].0, l[0].1.as_str(), &l[0].2), (Tone::Danger, "New problem in <shop>: deployment web, 0/3 pods ready", &To::Cases));
        let mut solved = one.clone();
        solved.cases.get_mut(&7).unwrap().2 = true;
        assert_eq!(changes(&one, &solved, &label)[0].1, "Solved in <shop>: deployment web, 0/3 pods ready");
        // One that was gone when first seen, or stays gone: nothing.
        assert!(changes(&open, &solved, &label).is_empty() && changes(&solved, &solved, &label).is_empty());
        let mut reading = open.clone();
        reading.reading.insert(("shop".into(), "Pods".into()));
        let l = changes(&open, &reading, &label);
        assert_eq!(l[0].2, To::List("shop".into(), Kind::Pods));
        assert!(l[0].1.starts_with("Pods in <shop> can't be followed"));
        assert!(changes(&reading, &open, &label).is_empty());
    }

    #[test]
    fn a_refusal_is_an_answer() {
        assert!(unreachable("Unable to connect to the server: dial tcp 192.0.2.1:6443: i/o timeout"));
        assert!(unreachable("The connection to the server 192.0.2.1:6443 was refused - did you specify the right host or port? connection refused"));
        assert!(!unreachable("Error from server (Forbidden): pods is forbidden: User \"jo\" cannot list resource \"pods\""));
        assert!(!unreachable("error: You must be logged in to the server (Unauthorized)"));
        let t = || Some("dial tcp: i/o timeout".to_string());
        // Every read of the last minute failed to reach it: it doesn't answer.
        assert!(none_reached([(2, t()), (9, t())].into_iter()));
        // One slow list among good answers isn't that; nor is a refusal.
        assert!(!none_reached([(2, t()), (9, None)].into_iter()));
        assert!(!none_reached([(2, t()), (9, Some("pods is forbidden".to_string()))].into_iter()));
        // A good answer from long ago says nothing about now; without any recent read nothing is known.
        assert!(none_reached([(2, t()), (RECENT + 1, None)].into_iter()));
        assert!(!none_reached([(RECENT + 1, t())].into_iter()));
        assert!(!none_reached(std::iter::empty()));
    }

    #[test]
    fn the_feed_keeps_the_newest() {
        let mut f = Feed::default();
        for i in 0..(MAX + 5) {
            f.add(i as i64, vec![(Tone::Info, format!("line {i}"), To::About)]);
        }
        assert_eq!((f.lines.len(), f.lines[0].text.as_str(), f.unseen()), (MAX, "line 204", MAX));
        f.look();
        assert_eq!(f.unseen(), 0);
        f.add(0, vec![(Tone::Info, "one more".into(), To::About)]);
        assert_eq!(f.unseen(), 1);
        // A picture reads and keeps nothing.
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        a.feed_tick();
        assert!(a.feed.lines.is_empty() && a.feed.before == Snap::default());
    }
}
