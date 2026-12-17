//! The page of an operator without one made for it (Kafka, Redis, MongoDB, RabbitMQ, Tekton, Policies, Crossplane,
//! Longhorn, MetalLB, Keycloak): what needs a look first, each with why and what to do, then the pods that aren't
//! well, then the kinds as tables. Also the card Flux and External Secrets show for what has stopped. What's decided
//! (the rules, the pods behind an object) is in opwhy.rs; this draws it. Reading only.

use super::argo::{needs_look, rank_of, Cause};
use super::dash::line;
use super::face::Side;
use super::ops::{obj, summary, table, worst_first, Item};
use super::opwhy::*;
use super::pg::{label_at, panel, pill};
use super::podxray::Go;
use super::work::said;
use super::*;

/// The operators whose pages show the pods behind each object.
pub(super) fn wants_pods(op: &str) -> bool {
    matches!(op, "kafka" | "redis" | "mongodb" | "rabbitmq" | "tekton" | "policies" | "crossplane" | "longhorn" | "metallb" | "keycloak")
}

/// One thing that needs a look: its name, its state, what's wrong with it, and where a click leads.
pub(super) struct Attn {
    pub name: String,
    pub right: String,
    pub tone: Tone,
    pub causes: Vec<Cause>,
    pub go: Option<Go>,
}

/// A cause in a sentence or two, for a tip.
pub(super) fn cause_text(c: &Cause) -> String {
    let mut s = format!("{}. {}", c.title, c.why);
    if !c.said.is_empty() {
        s.push_str(&format!("\n  {}", c.said));
    }
    if !c.todo.is_empty() {
        s.push_str(&format!("\n  What to do: {}", c.todo));
    }
    s
}

impl Attn {
    fn tip(&self) -> String {
        format!("{} · {}\n\n{}", self.name, self.right, self.causes.iter().map(cause_text).collect::<Vec<_>>().join("\n\n"))
    }
}

/// The card of what needs a look, the worst first, each with why and what to do. `fine` is what's said when there is
/// nothing (None: nothing is said, as when there is nothing to judge). More than six are folded behind a button.
pub(super) fn attention_card(ui: &mut Ui, id: &str, title: &str, hint: &str, rows: &[Attn], fine: Option<&str>) -> Option<Go> {
    if rows.is_empty() {
        if let Some(f) = fine {
            card(ui, |ui| {
                ui.horizontal(|ui| {
                    pill(ui, "Nothing needs attention", SUCCESS());
                    ui.label(RichText::new(f).size(z(12.5)).color(TEXT_SUBTLE()));
                });
            });
            ui.add_space(12.0);
        }
        return None;
    }
    let key = egui::Id::new(("opwhy_all", id));
    let all = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    let limit = if all { 60 } else { 6 };
    let mut go = None;
    let mut flip = false;
    card(ui, |ui| {
        panel(ui, &format!("{title} ({})", rows.len()), hint);
        ui.spacing_mut().item_spacing.y = 0.0;
        for r in rows.iter().take(limit) {
            let (rect, resp) = line(ui, u(60.0), r.go.is_some());
            let col = tone_color(r.tone);
            ui.painter().circle_filled(egui::pos2(rect.left() + u(5.0), rect.top() + u(14.0)), u(4.5), col);
            let room = rect.width() - u(30.0);
            // The state sits at the right; the name gets the rest.
            let sw = (room * 0.34).min(u(260.0));
            label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.top() + u(14.0)), &r.name, 13.5, TEXT_DEFAULT(), room - sw - u(10.0));
            label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0) + room - sw, rect.top() + u(14.0)), &r.right, 12.0, col, sw);
            if let Some(c) = r.causes.iter().find(|c| rank_of(c.tone) < 2).or(r.causes.first()) {
                label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.top() + u(33.0)), &format!("{}. {}", c.title, c.why), 12.5, TEXT_MUTED(), room);
                if !c.todo.is_empty() {
                    label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.top() + u(49.0)), &format!("→ {}", c.todo), 12.0, PRIMARY_TEXT(), room);
                }
            }
            if resp.on_hover_text(truncate(&r.tip(), 1500)).clicked() {
                go = r.go.clone();
            }
        }
        if rows.len() > limit {
            if button(ui, &format!("Show all {}", rows.len()), false, false) {
                flip = true;
            }
        } else if all && rows.len() > 6 && button(ui, "Show fewer", false, false) {
            flip = true;
        }
    });
    ui.add_space(12.0);
    if flip {
        ui.data_mut(|d| d.insert_temp(key, !all));
    }
    go
}

