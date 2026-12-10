//! Why a state is red: a click on it in a list (a pod's Status, a workload's Ready, a job's Status, a cron job's
//! Last Run) opens a panel beside it with what Kubedog makes of it, the last lines of the run that crashed and what to
//! open next. The list stays where it is; nothing is changed, and the log is read only on the click.

use super::detect::Clue;
use super::work::name_of;
use super::*;

/// The panel that's open.
pub(super) struct Why {
    pub sel: Selected,
    /// Where it stands: below the cell that was clicked.
    pub at: egui::Pos2,
    /// The pod and container whose log was asked for, once one is known.
    pub asked: Option<(String, String)>,
    /// What came back: whether it's the run before (`--previous`), and the text.
    pub log: Option<(bool, Result<String, String>)>,
    /// Opened in this frame: the click that opened it isn't a click beside it.
    pub fresh: bool,
}

/// What a click in the panel asks for.
pub(super) enum WhyDo {
    Close,
    Open(Selected),
    /// The pod's Logs tab on this container, the run before when that was what was read.
    Logs(Selected, String, bool),
}

/// Does a click on this cell open the panel? Only on cells that say something is wrong.
pub(super) fn opens(kind: Kind, col: &str, tone: Tone) -> bool {
    let bad = matches!(tone, Tone::Danger | Tone::Warning);
    bad && match kind {
        Kind::Pods | Kind::Jobs => col == "Status",
        Kind::Deployments | Kind::StatefulSets | Kind::DaemonSets | Kind::ReplicaSets => col == "Ready",
        Kind::CronJobs => col == "Last Run",
        _ => false,
    }
}

/// The container of a pod whose log tells why: one that crashes, or ended with an error. None when it never ran
/// (an image that can't be fetched, a missing secret): then there's no log to read.
pub(super) fn crashed(p: &Value) -> Option<String> {
    for list in ["initContainerStatuses", "containerStatuses"] {
        for s in p["status"][list].as_array().into_iter().flatten() {
            let waiting = s["state"]["waiting"]["reason"].as_str().unwrap_or("");
            let bad_end = |t: &Value| t["exitCode"].as_i64().map(|c| c != 0).unwrap_or(false) || t["reason"] == "OOMKilled";
            if matches!(waiting, "CrashLoopBackOff" | "RunContainerError") || bad_end(&s["state"]["terminated"]) || (s["ready"] != true && bad_end(&s["lastState"]["terminated"])) {
                return s["name"].as_str().map(String::from);
            }
        }
    }
    None
}

/// kubectl's arguments for the last lines of a container's log.
pub(super) fn log_args(ctx: &str, ns: &str, pod: &str, container: &str, previous: bool) -> Vec<String> {
    let mut a: Vec<String> = ["--context", ctx, "-n", ns, "logs", pod, "-c", container, "--tail=40", "--request-timeout=15s"].iter().map(|s| s.to_string()).collect();
    if previous {
        a.push("--previous".into());
    }
    a
}

/// The last `n` lines worth showing: without colour codes or empty lines, each cut to a size a panel can show.
pub(super) fn tail(text: &str, n: usize) -> Vec<String> {
    let lines: Vec<String> = text.lines().map(crate::logparse::strip_ansi).map(|l| l.trim_end().to_string()).filter(|l| !l.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(n)..].iter().map(|l| truncate(l, 300)).collect()
}

/// A log for the demo: what a crash says.
fn demo_log() -> String {
    "Starting worker v2.4.1\nConnecting to queue at amqp://queue.shop.svc:5672\nError: connection refused (os error 111)\npanic: could not reach the queue after 5 attempts\n".into()
}

impl KubedogApp {
    /// Opens the panel for an object, below the cell clicked.
    pub(super) fn open_why(&mut self, sel: Selected, at: egui::Pos2) {
        self.why = Some(Why { sel, at, asked: None, log: None, fresh: true });
        self.why_read();
    }

    /// The pod and container that tell why: the object itself for a pod, else the first of its pods that crashed.
    fn why_pod(&self, sel: &Selected) -> Option<(String, String)> {
        let o = self.object_of(sel)?;
        if sel.kind == Kind::Pods {
            return crashed(&o).map(|c| (sel.name.clone(), c));
        }
        self.pods_of(sel, &o)?.into_iter().find_map(|p| crashed(p).map(|c| (name_of(p).to_string(), c)))
    }

