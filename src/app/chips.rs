//! The lists' Filter box with chips: a typed `namespace:shop status:crash node:node-1 label:app=web age:>1d
//! restarts:>3` becomes chips, each with an x, with keys and known values offered while typing. Plain words filter
//! as before. The chips are part of the filter's text, so they're kept (and linked across pages) as the filter is.

use super::*;

/// What a key looks at in a row.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Field {
    Namespace,
    Name,
    Cluster,
    /// The Labels column: `label:app=web`, `label:app`.
    Label(usize),
    /// Any other column of the list, by its place among the kind's columns.
    Col(usize),
}

/// One chip: `namespace:shop`, or `-namespace:kube-system` to leave those out.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Chip {
    pub key: String,
    pub val: String,
    pub not: bool,
}

impl Chip {
    /// As it's written in the filter's text.
    pub(super) fn text(&self) -> String {
        format!("{}{}:{}", if self.not { "-" } else { "" }, self.key, self.val)
    }
}

/// The keys a list knows: (its name, what it looks at).
pub(super) type Keys = Vec<(String, Field)>;

/// Columns that hold no text in the row (drawn from live numbers), so no key.
fn keyless(col: &str) -> bool {
    col.contains("Usage") || col == "Backends" || col == "Answer"
}

/// "Last Restart" -> "last-restart".
pub(super) fn slug(col: &str) -> String {
    col.to_lowercase().split(|c: char| !c.is_ascii_alphanumeric()).filter(|x| !x.is_empty()).collect::<Vec<_>>().join("-")
}

/// Written without dashes, capitals or underscores, for comparing.
fn plain(k: &str) -> String {
    k.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase()
}

/// The keys of a list with these columns.
pub(super) fn keys_for(cols: &[&str], namespaced: bool) -> Keys {
    let mut k: Keys = vec![];
    if namespaced {
        k.push(("namespace".into(), Field::Namespace));
    }
    k.push(("name".into(), Field::Name));
    for (i, c) in cols.iter().enumerate() {
        if keyless(c) {
            continue;
        }
        if *c == "Labels" {
            k.push(("label".into(), Field::Label(i)));
        } else {
            k.push((slug(c), Field::Col(i)));
        }
    }
    // Events say what they're about as "Pod/web-1": kind looks there.
    if !k.iter().any(|x| x.0 == "kind") {
        if let Some(i) = cols.iter().position(|c| *c == "Object") {
            k.push(("kind".into(), Field::Col(i)));
        }
    }
    k.push(("cluster".into(), Field::Cluster));
    k
}

/// The keys every list has, for pages that aren't lists of objects: what's written so is shown as chips there too.
pub(super) fn common_keys() -> Keys {
    let mut k = keys_for(Kind::Pods.all_columns().as_slice(), true);
    k.push(("kind".into(), Field::Col(usize::MAX)));
    k.push(("type".into(), Field::Col(usize::MAX)));
    k.push(("phase".into(), Field::Col(usize::MAX)));
    k
}

/// The key a typed name stands for (`ns` for namespace, `context` for cluster, `labels` for label).
pub(super) fn key_of<'a>(keys: &'a Keys, typed: &str) -> Option<&'a (String, Field)> {
    let t = match plain(typed).as_str() {
        "ns" => "namespace".to_string(),
        "context" | "ctx" => "cluster".to_string(),
        "labels" => "label".to_string(),
        x => x.to_string(),
    };
    keys.iter().find(|(k, _)| plain(k) == t)
}

/// A word of the filter: not a chip (None), a known key still without a value (Some(None)), or a chip.
fn token(word: &str, keys: &Keys) -> Option<Option<(Chip, Field)>> {
    let (not, rest) = match word.strip_prefix('-').or_else(|| word.strip_prefix('!')) {
        Some(r) => (true, r),
        None => (false, word),
    };
    let (k, v) = rest.split_once(':')?;
    // A key is letters (and dashes) only: "10.0.0.1:80", "nginx:1.25" and times stay plain words.
    if k.is_empty() || !k.chars().next().is_some_and(|c| c.is_ascii_alphabetic()) || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return None;
    }
    let (key, field) = key_of(keys, k)?;
    if v.is_empty() {
        return Some(None);
    }
    Some(Some((Chip { key: key.clone(), val: v.to_string(), not }, *field)))
}

/// The filter taken apart: its chips, and the plain words, looked for as before.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Query {
    pub chips: Vec<(Chip, Field)>,
    pub words: String,
}

/// Takes the filter's text apart. Without any key in it, the words are the text as typed (as before chips).
pub(super) fn parse(text: &str, keys: &Keys) -> Query {
    let mut q = Query::default();
    let mut rest: Vec<&str> = vec![];
    let mut any = false;
    for w in text.split_whitespace() {
        match token(w, keys) {
            Some(Some(c)) => {
                any = true;
                q.chips.push(c);
            }
            Some(None) => any = true,
            None => rest.push(w),
        }
    }
    q.words = if any { rest.join(" ") } else { text.to_string() };
    q
}

