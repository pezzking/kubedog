//! Redis and Valkey: drawing. A card for every instance on the front page; on an instance's page the verdict first,
//! then how busy it is, where it runs, how it's reached and set up. Nothing is decided here (see `judge`).

use super::judge::{self, State};
use super::*;
use crate::app::pg::{label_at, pill};

/// What a click on the page asks the app to do.
#[derive(Default)]
pub(super) struct Acts {
    pub go: Option<podxray::Go>,
    pub forget: bool,
}

// ---------- small pieces ----------

fn text_at(ui: &Ui, x: f32, y: f32, text: &str, size: f32, col: Color32, max: f32) {
    label_at(ui, ui.painter(), egui::pos2(x, y), text, size, col, max);
}

/// Text that wraps in `width` and is cut with an ellipsis after `rows`. Returns its height.
fn wrapped(ui: &Ui, x: f32, y: f32, text: &str, size: f32, col: Color32, width: f32, rows: usize) -> f32 {
    let mut job = egui::text::LayoutJob::simple(text.to_string(), FontId::proportional(z(size)), col, width.max(10.0));
    job.wrap.max_rows = rows;
    job.wrap.overflow_character = Some('…');
    let g = ui.painter().layout_job(job);
    let h = g.size().y;
    ui.painter().galley(egui::pos2(x, y), g, col);
    h
}

/// A pill painted at `right`, centred on `y`. Returns where it starts.
fn paint_pill(ui: &Ui, right: f32, y: f32, text: &str, col: Color32) -> f32 {
    let g = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(z(11.5)), col);
    let (w, h) = (g.size().x + u(18.0), g.size().y + u(6.0));
    let r = egui::Rect::from_min_size(egui::pos2(right - w, y - h / 2.0), egui::vec2(w, h));
    ui.painter().rect_filled(r, CornerRadius::same((h / 2.0) as u8), col.gamma_multiply(0.14));
    ui.painter().rect_stroke(r, CornerRadius::same((h / 2.0) as u8), Stroke::new(1.0, col.gamma_multiply(0.5)), egui::StrokeKind::Inside);
    ui.painter().galley(egui::pos2(r.left() + u(9.0), r.center().y - g.size().y / 2.0), g, col);
    r.left()
}

fn tone(m: &Model) -> Color32 {
    tone_color(m.verdict.tone)
}

fn version(m: &Model) -> Option<String> {
    let seen = m.data.as_ref().and_then(|d| d["version"].as_str().map(String::from));
    judge::version_of(&m.f.image).map(|v| if v == "latest" { seen.clone().map(|s| format!("{s}, tag not pinned")).unwrap_or_else(|| "latest, not pinned".to_string()) } else { v }).or(seen)
}

fn ready(m: &Model) -> (usize, usize) {
    (m.f.pods.iter().filter(|p| p.ready).count(), m.f.pods.len())
}

fn bar(ui: &Ui, r: egui::Rect, frac: f64, col: Color32, marks: bool) {
    ui.painter().rect_filled(r, CornerRadius::same((r.height() / 2.0) as u8), BG_MUTED());
    let w = (r.width() * frac.clamp(0.0, 1.0) as f32).max(if frac > 0.0 { r.height() } else { 0.0 });
    ui.painter().rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(w, r.height())), CornerRadius::same((r.height() / 2.0) as u8), col);
    if marks {
        for x in [0.75f32, 0.9] {
            ui.painter().vline(r.left() + r.width() * x, r.y_range(), Stroke::new(1.0, BG_CARD()));
        }
    }
}

/// "not known" for what an answer didn't hold.
fn n0(x: Option<f64>) -> String {
    x.map(|x| judge::spaced(x)).unwrap_or_else(|| "not known".into())
}

// ---------- the figures ----------

/// A figure with its small chart: a label, a number, a line under it, and lines of values over time.
struct Fig {
    label: &'static str,
    value: String,
    sub: String,
    sub_col: Color32,
    lines: Vec<(Vec<f64>, Color32)>,
    /// The top of the chart; the highest value when None.
    max: Option<f64>,
    tip: &'static str,
}

fn top_of(lines: &[(Vec<f64>, Color32)], max: Option<f64>) -> f64 {
    max.unwrap_or_else(|| lines.iter().flat_map(|l| l.0.iter().copied()).fold(0.0, f64::max) * 1.15).max(1e-9)
}