    /// Asks for the log once its pod is known (a workload's pods may still be being read).
    fn why_read(&mut self) {
        let Some(w) = self.why.as_ref().filter(|w| w.asked.is_none()) else { return };
        let Some((pod, c)) = self.why_pod(&w.sel) else { return };
        let (ctx, ns) = (w.sel.ctx.clone(), w.sel.ns.clone());
        if let Some(w) = self.why.as_mut() {
            w.asked = Some((pod.clone(), c.clone()));
            if self.demo {
                w.log = Some((true, Ok(demo_log())));
                return;
            }
        }
        self.spawn(move |k| {
            // The run that crashed: the one before, when the container has started again; else the one there is.
            let before = k.run(&log_args(&ctx, &ns, &pod, &c, true)).ok().filter(|t| !t.trim().is_empty());
            let (previous, result) = match before {
                Some(t) => (true, Ok(t)),
                None => (false, k.run(&log_args(&ctx, &ns, &pod, &c, false))),
            };
            Msg::Text { key: format!("why|{}|{ctx}|{ns}|{pod}|{c}", previous as u8), result }
        });
    }

    /// A log for the panel; false when the key isn't one of its own.
    pub(super) fn on_why(&mut self, key: &str, result: &Result<String, String>) -> bool {
        let Some(rest) = key.strip_prefix("why|") else { return false };
        let Some((previous, rest)) = rest.split_once('|') else { return true };
        if let Some(w) = self.why.as_mut() {
            let (pod, c) = w.asked.clone().unwrap_or_default();
            // Only for the panel that asked: one opened since asks for its own.
            if rest == format!("{}|{}|{pod}|{c}", w.sel.ctx, w.sel.ns) {
                w.log = Some((previous == "1", result.clone()));
            }
        }
        true
    }

    /// The lists the panel reads from besides the page's own: the pods behind a workload, and the warnings.
    pub(super) fn why_kinds(&self) -> Vec<Kind> {
        match self.why.as_ref().map(|w| w.sel.kind) {
            None => vec![],
            Some(Kind::Deployments) => vec![Kind::Pods, Kind::ReplicaSets, Kind::Events],
            Some(Kind::CronJobs) => vec![Kind::Pods, Kind::Jobs, Kind::Events],
            Some(_) => vec![Kind::Pods, Kind::Events],
        }
    }

