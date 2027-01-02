//! Settings as a file: writing all of them out, and reading such a file in (on another computer, or after a reinstall).
use super::*;
use std::path::Path;
use work::said;

/// What stays with the computer it was made on: what was open, where its programs are, which logins its keychain
/// holds (the Aqua consoles too, with their own), and which clusters start with changes allowed (a file never takes
/// protection away).
/// (Protection travels, but a file only adds to it: see `import_into`. The old "open_*" keys aren't read any more.)
const LOCAL: [&str; 21] = ["rancher", "netlab", "layouts", "aqua", "rights", "filters", "kubeconfigs", "session", "contexts", "kubectl_path", "logins", "open_at_start", "open_all", "update_last", "update_latest", "update_notes", "update_skip", "update_ready", "update_tried", "update_fails", "airgapped_auto"];

#[derive(Default)]
pub(super) struct Backup {
    path: String,
    /// A file that was read and waits for a yes: the settings it gives, and what it holds in words.
    waiting: Option<(Box<Prefs>, String)>,
    /// The Ai Agent's channels that file brings (through `channel_out`), added again to this computer's when it's applied.
    brought: Vec<report::Channel>,
    said: Option<(String, bool)>,
}

/// Everything from Settings, the namespaces listed per cluster included. No password or key is in it: those were
/// never in the settings. Kubeconfig files go along by where they are, not by what's in them. Your home folder and user name become %USERPROFILE% and %USERNAME% (in paths and clusters' names too), and the importer's own when it's read.
pub(super) fn export_json(p: &Prefs) -> Value {
    let mut s = prefs_to_json(p);
    if let Some(m) = s.as_object_mut() {
        m.retain(|k, _| !LOCAL.contains(&k.as_str()));
        // Only an Air-gapped chosen by hand travels: one Kubedog switched on by itself belongs to that computer.
        m.insert("airgapped".into(), (p.airgapped && !p.airgapped_auto).into());
        // A Grafana password is in this computer's keychain, never in the settings: the file doesn't even say so.
        for c in m.get_mut("grafana").and_then(|g| g.as_object_mut()).into_iter().flat_map(|g| g.values_mut()) {
            c["keep"] = false.into();
        }
        if let Some(c) = m.get_mut("channels") {
            channels_out(c);
        }
    }
    let files: Vec<Value> = p.kubeconfigs.iter().filter(|f| !f.managed).map(|f| serde_json::json!({"path": f.path, "enabled": f.enabled})).collect();
    serde_json::json!({"kubedog_settings": 1, "version": env!("CARGO_PKG_VERSION"), "settings": s, "kubeconfig_files": files})
}

/// Who the person is on this computer, for paths in a settings file: their home folder and user name.
pub(super) struct Me {
    pub home: Option<String>,
    pub user: Option<String>,
    pub windows: bool,
}

impl Me {
    pub(super) fn here() -> Me {
        let user = std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).ok();
        Me { home: kube::home_text(), user: user.filter(|u| u.chars().count() >= 2), windows: cfg!(windows) }
    }
}

/// What stands for the home folder and the user name in a file: Windows' own way, or the usual one elsewhere.
/// Both kinds are understood when a file is read, wherever it was made.
const MARKS: [(&str, &str); 2] = [("%USERPROFILE%", "%USERNAME%"), ("~", "$USER")];

/// What may stand next to a user name in a text: in a path, an address, a context's name (`shop/api:6443/dev1`),
/// a login (`dev1@example.com`), a list. Not `-`, `_` or `.`, which are part of names.
fn edge(c: char) -> bool {
    matches!(c, '/' | '\\' | '@' | ':' | ' ' | '=' | ',' | ';' | '"' | '\'' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '|' | '!' | '?' | '#' | '&' | '+')
}

fn same(a: &str, b: &str, windows: bool) -> bool {
    if windows { a.eq_ignore_ascii_case(b) } else { a == b }
}

/// Where `what` stands in `s` (no case on Windows), ending at an edge or the end.
fn find_at_edge(s: &str, what: &str, windows: bool, from: usize) -> Option<usize> {
    let n = what.len();
    (from..=s.len().saturating_sub(n)).find(|&i| {
        s.is_char_boundary(i) && s.is_char_boundary(i + n) && same(&s[i..i + n], what, windows) && s[i + n..].chars().next().is_none_or(|c| edge(c) || (c == '\\' || c == '/'))
    })
}

/// A text without the person in it: their home folder, wherever it stands, and their user name as a word of its
/// own (between `/`, `\`, `@`, `:`, spaces and the like), as marks. Any text: paths, contexts' names, addresses.
pub(super) fn path_out(s: &str, me: &Me) -> String {
    let (home_mark, user_mark) = MARKS[if me.windows { 0 } else { 1 }];
    let mut out = s.to_string();
    if let Some(h) = me.home.as_deref().map(|h| h.trim_end_matches(['/', '\\'])).filter(|h| h.len() > 1) {
        let mut from = 0;
        while let Some(i) = find_at_edge(&out, h, me.windows, from) {
            // Only where a path starts: at the start, or after a space, a quote or `=`.
            let starts = i == 0 || out[..i].chars().last().is_some_and(|c| matches!(c, ' ' | '"' | '\'' | '=' | ';' | ','));
            if starts {
                out = format!("{}{home_mark}{}", &out[..i], &out[i + h.len()..]);
                from = i + home_mark.len();
            } else {
                from = i + 1;
            }
        }
    }
    if let Some(u) = &me.user {
        let mut res = String::new();
        let mut word = String::new();
        let flush = |w: &mut String, res: &mut String| {
            res.push_str(if same(w, u, me.windows) { user_mark } else { w });
            w.clear();
        };
        for c in out.chars() {
            if edge(c) {
                flush(&mut word, &mut res);
                res.push(c);
            } else {
                word.push(c);
            }
        }
        flush(&mut word, &mut res);
        out = res;
    }
    out
}

