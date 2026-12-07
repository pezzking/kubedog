//! Log lines as fields ("Fields" over the logs): a JSON or `key=value` line shown as its level, time and message,
//! with the other fields as small `key=value` chips after them; a click opens the line to all of them, a click on a
//! value filters the lines on it. And marked lines: a click in the gutter marks a line to come back to, the list of
//! marked lines goes to one. Marks live in memory, with that log only: they're never saved (logs can hold secrets).

use super::*;
use std::collections::BTreeSet;

/// A line taken apart into fields.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Fields {
    pub level: Option<String>,
    pub time: Option<String>,
    pub msg: Option<String>,
    /// The others, in the order they were written (nested ones as `trace.id`).
    pub rest: Vec<(String, String)>,
}

/// The tip of the "Fields" switch.
pub(super) const FIELDS_TIP: &str = "JSON and key=value lines as their level, time and message, with the other fields after them. A click on a line shows all its fields; a click on a value shows only the lines with it. Click in front of a line to mark it.";

/// How many of the other fields a closed line shows.
pub(super) const SHOWN: usize = 6;

/// Where a key is first written in a JSON text (serde_json's map sorts keys; a line is read in its own order).
fn written_at(text: &str, key: &str) -> usize {
    let q = serde_json::to_string(key).unwrap_or_default();
    let mut from = 0;
    while let Some(i) = text[from..].find(&q) {
        let after = from + i + q.len();
        if text[after..].trim_start().starts_with(':') {
            return from + i;
        }
        from = after;
    }
    usize::MAX
}

fn is_time_field(k: &str) -> bool {
    matches!(k.trim_start_matches('@').to_ascii_lowercase().replace(['_', '-', '.'], "").as_str(), "time" | "ts" | "timestamp" | "t" | "datetime" | "date" | "eventtime")
}

fn is_msg_field(k: &str) -> bool {
    matches!(k.trim_start_matches('@').to_ascii_lowercase().as_str(), "msg" | "message" | "log" | "text" | "event")
}

/// A value as text: strings as they are, the rest as JSON.
fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        x => x.to_string(),
    }
}

/// Nested objects as `outer.inner` (two levels down at most; deeper ones stay JSON).
fn flatten(prefix: &str, v: &Value, depth: usize, out: &mut Vec<(String, String)>) {
    match v {
        Value::Object(o) if depth < 2 && !o.is_empty() => {
            for (k, x) in o {
                flatten(&format!("{prefix}.{k}"), x, depth + 1, out);
            }
        }
        x => out.push((prefix.to_string(), as_text(x))),
    }
}

/// The first of each kind of field (level, time, message) is taken out of the rest.
fn sort_out(pairs: Vec<(String, String)>) -> Fields {
    let mut f = Fields::default();
    for (k, v) in pairs {
        if f.level.is_none() && logparse::is_level_field(&k) {
            f.level = Some(v);
        } else if f.time.is_none() && is_time_field(&k) {
            f.time = Some(v);
        } else if f.msg.is_none() && is_msg_field(&k) {
            f.msg = Some(v);
        } else {
            f.rest.push((k, v));
        }
    }
    f
}

/// `key=value key2="a value"`: the pairs, when every word is one and there are at least two.
pub(super) fn logfmt(s: &str) -> Option<Vec<(String, String)>> {
    let b = s.trim();
    let mut out = vec![];
    let mut it = b.char_indices().peekable();
    while let Some(&(i, c)) = it.peek() {
        if c.is_whitespace() {
            it.next();
            continue;
        }
        // The key: up to '='.
        let mut eq = None;
        while let Some(&(j, c)) = it.peek() {
            if c == '=' {
                eq = Some(j);
                it.next();
                break;
            }
            if c.is_whitespace() || c == '"' || !(c.is_alphanumeric() || "_.-@/".contains(c)) {
                return None;
            }
            it.next();
        }
        let eq = eq?;
        let key = &b[i..eq];
        if key.is_empty() {
            return None;
        }
        // The value: quoted (with \" inside), or up to the next space.
        let mut val = String::new();
        if it.peek().map(|x| x.1) == Some('"') {
            it.next();
            let mut closed = false;
            while let Some((_, c)) = it.next() {
                match c {
                    '\\' => {
                        if let Some((_, n)) = it.next() {
                            val.push(n);
                        }
                    }
                    '"' => {
                        closed = true;
                        break;
                    }
                    c => val.push(c),
                }
            }
            if !closed {
                return None;
            }
            if it.peek().is_some_and(|x| !x.1.is_whitespace()) {
                return None;
            }
        } else {
            while let Some(&(_, c)) = it.peek() {
                if c.is_whitespace() {
                    break;
                }
                val.push(c);
                it.next();
            }
        }
        out.push((key.to_string(), val));
    }
    (out.len() >= 2).then_some(out)
}

