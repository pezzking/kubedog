//! Is there a newer Kubedog? Asked at every start and every four hours from GitHub's public list of releases. Where
//! Homebrew installed Kubedog, it gets a newer one ready in the background; nothing is installed without a click.
use super::*;
use std::sync::{Arc, Mutex};

// The numeric repository ID survives transfers. Named API routes redirect after a move,
// and get_json intentionally refuses redirects.
const LATEST: &str = "https://api.github.com/repositories/1471356684/releases/latest";
/// The releases before it, asked for only on a click (for their notes).
const RELEASES: &str = "https://api.github.com/repositories/1471356684/releases?per_page=30";
/// Where the downloads are, opened in the browser on a click.
const PAGE: &str = "https://github.com/EagletLabs/kubedog/releases/latest";
const DAY: i64 = 24 * 3600;
/// After an answer, the next look comes this long later: a release is told the same morning or afternoon.
const OFTEN: i64 = 4 * 3600;
/// After this many tries in a row without an answer (a day apart), Kubedog stops asking by itself.
const GIVE_UP: u32 = 3;
/// A file with this name next to the program (the Windows installer can put it there) makes Kubedog air-gapped.
const MARK: &str = "airgapped";

#[derive(Default)]
pub(super) struct Update {
    /// The answer of the request that runs, when it's there.
    /// An error says what went wrong, and whether GitHub was reached at all.
    got: Arc<Mutex<Option<Result<(String, String), (String, bool)>>>>,
    /// The notes of the versions between this one and the newest, after a click: newest first.
    earlier: Arc<Mutex<Option<Result<Vec<(String, String)>, String>>>>,
    earlier_asking: bool,
    asking: bool,
    /// The request that runs was asked for with a click.
    by_hand: bool,
    /// The look at start was made (or not needed): after it, only every four hours.
    started: bool,
    /// The request that runs is the look at start, made before its time: no answer doesn't count towards stopping.
    early: bool,
    /// Air-gapped by how Kubedog was installed or started; looked at once, at the first use.
    forced: Option<bool>,
    /// What the last try by hand said, for Settings.
    said: Option<(String, bool)>,
    /// Homebrew updating Kubedog, after a click.
    brew: Option<brew::Job>,
    /// Homebrew getting a newer version ready, before any click.
    ahead: Option<brew::Ahead>,
    /// The newest version runs, and comes from the old tap: the move to the new one can be offered.
    movable: Arc<std::sync::atomic::AtomicBool>,
    /// Held by the thread that runs Homebrew.
    one: Arc<Mutex<()>>,
    /// How this Kubedog got here; looked at once, at the first use.
    how: Option<How>,
    /// The words that stand out in the top bar, and when they were first drawn.
    lit: Option<(String, f64)>,
    /// The top bar's note that Air-gapped, switched on by itself, pauses channels of the Ai Agent was clicked: put
    /// away until Air-gapped switches on by itself again (or Kubedog starts again, while it's still paused).
    paused_seen: bool,
}

/// How far Homebrew is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum BrewState {
    No,
    Running,
    Done,
    Failed,
    /// The old one is removed and the new one isn't installed.
    Gone,
}

/// What Homebrew is asked to do, one after the other: read its lists again (a version from today isn't in them
/// yet), then update Kubedog and nothing else. Fixed words only; `line` is one of the two lines `how` gives.
pub(super) fn brew_steps(line: &str) -> [Vec<String>; 2] {
    let upgrade: Vec<String> = line.split_whitespace().skip(1).map(String::from).collect();
    [vec!["update".into()], upgrade]
}

// A bare name is ambiguous when several taps publish Kubedog. Accept only a
// GitHub owner and the literal /tap from the installed formula's receipt.
fn installed_formula(receipt: &str) -> Option<String> {
    let v: Value = serde_json::from_str(receipt).ok()?;
    let owner = v["source"]["tap"].as_str()?.strip_suffix("/tap")?;
    if owner.is_empty() || owner.len() > 39 || owner.starts_with('-') || owner.ends_with('-')
        || !owner.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    Some(format!("{owner}/tap/kubedog"))
}

/// The end of a long text, from the start of a line.
pub(super) fn tail(text: &str, lines: usize) -> String {
    let l: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    l[l.len().saturating_sub(lines)..].join("\n")
}

/// The app to start again: the `.app` this program is in, if it is in one.
pub(super) fn app_bundle(exe: &str) -> Option<&str> {
    let i = exe.find("/Kubedog.app/")?;
    Some(&exe[..i + "/Kubedog.app".len()])
}

/// How this Kubedog got here, which decides what "update" means.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum How {
    /// Homebrew keeps it: the line to run.
    Brew(&'static str),
    /// A download: the page with the installer or the archive.
    Page,
}

/// "0.7.2" or "v0.7.2" as numbers. Anything else isn't a version.
fn parts(v: &str) -> Option<Vec<u32>> {
    let v = v.strip_prefix('v').unwrap_or(v);
    let p: Vec<u32> = v.split('.').map(|x| if x.is_empty() || x.len() > 6 || !x.bytes().all(|b| b.is_ascii_digit()) { None } else { x.parse().ok() }).collect::<Option<_>>()?;
    (p.len() == 3).then_some(p)
}

/// Whether `latest` is a later version than `mine`.
pub(super) fn newer(latest: &str, mine: &str) -> bool {
    matches!((parts(latest), parts(mine)), (Some(l), Some(m)) if l > m)
}

/// The version GitHub names as the newest release: only a plain number is taken from the answer.
pub(super) fn latest_in(answer: &Value) -> Option<String> {
    if answer["draft"].as_bool() == Some(true) || answer["prerelease"].as_bool() == Some(true) {
        return None;
    }
    let p = parts(answer["tag_name"].as_str()?)?;
    Some(format!("{}.{}.{}", p[0], p[1], p[2]))
}

/// What's new in a release, from GitHub's answer: its notes as written, without the install line and what follows
/// (the same on every release), at most 20,000 characters.
pub(super) fn notes_in(answer: &Value) -> String {
    let body = answer["body"].as_str().unwrap_or("").replace("\r\n", "\n");
    let body = body.split("\n**Install:**").next().unwrap_or("").trim();
    body.chars().take(20_000).collect()
}

/// From GitHub's list of releases: the notes of those newer than `mine` and older than `latest`, newest first.
pub(super) fn between(list: &Value, mine: &str, latest: &str) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = list.as_array().into_iter().flatten().filter_map(|r| Some((latest_in(r)?, notes_in(r)))).filter(|(v, _)| newer(v, mine) && newer(latest, v)).collect();
    v.sort_by_key(|(v, _)| std::cmp::Reverse(parts(v)));
    v.dedup_by(|a, b| a.0 == b.0);
    v
}

/// One line of release notes as plain text: no `**`, no backticks, a link as its words.
pub(super) fn plain(line: &str) -> String {
    let mut out = String::new();
    let mut rest = line.replace("**", "").replace('`', "");
    while let Some(i) = rest.find('[') {
        let Some(j) = rest[i..].find("](").map(|j| i + j) else { break };
        let Some(k) = rest[j..].find(')').map(|k| j + k) else { break };
        out.push_str(&rest[..i]);
        out.push_str(&rest[i + 1..j]);
        rest = rest[k + 1..].to_string();
    }
    out + &rest
}

/// GitHub's answer to one address, as JSON. HTTPS only, no redirects, certificates checked, the environment's proxy.
fn get_json(url: &str) -> Result<Value, (String, bool)> {
    let agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_global(Some(Duration::from_secs(15)))
        .user_agent("Kubedog")
        .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
        .build()
        .new_agent();
    let mut resp = agent.get(url).header("Accept", "application/vnd.github+json").call().map_err(|_| ("GitHub can't be reached from this computer.".to_string(), false))?;
    if resp.status().as_u16() != 200 {
        return Err((format!("GitHub answered {}.", resp.status().as_u16()), true));
    }
    let text = resp.body_mut().with_config().limit(4 * 1024 * 1024).read_to_string().map_err(|_| ("GitHub's answer couldn't be read.".to_string(), true))?;
    serde_json::from_str::<Value>(&text).map_err(|_| ("GitHub's answer couldn't be read.".to_string(), true))
}