/// An object's state in a table row's "Why" cell: the first thing wrong, and how many more.
pub(super) fn why_cell(causes: &[Cause]) -> String {
    match causes.iter().find(|c| rank_of(c.tone) < 2).or(causes.first()) {
        None => "-".into(),
        Some(c) => {
            let more = causes.iter().filter(|x| rank_of(x.tone) < 2).count().saturating_sub(1);
            if more > 0 { format!("{} (+{more} more)", c.title) } else { c.title.clone() }
        }
    }
}

/// What the page needs, worked out from what was read.
struct Why {
    all: Vec<Item>,
    tables: Vec<(String, Vec<(String, f32)>, Vec<Item>, Option<String>)>,
    attn: Vec<Attn>,
    pods: Vec<Item>,
    /// The pods weren't read in some cluster (yet, or the account may not list them).
    pods_unread: bool,
}

impl KubedogApp {
    fn why_data(&self, op: &powers::Op) -> Why {
        let now = kube::now_secs();
        let wants = wants_pods(op.id);
        let shown: Vec<&String> = self.active.iter().filter(|c| self.ctx_shown(c)).collect();
        // The pods of each cluster, when they were read.
        let pods: HashMap<&str, Option<Vec<&Value>>> = shown.iter().map(|c| (c.as_str(), if wants { self.refs(c, Kind::Pods, "") } else { None })).collect();
        let mut w = Why { all: vec![], tables: vec![], attn: vec![], pods: vec![], pods_unread: wants && pods.values().any(|p| p.is_none()) };
        let mut seen_pods: HashSet<(String, String, String)> = HashSet::new();
        let mut pod_rows = |ctx: &str, belongs: &str, lines: Vec<PodLine>, pods_: &mut Vec<Item>| {
            for l in lines {
                if !seen_pods.insert((ctx.to_string(), l.ns.clone(), l.name.clone())) {
                    continue;
                }
                let name = if l.ns.is_empty() { l.name.clone() } else { format!("{}/{}", l.ns, l.name) };
                let r = if l.restarts > 0 { l.restarts.to_string() } else { "-".into() };
                pods_.push(Item::new(l.tone, vec![name.clone(), l.status.clone(), belongs.to_string(), r]).tip(format!("{name}\n{}", l.status)).go(Some(obj(ctx, Kind::Pods, &l.ns, &l.name))));
            }
        };
        for key in op.find.iter().chain(op.more) {
            let Some(k) = self.crd_index(key).and_then(|i| self.crds.get(i as usize)) else { continue };
            let cols: Vec<&crds::PCol> = k.cols.iter().filter(|c| c.priority == 0).take(2).collect();
            struct R<'a> {
                item: Item,
                behind: usize,
                attn: Option<Attn>,
                lines: Vec<PodLine>,
                ctx: &'a str,
                name: String,
            }
            let mut rows: Vec<R> = vec![];
            for (c, o) in self.op_items(key) {
                let all_pods = pods.get(c).and_then(|p| p.as_ref());
                let behind = all_pods.map(|p| pods_behind(op.id, &k.kind, o, p)).unwrap_or_default();
                let causes = object_causes(op.id, &k.kind, o, now, if behind.is_empty() { None } else { Some(&behind[..]) });
                let (tone, word) = state_of(op.id, &k.kind, o, &causes);
                let full = self.full_name(c, o);
                let mut cells = vec![full.clone(), word.clone(), why_cell(&causes)];
                cells.push(if all_pods.is_some() { pod_cell(&behind) } else { "-".into() });
                cells.extend(cols.iter().map(|p| crds::cell_of(o, p).0));
                cells.push(kube::age(o["metadata"]["creationTimestamp"].as_str().unwrap_or("")));
                let tip = if causes.is_empty() { format!("{full}\n{}", face::generic(o).2.join("\n")) } else { format!("{full}\n\n{}", causes.iter().map(cause_text).collect::<Vec<_>>().join("\n\n")) };
                let go = self.custom_go(c, key, o);
                let attn = needs_look(&causes).then(|| Attn { name: full.clone(), right: word, tone, causes: causes.clone(), go: go.clone() });
                rows.push(R { item: Item::new(tone, cells).tip(tip).go(go), behind: behind.len(), attn, lines: pods_not_well(&behind), ctx: c, name: full });
            }
            let with_pods = wants && rows.iter().any(|r| r.behind > 0);
            let mut heads: Vec<(String, f32)> = vec![("Name".into(), 0.24), ("State".into(), 0.14), ("Why".into(), 0.3)];
            if with_pods {
                heads.push(("Pods".into(), 0.06));
            }
            heads.extend(cols.iter().map(|c| (c.name.clone(), 0.2 / cols.len().max(1) as f32)));
            heads.push(("Age".into(), 0.06));
            let mut items = vec![];
            for mut r in rows {
                if !with_pods {
                    r.item.cells.remove(3);
                }
                if op.find.contains(key) {
                    w.all.push(Item::new(r.item.tone, r.item.cells.clone()));
                }
                if let Some(a) = r.attn {
                    w.attn.push(a);
                }
                pod_rows(r.ctx, &r.name, r.lines, &mut w.pods);
                items.push(r.item);
            }
            w.tables.push((k.kind.clone(), heads, items, self.op_missing(key)));
        }
        // The operator's own pods come first: while it is down nothing else here is acted on.
        for (c, p) in pods.iter() {
            let Some(p) = p else { continue };
            if let Some(cause) = operator_cause(op.id, p) {
                let bad: Vec<PodLine> = pods_not_well(&operator_pods(op.id, p)).into_iter().filter(|l| l.tone != Tone::Info).collect();
                let go = bad.first().map(|l| obj(c, Kind::Pods, &l.ns, &l.name));
                let name = if self.active.len() > 1 { format!("{} · its own pods", ctx_label(c)) } else { "Its own pods".to_string() };
                w.attn.push(Attn { name, right: "pods not well".into(), tone: cause.tone, causes: vec![cause], go });
                pod_rows(c, "its own pods", bad, &mut w.pods);
            }
        }
        w.attn.sort_by(|a, b| a.causes.first().map(|c| rank_of(c.tone)).cmp(&b.causes.first().map(|c| rank_of(c.tone))).then(a.name.cmp(&b.name)));
        w.pods.sort_by(|a, b| rank_of(a.tone).cmp(&rank_of(b.tone)).then(a.cells[0].cmp(&b.cells[0])));
        w
    }

    /// The generic page of an operator's kinds: what needs a look with why and what to do, the pods that aren't
    /// well, then each kind as a table by its own columns.
    pub(super) fn why_page(&mut self, ui: &mut Ui, op: &powers::Op) -> Option<Go> {
        let w = self.why_data(op);
        face::show(ui, &summary(&w.all, "object"), Side::None);
        ui.add_space(10.0);
        self.bad_switch(ui);
        let mut go = None;
        if w.tables.is_empty() {
            said(ui, "The open clusters don't have it, or your account can't see it.", TEXT_SUBTLE());
        } else {
            go = attention_card(ui, op.id, "Needs a look", "the worst first: why, and what to do", &w.attn, (!w.all.is_empty()).then_some("no object is failing or waiting for someone"));
            if w.pods_unread {
                said(ui, "The pods behind each object aren't read (not yet, or your account may not list them), so only what the objects say is shown.", TEXT_SUBTLE());
                ui.add_space(8.0);
            }
            if !w.pods.is_empty() {
                let mut items = self.op_filter(w.pods);
                worst_first(&mut items);
                let g = table(ui, &format!("Pods that aren't well ({})", items.len()), "of these objects and their operator", &[("Pod", 0.38), ("State", 0.22), ("Belongs to", 0.28), ("Restarts", 0.08)], &items, 40, "None.");
                go = g.or(go);
            }
        }
        for (title, heads, items, missing) in w.tables {
            let mut items = self.op_filter(items);
            worst_first(&mut items);
            let heads: Vec<(&str, f32)> = heads.iter().map(|h| (h.0.as_str(), h.1)).collect();
            if let Some(g) = table(ui, &format!("{title} ({})", items.len()), "", &heads, &items, 60, missing.as_deref().unwrap_or("None.")) {
                go = Some(g);
            }
        }
        self.other_kinds(ui, op).or(go)
    }
}
