//! Dex: drawing. A card for every Dex on the front page; on a Dex's page the verdict first, then what its log says,
//! how much it's used, where it runs, how it's set up and reached, who can sign in and with what. Nothing is decided
//! here (see `judge`), and nothing that was a secret is here to draw: the config is only a summary.

use super::judge::{self, State};
use super::*;
use crate::app::pg::{label_at, pill, Check};

/// What a click on the page asks the app to do.
#[derive(Default)]
pub(super) struct Acts {
    pub go: Option<podxray::Go>,
    pub forget: bool,
    /// Read the config kept in a Secret (the click that allows it).
    pub read_secret: bool,
    pub read_again: bool,
    pub forget_config: bool,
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
    tone_color(m.verdict.state.tone())
}

fn version(m: &Model) -> Option<String> {
    judge::version_of(&m.f.image).map(|v| if v == "latest" { "latest, not pinned".to_string() } else { v })
}

fn ready(m: &Model) -> (usize, usize) {
    (m.f.pods.iter().filter(|p| p.ready).count(), m.f.pods.len())
}

/// How it signs people in, in words: "LDAP and GitHub".
fn signs_in_with(c: &config::Config) -> String {
    let mut kinds: Vec<String> = c.connectors.iter().map(|k| judge::kind_name(&k.kind)).collect();
    if c.password_db {
        kinds.push("passwords kept in Dex".into());
    }
    kinds.dedup();
    match kinds.len() {
        0 => "nobody can".into(),
        1 => kinds[0].clone(),
        n => format!("{} and {}", kinds[..n - 1].join(", "), kinds[n - 1]),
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
    tip: &'static str,
}

fn top_of(lines: &[(Vec<f64>, Color32)]) -> f64 {
    (lines.iter().flat_map(|l| l.0.iter().copied()).fold(0.0, f64::max) * 1.15).max(1e-9)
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
    let top = top_of(&f.lines);
    for (vals, col) in &f.lines {
        pg::spark_in(ui, c, vals, top, *col);
    }
    ui.interact(r, ui.id().with(("fig", id)), Sense::hover()).on_hover_text(f.tip);
}

fn rate(x: Option<f64>) -> String {
    x.map(judge::per_minute).unwrap_or_else(|| "measuring".into())
}

/// The figures of a Dex's use, for the tiles of its page.
fn figs(m: &Model) -> Vec<Fig> {
    let (Some(l), s) = (m.load.as_ref(), &m.series) else { return vec![] };
    if l.requests.is_none() && l.total.is_none() && l.latency.p50.is_none() {
        return vec![];
    }
    let mut out = vec![];
    out.push(Fig {
        label: "Requests a minute",
        value: rate(l.requests),
        sub: match (l.errors, l.refused) {
            (Some(e), _) if e >= 1.0 => format!("{e:.0} failed in the last 10 minutes"),
            (_, Some(r)) if r >= 1.0 => format!("{r:.0} refused in the last 10 minutes"),
            _ => "none failed lately".into(),
        },
        sub_col: if l.errors.unwrap_or(0.0) >= 1.0 { WARNING() } else { TEXT_MUTED() },
        lines: vec![(s.requests.clone(), PRIMARY_TEXT()), (s.errors.clone(), DANGER())],
        tip: "Requests to Dex's web server that are about signing in (not its health or its files), a minute, over the last minute or so. The red line is those that failed.",
    });
    if l.signins.is_some() || !s.signins.is_empty() {
        out.push(Fig { label: "Sign-ins a minute", value: rate(l.signins), sub: l.tokens.map(|t| format!("{} tokens a minute", judge::per_minute(t))).unwrap_or_default(), sub_col: TEXT_MUTED(), lines: vec![(s.signins.clone(), SUCCESS())], tip: "People coming back from a connector (LDAP, GitHub…) with a successful answer, a minute." });
    }
    if l.tokens.is_some() {
        out.push(Fig { label: "Tokens a minute", value: rate(l.tokens), sub: "asked for by apps".into(), sub_col: TEXT_MUTED(), lines: vec![(s.tokens.clone(), PRIMARY_TEXT())], tip: "Tokens that apps asked Dex for (to sign someone in or to renew a sign-in), a minute." });
    }
    if let Some(p50) = l.latency.p50 {
        let said = match (l.latency.p95, l.latency.lately) {
            (Some(p), true) => format!("95% within {} · last 5 minutes", judge::secs(p)),
            (Some(p), false) => format!("95% within {} · since it started", judge::secs(p)),
            _ => "not known".to_string(),
        };
        out.push(Fig { label: "Response time", value: judge::secs(p50), sub: said, sub_col: if l.latency.p95.map(|p| p > 2.0).unwrap_or(false) { WARNING() } else { TEXT_MUTED() }, lines: vec![(s.p95.clone(), WARNING().gamma_multiply(0.7)), (s.p50.clone(), PRIMARY_TEXT())], tip: "How long Dex takes to answer: half of the requests within the big number, 95% within the amber line. A slow connector or storage shows here." });
    }
    if let (Some(t), Some(e4), Some(e5)) = (l.total, l.total_refused, l.total_errors) {
        out.push(Fig { label: "Failed and refused", value: pulsar::count(e4 + e5), sub: format!("{} failed, {} refused of {}", pulsar::count(e5), pulsar::count(e4), pulsar::count(t)), sub_col: if e5 > 0.0 { WARNING() } else { TEXT_MUTED() }, lines: vec![], tip: "Requests since the pods started: those Dex failed to answer (5xx), and those it refused (4xx: a wrong client, an address that isn't registered, a bad request)." });
    }
    out
}

// ---------- the front page ----------

/// Summary tiles and a card for every Dex. Returns the one clicked.
pub(super) fn front(ui: &mut Ui, models: &[Model], multi: bool) -> Option<PgId> {
    summary(ui, models);
    ui.add_space(14.0);
    let mut open = None;
    dash::grid(ui, models.len(), u(360.0), u(214.0), 14.0, |ui, i, r| {
        let m = &models[i];
        let resp = ui.interact(r, ui.id().with(("dex-card", i)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
        card_face(ui, r, m, multi, resp.hovered());
        if resp.clicked() {
            open = Some(m.f.id.clone());
        }
    });
    open
}

fn summary(ui: &mut Ui, models: &[Model]) {
    let count = |f: &dyn Fn(State) -> bool| models.iter().filter(|m| f(m.verdict.state)).count();
    let (fine, strained, boot, broken) = (count(&|s| s == State::Working), count(&|s| matches!(s, State::Look | State::Partly)), count(&|s| s == State::Starting), count(&|s| matches!(s, State::Down | State::Broken)));
    let mut said: Vec<String> = vec![];
    for (n, w) in [(fine, "working"), (strained, "to look at"), (boot, "starting"), (broken, "down")] {
        if n > 0 {
            said.push(format!("{n} {w}"));
        }
    }
    let worst = if broken > 0 { DANGER() } else if strained > 0 { WARNING() } else if boot > 0 { INFO() } else { SUCCESS() };
    let loads: Vec<&judge::Load> = models.iter().filter_map(|m| m.load.as_ref()).collect();
    let sum = |f: &dyn Fn(&judge::Load) -> Option<f64>| -> Option<f64> {
        let v: Vec<f64> = loads.iter().filter_map(|l| f(l)).collect();
        (!v.is_empty()).then(|| v.iter().sum())
    };
    let (requests, signins, failed) = (sum(&|l| l.requests), sum(&|l| l.signins), sum(&|l| l.errors));
    let (up, all) = models.iter().fold((0, 0), |a, m| (a.0 + ready(m).0, a.1 + ready(m).1));
    let tiles = [
        ("Dex servers", models.len().to_string(), said.join(" · "), worst),
        ("Requests a minute", requests.map(judge::per_minute).unwrap_or_else(|| "-".into()), signins.map(|s| format!("{} sign-ins a minute", judge::per_minute(s))).unwrap_or_else(|| "look inside a server to see".to_string()), PRIMARY_TEXT()),
        ("Failed lately", failed.map(|f| format!("{f:.0}")).unwrap_or_else(|| "-".into()), if failed.is_none() { "look inside a server to see".to_string() } else { "in the last 10 minutes".to_string() }, if failed.unwrap_or(0.0) >= 1.0 { WARNING() } else { SUCCESS() }),
        ("Pods ready", format!("{up} of {all}"), "of all of them".to_string(), if up < all { WARNING() } else { INFO() }),
    ];
    dash::grid(ui, tiles.len(), u(190.0), u(86.0), 12.0, |ui, i, r| dash::tile(ui, r, tiles[i].0, &tiles[i].1, &tiles[i].2, tiles[i].3));
}

/// One card: the name and state, what it runs, three live figures and who can sign in.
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
    let issuer = m.cfg.as_ref().map(|c| config::host_of(&c.issuer)).filter(|h| !h.is_empty()).unwrap_or_else(|| "issuer not read".to_string());
    let sub = if multi { format!("{issuer} · {} · {}", m.f.id.ns, ctx_label(&m.f.id.ctx)) } else { format!("{issuer} · {}", m.f.id.ns) };
    text_at(ui, x, r.top() + u(46.0), &sub, 12.0, TEXT_SUBTLE(), w);
    let (up, all) = ready(m);
    let mut facts = vec![format!("{up} of {all} ready")];
    if let Some(v) = version(m) {
        facts.push(v);
    }
    if let Some(c) = m.cfg.as_ref().filter(|c| !c.storage.kind.is_empty()) {
        facts.push(judge::storage_name(&c.storage.kind));
    }
    text_at(ui, x, r.top() + u(68.0), &facts.join(" · "), 12.0, TEXT_MUTED(), w);
    let signs = m.cfg.as_ref().map(|c| format!("Sign-in: {}", signs_in_with(c))).unwrap_or_else(|| "Sign-in: its settings aren't read".to_string());
    let l = m.load.as_ref();
    let Some(l) = l.filter(|l| matches!(state, State::Working | State::Look | State::Partly) && l.requests.is_some()) else {
        // Nothing to chart: say where it stands.
        let h = wrapped(ui, x, r.top() + u(88.0), &m.verdict.headline, 13.5, col, w, 3);
        let mut y = r.top() + u(94.0) + h;
        if let Some(why) = m.verdict.why.first() {
            y += wrapped(ui, x, y, why, 12.0, TEXT_MUTED(), w, 2) + u(4.0);
        }
        if let Some(todo) = m.verdict.todo.first() {
            wrapped(ui, x, y, todo, 12.0, TEXT_DEFAULT(), w, 3);
        }
        return;
    };
    let s = &m.series;
    let cols = 3;
    let gap = u(16.0);
    let cw = (w - gap * (cols - 1) as f32) / cols as f32;
    let failed = l.errors.unwrap_or(0.0);
    let cells = [
        ("Requests a minute", rate(l.requests), if failed >= 1.0 { format!("{failed:.0} failed lately") } else { "none failed".into() }, if failed >= 1.0 { WARNING() } else { TEXT_SUBTLE() }, vec![(&s.requests, PRIMARY_TEXT()), (&s.errors, DANGER())]),
        ("Sign-ins a minute", rate(l.signins), l.tokens.map(|t| format!("{} tokens", judge::per_minute(t))).unwrap_or_default(), TEXT_SUBTLE(), vec![(&s.signins, SUCCESS())]),
        ("Response time", l.latency.p50.map(judge::secs).unwrap_or_else(|| "not known".into()), l.latency.p95.map(|p| format!("95% within {}", judge::secs(p))).unwrap_or_default(), if l.latency.p95.map(|p| p > 2.0).unwrap_or(false) { WARNING() } else { TEXT_SUBTLE() }, vec![(&s.p95, WARNING().gamma_multiply(0.7)), (&s.p50, PRIMARY_TEXT())]),
    ];
    for (i, (label, value, subtext, subcol, lines)) in cells.iter().enumerate() {
        let cx = x + i as f32 * (cw + gap);
        text_at(ui, cx, r.top() + u(92.0), label, 11.0, TEXT_SUBTLE(), cw);
        text_at(ui, cx, r.top() + u(113.0), value, 19.0, TEXT_DEFAULT(), cw);
        text_at(ui, cx, r.top() + u(133.0), subtext, 11.0, *subcol, cw);
        let c = egui::Rect::from_min_size(egui::pos2(cx, r.top() + u(144.0)), egui::vec2(cw, u(26.0)));
        let lines: Vec<(Vec<f64>, Color32)> = lines.iter().map(|(v, c)| ((*v).clone(), *c)).collect();
        let top = top_of(&lines);
        for (vals, c2) in &lines {
            pg::spark_in(ui, c, vals, top, *c2);
        }
    }
    text_at(ui, x, r.bottom() - u(20.0), &signs, 12.0, TEXT_MUTED(), w);
}

// ---------- a Dex's page ----------

/// The top line: where it is, what it is, and the way to stop looking.
pub(super) fn top(ui: &mut Ui, m: &Model, acts: &mut Acts) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{} /", m.f.id.ns)).size(z(20.0)).color(TEXT_SUBTLE()));
        ui.label(RichText::new(&m.f.id.name).size(z(20.0)).color(TEXT_DEFAULT()));
        pill(ui, &format!("Dex{}", version(m).map(|v| format!(" {v}")).unwrap_or_default()), INFO());
        if let Some(c) = m.cfg.as_ref().filter(|c| !c.storage.kind.is_empty()) {
            pill(ui, &judge::storage_name(&c.storage.kind), TEXT_MUTED());
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if m.allowed {
                acts.forget = button(ui, "Stop looking", false, false);
            }
        });
    });
    match &m.cfg {
        Some(c) if !c.issuer.is_empty() => {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = u(5.0);
                ui.label(RichText::new("Issuer").size(z(13.5)).color(TEXT_MUTED()));
                link::address(ui, &c.issuer, &c.issuer, false, link::Style::new(13.5).plain(TEXT_MUTED()));
            });
        }
        Some(_) => {
            ui.label(RichText::new("Its config names no issuer").size(z(13.5)).color(TEXT_MUTED()));
        }
        None => {
            ui.label(RichText::new("Its settings aren't read yet").size(z(13.5)).color(TEXT_MUTED()));
        }
    }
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
    if m.allowed && m.data.is_none() && m.error.is_none() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Asking it…").color(TEXT_SUBTLE()));
        });
        ui.add_space(6.0);
    }
    hero(ui, m);
    log_findings(ui, m);
    settings_card(ui, m, acts);
    load_section(ui, m);
    dash::section(ui, "Where it runs", "");
    pods_table(ui, m, acts);
    ui.add_space(14.0);
    let checks: Vec<Check> = m.notes.iter().map(|n| Check { tone: n.tone, title: n.title.clone(), detail: if n.todo.is_empty() { n.detail.clone() } else { format!("{} {}", n.detail, n.todo) } }).collect();
    let shared = std::cell::RefCell::new(std::mem::take(acts));
    pg::two(
        ui,
        |ui| {
            reached(ui, m, &mut shared.borrow_mut());
            ui.add_space(14.0);
            check_list(ui, &checks);
        },
        |ui| {
            setup(ui, m, &mut shared.borrow_mut());
            ui.add_space(14.0);
            keys(ui, m);
        },
    );
    *acts = shared.into_inner();
    ui.add_space(14.0);
    connectors(ui, m);
    ui.add_space(14.0);
    clients(ui, m);
}

