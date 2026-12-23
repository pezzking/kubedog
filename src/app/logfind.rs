//! The logs' filter box: the text looked for, "Highlight only", and going to the next and the previous line that
//! has the text (on a pod's Logs tab, and on the logs of pods side by side and merged).

use super::*;

/// A line of a log: (which pod of the ones side by side, which of its lines).
pub(super) type Key = (u8, u32);

/// What the page keeps between frames (owned by this file).
#[derive(Default)]
pub(super) struct LogFind {
    /// Asked for by a click or Enter: to the next (true) or the previous one.
    want: Option<bool>,
    /// The line gone to.
    pub at: Option<Key>,
    /// (which one that is, counted from 1; how many lines have the text), as last drawn.
    said: (Option<usize>, usize),
    /// Which lines `at` counts in: another log, or old lines dropped, and it's forgotten.
    stamp: u64,
}

/// Which of `m` comes after (or before) `cur`, going round at the ends. Without a place to start from: the first
/// one going on, the last one going back (a log is read from its end).
pub(super) fn step<T: PartialEq>(m: &[T], cur: Option<&T>, on: bool) -> Option<usize> {
    if m.is_empty() {
        return None;
    }
    let n = m.len();
    Some(match (cur.and_then(|c| m.iter().position(|x| x == c)), on) {
        (Some(p), true) => (p + 1) % n,
        (Some(p), false) => (p + n - 1) % n,
        (None, true) => 0,
        (None, false) => n - 1,
    })
}

/// "340 lines", with a text looked for "340 lines, 12 with it", and after going to one "…, 3 of 12 with it".
pub(super) fn lines_said(all: usize, with: Option<(Option<usize>, usize)>) -> String {
    match with {
        Some((Some(at), w)) => format!("{all} lines, {at} of {w} with it"),
        Some((None, w)) => format!("{all} lines, {w} with it"),
        None => format!("{all} lines"),
    }
}

impl LogFind {
    /// With the lines that have the text, in the order they're shown (the row of each, and which line it is):
    /// goes where it was asked to. Gives the row to scroll to, when it went somewhere now. `stamp` changes when
    /// the lines aren't the same ones any more.
    pub(super) fn turn(&mut self, rows: &[(usize, Key)], stamp: u64) -> Option<usize> {
        if stamp != self.stamp {
            self.stamp = stamp;
            self.at = None;
        }
        let mut to = None;
        if let Some(on) = self.want.take() {
            let keys: Vec<Key> = rows.iter().map(|r| r.1).collect();
            if let Some(i) = step(&keys, self.at.as_ref(), on) {
                self.at = Some(keys[i]);
                to = Some(rows[i].0);
            }
        }
        let pos = self.at.and_then(|a| rows.iter().position(|r| r.1 == a));
        if pos.is_none() {
            self.at = None;
        }
        self.said = (pos.map(|p| p + 1), rows.len());
        to
    }

    /// Asks to go to the next one (or the one before).
    pub(super) fn ask(&mut self, on: bool) {
        self.want = Some(on);
    }

    /// Nothing is looked for.
    pub(super) fn none(&mut self) {
        *self = LogFind::default();
    }
}

/// A line of a log, with a ground behind it when it's the one gone to.
pub(super) fn log_row(ui: &mut Ui, label: egui::Label, current: bool) -> egui::Response {
    let ground = ui.painter().add(egui::Shape::Noop);
    let r = ui.add(label);
    if current {
        ui.painter().set(ground, egui::Shape::rect_filled(r.rect.expand2(egui::vec2(u(3.0), 1.0)), CornerRadius::same(3), BG_SELECTED()));
    }
    r
}

impl KubedogApp {
    /// The text looked for in the logs, in small letters: marked in every line that's shown.
    pub(super) fn log_mark(&self) -> String {
        self.log_prefs.filter.to_lowercase()
    }

    /// The text that hides the lines without it: the same, or nothing with "Highlight only".
    pub(super) fn log_hide(&self) -> String {
        if self.log_prefs.keep_all { String::new() } else { self.log_mark() }
    }