/// A day since the last answer and since the last try, answered or not (or a clock that went back).
pub(super) fn due(now: i64, last: i64, tried: i64) -> bool {
    // Never looked, or the clock went back: now.
    if (last <= 0 && tried <= 0) || now < last || now < tried {
        return true;
    }
    // The last try got no answer: a day, so a computer without internet stays quiet. Else four hours.
    if tried > last { now - tried >= DAY } else { now - last >= OFTEN }
}

/// Whether the installation says air-gapped: `KUBEDOG_AIRGAPPED` set to something that isn't "no", or the file.
pub(super) fn forced_by(env: Option<&str>, file: bool) -> bool {
    match env.map(|e| e.trim().to_ascii_lowercase()) {
        Some(e) if !e.is_empty() => !matches!(e.as_str(), "0" | "no" | "false" | "off"),
        _ => file,
    }
}

/// After a try by itself: the tries without an answer in a row, and whether that is enough to stop asking.
pub(super) fn after_try(answered: bool, fails: u32) -> (u32, bool) {
    if answered {
        return (0, false);
    }
    let n = fails.saturating_add(1);
    (n, n >= GIVE_UP)
}

/// From where the program is: Homebrew's folders mean Homebrew updates it. The Mac app sits in Applications either
/// way, so for that one `cask` says whether Homebrew has a record of it.
pub(super) fn how(exe: &str, cask: bool) -> How {
    let p = exe.replace('\\', "/");
    if p.contains("/Caskroom/") || (p.contains("/Kubedog.app/") && cask) {
        How::Brew("brew upgrade --cask kubedog-app")
    } else if p.contains("/Cellar/") || p.contains("/homebrew/") || p.contains("/linuxbrew/") {
        How::Brew("brew upgrade kubedog")
    } else {
        How::Page
    }
}

/// The newer version Homebrew should get ready, and the line for this Kubedog: only where Homebrew installed it, where
/// Kubedog may look for new versions, and for one that isn't skipped or ready already.
fn ahead_wanted(p: &Prefs, airgapped: bool, how: How, mine: &str) -> Option<(&'static str, String)> {
    let How::Brew(line) = how else { return None };
    let v = &p.update_latest;
    (p.update_check && !airgapped && newer(v, mine) && *v != p.update_skip && *v != p.update_ready).then(|| (line, v.clone()))
}

/// Whether to find out if the app comes from the old tap: where nothing newer is known, which a move would come with.
fn move_wanted(p: &Prefs, airgapped: bool, how: How, mine: &str) -> bool {
    p.update_check && !airgapped && how == How::Brew("brew upgrade --cask kubedog-app") && !newer(&p.update_latest, mine)
}

/// How the words in the top right corner look.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Look {
    Plain,
    Bright,
    Warn,
}

/// The top right corner about a newer version.
#[derive(Debug, PartialEq)]
struct Corner {
    words: String,
    look: Look,
    tip: String,
    /// A click updates and restarts; else it leads to Settings > About.
    restarts: bool,
}

/// What the corner says about the move to the new tap, for the newest version from the old one.
fn move_corner(state: BrewState, smooth: bool) -> Corner {
    let (words, look, tip, restarts) = match state {
        BrewState::No => ("Restart to move to the new tap", Look::Bright, "Not a new version: you have the newest. Homebrew has it from its old tap, pezzking/tap. A click installs the same version from the new one, eagletlabs/tap, and starts Kubedog again; shells open in Kubedog end. More in Settings > About.", true),
        BrewState::Running => ("Moving Kubedog…", Look::Plain, "Homebrew is moving Kubedog to the new tap. Click to see what it says.", false),
        BrewState::Done if smooth => ("Restart Kubedog", Look::Bright, "Kubedog comes from the new tap now. A click closes this one and opens it; shells open in Kubedog end.", true),
        BrewState::Done => ("Moved, but not all of it", Look::Warn, "Click for what is left to do.", false),
        BrewState::Failed | BrewState::Gone => ("The move didn't finish", Look::Warn, "Click for what happened and what to do.", false),
    };
    Corner { words: words.into(), look, tip: tip.into(), restarts }
}

/// What the corner says. `brews`: Homebrew can update this Kubedog. `smooth`: it did, and a restart is all that's left.
/// `ready`: the download is there. `failed`: it couldn't be had before a click.
fn corner(v: &str, brews: bool, state: BrewState, smooth: bool, ready: bool, failed: bool) -> Corner {
    let mine = env!("CARGO_PKG_VERSION");
    let to_about = |words: &str, look, tip: &str| Corner { words: words.into(), look, tip: tip.into(), restarts: false };
    let there = format!("{v} is available");
    let out = format!("Kubedog {v} is out; you have {mine}. Click for how to update.");
    match state {
        _ if !brews => to_about(&there, Look::Plain, &out),
        BrewState::Running => to_about("Updating Kubedog…", Look::Plain, "Homebrew is updating Kubedog. Click to see what it says."),
        BrewState::Done if smooth => Corner { words: format!("Restart to update · {v}"), look: Look::Bright, tip: "The new Kubedog is installed. A click closes this one and opens it; shells open in Kubedog end.".into(), restarts: true },
        BrewState::Done => to_about("Updated, but not all of it", Look::Warn, "Click for what is left to do."),
        BrewState::Failed | BrewState::Gone => to_about("The update didn't finish", Look::Warn, "Click for what happened and what to do."),
        BrewState::No if ready => Corner { words: format!("Restart to update · {v}"), look: Look::Bright, tip: format!("Kubedog {v} is downloaded; you have {mine}. A click lets Homebrew install it and then starts Kubedog again; shells open in Kubedog end. What comes from the old tap moves to the new one. What's new is in Settings > About."), restarts: true },
        BrewState::No if failed => to_about(&there, Look::Bright, &format!("{out} Homebrew couldn't download it beforehand; Settings > About says why.")),
        BrewState::No => to_about(&there, Look::Plain, &out),
    }
}

/// How long something new in the top bar pulses, in seconds. After that it stays bright and still.
const PULSES: f64 = 10.0;

/// How strong the pulse is, 0 to 1, this long after the words appeared; nothing once it's over.
fn pulse(since: f64) -> Option<f32> {
    (since < PULSES).then(|| (0.5 - 0.5 * (since * std::f64::consts::TAU / 1.25).cos()) as f32)
}

/// A bright button for the top bar. Only while it pulses does it ask for the next picture.
fn bright(ui: &mut Ui, words: &str, pulse: Option<f32>) -> egui::Response {
    let p = pulse.unwrap_or(0.0);
    if pulse.is_some() {
        ui.ctx().request_repaint_after(Duration::from_millis(40));
    }
    // An id of its own: a press that began on other words doesn't end as a click on these.
    let b = ui.push_id(words, |ui| {
        ui.add(egui::Button::new(RichText::new(words).size(z(12.5)).strong().color(Color32::WHITE)).fill(mix(PRIMARY(), Color32::WHITE, 0.22 * p)).corner_radius(CornerRadius::same(18)))
    }).inner;
    ui.painter().rect_stroke(b.rect, CornerRadius::same(18), Stroke::new(2.0, PRIMARY_TEXT().gamma_multiply(p)), egui::StrokeKind::Outside);
    b
}

/// The end of what Homebrew wrote to its file, whatever is in it.
fn log_end(log: &std::path::Path) -> String {
    let bytes = std::fs::read(log).unwrap_or_default();
    String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(20_000)..]).to_string()
}

/// How many channels of the Ai Agent Air-gapped pauses: those switched on whose kind isn't Slack, Mattermost or
/// Email. A channel that is off sends nothing either way, so it isn't counted.
pub(super) fn paused_count(channels: &[report::Channel]) -> usize {
    channels.iter().filter(|c| c.on && report::paused(c.kind, true)).count()
}