    /// Draws the panel, if one is open.
    pub(super) fn why_panel(&mut self, ctx: &egui::Context) {
        self.why_read();
        let Some(w) = self.why.as_ref() else { return };
        let Some(o) = self.object_of(&w.sel) else {
            // It's gone from the list: nothing left to say.
            self.why = None;
            return;
        };
        let sel = w.sel.clone();
        let now = kube::now_secs();
        let (tone, head, notes) = if sel.kind == Kind::Pods { pod::verdict(&o, now) } else { face::verdict(sel.kind, &o, now) };
        let clues: Vec<Clue> = self.investigate(&sel).into_iter().filter(|c| c.weight >= 60 && matches!(c.tone, Tone::Danger | Tone::Warning)).take(3).collect();
        let reading: Vec<String> = [Kind::Pods, Kind::Events].iter().filter(|k| self.why_kinds().contains(k)).filter_map(|k| self.missing(&sel.ctx, *k)).collect();
        let (asked, log) = (w.asked.clone(), w.log.clone());
        let mut todo: Option<WhyDo> = None;
        let shown = egui::Area::new(egui::Id::new("why-panel")).order(egui::Order::Foreground).fixed_pos(w.at).constrain(true).show(ctx, |ui| {
            Frame::popup(ui.style()).inner_margin(Margin::same(14)).show(ui, |ui| {
                ui.set_width(u(460.0));
                ui.horizontal(|ui| {
                    ui.label(RichText::new("●").color(tone_color(tone)).size(z(12.0)));
                    ui.add(egui::Label::new(RichText::new(&head).color(tone_color(tone)).size(z(15.5)).strong()).wrap());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(egui::Button::new(RichText::new("×").size(z(17.0)).color(TEXT_SUBTLE())).frame(false)).on_hover_text("Close (Esc)").clicked() {
                            todo = Some(WhyDo::Close);
                        }
                    });
                });
                ui.label(RichText::new(format!("{} {}/{}", sel.kind.singular(), sel.ns, sel.name)).size(z(12.0)).color(TEXT_PLACEHOLDER()));
                for n in notes.iter().take(3) {
                    ui.add(egui::Label::new(RichText::new(truncate(n, 400)).size(z(13.0)).color(TEXT_MUTED())).wrap());
                }
                ui.add_space(6.0);
                for c in &clues {
                    ui.add(egui::Label::new(RichText::new(&c.title).size(z(13.5)).color(tone_color(c.tone))).wrap());
                    for p in c.proof.iter().take(2) {
                        ui.add(egui::Label::new(RichText::new(truncate(p, 300)).size(z(12.5)).color(TEXT_MUTED())).wrap());
                    }
                    if !c.next.is_empty() {
                        ui.add(egui::Label::new(RichText::new(&c.next).size(z(12.5)).color(INFO())).wrap());
                    }
                    ui.add_space(4.0);
                }
                if clues.is_empty() && notes.is_empty() {
                    ui.label(RichText::new("Nothing found that would break it; its log may know more.").size(z(13.0)).color(TEXT_MUTED()));
                }
                if !reading.is_empty() {
                    // "reading pods…", "events couldn't be read": what's said may still change.
                    ui.label(RichText::new(reading.join("; ")).size(z(12.0)).color(TEXT_PLACEHOLDER()));
                }
                if let Some((pod, c)) = &asked {
                    ui.add_space(6.0);
                    let previous = log.as_ref().map(|l| l.0).unwrap_or(true);
                    let whose = if sel.kind == Kind::Pods { format!("container {c}") } else { format!("pod {pod}, container {c}") };
                    let title = if previous { format!("Last lines before it crashed ({whose})") } else { format!("Its last lines ({whose})") };
                    ui.label(RichText::new(title).size(z(12.5)).color(TEXT_SUBTLE()).strong());
                    match &log {
                        None => {
                            ui.label(RichText::new("Reading its log…").size(z(12.5)).color(TEXT_PLACEHOLDER()));
                        }
                        Some((_, Err(e))) => {
                            ui.add(egui::Label::new(RichText::new(format!("Its log couldn't be read: {}", truncate(e.trim(), 200))).size(z(12.5)).color(TEXT_PLACEHOLDER())).wrap());
                        }
                        Some((_, Ok(t))) => {
                            let lines = tail(t, 15);
                            if lines.is_empty() {
                                ui.label(RichText::new("It wrote nothing.").size(z(12.5)).color(TEXT_PLACEHOLDER()));
                            } else {
                                Frame::new().fill(BG_MUTED()).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    egui::ScrollArea::vertical().max_height(u(200.0)).stick_to_bottom(true).show(ui, |ui| {
                                        for l in &lines {
                                            ui.add(egui::Label::new(RichText::new(l).monospace().size(z(12.0)).color(TEXT_DEFAULT())).wrap());
                                        }
                                    });
                                });
                            }
                        }
                    }
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if let Some((pod, c)) = &asked {
                        let previous = log.as_ref().map(|l| l.0).unwrap_or(true);
                        if button(ui, if previous { "Logs of the crashed run" } else { "Its logs" }, true, false) {
                            todo = Some(WhyDo::Logs(Selected { ctx: sel.ctx.clone(), kind: Kind::Pods, ns: sel.ns.clone(), name: pod.clone() }, c.clone(), previous));
                        }
                    }
                    if button(ui, &format!("Open {}", sel.kind.singular()), false, false) {
                        todo = Some(WhyDo::Open(sel.clone()));
                    }
                });
            });
        });
        let fresh = self.why.as_mut().map(|w| std::mem::take(&mut w.fresh)).unwrap_or(false);
        if todo.is_none() && !fresh && shown.response.clicked_elsewhere() {
            todo = Some(WhyDo::Close);
        }
        match todo {
            None => {}
            Some(WhyDo::Close) => self.why = None,
            Some(WhyDo::Open(s)) => {
                self.why = None;
                self.navigate(View::Resource(s.kind), Some(s));
            }
            Some(WhyDo::Logs(s, c, previous)) => {
                self.why = None;
                self.tab = Tab::Logs;
                self.navigate(View::Resource(Kind::Pods), Some(s.clone()));
                self.log_prefs.container = c;
                self.log_prefs.previous = previous;
                self.start_logs(&s);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn which_cells_open_it() {
        assert!(opens(Kind::Pods, "Status", Tone::Danger));
        assert!(opens(Kind::Pods, "Status", Tone::Warning));
        assert!(!opens(Kind::Pods, "Status", Tone::Success));
        assert!(!opens(Kind::Pods, "Restarts", Tone::Danger));
        assert!(opens(Kind::Deployments, "Ready", Tone::Danger));
        assert!(opens(Kind::StatefulSets, "Ready", Tone::Danger));
        assert!(opens(Kind::DaemonSets, "Ready", Tone::Danger));
        assert!(!opens(Kind::Deployments, "Ready", Tone::Success));
        assert!(opens(Kind::Jobs, "Status", Tone::Danger));
        assert!(opens(Kind::CronJobs, "Last Run", Tone::Warning));
        assert!(!opens(Kind::Services, "Type", Tone::Danger));
    }

    #[test]
    fn the_container_that_tells() {
        let pod = |cs: Value| json!({"status": {"containerStatuses": cs}});
        // Crashing: the one that crashes, not the one beside it.
        assert_eq!(crashed(&pod(json!([{"name": "side", "ready": true, "state": {"running": {}}}, {"name": "app", "state": {"waiting": {"reason": "CrashLoopBackOff"}}}]))), Some("app".into()));
        // Ended with an error (a failed job's pod).
        assert_eq!(crashed(&pod(json!([{"name": "job", "state": {"terminated": {"exitCode": 2, "reason": "Error"}}}]))), Some("job".into()));
        // Restarting after running out of memory, not ready yet.
        assert_eq!(crashed(&pod(json!([{"name": "app", "ready": false, "state": {"running": {}}, "lastState": {"terminated": {"exitCode": 137, "reason": "OOMKilled"}}}]))), Some("app".into()));
        // Well again after an old crash: its log doesn't tell why it's red now.
        assert_eq!(crashed(&pod(json!([{"name": "app", "ready": true, "state": {"running": {}}, "lastState": {"terminated": {"exitCode": 1}}}]))), None);
        // Never ran: no log to read.
        assert_eq!(crashed(&pod(json!([{"name": "app", "state": {"waiting": {"reason": "ImagePullBackOff"}}}]))), None);
        // A finished one is fine.
        assert_eq!(crashed(&pod(json!([{"name": "app", "state": {"terminated": {"exitCode": 0, "reason": "Completed"}}}]))), None);
        // An init container that crashes holds up the rest.
        assert_eq!(crashed(&json!({"status": {"initContainerStatuses": [{"name": "migrate", "state": {"waiting": {"reason": "CrashLoopBackOff"}}}], "containerStatuses": [{"name": "app", "state": {"waiting": {"reason": "PodInitializing"}}}]}})), Some("migrate".into()));
    }

    #[test]
    fn the_log_asked_for() {
        let a = log_args("prod", "shop", "web-1", "app", true);
        assert_eq!(&a[..8], ["--context", "prod", "-n", "shop", "logs", "web-1", "-c", "app"]);
        assert!(a.contains(&"--previous".to_string()) && a.contains(&"--tail=40".to_string()));
        assert!(!log_args("prod", "shop", "web-1", "app", false).contains(&"--previous".to_string()));
        // Never followed: the panel reads once.
        assert!(!a.contains(&"-f".to_string()));
    }

    #[test]
    fn the_last_lines() {
        assert_eq!(tail("a\n\n  \nb\n\x1b[31mc\x1b[0m\n", 2), vec!["b", "c"]);
        assert_eq!(tail("one\n", 15), vec!["one"]);
        assert!(tail("", 15).is_empty());
        assert!(tail(&"x".repeat(1000), 1)[0].chars().count() <= 301);
    }
}