    /// The logs' filter box with its "Highlight only" switch, how many lines there are and have the text, and the
    /// buttons to the previous and the next of them (one for the pod's page and the pods side by side).
    pub(super) fn log_filter_box(&mut self, ui: &mut Ui, hint: &str, width: f32, all: usize) {
        let hint = if self.log_prefs.keep_all { "Highlight in lines…" } else { hint };
        let before = self.log_prefs.filter.clone();
        let r = filter_box(ui, &mut self.log_prefs.filter, hint, width).on_hover_text("Enter goes to the next line with this text, Shift+Enter to the one before");
        if self.log_prefs.filter != before {
            self.log_find.at = None;
        }
        let looking = !self.log_prefs.filter.is_empty();
        if looking && r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            self.log_find.want = Some(!ui.input(|i| i.modifiers.shift));
            r.request_focus();
        }
        if ui.checkbox(&mut self.log_prefs.keep_all, "Highlight only").on_hover_text("Show every line and only mark the text, instead of hiding the lines without it").changed() {
            self.prefs.log_highlight = self.log_prefs.keep_all;
            self.save();
        }
        if !looking {
            self.log_find.none();
        }
        ui.label(RichText::new(lines_said(all, looking.then_some(self.log_find.said))).color(TEXT_PLACEHOLDER()).size(z(12.0)));
        if looking {
            ui.add_enabled_ui(self.log_find.said.1 > 0, |ui| {
                if ui.add(egui::Button::new(RichText::new("↑").size(z(12.5)))).on_hover_text("The line with this text before (Shift+Enter)").clicked() {
                    self.log_find.want = Some(false);
                }
                if ui.add(egui::Button::new(RichText::new("↓").size(z(12.5)))).on_hover_text("The next line with this text (Enter)").clicked() {
                    self.log_find.want = Some(true);
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_the_next_and_the_one_before() {
        let m = [3, 8, 20];
        assert_eq!(step(&m, None, true), Some(0), "going on from nowhere: the first");
        assert_eq!(step(&m, None, false), Some(2), "going back from nowhere: the last, where a log is read");
        assert_eq!(step(&m, Some(&3), true), Some(1));
        assert_eq!(step(&m, Some(&20), true), Some(0), "round at the end");
        assert_eq!(step(&m, Some(&3), false), Some(2), "round at the start");
        assert_eq!(step(&m, Some(&5), true), Some(0), "the line it was on is gone: from the start again");
        assert_eq!(step::<i32>(&[], None, true), None);
    }

    #[test]
    fn going_through_the_lines() {
        let rows = [(4, (0, 10)), (9, (1, 2)), (30, (0, 44))];
        let mut f = LogFind::default();
        assert_eq!(f.turn(&rows, 0), None, "nothing asked: nowhere to go");
        assert_eq!(f.said, (None, 3));
        f.want = Some(false);
        assert_eq!(f.turn(&rows, 0), Some(30));
        assert_eq!((f.at, f.said), (Some((0, 44)), (Some(3), 3)));
        f.want = Some(true);
        assert_eq!(f.turn(&rows, 0), Some(4));
        // The line it was on isn't shown any more (a level was hidden): it's forgotten.
        assert_eq!(f.turn(&rows[1..], 0), None);
        assert_eq!((f.at, f.said), (None, (None, 2)));
        // Another log, or old lines dropped: the place is forgotten too.
        f.want = Some(true);
        f.turn(&rows, 0);
        assert!(f.at.is_some());
        f.turn(&rows, 2);
        assert_eq!(f.at, None);
    }

    #[test]
    fn what_the_count_says() {
        assert_eq!(lines_said(340, None), "340 lines");
        assert_eq!(lines_said(340, Some((None, 12))), "340 lines, 12 with it");
        assert_eq!(lines_said(340, Some((Some(3), 12))), "340 lines, 3 of 12 with it");
    }
}
