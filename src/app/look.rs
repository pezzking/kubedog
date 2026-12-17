//! "Needs a look": a card of lines, each with what is wrong in plain words and what to do, the worst first. The same
//! shape as Argo CD's front page; used by the Postgres list, Backups and Releases. What is decided is in the pages'
//! own files; this draws it.

use super::argo::{rank_of, Cause};
use super::dash::line;
use super::pg::{label_at, panel};
use super::podxray::Go;
use super::*;

/// One line of the card.
pub(super) struct Look<T = Go> {
    pub tone: Tone,
    /// What it is about (a cluster, a namespace, an app).
    pub name: String,
    /// Its state, short, at the right ("Out of sync", "no backup").
    pub state: String,
    pub cause: Cause,
    /// More, shown when the pointer rests on the line.
    pub tip: String,
    /// What a click on the line gives back.
    pub go: Option<T>,
}

/// The lines, the worst first (then by name).
pub(super) fn worst_first<T>(v: &mut [Look<T>]) {
    v.sort_by(|a, b| rank_of(a.tone).cmp(&rank_of(b.tone)).then(a.name.cmp(&b.name)));
}

/// The card, with the first `limit` lines (all of them after a click on "Show all"). Returns where a click leads.
pub(super) fn look_card<T: Clone>(ui: &mut Ui, title: &str, hint: &str, rows: &[Look<T>], limit: usize) -> Option<T> {
    if rows.is_empty() {
        return None;
    }
    let key = egui::Id::new(("look-all", title));
    let all = ui.ctx().data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    let shown = if all { rows.len().min(80) } else { limit };
    let mut go = None;
    let mut flip = false;
    card(ui, |ui| {
        panel(ui, &format!("{title} ({})", rows.len()), hint);
        ui.spacing_mut().item_spacing.y = 0.0;
        for r in rows.iter().take(shown) {
            let (rect, resp) = line(ui, u(60.0), r.go.is_some());
            let col = tone_color(r.tone);
            ui.painter().circle_filled(egui::pos2(rect.left() + u(5.0), rect.top() + u(14.0)), u(4.5), col);
            let room = rect.width() - u(30.0);
            // The state sits at the right; the name gets the rest.
            let sw = if r.state.is_empty() { 0.0 } else { (room * 0.36).min(u(280.0)) };
            label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.top() + u(14.0)), &r.name, 13.5, TEXT_DEFAULT(), room - sw - u(10.0));
            if sw > 0.0 {
                label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0) + room - sw, rect.top() + u(14.0)), &r.state, 12.0, col, sw);
            }
            let c = &r.cause;
            label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.top() + u(33.0)), &format!("{}. {}", c.title, c.why), 12.5, TEXT_MUTED(), room);
            if !c.todo.is_empty() {
                label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.top() + u(49.0)), &format!("→ {}", c.todo), 12.0, PRIMARY_TEXT(), room);
            }
            let mut tip = format!("{}\n{}\n{}", r.name, c.title, c.why);
            if !c.said.is_empty() {
                tip += &format!("\n\n{}", c.said);
            }
            if !c.todo.is_empty() {
                tip += &format!("\n\nWhat to do: {}", c.todo);
            }
            if !r.tip.is_empty() {
                tip += &format!("\n\n{}", r.tip);
            }
            if resp.on_hover_text(truncate(&tip, 1400)).clicked() {
                go = r.go.clone();
            }
        }
        if rows.len() > limit {
            if !all && button(ui, &format!("Show all {}", rows.len()), false, false) {
                flip = true;
            } else if all && button(ui, "Show fewer", false, false) {
                flip = true;
            }
        }
    });
    ui.add_space(12.0);
    if flip {
        ui.ctx().data_mut(|d| d.insert_temp(key, !all));
    }
    go
}
