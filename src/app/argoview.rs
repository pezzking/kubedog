//! Argo CD's page: the figures and what needs attention, the apps by project, destination or ApplicationSet, one app
//! with its objects, its last sync, its source and its history, and the ApplicationSets with their generators. What
//! is decided (why an app is red, what a generator means) is in argo.rs; this draws it. Reading only: the two
//! buttons that ask for a sync or a roll back go through `self.request`, as every change does.

use super::argo::*;
use super::dash::{grid, line, tile};
use super::face::{many, Face, Fact, Side};
use super::incident::chip_button;
use super::ops::{ago, ns_of, obj, table, text, worst_first, Item};
use super::pg::{label_at, panel, pill};
use super::podxray::Go;
use super::work::{name_of, said};
use super::*;

/// What the page remembers between frames.
#[derive(Default)]
pub(super) struct ArgoUi {
    pub pick: Pick,
    pub group: Grouping,
    /// The group whose apps are listed alone.
    pub chosen: Option<String>,
    /// Every app that needs attention, not only the first few.
    pub all_attention: bool,
    /// Rows of the object tree opened or closed by hand (the others open when something is wrong in them).
    pub flipped: HashSet<String>,
    /// For pictures: the settings were taken from KUBEDOG_SHOT_ARGO.
    pub shot: bool,
}

/// An app, as the list and the attention card need it.
struct AppRow {
    ctx: String,
    ns: String,
    name: String,
    full: String,
    tone: Tone,
    word: String,
    causes: Vec<Cause>,
    put_back: String,
    project: String,
    dest: String,
    set: String,
    family: String,
    rev: String,
    synced: String,
    /// All it can be found by, lower case.
    hay: String,
}

impl AppRow {
    fn group(&self, g: Grouping) -> &str {
        match g {
            Grouping::None => "",
            Grouping::Project => &self.project,
            Grouping::Destination => &self.dest,
            Grouping::Set => &self.set,
        }
    }
    fn bad(&self) -> bool {
        matches!(self.tone, Tone::Danger | Tone::Warning)
    }
    /// Everything that is said about it, for a tip.
    fn tip(&self) -> String {
        let mut t = format!("{} (project {})", self.full, self.project);
        for c in &self.causes {
            t.push_str(&format!("\n\n{}\n{}{}{}", c.title, c.why, if c.said.is_empty() { String::new() } else { format!("\nArgo CD says: {}", c.said) }, if c.todo.is_empty() { String::new() } else { format!("\nWhat to do: {}", c.todo) }));
        }
        t
    }
}

/// Short word for a count of apps in a group: "2 failing, 1 to look at", or that all is well.
fn group_hint(red: usize, amber: usize) -> String {
    match (red, amber) {
        (0, 0) => "all well".into(),
        (r, 0) => format!("{r} failing"),
        (0, a) => format!("{a} to look at"),
        (r, a) => format!("{r} failing, {a} to look at"),
    }
}

fn open_web(ui: &Ui, url: &str) {
    // Only a click gets here; nothing is asked of the address before.
    if url.starts_with("https://") || url.starts_with("http://") {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
    }
}

/// A line "label  value" in a card; the value wraps.
fn kv(ui: &mut Ui, label: &str, value: &str, col: Color32) {
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(u(130.0), u(20.0)), Layout::left_to_right(Align::Min), |ui| {
            ui.set_min_width(u(130.0));
            ui.label(RichText::new(label).size(z(12.5)).color(TEXT_SUBTLE()));
        });
        ui.add(egui::Label::new(RichText::new(if value.is_empty() { "-" } else { value }).size(z(13.0)).color(col)).wrap());
    });
}

/// A web address in a card: opened in the browser on a click.
fn kv_link(ui: &mut Ui, label: &str, url: &str) {
    ui.horizontal_top(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(u(130.0), u(20.0)), Layout::left_to_right(Align::Min), |ui| {
            ui.set_min_width(u(130.0));
            ui.label(RichText::new(label).size(z(12.5)).color(TEXT_SUBTLE()));
        });
        let web = url.starts_with("https://") || url.starts_with("http://");
        let r = ui.add(egui::Label::new(RichText::new(url).size(z(13.0)).color(if web { PRIMARY_TEXT() } else { TEXT_DEFAULT() })).truncate().sense(if web { Sense::click() } else { Sense::hover() }));
        if web && r.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!("Opens {url} in the browser")).clicked() {
            open_web(ui, url);
        }
    });
}

/// A cause: its title as a pill, what it means, what Argo CD said, what to do.
pub(super) fn cause_block(ui: &mut Ui, c: &Cause) {
    ui.horizontal_wrapped(|ui| pill(ui, &c.title, tone_color(c.tone)));
    ui.add_space(2.0);
    if !c.why.is_empty() {
        said(ui, &c.why, TEXT_DEFAULT());
    }
    if !c.said.is_empty() {
        ui.add(egui::Label::new(RichText::new(&c.said).monospace().size(z(11.5)).color(TEXT_SUBTLE())).wrap());
    }
    if !c.todo.is_empty() {
        ui.add(egui::Label::new(RichText::new(format!("What to do: {}", c.todo)).size(z(12.5)).color(PRIMARY_TEXT())).wrap());
    }
    ui.add_space(8.0);
}

impl KubedogApp {
    /// An app's project as read (Null when it isn't among them), None when the projects weren't read.
    pub(super) fn argo_project(&self, ctx: &str, o: &Value) -> Option<Value> {
        let k = self.crds.get(self.crd_index(PROJECTS)? as usize)?;
        let l = self.lists.get(&Self::custom_list_key(ctx, k)).filter(|l| l.fetched.is_some() && l.error.is_none())?;
        let p = o["spec"]["project"].as_str().unwrap_or("default");
        Some(l.items.iter().find(|x| name_of(x) == p).cloned().unwrap_or(Value::Null))
    }

    /// Whether the objects of an app are in this cluster, so Kubedog has their pages.
    fn argo_here(&self, ctx: &str, o: &Value) -> bool {
        let server = self.contexts.iter().find(|c| c.name == ctx).map(|c| c.server.as_str()).unwrap_or("");
        let cluster = self.contexts.iter().find(|c| c.name == ctx).map(|c| c.cluster.as_str()).unwrap_or("");
        goes_here(o, ctx, cluster, server)
    }