/// The verdict: a state, one line in plain words, why, and what to do.
fn hero(ui: &mut Ui, m: &Model) {
    let col = tone(m);
    let v = &m.verdict;
    let (up, all) = ready(m);
    Frame::new().fill(col.gamma_multiply(0.08)).stroke(Stroke::new(1.0, col.gamma_multiply(0.4))).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(18, 14)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let ring = ui.available_width() > u(700.0) && all > 0;
        let size = u(116.0);
        let text_w = ui.available_width() - if ring { size + u(24.0) } else { 0.0 };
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
            if ring {
                ui.add_space(u(24.0));
                dash::ring(ui, size, u(12.0), &[(up as f32 / all as f32, if up == all { SUCCESS() } else { col })], &format!("{up}/{all}"), "pods ready");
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
    dash::section(ui, "What its log says", "the last lines, by Kubedog's own rules, with names, addresses and tokens taken out");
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

fn holder_words(s: &Source) -> String {
    format!("the {} {} (its entry {})", if s.holder == Holder::Secret { "secret" } else { "config map" }, s.name, s.key)
}

/// The question before its config is read, and what went wrong when it was.
fn settings_card(ui: &mut Ui, m: &Model, acts: &mut Acts) {
    match &m.cfg_state {
        CfgState::NeedsClick(s) if m.allowed => {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Read its settings?").size(z(15.0)).strong().color(TEXT_DEFAULT()));
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(format!("Its config file is in {}. Such a file holds secrets: client secrets, bind passwords, password hashes. Kubedog reads the file once and leaves every secret out as it reads: only the settings are kept (issuer, storage, how people sign in, the apps). Nothing of a secret is shown, saved, or given to the AI.", holder_words(s))).size(z(13.0)).color(TEXT_MUTED())).wrap());
                ui.add_space(8.0);
                acts.read_secret = button(ui, "Read its settings", true, false);
            });
            ui.add_space(12.0);
        }
        CfgState::Failed(e) => {
            Frame::new().fill(WARN_BG()).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(format!("Couldn't read its settings: {e}")).size(z(12.5)).color(WARNING())).wrap());
                ui.add_space(4.0);
                acts.read_again = button(ui, "Try again", false, false);
            });
            ui.add_space(8.0);
        }
        CfgState::Reading => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new("Reading its settings…").color(TEXT_SUBTLE()));
            });
            ui.add_space(6.0);
        }
        _ => {}
    }
}