/// A figure in a box: the box is `r`.
fn fig_tile(ui: &mut Ui, r: egui::Rect, id: usize, f: &Fig, accent: Color32) {
    let p = ui.painter();
    p.rect_filled(r, CornerRadius::same(8), BG_CARD());
    p.rect_stroke(r, CornerRadius::same(8), Stroke::new(1.0, BORDER_SUBTLE()), egui::StrokeKind::Inside);
    p.rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(3.0, r.height())), CornerRadius { nw: 8, sw: 8, ne: 0, se: 0 }, accent);
    let (x, w) = (r.left() + u(16.0), r.width() - u(30.0));
    text_at(ui, x, r.top() + u(17.0), f.label, 12.0, TEXT_SUBTLE(), w);
    text_at(ui, x, r.top() + u(43.0), &f.value, 24.0, TEXT_DEFAULT(), w);
    text_at(ui, x, r.top() + u(67.0), &f.sub, 11.5, f.sub_col, w);
    let c = egui::Rect::from_min_size(egui::pos2(x, r.top() + u(80.0)), egui::vec2(w, r.height() - u(80.0) - u(12.0)));
    let top = top_of(&f.lines, f.max);
    for (vals, col) in &f.lines {
        pg::spark_in(ui, c, vals, top, *col);
    }
    ui.interact(r, ui.id().with(("fig", id)), Sense::hover()).on_hover_text(f.tip);
}

/// The last save in words, from the readings: when it was and whether it worked.
fn last_save(d: &Value, now: i64) -> (String, Color32) {
    let failed = d["save_failed"].as_u64().unwrap_or(0) > 0;
    let when = d["last_save"].as_f64().filter(|t| *t > 0.0).map(|t| judge::ago(t, now));
    match (when, failed) {
        (_, true) => ("Failed".into(), DANGER()),
        (Some(w), _) => (w, TEXT_DEFAULT()),
        (None, _) => ("never".into(), TEXT_MUTED()),
    }
}

/// The figures of an instance's load, for the tiles of its page.
fn figs(m: &Model) -> Vec<Fig> {
    let (Some(l), s) = (m.load.as_ref(), &m.series) else { return vec![] };
    let mut out = vec![];
    let full = l.full();
    out.push(Fig {
        label: "Memory",
        value: l.mem.map(judge::bytes).unwrap_or_else(|| "not known".into()),
        sub: match (full, l.mem_max) {
            (Some(f), Some(x)) => format!("{:.0}% of maxmemory {}", f * 100.0, judge::bytes(x)),
            _ => "no maxmemory set".into(),
        },
        sub_col: full.map(|f| if f >= 0.9 { DANGER() } else if f >= 0.75 { WARNING() } else { TEXT_MUTED() }).unwrap_or(TEXT_MUTED()),
        lines: vec![(s.mem.clone(), full.map(storage::usage_color).unwrap_or(PRIMARY_TEXT()))],
        max: l.mem_max.filter(|x| *x > 0.0),
        tip: "What the fullest pod's Redis holds in memory, and how full that is against its maxmemory.",
    });
    out.push(Fig {
        label: "Operations a second",
        value: l.ops.map(judge::per_second).unwrap_or_else(|| "measuring".into()),
        sub: if l.ops.is_some() { "commands run, all pods together".into() } else { "a second reading is needed".into() },
        sub_col: TEXT_MUTED(),
        lines: vec![(s.ops.clone(), SUCCESS())],
        max: None,
        tip: "Commands Redis ran every second, over the last minute or so.",
    });
    let blocked = l.blocked.unwrap_or(0.0);
    out.push(Fig {
        label: "Clients",
        value: n0(l.clients),
        sub: if blocked >= 0.5 { format!("{blocked:.0} blocked, waiting") } else { "connected now".into() },
        sub_col: if blocked >= 0.5 { WARNING() } else { TEXT_MUTED() },
        lines: vec![(s.clients.clone(), PRIMARY_TEXT())],
        max: None,
        tip: "Programs connected to Redis right now. A blocked one waits for a command that holds it.",
    });
    if let Some(h) = l.hit {
        out.push(Fig {
            label: "Hit rate",
            value: format!("{:.0}%", h * 100.0),
            sub: if l.hit_lately { "of reads found, last 5 minutes".into() } else { "of reads found, since it started".into() },
            sub_col: TEXT_MUTED(),
            lines: vec![(s.hit.clone(), INFO())],
            max: Some(1.0),
            tip: "Reads that found their key. For a cache a low share means it's often asked for what it doesn't hold.",
        });
    }
    if let Some(k) = l.keys {
        out.push(Fig { label: "Keys", value: judge::spaced(k), sub: "counted, never read".into(), sub_col: TEXT_MUTED(), lines: vec![], max: None, tip: "How many keys it holds, over all its databases. Kubedog counts them and never reads one." });
    }
    if let Some(e) = l.evicted {
        let lately = l.evicted_lately.unwrap_or(0.0);
        out.push(Fig {
            label: "Evicted keys",
            value: judge::spaced(l.evicted_lately.unwrap_or(e)),
            sub: if l.evicted_lately.is_some() { format!("last 10 min · {} in all", judge::spaced(e)) } else { "since it started".into() },
            sub_col: if lately > 0.0 { WARNING() } else { TEXT_MUTED() },
            lines: vec![(s.evicted.clone(), WARNING())],
            max: None,
            tip: "Keys thrown out to make room because the memory was full. A steady stream means it holds less than it is asked to.",
        });
    }
    out
}