/// A text from a file, with this computer's home folder and user name for the marks.
pub(super) fn path_in(s: &str, me: &Me) -> String {
    let mut out = s.to_string();
    if let Some(h) = me.home.as_deref().map(|h| h.trim_end_matches(['/', '\\'])) {
        while let Some(i) = out.to_ascii_uppercase().find("%USERPROFILE%") {
            out = format!("{}{h}{}", &out[..i], &out[i + "%USERPROFILE%".len()..]);
        }
        // `~` only as the start of a path.
        if out == "~" || out.starts_with("~/") || out.starts_with("~\\") {
            out = format!("{h}{}", &out[1..]);
        }
    }
    if let Some(u) = &me.user {
        while let Some(i) = out.to_ascii_uppercase().find("%USERNAME%") {
            out = format!("{}{u}{}", &out[..i], &out[i + "%USERNAME%".len()..]);
        }
        out = out.replace("$USER", u);
    }
    out
}

/// Every text in a settings file through `f`, the names of entries (clusters' settings are kept by their
/// context's name) as well.
pub(super) fn paths(v: &mut Value, f: &dyn Fn(&str) -> String) {
    match v {
        Value::String(s) => *s = f(s),
        Value::Array(a) => a.iter_mut().for_each(|x| paths(x, f)),
        Value::Object(m) => {
            let old = std::mem::take(m);
            for (k, mut x) in old {
                paths(&mut x, f);
                m.insert(f(&k), x);
            }
        }
        _ => {}
    }
}

/// The settings a file gives on this computer, and what was done with it, in words.
pub(super) fn import_into(now: &Prefs, file: &Value, exists: &dyn Fn(&str) -> bool) -> Result<(Prefs, String), String> {
    if file["kubedog_settings"] != 1 || !file["settings"].is_object() {
        return Err("This isn't a file with Kubedog's settings.".into());
    }
    let mut j = prefs_to_json(now);
    for (k, v) in file["settings"].as_object().into_iter().flatten().filter(|(k, _)| !LOCAL.contains(&k.as_str())) {
        j[k.as_str()] = v.clone();
    }
    // A file from before "log_since2": its "log_since" goes by the same rule as an old settings file here.
    if file["settings"]["log_since"].is_string() && file["settings"]["log_since2"].is_null() {
        if let Some(m) = j.as_object_mut() {
            m.remove("log_since2");
        }
    }
    // A file never takes protection away: what's protected here stays so, and the file can add to it.
    j["protect_all"] = (now.protect_all || file["settings"]["protect_all"].as_bool().unwrap_or(false)).into();
    let mut protect: Vec<String> = now.protect_at_start.clone();
    for c in file["settings"]["protect_at_start"].as_array().into_iter().flatten().filter_map(|c| c.as_str()) {
        if !protect.iter().any(|x| x == c) {
            protect.push(c.to_string());
        }
    }
    j["protect_at_start"] = protect.into();
    // AI is only ever switched on by hand, on the computer it runs on.
    if !now.ai.on {
        j["ai"]["on"] = false.into();
    }
    // Nor does a file make this computer ask the internet for anything it was told not to.
    if !now.update_check {
        j["update_check"] = false.into();
    }
    // Whether a Grafana login is in the keychain is a fact of this computer: as it is here, for the same server and login.
    let local: Vec<(String, bool)> = j["grafana"].as_object().into_iter().flatten().map(|(c, v)| (c.clone(), now.grafana.get(c).is_some_and(|here| here.keep && here.binding() == grafana::Conf::from_json(v).binding()))).collect();
    for (c, keep) in local {
        j["grafana"][c.as_str()]["keep"] = keep.into();
    }
    // A file can make this computer air-gapped, never the other way round.
    if now.airgapped {
        j["airgapped"] = true.into();
    }
    let (mut added, mut gone) = (0, 0);
    let mut files = j["kubeconfigs"].as_array().cloned().unwrap_or_default();
    for f in file["kubeconfig_files"].as_array().into_iter().flatten() {
        let Some(path) = f["path"].as_str().filter(|p| !p.is_empty()) else { continue };
        if files.iter().any(|x| x["path"] == path) {
            continue;
        }
        if exists(path) {
            files.push(serde_json::json!({"path": path, "enabled": f["enabled"].as_bool().unwrap_or(true), "managed": false}));
            added += 1;
        } else {
            gone += 1;
        }
    }
    j["kubeconfigs"] = files.into();
    let channels = channels_in(now, file, &mut j);
    let mut p = prefs_from_json(&j);
    let untrusted = untrust(&mut p.channels, &now.channels, &now.authorities, &p.authorities);
    let mut said = format!("From Kubedog {}: settings for {} clusters with their namespaces listed", file["version"].as_str().unwrap_or("of an unknown version"), p.ctx_namespaces.len());
    if added > 0 {
        said += &format!(", {added} kubeconfig files to add");
    }
    if gone > 0 {
        said += &format!(", {gone} kubeconfig files that aren't on this computer (left out)");
    }
    if channels > 0 {
        said += &format!(", {} for the Ai Agent to add, which need their address again", face::many(channels as i64, "channel"));
    }
    if untrusted > 0 {
        said += &format!(". It brings other shared certificate authorities: {} of this computer's that trusted them use this computer's own from now on (tick \"The shared authorities\" again in each after checking them)", face::many(untrusted as i64, "channel"));
    }
    Ok((p, said + "."))
}

/// The clusters whose listed namespaces differ between two settings (listed in one only, or listed differently).
fn namespaces_changed(old: &HashMap<String, Vec<String>>, new: &HashMap<String, Vec<String>>) -> Vec<String> {
    let mut l: Vec<String> = old.keys().chain(new.keys()).filter(|c| old.get(*c) != new.get(*c)).cloned().collect();
    l.sort();
    l.dedup();
    l
}

/// The keys of a channel's `extra` that travel in the file: settings, not people. A list of what may go rather than
/// of what may not, so a key added later stays on this computer until it's put here.
const EXTRA_OUT: [&str; 7] = report::NOT_PERSONAL;

/// Only the host (and port) of what may have been typed as a whole address: no scheme, login, path or query.
fn bare_host(h: &str) -> String {
    let h = h.trim();
    let h = h.split_once("://").map(|x| x.1).unwrap_or(h);
    let h = h.split(['/', '?', '#']).next().unwrap_or("");
    h.rsplit('@').next().unwrap_or("").trim().to_string()
}

/// A mail address or a phone number, which a channel's name can be or hold ("ops@example.com", "+1 555 0100",
/// "On call +15555550100"): an `@`, or 6 digits or more in one run of digits and " +-()." anywhere in it. A name
/// taken for one by mistake ("2026-11-29") only loses its name in the file, which is the safe side.
fn about_a_person(s: &str) -> bool {
    s.contains('@') || s.split(|c: char| !(c.is_ascii_digit() || " +-().".contains(c))).any(|run| run.chars().filter(|c| c.is_ascii_digit()).count() >= 6)
}

