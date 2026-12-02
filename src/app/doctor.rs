//! Settings > Doctor: a check of what Kubedog needs to work, on this computer and in the open clusters, with what
//! to do next to each thing that isn't right. Reading only. What it finds (paths, addresses, error texts) stays on
//! this page: it isn't a fact for an AI or a channel, and nothing of it is saved.

use super::*;

/// What was found, as plain values: `checks` decides from these alone.
#[derive(Default, Clone, Debug, PartialEq)]
pub(super) struct Facts {
    /// The Linux in WSL everything goes through, on Windows.
    pub wsl: Option<String>,
    /// Where kubectl is.
    pub kubectl: Option<String>,
    /// kubectl started without asking a cluster: (ms, its version) or why not. None: not tried.
    pub client: Option<Result<(u64, String), String>>,
    pub helm: Option<String>,
    pub oc: Option<String>,
    /// Each kubeconfig file that's switched on: the contexts read from it, or why it can't be read.
    pub files: Vec<(String, Result<usize, String>)>,
    /// The files are being read now: nothing is said about them yet.
    pub loading: bool,
    pub clusters: Vec<Cluster>,
    /// The proxy of the environment, its host only.
    pub proxy: Option<String>,
    /// The settings file, or why it can't be used.
    pub settings: Option<Result<String, String>>,
    /// None: not asked (a picture, the demo).
    pub keychain: Option<Result<(), String>>,
    /// None: AI is off, so nothing is said about it. (name, version, what's wrong with it).
    pub ai: Option<Vec<(String, String, Option<String>)>>,
}

#[derive(Default, Clone, Debug, PartialEq)]
pub(super) struct Cluster {
    /// Its context, to tell two apart; the label is what's shown.
    pub ctx: String,
    pub label: String,
    /// Its smallest answer: (ms, its version) or kubectl's error.
    pub answer: Option<Result<(u64, String), String>>,
    /// What the account may not read there, as the cluster said before.
    pub restricted: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Check {
    pub tone: Tone,
    pub what: String,
    pub found: String,
    /// What to do; empty when nothing has to be done.
    pub fix: String,
    /// The settings section where it's done.
    pub to: Option<&'static str>,
}

fn check(tone: Tone, what: &str, found: impl Into<String>, fix: &str, to: Option<&'static str>) -> Check {
    Check { tone, what: what.into(), found: found.into(), fix: fix.into(), to }
}

/// "v1.31.2+k3s1" -> (1, 31).
pub(super) fn minor(version: &str) -> Option<(i64, i64)> {
    let mut parts = version.trim_start_matches('v').split('.');
    let major = parts.next()?.parse::<i64>().ok()?;
    Some((major, parts.next()?.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse().ok()?))
}

/// How many versions kubectl is from the cluster, when that can be said: OpenShift's `oc` counts its own way
/// (4.x), which says nothing about Kubernetes' numbers.
pub(super) fn apart(client: &str, server: &str) -> Option<i64> {
    let ((a, k), (b, s)) = (minor(client)?, minor(server)?);
    (a == b).then_some(k - s)
}

/// "v1.31.2" -> "1.31".
fn short_version(version: &str) -> String {
    let v = version.trim_start_matches('v');
    v.split('.').take(2).collect::<Vec<_>>().join(".")
}

/// The host of a proxy address, and nothing else: an address may carry a name and password.
pub(super) fn proxy_host(value: &str) -> Option<String> {
    let v = value.trim();
    let v = v.split_once("://").map(|x| x.1).unwrap_or(v);
    let v = v.split(['/', '?', '#']).next().unwrap_or("");
    let v = v.rsplit_once('@').map(|x| x.1).unwrap_or(v);
    let host: String = v.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']')).collect();
    (!host.is_empty()).then_some(host)
}

/// The first line of an error, short.
fn first_line(e: &str) -> String {
    truncate(e.lines().find(|l| !l.trim().is_empty()).unwrap_or("no reason given").trim(), 200)
}

/// Starting kubectl takes this long or longer: worth a word.
const SLOW_START_MS: u64 = 400;
/// A cluster's smallest answer takes this much longer than starting kubectl: worth a word.
const SLOW_WAY_MS: u64 = 700;

fn ms_said(ms: u64) -> String {
    if ms < 1000 { format!("{ms} ms") } else { format!("{:.1} s", ms as f64 / 1000.0) }
}