/// The plain words of a filter, in small letters: what pages other than lists of objects look for.
pub(super) fn words_of(text: &str) -> String {
    parse(text, &common_keys()).words.to_lowercase()
}

/// For the box: the chips written whole (followed by a space, or all of them when `all`), and what stays in the box.
pub(super) fn take_chips(text: &str, keys: &Keys, all: bool) -> (Vec<Chip>, String) {
    let words: Vec<&str> = text.split_whitespace().collect();
    // The last word is still being typed unless a space follows it.
    let open = !all && !text.ends_with(char::is_whitespace) && !words.is_empty();
    let mut chips = vec![];
    let mut rest: Vec<&str> = vec![];
    for (i, w) in words.iter().enumerate() {
        match token(w, keys) {
            Some(Some((c, _))) if !(open && i + 1 == words.len()) => chips.push(c),
            _ => rest.push(w),
        }
    }
    if chips.is_empty() {
        return (chips, text.to_string());
    }
    let mut t = rest.join(" ");
    if !t.is_empty() && text.ends_with(char::is_whitespace) && !open {
        t.push(' ');
    }
    (chips, t)
}

/// How many chips (of these widths) go in `room`, leaving `more` for a "+N" when not all of them do.
pub(super) fn fit_chips(widths: &[f32], room: f32, more: f32) -> usize {
    if widths.iter().sum::<f32>() <= room {
        return widths.len();
    }
    let mut used = more;
    widths.iter().take_while(|w| {
        used += **w;
        used <= room
    }).count()
}

/// The filter's text from its chips and what's in the box.
pub(super) fn compose(chips: &[Chip], text: &str) -> String {
    if chips.is_empty() {
        return text.to_string();
    }
    let mut out = chips.iter().map(Chip::text).collect::<Vec<_>>().join(" ");
    if !text.trim().is_empty() {
        out.push(' ');
        out.push_str(text.trim_start());
    }
    out
}

/// A number written in a chip, with a unit of time made seconds: "3", "1.5", "90s", "10m", "2h", "1d", "1w".
pub(super) fn number(v: &str) -> Option<f64> {
    let v = v.trim();
    let (n, mult) = match v.char_indices().last()? {
        (i, 's') => (&v[..i], 1.0),
        (i, 'm') => (&v[..i], 60.0),
        (i, 'h') => (&v[..i], 3600.0),
        (i, 'd') => (&v[..i], 86_400.0),
        (i, 'w') => (&v[..i], 7.0 * 86_400.0),
        _ => (v, 1.0),
    };
    n.parse::<f64>().ok().filter(|x| x.is_finite()).map(|x| x * mult)
}

/// `>3`, `<=1h`: the comparison and the number, when the value is one.
fn comparison(v: &str) -> Option<(&'static str, f64)> {
    for op in [">=", "<=", ">", "<", "="] {
        if let Some(r) = v.strip_prefix(op) {
            return number(r).map(|n| (op, n));
        }
    }
    None
}

/// Whether `text` is `pat` with `*` standing for any letters, whatever the capitals.
pub(super) fn glob(pat: &str, text: &str) -> bool {
    let (p, t) = (pat.to_lowercase(), text.to_lowercase());
    let parts: Vec<&str> = p.split('*').collect();
    if parts.len() == 1 {
        return p == t;
    }
    let mut at = 0;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        if i == 0 {
            if !t.starts_with(part) {
                return false;
            }
            at = part.len();
        } else if i + 1 == parts.len() {
            return t.len() >= at + part.len() && t.ends_with(part);
        } else {
            match t[at..].find(part) {
                Some(f) => at += f + part.len(),
                None => return false,
            }
        }
    }
    true
}

/// A value against a text: with `*` the whole text, `exact` the whole text, else anywhere in it.
fn text_ok(val: &str, text: &str, exact: bool) -> bool {
    if val.contains('*') {
        glob(val, text)
    } else if exact {
        val.eq_ignore_ascii_case(text)
    } else {
        text.to_lowercase().contains(&val.to_lowercase())
    }
}

/// `app=web` (or `app`, or `app=web*`) against a Labels cell ("app=web, tier=front").
fn label_ok(val: &str, cell: &str) -> bool {
    let (k, v) = match val.split_once('=') {
        Some((k, v)) => (k, Some(v)),
        None => (val, None),
    };
    cell.split(", ").filter_map(|kv| kv.split_once('=')).any(|(lk, lv)| text_ok(k, lk, true) && v.is_none_or(|v| text_ok(v, lv, true)))
}

