//! Saving a log as a file in Downloads: what's shown, what's shown with the filter, or a fresh read from the
//! cluster with any choice of the Since box (except New lines only). Reading only: the lines go to this one file
//! and nowhere else. The file is the person's alone (0600) and never replaces another.

use super::face::many;
use crate::cloudauth;
use super::*;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

// ---------- what a log is read with ----------

/// The controls of the logs page that decide what kubectl is asked.
pub(super) struct ReadHow<'a> {
    pub container: &'a str,
    pub since: &'a str,
    pub follow: bool,
    pub timestamps: bool,
    pub previous: bool,
}

/// kubectl's arguments to read the log of a pod, or of the pods a workload's selector picks. Separate arguments,
/// built from checked values. The page and the download read with these same arguments (the page follows).
pub(super) fn view_args(sel: &Selected, selector: Option<&str>, h: &ReadHow) -> Result<Vec<String>, String> {
    let mut args: Vec<String> = vec!["--context".into(), sel.ctx.clone(), "-n".into(), sel.ns.clone(), "logs".into()];
    if sel.kind == Kind::Pods {
        args.push(sel.name.clone());
    } else {
        // A workload: every pod its selector picks (up to 20 at once), each line prefixed with its pod.
        let Some(l) = selector else { return Err(format!("Couldn't work out which pods belong to {} “{}”.", sel.kind.singular(), sel.name)) };
        args.push("-l".into());
        args.push(l.to_string());
        if !h.container.is_empty() {
            args.push("--prefix".into());
        }
    }
    // kubectl follows at most 5 logs at once unless told otherwise: a pod with six containers, or a workload
    // with many pods, would be refused.
    let workload = sel.kind != Kind::Pods;
    if workload || h.container.is_empty() {
        args.push(format!("--max-log-requests={}", split::log_streams(workload, h.container.is_empty())));
    }
    if h.container.is_empty() {
        args.push("--all-containers".into());
        args.push("--prefix".into());
    } else {
        args.push("-c".into());
        args.push(h.container.to_string());
    }
    args.extend(since_args(h.since));
    if h.follow && !h.previous {
        args.push("-f".into());
    }
    if h.timestamps {
        args.push("--timestamps".into());
    }
    if h.previous {
        args.push("--previous".into());
    }
    Ok(args)
}

// ---------- what goes in the file ----------

/// What the menu offers.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Pick {
    /// The lines in the view now.
    Shown,
    /// Only those with the filter's text.
    Filtered,
    /// Read again from the cluster, with this choice of the Since box.
    Cluster(&'static str),
}

/// The Since choices that can be read again: all but New lines only (nothing comes without following).
pub(super) fn cluster_choices() -> Vec<&'static str> {
    SINCE_CHOICES.iter().copied().filter(|c| *c != NEW_LINES).collect()
}

/// Whether a line is in the file: its level isn't switched off, and it has the text (in small letters; "" is any).
pub(super) fn keeps(text: &str, level: Level, hidden: &HashSet<Level>, filter: &str) -> bool {
    !hidden.contains(&level) && (filter.is_empty() || text.to_lowercase().contains(filter))
}

/// The lines of a log as they're shown (with where they're from only when that's shown) that go in the file.
pub(super) fn view_lines(lines: &[LogLine], hidden: &HashSet<Level>, filter: &str, source: bool) -> Vec<String> {
    lines.iter().map(|l| (shown(&l.text, source), l.level)).filter(|(t, lv)| keeps(t, *lv, hidden, filter)).map(|(t, _)| t.to_string()).collect()
}

/// How many lines `view_lines` would give.
pub(super) fn view_count(lines: &[LogLine], hidden: &HashSet<Level>, filter: &str, source: bool) -> usize {
    lines.iter().filter(|l| keeps(shown(&l.text, source), l.level, hidden, filter)).count()
}

fn shown(text: &str, source: bool) -> &str {
    if source {
        text
    } else {
        logparse::without_source(text)
    }
}

/// How a line read from the cluster is put in the file.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Dress {
    /// As kubectl wrote it ("[pod/web-1/app] text" when it says where from).
    Keep,
    /// Without where it's from.
    Drop,
    /// Where it's from as the pods side by side show it: "[app] text".
    Container,
}