/// Every check, in the order it's shown: this computer first, then the clusters.
pub(super) fn checks(f: &Facts) -> Vec<Check> {
    let mut out = vec![];
    let place = f.wsl.as_ref().map(|l| format!(" in {l} (WSL)")).unwrap_or_default();
    let start = match (&f.kubectl, &f.client) {
        (None, _) => {
            out.push(check(Tone::Danger, "kubectl", format!("Not found{place}. Kubedog reads clusters through it, so nothing works without it."), "Install kubectl (or OpenShift's oc) where your terminal finds it, then start Kubedog again.", None));
            None
        }
        (Some(p), Some(Err(e))) => {
            out.push(check(Tone::Danger, "kubectl", format!("{p}{place} doesn't start: {}", first_line(e)), "Try `kubectl version --client` in a terminal; install it again when that fails too.", None));
            None
        }
        (Some(p), Some(Ok((ms, v)))) if *ms >= SLOW_START_MS => {
            out.push(check(Tone::Warning, "kubectl", format!("{p}{place}, version {}. It takes {} to start, and every read pays for that.", short_version(v), ms_said(*ms)), "A virus scanner that looks at each program as it starts is a usual cause: ask for kubectl to be left out of it. Settings > General > Refresh has more on where the time goes.", Some("General")));
            Some(*ms)
        }
        (Some(p), Some(Ok((ms, v)))) => {
            out.push(check(Tone::Success, "kubectl", format!("{p}{place}, version {}, starts in {}.", short_version(v), ms_said(*ms)), "", None));
            Some(*ms)
        }
        (Some(p), None) => {
            out.push(check(Tone::Success, "kubectl", format!("{p}{place}."), "", None));
            None
        }
    };
    match &f.helm {
        Some(p) => out.push(check(Tone::Success, "helm", format!("{p}{place}."), "", None)),
        None => out.push(check(Tone::Info, "helm", format!("Not found{place}. Only the Helm page needs it: it stays empty."), "Install helm if you use Helm releases.", None)),
    }
    if f.wsl.is_none() {
        match &f.oc {
            Some(p) => out.push(check(Tone::Success, "oc", format!("{p}."), "", None)),
            None => out.push(check(Tone::Info, "oc", "Not found. Only logging in to an OpenShift cluster from Kubedog needs it.", "Install OpenShift's oc if you use the Log in button.", None)),
        }
    }
    if f.files.is_empty() && !f.loading {
        out.push(check(Tone::Danger, "Kubeconfig files", "None is switched on, so there are no clusters to open.", "Add or switch on a file in Settings > Clusters > Kubeconfig files.", Some("Clusters")));
    }
    for (path, r) in &f.files {
        let what = format!("Kubeconfig file {path}");
        match r {
            Err(e) => out.push(check(Tone::Danger, &what, format!("Can't be read: {}", first_line(e)), "Check that the file is there and that you may read it, or take it off the list in Settings > Clusters.", Some("Clusters"))),
            Ok(0) => out.push(check(Tone::Info, &what, "Opens, but no cluster comes from it: it has none, or its clusters carry names that a file above it has too (the first one counts).", "Nothing, if that's meant. Else give the clusters names of their own, or take the file off the list in Settings > Clusters.", Some("Clusters"))),
            Ok(n) => out.push(check(Tone::Success, &what, format!("Opens: {}.", face::many(*n as i64, "cluster")), "", None)),
        }
    }
    match &f.settings {
        Some(Ok(p)) => out.push(check(Tone::Success, "Settings file", format!("{p} can be used."), "", None)),
        Some(Err(e)) => out.push(check(Tone::Warning, "Settings file", format!("{e} What you change is forgotten when Kubedog closes."), "Check that you may write in that folder.", None)),
        None => {}
    }
    match &f.keychain {
        Some(Ok(())) => out.push(check(Tone::Success, "The system's keychain", "Answers. Logins you type (Grafana, Proxmox, AI keys, channels) are kept there.", "", None)),
        Some(Err(e)) => out.push(check(Tone::Warning, "The system's keychain", format!("Doesn't answer: {} Logins you type are kept only until Kubedog closes, or not at all.", first_line(e)), "Unlock the keychain (on Linux: start a keyring such as GNOME Keyring or KWallet).", None)),
        None => {}
    }
    match &f.proxy {
        Some(h) => out.push(check(Tone::Info, "Proxy", format!("The environment names one ({h}). kubectl and Kubedog's own requests to outside may go through it."), "If a cluster inside your network doesn't answer, it may have to be in NO_PROXY.", None)),
        None => out.push(check(Tone::Success, "Proxy", "None is set in the environment: clusters are asked directly.", "", None)),
    }
    if let Some(found) = &f.ai {
        if found.is_empty() {
            out.push(check(Tone::Info, "AI", "It's on, and no AI program was found on this computer. That's fine when you use a key or a server of your own.", "Settings > AI says what can be used.", Some("AI")));
        }
        for (name, version, problem) in found {
            match problem {
                Some(p) => out.push(check(Tone::Warning, &format!("AI: {name}"), format!("Found{}, but: {p}", if version.is_empty() { String::new() } else { format!(" (version {version})") }), "Settings > AI has the details.", Some("AI"))),
                None => out.push(check(Tone::Success, &format!("AI: {name}"), if version.is_empty() { "Found.".to_string() } else { format!("Found, version {version}.") }, "", None)),
            }
        }
    }
    if f.clusters.is_empty() {
        out.push(check(Tone::Info, "Clusters", "None is open, so none was asked. Clusters that aren't open are never asked: their login could open a browser.", "Open a cluster and check again.", None));
    }
    let client = f.client.as_ref().and_then(|c| c.as_ref().ok()).map(|c| c.1.as_str()).unwrap_or("");
    for c in &f.clusters {
        let what = format!("Cluster {}", c.label);
        match &c.answer {
            None => {}
            Some(Err(e)) if relogin::logged_out(e) => out.push(check(Tone::Danger, &what, "Its login has ended, or there is none.", "Log in again the way you do for this cluster (OpenShift: the Log in button at the top of the window), then refresh.", None)),
            Some(Err(e)) => out.push(check(Tone::Danger, &what, format!("Doesn't answer: {}", first_line(e)), "Check the VPN and the proxy, and the cluster's address in its kubeconfig file.", None)),
            Some(Ok((ms, v))) => {
                let slow = start.is_some_and(|s| ms.saturating_sub(s) >= SLOW_WAY_MS);
                match apart(client, v) {
                    // An older kubectl doesn't know what the cluster has since learned: that's where things go missing.
                    Some(d) if d < -1 => out.push(check(
                        Tone::Warning,
                        &what,
                        format!("Answers in {} with version {}. kubectl is {} versions older: more than the one that's supported, so some things may not work.", ms_said(*ms), short_version(v), -d),
                        "Install a kubectl that's at most one version from the cluster's.",
                        None,
                    )),
                    _ if slow => out.push(check(Tone::Warning, &what, format!("Answers with version {}, but its smallest answer takes {}: the way there is slow.", short_version(v), ms_said(*ms)), "A proxy, a VPN or a login helper is a usual cause. Settings > General > Refresh has more on where the time goes.", Some("General"))),
                    // A newer kubectl is outside what's promised too, but it's usually fine: a note, not a warning.
                    Some(d) if d > 1 => out.push(check(
                        Tone::Info,
                        &what,
                        format!("Answers in {}, version {}. kubectl is {d} versions newer: more than the one that's promised to work, but usually fine.", ms_said(*ms), short_version(v)),
                        "Nothing, unless something acts oddly on this cluster: then try a kubectl that's at most one version from the cluster's.",
                        None,
                    )),
                    _ => out.push(check(Tone::Success, &what, format!("Answers in {}, version {}.", ms_said(*ms), short_version(v)), "", None)),
                }
            }
        }
        if !c.restricted.is_empty() {
            out.push(check(Tone::Info, &format!("{what}: your account"), format!("May not read: {}. Kubedog says so where that matters and works with the rest.", c.restricted.join(", ")), "Ask whoever manages the cluster if you need more.", Some("Clusters")));
        }
    }
    out
}