/// A line's body (without what kubectl puts in front) as fields: a JSON object, or logfmt. None: neither.
pub(super) fn fields_of(body: &str) -> Option<Fields> {
    let t = body.trim();
    if t.starts_with('{') && t.ends_with('}') {
        let o: serde_json::Map<String, Value> = serde_json::from_str(t).ok()?;
        let mut keys: Vec<(&String, &Value)> = o.iter().collect();
        keys.sort_by_key(|(k, _)| written_at(t, k));
        let mut pairs = vec![];
        for (k, v) in keys {
            flatten(k, v, 0, &mut pairs);
        }
        return Some(sort_out(pairs));
    }
    if !t.contains('=') {
        return None;
    }
    let f = sort_out(logfmt(t)?);
    // `a=1 b=2` alone is too little to call a log line fields: one of the three is needed.
    (f.level.is_some() || f.msg.is_some() || f.time.is_some()).then_some(f)
}

/// A time as shown in a line: an ISO time without its day ("10:00:44.120"), else as written.
pub(super) fn short_time(t: &str) -> String {
    match t.split_once('T') {
        Some((d, rest)) if d.len() == 10 && d.as_bytes()[4] == b'-' && rest.len() >= 8 => rest.trim_end_matches('Z').split(['+']).next().unwrap_or(rest).to_string(),
        _ => t.to_string(),
    }
}

/// Of `n` other fields, how many are shown, and how many are left for "+N".
pub(super) fn shown_rest(n: usize, open: bool) -> (usize, usize) {
    if open || n <= SHOWN {
        (n, 0)
    } else {
        (SHOWN, n - SHOWN)
    }
}

// ---------- marked lines ----------

/// The lines marked in one log, by their number since it began (lines dropped as it grows keep their numbers).
#[derive(Default, Clone, Debug)]
pub(super) struct Marks {
    pub set: BTreeSet<usize>,
    /// Lines opened to all their fields.
    pub open: HashSet<usize>,
}

impl Marks {
    /// Marks a line, or unmarks it.
    pub(super) fn flip(&mut self, n: usize) {
        if !self.set.remove(&n) {
            self.set.insert(n);
        }
    }

    pub(super) fn flip_open(&mut self, n: usize) {
        if !self.open.remove(&n) {
            self.open.insert(n);
        }
    }

    /// Lines gone (dropped from the front, `dropped` of them so far) are forgotten. Returns how many were.
    pub(super) fn forget_before(&mut self, dropped: usize) -> usize {
        let n = self.set.len();
        self.set.retain(|x| *x >= dropped);
        self.open.retain(|x| *x >= dropped);
        n - self.set.len()
    }

    pub(super) fn clear(&mut self) {
        self.set.clear();
        self.open.clear();
    }
}

/// A marked line in the list of them: its words, cut, and the time in front.
pub(super) fn mark_label(text: &str) -> String {
    let body = logparse::split_prefixes(text).1;
    let said = match fields_of(body) {
        Some(f) => {
            let mut s = String::new();
            if let Some(t) = &f.time {
                s.push_str(&short_time(t));
                s.push(' ');
            }
            if let Some(l) = &f.level {
                s.push_str(&l.to_uppercase());
                s.push(' ');
            }
            s.push_str(f.msg.as_deref().unwrap_or(body));
            s
        }
        None => body.to_string(),
    };
    truncate(said.trim(), 90)
}

// ---------- drawing ----------

/// What one line of a log needs to be drawn.
pub(super) struct LineDraw<'a> {
    /// The line as shown (with the time and source kubectl put in front, when they're shown).
    pub text: &'a str,
    /// In front of it (the merged list: which pod), in its colour.
    pub lead: Option<(&'a str, Color32)>,
    pub color: Color32,
    pub mark: &'a str,
    pub size: f32,
    pub wrap: bool,
    pub fields: bool,
    pub open: bool,
    pub marked: bool,
    pub current: bool,
}

/// What happened to a line.
pub(super) struct LineOut {
    pub resp: egui::Response,
    /// Its gutter was clicked: mark or unmark it.
    pub flip_mark: bool,
    /// Opened or closed to all its fields.
    pub flip_open: bool,
    /// A field's value was clicked: to filter on.
    pub value: Option<String>,
}