/// When a file brings other shared certificate authorities than this computer's: this computer's channels that
/// trusted the shared ones (`X_SHARED_CA`, their address kept here) stop doing so, so a file never decides which
/// certificates a kept address is sent under. They then use this computer's own until it's ticked again. Only the
/// channels whose id is in `here`; gives how many.
fn untrust(chans: &mut [report::Channel], here: &[report::Channel], before: &str, after: &str) -> usize {
    if before.trim() == after.trim() {
        return 0;
    }
    let mut n = 0;
    for c in chans.iter_mut().filter(|c| here.iter().any(|h| h.id == c.id)) {
        if c.extra.remove(report::X_SHARED_CA).is_some() {
            n += 1;
        }
    }
    n
}

/// A channel as it may leave this computer: its host only, a name that isn't a mail address or a phone number, and
/// of `extra` only `EXTRA_OUT` (never who gets the messages: `report::PERSONAL`). Its secret was never in it.
fn channel_out(c: &report::Channel) -> report::Channel {
    let mut c = c.clone();
    c.host = bare_host(&c.host);
    if about_a_person(&c.name) {
        c.name = c.kind.label().to_string();
    }
    c.extra.retain(|k, v| EXTRA_OUT.contains(&k.as_str()) && !report::PERSONAL.contains(&k.as_str()) && !v.contains('@') && !v.contains('/'));
    c
}

/// The Ai Agent's channels as they go into the file (`channels` of `prefs_to_json`), each through `channel_out`.
fn channels_out(list: &mut Value) {
    let out: Vec<Value> = list.as_array().into_iter().flatten().filter_map(report::Channel::from_json).map(|c| channel_out(&c).json()).collect();
    *list = out.into();
}

/// The channels a file brings (`settings.channels`), as they may come in: through `channel_out` too, so even a
/// file made by hand can't say who gets the messages.
fn file_channels(file: &Value) -> Vec<report::Channel> {
    file["settings"]["channels"].as_array().into_iter().flatten().filter_map(report::Channel::from_json).map(|c| channel_out(&c)).collect()
}

/// This computer's channels stay as they are (their secrets are in its keychain). A channel of the file is added
/// only when it isn't one of them already (the same in the file's form, whatever its id), and always under a new
/// id: a file can't take over a secret kept here under `report-<id>@<host>`, switch a channel on, or change who gets
/// the messages of one. A new id has nothing in the keychain, so it "needs its address again". Gives the channels
/// and how many were added.
fn merge_channels(here: &[report::Channel], brought: &[report::Channel], seed: u64) -> (Vec<report::Channel>, usize) {
    let same = |a: &report::Channel, b: &report::Channel| report::Channel { id: String::new(), ..channel_out(a) } == report::Channel { id: String::new(), ..channel_out(b) };
    let mut all = here.to_vec();
    let mut taken: std::collections::HashSet<String> = here.iter().chain(brought).map(|c| c.id.clone()).collect();
    // Each of this computer's channels stands for one of the file's at most: two that look the same in the file
    // (two mail channels to one server, for other people) are two.
    let mut used = vec![false; here.len()];
    let mut n = 0;
    let mut next = seed;
    for b in brought {
        if let Some(i) = (0..here.len()).find(|&i| !used[i] && same(&here[i], b)) {
            used[i] = true;
            continue;
        }
        let id = loop {
            let id = format!("c{next:x}");
            next = next.wrapping_add(1);
            if taken.insert(id.clone()) {
                break id;
            }
        };
        all.push(report::Channel { id, ..b.clone() });
        n += 1;
    }
    (all, n)
}

/// A start for new ids that no earlier import used.
fn id_seed() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1)
}

/// The channels a file brings, in `j` (this computer's settings with the file's over them): see `merge_channels`.
/// A file without channels (an older Kubedog's) leaves this computer's as they are. Gives how many were added.
fn channels_in(now: &Prefs, file: &Value, j: &mut Value) -> usize {
    let (all, n) = merge_channels(&now.channels, &file_channels(file), id_seed());
    j["channels"] = all.iter().map(|c| c.json()).collect::<Vec<_>>().into();
    n
}