/// One read for the file: kubectl's arguments, what stands in front of every line ("" for nothing), how a line is put.
pub(super) struct Part {
    pub args: Vec<String>,
    pub front: String,
    pub dress: Dress,
}

/// A line with the pod it's from in front, as the file has it.
pub(super) fn dressed(line: &str, front: &str, how: Dress) -> String {
    let body = match how {
        Dress::Keep => line.to_string(),
        Dress::Drop => logparse::without_source(line).to_string(),
        Dress::Container => match (container_of(line), logparse::without_source(line)) {
            (Some(c), rest) => format!("[{c}] {rest}"),
            (None, rest) => rest.to_string(),
        },
    };
    if front.is_empty() {
        body
    } else {
        format!("{front} {body}")
    }
}

/// The container in kubectl's "[pod/web-1/app] text".
fn container_of(line: &str) -> Option<&str> {
    let rest = line.strip_prefix("[pod/")?;
    let (who, _) = rest.split_once("] ")?;
    who.rsplit('/').next().filter(|c| !c.is_empty())
}

// ---------- the file ----------

/// The letters a file name may have of a pod's or container's name; the rest become "-".
fn safe(s: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' }).collect();
    let t = t.trim_start_matches('.').to_string();
    if t.is_empty() { "log".into() } else { t }
}

/// What a file is named for: the pod (with "and 2 more" for pods side by side) and the container, if one is chosen.
pub(super) fn stem(pods: &[&str], container: &str) -> String {
    let mut s = safe(pods.first().copied().unwrap_or("log"));
    s.truncate(80);
    if pods.len() > 1 {
        s.push_str(&format!("-and-{}-more", pods.len() - 1));
    }
    if !container.is_empty() {
        let mut c = safe(container);
        c.truncate(40);
        s.push('-');
        s.push_str(&c);
    }
    s
}

/// "web-1-app-20261217-101530.log": the time is UTC, as the timestamps in a log are.
pub(super) fn file_name(stem: &str, t: i64) -> String {
    let (y, mo, d, h, mi, s) = cloudauth::civil(t);
    format!("{stem}-{y:04}{mo:02}{d:02}-{h:02}{mi:02}{s:02}.log")
}

/// The name for the n-th try: n 1 is the name, then "x-2.log", "x-3.log".
pub(super) fn numbered(name: &str, n: u32) -> String {
    if n <= 1 {
        return name.to_string();
    }
    match name.rsplit_once('.') {
        Some((a, ext)) => format!("{a}-{n}.{ext}"),
        None => format!("{name}-{n}"),
    }
}

