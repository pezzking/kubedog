//! What Homebrew does: before any click it only gets a newer version ready (`ahead`: reads its lists, downloads).
//! After a click on "Restart to update" or "Update with Homebrew" it updates Kubedog, and moves what came from the old
//! tap to the new one (`go`). The new download is there before anything is removed.
use super::update::BrewState;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};

const OLD: &str = "pezzking/tap";
const NEW: &str = "eagletlabs/tap";
/// Where Homebrew puts the app when nothing else is asked.
const PLACE: &str = "/Applications/Kubedog.app";
/// In the path of an app that macOS runs from a temporary place of its own ("translocation").
const TRANSLOCATED: &str = "/AppTranslocation/";

/// Takes the old one away and puts the new one in its place, in one process of its own: closing Kubedog (or the
/// terminal it was started from) in between doesn't leave a computer without Kubedog. Without an old name, only the
/// install. What is pinned stays: before Homebrew 7.0.23 an uninstall of it ended well without removing it. A formula
/// can have older versions beside the newest; with one left, Homebrew refuses the same name from another tap. An
/// install that fails (another brew can be busy) is tried once more. Never --zap: that would take settings too.
const REPLACE: &str = r#"trap '' HUP INT
brew=$1 kind=$2 old=$3 new=$4 pause=$5
shift 5
if [ -n "$old" ]; then
    pins=$("$brew" list --pinned) || exit 1
    if printf '%s\n' "$pins" | grep -qxF -e "${old##*/}" -e "$old"; then
        echo "$old is pinned."
        exit 1
    fi
    "$brew" uninstall "$kind" "$old" || exit 1
    if [ "$kind" = --formula ] && "$brew" list --formula --versions kubedog >/dev/null 2>&1; then
        "$brew" uninstall --force --formula "$old"
    fi
fi
"$brew" install "$kind" "$new" "$@" && exit 0
echo "Trying the install once more."
sleep "$pause"
"$brew" install "$kind" "$new" "$@""#;

/// The two things Homebrew has of Kubedog.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Pack {
    App,
    Program,
}

impl Pack {
    fn kind(self) -> &'static str {
        if self == Pack::App { "--cask" } else { "--formula" }
    }

    fn name(self) -> &'static str {
        if self == Pack::App { "kubedog-app" } else { "kubedog" }
    }

    fn words(self) -> &'static str {
        if self == Pack::App { "the app" } else { "the program kubedog" }
    }

    fn from(self, tap: &str) -> String {
        format!("{tap}/{}", self.name())
    }

    /// Whether it's in one of Homebrew's lists, from any tap.
    fn is_in(self, list: &[String]) -> bool {
        list.iter().any(|n| n.rsplit('/').next() == Some(self.name()))
    }
}

/// One of them on its way to the new tap.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Move {
    pack: Pack,
    /// The app's folder, where Homebrew put it somewhere else than in /Applications.
    folder: Option<String>,
    /// The old one is gone already, from a try before this one.
    gone: bool,
}

impl Move {
    /// The line that installs it, for a terminal.
    fn line(&self) -> String {
        let folder = self.folder.as_ref().map(|f| format!(" --appdir='{}'", f.replace('\'', r"'\''"))).unwrap_or_default();
        format!("brew install {} {}{folder}", self.pack.kind(), self.pack.from(NEW))
    }
}

/// Why something from the old tap didn't move.
#[derive(Clone, PartialEq, Debug)]
pub(super) enum Why {
    Pinned,
    /// The app isn't where Homebrew put it: that place, and where this Kubedog runs from, if it's the app.
    Elsewhere(String, Option<String>),
    /// Its update where it is failed (a new version may be there all the same): nothing shows that an install works.
    NoUpdate,
    /// It was at the newest version, so nothing showed that Homebrew can install it.
    Newest,
    /// The new tap or the download couldn't be had.
    NoTap,
    NotRemoved,
    /// Another one failed before it.
    Stopped,
}

impl Why {
    fn words(&self) -> String {
        match self {
            Why::Pinned => "it is pinned in Homebrew".into(),
            Why::Elsewhere(place, Some(here)) if here.contains(TRANSLOCATED) => format!("this Kubedog runs from a temporary place of macOS's, not from {place}, where Homebrew put it. Open that one and update there"),
            Why::Elsewhere(place, Some(here)) => format!("Homebrew put it at {place}, and this Kubedog runs from {here}. Move it back there, or open that one, and update again"),
            Why::Elsewhere(place, None) => format!("it is no longer at {place}, where Homebrew put it. Move it back there and update again"),
            Why::NoUpdate => "Homebrew's update of it didn't end well".into(),
            Why::Newest => "it has the newest version already, and moves with a later update".into(),
            Why::NoTap => format!("the new tap, {NEW}, or its download couldn't be had. The next update tries the move again"),
            Why::NotRemoved => "Homebrew couldn't remove the old one".into(),
            Why::Stopped => "the move stopped before it. The next update tries again".into(),
        }
    }
}

/// How a run of Homebrew ended.
#[derive(Clone, Default, PartialEq, Debug)]
pub(super) struct End {
    /// The Kubedog that runs was replaced by a newer one: a restart starts that.
    pub restart: bool,
    /// Removed, and the new one isn't installed.
    pub gone: Vec<Move>,
    moved: Vec<Pack>,
    stayed: Vec<(Pack, Why)>,
    /// The program beside the app couldn't be updated: the line that does it.
    behind: String,
    /// The new tap was added in this run, and whether Homebrew was told to trust Kubedog in it.
    tap: Option<bool>,
    /// What to run by hand when this Kubedog wasn't updated, if a line helps.
    line: String,
}

fn names(packs: &[Pack]) -> String {
    packs.iter().map(|p| p.words()).collect::<Vec<_>>().join(" and ")
}

impl End {
    pub fn state(&self) -> BrewState {
        match (self.gone.is_empty(), self.restart) {
            (false, _) => BrewState::Gone,
            (_, true) => BrewState::Done,
            _ => BrewState::Failed,
        }
    }

    /// Nothing is left to say but that it's done.
    pub fn well(&self) -> bool {
        self.restart && self.gone.is_empty() && self.stayed.is_empty() && self.behind.is_empty()
    }

    /// Kubedog can start again by itself: nothing failed. What stayed did so by a rule (pinned, or a program that is at
    /// the newest version), and there is nothing to do about it.
    pub fn smooth(&self) -> bool {
        self.restart && self.gone.is_empty() && self.behind.is_empty() && self.stayed.iter().all(|s| matches!(s.1, Why::Pinned | Why::Newest))
    }

    /// What the person reads, above the buttons.
    pub fn words(&self) -> String {
        let state = self.state();
        if state == BrewState::Failed && self.moved.is_empty() && self.stayed.is_empty() {
            return "Homebrew didn't finish; nothing was changed by Kubedog. What it said is below. You can try again, or run the line in a terminal:".into();
        }
        let mut say: Vec<String> = vec![match state {
            BrewState::Gone => format!("Missing now: {}. Homebrew removed the old one, but couldn't install the new one from {NEW}.", names(&self.gone.iter().map(|m| m.pack).collect::<Vec<_>>())),
            BrewState::Done => "Homebrew is done.".into(),
            // A new version can be there after an update that failed.
            _ if self.stayed.iter().any(|s| s.1 == Why::NoUpdate) => "Homebrew's update didn't end well.".into(),
            _ => "Homebrew didn't update the Kubedog that runs now.".into(),
        }];
        if !self.moved.is_empty() {
            let (who, comes) = (names(&self.moved), if self.moved.len() > 1 { "come" } else { "comes" });
            say.push(format!("Updated: {who} now {comes} from the new tap, {NEW}, and no longer from {OLD}."));
        }
        for (pack, why) in &self.stayed {
            say.push(format!("Still from {OLD}: {}, because {}.", pack.words(), why.words()));
        }
        if !self.behind.is_empty() {
            say.push(format!("Not updated: {}, because Homebrew's update of it didn't end well.", Pack::Program.words()));
        }
        // Only where nothing else tells that the new tap is there.
        if self.moved.is_empty() && self.gone.is_empty() {
            if let Some(trusted) = self.tap {
                say.push(format!("Nothing was removed. Homebrew has the new tap now{}.", if trusted { " and trusts Kubedog in it" } else { "" }));
            }
        }
        if !self.moved.is_empty() || !self.gone.is_empty() {
            say.push("Your settings are as they were.".into());
        }
        if self.restart {
            // An uninstall and an install don't pass on that this app was opened before, as an upgrade does.
            say.push(format!("The new Kubedog runs after a restart{}.", if self.moved.contains(&Pack::App) { "; macOS may ask once whether to open it" } else { "" }));
        }
        match state {
            BrewState::Gone => say.push("Before you close or restart Kubedog, try again, or run this in a terminal:".into()),
            BrewState::Failed => say.push(format!("What Homebrew said is below. You can try again{}", if self.line.is_empty() { "." } else { ", or run the line in a terminal:" })),
            _ if !self.behind.is_empty() => say.push(format!("What Homebrew said is below. To update {} too, run this in a terminal:", Pack::Program.words())),
            _ => {}
        }
        say.join(" ")
    }

    /// The line to run by hand: what installs the missing ones, or updates the one that isn't.
    pub fn by_hand(&self) -> String {
        if !self.gone.is_empty() {
            return self.gone.iter().map(Move::line).collect::<Vec<_>>().join(" && ");
        }
        if self.restart { self.behind.clone() } else { self.line.clone() }
    }