// ---------- the front page ----------

/// Summary tiles and a card for every instance. Returns the one clicked.
pub(super) fn front(ui: &mut Ui, models: &[Model], multi: bool) -> Option<PgId> {
    summary(ui, models);
    ui.add_space(14.0);
    let mut open = None;
    dash::grid(ui, models.len(), u(360.0), u(206.0), 14.0, |ui, i, r| {
        let m = &models[i];
        let resp = ui.interact(r, ui.id().with(("redis-card", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        card_face(ui, r, m, multi, resp.hovered());
        if resp.clicked() {
            open = Some(m.f.id.clone());
        }
    });
    open
}

fn summary(ui: &mut Ui, models: &[Model]) {
    let count = |f: &dyn Fn(State) -> bool| models.iter().filter(|m| f(m.verdict.state)).count();
    let (fine, look, boot, broken) = (count(&|s| s == State::Running), count(&|s| matches!(s, State::Look | State::Partly)), count(&|s| s == State::Starting), count(&|s| s == State::Broken));
    let mut said: Vec<String> = vec![];
    for (n, w) in [(fine, "running"), (look, "to look at"), (boot, "starting"), (broken, "down")] {
        if n > 0 {
            said.push(format!("{n} {w}"));
        }
    }
    let worst = if broken > 0 || models.iter().any(|m| m.verdict.tone == Tone::Danger) { DANGER() } else if look > 0 { WARNING() } else if boot > 0 { INFO() } else { SUCCESS() };
    let (up, all): (usize, usize) = models.iter().map(ready).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    let loads: Vec<&judge::Load> = models.iter().filter_map(|m| m.load.as_ref()).collect();
    let sum = |f: &dyn Fn(&judge::Load) -> Option<f64>| -> Option<f64> {
        let v: Vec<f64> = loads.iter().filter_map(|l| f(l)).collect();
        (!v.is_empty()).then(|| v.iter().sum())
    };
    let ops = sum(&|l| l.ops);
    let clients = sum(&|l| l.clients);
    let mem = sum(&|l| l.mem);
    let evicted: f64 = loads.iter().filter_map(|l| l.evicted_lately).sum();
    let valkeys = models.iter().filter(|m| m.f.valkey).count();
    let kinds = match (models.len() - valkeys, valkeys) {
        (r, 0) => format!("{r} Redis"),
        (0, v) => format!("{v} Valkey"),
        (r, v) => format!("{r} Redis, {v} Valkey"),
    };
    let tiles = [
        ("Instances", models.len().to_string(), if said.is_empty() { kinds } else { said.join(" · ") }, worst),
        ("Pods ready", format!("{up} of {all}"), "all instances together".to_string(), if up < all { WARNING() } else { SUCCESS() }),
        ("Operations a second", ops.map(judge::per_second).unwrap_or_else(|| "-".into()), if ops.is_none() { "look inside to see".to_string() } else { clients.map(|c| format!("{} clients connected", judge::spaced(c))).unwrap_or_default() }, PRIMARY_TEXT()),
        ("Memory in use", mem.map(judge::bytes).unwrap_or_else(|| "-".into()), if mem.is_none() { "look inside to see".to_string() } else if evicted > 0.0 { format!("{} keys evicted lately", judge::spaced(evicted)) } else { "no keys evicted lately".to_string() }, if evicted > 0.0 { WARNING() } else { INFO() }),
    ];
    dash::grid(ui, tiles.len(), u(190.0), u(86.0), 12.0, |ui, i, r| dash::tile(ui, r, tiles[i].0, &tiles[i].1, &tiles[i].2, tiles[i].3));
}

/// One card: the name and state, what it is, three live figures and the memory.
fn card_face(ui: &mut Ui, r: egui::Rect, m: &Model, multi: bool, hovered: bool) {
    let col = tone(m);
    let state = m.verdict.state;
    {
        let p = ui.painter();
        p.rect_filled(r, CornerRadius::same(10), if hovered { BG_HOVER() } else { BG_CARD() });
        p.rect_stroke(r, CornerRadius::same(10), Stroke::new(1.0, if hovered { PRIMARY_TEXT() } else { BORDER_SUBTLE() }), egui::StrokeKind::Inside);
        p.rect_filled(egui::Rect::from_min_size(r.min, egui::vec2(4.0, r.height())), CornerRadius { nw: 10, sw: 10, ne: 0, se: 0 }, col);
    }
    let (x, right) = (r.left() + u(20.0), r.right() - u(16.0));
    let w = right - x;
    let left = paint_pill(ui, right, r.top() + u(24.0), state.word(), col);
    text_at(ui, x, r.top() + u(24.0), &m.f.id.name, 16.0, TEXT_DEFAULT(), left - x - u(10.0));
    let name = format!("{}{}", m.f.name(), version(m).map(|v| format!(" {v}")).unwrap_or_default());
    let sub = if multi { format!("{name} · {} · {}", m.f.id.ns, ctx_label(&m.f.id.ctx)) } else { format!("{name} · {}", m.f.id.ns) };
    text_at(ui, x, r.top() + u(46.0), &sub, 12.0, TEXT_SUBTLE(), w);
    let (up, all) = ready(m);
    let mut facts = vec![judge::topology(&m.f), format!("{up} of {all} ready")];
    let restarts: i64 = m.f.pods.iter().map(|p| p.restarts).sum();
    if restarts > 0 {
        facts.push(face::many(restarts, "restart"));
    }
    text_at(ui, x, r.top() + u(68.0), &facts.join(" · "), 12.0, TEXT_MUTED(), w);
    let Some(l) = m.load.as_ref().filter(|_| up > 0) else {
        // Nothing to chart: say where it stands.
        let h = wrapped(ui, x, r.top() + u(90.0), &m.verdict.headline, 13.5, col, w, 3);
        let mut y = r.top() + u(96.0) + h;
        if let Some(why) = m.verdict.why.first() {
            y += wrapped(ui, x, y, why, 12.0, TEXT_MUTED(), w, 2) + u(4.0);
        }
        if let Some(todo) = m.verdict.todo.first() {
            wrapped(ui, x, y, todo, 12.0, TEXT_DEFAULT(), w, 3);
        }
        if !m.allowed && m.f.exporter.is_some() && up > 0 {
            text_at(ui, x, r.bottom() - u(20.0), "Open it to look inside: how busy, how full", 11.5, TEXT_SUBTLE(), w);
        }
        return;
    };
    let s = &m.series;
    let cols = 3;
    let gap = u(16.0);
    let cw = (w - gap * (cols - 1) as f32) / cols as f32;
    let full = l.full();
    let cells = [
        ("Memory", l.mem.map(judge::bytes).unwrap_or_else(|| "not known".into()), full.map(|f| format!("{:.0}% full", f * 100.0)).unwrap_or_else(|| "no maxmemory".into()), full.map(|f| if f >= 0.9 { DANGER() } else if f >= 0.75 { WARNING() } else { TEXT_SUBTLE() }).unwrap_or(TEXT_SUBTLE()), vec![(&s.mem, full.map(storage::usage_color).unwrap_or(PRIMARY_TEXT()))]),
        ("Operations a second", l.ops.map(judge::per_second).unwrap_or_else(|| "...".into()), l.hit.map(|h| format!("{:.0}% hits", h * 100.0)).unwrap_or_default(), TEXT_SUBTLE(), vec![(&s.ops, SUCCESS())]),
        ("Clients", n0(l.clients), l.blocked.filter(|b| *b >= 0.5).map(|b| format!("{b:.0} blocked")).unwrap_or_else(|| "connected".into()), if l.blocked.unwrap_or(0.0) >= 0.5 { WARNING() } else { TEXT_SUBTLE() }, vec![(&s.clients, PRIMARY_TEXT())]),
    ];
    for (i, (label, value, subtext, subcol, lines)) in cells.iter().enumerate() {
        let cx = x + i as f32 * (cw + gap);
        text_at(ui, cx, r.top() + u(92.0), label, 11.0, TEXT_SUBTLE(), cw);
        text_at(ui, cx, r.top() + u(113.0), value, 19.0, TEXT_DEFAULT(), cw);
        text_at(ui, cx, r.top() + u(133.0), subtext, 11.0, *subcol, cw);
        let c = egui::Rect::from_min_size(egui::pos2(cx, r.top() + u(144.0)), egui::vec2(cw, u(24.0)));
        let lines: Vec<(Vec<f64>, Color32)> = lines.iter().map(|(v, c)| ((*v).clone(), *c)).collect();
        let top = top_of(&lines, None);
        for (vals, c2) in &lines {
            pg::spark_in(ui, c, vals, top, *c2);
        }
    }
    let y = r.bottom() - u(18.0);
    match full {
        Some(f) => bar(ui, egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, u(8.0))), f, storage::usage_color(f), true),
        None => text_at(ui, x, y + u(4.0), "No maxmemory: it may grow until the pod is killed", 11.0, TEXT_SUBTLE(), w),
    }
}

// ---------- an instance's page ----------

/// The top line: where it is, what it is, and the way to stop looking.
pub(super) fn top(ui: &mut Ui, m: &Model, acts: &mut Acts) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{} /", m.f.id.ns)).size(z(20.0)).color(TEXT_SUBTLE()));
        ui.label(RichText::new(&m.f.id.name).size(z(20.0)).color(TEXT_DEFAULT()));
        pill(ui, &format!("{}{}", m.f.name(), version(m).map(|v| format!(" {v}")).unwrap_or_default()), INFO());
        pill(ui, &judge::topology(&m.f), TEXT_MUTED());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if m.allowed && m.f.exporter.is_some() {
                acts.forget = button(ui, "Stop looking", false, false);
            }
        });
    });
    ui.label(RichText::new(match &m.f.made_by {
        Some((kind, name)) => format!("Made by the operator's {kind} {name}"),
        None => format!("Found by the image of its pods: {}", m.f.image),
    }).size(z(13.5)).color(TEXT_MUTED()));
}