/// A new file in `dir`: never one that's there (then the name gets -2, -3, …), readable by the person alone.
pub(super) fn create_new(dir: &Path, name: &str) -> std::io::Result<(std::fs::File, PathBuf)> {
    let mut last = None;
    for n in 1..=999u32 {
        let path = dir.join(numbered(name, n));
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        match o.open(&path) {
            Ok(f) => return Ok((f, path)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| std::io::Error::other("no free name")))
}

/// Where files go: Downloads, or the home folder when there is none.
pub(super) fn folder() -> Option<PathBuf> {
    let home = kube::home()?;
    Some(Some(home.join("Downloads")).filter(|d| d.is_dir()).unwrap_or(home))
}

/// What was saved.
pub(super) struct Saved {
    pub path: PathBuf,
    pub lines: usize,
    /// What kubectl said went wrong for part of it, when it did.
    pub note: String,
}

impl Saved {
    fn json(&self) -> String {
        serde_json::json!({"path": self.path.to_string_lossy(), "lines": self.lines, "note": self.note}).to_string()
    }
}

/// Lines already here, as a file.
fn write_lines(dir: &Path, stem: &str, now: i64, lines: &[String]) -> Result<Saved, String> {
    let (file, path) = create_new(dir, &file_name(stem, now)).map_err(|e| format!("It couldn't be saved in {}: {e}", dir.display()))?;
    let mut out = std::io::BufWriter::new(file);
    let done = lines.iter().try_for_each(|l| out.write_all(l.as_bytes()).and_then(|_| out.write_all(b"\n"))).and_then(|_| out.flush());
    if let Err(e) = done {
        drop(out);
        let _ = std::fs::remove_file(&path);
        return Err(format!("It couldn't be written: {e}"));
    }
    Ok(Saved { path, lines: lines.len(), note: String::new() })
}

/// kubectl's answer as it comes, line by line, to a file: never all of it in memory (Everything may be big).
fn read_to_file(k: &Kubectl, parts: &[Part], dir: &Path, stem: &str, now: i64) -> Result<Saved, String> {
    let (file, path) = create_new(dir, &file_name(stem, now)).map_err(|e| format!("It couldn't be saved in {}: {e}", dir.display()))?;
    let mut out = std::io::BufWriter::new(file);
    let mut lines = 0usize;
    let mut said: Vec<String> = vec![];
    let mut fail: Option<String> = None;
    'parts: for part in parts {
        let Some(mut c) = k.command(&part.args) else {
            fail = Some("kubectl was not found on this computer".into());
            break;
        };
        c.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        let mut child = match c.spawn() {
            Ok(c) => c,
            Err(e) => {
                fail = Some(format!("could not start kubectl: {e}"));
                break;
            }
        };
        // What kubectl says goes aside (a few lines of it), so it never waits for us.
        let err = child.stderr.take().map(|mut e| {
            std::thread::spawn(move || {
                let mut b = vec![];
                let _ = (&mut e).take(4000).read_to_end(&mut b);
                let _ = std::io::copy(&mut e, &mut std::io::sink());
                String::from_utf8_lossy(&b).trim().to_string()
            })
        });
        if let Some(o) = child.stdout.take() {
            let mut r = BufReader::new(o);
            let mut buf = vec![];
            loop {
                buf.clear();
                match r.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let raw = String::from_utf8_lossy(&buf);
                        let line = logparse::strip_ansi(raw.trim_end_matches(['\n', '\r']));
                        let put = dressed(&line, &part.front, part.dress);
                        if let Err(e) = out.write_all(put.as_bytes()).and_then(|_| out.write_all(b"\n")) {
                            let _ = child.kill();
                            let _ = child.wait();
                            fail = Some(format!("It couldn't be written: {e}"));
                            break 'parts;
                        }
                        lines += 1;
                    }
                }
            }
        }
        let status = child.wait();
        let e = err.and_then(|h| h.join().ok()).unwrap_or_default();
        if !status.as_ref().map(|s| s.success()).unwrap_or(false) {
            let e = if e.is_empty() { status.map(|s| format!("kubectl exited with {s}")).unwrap_or_else(|e| e.to_string()) } else { e };
            said.push(if part.front.is_empty() { e } else { format!("{}: {e}", part.front) });
        }
    }
    let flushed = out.flush();
    drop(out);
    if let Some(f) = fail {
        let _ = std::fs::remove_file(&path);
        return Err(f);
    }
    if lines == 0 {
        let _ = std::fs::remove_file(&path);
        return Err(if said.is_empty() { "There are no log lines for this choice, so no file was made.".into() } else { said.join("\n") });
    }
    if let Err(e) = flushed {
        let _ = std::fs::remove_file(&path);
        return Err(format!("It couldn't be written: {e}"));
    }
    Ok(Saved { path, lines, note: said.first().cloned().unwrap_or_default() })
}

// ---------- the page ----------

/// What the last save is doing.
#[derive(Default)]
pub(super) enum Status {
    #[default]
    Idle,
    Busy(String),
    Done(PathBuf, usize, String),
    Failed(String),
}

#[derive(Default)]
pub(super) struct LogSave {
    id: u64,
    /// The page it was started on: the others don't show it.
    target: String,
    pub status: Status,
}

/// What a click does, for the pods side by side or one log.
pub(super) enum Source {
    Lines(Vec<String>),
    Read(Vec<Part>),
}