/// The line above the list: what is, in numbers.
pub(super) fn heading(checks: &[Check]) -> (Tone, String) {
    let wrong = checks.iter().filter(|c| c.tone == Tone::Danger).count();
    let look = checks.iter().filter(|c| c.tone == Tone::Warning).count();
    let n = checks.len();
    if wrong > 0 {
        (Tone::Danger, format!("{wrong} of {n} checks wrong{}, {} fine", if look > 0 { format!(", {look} to look at") } else { String::new() }, n - wrong - look))
    } else if look > 0 {
        (Tone::Warning, format!("{look} of {n} checks to look at, {} fine", n - look))
    } else {
        (Tone::Success, format!("All {n} checks fine"))
    }
}

/// What the checking thread found, as it's handed over.
pub(super) fn read(text: &str, mut f: Facts) -> Facts {
    let Ok(v) = serde_json::from_str::<Value>(text) else { return f };
    let timed = |v: &Value| -> Option<Result<(u64, String), String>> {
        match (v["ms"].as_u64(), v["error"].as_str()) {
            (_, Some(e)) => Some(Err(e.to_string())),
            (Some(ms), None) => Some(Ok((ms, v["version"].as_str().unwrap_or("").to_string()))),
            _ => None,
        }
    };
    f.client = timed(&v["client"]);
    for c in f.clusters.iter_mut() {
        c.answer = timed(&v["clusters"][c.ctx.as_str()]);
    }
    for (path, r) in f.files.iter_mut() {
        if let Some(e) = v["files"][path.as_str()].as_str() {
            *r = Err(e.to_string());
        }
    }
    f.keychain = match (v["keychain"]["ok"].as_bool(), v["keychain"]["error"].as_str()) {
        (Some(true), _) => Some(Ok(())),
        (_, Some(e)) => Some(Err(e.to_string())),
        _ => None,
    };
    f
}

