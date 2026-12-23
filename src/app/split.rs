//! Logs, and shells, of two to four ticked pods on one page, the screen divided: 2 side by side, 3 as two on
//! top and one below, 4 as quarters; stacked in a small window. The logs share one set of controls and scroll
//! together by time, or show as one list in time order. Every shell keeps its own input (in `splitshell.rs`).

use super::face::many;
use super::*;
use std::collections::BTreeSet;

/// The most pods on one page.
pub(super) const MOST: usize = 4;

/// What the page shows of the pods.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum SplitKind {
    Logs,
    Shells,
}

/// A pod of the page, with what's needed of its object.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct SplitPod {
    pub sel: Selected,
    pub containers: Vec<String>,
    /// The container a shell opens in.
    pub shell_in: String,
    pub windows: bool,
    /// Its phase, when its object is read ("" when not).
    pub phase: String,
}

/// One line of a pod's log, taken apart.
#[derive(Clone, Debug)]
pub(super) struct SLine {
    /// The container it came from, when kubectl said ("--prefix").
    pub from: String,
    /// kubectl's timestamp as written, "" without one.
    pub stamp: String,
    /// The same in nanoseconds since 1970.
    pub at: Option<i64>,
    pub body: String,
    pub level: Level,
    /// The whole line in small letters, for the filter.
    low: String,
}

pub(super) struct LogPart {
    pub pod: SplitPod,
    /// "" for all containers.
    pub container: String,
    id: u64,
    child: Option<Child>,
    pub lines: Vec<SLine>,
    pub counts: HashMap<Level, usize>,
    pub dropped: usize,
    pub running: bool,
    /// What kubectl said went wrong: kept apart from the lines, so a filter or Clear never hides it.
    pub error: Option<String>,
    /// Bumped when lines go other than by new ones coming (Clear, a new start, old ones dropped).
    gen: u64,
    /// The first line shown, of the filtered ones, the last time it was drawn.
    top: usize,
    goto: Option<Goto>,
    /// (gen, lines) and the lines in time order, for a pod whose containers kubectl gives one after the other.
    order: ((u64, usize), Vec<u32>),
    /// Lines marked to come back to, and opened to all their fields (memory only, with this log).
    pub marks: logfields::Marks,
}

impl Drop for LogPart {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Where a part scrolls to, to show the same moment as the part that was scrolled.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Goto {
    Line(usize),
    End,
}

pub(super) struct Split {
    pub kind: SplitKind,
    pub logs: Vec<LogPart>,
    pub shells: Vec<splitshell::ShellPart>,
    /// A part shown full size.
    pub full: Option<usize>,
    /// All lines in one list.
    pub merged: bool,
    /// Scrolling one part scrolls the others to the same moment.
    pub together: bool,
    /// The shell that gets what's typed; None: none.
    pub focus: Option<usize>,
    /// Back was asked for while shells still run: the page asks first.
    pub leaving: bool,
    /// (gen, lines) of each part, and the merged order for that.
    merge: (Vec<(u64, usize)>, Vec<(u8, u32)>),
}

impl Split {
    pub(super) fn new(kind: SplitKind) -> Self {
        Split { kind, logs: vec![], shells: vec![], full: None, merged: false, together: true, focus: None, leaving: false, merge: (vec![], vec![]) }
    }
    pub(super) fn len(&self) -> usize {
        match self.kind {
            SplitKind::Logs => self.logs.len(),
            SplitKind::Shells => self.shells.len(),
        }
    }
    pub(super) fn pods(&self) -> Vec<&SplitPod> {
        match self.kind {
            SplitKind::Logs => self.logs.iter().map(|p| &p.pod).collect(),
            SplitKind::Shells => self.shells.iter().map(|p| &p.pod).collect(),
        }
    }
    /// For the way back: what the page is.
    pub(super) fn key(&self) -> String {
        format!("{:?}:{}", self.kind, self.pods().iter().map(|p| p.sel.key()).collect::<Vec<_>>().join(","))
    }
}

// ---------- deciding ----------

/// Whether this many pods can go on one page (at most four are taken: the last ones ticked).
pub(super) fn count_ok(n: usize) -> Result<(), String> {
    match n {
        0 | 1 => Err("Tick 2 to 4 pods to see them side by side.".into()),
        _ => Ok(()),
    }
}

/// A click on a row's Logs or Shell button: does it open the ticked pods side by side, and how many? Only when that
/// row is one of the ticked ones and 2 or more are ticked (then the last four ticked); else it opens its own pod.
pub(super) fn takes_all(pods: bool, row_ticked: bool, ticked: usize) -> Option<usize> {
    (pods && row_ticked && ticked >= 2).then_some(ticked.min(MOST))
}

/// Where each part goes, as (left, top, right, bottom) in parts of the room (0 to 1). Stacked: one below the
/// other, in a page that scrolls.
pub(super) fn places(n: usize, stacked: bool) -> Vec<[f32; 4]> {
    if stacked || n == 1 {
        return (0..n).map(|i| [0.0, i as f32 / n as f32, 1.0, (i + 1) as f32 / n as f32]).collect();
    }
    match n {
        2 => vec![[0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 1.0, 1.0]],
        3 => vec![[0.0, 0.0, 0.5, 0.5], [0.5, 0.0, 1.0, 0.5], [0.0, 0.5, 1.0, 1.0]],
        _ => vec![[0.0, 0.0, 0.5, 0.5], [0.5, 0.0, 1.0, 0.5], [0.0, 0.5, 0.5, 1.0], [0.5, 0.5, 1.0, 1.0]],
    }
}

/// Whether the parts would be too small to read divided, in a room this big (all in the same units).
pub(super) fn stacked(n: usize, w: f32, h: f32, min_w: f32, min_h: f32) -> bool {
    if n < 2 {
        return false;
    }
    let pw = w / 2.0;
    let ph = if n == 2 { h } else { h / 2.0 };
    pw < min_w || ph < min_h
}

/// The parts of the room, as rectangles, with a gap between them.
fn rects(room: egui::Rect, n: usize, stacked: bool, gap: f32) -> Vec<egui::Rect> {
    places(n, stacked)
        .into_iter()
        .map(|[l, t, r, b]| {
            let at = |x: f32, y: f32| egui::pos2(room.left() + room.width() * x, room.top() + room.height() * y);
            let mut rr = egui::Rect::from_min_max(at(l, t), at(r, b));
            if l > 0.0 {
                rr.min.x += gap / 2.0;
            }
            if r < 1.0 {
                rr.max.x -= gap / 2.0;
            }
            if t > 0.0 {
                rr.min.y += gap / 2.0;
            }
            if b < 1.0 {
                rr.max.y -= gap / 2.0;
            }
            rr
        })
        .collect()
}

/// kubectl's moment ("2026-11-29T10:00:00.123456789Z", or with "+01:00") in nanoseconds since 1970.
pub(super) fn moment(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || b[10] != b'T' || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let num = |a: usize, z: usize| -> Option<i64> { s.get(a..z).filter(|x| x.bytes().all(|c| c.is_ascii_digit())).and_then(|x| x.parse().ok()) };
    let (y, mo, d, h, mi, se) = (num(0, 4)?, num(5, 7)?, num(8, 10)?, num(11, 13)?, num(14, 16)?, num(17, 19)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || se > 60 {
        return None;
    }
    let mut rest = &s[19..];
    let mut nanos = 0i64;
    if let Some(f) = rest.strip_prefix('.') {
        let digits = f.bytes().take_while(|c| c.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        let mut frac: String = f[..digits].chars().take(9).collect();
        while frac.len() < 9 {
            frac.push('0');
        }
        nanos = frac.parse().ok()?;
        rest = &f[digits..];
    }
    let off = match rest {
        "Z" | "z" => 0,
        r if r.len() == 6 && (r.starts_with('+') || r.starts_with('-')) && &r[3..4] == ":" => {
            let hh: i64 = r[1..3].parse().ok()?;
            let mm: i64 = r[4..6].parse().ok()?;
            let o = (hh * 60 + mm) * 60;
            if r.starts_with('-') {
                -o
            } else {
                o
            }
        }
        _ => return None,
    };
    // Days since 1970 of a date (Howard Hinnant's way).
    let yy = if mo <= 2 { y - 1 } else { y };
    let era = yy.div_euclid(400);
    let yoe = yy - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 86_400 + h * 3600 + mi * 60 + se) - off) * 1_000_000_000 + nanos)
}

/// A line as kubectl writes it with `--prefix` and `--timestamps`, taken apart.
pub(super) fn sline(raw: &str) -> SLine {
    let text = logparse::strip_ansi(raw);
    let mut rest = text.as_str();
    let mut from = String::new();
    if rest.starts_with("[pod/") {
        if let Some((p, after)) = rest.split_once("] ") {
            from = p.rsplit('/').next().unwrap_or("").to_string();
            rest = after;
        }
    }
    let (first, after) = rest.split_once(' ').unwrap_or((rest, ""));
    let (stamp, at) = match moment(first) {
        Some(t) => {
            rest = after;
            (first.to_string(), Some(t))
        }
        None => (String::new(), None),
    };
    let level = logparse::level_of(rest);
    SLine { from, stamp, at, body: rest.to_string(), level, low: text.to_lowercase() }
}

