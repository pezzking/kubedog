//! vLLM: drawing. A card for every model server on the front page; on a model's page the verdict first, then the
//! load, where it runs, how it's set up and reached, and what leads to it. Nothing is decided here (see `judge`).

use super::judge::{self, State};
use super::*;
use crate::app::pg::{check_panel, label_at, pill};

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

/// Text that ends at `right`.
fn text_right(ui: &Ui, right: f32, y: f32, text: &str, size: f32, col: Color32) {
    let g = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(z(size)), col);
    ui.painter().galley(egui::pos2(right - g.size().x, y - g.size().y / 2.0), g, col);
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
    tone_color(m.verdict.state.tone())
}

fn version(m: &Model) -> Option<String> {
    judge::version_of(&m.f.image).map(|v| if v == "latest" { "latest, not pinned".to_string() } else { v })
}

fn ready(m: &Model) -> (usize, usize) {
    (m.f.pods.iter().filter(|p| p.ready).count(), m.f.pods.len())
}

/// How far a start has come: the words and, when known, the share.
fn starting(m: &Model) -> Option<(String, Option<f64>)> {
    (m.verdict.state == State::Starting).then(|| m.data.as_ref().and_then(|d| d["progress"].get(0)).filter(|p| p.is_object()).map(judge::progress_words)).flatten()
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

fn n0(x: Option<f64>) -> String {
    x.map(|x| format!("{x:.0}")).unwrap_or_else(|| "not known".into())
}

/// The figures of a model server's load, for the tiles of its page.
fn figs(m: &Model) -> Vec<Fig> {
    let (Some(l), s) = (m.load.as_ref(), &m.series) else { return vec![] };
    let mut out = vec![];
    let waiting = l.waiting.unwrap_or(0.0);
    out.push(Fig {
        label: "Requests",
        value: n0(l.running),
        sub: if waiting >= 0.5 { format!("{waiting:.0} waiting for room") } else { "none waiting".into() },
        sub_col: if waiting >= 0.5 { WARNING() } else { TEXT_MUTED() },
        lines: vec![(s.running.clone(), PRIMARY_TEXT()), (s.waiting.clone(), WARNING())],
        max: None,
        tip: "Requests the pods are working on right now (blue), and requests that wait for room in the cache (amber).",
    });
    out.push(Fig {
        label: "Tokens a second",
        value: l.gen_rate.map(judge::per_second).unwrap_or_else(|| "measuring".into()),
        sub: l.prompt_rate.map(|p| format!("{} read a second", judge::per_second(p))).unwrap_or_else(|| "a second reading is needed".into()),
        sub_col: TEXT_MUTED(),
        lines: vec![(s.generated.clone(), SUCCESS())],
        max: None,
        tip: "Tokens written in answers every second, over the last minute or so. A token is about three quarters of a word.",
    });
    if let Some(kv) = l.kv {
        out.push(Fig {
            label: "KV cache",
            value: format!("{:.0}%", kv * 100.0),
            sub: l.kv_tokens.map(|t| format!("of {} tokens, the fullest pod", judge::spaced(t))).unwrap_or_else(|| "of the fullest pod".into()),
            sub_col: if kv >= 0.9 { DANGER() } else if kv >= 0.75 { WARNING() } else { TEXT_MUTED() },
            lines: vec![(s.kv.clone(), storage::usage_color(kv))],
            max: Some(1.0),
            tip: "The room on the GPU for requests that run: what they have read and written so far. When it's full, requests wait or are paused.",
        });
    }
    let said = |q: &judge::Quant| match (q.p95, q.lately) {
        (Some(p), true) => format!("95% within {} · last 5 minutes", judge::secs(p)),
        (Some(p), false) => format!("95% within {} · since it started", judge::secs(p)),
        _ => "not known".to_string(),
    };
    if let Some(p50) = l.first.p50 {
        out.push(Fig { label: "First token", value: judge::secs(p50), sub: said(&l.first), sub_col: if l.first.p95.map(|p| p > 5.0).unwrap_or(false) { WARNING() } else { TEXT_MUTED() }, lines: vec![(s.first_p95.clone(), WARNING().gamma_multiply(0.7)), (s.first_p50.clone(), PRIMARY_TEXT())], max: None, tip: "How long a request waits before its first word: half of them within the big number, 95% within the amber line." });
    }
    if let Some(p50) = l.token.p50 {
        out.push(Fig { label: "Each next token", value: judge::secs(p50), sub: said(&l.token), sub_col: TEXT_MUTED(), lines: vec![(s.token_p50.clone(), PRIMARY_TEXT())], max: None, tip: "The time between two tokens of an answer: how fast the text appears." });
    }
    if let Some(p50) = l.whole.p50 {
        let p99 = l.whole.p99.map(|p| format!("99% within {}", judge::secs(p))).unwrap_or_default();
        out.push(Fig { label: "Whole answer", value: judge::secs(p50), sub: format!("{}{}", if p99.is_empty() { String::new() } else { format!("{p99} · ") }, if l.whole.lately { "last 5 minutes" } else { "since it started" }), sub_col: TEXT_MUTED(), lines: vec![(s.whole_p50.clone(), PRIMARY_TEXT())], max: None, tip: "From a request's arrival to its last token: half of them within the big number." });
    }
    if let Some(p50) = l.queue.p50 {
        out.push(Fig { label: "Waiting in line", value: judge::secs(p50), sub: said(&l.queue), sub_col: TEXT_MUTED(), lines: vec![], max: None, tip: "How long a request waits before the engine starts on it." });
    }
    if let Some(h) = l.prefix {
        out.push(Fig { label: "Prefix cache hits", value: format!("{:.0}%", h * 100.0), sub: "of the prompt tokens found again".into(), sub_col: TEXT_MUTED(), lines: vec![], max: None, tip: "Requests that start the same (a system prompt) reuse earlier work. A higher share means quicker first tokens." });
    }
    if let Some(p) = l.paused {
        let lately = l.paused_lately.unwrap_or(0.0);
        out.push(Fig {
            label: "Paused for room",
            value: pulsar::count(l.paused_lately.unwrap_or(p)),
            sub: if l.paused_lately.is_some() { format!("in the last 10 minutes, {} since it started", pulsar::count(p)) } else { "since it started".into() },
            sub_col: if lately > 0.0 { WARNING() } else { TEXT_MUTED() },
            lines: vec![],
            max: None,
            tip: "Requests stopped to make room for others, and worked out again later. A few are normal; a steady stream means the cache is too small.",
        });
    }
    out
}

// ---------- the front page ----------

/// Summary tiles and a card for every model server. Returns the one clicked.
pub(super) fn front(ui: &mut Ui, models: &[Model], multi: bool) -> Option<PgId> {
    summary(ui, models);
    ui.add_space(14.0);
    let mut open = None;
    dash::grid(ui, models.len(), u(360.0), u(222.0), 14.0, |ui, i, r| {
        let m = &models[i];
        let resp = ui.interact(r, ui.id().with(("vllm-card", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        card_face(ui, r, m, multi, resp.hovered());
        if resp.clicked() {
            open = Some(m.f.id.clone());
        }
    });
    open
}

fn summary(ui: &mut Ui, models: &[Model]) {
    let count = |f: &dyn Fn(State) -> bool| models.iter().filter(|m| f(m.verdict.state)).count();
    let (fine, strained, boot, broken) = (count(&|s| matches!(s, State::Serving | State::Idle)), count(&|s| matches!(s, State::Near | State::Over | State::Partly | State::Placing)), count(&|s| s == State::Starting), count(&|s| s == State::Broken));
    let mut said: Vec<String> = vec![];
    for (n, w) in [(fine, "serving"), (strained, "to look at"), (boot, "starting"), (broken, "broken")] {
        if n > 0 {
            said.push(format!("{n} {w}"));
        }
    }
    let worst = if broken > 0 || models.iter().any(|m| m.verdict.state == State::Over) { DANGER() } else if strained > 0 { WARNING() } else if boot > 0 { INFO() } else { SUCCESS() };
    let loads: Vec<&judge::Load> = models.iter().filter_map(|m| m.load.as_ref()).collect();
    let sum = |f: &dyn Fn(&judge::Load) -> Option<f64>| -> Option<f64> {
        let v: Vec<f64> = loads.iter().filter_map(|l| f(l)).collect();
        (!v.is_empty()).then(|| v.iter().sum())
    };
    let running = sum(&|l| l.running);
    let waiting = sum(&|l| l.waiting).unwrap_or(0.0);
    let gen = sum(&|l| l.gen_rate);
    let prompt = sum(&|l| l.prompt_rate);
    let held: f64 = models.iter().map(|m| m.held).sum();
    let mut kinds: Vec<String> = models.iter().flat_map(|m| m.f.pods.iter().filter_map(|p| m.nodes.get(&p.node)).map(|g| g.kind())).collect();
    kinds.sort();
    kinds.dedup();
    let tiles = [
        ("Model servers", models.len().to_string(), said.join(" · "), worst),
        ("Requests running", running.map(|r| format!("{r:.0}")).unwrap_or_else(|| "-".into()), if running.is_none() { "look inside a server to see".to_string() } else if waiting >= 0.5 { format!("{waiting:.0} waiting for room") } else { "none waiting".to_string() }, if waiting >= 0.5 { WARNING() } else { PRIMARY_TEXT() }),
        ("Tokens a second", gen.map(judge::per_second).unwrap_or_else(|| "-".into()), prompt.map(|p| format!("{} read a second", judge::per_second(p))).unwrap_or_else(|| "written, by all of them".to_string()), SUCCESS()),
        ("GPUs held", format!("{held:.0}"), if kinds.is_empty() { "by the pods that run".to_string() } else { kinds.join(", ") }, INFO()),
    ];
    dash::grid(ui, tiles.len(), u(190.0), u(86.0), 12.0, |ui, i, r| dash::tile(ui, r, tiles[i].0, &tiles[i].1, &tiles[i].2, tiles[i].3));
}

/// One card: the name and state, what it runs on, three live figures and the cache.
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
    let model = if m.f.model.is_empty() { "model not known".to_string() } else { m.f.model.clone() };
    let sub = if multi { format!("{model} · {} · {}", m.f.id.ns, ctx_label(&m.f.id.ctx)) } else { format!("{model} · {}", m.f.id.ns) };
    text_at(ui, x, r.top() + u(46.0), &sub, 12.0, TEXT_SUBTLE(), w);
    let (up, all) = ready(m);
    let mut facts = vec![format!("{up} of {all} ready"), m.gpu_text.clone()];
    if let Some(v) = version(m) {
        facts.push(v);
    }
    text_at(ui, x, r.top() + u(68.0), &facts.join(" · "), 12.0, TEXT_MUTED(), w);
    let l = m.load.as_ref();
    let Some(l) = l.filter(|_| matches!(state, State::Serving | State::Near | State::Over | State::Idle | State::Partly)) else {
        // Nothing to chart: say where it stands.
        let h = wrapped(ui, x, r.top() + u(88.0), &m.verdict.headline, 13.5, col, w, 3);
        let mut y = r.top() + u(94.0) + h;
        if let Some(why) = m.verdict.why.first() {
            y += wrapped(ui, x, y, why, 12.0, TEXT_MUTED(), w, 2) + u(4.0);
        }
        if let Some(todo) = m.verdict.todo.first() {
            wrapped(ui, x, y, todo, 12.0, TEXT_DEFAULT(), w, 3);
        }
        if let Some((_, Some(frac))) = starting(m) {
            bar(ui, egui::Rect::from_min_size(egui::pos2(x, r.bottom() - u(24.0)), egui::vec2(w, u(8.0))), frac, INFO(), false);
        }
        return;
    };
    let s = &m.series;
    let cols = 3;
    let gap = u(16.0);
    let cw = (w - gap * (cols - 1) as f32) / cols as f32;
    let waiting = l.waiting.unwrap_or(0.0);
    let cells = [
        ("Requests", n0(l.running), if waiting >= 0.5 { format!("{waiting:.0} waiting") } else { "none waiting".into() }, if waiting >= 0.5 { WARNING() } else { TEXT_SUBTLE() }, vec![(&s.running, PRIMARY_TEXT()), (&s.waiting, WARNING())]),
        ("Tokens a second", l.gen_rate.map(judge::per_second).unwrap_or_else(|| "...".into()), l.prompt_rate.map(|p| format!("{} read", judge::per_second(p))).unwrap_or_default(), TEXT_SUBTLE(), vec![(&s.generated, SUCCESS())]),
        ("First token", l.first.p50.map(judge::secs).unwrap_or_else(|| "not known".into()), l.first.p95.map(|p| format!("95% within {}", judge::secs(p))).unwrap_or_default(), if l.first.p95.map(|p| p > 5.0).unwrap_or(false) { WARNING() } else { TEXT_SUBTLE() }, vec![(&s.first_p95, WARNING().gamma_multiply(0.7)), (&s.first_p50, PRIMARY_TEXT())]),
    ];
    for (i, (label, value, subtext, subcol, lines)) in cells.iter().enumerate() {
        let cx = x + i as f32 * (cw + gap);
        text_at(ui, cx, r.top() + u(92.0), label, 11.0, TEXT_SUBTLE(), cw);
        text_at(ui, cx, r.top() + u(113.0), value, 19.0, TEXT_DEFAULT(), cw);
        text_at(ui, cx, r.top() + u(133.0), subtext, 11.0, *subcol, cw);
        let c = egui::Rect::from_min_size(egui::pos2(cx, r.top() + u(144.0)), egui::vec2(cw, u(26.0)));
        let lines: Vec<(Vec<f64>, Color32)> = lines.iter().map(|(v, c)| ((*v).clone(), *c)).collect();
        let top = top_of(&lines, None);
        for (vals, c2) in &lines {
            pg::spark_in(ui, c, vals, top, *c2);
        }
    }
    let y = r.bottom() - u(22.0);
    match l.kv {
        Some(kv) => {
            text_at(ui, x, y - u(10.0), "KV cache", 11.0, TEXT_SUBTLE(), w * 0.5);
            text_right(ui, right, y - u(10.0), &format!("{:.0}% full", kv * 100.0), 11.0, storage::usage_color(kv));
            bar(ui, egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(w, u(8.0))), kv, storage::usage_color(kv), true);
        }
        None => text_at(ui, x, y, "KV cache: not known", 11.0, TEXT_SUBTLE(), w),
    }
}

// ---------- a model's page ----------

/// The top line: where it is, what it is, and the way to stop looking.
pub(super) fn top(ui: &mut Ui, m: &Model, acts: &mut Acts) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{} /", m.f.id.ns)).size(z(20.0)).color(TEXT_SUBTLE()));
        ui.label(RichText::new(&m.f.id.name).size(z(20.0)).color(TEXT_DEFAULT()));
        pill(ui, &format!("vLLM{}", version(m).map(|v| format!(" {v}")).unwrap_or_default()), INFO());
        pill(ui, &m.gpu_text, TEXT_MUTED());
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if m.allowed {
                acts.forget = button(ui, "Stop looking", false, false);
            }
        });
    });
    let model = if m.f.model.is_empty() { "model not known".to_string() } else { m.f.model.clone() };
    ui.label(RichText::new(if m.f.served.is_empty() { model } else { format!("{model}  (weights: {})", m.f.served) }).size(z(13.5)).color(TEXT_MUTED()));
}