fn load_section(ui: &mut Ui, m: &Model) {
    dash::section(ui, "How much it's used", "all its ready pods together");
    let figs = figs(m);
    if figs.is_empty() {
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            let off = m.data.as_ref().map(|d| d["telemetry"] == false).unwrap_or(false);
            let t = if !m.allowed {
                "Not asked: look inside to see how much it's used."
            } else if ready(m).0 == 0 {
                "Nothing to measure until a pod is ready."
            } else if off {
                "Not known: its telemetry is off. Add telemetry: http: 0.0.0.0:5558 to its config, and a port for it to its pod."
            } else if m.data.is_none() && m.error.is_none() {
                "Asking it…"
            } else {
                "Not known: no ready pod answered with its metrics."
            };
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
        handlers(ui, d);
    }
}

/// What the requests were about, the busiest first.
fn handlers(ui: &mut Ui, d: &Value) {
    let mut items = vec![];
    for h in d["handlers"].as_array().into_iter().flatten() {
        let path = h["h"].as_str().unwrap_or("");
        let Some(what) = judge::handler_words(path) else { continue };
        let (n, e4, e5) = (h["n"].as_f64().unwrap_or(0.0), h["e4"].as_f64().unwrap_or(0.0), h["e5"].as_f64().unwrap_or(0.0));
        let tone = if e5 > 0.0 { Tone::Warning } else { Tone::Normal };
        items.push(ops::Item::new(tone, vec![what.to_string(), path.to_string(), pulsar::count(n), if e4 > 0.0 { pulsar::count(e4) } else { "-".into() }, if e5 > 0.0 { pulsar::count(e5) } else { "-".into() }]));
    }
    if items.len() < 2 {
        return;
    }
    ui.add_space(10.0);
    ops::table(ui, "Requests by kind", "since the pods started", &[("What", 2.4), ("Address", 1.6), ("Requests", 1.0), ("Refused", 1.0), ("Failed", 1.0)], &items, 12, "None yet.");
}

