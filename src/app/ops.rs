//! Operators' pages: what they share (a health line, tables), and the page for operators without one
//! made for them, which shows what their own definitions say.

use super::dash::{at, line};
use super::face::{many, Face};
use super::pg::{label_at, panel};
use super::podxray::Go;
use super::powers::OPS;
use super::work::{name_of, said};
use super::*;

/// A line of a table.
pub(super) struct Item {
    pub tone: Tone,
    pub cells: Vec<String>,
    pub tip: String,
    pub go: Option<Go>,
    /// A cell that's a web address (its column, the address): opened in the browser on a click, and only then.
    pub link: Option<(usize, String)>,
    /// A cell that's an address to copy (its column, what is copied, what the tip adds): the copy icon follows its text.
    /// A cell that is a link gets the icon too, copying its address.
    pub copy: Option<(usize, String, String)>,
}

impl Item {
    pub fn new(tone: Tone, cells: Vec<String>) -> Item {
        Item { tone, cells, tip: String::new(), go: None, link: None, copy: None }
    }
    pub fn tip(mut self, t: impl Into<String>) -> Item {
        self.tip = t.into();
        self
    }
    pub fn go(mut self, g: Option<Go>) -> Item {
        self.go = g;
        self
    }
    pub fn link(mut self, col: usize, url: Option<String>) -> Item {
        self.link = url.map(|u| (col, u));
        self
    }
    pub fn copy(mut self, col: usize, text: impl Into<String>, tip: impl Into<String>) -> Item {
        self.copy = Some((col, text.into(), tip.into()));
        self
    }
    pub fn bad(&self) -> bool {
        matches!(self.tone, Tone::Danger | Tone::Warning)
    }
}

pub(super) fn obj(ctx: &str, kind: Kind, ns: &str, name: &str) -> Go {
    Go::Object(Selected { ctx: ctx.into(), kind, ns: if kind.namespaced() { ns.into() } else { String::new() }, name: name.into() })
}

pub(super) fn ns_of(o: &Value) -> &str {
    o["metadata"]["namespace"].as_str().unwrap_or("")
}

pub(super) fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

pub(super) fn ago(now: i64, t: Option<i64>) -> String {
    t.map(|t| if t > now { format!("in {}", kube::human_duration(t - now)) } else { format!("{} ago", kube::human_duration(now - t)) }).unwrap_or("-".into())
}

fn rank(t: Tone) -> u8 {
    match t {
        Tone::Danger => 0,
        Tone::Warning => 1,
        Tone::Info => 2,
        Tone::Success => 3,
        _ => 4,
    }
}

/// The worst first.
pub(super) fn worst_first(v: &mut [Item]) {
    v.sort_by(|a, b| rank(a.tone).cmp(&rank(b.tone)).then(a.cells.cmp(&b.cells)));
}

/// The health line above a page, from its items.
pub(super) fn summary(items: &[Item], one: &str) -> Face {
    let n = items.len();
    let c = |f: &dyn Fn(Tone) -> bool| items.iter().filter(|i| f(i.tone)).count();
    let (bad, warn, info, good) = (c(&|t| t == Tone::Danger), c(&|t| t == Tone::Warning), c(&|t| t == Tone::Info), c(&|t| t == Tone::Success));
    let (tone, head) = if n == 0 {
        (Tone::Muted, format!("No {one}s here"))
    } else if bad > 0 {
        (Tone::Danger, format!("{} failing", many(bad as i64, one)))
    } else if warn > 0 {
        (Tone::Warning, format!("{} to look at", many(warn as i64, one)))
    } else if good + info == 0 {
        (Tone::Muted, many(n as i64, one))
    } else {
        (Tone::Success, format!("{} healthy", many((good + info) as i64, one)))
    };
    let mut pills = vec![];
    for (k, t, col) in [(good, "healthy", SUCCESS()), (info, "in progress", INFO()), (warn, "to look at", WARNING()), (bad, "failing", DANGER()), (n - bad - warn - info - good, "idle or unknown", TEXT_SUBTLE())] {
        if k > 0 {
            pills.push((format!("● {k} {t}"), col, String::new()));
        }
    }
    Face { tone, head, sub: many(n as i64, one), notes: vec![], pills, facts: vec![] }
}