    /// Made up, for pictures.
    pub fn sample(name: &str) -> End {
        let app = || Move { pack: Pack::App, folder: None, gone: true };
        let line = "brew upgrade --cask kubedog-app".to_string();
        match name {
            "done" => End { restart: true, ..End::default() },
            "moved" => End { restart: true, moved: vec![Pack::App, Pack::Program], tap: Some(true), ..End::default() },
            "stayed" => End { restart: true, stayed: vec![(Pack::App, Why::NoTap)], tap: Some(true), ..End::default() },
            "half" => End { restart: true, moved: vec![Pack::App], stayed: vec![(Pack::Program, Why::Pinned)], tap: Some(true), ..End::default() },
            "kept" => End { stayed: vec![(Pack::App, Why::NotRemoved)], tap: Some(true), line, ..End::default() },
            "behind" => End { restart: true, behind: "brew upgrade eagletlabs/tap/kubedog".into(), ..End::default() },
            "gone" => End { gone: vec![app()], tap: Some(true), ..End::default() },
            _ => End { line, ..End::default() },
        }
    }
}

/// One click on the button: what Homebrew says while it works, and how it ended.
pub(super) struct Job {
    /// The line for this Kubedog when it started: while the app is replaced, its place says nothing.
    pub line: &'static str,
    /// The click was on "Restart to update": Kubedog starts again by itself when it went well.
    pub auto: bool,
    /// What the click before this one left missing.
    pub before: Vec<Move>,
    pub out: Arc<Mutex<String>>,
    pub end: Arc<Mutex<Option<End>>>,
}

impl Job {
    /// The next click, after `last`: it takes over what is missing.
    pub fn next(last: Option<&Job>, line: &'static str) -> Job {
        let before = last.and_then(Job::ended).map(|e| e.gone).unwrap_or_default();
        Job { line, auto: false, before, out: Arc::default(), end: Arc::default() }
    }

    pub fn ended(&self) -> Option<End> {
        self.end.lock().ok()?.clone()
    }

    /// It couldn't even start: what was missing still is.
    pub fn fail(&self, why: &str) {
        if let Ok(mut o) = self.out.lock() {
            *o = why.to_string();
        }
        if let Ok(mut e) = self.end.lock() {
            *e = Some(End { gone: self.before.clone(), line: self.line.to_string(), ..End::default() });
        }
    }
}

/// Getting a newer version ready in the background, without a click.
pub(super) struct Ahead {
    pub version: String,
    /// No further after the step that runs: a click came, or Kubedog may no longer ask the internet.
    pub stop: Arc<AtomicBool>,
    pub out: Arc<Mutex<String>>,
    /// An error says why it isn't ready.
    pub end: Arc<Mutex<Option<Result<(), String>>>>,
}

impl Ahead {
    pub fn new(version: String) -> Ahead {
        Ahead { version, stop: Arc::default(), out: Arc::default(), end: Arc::default() }
    }

    pub fn ended(&self) -> Option<Result<(), String>> {
        self.end.lock().ok()?.clone()
    }
}

/// One Homebrew of Kubedog's at a time: what comes second says so (`waits`) and waits.
pub(super) fn turn<'a>(one: &'a Mutex<()>, waits: &dyn Fn()) -> MutexGuard<'a, ()> {
    match one.try_lock() {
        Ok(g) => g,
        Err(TryLockError::Poisoned(e)) => e.into_inner(),
        Err(TryLockError::WouldBlock) => {
            waits();
            one.lock().unwrap_or_else(|e| e.into_inner())
        }
    }
}

/// Which of the two a line updates.
fn pack_in(mut words: impl Iterator<Item = impl AsRef<str>>) -> Pack {
    if words.any(|a| a.as_ref() == "--cask") { Pack::App } else { Pack::Program }
}

/// Where the app is as Homebrew recorded it: a link next to its records.
pub(super) fn app_place(brew: &Path) -> PathBuf {
    let link = || {
        let versions = std::fs::read_dir(brew.parent()?.parent()?.join("Caskroom/kubedog-app")).ok()?;
        versions.flatten().find_map(|v| std::fs::read_link(v.path().join("Kubedog.app")).ok()).filter(|p| p.is_absolute())
    };
    link().unwrap_or_else(|| PLACE.into())
}

/// Whether the app comes from the old tap, by Homebrew's own record of it. Only that file is read.
pub(super) fn from_old_tap(brew: &Path) -> bool {
    let record = || std::fs::read(brew.parent()?.parent()?.join("Caskroom/kubedog-app/.metadata/INSTALL_RECEIPT.json")).ok();
    let v: serde_json::Value = record().and_then(|r| serde_json::from_slice(&r).ok()).unwrap_or_default();
    v["source"]["tap"] == OLD
}

fn same_place(a: &Path, b: &Path) -> bool {
    a == b || matches!((a.canonicalize(), b.canonicalize()), (Ok(a), Ok(b)) if a == b)
}

/// The program, where what it says goes, what to do while it works, and the `.app` this Kubedog runs from, if any.
pub(super) struct Run<'a> {
    pub brew: &'a Path,
    pub file: &'a std::fs::File,
    pub tick: &'a dyn Fn(),
    pub here: Option<&'a str>,
    /// The version the click is for was downloaded before it, from lists that were read then.
    pub ready: bool,
    /// There is no newer version: the click is for the move to the new tap alone.
    pub newest: bool,
}