#[derive(Default)]
pub(super) struct Doctor {
    pub running: bool,
    /// What the last check found.
    pub facts: Option<Facts>,
    /// What was known when the running check began, until its answer is in.
    before: Option<Facts>,
    pub at: Option<Instant>,
}

/// Why a file can't be opened, without its path (that's said next to it).
fn open_error(e: &std::io::Error) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => "it isn't there".to_string(),
        std::io::ErrorKind::PermissionDenied => "you may not read it".to_string(),
        k => format!("{k}"),
    }
}

/// The settings file: usable, or why not. Looks only, writes nothing.
fn settings_state() -> Result<String, String> {
    let p = prefs_path().ok_or("No folder for settings was found on this computer.")?;
    let shown = clusters::short_path(&p.to_string_lossy());
    let dir = p.parent().ok_or("No folder for settings was found on this computer.")?;
    match (std::fs::metadata(&p), std::fs::metadata(dir)) {
        (Ok(m), _) if m.permissions().readonly() => Err(format!("{shown} may only be read.")),
        (Ok(_), _) => Ok(shown),
        (Err(_), Ok(d)) if d.permissions().readonly() => Err(format!("The folder of {shown} may only be read.")),
        // Not made yet: it is when a setting is first changed.
        (Err(_), _) => Ok(shown),
    }
}

impl KubedogApp {
    /// The kubeconfig files that are read (through WSL: that Linux's own), each with the clusters it gave or what
    /// kubectl said when it couldn't read it.
    fn doctor_files(&self) -> Vec<(String, Result<usize, String>)> {
        let paths: Vec<String> = match &self.kubectl.wsl {
            Some(w) => w.kubeconfig.clone(),
            None => self.prefs.kubeconfigs.iter().filter(|k| k.enabled).map(|k| k.path.clone()).collect(),
        };
        let errors = self.file_errors.clone().unwrap_or_default();
        paths
            .iter()
            .map(|p| {
                let shown = clusters::short_path(p);
                let said = errors.lines().find_map(|l| l.strip_prefix(&format!("{shown}: ")).map(String::from));
                let r = match said {
                    Some(e) => Err(e),
                    None => Ok(self.contexts.iter().filter(|c| &c.source == p).count()),
                };
                (shown, r)
            })
            .collect()
    }

    /// The AI programs found, when AI is on; None when it's off. From what Settings > AI looked up: nothing is
    /// started here.
    fn doctor_ai(&self) -> Option<Vec<(String, String, Option<String>)>> {
        self.prefs.ai.on.then(|| {
            let mut found = vec![];
            if let Some(s) = &self.ai.seen {
                for (name, f) in [("Claude Code", &s.claude), ("Codex", &s.codex)] {
                    if let Some(f) = f {
                        found.push((name.to_string(), f.version.clone(), f.problem.clone().or((f.login == Some(false)).then(|| "it isn't logged in.".to_string()))));
                    }
                }
                if s.ollama.is_some() {
                    found.push(("Ollama".to_string(), String::new(), None));
                }
                if s.lmstudio.is_some() {
                    found.push(("LM Studio".to_string(), String::new(), None));
                }
            }
            found
        })
    }

    /// What's known without asking anything: where the programs are, the files, the proxy, the rights already
    /// asked for.
    fn doctor_known(&self) -> Facts {
        let path = |p: &std::path::PathBuf| clusters::short_path(&p.to_string_lossy());
        let wsl = self.kubectl.wsl.as_ref();
        Facts {
            wsl: wsl.map(|w| w.linux.clone()),
            kubectl: match wsl {
                Some(w) => (!w.kubectl.is_empty()).then(|| w.kubectl.clone()),
                None => self.kubectl.bin.as_ref().map(path),
            },
            helm: match wsl {
                Some(w) => (!w.helm.is_empty()).then(|| w.helm.clone()),
                None => self.kubectl.helm.as_ref().map(path),
            },
            oc: relogin::oc_program(&self.kubectl).as_ref().map(path),
            loading: self.contexts_loading,
            files: if self.contexts_loading { vec![] } else { self.doctor_files() },
            clusters: self
                .active
                .iter()
                .map(|c| Cluster {
                    ctx: c.clone(),
                    label: ctx_label(c),
                    answer: None,
                    restricted: scope::restricted_in(&self.scopes, c),
                })
                .collect(),
            proxy: ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"].iter().filter_map(|n| std::env::var(n).ok()).find_map(|v| proxy_host(&v)),
            settings: Some(settings_state()),
            ai: self.doctor_ai(),
            ..Default::default()
        }
    }