impl KubedogApp {
    /// Settings > General: all settings out to a file, or in from one.
    pub(super) fn settings_backup(&mut self, ui: &mut Ui) {
        if self.backup.path.is_empty() {
            let home = kube::home().unwrap_or_default();
            let dir = Some(home.join("Downloads")).filter(|d| d.is_dir()).unwrap_or(home);
            self.backup.path = dir.join("kubedog-settings.json").to_string_lossy().to_string();
        }
        ui.add_space(10.0);
        card(ui, |ui| {
            ui.label(RichText::new("Settings as a file").size(z(15.0)).strong().color(TEXT_DEFAULT()));
            ui.add_space(4.0);
            settings::hint(ui, "Everything from Settings in one file, the namespaces listed per cluster included: for another computer, or to keep. It holds the names and addresses of your clusters, and no password or key. Kubeconfig files go along by where they are, not by what's in them. Your home folder and user name become %USERPROFILE% and %USERNAME% (in paths and clusters' names too), and the importer's own when it's read. The Ai Agent's channels go without their addresses, keys and who gets the messages.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("File").color(TEXT_MUTED()));
                let w = (ui.available_width() - u(190.0)).clamp(120.0, 560.0);
                ui.add(egui::TextEdit::singleline(&mut self.backup.path).desired_width(w));
                if button(ui, "Export", false, false) {
                    self.backup_export();
                }
                if button(ui, "Import…", false, false) {
                    self.backup_read();
                }
            });
            if let Some((_, what)) = &self.backup.waiting {
                let what = what.clone();
                ui.add_space(8.0);
                said(ui, &what, TEXT_DEFAULT());
                settings::hint(ui, "Your settings are replaced by the file's. What stays as it is here: your kubeconfig files, logins, the Ai Agent's channels (the file's are added, and need their address again), which clusters start with changes allowed, and AI and the look for a new version stay off unless they're on here, and Air-gapped stays on when it's on here.");
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if button(ui, "Replace my settings", true, false) {
                        self.backup_apply();
                    }
                    if button(ui, "Cancel", false, false) {
                        self.backup.waiting = None;
                    }
                });
            }
            if let Some((t, bad)) = &self.backup.said {
                ui.add_space(6.0);
                said(ui, t, if *bad { DANGER() } else { SUCCESS() });
            }
        });
    }

    fn backup_export(&mut self) {
        if self.screenshot.is_some() {
            return;
        }
        let path = self.backup.path.trim().to_string();
        let me = Me::here();
        let mut out = export_json(&self.prefs);
        paths(&mut out, &|p| path_out(p, &me));
        let text = serde_json::to_string_pretty(&out).unwrap_or_default();
        self.backup.waiting = None;
        self.backup.said = Some(match std::fs::write(&path, text) {
            Ok(()) => (format!("Written to {}.", clusters::short_path(&path)), false),
            Err(e) => (format!("{} couldn't be written: {e}", clusters::short_path(&path)), true),
        });
    }

    fn backup_read(&mut self) {
        if self.screenshot.is_some() {
            return;
        }
        let path = self.backup.path.trim().to_string();
        let read = std::fs::read_to_string(&path).map_err(|e| format!("{} couldn't be read: {e}", clusters::short_path(&path)));
        let me = Me::here();
        let file = read.and_then(|t| serde_json::from_str::<Value>(&t).map_err(|_| "This isn't a file with Kubedog's settings.".to_string())).map(|mut v| {
            paths(&mut v, &|p| path_in(p, &me));
            v
        });
        let got = file.as_ref().map_err(|e| e.clone()).and_then(|v| import_into(&self.prefs, v, &|p| Path::new(p).is_file()));
        match got {
            Ok((p, what)) => {
                self.backup.brought = file.map(|v| file_channels(&v)).unwrap_or_default();
                self.backup.waiting = Some((Box::new(p), what));
                self.backup.said = None;
            }
            Err(e) => {
                self.backup.waiting = None;
                self.backup.said = Some((e, true));
            }
        }
    }

    fn backup_apply(&mut self) {
        let Some((mut p, _)) = self.backup.waiting.take() else { return };
        // What changed here since the file was read stays: a file never switches Air-gapped off or the look on.
        let now = &self.prefs;
        // Neither does it give back a login or a superpower that was switched off since.
        (p.logins, p.layouts) = (now.logins.clone(), now.layouts.clone());
        p.airgapped |= now.airgapped;
        p.airgapped_auto = now.airgapped && now.airgapped_auto;
        p.update_check &= now.update_check;
        (p.update_tried, p.update_fails, p.update_last) = (now.update_tried, now.update_fails, now.update_last);
        (p.update_latest, p.update_skip, p.update_notes) = (now.update_latest.clone(), now.update_skip.clone(), now.update_notes.clone());
        p.update_ready = now.update_ready.clone();
        // The channels as they are here now (one changed or removed since the file was read stays so), with the
        // file's new ones added again.
        p.channels = merge_channels(&now.channels, &std::mem::take(&mut self.backup.brought), id_seed()).0;
        untrust(&mut p.channels, &now.channels, &now.authorities, &p.authorities);
        // A Grafana login kept here stays kept for the same server and login; one whose server went or changed
        // leaves the keychain.
        let mut gone = vec![];
        for (c, here) in now.grafana.iter().filter(|x| x.1.keep) {
            match p.grafana.get_mut(c).filter(|n| n.binding() == here.binding()) {
                Some(n) => n.keep = true,
                None => gone.push(c.clone()),
            }
        }
        for (c, n) in p.grafana.iter_mut() {
            n.keep &= now.grafana.get(c).is_some_and(|here| here.keep);
        }
        let other = namespaces_changed(&now.ctx_namespaces, &p.ctx_namespaces);
        self.prefs = *p;
        // The Namespaces boxes show the file's lists, not what stood in them before: a box left with its old text
        // would write that over the file's list the next time it's clicked in.
        self.ns_edit.clear();
        // A cluster whose namespaces changed is read again by the new list, and asked again what may be read.
        for c in other {
            self.forget_cluster_data(&c);
        }
        // What was being typed in Settings > AI gives way to the file's.
        self.ai.urls_draft.clear();
        self.ai.url_draft = None;
        self.ai.cmd_draft = None;
        for c in gone {
            if self.screenshot.is_none() {
                grafana::unkeep(&c);
            }
            self.grafana_drop_login(&c);
        }
        crate::theme::install_font(&self.egui_ctx, &self.prefs.font);
        self.apply_theme();
        self.save();
        self.load_contexts();
        self.backup.said = Some(("Done. Kubedog uses the file's settings now; start it again to be sure everything follows.".into(), false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_clusters_got_other_namespaces() {
        let m = |l: &[(&str, &[&str])]| -> HashMap<String, Vec<String>> { l.iter().map(|(c, n)| (c.to_string(), n.iter().map(|x| x.to_string()).collect())).collect() };
        let here = m(&[("shop", &["web"]), ("old", &["a"]), ("same", &["x", "y"])]);
        let file = m(&[("shop", &["web", "team-*"]), ("new", &["b"]), ("same", &["x", "y"])]);
        // Changed, gone and new; the one that's the same is left alone.
        assert_eq!(namespaces_changed(&here, &file), ["new", "old", "shop"]);
        assert!(namespaces_changed(&here, &here).is_empty());
    }

    #[test]
    fn the_namespaces_of_clusters_travel_in_the_file() {
        let mut p = Prefs::default();
        p.ctx_namespaces.insert("shop".into(), vec!["web".into(), "team-*".into()]);
        let file = export_json(&p);
        assert_eq!(file["settings"]["ctx_namespaces"]["shop"], serde_json::json!(["web", "team-*"]));
        // Read in on a computer that has none listed, and on one that lists others: the file's are taken.
        let mut here = Prefs::default();
        assert_eq!(import_into(&here, &file, &|_| true).unwrap().0.ctx_namespaces["shop"], ["web", "team-*"]);
        here.ctx_namespaces.insert("shop".into(), vec!["db".into()]);
        assert_eq!(import_into(&here, &file, &|_| true).unwrap().0.ctx_namespaces["shop"], ["web", "team-*"]);
    }

    #[test]
    fn helper_permissions_are_local() {
        let mut p=Prefs::default();
        p.netlab.enabled=true;
        p.netlab.on.push("shop".into());
        let mut file=export_json(&p);
        assert!(file["settings"].get("netlab").is_none());
        file["settings"]["netlab"]=p.netlab.json();
        let (after,_)=import_into(&Prefs::default(),&file,&|_|false).unwrap();
        assert!(!after.netlab.enabled && after.netlab.on.is_empty());
    }
    #[test]
    fn out_and_in_again() {
        let mut p = Prefs::default();
        p.theme = "sand".into();
        p.text_size = 18;
        p.ctx_namespaces.insert("shop".into(), vec!["web".into(), "team-*".into()]);
        p.ctx_alias.insert("shop".into(), "Shop".into());
        p.powers.insert("shell".into(), "off".into());
        p.kubectl_path = "/opt/tools/kubectl".into();
        p.protect_at_start = vec!["shop".into()];
        p.ai.on = true;
        p.kubeconfigs = vec![KubeFile { path: "/files/one".into(), enabled: true, managed: false }, KubeFile { path: "/own/pasted".into(), enabled: true, managed: true }];
        let file = export_json(&p);
        let text = file.to_string();
        // Nothing of this computer, and no pasted kubeconfig.
        assert!(!text.contains("/opt/tools/kubectl") && !text.contains("/own/pasted") && file["settings"]["protect_at_start"] == serde_json::json!(["shop"]) && file["settings"]["session"].is_null());
        assert_eq!(file["kubeconfig_files"], serde_json::json!([{"path": "/files/one", "enabled": true}]));

        // On another computer: its own things stay, the rest follows the file.
        let mut here = Prefs::default();
        here.kubectl_path = "/usr/bin/kubectl".into();
        here.kubeconfigs = vec![KubeFile { path: "/here/config".into(), enabled: true, managed: false }];
        let (got, said) = import_into(&here, &file, &|f| f == "/files/one").unwrap();
        assert_eq!((got.theme.as_str(), got.text_size), ("sand", 18));
        assert_eq!(got.ctx_namespaces["shop"], ["web", "team-*"]);
        assert_eq!(got.ctx_alias["shop"], "Shop");
        assert_eq!(got.powers["shell"], "off");
        assert_eq!(got.kubectl_path, "/usr/bin/kubectl");
        // A file takes no protection away and doesn't switch AI on.
        assert!(!got.ai.on);
        // Protection: a file adds to it ("shop" from the file) and never takes away what's protected here.
        assert_eq!(got.protect_at_start, ["shop"]);
        let mut guarded = here.clone();
        guarded.protect_at_start = vec!["prod".into()];
        guarded.protect_all = true;
        let (g, _) = import_into(&guarded, &file, &|_| false).unwrap();
        assert!(g.protect_all);
        assert_eq!(g.protect_at_start, ["prod", "shop"]);
        let mut none = file.clone();
        none["settings"]["protect_at_start"] = serde_json::json!([]);
        none["settings"]["protect_all"] = false.into();
        let (g, _) = import_into(&guarded, &none, &|_| false).unwrap();
        assert!(g.protect_all && g.protect_at_start == ["prod"]);
        assert_eq!(got.kubeconfigs.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["/here/config", "/files/one"]);
        assert!(said.contains("1 clusters") && said.contains("1 kubeconfig files to add"), "{said}");

        // A file that isn't there is left out, and said; the same file twice adds nothing twice.
        let (got, said) = import_into(&got, &file, &|_| false).unwrap();
        assert_eq!(got.kubeconfigs.len(), 2);
        assert!(!said.contains("left out"), "{said}");
        let (got, said) = import_into(&here, &file, &|_| false).unwrap();
        assert!(got.kubeconfigs.len() == 1 && said.contains("1 kubeconfig files that aren't on this computer"), "{said}");

        // The look for a new version isn't switched on by a file either; switching it off is taken over.
        here.update_check = false;
        assert!(!import_into(&here, &file, &|_| false).unwrap().0.update_check);
        here.update_check = true;
        let mut off = file.clone();
        off["settings"]["update_check"] = false.into();
        assert!(!import_into(&here, &off, &|_| false).unwrap().0.update_check);
        assert!(import_into(&here, &file, &|_| false).unwrap().0.update_check);

        // How far back logs go: an old file's "10m" becomes the last 100 lines, as here; any other old choice and
        // a "10m" chosen since then (written with "log_since2") are kept.
        let mut here = Prefs::default();
        here.log_since = "1h".into();
        let mut old = file.clone();
        old["settings"]["log_since"] = "10m".into();
        old["settings"].as_object_mut().unwrap().remove("log_since2");
        assert_eq!(import_into(&here, &old, &|_| false).unwrap().0.log_since, "100 lines");
        old["settings"]["log_since"] = "3h".into();
        assert_eq!(import_into(&here, &old, &|_| false).unwrap().0.log_since, "3h");
        let mut chosen = Prefs::default();
        chosen.log_since = "10m".into();
        assert_eq!(import_into(&here, &export_json(&chosen), &|_| false).unwrap().0.log_since, "10m");
        // Air-gapped: a file can switch it on, never off.
        assert!(!import_into(&here, &file, &|_| false).unwrap().0.airgapped);
        let mut gap = file.clone();
        gap["settings"]["airgapped"] = true.into();
        gap["settings"]["airgapped_auto"] = true.into();
        let got = import_into(&here, &gap, &|_| false).unwrap().0;
        assert!(got.airgapped && !got.airgapped_auto);
        // A Grafana login kept in the keychain: the file says nothing of it, and reading one never claims it.
        let mut graf = Prefs::default();
        graf.grafana.insert("shop".into(), grafana::Conf { url: "https://g.example".into(), user: "me".into(), keep: true, ..Default::default() });
        let out = export_json(&graf);
        assert_eq!(out["settings"]["grafana"]["shop"]["keep"], false);
        assert!(!import_into(&Prefs::default(), &out, &|_| false).unwrap().0.grafana["shop"].keep);
        // Read in where that login is kept: it stays kept; with another address it doesn't.
        assert!(import_into(&graf, &out, &|_| false).unwrap().0.grafana["shop"].keep);
        let mut moved = out.clone();
        moved["settings"]["grafana"]["shop"]["url"] = "https://other.example".into();
        assert!(!import_into(&graf, &moved, &|_| false).unwrap().0.grafana["shop"].keep);
        // Switched on by Kubedog itself, it stays with the computer it happened on.
        let mut auto = Prefs::default();
        (auto.airgapped, auto.airgapped_auto) = (true, true);
        assert_eq!(export_json(&auto)["settings"]["airgapped"], false);
        assert!(!import_into(&Prefs::default(), &export_json(&auto), &|_| false).unwrap().0.airgapped);
        auto.airgapped_auto = false;
        assert!(import_into(&Prefs::default(), &export_json(&auto), &|_| false).unwrap().0.airgapped);
        here.airgapped = true;
        here.airgapped_auto = true;
        let got = import_into(&here, &file, &|_| false).unwrap().0;
        assert!(got.airgapped && got.airgapped_auto);
        // Where AI is on already, the file's AI settings are taken as they are.
        here.ai.on = true;
        assert!(import_into(&here, &file, &|_| false).unwrap().0.ai.on);
        // Channels go without who gets them (mail addresses, phone numbers); a secret was never in them.
        let mut ch = Prefs::default();
        let mut extra = std::collections::BTreeMap::new();
        for (k, v) in [(report::X_TO, "ops@example.com"), (report::X_FROM, "kubedog@example.com"), (report::X_USER, "me@example.com"), (report::X_RECIPIENTS, "+15550100"), (report::X_NUMBER, "+15550101"), (report::X_CHAT, "-100123"), (report::X_PORT, "587")] {
            extra.insert(k.to_string(), v.to_string());
        }
        ch.channels = vec![report::Channel { id: "c1".into(), kind: report::ChannelKind::Email, name: "ops".into(), host: "mail.example.com".into(), extra, ..Default::default() }];
        let out = export_json(&ch).to_string();
        for x in ["ops@example.com", "kubedog@example.com", "me@example.com", "+15550100", "+15550101", "-100123"] {
            assert!(!out.contains(x), "{x}");
        }
        assert!(out.contains("mail.example.com") && out.contains("587"));
        // Not ours.
        assert!(import_into(&here, &serde_json::json!({"theme": "dark"}), &|_| true).is_err());
        assert!(import_into(&here, &serde_json::json!({"kubedog_settings": 1}), &|_| true).is_err());
    }

    fn channel(id: &str, kind: report::ChannelKind, name: &str, host: &str, extra: &[(&str, &str)]) -> report::Channel {
        report::Channel { id: id.into(), kind, name: name.into(), host: host.into(), extra: extra.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), ..Default::default() }
    }

    #[test]
    fn channels_leave_without_secrets_or_people() {
        use report::ChannelKind::*;
        let mut p = Prefs::default();
        p.report_names.insert("shop-admin@192.0.2.10:6443".into(), "shop-prod".into());
        p.channels = vec![
            // A host typed as a whole address, with a login and a path that is the secret.
            channel("c1", Slack, "#ops-alerts", "https://me:pw@hooks.slack.com/services/T000/B000/XXXXSECRET?x=1", &[]),
            // Named by its mail address, with everyone who gets it and a login.
            channel("c2", Email, "ops@example.com", "mail.example.com:587", &[(report::X_PORT, "587"), (report::X_TLS, "starttls"), (report::X_FROM, "kubedog@example.com"), (report::X_TO, "ops@example.com,dev@example.com"), (report::X_USER, "me@example.com")]),
            // Named by a phone number; numbers of the bridge and who gets it.
            channel("c3", Signal, "+1 555 0100", "127.0.0.1:8080", &[(report::X_NUMBER, "+15550101"), (report::X_RECIPIENTS, "+15550102,+15550103")]),
            channel("c4", Telegram, "On call", "api.telegram.org", &[(report::X_CHAT, "-100123456")]),
            channel("c5", WhatsApp, "Night shift", "graph.facebook.com", &[(report::X_PHONE_ID, "106540352242922"), (report::X_TEMPLATE, "kubedog_problem"), (report::X_LANG, "en_US"), (report::X_TO, "+15550104")]),
            // A key the export doesn't know (added later) stays home; a header's name goes, its token never was here.
            channel("c6", Webhook, "Own", "hooks.example.com/in/abc", &[(report::X_HEADER, "Authorization"), ("token", "s3cr3t-t0ken")]),
        ];
        let file = export_json(&p);
        let out = file.to_string();
        for x in ["me:pw", "/services/", "XXXXSECRET", "?x=1", "https://", "ops@example.com", "dev@example.com", "kubedog@example.com", "me@example.com", "+1 555 0100", "+15550101", "+15550102", "+15550103", "+15550104", "-100123456", "/in/abc", "s3cr3t-t0ken", "\"token\"", "password"] {
            assert!(!out.contains(x), "{x} in {out}");
        }
        let got: Vec<report::Channel> = file["settings"]["channels"].as_array().unwrap().iter().filter_map(report::Channel::from_json).collect();
        assert_eq!(got.iter().map(|c| c.host.as_str()).collect::<Vec<_>>(), ["hooks.slack.com", "mail.example.com:587", "127.0.0.1:8080", "api.telegram.org", "graph.facebook.com", "hooks.example.com"]);
        assert_eq!(got.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["#ops-alerts", "Email", "Signal", "On call", "Night shift", "Own"]);
        // What isn't about people goes along.
        assert_eq!(got[1].extra.keys().map(String::as_str).collect::<Vec<_>>(), [report::X_PORT, report::X_TLS]);
        assert_eq!(got[4].extra.len(), 3);
        assert_eq!(got[5].extra.keys().map(String::as_str).collect::<Vec<_>>(), [report::X_HEADER]);
        // The short names for reports travel.
        assert_eq!(file["settings"]["report_names"]["shop-admin@192.0.2.10:6443"], "shop-prod");
        assert_eq!(import_into(&Prefs::default(), &file, &|_| false).unwrap().0.report_names["shop-admin@192.0.2.10:6443"], "shop-prod");
    }

    #[test]
    fn channels_come_in_needing_their_address() {
        use report::ChannelKind::*;
        // This computer: a Slack channel with its secret in the keychain under report-c1@hooks.slack.com, and an Email
        // channel with who gets it.
        let mut here = Prefs::default();
        here.channels = vec![
            channel("c1", Slack, "#ops-alerts", "hooks.slack.com", &[]),
            channel("c2", Email, "Ops mail", "mail.example.com", &[(report::X_PORT, "587"), (report::X_TO, "ops@example.com")]),
        ];
        // Out and in again on the same computer: nothing new, nothing changed (the file lacks who gets the mail).
        let (got, said) = import_into(&here, &export_json(&here), &|_| false).unwrap();
        assert_eq!(got.channels, here.channels);
        assert!(!said.contains("channel"), "{said}");

        // A file that uses c1's id for another channel, with its own clusters and its own Signal recipients, and
        // one that is new here.
        let mut other = Prefs::default();
        let mut taken = channel("c1", Slack, "#ops-alerts", "hooks.slack.com", &[]);
        taken.ctxs = vec!["shop-test".into()];
        let mut signal = channel("c9", Signal, "On call", "127.0.0.1:8080", &[]);
        signal.on = true;
        other.channels = vec![taken.clone(), signal.clone()];
        let mut file = export_json(&other);
        // Made by hand: who gets it, put in the file anyway.
        file["settings"]["channels"][1]["extra"] = serde_json::json!({"recipients": "+15550102", "number": "+15550101"});
        let (got, said) = import_into(&here, &file, &|_| false).unwrap();
        // This computer's own stay exactly as they were.
        assert_eq!(&got.channels[..2], &here.channels[..]);
        assert_eq!(got.channels.len(), 4);
        let new = &got.channels[2..];
        // New ids, so no secret of this computer belongs to them: each needs its address again.
        let ids: Vec<&str> = got.channels.iter().map(|c| c.id.as_str()).collect();
        for c in new {
            assert!(!["c1", "c2", "c9"].contains(&c.id.as_str()) && ids.iter().filter(|i| **i == c.id).count() == 1, "{}", c.id);
            assert_ne!(report::secret_name(&c.id, &c.host), report::secret_name("c1", "hooks.slack.com"));
        }
        assert_eq!(new[0].ctxs, ["shop-test"]);
        assert_eq!(new[1].kind, Signal);
        // Who gets the messages never comes from a file.
        assert!(new[1].extra.is_empty());
        assert!(said.contains("2 channels for the Ai Agent to add, which need their address again"), "{said}");
        // The same file twice adds nothing twice.
        let (again, said) = import_into(&got, &file, &|_| false).unwrap();
        assert_eq!(again.channels, got.channels);
        assert!(!said.contains("channel"), "{said}");
    }

    #[test]
    fn older_files_without_channels() {
        let mut here = Prefs::default();
        here.channels = vec![channel("c1", report::ChannelKind::Slack, "#ops-alerts", "hooks.slack.com", &[])];
        here.report_names.insert("shop".into(), "shop-prod".into());
        // A file of an older Kubedog: no channels, no short names.
        let mut file = export_json(&Prefs::default());
        let s = file["settings"].as_object_mut().unwrap();
        s.remove("channels");
        s.remove("report_names");
        let (got, said) = import_into(&here, &file, &|_| false).unwrap();
        assert_eq!(got.channels, here.channels);
        assert_eq!(got.report_names["shop"], "shop-prod");
        assert!(!said.contains("channel"), "{said}");
        // Into a computer without any: none.
        assert!(import_into(&Prefs::default(), &file, &|_| false).unwrap().0.channels.is_empty());
        // Channels that aren't a list, or entries that aren't channels, bring nothing.
        file["settings"]["channels"] = serde_json::json!({"c1": 1});
        assert_eq!(import_into(&here, &file, &|_| false).unwrap().0.channels, here.channels);
        file["settings"]["channels"] = serde_json::json!([{"kind": "slack"}, {"id": "x", "kind": "pager"}, 3]);
        assert_eq!(import_into(&here, &file, &|_| false).unwrap().0.channels, here.channels);
    }

    #[test]
    fn new_ids_dont_collide() {
        use report::ChannelKind::*;
        let here = vec![channel("c10", Slack, "a", "hooks.slack.com", &[])];
        let brought = vec![channel("x", Discord, "b", "discord.com", &[]), channel("y", Teams, "c", "example.com", &[]), channel("z", Teams, "c", "example.com", &[])];
        // The seed would give c10 first: it's taken, so the next. Two that look the same in the file are two.
        let (all, n) = merge_channels(&here, &brought, 0x10);
        assert_eq!(n, 3);
        assert_eq!(all.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["c10", "c11", "c12", "c13"]);
        // Read in again: each stands for one already here, so nothing more.
        assert_eq!(merge_channels(&all, &brought, 0x20), (all.clone(), 0));
        // Two mail channels to one server for different people: alike in the file, both arrive, once.
        let mut p = Prefs::default();
        p.channels = vec![channel("m1", Email, "a@example.com", "mail.example.com", &[(report::X_TO, "a@example.com")]), channel("m2", Email, "b@example.com", "mail.example.com", &[(report::X_TO, "b@example.com")])];
        let file = export_json(&p);
        let (got, said) = import_into(&Prefs::default(), &file, &|_| false).unwrap();
        assert_eq!(got.channels.len(), 2);
        assert!(said.contains("2 channels for the Ai Agent"), "{said}");
        assert_eq!(import_into(&got, &file, &|_| false).unwrap().0.channels, got.channels);
        // On the computer they came from: they are these two.
        assert_eq!(import_into(&p, &file, &|_| false).unwrap().0.channels, p.channels);
        assert_eq!(bare_host(" HTTPS://u:p@Chat.Example.com:8443/hooks/x#y "), "Chat.Example.com:8443");
        assert_eq!(bare_host("mail.example.com"), "mail.example.com");
        assert!(about_a_person("ops@example.com") && about_a_person("+1 (555) 010-0100") && !about_a_person("#ops-alerts") && !about_a_person("Team 2024"));
    }

    #[test]
    fn a_phone_number_next_to_words_stays_here() {
        for n in ["On call +15555550100", "Pager (+1 555 0100)", "+1 (555) 010-0100", "call 555-0100-99 now"] {
            assert!(about_a_person(n), "{n}");
        }
        for n in ["#ops-alerts", "Team 2024", "web-1 alerts", "ops v12345"] {
            assert!(!about_a_person(n), "{n}");
        }
        let mut p = Prefs::default();
        p.channels = vec![channel("s1", report::ChannelKind::Signal, "On call +15555550100", "127.0.0.1", &[])];
        let out = export_json(&p).to_string();
        assert!(!out.contains("5555550100"), "{out}");
    }

    #[test]
    fn a_file_with_other_authorities_untrusts_channels_here() {
        let mut here = Prefs::default();
        here.authorities = "-----BEGIN CERTIFICATE-----\nOURS\n-----END CERTIFICATE-----".into();
        here.channels = vec![channel("m1", report::ChannelKind::Mattermost, "Platform", "chat.example.com", &[(report::X_SHARED_CA, "yes")]), channel("w1", report::ChannelKind::Webhook, "Hook", "hook.example.com", &[])];
        // The same authorities: nothing changes.
        let file = export_json(&here);
        let (got, said) = import_into(&here, &file, &|_| false).unwrap();
        assert_eq!(got.channels, here.channels);
        assert!(!said.contains("authorities"), "{said}");
        // Other ones: the channel here that trusted the shared ones uses this computer's own, and it's said.
        let mut other = here.clone();
        other.authorities = "-----BEGIN CERTIFICATE-----\nTHEIRS\n-----END CERTIFICATE-----".into();
        let file = export_json(&other);
        let (got, said) = import_into(&here, &file, &|_| false).unwrap();
        assert_eq!(got.authorities, other.authorities);
        assert!(got.channels.iter().all(|c| !c.extra.contains_key(report::X_SHARED_CA)), "{:?}", got.channels);
        assert!(said.contains("1 channel of this computer's") && said.contains("this computer's own"), "{said}");
        let mut chans = got.channels.clone();
        chans[0].extra.insert(report::X_SHARED_CA.into(), "yes".into());
        assert_eq!(untrust(&mut chans, &here.channels, &here.authorities, &other.authorities), 1);
        // One brought by the file isn't one of this computer's: left as the file has it.
        let mut brought = vec![channel("x", report::ChannelKind::Mattermost, "Theirs", "chat.example.org", &[(report::X_SHARED_CA, "yes")])];
        assert_eq!(untrust(&mut brought, &here.channels, &here.authorities, &other.authorities), 0);
    }

    #[test]
    fn not_a_file_of_ours() {
        let here = Prefs::default();
        assert!(import_into(&here, &serde_json::json!({"kubedog_settings": 1}), &|_| true).is_err());
    }

    #[test]
    fn a_file_read_earlier_gives_no_access_back() {
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        a.active = vec!["c".into()];
        a.select_layout();
        a.prefs.logins = vec!["idb|c|shop|StatefulSet|db|1".into()];
        a.backup.waiting = Some((Box::new(a.prefs.clone()), String::new()));
        a.prefs.logins.clear();
        a.switches_mut().insert("indentiadb".into(), "off".into());
        a.backup_apply();
        assert!(a.prefs.logins.is_empty() && a.power_off("indentiadb"));
    }

    #[test]
    fn paths_travel_without_the_person() {
        let win = Me { home: Some(r"C:\Users\dev1".into()), user: Some("dev1".into()), windows: true };
        let other = Me { home: Some(r"C:\Users\ops2".into()), user: Some("ops2".into()), windows: true };
        let out = path_out(r"c:\users\DEV1\.kube\shop.yaml", &win);
        assert_eq!(out, r"%USERPROFILE%\.kube\shop.yaml");
        assert_eq!(path_in(&out, &other), r"C:\Users\ops2\.kube\shop.yaml");
        let out = path_out(r"D:\data\dev1\kube\web.yaml", &win);
        assert_eq!(out, r"D:\data\%USERNAME%\kube\web.yaml");
        assert_eq!(path_in(&out, &other), r"D:\data\ops2\kube\web.yaml");
        // Only the whole name, but in any text: contexts' names, logins, addresses.
        assert_eq!(path_out(r"D:\dev10\a.yaml", &win), r"D:\dev10\a.yaml");
        assert_eq!(path_out(r"C:\Users\dev10\a", &win), r"C:\Users\dev10\a");
        assert_eq!(path_out("shop/api-example-com:6443/DEV1", &win), "shop/api-example-com:6443/%USERNAME%");
        assert_eq!(path_out("dev1@example.com", &win), "%USERNAME%@example.com");
        assert_eq!(path_out(r"CORP\Dev1", &win), r"CORP\%USERNAME%");
        assert_eq!(path_out("u-abcde/c-abcde:dev1", &win), "u-abcde/c-abcde:%USERNAME%");
        assert_eq!(path_out("dev1", &win), "%USERNAME%");
        assert_eq!(path_out("dev1-test.shop", &win), "dev1-test.shop");
        assert_eq!(path_in("shop/api-example-com:6443/%USERNAME%", &other), "shop/api-example-com:6443/ops2");
        assert_eq!(path_out(r"--kubeconfig=C:\Users\dev1\k.yaml", &win), r"--kubeconfig=%USERPROFILE%\k.yaml");
        let mac = Me { home: Some("/Users/dev1".into()), user: Some("dev1".into()), windows: false };
        let lin = Me { home: Some("/home/ops2".into()), user: Some("ops2".into()), windows: false };
        assert_eq!(path_out("/Users/dev1/.kube/config", &mac), "~/.kube/config");
        assert_eq!(path_in("~/.kube/config", &lin), "/home/ops2/.kube/config");
        assert_eq!(path_out("/opt/dev1/k.yaml", &mac), "/opt/$USER/k.yaml");
        assert_eq!(path_in("/opt/$USER/k.yaml", &lin), "/opt/ops2/k.yaml");
        // A whole settings file: every path in it, nothing else.
        let mut v = serde_json::json!({"kubeconfig_files": [{"path": r"C:\Users\dev1\a.yaml"}], "settings": {"ctx_alias": {"shop/api:6443/dev1": "shop"}, "protect_at_start": ["shop/api:6443/dev1"], "terminal": r"C:\Users\dev1\wt.exe"}});
        paths(&mut v, &|p| path_out(p, &win));
        assert_eq!(v["kubeconfig_files"][0]["path"], r"%USERPROFILE%\a.yaml");
        assert_eq!(v["settings"]["terminal"], r"%USERPROFILE%\wt.exe");
        assert_eq!(v["settings"]["ctx_alias"]["shop/api:6443/%USERNAME%"], "shop");
        assert_eq!(v["settings"]["protect_at_start"][0], "shop/api:6443/%USERNAME%");
        assert!(!v.to_string().to_lowercase().contains("dev1"));
        paths(&mut v, &|p| path_in(p, &other));
        assert_eq!(v["settings"]["ctx_alias"]["shop/api:6443/ops2"], "shop");
    }
}