impl Run<'_> {
    pub fn note(&self, text: &str) {
        let mut f = self.file;
        let _ = writeln!(f, "{text}");
    }

    fn ready(program: &Path) -> Command {
        let mut c = Command::new(program);
        crate::kube::quiet(&mut c);
        c.env("PATH", crate::kube::child_path()).env("HOMEBREW_NO_ENV_HINTS", "1").env("HOMEBREW_NO_COLOR", "1").env("NONINTERACTIVE", "1").stdin(Stdio::null());
        c
    }

    /// For the move: no newer list halfway (what was downloaded is what gets installed), and nothing else cleaned up.
    fn only_kubedog(c: &mut Command) {
        c.env("HOMEBREW_NO_AUTO_UPDATE", "1").env("HOMEBREW_NO_AUTOREMOVE", "1").env("HOMEBREW_NO_INSTALL_CLEANUP", "1");
    }

    /// Runs it to its end; whether it went well.
    fn wait(&self, mut c: Command) -> bool {
        let (Ok(o), Ok(e)) = (self.file.try_clone(), self.file.try_clone()) else { return false };
        let mut child = match c.stdout(o).stderr(e).spawn() {
            Ok(c) => c,
            Err(e) => {
                self.note(&format!("Homebrew couldn't be started: {e}"));
                return false;
            }
        };
        loop {
            match child.try_wait() {
                Ok(Some(s)) => return s.success(),
                Ok(None) => {
                    (self.tick)();
                    std::thread::sleep(std::time::Duration::from_millis(if cfg!(test) { 10 } else { 400 }));
                }
                Err(_) => return false,
            }
        }
    }

    fn step(&self, args: &[String]) -> bool {
        self.note(&format!("brew {}", args.join(" ")));
        let mut c = Self::ready(self.brew);
        if self.ready {
            // Else `upgrade` reads all lists again by itself when the last time was a few minutes ago.
            c.env("HOMEBREW_NO_AUTO_UPDATE", "1");
        }
        c.args(args);
        self.wait(c)
    }

    fn prepare(&self, args: &[&str]) -> bool {
        self.note(&format!("brew {}", args.join(" ")));
        let mut c = Self::ready(self.brew);
        Self::only_kubedog(&mut c);
        c.args(args);
        self.wait(c)
    }

    /// Homebrew's answer to a question, in words. Nothing when it can't say.
    fn asked(&self, args: &[&str]) -> Option<Vec<String>> {
        let o = Self::ready(self.brew).args(args).output().ok().filter(|o| o.status.success())?;
        Some(String::from_utf8_lossy(&o.stdout).split_whitespace().map(String::from).collect())
    }

    /// What is installed, each with its tap.
    fn installed(&self) -> Option<Vec<String>> {
        self.asked(&["list", "--full-name"])
    }

    /// Whether Homebrew's lists have `version` (or a later one) of it: a release can be on GitHub before it's in a tap.
    fn lists(&self, pack: Pack, name: &str, version: &str) -> bool {
        let Ok(o) = Self::ready(self.brew).args(["info", "--json=v2", pack.kind(), name]).output() else { return false };
        if !o.status.success() {
            self.note(String::from_utf8_lossy(&o.stderr).trim());
        }
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap_or_default();
        let has = if pack == Pack::App { &v["casks"][0]["version"] } else { &v["formulae"][0]["versions"]["stable"] };
        has.as_str().is_some_and(|h| h == version || super::update::newer(h, version))
    }

    /// Whether a click would move the app, with Homebrew asked only what is there. The program alone isn't offered the
    /// move: it moves with a newer version only.
    pub fn can_move(&self) -> bool {
        let (Some(list), Some(pins)) = (self.installed(), self.asked(&["list", "--pinned"])) else { return false };
        list.contains(&Pack::App.from(OLD)) && !Pack::App.is_in(&pins) && self.elsewhere(Pack::App).is_none()
    }

    /// Before any click: Homebrew reads its lists and downloads `version`, each Kubedog from the tap it comes from now.
    /// Nothing is installed, removed, tapped or trusted. Both taps name the same file and Homebrew keeps downloads by
    /// their address, so a move to the new tap finds it too.
    pub fn ahead(&self, line: &str, version: &str, stop: &AtomicBool) -> Result<(), String> {
        let go_on = || if stop.load(Relaxed) { Err("It was stopped.".to_string()) } else { Ok(()) };
        go_on()?;
        let runs = pack_in(line.split(' '));
        let (Some(list), Some(pins)) = (self.installed(), self.asked(&["list", "--pinned"])) else { return Err("Homebrew couldn't say what is installed.".into()) };
        let from = |p: Pack| [OLD, NEW].map(|t| p.from(t)).into_iter().find(|n| list.contains(n));
        let Some(mine) = from(runs) else { return Err(format!("Homebrew didn't install this Kubedog from {NEW} or {OLD}.")) };
        if runs.is_in(&pins) {
            return Err("It is pinned in Homebrew.".into());
        }
        if let Some(why) = self.elsewhere(runs).filter(|_| runs == Pack::App) {
            return Err(format!("Homebrew can't update this one: {}.", why.words()));
        }
        go_on()?;
        self.note("brew update");
        let mut c = Self::ready(self.brew);
        // Nobody clicked: a private tap, read over ssh, must not make a key agent ask for a finger or a password.
        c.env_remove("SSH_AUTH_SOCK").arg("update");
        if !self.wait(c) {
            self.note("Homebrew couldn't read all of its lists again; looking for the new version anyway.");
        }
        go_on()?;
        if !self.lists(runs, &mine, version) {
            return Err(format!("Homebrew doesn't have {version} yet, or can't read it."));
        }
        if !self.prepare(&["fetch", runs.kind(), &mine]) {
            return Err("Homebrew couldn't download it.".into());
        }
        // The other one, where the click takes it along.
        let other = if runs == Pack::App { Pack::Program } else { Pack::App };
        let along = from(other).filter(|n| !other.is_in(&pins) && (other == Pack::Program || n.starts_with(OLD) && self.elsewhere(runs).is_none()));
        if let Some(name) = along.filter(|_| !stop.load(Relaxed)) {
            if !self.prepare(&["fetch", other.kind(), &name]) {
                self.note(&format!("The download of {} waits for the click.", other.words()));
            }
        }
        Ok(())
    }

    /// Why the app can't move: it isn't where Homebrew put it. Homebrew would clear its records and put a second one
    /// there, and a restart would open the old one again.
    fn elsewhere(&self, runs: Pack) -> Option<Why> {
        let place = app_place(self.brew);
        let said = place.to_string_lossy().to_string();
        // macOS doesn't run what Homebrew installed from a temporary place, so that is nearly always another copy,
        // which a restart would open again.
        match self.here.filter(|h| runs == Pack::App && (place.is_dir() || !h.contains(TRANSLOCATED))) {
            Some(here) => (!same_place(&place, Path::new(here))).then(|| Why::Elsewhere(said, Some(here.to_string()))),
            _ => (!place.is_dir()).then_some(Why::Elsewhere(said, None)),
        }
    }

    /// The new tap and the new downloads, before anything is removed. Homebrew 6 and later load nothing from a tap
    /// that isn't trusted (`install` with a full name trusts that one by itself, `fetch` doesn't); an older one
    /// doesn't know `trust`, so only the download decides.
    fn fetched(&self, moves: &[Move], end: &mut End) -> bool {
        if !self.prepare(&["tap", NEW]) {
            return false;
        }
        end.tap = Some(false);
        moves.iter().all(|m| {
            let (kind, new) = (m.pack.kind(), m.pack.from(NEW));
            if self.prepare(&["trust", kind, &new]) {
                end.tap = Some(true);
            }
            self.prepare(&["fetch", kind, &new])
        })
    }

    fn replace(&self, m: &Move) -> bool {
        let (kind, new) = (m.pack.kind(), m.pack.from(NEW));
        let old = if m.gone { String::new() } else { m.pack.from(OLD) };
        self.note(&if m.gone { m.line() } else { format!("brew uninstall {kind} {old} && {}", m.line()) });
        let mut c = Self::ready(Path::new("/bin/sh"));
        Self::only_kubedog(&mut c);
        c.args(["-c", REPLACE, "sh"]).arg(self.brew).args([kind, &old, &new, if cfg!(test) { "0" } else { "5" }]);
        c.args(m.folder.as_ref().map(|f| format!("--appdir={f}")));
        self.wait(c)
    }

    /// `steps`: today's two (read the lists, update the Kubedog that runs). `before`: what a try before this one
    /// left missing.
    pub fn go(&self, steps: &[Vec<String>; 2], before: &[Move]) -> End {
        let [update, upgrade] = steps;
        let mut upgrade = upgrade.clone();
        let mut end = End::default();
        let runs = pack_in(upgrade.iter());
        let list = self.installed();
        let has = |name: &String| list.as_ref().is_some_and(|l| l.contains(name));
        let old: Vec<Pack> = [Pack::App, Pack::Program].into_iter().filter(|p| has(&p.from(OLD))).collect();
        // The program beside an app that runs, when it is on the new tap: nothing else here would update it.
        let beside = runs == Pack::App && has(&Pack::Program.from(NEW));
        let pins = if old.is_empty() && !beside { Some(vec![]) } else { self.asked(&["list", "--pinned"]) };
        if list.is_none() || pins.is_none() {
            self.note("Homebrew couldn't say what is installed from where, or what is pinned; nothing moves to another tap.");
        }
        // With both taps there, an older Homebrew refuses the short name as unclear.
        if let Some(full) = [OLD, NEW].map(|t| runs.from(t)).into_iter().find(has) {
            if let Some(name) = upgrade.last_mut() {
                *name = full;
            }
        }
        // The app's folder, where it isn't the usual one.
        let folder = || app_place(self.brew).parent().filter(|f| *f != Path::new("/Applications")).and_then(|f| f.to_str()).map(String::from);
        end.line = format!("brew {}", upgrade.join(" "));
        if self.newest {
            let (new, install) = (Pack::App.from(NEW), Move { pack: Pack::App, folder: folder(), gone: false }.line());
            end.line = format!("brew tap {NEW} && brew trust --cask {new} && brew fetch --cask {new} && brew uninstall --cask {} && {install}", Pack::App.from(OLD));
        }

        let mut moves: Vec<Move> = before.iter().filter(|m| !list.as_ref().is_some_and(|l| m.pack.is_in(l))).cloned().collect();
        for pack in old {
            let Some(pins) = &pins else { break };
            let why = if pack.is_in(pins) { Some(Why::Pinned) } else if pack == Pack::App { self.elsewhere(runs) } else { None };
            match why {
                Some(why) => {
                    if pack == runs {
                        end.line = if why == Why::Pinned { format!("brew unpin {} && {}", pack.name(), end.line) } else { String::new() };
                    }
                    end.stayed.push((pack, why));
                }
                None => {
                    moves.push(Move { pack, folder: folder().filter(|_| pack == Pack::App), gone: false });
                }
            }
        }

        // Reading the lists again fails when any one source can't be reached; Kubedog's may be fine, so only what
        // comes after it decides. Not again when that was done before the click, except for a move: the new tap can be
        // there already, with older lists.
        if (!self.ready || !moves.is_empty()) && !self.step(update) {
            self.note("Homebrew couldn't read all of its lists again; trying the update anyway.");
        }

        // The one that runs, when it isn't on its way to the new tap itself.
        if !moves.iter().any(|m| m.pack == runs) && !end.stayed.iter().any(|s| s.0 == runs) {
            end.restart = self.step(&upgrade);
            if !end.restart {
                end.gone = moves.into_iter().filter(|m| m.gone).collect();
                return end;
            }
        }

        // The program beside the app, in the same press; a pinned one stays as it is.
        if beside && pins.as_ref().is_some_and(|p| !Pack::Program.is_in(p)) {
            let line = ["upgrade".to_string(), Pack::Program.from(NEW)];
            if !self.step(&line) {
                end.behind = format!("brew {}", line.join(" "));
            }
        }

        // Homebrew builds the formula from its download, and looks only then whether Apple's tools for that are there
        // and new enough. So the old one is updated first: what stops that would stop the new one too, after the
        // removal. An update that had nothing to do shows nothing.
        if let Some(i) = moves.iter().position(|m| m.pack == Pack::Program && !m.gone) {
            let versions = || self.asked(&["list", "--formula", "--versions", "kubedog"]);
            let was = versions();
            let went = self.step(&["upgrade".into(), Pack::Program.from(OLD)]);
            end.restart |= went && runs == Pack::Program;
            let newer = matches!((&was, &versions()), (Some(a), Some(b)) if b.iter().any(|v| !a.contains(v)));
            if !went || !newer {
                moves.remove(i);
                end.stayed.push((Pack::Program, if went { Why::Newest } else { Why::NoUpdate }));
            }
        }
        if moves.is_empty() {
            return end;
        }

        if !self.fetched(&moves, &mut end) {
            for m in moves {
                if m.gone {
                    end.gone.push(m);
                    continue;
                }
                if m.pack == Pack::App && runs == Pack::App && !self.newest {
                    self.note("The new tap or its download couldn't be had; nothing was removed. Updating from the old tap.");
                    end.restart = self.step(&upgrade);
                }
                end.stayed.push((m.pack, Why::NoTap));
            }
            return end;
        }

        // One after the other, and no further after a failure: then what is left is still there.
        let (mut tried, mut ok) = (0, true);
        while ok && tried < moves.len() {
            ok = self.replace(&moves[tried]);
            tried += 1;
        }
        // Homebrew says what is there now. When it can't, the one that failed counts as missing.
        let now = self.installed();
        for (i, mut m) in moves.into_iter().enumerate() {
            let (new, any) = match &now {
                Some(l) => (l.contains(&m.pack.from(NEW)), m.pack.is_in(l)),
                None => (i + 1 < tried || (i + 1 == tried && ok), i >= tried && !m.gone),
            };
            if new {
                end.moved.push(m.pack);
                end.restart |= m.pack == runs;
            } else if any {
                end.stayed.push((m.pack, if i < tried { Why::NotRemoved } else { Why::Stopped }));
            } else {
                m.gone = true;
                end.gone.push(m);
            }
        }
        end
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::update::brew_steps;
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicU32, Ordering};

    const APP: &str = "brew upgrade --cask kubedog-app";
    const PROGRAM: &str = "brew upgrade kubedog";

    /// Stands in for Homebrew: writes down what it's asked, keeps its own list of what is installed, and fails at the
    /// lines in `fail` (at those in `once` only the first time). What was not downloaded can't be installed, and the
    /// move must not read the lists again. Like a Homebrew before 7.0.23, it says all is well when asked to uninstall
    /// something pinned, and leaves it; with --force it removes that too.
    const FAKE: &str = r#"#!/bin/sh