/// Everything under the top line.
pub(super) fn body(ui: &mut Ui, m: &Model, acts: &mut Acts) {
    if let Some(e) = &m.error {
        Frame::new().fill(WARN_BG()).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("Couldn't look inside: {e}")).size(z(12.5)).color(WARNING()));
        });
        ui.add_space(8.0);
    }
    if m.allowed && m.f.exporter.is_some() && m.data.is_none() && m.error.is_none() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Asking its exporter…").color(TEXT_SUBTLE()));
        });
        ui.add_space(6.0);
    }
    hero(ui, m);
    load_section(ui, m);
    dash::section(ui, "Where it runs", "");
    pods_table(ui, m, acts);
    ui.add_space(14.0);
    let checks: Vec<Check> = m.found.iter().map(|f| f.check()).collect();
    pg::two(
        ui,
        |ui| {
            reached(ui, m, acts);
            ui.add_space(14.0);
            check_list(ui, &checks);
        },
        |ui| setup(ui, m),
    );
}

/// The verdict: a state, one line in plain words, why, and what to do.
fn hero(ui: &mut Ui, m: &Model) {
    let col = tone(m);
    let v = &m.verdict;
    Frame::new().fill(col.gamma_multiply(0.08)).stroke(Stroke::new(1.0, col.gamma_multiply(0.4))).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(18, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let gauge = m.load.as_ref().and_then(|l| l.full()).filter(|_| ui.available_width() > u(700.0));
        let size = u(116.0);
        let text_w = ui.available_width() - if gauge.is_some() { size + u(24.0) } else { 0.0 };
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(text_w);
                ui.spacing_mut().item_spacing.y = 5.0;
                pill(ui, v.state.word(), col);
                ui.add(egui::Label::new(RichText::new(&v.headline).size(z(19.0)).strong().color(TEXT_DEFAULT())).wrap());
                for w in &v.why {
                    ui.add(egui::Label::new(RichText::new(w).size(z(13.5)).color(TEXT_MUTED())).wrap());
                }
                if !v.todo.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new("What to do").size(z(11.5)).color(TEXT_SUBTLE()));
                    for t in &v.todo {
                        ui.add(egui::Label::new(RichText::new(t).size(z(13.5)).color(TEXT_DEFAULT())).wrap());
                    }
                }
            });
            if let Some(f) = gauge {
                ui.add_space(u(24.0));
                dash::ring(ui, size, u(12.0), &[(f.clamp(0.0, 1.0) as f32, storage::usage_color(f))], &format!("{:.0}%", f * 100.0), "memory full");
            }
        });
    });
}

