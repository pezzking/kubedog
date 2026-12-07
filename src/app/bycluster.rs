//! Lists over several open clusters: the strip above a list with how many rows each cluster has, each in its
//! colour, and a click to see one cluster alone (the same choice as "All of <cluster>" in the namespace box).

use super::*;

/// How a cluster's part of a list stands, for its chip in the strip.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Part {
    /// Shown, with this many rows (after the namespace choice and the filter).
    Rows(usize),
    /// Not read yet.
    Reading,
    /// The cluster refused the list to this account.
    Refused,
    /// Reading it failed for another reason.
    Failed,
    /// Left out: another cluster is picked alone.
    Hidden,
}

/// The words after a cluster's name in its chip ("5", "reading", "not allowed").
pub(super) fn part_words(p: Part) -> String {
    match p {
        Part::Rows(n) => n.to_string(),
        Part::Reading => "reading".into(),
        Part::Refused => "not allowed".into(),
        Part::Failed => "couldn't read".into(),
        Part::Hidden => "hidden".into(),
    }
}

/// Rows per open cluster, in the order the clusters are open; a cluster without rows has 0.
pub(super) fn per_cluster<'a>(active: &[String], rows: impl Iterator<Item = &'a str>) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = active.iter().map(|c| (c.clone(), 0)).collect();
    for r in rows {
        if let Some(x) = out.iter_mut().find(|x| x.0 == r) {
            x.1 += 1;
        }
    }
    out
}

/// A cluster's part, from what's known of its list. `shown`: not left out by a cluster picked alone; `read`:
/// a first answer came; `error`: the list's error, if any (a refusal or another).
pub(super) fn part_of(shown: bool, read: bool, error: Option<&str>, rows: usize) -> Part {
    match (shown, error, read) {
        (false, _, _) => Part::Hidden,
        (true, Some(e), _) if is_refusal(e) => Part::Refused,
        (true, Some(_), _) => Part::Failed,
        (true, None, false) if rows == 0 => Part::Reading,
        _ => Part::Rows(rows),
    }
}

/// What a click on a chip makes the cluster picked alone: `None` is all of them. The "All" chip (`None`) shows
/// all; a cluster's chip shows it alone, and a click on the one shown alone shows all again.
pub(super) fn pick_after(now: Option<&str>, clicked: Option<&str>) -> Option<String> {
    match clicked {
        Some(c) if now != Some(c) => Some(c.to_string()),
        _ => None,
    }
}

/// A cluster's colour as a short upright bar, the height of a line of text (as the rows' stripe looks).
pub(super) fn ctx_bar(ui: &mut Ui, ctx: &str, strength: f32) {
    let (r, _) = ui.allocate_exact_size(egui::vec2(u(4.0), z(13.0)), Sense::hover());
    ui.painter().rect_filled(r, CornerRadius::same(2), context_color(ctx).gamma_multiply(strength));
}

/// One chip: a colour mark (for a cluster), its name and its words. True when clicked.
fn chip(ui: &mut Ui, ctx: Option<&str>, name: &str, words: &str, on: bool, quiet: bool, tip: &str) -> bool {
    let text = if on { PRIMARY_TEXT() } else if quiet { TEXT_PLACEHOLDER() } else { TEXT_MUTED() };
    let r = Frame::new()
        .fill(if on { PRIMARY_TEXT().gamma_multiply(0.14) } else { BG_MUTED() })
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = u(5.0);
                if let Some(c) = ctx {
                    ctx_bar(ui, c, if quiet { 0.45 } else { 1.0 });
                }
                ui.add(egui::Label::new(RichText::new(name).size(z(12.5)).color(text)).truncate().selectable(false));
                ui.add(egui::Label::new(RichText::new(words).size(z(12.0)).color(if on { PRIMARY_TEXT() } else { TEXT_SUBTLE() })).selectable(false));
            });
        })
        .response;
    let r = ui.interact(r.rect, ui.id().with(("bycluster", name, ctx)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tip);
    r.clicked()
}

impl KubedogApp {
    /// The strip over a list of `kind` with several clusters open: "All 8", then each cluster with its colour and
    /// its rows among `rows` (what the list shows). A click picks a cluster alone (`ns_ctx`), or all again.
    pub(super) fn cluster_strip<'a>(&mut self, ui: &mut Ui, kind: Kind, rows: impl Iterator<Item = &'a str>) {
        if self.active.len() < 2 {
            return;
        }
        let counts = per_cluster(&self.active, rows);
        let all: usize = counts.iter().map(|x| x.1).sum();
        let picked = self.ns_ctx.clone();
        let mut clicked: Option<Option<String>> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = egui::vec2(u(6.0), u(4.0));
            // Its count only while all are shown: else it would be the one cluster's.
            let words = if picked.is_none() { all.to_string() } else { String::new() };
            if chip(ui, None, "All clusters", &words, picked.is_none(), false, "Rows of every open cluster, in one table") {
                clicked = Some(None);
            }
            for (c, n) in &counts {
                let l = self.lists.get(&Self::list_key(c, kind));
                let part = part_of(self.ctx_shown(c), l.map(|l| l.fetched.is_some() || l.early.is_some()).unwrap_or(false), l.and_then(|l| l.error.as_deref()), *n);
                let on = picked.as_deref() == Some(c.as_str());
                let label = ctx_label(c);
                let tip = if on { format!("Only {label} is shown: click to show all clusters again") } else { format!("Show only {label}") };
                if chip(ui, Some(c), &label, &part_words(part), on, part == Part::Hidden, &tip) {
                    clicked = Some(Some(c.clone()));
                }
            }
        });
        if let Some(c) = clicked {
            self.ns_ctx = pick_after(picked.as_deref(), c.as_deref());
        }
        ui.add_space(4.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_per_cluster() {
        let active = vec!["shop".to_string(), "lab".to_string(), "edge".to_string()];
        let rows = ["lab", "shop", "shop", "gone", "lab", "shop"];
        assert_eq!(per_cluster(&active, rows.iter().copied()), vec![("shop".to_string(), 3), ("lab".to_string(), 2), ("edge".to_string(), 0)]);
        assert!(per_cluster(&[], rows.iter().copied()).is_empty());
    }

    #[test]
    fn a_clusters_part() {
        assert_eq!(part_of(true, true, None, 4), Part::Rows(4));
        assert_eq!(part_of(true, true, None, 0), Part::Rows(0));
        assert_eq!(part_of(true, false, None, 0), Part::Reading);
        assert_eq!(part_of(false, true, None, 4), Part::Hidden);
        assert_eq!(part_of(true, true, Some("Error from server (Forbidden): pods is forbidden"), 0), Part::Refused);
        assert_eq!(part_of(true, true, Some("connection refused"), 0), Part::Failed);
        // Never "0" for a list that wasn't read or was refused.
        assert_ne!(part_words(part_of(true, false, None, 0)), "0");
        assert_eq!(part_words(Part::Refused), "not allowed");
    }

    #[test]
    fn picking_a_cluster_alone() {
        assert_eq!(pick_after(None, Some("shop")).as_deref(), Some("shop"));
        assert_eq!(pick_after(Some("shop"), Some("lab")).as_deref(), Some("lab"));
        assert_eq!(pick_after(Some("shop"), Some("shop")), None);
        assert_eq!(pick_after(Some("shop"), None), None);
    }
}
