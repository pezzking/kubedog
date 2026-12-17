//! Addresses on screen: an address that can be opened is a link (a click opens the browser, as before), and every
//! address gets a small copy icon after it. One widget, so the icon looks and acts the same everywhere.
//! Copying is local: nothing is asked of the address, and only addresses Kubedog already shows are copied.

use super::*;

/// How long "Copied" is said, in seconds.
const COPIED_FOR: f64 = 1.6;

/// How an address is drawn.
#[derive(Clone, Copy)]
pub(super) struct Style {
    pub size: f32,
    pub mono: bool,
    /// The text when it opens in the browser.
    pub link: Color32,
    /// The text when it doesn't.
    pub plain: Color32,
}

impl Style {
    pub fn new(size: f32) -> Style {
        Style { size, mono: false, link: PRIMARY_TEXT(), plain: TEXT_DEFAULT() }
    }
    pub fn mono(mut self) -> Style {
        self.mono = true;
        self
    }
    pub fn plain(mut self, c: Color32) -> Style {
        self.plain = c;
        self
    }
    fn font(&self) -> FontId {
        if self.mono {
            FontId::monospace(z(self.size))
        } else {
            FontId::proportional(z(self.size))
        }
    }
}

/// A web address is one that starts with http or https; nothing else is ever opened.
pub(super) fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// Text cut with an ellipsis to fit a width.
fn cut(ui: &Ui, text: &str, font: &FontId, width: f32) -> String {
    let w = |t: &str| ui.painter().layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x;
    if w(text) <= width {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut n = chars.len();
    while n > 1 {
        n -= 1;
        let t: String = chars[..n].iter().collect::<String>() + "...";
        if w(&t) <= width {
            return t;
        }
    }
    "...".into()
}

/// The icon: two sheets, one over the other (a check mark for a moment after a click). Drawn, not a glyph:
/// the fonts may not have one.
fn paint(p: &egui::Painter, c: egui::Pos2, side: f32, col: Color32, copied: bool) {
    let o = c - egui::vec2(side, side) / 2.0;
    let at = |x: f32, y: f32| o + egui::vec2(x * side, y * side);
    let s = Stroke::new((side / 10.0).max(1.1), col);
    if copied {
        p.add(egui::Shape::line(vec![at(0.1, 0.55), at(0.4, 0.85), at(0.92, 0.18)], Stroke::new(s.width * 1.2, col)));
        return;
    }
    // The sheet behind shows only its top and left, and a corner of its bottom and right.
    p.add(egui::Shape::line(vec![at(0.30, 0.70), at(0.0, 0.70), at(0.0, 0.0), at(0.70, 0.0), at(0.70, 0.30)], s));
    p.rect_stroke(egui::Rect::from_min_max(at(0.30, 0.30), at(1.0, 1.0)), CornerRadius::same((side * 0.14) as u8), s, egui::StrokeKind::Inside);
}

/// The icon the size of text of `size`, and its width with the room around it.
fn icon_side(size: f32) -> f32 {
    z(size) * 0.86
}

/// The width an icon takes after text of `size` (for lines that draw their own text).
pub(super) fn icon_width(size: f32) -> f32 {
    icon_room(size)
}

fn icon_room(size: f32) -> f32 {
    icon_side(size) + u(6.0)
}

/// The copy icon centred on `c`, for painted lines (nothing is allocated). `id` must be one of its own; `more` goes
/// under "Copy" in the tip (what is copied, when that isn't plain from the line).
pub(super) fn copy_icon_at(ui: &mut Ui, id: egui::Id, c: egui::Pos2, size: f32, copy: &str, more: &str) -> egui::Response {
    let side = icon_side(size);
    let hit = egui::Rect::from_center_size(c, egui::vec2(icon_room(size), side + u(6.0)));
    let resp = ui.interact(hit, id, Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand);
    let now = ui.input(|i| i.time);
    if resp.clicked() {
        ui.ctx().copy_text(copy.to_string());
        ui.data_mut(|d| d.insert_temp(id, now));
    }
    let copied = ui.data(|d| d.get_temp::<f64>(id)).filter(|t| now - t < COPIED_FOR);
    if let Some(t) = copied {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64((COPIED_FOR - (now - t)).max(0.05) + 0.05));
    }
    if resp.hovered() {
        ui.painter().rect_filled(hit, CornerRadius::same(4), BG_HOVER());
    }
    let col = if copied.is_some() { SUCCESS() } else if resp.hovered() { TEXT_DEFAULT() } else { TEXT_MUTED() };
    paint(ui.painter(), c, side, col, copied.is_some());
    let tip = if copied.is_some() { "Copied".to_string() } else if more.is_empty() { "Copy".to_string() } else { format!("Copy\n{more}") };
    resp.on_hover_text(tip)
}

/// Painted text from `left` (centred on `y`) with the copy icon right after it, the two within `max` wide: a long
/// text is cut, the icon stays. True on a click of the icon.
#[allow(clippy::too_many_arguments)]
pub(super) fn text_icon_at(ui: &mut Ui, id: egui::Id, left: f32, y: f32, text: &str, size: f32, col: Color32, max: f32, copy: &str, more: &str) -> bool {
    let font = FontId::proportional(z(size));
    let (gap, room) = (u(3.0), icon_room(size));
    let g = ui.painter().layout_no_wrap(cut(ui, text, &font, (max - room - gap).max(u(24.0))), font, col);
    let w = g.size().x;
    ui.painter().galley(egui::pos2(left, y - g.size().y / 2.0), g, col);
    copy_icon_at(ui, id, egui::pos2(left + w + gap + room / 2.0, y), size, copy, more).clicked()
}