/// One chip against one row (`ctx` is the cluster's name as shown).
fn chip_ok(c: &Chip, f: Field, r: &Row, ctx: &str) -> bool {
    match f {
        Field::Namespace => text_ok(&c.val, &r.ns, true),
        Field::Name => text_ok(&c.val, &r.name, false),
        Field::Cluster => text_ok(&c.val, ctx, false),
        Field::Label(i) => r.cells.get(i).is_some_and(|x| label_ok(&c.val, &x.text)),
        Field::Col(i) => {
            let Some(cell) = r.cells.get(i) else { return false };
            if let Some((op, n)) = comparison(&c.val) {
                let have = match &cell.sort {
                    SortKey::Num(x) => Some(*x),
                    SortKey::Text(_) => number(cell.text.split_whitespace().next().unwrap_or("")),
                };
                return have.is_some_and(|h| match op {
                    ">=" => h >= n,
                    "<=" => h <= n,
                    ">" => h > n,
                    "<" => h < n,
                    _ => (h - n).abs() < 1e-9,
                });
            }
            // A node is named in whole (node-1 isn't node-10).
            text_ok(&c.val, &cell.text, c.key == "node")
        }
    }
}

impl Query {
    /// Whether nothing is asked.
    pub(super) fn is_empty(&self) -> bool {
        self.chips.is_empty() && self.words.is_empty()
    }

    /// Whether a row passes: every key asked (one of its values, when a key is given more than once), none of the
    /// left-out ones, and the plain words somewhere in its name, namespace or cells, as before.
    pub(super) fn matches(&self, r: &Row, ctx: &str) -> bool {
        for (c, f) in self.chips.iter().filter(|c| c.0.not) {
            if chip_ok(c, *f, r, ctx) {
                return false;
            }
        }
        let mut keys: Vec<&str> = self.chips.iter().filter(|c| !c.0.not).map(|c| c.0.key.as_str()).collect();
        keys.dedup();
        for k in keys {
            if !self.chips.iter().filter(|c| !c.0.not && c.0.key == k).any(|(c, f)| chip_ok(c, *f, r, ctx)) {
                return false;
            }
        }
        let w = self.words.to_lowercase();
        w.is_empty() || r.name.to_lowercase().contains(&w) || r.ns.to_lowercase().contains(&w) || r.cells.iter().any(|x| x.text.to_lowercase().contains(&w))
    }
}

/// One thing offered under the box: what replaces the word being typed, and what's shown.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Offer {
    pub put: String,
    pub shown: String,
    pub note: String,
}

/// Whether a column holds times (ages) rather than counts.
fn timed(key: &str) -> bool {
    matches!(key, "age" | "duration" | "last-restart" | "last-schedule" | "last-seen" | "last-renew" | "interval")
}

/// What to offer for the word being typed (the box's last word): keys that start so, or for `key:` its known values
/// (`values` gives them with how many rows have each), the ones that start so first, then the most common.
pub(super) fn offers(typed: &str, keys: &Keys, values: impl Fn(Field) -> Vec<(String, usize)>) -> Vec<Offer> {
    const MOST: usize = 8;
    let (neg, word) = match typed.strip_prefix('-').or_else(|| typed.strip_prefix('!')) {
        Some(r) => ("-", r),
        None => ("", typed),
    };
    if word.is_empty() {
        return vec![];
    }
    let Some((k, v)) = word.split_once(':') else {
        // A key being typed: those that start so.
        let p = plain(word);
        if !word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
            return vec![];
        }
        let mut out: Vec<Offer> = keys.iter().filter(|(k, _)| plain(k).starts_with(&p) && plain(k) != p).map(|(k, _)| Offer { put: format!("{neg}{k}:"), shown: format!("{neg}{k}:"), note: String::new() }).collect();
        if p == "ns" {
            out.insert(0, Offer { put: format!("{neg}namespace:"), shown: format!("{neg}namespace:"), note: String::new() });
        }
        out.truncate(MOST);
        return out;
    };
    let Some((key, field)) = key_of(keys, k) else { return vec![] };
    let key = key.as_str();
    let field = *field;
    if matches!(field, Field::Col(_)) && (timed(key) || matches!(key, "restarts" | "count" | "secrets" | "replicas" | "succeeded" | "failures")) {
        let ex: &[(&str, &str)] = if timed(key) { &[("<1h", "less than an hour"), (">1d", "more than a day"), (">7d", "more than a week")] } else { &[(">0", "more than none"), (">3", "more than 3"), ("=0", "none")] };
        return ex.iter().filter(|(e, _)| e.starts_with(v)).map(|(e, n)| Offer { put: format!("{neg}{key}:{e}"), shown: format!("{neg}{key}:{e}"), note: n.to_string() }).collect();
    }
    let low = v.to_lowercase();
    let mut vals: Vec<(String, usize)> = values(field).into_iter().filter(|(x, _)| !x.is_empty() && x != "-" && !x.contains(char::is_whitespace)).filter(|(x, _)| x.to_lowercase().contains(&low) && x.to_lowercase() != low).collect();
    vals.sort_by(|a, b| (!a.0.to_lowercase().starts_with(&low)).cmp(&!b.0.to_lowercase().starts_with(&low)).then(b.1.cmp(&a.1)).then(a.0.cmp(&b.0)));
    vals.into_iter().take(MOST).map(|(x, n)| Offer { put: format!("{neg}{key}:{x}"), shown: format!("{neg}{key}:{x}"), note: face::many(n as i64, "row") }).collect()
}