fn load_section(ui: &mut Ui, m: &Model) {
    dash::section(ui, "Load", "its fullest pod's memory; operations and clients of all its pods together");
    let figs = figs(m);
    let mut extra: Vec<Fig> = vec![];
    if let Some(d) = m.data.as_ref().filter(|_| m.load.is_some()) {
        let (when, col) = last_save(d, kube::now_secs());
        let changes = d["changes"].as_f64();
        extra.push(Fig {
            label: "Last save",
            value: when,
            sub: changes.map(|c| format!("{} changes since", judge::spaced(c))).unwrap_or_else(|| "snapshot to disk".into()),
            sub_col: col,
            lines: vec![],
            max: None,
            tip: "When Redis last wrote its data to disk (a snapshot). Without a volume, a snapshot is lost with the pod.",
        });
    }
    let figs: Vec<Fig> = figs.into_iter().chain(extra).collect();
    if figs.is_empty() {
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            let t = if m.f.exporter.is_none() { "Not known: no exporter runs next to Redis, so how busy it is can't be seen without connecting to it, which Kubedog never does." } else if !m.allowed { "Not asked: look inside to see how busy it is." } else if ready(m).0 == 0 { "Nothing to measure until a pod is ready." } else if m.data.is_none() && m.error.is_none() { "Asking its exporter…" } else { "Not known: no ready pod answered with its metrics." };
            ui.label(RichText::new(t).size(z(13.0)).color(TEXT_SUBTLE()));
        });
        return;
    }
    let accent = tone(m);
    dash::grid(ui, figs.len(), u(230.0), u(124.0), 12.0, |ui, i, r| {
        let a = if i == 0 { accent } else { BORDER_SUBTLE() };
        fig_tile(ui, r, i, &figs[i], a);
    });
    if let Some(d) = &m.data {
        let more = d["unasked"].as_u64().unwrap_or(0);
        if more > 0 {
            ui.add_space(4.0);
            ui.label(RichText::new(format!("{more} more ready pods weren't asked.")).size(z(12.0)).color(TEXT_PLACEHOLDER()));
        }
    }
}

