//! The last filters typed in the Filter box at the top: kept on this computer, offered under the box, each with a small x.

use super::*;

/// How many are kept.
pub(super) const KEPT: usize = 10;

/// Puts a filter that was used at the front. Returns whether the list changed.
pub(super) fn remember(list: &mut Vec<String>, text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || list.first().map(String::as_str) == Some(t) {
        return false;
    }
    list.retain(|x| x != t);
    list.insert(0, t.to_string());
    list.truncate(KEPT);
    true
}

/// Takes one out. Returns whether it was there.
pub(super) fn forget(list: &mut Vec<String>, text: &str) -> bool {
    let n = list.len();
    list.retain(|x| x != text);
    list.len() != n
}

/// The ones to offer for what's typed: all when nothing is typed, otherwise those that hold it, never the very same.
pub(super) fn offered<'a>(list: &'a [String], typed: &str) -> Vec<&'a str> {
    let t = typed.trim().to_lowercase();
    list.iter().map(String::as_str).filter(|x| t.is_empty() || (x.to_lowercase().contains(&t) && x.to_lowercase() != t)).take(KEPT).collect()
}

/// What was read from the settings: text only, no empty or double ones, at most ten.
pub(super) fn cleaned(list: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for x in list {
        let t = x.trim();
        if !t.is_empty() && !out.iter().any(|o| o == t) {
            out.push(t.to_string());
        }
    }
    out.truncate(KEPT);
    out
}