/// The values of a field among rows, with how many rows have each. Labels give each `key=value`.
pub(super) fn values_of<'a>(rows: impl Iterator<Item = (&'a Row, String)>, f: Field) -> Vec<(String, usize)> {
    let mut m: HashMap<String, usize> = HashMap::new();
    for (r, ctx) in rows {
        match f {
            Field::Namespace => *m.entry(r.ns.clone()).or_default() += 1,
            Field::Name => *m.entry(r.name.clone()).or_default() += 1,
            Field::Cluster => *m.entry(ctx).or_default() += 1,
            Field::Label(i) => {
                for kv in r.cells.get(i).map(|c| c.text.as_str()).unwrap_or("").split(", ").filter(|x| x.contains('=')) {
                    *m.entry(kv.to_string()).or_default() += 1;
                }
            }
            Field::Col(i) => {
                if let Some(c) = r.cells.get(i) {
                    *m.entry(c.text.clone()).or_default() += 1;
                }
            }
        }
    }
    m.into_iter().collect()
}

/// The word being typed at the end of the box ("" after a space).
pub(super) fn last_word(text: &str) -> &str {
    if text.ends_with(char::is_whitespace) {
        return "";
    }
    text.rsplit(char::is_whitespace).next().unwrap_or("")
}

/// The box with the last word replaced by an offer (a whole chip is followed by a space, so it becomes a chip).
pub(super) fn put_offer(text: &str, put: &str) -> String {
    let keep = &text[..text.len() - last_word(text).len()];
    let end = if put.ends_with(':') { "" } else { " " };
    format!("{keep}{put}{end}")
}

/// What the box keeps between frames: its chips and words, and the filter's text they made (when the text is set
/// from elsewhere, a kept filter or a page, it's taken apart again).
#[derive(Default)]
pub(super) struct ChipBox {
    pub chips: Vec<Chip>,
    pub text: String,
    made: String,
    keys_of: String,
}

impl KubedogApp {
    /// The keys of the page shown: a list's own, or the common ones elsewhere (where chips don't filter); and whether
    /// chips filter here.
    pub(super) fn chip_keys(&self) -> (Keys, bool) {
        match (self.view, &self.selected) {
            (View::Resource(k), None) => (keys_for(&k.all_columns(), k.namespaced()), true),
            _ => (common_keys(), false),
        }
    }

    /// The filter's plain words in small letters, for pages that look for text (chips are for lists of objects).
    pub(super) fn search_words(&self) -> String {
        words_of(&self.search)
    }