/// Text in a layout job, with the text looked for (`mark`, small letters) on its ground.
fn put(j: &mut egui::text::LayoutJob, text: &str, f: &egui::TextFormat, mark: &str) {
    let mut at = 0;
    for (a, b) in logparse::marks(text, mark) {
        if a > at {
            j.append(&text[at..a], 0.0, f.clone());
        }
        j.append(&text[a..b], 0.0, egui::TextFormat { color: MARK_TEXT(), background: MARK_BG(), ..f.clone() });
        at = b;
    }
    if at < text.len() {
        j.append(&text[at..], 0.0, f.clone());
    }
}

/// The line as fields: (the job, where each value is in its text and the value).
fn fields_job(d: &LineDraw, pre: &str, f: &Fields, width: f32) -> (egui::text::LayoutJob, Vec<(std::ops::Range<usize>, String)>) {
    let font = FontId::monospace(d.size);
    let small = FontId::monospace(d.size * 0.92);
    let fmt = |c: Color32, bg: Color32, font: &FontId| egui::TextFormat { font_id: font.clone(), color: c, background: bg, valign: Align::Center, ..Default::default() };
    let mut j = egui::text::LayoutJob::default();
    let mut spots = vec![];
    if let Some((l, c)) = d.lead {
        j.append(l, 0.0, fmt(c, Color32::TRANSPARENT, &font));
    }
    if !pre.is_empty() {
        log_append(&mut j, pre, d.size, TEXT_SUBTLE(), d.mark);
    }
    if let Some(l) = &f.level {
        put(&mut j, &format!("{:<5}", l.to_uppercase()), &fmt(d.color, d.color.gamma_multiply(0.14), &font), d.mark);
        j.append(" ", 0.0, fmt(d.color, Color32::TRANSPARENT, &font));
    }
    if let Some(t) = &f.time {
        put(&mut j, &short_time(t), &fmt(TEXT_SUBTLE(), Color32::TRANSPARENT, &font), d.mark);
        j.append(" ", 0.0, fmt(d.color, Color32::TRANSPARENT, &font));
    }
    let msg_color = if d.color == TEXT_MUTED() { TEXT_DEFAULT() } else { d.color };
    if let Some(m) = &f.msg {
        put(&mut j, m, &fmt(msg_color, Color32::TRANSPARENT, &font), d.mark);
    }
    let (n, more) = shown_rest(f.rest.len(), d.open);
    let chip_bg = BG_MUTED();
    for (k, v) in f.rest.iter().take(n) {
        if d.open {
            j.append("\n    ", 0.0, fmt(d.color, Color32::TRANSPARENT, &small));
        } else {
            j.append("  ", 0.0, fmt(d.color, Color32::TRANSPARENT, &small));
        }
        put(&mut j, &format!("{k}="), &fmt(TEXT_PLACEHOLDER(), chip_bg, &small), d.mark);
        let a = j.text.len();
        put(&mut j, v, &fmt(TEXT_MUTED(), chip_bg, &small), d.mark);
        spots.push((a..j.text.len(), v.clone()));
    }
    if more > 0 {
        j.append(&format!("  +{more} more"), 0.0, fmt(PRIMARY_TEXT(), Color32::TRANSPARENT, &small));
    }
    j.wrap.max_width = width;
    if !d.wrap && !d.open {
        j.wrap.max_rows = 1;
        j.wrap.break_anywhere = true;
        j.wrap.overflow_character = Some('…');
    }
    (j, spots)
}

/// The gutter in front of a line: a click marks it. Drawn with the mark when it's marked.
fn gutter(ui: &mut Ui, h: f32, marked: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(u(12.0), h), Sense::click());
    let resp = resp.on_hover_text(if marked { "Unmark this line" } else { "Mark this line, to come back to it" });
    let p = ui.painter();
    let bar = egui::Rect::from_center_size(r.center(), egui::vec2(u(5.0), (h - 4.0).clamp(4.0, u(14.0))));
    if marked {
        p.rect_filled(bar, CornerRadius::same(2), PRIMARY_TEXT());
    } else if resp.hovered() {
        p.rect_stroke(bar, CornerRadius::same(2), Stroke::new(1.0, TEXT_PLACEHOLDER()), egui::StrokeKind::Middle);
    }
    resp
}