fn pods_table(ui: &mut Ui, m: &Model, acts: &mut Acts) {
    let f = &m.f;
    let per_pod = |name: &str| m.data.as_ref().and_then(|d| d["pods"].as_array()).and_then(|a| a.iter().find(|p| p["name"].as_str() == Some(name)));
    let mut items = vec![];
    for p in &f.pods {
        let d = per_pod(&p.name);
        let (tone, state) = if p.ready {
            (if p.oom { Tone::Warning } else { Tone::Success }, if p.restarts > 0 { format!("Ready · {}", face::many(p.restarts, "restart")) } else { "Ready".to_string() })
        } else if p.state == "Unschedulable" {
            (Tone::Warning, "Not placed".to_string())
        } else if matches!(p.state.as_str(), "Pending" | "ContainerCreating" | "PodInitializing") {
            (Tone::Warning, p.state.clone())
        } else {
            (Tone::Danger, format!("{}{}", if p.state.is_empty() { "Not ready" } else { &p.state }, if p.restarts > 0 { format!(" · {}", face::many(p.restarts, "restart")) } else { String::new() }))
        };
        let told = d.and_then(|d| d["role"].as_str());
        let role = judge::role_word(p, told);
        let mem = match d.and_then(|d| d["mem"].as_f64()) {
            Some(x) => match d.and_then(|d| d["mem_max"].as_f64()).filter(|x| *x > 0.0) {
                Some(max) => format!("{} of {}", judge::bytes(x), judge::bytes(max)),
                None => judge::bytes(x),
            },
            None => "-".to_string(),
        };
        let clients = d.and_then(|d| d["clients"].as_f64()).map(|c| format!("{c:.0}")).unwrap_or_else(|| "-".into());
        let repl = match d {
            Some(d) if told == Some("slave") => match (d["link"].as_f64(), d["idle"].as_f64()) {
                (Some(l), _) if l < 0.5 => "not in sync".to_string(),
                (Some(_), Some(i)) => format!("in sync · heard {i:.0} s ago"),
                (Some(_), None) => "in sync".to_string(),
                _ => "-".to_string(),
            },
            Some(d) if told == Some("master") => d["slaves"].as_f64().map(|s| face::many(s as i64, "replica")).unwrap_or_else(|| "-".into()),
            _ => "-".to_string(),
        };
        let tip = format!("{}{}", p.name, p.made.map(|t| format!("\nStarted {} ago", kube::human_duration((kube::now_secs() - t).max(1)))).unwrap_or_default());
        items.push(ops::Item::new(tone, vec![p.name.clone(), if p.node.is_empty() { "no node yet".to_string() } else { p.node.clone() }, role.to_string(), state, mem, clients, repl]).tip(tip).go(Some(ops::obj(&f.id.ctx, Kind::Pods, &f.id.ns, &p.name))));
    }
    let nodes: std::collections::BTreeSet<&str> = f.pods.iter().map(|p| p.node.as_str()).filter(|n| !n.is_empty()).collect();
    let hint = format!("{} on {} · click one for its logs and events", face::many(f.pods.len() as i64, "pod"), face::many(nodes.len() as i64, "node"));
    if let Some(go) = ops::table(ui, "Pods", &hint, &[("Pod", 2.2), ("Node", 1.5), ("Role", 1.0), ("State", 1.6), ("Memory", 1.5), ("Clients", 0.8), ("Replication", 1.7)], &items, 40, "No pods.") {
        acts.go = Some(go);
    }
}