/// Everything under the top line.
pub(super) fn body(ui: &mut Ui, m: &Model, checks: &[Check], acts: &mut Acts) {
    if let Some(e) = &m.error {
        Frame::new().fill(WARN_BG()).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("Couldn't look inside: {e}")).size(z(12.5)).color(WARNING()));
        });
        ui.add_space(8.0);
    }
    if m.allowed && m.data.is_none() && m.error.is_none() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Asking it…").color(TEXT_SUBTLE()));
        });
        ui.add_space(6.0);
    }
    hero(ui, m);
    log_findings(ui, m);
    load_section(ui, m);
    dash::section(ui, "Where it runs", "");
    pods_table(ui, m, acts);
    ui.add_space(14.0);
    pg::two(
        ui,
        |ui| {
            reached(ui, m, acts);
            ui.add_space(14.0);
            check_list(ui, checks);
        },
        |ui| setup(ui, m),
    );
    around(ui, m, acts);
}

/// The verdict: a state, one line in plain words, why, and what to do.
fn hero(ui: &mut Ui, m: &Model) {
    let col = tone(m);
    let v = &m.verdict;
    Frame::new().fill(col.gamma_multiply(0.08)).stroke(Stroke::new(1.0, col.gamma_multiply(0.4))).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(18, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let gauge = m.load.as_ref().and_then(|l| l.kv).filter(|_| ui.available_width() > u(700.0));
        let size = u(116.0);
        let text_w = ui.available_width() - if gauge.is_some() { size + u(24.0) } else { 0.0 };
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(text_w);
                ui.spacing_mut().item_spacing.y = 5.0;
                pill(ui, v.state.word(), col);
                ui.add(egui::Label::new(RichText::new(&v.headline).size(z(19.0)).strong().color(TEXT_DEFAULT())).wrap());
                if let Some((_, Some(f))) = starting(m) {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width().min(u(460.0)), u(9.0)), Sense::hover());
                    bar(ui, r, f, INFO(), false);
                }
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
            if let Some(kv) = gauge {
                ui.add_space(u(24.0));
                dash::ring(ui, size, u(12.0), &[(kv.clamp(0.0, 1.0) as f32, storage::usage_color(kv))], &format!("{:.0}%", kv * 100.0), "cache full");
            }
        });
    });
}