/// The top bar's words when Air-gapped switched on by itself and that pauses channels; nothing when it pauses none.
pub(super) fn paused_note(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some("Air-gapped switched on by itself: 1 channel is paused".into()),
        n => Some(format!("Air-gapped switched on by itself: {n} channels are paused")),
    }
}

/// A proxy named in the environment (HTTPS_PROXY) is used, as a browser would: GitHub is outside, unlike what the
/// other requests of Kubedog talk to.
fn ask() -> Result<(String, String), (String, bool)> {
    let v = get_json(LATEST)?;
    let latest = latest_in(&v).ok_or_else(|| ("GitHub's answer names no version.".to_string(), true))?;
    Ok((latest, notes_in(&v)))
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

impl KubedogApp {
    /// The newer version to tell about, if one is known.
    pub(super) fn update_there(&self) -> Option<String> {
        if self.screenshot.is_some() {
            return std::env::var("KUBEDOG_SHOT_UPDATE").ok().filter(|v| newer(v, env!("CARGO_PKG_VERSION")));
        }
        Some(self.prefs.update_latest.clone()).filter(|v| self.prefs.update_check && newer(v, env!("CARGO_PKG_VERSION")))
    }

    /// Air-gapped by the installation (not by the switch in Settings).
    fn airgap_forced(&mut self) -> bool {
        if self.screenshot.is_some() {
            return std::env::var("KUBEDOG_SHOT_AIRGAPPED").as_deref() == Ok("forced");
        }
        *self.update.forced.get_or_insert_with(|| {
            let file = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.join(MARK).exists())).unwrap_or(false);
            forced_by(std::env::var("KUBEDOG_AIRGAPPED").ok().as_deref(), file)
        })
    }

    /// Kubedog itself asks the internet for nothing. In a picture, as KUBEDOG_SHOT_AIRGAPPED makes it up (`airgap_state`).
    pub(super) fn airgapped(&mut self) -> bool {
        self.airgap_state().1
    }

    /// For Settings (and the Ai Agent's Channels tab: use `.1` to show what's paused): by the installation, switched
    /// on, and switched on by itself. A screenshot can make it up (KUBEDOG_SHOT_AIRGAPPED=on|auto|forced), and
    /// `airgapped()` follows it there; nothing is sent in a screenshot anyway.
    pub(super) fn airgap_state(&mut self) -> (bool, bool, bool) {
        let forced = self.airgap_forced();
        if self.screenshot.is_some() {
            let v = std::env::var("KUBEDOG_SHOT_AIRGAPPED").unwrap_or_default();
            return (forced, forced || v == "on" || v == "auto", v == "auto");
        }
        (forced, forced || self.prefs.airgapped, self.prefs.airgapped && self.prefs.airgapped_auto)
    }

    /// Air-gapped was just switched on by itself: a message at the top of the app when that pauses channels of the
    /// Ai Agent ("Air-gapped switched on by itself: 1 channel is paused"). Settings > About says it too.
    pub(super) fn airgap_auto_on(&mut self) {
        self.update.paused_seen = false;
    }

    /// The words for the top bar about paused channels: while Air-gapped is on by itself and pauses at least one,
    /// until the note is clicked. In a screenshot KUBEDOG_SHOT_AIRGAPPED=auto stands for "on by itself", with the
    /// channels of KUBEDOG_SHOT_CHANNELS or KUBEDOG_SHOT_PREFS.
    fn paused_top(&mut self) -> Option<String> {
        let (_, _, auto) = self.airgap_state();
        if !auto {
            self.update.paused_seen = false;
            return None;
        }
        if self.update.paused_seen {
            return None;
        }
        paused_note(paused_count(&self.prefs.channels))
    }

    /// Every frame: takes an answer that came, and asks at start and when its time has come. Never in a screenshot.
    pub(super) fn update_tick(&mut self) {
        if self.screenshot.is_some() {
            return;
        }
        self.brew_tick();
        if self.update.asking {
            let Some(got) = self.update.got.lock().ok().and_then(|mut g| g.take()) else { return };
            self.update.asking = false;
            let by_hand = std::mem::take(&mut self.update.by_hand);
            let early = std::mem::take(&mut self.update.early);
            self.update.said = None;
            match got {
                Ok((v, notes)) => {
                    // Another newest version: the versions in between are asked again on a click.
                    if v != self.prefs.update_latest {
                        if let Ok(mut g) = self.update.earlier.lock() {
                            *g = None;
                        }
                    }
                    self.prefs.update_latest = v.clone();
                    self.prefs.update_notes = notes;
                    self.prefs.update_last = now();
                    self.prefs.update_fails = 0;
                    // GitHub answers, so this computer isn't cut off after all.
                    if self.prefs.airgapped_auto {
                        self.prefs.airgapped = false;
                        self.prefs.airgapped_auto = false;
                    }
                    self.save();
                    if by_hand {
                        self.update.said = Some(if newer(&v, env!("CARGO_PKG_VERSION")) { (format!("Kubedog {v} is available."), false) } else { ("You have the newest version.".into(), false) });
                    }
                    self.brew_ahead();
                    self.move_look();
                }
                // Not said unless it was asked by hand: no internet is normal in many places.
                // GitHub was reached but gave nothing to use (too many requests from this address, say): there
                // is internet, so this doesn't count towards stopping.
                Err((e, true)) => {
                    self.prefs.update_fails = 0;
                    if self.prefs.airgapped_auto {
                        self.prefs.airgapped = false;
                        self.prefs.airgapped_auto = false;
                    }
                    self.save();
                    if by_hand {
                        self.update.said = Some((e, true));
                    }
                }
                Err((e, false)) if by_hand => self.update.said = Some((e, true)),
                Err(_) if early => {}
                Err(_) => {
                    let (fails, stop) = after_try(false, self.prefs.update_fails);
                    self.prefs.update_fails = fails;
                    if stop && !self.prefs.airgapped {
                        self.prefs.airgapped = true;
                        self.prefs.airgapped_auto = true;
                        self.airgap_auto_on();
                    }
                    self.save();
                }
            }
            return;
        }
        if !self.prefs.update_check || self.airgapped() {
            self.update.started = true;
            if let Some(a) = &self.update.ahead {
                a.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            return;
        }
        let first = !std::mem::replace(&mut self.update.started, true) && !self.demo;
        let is_due = due(now(), self.prefs.update_last, self.prefs.update_tried);
        if is_due || first {
            self.update_ask(false);
            self.update.early = !is_due;
        }
    }

    pub(super) fn update_ask(&mut self, by_hand: bool) {
        if self.screenshot.is_some() || self.update.asking {
            return;
        }
        // By hand is only offered where the person may: never when the installation says air-gapped.
        if self.airgap_forced() {
            return;
        }
        self.update.asking = true;
        self.update.by_hand = by_hand;
        if !by_hand {
            self.prefs.update_tried = now();
            self.save();
        }
        self.update.said = by_hand.then(|| (String::new(), false));
        let (got, ctx) = (self.update.got.clone(), self.egui_ctx.clone());
        std::thread::spawn(move || {
            let a = ask();
            if let Ok(mut g) = got.lock() {
                *g = Some(a);
            }
            ctx.request_repaint();
        });
    }

    /// The notes of a newer version, as GitHub has them: what's new in it, then (on a click) in the versions between.
    fn update_notes_show(&mut self, ui: &mut Ui, v: &str, gap: bool) {
        let notes = if self.screenshot.is_some() { SAMPLE_NOTES.to_string() } else { self.prefs.update_notes.clone() };
        egui::CollapsingHeader::new(RichText::new(format!("What's new in {v}")).strong().color(TEXT_DEFAULT())).id_salt("update-notes").default_open(true).show(ui, |ui| {
            if notes.is_empty() {
                settings::hint(ui, "GitHub's answer had no notes for it. They're on the download page.");
            } else {
                notes_ui(ui, &notes);
            }
        });
        if gap || self.screenshot.is_some() {
            return;
        }
        if let Some(got) = self.update.earlier.lock().ok().and_then(|g| g.clone()) {
            match got {
                Ok(list) if list.is_empty() => settings::hint(ui, &format!("No version came between yours and {v}.")),
                Ok(list) => {
                    for (ver, n) in list {
                        egui::CollapsingHeader::new(RichText::new(format!("What's new in {ver}")).strong().color(TEXT_DEFAULT())).id_salt(("update-notes", ver.clone())).default_open(false).show(ui, |ui| {
                            if n.is_empty() {
                                settings::hint(ui, "No notes.");
                            } else {
                                notes_ui(ui, &n);
                            }
                        });
                    }
                }
                Err(e) => work::said(ui, &e, WARNING()),
            }
            return;
        }
        ui.horizontal(|ui| {
            if self.update.earlier_asking {
                ui.spinner();
            } else if button(ui, "Versions in between", false, false) {
                self.update.earlier_asking = true;
                let (got, ctx, latest) = (self.update.earlier.clone(), ui.ctx().clone(), v.to_string());
                std::thread::spawn(move || {
                    let a = get_json(RELEASES).map(|l| between(&l, env!("CARGO_PKG_VERSION"), &latest)).map_err(|e| e.0);
                    if let Ok(mut g) = got.lock() {
                        *g = Some(a);
                    }
                    ctx.request_repaint();
                });
            }
            ui.label(RichText::new("The notes of the versions between yours and this one, if any. Asks github.com once.").color(TEXT_MUTED()));
        });
    }

    /// The top bar: a few words when there is a newer version; a click leads to Settings > About.
    pub(super) fn update_top(&mut self, ui: &mut Ui) {
        if let Some(t) = self.paused_top() {
            // Long: fewer words where the bar is narrow, the whole in the tip.
            let room = ui.available_width() - u(96.0);
            let short = t.replace("Air-gapped switched on by itself: ", "Air-gapped: ");
            let shown = if room >= z(330.0) { Some(t.as_str()) } else if room >= z(200.0) { Some(short.as_str()) } else { None };
            if let Some(shown) = shown {
                let tip = format!("{t}. github.com couldn't be reached three times, a day apart. While Air-gapped is on, the Ai Agent only reports to Slack, Mattermost and Email; channels of other kinds are kept and send nothing. Click for the channels.");
                let b = ui.add(egui::Button::new(RichText::new(shown).size(z(12.5)).color(WARNING())).frame(false)).on_hover_text(tip);
                if b.clicked() {
                    self.update.paused_seen = true;
                    if self.power_shown("incident") {
                        self.agent.tab = 2;
                        self.navigate(View::Agent, None);
                    } else {
                        self.settings_section = "About";
                        if self.view != View::Settings {
                            self.navigate(View::Settings, None);
                        }
                    }
                }
            }
        }
        let there = self.update_there();
        if there.is_none() && !self.move_there() && self.update.brew.is_none() {
            return;
        }
        // The move is put away like a version is: by the number of the one that runs.
        let v = there.clone().unwrap_or_else(|| env!("CARGO_PKG_VERSION").into());
        let state = self.brew_state();
        // Only where the bar has room for it: Settings > About says it too.
        let room = ui.available_width() - u(96.0);
        let long = if there.is_none() && state == BrewState::No { 220.0 } else { 130.0 };
        if (state == BrewState::No && v == self.prefs.update_skip) || room < z(long) {
            return;
        }
        let brews = matches!(self.how_here(), How::Brew(_)) && (state != BrewState::No || !self.airgapped());
        let failed = self.update.ahead.as_ref().is_some_and(|a| a.version == v && matches!(a.ended(), Some(Err(_))));
        let smooth = self.brew_ended().is_some_and(|e| e.smooth());
        let c = match there {
            Some(_) => corner(&v, brews, state, smooth, self.brew_ready(&v), failed),
            None if brews => move_corner(state, smooth),
            None => return,
        };
        let b = if c.look == Look::Bright {
            let now = ui.input(|i| i.time);
            if self.update.lit.as_ref().is_none_or(|l| l.0 != c.words) {
                self.update.lit = Some((c.words.clone(), now));
            }
            let since = self.update.lit.as_ref().map_or(0.0, |l| now - l.1);
            // Without the version where the bar is narrow; it's in the tip.
            let words = if room < z(200.0) { c.words.split(" · ").next().unwrap_or(&c.words) } else { &c.words };
            bright(ui, words, pulse(since).filter(|_| self.screenshot.is_none()))
        } else {
            ui.add(egui::Button::new(RichText::new(c.words).size(z(12.5)).color(if c.look == Look::Warn { WARNING() } else { PRIMARY() })).frame(false))
        };
        if !b.on_hover_text(c.tip).clicked() {
            return;
        }
        if c.restarts {
            self.brew_click();
        } else {
            self.settings_section = "About";
            if self.view != View::Settings {
                self.navigate(View::Settings, None);
            }
        }
    }

    /// Whether the move to the new tap is offered: nothing newer is there, and the app comes from the old one.
    fn move_there(&self) -> bool {
        if self.screenshot.is_some() {
            return std::env::var("KUBEDOG_SHOT_BREW").as_deref() == Ok("move");
        }
        self.prefs.update_check && self.update_there().is_none() && self.update.movable.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// After an answer from GitHub: does the newest version run, and come from the old tap? Homebrew's record of the app
    /// is read, and only when that names the old tap is Homebrew asked what is there. No answer: nothing is offered.
    fn move_look(&mut self) {
        let (gap, how) = (self.airgapped(), self.how_here());
        if self.screenshot.is_some() || self.demo || self.update.brew.is_some() || !move_wanted(&self.prefs, gap, how, env!("CARGO_PKG_VERSION")) {
            return;
        }
        let (movable, ctx) = (self.update.movable.clone(), self.egui_ctx.clone());
        std::thread::spawn(move || {
            let Some(program) = crate::kube::find_program("brew").filter(|p| brew::from_old_tap(p)) else { return };
            // What it says while it is asked isn't kept.
            let Ok(file) = std::fs::File::options().write(true).open(if cfg!(windows) { "NUL" } else { "/dev/null" }) else { return };
            let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
            let can = brew::Run { brew: &program, file: &file, tick: &|| {}, here: app_bundle(&exe), ready: false, newest: true }.can_move();
            movable.store(can, std::sync::atomic::Ordering::Relaxed);
            ctx.request_repaint();
        });
    }

    /// How this Kubedog got here. While Homebrew replaces the app, its place says nothing: then as it was before.
    fn how_here(&mut self) -> How {
        if let Some(b) = &self.update.brew {
            return How::Brew(b.line);
        }
        if self.screenshot.is_some() && std::env::var("KUBEDOG_SHOT_BREW").is_ok() {
            return How::Brew("brew upgrade --cask kubedog-app");
        }
        *self.update.how.get_or_insert_with(|| {
            let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
            let cask = ["/opt/homebrew/Caskroom/kubedog-app", "/usr/local/Caskroom/kubedog-app"].iter().any(|d| std::path::Path::new(d).is_dir());
            how(&exe, cask)
        })
    }

    /// Whether Homebrew downloaded this version already, now or in a run of Kubedog before this one.
    fn brew_ready(&self, v: &str) -> bool {
        if self.screenshot.is_some() {
            return std::env::var("KUBEDOG_SHOT_BREW").as_deref() == Ok("ready");
        }
        self.prefs.update_ready == v
    }

    /// A click on "Restart to update": the install with a restart after it, or the restart when that is all that's left.
    fn brew_click(&mut self) {
        if self.brew_ended().is_some_and(|e| e.smooth()) {
            self.restart();
        } else if let How::Brew(line) = self.how_here() {
            self.brew_start(line, true);
        }
    }

    /// Every frame: remembers what Homebrew got ready, and ends a click on "Restart to update".
    fn brew_tick(&mut self) {
        let got = self.update.ahead.as_ref().filter(|a| a.version != self.prefs.update_ready && a.ended() == Some(Ok(())));
        if let Some(v) = got.map(|a| a.version.clone()) {
            self.prefs.update_ready = v;
            self.save();
        }
        let Some(end) = self.update.brew.as_ref().filter(|b| b.auto).and_then(brew::Job::ended) else { return };
        if let Some(b) = &mut self.update.brew {
            b.auto = false;
        }
        if end.smooth() {
            self.restart();
        } else {
            self.toast(format!("{} Settings > About says why, and what to do.", if end.restart { "Kubedog was updated, but not all of it went well." } else { "Kubedog's update didn't finish." }), true);
        }
    }

    /// After an answer from GitHub: when it names a newer version, Homebrew gets it ready in the background. So at most
    /// once per look (at start and every four hours), and not again once it's there. What goes wrong is said in
    /// Settings > About; the next look tries again.
    fn brew_ahead(&mut self) {
        let busy = self.update.brew.is_some() || self.update.ahead.as_ref().is_some_and(|a| a.ended().is_none());
        if self.screenshot.is_some() || self.demo || busy {
            return;
        }
        let (gap, how) = (self.airgapped(), self.how_here());
        let Some((line, version)) = ahead_wanted(&self.prefs, gap, how, env!("CARGO_PKG_VERSION")) else { return };
        let job = self.update.ahead.insert(brew::Ahead::new(version.clone()));
        let (out, end, stop, one, ctx) = (job.out.clone(), job.end.clone(), job.stop.clone(), self.update.one.clone(), self.egui_ctx.clone());
        std::thread::spawn(move || {
            let _one = brew::turn(&one, &|| {});
            let log = std::env::temp_dir().join(format!("kubedog-homebrew-ahead-{}.log", std::process::id()));
            let how = match (crate::kube::find_program("brew"), std::fs::File::create(&log)) {
                (Some(program), Ok(file)) => {
                    let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
                    brew::Run { brew: &program, file: &file, tick: &|| {}, here: app_bundle(&exe), ready: false, newest: false }.ahead(line, &version, &stop)
                }
                (None, _) => Err("Homebrew (brew) wasn't found on this computer.".into()),
                _ => Err("A file for what Homebrew says couldn't be made.".into()),
            };
            if let Ok(mut o) = out.lock() {
                *o = log_end(&log);
            }
            let _ = std::fs::remove_file(&log);
            if let Ok(mut e) = end.lock() {
                *e = Some(how);
            }
            ctx.request_repaint();
        });
    }

    /// How the last run of Homebrew ended; made up in a screenshot (KUBEDOG_SHOT_BREW).
    fn brew_ended(&self) -> Option<brew::End> {
        if self.screenshot.is_some() {
            return std::env::var("KUBEDOG_SHOT_BREW").ok().filter(|v| !matches!(v.as_str(), "1" | "running" | "ready" | "move")).map(|v| brew::End::sample(&v));
        }
        self.update.brew.as_ref()?.ended()
    }

    fn brew_state(&self) -> BrewState {
        let running = if self.screenshot.is_some() { std::env::var("KUBEDOG_SHOT_BREW").as_deref() == Ok("running") } else { self.update.brew.is_some() };
        self.brew_ended().map_or(if running { BrewState::Running } else { BrewState::No }, |e| e.state())
    }

    /// Starts Homebrew, after a click. `auto`: Kubedog starts again by itself when it went well. Never in a screenshot.
    fn brew_start(&mut self, line: &'static str, auto: bool) {
        if self.screenshot.is_some() || self.brew_state() == BrewState::Running || self.airgapped() {
            return;
        }
        // A second try reads the lists again.
        let newest = !newer(&self.prefs.update_latest, env!("CARGO_PKG_VERSION"));
        let ready = self.update.brew.is_none() && self.update_there().is_some_and(|v| self.brew_ready(&v));
        if let Some(a) = &self.update.ahead {
            a.stop.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        let one = self.update.one.clone();
        let mut job = brew::Job::next(self.update.brew.as_ref(), line);
        job.auto = auto;
        let (out, end, before, ctx) = (job.out.clone(), job.end.clone(), job.before.clone(), self.egui_ctx.clone());
        let job = self.update.brew.insert(job);
        let Some(program) = crate::kube::find_program("brew") else { return job.fail("Homebrew (brew) wasn't found on this computer.") };
        // What Homebrew says goes to a file, not to Kubedog: closing Kubedog meanwhile doesn't stop it halfway.
        let log = std::env::temp_dir().join(format!("kubedog-homebrew-{}.log", std::process::id()));
        let Ok(file) = std::fs::File::create(&log) else { return job.fail("A file for what Homebrew says couldn't be made.") };
        std::thread::spawn(move || {
            let show = |out: &Arc<Mutex<String>>| {
                if let Ok(mut o) = out.lock() {
                    *o = log_end(&log);
                }
                ctx.request_repaint();
            };
            let mut steps = brew_steps(line);
            if line == "brew upgrade kubedog" {
                let receipt = std::env::current_exe().ok()
                    .and_then(|exe| std::fs::canonicalize(exe).ok())
                    .and_then(|exe| Some(exe.parent()?.parent()?.join("INSTALL_RECEIPT.json")))
                    .and_then(|path| std::fs::read_to_string(path).ok()).unwrap_or_default();
                if let Some(name) = installed_formula(&receipt) {
                    steps[1][1] = name;
                }
            }
            let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
            let run = brew::Run { brew: &program, file: &file, tick: &|| show(&out), here: app_bundle(&exe), ready, newest };
            let _one = brew::turn(&one, &|| {
                run.note("Waiting for the Homebrew that runs in the background to end its step.");
                show(&out);
            });
            let how = run.go(&steps, &before);
            show(&out);
            let _ = std::fs::remove_file(&log);
            if let Ok(mut e) = end.lock() {
                *e = Some(how);
            }
            ctx.request_repaint();
        });
    }

    /// Starts Kubedog again (the newly installed one) and closes this one.
    fn restart(&mut self) {
        if self.screenshot.is_some() {
            return;
        }
        let exe = std::env::current_exe().map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
        let started = match app_bundle(&exe) {
            // Where Homebrew put the new one: this may be another copy, which would only offer the same update again.
            Some(app) => {
                let new = crate::kube::find_program("brew").map(|b| brew::app_place(&b)).filter(|p| p.is_dir()).unwrap_or_else(|| app.into());
                std::process::Command::new("/usr/bin/open").arg("-n").arg(new).spawn()
            }
            // Homebrew's own folder for the old version is gone; its link leads to the new one.
            None => std::process::Command::new(crate::kube::find_program("kubedog").unwrap_or_else(|| exe.clone().into())).spawn(),
        };
        match started {
            Ok(_) => self.egui_ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Err(e) => {
                let t = format!("Kubedog couldn't be started again: {e}. Close it and open it yourself.");
                self.update.said = Some((t.clone(), true));
                self.toast(t, true);
            }
        }
    }

    /// Where Homebrew installed Kubedog: a button that lets Homebrew update it, and the line to do it by hand.
    fn settings_brew(&mut self, ui: &mut Ui, v: &str, line: &'static str, airgapped: bool) {
        let state = self.brew_state();
        let ended = self.brew_ended().unwrap_or_default();
        let by_hand = |ui: &mut Ui, line: &str| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(line).monospace().size(z(13.0)).color(TEXT_DEFAULT()));
                if button(ui, "Copy", false, false) {
                    ui.ctx().copy_text(line.to_string());
                }
            });
        };
        match state {
            BrewState::No | BrewState::Failed if airgapped => {
                settings::hint(ui, "Homebrew installed this Kubedog. Close Kubedog and run this in a terminal:");
                by_hand(ui, line);
            }
            BrewState::No => {
                let ready = self.brew_ready(v);
                match self.update.ahead.as_ref().filter(|a| !ready && a.version == v).map(|a| a.ended()) {
                    Some(None) => settings::hint(ui, &format!("Homebrew is downloading {v} in the background. Nothing is installed before a click.")),
                    Some(Some(Err(why))) => work::said(ui, &format!("{v} couldn't be downloaded beforehand. {why} What Homebrew said is below. The button tries it all again."), WARNING()),
                    _ if ready => settings::hint(ui, &format!("{v} is downloaded. The button installs it and then starts Kubedog again; shells open in Kubedog end.")),
                    _ => {}
                }
                settings::hint(ui, "Homebrew installed this Kubedog and can update it. It downloads the new version from GitHub and replaces this one; nothing else is updated. What came from the old tap, pezzking/tap, moves to the new one, eagletlabs/tap, and Homebrew is told to trust Kubedog there. Kubedog keeps running meanwhile.");
                ui.add_space(4.0);
                if button(ui, if ready { "Restart to update" } else { "Update with Homebrew" }, true, false) {
                    self.brew_start(line, ready);
                }
                ui.add_space(6.0);
                settings::hint(ui, "Or close Kubedog and run this in a terminal:");
                by_hand(ui, line);
            }
            BrewState::Running => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    let then = if self.update.brew.as_ref().is_some_and(|b| b.auto) { " Kubedog starts again by itself when it's done." } else { "" };
                    ui.label(RichText::new(format!("Homebrew is updating Kubedog. This can take a few minutes.{then}")).color(TEXT_DEFAULT()));
                });
            }
            BrewState::Done | BrewState::Failed | BrewState::Gone => {
                work::said(ui, &ended.words(), if ended.well() { SUCCESS() } else { WARNING() });
                let line_by_hand = ended.by_hand();
                if !line_by_hand.is_empty() {
                    ui.add_space(6.0);
                    by_hand(ui, &line_by_hand);
                }
                if state != BrewState::Done && !airgapped {
                    ui.add_space(4.0);
                    if button(ui, "Try again", false, false) {
                        self.brew_start(line, false);
                    }
                }
                if ended.restart {
                    ui.add_space(6.0);
                    if button(ui, "Restart Kubedog", true, false) {
                        self.restart();
                    }
                    if let Some((t, true)) = self.update.said.as_ref().filter(|s| !s.0.is_empty()) {
                        ui.add_space(6.0);
                        work::said(ui, t, WARNING());
                    }
                }
            }
        }
        let said = if self.screenshot.is_some() && state != BrewState::No { "brew update\nAlready up-to-date.\nbrew upgrade --cask kubedog-app\n==> Upgrading 1 outdated package".to_string() } else {
            // A download in the background is only worth its words when it failed.
            let ahead = self.update.ahead.as_ref().filter(|a| matches!(a.ended(), Some(Err(_)))).map(|a| &a.out);
            self.update.brew.as_ref().map(|b| &b.out).or(ahead).and_then(|o| o.lock().ok().map(|o| tail(&o, 8))).unwrap_or_default()
        };
        if !said.is_empty() {
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(said).monospace().size(z(11.5)).color(TEXT_MUTED())).wrap());
        }
    }

    /// Settings > About, without a newer version: the move to the new tap, and how it went.
    fn settings_move(&mut self, ui: &mut Ui, airgapped: bool) {
        let How::Brew(line) = self.how_here() else { return };
        if self.brew_state() != BrewState::No {
            return self.settings_brew(ui, "", line, airgapped);
        }
        work::said(ui, "Homebrew has this Kubedog from its old tap, pezzking/tap.", TEXT_DEFAULT());
        settings::hint(ui, "You have the newest version, and the old tap gets the same ones for now. The button installs the same version from the new tap, eagletlabs/tap, tells Homebrew to trust Kubedog there, and starts Kubedog again; shells open in Kubedog end. Your settings stay. The program kubedog comes along when that brings it a newer version.");
        ui.add_space(4.0);
        if button(ui, "Restart to move to the new tap", true, false) {
            self.brew_start(line, true);
        }
        ui.add_space(6.0);
        let mine = env!("CARGO_PKG_VERSION");
        if self.prefs.update_skip == mine {
            settings::hint(ui, "Not shown in the top bar for this version.");
        } else if button(ui, "Don't remind me of the move", false, false) {
            self.prefs.update_skip = mine.into();
            self.save();
        }
    }

    /// Settings > About: the switch, what is known, and how to update.
    pub(super) fn settings_update(&mut self, ui: &mut Ui) {
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(RichText::new("Internet and updates").size(z(15.0)).strong().color(TEXT_DEFAULT()));
            ui.add_space(4.0);
            let (forced, mut gap, auto) = self.airgap_state();
            if ui.add_enabled(!forced, egui::Checkbox::new(&mut gap, "Air-gapped: Kubedog never asks the internet by itself")).changed() {
                self.prefs.airgapped = gap;
                self.prefs.airgapped_auto = false;
                // Switched off by hand: start counting again, and look soon.
                self.prefs.update_fails = 0;
                self.prefs.update_tried = 0;
                self.update.said = None;
                self.save();
            }
            if forced {
                settings::hint(ui, "Set by how Kubedog was installed: a file named airgapped next to the program, or KUBEDOG_AIRGAPPED. It can't be switched off here.");
            } else if auto {
                work::said(ui, "Switched on by itself: github.com couldn't be reached three times, a day apart. Reaching it switches this off again.", WARNING());
                let n = paused_count(&self.prefs.channels);
                if n > 0 {
                    ui.add_space(4.0);
                    let (what, back) = if n == 1 { ("1 channel of the Ai Agent is paused".to_string(), "Its settings stay; switching Air-gapped off brings it back.") } else { (format!("{n} channels of the Ai Agent are paused"), "Their settings stay; switching Air-gapped off brings them back.") };
                    work::said(ui, &format!("{what}: only Slack, Mattermost and Email are used while Air-gapped is on. {back}"), WARNING());
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if self.update.asking {
                        ui.spinner();
                    } else if button(ui, "Look now", false, false) {
                        self.update_ask(true);
                    }
                    ui.label(RichText::new("Asks github.com once, now.").color(TEXT_MUTED()));
                });
                if let Some((t, _)) = self.update.said.as_ref().filter(|s| !s.0.is_empty()) {
                    ui.add_space(6.0);
                    work::said(ui, t, WARNING());
                }
            } else {
                settings::hint(ui, "Air-gapped stops automatic version and GitHub star checks. Air-gapped also keeps the Ai Agent to Slack, Mattermost and Email channels: channels of other kinds are kept and send nothing. What you set up yourself (AI, Grafana, Proxmox, Elasticsearch, channels of those three kinds) still goes where you point it.");
            }
            ui.add_space(10.0);
            let mut on = self.prefs.update_check && !gap;
            if ui.add_enabled(!gap, egui::Checkbox::new(&mut on, "Look automatically for new versions")).changed() {
                self.prefs.update_check = on;
                self.prefs.update_fails = 0;
                self.update.said = None;
                self.save();
            }
            settings::hint(ui, "With automatic checks on, the star button also checks once per session through the GitHub CLI whether your account has starred Kubedog. At every start and every four hours Kubedog asks github.com which version is the newest. The version check sends no account or cluster information. When there is a newer one and Homebrew installed this Kubedog, Homebrew updates itself and its lists (brew update) and downloads that version (brew fetch) in the background; Kubedog is installed only after a click. After a look that couldn't reach GitHub it waits a day; after three of those it stops and switches Air-gapped on.");
            ui.add_space(8.0);
            if self.update_there().is_none() && (self.move_there() && !gap || self.update.brew.is_some()) {
                self.settings_move(ui, gap);
                ui.add_space(8.0);
            }
            match self.update_there() {
                Some(v) => {
                    work::said(ui, &format!("Kubedog {v} is available. You have {}.", env!("CARGO_PKG_VERSION")), TEXT_DEFAULT());
                    ui.add_space(6.0);
                    self.update_notes_show(ui, &v, gap);
                    ui.add_space(6.0);
                    match self.how_here() {
                        How::Brew(line) => self.settings_brew(ui, &v, line, gap),
                        How::Page => {
                            settings::hint(ui, "The download page has the installer for Windows and the files for Linux and macOS. It opens in your browser.");
                            if button(ui, "Open the download page", true, false) {
                                ui.ctx().open_url(egui::OpenUrl::new_tab(PAGE));
                            }
                            // Its address, for a computer whose browser is somewhere else.
                            link::address(ui, PAGE, PAGE, true, link::Style::new(12.5));
                        }
                    }
                    ui.add_space(6.0);
                    if self.prefs.update_skip == v {
                        settings::hint(ui, "Not shown in the top bar for this version.");
                    } else if button(ui, "Don't remind me of this version", false, false) {
                        self.prefs.update_skip = v;
                        self.save();
                    }
                }
                None if self.prefs.update_check && !gap => {
                    ui.horizontal(|ui| {
                        if self.update.asking {
                            ui.spinner();
                        } else if button(ui, "Look now", false, false) {
                            self.update_ask(true);
                        }
                        let known = !self.prefs.update_latest.is_empty() && self.prefs.update_last > 0;
                        ui.label(RichText::new(if known { "No newer version was found at the last look." } else { "Not known yet: GitHub hasn't answered." }).color(TEXT_MUTED()));
                    });
                    if let Some((t, bad)) = self.update.said.as_ref().filter(|s| !s.0.is_empty()) {
                        ui.add_space(6.0);
                        work::said(ui, t, if *bad { WARNING() } else { SUCCESS() });
                    }
                }
                // The look is switched off, but one was asked for by hand (the menu's "Check for Updates…").
                None => {
                    if self.update.asking && !gap {
                        ui.spinner();
                    }
                    if let Some((t, bad)) = self.update.said.as_ref().filter(|s| !s.0.is_empty()) {
                        work::said(ui, t, if *bad { WARNING() } else { SUCCESS() });
                    }
                }
            }
        });
    }
}

