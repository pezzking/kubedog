//! Settings > Clusters > Clusters on AWS and Google Cloud: sign in, see your clusters by name, tick the ones you
//! want. Kubedog writes them into a kubeconfig file of its own, where it is itself kubectl's login helper
//! (`kubedog --cluster-token`, see `cloudauth.rs`). Logins stay in the system's keychain. Nothing here runs in a
//! picture or the demo, through WSL, or while Air-gapped is on.

use super::*;
use crate::cloudauth::{self, Device, Entry, Found, Way};
use std::sync::{Arc, Mutex};

/// A login, by what it's called: never what it holds. This is what's handed to a thread.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Login {
    Profile(String),
    /// Keys typed in, kept in the keychain under this id.
    Keys(String),
    Sso { login: String, account: String, role: String },
    GoogleSaved,
    GoogleKey(String),
}

/// A profile of this computer as it's shown: its name and what can be done with it. No keys.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ProfileRow {
    pub name: String,
    pub region: String,
    pub kind: ProfileKind,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum ProfileKind {
    Usable(&'static str),
    Browser { start_url: String, sso_region: String, account: String, role: String },
    No(String),
}

pub(super) fn profile_rows(all: &[cloudauth::Profile]) -> Vec<ProfileRow> {
    all.iter()
        .map(|p| ProfileRow {
            name: p.name.clone(),
            region: p.region.clone(),
            kind: match &p.how {
                cloudauth::How::Keys(_) => ProfileKind::Usable("keys"),
                cloudauth::How::WebIdentity { .. } => ProfileKind::Usable("web identity"),
                cloudauth::How::Role { .. } => ProfileKind::Usable("a role"),
                cloudauth::How::Sso { start_url, sso_region, account, role } => ProfileKind::Browser { start_url: start_url.clone(), sso_region: sso_region.clone(), account: account.clone(), role: role.clone() },
                cloudauth::How::No(why) => ProfileKind::No(why.clone()),
                cloudauth::How::Empty => ProfileKind::No("it's empty".into()),
            },
        })
        .collect()
}

/// What a thread found, handed over to the page.
pub(super) enum Event {
    Profiles(Vec<ProfileRow>),
    Device(Result<Device, String>),
    /// Signed in: the keychain id of the sign-in and the accounts it may use. Ok(None): not yet.
    Signed(Result<Option<(String, Vec<(String, String)>)>, String>),
    Roles(Result<Vec<String>, String>),
    AwsList(Vec<(String, Result<Vec<String>, String>)>),
    GoogleReady(Result<(Login, String, Vec<(String, String)>), String>),
    GoogleList(Result<Vec<Found>, String>),
    Added(Result<Vec<Entry>, String>),
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub(super) enum Which {
    #[default]
    Aws,
    Google,
}

#[derive(Clone, Copy, PartialEq, Default)]
pub(super) enum AwsHow {
    #[default]
    Profile,
    Browser,
    Keys,
}

#[derive(Default)]
pub(super) struct Cloud {
    inbox: Arc<Mutex<Vec<Event>>>,
    pub open: Option<Which>,
    busy: Option<&'static str>,
    error: Option<String>,
    how: AwsHow,
    profiles: Option<Vec<ProfileRow>>,
    profile: String,
    start_url: String,
    sso_region: String,
    device: Option<Device>,
    poll_at: Option<Instant>,
    sso_login: Option<String>,
    accounts: Vec<(String, String)>,
    account: String,
    roles: Vec<String>,
    role: String,
    key_id: String,
    key_secret: String,
    regions: String,
    aws_found: Vec<(String, Result<Vec<String>, String>)>,
    /// The login the clusters shown were listed with.
    listed_with: Option<Login>,
    key_path: String,
    google: Option<Login>,
    projects: Vec<(String, String)>,
    project: String,
    google_found: Option<Vec<Found>>,
    /// "place/name" of what's ticked.
    picks: HashSet<String>,
    /// Logins put in the keychain while this card was open: those no cluster ends up using are taken out again.
    made: Vec<String>,
}

/// The regions typed, as AWS writes them; what isn't one is named.
pub(super) fn regions_typed(text: &str) -> Result<Vec<String>, String> {
    let all: Vec<String> = text.split(|c: char| c == ',' || c.is_whitespace()).filter(|r| !r.is_empty()).map(|r| r.to_lowercase()).collect();
    if all.is_empty() {
        return Err("Type at least one region, like eu-west-1.".into());
    }
    if all.len() > 12 {
        return Err("At most 12 regions at a time.".into());
    }
    if all.iter().any(|r|cloudauth::china_region(r)) && all.iter().any(|r|!cloudauth::china_region(r)){
        return Err("Use a separate AWS China profile or keys and select only China regions.".into());
    }
    match all.iter().find(|r| !cloudauth::region_ok(r)) {
        Some(bad) => Err(format!("{} isn't a region as AWS writes them (like eu-west-1).", truncate(bad, 30))),
        None => Ok(all),
    }
}

/// How a cluster's login is said in the list.
pub(super) fn way_said(w: &Way) -> String {
    match w {
        Way::AwsProfile { profile, region, .. } => format!("AWS, {region}, profile {profile}"),
        Way::AwsKeys { region, .. } => format!("AWS, {region}, typed keys"),
        Way::AwsSso { account, role, region, .. } => format!("AWS, {region}, browser sign-in as {role} in {account}"),
        Way::GoogleSaved => "Google Cloud, gcloud's saved login".into(),
        Way::GoogleKey { .. } => "Google Cloud, a service account's key".into(),
    }
}

fn way_for(login: &Login, region: &str, cluster: &str) -> Option<Way> {
    Some(match login {
        Login::Profile(p) => Way::AwsProfile { profile: p.clone(), region: region.into(), cluster: cluster.into() },
        Login::Keys(l) => Way::AwsKeys { login: l.clone(), region: region.into(), cluster: cluster.into() },
        Login::Sso { login, account, role } => Way::AwsSso { login: login.clone(), account: account.clone(), role: role.clone(), region: region.into(), cluster: cluster.into() },
        Login::GoogleSaved => Way::GoogleSaved,
        Login::GoogleKey(l) => Way::GoogleKey { login: l.clone() },
    })
}

/// A short word for a login in a cluster's name, so the same cluster through two logins gets two names.
fn group_of(login: &Login) -> String {
    match login {
        Login::Profile(p) => p.clone(),
        Login::Keys(_) => "keys".into(),
        Login::Sso { account, role, .. } => format!("{account}-{role}"),
        Login::GoogleSaved | Login::GoogleKey(_) => String::new(),
    }
}

fn with_world<R>(f: impl FnOnce(&cloudauth::World) -> Result<R, String>) -> Result<R, String> {
    let home = kube::home().ok_or("No home folder was found.")?;
    f(&cloudauth::World { ask: &cloudauth::ask, kept: &cloudauth::kept, keep: &cloudauth::keep, home, now: cloudauth::now() })
}

fn aws_keys(login: &Login, region: &str) -> Result<cloudauth::Keys, String> {
    with_world(|w| match login {
        Login::Profile(p) => cloudauth::profile_keys(w, p, region, 0),
        Login::Keys(l) => cloudauth::typed_keys(w, l),
        Login::Sso { login, account, role } => cloudauth::sso_way_keys(w, login, account, role, region),
        _ => Err("That isn't an AWS login.".into()),
    })
}

fn kept_sso(login: &str) -> Result<cloudauth::Sso, String> {
    let text = cloudauth::kept(&cloudauth::login_name(login))?.ok_or("The sign-in with AWS isn't in the keychain. Sign in again.")?;
    let s = serde_json::from_str::<Value>(&text).ok().as_ref().and_then(cloudauth::Sso::from_json).ok_or("The sign-in with AWS can't be read. Sign in again.")?;
    let fresh = cloudauth::sso_fresh(&cloudauth::ask, &s, cloudauth::now())?;
    if fresh != s {
        let _ = cloudauth::keep(&cloudauth::login_name(login), &fresh.json().to_string());
    }
    Ok(fresh)
}

/// The file of Kubedog's own that holds the cloud clusters.
fn cloud_file() -> Option<std::path::PathBuf> {
    Some(kube::data_dir()?.join("kubeconfigs").join("kubedog-clouds.json"))
}

impl KubedogApp {
    /// Why cloud clusters can't be added here and now, if so.
    pub(super) fn offer_cloud(&mut self, provider:Which){
        if self.cloud_closed().is_none() && self.screenshot.is_none() && self.cloud.busy.is_none(){
            self.cloud_tidy();
            self.cloud.open=Some(provider);
            self.cloud.error=None;
            self.cloud.picks.clear();
        }
    }

    pub(super) fn cloud_closed(&self) -> Option<&'static str> {
        if self.demo {
            Some("Not in the demo.")
        } else if self.prefs.airgapped {
            Some("Not offered while Air-gapped is on: signing in means asking AWS or Google over the internet.")
        } else if self.kubectl.wsl.is_some() {
            Some("Not offered yet while Kubedog works through a Linux in WSL: kubectl there can't start Kubedog for a token.")
        } else {
            None
        }
    }

    fn cloud_do(&mut self, what: &'static str, f: impl FnOnce() -> Event + Send + 'static) {
        if self.screenshot.is_some() || self.cloud_closed().is_some() || self.cloud.busy.is_some() {
            return;
        }
        self.cloud.busy = Some(what);
        self.cloud.error = None;
        let inbox = self.cloud.inbox.clone();
        self.spawn(move |_| {
            let e = f();
            if let Ok(mut i) = inbox.lock() {
                i.push(e);
            }
            Msg::Text { key: "cloud".into(), result: Ok(String::new()) }
        });
    }

    /// Writes the kubeconfig file for the cloud clusters, with where Kubedog is now (it moves when it's updated),
    /// and keeps it on the list of files. Without clusters the file goes.
    pub(super) fn cloud_write(&mut self) {
        if self.screenshot.is_some() || self.demo {
            return;
        }
        let Some(path) = cloud_file() else { return };
        let shown = path.to_string_lossy().to_string();
        if self.prefs.cloud.is_empty() {
            if self.prefs.kubeconfigs.iter().any(|k| k.path == shown) {
                self.prefs.kubeconfigs.retain(|k| k.path != shown);
                let _ = std::fs::remove_file(&path);
            }
            return;
        }
        let Ok(program) = std::env::current_exe() else { return };
        let text = cloudauth::kubeconfig(&self.prefs.cloud, &program.to_string_lossy());
        if std::fs::read_to_string(&path).ok().as_deref() != Some(text.as_str()) {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            if std::fs::write(&path, &text).is_err() {
                self.toast("Couldn't write the file for the cloud clusters".into(), true);
                return;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
        }
        if !self.prefs.kubeconfigs.iter().any(|k| k.path == shown) {
            self.prefs.kubeconfigs.push(KubeFile { path: shown, enabled: true, managed: true });
        }
    }

    /// The file was taken off the list by hand: its clusters and their logins go with it.
    pub(super) fn cloud_file_removed(&mut self, path: &str) {
        if cloud_file().is_some_and(|p| p.to_string_lossy() == path) {
            for e in std::mem::take(&mut self.prefs.cloud) {
                cloudauth::forget_way(&e.way, true);
            }
        }
    }

    /// Takes the logins made here that no cluster uses out of the keychain again.
    fn cloud_tidy(&mut self) {
        if self.screenshot.is_some() || self.demo || self.cloud.busy.is_some() {
            return;
        }
        for login in std::mem::take(&mut self.cloud.made) {
            if !self.prefs.cloud.iter().any(|e| e.way.login() == Some(login.as_str())) {
                cloudauth::forget(&cloudauth::login_name(&login));
            }
        }
    }

    /// Signs in again for a cluster added through the browser sign-in: the address and region come from the login
    /// that was kept, so nothing has to be typed again.
    fn cloud_again(&mut self, way: &Way) {
        let Way::AwsSso { login, account, role, .. } = way else { return };
        if self.screenshot.is_some() || self.cloud_closed().is_some() {
            return;
        }
        let kept = cloudauth::kept(&cloudauth::login_name(login)).ok().flatten().and_then(|t| serde_json::from_str::<Value>(&t).ok()).as_ref().and_then(cloudauth::Sso::from_json);
        self.cloud.open = Some(Which::Aws);
        self.cloud.how = AwsHow::Browser;
        (self.cloud.account, self.cloud.role) = (account.clone(), role.clone());
        match kept {
            Some(s) => {
                (self.cloud.start_url, self.cloud.sso_region) = (s.start_url, s.sso_region);
                self.cloud_sign_in();
            }
            None => self.cloud.error = Some("The sign-in isn't in the keychain any more: type its address and region, and sign in.".into()),
        }
    }

    /// Whether a cluster is one Kubedog signs in to itself.
    pub(super) fn cloud_cluster(&self, ctx: &str) -> bool {
        self.prefs.cloud.iter().any(|e| e.context == ctx)
    }

    fn cloud_remove(&mut self, context: &str) {
        let Some(i) = self.prefs.cloud.iter().position(|e| e.context == context) else { return };
        let e = self.prefs.cloud.remove(i);
        let last = e.way.login().is_none_or(|l| !self.prefs.cloud.iter().any(|o| o.way.login() == Some(l)));
        if self.screenshot.is_none() && !self.demo {
            cloudauth::forget_way(&e.way, last);
        }
        self.cloud_write();
        self.save();
        self.load_contexts_from_files();
    }

    pub(super) fn on_cloud(&mut self) {
        let events: Vec<Event> = self.cloud.inbox.lock().map(|mut i| std::mem::take(&mut *i)).unwrap_or_default();
        for e in events {
            self.cloud.busy = None;
            match e {
                Event::Profiles(rows) => {
                    if !rows.iter().any(|r| r.name == self.cloud.profile) {
                        self.cloud.profile = rows.iter().find(|r| !matches!(r.kind, ProfileKind::No(_))).map(|r| r.name.clone()).unwrap_or_default();
                    }
                    self.cloud.profiles = Some(rows);
                    self.cloud_profile_chosen();
                }
                Event::Device(Ok(d)) => {
                    self.egui_ctx.open_url(egui::OpenUrl::new_tab(d.page.clone()));
                    self.cloud.poll_at = Some(Instant::now() + Duration::from_secs(d.interval));
                    self.cloud.device = Some(d);
                }
                Event::Signed(Ok(None)) => {
                    let wait = self.cloud.device.as_ref().map(|d| d.interval).unwrap_or(5);
                    self.cloud.poll_at = Some(Instant::now() + Duration::from_secs(wait));
                }
                Event::Signed(Ok(Some((login, accounts)))) => {
                    self.cloud.made.push(login.clone());
                    self.cloud.device = None;
                    self.cloud.poll_at = None;
                    self.cloud.sso_login = Some(login);
                    if !accounts.iter().any(|a| a.0 == self.cloud.account) {
                        self.cloud.account = accounts.first().map(|a| a.0.clone()).unwrap_or_default();
                        self.cloud.role.clear();
                    }
                    self.cloud.accounts = accounts;
                    self.cloud.roles.clear();
                    self.cloud_roles();
                }
                Event::Roles(Ok(roles)) => {
                    if !roles.contains(&self.cloud.role) {
                        self.cloud.role = roles.first().cloned().unwrap_or_default();
                    }
                    self.cloud.roles = roles;
                }
                Event::AwsList(found) => {
                    self.cloud.picks.clear();
                    self.cloud.aws_found = found;
                }
                Event::GoogleReady(Ok((login, project, projects))) => {
                    if let Login::GoogleKey(id) = &login {
                        self.cloud.made.push(id.clone());
                    }
                    self.cloud.google = Some(login);
                    if self.cloud.project.is_empty() {
                        self.cloud.project = if project.is_empty() { projects.first().map(|p| p.0.clone()).unwrap_or_default() } else { project };
                    }
                    self.cloud.projects = projects;
                }
                Event::GoogleList(Ok(found)) => {
                    self.cloud.picks.clear();
                    self.cloud.google_found = Some(found);
                }
                Event::Added(Ok(entries)) => {
                    let n = entries.len();
                    for e in entries {
                        self.prefs.cloud.retain(|o| o.context != e.context);
                        self.prefs.cloud.push(e);
                    }
                    self.cloud.picks.clear();
                    self.cloud_tidy();
                    self.cloud_write();
                    self.save();
                    self.load_contexts_from_files();
                    self.toast(format!("Added {}", face::many(n as i64, "cluster")), false);
                }
                Event::Device(Err(e)) | Event::Signed(Err(e)) | Event::Roles(Err(e)) | Event::GoogleReady(Err(e)) | Event::GoogleList(Err(e)) | Event::Added(Err(e)) => {
                    self.cloud.device = None;
                    self.cloud.poll_at = None;
                    self.cloud.error = Some(e);
                }
            }
        }
    }

    /// A profile that signs in through the browser fills in that way's boxes.
    fn cloud_profile_chosen(&mut self) {
        let Some(row) = self.cloud.profiles.as_ref().and_then(|l| l.iter().find(|r| r.name == self.cloud.profile)).cloned() else { return };
        if self.cloud.regions.trim().is_empty() && !row.region.is_empty() {
            self.cloud.regions = row.region.clone();
        }
        if let ProfileKind::Browser { start_url, sso_region, account, role } = row.kind {
            (self.cloud.start_url, self.cloud.sso_region, self.cloud.account, self.cloud.role) = (start_url, sso_region, account, role);
        }
    }

    fn cloud_roles(&mut self) {
        let (Some(login), account) = (self.cloud.sso_login.clone(), self.cloud.account.clone()) else { return };
        if account.is_empty() {
            return;
        }
        self.cloud_do("Asking AWS for your roles…", move || Event::Roles(kept_sso(&login).and_then(|s| cloudauth::sso_roles(&cloudauth::ask, &s, &account))));
    }

    /// The AWS login as it's chosen now, when it's complete.
    fn cloud_aws_login(&self) -> Result<Login, String> {
        match self.cloud.how {
            AwsHow::Profile => match self.cloud.profiles.as_ref().and_then(|l| l.iter().find(|r| r.name == self.cloud.profile)) {
                Some(ProfileRow { kind: ProfileKind::Usable(_), name, .. }) => Ok(Login::Profile(name.clone())),
                Some(ProfileRow { kind: ProfileKind::Browser { .. }, .. }) => Err("This profile signs in through the browser: use \"Sign in in the browser\", its boxes are filled in.".into()),
                Some(ProfileRow { kind: ProfileKind::No(why), name, .. }) => Err(format!("The profile {name} can't be used: {why}.")),
                None => Err("Read your profiles and choose one first.".into()),
            },
            AwsHow::Browser => match (&self.cloud.sso_login, self.cloud.account.is_empty(), self.cloud.role.is_empty()) {
                (Some(login), false, false) => Ok(Login::Sso { login: login.clone(), account: self.cloud.account.clone(), role: self.cloud.role.clone() }),
                (None, _, _) => Err("Sign in first.".into()),
                _ => Err("Choose an account and a role first.".into()),
            },
            AwsHow::Keys => {
                let (id, secret) = (self.cloud.key_id.trim(), self.cloud.key_secret.trim());
                if id.len() < 16 || id.len() > 128 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) || secret.len() < 16 || secret.len() > 200 {
                    return Err("Type the access key's id and its secret first.".into());
                }
                Ok(Login::Keys(format!("keys-{}", cloudauth::mark(id))))
            }
        }
    }

    fn cloud_list_aws(&mut self) {
        let (login, regions) = match (self.cloud_aws_login(), regions_typed(&self.cloud.regions)) {
            (Ok(l), Ok(r)) => (l, r),
            (Err(e), _) | (_, Err(e)) => {
                self.cloud.error = Some(e);
                return;
            }
        };
        // Typed keys go to the keychain now and out of the boxes.
        let typed = matches!(login, Login::Keys(_)).then(|| (self.cloud.key_id.trim().to_string(), std::mem::take(&mut self.cloud.key_secret)));
        if let Login::Keys(l) = &login {
            self.cloud.made.push(l.clone());
        }
        self.cloud.listed_with = Some(login.clone());
        self.cloud.aws_found.clear();
        self.cloud_do("Asking AWS for your clusters…", move || {
            if let (Login::Keys(l), Some((id, secret))) = (&login, typed) {
                if let Err(e) = cloudauth::keep(&cloudauth::login_name(l), &serde_json::json!({ "id": id, "secret": secret.trim() }).to_string()) {
                    return Event::AwsList(regions.into_iter().map(|r| (r, Err(e.clone()))).collect());
                }
            }
            Event::AwsList(regions.into_iter().map(|r| {
                let found = aws_keys(&login, &r).and_then(|k| cloudauth::eks_list(&cloudauth::ask, &k, &r, cloudauth::now()));
                (r, found)
            }).collect())
        });
    }

    fn cloud_add_aws(&mut self) {
        let Some(login) = self.cloud.listed_with.clone() else { return };
        let picks: Vec<(String, String)> = self.cloud.picks.iter().filter_map(|p| p.split_once('/').map(|(r, n)| (r.to_string(), n.to_string()))).collect();
        self.cloud_do("Reading the clusters…", move || {
            let mut out = vec![];
            for (region, name) in picks {
                let found = aws_keys(&login, &region).and_then(|k| cloudauth::eks_describe(&cloudauth::ask, &k, &region, &name, cloudauth::now()));
                match (found, way_for(&login, &region, &name)) {
                    (Ok(f), Some(way)) => out.push(Entry { context: cloudauth::context_name(true, &group_of(&login), &region, &name), server: f.server, ca: f.ca, way }),
                    (Err(e), _) => return Event::Added(Err(e)),
                    _ => {}
                }
            }
            Event::Added(Ok(out))
        });
    }

    fn cloud_google_ready(&mut self, saved: bool) {
        let path = self.cloud.key_path.trim().to_string();
        self.cloud.google = None;
        self.cloud.google_found = None;
        self.cloud_do("Asking Google for your projects…", move || {
            let ready = || -> Result<(Login, String, Vec<(String, String)>), String> {
                let (login, project) = if saved {
                    (Login::GoogleSaved, String::new())
                } else {
                    // The key file is read once, here, and kept in the keychain: the file isn't needed again.
                    let text = std::fs::read_to_string(&path).map_err(|_| "That file can't be read.".to_string())?;
                    match cloudauth::google_login(&text)? {
                        cloudauth::Google::Account { email, project, .. } => {
                            let id = format!("gkey-{}", cloudauth::mark(&email));
                            cloudauth::keep(&cloudauth::login_name(&id), &text)?;
                            (Login::GoogleKey(id), project)
                        }
                        _ => return Err("That's a saved login, not a service account's key: use \"gcloud's saved login\" for it.".into()),
                    }
                };
                let way = way_for(&login, "", "").ok_or("That isn't a Google login.")?;
                let (token, _) = with_world(|w| cloudauth::token(w, &way))?;
                // An account that may not list projects can still have the project typed.
                let projects = cloudauth::google_projects(&cloudauth::ask, &token).unwrap_or_default();
                Ok((login, project, projects))
            };
            Event::GoogleReady(ready())
        });
    }

    fn cloud_list_google(&mut self) {
        let (Some(login), project) = (self.cloud.google.clone(), self.cloud.project.trim().to_string()) else { return };
        if !cloudauth::project_ok(&project) {
            self.cloud.error = Some("Type the project's id (lower-case letters, digits and hyphens), not its name.".into());
            return;
        }
        self.cloud_do("Asking Google for your clusters…", move || {
            let list = || -> Result<Vec<Found>, String> {
                let way = way_for(&login, "", "").ok_or("That isn't a Google login.")?;
                let (token, _) = with_world(|w| cloudauth::token(w, &way))?;
                cloudauth::gke_list(&cloudauth::ask, &token, &project)
            };
            Event::GoogleList(list())
        });
    }

    fn cloud_add_google(&mut self) {
        let (Some(login), Some(found)) = (self.cloud.google.clone(), self.cloud.google_found.clone()) else { return };
        let project = self.cloud.project.trim().to_string();
        let entries: Vec<Entry> = found.into_iter().filter(|f| self.cloud.picks.contains(&format!("{}/{}", f.place, f.name))).filter_map(|f| Some(Entry { context: cloudauth::context_name(false, &project, &f.place, &f.name), server: f.server, ca: f.ca, way: way_for(&login, "", "")? })).collect();
        if let Ok(mut i) = self.cloud.inbox.lock() {
            i.push(Event::Added(Ok(entries)));
        }
        self.on_cloud();
    }

    fn cloud_sign_in(&mut self) {
        let (region, url) = (self.cloud.sso_region.trim().to_lowercase(), cloudauth::start_url_norm(&self.cloud.start_url));
        if !cloudauth::region_ok(&region) || !cloudauth::start_url_ok(&url) {
            self.cloud.error = Some("Type the sign-in's address (like https://example.awsapps.com/start) and its region (like eu-west-1).".into());
            return;
        }
        self.cloud.sso_login = None;
        self.cloud.accounts.clear();
        self.cloud.roles.clear();
        self.cloud_do("Starting the sign-in…", move || Event::Device(cloudauth::sso_begin(&cloudauth::ask, &region, &url, cloudauth::now())));
    }

    /// Asks now and then whether the sign-in in the browser is done.
    fn cloud_poll(&mut self, ui: &Ui) {
        let (Some(d), Some(at)) = (self.cloud.device.clone(), self.cloud.poll_at) else { return };
        if cloudauth::now() > d.until {
            self.cloud.device = None;
            self.cloud.error = Some("The sign-in took too long. Start it again.".into());
            return;
        }
        if Instant::now() < at || self.cloud.busy.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(500));
            return;
        }
        let (region, url) = (self.cloud.sso_region.trim().to_lowercase(), cloudauth::start_url_norm(&self.cloud.start_url));
        self.cloud.poll_at = None;
        self.cloud_do("Waiting for the sign-in in your browser…", move || {
            let signed = || -> Result<Option<(String, Vec<(String, String)>)>, String> {
                let Some(s) = cloudauth::sso_poll(&cloudauth::ask, &region, &url, &d, cloudauth::now())? else { return Ok(None) };
                let login = cloudauth::sso_login_id(&url, &region);
                cloudauth::keep(&cloudauth::login_name(&login), &s.json().to_string())?;
                Ok(Some((login, cloudauth::sso_accounts(&cloudauth::ask, &s)?)))
            };
            Event::Signed(signed())
        });
    }

    /// The card in Settings > Clusters.
    pub(super) fn cloud_card(&mut self, ui: &mut Ui) {
        if self.screenshot.is_some() && self.cloud.open.is_none() {
            if let Ok(which) = std::env::var("KUBEDOG_SHOT_CLOUD") {
                self.cloud_made_up(&which);
            }
        }
        self.cloud_poll(ui);
        let closed = self.cloud_closed();
        let mut remove: Option<String> = None;
        let (mut again, mut tidy) = (None::<Way>, false);
        card(ui, |ui| {
            ui.label(RichText::new("Clusters on AWS and Google Cloud").size(z(15.0)).strong().color(TEXT_DEFAULT()));
            ui.add(egui::Label::new(RichText::new("Sign in, see your EKS and GKE clusters by name and tick the ones you want. Kubedog signs in itself: no aws, gcloud or helper programs are needed. It only lists and reads; logins are kept in the system's keychain.").size(z(12.0)).color(TEXT_SUBTLE())).wrap());
            ui.add_space(6.0);
            for e in self.prefs.cloud.clone() {
                ui.horizontal(|ui| {
                    // Room is kept for the × at the end; what doesn't fit is cut, with the whole in a tip.
                    let room = (ui.available_width() - if matches!(e.way, Way::AwsSso { .. }) { u(150.0) } else { u(40.0) }).max(u(80.0));
                    ui.allocate_ui_with_layout(egui::vec2(room, ui.spacing().interact_size.y), Layout::left_to_right(Align::Center), |ui| {
                        ui.add(egui::Label::new(RichText::new(format!("{}  ", e.context)).monospace().size(z(12.0)).color(TEXT_DEFAULT())).truncate()).on_hover_text(&e.context);
                        ui.add(egui::Label::new(RichText::new(way_said(&e.way)).size(z(11.5)).color(TEXT_SUBTLE())).truncate()).on_hover_text(way_said(&e.way));
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if matches!(e.way, Way::AwsSso { .. }) && closed.is_none() && ui.small_button("Sign in again").on_hover_text("Opens AWS's sign-in page for this cluster's login. Its address and region are remembered.").clicked() {
                            again = Some(e.way.clone());
                        }
                        if ui.add(egui::Button::new(RichText::new("×").size(z(15.0)).color(TEXT_SUBTLE())).frame(false)).on_hover_text("Take this cluster out of Kubedog. Nothing changes in the cloud; its login leaves the keychain when no other cluster uses it.").clicked() {
                            remove = Some(e.context.clone());
                        }
                    });
                });
            }
            if let Some(why) = closed {
                ui.add(egui::Label::new(RichText::new(why).size(z(12.0)).color(TEXT_MUTED())).wrap());
                return;
            }
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                for (which, label) in [(Which::Aws, "Add from AWS"), (Which::Google, "Add from Google Cloud")] {
                    if button(ui, label, self.cloud.open == Some(which), false) {
                        self.cloud.open = if self.cloud.open == Some(which) { None } else { Some(which) };
                        tidy = true;
                        self.cloud.error = None;
                        self.cloud.picks.clear();
                    }
                }
            });
            match self.cloud.open {
                Some(Which::Aws) => self.cloud_aws(ui),
                Some(Which::Google) => self.cloud_google(ui),
                None => {}
            }
            if let Some(what) = self.cloud.busy {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(RichText::new(what).size(z(12.0)).color(TEXT_SUBTLE()));
                });
            }
            if let Some(e) = &self.cloud.error {
                ui.add_space(4.0);
                ui.add(egui::Label::new(RichText::new(e).size(z(12.0)).color(WARNING())).wrap());
            }
        });
        if let Some(c) = remove {
            self.cloud_remove(&c);
        }
        if tidy {
            self.cloud_tidy();
        }
        if let Some(way) = again {
            self.cloud_again(&way);
        }
    }

    fn cloud_aws(&mut self, ui: &mut Ui) {
        ui.add_space(8.0);
        ui.label(RichText::new("1. How you log in to AWS").size(z(13.0)).strong().color(TEXT_DEFAULT()));
        ui.horizontal_wrapped(|ui| {
            for (how, label) in [(AwsHow::Profile, "A profile on this computer"), (AwsHow::Browser, "Sign in in the browser"), (AwsHow::Keys, "Access keys")] {
                if ui.radio(self.cloud.how == how, label).clicked() {
                    self.cloud.how = how;
                    self.cloud.error = None;
                }
            }
        });
        let small = |ui: &mut Ui, t: &str| {
            ui.add(egui::Label::new(RichText::new(t).size(z(11.5)).color(TEXT_SUBTLE())).wrap());
        };
        match self.cloud.how {
            AwsHow::Profile => {
                small(ui, "The profiles of ~/.aws (what the aws program uses), read only. Kubedog reads them again whenever a token is needed, so it follows what you change there.");
                ui.horizontal_wrapped(|ui| {
                    if button(ui, if self.cloud.profiles.is_some() { "Read them again" } else { "Read my profiles" }, false, false) {
                        self.cloud_do("Reading your profiles…", || Event::Profiles(kube::home().map(|h| profile_rows(&cloudauth::read_profiles(&h))).unwrap_or_default()));
                    }
                    if let Some(rows) = self.cloud.profiles.clone() {
                        if rows.is_empty() {
                            ui.label(RichText::new("None found.").size(z(12.0)).color(TEXT_MUTED()));
                        } else {
                            let before = self.cloud.profile.clone();
                            egui::ComboBox::from_id_salt("cloud-profile").selected_text(&self.cloud.profile).show_ui(ui, |ui| {
                                for r in &rows {
                                    let said = match &r.kind {
                                        ProfileKind::Usable(k) => format!("{} ({k})", r.name),
                                        ProfileKind::Browser { .. } => format!("{} (browser sign-in)", r.name),
                                        ProfileKind::No(_) => format!("{} (can't be used)", r.name),
                                    };
                                    ui.selectable_value(&mut self.cloud.profile, r.name.clone(), said);
                                }
                            });
                            if before != self.cloud.profile {
                                self.cloud_profile_chosen();
                            }
                        }
                    }
                });
                match self.cloud.profiles.as_ref().and_then(|l| l.iter().find(|r| r.name == self.cloud.profile)).map(|r| r.kind.clone()) {
                    Some(ProfileKind::No(why)) => small(ui, &format!("This profile can't be used: {why}.")),
                    Some(ProfileKind::Browser { .. }) => {
                        small(ui, "This profile signs in through the browser. Its address, account and role are filled in under \"Sign in in the browser\".");
                        if button(ui, "Go there", false, false) {
                            self.cloud.how = AwsHow::Browser;
                        }
                    }
                    _ => {}
                }
            }
            AwsHow::Browser => {
                small(ui, "AWS's own sign-in (IAM Identity Center, \"SSO\"): Kubedog opens AWS's page with a code, you sign in there, and Kubedog gets a login that lasts some hours.");
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.cloud.start_url).hint_text("https://example.awsapps.com/start").desired_width(u(300.0)));
                    ui.add(egui::TextEdit::singleline(&mut self.cloud.sso_region).hint_text("its region, like eu-west-1").desired_width(u(170.0)));
                    if button(ui, if self.cloud.sso_login.is_some() { "Sign in again" } else { "Sign in" }, self.cloud.sso_login.is_none(), false) {
                        self.cloud_sign_in();
                    }
                });
                if let Some(d) = self.cloud.device.clone() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("AWS's page shows this code:").size(z(12.5)).color(TEXT_MUTED()));
                        ui.label(RichText::new(&d.user_code).monospace().size(z(14.0)).strong().color(TEXT_DEFAULT()));
                        if button(ui, "Open the page again", false, false) {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(d.page.clone()));
                        }
                        if button(ui, "Stop", false, false) {
                            self.cloud.device = None;
                            self.cloud.poll_at = None;
                        }
                    });
                    small(ui, "Check that the page shows the same code before you agree there.");
                }
                if self.cloud.sso_login.is_some() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Account").size(z(12.5)).color(TEXT_MUTED()));
                        let before = self.cloud.account.clone();
                        let shown = self.cloud.accounts.iter().find(|a| a.0 == self.cloud.account).map(|a| format!("{} {}", a.0, a.1)).unwrap_or_else(|| self.cloud.account.clone());
                        let accounts = self.cloud.accounts.clone();
                        egui::ComboBox::from_id_salt("cloud-account").selected_text(shown).show_ui(ui, |ui| {
                            for (id, name) in &accounts {
                                ui.selectable_value(&mut self.cloud.account, id.clone(), format!("{id} {name}"));
                            }
                        });
                        if before != self.cloud.account {
                            self.cloud.roles.clear();
                            self.cloud.role.clear();
                            self.cloud_roles();
                        }
                        ui.label(RichText::new("Role").size(z(12.5)).color(TEXT_MUTED()));
                        let roles = self.cloud.roles.clone();
                        egui::ComboBox::from_id_salt("cloud-role").selected_text(&self.cloud.role).show_ui(ui, |ui| {
                            for r in &roles {
                                ui.selectable_value(&mut self.cloud.role, r.clone(), r);
                            }
                        });
                    });
                }
            }
            AwsHow::Keys => {
                small(ui, "An access key and its secret. They go to the system's keychain and nowhere else. AWS itself advises the browser sign-in over keys that never end.");
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.cloud.key_id).hint_text("access key id").desired_width(u(220.0)));
                    ui.add(egui::TextEdit::singleline(&mut self.cloud.key_secret).password(true).hint_text("its secret").desired_width(u(260.0)));
                });
            }
        }
        ui.add_space(8.0);
        ui.label(RichText::new("2. Where to look").size(z(13.0)).strong().color(TEXT_DEFAULT()));
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.cloud.regions).hint_text("regions, like eu-west-1, us-east-1").desired_width(u(300.0)));
            if button(ui, "List clusters", true, false) {
                self.cloud_list_aws();
            }
        });
        if !self.cloud.aws_found.is_empty() {
            ui.add_space(8.0);
            ui.label(RichText::new("3. The clusters to add").size(z(13.0)).strong().color(TEXT_DEFAULT()));
            let group = self.cloud.listed_with.as_ref().map(group_of).unwrap_or_default();
            for (region, found) in self.cloud.aws_found.clone() {
                match found {
                    Err(e) => {
                        ui.add(egui::Label::new(RichText::new(format!("{region}: {e}")).size(z(12.0)).color(WARNING())).wrap());
                    }
                    Ok(names) if names.is_empty() => {
                        ui.label(RichText::new(format!("{region}: no clusters")).size(z(12.0)).color(TEXT_MUTED()));
                    }
                    Ok(names) => {
                        for n in names {
                            self.cloud_pick(ui, &region, &n, &cloudauth::context_name(true, &group, &region, &n));
                        }
                    }
                }
            }
            if self.cloud_add_button(ui) {
                self.cloud_add_aws();
            }
        }
    }

    fn cloud_add_button(&self, ui: &mut Ui) -> bool {
        let n = self.cloud.picks.len();
        ui.add_space(4.0);
        ui.add_enabled_ui(n > 0, |ui| button(ui, &if n == 0 { "Tick the clusters to add".to_string() } else { format!("Add {}", face::many(n as i64, "cluster")) }, true, false)).inner
    }

    /// One cluster with its tick; one that's added already says so.
    fn cloud_pick(&mut self, ui: &mut Ui, place: &str, name: &str, context: &str) {
        let key = format!("{place}/{name}");
        ui.horizontal(|ui| {
            if self.cloud_cluster(context) {
                ui.add_enabled(false, egui::Checkbox::new(&mut true, ""));
                ui.label(RichText::new(name).color(TEXT_MUTED()));
                ui.label(RichText::new(format!("{place} · added already")).size(z(11.5)).color(TEXT_SUBTLE()));
            } else {
                let mut on = self.cloud.picks.contains(&key);
                if ui.checkbox(&mut on, "").changed() {
                    if on {
                        self.cloud.picks.insert(key);
                    } else {
                        self.cloud.picks.remove(&key);
                    }
                }
                ui.label(RichText::new(name).color(TEXT_DEFAULT()));
                ui.label(RichText::new(place).size(z(11.5)).color(TEXT_SUBTLE()));
            }
        });
    }

    fn cloud_google(&mut self, ui: &mut Ui) {
        let small = |ui: &mut Ui, t: &str| {
            ui.add(egui::Label::new(RichText::new(t).size(z(11.5)).color(TEXT_SUBTLE())).wrap());
        };
        ui.add_space(8.0);
        ui.label(RichText::new("1. How you log in to Google Cloud").size(z(13.0)).strong().color(TEXT_DEFAULT()));
        ui.horizontal_wrapped(|ui| {
            if button(ui, "Use gcloud's saved login", false, false) {
                self.cloud_google_ready(true);
            }
            small(ui, "What \"gcloud auth application-default login\" left on this computer, read only.");
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.cloud.key_path).hint_text("path to a service account's key file (.json)").desired_width(u(340.0)));
            if ui.add_enabled_ui(!self.cloud.key_path.trim().is_empty(), |ui| button(ui, "Use this key", false, false)).inner {
                self.cloud_google_ready(false);
            }
        });
        small(ui, "A key file is read once and kept in the system's keychain; the file isn't needed again. \"Sign in with Google\" in the browser isn't offered: Google has to approve Kubedog for that first.");
        if let Some(login) = self.cloud.google.clone() {
            ui.add_space(8.0);
            ui.label(RichText::new("2. Which project").size(z(13.0)).strong().color(TEXT_DEFAULT()));
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(if login == Login::GoogleSaved { "Logged in with gcloud's saved login." } else { "Logged in with the key." }).size(z(12.0)).color(TEXT_MUTED()));
                ui.add(egui::TextEdit::singleline(&mut self.cloud.project).hint_text("project id").desired_width(u(220.0)));
                if !self.cloud.projects.is_empty() {
                    let projects = self.cloud.projects.clone();
                    egui::ComboBox::from_id_salt("cloud-project").selected_text("your projects").show_ui(ui, |ui| {
                        for (id, name) in &projects {
                            ui.selectable_value(&mut self.cloud.project, id.clone(), if name.is_empty() { id.clone() } else { format!("{id} ({name})") });
                        }
                    });
                }
                if button(ui, "List clusters", true, false) {
                    self.cloud_list_google();
                }
            });
            if self.cloud.projects.is_empty() {
                small(ui, "This login may not list projects (or has none): type the project's id.");
            }
        }
        if let Some(found) = self.cloud.google_found.clone() {
            ui.add_space(8.0);
            ui.label(RichText::new("3. The clusters to add").size(z(13.0)).strong().color(TEXT_DEFAULT()));
            if found.is_empty() {
                ui.label(RichText::new("No clusters in this project.").size(z(12.0)).color(TEXT_MUTED()));
            }
            let project = self.cloud.project.trim().to_string();
            for f in &found {
                self.cloud_pick(ui, &f.place, &f.name, &cloudauth::context_name(false, &project, &f.place, &f.name));
            }
            if !found.is_empty() && self.cloud_add_button(ui) {
                self.cloud_add_google();
            }
        }
    }

    /// For a picture: made-up names, nothing read or asked.
    fn cloud_made_up(&mut self, which: &str) {
        let c = &mut self.cloud;
        if which.starts_with('g') {
            c.open = Some(Which::Google);
            c.google = Some(Login::GoogleSaved);
            c.projects = vec![("example-project".into(), "Shop".into())];
            c.project = "example-project".into();
            c.google_found = Some(vec![Found { name: "shop".into(), place: "europe-west4".into(), server: String::new(), ca: String::new() }, Found { name: "shop-test".into(), place: "europe-west4-a".into(), server: String::new(), ca: String::new() }]);
            c.picks.insert("europe-west4-a/shop-test".into());
        } else {
            c.open = Some(Which::Aws);
            if which.contains("browser") {
                c.how = AwsHow::Browser;
                c.start_url = "https://example.awsapps.com/start".into();
                c.sso_region = "eu-central-1".into();
                c.device = Some(Device { user_code: "ABCD-EFGH".into(), page: String::new(), until: i64::MAX, ..Default::default() });
            } else {
                c.profiles = Some(vec![ProfileRow { name: "shop-admin".into(), region: "eu-west-1".into(), kind: ProfileKind::Usable("a role") }]);
                c.profile = "shop-admin".into();
                c.listed_with = Some(Login::Profile("shop-admin".into()));
                c.aws_found = vec![("eu-west-1".into(), Ok(vec!["shop".into(), "shop-test".into()])), ("us-east-1".into(), Err("Listing the clusters in us-east-1: the login was refused, or it may not do this (403).".into()))];
                c.picks.insert("eu-west-1/shop-test".into());
            }
            c.regions = "eu-west-1, us-east-1".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regions_as_typed() {
        assert!(regions_typed("cn-north-1, cn-northwest-1").is_ok());
        assert!(regions_typed("cn-north-1, us-east-1").is_err());
        assert_eq!(regions_typed("eu-west-1, US-East-1\n ap-southeast-2").unwrap(), ["eu-west-1", "us-east-1", "ap-southeast-2"]);
        assert!(regions_typed("  ").unwrap_err().contains("at least one"));
        assert!(regions_typed("eu-west-1, example.com").unwrap_err().contains("example.com isn't a region"));
        assert!(regions_typed(&"eu-west-1 ".repeat(13)).is_err());
    }

    #[test]
    fn profiles_as_shown_hold_no_keys() {
        let all = cloudauth::profiles("[profile work]\nsso_start_url = https://example.awsapps.com/start\nsso_region = eu-central-1\nsso_account_id = 123456789012\nsso_role_name = Viewer\n[profile tool]\ncredential_process = /usr/local/bin/some-tool\n", "[default]\naws_access_key_id = AKIAIOSFODNN7EXAMPLE\naws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\n");
        let rows = profile_rows(&all);
        assert_eq!(rows[0], ProfileRow { name: "default".into(), region: String::new(), kind: ProfileKind::Usable("keys") });
        assert!(matches!(&rows[1].kind, ProfileKind::No(why) if why.contains("credential_process")));
        assert!(matches!(&rows[2].kind, ProfileKind::Browser { account, .. } if account == "123456789012"));
        assert!(!format!("{rows:?}").contains("wJalr") && !format!("{rows:?}").contains("AKIA"));
    }

    #[test]
    fn a_cluster_gets_a_way_and_a_name() {
        let sso = Login::Sso { login: "sso-abc".into(), account: "123456789012".into(), role: "Viewer".into() };
        assert_eq!(way_for(&sso, "eu-west-1", "shop"), Some(Way::AwsSso { login: "sso-abc".into(), account: "123456789012".into(), role: "Viewer".into(), region: "eu-west-1".into(), cluster: "shop".into() }));
        // The same cluster through two logins gets two names, so neither hides the other.
        let a = cloudauth::context_name(true, &group_of(&sso), "eu-west-1", "shop");
        let b = cloudauth::context_name(true, &group_of(&Login::Profile("shop-admin".into())), "eu-west-1", "shop");
        assert_eq!((a.as_str(), b.as_str()), ("eks_123456789012-Viewer_eu-west-1_shop", "eks_shop-admin_eu-west-1_shop"));
        assert!(cloudauth::context_ok(&a) && cloudauth::context_ok(&b));
        assert_eq!(cloudauth::context_name(false, "example-project", "europe-west4", "shop"), "gke_example-project_europe-west4_shop");
        assert!(way_said(&Way::AwsProfile { profile: "shop-admin".into(), region: "eu-west-1".into(), cluster: "shop".into() }).contains("profile shop-admin"));
    }
}