d=$(dirname "$0")/..
echo "$*" >> "$d/log"
case "$1" in
    tap | trust | fetch | uninstall | install) [ "$HOMEBREW_NO_AUTO_UPDATE$HOMEBREW_NO_AUTOREMOVE$HOMEBREW_NO_INSTALL_CLEANUP" = 111 ] || exit 9 ;;
esac
case "$1" in uninstall | install) echo "$PPID $$" >> "$d/parents" ;; esac
if grep -qxF -- "$*" "$d/fail"; then echo "no: $*"; exit 1; fi
if grep -qxF -- "$*" "$d/once"; then : > "$d/once"; exit 1; fi
without() { grep -vxF -- "$1" "$d/list" > "$d/rest"; mv "$d/rest" "$d/list"; }
case "$1 $2" in
    "list --full-name") cat "$d/list" ;;
    "list --pinned") cat "$d/pinned" ;;
    "list --formula") { [ -e "$d/older" ] || grep -q '/kubedog$' "$d/list"; } && echo kubedog $(cat "$d/versions") ;;
    "upgrade pezzking/tap/kubedog") [ -e "$d/newest" ] || echo $(($(tail -n 1 "$d/versions") + 1)) >> "$d/versions" ;;
    "info --json=v2") v=$(cat "$d/listed"); echo "{\"casks\":[{\"version\":\"$v\"}],\"formulae\":[{\"versions\":{\"stable\":\"$v\"}}]}" ;;
    "update ") if [ -e "$d/slow" ]; then sleep 0.3; echo "update ended" >> "$d/log"; fi ;;
    "fetch "*) echo "$3" >> "$d/fetched"; if [ -e "$d/pin_late" ]; then cat "$d/pin_late" > "$d/pinned"; fi ;;
    "uninstall --force") rm -f "$d/older"; without "$4" ;;
    "uninstall "*)
        grep -qxF -- "$3" "$d/list" || exit 1
        if grep -qxF -- "${3##*/}" "$d/pinned"; then echo "$3 is pinned."; exit 0; fi
        without "$3"
        if [ -e "$d/hangup" ]; then kill -HUP "$PPID"; kill -INT "$PPID"; fi ;;
    "install "*)
        [ "$2" = --cask ] || [ ! -e "$d/older" ] || exit 1
        grep -qxF -- "$3" "$d/fetched" && echo "$3" >> "$d/list" ;;