/// The copy icon in a line of widgets, after the last one. True on the click.
pub(super) fn copy_icon(ui: &mut Ui, size: f32, copy: &str, more: &str) -> bool {
    let (r, resp) = ui.allocate_exact_size(egui::vec2(icon_room(size), icon_side(size) + u(6.0)), Sense::hover());
    copy_icon_at(ui, resp.id.with("copy"), r.center(), size, copy, more).clicked()
}

/// An address to show: its text, what is copied, and where a click on the text goes.
pub(super) struct Addr<'a> {
    pub shown: &'a str,
    /// What the icon copies.
    pub copy: &'a str,
    /// The address a click on the text opens in the browser; None for text.
    pub open: Option<&'a str>,
    /// What the icon's tip adds to "Copy".
    pub more: &'a str,
    /// What the text's tip says (why it isn't a link, what else there is).
    pub why: &'a str,
}

impl<'a> Addr<'a> {
    pub fn new(shown: &'a str, copy: &'a str) -> Addr<'a> {
        Addr { shown, copy, open: None, more: "", why: "" }
    }
    /// Opens in the browser on a click (only a web address does).
    pub fn open(mut self, url: Option<&'a str>) -> Addr<'a> {
        self.open = url.filter(|u| is_web(u));
        self
    }
    pub fn more(mut self, t: &'a str) -> Addr<'a> {
        self.more = t;
        self
    }
    pub fn why(mut self, t: &'a str) -> Addr<'a> {
        self.why = t;
        self
    }
}

/// What a click on an address did.
pub(super) struct Out {
    pub opened: bool,
    pub copied: bool,
}

impl Out {
    /// Something was clicked (a row that also takes clicks leaves this one alone).
    pub fn any(&self) -> bool {
        self.opened || self.copied
    }
}

/// An address in a line: its text (a link when it opens), then the copy icon. A long text is cut with the whole in
/// the tip, and the icon stays: it is never pushed out of the room the line has.
pub(super) fn show(ui: &mut Ui, a: &Addr, st: Style) -> Out {
    let font = st.font();
    let col = if a.open.is_some() { st.link } else { st.plain };
    let gap = u(3.0);
    let room = icon_room(st.size);
    let width = (ui.available_width() - room - gap).max(u(24.0));
    let text = cut(ui, a.shown, &font, width);
    let g = ui.painter().layout_no_wrap(text.clone(), font, col);
    let h = g.size().y.max(icon_side(st.size) + u(6.0));
    let (r, resp) = ui.allocate_exact_size(egui::vec2(g.size().x + gap + room, h), Sense::hover());
    let tr = egui::Rect::from_min_size(egui::pos2(r.left(), r.center().y - g.size().y / 2.0), g.size());
    let t = ui.interact(tr, resp.id.with("text"), if a.open.is_some() { Sense::click() } else { Sense::hover() });
    let mut opened = false;
    let mut tip = vec![];
    if let Some(url) = a.open {
        tip.push(format!("Opens {url} in the browser"));
    }
    if text != a.shown {
        tip.push(a.shown.to_string());
    }
    if !a.why.is_empty() {
        tip.push(a.why.to_string());
    }
    let mut t = if a.open.is_some() { t.on_hover_cursor(egui::CursorIcon::PointingHand) } else { t };
    if t.hovered() && a.open.is_some() {
        ui.painter().hline(tr.x_range(), tr.bottom() - 1.0, Stroke::new(1.0, col));
    }
    if !tip.is_empty() {
        t = t.on_hover_text(tip.join("\n\n"));
    }
    // Nothing is asked of the address before this click.
    if let (true, Some(url)) = (t.clicked(), a.open) {
        ui.ctx().open_url(egui::OpenUrl::new_tab(url));
        opened = true;
    }
    ui.painter().galley(tr.min, g, col);
    let c = egui::pos2(r.right() - room / 2.0, r.center().y);
    let copied = copy_icon_at(ui, resp.id.with("copy"), c, st.size, a.copy, a.more).clicked();
    Out { opened, copied }
}

/// An address that is its own text, to open and to copy: `plain` is false for what can't be opened as it stands (a
/// wildcard, a pattern, TLS passed through, a TCP route), which is then text with the icon alone.
pub(super) fn address(ui: &mut Ui, shown: &str, url: &str, plain: bool, st: Style) -> Out {
    show(ui, &Addr::new(shown, url).open(plain.then_some(url)), st)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_addresses_open() {
        assert!(is_web("https://shop.example.com/x"));
        assert!(is_web("http://localhost:8080"));
        assert!(!is_web("git@git.example.com:shop/web.git"));
        assert!(!is_web("javascript:alert(1)"));
        assert!(!is_web("shop.example.com"));
        // Only a web address is kept as the one to open.
        assert_eq!(Addr::new("a", "b").open(Some("https://shop.example.com")).open, Some("https://shop.example.com"));
        assert_eq!(Addr::new("a", "b").open(Some("web.shop.svc:80")).open, None);
        assert_eq!(Addr::new("a", "b").open(None).open, None);
    }
}