fn pods_table(ui: &mut Ui, m: &Model, acts: &mut Acts) {
    let f = &m.f;
    let mut items = vec![];
    for p in &f.pods {
        let (tone, state) = if p.ready {
            (Tone::Success, if p.restarts > 0 { format!("Ready · {}", face::many(p.restarts, "restart")) } else { "Ready".to_string() })
        } else if p.state == "Unschedulable" {
            (Tone::Warning, "Not placed".to_string())
        } else if matches!(p.state.as_str(), "Pending" | "ContainerCreating" | "PodInitializing") {
            (Tone::Warning, p.state.clone())
        } else {
            (Tone::Danger, format!("{}{}", if p.state.is_empty() { "Not ready" } else { &p.state }, if p.restarts > 0 { format!(" · {}", face::many(p.restarts, "restart")) } else { String::new() }))
        };
        let age = p.made.map(|t| kube::human_duration((kube::now_secs() - t).max(1))).unwrap_or_else(|| "-".to_string());
        items.push(ops::Item::new(tone, vec![p.name.clone(), if p.node.is_empty() { "no node yet".to_string() } else { p.node.clone() }, state, age]).tip(p.name.clone()).go(Some(ops::obj(&f.id.ctx, Kind::Pods, &f.id.ns, &p.name))));
    }
    let nodes: std::collections::BTreeSet<&str> = f.pods.iter().map(|p| p.node.as_str()).filter(|n| !n.is_empty()).collect();
    let hint = format!("{} on {} · click one for its logs and events", face::many(f.pods.len() as i64, "pod"), face::many(nodes.len() as i64, "node"));
    if let Some(go) = ops::table(ui, "Pods", &hint, &[("Pod", 2.6), ("Node", 1.8), ("State", 1.8), ("Age", 0.8)], &items, 40, "No pods.") {
        acts.go = Some(go);
    }
}