    /// Checks now. Reading only: kubectl's own version, each open cluster's version, whether the kubeconfig files
    /// open, and whether the keychain answers (asked for a name that doesn't exist, so no secret is read).
    pub(super) fn doctor_check(&mut self) {
        if self.doctor.running || self.demo || self.screenshot.is_some() {
            return;
        }
        // What an AI program is, is looked up the way Settings > AI does it, and only when AI is on.
        self.ai_look(false);
        let known = self.doctor_known();
        self.doctor.running = true;
        let ctxs = self.active.clone();
        // Through WSL the paths are that Linux's: they can't be opened from here.
        let files: Vec<(String, String)> = if self.kubectl.wsl.is_some() { vec![] } else { self.prefs.kubeconfigs.iter().filter(|k| k.enabled).map(|k| (k.path.clone(), clusters::short_path(&k.path))).collect() };
        self.doctor.before = Some(known);
        self.spawn(move |k| {
            let timed = |args: &[String], version: &dyn Fn(&Value) -> String| {
                let t = Instant::now();
                match k.run(args) {
                    Ok(text) => serde_json::json!({ "ms": t.elapsed().as_millis() as u64, "version": serde_json::from_str::<Value>(&text).map(|v| version(&v)).unwrap_or_default() }),
                    Err(e) => serde_json::json!({ "error": e }),
                }
            };
            let client = timed(&["version".into(), "--client".into(), "-o".into(), "json".into()], &|v| v["clientVersion"]["gitVersion"].as_str().unwrap_or("").to_string());
            let mut clusters = serde_json::Map::new();
            for c in ctxs {
                clusters.insert(c.clone(), timed(&["--context".into(), c, "get".into(), "--raw".into(), "/version".into(), format!("--request-timeout={}", kube::REQUEST_TIMEOUT)], &|v| v["gitVersion"].as_str().unwrap_or("").to_string()));
            }
            let mut bad = serde_json::Map::new();
            for (path, shown) in files {
                if let Err(e) = std::fs::File::open(&path) {
                    bad.insert(shown, Value::String(open_error(&e)));
                }
            }
            let keychain = match keyring::Entry::new("kubedog", "doctor-no-such-entry").and_then(|e| e.get_password()) {
                Ok(_) | Err(keyring::Error::NoEntry) => serde_json::json!({ "ok": true }),
                Err(e) => serde_json::json!({ "error": e.to_string() }),
            };
            Msg::Text { key: "doctor".into(), result: Ok(serde_json::json!({ "client": client, "clusters": clusters, "files": bad, "keychain": keychain }).to_string()) }
        });
    }

    pub(super) fn on_doctor(&mut self, result: &Result<String, String>) {
        self.doctor.running = false;
        let before = self.doctor.before.take().unwrap_or_default();
        self.doctor.facts = Some(read(result.as_deref().unwrap_or(""), before));
        self.doctor.at = Some(Instant::now());
    }