/// Whether a line passes the filter (in small letters) and the levels.
pub(super) fn passes(l: &SLine, hidden: &HashSet<Level>, filter: &str) -> bool {
    !hidden.contains(&l.level) && (filter.is_empty() || l.low.contains(filter))
}

/// The time of every line, a line without one taking the time of the line before it.
fn carried(times: impl Iterator<Item = Option<i64>>) -> Vec<i64> {
    let mut last = i64::MIN;
    times
        .map(|t| {
            if let Some(t) = t {
                last = t;
            }
            last
        })
        .collect()
}

/// The lines of several pods in one list, in time order: (part, line). A line without a time stays after the
/// line before it in its own pod; lines at the same moment keep the order of the parts.
pub(super) fn merge(parts: &[&[SLine]]) -> Vec<(u8, u32)> {
    // Each part in time order first (kubectl gives one container after the other); a stable sort keeps a line
    // without a time after its own.
    let order: Vec<Vec<(i64, u32)>> = parts
        .iter()
        .map(|p| {
            let mut v: Vec<(i64, u32)> = carried(p.iter().map(|l| l.at)).into_iter().zip(0u32..).collect();
            if v.windows(2).any(|w| w[1].0 < w[0].0) {
                v.sort_by_key(|x| x.0);
            }
            v
        })
        .collect();
    let mut at = vec![0usize; parts.len()];
    let mut out = Vec::with_capacity(parts.iter().map(|p| p.len()).sum());
    loop {
        let mut best: Option<usize> = None;
        for (i, t) in order.iter().enumerate() {
            if at[i] < t.len() && best.map(|b| t[at[i]].0 < order[b][at[b]].0).unwrap_or(true) {
                best = Some(i);
            }
        }
        let Some(b) = best else { break };
        out.push((b as u8, order[b][at[b]].1));
        at[b] += 1;
    }
    out
}

/// Which line of a part shows a moment: the latest one at or before it (a line without a time goes with the one
/// before it, so the first of those), else the first line. Times may go back within a part (kubectl gives one
/// container after the other).
pub(super) fn line_at(times: &[Option<i64>], t: i64) -> usize {
    let c = carried(times.iter().copied());
    let mut best: Option<usize> = None;
    for (k, v) in c.iter().enumerate() {
        if *v <= t && best.map(|b| *v > c[b]).unwrap_or(true) {
            best = Some(k);
        }
    }
    best.unwrap_or(0)
}

/// Short names that tell the pods apart: the end of each name, as much as needed. The same name in several
/// namespaces or clusters gets those in front. (cluster, namespace, name)
pub(super) fn short_names(pods: &[(String, String, String)]) -> Vec<String> {
    let parts: Vec<Vec<&str>> = pods.iter().map(|p| p.2.split('-').collect()).collect();
    let tail = |p: &Vec<&str>, k: usize| p[p.len().saturating_sub(k)..].join("-");
    (0..pods.len())
        .map(|i| {
            let twins: Vec<usize> = (0..pods.len()).filter(|j| *j != i && pods[*j].2 == pods[i].2).collect();
            if !twins.is_empty() {
                let ns = twins.iter().any(|j| pods[*j].1 != pods[i].1);
                let ctx = twins.iter().any(|j| pods[*j].0 != pods[i].0);
                return format!("{}{}{}", if ctx { format!("{}:", ctx_label(&pods[i].0)) } else { String::new() }, if ns { format!("{}/", pods[i].1) } else { String::new() }, pods[i].2);
            }
            // The fewest parts from the end that no other pod's end is.
            (1..=parts[i].len())
                .map(|k| tail(&parts[i], k))
                .find(|t| (0..pods.len()).all(|j| j == i || tail(&parts[j], t.split('-').count()) != *t))
                .unwrap_or_else(|| pods[i].2.clone())
        })
        .collect()
}

/// The arguments for one pod's log: always with timestamps (shown or not), so the parts can be lined up by time.
/// How many logs kubectl may follow at once: a pod's containers (init ones included), or a workload's pods (up
/// to 20, as before) times their containers.
pub(super) fn log_streams(workload: bool, all_containers: bool) -> usize {
    match (workload, all_containers) {
        (false, _) => 50,
        (true, false) => 20,
        (true, true) => 200,
    }
}

pub(super) fn log_args(pod: &Selected, container: &str, p: &LogPrefs, follow: bool) -> Vec<String> {
    log_args_since(pod, container, p, p.since, follow)
}

/// The same, for another choice of the Since box than the page's (a download reads again with its own).
pub(super) fn log_args_since(pod: &Selected, container: &str, p: &LogPrefs, since: &str, follow: bool) -> Vec<String> {
    let mut args: Vec<String> = vec!["--context".into(), pod.ctx.clone(), "-n".into(), pod.ns.clone(), "logs".into(), pod.name.clone()];
    if container.is_empty() {
        // kubectl follows at most 5 logs at once unless told otherwise: a pod with six containers would be refused.
        args.push(format!("--max-log-requests={}", log_streams(false, true)));
        args.push("--all-containers".into());
        args.push("--prefix".into());
    } else {
        args.push("-c".into());
        args.push(container.to_string());
    }
    args.extend(since_args(since));
    if follow && p.follow && !p.previous {
        args.push("-f".into());
    }
    args.push("--timestamps".into());
    if p.previous {
        args.push("--previous".into());
    }
    args
}

/// A colour of each part's own; not the colours of the levels.
pub(super) fn part_color(i: usize) -> Color32 {
    let dark = palette().dark;
    let l: [(u8, u8, u8); 4] = if dark { [(110, 165, 255), (190, 140, 255), (60, 205, 190), (245, 125, 190)] } else { [(30, 100, 215), (125, 70, 205), (0, 128, 118), (190, 40, 125)] };
    let (r, g, b) = l[i % 4];
    Color32::from_rgb(r, g, b)
}

// ---------- the page ----------

impl KubedogApp {
    /// The last four ticked in the pod list, in the order of the list (ticked ones the filter hides last).
    fn ticked_pods(&self) -> Vec<SplitPod> {
        let last = self.picks.latest(MOST);
        let mut keys: Vec<picks::Key3> = self.picks.shown.iter().filter(|k| last.contains(k)).cloned().collect();
        keys.extend(last.iter().filter(|k| !keys.contains(k)).cloned().collect::<Vec<_>>());
        keys.into_iter()
            .map(|k| {
                let sel = Selected { ctx: k.0, kind: Kind::Pods, ns: k.1, name: k.2 };
                let o = self.object_of(&sel);
                let containers: Vec<String> = o.as_ref().and_then(|o| o["spec"]["containers"].as_array()).map(|l| l.iter().filter_map(|c| c["name"].as_str().map(String::from)).collect()).unwrap_or_default();
                let shell_in = o.as_ref().and_then(|o| o["metadata"]["annotations"]["kubectl.kubernetes.io/default-container"].as_str().map(String::from)).or_else(|| containers.first().cloned()).unwrap_or_default();
                let windows = o.as_ref().map(|o| o["spec"]["nodeSelector"]["kubernetes.io/os"] == "windows").unwrap_or(false);
                let phase = o.as_ref().and_then(|o| o["status"]["phase"].as_str()).unwrap_or("").to_string();
                SplitPod { sel, containers, shell_in, windows, phase }
            })
            .collect()
    }

    /// How many pods a row's Logs or Shell button opens side by side, when it opens all the ticked ones.
    pub(super) fn row_takes_all(&self, ctx: &str, kind: Kind, ns: &str, name: &str) -> Option<usize> {
        if kind != Kind::Pods || self.picks.set.len() < 2 {
            return None;
        }
        takes_all(true, self.picks.on(&(ctx.to_string(), ns.to_string(), name.to_string())), self.picks.set.len())
    }

    /// "Logs" or "Shells" for what's ticked; more than four: the last four ticked. The ticks go as it opens, so
    /// none are left when the page is left.
    pub(super) fn open_split(&mut self, kind: SplitKind) {
        let pods = self.ticked_pods();
        if let Err(e) = count_ok(pods.len()) {
            return self.toast(e, true);
        }
        if self.screenshot.is_none() {
            self.picks.clear();
        }
        match kind {
            SplitKind::Logs => {
                let mut s = Split::new(SplitKind::Logs);
                for p in pods {
                    s.logs.push(LogPart { pod: p, container: String::new(), id: 0, child: None, lines: vec![], counts: HashMap::new(), dropped: 0, running: false, error: None, gen: 0, top: 0, goto: None, order: ((u64::MAX, 0), vec![]), marks: Default::default() });
                }
                self.split = Some(s);
                for i in 0..self.split.as_ref().map(|s| s.logs.len()).unwrap_or(0) {
                    self.split_start(i);
                }
            }
            SplitKind::Shells => self.shells_for(pods),
        }
    }

    /// (Re)start one part's log.
    fn split_start(&mut self, i: usize) {
        let id = self.next_id;
        self.next_id += 1;
        let follow = self.screenshot.is_none();
        let demo = self.demo;
        let Some(part) = self.split.as_mut().and_then(|s| s.logs.get_mut(i)) else { return };
        if let Some(mut c) = part.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
        part.id = id;
        part.lines.clear();
        part.counts.clear();
        part.dropped = 0;
        part.marks.clear();
        part.error = None;
        part.gen += 1;
        part.top = 0;
        part.goto = None;
        part.running = false;
        if demo {
            for l in demo_logs() {
                Self::split_push(part, &l.text);
            }
            return;
        }
        let args = log_args(&part.pod.sel, &part.container, &self.log_prefs, follow);
        let rp = {
            let c = self.egui_ctx.clone();
            move || c.request_repaint()
        };
        match self.kubectl.spawn_stream(&args, id, self.stream_tx.clone(), rp) {
            Ok(c) => {
                part.child = Some(c);
                part.running = true;
            }
            Err(e) => part.error = Some(e),
        }
    }

