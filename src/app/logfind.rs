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

/// Counts use the cached level totals, so the toolbar never scans the log.
fn lines_said(all: usize, excluded: usize, with: Option<(Option<usize>, usize)>) -> String {
    match with {
        Some((Some(at), w)) => format!("Match {at} of {w} · {all} lines"),
        Some((None, 1)) => format!("1 match · {all} lines"),
        Some((None, w)) => format!("{w} matches · {all} lines"),
        None if excluded > 0 => format!("{} of {all} lines", all.saturating_sub(excluded)),
        None if all == 1 => "1 line".into(),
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

pub(super) fn no_matches(ui: &mut Ui, prefs: &mut LogPrefs) {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("No lines match the current filters.").color(TEXT_MUTED()));
        if button(ui, "Reset log filters", false, false) {
            prefs.hidden_levels.clear();
            prefs.filter.clear();
        }
    });
}

fn warning_filter() -> HashSet<Level> {
    Level::ALL.into_iter().filter(|l| !matches!(l, Level::Fatal | Level::Error | Level::Warn)).collect()
}

/// The same choices apply to one log, split logs and the merged timeline.
pub(super) fn level_filters(ui: &mut Ui, hidden: &mut HashSet<Level>, counts: Option<&HashMap<Level, usize>>) {
    ui.label(RichText::new("Levels").size(z(12.0)).color(TEXT_SUBTLE()));
    for lv in Level::ALL {
        let n = counts.and_then(|m| m.get(&lv)).copied().unwrap_or(0);
        let on = !hidden.contains(&lv);
        let color = if !on { TEXT_PLACEHOLDER() } else if n == 0 { TEXT_SUBTLE() } else { level_color(lv) };
        let text = RichText::new(format!("{} {n}", lv.label())).size(z(11.5)).color(color);
        let b = egui::Button::new(text)
            .fill(if on { BG_MUTED() } else { Color32::TRANSPARENT }).stroke(Stroke::new(1.0, BORDER_SUBTLE()));
        if ui.add(b).on_hover_text(if on { "Click to hide this level. Shift-click to show only this level." } else { "Click to show this level. Shift-click to show only this level." }).clicked() {
            if ui.input(|i| i.modifiers.shift) {
                *hidden = Level::ALL.into_iter().filter(|other| *other != lv).collect();
            } else if !hidden.remove(&lv) {
                hidden.insert(lv);
            }
        }
    }
    ui.separator();
    if ui.selectable_label(hidden.is_empty(), "All").on_hover_text("Show every level and keep the text filter").clicked() {
        hidden.clear();
    }
    let warnings = hidden.len() == Level::ALL.len() - 3 && [Level::Warn, Level::Error, Level::Fatal].iter().all(|l| !hidden.contains(l));
    if ui.selectable_label(warnings, "Warnings+").on_hover_text("Show only Warning, Error and Fatal lines").clicked() {
        *hidden = warning_filter();
    }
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

    pub(super) fn log_stream_controls(&mut self, ui: &mut Ui, running: usize, split: bool) -> bool {
        let prefs = &mut self.log_prefs;
        let mut restart = ui.add_enabled_ui(!prefs.previous, |ui| ui.checkbox(&mut prefs.follow, "Follow"))
            .inner.on_disabled_hover_text("Previous logs are fixed. Turn off Previous to follow new lines.").changed();
        restart |= ui.checkbox(&mut prefs.previous, "Previous").on_hover_text("Show logs from the previous container instance").changed();
        if running > 0 && prefs.follow && !prefs.previous && self.screenshot.is_none() {
            let label = if split { format!("● {running} live") } else { "● live".into() };
            ui.label(RichText::new(label).color(SUCCESS()).size(z(12.0)));
        }
        restart
    }

    pub(super) fn log_display_menu(&mut self, ui: &mut Ui, source: Option<&str>, split: bool, restart: &mut bool) -> bool {
        let mut resized = false;
        ui.menu_button("Display ▾", |ui| {
            if ui.checkbox(&mut self.log_prefs.timestamps, "Timestamps (UTC)").changed() && !split {
                // Split streams already include timestamps for merging.
                *restart = true;
            }
            if let Some(label) = source {
                ui.checkbox(&mut self.log_prefs.source, label).on_hover_text("Include the source in displayed, searched and copied lines.");
            }
            ui.checkbox(&mut self.log_prefs.fields, "Fields").on_hover_text(logfields::FIELDS_TIP);
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Text size");
                resized = text_size_buttons(ui, &mut self.prefs.log_size, LOG_SIZES, false);
            });
        });
        resized
    }

    /// The logs' filter box with its "Highlight only" switch, how many lines there are and have the text, and the
    /// buttons to the previous and the next of them (one for the pod's page and the pods side by side).
    pub(super) fn log_filter_box(&mut self, ui: &mut Ui, hint: &str, width: f32, all: usize, excluded: usize) {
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
        ui.label(RichText::new(lines_said(all, excluded, looking.then_some(self.log_find.said))).color(TEXT_SUBTLE()).size(z(12.0)));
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
    fn warnings_include_errors_and_fatal_lines() {
        let hidden = warning_filter();
        let shown: Vec<_> = Level::ALL.into_iter().filter(|lv| !hidden.contains(lv)).collect();
        assert_eq!(shown, [Level::Fatal, Level::Error, Level::Warn]);
    }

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
        assert_eq!(lines_said(340, 328, None), "12 of 340 lines");
        assert_eq!(lines_said(340, 0, Some((None, 1))), "1 match · 340 lines");
        assert_eq!(lines_said(340, 0, None), "340 lines");
        assert_eq!(lines_said(340, 0, Some((None, 12))), "12 matches · 340 lines");
        assert_eq!(lines_said(340, 0, Some((Some(3), 12))), "Match 3 of 12 · 340 lines");
    }
}