    /// The apps in the shown clusters, each with what is said about it.
    fn argo_rows(&self, now: i64) -> Vec<AppRow> {
        let mut parents: HashMap<String, HashMap<(String, String), (String, String)>> = HashMap::new();
        let mut rows = vec![];
        for (c, o) in self.op_items(APPS) {
            let map = parents.entry(c.to_string()).or_insert_with(|| parent_map(self.op_all(c, APPS)));
            let (tone, word, _) = app_state(o);
            let project = self.argo_project(c, o);
            let causes = causes(o, project.as_ref(), now);
            let back = put_back(o, project.as_ref(), now).map(|b| b.short.to_string()).unwrap_or_default();
            let kids = children(o).len();
            let family = match (map.get(&(ns_of(o).to_string(), name_of(o).to_string())).cloned().or_else(|| tracked_parent(o)), kids) {
                (_, n) if n > 0 => many(n as i64, "app"),
                (Some(p), _) => format!("of {}", p.1),
                _ => String::new(),
            };
            let src = sources(o);
            let rev = src.first().map(|s| s.deployed.clone()).unwrap_or_default();
            let set = group_name(Grouping::Set, o);
            let (proj, dest) = (project_of(o), destination_of(o));
            let full = self.full_name(c, o);
            let hay = format!("{full} {proj} {dest} {set} {word} {} {family} {rev}", causes.iter().map(|c| c.title.as_str()).collect::<Vec<_>>().join(" ")).to_lowercase();
            rows.push(AppRow { ctx: c.to_string(), ns: ns_of(o).into(), name: name_of(o).into(), full, tone, word, causes, put_back: back, project: proj, dest, set, family, rev, synced: ago(now, pod::time_of(&o["status"]["operationState"]["finishedAt"])), hay });
        }
        rows
    }

    fn argo_items(&self, rows: &[&AppRow]) -> Vec<Item> {
        let idx = self.crd_index(APPS).unwrap_or(0);
        rows.iter()
            .map(|r| {
                let sel = crds::CustomSel { ctx: r.ctx.clone(), idx, ns: r.ns.clone(), name: r.name.clone() };
                let why = r.causes.iter().find(|c| rank_of(c.tone) < 3).map(|c| c.title.clone()).unwrap_or_default();
                Item::new(r.tone, vec![r.full.clone(), r.word.clone(), why, r.put_back.clone(), r.project.clone(), r.dest.clone(), r.family.clone(), r.rev.clone(), r.synced.clone()]).tip(r.tip()).go(Some(Go::Custom(sel)))
            })
            .collect()
    }

    /// For pictures: KUBEDOG_SHOT_ARGO="group=project,health=Degraded,sync=OutOfSync,pick=<group>,all=1".
    fn argo_shot_settings(&mut self) {
        if self.screenshot.is_none() || self.powers.argo.shot {
            return;
        }
        self.powers.argo.shot = true;
        let Ok(v) = std::env::var("KUBEDOG_SHOT_ARGO") else { return };
        for w in v.split(',') {
            let (k, x) = w.split_once('=').unwrap_or((w, ""));
            match k.trim() {
                "group" => self.powers.argo.group = match x {
                    "project" => Grouping::Project,
                    "destination" => Grouping::Destination,
                    "set" => Grouping::Set,
                    _ => Grouping::None,
                },
                "health" => self.powers.argo.pick.health = ["Healthy", "Progressing", "Degraded", "Missing", "Suspended", "Unknown"].into_iter().find(|h| *h == x),
                "sync" => self.powers.argo.pick.sync = ["Synced", "OutOfSync", "Unknown"].into_iter().find(|h| *h == x),
                "pick" => self.powers.argo.chosen = Some(x.to_string()),
                "all" => self.powers.argo.all_attention = true,
                _ => {}
            }
        }
    }