/// A line of the setup: what it is, its value, and under it what that means.
fn setting_row(ui: &mut Ui, label: &str, value: &str, meaning: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(z(13.0)).color(TEXT_MUTED()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(RichText::new(value).size(z(13.0)).strong().color(TEXT_DEFAULT())).truncate());
        });
    });
    if !meaning.is_empty() {
        ui.add(egui::Label::new(RichText::new(meaning).size(z(11.5)).color(TEXT_SUBTLE())).wrap());
    }
    ui.add_space(7.0);
}

/// A setting that is an address: with its copy icon (an issuer isn't a page to open).
fn address_row(ui: &mut Ui, label: &str, value: &str, meaning: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(label).size(z(13.0)).color(TEXT_MUTED()));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if !value.is_empty() {
                link::copy_icon(ui, 13.0, value, "");
            }
            ui.add(egui::Label::new(RichText::new(value).size(z(13.0)).strong().color(TEXT_DEFAULT())).truncate());
        });
    });
    if !meaning.is_empty() {
        ui.add(egui::Label::new(RichText::new(meaning).size(z(11.5)).color(TEXT_SUBTLE())).wrap());
    }
    ui.add_space(7.0);
}

fn setup(ui: &mut Ui, m: &Model, acts: &mut Acts) {
    let f = &m.f;
    pg::panel(ui, "How it's set up", "from its config file, secrets left out");
    let v = version(m);
    setting_row(ui, "Dex version", v.as_deref().unwrap_or("not known"), &format!("The tag of its image, {}.{}", f.image, if v.as_deref() == Some("latest, not pinned") { " A restart may bring a newer Dex." } else { "" }));
    let (telemetry, web) = ports(f, m.cfg.as_ref());
    setting_row(ui, "Web port", &web.map(|w| format!("{}{}", w.0, if w.1 { " (TLS)" } else { "" })).unwrap_or_else(|| "not known".into()), "Where people and apps reach it, behind an ingress or a service.");
    setting_row(ui, "Health and metrics port", &telemetry.map(|p| p.to_string()).unwrap_or_else(|| "off".into()), "Its telemetry: /healthz and /metrics. Without it, how much Dex is used isn't seen.");
    let Some(c) = &m.cfg else {
        let why = match &m.cfg_state {
            CfgState::NoSource => "Its config file isn't in a config map or a secret that Kubedog can see (it may be in the image), so its settings aren't shown.".to_string(),
            CfgState::NeedsClick(s) => format!("Its config is in {}. Read it above to see its settings.", holder_words(s)),
            CfgState::NeedsLook(s) => format!("Its config is in {}. Look inside to read its settings.", holder_words(s)),
            CfgState::Reading => "Reading…".to_string(),
            CfgState::Failed(_) => "Not read.".to_string(),
            CfgState::Read => String::new(),
        };
        ui.add(egui::Label::new(RichText::new(why).size(z(12.5)).color(TEXT_SUBTLE())).wrap());
        return;
    };
    address_row(ui, "Issuer", &c.issuer, "The address apps use to find Dex and to check its tokens: it has to be exactly what they are told.");
    if let Some(w) = &m.storage {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Storage").size(z(13.0)).color(TEXT_MUTED()));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(judge::storage_name(&c.storage.kind)).size(z(13.0)).strong().color(TEXT_DEFAULT())).truncate());
            });
        });
        let col = tone_color(w.tone);
        ui.add(egui::Label::new(RichText::new(&w.what).size(z(12.0)).color(col)).wrap());
        ui.add(egui::Label::new(RichText::new(&w.detail).size(z(11.5)).color(TEXT_SUBTLE())).wrap());
        if let Some((ns, name)) = &w.service {
            let open = ui.add(egui::Label::new(RichText::new(format!("Open the service {name}")).size(z(11.5)).color(PRIMARY_TEXT())).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
            if open.clicked() {
                acts.go = Some(podxray::Go::Object(Selected { ctx: f.id.ctx.clone(), kind: Kind::Services, ns: ns.clone(), name: name.clone() }));
            }
        }
        if !c.storage.ssl.is_empty() {
            ui.add(egui::Label::new(RichText::new(format!("TLS to the database: {}", c.storage.ssl)).size(z(11.5)).color(TEXT_SUBTLE())).wrap());
        }
        ui.add_space(7.0);
    }
    if let Some(crd) = m.data.as_ref().and_then(|d| d["crd"].as_object()).filter(|o| !o.is_empty()) {
        let said: Vec<String> = ["clients", "connectors", "sessions"].iter().filter_map(|k| crd.get(*k).and_then(|n| n.as_u64()).map(|n| format!("{n} {k}"))).collect();
        setting_row(ui, "Its kinds in the cluster", &said.join(", "), "Counted by name only: what is inside them is never read.");
    }
    setting_row(ui, "Passwords kept in Dex", &if c.password_db { if c.static_passwords > 0 { format!("on, {} listed", c.static_passwords) } else { "on".into() } } else { "off".into() }, if c.password_db { "People can sign in with a password that Dex itself holds (staticPasswords or its API)." } else { "" });
    setting_row(ui, "gRPC API", &if c.grpc.is_empty() { "off".to_string() } else { c.grpc.clone() }, if c.grpc.is_empty() { "" } else { "Lets whoever reaches it add and change apps. Keep it inside the cluster, with TLS." });
    if !c.grants.is_empty() {
        setting_row(ui, "Kinds of login allowed", &c.grants.len().to_string(), &c.grants.join(", "));
    }
    if c.skip_approval {
        setting_row(ui, "Approval screen", "skipped", "People aren't asked to approve what an app gets.");
    }
    for (what, value, default) in &c.expiry {
        let shown = if value.ends_with(|ch: char| ch.is_ascii_alphabetic()) && value.chars().next().map(|ch| ch.is_ascii_digit()).unwrap_or(false) { judge::long_time(value) } else { value.clone() };
        setting_row(ui, what, &if *default { format!("{shown} (default)") } else { shown }, "");
    }
    if !c.log_level.is_empty() {
        setting_row(ui, "Log level", &c.log_level, "");
    }
    // Secrets that come from the environment: only the variable's name, and where the pod gets it.
    for (of, key, var) in &c.env {
        let from = f.env.iter().find(|e| e.0 == *var).map(|e| format!("from {}", e.1)).unwrap_or_else(|| if f.env_from.is_empty() { "not set in the pod".to_string() } else { format!("maybe from {}", f.env_from.join(" or ")) });
        setting_row(ui, &format!("{of} {key}").trim().to_string(), var, &format!("Read from the environment variable {var}, {from}. Kubedog never reads it."));
    }
    if let Some(s) = &f.source {
        ui.add(egui::Label::new(RichText::new(format!("Read from {}.", holder_words(s))).size(z(11.5)).color(TEXT_PLACEHOLDER())).wrap());
        ui.horizontal(|ui| {
            acts.read_again |= button(ui, "Read again", false, false);
            acts.forget_config |= button(ui, "Forget what was read", false, false);
        });
    }
}