    fn split_push(part: &mut LogPart, raw: &str) {
        let l = sline(raw);
        *part.counts.entry(l.level).or_default() += 1;
        part.lines.push(l);
        if part.lines.len() > MAX_LOG_LINES {
            let cut = MAX_LOG_LINES / 10;
            for l in part.lines.drain(0..cut) {
                if let Some(n) = part.counts.get_mut(&l.level) {
                    *n = n.saturating_sub(1);
                }
            }
            part.dropped += cut;
            part.marks.forget_before(part.dropped);
            part.gen += 1;
        }
    }

    /// A line of a part's log; false: not one of them.
    pub(super) fn split_line(&mut self, id: u64, line: &str, err: bool) -> bool {
        let Some(part) = self.split.as_mut().and_then(|s| s.logs.iter_mut().find(|p| p.id == id && p.id != 0)) else { return false };
        if err {
            let e = part.error.get_or_insert_with(String::new);
            if e.lines().count() < 6 {
                if !e.is_empty() {
                    e.push('\n');
                }
                e.push_str(logparse::strip_ansi(line).trim());
            }
        } else {
            Self::split_push(part, line);
        }
        true
    }

    pub(super) fn split_ended(&mut self, id: u64) -> bool {
        let Some(part) = self.split.as_mut().and_then(|s| s.logs.iter_mut().find(|p| p.id == id && p.id != 0)) else { return false };
        part.running = false;
        if let Some(mut c) = part.child.take() {
            let _ = c.wait();
        }
        true
    }

    /// Back from the page. Shells that still run end with it, so that's asked first.
    pub(super) fn split_close(&mut self) {
        let alive = self.split.as_ref().map(|s| s.shells.iter().filter(|p| p.dock.tabs().0.first().map(|t| t.1).unwrap_or(false)).count()).unwrap_or(0);
        match self.split.as_mut() {
            // Only "End them and go back" ends shells that run; Back again only asks again.
            Some(s) if alive > 0 => {
                s.leaving = true;
                s.focus = None;
            }
            _ => self.split = None,
        }
    }

    /// Logs side by side go when a cluster of one of their pods is no longer open. Shells stay: they end only
    /// when asked (their titles then name their cluster).
    pub(super) fn split_keep_clusters(&mut self) {
        if self.split.as_ref().map(|s| s.kind == SplitKind::Logs && s.pods().iter().any(|p| !self.active.contains(&p.sel.ctx))).unwrap_or(false) {
            self.split = None;
        }
    }

    /// Whether the divided page is drawn instead of the pod list.
    pub(super) fn split_shown(&self) -> bool {
        self.split.is_some() && self.view == View::Resource(Kind::Pods) && self.selected.is_none()
    }

    /// For pictures: every part has lines, or has ended.
    pub(super) fn split_ready(&self) -> bool {
        self.split.as_ref().map(|s| s.logs.iter().all(|p| !p.running || !p.lines.is_empty())).unwrap_or(true)
    }

    /// For pictures: KUBEDOG_SHOT_SPLIT=logs|merged|full|shells|leave, with KUBEDOG_SHOT_PICK ticking the pods.
    pub(super) fn split_shot(&mut self) {
        if self.screenshot.is_none() || self.split.is_some() || self.shot_opened || self.view != View::Resource(Kind::Pods) || self.picks.set.len() < 2 {
            return;
        }
        let Ok(w) = std::env::var("KUBEDOG_SHOT_SPLIT") else { return };
        // Every cluster's pods first.
        if self.is_loading() || self.active.iter().any(|c| self.lists.get(&Self::list_key(c, Kind::Pods)).map(|l| l.fetched.is_none()).unwrap_or(true)) {
            return;
        }
        self.shot_opened = true;
        match w.as_str() {
            "shells" | "leave" => {
                let pods = self.ticked_pods();
                if count_ok(pods.len()).is_ok() {
                    self.split = Some(splitshell::pictures(pods));
                    if w == "leave" {
                        self.split_close();
                    }
                }
            }
            _ => {
                self.open_split(SplitKind::Logs);
                if let Some(s) = self.split.as_mut() {
                    s.merged = w == "merged";
                    s.full = if w == "full" { Some(0) } else { None };
                }
            }
        }
    }