    pub(super) fn argo_page(&mut self, ui: &mut Ui) -> Option<Go> {
        self.argo_shot_settings();
        // For pictures: KUBEDOG_SHOT_OBJ=<app or set> opens its page, once it's read.
        if self.screenshot.is_some() && !self.shot_opened {
            if let Ok(n) = std::env::var("KUBEDOG_SHOT_OBJ") {
                for key in [APPS, SETS] {
                    if let Some((c, o)) = self.op_items(key).into_iter().find(|(_, o)| name_of(o) == n) {
                        let sel = crds::CustomSel { ctx: c.to_string(), idx: self.crd_index(key).unwrap_or(0), ns: ns_of(o).into(), name: n.clone() };
                        self.powers.sel = Some(sel);
                        self.shot_opened = true;
                        break;
                    }
                }
            }
        }
        if let Some(s) = self.powers.sel.clone() {
            return if Some(s.idx) == self.crd_index(SETS) { self.argo_set(ui, &s) } else { self.argo_app(ui, &s) };
        }
        let now = kube::now_secs();
        let all = self.argo_rows(now);
        // What is read of the apps, kept apart from `self` so the page can change what it remembers.
        let (c, n_projects, n_clusters, pass, sums, order) = {
            let apps = self.op_items(APPS);
            let refs: Vec<&Value> = apps.iter().map(|x| x.1).collect();
            let sums = if self.powers.argo.group == Grouping::None { vec![] } else { group_sums(&refs, self.powers.argo.group) };
            let order: Vec<String> = sums.iter().map(|g| g.name.clone()).collect();
            (counts(refs.iter().copied()), refs.iter().map(|o| project_of(o)).collect::<HashSet<_>>().len(), refs.iter().map(|o| cluster_of(o)).collect::<HashSet<_>>().len(), refs.iter().map(|o| self.powers.argo.pick.allows(o)).collect::<Vec<bool>>(), sums, order)
        };
        let sets = self.op_items(SETS).len();
        let q = self.search_words();
        let (red, amber) = (all.iter().filter(|r| r.tone == Tone::Danger).count(), all.iter().filter(|r| r.tone == Tone::Warning).count());
        let (tone, head) = if all.is_empty() {
            (Tone::Muted, "No apps here".to_string())
        } else if red > 0 {
            (Tone::Danger, format!("{} failing", many(red as i64, "app")))
        } else if amber > 0 {
            (Tone::Warning, format!("{} to look at", many(amber as i64, "app")))
        } else {
            (Tone::Success, format!("{} healthy", many(all.len() as i64, "app")))
        };
        let mut sub = vec![many(all.len() as i64, "app"), many(n_projects as i64, "project")];
        if n_clusters > 1 {
            sub.push(many(n_clusters as i64, "destination cluster"));
        }
        if sets > 0 {
            sub.push(many(sets as i64, "application set"));
        }
        face::show(ui, &Face { tone, head, sub: sub.join(" · "), notes: vec![], pills: vec![], facts: vec![] }, Side::None);
        ui.add_space(10.0);
        self.argo_figures(ui, &c);
        ui.add_space(12.0);

        // Chips and the filter box narrow what is listed; the figures above stay as they were.
        let bad_only = self.powers.bad_only;
        let group = self.powers.argo.group;
        let chosen = self.powers.argo.chosen.clone();
        let shown: Vec<&AppRow> = all.iter().zip(&pass).filter(|(r, ok)| **ok && (q.is_empty() || r.hay.contains(&q)) && (!bad_only || r.bad()) && chosen.as_deref().map(|g| r.group(group) == g).unwrap_or(true)).map(|(r, _)| r).collect();
        let mut go = None;
        if let Some(g) = self.argo_attention(ui, &all, &pass, &q) {
            go = Some(g);
        }

        // How the list is grouped.
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Grouping by").size(z(12.5)).color(TEXT_SUBTLE()));
            for (g, t) in Grouping::ALL {
                if chip_button(ui, t, group == g) {
                    self.powers.argo.group = g;
                    self.powers.argo.chosen = None;
                }
            }
            ui.add_space(12.0);
            ui.checkbox(&mut self.powers.bad_only, "Only what needs a look");
            if self.powers.argo.pick.any() && button(ui, "Clear the figures' filter", false, false) {
                self.powers.argo.pick = Pick::default();
            }
        });
        ui.add_space(6.0);
        if group != Grouping::None {
            let mut clicked: Option<String> = None;
            grid(ui, sums.len().min(60), u(200.0), u(64.0), 10.0, |ui, i, r| {
                let g = &sums[i];
                let accent = if g.red > 0 { DANGER() } else if g.amber > 0 { WARNING() } else { SUCCESS() };
                tile(ui, r, &format!("{} · {}", g.name, if g.apps == 1 { "app" } else { "apps" }), &g.apps.to_string(), &group_hint(g.red, g.amber), accent);
                if chosen.as_deref() == Some(g.name.as_str()) {
                    ui.painter().rect_stroke(r, CornerRadius::same(8), Stroke::new(1.5, PRIMARY()), egui::StrokeKind::Inside);
                }
                let resp = ui.interact(r, ui.id().with(("argo-group", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.on_hover_text(format!("{}: {} · click to list only these", g.name, many(g.apps as i64, "app"))).clicked() {
                    clicked = Some(g.name.clone());
                }
            });
            if sums.len() > 60 {
                said(ui, &format!("and {} more groups: filter to find them", sums.len() - 60), TEXT_PLACEHOLDER());
            }
            if let Some(g) = clicked {
                self.powers.argo.chosen = if chosen.as_deref() == Some(g.as_str()) { None } else { Some(g) };
            }
            ui.add_space(10.0);
        }

        let none = self.op_missing(APPS).unwrap_or(if all.is_empty() { "None.".into() } else { "None with these filters.".to_string() });
        let heads: [(&str, f32); 9] = [("App", 0.17), ("State", 0.1), ("Why", 0.22), ("Put back", 0.08), ("Project", 0.08), ("Destination", 0.13), ("App of apps", 0.08), ("Revision", 0.07), ("Synced", 0.07)];
        let hint = "click one for what's in it, why it is red and what to do";
        let g = if group == Grouping::None || chosen.is_some() {
            let mut items = self.argo_items(&shown);
            worst_first(&mut items);
            table(ui, &format!("Applications ({})", items.len()), hint, &heads, &items, 200, &none)
        } else {
            let mut out = None;
            let mut names: Vec<String> = vec![];
            for r in &shown {
                if !names.iter().any(|n| n == r.group(group)) {
                    names.push(r.group(group).to_string());
                }
            }
            // The worst group first, as the tiles are.
            names.sort_by_key(|n| order.iter().position(|o| o == n).unwrap_or(usize::MAX));
            if names.is_empty() {
                out = table(ui, "Applications (0)", hint, &heads, &[], 1, &none);
            }
            for n in names {
                let part: Vec<&AppRow> = shown.iter().filter(|r| r.group(group) == n).copied().collect();
                let mut items = self.argo_items(&part);
                worst_first(&mut items);
                let (r, a) = (part.iter().filter(|r| r.tone == Tone::Danger).count(), part.iter().filter(|r| r.tone == Tone::Warning).count());
                if let Some(x) = table(ui, &format!("{n} ({})", items.len()), &group_hint(r, a), &heads, &items, 25, &none) {
                    out = Some(x);
                }
            }
            out
        };
        match g {
            // Opens here, with its objects and history.
            Some(Go::Custom(s)) => self.powers.sel = Some(s),
            g => go = g.or(go),
        }
        if let Some(g) = self.argo_sets(ui, &all, &q) {
            match g {
                Go::Custom(s) => self.powers.sel = Some(s),
                g => go = Some(g),
            }
        }
        go
    }

    /// The big figures: apps by sync and by health. A click picks one, as a chip.
    fn argo_figures(&mut self, ui: &mut Ui, c: &Counts) {
        #[derive(Clone, Copy)]
        enum Which {
            Sync(&'static str),
            Health(&'static str),
        }
        let mut tiles: Vec<(&str, usize, &str, Color32, Which)> = vec![
            ("Synced", c.synced, "in step with Git", SUCCESS(), Which::Sync("Synced")),
            ("Out of sync", c.out_of_sync, "differs from Git", WARNING(), Which::Sync("OutOfSync")),
        ];
        if c.sync_unknown > 0 {
            tiles.push(("Sync not known", c.sync_unknown, "not compared", TEXT_SUBTLE(), Which::Sync("Unknown")));
        }
        tiles.extend([
            ("Healthy", c.healthy, "working", SUCCESS(), Which::Health("Healthy")),
            ("Progressing", c.progressing, "still starting", INFO(), Which::Health("Progressing")),
            ("Degraded", c.degraded, "not working", DANGER(), Which::Health("Degraded")),
            ("Missing", c.missing, "not in the cluster", DANGER(), Which::Health("Missing")),
            ("Suspended", c.suspended, "paused", TEXT_SUBTLE(), Which::Health("Suspended")),
        ]);
        if c.health_unknown > 0 {
            tiles.push(("Health not known", c.health_unknown, "no health yet", TEXT_SUBTLE(), Which::Health("Unknown")));
        }
        let pick = self.powers.argo.pick.clone();
        let mut clicked = None;
        grid(ui, tiles.len(), u(132.0), u(70.0), 10.0, |ui, i, r| {
            let (label, n, hint, accent, which) = &tiles[i];
            let on = match which {
                Which::Sync(w) => pick.sync == Some(*w),
                Which::Health(w) => pick.health == Some(*w),
            };
            tile(ui, r, label, &n.to_string(), hint, if *n == 0 { TEXT_PLACEHOLDER() } else { *accent });
            if on {
                ui.painter().rect_stroke(r, CornerRadius::same(8), Stroke::new(1.5, PRIMARY()), egui::StrokeKind::Inside);
            }
            let resp = ui.interact(r, ui.id().with(("argo-figure", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.on_hover_text(format!("{n} of {} apps are {}: click to list only those", c.total, label.to_lowercase())).clicked() {
                clicked = Some(*which);
            }
        });
        if let Some(w) = clicked {
            let p = &mut self.powers.argo.pick;
            match w {
                Which::Sync(s) => p.sync = if p.sync == Some(s) { None } else { Some(s) },
                Which::Health(h) => p.health = if p.health == Some(h) { None } else { Some(h) },
            }
        }
    }

    /// The apps that need a person, the worst first, each with why and what to do.
    fn argo_attention(&mut self, ui: &mut Ui, all: &[AppRow], pass: &[bool], q: &str) -> Option<Go> {
        let mut rows: Vec<&AppRow> = all.iter().zip(pass).filter(|(r, ok)| **ok && needs_look(&r.causes) && (q.is_empty() || r.hay.contains(q))).map(|(r, _)| r).collect();
        rows.sort_by(|a, b| a.causes.first().map(|c| rank_of(c.tone)).cmp(&b.causes.first().map(|c| rank_of(c.tone))).then(a.full.cmp(&b.full)));
        if rows.is_empty() {
            if !all.is_empty() {
                card(ui, |ui| {
                    ui.horizontal(|ui| {
                        pill(ui, "Nothing needs attention", SUCCESS());
                        ui.label(RichText::new("no app is failing or waiting for someone").size(z(12.5)).color(TEXT_SUBTLE()));
                    });
                });
                ui.add_space(12.0);
            }
            return None;
        }
        let idx = self.crd_index(APPS).unwrap_or(0);
        let limit = if self.powers.argo.all_attention { 60 } else { 6 };
        let mut go = None;
        let mut more = None;
        card(ui, |ui| {
            panel(ui, &format!("Needs attention ({})", rows.len()), "the worst first: why, and what to do");
            ui.spacing_mut().item_spacing.y = 0.0;
            for r in rows.iter().take(limit) {
                let (rect, resp) = line(ui, u(60.0), true);
                let col = tone_color(r.tone);
                ui.painter().circle_filled(egui::pos2(rect.left() + u(5.0), rect.top() + u(14.0)), u(4.5), col);
                let room = rect.width() - u(30.0);
                // The state sits at the right; the name gets the rest (so two apps with alike names stay apart when narrow).
                let sw = (room * 0.36).min(u(280.0));
                label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.top() + u(14.0)), &r.full, 13.5, TEXT_DEFAULT(), room - sw - u(10.0));
                label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0) + room - sw, rect.top() + u(14.0)), &format!("{} · {}", r.word, r.project), 12.0, col, sw);
                let first = r.causes.iter().find(|c| rank_of(c.tone) < 2);
                if let Some(c) = first {
                    label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.top() + u(33.0)), &format!("{}. {}", c.title, c.why), 12.5, TEXT_MUTED(), room);
                    if !c.todo.is_empty() {
                        label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.top() + u(49.0)), &format!("→ {}", c.todo), 12.0, PRIMARY_TEXT(), room);
                    }
                }
                if resp.on_hover_text(truncate(&r.tip(), 1200)).clicked() {
                    go = Some(Go::Custom(crds::CustomSel { ctx: r.ctx.clone(), idx, ns: r.ns.clone(), name: r.name.clone() }));
                }
            }
            if rows.len() > limit {
                if button(ui, &format!("Show all {}", rows.len()), false, false) {
                    more = Some(true);
                }
            } else if self.powers.argo.all_attention && rows.len() > 6 && button(ui, "Show fewer", false, false) {
                more = Some(false);
            }
        });
        ui.add_space(12.0);
        if let Some(m) = more {
            self.powers.argo.all_attention = m;
        }
        go
    }

    /// The ApplicationSets: how each is, what its generators are, how many apps it made.
    fn argo_sets(&mut self, ui: &mut Ui, all: &[AppRow], q: &str) -> Option<Go> {
        let sets: Vec<(String, Value)> = self.op_items(SETS).into_iter().map(|(c, o)| (c.to_string(), o.clone())).collect();
        if sets.is_empty() {
            return None;
        }
        let idx = self.crd_index(SETS).unwrap_or(0);
        let mut items: Vec<Item> = sets
            .iter()
            .map(|(c, o)| {
                let (tone, word, why) = set_state(o);
                let made: Vec<&AppRow> = all.iter().filter(|r| r.ctx == *c && r.set == name_of(o) && r.ns == ns_of(o)).collect();
                let bad = made.iter().filter(|r| r.bad()).count();
                let gens = generators(o).join("; ");
                let makes = if bad > 0 { format!("{}, {bad} to look at", many(made.len() as i64, "app")) } else { many(made.len() as i64, "app") };
                let said = why.first().map(|c| format!("{}. {}", c.title, c.why)).unwrap_or_default();
                let sel = crds::CustomSel { ctx: c.clone(), idx, ns: ns_of(o).into(), name: name_of(o).into() };
                Item::new(tone, vec![self.full_name(c, o), word.clone(), if said.is_empty() { gens.clone() } else { said.clone() }, makes]).tip(format!("{}\n\nGenerators: {}\n{}", self.full_name(c, o), if gens.is_empty() { "none written".to_string() } else { gens }, why.iter().map(|c| format!("{}: {}{}", c.title, c.why, if c.todo.is_empty() { String::new() } else { format!(" What to do: {}", c.todo) })).collect::<Vec<_>>().join("\n"))).go(Some(Go::Custom(sel)))
            })
            .collect();
        if !q.is_empty() {
            items.retain(|i| i.cells.iter().any(|c| c.to_lowercase().contains(q)));
        }
        if self.powers.bad_only {
            items.retain(|i| i.bad());
        }
        worst_first(&mut items);
        table(ui, &format!("Application sets ({})", items.len()), "they make apps from a list, a Git folder, clusters or pull requests: click one for its generators", &[("Set", 0.2), ("State", 0.1), ("Generators, or what is wrong", 0.5), ("Makes", 0.2)], &items, 60, "None.")
    }

    /// One ApplicationSet: its state, its generators in plain words, what its template makes, and the apps it made.
    fn argo_set(&mut self, ui: &mut Ui, s: &crds::CustomSel) -> Option<Go> {
        let mut go = None;
        let id = pg::PgId { ctx: s.ctx.clone(), ns: s.ns.clone(), name: s.name.clone() };
        if self.super_back(ui, &id, "Argo CD") {
            self.powers.sel = None;
            return None;
        }
        let Some(o) = self.op_all(&s.ctx, SETS).iter().find(|o| name_of(o) == s.name && ns_of(o) == s.ns).cloned() else {
            said(ui, "This set is no longer there.", TEXT_SUBTLE());
            return None;
        };
        let now = kube::now_secs();
        let (tone, word, why) = set_state(&o);
        ui.horizontal(|ui| {
            ui.label(RichText::new(&s.name).size(z(20.0)).color(TEXT_DEFAULT()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Object page", false, false) {
                    go = self.custom_go(&s.ctx, SETS, &o);
                }
            });
        });
        ui.add_space(6.0);
        let all: Vec<Value> = self.op_all(&s.ctx, APPS).to_vec();
        let made = apps_of_set(&o, &all);
        let (red, amber) = (made.iter().filter(|a| app_state(a).0 == Tone::Danger).count(), made.iter().filter(|a| app_state(a).0 == Tone::Warning).count());
        let mut facts = vec![Fact::new("Namespace", s.ns.clone()), Fact::new("Apps made", made.len().to_string()), Fact::new("Failing", red.to_string()).col(if red > 0 { DANGER() } else { TEXT_DEFAULT() }), Fact::new("To look at", amber.to_string()).col(if amber > 0 { WARNING() } else { TEXT_DEFAULT() })];
        if let Some(n) = o["status"]["resourcesCount"].as_i64() {
            facts.push(Fact::new("Argo CD counts", many(n, "app")));
        }
        if o["spec"]["goTemplate"] == true {
            facts.push(Fact::new("Template", "Go template"));
        }
        face::show(ui, &Face { tone, head: word, sub: format!("makes {}", many(made.len() as i64, "app")), notes: vec![], pills: vec![], facts }, Side::None);
        ui.add_space(12.0);
        if !why.is_empty() {
            card(ui, |ui| {
                panel(ui, "What is wrong, and what to do", "from the set's conditions");
                for c in &why {
                    cause_block(ui, c);
                }
            });
            ui.add_space(12.0);
        }
        card(ui, |ui| {
            let gens = o["spec"]["generators"].as_array().cloned().unwrap_or_default();
            panel(ui, &format!("Generators ({})", gens.len()), "each makes a set of values; the template makes an app for each");
            if gens.is_empty() {
                said(ui, "None written: the set makes nothing.", TEXT_SUBTLE());
            }
            for (i, g) in gens.iter().enumerate() {
                kv(ui, &format!("Generator {}", i + 1), &generator_words(g), TEXT_DEFAULT());
                if let Some(n) = g.as_object().and_then(|m| m.values().find_map(|v| v["requeueAfterSeconds"].as_i64())).or(g["requeueAfterSeconds"].as_i64()) {
                    kv(ui, "", &format!("looked at again every {}", kube::human_duration(n)), TEXT_SUBTLE());
                }
            }
        });
        ui.add_space(12.0);
        let tf = template_facts(&o);
        if !tf.is_empty() {
            card(ui, |ui| {
                panel(ui, "What its template makes", "");
                for (k, v) in &tf {
                    kv(ui, k, v, TEXT_DEFAULT());
                }
            });
            ui.add_space(12.0);
        }
        let idx = self.crd_index(APPS).unwrap_or(0);
        let mut items: Vec<Item> = made
            .iter()
            .map(|a| {
                let (t, w, reasons) = app_state(a);
                let c = causes(a, self.argo_project(&s.ctx, a).as_ref(), now);
                let why = c.iter().find(|c| rank_of(c.tone) < 2).map(|c| c.title.clone()).unwrap_or_default();
                Item::new(t, vec![name_of(a).to_string(), w, why, destination_of(a), project_of(a)]).tip(reasons.join("\n")).go(Some(Go::Custom(crds::CustomSel { ctx: s.ctx.clone(), idx, ns: ns_of(a).into(), name: name_of(a).into() })))
            })
            .collect();
        worst_first(&mut items);
        match table(ui, &format!("Apps it made ({})", items.len()), "", &[("App", 0.24), ("State", 0.14), ("Why", 0.3), ("Destination", 0.18), ("Project", 0.14)], &items, 200, "None yet.") {
            Some(Go::Custom(c)) => {
                self.powers.sel = Some(c);
                None
            }
            g => g.or(go),
        }
    }

    /// One app: why it is how it is, its objects, the last sync, its source, its history.
    fn argo_app(&mut self, ui: &mut Ui, s: &crds::CustomSel) -> Option<Go> {
        let mut go = None;
        let id = pg::PgId { ctx: s.ctx.clone(), ns: s.ns.clone(), name: s.name.clone() };
        if self.super_back(ui, &id, "Argo CD") {
            self.powers.sel = None;
            return None;
        }
        let Some(o) = self.op_all(&s.ctx, APPS).iter().find(|o| name_of(o) == s.name && ns_of(o) == s.ns).cloned() else {
            said(ui, "This app is no longer there.", TEXT_SUBTLE());
            return None;
        };
        let now = kube::now_secs();
        let (tone, head, _) = app_state(&o);
        let (spec, st) = (&o["spec"], &o["status"]);
        let project = self.argo_project(&s.ctx, &o);
        let mut why = causes(&o, project.as_ref(), now);
        let local = self.argo_here(&s.ctx, &o);
        if local {
            self.argo_pod_hints(&s.ctx, &o, &mut why);
        }
        let auto = &spec["syncPolicy"]["automated"];
        let is_auto = auto.is_object() && auto["enabled"] != false;
        // Asking for a sync or a roll back goes through the lock and a confirmation, as every change does.
        ui.horizontal(|ui| {
            ui.label(RichText::new(&s.name).size(z(20.0)).color(TEXT_DEFAULT()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if button(ui, "Sync", true, false) {
                    let body = format!("Ask Argo CD to sync “{}” now? It applies what's in Git; nothing is pruned.", s.name);
                    self.request(Action::Run { sel: Selected { ctx: s.ctx.clone(), kind: Kind::Pods, ns: s.ns.clone(), name: s.name.clone() }, args: patch_args(&s.ctx, &s.ns, APPS, &s.name, &sync_patch(&o, None)), what: format!("Sync of {} asked for", s.name) }, "Sync".into(), body, "Sync", false);
                }
                if button(ui, "Compare again", false, false) {
                    let args = ["--context", &s.ctx, "-n", &s.ns, "annotate", APPS, &s.name, "argocd.argoproj.io/refresh=normal", "--overwrite"].iter().map(|x| x.to_string()).collect();
                    self.request(Action::Run { sel: Selected { ctx: s.ctx.clone(), kind: Kind::Pods, ns: s.ns.clone(), name: s.name.clone() }, args, what: format!("{} is compared with Git again", s.name) }, "Compare again".into(), format!("Ask Argo CD to compare “{}” with Git again? It sets an annotation; nothing is synced by it, unless auto-sync is on.", s.name), "Compare", false);
                }
                if button(ui, "Object page", false, false) {
                    go = Some(Go::Custom(s.clone()));
                }
            });
        });
        ui.add_space(6.0);
        let srcs = sources(&o);
        let on = |b: bool| if b { "on" } else { "off" };
        let (heal, prune) = (is_auto && auto["selfHeal"] == true, is_auto && auto["prune"] == true);
        let made_by = match (set_of(&o), parent_of(self.op_all(&s.ctx, APPS), &o)) {
            (Some(n), _) => format!("set {n}"),
            (None, Some(p)) => format!("app {}", p.1),
            _ => "by hand".into(),
        };
        let f = Face {
            tone,
            head,
            sub: format!("last sync {} · compared {}", ago(now, pod::time_of(&st["operationState"]["finishedAt"])), ago(now, pod::time_of(&st["reconciledAt"]))),
            notes: vec![],
            pills: vec![],
            facts: vec![
                Fact::new("Project", project_of(&o)),
                Fact::new("Made by", made_by),
                Fact::new("Goes to", destination_of(&o)),
                Fact::new("Source", srcs.first().map(|x| x.repo.clone()).unwrap_or_default()),
                Fact::new("Target revision", srcs.first().map(|x| x.target.clone()).unwrap_or_default()),
                Fact::new("Deployed revision", srcs.first().map(|x| x.deployed.clone()).unwrap_or_default()),
                Fact::new("Sync", sync_of(&o)),
                Fact::new("Health", health_of(&o)),
                Fact::new("Auto-sync", on(is_auto)).col(if is_auto { SUCCESS() } else { TEXT_MUTED() }),
                Fact::new("Self-heal", on(heal)).col(if heal { SUCCESS() } else { TEXT_MUTED() }),
                Fact::new("Prune", on(prune)).col(if prune { SUCCESS() } else { TEXT_MUTED() }),
            ],
        };
        face::show(ui, &f, Side::None);
        ui.add_space(12.0);
        if !why.is_empty() {
            card(ui, |ui| {
                panel(ui, if needs_look(&why) { "Why it is not well, and what to do" } else { "Good to know" }, "worked out from what Argo CD reports on the app");
                for c in &why {
                    cause_block(ui, c);
                }
            });
            ui.add_space(12.0);
        }
        if let Some(g) = self.argo_tree(ui, s, &o, local) {
            match g {
                Go::Custom(c) if Some(c.idx) == self.crd_index(APPS) => {
                    self.powers.sel = Some(c);
                    return None;
                }
                g => go = Some(g),
            }
        }
        self.argo_operation(ui, &o, now);
        // Source and revision.
        card(ui, |ui| {
            panel(ui, if srcs.len() > 1 { "Sources and revisions" } else { "Source and revision" }, "where the manifests come from, and the commit that was compared");
            for (i, x) in srcs.iter().enumerate() {
                if srcs.len() > 1 {
                    ui.label(RichText::new(format!("Source {}", i + 1)).size(z(12.5)).strong().color(TEXT_MUTED()));
                }
                kv_link(ui, "Repository", &x.repo);
                kv(ui, "Takes", &x.what, TEXT_DEFAULT());
                kv(ui, "Target revision", &x.target, TEXT_DEFAULT());
                kv(ui, "Deployed revision", &x.deployed, TEXT_DEFAULT());
                for e in &x.extras {
                    kv(ui, "", e, TEXT_MUTED());
                }
                ui.add_space(4.0);
            }
            if srcs.is_empty() {
                said(ui, "No source is written in the app.", TEXT_SUBTLE());
            }
        });
        ui.add_space(12.0);
        self.argo_policy(ui, &o, project.as_ref(), now);
        // App of apps: the one that makes this app, and those it makes.
        let all = self.op_all(&s.ctx, APPS).to_vec();
        let idx = self.crd_index(APPS).unwrap_or(0);
        let row = |role: &str, ns: &str, name: &str| -> Item {
            match all.iter().find(|a| ns_of(a) == ns && name_of(a) == name) {
                Some(a) => {
                    let (t, w, _) = app_state(a);
                    Item::new(t, vec![name.to_string(), w, role.to_string(), ns.to_string()]).go(Some(Go::Custom(crds::CustomSel { ctx: s.ctx.clone(), idx, ns: ns.into(), name: name.into() })))
                }
                None => Item::new(Tone::Muted, vec![name.to_string(), "not seen".into(), role.to_string(), ns.to_string()]).tip(format!("{name}: not among the apps read here (another namespace, or not made yet)")),
            }
        };
        let mut fam: Vec<Item> = parent_of(&all, &o).map(|(ns, n)| row("makes this app", &ns, &n)).into_iter().collect();
        let mut kids: Vec<Item> = children(&o).iter().map(|(ns, n)| row("made by this app", ns, n)).collect();
        worst_first(&mut kids);
        fam.extend(kids);
        if !fam.is_empty() {
            match table(ui, "App of apps", "the app that makes this one, and the apps it makes", &[("App", 0.36), ("State", 0.2), ("", 0.24), ("Namespace", 0.2)], &fam, 100, "") {
                Some(Go::Custom(c)) => {
                    self.powers.sel = Some(c);
                    return None;
                }
                g => go = g.or(go),
            }
        }
        if let Some(h) = self.argo_history(ui, &o, is_auto, now) {
            let body = format!("Roll “{}” back to #{} ({})? Argo CD applies that revision; nothing is pruned.", s.name, h["id"], revision(h["revision"].as_str().unwrap_or("")));
            self.request(Action::Run { sel: Selected { ctx: s.ctx.clone(), kind: Kind::Pods, ns: s.ns.clone(), name: s.name.clone() }, args: patch_args(&s.ctx, &s.ns, APPS, &s.name, &sync_patch(&o, Some(&h))), what: format!("Rollback of {} asked for", s.name) }, "Roll back".into(), body, "Roll back", false);
        }
        // Images and addresses it shows.
        let images: Vec<String> = st["summary"]["images"].as_array().into_iter().flatten().filter_map(|i| i.as_str().map(String::from)).collect();
        let urls: Vec<String> = st["summary"]["externalURLs"].as_array().into_iter().flatten().filter_map(|i| i.as_str().map(String::from)).collect();
        if !images.is_empty() || !urls.is_empty() {
            ui.add_space(12.0);
            card(ui, |ui| {
                panel(ui, "Images and addresses", "what Argo CD sees running, and the links the app shows");
                for (i, im) in images.iter().take(20).enumerate() {
                    kv(ui, if i == 0 { "Images" } else { "" }, im, TEXT_DEFAULT());
                }
                if images.len() > 20 {
                    kv(ui, "", &format!("and {} more", images.len() - 20), TEXT_SUBTLE());
                }
                for (i, url) in urls.iter().take(10).enumerate() {
                    kv_link(ui, if i == 0 { "Addresses" } else { "" }, url);
                }
            });
        }
        go
    }

    /// The pods a workload of an app made, from the pods read in its cluster.
    fn argo_workload_pods(&self, ctx: &str, r: &Res) -> Vec<&Value> {
        let Some(kind) = workload::kind_named(&r.kind).filter(|k| matches!(k, Kind::Deployments | Kind::StatefulSets | Kind::DaemonSets | Kind::ReplicaSets | Kind::Jobs)) else { return vec![] };
        let Some(w) = self.refs(ctx, kind, &r.ns).and_then(|l| l.into_iter().find(|w| name_of(w) == r.name)) else { return vec![] };
        pods_of(&r.kind, w, &self.refs(ctx, Kind::Pods, &r.ns).unwrap_or_default())
    }

    /// What the pods under a degraded workload say, added to its cause.
    fn argo_pod_hints(&self, ctx: &str, o: &Value, why: &mut [Cause]) {
        for r in app_objects(o).iter().filter(|r| r.health == "Degraded") {
            let words = pod_words(&self.argo_workload_pods(ctx, r).iter().map(|p| resources::pod_status(p)).collect::<Vec<_>>());
            if words.is_empty() {
                continue;
            }
            if let Some(c) = why.iter_mut().find(|c| c.title == format!("{} {} is degraded", r.kind, r.name)) {
                c.why = format!("{} Its pods: {words}.", c.why);
                c.todo = "Open one of its pods in the list below: its events and logs say why.".into();
            }
        }
    }

    /// The objects of an app as a tree: the app, what it manages (the ones that aren't well first), and for a workload
    /// in this cluster its pods.
    fn argo_tree(&mut self, ui: &mut Ui, s: &crds::CustomSel, o: &Value, local: bool) -> Option<Go> {
        struct Line {
            depth: f32,
            key: String,
            kind: String,
            name: String,
            tone: Tone,
            word: String,
            message: String,
            go: Option<Go>,
            /// Has children: open or not.
            kids: Option<bool>,
        }
        let res = app_objects(o);
        let q = self.search_words();
        let bad_only = self.powers.bad_only;
        let mut lines: Vec<Line> = vec![];
        let (app_tone, app_word, _) = app_state(o);
        lines.push(Line { depth: 0.0, key: String::new(), kind: "Application".into(), name: s.name.clone(), tone: app_tone, word: app_word, message: String::new(), go: None, kids: None });
        let mut shown = 0usize;
        for r in &res {
            if bad_only && !matches!(r.tone, Tone::Danger | Tone::Warning) {
                continue;
            }
            if !q.is_empty() && !format!("{} {} {}", r.kind, r.name, r.word()).to_lowercase().contains(&q) {
                continue;
            }
            shown += 1;
            if shown > 150 {
                break;
            }
            let key = format!("{}|{}|{}|{}", s.ctx, r.ns, r.kind, r.name);
            // The pods of a workload, from the pods read in this cluster.
            let kids: Vec<&Value> = if local { self.argo_workload_pods(&s.ctx, r) } else { vec![] };
            let default_open = matches!(r.tone, Tone::Danger | Tone::Warning | Tone::Info);
            let open = default_open != self.powers.argo.flipped.contains(&key);
            let go = if local { object_go(self, &s.ctx, &r.group, &r.kind, &r.ns, &r.name) } else { None };
            lines.push(Line { depth: 1.0, key: key.clone(), kind: r.kind.clone(), name: r.name.clone(), tone: r.tone, word: r.word(), message: if r.prune { "Git no longer has it".into() } else { r.message.clone() }, go, kids: if kids.is_empty() { None } else { Some(open) } });
            if open {
                for p in kids.iter().take(40) {
                    let status = resources::pod_status(p);
                    let restarts: i64 = p["status"]["containerStatuses"].as_array().into_iter().flatten().map(|c| c["restartCount"].as_i64().unwrap_or(0)).sum();
                    lines.push(Line { depth: 2.0, key: String::new(), kind: "Pod".into(), name: name_of(p).to_string(), tone: resources::status_tone(&status), word: status, message: if restarts > 0 { format!("restarted {restarts} times") } else { String::new() }, go: Some(obj(&s.ctx, Kind::Pods, ns_of(p), name_of(p))), kids: None });
                }
            }
        }
        let mut go = None;
        let mut flip: Option<String> = None;
        let nothing = res.is_empty();
        card(ui, |ui| {
            panel(ui, &format!("What's in it ({})", res.len()), if local { "the ones that aren't well first; a click opens the object here" } else { "this app goes to another cluster, so its objects can't be opened here" });
            ui.spacing_mut().item_spacing.y = 0.0;
            if nothing {
                said(ui, "Nothing. Argo CD hasn't listed any object for this app yet.", TEXT_SUBTLE());
            }
            for l in &lines {
                let (r, resp) = line(ui, u(28.0), l.go.is_some() || l.kids.is_some());
                let x0 = r.left() + u(l.depth * 20.0);
                if l.depth > 0.0 {
                    // The line from the parent.
                    let x = r.left() + u((l.depth - 1.0) * 20.0 + 9.0);
                    ui.painter().line_segment([egui::pos2(x, r.top()), egui::pos2(x, r.center().y)], Stroke::new(1.0, BORDER_DEFAULT()));
                    ui.painter().line_segment([egui::pos2(x, r.center().y), egui::pos2(x0 + u(2.0), r.center().y)], Stroke::new(1.0, BORDER_DEFAULT()));
                }
                let dot = if matches!(l.tone, Tone::Muted | Tone::Normal) { TEXT_PLACEHOLDER() } else { tone_color(l.tone) };
                match l.kids {
                    Some(open) => {
                        ui.painter().text(egui::pos2(x0 + u(8.0), r.center().y), egui::Align2::CENTER_CENTER, if open { "▾" } else { "▸" }, FontId::proportional(z(12.0)), TEXT_MUTED());
                    }
                    None => {
                        ui.painter().circle_filled(egui::pos2(x0 + u(8.0), r.center().y), u(4.0), dot);
                    }
                }
                let w = r.width();
                let name_x = x0 + u(20.0) + u(150.0);
                label_at(ui, ui.painter(), egui::pos2(x0 + u(20.0), r.center().y), &l.kind, 12.0, TEXT_SUBTLE(), u(144.0));
                label_at(ui, ui.painter(), egui::pos2(name_x, r.center().y), &l.name, 13.0, if l.go.is_some() { PRIMARY_TEXT() } else { TEXT_DEFAULT() }, (r.left() + w * 0.5 - name_x).max(u(60.0)));
                label_at(ui, ui.painter(), egui::pos2(r.left() + w * 0.52, r.center().y), &l.word, 12.5, if matches!(l.tone, Tone::Danger | Tone::Warning) { tone_color(l.tone) } else { TEXT_MUTED() }, w * 0.17);
                label_at(ui, ui.painter(), egui::pos2(r.left() + w * 0.70, r.center().y), &l.message, 12.0, TEXT_SUBTLE(), w * 0.30 - 6.0);
                let tip = format!("{} {}\n{}{}", l.kind, l.name, l.word, if l.message.is_empty() { String::new() } else { format!("\n{}", l.message) });
                if resp.on_hover_text(tip).clicked() {
                    // The arrow opens and closes; the rest opens the object.
                    let on_arrow = l.kids.is_some() && ui.input(|i| i.pointer.interact_pos()).map(|p| p.x < x0 + u(20.0)).unwrap_or(false);
                    if on_arrow || (l.kids.is_some() && l.go.is_none()) {
                        flip = Some(l.key.clone());
                    } else {
                        go = l.go.clone();
                    }
                }
            }
        });
        ui.add_space(12.0);
        if let Some(k) = flip {
            if !self.powers.argo.flipped.remove(&k) {
                self.powers.argo.flipped.insert(k);
            }
        }
        go
    }

    /// The operation now or last: its phase, who asked, what for, and each object it touched that isn't plainly synced.
    fn argo_operation(&mut self, ui: &mut Ui, o: &Value, now: i64) {
        let Some(op) = operation(o) else { return };
        card(ui, |ui| {
            panel(ui, if op.phase == "Running" || op.waiting { "Operation now" } else { "Last operation" }, "what Argo CD did, or is doing, to bring the app to Git");
            ui.horizontal_wrapped(|ui| {
                pill(ui, &op.phase, tone_color(op.tone));
                let when = match (op.started, op.finished) {
                    (Some(s), Some(f)) if f >= s => format!("started {}, took {}", ago(now, Some(s)), kube::human_duration(f - s)),
                    (Some(s), _) => format!("started {}", ago(now, Some(s))),
                    _ => String::new(),
                };
                if !when.is_empty() {
                    ui.label(RichText::new(when).size(z(12.5)).color(TEXT_MUTED()));
                }
                if !op.retry.is_empty() {
                    pill(ui, &op.retry, WARNING());
                }
            });
            ui.add_space(4.0);
            if op.waiting {
                said(ui, "A sync has been asked for and hasn't begun. If it stays like this, Argo CD's application controller is busy or down.", TEXT_DEFAULT());
            }
            kv(ui, "What", &op.what, TEXT_DEFAULT());
            kv(ui, "Asked by", &op.by, TEXT_DEFAULT());
            if !op.message.is_empty() {
                kv(ui, "It says", &op.message, if op.tone == Tone::Danger { DANGER() } else { TEXT_MUTED() });
            }
        });
        ui.add_space(6.0);
        if !op.rows.is_empty() {
            let items: Vec<Item> = op.rows.iter().map(|r| Item::new(r.tone, vec![r.name.clone(), r.word.clone(), r.kind.clone(), r.ns.clone(), r.message.clone()])).collect();
            table(ui, &format!("Last sync, the objects that aren't plainly synced ({})", items.len()), "hooks, failures and what was pruned", &[("Name", 0.26), ("State", 0.2), ("Kind", 0.14), ("Namespace", 0.12), ("Message", 0.28)], &items, 60, "");
        } else {
            ui.add_space(6.0);
        }
    }

    /// The sync policy as facts, what a sync does, and the project's sync windows.
    fn argo_policy(&mut self, ui: &mut Ui, o: &Value, project: Option<&Value>, now: i64) {
        let pol = &o["spec"]["syncPolicy"];
        let rows = project.map(|p| window_rows(o, p, now)).unwrap_or_default();
        let back = put_back(o, project, now);
        let opts: Vec<&str> = pol["syncOptions"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
        let retry = &pol["retry"];
        if opts.is_empty() && !retry.is_object() && rows.is_empty() && back.as_ref().map(|b| b.notes.is_empty()).unwrap_or(true) && project.is_some() {
            return;
        }
        card(ui, |ui| {
            panel(ui, "Sync policy and windows", "what lets Argo CD sync this app, and when");
            if !opts.is_empty() {
                kv(ui, "Sync options", &opts.join(", "), TEXT_DEFAULT());
            }
            if retry.is_object() {
                let b = &retry["backoff"];
                kv(ui, "If a sync fails", &format!("tries again up to {} times{}", retry["limit"].as_i64().map(|l| l.to_string()).unwrap_or("a number of".into()), if b["duration"].is_string() { format!(", first after {}", text(&b["duration"])) } else { String::new() }), TEXT_DEFAULT());
            }
            for r in &rows {
                let (word, col) = match r.open {
                    Some(true) => ("open now", if r.kind == "deny" { DANGER() } else { SUCCESS() }),
                    Some(false) => ("closed now", TEXT_MUTED()),
                    None => ("times not judged by Kubedog", TEXT_SUBTLE()),
                };
                kv(ui, &format!("Window ({})", r.kind), &format!("\"{}\" for {}{} on {} · {}{}", r.schedule, r.duration, if r.zone.is_empty() { String::new() } else { format!(" ({})", r.zone) }, r.on, word, if r.hand { " · syncs by hand are let through" } else { "" }), col);
            }
            if let Some(b) = &back {
                for n in &b.notes {
                    kv(ui, "Note", n, TEXT_SUBTLE());
                }
            }
            if project.is_none() {
                kv(ui, "Sync windows", "not known: the app's project couldn't be read", TEXT_SUBTLE());
            }
        });
        ui.add_space(12.0);
    }

    /// The deployments the app has had. Returns the one a roll back is asked for.
    fn argo_history(&mut self, ui: &mut Ui, o: &Value, is_auto: bool, now: i64) -> Option<Value> {
        let mut back: Option<Value> = None;
        let h = history(o);
        let raw: Vec<&Value> = o["status"]["history"].as_array().into_iter().flatten().rev().collect();
        card(ui, |ui| {
            panel(ui, "History", if is_auto { "auto-sync is on, so an older revision would be replaced at once: switch it off in Git first" } else { "what was deployed, newest first" });
            ui.spacing_mut().item_spacing.y = 0.0;
            if h.is_empty() {
                said(ui, "None kept.", TEXT_SUBTLE());
            }
            for (i, e) in h.iter().enumerate().take(15) {
                let (r, _) = line(ui, u(30.0), false);
                let w = r.width();
                label_at(ui, ui.painter(), r.left_center(), &format!("#{}", e.id), 12.5, TEXT_SUBTLE(), u(46.0));
                label_at(ui, ui.painter(), egui::pos2(r.left() + u(54.0), r.center().y), &e.revision, 13.0, TEXT_DEFAULT(), u(110.0));
                label_at(ui, ui.painter(), egui::pos2(r.left() + u(170.0), r.center().y), &e.what, 12.5, TEXT_MUTED(), (w * 0.2 - u(30.0)).max(u(60.0)));
                label_at(ui, ui.painter(), egui::pos2(r.left() + w * 0.34, r.center().y), &format!("{}{}", ago(now, e.at), e.at.map(|t| format!(", {}", pod::when(t))).unwrap_or_default()), 12.5, TEXT_MUTED(), w * 0.26);
                label_at(ui, ui.painter(), egui::pos2(r.left() + w * 0.61, r.center().y), &if e.took.is_empty() { String::new() } else { format!("took {}", e.took) }, 12.5, TEXT_SUBTLE(), w * 0.09);
                label_at(ui, ui.painter(), egui::pos2(r.left() + w * 0.70, r.center().y), &format!("by {}", e.by), 12.5, TEXT_SUBTLE(), w * 0.14);
                if i == 0 {
                    label_at(ui, ui.painter(), egui::pos2(r.right() - u(70.0), r.center().y), "current", 12.0, SUCCESS(), u(70.0));
                } else if !is_auto {
                    let b = egui::Rect::from_min_size(egui::pos2(r.right() - u(96.0), r.top() + 2.0), egui::vec2(u(96.0), u(26.0)));
                    let mut c = ui.new_child(egui::UiBuilder::new().max_rect(b).layout(Layout::right_to_left(Align::Center)));
                    if button(&mut c, "Roll back", false, false) {
                        back = raw.get(i).map(|v| (*v).clone());
                    }
                }
            }
        });
        back
    }
}