/// The public keys it signs with, as its /keys says; nothing but their ids.
fn keys(ui: &mut Ui, m: &Model) {
    let Some(k) = m.data.as_ref().map(|d| &d["keys"]).filter(|k| k.is_object()) else { return };
    pg::panel(ui, "Signing keys", "the public ones, from its /keys");
    let n = k["n"].as_u64().unwrap_or(0);
    let ids: Vec<&str> = k["ids"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
    setting_row(ui, "Served", &n.to_string(), "Apps use these to check that a token was signed by this Dex. Dex changes them now and then, and keeps the old one for a while.");
    if !ids.is_empty() {
        ui.add(egui::Label::new(RichText::new(ids.join(" · ")).size(z(11.5)).monospace().color(TEXT_SUBTLE())).wrap());
    }
    let since = match m.keys_changed {
        Some(t) => format!("They changed {} ago.", kube::human_duration((kube::now_secs() - t).max(1))),
        None => "They haven't been seen to change since Kubedog began looking.".to_string(),
    };
    ui.add(egui::Label::new(RichText::new(since).size(z(11.5)).color(TEXT_SUBTLE())).wrap());
}

/// How people sign in: the connectors, with what each is set up to do.
fn connectors(ui: &mut Ui, m: &Model) {
    let Some(c) = &m.cfg else { return };
    let mut items = vec![];
    for k in &c.connectors {
        let name = if !k.name.is_empty() { k.name.clone() } else if !k.id.is_empty() { k.id.clone() } else { judge::kind_name(&k.kind) };
        let details = k.details.iter().map(|d| format!("{}: {}", d.0, d.1)).collect::<Vec<_>>().join(" · ");
        let note = if k.unsafe_.is_empty() { "-".to_string() } else { k.unsafe_.join("; ") };
        items.push(ops::Item::new(if k.unsafe_.is_empty() { Tone::Normal } else { Tone::Warning }, vec![name, judge::kind_name(&k.kind), details, note]));
    }
    if c.password_db {
        items.push(ops::Item::new(Tone::Normal, vec!["Passwords".into(), "Kept in Dex".into(), if c.static_passwords > 0 { format!("{} listed in its config (their hashes are never read)", c.static_passwords) } else { "none listed in its config".into() }, "-".into()]));
    }
    let hint = if items.is_empty() { "nobody can sign in".to_string() } else { if items.len() == 1 { "1 way to sign in".to_string() } else { format!("{} ways to sign in", items.len()) } };
    ops::table(ui, "Who can sign in", &hint, &[("Name", 1.4), ("Kind", 1.3), ("Set up as", 4.0), ("To look at", 2.6)], &items, 20, "No connector, and no passwords of its own: nobody can sign in.");
}

/// The apps that may ask Dex for logins, as its config lists them (the ones made through its API aren't here).
fn clients(ui: &mut Ui, m: &Model) {
    let Some(c) = &m.cfg else { return };
    if c.clients.is_empty() {
        return;
    }
    let mut items = vec![];
    for a in &c.clients {
        let name = if !a.name.is_empty() { a.name.clone() } else { a.id.clone() };
        let back = if a.redirects.is_empty() { "none listed".to_string() } else { a.redirects.join(" · ") };
        let it = ops::Item::new(Tone::Normal, vec![name, if a.public { "Public: no secret".to_string() } else { "Has a secret".to_string() }, back]);
        // The addresses the app sends people back to: all of them, one to a line.
        items.push(if a.redirects.is_empty() { it } else { it.copy(2, a.redirects.join("\n"), if a.redirects.len() > 1 { format!("all {} addresses, one to a line", a.redirects.len()) } else { String::new() }) });
    }
    ops::table(ui, "Apps that sign people in", "from its config; apps added through its API aren't listed", &[("App", 1.6), ("Kind", 1.5), ("Sends people back to", 5.0)], &items, 30, "None.");
}

fn reached(ui: &mut Ui, m: &Model, acts: &mut Acts) {
    let f = &m.f;
    pg::panel(ui, "How it's reached", "its web address");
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
                    // An address inside the cluster: it doesn't open from this computer, so text with the copy icon.
                    link::address(ui, addr, addr, false, link::Style::new(15.0).plain(PRIMARY_TEXT()));
                    ui.add_space(u(10.0));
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
            let t = if r.ingresses_refused { "No route leads here; ingresses can't be read with your account." } else { "No ingress or route leads here: only reached inside the cluster. Apps outside it can't sign anyone in." };
            ui.label(RichText::new(t).size(z(13.0)).color(TEXT_MUTED()));
        }
        Some(w) => {
            for (svc, e) in w.iter().take(6) {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    let col = if e.taken { PRIMARY_TEXT() } else { WARNING() };
                    let addr = format!("{}{}", if e.tls { "https://" } else { "http://" }, e.address());
                    let r = ui.add(egui::Label::new(RichText::new(addr).size(z(15.0)).color(col)).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
                    ui.add_space(u(4.0));
                    link::copy_icon(ui, 15.0, &e.url(), &e.url());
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

/// The notes, each with its whole text: what to do is the point here, so nothing is cut.
fn check_list(ui: &mut Ui, list: &[Check]) {
    let (short, long): (Vec<&Check>, Vec<&Check>) = list.iter().partition(|c| c.detail.len() <= 70);
    pg::check_panel_of(ui, list, &short.into_iter().cloned().collect::<Vec<_>>());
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