/// A line of the setup: what it is, its value, and under it what that means.
fn setting_row(ui: &mut Ui, label: &str, flag: &str, value: &str, meaning: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(z(13.0)).color(TEXT_MUTED()));
        if !flag.is_empty() {
            ui.label(RichText::new(flag).size(z(11.0)).color(TEXT_PLACEHOLDER()).monospace());
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(value).size(z(13.0)).strong().color(TEXT_DEFAULT())).truncate());
        });
    });
    if !meaning.is_empty() {
        ui.add(egui::Label::new(RichText::new(meaning).size(z(11.5)).color(TEXT_SUBTLE())).wrap());
    }
    ui.add_space(7.0);
}

fn setup(ui: &mut Ui, m: &Model) {
    let f = &m.f;
    pg::panel(ui, "How it's set up", "from its pods' arguments and settings, as written");
    let v = version(m);
    setting_row(ui, &format!("{} version", f.name()), "", v.as_deref().unwrap_or("not known"), &format!("The tag of its image, {}.{}", f.image, if v.as_deref().map(|v| v.contains("not pinned")).unwrap_or(false) { " A restart may bring a newer one." } else { "" }));
    setting_row(ui, "Kind of setup", "", &judge::topology(f), "Told by the names of its workloads, its labels and its arguments.");
    let limit = f.memory_limit.map(judge::bytes).unwrap_or_else(|| "none".into());
    setting_row(ui, "Memory limit", "", &limit, "What the pod may use before Kubernetes kills it.");
    let (max, meaning) = match f.settings.maxmemory {
        Some(x) if x > 0.0 => (judge::bytes(x), format!("What Redis may hold before it {}.", match f.settings.policy.as_deref() {
            Some("noeviction") | None => "refuses writes".to_string(),
            Some(p) => format!("throws keys out ({p})"),
        })),
        _ => ("not seen".to_string(), "Not in its arguments; it may be in a config file, which Kubedog doesn't read.".to_string()),
    };
    setting_row(ui, "Most memory it holds", "--maxmemory", &max, &meaning);
    let (keeps, _) = judge::persistence_words(f);
    setting_row(ui, "Data kept", "", &keeps, &match (&f.settings.save, f.settings.appendonly) {
        (Some(s), a) => format!("Snapshots: {}.{}", judge::save_words(s), if a == Some(true) { " Also a log of every write." } else { "" }),
        (None, Some(true)) => "A log of every write is on.".to_string(),
        _ => String::new(),
    });
    let (password, note) = match &f.password {
        Password::Set(from) => (format!("set, from {from}"), "Whether one is set; Kubedog never reads it."),
        Password::Open => ("none, on purpose".to_string(), "Anyone who can reach it can read and change everything."),
        Password::NotSeen => ("not seen".to_string(), "None in its arguments or settings. A config file, if there is one, isn't read."),
    };
    setting_row(ui, "Password", "", &password, note);
    setting_row(ui, "Port", "--port", &f.port.to_string(), "");
    setting_row(ui, "Exporter", "", &f.exporter.map(|p| format!("on port {p}")).unwrap_or_else(|| "none".into()), if f.exporter.is_some() { "A container next to Redis that tells how busy it is. Kubedog asks it, only after you agree." } else { "Nothing next to Redis tells how busy it is." });
    if let Some((kind, name)) = &f.made_by {
        setting_row(ui, "Made by", "", &format!("{kind} {name}"), "An operator keeps it running; change it there, not in the pods.");
    }
}