    /// The values offered for a key: from the rows of the list shown, as read (before the filter).
    fn chip_values(&self, f: Field) -> Vec<(String, usize)> {
        let View::Resource(kind) = self.view else { return vec![] };
        let mut rows: Vec<(&Row, String)> = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            if let Some(l) = self.lists.get(&Self::list_key(c, kind)) {
                let label = ctx_label(c);
                rows.extend(l.rows.iter().filter(|r| !kind.namespaced() || self.ns_ok(&r.ns)).map(|r| (r, label.clone())));
            }
        }
        values_of(rows.into_iter(), f)
    }

    /// The Filter box at the top, with its chips in front of it and keys and values offered under it. Returns the
    /// box, and whether something is offered under it.
    pub(super) fn chip_filter(&mut self, ui: &mut Ui) -> (egui::Response, bool) {
        let (keys, applies) = self.chip_keys();
        let keys_id = keys.iter().map(|k| k.0.as_str()).collect::<Vec<_>>().join(",");
        let mut b = std::mem::take(&mut self.chip_box);
        if b.made != self.search || b.keys_of != keys_id {
            let (c, t) = take_chips(&self.search, &keys, false);
            b.chips = c;
            b.text = t;
            b.keys_of = keys_id;
        }
        // As many chips as there's room for in the top bar (the box, the count and the buttons on the right keep
        // theirs); the others behind a "+N", whose click puts them back in the box to be read and changed there.
        let widths: Vec<f32> = b.chips.iter().map(|c| ui.fonts_mut(|f| f.layout_no_wrap(truncate(&c.text(), 28), FontId::proportional(z(12.5)), TEXT_DEFAULT()).size().x) + u(36.0)).collect();
        let room = ui.available_width() - u(170.0) - u(300.0);
        let fit = fit_chips(&widths, room, u(44.0));
        let mut drop: Option<usize> = None;
        for (i, c) in b.chips.iter().enumerate().take(fit) {
            if chip_pill(ui, c, applies) {
                drop = Some(i);
            }
        }
        if fit < b.chips.len() {
            let hidden: Vec<String> = b.chips[fit..].iter().map(Chip::text).collect();
            let more = ui
                .add(egui::Button::new(RichText::new(format!("+{}", hidden.len())).size(z(12.5)).color(PRIMARY_TEXT())).fill(PRIMARY_TEXT().gamma_multiply(0.13)).corner_radius(CornerRadius::same(10)))
                .on_hover_text(format!("{}\n\nClick to put these in the box", hidden.join("\n")));
            if more.clicked() {
                let words = std::mem::take(&mut b.text);
                b.text = format!("{} {}", hidden.join(" "), words).trim_end().to_string();
                b.chips.truncate(fit);
            }
        }
        if let Some(i) = drop {
            b.chips.remove(i);
        }
        let width = if b.chips.is_empty() { 292.0 } else if fit < b.chips.len() { 170.0 } else { (room + u(170.0) - widths.iter().sum::<f32>()).clamp(170.0, 220.0) };
        // A small window: the box gives way, so the buttons on the right stay clear of it.
        let width = width.min((ui.available_width() - u(300.0)).max(110.0));
        let empty_before = b.text.is_empty();
        let hint = if b.chips.is_empty() { "Filter, or namespace: status: label:…" } else { "More…" };
        let r = filter_styled(ui, &mut b.text, hint, width, 6, None);
        // Backspace in an empty box takes the last chip back into it.
        if r.has_focus() && empty_before && !b.chips.is_empty() && ui.input(|i| i.key_pressed(Key::Backspace)) {
            if let Some(c) = b.chips.pop() {
                b.text = c.text();
            }
        }
        // A click on what's offered takes the keyboard from the box: that isn't leaving it.
        let spot_id = r.id.with("offers-rect");
        let spot: Option<egui::Rect> = ui.data(|d| d.get_temp(spot_id));
        let in_offers = spot.zip(ui.input(|i| i.pointer.interact_pos())).is_some_and(|(s, m)| s.contains(m));
        let enter = r.lost_focus() && !in_offers;
        if r.changed() || enter {
            let (c, t) = take_chips(&b.text, &keys, enter);
            if !c.is_empty() {
                b.chips.extend(c);
                b.text = t;
            }
        }
        // Keys and known values for the word being typed.
        let typed = last_word(&b.text).to_string();
        // In a picture (KUBEDOG_SHOT_FILTERFOCUS=1) as if the box had the keyboard.
        let shot = self.screenshot.is_some() && std::env::var("KUBEDOG_SHOT_FILTERFOCUS").is_ok();
        let offered = if (r.has_focus() || in_offers || shot) && applies { offers(&typed, &keys, |f| self.chip_values(f)) } else { vec![] };
        let (took, rect) = self.chip_offers(ui, &r, &offered);
        ui.data_mut(|d| match rect {
            Some(x) => {
                d.insert_temp(spot_id, x);
            }
            None => {
                d.remove::<egui::Rect>(spot_id);
            }
        });
        if let Some(put) = took {
            b.text = put_offer(&b.text, &put);
            let (c, t) = take_chips(&b.text, &keys, false);
            if !c.is_empty() {
                b.chips.extend(c);
                b.text = t;
            }
            r.request_focus();
            // The cursor at the end, to go on typing.
            if let Some(mut st) = egui::TextEdit::load_state(ui.ctx(), r.id) {
                let end = egui::text::CCursor::new(b.text.chars().count());
                st.cursor.set_char_range(Some(egui::text::CCursorRange::one(end)));
                st.store(ui.ctx(), r.id);
            }
        }
        b.made = compose(&b.chips, &b.text);
        self.search = b.made.clone();
        self.chip_box = b;
        (r, !offered.is_empty())
    }

    /// Under the box: what can be typed next. Returns the one clicked, and where the list is.
    fn chip_offers(&self, ui: &mut Ui, r: &egui::Response, list: &[Offer]) -> (Option<String>, Option<egui::Rect>) {
        if list.is_empty() {
            return (None, None);
        }
        let mut take = None;
        let w = r.rect.width().max(u(300.0));
        let area = egui::Area::new(r.id.with("offers")).order(egui::Order::Foreground).fixed_pos(r.rect.left_bottom() + egui::vec2(0.0, 3.0)).show(ui.ctx(), |ui| {
            Frame::new().fill(BG_CARD()).stroke(Stroke::new(1.0, BORDER_DEFAULT())).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(4)).show(ui, |ui| {
                ui.set_width(w - 8.0);
                ui.label(RichText::new("Filter by").size(z(11.5)).color(TEXT_PLACEHOLDER()));
                for o in list {
                    let (row, resp) = ui.allocate_exact_size(egui::vec2(w - 8.0, u(24.0)), Sense::click());
                    let p = ui.painter();
                    if resp.hovered() {
                        p.rect_filled(row, CornerRadius::same(4), BG_HOVER());
                    }
                    let note_w = if o.note.is_empty() { 0.0 } else { u(70.0) };
                    let clip = egui::Rect::from_min_max(row.min, egui::pos2(row.right() - note_w - 4.0, row.bottom()));
                    p.with_clip_rect(clip).text(row.left_center() + egui::vec2(6.0, 0.0), egui::Align2::LEFT_CENTER, &o.shown, FontId::proportional(z(13.5)), TEXT_DEFAULT());
                    if !o.note.is_empty() {
                        p.text(row.right_center() - egui::vec2(6.0, 0.0), egui::Align2::RIGHT_CENTER, &o.note, FontId::proportional(z(11.5)), TEXT_PLACEHOLDER());
                    }
                    if resp.on_hover_text(&o.shown).clicked() {
                        take = Some(o.put.clone());
                    }
                }
            });
        });
        (take, Some(area.response.rect))
    }
}