/// A table in a card. `heads` are titles with their share of the width. Returns where a click leads.
pub(super) fn table(ui: &mut Ui, title: &str, hint: &str, heads: &[(&str, f32)], items: &[Item], max: usize, none: &str) -> Option<Go> {
    let mut go = None;
    aipage::note_table(title, heads, items, none);
    card(ui, |ui| {
        panel(ui, title, hint);
        ui.spacing_mut().item_spacing.y = 0.0;
        if items.is_empty() {
            said(ui, none, TEXT_SUBTLE());
            return;
        }
        let total: f32 = heads.iter().map(|h| h.1).sum::<f32>().max(0.01);
        let (h, _) = line(ui, u(24.0), false);
        let dot = u(18.0);
        let col = |r: egui::Rect, i: usize| -> (f32, f32) {
            let w = r.width() - dot;
            let x: f32 = heads[..i].iter().map(|h| h.1).sum();
            (r.left() + dot + w * x / total, w * heads[i].1 / total)
        };
        for (i, t) in heads.iter().enumerate() {
            let (x, w) = col(h, i);
            label_at(ui, ui.painter(), egui::pos2(x, h.center().y), t.0, 11.5, TEXT_SUBTLE(), w - 8.0);
        }
        for it in items.iter().take(max) {
            let (r, resp) = line(ui, u(28.0), it.go.is_some());
            ui.painter().circle_filled(egui::pos2(r.left() + u(5.0), r.center().y), u(4.5), if matches!(it.tone, Tone::Muted | Tone::Normal) { TEXT_PLACEHOLDER() } else { tone_color(it.tone) });
            let mut on_link = None;
            let mut copied = false;
            for (i, c) in it.cells.iter().enumerate().take(heads.len()) {
                let (x, w) = col(r, i);
                if let Some((_, url)) = it.link.as_ref().filter(|l| l.0 == i) {
                    // The address is opened on a click; its copy icon follows the text.
                    let room = link::icon_width(12.5) + u(3.0);
                    let g = ui.painter().layout_no_wrap(fit(ui, &c.replace('\n', " "), (w - 8.0 - room).max(u(24.0)), z(12.5)), FontId::proportional(z(12.5)), PRIMARY_TEXT());
                    let cell = egui::Rect::from_min_size(egui::pos2(x, r.center().y - g.size().y / 2.0), g.size());
                    let over = resp.hover_pos().is_some_and(|p| cell.contains(p));
                    if over {
                        ui.painter().hline(cell.x_range(), cell.bottom() - 1.0, Stroke::new(1.0, PRIMARY_TEXT()));
                        on_link = Some(url.clone());
                    }
                    let gw = g.size().x;
                    ui.painter().galley(cell.min, g, PRIMARY_TEXT());
                    copied |= link::copy_icon_at(ui, resp.id.with(("copy", i)), egui::pos2(x + gw + u(3.0) + link::icon_width(12.5) / 2.0, r.center().y), 12.5, url, url).clicked();
                    continue;
                }
                let cc = if i == 0 { if it.go.is_some() { PRIMARY_TEXT() } else { TEXT_DEFAULT() } } else if i == 1 && it.bad() { tone_color(it.tone) } else { TEXT_MUTED() };
                let text = c.replace('\n', " ");
                if let Some((_, what, tip)) = it.copy.as_ref().filter(|x| x.0 == i) {
                    copied |= link::text_icon_at(ui, resp.id.with(("copy", i)), x, r.center().y, &text, if i == 0 { 13.0 } else { 12.5 }, cc, w - 8.0, what, tip);
                } else {
                    label_at(ui, ui.painter(), egui::pos2(x, r.center().y), &text, if i == 0 { 13.0 } else { 12.5 }, cc, w - 8.0);
                }
            }
            let tip = if it.tip.is_empty() { it.cells.join("\n") } else { it.tip.clone() };
            if let Some(url) = on_link {
                // Nothing is asked of the address before this click.
                if resp.on_hover_text(format!("Opens {url} in the browser")).clicked() && !copied {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            } else if resp.on_hover_text(truncate(&tip, 1200)).clicked() && !copied {
                go = it.go.clone();
            }
        }
        if items.len() > max {
            let (r, _) = line(ui, u(24.0), false);
            at(ui, r, 0.0, 1.0, &format!("and {} more: filter to see them", items.len() - max), 12.0, TEXT_PLACEHOLDER());
        }
    });
    ui.add_space(12.0);
    go
}

impl KubedogApp {
    /// A custom kind's objects in the shown clusters and namespaces, with their cluster.
    pub(super) fn op_items(&self, key: &str) -> Vec<(&str, &Value)> {
        let Some(k) = self.crd_index(key).and_then(|i| self.crds.get(i as usize)) else { return vec![] };
        let mut out = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            if let Some(l) = self.lists.get(&Self::custom_list_key(c, k)) {
                out.extend(l.items.iter().filter(|o| !k.namespaced || self.ns_ok(ns_of(o))).map(|o| (c.as_str(), o)));
            }
        }
        out
    }

    /// All of a kind in one cluster, whatever namespaces are picked.
    pub(super) fn op_all(&self, ctx: &str, key: &str) -> &[Value] {
        let Some(k) = self.crd_index(key).and_then(|i| self.crds.get(i as usize)) else { return &[] };
        self.lists.get(&Self::custom_list_key(ctx, k)).map(|l| l.items.as_slice()).unwrap_or(&[])
    }

    /// Before discovery and the first list finish, zero is not a resource count.
    pub(super) fn reading_custom(&self, key: &str) -> bool {
        let kind = self.crd_index(key).and_then(|i| self.crds.get(i as usize));
        self.active.iter().filter(|c| self.ctx_shown(c)).any(|c| {
            let Some(defs) = self.lists.get(&Self::list_key(c, Kind::CustomResourceDefinitions)) else { return true };
            if defs.fetched.is_none() && defs.error.is_none() {
                return true;
            }
            if let Some(list) = kind.and_then(|k| self.lists.get(&Self::custom_list_key(c, k))) {
                return list.fetched.is_none() && list.error.is_none();
            }
            defs.items.iter().any(|o| name_of(o) == key)
        })
    }

    /// Why a custom kind's list isn't there, if it isn't.
    pub(super) fn op_missing(&self, key: &str) -> Option<String> {
        let Some(k) = self.crd_index(key).and_then(|i| self.crds.get(i as usize)) else {
            let reading = self.active.iter().any(|c| self.lists.get(&Self::list_key(c, Kind::CustomResourceDefinitions)).map(|l| l.fetched.is_none() && l.error.is_none()).unwrap_or(true));
            return Some(if reading { "Reading what the cluster has…" } else { "Not installed in the open clusters." }.into());
        };
        let mut why = None;
        for c in &self.active {
            match self.lists.get(&Self::custom_list_key(c, k)) {
                Some(l) if l.error.as_deref().map(is_refusal).unwrap_or(false) => why = Some(format!("your account can't see {}", k.plural)),
                Some(l) if l.fetched.is_some() => return None,
                Some(l) if l.error.is_some() => why = Some(format!("{} couldn't be read", k.plural)),
                Some(_) => return Some(format!("reading {}…", k.plural)),
                None => {}
            }
        }
        why
    }

    pub(super) fn custom_go(&self, ctx: &str, key: &str, o: &Value) -> Option<Go> {
        let idx = self.crd_index(key)?;
        Some(Go::Custom(crds::CustomSel { ctx: ctx.into(), idx, ns: ns_of(o).into(), name: name_of(o).into() }))
    }

    /// "namespace/name", with the cluster when several are open.
    pub(super) fn full_name(&self, ctx: &str, o: &Value) -> String {
        let ns = ns_of(o);
        let n = if ns.is_empty() { name_of(o).to_string() } else { format!("{ns}/{}", name_of(o)) };
        if self.active.len() > 1 { format!("{} · {n}", ctx_label(ctx)) } else { n }
    }

    /// Keep what the filter box and the problems switch let through.
    pub(super) fn op_filter(&self, items: Vec<Item>) -> Vec<Item> {
        let q = self.search_words();
        items.into_iter().filter(|i| (!self.powers.bad_only || i.bad()) && (q.is_empty() || i.cells.iter().any(|c| c.to_lowercase().contains(&q)))).collect()
    }

    /// What's read for a page besides lists.
    pub(super) fn refresh_op_extra(&mut self, id: &str, force: bool) {
        match id {
            "gateways" => self.ask_routes(force),
            "prom" => self.ask_alerts(force),
            "backups" => self.ask_kasten(force),
            "openshift" => self.ask_openshift(force),
            "gpu" => self.ask_dra(force),
            "redis" => self.refresh_redis(force),
            _ => {}
        }
    }

    pub(super) fn op_view(&mut self, ui: &mut Ui, i: u8) {
        let Some(op) = OPS.get(i as usize) else { return };
        // Monitoring has the Nodes (Grafana) tab too: its page is drawn there, and says when both are off.
        if op.id == "prom" {
            self.monitoring_view(ui);
            return;
        }
        if self.power_off(op.id) {
            self.header(ui, false, None, false);
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new(format!("{} is switched off.", op.label)).color(TEXT_SUBTLE()));
                if button(ui, "Settings", false, false) {
                    self.settings_section = "Superpowers";
                    self.set_view(View::Settings);
                }
            });
            return;
        }
        // An instance of Redis or Valkey, found by its pods, has a page of its own.
        if op.id == "redis" {
            if let Some(id) = self.redis_sel.clone() {
                self.redis_detail(ui, &id);
                return;
            }
        }
        // Gateways and MetalLB are tabs of the Network page; the Policies page is a tab of Security.
        let net = network::member(self.view);
        let sec = secpage::page_of(self.view) == View::Security;
        self.header(ui, true, Some(if net { network::NAME.to_string() } else if sec { "Security".to_string() } else { op.label.to_string() }), true);
        if net {
            self.net_strip(ui);
        }
        self.security_strip(ui);
        let mut go: Option<Go> = None;
        self.page_scroll().id_salt(("op", i)).show(ui, |ui| {
            ui.add_space(6.0);
            go = match op.id {
                _ if !op.images.is_empty() => self.component_page(ui, op),
                _ if op.inventory => self.inventory_page(ui, op),
                "openshift" => self.openshift_page(ui),
                "argo" => self.argo_page(ui),
                "secrets" => self.secrets_page(ui),
                "certs" => self.certs_page(ui),
                "keda" => self.keda_tab(ui),
                "ceph" => self.ceph_page(ui),
                "gpu" => self.gpu_page(ui),
                "gateways" => self.gateways_page(ui),
                "backups" => self.backups_page(ui),
                "flux" => self.flux_page(ui, op),
                "flagger" => self.flagger_page(ui),
                "redis" if self.has_redis() => self.redis_front(ui, op),
                _ => self.generic_page(ui, op),
            };
            ui.add_space(20.0);
        });
        if let Some(g) = go {
            self.go_to(g);
        }
    }

    pub(super) fn go_to(&mut self, g: Go) {
        let nowhere = Selected { ctx: String::new(), kind: Kind::Pods, ns: String::new(), name: String::new() };
        self.follow(g, &nowhere);
    }

    /// The switch that leaves only what needs a look.
    pub(super) fn bad_switch(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.powers.bad_only, "Only what needs a look");
        });
        ui.add_space(4.0);
    }

    /// A custom kind as a table, by its own columns and conditions: (title, heads, lines).
    pub(super) fn kind_items(&self, key: &str) -> Option<(String, Vec<(String, f32)>, Vec<Item>)> {
        let k = self.crd_index(key).and_then(|i| self.crds.get(i as usize))?;
        let cols: Vec<&crds::PCol> = k.cols.iter().filter(|c| c.priority == 0).take(4).collect();
        let mut heads: Vec<(String, f32)> = vec![("Name".into(), 0.3), ("State".into(), 0.2)];
        heads.extend(cols.iter().map(|c| (c.name.clone(), 0.4 / cols.len().max(1) as f32)));
        heads.push(("Age".into(), 0.1));
        let items = self
            .op_items(key)
            .into_iter()
            .map(|(c, o)| {
                let v = face::generic(o);
                let mut cells = vec![self.full_name(c, o), if v.1.is_empty() { "-".into() } else { v.1.clone() }];
                cells.extend(cols.iter().map(|p| crds::cell_of(o, p).0));
                cells.push(kube::age(o["metadata"]["creationTimestamp"].as_str().unwrap_or("")));
                Item::new(v.0, cells).tip(format!("{}\n{}", self.full_name(c, o), v.2.join("\n"))).go(self.custom_go(c, key, o))
            })
            .collect();
        Some((k.kind.clone(), heads, items))
    }

    /// The same, drawn; nothing when no open cluster has the kind.
    pub(super) fn kind_table(&self, ui: &mut Ui, key: &str) -> Option<Go> {
        let (title, heads, items) = self.kind_items(key)?;
        let mut items = self.op_filter(items);
        worst_first(&mut items);
        let heads: Vec<(&str, f32)> = heads.iter().map(|h| (h.0.as_str(), h.1)).collect();
        table(ui, &format!("{title} ({})", items.len()), "", &heads, &items, 40, &self.op_missing(key).unwrap_or("None.".into()))
    }

    /// An operator's kinds, by the columns and conditions they define themselves, with why and what to do
    /// (opwhyview.rs).
    fn generic_page(&mut self, ui: &mut Ui, op: &powers::Op) -> Option<Go> {
        self.why_page(ui, op)
    }

    /// An operator's other kinds, unread: a button for each.
    pub(super) fn other_kinds(&mut self, ui: &mut Ui, op: &powers::Op) -> Option<Go> {
        let groups: HashSet<String> = op.find.iter().filter_map(|f| f.split_once('.')).map(|x| x.1.to_string()).collect();
        // Flux's kinds are in several groups of its own (alerts, image automation...).
        let others: Vec<(u32, String)> = self.crds.iter().enumerate().filter(|(_, k)| (groups.contains(&k.group) || (op.id == "flux" && k.group.ends_with(".toolkit.fluxcd.io"))) && !op.find.contains(&k.key.as_str()) && !op.more.contains(&k.key.as_str())).map(|(i, k)| (i as u32, k.kind.clone())).collect();
        if !others.is_empty() {
            let mut open = None;
            card(ui, |ui| {
                panel(ui, "Its other kinds", "");
                ui.horizontal_wrapped(|ui| {
                    for (i, k) in &others {
                        if button(ui, k, false, false) {
                            open = Some(*i);
                        }
                    }
                });
            });
            if let Some(i) = open {
                self.open_custom(i);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_distinguishes_waiting_from_absence() {
        let mut app = KubedogApp::new(egui::Context::default(), Some("none".into()));
        app.active = vec!["shop".into()];
        let key = "apps.example.com";
        let defs = KubedogApp::list_key("shop", Kind::CustomResourceDefinitions);
        assert!(app.reading_custom(key));
        app.lists.insert(defs.clone(), ListState { fetched: Some(Instant::now()), ..Default::default() });
        assert!(!app.reading_custom(key));
        app.lists.get_mut(&defs).unwrap().items.push(serde_json::json!({"metadata":{"name":key}}));
        assert!(app.reading_custom(key));
    }

    #[test]
    fn summaries_and_order() {
        let i = |t, n: &str| Item::new(t, vec![n.into()]);
        let mut v = vec![i(Tone::Success, "b"), i(Tone::Muted, "z"), i(Tone::Danger, "c"), i(Tone::Warning, "a")];
        assert_eq!(summary(&v, "app").head, "1 app failing");
        worst_first(&mut v);
        assert_eq!(v.iter().map(|x| x.cells[0].as_str()).collect::<String>(), "cabz");
        assert_eq!(summary(&[], "app").head, "No apps here");
        assert_eq!(summary(&[i(Tone::Success, "x")], "app").head, "1 app healthy");
        assert_eq!(ago(100, Some(160)), "in 60s");
        assert_eq!(ago(100, None), "-");
    }
}