fn reached(ui: &mut Ui, m: &Model, acts: &mut Acts) {
    let f = &m.f;
    pg::panel(ui, "How it's reached", "the services that pick its pods");
    let go_service = |name: &str| podxray::Go::Object(Selected { ctx: f.id.ctx.clone(), kind: Kind::Services, ns: f.id.ns.clone(), name: name.to_string() });
    match &m.reach.services {
        None => {
            ui.label(RichText::new(if m.reach.refused { "Not known: your account may not read services." } else { "Reading services…" }).size(z(13.0)).color(TEXT_PLACEHOLDER()));
        }
        Some(s) if s.is_empty() => {
            ui.label(RichText::new("No service sends it traffic: only its pods' own addresses reach it.").size(z(13.0)).color(TEXT_MUTED()));
        }
        Some(list) => {
            for s in list.iter().take(6) {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let a = ui.add(egui::Label::new(RichText::new(&s.address).size(z(15.0)).color(PRIMARY_TEXT())).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if a.on_hover_text("Click to copy").clicked() {
                        ui.ctx().copy_text(s.address.clone());
                    }
                    ui.add_space(u(10.0));
                    let what = format!("service {}{}", s.name, if s.headless { ", headless" } else { "" });
                    let t = ui.add(egui::Label::new(RichText::new(what).size(z(12.0)).color(TEXT_SUBTLE())).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if t.on_hover_text("Open the service").clicked() {
                        acts.go = Some(go_service(&s.name));
                    }
                });
                if let Some(o) = &s.outside {
                    ui.label(RichText::new(format!("{} from outside the cluster: {o}", s.kind)).size(z(12.0)).color(WARNING()));
                }
            }
        }
    }
}

/// The checks, each with its whole text: what to do is the point here, so nothing is cut.
fn check_list(ui: &mut Ui, list: &[Check]) {
    let (short, long): (Vec<&Check>, Vec<&Check>) = list.iter().partition(|c| c.detail.len() <= 70);
    // The hint counts every check, also the long ones drawn below, so it never says all is well above a problem.
    let bad = list.iter().filter(|c| matches!(c.tone, Tone::Danger | Tone::Warning)).count();
    let hint = if bad == 0 { "everything looks good".to_string() } else { format!("{bad} to look at, each with what to do") };
    pg::panel(ui, "Health checks", &hint);
    pg::check_rows(ui, &short.into_iter().cloned().collect::<Vec<_>>());
    for c in long {
        ui.add_space(6.0);
        let col = tone_color(c.tone);
        Frame::new().fill(col.gamma_multiply(0.08)).stroke(Stroke::new(1.0, col.gamma_multiply(0.35))).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(&c.title).size(z(13.0)).strong().color(col));
            ui.add(egui::Label::new(RichText::new(&c.detail).size(z(12.5)).color(TEXT_MUTED())).wrap());
        });
    }
}