/// One line of a log: the gutter to mark it, then the line, as fields when asked and it has them.
pub(super) fn line_ui(ui: &mut Ui, d: &LineDraw) -> LineOut {
    let row_h = ui.fonts_mut(|f| f.row_height(&FontId::monospace(d.size)));
    let mut out: Option<LineOut> = None;
    let mut flip_mark = false;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = u(3.0);
        flip_mark = gutter(ui, row_h, d.marked).clicked();
        let (pre, body) = logparse::split_prefixes(d.text);
        let f = if d.fields { fields_of(body) } else { None };
        let Some(f) = f else {
            let mut j = egui::text::LayoutJob::default();
            if let Some((l, c)) = d.lead {
                j.append(l, 0.0, egui::TextFormat { font_id: FontId::monospace(d.size), color: c, ..Default::default() });
            }
            log_append(&mut j, d.text, d.size, d.color, d.mark);
            let label = egui::Label::new(j);
            let r = logfind::log_row(ui, if d.wrap { label.wrap() } else { label.extend() }, d.current);
            out = Some(LineOut { resp: r, flip_mark: false, flip_open: false, value: None });
            return;
        };
        let width = ui.available_width().max(u(200.0));
        let (job, spots) = fields_job(d, pre, &f, width);
        let galley = ui.fonts_mut(|fo| fo.layout_job(job));
        let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::click());
        if d.current {
            ui.painter().rect_filled(rect.expand2(egui::vec2(u(3.0), 1.0)), CornerRadius::same(3), BG_SELECTED());
        }
        // Which value the pointer is on, if any.
        let at = |pos: egui::Pos2| -> Option<String> {
            let c = galley.cursor_from_pos(pos - rect.min);
            let byte = galley.job.text.char_indices().nth(c.index.0).map(|x| x.0).unwrap_or(galley.job.text.len());
            spots.iter().find(|(r, _)| r.contains(&byte)).map(|x| x.1.clone())
        };
        let over = resp.hover_pos().and_then(at);
        ui.painter().galley(rect.min, galley.clone(), TEXT_DEFAULT());
        let resp = match &over {
            Some(v) => resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(format!("Show only lines with {}", truncate(v, 200))),
            None => resp.on_hover_text(if d.open { "Click to close" } else if f.rest.len() > SHOWN { "Click to see all its fields" } else { "Click to see its fields one under the other" }),
        };
        let value = if resp.clicked() { resp.interact_pointer_pos().and_then(at) } else { None };
        let flip_open = resp.clicked() && value.is_none();
        out = Some(LineOut { resp, flip_mark: false, flip_open, value });
    });
    let mut o = out.expect("drawn");
    o.flip_mark = flip_mark;
    o
}

impl KubedogApp {
    /// For pictures: Fields on, lines marked and one opened (see KUBEDOG_SHOT_LOGFIELDS, _LOGMARKS, _LOGOPEN).
    pub(super) fn shot_log_marks(&mut self) {
        if self.screenshot.is_none() {
            return;
        }
        if std::env::var("KUBEDOG_SHOT_LOGFIELDS").is_ok() {
            self.log_prefs.fields = true;
        }
        let nums = |k: &str| -> Vec<usize> { std::env::var(k).unwrap_or_default().split(',').filter_map(|x| x.trim().parse().ok()).collect() };
        let (marks, open) = (nums("KUBEDOG_SHOT_LOGMARKS"), nums("KUBEDOG_SHOT_LOGOPEN"));
        let mut all: Vec<&mut Marks> = vec![];
        if let Some(l) = self.log.as_mut() {
            all.push(&mut l.marks);
        }
        if let Some(s) = self.split.as_mut() {
            all.extend(s.logs.iter_mut().map(|p| &mut p.marks));
        }
        for m in all {
            m.set.extend(marks.iter().copied());
            m.open.extend(open.iter().copied());
        }
    }
}