    /// Above the checks: how long the last reads took, and a measurement of where the time goes.
    fn doctor_speed(&mut self, ui: &mut Ui) {
        card(ui, |ui| {
            ui.set_width(ui.available_width());
            settings::heading(ui, "Speed");
            let took = self.took_said();
            if !took.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new("How long the last reads took").size(z(12.5)).color(TEXT_DEFAULT()));
                for line in took {
                    ui.label(RichText::new(line).size(z(12.0)).color(TEXT_SUBTLE()));
                }
            }
            // Where the time goes: starting kubectl, the way to the cluster, or the size of the lists.
            if self.screenshot.is_some() && self.speed.start.is_none() && std::env::var("KUBEDOG_SHOT_SPEED").is_ok() {
                self.speed = live::speed_read("start\t820\nask\tshop\t1100\n");
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Where the time goes").size(z(12.5)).color(TEXT_DEFAULT()));
                if self.speed.running {
                    ui.label(RichText::new("measuring…").size(z(12.0)).color(TEXT_SUBTLE()));
                } else if button(ui, if self.speed.start.is_some() { "Measure again" } else { "Measure" }, false, false) {
                    self.speed_measure();
                }
            });
            for line in live::speed_lines(&self.speed, self.active.len() > 1) {
                ui.add(egui::Label::new(RichText::new(line).size(z(12.0)).color(TEXT_SUBTLE())).wrap());
            }
            let start = self.speed.start.as_ref().and_then(|r| r.as_ref().ok().copied());
            let ask = self.speed.asks.iter().filter_map(|a| a.1.as_ref().ok().copied()).max();
            match live::speed_reading(start, ask, self.slowest_list_ms()) {
                Some(t) => {
                    ui.add(egui::Label::new(RichText::new(t).size(z(12.0)).color(TEXT_MUTED())).wrap());
                }
                None if self.speed.start.is_none() && !self.speed.running => settings::hint(ui, "Starts kubectl once without asking a cluster, and asks each open cluster for its version. Reading only."),
                None => {}
            }
        });
    }

    pub(super) fn settings_doctor(&mut self, ui: &mut Ui) {
        settings::title(ui, "Doctor", "Checks what Kubedog needs to work, on this computer and in the clusters that are open, and says what to do about what isn't right. It only reads, and nothing it finds leaves this computer.");
        if self.screenshot.is_some() && self.doctor.facts.is_none() && std::env::var("KUBEDOG_SHOT_DOCTOR").is_ok() {
            self.doctor.facts = Some(made_up());
        }
        // The first time the page is opened, and then on a click.
        if self.doctor.facts.is_none() && !self.doctor.running {
            self.doctor_check();
        }
        // What an AI look found after the check began still gets its line.
        let facts = self.doctor.facts.clone().map(|mut f| {
            if !self.demo && self.screenshot.is_none() {
                f.ai = self.doctor_ai();
            }
            f
        });
        // What's wrong first, then what to look at; within those, in the order they were checked.
        let mut list = facts.as_ref().map(checks).unwrap_or_default();
        list.sort_by_key(|c| match c.tone {
            Tone::Danger => 0,
            Tone::Warning => 1,
            Tone::Info => 2,
            _ => 3,
        });
        card(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                match (&facts, self.doctor.running) {
                    (Some(_), _) => {
                        let (tone, text) = heading(&list);
                        ui.label(RichText::new(text).size(z(15.0)).strong().color(if tone == Tone::Success { TEXT_DEFAULT() } else { crate::theme::tone_color(tone) }));
                    }
                    (None, true) => {
                        ui.label(RichText::new("Checking…").size(z(15.0)).strong().color(TEXT_DEFAULT()));
                    }
                    (None, false) => {
                        ui.label(RichText::new(if self.demo { "Not checked: this is the demo." } else { "Not checked yet." }).size(z(15.0)).strong().color(TEXT_DEFAULT()));
                    }
                }
                if self.doctor.running {
                    ui.spinner();
                } else if !self.demo && button(ui, if facts.is_some() { "Check again" } else { "Check now" }, false, false) {
                    self.doctor_check();
                }
                if let (Some(t), false) = (self.doctor.at, self.doctor.running) {
                    ui.label(RichText::new(format!("checked {} ago", kube::human_duration(t.elapsed().as_secs() as i64))).size(z(12.0)).color(TEXT_SUBTLE()));
                }
            });
        });
        ui.add_space(10.0);
        self.doctor_speed(ui);
        ui.add_space(10.0);
        let mut to = None;
        for c in &list {
            card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    let (r, _) = ui.allocate_exact_size(egui::vec2(u(14.0), z(20.0)), Sense::hover());
                    ui.painter().circle_filled(r.center(), u(4.5), crate::theme::tone_color(c.tone));
                    ui.vertical(|ui| {
                        ui.add(egui::Label::new(RichText::new(&c.what).size(z(14.0)).strong().color(TEXT_DEFAULT())).wrap());
                        ui.add(egui::Label::new(RichText::new(&c.found).size(z(13.0)).color(if matches!(c.tone, Tone::Danger | Tone::Warning) { crate::theme::tone_color(c.tone) } else { TEXT_MUTED() })).wrap());
                        if !c.fix.is_empty() {
                            ui.add_space(2.0);
                            ui.add(egui::Label::new(RichText::new(format!("What to do: {}", c.fix)).size(z(12.5)).color(TEXT_SUBTLE())).wrap());
                            if let Some(section) = c.to {
                                if ui.small_button(format!("Open Settings > {section}")).clicked() {
                                    to = Some(section);
                                }
                            }
                        }
                    });
                });
            });
            ui.add_space(6.0);
        }
        if facts.is_some() {
            settings::hint(ui, "Not checked here: when a login ends (Kubedog can't know without reading the login itself), and clusters that aren't open.");
        }
        if let Some(section) = to {
            self.settings_section = section;
        }
    }
}