/// What its log said went wrong, each with what to do.
fn log_findings(ui: &mut Ui, m: &Model) {
    let found = judge::findings(m.data.as_ref());
    if found.is_empty() {
        return;
    }
    dash::section(ui, "Why it doesn't start", "from the last lines of its log, by Kubedog's own rules");
    for (i, (pod, rule, line)) in found.iter().enumerate() {
        let (title, what) = judge::rule_words(rule);
        Frame::new().fill(DANGER().gamma_multiply(0.07)).stroke(Stroke::new(1.0, DANGER().gamma_multiply(0.35))).corner_radius(CornerRadius::same(8)).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.label(RichText::new(title).size(z(14.5)).strong().color(DANGER()));
            // What to do for the first one is in the verdict above.
            if i > 0 {
                ui.add(egui::Label::new(RichText::new(what).size(z(13.0)).color(TEXT_DEFAULT())).wrap());
            }
            ui.add(egui::Label::new(RichText::new(format!("In the log of {pod}: {line}")).size(z(11.5)).color(TEXT_PLACEHOLDER())).wrap());
        });
        ui.add_space(6.0);
    }
}

fn load_section(ui: &mut Ui, m: &Model) {
    dash::section(ui, "Load", "all its ready pods together");
    let figs = figs(m);
    if figs.is_empty() {
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            let t = if !m.allowed { "Not asked: look inside to see how busy it is." } else if ready(m).0 == 0 { "Nothing to measure until a pod is ready." } else if m.data.is_none() && m.error.is_none() { "Asking it…" } else { "Not known: no ready pod answered with its metrics." };
            ui.label(RichText::new(t).size(z(13.0)).color(TEXT_SUBTLE()));
        });
        return;
    }
    let accent = tone(m);
    dash::grid(ui, figs.len(), u(250.0), u(124.0), 12.0, |ui, i, r| {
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
        let gpu = match (m.nodes.get(&p.node), p.gpus) {
            (Some(g), n) if n > 0.0 => format!("{n:.0} × {} · {:.0} of {:.0} free", g.kind(), g.free(), g.total),
            (None, n) if n > 0.0 => format!("{n:.0} GPU"),
            _ => "none".to_string(),
        };
        let (tone, state) = if p.ready {
            (Tone::Success, if p.restarts > 0 { format!("Ready · {}", face::many(p.restarts, "restart")) } else { "Ready".to_string() })
        } else if p.state == "Unschedulable" {
            (Tone::Warning, "Not placed".to_string())
        } else if matches!(p.state.as_str(), "Pending" | "ContainerCreating" | "PodInitializing") {
            (Tone::Warning, p.state.clone())
        } else {
            (Tone::Danger, format!("{}{}", if p.state.is_empty() { "Not ready" } else { &p.state }, if p.restarts > 0 { format!(" · {}", face::many(p.restarts, "restart")) } else { String::new() }))
        };
        let (reqs, cache) = match per_pod(&p.name) {
            Some(d) => (
                match (d["running"].as_f64(), d["waiting"].as_f64()) {
                    (Some(r), Some(w)) if w >= 0.5 => format!("{r:.0} + {w:.0} waiting"),
                    (Some(r), _) => format!("{r:.0}"),
                    _ => "-".to_string(),
                },
                d["kv"].as_f64().map(|k| format!("{:.0}%", k * 100.0)).unwrap_or_else(|| "-".to_string()),
            ),
            None => ("-".to_string(), "-".to_string()),
        };
        let tip = match m.waits.get(&p.name) {
            Some(w) => format!("{}\nWaits for a node: {w}", p.name),
            None => format!("{}{}", p.name, if p.made.is_some() { format!("\nStarted {} ago", kube::human_duration((kube::now_secs() - p.made.unwrap_or(0)).max(1))) } else { String::new() }),
        };
        items.push(ops::Item::new(tone, vec![p.name.clone(), if p.node.is_empty() { "no node yet".to_string() } else { p.node.clone() }, gpu, state, reqs, cache]).tip(tip).go(Some(ops::obj(&f.id.ctx, Kind::Pods, &f.id.ns, &p.name))));
    }
    let nodes: std::collections::BTreeSet<&str> = f.pods.iter().map(|p| p.node.as_str()).filter(|n| !n.is_empty()).collect();
    let hint = format!("{} on {} · click one for its logs and events", face::many(f.pods.len() as i64, "pod"), face::many(nodes.len() as i64, "node"));
    if let Some(go) = ops::table(ui, "Pods", &hint, &[("Pod", 2.3), ("Node", 1.7), ("GPU", 2.2), ("State", 1.6), ("Requests", 1.2), ("Cache", 0.8)], &items, 40, "No pods.") {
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
    pg::panel(ui, "How it's set up", "from its arguments, as written");
    let model = if f.model.is_empty() { "not known".to_string() } else { f.model.clone() };
    setting_row(ui, "Model", "", &model, &if f.served.is_empty() { "The name clients put in their requests.".to_string() } else { format!("The name clients put in their requests. The weights come from {}.", f.served) });
    let v = version(m);
    setting_row(ui, "vLLM version", "", v.as_deref().unwrap_or("not known"), &format!("The tag of its image, {}.{}", f.image, if v.as_deref() == Some("latest, not pinned") { " A restart may bring a newer vLLM." } else { "" }));
    let gpus = if f.gpus > 0.0 { format!("{:.0} ({})", f.gpus, if f.gpu_kind.is_empty() { "GPU" } else { &f.gpu_kind }) } else { "none".to_string() };
    setting_row(ui, "GPUs per pod", "", &gpus, "What each pod asks Kubernetes for.");
    for s in judge::setting_rows(&f.settings) {
        setting_row(ui, s.label, s.flag, &s.value, &s.meaning);
    }
    setting_row(ui, "Port", "--port", &f.port.to_string(), "");
    setting_row(ui, "Key on its API", "", if f.key { "asked for" } else { "none" }, if f.key { "Clients must send a key. Kubedog never reads it." } else { "" });
    setting_row(ui, "Hugging Face token", "", &f.token.clone().map(|t| format!("from {t}")).unwrap_or_else(|| "none set".into()), "");
    if let Some((s, probe)) = f.patience {
        setting_row(ui, "Time to start", "", &format!("{s} s"), &format!("Then its {probe} probe has the pod restarted."));
    }
}

fn reached(ui: &mut Ui, m: &Model, acts: &mut Acts) {
    let f = &m.f;
    pg::panel(ui, "How it's reached", "the OpenAI-style API");
    let Some(r) = &m.reach else { return };
    let go_service = |name: &str| podxray::Go::Object(Selected { ctx: f.id.ctx.clone(), kind: Kind::Services, ns: f.id.ns.clone(), name: name.to_string() });
    ui.label(RichText::new("Inside the cluster").size(z(11.5)).color(TEXT_SUBTLE()));
    match &r.services {
        None => {
            ui.label(RichText::new(if r.services_refused { "Not known: your account may not read services." } else { "Reading services…" }).size(z(13.0)).color(TEXT_PLACEHOLDER()));
        }
        Some(s) if s.is_empty() => {
            ui.label(RichText::new("No service sends it traffic: only its pods' own addresses reach it.").size(z(13.0)).color(TEXT_MUTED()));
        }
        Some(list) => {
            for (name, addr, ports) in list.iter().take(6) {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if !addr.is_empty() {
                        let a = ui.add(egui::Label::new(RichText::new(addr).size(z(15.0)).color(PRIMARY_TEXT())).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                        if a.on_hover_text("Click to copy").clicked() {
                            ui.ctx().copy_text(addr.clone());
                        }
                        ui.add_space(u(10.0));
                    }
                    let s = ui.add(egui::Label::new(RichText::new(format!("service {name}, port {ports}")).size(z(12.0)).color(TEXT_SUBTLE())).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                    if s.on_hover_text("Open the service").clicked() {
                        acts.go = Some(go_service(name));
                    }
                });
            }
        }
    }
    ui.add_space(8.0);
    ui.label(RichText::new("From outside").size(z(11.5)).color(TEXT_SUBTLE()));
    match &r.ways {
        None => {
            ui.label(RichText::new(if r.services_refused { "Not known: your account may not read services." } else { "Reading ingresses…" }).size(z(13.0)).color(TEXT_PLACEHOLDER()));
        }
        Some(w) if w.is_empty() => {
            let t = if r.ingresses_refused { "No route leads here; ingresses can't be read with your account." } else { "No ingress or route leads here: only reached inside the cluster." };
            ui.label(RichText::new(t).size(z(13.0)).color(TEXT_MUTED()));
        }
        Some(w) => {
            for (svc, e) in w.iter().take(6) {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let col = if e.taken { PRIMARY_TEXT() } else { WARNING() };
                    let addr = format!("{}{}", if e.tls { "https://" } else { "http://" }, e.address());
                    let r = ui.add(egui::Label::new(RichText::new(addr).size(z(15.0)).color(col)).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                    ui.add_space(u(10.0));
                    let mut via = format!("{} {}, service {svc}", e.kind(), e.name);
                    if !e.taken {
                        via.push_str(", not taken on yet");
                    }
                    ui.label(RichText::new(via).size(z(12.0)).color(if e.taken { TEXT_SUBTLE() } else { WARNING() }));
                    egui::Popup::menu(&r).show(|ui| {
                        ui.set_max_width(u(420.0));
                        if e.plain && ui.button("Open in the browser").clicked() {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(e.url()));
                            ui.close();
                        }
                        if ui.button("Copy the address").clicked() {
                            ui.ctx().copy_text(e.url());
                            ui.close();
                        }
                        let open = match e.way {
                            podxray::Way::Ingress => Some(("Open the ingress", podxray::Go::Object(Selected { ctx: f.id.ctx.clone(), kind: Kind::Ingresses, ns: f.id.ns.clone(), name: e.name.clone() }))),
                            podxray::Way::Http => r_http(m, &e.name).map(|g| ("Open the route", g)),
                            podxray::Way::Route => None,
                        };
                        if let Some((t, g)) = open {
                            if ui.button(t).clicked() {
                                acts.go = Some(g);
                                ui.close();
                            }
                        }
                        if ui.button(format!("Open the service {svc}")).clicked() {
                            acts.go = Some(go_service(svc));
                            ui.close();
                        }
                    });
                });
            }
        }
    }
}