/// "Marked 3": the marked lines, a click goes to one; and a way to unmark them all. `list` is (which pod, which
/// line, its words, whether it's shown now). Returns the line to go to, and whether all were unmarked.
pub(super) fn marks_menu(ui: &mut Ui, list: &[(u8, usize, String, bool)]) -> (Option<(u8, usize)>, bool) {
    let mut go = None;
    let mut clear = false;
    if list.is_empty() {
        ui.label(RichText::new("No marked lines").size(z(12.0)).color(TEXT_PLACEHOLDER())).on_hover_text("Click in the gutter in front of a line to mark it, to come back to it. Marks stay with this log only, while it's open.");
        return (None, false);
    }
    ui.menu_button(RichText::new(format!("Marked {}", list.len())).size(z(12.5)).color(PRIMARY_TEXT()), |ui| {
        ui.set_max_width(u(520.0));
        egui::ScrollArea::vertical().max_height(u(360.0)).show(ui, |ui| {
            for (pi, n, t, shown) in list {
                let r = ui.add_enabled(*shown, egui::Button::new(RichText::new(t).size(z(12.5)).monospace()).frame(false).truncate());
                let r = if *shown { r.on_hover_text(t) } else { r.on_disabled_hover_text("Hidden by the filter or the levels") };
                if r.clicked() {
                    go = Some((*pi, *n));
                    ui.close();
                }
            }
        });
        ui.separator();
        if ui.button(RichText::new("Unmark all").size(z(12.5))).clicked() {
            clear = true;
            ui.close();
        }
    });
    (go, clear)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_lines() {
        let f = fields_of(r#"{"time":"2026-12-07T10:00:44.120Z","level":"error","msg":"payment failed","order":"o-1","attempt":2,"trace":{"id":"4bf9","span":"00f0"},"tags":["a","b"],"ok":false}"#).unwrap();
        assert_eq!(f.level.as_deref(), Some("error"));
        assert_eq!(f.time.as_deref(), Some("2026-12-07T10:00:44.120Z"));
        assert_eq!(f.msg.as_deref(), Some("payment failed"));
        // The rest in the order written, nested ones flattened, others as JSON.
        let keys: Vec<&str> = f.rest.iter().map(|x| x.0.as_str()).collect();
        assert_eq!(keys, vec!["order", "attempt", "trace.id", "trace.span", "tags", "ok"]);
        assert_eq!(f.rest[1].1, "2");
        assert_eq!(f.rest[4].1, r#"["a","b"]"#);
        // Other names loggers use.
        let f = fields_of(r#"{"@timestamp":"x","severity":"WARN","message":"m"}"#).unwrap();
        assert_eq!((f.level.as_deref(), f.time.as_deref(), f.msg.as_deref()), (Some("WARN"), Some("x"), Some("m")));
        // Not JSON objects: none.
        assert!(fields_of(r#"["a"]"#).is_none());
        assert!(fields_of("{not json}").is_none());
        assert!(fields_of("Starting worker pool with 8 threads").is_none());
    }

    #[test]
    fn logfmt_lines() {
        let f = fields_of(r#"time=2026-12-07T10:00:44Z level=info msg="health check ok" component=probe path=/healthz"#).unwrap();
        assert_eq!(f.msg.as_deref(), Some("health check ok"));
        assert_eq!(f.level.as_deref(), Some("info"));
        assert_eq!(f.rest, vec![("component".to_string(), "probe".to_string()), ("path".to_string(), "/healthz".to_string())]);
        assert_eq!(logfmt(r#"a="say \"hi\"" b="#), Some(vec![("a".into(), "say \"hi\"".into()), ("b".into(), "".into())]));
        // A sentence with an = in it isn't logfmt; nor is a pair alone, or pairs without level, time or message.
        assert!(fields_of("retrying with timeout=5s now").is_none());
        assert!(fields_of("level=info").is_none());
        assert!(fields_of("a=1 b=2").is_none());
        assert!(logfmt(r#"a="open b=1"#).is_none());
    }

    #[test]
    fn times_and_how_many_shown() {
        assert_eq!(short_time("2026-12-07T10:00:44.120Z"), "10:00:44.120");
        assert_eq!(short_time("2026-12-07T10:00:44+02:00"), "10:00:44");
        assert_eq!(short_time("1733565644"), "1733565644");
        assert_eq!(shown_rest(3, false), (3, 0));
        assert_eq!(shown_rest(9, false), (SHOWN, 9 - SHOWN));
        assert_eq!(shown_rest(9, true), (9, 0));
    }

    #[test]
    fn marking_lines() {
        let mut m = Marks::default();
        m.flip(4);
        m.flip(120);
        m.flip(7);
        assert_eq!(m.set.iter().copied().collect::<Vec<_>>(), vec![4, 7, 120]);
        m.flip(7);
        assert_eq!(m.set.iter().copied().collect::<Vec<_>>(), vec![4, 120]);
        m.flip_open(4);
        // Old lines dropped: their marks go with them.
        assert_eq!(m.forget_before(10), 1);
        assert!(m.set.contains(&120) && !m.open.contains(&4));
        m.clear();
        assert!(m.set.is_empty());
    }

    #[test]
    fn what_a_marked_line_says() {
        assert_eq!(mark_label(r#"2026-12-07T10:00:44.000000000Z {"time":"2026-12-07T10:00:44.120Z","level":"error","msg":"payment failed"}"#), "10:00:44.120 ERROR payment failed");
        assert_eq!(mark_label("Starting worker pool"), "Starting worker pool");
        assert!(mark_label(&"x".repeat(300)).chars().count() <= 91);
    }
}