impl KubedogApp {
    /// Under the Filter box: the last filters, while the box is in use. A click takes one, its x forgets it. Not
    /// while keys and values for chips are offered there (`offering`).
    pub(super) fn filter_history(&mut self, ui: &mut Ui, r: &egui::Response, offering: bool) {
        let open_id = r.id.with("history-open");
        let rect_id = r.id.with("history-rect");
        let mut open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
        let last: Option<egui::Rect> = ui.data(|d| d.get_temp(rect_id));
        let mouse = ui.input(|i| i.pointer.interact_pos());
        let in_list = open && mouse.zip(last).is_some_and(|(m, l)| l.contains(m));
        let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
        // A filter counts as used when the person leaves the box with it (Enter, or a click somewhere else).
        if r.lost_focus() && !in_list && remember(&mut self.prefs.filters, &self.search) {
            self.save();
        }
        // Every click in the box, and every time it gets the keyboard, shows all of them, whatever is in the box;
        // typing then narrows the list.
        let all_id = r.id.with("history-all");
        let mut all = ui.data(|d| d.get_temp::<bool>(all_id)).unwrap_or(false);
        if r.gained_focus() || r.clicked() {
            open = true;
            all = true;
        }
        if r.changed() {
            open = true;
            all = false;
        }
        if enter || ui.input(|i| i.key_pressed(Key::Escape)) {
            open = false;
        }
        // A click outside the box and the list closes it.
        if open && ui.input(|i| i.pointer.any_pressed()) && !in_list && !mouse.is_some_and(|m| r.rect.contains(m)) {
            open = false;
        }
        let list: Vec<String> = offered(&self.prefs.filters, if all { "" } else { &self.search }).into_iter().map(String::from).collect();
        let mut rect = None;
        if open && !list.is_empty() && !offering {
            let (mut take, mut drop): (Option<String>, Option<String>) = (None, None);
            let w = r.rect.width();
            let area = egui::Area::new(r.id.with("history")).order(egui::Order::Foreground).fixed_pos(r.rect.left_bottom() + egui::vec2(0.0, 3.0)).show(ui.ctx(), |ui| {
                Frame::new().fill(BG_CARD()).stroke(Stroke::new(1.0, BORDER_DEFAULT())).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(4)).show(ui, |ui| {
                    ui.set_width(w - 8.0);
                    ui.label(RichText::new("Last filters").size(z(11.5)).color(TEXT_PLACEHOLDER()));
                    for t in &list {
                        let (row, resp) = ui.allocate_exact_size(egui::vec2(w - 8.0, u(24.0)), Sense::click());
                        let side = u(22.0);
                        let spot = egui::Rect::from_min_max(egui::pos2(row.right() - side, row.top()), row.max);
                        let x = ui.interact(spot, resp.id.with("forget"), Sense::click()).on_hover_text("Forget this filter");
                        let p = ui.painter();
                        if resp.hovered() || x.hovered() {
                            p.rect_filled(row, CornerRadius::same(4), BG_HOVER());
                        }
                        let text_clip = egui::Rect::from_min_max(row.min, egui::pos2(spot.left() - 2.0, row.bottom()));
                        p.with_clip_rect(text_clip).text(row.left_center() + egui::vec2(6.0, 0.0), egui::Align2::LEFT_CENTER, t, FontId::proportional(z(13.5)), TEXT_DEFAULT());
                        let (c, d) = (spot.center(), u(3.2));
                        if x.hovered() {
                            p.circle_filled(c, u(8.0), BG_SELECTED());
                        }
                        let s = Stroke::new(1.4, if x.hovered() { TEXT_DEFAULT() } else { TEXT_SUBTLE() });
                        p.line_segment([c + egui::vec2(-d, -d), c + egui::vec2(d, d)], s);
                        p.line_segment([c + egui::vec2(-d, d), c + egui::vec2(d, -d)], s);
                        if x.clicked() {
                            drop = Some(t.clone());
                        } else if resp.clicked() {
                            take = Some(t.clone());
                        }
                        // The whole of a long one is in its tip.
                        resp.on_hover_text(t);
                    }
                });
            });
            rect = Some(area.response.rect);
            if let Some(t) = drop {
                if forget(&mut self.prefs.filters, &t) {
                    self.save();
                }
                // Stay in the box, so the list stays open for the next one.
                r.request_focus();
            }
            if let Some(t) = take {
                self.search = t;
                if remember(&mut self.prefs.filters, &self.search) {
                    self.save();
                }
                open = false;
            }
        }
        ui.data_mut(|d| {
            d.insert_temp(open_id, open);
            d.insert_temp(all_id, all);
            match rect {
                Some(x) => {
                    d.insert_temp(rect_id, x);
                }
                None => d.remove::<egui::Rect>(rect_id),
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(l: &[&str]) -> Vec<String> {
        l.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn the_last_ten_filters() {
        let mut l = vec![];
        // Nothing typed is nothing to keep; spaces around are dropped.
        assert!(!remember(&mut l, "") && !remember(&mut l, "   "));
        assert!(remember(&mut l, " web ") && l == s(&["web"]));
        // The same again changes nothing; an older one moves to the front without doubling.
        assert!(!remember(&mut l, "web"));
        assert!(remember(&mut l, "db") && remember(&mut l, "web") && l == s(&["web", "db"]));
        // The eleventh pushes the oldest out.
        for i in 0..KEPT {
            remember(&mut l, &format!("f{i}"));
        }
        assert_eq!(l.len(), KEPT);
        assert!(l[0] == "f9" && !l.contains(&"web".to_string()) && !l.contains(&"db".to_string()));
        // Forgetting one, and one that isn't there.
        assert!(forget(&mut l, "f3") && !forget(&mut l, "f3") && l.len() == KEPT - 1);
    }

    #[test]
    fn which_are_offered() {
        let l = s(&["web-1", "Cart", "db", "web"]);
        assert_eq!(offered(&l, ""), vec!["web-1", "Cart", "db", "web"]);
        // Those that hold what's typed, whatever the capitals, but not the very same.
        assert_eq!(offered(&l, "WEB"), vec!["web-1"]);
        assert_eq!(offered(&l, "car"), vec!["Cart"]);
        assert!(offered(&l, "nothing").is_empty());
    }

    #[test]
    fn read_from_the_settings() {
        let many: Vec<String> = (0..15).map(|i| format!("f{i}")).collect();
        assert_eq!(cleaned(many).len(), KEPT);
        assert_eq!(cleaned(s(&["a", " a ", "", "b"])), s(&["a", "b"]));
    }
}