    pub(super) fn split_view(&mut self, ui: &mut Ui) {
        let Some(kind) = self.split.as_ref().map(|s| s.kind) else { return };
        let n = self.split.as_ref().map(|s| s.len()).unwrap_or(0);
        let ctxs: BTreeSet<String> = self.split.as_ref().map(|s| s.pods().iter().map(|p| p.sel.ctx.clone()).collect()).unwrap_or_default();
        ui.horizontal(|ui| {
            let tip = if kind == SplitKind::Shells { "Back to the pods: the shells end" } else { "Back to the pods (Esc)" };
            if back_button(ui).on_hover_text(tip).clicked() {
                self.split_close();
            }
            let what = match kind {
                SplitKind::Logs => format!("Logs of {n} pods"),
                SplitKind::Shells => format!("Shells in {n} pods"),
            };
            ui.label(RichText::new(what).size(z(17.0)).strong().color(TEXT_DEFAULT()));
            let cl = if ctxs.len() > 1 { format!("{} clusters", ctxs.len()) } else { ctxs.iter().next().map(|c| ctx_label(c)).unwrap_or_default() };
            ui.label(RichText::new(cl).size(z(12.0)).color(TEXT_SUBTLE()));
            if kind == SplitKind::Shells {
                ui.add_space(u(12.0));
                if text_size_buttons(ui, &mut self.prefs.term_size, TERM_SIZES, false) {
                    self.save();
                }
            }
            if kind == SplitKind::Logs {
                ui.add_space(u(12.0));
                if let Some(s) = self.split.as_mut() {
                    let mut m = s.merged;
                    if ui.selectable_label(!m, "Side by side").on_hover_text("A part of the page for each pod").clicked() {
                        m = false;
                    }
                    if ui.selectable_label(m, "Merged").on_hover_text("All lines in one list, in time order").clicked() {
                        m = true;
                    }
                    s.merged = m;
                }
            }
        });
        if self.split.is_none() {
            return;
        }
        if self.split.as_ref().map(|s| s.leaving).unwrap_or(false) {
            let alive = self.split.as_ref().map(|s| s.shells.iter().filter(|p| p.dock.tabs().0.first().map(|t| t.1).unwrap_or(false)).count()).unwrap_or(0);
            let (mut go, mut stay) = (false, false);
            Frame::new().fill(WARNING().gamma_multiply(0.12)).stroke(Stroke::new(1.0, WARNING().gamma_multiply(0.5))).corner_radius(CornerRadius::same(6)).inner_margin(Margin::symmetric(10, 6)).show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(format!("Going back ends {} that still run here.", many(alive as i64, "shell"))).size(z(13.0)).color(TEXT_DEFAULT()));
                    go = button(ui, "End them and go back", false, true);
                    stay = button(ui, "Stay", true, false);
                });
            });
            if go {
                self.split = None;
                return;
            }
            if stay {
                if let Some(s) = self.split.as_mut() {
                    s.leaving = false;
                }
            }
        }
        ui.add_space(4.0);
        match kind {
            // The cluster in every title when several are open, or when one of theirs no longer is.
            SplitKind::Logs => self.split_logs(ui, ctxs.len() > 1 || self.active.len() > 1 || ctxs.iter().any(|c| !self.active.contains(c))),
            SplitKind::Shells => self.split_shells(ui, ctxs.len() > 1 || self.active.len() > 1 || ctxs.iter().any(|c| !self.active.contains(c))),
        }
    }

    /// The parts of the page in their places; `draw(app, ui, i, small)` draws one.
    /// `wheel`: whether the mouse wheel scrolls the stacked page (not over shells, whose wheel is their own).
    pub(super) fn split_room(&mut self, ui: &mut Ui, n: usize, full: Option<usize>, wheel: bool, mut draw: impl FnMut(&mut Self, &mut Ui, usize)) {
        let room = ui.available_rect_before_wrap();
        let room = egui::Rect::from_min_max(room.min, egui::pos2(room.right(), room.bottom() - u(8.0)));
        let gap = u(8.0);
        if let Some(i) = full.filter(|i| *i < n) {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(room).layout(Layout::top_down(Align::Min)));
            child.push_id(("split-part", i), |ui| draw(self, ui, i));
            ui.advance_cursor_after_rect(room);
            return;
        }
        let f = factor();
        if stacked(n, room.width() / f, room.height() / f, 380.0, 170.0) {
            let h = u(300.0).max(room.height() / n as f32);
            egui::ScrollArea::vertical().id_salt("split-stack").auto_shrink([false, false]).scroll_source(egui::scroll_area::ScrollSource { mouse_wheel: wheel, ..Default::default() }).show(ui, |ui| {
                for i in 0..n {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), Sense::hover());
                    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::top_down(Align::Min)));
                    child.push_id(("split-part", i), |ui| draw(self, ui, i));
                    ui.add_space(gap);
                }
            });
            return;
        }
        for (i, r) in rects(room, n, false, gap).into_iter().enumerate() {
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r).layout(Layout::top_down(Align::Min)));
            child.push_id(("split-part", i), |ui| draw(self, ui, i));
        }
        ui.advance_cursor_after_rect(room);
    }

    /// A part's frame and title: its colour, pod, namespace, cluster; a click on the title makes it full size
    /// and back. `extra` draws on the right of the title. Returns the room under the title.
    pub(super) fn split_title(&mut self, ui: &mut Ui, i: usize, pod: &SplitPod, clusters: bool, focused: bool, extra: impl FnOnce(&mut Self, &mut Ui)) -> egui::Rect {
        let col = part_color(i);
        let rect = ui.max_rect();
        let stroke = if focused { Stroke::new(u(2.0), col) } else { Stroke::new(1.0, BORDER_SUBTLE()) };
        ui.painter().rect(rect, CornerRadius::same(7), BG_CARD(), stroke, egui::StrokeKind::Inside);
        let th = u(28.0);
        let title = egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), rect.top() + th));
        let full = self.split.as_ref().map(|s| s.full.is_some()).unwrap_or(false);
        let resp = ui.interact(title, ui.id().with("title"), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(if full { "Back to all of them" } else { "Full size" });
        if resp.hovered() {
            ui.painter().rect_filled(title.shrink(1.0), CornerRadius { nw: 7, ne: 7, sw: 0, se: 0 }, col.gamma_multiply(0.08));
        }
        ui.painter().rect_filled(egui::Rect::from_min_size(title.min + egui::vec2(u(1.0), u(1.0)), egui::vec2(u(4.0), th - u(2.0))), CornerRadius { nw: 6, ne: 0, sw: 0, se: 0 }, col);
        let room = title.shrink2(egui::vec2(u(10.0), 0.0));
        // What's on the right first, at most half: the name gets the rest. Its words aren't selectable, so a
        // click on them is a click on the title.
        let mut right = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_max(egui::pos2(room.center().x, room.top()), room.max)).layout(Layout::right_to_left(Align::Center)));
        right.style_mut().interaction.selectable_labels = false;
        right.spacing_mut().item_spacing.x = u(6.0);
        right.set_clip_rect(right.max_rect().intersect(ui.clip_rect()));
        extra(self, &mut right);
        // (What didn't fit runs past the half: it's cut, and doesn't count.)
        let used = right.min_rect().width().min(room.width() / 2.0);
        let mut inside = ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_min_max(room.min, egui::pos2(room.right() - used - u(10.0), room.bottom()))).layout(Layout::left_to_right(Align::Center)));
        inside.style_mut().interaction.selectable_labels = false;
        inside.set_clip_rect(inside.max_rect().intersect(ui.clip_rect()));
        inside.spacing_mut().item_spacing.x = u(6.0);
        inside.label(RichText::new(format!("{}", i + 1)).size(z(12.0)).strong().color(col));
        let name_w = inside.available_width().max(u(40.0));
        let tip = format!("{}/{}{}", pod.sel.ns, pod.sel.name, if clusters { format!(" · {}", ctx_label(&pod.sel.ctx)) } else { String::new() });
        inside.scope(|ui| {
            ui.set_max_width(name_w);
            ui.add(egui::Label::new(RichText::new(&pod.sel.name).size(z(13.0)).strong().color(TEXT_DEFAULT())).truncate()).on_hover_text(&tip);
            ui.add(egui::Label::new(RichText::new(&pod.sel.ns).size(z(11.5)).color(TEXT_SUBTLE())).truncate());
            if clusters {
                let (d, _) = ui.allocate_exact_size(egui::vec2(u(8.0), u(8.0)), Sense::hover());
                ui.painter().circle_filled(d.center(), u(3.5), context_color(&pod.sel.ctx));
                ui.add(egui::Label::new(RichText::new(ctx_label(&pod.sel.ctx)).size(z(11.5)).color(TEXT_SUBTLE())).truncate());
            }
        });
        if resp.clicked() {
            if let Some(s) = self.split.as_mut() {
                s.full = if s.full.is_some() { None } else { Some(i) };
            }
        }
        egui::Rect::from_min_max(egui::pos2(rect.left() + u(6.0), title.bottom() + u(2.0)), rect.max - egui::vec2(u(6.0), u(6.0)))
    }

    fn split_logs(&mut self, ui: &mut Ui, clusters: bool) {
        let mut restart = false;
        let mut resized = false;
        let mut copied: Option<(usize, usize)> = None;
        let mut clear = false;
        let mut save: Option<logsave::Pick> = None;
        let merged = self.split.as_ref().map(|s| s.merged).unwrap_or(false);
        // The controls for all of them.
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("split-since").height(u(900.0)).selected_text(since_label(self.log_prefs.since)).show_ui(ui, |ui| {
                for t in SINCE_CHOICES {
                    if ui.selectable_value(&mut self.log_prefs.since, t, since_label(t)).clicked() {
                        restart = true;
                    }
                }
            })
            .response
            .on_hover_text("How far back to read");
            // kubectl counts lines per container: so many of each pod, more with several containers.
            if since_lines(self.log_prefs.since).is_some() {
                ui.label(RichText::new("of each pod and container").size(z(12.0)).color(TEXT_SUBTLE()));
            }
            save = self.log_download_button(ui, true);
            restart |= ui.checkbox(&mut self.log_prefs.follow, "Follow").changed();
            ui.checkbox(&mut self.log_prefs.timestamps, "Timestamps (UTC)");
            ui.checkbox(&mut self.log_prefs.source, "Container names").on_hover_text("Which container a line is from, in front of it, for pods with several: [app]. Hidden, it isn't searched or copied either.");
            restart |= ui.checkbox(&mut self.log_prefs.previous, "Previous").on_hover_text("Logs of the previous, crashed containers").changed();
            ui.checkbox(&mut self.log_prefs.wrap, "Wrap");
            ui.checkbox(&mut self.log_prefs.fields, "Fields").on_hover_text(logfields::FIELDS_TIP);
            resized = text_size_buttons(ui, &mut self.prefs.log_size, LOG_SIZES, false);
            if !merged {
                if let Some(s) = self.split.as_mut() {
                    ui.checkbox(&mut s.together, "Scroll together").on_hover_text("Scrolling one part moves the others to the same moment");
                }
            }
        });
        if resized {
            self.save();
        }
        ui.horizontal(|ui| {
            let (n, live) = self.split.as_ref().map(|s| (s.logs.iter().map(|p| p.lines.len()).sum::<usize>(), s.logs.iter().filter(|p| p.running).count())).unwrap_or((0, 0));
            self.log_filter_box(ui, "Filter lines of all pods…", 260.0, n);
            if live > 0 {
                ui.label(RichText::new(format!("● {live} live")).color(SUCCESS()).size(z(12.0)));
            }
            if button(ui, "Copy", false, false) {
                copied = Some(self.split_copy(ui.ctx()));
            }
            if button(ui, "Clear", false, false) {
                clear = true;
            }
            // The marked lines of all pods, to go to one.
            let (hide, hidden) = (self.log_hide(), &self.log_prefs.hidden_levels);
            let mut list: Vec<(u8, usize, String, bool)> = vec![];
            if let Some(s) = &self.split {
                let names = short_names(&s.logs.iter().map(|p| (p.pod.sel.ctx.clone(), p.pod.sel.ns.clone(), p.pod.sel.name.clone())).collect::<Vec<_>>());
                for (pi, p) in s.logs.iter().enumerate() {
                    for n in &p.marks.set {
                        if let Some(l) = n.checked_sub(p.dropped).and_then(|k| p.lines.get(k)) {
                            let who = if s.logs.len() > 1 { format!("{} ", names[pi]) } else { String::new() };
                            list.push((pi as u8, *n, format!("{who}{}", logfields::mark_label(&l.body)), passes(l, hidden, &hide)));
                        }
                    }
                }
            }
            let (to, unmark) = logfields::marks_menu(ui, &list);
            self.log_go = to;
            if unmark {
                for p in self.split.iter_mut().flat_map(|s| s.logs.iter_mut()) {
                    p.marks.set.clear();
                }
            }
        });
        // One toggle per level, with the count of all of them.
        let mut counts: HashMap<Level, usize> = HashMap::new();
        for p in self.split.iter().flat_map(|s| s.logs.iter()) {
            for (k, v) in &p.counts {
                *counts.entry(*k).or_default() += v;
            }
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("Levels").size(z(12.0)).color(TEXT_SUBTLE()));
            for lv in Level::ALL {
                let n = counts.get(&lv).copied().unwrap_or(0);
                let on = !self.log_prefs.hidden_levels.contains(&lv);
                let text = RichText::new(format!("{} {n}", lv.label())).size(z(11.5)).color(if on { level_color(lv) } else { TEXT_PLACEHOLDER() });
                if ui.add(egui::Button::new(text).fill(if on { BG_MUTED() } else { Color32::TRANSPARENT }).stroke(Stroke::new(1.0, BORDER_SUBTLE()))).clicked() {
                    if on {
                        self.log_prefs.hidden_levels.insert(lv);
                    } else {
                        self.log_prefs.hidden_levels.remove(&lv);
                    }
                }
            }
            // Lining up by time needs times.
            let s = self.split.as_ref();
            let any = s.map(|s| s.logs.iter().any(|p| !p.lines.is_empty())).unwrap_or(false);
            let timed = s.map(|s| s.logs.iter().any(|p| p.lines.iter().any(|l| l.at.is_some()))).unwrap_or(false);
            let wants = s.map(|s| s.merged || s.together).unwrap_or(false);
            if any && !timed && wants {
                ui.label(RichText::new(if merged { "These lines have no timestamps: the merged list can't put them in time order." } else { "These lines have no timestamps: the parts can't scroll together." }).size(z(11.5)).color(WARNING()));
            }
        });
        if let Some((lines, pods)) = copied {
            self.toast(format!("Copied {} of {}", many(lines as i64, "shown line"), many(pods as i64, "pod")), false);
        }
        if let Some(p) = save {
            self.split_save(p);
        }
        let target = self.split.as_ref().map(|s| s.key()).unwrap_or_default();
        self.log_save_status(ui, &target);
        if clear {
            if let Some(s) = self.split.as_mut() {
                for p in &mut s.logs {
                    p.lines.clear();
                    p.marks.clear();
                    p.counts.clear();
                    p.gen += 1;
                    p.top = 0;
                }
            }
        }
        if restart {
            for i in 0..self.split.as_ref().map(|s| s.logs.len()).unwrap_or(0) {
                self.split_start(i);
            }
        }
        ui.add_space(4.0);
        if merged {
            self.split_merged(ui, clusters);
            return;
        }
        let n = self.split.as_ref().map(|s| s.logs.len()).unwrap_or(0);
        let full = self.split.as_ref().and_then(|s| s.full);
        // Which part was scrolled by hand this time, and to what moment.
        let mut moved: Option<(usize, Goto, Option<i64>)> = None;
        // The lines with the text looked for, of all parts in time order; going to one moves its part there, and
        // the others follow by time when they scroll together.
        let (hide, mark) = (self.log_hide(), self.log_mark());
        let hidden = self.log_prefs.hidden_levels.clone();
        let mut find = std::mem::take(&mut self.log_find);
        if let Some(s) = self.split.as_mut().filter(|_| !mark.is_empty()) {
            s.merge_fresh();
            let hits: Vec<(usize, logfind::Key)> = s.merge.1.iter().copied().filter(|(pi, li)| {
                let l = &s.logs[*pi as usize].lines[*li as usize];
                passes(l, &hidden, &hide) && l.low.contains(&mark)
            }).enumerate().collect();
            if let (Some(_), Some((pi, li))) = (find.turn(&hits, s.stamp()), find.at) {
                let p = &mut s.logs[pi as usize];
                let order = p.shown_order(&hidden, &hide);
                if let Some(row) = order.iter().position(|k| *k == li as usize) {
                    let to = Goto::Line(row.saturating_sub(2));
                    p.goto = Some(to);
                    let t = carried(order[..=row].iter().map(|k| p.lines[*k].at)).last().copied().filter(|t| *t != i64::MIN);
                    moved = Some((pi as usize, to, t));
                }
            }
        }
        self.log_find = find;
        // A marked line asked for: its part goes there (and the others follow, when they scroll together).
        if let (Some((pi, num)), Some(s)) = (self.log_go.take(), self.split.as_mut()) {
            if let Some(p) = s.logs.get_mut(pi as usize) {
                let order = p.shown_order(&hidden, &hide);
                if let Some(row) = num.checked_sub(p.dropped).and_then(|li| order.iter().position(|k| *k == li)) {
                    let to = Goto::Line(row.saturating_sub(2));
                    p.goto = Some(to);
                    let t = carried(order[..=row].iter().map(|k| p.lines[*k].at)).last().copied().filter(|t| *t != i64::MIN);
                    moved = Some((pi as usize, to, t));
                }
            }
        }
        self.split_room(ui, n, full, true, |app, ui, i| {
            if let Some(m) = app.split_part(ui, i, clusters) {
                moved = Some((i, m.0, m.1));
            }
        });
        let together = self.split.as_ref().map(|s| s.together).unwrap_or(false);
        if let (true, Some((from, g, t))) = (together, moved) {
            let hidden = self.log_prefs.hidden_levels.clone();
            let filter = self.log_hide();
            if let Some(s) = self.split.as_mut() {
                for (j, p) in s.logs.iter_mut().enumerate() {
                    if j == from {
                        continue;
                    }
                    p.goto = match (g, t) {
                        (Goto::End, _) => Some(Goto::End),
                        (_, Some(t)) => {
                            let times: Vec<Option<i64>> = p.shown_order(&hidden, &filter).into_iter().map(|k| p.lines[k].at).collect();
                            if times.iter().any(|x| x.is_some()) {
                                Some(Goto::Line(line_at(&times, t)))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    };
                }
            }
        }
    }

    /// (lines shown, lines with the filter's text) of all the pods, for the Download menu.
    pub(super) fn split_save_counts(&self) -> (usize, usize) {
        let Some(s) = &self.split else { return (0, 0) };
        let hidden = &self.log_prefs.hidden_levels;
        let (hide, mark) = (self.log_hide(), self.log_mark());
        let count = |f: &str| s.logs.iter().flat_map(|p| p.lines.iter()).filter(|l| passes(l, hidden, f)).count();
        (count(&hide), if mark.is_empty() { 0 } else { count(&mark) })
    }

    /// The lines of a file of what's shown, a pod's short name in front of each: in time order when the pods are
    /// merged, else pod after pod. `filter` (in small letters) hides the lines without it.
    fn split_save_lines(&self, filter: &str) -> Vec<String> {
        let Some(s) = &self.split else { return vec![] };
        let hidden = &self.log_prefs.hidden_levels;
        let (ts, src) = (self.log_prefs.timestamps, self.log_prefs.source);
        let names = short_names(&s.logs.iter().map(|p| (p.pod.sel.ctx.clone(), p.pod.sel.ns.clone(), p.pod.sel.name.clone())).collect::<Vec<_>>());
        let mut out = vec![];
        if s.merged {
            let parts: Vec<&[SLine]> = s.logs.iter().map(|p| p.lines.as_slice()).collect();
            for (pi, li) in merge(&parts) {
                let (p, l) = (&s.logs[pi as usize], &s.logs[pi as usize].lines[li as usize]);
                if passes(l, hidden, filter) {
                    out.push(format!("{} {}", names[pi as usize], shown_text(l, ts, src && p.many_containers())));
                }
            }
        } else {
            for (pi, p) in s.logs.iter().enumerate() {
                for k in p.shown_order(hidden, filter) {
                    out.push(format!("{} {}", names[pi], shown_text(&p.lines[k], ts, src && p.many_containers())));
                }
            }
        }
        out
    }

    /// A click on the Download menu of the pods side by side: one file, a pod's name in front of every line.
    pub(super) fn split_save(&mut self, pick: logsave::Pick) {
        let Some(s) = &self.split else { return };
        let (target, pods): (String, Vec<&str>) = (s.key(), s.logs.iter().map(|p| p.pod.sel.name.as_str()).collect());
        let stem = logsave::stem(&pods, "");
        let source = match pick {
            logsave::Pick::Shown => logsave::Source::Lines(self.split_save_lines(&self.log_hide())),
            logsave::Pick::Filtered => logsave::Source::Lines(self.split_save_lines(&self.log_mark())),
            logsave::Pick::Cluster(choice) => {
                let names = short_names(&s.logs.iter().map(|p| (p.pod.sel.ctx.clone(), p.pod.sel.ns.clone(), p.pod.sel.name.clone())).collect::<Vec<_>>());
                let (ts, src) = (self.log_prefs.timestamps, self.log_prefs.source);
                logsave::Source::Read(
                    s.logs
                        .iter()
                        .zip(names)
                        .map(|(p, front)| {
                            let mut args = log_args_since(&p.pod.sel, &p.container, &self.log_prefs, choice, false);
                            // The page always reads with times, to line the pods up; the file has them when they're shown.
                            if !ts {
                                args.retain(|a| a != "--timestamps");
                            }
                            logsave::Part { args, front, dress: if src && p.many_containers() { logsave::Dress::Container } else { logsave::Dress::Drop } }
                        })
                        .collect(),
                )
            }
        };
        self.log_save_run(target, stem, pick, source);
    }

    /// What's shown, as text: per pod, or in the merged order. (lines, pods)
    fn split_copy(&self, ctx: &egui::Context) -> (usize, usize) {
        let Some(s) = &self.split else { return (0, 0) };
        let hidden = &self.log_prefs.hidden_levels;
        let filter = self.log_hide();
        let ts = self.log_prefs.timestamps;
        let src = self.log_prefs.source;
        let mut out: Vec<String> = vec![];
        let mut count = 0;
        if s.merged {
            let names = short_names(&s.logs.iter().map(|p| (p.pod.sel.ctx.clone(), p.pod.sel.ns.clone(), p.pod.sel.name.clone())).collect::<Vec<_>>());
            let parts: Vec<&[SLine]> = s.logs.iter().map(|p| p.lines.as_slice()).collect();
            for (pi, li) in merge(&parts) {
                let l = &s.logs[pi as usize].lines[li as usize];
                if passes(l, hidden, &filter) {
                    out.push(format!("{} {}", names[pi as usize], shown_text(l, ts, src && s.logs[pi as usize].many_containers())));
                    count += 1;
                }
            }
        } else {
            for p in &s.logs {
                out.push(format!("==> {}/{} <==", p.pod.sel.ns, p.pod.sel.name));
                for k in p.shown_order(hidden, &filter) {
                    out.push(shown_text(&p.lines[k], ts, src && p.many_containers()));
                    count += 1;
                }
                out.push(String::new());
            }
        }
        ctx.copy_text(out.join("\n"));
        (count, s.logs.len())
    }

    /// One part: its title, its error, its lines. Returns where it was scrolled to by hand, and that moment.
    fn split_part(&mut self, ui: &mut Ui, i: usize, clusters: bool) -> Option<(Goto, Option<i64>)> {
        let pod = self.split.as_ref()?.logs.get(i)?.pod.clone();
        let mut pick: Option<String> = None;
        let (lines_n, running, counts) = {
            let p = &self.split.as_ref()?.logs[i];
            (p.lines.len(), p.running, p.counts.clone())
        };
        let container = self.split.as_ref()?.logs[i].container.clone();
        let body = self.split_title(ui, i, &pod, clusters, false, |_, ui| {
            // Right to left, the control first; what's left out when there's no room is said in the counts above.
            if pod.containers.len() > 1 {
                let label = if container.is_empty() { "All containers".to_string() } else { container.clone() };
                egui::ComboBox::from_id_salt(("split-container", i)).selected_text(RichText::new(label).size(z(11.5))).show_ui(ui, |ui| {
                    if ui.selectable_label(container.is_empty(), "All containers").clicked() {
                        pick = Some(String::new());
                    }
                    for c in &pod.containers {
                        if ui.selectable_label(*c == container, c).clicked() {
                            pick = Some(c.clone());
                        }
                    }
                });
            }
            let room = |ui: &Ui, t: &str| ui.available_width() > t.chars().count() as f32 * z(7.0) + u(12.0);
            if running && room(ui, "● live") {
                ui.label(RichText::new("● live").color(SUCCESS()).size(z(11.5)));
            }
            let t = format!("{lines_n} lines");
            if room(ui, &t) {
                ui.label(RichText::new(t).color(TEXT_PLACEHOLDER()).size(z(11.5)));
            }
            for lv in [Level::Warn, Level::Error, Level::Fatal] {
                if let Some(n) = counts.get(&lv).filter(|n| **n > 0) {
                    let t = format!("{} {n}", lv.label());
                    if room(ui, &t) {
                        ui.label(RichText::new(t).color(level_color(lv)).size(z(11.0)));
                    }
                }
            }
        });
        if let Some(c) = pick.filter(|c| *c != container) {
            if let Some(p) = self.split.as_mut().and_then(|s| s.logs.get_mut(i)) {
                p.container = c;
            }
            self.split_start(i);
        }
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)));
        let ui = &mut ui;
        let hidden = self.log_prefs.hidden_levels.clone();
        let (filter, mark) = (self.log_hide(), self.log_mark());
        let (wrap, ts, log_size) = (self.log_prefs.wrap, self.log_prefs.timestamps, self.prefs.log_size);
        let src = self.log_prefs.source;
        let fields = self.log_prefs.fields;
        let at = self.log_find.at;
        let mut picked: Option<String> = None;
        let part = self.split.as_mut()?.logs.get_mut(i)?;
        if let Some(e) = &part.error {
            Frame::new().fill(DANGER().gamma_multiply(0.10)).stroke(Stroke::new(1.0, DANGER().gamma_multiply(0.5))).corner_radius(CornerRadius::same(5)).inner_margin(Margin::symmetric(8, 5)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(format!("This log can't be read: {}", truncate(e, 400))).size(z(12.0)).color(DANGER())).wrap()).on_hover_text(e.as_str());
            });
            ui.add_space(4.0);
        }
        let many_c = part.many_containers() && src;
        let shown: Vec<usize> = if many_c {
            // Several containers: in time order, like the merged list.
            let key = (part.gen, part.lines.len());
            if part.order.0 != key {
                part.order = (key, merge(&[&part.lines]).into_iter().map(|(_, l)| l).collect());
            }
            part.order.1.iter().map(|k| *k as usize).filter(|k| passes(&part.lines[*k], &hidden, &filter)).collect()
        } else {
            part.lines.iter().enumerate().filter(|(_, l)| passes(l, &hidden, &filter)).map(|(k, _)| k).collect()
        };
        let goto = part.goto.take();
        let at = at.filter(|a| a.0 as usize == i).map(|a| a.1 as usize);
        let mut out: Option<(Goto, Option<i64>)> = None;
        Frame::new().fill(LOG_BG()).corner_radius(CornerRadius::same(5)).inner_margin(Margin::same(6)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height());
            if shown.is_empty() {
                let t = if !part.lines.is_empty() {
                    "No line passes the filter and the levels."
                } else if part.error.is_some() {
                    "No lines: see above."
                } else if part.running {
                    "Waiting for log lines…"
                } else {
                    "No log lines."
                };
                ui.label(RichText::new(t).color(TEXT_SUBTLE()).monospace());
                return;
            }
            let row_h = ui.fonts_mut(|f| f.row_height(&FontId::monospace(log_size)));
            // show_rows puts the rows this far apart.
            let step = row_h + ui.spacing().item_spacing.y;
            let pointer_here = ui.rect_contains_pointer(ui.max_rect());
            let by_hand = pointer_here && ui.input(|i| i.smooth_scroll_delta.y != 0.0 || (i.pointer.primary_down() && i.pointer.delta().y != 0.0));
            // Lines as fields have heights of their own: drawn one by one, as wrapped lines are.
            let flow = wrap || fields;
            let mut sa = if wrap { egui::ScrollArea::vertical() } else { egui::ScrollArea::both() };
            sa = sa.id_salt(("split-lines", i)).auto_shrink([false, false]).stick_to_bottom(goto.is_none() || goto == Some(Goto::End));
            if let (Some(Goto::Line(k)), false) = (goto, flow) {
                sa = sa.vertical_scroll_offset(k as f32 * step);
            }
            if let (Some(Goto::End), false) = (goto, flow) {
                // The real end (an offset past it isn't held back by egui).
                sa = sa.vertical_scroll_offset((shown.len() as f32 * step - ui.available_height()).max(0.0));
            }
            let text_of = |l: &SLine| shown_text(l, ts, many_c);
            let dropped = part.dropped;
            let marks = part.marks.clone();
            let mut did: Vec<(usize, logfields::LineOut)> = vec![];
            let mut draw = |ui: &mut Ui, li: usize, l: &SLine, wrap: bool| -> egui::Response {
                let n = li + dropped;
                let t = text_of(l);
                let o = logfields::line_ui(ui, &logfields::LineDraw { text: &t, lead: None, color: level_color(l.level), mark: &mark, size: log_size, wrap, fields, open: marks.open.contains(&n), marked: marks.set.contains(&n), current: at == Some(li) });
                let r = o.resp.clone();
                did.push((n, o));
                r
            };
            let (top, at_end) = if flow {
                let start = shown.len().saturating_sub(WRAP_RENDER_LINES);
                let mut top = start;
                let o = sa.show(ui, |ui| {
                    let clip = ui.clip_rect();
                    let mut found = false;
                    for (k, li) in shown.iter().enumerate().skip(start) {
                        let l = &part.lines[*li];
                        let r = draw(ui, *li, l, wrap);
                        if !found && r.rect.bottom() > clip.top() {
                            top = k;
                            found = true;
                        }
                        match goto {
                            Some(Goto::Line(g)) if g.max(start) == k => r.scroll_to_me(Some(Align::TOP)),
                            Some(Goto::End) if k + 1 == shown.len() => r.scroll_to_me(Some(Align::BOTTOM)),
                            _ => {}
                        }
                    }
                });
                (top, o.state.offset().y + o.inner_rect.height() >= o.content_size.y - 2.0)
            } else {
                let o = sa.show_rows(ui, row_h, shown.len(), |ui, range| {
                    for li in &shown[range] {
                        let l = &part.lines[*li];
                        draw(ui, *li, l, false);
                    }
                });
                (((o.state.offset().y / step).floor().max(0.0) as usize).min(shown.len().saturating_sub(1)), o.state.offset().y + o.inner_rect.height() >= o.content_size.y - 2.0)
            };
            if by_hand && top != part.top {
                let t = carried(shown[..=top.min(shown.len() - 1)].iter().map(|k| part.lines[*k].at)).last().copied().filter(|t| *t != i64::MIN);
                out = Some((if at_end { Goto::End } else { Goto::Line(top) }, t));
            }
            part.top = top;
            for (n, o) in did {
                if o.flip_mark {
                    part.marks.flip(n);
                }
                if o.flip_open {
                    part.marks.flip_open(n);
                }
                if o.value.is_some() {
                    picked = o.value;
                }
            }
        });
        if let Some(v) = picked {
            self.log_prefs.filter = v;
            self.log_find.at = None;
        }
        out
    }

    fn split_merged(&mut self, ui: &mut Ui, clusters: bool) {
        let hidden = self.log_prefs.hidden_levels.clone();
        let (filter, mark) = (self.log_hide(), self.log_mark());
        let (wrap, ts, log_size) = (self.log_prefs.wrap, self.log_prefs.timestamps, self.prefs.log_size);
        let src = self.log_prefs.source;
        let mut find = std::mem::take(&mut self.log_find);
        let Some(s) = self.split.as_mut() else { return };
        s.merge_fresh();
        let names = short_names(&s.logs.iter().map(|p| (p.pod.sel.ctx.clone(), p.pod.sel.ns.clone(), p.pod.sel.name.clone())).collect::<Vec<_>>());
        // Who's who.
        ui.horizontal_wrapped(|ui| {
            for (i, p) in s.logs.iter().enumerate() {
                let (d, _) = ui.allocate_exact_size(egui::vec2(u(10.0), u(10.0)), Sense::hover());
                ui.painter().rect_filled(d, CornerRadius::same(3), part_color(i));
                let mut t = format!("{} {}/{}", names[i], p.pod.sel.ns, p.pod.sel.name);
                if clusters {
                    t.push_str(&format!(" · {}", ctx_label(&p.pod.sel.ctx)));
                }
                ui.label(RichText::new(t).size(z(12.0)).color(TEXT_MUTED()));
                if p.running {
                    ui.label(RichText::new("●").size(z(11.0)).color(SUCCESS())).on_hover_text("live");
                }
                if let Some(e) = &p.error {
                    ui.label(RichText::new("can't be read").size(z(11.5)).color(DANGER())).on_hover_text(e.as_str());
                }
                ui.add_space(u(10.0));
            }
        });
        for (i, p) in s.logs.iter().enumerate() {
            if let Some(e) = &p.error {
                ui.add(egui::Label::new(RichText::new(format!("{}: this log can't be read: {}", names[i], truncate(e, 300))).size(z(12.0)).color(DANGER())).wrap());
            }
        }
        let order: Vec<(u8, u32)> = s.merge.1.iter().copied().filter(|(pi, li)| passes(&s.logs[*pi as usize].lines[*li as usize], &hidden, &filter)).collect();
        let hits: Vec<(usize, logfind::Key)> = if mark.is_empty() {
            vec![]
        } else {
            order.iter().enumerate().filter(|(_, (pi, li))| s.logs[*pi as usize].lines[*li as usize].low.contains(&mark)).map(|(row, k)| (row, *k)).collect()
        };
        let to = find.turn(&hits, s.stamp());
        // A marked line asked for: its row.
        let to = self.log_go.take().and_then(|(pi, n)| {
            let li = n.checked_sub(s.logs.get(pi as usize)?.dropped)? as u32;
            order.iter().position(|k| *k == (pi, li))
        }).or(to);
        let at = find.at;
        self.log_find = find;
        let fields = self.log_prefs.fields;
        let mut did: Vec<(u8, usize, logfields::LineOut)> = vec![];
        let Some(s) = self.split.as_mut() else { return };
        let width = names.iter().map(|n| n.chars().count()).max().unwrap_or(4);
        let logs = &s.logs;
        let mut draw = |ui: &mut Ui, pi: u8, li: u32, wrap: bool| -> egui::Response {
            let p = &logs[pi as usize];
            let l = &p.lines[li as usize];
            let n = li as usize + p.dropped;
            let lead = format!("{:<width$} ", names[pi as usize]);
            let t = shown_text(l, ts, src && p.many_containers());
            let o = logfields::line_ui(
                ui,
                &logfields::LineDraw { text: &t, lead: Some((&lead, part_color(pi as usize))), color: level_color(l.level), mark: &mark, size: log_size, wrap, fields, open: p.marks.open.contains(&n), marked: p.marks.set.contains(&n), current: at == Some((pi, li)) },
            );
            let r = o.resp.clone();
            did.push((pi, n, o));
            r
        };
        Frame::new().fill(LOG_BG()).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_height(ui.available_height() - u(8.0));
            if order.is_empty() {
                let t = if logs.iter().any(|p| !p.lines.is_empty()) { "No line passes the filter and the levels." } else if logs.iter().any(|p| p.running) { "Waiting for log lines…" } else { "No log lines." };
                ui.label(RichText::new(t).color(TEXT_SUBTLE()).monospace());
                return;
            }
            let row_h = ui.fonts_mut(|f| f.row_height(&FontId::monospace(log_size)));
            let step = row_h + ui.spacing().item_spacing.y;
            // Lines as fields have heights of their own: drawn one by one, as wrapped lines are.
            let flow = wrap || fields;
            let mut sa = if wrap { egui::ScrollArea::vertical() } else { egui::ScrollArea::both() };
            sa = sa.id_salt("split-merged").auto_shrink([false, false]).stick_to_bottom(to.is_none());
            if let (Some(row), false) = (to, flow) {
                sa = sa.vertical_scroll_offset(row.saturating_sub(3) as f32 * step);
            }
            if flow {
                sa.show(ui, |ui| {
                    let start = order.len().saturating_sub(WRAP_RENDER_LINES);
                    for (row, (pi, li)) in order.iter().enumerate().skip(start) {
                        let r = draw(ui, *pi, *li, wrap);
                        if to.map(|t| t.max(start)) == Some(row) {
                            r.scroll_to_me(Some(Align::Center));
                        }
                    }
                });
            } else {
                sa.show_rows(ui, row_h, order.len(), |ui, range| {
                    for (pi, li) in &order[range] {
                        draw(ui, *pi, *li, false);
                    }
                });
            }
        });
        let mut picked = None;
        for (pi, n, o) in did {
            if let Some(p) = s.logs.get_mut(pi as usize) {
                if o.flip_mark {
                    p.marks.flip(n);
                }
                if o.flip_open {
                    p.marks.flip_open(n);
                }
            }
            if o.value.is_some() {
                picked = o.value;
            }
        }
        if let Some(v) = picked {
            self.log_prefs.filter = v;
            self.log_find.at = None;
        }
    }
}