/// For a picture: one of each, with made-up names.
fn made_up() -> Facts {
    Facts {
        kubectl: Some("/usr/local/bin/kubectl".into()),
        client: Some(Ok((70, "v1.28.4".into()))),
        helm: None,
        oc: Some("/usr/local/bin/oc".into()),
        files: vec![("~/.kube/config".into(), Ok(2)), ("~/work/old-cluster.yaml".into(), Err("it isn't there".into()))],
        clusters: vec![
            Cluster { ctx: "shop".into(), label: "shop".into(), answer: Some(Ok((240, "v1.31.2".into()))), restricted: vec!["nodes".into(), "secrets in all namespaces".into()] },
            Cluster { ctx: "shop-test".into(), label: "shop-test".into(), answer: Some(Err("error: You must be logged in to the server (Unauthorized)".into())), restricted: vec![] },
        ],
        proxy: Some("proxy.example.com:3128".into()),
        settings: Some(Ok("~/.config/kubedog/prefs.json".into())),
        keychain: Some(Ok(())),
        ai: None,
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fine() -> Facts {
        Facts {
            kubectl: Some("/usr/local/bin/kubectl".into()),
            client: Some(Ok((60, "v1.31.0".into()))),
            helm: Some("/usr/local/bin/helm".into()),
            oc: Some("/usr/local/bin/oc".into()),
            files: vec![("~/.kube/config".into(), Ok(2))],
            clusters: vec![Cluster { ctx: "shop".into(), label: "shop".into(), answer: Some(Ok((200, "v1.31.2".into()))), restricted: vec![] }],
            settings: Some(Ok("~/prefs.json".into())),
            keychain: Some(Ok(())),
            ..Default::default()
        }
    }

    fn of<'a>(list: &'a [Check], what: &str) -> &'a Check {
        list.iter().find(|c| c.what == what).unwrap_or_else(|| panic!("no check named {what}"))
    }

    #[test]
    fn all_fine() {
        let list = checks(&fine());
        assert!(list.iter().all(|c| c.tone == Tone::Success && c.fix.is_empty()), "{list:?}");
        assert_eq!(heading(&list), (Tone::Success, format!("All {} checks fine", list.len())));
        // AI is off: not a word about it.
        assert!(list.iter().all(|c| !c.what.starts_with("AI")));
    }

    #[test]
    fn what_is_wrong_and_what_to_do() {
        let mut f = fine();
        f.kubectl = None;
        f.client = None;
        let list = checks(&f);
        assert_eq!(of(&list, "kubectl").tone, Tone::Danger);
        assert!(of(&list, "kubectl").fix.contains("Install kubectl"));

        let mut f = fine();
        f.helm = None;
        f.oc = None;
        f.files = vec![("~/gone.yaml".into(), Err("it isn't there".into())), ("~/empty.yaml".into(), Ok(0))];
        f.settings = Some(Err("~/prefs.json may only be read.".into()));
        f.keychain = Some(Err("no keyring".into()));
        let list = checks(&f);
        // Missing helpers are a note, not a fault.
        assert_eq!((of(&list, "helm").tone, of(&list, "oc").tone), (Tone::Info, Tone::Info));
        assert_eq!(of(&list, "Kubeconfig file ~/gone.yaml").tone, Tone::Danger);
        assert_eq!(of(&list, "Kubeconfig file ~/gone.yaml").to, Some("Clusters"));
        assert_eq!(of(&list, "Kubeconfig file ~/empty.yaml").tone, Tone::Info);
        assert_eq!(of(&list, "Settings file").tone, Tone::Warning);
        assert_eq!(of(&list, "The system's keychain").tone, Tone::Warning);
        let (tone, text) = heading(&list);
        assert_eq!(tone, Tone::Danger);
        assert!(text.starts_with("1 of ") && text.contains("checks wrong, 2 to look at"), "{text}");

        // No file at all.
        let mut f = fine();
        f.files.clear();
        assert_eq!(of(&checks(&f), "Kubeconfig files").tone, Tone::Danger);
        // While they're being read, nothing is said about them.
        f.loading = true;
        assert!(checks(&f).iter().all(|c| !c.what.starts_with("Kubeconfig")));
        // Through WSL nothing is said about oc.
        let mut f = fine();
        f.wsl = Some("Ubuntu".into());
        f.oc = None;
        let list = checks(&f);
        assert!(list.iter().all(|c| c.what != "oc"));
        assert!(of(&list, "kubectl").found.contains("in Ubuntu (WSL)"));
    }

    #[test]
    fn clusters() {
        let mut f = fine();
        f.clusters = vec![
            Cluster { ctx: "a".into(), label: "a".into(), answer: Some(Err("error: You must be logged in to the server (Unauthorized)".into())), restricted: vec![] },
            Cluster { ctx: "b".into(), label: "b".into(), answer: Some(Err("Unable to connect to the server: dial tcp 192.0.2.1:6443: i/o timeout\nmore".into())), restricted: vec![] },
            Cluster { ctx: "c".into(), label: "c".into(), answer: Some(Ok((2000, "v1.31.2".into()))), restricted: vec![] },
            Cluster { ctx: "d".into(), label: "d".into(), answer: Some(Ok((150, "v1.28.9+k3s1".into()))), restricted: vec!["nodes".into()] },
        ];
        let list = checks(&f);
        assert!(of(&list, "Cluster a").found.contains("login has ended"));
        assert!(of(&list, "Cluster b").found.ends_with("i/o timeout"));
        assert_eq!(of(&list, "Cluster c").tone, Tone::Warning);
        assert!(of(&list, "Cluster c").found.contains("the way there is slow"));
        // kubectl 1.31 with a cluster on 1.28: three apart.
        // A newer kubectl is a note, not a warning.
        assert!(of(&list, "Cluster d").found.contains("kubectl is 3 versions newer"), "{}", of(&list, "Cluster d").found);
        assert_eq!(of(&list, "Cluster d").tone, Tone::Info);
        // An older one is a warning: kubectl 1.25 with the same cluster.
        let mut old = f.clone();
        old.client = Some(Ok((60, "v1.25.0".into())));
        assert_eq!(of(&checks(&old), "Cluster d").tone, Tone::Warning);
        assert!(of(&checks(&old), "Cluster d").found.contains("kubectl is 3 versions older"));
        assert_eq!(of(&list, "Cluster d: your account").tone, Tone::Info);
        // oc counts its own way (4.x): nothing is said about the distance.
        let mut oc = f.clone();
        oc.client = Some(Ok((60, "4.14.0-202310201027.p0.g0c63f9d.assembly.stream-0c63f9d".into())));
        assert_eq!(of(&checks(&oc), "Cluster d").tone, Tone::Success);
        // One version apart is supported.
        f.clusters = vec![Cluster { ctx: "e".into(), label: "e".into(), answer: Some(Ok((150, "v1.30.1".into()))), restricted: vec![] }];
        assert_eq!(of(&checks(&f), "Cluster e").tone, Tone::Success);
        // None open: said, and not as a fault.
        f.clusters.clear();
        assert_eq!(of(&checks(&f), "Clusters").tone, Tone::Info);
        // A slow start is kubectl's line, not the cluster's.
        let mut f = fine();
        f.client = Some(Ok((900, "v1.31.0".into())));
        f.clusters[0].answer = Some(Ok((1100, "v1.31.2".into())));
        let list = checks(&f);
        assert_eq!((of(&list, "kubectl").tone, of(&list, "Cluster shop").tone), (Tone::Warning, Tone::Success));
    }

    #[test]
    fn ai_only_when_on() {
        let mut f = fine();
        f.ai = Some(vec![]);
        assert_eq!(of(&checks(&f), "AI").tone, Tone::Info);
        f.ai = Some(vec![("Claude Code".into(), "2.1.0".into(), None), ("Codex".into(), String::new(), Some("it isn't logged in.".into()))]);
        let list = checks(&f);
        assert_eq!(of(&list, "AI: Claude Code").tone, Tone::Success);
        assert_eq!(of(&list, "AI: Codex").tone, Tone::Warning);
    }

    #[test]
    fn a_proxy_is_named_by_its_host_only() {
        assert_eq!(proxy_host("http://someone:hunter2@proxy.example.com:3128/path?x=1").as_deref(), Some("proxy.example.com:3128"));
        assert_eq!(proxy_host("proxy.example.com:3128").as_deref(), Some("proxy.example.com:3128"));
        assert_eq!(proxy_host("someone:hunter2@192.0.2.7:8080").as_deref(), Some("192.0.2.7:8080"));
        assert_eq!(proxy_host("  "), None);
        let mut f = fine();
        f.proxy = proxy_host("https://someone:hunter2@proxy.example.com");
        let c = checks(&f);
        assert!(of(&c, "Proxy").found.contains("proxy.example.com") && !of(&c, "Proxy").found.contains("hunter2"));
    }

    #[test]
    fn versions() {
        assert_eq!(minor("v1.31.2"), Some((1, 31)));
        assert_eq!(minor("v1.28.9+k3s1"), Some((1, 28)));
        assert_eq!(minor("1.30+"), Some((1, 30)));
        assert_eq!(minor(""), None);
        assert_eq!(apart("v1.31.0", "v1.28.2"), Some(3));
        assert_eq!(apart("v1.27.0", "v1.28.2"), Some(-1));
        assert_eq!(apart("4.14.0", "v1.27.6"), None);
        assert_eq!(apart("", "v1.27.6"), None);
        assert_eq!(short_version("v1.31.2"), "1.31");
    }

    #[test]
    fn the_answer_is_read() {
        let mut known = fine();
        known.client = None;
        known.keychain = None;
        known.clusters[0].answer = None;
        known.files.push(("~/gone.yaml".into(), Ok(0)));
        let text = serde_json::json!({
            "client": { "ms": 55, "version": "v1.31.0" },
            "clusters": { "shop": { "error": "no route" } },
            "files": { "~/gone.yaml": "it isn't there" },
            "keychain": { "ok": true },
        })
        .to_string();
        let f = read(&text, known.clone());
        assert_eq!(f.client, Some(Ok((55, "v1.31.0".into()))));
        assert_eq!(f.clusters[0].answer, Some(Err("no route".into())));
        assert_eq!(f.files[1].1, Err("it isn't there".into()));
        assert_eq!(f.keychain, Some(Ok(())));
        // Nothing understood: what was known stays, nothing is made up.
        assert_eq!(read("", known.clone()), known);
    }
}