/// The folder and the file's place, with "~" for the home folder.
fn shown_path(p: &Path) -> String {
    let t = p.to_string_lossy().to_string();
    match kube::home_text() {
        Some(h) if t.starts_with(&h) && t.len() > h.len() => format!("~{}", &t[h.len()..]),
        _ => t,
    }
}

/// Shows the file in the system's file manager.
fn reveal(p: &Path) {
    #[cfg(target_os = "macos")]
    let mut c = {
        let mut c = std::process::Command::new("/usr/bin/open");
        c.arg("-R").arg(p);
        c
    };
    #[cfg(windows)]
    let mut c = {
        let mut c = std::process::Command::new("explorer");
        c.arg(format!("/select,{}", p.display()));
        c
    };
    #[cfg(not(any(target_os = "macos", windows)))]
    let mut c = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(p.parent().unwrap_or(p));
        c
    };
    kube::quiet(&mut c);
    let _ = c.spawn();
}

/// "Show in Finder" and its likes.
fn reveal_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Show in Finder"
    } else if cfg!(windows) {
        "Show in Explorer"
    } else {
        "Show in folder"
    }
}

/// The menu's words for a choice, and what its tip says.
fn pick_label(p: Pick, filter: &str, n: usize) -> String {
    match p {
        Pick::Shown => format!("What's shown · {}", many(n as i64, "line")),
        Pick::Filtered => {
            let f: String = filter.chars().take(24).collect();
            format!("Only lines with “{f}{}” · {}", if filter.chars().count() > 24 { "…" } else { "" }, many(n as i64, "line"))
        }
        Pick::Cluster(c) => since_label(c),
    }
}

impl KubedogApp {
    /// The Download button with its menu. Gives what was picked. `split`: the pods side by side.
    pub(super) fn log_download_button(&self, ui: &mut Ui, split: bool) -> Option<Pick> {
        let busy = matches!(self.log_save.status, Status::Busy(_));
        let counts = |s: &Self| if split { s.split_save_counts() } else { s.log_save_counts() };
        let r = ui.menu_button("Download ▾", |ui| {
            let (all, with) = counts(self);
            self.log_download_menu(ui, all, with, busy, split)
        });
        // Test aid: the menu drawn open for a picture (a click does nothing there).
        if self.screenshot.is_some() && std::env::var("KUBEDOG_SHOT_LOGDOWNLOAD").is_ok() {
            let (all, with) = counts(self);
            egui::Area::new(egui::Id::new("shot-log-download")).fixed_pos(r.response.rect.left_bottom() + egui::vec2(0.0, 4.0)).order(egui::Order::Foreground).show(ui.ctx(), |ui| {
                Frame::popup(ui.style()).show(ui, |ui| {
                    let _ = self.log_download_menu(ui, all, with, busy, split);
                });
            });
        }
        r.inner.flatten()
    }

    fn log_download_menu(&self, ui: &mut Ui, all: usize, with: usize, busy: bool, split: bool) -> Option<Pick> {
        let mut pick = None;
        ui.set_min_width(u(250.0));
        let head = |ui: &mut Ui, t: &str| {
            ui.add_space(2.0);
            ui.label(RichText::new(t).size(z(11.5)).color(TEXT_SUBTLE()));
        };
        let item = |ui: &mut Ui, text: String, on: bool, tip: &str| ui.add_enabled(on && !busy, egui::Button::new(RichText::new(text).size(z(13.0))).frame(false)).on_hover_text(tip).on_disabled_hover_text(if busy { "A download is on its way." } else { tip }).clicked();
        head(ui, "Save what's shown");
        let tip = "The lines as they are in the view now: the levels that are switched off aren't in it, and the filter hides lines unless \"Highlight only\" is on.";
        if item(ui, pick_label(Pick::Shown, "", all), all > 0, tip) {
            pick = Some(Pick::Shown);
            ui.close();
        }
        if !self.log_prefs.filter.is_empty() {
            if item(ui, pick_label(Pick::Filtered, &self.log_prefs.filter, with), with > 0, "Only the lines with the text in the filter box, also with \"Highlight only\" on.") {
                pick = Some(Pick::Filtered);
                ui.close();
            }
        }
        ui.separator();
        head(ui, "Read again from the cluster, without the filter");
        let tip = if split { "Reads this log again from each pod and saves it, one file, a pod's name in front of every line." } else { "Reads this log again from the cluster and saves it: the same container and \"Previous\" as the view." };
        for c in cluster_choices() {
            if item(ui, pick_label(Pick::Cluster(c), "", 0), true, tip) {
                pick = Some(Pick::Cluster(c));
                ui.close();
            }
        }
        pick
    }