/// A chip in front of the Filter box: its key and value, and an x that takes it away (returns true then). Where
/// chips don't filter (pages that aren't lists of objects) it's faint, and its tip says so.
fn chip_pill(ui: &mut Ui, c: &Chip, applies: bool) -> bool {
    let col = if !applies {
        TEXT_PLACEHOLDER()
    } else if c.not {
        WARNING()
    } else {
        PRIMARY_TEXT()
    };
    let shown = truncate(&c.text(), 28);
    let tip = if !applies {
        format!("{}: filters lists of objects only; here the plain words filter", c.text())
    } else if c.not {
        format!("Leaves out {}: {}", c.key, c.val)
    } else {
        format!("Only {}: {}", c.key, c.val)
    };
    let mut gone = false;
    Frame::new().fill(col.gamma_multiply(0.13)).stroke(Stroke::new(1.0, col.gamma_multiply(0.45))).corner_radius(CornerRadius::same(10)).inner_margin(Margin { left: 8, right: 2, top: 1, bottom: 1 }).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        ui.label(RichText::new(shown).size(z(12.5)).color(col)).on_hover_text(tip);
        let (spot, x) = ui.allocate_exact_size(egui::vec2(u(18.0), u(18.0)), Sense::click());
        let x = x.on_hover_text("Take this away");
        let p = ui.painter();
        if x.hovered() {
            p.circle_filled(spot.center(), u(7.5), BG_HOVER());
        }
        let (m, d) = (spot.center(), u(3.0));
        let s = Stroke::new(1.4, if x.hovered() { TEXT_DEFAULT() } else { col });
        p.line_segment([m + egui::vec2(-d, -d), m + egui::vec2(d, d)], s);
        p.line_segment([m + egui::vec2(-d, d), m + egui::vec2(d, -d)], s);
        gone = x.clicked();
    });
    gone
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pods() -> Keys {
        keys_for(&Kind::Pods.all_columns(), true)
    }

    fn col(name: &str) -> usize {
        Kind::Pods.all_columns().iter().position(|c| *c == name).unwrap()
    }

    fn pod(ns: &str, name: &str, status: &str, node: &str, restarts: f64, age: f64, labels: &str) -> Row {
        let n = Kind::Pods.all_columns().len();
        let mut cells: Vec<Cell> = (0..n).map(|_| Cell { text: String::new(), sort: SortKey::Text(String::new()), tone: Tone::Normal }).collect();
        cells[col("Status")].text = status.into();
        cells[col("Node")].text = node.into();
        cells[col("Restarts")] = Cell { text: format!("{restarts}"), sort: SortKey::Num(restarts), tone: Tone::Normal };
        cells[col("Age")] = Cell { text: "x".into(), sort: SortKey::Num(age), tone: Tone::Normal };
        cells[col("Labels")].text = labels.into();
        Row { ns: ns.into(), name: name.into(), cells, req: [0.0; 4], workload: None }
    }

    #[test]
    fn the_keys_of_a_list() {
        let k = pods();
        let names: Vec<&str> = k.iter().map(|x| x.0.as_str()).collect();
        for want in ["namespace", "name", "status", "node", "restarts", "age", "label", "last-restart", "pod-ip", "cluster"] {
            assert!(names.contains(&want), "{want}");
        }
        // Columns drawn from live numbers have nothing to look at.
        assert!(!names.contains(&"cpu-usage"));
        // Not namespaced: no namespace key. Events: kind looks at the Object column.
        assert!(!keys_for(&Kind::Nodes.all_columns(), false).iter().any(|x| x.0 == "namespace"));
        assert!(keys_for(&Kind::Events.all_columns(), true).iter().any(|x| x.0 == "kind"));
        // Other ways to write a key.
        assert_eq!(key_of(&k, "ns").map(|x| x.0.as_str()), Some("namespace"));
        assert_eq!(key_of(&k, "Last_Restart").map(|x| x.0.as_str()), Some("last-restart"));
        assert_eq!(key_of(&k, "context").map(|x| x.0.as_str()), Some("cluster"));
        assert_eq!(key_of(&k, "colour"), None);
    }

    #[test]
    fn taking_the_text_apart() {
        let k = pods();
        let q = parse("namespace:shop web -status:running", &k);
        assert_eq!(q.chips.iter().map(|c| c.0.text()).collect::<Vec<_>>(), vec!["namespace:shop", "-status:running"]);
        assert_eq!(q.words, "web");
        // Without keys the text is kept as typed, spaces and all (as before chips).
        assert_eq!(parse("crash loop ", &k).words, "crash loop ");
        // Unknown keys, ports, images and times stay words.
        for w in ["nginx:1.25", "10.0.0.1:80", "12:30", "colour:red", "http://example.com"] {
            let q = parse(w, &k);
            assert!(q.chips.is_empty() && q.words == w, "{w}");
        }
        // A key still without a value filters nothing yet.
        let q = parse("status:", &k);
        assert!(q.is_empty());
        assert_eq!(words_of("namespace:shop Cart"), "cart");
    }

    #[test]
    fn chips_out_of_the_box() {
        let k = pods();
        // The word being typed stays until a space follows it.
        assert_eq!(take_chips("namespace:sh", &k, false), (vec![], "namespace:sh".to_string()));
        let (c, t) = take_chips("namespace:shop ", &k, false);
        assert_eq!((c.len(), t.as_str()), (1, ""));
        let (c, t) = take_chips("web namespace:shop status:cr", &k, false);
        assert_eq!(c.iter().map(Chip::text).collect::<Vec<_>>(), vec!["namespace:shop"]);
        assert_eq!(t, "web status:cr");
        // Enter, or leaving the box: all of them.
        let (c, t) = take_chips("web status:cr", &k, true);
        assert_eq!((c.len(), t.as_str()), (1, "web"));
        // Nothing to take: the text as it is.
        assert_eq!(take_chips("web ", &k, false), (vec![], "web ".to_string()));
        // And back to the filter's text.
        let chips = vec![Chip { key: "namespace".into(), val: "shop".into(), not: false }, Chip { key: "status".into(), val: "crash".into(), not: true }];
        assert_eq!(compose(&chips, "web"), "namespace:shop -status:crash web");
        assert_eq!(compose(&chips, ""), "namespace:shop -status:crash");
        assert_eq!(compose(&[], "web "), "web ");
        // What's composed reads back to the same chips.
        let (c2, t2) = take_chips(&compose(&chips, "web"), &k, true);
        assert_eq!((c2, t2.as_str()), (chips, "web"));
    }

    #[test]
    fn rows_against_chips() {
        let k = pods();
        let rows = [
            pod("shop", "web-1", "Running", "node-1", 0.0, 3.0 * 86_400.0, "app=web, tier=front"),
            pod("shop", "api-1", "CrashLoopBackOff", "node-10", 7.0, 2.0 * 3600.0, "app=api, tier=back"),
            pod("shop-staging", "web-2", "Running", "node-2", 1.0, 600.0, "app=web"),
            pod("kube-system", "coredns-1", "Running", "node-1", 0.0, 90.0 * 86_400.0, "-"),
        ];
        let names = |text: &str| -> Vec<String> {
            let q = parse(text, &k);
            rows.iter().filter(|r| q.matches(r, "shop-cluster")).map(|r| r.name.clone()).collect()
        };
        assert_eq!(names(""), vec!["web-1", "api-1", "web-2", "coredns-1"]);
        // A namespace and a node are named in whole; * stands for any letters.
        assert_eq!(names("namespace:shop"), vec!["web-1", "api-1"]);
        assert_eq!(names("ns:shop*"), vec!["web-1", "api-1", "web-2"]);
        assert_eq!(names("node:node-1"), vec!["web-1", "coredns-1"]);
        // Status: anywhere in it, whatever the capitals.
        assert_eq!(names("status:crash"), vec!["api-1"]);
        // Numbers and times.
        assert_eq!(names("restarts:>3"), vec!["api-1"]);
        assert_eq!(names("restarts:=0"), vec!["web-1", "coredns-1"]);
        assert_eq!(names("age:>1d"), vec!["web-1", "coredns-1"]);
        assert_eq!(names("age:<1h"), vec!["web-2"]);
        // Labels: a key and value, a key alone.
        assert_eq!(names("label:app=web"), vec!["web-1", "web-2"]);
        assert_eq!(names("label:tier"), vec!["web-1", "api-1"]);
        assert_eq!(names("label:app=w*"), vec!["web-1", "web-2"]);
        // Several of one key: either; different keys: both; - leaves out.
        assert_eq!(names("namespace:shop namespace:kube-system node:node-1"), vec!["web-1", "coredns-1"]);
        assert_eq!(names("-namespace:kube-system -status:crash"), vec!["web-1", "web-2"]);
        // Chips and words together.
        assert_eq!(names("label:app=web 2"), vec!["web-2"]);
        assert_eq!(names("cluster:shop"), vec!["web-1", "api-1", "web-2", "coredns-1"]);
        // A key still being typed changes nothing.
        assert_eq!(names("status:").len(), 4);
    }

    #[test]
    fn numbers_and_patterns() {
        assert_eq!(number("3"), Some(3.0));
        assert_eq!(number("1.5h"), Some(5400.0));
        assert_eq!(number("2d"), Some(172_800.0));
        assert_eq!(number("10m"), Some(600.0));
        assert_eq!(number("x"), None);
        assert_eq!(number(""), None);
        assert!(glob("web-*", "web-1") && glob("*-1", "web-1") && glob("w*-*1", "web-1") && glob("*", "x"));
        assert!(!glob("web-*", "api-1") && !glob("*-2", "web-1") && !glob("web", "web-1"));
        assert!(glob("WEB-*", "web-1"));
    }

    #[test]
    fn what_is_offered() {
        let k = pods();
        let vals = |f: Field| -> Vec<(String, usize)> {
            match f {
                Field::Namespace => vec![("shop".into(), 6), ("kube-system".into(), 2), ("reports".into(), 2)],
                Field::Col(i) if i == col("Status") => vec![("Running".into(), 8), ("CrashLoopBackOff".into(), 2)],
                Field::Label(_) => vec![("app=web".into(), 3), ("tier=front".into(), 3)],
                _ => vec![],
            }
        };
        let shown = |t: &str| offers(t, &k, vals).into_iter().map(|o| o.put).collect::<Vec<_>>();
        // Keys that start so.
        assert!(shown("na").contains(&"namespace:".to_string()) && shown("na").contains(&"name:".to_string()));
        assert_eq!(shown("ns")[0], "namespace:");
        assert!(shown("res").contains(&"restarts:".to_string()));
        // Values: the most common first, those that start so before those that hold it.
        assert_eq!(shown("namespace:"), vec!["namespace:shop", "namespace:kube-system", "namespace:reports"]);
        assert_eq!(shown("ns:s"), vec!["namespace:shop", "namespace:kube-system", "namespace:reports"]);
        assert_eq!(shown("ns:sh"), vec!["namespace:shop"]);
        assert_eq!(shown("-status:c"), vec!["-status:CrashLoopBackOff"]);
        assert_eq!(shown("label:a"), vec!["label:app=web"]);
        // Numbers and times get examples.
        assert_eq!(shown("restarts:"), vec!["restarts:>0", "restarts:>3", "restarts:=0"]);
        assert_eq!(shown("age:>"), vec!["age:>1d", "age:>7d"]);
        // Nothing for plain words, unknown keys, or nothing typed.
        assert!(shown("").is_empty() && shown("colour:").is_empty() && shown("web.1").is_empty());
    }

    #[test]
    fn chips_that_fit() {
        assert_eq!(fit_chips(&[100.0, 100.0], 200.0, 40.0), 2);
        assert_eq!(fit_chips(&[100.0, 100.0, 100.0], 250.0, 40.0), 2);
        assert_eq!(fit_chips(&[100.0, 100.0, 100.0], 120.0, 40.0), 0);
        assert_eq!(fit_chips(&[100.0], -10.0, 40.0), 0);
        assert_eq!(fit_chips(&[], 0.0, 40.0), 0);
    }

    #[test]
    fn the_word_being_typed() {
        assert_eq!(last_word("web ns:sh"), "ns:sh");
        assert_eq!(last_word("web "), "");
        assert_eq!(put_offer("web ns:sh", "namespace:shop"), "web namespace:shop ");
        assert_eq!(put_offer("web na", "namespace:"), "web namespace:");
        assert_eq!(put_offer("", "status:"), "status:");
    }

    #[test]
    fn values_among_rows() {
        let rows = [pod("shop", "a", "Running", "node-1", 0.0, 0.0, "app=web, tier=front"), pod("shop", "b", "Running", "node-2", 0.0, 0.0, "app=web")];
        let mut v = values_of(rows.iter().map(|r| (r, "c".to_string())), Field::Label(col("Labels")));
        v.sort();
        assert_eq!(v, vec![("app=web".to_string(), 2), ("tier=front".to_string(), 1)]);
        let v = values_of(rows.iter().map(|r| (r, "c".to_string())), Field::Namespace);
        assert_eq!(v, vec![("shop".to_string(), 2)]);
    }
}