impl Split {
    /// Changes when the lines aren't the same ones any more (a new start, Clear, old ones dropped).
    fn stamp(&self) -> u64 {
        self.logs.iter().fold(1, |a: u64, p| a.wrapping_mul(1_000_003).wrapping_add(p.gen))
    }

    /// The merged order, made again when lines came or went.
    fn merge_fresh(&mut self) {
        let key: Vec<(u64, usize)> = self.logs.iter().map(|p| (p.gen, p.lines.len())).collect();
        if self.merge.0 != key {
            let parts: Vec<&[SLine]> = self.logs.iter().map(|p| p.lines.as_slice()).collect();
            self.merge = (key, merge(&parts));
        }
    }
}

impl LogPart {
    /// The lines shown, in the order they're shown.
    fn shown_order(&self, hidden: &HashSet<Level>, filter: &str) -> Vec<usize> {
        if self.many_containers() {
            merge(&[&self.lines]).into_iter().map(|(_, l)| l as usize).filter(|k| passes(&self.lines[*k], hidden, filter)).collect()
        } else {
            self.lines.iter().enumerate().filter(|(_, l)| passes(l, hidden, filter)).map(|(k, _)| k).collect()
        }
    }

    /// Lines come from several containers: say which.
    fn many_containers(&self) -> bool {
        self.container.is_empty() && self.pod.containers.len() != 1
    }
}