    /// (lines in the view, lines with the filter's text) of the one log.
    fn log_save_counts(&self) -> (usize, usize) {
        let Some(l) = &self.log else { return (0, 0) };
        let (hidden, src) = (&self.log_prefs.hidden_levels, self.log_prefs.source);
        let with = if self.log_prefs.filter.is_empty() { 0 } else { view_count(&l.lines, hidden, &self.log_mark(), src) };
        (view_count(&l.lines, hidden, &self.log_hide(), src), with)
    }

    /// A click on the menu of the page of one pod or workload.
    pub(super) fn log_save_one(&mut self, sel: &Selected, pick: Pick) {
        let p = &self.log_prefs;
        let stem = stem(&[sel.name.as_str()], &p.container);
        let source = match pick {
            Pick::Shown | Pick::Filtered => {
                let filter = if pick == Pick::Filtered { self.log_mark() } else { self.log_hide() };
                Source::Lines(self.log.as_ref().map(|l| view_lines(&l.lines, &p.hidden_levels, &filter, p.source)).unwrap_or_default())
            }
            Pick::Cluster(choice) => {
                let selector = if sel.kind == Kind::Pods { None } else { self.object_of(sel).as_ref().and_then(workload_selector) };
                let how = ReadHow { container: &p.container, since: choice, follow: false, timestamps: p.timestamps, previous: p.previous };
                match view_args(sel, selector.as_deref(), &how) {
                    Ok(args) => Source::Read(vec![Part { args, front: String::new(), dress: if p.source { Dress::Keep } else { Dress::Drop } }]),
                    Err(e) => {
                        self.log_save.status = Status::Failed(e);
                        self.log_save.target = sel.key();
                        return;
                    }
                }
            }
        };
        self.log_save_run(sel.key(), stem, pick, source);
    }

    /// Starts the file. Nothing blocks drawing: a thread writes it and answers. In a picture nothing is written.
    pub(super) fn log_save_run(&mut self, target: String, stem: String, pick: Pick, source: Source) {
        if self.screenshot.is_some() || matches!(self.log_save.status, Status::Busy(_)) {
            return;
        }
        if self.demo && matches!(source, Source::Read(_)) {
            self.toast("Demo data: there is no cluster to read from.".into(), true);
            return;
        }
        let Some(dir) = folder() else {
            self.log_save.target = target;
            self.log_save.status = Status::Failed("This computer's home folder isn't known, so there is nowhere to save the file.".into());
            return;
        };
        self.log_save.id += 1;
        let id = self.log_save.id;
        self.log_save.target = target;
        self.log_save.status = Status::Busy(match pick {
            Pick::Cluster(EVERYTHING) => "Downloading everything…".to_string(),
            Pick::Cluster(c) => format!("Downloading the last {c}…"),
            _ => "Saving what's shown…".into(),
        });
        let key = format!("logsave|{id}");
        let now = cloudauth::now();
        self.spawn(move |k| {
            let r = match source {
                Source::Lines(l) => write_lines(&dir, &stem, now, &l),
                Source::Read(parts) => read_to_file(k, &parts, &dir, &stem, now),
            };
            Msg::Text { key, result: r.map(|s| s.json()) }
        });
    }