/// Made up, for pictures.
const SAMPLE_NOTES: &str = "**Windows:** the installer is smaller.\n\n- **A new column on Pods.** It says which node a pod runs on.\n- **Fixed:** a list that stayed empty after a refresh.\n\nNot tried yet: this release on Linux.";

/// Release notes as GitHub has them (a few kinds of Markdown), drawn as plain text: headings, bullets, paragraphs.
/// No links opened, no pictures loaded.
fn notes_ui(ui: &mut Ui, notes: &str) {
    for line in notes.lines().map(str::trim_end) {
        if line.trim().is_empty() {
            ui.add_space(4.0);
            continue;
        }
        let t = line.trim_start();
        if let Some(h) = t.strip_prefix("### ").or_else(|| t.strip_prefix("## ")).or_else(|| t.strip_prefix("# ")) {
            ui.label(RichText::new(plain(h)).strong().color(TEXT_DEFAULT()));
        } else if let Some(b) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
            ui.horizontal_top(|ui| {
                ui.add_space(u(8.0));
                ui.label(RichText::new("•").color(TEXT_MUTED()));
                ui.add(egui::Label::new(RichText::new(plain(b)).color(TEXT_DEFAULT())).wrap());
            });
        } else if t.starts_with("![") {
            continue;
        } else {
            ui.add(egui::Label::new(RichText::new(plain(t)).color(TEXT_DEFAULT())).wrap());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upgrades_the_installed_formula_when_both_taps_are_present() {
        for tap in ["shop/tap", "web-1/tap"] {
            let receipt = serde_json::json!({"source": {"tap": tap}});
            assert_eq!(installed_formula(&receipt.to_string()), Some(format!("{tap}/kubedog")));
        }
        assert_eq!(installed_formula(""), None);
        for tap in ["", "/tap", "homebrew/core", "--force/tap", "../tap", "shop extra/tap", "shop/tap/x/tap"] {
            let receipt = serde_json::json!({"source": {"tap": tap}});
            assert_eq!(installed_formula(&receipt.to_string()), None);
        }
    }

    #[test]
    fn what_homebrew_is_asked() {
        assert_eq!(brew_steps("brew upgrade --cask kubedog-app"), [vec!["update".to_string()], vec!["upgrade".into(), "--cask".into(), "kubedog-app".into()]]);
        assert_eq!(brew_steps("brew upgrade kubedog")[1], ["upgrade", "kubedog"]);
        assert_eq!(tail("a\n\nb\nc\n", 2), "b\nc");
        assert_eq!(tail("", 3), "");
        assert_eq!(app_bundle("/Applications/Kubedog.app/Contents/MacOS/kubedog"), Some("/Applications/Kubedog.app"));
        assert_eq!(app_bundle("/opt/homebrew/Cellar/kubedog/0.9.0/bin/kubedog"), None);
    }

    #[test]
    fn which_version_is_newer() {
        assert!(newer("0.7.2", "0.7.1") && newer("v0.8.0", "0.7.9") && newer("0.10.0", "0.9.9") && newer("1.0.0", "0.99.99"));
        assert!(!newer("0.7.1", "0.7.1") && !newer("0.7.0", "0.7.1") && !newer("0.9.9", "0.10.0"));
        // What isn't a plain version is never "newer".
        for bad in ["", "v", "0.8", "0.8.0.1", "0.8.0-rc1", "0.8.x", "9999999.0.0", "0..1", " 0.8.0", "0.8.0\n", "../../x"] {
            assert!(!newer(bad, "0.7.1"), "{bad:?}");
        }
    }

    #[test]
    fn what_is_new() {
        let r = serde_json::json!({"tag_name": "v0.9.0", "body": "**Windows:** smaller.\r\n\r\n- **New.** A [page](https://example.com).\r\n\r\n**Install:** on a Mac ...\r\n\r\nmacOS: built."});
        assert_eq!(notes_in(&r), "**Windows:** smaller.\n\n- **New.** A [page](https://example.com).");
        assert_eq!(plain("- **New.** A [page](https://example.com), `kubectl`."), "- New. A page, kubectl.");
        assert_eq!(plain("a [b] c"), "a [b] c");
        let list = serde_json::json!([
            {"tag_name": "v0.9.0", "body": "nine"}, {"tag_name": "v0.8.1", "body": "eight one"}, {"tag_name": "v0.8.0", "body": "eight"},
            {"tag_name": "v0.7.0", "body": "seven"}, {"tag_name": "v0.8.2", "prerelease": true, "body": "pre"}
        ]);
        assert_eq!(between(&list, "0.7.0", "0.9.0"), [("0.8.1".to_string(), "eight one".to_string()), ("0.8.0".into(), "eight".into())]);
        assert!(between(&list, "0.8.1", "0.9.0").is_empty());
    }

    #[test]
    fn what_github_says() {
        assert_eq!(latest_in(&serde_json::json!({"tag_name": "v0.8.0", "draft": false, "prerelease": false})), Some("0.8.0".into()));
        assert_eq!(latest_in(&serde_json::json!({"tag_name": "0.8.0"})), Some("0.8.0".into()));
        assert_eq!(latest_in(&serde_json::json!({"tag_name": "v0.8.0", "prerelease": true})), None);
        assert_eq!(latest_in(&serde_json::json!({"tag_name": "v0.8.0", "draft": true})), None);
        assert_eq!(latest_in(&serde_json::json!({"tag_name": "<b>0.8.0</b>"})), None);
        assert_eq!(latest_in(&serde_json::json!({"message": "Not Found"})), None);
    }

    #[test]
    fn once_a_day() {
        let now = 1_000_000;
        // Never looked, or a clock that went back: now.
        assert!(due(now, 0, 0) && due(now, 2_000_000, 0) && due(now, 0, now + 50));
        // After an answer: four hours, also when that look was by hand (which leaves `tried` alone).
        assert!(!due(now, now, now) && !due(now, now - OFTEN + 1, now - OFTEN + 1) && due(now, now - OFTEN, now - OFTEN));
        assert!(!due(now, now - 60, now - 2 * DAY) && due(now, now - OFTEN, now - 2 * DAY));
        // After a try without an answer: a day, whatever was known before.
        assert!(!due(now, 0, now - 10) && !due(now, 0, now - DAY + 1) && !due(now, now - 2 * DAY, now - OFTEN));
        assert!(due(now, 0, now - DAY) && due(now, now - 2 * DAY, now - DAY));
    }

    #[test]
    fn three_tries_without_an_answer_stop_it() {
        assert_eq!(after_try(false, 0), (1, false));
        assert_eq!(after_try(false, 1), (2, false));
        assert_eq!(after_try(false, 2), (3, true));
        assert_eq!(after_try(false, u32::MAX), (u32::MAX, true));
        assert_eq!(after_try(true, 2), (0, false));
    }

    #[test]
    fn air_gapped_by_the_installation() {
        assert!(forced_by(None, true) && !forced_by(None, false));
        assert!(forced_by(Some("1"), false) && forced_by(Some("yes"), false) && forced_by(Some(" TRUE "), false));
        // Said plainly in the environment, it goes before the file.
        assert!(!forced_by(Some("0"), true) && !forced_by(Some("off"), true) && !forced_by(Some("No"), true));
        assert!(forced_by(Some(""), true) && !forced_by(Some("  "), false));
    }

    #[test]
    fn channels_paused_by_air_gapped() {
        use report::ChannelKind::*;
        let ch = |kind, on| report::Channel { id: "c".into(), kind, on, ..Default::default() };
        // Slack, Mattermost and Email go on; every other kind that is on is paused; one that is off isn't counted.
        assert_eq!(paused_count(&[ch(Slack, true), ch(Mattermost, true), ch(Email, true)]), 0);
        assert_eq!(paused_count(&[ch(Slack, true), ch(Signal, true), ch(WhatsApp, false)]), 1);
        assert_eq!(paused_count(&[ch(Webhook, true), ch(Teams, true), ch(Telegram, true), ch(Discord, true), ch(Signal, true), ch(WhatsApp, true)]), 6);
        assert_eq!(paused_count(&[]), 0);
        // Nothing to say when nothing is paused.
        assert_eq!(paused_note(0), None);
        assert_eq!(paused_note(1).as_deref(), Some("Air-gapped switched on by itself: 1 channel is paused"));
        assert_eq!(paused_note(3).as_deref(), Some("Air-gapped switched on by itself: 3 channels are paused"));
    }

    #[test]
    fn when_homebrew_gets_a_version_ready() {
        let app = How::Brew("brew upgrade --cask kubedog-app");
        let p = Prefs { update_latest: "0.9.0".into(), ..Default::default() };
        let asks = |p: &Prefs| ahead_wanted(p, false, app, "0.8.0").is_some();
        assert_eq!(ahead_wanted(&p, false, app, "0.8.0"), Some(("brew upgrade --cask kubedog-app", "0.9.0".into())));
        // Not an installation of Homebrew's; Air-gapped, however it came on; no newer version, or none known.
        assert_eq!(ahead_wanted(&p, false, How::Page, "0.8.0"), None);
        assert_eq!(ahead_wanted(&p, true, app, "0.8.0"), None);
        assert_eq!(ahead_wanted(&p, false, app, "0.9.0"), None);
        assert!(!asks(&Prefs::default()));
        // The look is switched off, the version is skipped, or it's there already: not again at every start.
        assert!(!asks(&Prefs { update_check: false, ..p.clone() }));
        assert!(!asks(&Prefs { update_skip: "0.9.0".into(), ..p.clone() }));
        assert!(!asks(&Prefs { update_ready: "0.9.0".into(), ..p.clone() }));
        // The one after it is a new reason; and what is there is remembered.
        let next = Prefs { update_ready: "0.8.5".into(), ..p };
        assert!(asks(&next));
        assert_eq!(prefs_from_json(&prefs_to_json(&next)).update_ready, "0.8.5");
    }

    #[test]
    fn what_the_corner_says() {
        use BrewState::*;
        // Not Homebrew's (or Air-gapped): as it always was, whatever else is known.
        let old = corner("9.9.9", false, No, false, true, true);
        assert_eq!((old.words.as_str(), old.look, old.restarts), ("9.9.9 is available", Look::Plain, false));
        assert_eq!(corner("9.9.9", true, No, false, false, false), old);
        // Ready: the words say what a click does.
        let c = corner("9.9.9", true, No, false, true, false);
        assert_eq!((c.words.as_str(), c.look, c.restarts), ("Restart to update · 9.9.9", Look::Bright, true));
        // It couldn't be had beforehand: still there, and the click leads to the button.
        let c = corner("9.9.9", true, No, false, false, true);
        assert_eq!((c.words.as_str(), c.look, c.restarts), ("9.9.9 is available", Look::Bright, false));
        // A click restarts only where nothing failed.
        assert!(!corner("9.9.9", true, Running, false, true, false).restarts);
        assert!(corner("9.9.9", true, Done, true, true, false).restarts);
        for state in [Done, Failed, Gone] {
            let c = corner("9.9.9", true, state, false, true, false);
            assert!(c.look == Look::Warn && !c.restarts, "{c:?}");
        }
    }

    #[test]
    fn when_the_move_is_offered() {
        let app = How::Brew("brew upgrade --cask kubedog-app");
        let p = Prefs { update_latest: "0.9.0".into(), ..Default::default() };
        assert!(move_wanted(&p, false, app, "0.9.0"));
        // A newer version brings the move with it. Never for the program alone, or what isn't Homebrew's.
        assert!(!move_wanted(&p, false, app, "0.8.0"));
        assert!(!move_wanted(&p, false, How::Brew("brew upgrade kubedog"), "0.9.0") && !move_wanted(&p, false, How::Page, "0.9.0"));
        assert!(!move_wanted(&p, true, app, "0.9.0") && !move_wanted(&Prefs { update_check: false, ..p }, false, app, "0.9.0"));
        let c = move_corner(BrewState::No, false);
        assert!(c.restarts && c.words.contains("new tap") && c.tip.starts_with("Not a new version"));
        assert!(move_corner(BrewState::Done, true).restarts);
        for state in [BrewState::Running, BrewState::Done, BrewState::Failed, BrewState::Gone] {
            assert!(!move_corner(state, false).restarts);
        }
    }

    #[test]
    fn the_pulse_ends_and_then_nothing_is_drawn_again() {
        assert!(pulse(0.0) == Some(0.0) && pulse(0.625).unwrap() > 0.99 && pulse(PULSES).is_none());
        // How soon the next picture is asked for, with the button on screen for a while.
        let next = |since: f64| {
            let ctx = egui::Context::default();
            let mut delay = Duration::ZERO;
            for i in 0..5 {
                let input = egui::RawInput { time: Some(i as f64), ..Default::default() };
                let mut out = ctx.run_ui(input, |ui| {
                    bright(ui, "Restart to update", pulse(since));
                });
                delay = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
                out.textures_delta.clear();
            }
            delay
        };
        assert!(next(1.0) <= Duration::from_millis(40));
        assert_eq!(next(PULSES), Duration::MAX);
    }

    #[test]
    fn how_to_update() {
        let app = "/Applications/Kubedog.app/Contents/MacOS/kubedog";
        assert_eq!(how(app, true), How::Brew("brew upgrade --cask kubedog-app"));
        // The same place, put there from the downloaded disk image.
        assert_eq!(how(app, false), How::Page);
        assert_eq!(how("/opt/homebrew/Cellar/kubedog/0.7.1/bin/kubedog", false), How::Brew("brew upgrade kubedog"));
        assert_eq!(how("/home/linuxbrew/.linuxbrew/bin/kubedog", false), How::Brew("brew upgrade kubedog"));
        assert_eq!(how("C:\\Program Files\\Kubedog\\kubedog.exe", true), How::Page);
        assert_eq!(how("/home/dev/bin/kubedog", false), How::Page);
    }
}