/// A line as shown: its container when there are several, its timestamp when asked for.
fn shown_text(l: &SLine, ts: bool, containers: bool) -> String {
    let mut t = String::new();
    if containers && !l.from.is_empty() {
        t.push_str(&format!("[{}] ", l.from));
    }
    if ts && !l.stamp.is_empty() {
        t.push_str(&l.stamp);
        t.push(' ');
    }
    t.push_str(&l.body);
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rows_button_and_the_ticked_pods() {
        // Its own pod: nothing ticked, one ticked, a row that isn't ticked, another kind.
        for (pods, row, n) in [(true, false, 0), (true, true, 1), (true, false, 3), (true, false, 7), (false, true, 3)] {
            assert_eq!(takes_all(pods, row, n), None, "{pods} {row} {n}");
        }
        // The ticked ones: the row is ticked and 2 or more are; at most the last four.
        for n in 2..=MOST {
            assert_eq!(takes_all(true, true, n), Some(n));
        }
        assert_eq!(takes_all(true, true, 5), Some(MOST));
        assert_eq!(takes_all(true, true, 9), Some(MOST));
    }

    fn line(at: Option<&str>, body: &str) -> SLine {
        sline(&match at {
            Some(t) => format!("{t} {body}"),
            None => body.to_string(),
        })
    }

    #[test]
    fn how_many_fit() {
        assert!(count_ok(1).is_err());
        assert!(count_ok(2).is_ok() && count_ok(3).is_ok() && count_ok(4).is_ok());
        // More than four: no complaint, the last four ticked are taken.
        assert!(count_ok(5).is_ok() && count_ok(9).is_ok());
    }

    #[test]
    fn where_the_parts_go() {
        // 2: side by side.
        assert_eq!(places(2, false), vec![[0.0, 0.0, 0.5, 1.0], [0.5, 0.0, 1.0, 1.0]]);
        // 3: two on top, one below across.
        assert_eq!(places(3, false), vec![[0.0, 0.0, 0.5, 0.5], [0.5, 0.0, 1.0, 0.5], [0.0, 0.5, 1.0, 1.0]]);
        // 4: top left, top right, bottom left, bottom right.
        assert_eq!(places(4, false), vec![[0.0, 0.0, 0.5, 0.5], [0.5, 0.0, 1.0, 0.5], [0.0, 0.5, 0.5, 1.0], [0.5, 0.5, 1.0, 1.0]]);
        // Stacked: one below the other, all across.
        let s = places(3, true);
        assert_eq!(s.len(), 3);
        assert!(s.iter().all(|p| p[0] == 0.0 && p[2] == 1.0));
        assert_eq!((s[0][1], s[2][3]), (0.0, 1.0));
        // Rectangles leave a gap and stay in the room.
        let room = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(1000.0, 800.0));
        let r = rects(room, 4, false, 10.0);
        assert_eq!(r[0].max.x, 495.0);
        assert_eq!(r[1].min.x, 505.0);
        assert_eq!(r[3].max, egui::pos2(1000.0, 800.0));
        assert!(!r[0].intersects(r[3]));
    }

    #[test]
    fn small_windows_stack() {
        // A big window: divided.
        assert!(!stacked(4, 1400.0, 800.0, 380.0, 170.0));
        assert!(!stacked(2, 900.0, 300.0, 380.0, 170.0));
        // Too narrow for two side by side.
        assert!(stacked(2, 700.0, 800.0, 380.0, 170.0));
        // Too low for two rows (3 and 4), fine for one (2).
        assert!(stacked(3, 1400.0, 300.0, 380.0, 170.0));
        assert!(stacked(4, 1400.0, 300.0, 380.0, 170.0));
        assert!(!stacked(2, 1400.0, 300.0, 380.0, 170.0));
    }

    #[test]
    fn moments() {
        assert_eq!(moment("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(moment("1970-01-01T00:00:01.5Z"), Some(1_500_000_000));
        assert_eq!(moment("2026-11-29T10:00:00.123456789Z"), Some(1_795_946_400_123_456_789));
        // The same moment written in another zone.
        assert_eq!(moment("2026-11-29T11:00:00.123456789+01:00"), moment("2026-11-29T10:00:00.123456789Z"));
        for bad in ["", "hello", "2026-11-29", "2026-13-29T10:00:00Z", "2026-11-29T10:00:00", "2026-11-29T10:00:00.Z", "2026-11-29 10:00:00Z"] {
            assert_eq!(moment(bad), None, "{bad}");
        }
    }

    #[test]
    fn lines_taken_apart() {
        let l = sline("[pod/web-1/app] 2026-11-29T10:00:00.5Z \x1b[31mERROR\x1b[0m boom");
        assert_eq!((l.from.as_str(), l.stamp.as_str(), l.body.as_str(), l.level), ("app", "2026-11-29T10:00:00.5Z", "ERROR boom", Level::Error));
        assert!(l.at.is_some());
        // No timestamp, no prefix.
        let l = sline("level=warn msg=slow");
        assert_eq!((l.from.as_str(), l.stamp.as_str(), l.at, l.level), ("", "", None, Level::Warn));
        assert_eq!(shown_text(&sline("[pod/web-1/app] 2026-11-29T10:00:00Z hi"), true, true), "[app] 2026-11-29T10:00:00Z hi");
        assert_eq!(shown_text(&sline("[pod/web-1/app] 2026-11-29T10:00:00Z hi"), false, false), "hi");
    }

    #[test]
    fn the_shared_filter_and_levels() {
        let mut hidden = HashSet::new();
        let a = line(Some("2026-11-29T10:00:00Z"), "INFO GET /cart 200");
        let b = line(Some("2026-11-29T10:00:01Z"), "ERROR payment failed");
        assert!(passes(&a, &hidden, "") && passes(&b, &hidden, ""));
        // Small letters, anywhere in the line.
        assert!(passes(&b, &hidden, "payment") && !passes(&a, &hidden, "payment"));
        assert!(passes(&a, &hidden, "get /cart"));
        hidden.insert(Level::Error);
        assert!(!passes(&b, &hidden, "") && passes(&a, &hidden, ""));
        assert!(!passes(&b, &hidden, "payment"));
    }

    #[test]
    fn merging_in_time_order() {
        let a = vec![line(Some("2026-11-29T10:00:00Z"), "a1"), line(None, "a1 more"), line(Some("2026-11-29T10:00:05Z"), "a2")];
        let b = vec![line(Some("2026-11-29T10:00:01Z"), "b1"), line(Some("2026-11-29T10:00:05Z"), "b2"), line(Some("2026-11-29T10:00:09Z"), "b3")];
        let m = merge(&[&a, &b]);
        let bodies: Vec<&str> = m.iter().map(|(p, l)| if *p == 0 { a[*l as usize].body.as_str() } else { b[*l as usize].body.as_str() }).collect();
        // A line without a time stays after its own; the same moment keeps the order of the parts.
        assert_eq!(bodies, ["a1", "a1 more", "b1", "a2", "b2", "b3"]);
        // Lines without any time before the first one with: they go first, in their order.
        let c = vec![line(None, "c0"), line(Some("2026-11-29T10:00:02Z"), "c1")];
        let m = merge(&[&a, &c]);
        assert_eq!(m[0], (1, 0));
        assert_eq!(m.len(), 5);
        // Every line once.
        assert_eq!(merge(&[&a, &b, &c]).len(), 8);
        // A part whose times go back is put in order first.
        let d = vec![line(Some("2026-11-29T10:00:04Z"), "d-app"), line(Some("2026-11-29T10:00:01Z"), "d-side"), line(None, "d-side more")];
        let m = merge(&[&d]);
        assert_eq!(m.iter().map(|(_, l)| d[*l as usize].body.as_str()).collect::<Vec<_>>(), ["d-side", "d-side more", "d-app"]);
        assert!(merge(&[]).is_empty());
    }

    #[test]
    fn the_same_moment_in_another_part() {
        let t = |s: &str| moment(s);
        let times = vec![t("2026-11-29T10:00:00Z"), None, t("2026-11-29T10:00:05Z"), t("2026-11-29T10:00:09Z")];
        let at = |s: &str| line_at(&times, moment(s).unwrap());
        assert_eq!(at("2026-11-29T09:00:00Z"), 0);
        // The line at that moment, with the one after it that has no time of its own.
        assert_eq!(at("2026-11-29T10:00:00Z"), 0);
        assert_eq!(at("2026-11-29T10:00:04Z"), 0);
        assert_eq!(at("2026-11-29T10:00:05Z"), 2);
        assert_eq!(at("2026-11-29T11:00:00Z"), 3);
        // Times that go back (two containers, one after the other).
        let back = vec![t("2026-11-29T10:00:00Z"), t("2026-11-29T10:00:10Z"), t("2026-11-29T10:00:02Z"), t("2026-11-29T10:00:06Z")];
        assert_eq!(line_at(&back, moment("2026-11-29T10:00:07Z").unwrap()), 3);
        assert_eq!(line_at(&back, moment("2026-11-29T10:00:03Z").unwrap()), 2);
        assert_eq!(line_at(&[], 0), 0);
        assert_eq!(line_at(&[None, None], 0), 0);
    }

    #[test]
    fn names_that_tell_them_apart() {
        let p = |c: &str, n: &str| (c.to_string(), "shop".to_string(), n.to_string());
        assert_eq!(short_names(&[p("a", "web-5c9d8b7f6-mm2kd"), p("a", "web-5c9d8b7f6-x2x7q")]), ["mm2kd", "x2x7q"]);
        assert_eq!(short_names(&[p("a", "web-0"), p("a", "db-0")]), ["web-0", "db-0"]);
        // Each as short as it can be.
        assert_eq!(short_names(&[p("a", "web-1"), p("a", "api-1"), p("a", "web-5c9d8b7f6-mm2kd")]), ["web-1", "api-1", "mm2kd"]);
        // The same pod in two clusters.
        assert_eq!(short_names(&[p("a", "web-0"), p("b", "web-0")]), ["a:web-0", "b:web-0"]);
        // The same name in two namespaces of one cluster.
        let q = |n: &str| ("a".to_string(), n.to_string(), "db-0".to_string());
        assert_eq!(short_names(&[q("shop"), q("staging")]), ["shop/db-0", "staging/db-0"]);
    }

    #[test]
    fn log_arguments() {
        let sel = Selected { ctx: "shop".into(), kind: Kind::Pods, ns: "shop".into(), name: "web-1".into() };
        let p = LogPrefs { source: true, fields: false, keep_all: false, hidden_levels: HashSet::new(), container: String::new(), follow: true, timestamps: false, wrap: false, previous: false, since: "1h", filter: String::new() };
        let a = log_args(&sel, "", &p, true);
        assert_eq!(a, ["--context", "shop", "-n", "shop", "logs", "web-1", "--max-log-requests=50", "--all-containers", "--prefix", "--since=1h", "-f", "--timestamps"]);
        // The last lines, and new ones after them.
        let l = LogPrefs { source: true, fields: false, keep_all: false, since: "300 lines", hidden_levels: HashSet::new(), container: String::new(), filter: String::new(), follow: true, timestamps: false, wrap: false, previous: false };
        assert_eq!(log_args(&sel, "", &l, true)[6..], ["--max-log-requests=50", "--all-containers", "--prefix", "--tail=300", "-f", "--timestamps"]);
        // A picture never follows; "previous" doesn't follow.
        assert!(!log_args(&sel, "app", &p, false).contains(&"-f".to_string()));
        let prev = LogPrefs { previous: true, ..p };
        let a = log_args(&sel, "app", &prev, true);
        assert!(a.contains(&"--previous".to_string()) && !a.contains(&"-f".to_string()) && a.windows(2).any(|w| w == ["-c", "app"]));
    }
}