esac
"#;

    struct Fake(PathBuf);

    impl Fake {
        fn new(installed: &[&str]) -> Fake {
            static N: AtomicU32 = AtomicU32::new(0);
            let d = std::env::temp_dir().join(format!("kubedog-brew-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
            std::fs::create_dir_all(d.join("bin")).unwrap();
            std::fs::write(d.join("bin/brew"), FAKE).unwrap();
            std::fs::set_permissions(d.join("bin/brew"), std::fs::Permissions::from_mode(0o755)).unwrap();
            let f = Fake(d);
            f.put("list", &[&["homebrew/core/jq", "pezzking/tap/runwayleft"], installed].concat());
            for empty in ["fail", "once", "pinned"] {
                f.put(empty, &[]);
            }
            f.put("versions", &["1"]);
            f.put("listed", &["9.9.9"]);
            f
        }

        fn put(&self, name: &str, lines: &[&str]) {
            std::fs::write(self.0.join(name), lines.iter().map(|l| format!("{l}\n")).collect::<String>()).unwrap();
        }

        fn lines(&self, name: &str) -> Vec<String> {
            std::fs::read_to_string(self.0.join(name)).unwrap_or_default().lines().map(String::from).collect()
        }

        /// Homebrew's record of where it put the app.
        fn record(&self, place: &str) {
            let record = self.0.join("Caskroom/kubedog-app/0.29.0");
            std::fs::create_dir_all(&record).unwrap();
            let _ = std::fs::remove_file(record.join("Kubedog.app"));
            std::os::unix::fs::symlink(place, record.join("Kubedog.app")).unwrap();
        }

        /// Presses the button: how it ended, and what Homebrew was asked this time. The app runs from /Applications.
        fn press(&self, line: &str, before: &[Move]) -> (End, Vec<String>) {
            self.press_in(Some(PLACE).filter(|_| line == APP), line, before)
        }

        fn press_in(&self, here: Option<&str>, line: &str, before: &[Move]) -> (End, Vec<String>) {
            self.press_when(false, here, line, before)
        }

        fn press_when(&self, ready: bool, here: Option<&str>, line: &str, before: &[Move]) -> (End, Vec<String>) {
            self.put("log", &[]);
            let file = std::fs::File::create(self.0.join("said")).unwrap();
            let end = Run { brew: &self.0.join("bin/brew"), file: &file, tick: &|| {}, here, ready, newest: false }.go(&brew_steps(line), before);
            let log = self.lines("log");
            // Whatever happened: settings are never taken, and the old tap itself stays.
            assert!(!log.iter().any(|l| l.contains("zap") || l.contains("untap") || l.contains("runwayleft")), "{log:?}");
            (end, log)
        }

        /// The background part, for 9.9.9: how it ended, and what Homebrew was asked. Never more than it may.
        fn ahead(&self, line: &str) -> (Result<(), String>, Vec<String>) {
            self.ahead_in(Some(PLACE).filter(|_| line == APP), line, &AtomicBool::new(false))
        }

        fn ahead_in(&self, here: Option<&str>, line: &str, stop: &AtomicBool) -> (Result<(), String>, Vec<String>) {
            self.put("log", &[]);
            let had = self.lines("list");
            let file = std::fs::File::create(self.0.join("said")).unwrap();
            let end = Run { brew: &self.0.join("bin/brew"), file: &file, tick: &|| {}, here, ready: false, newest: false }.ahead(line, "9.9.9", stop);
            let log = self.lines("log");
            assert!(log.iter().all(|l| l == "update" || ["list ", "info ", "fetch "].iter().any(|a| l.starts_with(a))), "{log:?}");
            assert_eq!(self.lines("list"), had);
            (end, log)
        }

        /// What is installed of Kubedog.
        fn has(&self) -> Vec<String> {
            self.lines("list").into_iter().filter(|l| l.contains("kubedog")).collect()
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn removes(log: &[String]) -> bool {
        log.iter().any(|l| l.starts_with("uninstall") || l.starts_with("install"))
    }

    fn has(end: &End, words: &str) {
        assert!(end.words().contains(words), "{words:?} in {:?}", end.words());
    }

    #[test]
    fn the_app_moves_to_the_new_tap_once() {
        let f = Fake::new(&["pezzking/tap/kubedog-app"]);
        let (end, log) = f.press(APP, &[]);
        assert!(end.well() && end.restart && end.state() == BrewState::Done);
        assert_eq!(log, [
            "list --full-name",
            "list --pinned",
            "update",
            "tap eagletlabs/tap",
            "trust --cask eagletlabs/tap/kubedog-app",
            "fetch --cask eagletlabs/tap/kubedog-app",
            "list --pinned",
            "uninstall --cask pezzking/tap/kubedog-app",
            "install --cask eagletlabs/tap/kubedog-app",
            "list --full-name",
        ]);
        assert_eq!(f.has(), ["eagletlabs/tap/kubedog-app"]);
        assert_eq!(end.words(), "Homebrew is done. Updated: the app now comes from the new tap, eagletlabs/tap, and no longer from pezzking/tap. Your settings are as they were. The new Kubedog runs after a restart; macOS may ask once whether to open it.");
        // The second press is an ordinary update, by the full name: both taps are there now.
        let (end, log) = f.press(APP, &[]);
        assert_eq!(end.words(), "Homebrew is done. The new Kubedog runs after a restart.");
        assert_eq!(log, ["list --full-name", "update", "upgrade --cask eagletlabs/tap/kubedog-app"]);
        assert_eq!(f.has(), ["eagletlabs/tap/kubedog-app"]);
    }

    #[test]
    fn the_program_moves_with_its_older_versions() {
        let f = Fake::new(&["pezzking/tap/kubedog"]);
        f.put("older", &[]);
        // An older Homebrew doesn't know `trust`.
        f.put("fail", &["trust --formula eagletlabs/tap/kubedog"]);
        let (end, log) = f.press(PROGRAM, &[]);
        assert!(end.well());
        assert_eq!(log[2..], [
            "update",
            "list --formula --versions kubedog",
            "upgrade pezzking/tap/kubedog",
            "list --formula --versions kubedog",
            "tap eagletlabs/tap",
            "trust --formula eagletlabs/tap/kubedog",
            "fetch --formula eagletlabs/tap/kubedog",
            "list --pinned",
            "uninstall --formula pezzking/tap/kubedog",
            "list --formula --versions kubedog",
            "uninstall --force --formula pezzking/tap/kubedog",
            "install --formula eagletlabs/tap/kubedog",
            "list --full-name",
        ]);
        assert_eq!(f.has(), ["eagletlabs/tap/kubedog"]);
        // No app was replaced, so macOS asks nothing.
        assert!(end.words().ends_with("The new Kubedog runs after a restart."));
    }

    #[test]
    fn a_program_homebrew_cant_install_isnt_removed() {
        // Apple's tools are too old, say: the update from the old tap fails, and so would the new install.
        let f = Fake::new(&["pezzking/tap/kubedog"]);
        f.put("fail", &["upgrade pezzking/tap/kubedog"]);
        let (end, log) = f.press(PROGRAM, &[]);
        assert_eq!((end.state(), end.restart), (BrewState::Failed, false));
        assert!(!removes(&log) && !log.iter().any(|l| l.starts_with("tap")), "{log:?}");
        has(&end, "Homebrew's update didn't end well. Still from");
        has(&end, "Still from pezzking/tap: the program kubedog, because Homebrew's update of it didn't end well.");
        assert_eq!(end.by_hand(), "brew upgrade pezzking/tap/kubedog");
        assert_eq!(f.has(), ["pezzking/tap/kubedog"]);
        // Beside the app: that one moves, and restarts.
        let f = Fake::new(&["pezzking/tap/kubedog", "pezzking/tap/kubedog-app"]);
        f.put("fail", &["upgrade pezzking/tap/kubedog"]);
        let (end, log) = f.press(APP, &[]);
        assert_eq!((end.state(), end.restart, end.well()), (BrewState::Done, true, false));
        assert!(!log.iter().any(|l| l.contains("install --formula")), "{log:?}");
        has(&end, "Updated: the app now comes from");
        has(&end, "the program kubedog, because Homebrew's update of it didn't end well.");
        assert_eq!(f.has(), ["pezzking/tap/kubedog", "eagletlabs/tap/kubedog-app"]);
    }

    #[test]
    fn a_program_at_the_newest_version_waits() {
        // An update with nothing to do checks nothing, so nothing says that the install would work.
        let f = Fake::new(&["pezzking/tap/kubedog"]);
        f.put("newest", &[]);
        let (end, log) = f.press(PROGRAM, &[]);
        assert_eq!((end.state(), end.restart, end.well()), (BrewState::Done, true, false));
        assert!(!removes(&log) && !log.iter().any(|l| l.starts_with("tap")), "{log:?}");
        has(&end, "it has the newest version already, and moves with a later update.");
        assert_eq!(f.has(), ["pezzking/tap/kubedog"]);
        // With a next version it does move.
        std::fs::remove_file(f.0.join("newest")).unwrap();
        assert!(f.press(PROGRAM, &[]).0.well());
        assert_eq!(f.has(), ["eagletlabs/tap/kubedog"]);
    }

    #[test]
    fn both_are_downloaded_before_either_is_removed() {
        let f = Fake::new(&["pezzking/tap/kubedog", "pezzking/tap/kubedog-app"]);
        let (end, log) = f.press(APP, &[]);
        assert!(end.well());
        has(&end, "the app and the program kubedog now come from");
        let at = |l: &str| log.iter().position(|x| x == l).unwrap_or_else(|| panic!("{l} in {log:?}"));
        assert!(at("fetch --cask eagletlabs/tap/kubedog-app") < at("uninstall --cask pezzking/tap/kubedog-app"));
        assert!(at("fetch --formula eagletlabs/tap/kubedog") < at("uninstall --cask pezzking/tap/kubedog-app"));
        assert!(at("upgrade pezzking/tap/kubedog") < at("uninstall --cask pezzking/tap/kubedog-app"));
        // The app is back before the program goes.
        assert!(at("install --cask eagletlabs/tap/kubedog-app") < at("uninstall --formula pezzking/tap/kubedog"));
        assert_eq!(f.has(), ["eagletlabs/tap/kubedog-app", "eagletlabs/tap/kubedog"]);
    }

    #[test]
    fn only_what_comes_from_the_old_tap_moves() {
        // The app that runs is on the new tap already: updated as always, and the program moves.
        let f = Fake::new(&["eagletlabs/tap/kubedog-app", "pezzking/tap/kubedog"]);
        let (end, log) = f.press(APP, &[]);
        assert!(end.well());
        assert_eq!(log[2..4], ["update", "upgrade --cask eagletlabs/tap/kubedog-app"]);
        assert!(!log.iter().any(|l| l.contains("install --cask")), "{log:?}");
        assert_eq!(f.has(), ["eagletlabs/tap/kubedog-app", "eagletlabs/tap/kubedog"]);
        // All on the new tap, from somebody else's, or not Homebrew's at all: nothing moves. Nor when it can't say.
        for (list, name) in [(&["eagletlabs/tap/kubedog", "eagletlabs/tap/kubedog-app"][..], "eagletlabs/tap/kubedog"), (&["shop/tap/kubedog"], "kubedog"), (&["kubedog"], "kubedog"), (&[], "kubedog")] {
            let f = Fake::new(list);
            let (end, log) = f.press(PROGRAM, &[]);
            assert!(end.well());
            assert_eq!(log, ["list --full-name".to_string(), "update".into(), format!("upgrade {name}")]);
        }
        for silent in ["list --full-name", "list --pinned"] {
            let f = Fake::new(&["pezzking/tap/kubedog-app"]);
            f.put("fail", &[silent, "update"]);
            let (end, log) = f.press(APP, &[]);
            assert!(end.well() && log.last().unwrap().starts_with("upgrade --cask") && !removes(&log), "{log:?}");
            assert!(f.lines("said")[0].contains("couldn't say"));
        }
        // An ordinary update that fails says what it always said.
        let f = Fake::new(&["eagletlabs/tap/kubedog"]);
        f.put("fail", &["upgrade eagletlabs/tap/kubedog"]);
        let (end, _) = f.press(PROGRAM, &[]);
        assert_eq!(end.state(), BrewState::Failed);
        has(&end, "Homebrew didn't finish; nothing was changed by Kubedog.");
        assert_eq!(end.by_hand(), "brew upgrade eagletlabs/tap/kubedog");
    }

    #[test]
    fn the_program_is_updated_with_the_app() {
        let f = Fake::new(&["eagletlabs/tap/kubedog", "eagletlabs/tap/kubedog-app"]);
        let (end, log) = f.press(APP, &[]);
        assert!(end.well());
        assert_eq!(log, ["list --full-name", "list --pinned", "update", "upgrade --cask eagletlabs/tap/kubedog-app", "upgrade eagletlabs/tap/kubedog"]);
        // It fails: the app can restart all the same, and the line for the program is there.
        f.put("fail", &["upgrade eagletlabs/tap/kubedog"]);
        let (end, _) = f.press(APP, &[]);
        assert_eq!((end.state(), end.restart, end.well()), (BrewState::Done, true, false));
        has(&end, "Not updated: the program kubedog, because Homebrew's update of it didn't end well.");
        assert_eq!(end.by_hand(), "brew upgrade eagletlabs/tap/kubedog");
        // Pinned, or Homebrew can't say: it stays, and that is no failure.
        f.put("fail", &[]);
        f.put("pinned", &["kubedog"]);
        let (end, log) = f.press(APP, &[]);
        assert!(end.well() && log.last().unwrap().starts_with("upgrade --cask"), "{log:?}");
        f.put("pinned", &[]);
        f.put("fail", &["list --pinned"]);
        assert!(f.press(APP, &[]).1.last().unwrap().starts_with("upgrade --cask"));
        // Without the app's own update, the program isn't touched either.
        f.put("fail", &["upgrade --cask eagletlabs/tap/kubedog-app"]);
        let (end, log) = f.press(APP, &[]);
        assert!(end.state() == BrewState::Failed && log.last().unwrap().starts_with("upgrade --cask"), "{log:?}");
        // Somebody else's program is theirs to update.
        let f = Fake::new(&["eagletlabs/tap/kubedog-app", "shop/tap/kubedog"]);
        assert_eq!(f.press(APP, &[]).1, ["list --full-name", "update", "upgrade --cask eagletlabs/tap/kubedog-app"]);
    }

    #[test]
    fn a_new_version_is_only_downloaded_before_the_click() {
        // From the old tap, the app with the program: each from where it is now, and no new tap.
        let f = Fake::new(&["pezzking/tap/kubedog-app", "pezzking/tap/kubedog"]);
        let (end, log) = f.ahead(APP);
        assert_eq!(end, Ok(()));
        assert_eq!(log, [
            "list --full-name",
            "list --pinned",
            "update",
            "info --json=v2 --cask pezzking/tap/kubedog-app",
            "fetch --cask pezzking/tap/kubedog-app",
            "fetch --formula pezzking/tap/kubedog",
        ]);
        // The click then moves both, and reads the lists again for that.
        let (end, log) = f.press_when(true, Some(PLACE), APP, &[]);
        assert!(end.smooth() && log.contains(&"update".to_string()), "{log:?}");
        assert_eq!(f.has(), ["eagletlabs/tap/kubedog-app", "eagletlabs/tap/kubedog"]);
        // From the new tap, the click is the install and nothing before it.
        let (end, log) = f.ahead(APP);
        assert!(end.is_ok() && log.ends_with(&["fetch --cask eagletlabs/tap/kubedog-app".into(), "fetch --formula eagletlabs/tap/kubedog".into()]), "{log:?}");
        let (end, log) = f.press_when(true, Some(PLACE), APP, &[]);
        assert!(end.smooth());
        assert_eq!(log, ["list --full-name", "list --pinned", "upgrade --cask eagletlabs/tap/kubedog-app", "upgrade eagletlabs/tap/kubedog"]);
        // The program alone.
        let f = Fake::new(&["eagletlabs/tap/kubedog"]);
        let (end, log) = f.ahead(PROGRAM);
        assert!(end.is_ok());
        assert_eq!(log[2..], ["update", "info --json=v2 --formula eagletlabs/tap/kubedog", "fetch --formula eagletlabs/tap/kubedog"]);
    }

    #[test]
    fn the_newest_version_from_the_old_tap_can_move_too() {
        let f = Fake::new(&["pezzking/tap/kubedog-app", "pezzking/tap/kubedog"]);
        let (brew, file) = (f.0.join("bin/brew"), std::fs::File::create(f.0.join("said")).unwrap());
        let run = |here| Run { brew: &brew, file: &file, tick: &|| {}, here: Some(here), ready: false, newest: true };
        // Homebrew's record first, which costs nothing; then Homebrew is asked, and only asked.
        assert!(!from_old_tap(&brew));
        let record = f.0.join("Caskroom/kubedog-app/.metadata");
        std::fs::create_dir_all(&record).unwrap();
        for (tap, old) in [("eagletlabs/tap", false), ("pezzking/tap", true)] {
            std::fs::write(record.join("INSTALL_RECEIPT.json"), format!("{{\"source\": {{\"tap\": \"{tap}\"}}}}")).unwrap();
            assert_eq!(from_old_tap(&brew), old);
        }
        f.put("log", &[]);
        assert!(run(PLACE).can_move());
        assert_eq!(f.lines("log"), ["list --full-name", "list --pinned"]);
        // Not where the click would leave it: pinned, or another copy.
        assert!(!run("/home/dev/Tools/Kubedog.app").can_move());
        f.put("pinned", &["kubedog-app"]);
        assert!(!run(PLACE).can_move());
        f.put("pinned", &[]);
        // Without the new tap nothing changes, nothing is updated instead, and the line for a terminal is the move.
        f.put("newest", &[]);
        f.put("fail", &["fetch --cask eagletlabs/tap/kubedog-app"]);
        let steps = brew_steps(APP);
        f.put("log", &[]);
        let end = run(PLACE).go(&steps, &[]);
        assert!(!end.restart && end.state() == BrewState::Failed && !f.lines("log").iter().any(|l| l.contains("upgrade --cask")));
        assert_eq!(end.by_hand(), "brew tap eagletlabs/tap && brew trust --cask eagletlabs/tap/kubedog-app && brew fetch --cask eagletlabs/tap/kubedog-app && brew uninstall --cask pezzking/tap/kubedog-app && brew install --cask eagletlabs/tap/kubedog-app");
        // With it the app moves and can restart. The program has nothing newer, so it stays.
        f.put("fail", &[]);
        let end = run(PLACE).go(&steps, &[]);
        assert!(end.smooth());
        assert_eq!(f.has(), ["pezzking/tap/kubedog", "eagletlabs/tap/kubedog-app"]);
        // And then there is nothing left to offer.
        assert!(!run(PLACE).can_move());
    }

    #[test]
    fn a_background_part_that_fails_says_why_and_the_click_still_works() {
        let (app, fetch) = ("eagletlabs/tap/kubedog-app", "fetch --cask eagletlabs/tap/kubedog-app");
        for (fail, why) in [("list --full-name", "couldn't say"), ("list --pinned", "couldn't say"), ("info --json=v2 --cask eagletlabs/tap/kubedog-app", "doesn't have 9.9.9 yet"), (fetch, "couldn't download")] {
            let f = Fake::new(&[app]);
            f.put("fail", &[fail]);
            let (end, _) = f.ahead(APP);
            assert!(end.clone().unwrap_err().contains(why), "{end:?}");
            let (end, log) = f.press(APP, &[]);
            assert!(end.smooth() && log.contains(&"update".to_string()), "{log:?}");
        }
        // What Homebrew said is kept.
        let f = Fake::new(&[app]);
        f.put("fail", &[fetch]);
        let _ = f.ahead(APP);
        assert!(f.lines("said").contains(&format!("no: {fetch}")));
        // Lists that couldn't all be read, or the other one's download: no reason to give up.
        let f = Fake::new(&[app, "eagletlabs/tap/kubedog"]);
        f.put("fail", &["update", "fetch --formula eagletlabs/tap/kubedog"]);
        assert_eq!(f.ahead(APP).0, Ok(()));
        // On GitHub but not in the tap yet: no old version is downloaded for it.
        f.put("listed", &["9.9.8"]);
        let (end, log) = f.ahead(APP);
        assert!(end.is_err() && !log.iter().any(|l| l.starts_with("fetch")), "{log:?}");
    }

    #[test]
    fn what_a_click_cant_update_isnt_downloaded() {
        let quiet = ["list --full-name", "list --pinned"];
        let f = Fake::new(&["eagletlabs/tap/kubedog-app", "eagletlabs/tap/kubedog"]);
        f.put("pinned", &["kubedog-app"]);
        let (end, log) = f.ahead(APP);
        assert!(end.unwrap_err().contains("pinned") && log == quiet, "{log:?}");
        f.put("pinned", &["kubedog"]);
        let (end, log) = f.ahead(APP);
        assert!(end.is_ok() && !log.iter().any(|l| l.contains("--formula")), "{log:?}");
        // Another copy than the one Homebrew has, and somebody else's tap.
        let (end, log) = f.ahead_in(Some("/home/dev/Tools/Kubedog.app"), APP, &AtomicBool::new(false));
        assert!(end.unwrap_err().contains("runs from /home/dev/Tools/Kubedog.app") && log == quiet, "{log:?}");
        let (end, log) = Fake::new(&["shop/tap/kubedog-app"]).ahead(APP);
        assert!(end.is_err() && log == quiet, "{log:?}");
    }

    #[test]
    fn a_click_waits_for_the_background_part() {
        let f = Fake::new(&["eagletlabs/tap/kubedog-app"]);
        f.put("slow", &[]);
        f.put("log", &[]);
        let (one, stop, waited) = (Mutex::new(()), AtomicBool::new(false), AtomicBool::new(false));
        let (brew, file) = (f.0.join("bin/brew"), std::fs::File::create(f.0.join("said")).unwrap());
        std::thread::scope(|s| {
            let back = s.spawn(|| {
                let _one = turn(&one, &|| {});
                Run { brew: &brew, file: &file, tick: &|| {}, here: Some(PLACE), ready: false, newest: false }.ahead(APP, "9.9.9", &stop)
            });
            while !f.lines("log").contains(&"update".to_string()) {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            stop.store(true, Relaxed);
            let _one = turn(&one, &|| waited.store(true, Relaxed));
            assert!(Run { brew: &brew, file: &file, tick: &|| {}, here: Some(PLACE), ready: false, newest: false }.go(&brew_steps(APP), &[]).smooth());
            assert_eq!(back.join().unwrap(), Err("It was stopped.".into()));
        });
        assert!(waited.load(Relaxed));
        // The step that ran was left to end; nothing more came of it, and nothing ran beside it.
        assert_eq!(f.lines("log"), ["list --full-name", "list --pinned", "update", "update ended", "list --full-name", "update", "update ended", "upgrade --cask eagletlabs/tap/kubedog-app"]);
        // Stopped before it began: Homebrew isn't asked at all.
        assert!(f.ahead_in(Some(PLACE), APP, &AtomicBool::new(true)).1.is_empty());
    }

    #[test]
    fn a_restart_by_itself_only_when_nothing_failed() {
        let why = |w| End { restart: true, stayed: vec![(Pack::Program, w)], ..End::default() };
        assert!(End::sample("done").smooth() && End::sample("moved").smooth() && why(Why::Pinned).smooth() && why(Why::Newest).smooth());
        for w in [Why::NoUpdate, Why::NoTap, Why::NotRemoved, Why::Stopped, Why::Elsewhere(PLACE.into(), None)] {
            assert!(!why(w.clone()).smooth(), "{w:?}");
        }
        for s in ["failed", "kept", "gone", "behind", "stayed"] {
            assert!(!End::sample(s).smooth(), "{s}");
        }
        // The app is there and the program is missing: no restart, which would forget what is missing.
        assert!(!End { gone: End::sample("gone").gone, ..End::sample("done") }.smooth());
    }

    #[test]
    fn what_is_pinned_is_left_alone() {
        // The program: the app moves without it, and that is said, with a restart.
        let f = Fake::new(&["pezzking/tap/kubedog", "pezzking/tap/kubedog-app"]);
        f.put("pinned", &["kubedog"]);
        f.put("older", &[]);
        let (end, log) = f.press(APP, &[]);
        assert_eq!((end.state(), end.restart, end.well()), (BrewState::Done, true, false));
        assert!(!log.iter().any(|l| l.contains("install --formula") || l.contains("--force") || l.starts_with("upgrade")), "{log:?}");
        has(&end, "Still from pezzking/tap: the program kubedog, because it is pinned in Homebrew.");
        assert_eq!(f.has(), ["pezzking/tap/kubedog", "eagletlabs/tap/kubedog-app"]);
        // The one that runs: nothing is done to it, and the line says how to go on.
        for (line, name) in [(APP, "kubedog-app"), (PROGRAM, "kubedog")] {
            let old = format!("pezzking/tap/{name}");
            let f = Fake::new(&[&old]);
            f.put("pinned", &[name]);
            let (end, log) = f.press(line, &[]);
            assert_eq!(end.state(), BrewState::Failed);
            assert_eq!(log, ["list --full-name", "list --pinned", "update"]);
            assert!(end.by_hand().starts_with(&format!("brew unpin {name} && brew upgrade ")) && end.by_hand().ends_with(&old), "{}", end.by_hand());
            // Pinned while the download ran: seen again right before the removal.
            f.put("pinned", &[]);
            f.put("pin_late", &[name]);
            let (end, log) = f.press(line, &[]);
            assert!(!removes(&log), "{log:?}");
            has(&end, "because Homebrew couldn't remove the old one.");
            assert_eq!(f.has(), [old]);
        }
    }

    #[test]
    fn an_app_that_isnt_where_homebrew_put_it_isnt_moved() {
        let f = Fake::new(&["pezzking/tap/kubedog-app"]);
        let (end, log) = f.press_in(Some("/home/dev/Tools/Kubedog.app"), APP, &[]);
        assert_eq!((end.state(), end.by_hand().as_str()), (BrewState::Failed, ""));
        assert_eq!(log, ["list --full-name", "list --pinned", "update"]);
        has(&end, "Homebrew put it at /Applications/Kubedog.app, and this Kubedog runs from /home/dev/Tools/Kubedog.app. Move it back there, or open that one, and update again.");
        // Seen from the program: the app is gone from its place, so only the program moves.
        let f = Fake::new(&["pezzking/tap/kubedog-app", "pezzking/tap/kubedog"]);
        let place = f.0.join("Apps/Kubedog.app").display().to_string();
        f.record(&place);
        let (end, _) = f.press(PROGRAM, &[]);
        has(&end, &format!("it is no longer at {place}, where Homebrew put it."));
        assert!(end.restart && !end.well());
        assert_eq!(f.has(), ["pezzking/tap/kubedog-app", "eagletlabs/tap/kubedog"]);
        // Back in its place, the app moves too, also when it's reached by another name.
        std::fs::create_dir_all(&place).unwrap();
        assert!(f.press(PROGRAM, &[]).0.well());
        f.put("list", &["pezzking/tap/kubedog-app"]);
        assert!(f.press_in(Some(&f.0.join("Apps/../Apps/Kubedog.app").display().to_string()), APP, &[]).0.well());
        // Run from macOS's temporary place it is most likely another copy, which a restart would open again.
        f.put("list", &["pezzking/tap/kubedog-app"]);
        let (end, log) = f.press_in(Some("/private/var/folders/x/AppTranslocation/1/d/Kubedog.app"), APP, &[]);
        assert_eq!((end.state(), end.restart, end.by_hand().as_str()), (BrewState::Failed, false, ""));
        assert!(!removes(&log), "{log:?}");
        has(&end, &format!("this Kubedog runs from a temporary place of macOS's, not from {place}, where Homebrew put it. Open that one and update there."));
        has(&end, "Homebrew didn't update the Kubedog that runs now.");
        // With nothing at Homebrew's place there is no other one to open.
        std::fs::remove_dir_all(&place).unwrap();
        let (end, _) = f.press_in(Some("/private/var/folders/x/AppTranslocation/1/d/Kubedog.app"), APP, &[]);
        has(&end, &format!("it is no longer at {place}, where Homebrew put it."));
    }

    #[test]
    fn without_the_new_tap_or_its_download_nothing_is_removed() {
        for fail in ["tap eagletlabs/tap", "fetch --cask eagletlabs/tap/kubedog-app", "fetch --formula eagletlabs/tap/kubedog"] {
            let old = ["pezzking/tap/kubedog", "pezzking/tap/kubedog-app"];
            let f = Fake::new(&old);
            f.put("fail", &[fail]);
            let (end, log) = f.press(APP, &[]);
            assert_eq!((end.state(), end.well()), (BrewState::Done, false));
            assert!(!removes(&log), "{log:?}");
            assert_eq!(log.last().unwrap(), "upgrade --cask pezzking/tap/kubedog-app");
            assert_eq!(f.has(), old);
            has(&end, "the app, because the new tap, eagletlabs/tap, or its download couldn't be had.");
            // No network at all: the old tap has nothing either. What did change is said.
            f.put("fail", &[fail, "update", "upgrade --cask pezzking/tap/kubedog-app"]);
            let (end, _) = f.press(APP, &[]);
            assert_eq!(end.state(), BrewState::Failed);
            assert!(!end.words().contains("nothing was changed"));
            assert_eq!(end.words().contains("Nothing was removed. Homebrew has the new tap now and trusts Kubedog in it."), fail.starts_with("fetch"), "{}", end.words());
            assert_eq!(f.has(), old);
        }
        // The same for the program alone, which is updated already by then.
        let f = Fake::new(&["pezzking/tap/kubedog"]);
        f.put("fail", &["fetch --formula eagletlabs/tap/kubedog", "trust --formula eagletlabs/tap/kubedog"]);
        let (end, log) = f.press(PROGRAM, &[]);
        assert!(end.restart && log.iter().filter(|l| l.starts_with("upgrade")).count() == 1, "{log:?}");
        has(&end, "Nothing was removed. Homebrew has the new tap now. The new Kubedog");
    }

    #[test]
    fn a_kubedog_that_cant_be_removed_stays() {
        let f = Fake::new(&["pezzking/tap/kubedog-app", "pezzking/tap/kubedog"]);
        f.put("fail", &["uninstall --cask pezzking/tap/kubedog-app"]);
        let (end, log) = f.press(APP, &[]);
        assert_eq!((end.state(), end.restart), (BrewState::Failed, false));
        assert!(!log.iter().any(|l| l.starts_with("install") || l.starts_with("uninstall --formula")), "{log:?}");
        has(&end, "the app, because Homebrew couldn't remove the old one.");
        has(&end, "the program kubedog, because the move stopped before it.");
        assert_eq!(f.has(), ["pezzking/tap/kubedog-app", "pezzking/tap/kubedog"]);
    }

    #[test]
    fn what_is_missing_is_named_and_installed_by_the_next_try() {
        let f = Fake::new(&["pezzking/tap/kubedog", "pezzking/tap/kubedog-app"]);
        f.put("fail", &["install --cask eagletlabs/tap/kubedog-app"]);
        let (end, log) = f.press(APP, &[]);
        assert_eq!((end.state(), end.restart), (BrewState::Gone, false));
        assert_eq!(end.by_hand(), "brew install --cask eagletlabs/tap/kubedog-app");
        has(&end, "Missing now: the app. Homebrew removed the old one, but couldn't install the new one from eagletlabs/tap.");
        // Tried twice; the program wasn't touched, so one Kubedog is left.
        assert_eq!(log.iter().filter(|l| l.starts_with("install")).count(), 2);
        assert!(!log.contains(&"uninstall --formula pezzking/tap/kubedog".to_string()));
        assert_eq!(f.has(), ["pezzking/tap/kubedog"]);
        // Try again takes over what is missing, also after a try that couldn't even start.
        let job = Job::next(None, APP);
        assert_eq!(job.before, []);
        *job.end.lock().unwrap() = Some(end);
        let job = Job::next(Some(&job), APP);
        assert_eq!(job.before.len(), 1);
        job.fail("no brew");
        assert_eq!(job.ended().unwrap().state(), BrewState::Gone);
        let job = Job::next(Some(&job), APP);
        // Still no download: still said.
        f.put("fail", &["fetch --cask eagletlabs/tap/kubedog-app"]);
        let (end, _) = f.press(APP, &job.before);
        assert_eq!((end.state(), &end.gone), (BrewState::Gone, &job.before));
        // Then it works, and nothing that is gone is removed again.
        f.put("fail", &[]);
        let (end, log) = f.press(APP, &job.before);
        assert!(end.well());
        assert!(!log.contains(&"uninstall --cask pezzking/tap/kubedog-app".to_string()));
        assert_eq!(f.has(), ["eagletlabs/tap/kubedog-app", "eagletlabs/tap/kubedog"]);
        // Installed by hand meanwhile: an ordinary update.
        assert_eq!(f.press(APP, &job.before).1, ["list --full-name", "list --pinned", "update", "upgrade --cask eagletlabs/tap/kubedog-app", "upgrade eagletlabs/tap/kubedog"]);
        // And a try that went well leaves nothing to take over.
        *job.end.lock().unwrap() = Some(end);
        assert_eq!(Job::next(Some(&job), APP).before, []);
    }

    #[test]
    fn a_failed_install_is_tried_once_more() {
        let f = Fake::new(&["pezzking/tap/kubedog"]);
        f.put("once", &["install --formula eagletlabs/tap/kubedog"]);
        let (end, log) = f.press(PROGRAM, &[]);
        assert!(end.well());
        assert_eq!(log[log.len() - 3..], ["install --formula eagletlabs/tap/kubedog", "install --formula eagletlabs/tap/kubedog", "list --full-name"]);
        assert_eq!(f.has(), ["eagletlabs/tap/kubedog"]);
    }

    #[test]
    fn closing_kubedog_halfway_still_installs_the_new_one() {
        let f = Fake::new(&["pezzking/tap/kubedog-app"]);
        f.put("hangup", &[]);
        f.put("once", &["install --cask eagletlabs/tap/kubedog-app"]);
        assert!(f.press(APP, &[]).0.well());
        assert_eq!(f.has(), ["eagletlabs/tap/kubedog-app"]);
        // One shell asked for all, not Kubedog itself (a shell may become its last command instead of starting it).
        let asked: Vec<Vec<String>> = f.lines("parents").iter().map(|l| l.split(' ').map(String::from).collect()).collect();
        assert!(asked.len() == 3 && asked[0][0] != std::process::id().to_string() && asked.iter().all(|a| a.contains(&asked[0][0])), "{asked:?}");
    }

    #[test]
    fn the_app_goes_back_to_its_own_folder() {
        let f = Fake::new(&["pezzking/tap/kubedog-app"]);
        f.record("/home/dev/My Apps/Kubedog.app");
        f.put("fail", &["install --cask eagletlabs/tap/kubedog-app --appdir=/home/dev/My Apps"]);
        let here = Some("/home/dev/My Apps/Kubedog.app");
        let (end, _) = f.press_in(here, APP, &[]);
        assert_eq!(end.by_hand(), "brew install --cask eagletlabs/tap/kubedog-app --appdir='/home/dev/My Apps'");
        // The record is gone with the app; the next try still knows the folder.
        std::fs::remove_dir_all(f.0.join("Caskroom")).unwrap();
        f.put("fail", &[]);
        let (end, log) = f.press_in(here, APP, &end.gone);
        assert!(end.well() && log.contains(&"install --cask eagletlabs/tap/kubedog-app --appdir=/home/dev/My Apps".to_string()), "{log:?}");
    }

    #[test]
    fn a_program_that_fails_after_the_app_moved_is_the_only_one_missing() {
        let f = Fake::new(&["pezzking/tap/kubedog", "pezzking/tap/kubedog-app"]);
        f.put("fail", &["install --formula eagletlabs/tap/kubedog"]);
        let (end, _) = f.press(APP, &[]);
        assert_eq!((end.state(), end.by_hand().as_str()), (BrewState::Gone, "brew install --formula eagletlabs/tap/kubedog"));
        assert_eq!(f.has(), ["eagletlabs/tap/kubedog-app"]);
        // The app was replaced: that is said, and it can restart.
        assert!(end.restart);
        has(&end, "Missing now: the program kubedog.");
        has(&end, "Updated: the app now comes from");
        // The next try leaves the app where it is and installs the program.
        f.put("fail", &[]);
        let (end, log) = f.press(APP, &end.gone);
        assert!(end.well());
        assert!(!log.iter().any(|l| l.contains("install --cask") || l.starts_with("uninstall")), "{log:?}");
        assert_eq!(f.has(), ["eagletlabs/tap/kubedog-app", "eagletlabs/tap/kubedog"]);
    }

    #[test]
    fn a_program_that_cant_be_removed_stays_beside_the_moved_app() {
        let f = Fake::new(&["pezzking/tap/kubedog", "pezzking/tap/kubedog-app"]);
        f.put("fail", &["uninstall --formula pezzking/tap/kubedog"]);
        let (end, _) = f.press(APP, &[]);
        assert_eq!((end.state(), end.restart, end.gone.len()), (BrewState::Done, true, 0));
        has(&end, "Updated: the app now comes from");
        has(&end, "the program kubedog, because Homebrew couldn't remove the old one.");
        assert_eq!(f.has(), ["pezzking/tap/kubedog", "eagletlabs/tap/kubedog-app"]);
    }

    #[test]
    fn without_a_list_after_a_failure_the_one_that_failed_counts_as_missing() {
        let f = Fake::new(&["pezzking/tap/kubedog-app", "pezzking/tap/kubedog"]);
        // The list answers before the move, and no longer after it.
        let fake = FAKE.replace("\"list --full-name\")", "\"list --full-name\") [ ! -e \"$d/parents\" ] || exit 1;");
        std::fs::write(f.0.join("bin/brew"), fake).unwrap();
        f.put("fail", &["install --cask eagletlabs/tap/kubedog-app"]);
        let (end, _) = f.press(APP, &[]);
        assert_eq!((end.state(), end.by_hand().as_str()), (BrewState::Gone, "brew install --cask eagletlabs/tap/kubedog-app"));
        assert_eq!(end.stayed, [(Pack::Program, Why::Stopped)]);
        // Without a failure, what was installed counts as moved.
        std::fs::remove_file(f.0.join("parents")).unwrap();
        f.put("list", &["pezzking/tap/kubedog-app"]);
        f.put("fail", &[]);
        assert!(f.press(APP, &[]).0.well());
    }

    #[test]
    fn a_folder_with_shell_signs_in_its_name_stays_one_word() {
        let f = Fake::new(&["pezzking/tap/kubedog-app"]);
        let folder = format!("{}/it's; $(touch {}/ran) \"Apps\" `x` *", f.0.display(), f.0.display());
        let here = format!("{folder}/Kubedog.app");
        f.record(&here);
        let (end, log) = f.press_in(Some(&here), APP, &[]);
        assert!(end.well());
        assert!(log.contains(&format!("install --cask eagletlabs/tap/kubedog-app --appdir={folder}")), "{log:?}");
        assert!(!f.0.join("ran").exists());
    }

    /// The stand-in with one of its lines changed.
    fn changed(f: &Fake, from: &str, to: &str) {
        assert_eq!(FAKE.matches(from).count(), 1);
        std::fs::write(f.0.join("bin/brew"), FAKE.replace(from, to)).unwrap();
    }

    #[test]
    fn an_update_that_ends_badly_isnt_trusted_even_with_a_new_version() {
        let f = Fake::new(&["pezzking/tap/kubedog"]);
        changed(&f, ">> \"$d/versions\" ;;", ">> \"$d/versions\"; exit 1 ;;");
        let (end, log) = f.press(PROGRAM, &[]);
        assert!(!removes(&log) && !end.restart, "{log:?}");
        assert_eq!(end.stayed, [(Pack::Program, Why::NoUpdate)]);
    }

    #[test]
    fn a_failed_update_of_the_one_that_runs_stops_there() {
        let f = Fake::new(&["eagletlabs/tap/kubedog-app", "pezzking/tap/kubedog"]);
        f.put("fail", &["upgrade --cask eagletlabs/tap/kubedog-app"]);
        let (end, log) = f.press(APP, &[]);
        assert_eq!(end.state(), BrewState::Failed);
        assert_eq!(log.last().unwrap(), "upgrade --cask eagletlabs/tap/kubedog-app");
        // What an earlier try left missing is still said.
        let missing = Move { pack: Pack::Program, folder: None, gone: true };
        f.put("list", &["eagletlabs/tap/kubedog-app"]);
        let (end, _) = f.press(APP, &[missing.clone()]);
        assert_eq!((end.state(), &end.gone), (BrewState::Gone, &vec![missing]));
        has(&end, "Before you close or restart Kubedog, try again");
    }

    #[test]
    fn no_restart_when_only_the_other_one_moved() {
        let f = Fake::new(&["pezzking/tap/kubedog-app", "pezzking/tap/kubedog"]);
        let place = f.0.join("Apps/Kubedog.app");
        std::fs::create_dir_all(&place).unwrap();
        f.record(&place.display().to_string());
        f.put("pinned", &["kubedog"]);
        let (end, _) = f.press(PROGRAM, &[]);
        assert_eq!((end.state(), end.restart, &end.moved), (BrewState::Failed, false, &vec![Pack::App]));
    }

    #[test]
    fn nothing_is_removed_when_homebrew_cant_say_what_is_pinned_just_before() {
        let f = Fake::new(&["pezzking/tap/kubedog-app"]);
        changed(&f, "\"list --pinned\")", "\"list --pinned\") [ ! -e \"$d/fetched\" ] || exit 1;");
        let (end, log) = f.press(APP, &[]);
        assert!(!removes(&log), "{log:?}");
        assert_eq!(end.stayed, [(Pack::App, Why::NotRemoved)]);
    }

    #[test]
    fn a_cleanup_during_the_update_isnt_a_new_version() {
        // Nothing to update, but Homebrew's own cleanup takes the older version away: the list changes all the same.
        let f = Fake::new(&["pezzking/tap/kubedog"]);
        f.put("versions", &["1", "2"]);
        changed(&f, "[ -e \"$d/newest\" ] || echo $(($(tail -n 1 \"$d/versions\") + 1)) >> \"$d/versions\" ;;", "echo 2 > \"$d/versions\" ;;");
        let (end, log) = f.press(PROGRAM, &[]);
        assert!(!removes(&log), "{log:?}");
        assert_eq!(end.stayed, [(Pack::Program, Why::Newest)]);
    }

    #[test]
    fn an_unanswered_question_isnt_a_new_version() {
        let f = Fake::new(&["pezzking/tap/kubedog"]);
        f.put("newest", &[]);
        f.put("once", &["list --formula --versions kubedog"]);
        let (_, log) = f.press(PROGRAM, &[]);
        assert!(!removes(&log), "{log:?}");
    }
}