fn r_http(m: &Model, name: &str) -> Option<podxray::Go> {
    let idx = m.reach.as_ref()?.http_route?;
    Some(podxray::Go::Custom(crds::CustomSel { ctx: m.f.id.ctx.clone(), idx, ns: m.f.id.ns.clone(), name: name.to_string() }))
}

/// What runs it or leads to it, when the cluster has KServe, an inference pool, llm-d or AIBrix. Read only.
fn around(ui: &mut Ui, m: &Model, acts: &mut Acts) {
    if m.links.is_empty() {
        return;
    }
    dash::section(ui, "Around it", "what runs it or sends requests to it; Kubedog only reads these");
    card(ui, |ui| {
        ui.set_width(ui.available_width());
        for (l, idx) in &m.links {
            let (r, resp) = dash::line(ui, u(44.0), idx.is_some());
            let col = tone_color(l.tone);
            ui.painter().circle_filled(egui::pos2(r.left() + u(6.0), r.top() + u(14.0)), u(4.5), col);
            text_at(ui, r.left() + u(20.0), r.top() + u(14.0), &format!("{} {}", l.what, l.name), 13.5, if idx.is_some() { PRIMARY_TEXT() } else { TEXT_DEFAULT() }, r.width() - u(30.0));
            text_at(ui, r.left() + u(20.0), r.top() + u(32.0), &l.note, 12.0, TEXT_SUBTLE(), r.width() - u(30.0));
            if let (true, Some(i), Some(k)) = (resp.clicked(), idx, l.open) {
                let _ = k;
                acts.go = Some(podxray::Go::Custom(crds::CustomSel { ctx: m.f.id.ctx.clone(), idx: *i, ns: l.ns.clone(), name: l.name.clone() }));
            }
        }
    });
}

/// The checks, each with its whole text: what to do is the point here, so nothing is cut.
fn check_list(ui: &mut Ui, list: &[Check]) {
    let (short, long): (Vec<&Check>, Vec<&Check>) = list.iter().partition(|c| c.detail.len() <= 70);
    check_panel(ui, &short.into_iter().cloned().collect::<Vec<_>>());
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