    /// The answer of the thread that wrote the file.
    pub(super) fn on_logsave(&mut self, key: &str, result: &Result<String, String>) -> bool {
        let Some(id) = key.strip_prefix("logsave|").and_then(|i| i.parse::<u64>().ok()) else { return false };
        if id != self.log_save.id {
            return true;
        }
        match result {
            Ok(t) => {
                let v: Value = serde_json::from_str(t).unwrap_or_default();
                let path = PathBuf::from(v["path"].as_str().unwrap_or(""));
                let lines = v["lines"].as_u64().unwrap_or(0) as usize;
                self.toast(format!("Saved {} in {}", many(lines as i64, "line"), shown_path(&path)), false);
                self.log_save.status = Status::Done(path, lines, v["note"].as_str().unwrap_or("").to_string());
            }
            Err(e) => {
                self.toast(format!("Not saved: {e}"), true);
                self.log_save.status = Status::Failed(e.clone());
            }
        }
        true
    }

    /// Under the controls: that a file is on its way, or where it is. Only on the page it was made on.
    pub(super) fn log_save_status(&mut self, ui: &mut Ui, target: &str) {
        if self.log_save.target != target {
            return;
        }
        let mut open: Option<PathBuf> = None;
        let mut dismiss = false;
        match &self.log_save.status {
            Status::Idle => return,
            Status::Busy(w) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(w).size(z(12.0)).color(TEXT_SUBTLE()));
                });
            }
            Status::Done(path, lines, note) => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("Saved {} in", many(*lines as i64, "line"))).size(z(12.0)).color(TEXT_SUBTLE()));
                    ui.add(egui::Label::new(RichText::new(shown_path(path)).size(z(12.0)).color(TEXT_DEFAULT())).truncate()).on_hover_text(path.to_string_lossy());
                    if ui.small_button(reveal_label()).clicked() {
                        open = Some(path.clone());
                    }
                    if ui.small_button("✕").on_hover_text("Close this").clicked() {
                        dismiss = true;
                    }
                    if !note.is_empty() {
                        ui.label(RichText::new(format!("kubectl said: {note}")).size(z(11.5)).color(WARNING()));
                    }
                });
            }
            Status::Failed(e) => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("Not saved: {e}")).size(z(12.0)).color(WARNING()));
                    if ui.small_button("✕").on_hover_text("Close this").clicked() {
                        dismiss = true;
                    }
                });
            }
        }
        if let Some(p) = open {
            if self.screenshot.is_none() {
                reveal(&p);
            }
        }
        if dismiss {
            self.log_save.status = Status::Idle;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sel(kind: Kind, name: &str) -> Selected {
        Selected { ctx: "shop".into(), kind, ns: "shop".into(), name: name.into() }
    }

    fn lines(l: &[&str]) -> Vec<LogLine> {
        l.iter().map(|t| LogLine::new(t.to_string(), false)).collect()
    }

    #[test]
    fn the_name_of_the_file() {
        // 2026-12-17 10:15:30 UTC.
        let t = 1_797_502_530;
        assert_eq!(file_name(&stem(&["web-1"], ""), t), "web-1-20261217-101530.log");
        assert_eq!(file_name(&stem(&["web-1"], "app"), t), "web-1-app-20261217-101530.log");
        assert_eq!(stem(&["web-1", "web-2", "db-0"], ""), "web-1-and-2-more");
        assert_eq!(stem(&["web-1", "web-2"], "app"), "web-1-and-1-more-app");
        // Only safe letters: nothing that moves to another folder, nothing hidden, nothing empty.
        assert_eq!(stem(&["../etc/passwd"], "a b/c"), "-etc-passwd-a-b-c");
        assert_eq!(stem(&["..hidden"], ""), "hidden");
        assert_eq!(stem(&["/"], ""), "-");
        assert_eq!(stem(&[], ""), "log");
        assert!(!file_name(&stem(&["a\\b:c*d?\"e<f>g|h\n"], "x\0y"), t).contains(['\\', ':', '*', '?', '"', '<', '>', '|', '\n', '\0', '/']));
        // A very long name is cut.
        assert!(stem(&[&"x".repeat(300)], &"y".repeat(300)).len() <= 80 + 1 + 40);
    }

    #[test]
    fn a_file_is_never_replaced() {
        assert_eq!(numbered("a.log", 1), "a.log");
        assert_eq!(numbered("a.log", 2), "a-2.log");
        assert_eq!(numbered("a-20261217-101530.log", 3), "a-20261217-101530-3.log");
        assert_eq!(numbered("noext", 2), "noext-2");
        let dir = std::env::temp_dir().join(format!("kubedog-logsave-{}-{}", std::process::id(), cloudauth::now()));
        std::fs::create_dir_all(&dir).unwrap();
        let (mut f, p1) = create_new(&dir, "x.log").unwrap();
        f.write_all(b"first").unwrap();
        drop(f);
        let (_, p2) = create_new(&dir, "x.log").unwrap();
        let (_, p3) = create_new(&dir, "x.log").unwrap();
        assert_eq!((p1.file_name().unwrap().to_str(), p2.file_name().unwrap().to_str(), p3.file_name().unwrap().to_str()), (Some("x.log"), Some("x-2.log"), Some("x-3.log")));
        assert_eq!(std::fs::read_to_string(&p1).unwrap(), "first", "the first one is as it was");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p2).unwrap().permissions().mode() & 0o777, 0o600, "the person's alone");
        }
        // Lines written as they are, one each, and the number of them.
        let s = write_lines(&dir, "x", 1_797_502_530, &["a".into(), "b c".into()]).unwrap();
        assert_eq!(s.lines, 2);
        assert_eq!(std::fs::read_to_string(&s.path).unwrap(), "a\nb c\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_is_shown_and_what_is_filtered() {
        let l = lines(&["[pod/web-1/app] INFO started", "[pod/web-1/app] ERROR payment failed", "[pod/web-1/app] warn slow: Payment", "plain line"]);
        let none = HashSet::new();
        // All of them, as shown: with where they're from, or without.
        assert_eq!(view_lines(&l, &none, "", true).len(), 4);
        assert_eq!(view_lines(&l, &none, "", true)[0], "[pod/web-1/app] INFO started");
        assert_eq!(view_lines(&l, &none, "", false)[0], "INFO started");
        assert_eq!(view_lines(&l, &none, "", false)[3], "plain line");
        // The filter's text, in any case.
        assert_eq!(view_lines(&l, &none, "payment", true), ["[pod/web-1/app] ERROR payment failed", "[pod/web-1/app] warn slow: Payment"]);
        assert_eq!(view_count(&l, &none, "payment", true), 2);
        // Where a line is from isn't searched when it's hidden.
        assert_eq!(view_count(&l, &none, "pod/web", false), 0);
        assert_eq!(view_count(&l, &none, "pod/web", true), 3);
        // A level switched off isn't in the file.
        let mut hidden = HashSet::new();
        hidden.insert(Level::Error);
        let got = view_lines(&l, &hidden, "", false);
        assert!(!got.iter().any(|x| x.contains("payment failed")));
        assert_eq!(got.len(), 3);
        assert_eq!(view_count(&l, &hidden, "", false), 3);
        assert_eq!(view_count(&l, &hidden, "payment", false), 1);
        assert!(view_lines(&l, &none, "no such text", true).is_empty());
    }

    #[test]
    fn what_is_asked_of_kubectl_for_each_choice() {
        let pod = sel(Kind::Pods, "web-1");
        let want = [
            ("100 lines", "--tail=100"),
            ("300 lines", "--tail=300"),
            ("500 lines", "--tail=500"),
            ("1000 lines", "--tail=1000"),
            ("1m", "--since=1m"),
            ("10m", "--since=10m"),
            ("30m", "--since=30m"),
            ("1h", "--since=1h"),
            ("3h", "--since=3h"),
            ("12h", "--since=12h"),
            ("1d", "--since=24h"),
            ("3d", "--since=72h"),
            ("1w", "--since=168h"),
            (EVERYTHING, "--tail=-1"),
        ];
        let choices = cluster_choices();
        assert_eq!(choices.len(), want.len());
        assert!(!choices.contains(&NEW_LINES));
        for (c, a) in want {
            assert!(choices.contains(&c), "{c}");
            let how = ReadHow { container: "app", since: c, follow: false, timestamps: false, previous: false };
            let args = view_args(&pod, None, &how).unwrap();
            assert_eq!(args, ["--context", "shop", "-n", "shop", "logs", "web-1", "-c", "app", a], "{c}");
        }
        // Timestamps and the previous container only when the view has them; never following.
        let how = ReadHow { container: "", since: "1h", follow: false, timestamps: true, previous: true };
        assert_eq!(view_args(&pod, None, &how).unwrap(), ["--context", "shop", "-n", "shop", "logs", "web-1", "--max-log-requests=50", "--all-containers", "--prefix", "--since=1h", "--timestamps", "--previous"]);
        // The page follows, after the choice; with the previous container it doesn't.
        let how = ReadHow { container: "app", since: "100 lines", follow: true, timestamps: true, previous: false };
        assert_eq!(view_args(&pod, None, &how).unwrap()[8..], ["--tail=100", "-f", "--timestamps"]);
        let how = ReadHow { container: "app", since: "100 lines", follow: true, timestamps: false, previous: true };
        assert_eq!(view_args(&pod, None, &how).unwrap()[8..], ["--tail=100", "--previous"]);
        // A workload: the pods its selector picks, each with its name; the selector is one argument.
        let dep = sel(Kind::Deployments, "web");
        let how = ReadHow { container: "", since: "1d", follow: false, timestamps: false, previous: false };
        assert_eq!(view_args(&dep, Some("app=web,tier=front end"), &how).unwrap(), ["--context", "shop", "-n", "shop", "logs", "-l", "app=web,tier=front end", "--max-log-requests=200", "--all-containers", "--prefix", "--since=24h"]);
        let how = ReadHow { container: "app", since: "1d", follow: false, timestamps: false, previous: false };
        assert_eq!(view_args(&dep, Some("app=web"), &how).unwrap()[5..], ["-l", "app=web", "--prefix", "--max-log-requests=20", "-c", "app", "--since=24h"]);
        assert!(view_args(&dep, None, &how).unwrap_err().contains("which pods belong to"));
    }

    #[test]
    fn a_line_with_its_pod() {
        let l = "[pod/web-1/app] 2026-12-17T10:00:00Z started";
        assert_eq!(dressed(l, "", Dress::Keep), l);
        assert_eq!(dressed(l, "", Dress::Drop), "2026-12-17T10:00:00Z started");
        assert_eq!(dressed(l, "web-1", Dress::Drop), "web-1 2026-12-17T10:00:00Z started");
        assert_eq!(dressed(l, "web-1", Dress::Container), "web-1 [app] 2026-12-17T10:00:00Z started");
        assert_eq!(dressed("no prefix", "web-1", Dress::Container), "web-1 no prefix");
    }

    #[test]
    fn a_read_goes_to_a_file_through_kubectl() {
        // A stand-in for kubectl: three lines, and a word on stderr for the pod that fails.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir = std::env::temp_dir().join(format!("kubedog-logread-{}-{}", std::process::id(), cloudauth::now()));
            std::fs::create_dir_all(&dir).unwrap();
            let fake = dir.join("kubectl");
            std::fs::write(&fake, "#!/bin/sh\ncase \"$*\" in *bad*) echo 'boom' >&2; exit 1;; esac\nprintf '[pod/web-1/app] one\\n\\033[31mtwo\\033[0m\\r\\nthree'\n").unwrap();
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
            let k = Kubectl { bin: Some(fake), kubeconfig: None, helm: None, cnpg: None, wsl: None };
            let out = dir.join("out");
            std::fs::create_dir_all(&out).unwrap();
            let part = |name: &str, front: &str| Part { args: vec!["logs".into(), name.into()], front: front.into(), dress: Dress::Drop };
            let s = read_to_file(&k, &[part("web-1", "web-1"), part("bad-2", "web-2")], &out, "x", 1_797_502_530).unwrap();
            assert_eq!(std::fs::read_to_string(&s.path).unwrap(), "web-1 one\nweb-1 two\nweb-1 three\n");
            assert_eq!(s.lines, 3);
            assert_eq!(s.note, "web-2: boom", "what was missing is said, the rest is kept");
            // Nothing came at all: no file, and why.
            let e = read_to_file(&k, &[part("bad-1", "")], &out, "y", 1_797_502_530).err().unwrap();
            assert_eq!(e, "boom");
            assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1, "no empty file is left");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}
