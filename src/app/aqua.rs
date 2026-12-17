//! Aqua Security, as an option per cluster: per namespace the images its containers run (from Kubedog's own pod
//! lists, never from Aqua) and Aqua's verdict on each: vulnerabilities by severity, when it was scanned, or that
//! Aqua doesn't know it; on a click, its vulnerabilities. The login is a user name and password: `POST
//! /api/v1/login` gives a token, and after that only GET requests are made, so nothing starts a scan and nothing
//! in Aqua changes. The password and the token stay in memory (the password in the keychain when asked), only go
//! to the address they were typed for and are never logged or put in an error text. HTTPS with the certificate
//! checked (own authorities as for Grafana), no redirects, no proxies; plain http only to this computer.

use super::face::{many, Face, Fact, Side};
use super::grafana::{explain, kept_secret, kept_text, pem_ders, trusted, Fail};
use super::ops::{table, Item};
use super::podxray::Go;
use super::work::said;
use super::*;
use std::sync::{Arc, Mutex};

/// How long an image's verdict is believed before Aqua is asked again.
const FRESH: Duration = Duration::from_secs(900);
/// At most this many images are asked about at once.
const BATCH: usize = 150;

// ---------- settings ----------

/// What's kept between runs. No password.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Conf {
    pub url: String,
    pub user: String,
    /// Certificate authorities (PEM) for this console only; empty: the system's.
    pub ca: String,
    /// The password is in this computer's keychain (never in the settings file).
    pub keep: bool,
    /// Kubedog's shared certificate authorities are trusted for this console too.
    pub shared: bool,
}

impl Conf {
    pub fn json(&self) -> Value {
        serde_json::json!({"url": self.url, "user": self.user, "ca": self.ca, "keep": self.keep, "shared": self.shared})
    }
    pub fn from_json(v: &Value) -> Conf {
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Conf { url: s("url"), user: s("user"), ca: s("ca"), keep: v["keep"].as_bool().unwrap_or(false), shared: v["shared"].as_bool().unwrap_or(false) }
    }
    /// What a typed password is for: it's forgotten when any of this changes.
    pub(super) fn binding(&self) -> String {
        format!("aqua\n{}\n{}\n{}{}", self.url, self.user, trusted(&self.ca, self.shared), if self.shared { "\nshared" } else { "" })
    }
    pub fn complete(&self) -> bool {
        check_url(&self.url).is_ok() && user_ok(&self.user)
    }
}

/// The console's address, tidied: https, or http on this computer only.
pub(super) fn check_url(s: &str) -> Result<String, String> {
    grafana::check_url(s).map_err(|e| if e.starts_with("Enter") { "Enter the address of the Aqua console.".into() } else { e })
}

fn user_ok(u: &str) -> bool {
    !u.trim().is_empty() && u.len() <= 256 && !u.chars().any(|c| c.is_control())
}

/// A password or a token. Never printed.
pub(super) struct Secret(String);

/// The keychain's entry for a cluster's Aqua login: named by the cluster, never by the address or the user.
fn keychain(ctx: &str) -> Result<keyring::Entry, String> {
    let h: String = ring::digest::digest(&ring::digest::SHA256, ctx.as_bytes()).as_ref().iter().take(12).map(|b| format!("{b:02x}")).collect();
    keyring::Entry::new("kubedog", &format!("aqua-{h}")).map_err(|e| format!("The system's keychain: {e}"))
}

pub(super) fn unkeep(ctx: &str) {
    let c = ctx.to_string();
    std::thread::spawn(move || keychain(&c).and_then(|e| e.delete_credential().map_err(|e| e.to_string())));
}

// ---------- images ----------

/// An image reference taken apart the way the container runtime reads it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ImageRef {
    /// The registry's host (with its port), `docker.io` when none is written.
    pub host: String,
    /// The path within the registry; `library/x` for Docker Hub's own images.
    pub repo: String,
    /// Empty when only a digest is given.
    pub tag: String,
    pub digest: String,
}

impl ImageRef {
    /// The whole name without the tag: `registry.example.com/shop/web`.
    pub fn name(&self) -> String {
        format!("{}/{}", self.host, self.repo)
    }
}

pub(super) fn parse_image(s: &str) -> Option<ImageRef> {
    let s = s.trim();
    if s.is_empty() || s.len() > 512 || s.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let (rest, digest) = match s.split_once('@') {
        Some((r, d)) => (r, d.to_string()),
        None => (s, String::new()),
    };
    let (path, tag) = match rest.rsplit_once(':') {
        Some((p, t)) if !t.contains('/') => (p, t.to_string()),
        _ => (rest, String::new()),
    };
    let (host, repo) = match path.split_once('/') {
        Some((h, r)) if h.contains('.') || h.contains(':') || h == "localhost" => (h.to_lowercase(), r.to_string()),
        _ => ("docker.io".to_string(), path.to_string()),
    };
    let host = if matches!(host.as_str(), "index.docker.io" | "registry-1.docker.io") { "docker.io".to_string() } else { host };
    let repo = if host == "docker.io" && !repo.contains('/') { format!("library/{repo}") } else { repo };
    let tag = if tag.is_empty() && digest.is_empty() { "latest".to_string() } else { tag };
    let host_ok = !host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']'));
    let repo_ok = !repo.is_empty() && !repo.contains("..") && !repo.starts_with('/') && !repo.ends_with('/') && repo.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-' | b'_' | b'/'));
    let tag_ok = tag.len() <= 128 && tag.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
    let digest_ok = digest.is_empty() || (digest.len() <= 160 && digest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b':'));
    (host_ok && repo_ok && tag_ok && digest_ok).then_some(ImageRef { host, repo, tag, digest })
}

/// A registry as Aqua names it, with the hosts (and host/path prefixes) its images come from.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Registry {
    pub name: String,
    /// Lower case, without the scheme: `registry.example.com`, `registry.example.com/team`.
    pub prefixes: Vec<String>,
}

/// `https://registry.example.com/` → `registry.example.com`.
fn bare(u: &str) -> String {
    let u = u.trim().to_lowercase();
    let u = u.split_once("://").map(|x| x.1.to_string()).unwrap_or(u);
    u.trim_end_matches('/').to_string()
}

/// Aqua's list of registries (`GET /api/v1/registries`): a list, or `{"result": [...]}`.
pub(super) fn registries(v: &Value) -> Vec<Registry> {
    let list = v.as_array().or(v["result"].as_array()).cloned().unwrap_or_default();
    list.iter()
        .filter_map(|r| {
            let name = r["name"].as_str()?.to_string();
            let mut prefixes: Vec<String> = r["prefixes"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(bare).collect();
            prefixes.extend(r["url"].as_str().map(bare));
            // Docker Hub has many names.
            if r["type"].as_str() == Some("HUB") || prefixes.iter().any(|p| matches!(p.as_str(), "docker.io" | "index.docker.io" | "registry-1.docker.io" | "registry.hub.docker.com")) {
                prefixes.push("docker.io".into());
            }
            prefixes.retain(|p| !p.is_empty());
            prefixes.sort();
            prefixes.dedup();
            Some(Registry { name, prefixes })
        })
        .collect()
}

/// The registries an image may be known under in Aqua, the one with the longest matching prefix first. Nothing is
/// guessed: an image whose host no registry has isn't asked about.
pub(super) fn registries_for<'a>(regs: &'a [Registry], img: &ImageRef) -> Vec<&'a Registry> {
    let full = img.name();
    let fit = |r: &Registry| r.prefixes.iter().filter(|p| full == **p || full.starts_with(&format!("{p}/"))).map(|p| p.len()).max();
    let mut out: Vec<(usize, &Registry)> = regs.iter().filter_map(|r| Some((fit(r)?, r))).collect();
    out.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.name.cmp(&b.1.name)));
    out.into_iter().map(|x| x.1).take(3).collect()
}

/// A path part, encoded: a registry name may hold spaces, a repository slashes.
fn part(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Where an image is asked for: `/api/v2/images/{registry}/{repository}/{tag}`, the repository's slashes as they
/// are (as Aqua's own tools ask).
pub(super) fn image_path(registry: &str, repo: &str, tag: &str) -> String {
    format!("/api/v2/images/{}/{}/{}", part(registry), repo.split('/').map(part).collect::<Vec<_>>().join("/"), part(tag))
}

/// The names an image's repository may have in Aqua: Docker Hub's own images are also kept without `library/`.
pub(super) fn repo_names(img: &ImageRef) -> Vec<String> {
    let mut v = vec![img.repo.clone()];
    if let Some(short) = img.repo.strip_prefix("library/").filter(|_| img.host == "docker.io") {
        v.push(short.to_string());
    }
    v
}

/// Aqua's verdict on an image it has.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Verdict {
    /// The registry's name in Aqua, and the repository's (as it was found).
    pub registry: String,
    pub repo: String,
    pub critical: i64,
    pub high: i64,
    pub medium: i64,
    pub low: i64,
    pub negligible: i64,
    /// When it was last scanned.
    pub scanned: Option<i64>,
    /// Aqua's word for the scan: "finished", "pending", "failed"...
    pub status: String,
    /// Aqua's policies don't allow it to run.
    pub disallowed: bool,
}

impl Verdict {
    pub fn scanned_ok(&self) -> bool {
        self.status.is_empty() || self.status == "finished" || self.scanned.is_some()
    }
}

/// What Aqua says about an image.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Known {
    Found(Verdict),
    /// Not scanned by Aqua, and why it's believed so.
    Unknown(String),
}

fn int(v: &Value) -> i64 {
    v.as_i64().or_else(|| v.as_str().and_then(|s| s.parse().ok())).unwrap_or(0).max(0)
}

/// An image's answer (`GET /api/v2/images/...`).
pub(super) fn verdict(v: &Value, registry: &str) -> Option<Verdict> {
    if !v.is_object() || (v["name"].is_null() && v["repository"].is_null() && v["vulns_found"].is_null()) {
        return None;
    }
    let time = |k: &str| v[k].as_str().and_then(kube::parse_time).filter(|t| *t > 0);
    Some(Verdict {
        registry: v["registry"].as_str().filter(|r| !r.is_empty()).unwrap_or(registry).to_string(),
        repo: v["repository"].as_str().unwrap_or("").to_string(),
        critical: int(&v["crit_vulns"]),
        high: int(&v["high_vulns"]),
        medium: int(&v["med_vulns"]),
        low: int(&v["low_vulns"]),
        negligible: int(&v["neg_vulns"]),
        scanned: time("scan_date"),
        status: v["scan_status"].as_str().unwrap_or("").to_lowercase(),
        disallowed: v["disallowed"].as_bool().unwrap_or(false),
    })
}

/// One vulnerability of an image.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Vuln {
    pub id: String,
    pub severity: String,
    pub package: String,
    pub installed: String,
    pub fixed: String,
}

pub(super) fn severity_rank(s: &str) -> u8 {
    match s {
        "critical" => 0,
        "high" => 1,
        "medium" => 2,
        "low" => 3,
        "negligible" => 4,
        _ => 5,
    }
}

/// The vulnerabilities in an answer (`.../vulnerabilities`), the worst first.
pub(super) fn vulns(v: &Value) -> Vec<Vuln> {
    let s = |x: &Value| x.as_str().unwrap_or("").trim().to_string();
    let first = |xs: &[&Value]| xs.iter().map(|x| s(x)).find(|x| !x.is_empty()).unwrap_or_default();
    let mut out: Vec<Vuln> = v["result"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let id = first(&[&r["name"], &r["vulnerability_name"]]);
            (!id.is_empty()).then(|| Vuln {
                id,
                severity: first(&[&r["aqua_severity"], &r["severity"], &r["nvd_severity"]]).to_lowercase(),
                package: first(&[&r["resource"]["name"], &r["resource_name"], &r["package_name"]]),
                installed: first(&[&r["resource"]["version"], &r["resource_version"], &r["installed_version"]]),
                fixed: first(&[&r["fix_version"], &r["fixed_version"]]),
            })
        })
        .collect();
    out.sort_by(|a, b| severity_rank(&a.severity).cmp(&severity_rank(&b.severity)).then(a.id.cmp(&b.id)).then(a.package.cmp(&b.package)));
    out.dedup();
    out
}

/// A link to read about a vulnerability: only for CVE ids, opened only on a click.
pub(super) fn vuln_url(id: &str) -> Option<String> {
    let rest = id.strip_prefix("CVE-")?;
    let (y, n) = rest.split_once('-')?;
    (y.len() == 4 && y.bytes().all(|b| b.is_ascii_digit()) && (4..=8).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit())).then(|| format!("https://nvd.nist.gov/vuln/detail/{id}"))
}

// ---------- what runs ----------

/// An image that runs in a namespace, with its containers.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Running {
    pub ns: String,
    pub image: String,
    /// Container names, each once.
    pub containers: Vec<String>,
    /// The pods that run it: their names.
    pub pods: Vec<String>,
}

/// The images that run in the pods given, per namespace: pods that have ended are left out.
pub(super) fn running(pods: &[&Value]) -> Vec<Running> {
    let mut at: HashMap<(String, String), usize> = HashMap::new();
    let mut out: Vec<Running> = vec![];
    for p in pods {
        if matches!(p["status"]["phase"].as_str(), Some("Succeeded" | "Failed")) {
            continue;
        }
        let (ns, pod) = (p["metadata"]["namespace"].as_str().unwrap_or(""), p["metadata"]["name"].as_str().unwrap_or(""));
        for c in p["spec"]["containers"].as_array().into_iter().flatten() {
            let Some(image) = c["image"].as_str().filter(|i| !i.is_empty()) else { continue };
            let i = *at.entry((ns.to_string(), image.to_string())).or_insert_with(|| {
                out.push(Running { ns: ns.into(), image: image.into(), ..Default::default() });
                out.len() - 1
            });
            let r = &mut out[i];
            let name = c["name"].as_str().unwrap_or("").to_string();
            if !r.containers.contains(&name) {
                r.containers.push(name);
            }
            if !r.pods.iter().any(|x| x == pod) {
                r.pods.push(pod.into());
            }
        }
    }
    out.sort_by(|a, b| (&a.ns, &a.image).cmp(&(&b.ns, &b.image)));
    out
}

/// "web in 3 pods", "web, sidecar in shop-web-1".
pub(super) fn where_words(r: &Running) -> String {
    let c = r.containers.join(", ");
    match r.pods.as_slice() {
        [one] => format!("{c} in {one}"),
        many => format!("{c} in {} pods", many.len()),
    }
}

/// What a verdict says, short, and how it looks.
pub(super) fn verdict_words(k: Option<&Result<Known, String>>) -> (Tone, String) {
    match k {
        None => (Tone::Muted, "asking Aqua…".into()),
        Some(Err(e)) => (Tone::Muted, format!("not known: {e}")),
        Some(Ok(Known::Unknown(_))) => (Tone::Muted, "not scanned by Aqua".into()),
        Some(Ok(Known::Found(v))) => {
            if !v.scanned_ok() {
                return (Tone::Muted, format!("in Aqua, scan {}", if v.status.is_empty() { "not finished" } else { &v.status }));
            }
            let parts: Vec<String> = [(v.critical, "critical"), (v.high, "high"), (v.medium, "medium"), (v.low, "low")].iter().filter(|x| x.0 > 0).map(|x| format!("{} {}", x.0, x.1)).collect();
            let tone = if v.critical > 0 || v.disallowed { Tone::Danger } else if v.high > 0 { Tone::Warning } else { Tone::Success };
            let mut t = if parts.is_empty() { "no vulnerabilities found".to_string() } else { parts.join(", ") };
            if v.disallowed {
                t.push_str("; not allowed by Aqua's policy");
            }
            (tone, t)
        }
    }
}

// ---------- asking ----------

struct Client {
    agent: ureq::Agent,
    url: String,
    own_ca: bool,
}

/// The token Aqua gave, shared by the threads that ask for one cluster. Memory only.
type Token = Arc<Mutex<Option<String>>>;

impl Client {
    fn new(conf: &Conf) -> Result<Client, Fail> {
        let url = check_url(&conf.url).map_err(Fail::Stop)?;
        let ca = trusted(&conf.ca, conf.shared);
        let roots = if ca.is_empty() {
            ureq::tls::RootCerts::PlatformVerifier
        } else {
            let ders = pem_ders(&ca).into_iter().collect::<Option<Vec<_>>>().filter(|d| !d.is_empty()).ok_or_else(|| Fail::Stop("The saved certificate can't be read.".into()))?;
            let list: Vec<_> = ders.iter().map(|d| ureq::tls::Certificate::from_der(d).to_owned()).collect();
            ureq::tls::RootCerts::new_with_certs(&list)
        };
        let agent = ureq::Agent::config_builder()
            .https_only(url.starts_with("https://"))
            .max_redirects(0)
            .proxy(None)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(30)))
            .user_agent("Kubedog")
            .tls_config(ureq::tls::TlsConfig::builder().root_certs(roots).build())
            .build()
            .new_agent();
        Ok(Client { agent, url, own_ca: !ca.is_empty() })
    }

    fn read(&self, mut resp: ureq::http::Response<ureq::Body>) -> Result<Value, Fail> {
        let text = resp.body_mut().with_config().limit(32 * 1024 * 1024).read_to_string().map_err(|e| explain(&e, self.own_ca))?;
        serde_json::from_str(&text).map_err(|_| Fail::Stop("What answers there isn't an Aqua console.".into()))
    }

    /// The one request that isn't a GET: the login, which gives a token.
    fn login(&self, user: &str, pw: &Secret) -> Result<String, Fail> {
        if !user_ok(user) || pw.0.chars().any(|c| c == '\0') {
            return Err(Fail::Stop("The login has characters that can't be used.".into()));
        }
        let body = serde_json::json!({"id": user, "password": pw.0}).to_string();
        let resp = self.agent.post(format!("{}/api/v1/login", self.url)).header("Content-Type", "application/json").header("Accept", "application/json").send(body.as_bytes()).map_err(|e| explain(&e, self.own_ca))?;
        match resp.status().as_u16() {
            200 | 201 => {}
            401 | 403 => return Err(Fail::Login("Aqua refused the user name or password.".into())),
            300..=399 => return Err(Fail::Stop("The console sends logins somewhere else (single sign-on?), so a password can't be used here.".into())),
            404 | 405 => return Err(Fail::Stop("No Aqua login at that address: check it (the console's own address, not a scanner's or the gateway's).".into())),
            429 => return Err(Fail::Other("Aqua asks to wait before logging in again.".into())),
            c => return Err(Fail::Other(format!("Aqua answered {c} to the login."))),
        }
        let v = self.read(resp)?;
        v["token"].as_str().or(v["data"]["token"].as_str()).filter(|t| !t.is_empty() && t.len() < 16_384 && !t.chars().any(|c| c.is_control())).map(String::from).ok_or_else(|| Fail::Stop("What answers there isn't an Aqua console.".into()))
    }

    /// A GET with the token. None when Aqua doesn't have it (404); Err(Login) when the token is refused.
    fn get(&self, token: &str, path: &str, query: &[(&str, &str)]) -> Result<Option<Value>, Fail> {
        let mut r = self.agent.get(format!("{}{path}", self.url)).header("Authorization", &format!("Bearer {token}")).header("Accept", "application/json");
        for (k, v) in query {
            r = r.query(k, v);
        }
        let resp = r.call().map_err(|e| explain(&e, self.own_ca))?;
        match resp.status().as_u16() {
            200 => {}
            404 => return Ok(None),
            401 => return Err(Fail::Login("Aqua no longer takes the login.".into())),
            403 => return Err(Fail::Stop("Aqua says this account may not read images. It needs a role that may look at images (a read-only one is enough).".into())),
            300..=399 => return Err(Fail::Stop("Aqua sends requests somewhere else.".into())),
            c => return Err(Fail::Other(format!("Aqua answered {c}."))),
        }
        self.read(resp).map(Some)
    }
}

/// Asking with the token, logging in again once when it has expired (with the password in memory).
struct Session<'a> {
    client: Client,
    user: String,
    pw: &'a Secret,
    token: Token,
}

impl Session<'_> {
    fn token(&self, again: bool) -> Result<String, Fail> {
        if !again {
            if let Some(t) = self.token.lock().ok().and_then(|t| t.clone()) {
                return Ok(t);
            }
        }
        let t = self.client.login(&self.user, self.pw)?;
        if let Ok(mut k) = self.token.lock() {
            *k = Some(t.clone());
        }
        Ok(t)
    }

    fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Option<Value>, Fail> {
        match self.client.get(&self.token(false)?, path, query) {
            Err(Fail::Login(_)) => self.client.get(&self.token(true)?, path, query),
            r => r,
        }
    }

    fn registries(&self) -> Result<Vec<Registry>, Fail> {
        let v = self.get("/api/v1/registries", &[])?.ok_or_else(|| Fail::Stop("The console has no list of registries at that address.".into()))?;
        Ok(registries(&v))
    }

    /// What Aqua says about an image: asked under each registry it may be in, until one has it.
    fn image(&self, regs: &[Registry], image: &str) -> Result<Known, Fail> {
        let Some(img) = parse_image(image) else { return Ok(Known::Unknown("its name can't be read".into())) };
        if img.tag.is_empty() {
            return Ok(Known::Unknown("it's given by digest only, and Aqua is asked by tag".into()));
        }
        let cands = registries_for(regs, &img);
        if cands.is_empty() {
            return Ok(Known::Unknown(format!("no registry in Aqua is for {}", img.host)));
        }
        for r in cands {
            for repo in repo_names(&img) {
                if let Some(v) = self.get(&image_path(&r.name, &repo, &img.tag), &[])? {
                    if let Some(mut x) = verdict(&v, &r.name) {
                        x.repo = repo;
                        return Ok(Known::Found(x));
                    }
                }
            }
        }
        Ok(Known::Unknown("Aqua doesn't have it".into()))
    }

    /// The vulnerabilities of an image Aqua has, under the registry and repository it was found by.
    fn vulns(&self, image: &str, v: &Verdict) -> Result<Vec<Vuln>, Fail> {
        let img = parse_image(image).filter(|i| !i.tag.is_empty()).ok_or_else(|| Fail::Stop("This image can't be asked about.".into()))?;
        let repo = if v.repo.is_empty() { img.repo.clone() } else { v.repo.clone() };
        let path = format!("{}/vulnerabilities", image_path(&v.registry, &repo, &img.tag));
        let mut out = vec![];
        for page in 1..=20 {
            let p = page.to_string();
            let Some(v) = self.get(&path, &[("page", &p), ("pagesize", "500")])? else { break };
            let n = v["result"].as_array().map(|a| a.len()).unwrap_or(0);
            out.extend(vulns(&v));
            let count = v["count"].as_u64().unwrap_or(0) as usize;
            if n < 500 || (count > 0 && page * 500 >= count) {
                break;
            }
        }
        let mut all = out;
        all.sort_by(|a, b| severity_rank(&a.severity).cmp(&severity_rank(&b.severity)).then(a.id.cmp(&b.id)).then(a.package.cmp(&b.package)));
        all.dedup();
        Ok(all)
    }
}

/// What came back.
pub(super) enum Answer {
    /// The login was taken: how many registries Aqua has.
    Login(Result<Vec<Registry>, Fail>),
    Images(Option<Vec<Registry>>, Vec<(String, Result<Known, Fail>)>),
    Vulns(String, Result<Vec<Vuln>, Fail>),
}

// ---------- state ----------

#[derive(Default)]
pub(super) struct Aq {
    busy: bool,
    logging_in: bool,
    fail: Option<Fail>,
    registries: Option<Vec<Registry>>,
    /// image -> (when it was asked, what Aqua says).
    known: HashMap<String, (Instant, Result<Known, String>)>,
    vulns: HashMap<String, (Instant, Result<Vec<Vuln>, String>)>,
    vulns_busy: HashSet<String>,
}

#[derive(Default)]
pub(super) struct Aqua {
    state: HashMap<String, Aq>,
    /// context -> (what it's for, the password). Memory only.
    secrets: HashMap<String, (String, Arc<Secret>)>,
    tokens: HashMap<String, Token>,
    typed: HashMap<String, String>,
    keep: HashMap<String, bool>,
    to_keep: HashSet<String>,
    kept: Arc<Mutex<HashMap<String, (String, Option<String>)>>>,
    kept_asked: HashSet<String>,
    not_kept: Arc<Mutex<Vec<(String, String)>>>,
    edit: HashMap<String, Conf>,
    pub open: Option<String>,
    /// The open form is scrolled to once, when it was opened from the page.
    jump: bool,
    confirm_off: Option<String>,
    /// The image whose vulnerabilities are open: (context, image).
    pub sel: Option<(String, String)>,
}

impl KubedogApp {
    pub(super) fn aqua_conf(&self, ctx: &str) -> Option<&Conf> {
        self.prefs.aqua.get(ctx).filter(|c| c.complete())
    }

    pub(super) fn has_aqua(&self) -> bool {
        self.active.iter().any(|c| self.aqua_conf(c).is_some())
    }

    /// The password typed for a cluster, if what it was typed for hasn't changed.
    fn aqua_secret(&self, ctx: &str) -> Option<Arc<Secret>> {
        if self.screenshot.is_some() {
            return std::env::var("KUBEDOG_SHOT_AQUA").ok().map(|_| Arc::new(Secret(String::new())));
        }
        let conf = self.prefs.aqua.get(ctx)?;
        self.aqua.secrets.get(ctx).filter(|s| s.0 == conf.binding()).map(|s| s.1.clone())
    }

    fn aqua_forget(&mut self, ctx: &str) {
        if self.prefs.aqua.get(ctx).map(|c| c.keep).unwrap_or(false) && self.screenshot.is_none() {
            if let Some(c) = self.prefs.aqua.get_mut(ctx) {
                c.keep = false;
            }
            if let Some(e) = self.aqua.edit.get_mut(ctx) {
                e.keep = false;
            }
            self.save();
            unkeep(ctx);
        }
        self.aqua.keep.remove(ctx);
        self.aqua.to_keep.remove(ctx);
        self.aqua.secrets.remove(ctx);
        self.aqua.tokens.remove(ctx);
        self.aqua.typed.remove(ctx);
        self.aqua.state.remove(ctx);
        if self.aqua.sel.as_ref().is_some_and(|s| s.0 == ctx) {
            self.aqua.sel = None;
        }
    }

    fn aqua_spawn(&mut self, ctx: &str, f: impl FnOnce(&Session) -> Answer + Send + 'static, fail: impl FnOnce(Fail) -> Answer + Send + 'static) -> bool {
        let Some(conf) = self.prefs.aqua.get(ctx).cloned() else { return false };
        let Some(pw) = self.aqua_secret(ctx) else { return false };
        let token = self.aqua.tokens.entry(ctx.to_string()).or_default().clone();
        let ctx = ctx.to_string();
        self.spawn(move |_| {
            let binding = conf.binding();
            let what = match Client::new(&conf) {
                Ok(client) => f(&Session { client, user: conf.user.trim().to_string(), pw: &pw, token }),
                Err(e) => fail(e),
            };
            Msg::Grafana { ctx, binding, what: Box::new(what) }
        });
        true
    }

    /// The images that run in the namespaces shown, for a cluster.
    fn aqua_running(&self, ctx: &str) -> Option<Vec<Running>> {
        let pods = self.refs(ctx, Kind::Pods, "")?;
        let pods: Vec<&Value> = pods.into_iter().filter(|p| self.ns_ok(p["metadata"]["namespace"].as_str().unwrap_or(""))).collect();
        Some(running(&pods))
    }

    pub(super) fn refresh_aqua(&mut self, force: bool) {
        if self.power_off("aqua") || self.demo {
            return;
        }
        for (c, why) in self.aqua.not_kept.lock().map(|mut l| std::mem::take(&mut *l)).unwrap_or_default() {
            if let Some(conf) = self.prefs.aqua.get_mut(&c) {
                conf.keep = false;
            }
            if let Some(e) = self.aqua.edit.get_mut(&c) {
                e.keep = false;
            }
            self.save();
            self.toast(format!("The Aqua login of {} isn't kept: {why}", ctx_label(&c)), true);
        }
        for c in self.active.clone() {
            self.aqua_from_keychain(&c);
            if self.view != View::Aqua || !self.ctx_shown(&c) || self.aqua_conf(&c).is_none() || self.aqua_secret(&c).is_none() {
                continue;
            }
            if self.screenshot.is_some() {
                self.aqua_canned(&c);
                continue;
            }
            let Some(run) = self.aqua_running(&c) else { continue };
            let a = self.aqua.state.entry(c.clone()).or_default();
            // A refused login isn't tried again: that could lock the account.
            if matches!(a.fail, Some(Fail::Login(_))) || (matches!(a.fail, Some(Fail::Stop(_))) && !force) || a.logging_in {
                continue;
            }
            if force {
                a.fail = None;
            }
            // The image whose vulnerabilities are open.
            if let Some((_, img)) = self.aqua.sel.clone().filter(|s| s.0 == c) {
                let found = match a.known.get(&img) {
                    Some((_, Ok(Known::Found(v)))) => Some(v.clone()),
                    _ => None,
                };
                let stale = a.vulns.get(&img).map(|v| force || v.0.elapsed() >= FRESH).unwrap_or(true);
                if let (Some(v), true, false) = (found, stale, a.vulns_busy.contains(&img)) {
                    a.vulns_busy.insert(img.clone());
                    let i2 = img.clone();
                    self.aqua_spawn(&c, move |s| Answer::Vulns(img.clone(), s.vulns(&img, &v)), move |e| Answer::Vulns(i2, Err(e)));
                }
            }
            let a = self.aqua.state.entry(c.clone()).or_default();
            if a.busy {
                continue;
            }
            let mut want: Vec<String> = run.iter().map(|r| r.image.clone()).filter(|i| a.known.get(i).map(|k| force || k.0.elapsed() >= FRESH).unwrap_or(true)).collect();
            want.sort();
            want.dedup();
            want.truncate(BATCH);
            if want.is_empty() {
                continue;
            }
            a.busy = true;
            let regs = if force { None } else { a.registries.clone() };
            let asked = want.clone();
            self.aqua_spawn(&c, move |s| {
                let regs_new = match &regs {
                    Some(_) => None,
                    None => match s.registries() {
                        Ok(r) => Some(r),
                        Err(e) => return Answer::Images(None, want.into_iter().map(|i| (i, Err(e.clone()))).collect()),
                    },
                };
                let list = regs.as_ref().or(regs_new.as_ref()).cloned().unwrap_or_default();
                let mut out = vec![];
                for i in want {
                    let r = s.image(&list, &i);
                    // Once the login is refused or the console can't be read, the rest isn't asked.
                    let stop = matches!(r, Err(Fail::Login(_) | Fail::Stop(_)));
                    out.push((i, r));
                    if stop {
                        break;
                    }
                }
                Answer::Images(regs_new, out)
            }, move |e| Answer::Images(None, asked.into_iter().map(|i| (i, Err(e.clone()))).collect()));
        }
    }

    /// A login kept in the keychain: asked for once per run, in a thread.
    fn aqua_from_keychain(&mut self, ctx: &str) {
        if self.screenshot.is_some() {
            return;
        }
        let Some(conf) = self.aqua_conf(ctx).filter(|c| c.keep).cloned() else { return };
        let binding = conf.binding();
        if let Some((b, pw)) = self.aqua.kept.lock().ok().and_then(|mut k| k.remove(ctx)) {
            if let Some(pw) = pw.filter(|_| b == binding && !self.aqua.secrets.contains_key(ctx)) {
                self.aqua.secrets.insert(ctx.to_string(), (binding, Arc::new(Secret(pw))));
            }
            return;
        }
        if self.aqua.secrets.contains_key(ctx) || !self.aqua.kept_asked.insert(format!("{ctx}\n{binding}")) {
            return;
        }
        let (kept, c, egui) = (self.aqua.kept.clone(), ctx.to_string(), self.egui_ctx.clone());
        std::thread::spawn(move || {
            let pw = keychain(&c).ok().and_then(|e| e.get_password().ok()).and_then(|t| kept_secret(&t, &binding));
            if let Ok(mut k) = kept.lock() {
                k.insert(c, (binding, pw));
            }
            egui.request_repaint();
        });
    }

    /// Test aid for screenshots: answers from a file (KUBEDOG_SHOT_AQUA) instead of a console. Nothing is asked.
    fn aqua_canned(&mut self, ctx: &str) {
        let Some(run) = self.aqua_running(ctx) else { return };
        let v: Value = std::env::var("KUBEDOG_SHOT_AQUA").ok().and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        // KUBEDOG_SHOT_PAGE=aquaimage with KUBEDOG_SHOT_OBJ=<image> opens that image's vulnerabilities.
        if self.aqua.sel.is_none() && std::env::var("KUBEDOG_SHOT_PAGE").as_deref() == Ok("aquaimage") {
            self.aqua.sel = std::env::var("KUBEDOG_SHOT_OBJ").ok().map(|i| (ctx.to_string(), i));
        }
        let sel = self.aqua.sel.clone();
        let a = self.aqua.state.entry(ctx.to_string()).or_default();
        let regs = registries(&v["registries"]);
        for r in run {
            if a.known.contains_key(&r.image) {
                continue;
            }
            let k = match parse_image(&r.image) {
                Some(img) if !registries_for(&regs, &img).is_empty() => match v["images"].get(&r.image).and_then(|x| verdict(x, &registries_for(&regs, &img)[0].name)) {
                    Some(x) => Known::Found(x),
                    None => Known::Unknown("Aqua doesn't have it".into()),
                },
                Some(img) => Known::Unknown(format!("no registry in Aqua is for {}", img.host)),
                None => Known::Unknown("its name can't be read".into()),
            };
            a.known.insert(r.image, (Instant::now(), Ok(k)));
        }
        a.registries = Some(regs);
        if let Some((_, img)) = sel.filter(|s| s.0 == ctx) {
            a.vulns.entry(img.clone()).or_insert_with(|| (Instant::now(), Ok(vulns(&v["vulns"][img.as_str()]))));
        }
    }

    pub(super) fn on_aqua(&mut self, ctx: &str, binding: &str, what: Answer) {
        // Only for the console and login that are set now, and while logged in.
        let current = self.prefs.aqua.get(ctx).map(|c| c.binding() == binding).unwrap_or(false) && self.aqua.secrets.contains_key(ctx);
        if !current {
            return;
        }
        let a = self.aqua.state.entry(ctx.to_string()).or_default();
        let mut fail = None;
        match what {
            Answer::Login(r) => {
                a.logging_in = false;
                match r {
                    Ok(regs) => {
                        a.fail = None;
                        a.registries = Some(regs);
                        // Aqua took the login: now it can go in the keychain, if that was asked for.
                        if self.aqua.to_keep.remove(ctx) {
                            if let Some((b, s)) = self.aqua.secrets.get(ctx) {
                                let (c, text, bad, egui) = (ctx.to_string(), kept_text(b, &s.0), self.aqua.not_kept.clone(), self.egui_ctx.clone());
                                std::thread::spawn(move || {
                                    if let Err(e) = keychain(&c).and_then(|e| super::ai::keep_in(&e, &text).map_err(|e| format!("the keychain: {e}"))) {
                                        if let Ok(mut l) = bad.lock() {
                                            l.push((c, e));
                                        }
                                        egui.request_repaint();
                                    }
                                });
                            }
                        }
                    }
                    Err(e) => fail = Some(e),
                }
            }
            Answer::Images(regs, list) => {
                a.busy = false;
                if let Some(r) = regs {
                    a.registries = Some(r);
                }
                for (i, r) in list {
                    match r {
                        Ok(k) => {
                            a.known.insert(i, (Instant::now(), Ok(k)));
                        }
                        Err(e) => {
                            a.known.insert(i, (Instant::now(), Err(e.text().to_string())));
                            if !matches!(e, Fail::Other(_)) {
                                fail = Some(e);
                            }
                        }
                    }
                }
                if fail.is_none() {
                    a.fail = None;
                }
            }
            Answer::Vulns(i, r) => {
                a.vulns_busy.remove(&i);
                match r {
                    Ok(l) => {
                        a.vulns.insert(i, (Instant::now(), Ok(l)));
                    }
                    Err(e) => {
                        a.vulns.insert(i, (Instant::now(), Err(e.text().to_string())));
                        if matches!(e, Fail::Login(_)) {
                            fail = Some(e);
                        }
                    }
                }
            }
        }
        if let Some(e) = fail {
            if matches!(e, Fail::Login(_)) {
                self.aqua.secrets.remove(ctx);
                self.aqua.tokens.remove(ctx);
                self.aqua.to_keep.remove(ctx);
                if self.prefs.aqua.get(ctx).map(|c| c.keep).unwrap_or(false) && self.screenshot.is_none() {
                    unkeep(ctx);
                }
            }
            self.aqua.state.entry(ctx.to_string()).or_default().fail = Some(e);
        }
    }

    fn aqua_login(&mut self, ctx: &str) {
        let Some(conf) = self.prefs.aqua.get(ctx).cloned() else { return };
        let Some(typed) = self.aqua.typed.remove(ctx).filter(|t| !t.is_empty()) else { return };
        self.aqua.state.insert(ctx.to_string(), Aq { logging_in: true, ..Default::default() });
        self.aqua.secrets.insert(ctx.to_string(), (conf.binding(), Arc::new(Secret(typed))));
        self.aqua.tokens.remove(ctx);
        let keep = self.aqua.keep.remove(ctx).unwrap_or(conf.keep);
        self.aqua.to_keep.remove(ctx);
        if keep {
            self.aqua.to_keep.insert(ctx.to_string());
        } else if conf.keep {
            unkeep(ctx);
        }
        if keep != conf.keep {
            if let Some(c) = self.prefs.aqua.get_mut(ctx) {
                c.keep = keep;
            }
            if let Some(e) = self.aqua.edit.get_mut(ctx) {
                e.keep = keep;
            }
            self.save();
        }
        // Logging in and listing the registries checks the login, once.
        self.aqua_spawn(ctx, |s| Answer::Login(s.token(true).and_then(|_| s.registries())), |e| Answer::Login(Err(e)));
    }

    // ---------- pages ----------

    fn aqua_login_row(&mut self, ui: &mut Ui, ctx: &str) {
        let conf = self.prefs.aqua.get(ctx).cloned().unwrap_or_default();
        let a = self.aqua.state.get(ctx);
        let (busy, fail) = (a.map(|a| a.logging_in).unwrap_or(false), a.and_then(|a| a.fail.clone()));
        let mut go = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Password of {}", conf.user)).size(z(13.0)).color(TEXT_MUTED()));
            let typed = self.aqua.typed.entry(ctx.to_string()).or_default();
            let r = ui.add(egui::TextEdit::singleline(typed).password(true).desired_width(u(240.0)));
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            go = (button(ui, "Log in", true, false) || enter) && !typed.is_empty() && !busy;
            if busy {
                ui.spinner();
            }
        });
        let mut keep = self.aqua.keep.get(ctx).copied().unwrap_or(conf.keep);
        if ui.checkbox(&mut keep, RichText::new("Keep it in the system's keychain").size(z(13.0))).changed() {
            self.aqua.keep.insert(ctx.to_string(), keep);
        }
        said(ui, if keep { "Kept in this computer's keychain once Aqua accepts it, so it isn't asked again. It never goes into the settings. It's sent to this address only, and a refused login isn't tried again by itself." } else { "Asked once each time Kubedog runs. It's kept in memory only, sent to this address only, and a refused login isn't tried again by itself." }, TEXT_PLACEHOLDER());
        if let Some(f) = fail {
            ui.add(egui::Label::new(RichText::new(f.text()).size(z(13.0)).color(DANGER())).wrap());
        }
        if go {
            self.aqua_login(ctx);
        }
    }

    pub(super) fn aqua_view(&mut self, ui: &mut Ui) {
        if self.power_off("aqua") {
            self.header(ui, false, None, false);
            said(ui, "Aqua Security is switched off in Settings > Superpowers.", TEXT_SUBTLE());
            return;
        }
        if let Some((c, img)) = self.aqua.sel.clone() {
            if self.active.contains(&c) {
                self.header(ui, false, Some("Aqua Security".into()), false);
                self.aqua_image_page(ui, &c, &img);
                return;
            }
            self.aqua.sel = None;
        }
        self.header(ui, true, Some("Security".into()), true);
        self.security_strip(ui);
        ui.add_space(8.0);
        let shown: Vec<String> = self.active.iter().filter(|c| self.ctx_shown(c)).cloned().collect();
        let set: Vec<String> = shown.iter().filter(|c| self.aqua_conf(c).is_some()).cloned().collect();
        let mut go: Option<Go> = None;
        let mut setup = false;
        self.page_scroll().id_salt("aqua").show(ui, |ui| {
            if set.is_empty() {
                face::show(ui, &Face { tone: Tone::Muted, head: "No Aqua console is set up for this cluster".into(), sub: "set one up in Settings > Special monitoring, with its address and a user name".into(), notes: vec![], pills: vec![], facts: vec![] }, Side::None);
                ui.add_space(8.0);
                setup = button(ui, "Set it up", true, false);
                return;
            }
            for c in &set {
                if set.len() > 1 || self.active.len() > 1 {
                    ui.horizontal(|ui| {
                        let (d, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
                        ui.painter().circle_filled(d.center(), 3.5, context_color(c));
                        ui.label(RichText::new(ctx_label(c)).size(z(14.0)).color(TEXT_DEFAULT()));
                    });
                    ui.add_space(4.0);
                }
                if let Some(g) = self.aqua_board(ui, c) {
                    go = Some(g);
                }
                ui.add_space(14.0);
            }
            let without: Vec<String> = shown.iter().filter(|c| self.aqua_conf(c).is_none()).map(|c| ctx_label(c)).collect();
            if !without.is_empty() {
                said(ui, &format!("No Aqua console is set up for {}.", without.join(", ")), TEXT_PLACEHOLDER());
            }
        });
        if setup {
            self.aqua.open = self.active.first().cloned();
            self.aqua.jump = true;
            self.settings_section = "Special monitoring";
            self.set_view(View::Settings);
        }
        // A click on a namespace picks it; a click on an image opens its vulnerabilities.
        if let Some(Go::Object(s)) = go {
            if s.kind == Kind::Namespaces {
                self.set_ns_choice(vec![s.name]);
                self.refresh_current(false);
            } else {
                self.aqua.sel = Some((s.ctx, s.name));
                self.refresh_current(false);
            }
        }
    }

    /// Opens this cluster's Aqua settings, scrolled to.
    fn aqua_open_settings(&mut self, ctx: &str) {
        self.aqua.open = Some(ctx.to_string());
        self.aqua.jump = true;
        self.settings_section = "Special monitoring";
        self.set_view(View::Settings);
    }

    /// One cluster: the login, or its images with Aqua's verdicts.
    fn aqua_board(&mut self, ui: &mut Ui, ctx: &str) -> Option<Go> {
        let conf = self.aqua_conf(ctx).cloned()?;
        let host = conf.url.split("://").nth(1).unwrap_or(&conf.url).to_string();
        if self.aqua_secret(ctx).is_none() || self.aqua.state.get(ctx).is_some_and(|a| a.logging_in) {
            card(ui, |ui| {
                ui.label(RichText::new(format!("Log in to Aqua at {host}")).size(z(15.0)).strong().color(TEXT_DEFAULT()));
                said(ui, "Kubedog only reads from Aqua: it starts no scan and changes nothing there.", TEXT_SUBTLE());
                ui.add_space(6.0);
                self.aqua_login_row(ui, ctx);
                ui.add_space(4.0);
                if settings_link(ui, "Address, user name or certificate authority:") {
                    self.aqua_open_settings(ctx);
                }
            });
            return None;
        }
        let multi = self.active.len() > 1;
        let Some(run) = self.aqua_running(ctx) else {
            let why = self.missing(ctx, Kind::Pods).unwrap_or_else(|| "reading pods…".into());
            said(ui, &format!("Which containers run isn't known: {why}."), WARNING());
            return None;
        };
        let a = self.aqua.state.get(ctx);
        let known = |i: &str| a.and_then(|a| a.known.get(i)).map(|k| &k.1);
        let mut notes = vec![];
        if let Some(f) = a.and_then(|a| a.fail.as_ref()) {
            notes.push(f.text().to_string());
        }
        if self.some_namespaces(ctx) {
            notes.push("Only some namespaces are read; images in others aren't here.".into());
        }
        let images: HashSet<&str> = run.iter().map(|r| r.image.as_str()).collect();
        let found = |f: &dyn Fn(&Verdict) -> bool| images.iter().filter(|i| matches!(known(i), Some(Ok(Known::Found(v))) if v.scanned_ok() && f(v))).count();
        let (crit, high) = (found(&|v| v.critical > 0), found(&|v| v.critical == 0 && v.high > 0));
        let unknown = images.iter().filter(|i| matches!(known(i), Some(Ok(Known::Unknown(_))))).count();
        let asking = images.iter().filter(|i| known(i).is_none()).count();
        let (tone, head) = if images.is_empty() {
            (Tone::Muted, "No containers run here".to_string())
        } else if crit > 0 {
            (Tone::Danger, format!("{} of {} with critical vulnerabilities", crit, many(images.len() as i64, "image")))
        } else if high > 0 {
            (Tone::Warning, format!("{} of {} with high vulnerabilities", high, many(images.len() as i64, "image")))
        } else if asking == images.len() {
            (Tone::Muted, format!("Asking Aqua about {}…", many(images.len() as i64, "image")))
        } else if unknown == images.len() {
            (Tone::Muted, format!("Aqua has scanned none of the {}", many(images.len() as i64, "image")))
        } else {
            (Tone::Success, format!("{} without critical or high vulnerabilities", many((images.len() - unknown - asking) as i64, "image")))
        };
        let namespaces: HashSet<&str> = run.iter().map(|r| r.ns.as_str()).collect();
        let facts = vec![
            Fact::new("Namespaces", namespaces.len().to_string()),
            Fact::new("Images", images.len().to_string()),
            Fact::new("With critical", crit.to_string()).col(if crit > 0 { DANGER() } else { TEXT_DEFAULT() }),
            Fact::new("With high", high.to_string()).col(if high > 0 { WARNING() } else { TEXT_DEFAULT() }),
            Fact::new("Not scanned by Aqua", unknown.to_string()),
            Fact::new("Aqua", host.clone()),
        ];
        let sub = format!("the containers that run{}, from this cluster; each image's vulnerabilities from Aqua, read only", if asking > 0 && asking < images.len() { format!(" (asking about {} more)", asking) } else { String::new() });
        let failed = a.is_some_and(|a| a.fail.is_some());
        face::show(ui, &Face { tone, head, sub, notes, pills: vec![], facts }, Side::None);
        let to_settings = failed && settings_link(ui, "The console's address and certificate authority are in");
        ui.add_space(10.0);
        let mut out = false;
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.powers.bad_only, "Only what needs a look");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                out = button(ui, "Log out", false, false);
                ui.label(RichText::new(format!("reading as {}", conf.user)).size(z(12.0)).color(TEXT_SUBTLE()));
            });
        });
        ui.add_space(4.0);
        if out {
            self.aqua_forget(ctx);
            return None;
        }
        let mut go = None;
        // Per namespace, when there are several.
        if namespaces.len() > 1 {
            let mut list: Vec<&str> = namespaces.iter().copied().collect();
            list.sort();
            let items: Vec<Item> = list
                .iter()
                .map(|ns| {
                    let imgs: Vec<&str> = run.iter().filter(|r| r.ns == *ns).map(|r| r.image.as_str()).collect();
                    let v = |f: &dyn Fn(&Verdict) -> bool| imgs.iter().filter(|i| matches!(known(i), Some(Ok(Known::Found(v))) if v.scanned_ok() && f(v))).count();
                    let (c, h) = (v(&|v| v.critical > 0), v(&|v| v.critical == 0 && v.high > 0));
                    let un = imgs.iter().filter(|i| matches!(known(i), Some(Ok(Known::Unknown(_))))).count();
                    let tone = if c > 0 { Tone::Danger } else if h > 0 { Tone::Warning } else if un == imgs.len() { Tone::Muted } else { Tone::Success };
                    let name = if multi { format!("{} · {ns}", ctx_label(ctx)) } else { ns.to_string() };
                    Item::new(tone, vec![name, c.to_string(), h.to_string(), un.to_string(), imgs.len().to_string()]).go(Some(Go::Object(Selected { ctx: ctx.into(), kind: Kind::Namespaces, ns: String::new(), name: ns.to_string() })))
                })
                .collect();
            let items = self.op_filter(items);
            go = table(ui, &format!("Namespaces ({})", items.len()), "click one to see only its images", &[("Namespace", 0.36), ("With critical", 0.16), ("With high", 0.16), ("Not scanned", 0.16), ("Images", 0.16)], &items, 200, "None.").or(go);
        }
        let mut lines: Vec<(&Running, Tone, String)> = run.iter().map(|r| {
            let (t, w) = verdict_words(known(&r.image));
            (r, t, w)
        }).collect();
        let rank = |t: Tone| match t {
            Tone::Danger => 0,
            Tone::Warning => 1,
            Tone::Success => 2,
            _ => 3,
        };
        lines.sort_by(|a, b| a.0.ns.cmp(&b.0.ns).then(rank(a.1).cmp(&rank(b.1))).then(a.0.image.cmp(&b.0.image)));
        let now = kube::now_secs();
        let items: Vec<Item> = lines
            .iter()
            .map(|(r, t, w)| {
                let img = parse_image(&r.image);
                let name = img.as_ref().map(|i| if i.host == "docker.io" { i.repo.trim_start_matches("library/").to_string() } else { i.name() }).unwrap_or_else(|| r.image.clone());
                let tag = img.as_ref().map(|i| if i.tag.is_empty() { format!("@{}", i.digest.trim_start_matches("sha256:").chars().take(12).collect::<String>()) } else { i.tag.clone() }).unwrap_or_default();
                let k = known(&r.image);
                let scanned = match k {
                    Some(Ok(Known::Found(v))) => super::ops::ago(now, v.scanned),
                    _ => "-".into(),
                };
                let mut tip = vec![format!("Image {}", r.image), format!("Runs as {} in namespace {}", where_words(r), r.ns), format!("Aqua: {w}")];
                match k {
                    Some(Ok(Known::Found(v))) => {
                        tip.push(format!("In Aqua's registry {}", v.registry));
                        if let Some(s) = v.scanned {
                            tip.push(format!("Scanned {}", pod::when(s)));
                        }
                        if v.negligible > 0 {
                            tip.push(format!("{} negligible", v.negligible));
                        }
                        tip.push("Click to see its vulnerabilities.".into());
                    }
                    Some(Ok(Known::Unknown(why))) => tip.push(format!("Not scanned by Aqua: {why}.")),
                    _ => {}
                }
                let found = matches!(k, Some(Ok(Known::Found(_))));
                let cells = vec![name, w.clone(), tag, format!("{} · {}", r.ns, where_words(r)), scanned];
                Item::new(*t, cells).tip(tip.join("\n")).go(found.then(|| Go::Object(Selected { ctx: ctx.into(), kind: Kind::Pods, ns: r.ns.clone(), name: r.image.clone() })))
            })
            .collect();
        let items = self.op_filter(items);
        go = table(ui, &format!("Images ({})", items.len()), "the worst first in each namespace; click one for its vulnerabilities", &[("Image", 0.28), ("Aqua", 0.26), ("Tag", 0.12), ("Runs as", 0.22), ("Scanned", 0.12)], &items, 500, "No containers run in the namespaces shown.").or(go);
        said(ui, "Which containers run comes from the cluster. Aqua is only asked about their images, by registry, name and tag; an image Aqua doesn't have shows as not scanned. Nothing is scanned or changed in Aqua.", TEXT_PLACEHOLDER());
        if to_settings {
            self.aqua_open_settings(ctx);
        }
        go
    }

    /// An image's vulnerabilities.
    fn aqua_image_page(&mut self, ui: &mut Ui, ctx: &str, image: &str) {
        let a = self.aqua.state.get(ctx);
        let k = a.and_then(|a| a.known.get(image)).map(|k| k.1.clone());
        let list = a.and_then(|a| a.vulns.get(image)).map(|v| v.1.clone());
        let busy = a.is_some_and(|a| a.vulns_busy.contains(image));
        let run: Vec<Running> = self.refs(ctx, Kind::Pods, "").map(|p| running(&p)).unwrap_or_default().into_iter().filter(|r| r.image == image).collect();
        let (tone, words) = verdict_words(k.as_ref());
        let v = match &k {
            Some(Ok(Known::Found(v))) => Some(v.clone()),
            _ => None,
        };
        let mut facts = vec![];
        if let Some(v) = &v {
            facts.push(Fact::new("Critical", v.critical.to_string()).col(if v.critical > 0 { DANGER() } else { TEXT_DEFAULT() }));
            facts.push(Fact::new("High", v.high.to_string()).col(if v.high > 0 { WARNING() } else { TEXT_DEFAULT() }));
            facts.push(Fact::new("Medium", v.medium.to_string()));
            facts.push(Fact::new("Low", v.low.to_string()));
            facts.push(Fact::new("Scanned", v.scanned.map(pod::when).unwrap_or_else(|| "not known".into())));
            facts.push(Fact::new("Registry in Aqua", v.registry.clone()));
        }
        let runs: Vec<String> = run.iter().map(|r| format!("{} in {}", where_words(r), r.ns)).take(4).collect();
        let sub = if runs.is_empty() { format!("Aqua: {words}") } else { format!("Aqua: {words}; runs as {}", runs.join("; ")) };
        let mut close = false;
        self.page_scroll().id_salt("aqua-image").show(ui, |ui| {
            if button(ui, "‹ All images", false, false) {
                close = true;
            }
            ui.add_space(6.0);
            face::show(ui, &Face { tone, head: image.to_string(), sub, notes: vec![], pills: vec![], facts }, Side::None);
            ui.add_space(10.0);
            match &list {
                None if busy || v.is_some() => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new("Asking Aqua for the vulnerabilities…").color(TEXT_SUBTLE()));
                    });
                }
                None => said(ui, "Aqua has no vulnerabilities to show for this image.", TEXT_SUBTLE()),
                Some(Err(e)) => said(ui, &format!("The vulnerabilities couldn't be read: {e}"), WARNING()),
                Some(Ok(l)) => {
                    let items: Vec<Item> = l
                        .iter()
                        .map(|x| {
                            let t = match x.severity.as_str() {
                                "critical" => Tone::Danger,
                                "high" => Tone::Warning,
                                "medium" => Tone::Info,
                                _ => Tone::Muted,
                            };
                            let fixed = if x.fixed.is_empty() { "no fix yet".to_string() } else { x.fixed.clone() };
                            let url = vuln_url(&x.id);
                            let tip = format!("{} ({})\nPackage {} {}\n{}{}", x.id, if x.severity.is_empty() { "severity not known" } else { &x.severity }, x.package, x.installed, if x.fixed.is_empty() { "No fixed version is known yet.".to_string() } else { format!("Fixed in {}", x.fixed) }, if url.is_some() { "\nClick the id to read about it in the browser." } else { "" });
                            Item::new(t, vec![x.id.clone(), if x.severity.is_empty() { "-".into() } else { x.severity.clone() }, x.package.clone(), x.installed.clone(), fixed]).tip(tip).link(0, url)
                        })
                        .collect();
                    let items = self.op_filter(items);
                    let fixable = l.iter().filter(|x| !x.fixed.is_empty()).count();
                    table(ui, &format!("Vulnerabilities ({})", items.len()), &format!("the worst first; {fixable} with a fixed version"), &[("Id", 0.24), ("Severity", 0.12), ("Package", 0.26), ("Installed", 0.19), ("Fixed in", 0.19)], &items, 1000, "None found in this image.");
                    said(ui, "An id's link opens only when clicked.", TEXT_PLACEHOLDER());
                }
            }
        });
        if close {
            self.aqua.sel = None;
        }
    }

    // ---------- settings ----------

    /// Aqua's part of Settings > Special monitoring.
    pub(super) fn settings_aqua(&mut self, ui: &mut Ui) {
        ui.add_space(18.0);
        card(ui, |ui| {
            pg::panel(ui, "Aqua Security", "which images run in each namespace, and their vulnerabilities");
            let para = |ui: &mut Ui, t: &str| {
                ui.add(egui::Label::new(RichText::new(t).size(z(13.0)).color(TEXT_MUTED())).wrap());
            };
            let head = |ui: &mut Ui, t: &str| {
                ui.add_space(8.0);
                ui.label(RichText::new(t).size(z(13.5)).color(TEXT_DEFAULT()));
            };
            head(ui, "What you get");
            para(ui, "A page Aqua Security under Superpowers: per namespace the containers that run, their images and tags, and what Aqua found in each image: critical, high, medium and low vulnerabilities, when it was scanned, or that Aqua hasn't scanned it. A click on an image lists its vulnerabilities.");
            head(ui, "What you need");
            para(ui, "•  An Aqua console that this computer can reach (its own address, the one you log in to).");
            para(ui, "•  A user name and password that may look at images. A read-only role is enough. Single sign-on logins can't be used.");
            head(ui, "What to do");
            para(ui, "1.  Below, at your cluster: Use Aqua. Enter the console's address, such as https://aqua.example.com, and your user name.");
            para(ui, "2.  If your company signs its own certificates, add its certificate authority.");
            para(ui, "3.  Type the password and log in. It's kept in memory only and asked for again at the next start, unless you tick that the system's keychain keeps it.");
            para(ui, "4.  Open the page. Which containers run comes from the cluster; Aqua is only asked about their images. Kubedog starts no scan and changes nothing in Aqua.");
        });
        ui.add_space(10.0);
        let ctxs: Vec<String> = self.contexts.iter().map(|c| c.name.clone()).collect();
        if self.screenshot.is_some() && self.aqua.open.is_none() && std::env::var("KUBEDOG_SHOT_AQUA_FORM").is_ok() {
            self.aqua.open = self.prefs.aqua.keys().next().cloned();
            self.aqua.jump = true;
        }
        for c in ctxs {
            self.aqua_settings_card(ui, &c);
            ui.add_space(10.0);
        }
    }

    fn aqua_settings_card(&mut self, ui: &mut Ui, ctx: &str) {
        let set = self.prefs.aqua.get(ctx).cloned();
        let open = self.aqua.open.as_deref() == Some(ctx);
        if open && std::mem::take(&mut self.aqua.jump) {
            ui.scroll_to_cursor(Some(Align::TOP));
        }
        card(ui, |ui| {
            ui.horizontal(|ui| {
                let (d, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), Sense::hover());
                ui.painter().circle_filled(d.center(), 3.5, context_color(ctx));
                ui.label(RichText::new(ctx_label(ctx)).size(z(14.5)).color(TEXT_DEFAULT())).on_hover_text(ctx);
                match &set {
                    None => {
                        ui.label(RichText::new("Aqua off").size(z(12.5)).color(TEXT_SUBTLE()));
                    }
                    Some(c) if c.url.is_empty() => {
                        ui.label(RichText::new("Aqua not filled in yet").size(z(12.5)).color(TEXT_SUBTLE()));
                    }
                    // Its address: a click opens it in the browser, the icon copies it.
                    Some(c) => {
                        ui.label(RichText::new("Aqua at").size(z(12.5)).color(TEXT_SUBTLE()));
                        link::address(ui, &c.url, &c.url, true, link::Style::new(12.5));
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, if open { "Close" } else if set.is_some() { "Change" } else { "Use Aqua" }, false, false) {
                        self.aqua.open = if open { None } else { Some(ctx.to_string()) };
                    }
                    if set.is_some() && open {
                        if self.aqua.confirm_off.as_deref() == Some(ctx) {
                            if button(ui, "Really turn off", false, true) {
                                self.aqua_forget(ctx);
                                self.prefs.aqua.remove(ctx);
                                self.aqua.edit.remove(ctx);
                                self.aqua.confirm_off = None;
                                self.aqua.open = None;
                                self.save();
                            }
                        } else if button(ui, "Turn off", false, false) {
                            self.aqua.confirm_off = Some(ctx.to_string());
                        }
                    }
                });
            });
            if open {
                ui.add_space(8.0);
                self.aqua_form(ui, ctx);
            }
        });
    }

    fn aqua_form(&mut self, ui: &mut Ui, ctx: &str) {
        let saved = self.prefs.aqua.get(ctx).cloned().unwrap_or_default();
        let mut e = self.aqua.edit.remove(ctx).unwrap_or_else(|| saved.clone());
        let mut done = false;
        let field = |ui: &mut Ui, label: &str, add: &mut dyn FnMut(&mut Ui)| {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(egui::vec2(u(150.0), u(24.0)), Sense::hover());
                pg::label_at(ui, ui.painter(), r.left_center(), label, 13.0, TEXT_MUTED(), r.width());
                add(ui);
            });
        };
        let hint = |ui: &mut Ui, t: &str, col: Color32| {
            ui.horizontal(|ui| {
                ui.add_space(u(150.0) + 8.0);
                ui.add(egui::Label::new(RichText::new(t).size(z(11.5)).color(col)).wrap());
            });
        };
        field(ui, "Console address", &mut |ui| done |= ui.add(egui::TextEdit::singleline(&mut e.url).hint_text("https://aqua.example.com").desired_width(u(420.0))).lost_focus());
        if !e.url.is_empty() {
            if let Err(t) = check_url(&e.url) {
                hint(ui, &t, WARNING());
            }
        }
        field(ui, "User name", &mut |ui| done |= ui.add(egui::TextEdit::singleline(&mut e.user).desired_width(u(240.0))).lost_focus());
        hint(ui, "A user whose role may only look is enough, and safer.", TEXT_PLACEHOLDER());
        ui.add_space(6.0);
        // The certificate part is Grafana's, with this console's own key.
        let mut ca = grafana::Conf { ca: e.ca.clone(), shared: e.shared, ..Default::default() };
        if self.grafana_ca(ui, &format!("aqua|{ctx}"), &mut ca) {
            (e.ca, e.shared) = (ca.ca, ca.shared);
            done = true;
        }
        if done {
            e.user = e.user.trim().to_string();
            let mut ok = e.clone();
            ok.url = check_url(&e.url).unwrap_or_else(|_| saved.url.clone());
            if check_url(&e.url).is_ok() {
                e.url = ok.url.clone();
            }
            if ok != saved {
                if ok.binding() != saved.binding() {
                    self.aqua_forget(ctx);
                    ok.keep = false;
                    e.keep = false;
                }
                self.prefs.aqua.insert(ctx.to_string(), ok);
                self.save();
            }
        }
        self.aqua.edit.insert(ctx.to_string(), e);
        ui.add_space(8.0);
        if self.aqua_conf(ctx).is_none() {
            return;
        }
        if self.aqua_secret(ctx).is_none() || self.aqua.state.get(ctx).is_some_and(|a| a.logging_in) {
            self.aqua_login_row(ui, ctx);
            return;
        }
        let a = self.aqua.state.get(ctx);
        let (fail, regs) = (a.and_then(|a| a.fail.clone()), a.and_then(|a| a.registries.as_ref().map(|r| r.len())));
        let (mut out, mut go) = (false, false);
        ui.horizontal(|ui| {
            match (&fail, regs) {
                (Some(f), _) => {
                    ui.label(RichText::new(f.text()).color(DANGER()));
                }
                (None, Some(n)) => {
                    ui.label(RichText::new(format!("Logged in; Aqua has {}", many(n as i64, "registry").replace("registrys", "registries"))).color(SUCCESS()));
                }
                _ => {}
            }
            out = button(ui, "Log out", false, false);
            go = self.connected && self.active.iter().any(|c| c == ctx) && button(ui, "Open the page", true, false);
        });
        if out {
            self.aqua_forget(ctx);
        } else if go {
            self.set_view(View::Aqua);
        }
    }
}

/// A line with the way to Settings > Special monitoring; whether it was clicked.
fn settings_link(ui: &mut Ui, words: &str) -> bool {
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(words).size(z(12.5)).color(TEXT_SUBTLE()));
        ui.link(RichText::new("Settings > Special monitoring").size(z(12.5))).clicked()
    })
    .inner
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn image_names() {
        let i = parse_image("registry.example.com/shop/web:1.4.2").unwrap();
        assert_eq!((i.host.as_str(), i.repo.as_str(), i.tag.as_str(), i.digest.as_str()), ("registry.example.com", "shop/web", "1.4.2", ""));
        let i = parse_image("nginx").unwrap();
        assert_eq!((i.host.as_str(), i.repo.as_str(), i.tag.as_str()), ("docker.io", "library/nginx", "latest"));
        let i = parse_image("docker.io/shop/api:2").unwrap();
        assert_eq!((i.host.as_str(), i.repo.as_str()), ("docker.io", "shop/api"));
        let i = parse_image("index.docker.io/library/redis:7").unwrap();
        assert_eq!((i.host.as_str(), i.repo.as_str(), i.tag.as_str()), ("docker.io", "library/redis", "7"));
        let i = parse_image("localhost:5000/web:1").unwrap();
        assert_eq!((i.host.as_str(), i.repo.as_str(), i.tag.as_str()), ("localhost:5000", "web", "1"));
        let i = parse_image("registry.example.com:8443/shop/web@sha256:abc123").unwrap();
        assert_eq!((i.host.as_str(), i.tag.as_str(), i.digest.as_str()), ("registry.example.com:8443", "", "sha256:abc123"));
        let i = parse_image("registry.example.com/shop/web:1.4.2@sha256:abc").unwrap();
        assert_eq!((i.tag.as_str(), i.digest.as_str()), ("1.4.2", "sha256:abc"));
        for bad in ["", "a b", "Shop/Web:1", "registry.example.com/../x:1", "web:1:2", "x:t\u{0}"] {
            assert!(parse_image(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn registries_and_paths() {
        let regs = registries(&json!([
            {"name": "Docker Hub", "type": "HUB", "url": "https://docker.io", "prefixes": []},
            {"name": "shop-registry", "type": "V2", "url": "https://registry.example.com/", "prefixes": ["registry.example.com"]},
            {"name": "team", "type": "V2", "url": "https://registry.example.com", "prefixes": ["registry.example.com/team"]},
            {"type": "V2", "url": "https://nameless.example.com"}
        ]));
        assert_eq!(regs.len(), 3);
        let names = |s: &str| registries_for(&regs, &parse_image(s).unwrap()).iter().map(|r| r.name.clone()).collect::<Vec<_>>();
        assert_eq!(names("nginx:1.25"), vec!["Docker Hub"]);
        // Two registries for one host: both are asked, until one has the image.
        assert_eq!(names("registry.example.com/shop/web:1.4.2"), vec!["shop-registry", "team"]);
        assert_eq!(names("registry.example.com/team/api:3"), vec!["team", "shop-registry"]);
        assert!(names("other.example.org/x:1").is_empty());
        // A prefix only matches whole parts.
        assert_eq!(names("registry.example.com/teamwork/x:1"), vec!["shop-registry", "team"]);
        assert_eq!(registries(&json!({"result": [{"name": "r", "url": "r.example.com"}]}))[0].prefixes, vec!["r.example.com"]);
        assert_eq!(image_path("shop registry", "shop/web", "1.4.2"), "/api/v2/images/shop%20registry/shop/web/1.4.2");
        assert_eq!(image_path("r", "a/b?c", "1#2"), "/api/v2/images/r/a/b%3Fc/1%232");
        assert_eq!(repo_names(&parse_image("nginx:1").unwrap()), vec!["library/nginx", "nginx"]);
        assert_eq!(repo_names(&parse_image("registry.example.com/library/x:1").unwrap()), vec!["library/x"]);
    }

    #[test]
    fn verdicts_and_vulnerabilities() {
        let v = verdict(&json!({"registry": "shop-registry", "name": "shop/web:1.4.2", "repository": "shop/web", "tag": "1.4.2", "crit_vulns": 2, "high_vulns": 5, "med_vulns": 7, "low_vulns": "1", "neg_vulns": 3, "scan_status": "finished", "scan_date": "2026-12-01T10:00:00Z", "disallowed": false}), "x").unwrap();
        assert_eq!((v.registry.as_str(), v.critical, v.high, v.medium, v.low, v.negligible), ("shop-registry", 2, 5, 7, 1, 3));
        assert_eq!(v.scanned, kube::parse_time("2026-12-01T10:00:00Z"));
        let (t, w) = verdict_words(Some(&Ok(Known::Found(v.clone()))));
        assert_eq!((t, w.as_str()), (Tone::Danger, "2 critical, 5 high, 7 medium, 1 low"));
        let clean = Verdict { status: "finished".into(), ..Default::default() };
        assert_eq!(verdict_words(Some(&Ok(Known::Found(clean)))), (Tone::Success, "no vulnerabilities found".into()));
        let pending = Verdict { status: "pending".into(), ..Default::default() };
        assert_eq!(verdict_words(Some(&Ok(Known::Found(pending)))).1, "in Aqua, scan pending");
        assert_eq!(verdict_words(Some(&Ok(Known::Unknown("x".into())))).1, "not scanned by Aqua");
        assert_eq!(verdict_words(None).0, Tone::Muted);
        assert!(verdict(&json!({}), "x").is_none());
        assert!(verdict(&json!(null), "x").is_none());
        let l = vulns(&json!({"count": 3, "result": [
            {"name": "CVE-2099-0002", "aqua_severity": "medium", "resource": {"name": "libz", "version": "1.2"}, "fix_version": ""},
            {"name": "CVE-2099-0001", "aqua_severity": "critical", "resource": {"name": "libssl", "version": "3.0.1"}, "fix_version": "3.0.9"},
            {"name": "", "aqua_severity": "high"},
            {"vulnerability_name": "GHSA-xxxx-0000", "severity": "HIGH", "resource_name": "left-pad", "installed_version": "0.1", "fixed_version": "0.2"}
        ]}));
        assert_eq!(l.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), vec!["CVE-2099-0001", "GHSA-xxxx-0000", "CVE-2099-0002"]);
        assert_eq!((l[0].package.as_str(), l[0].installed.as_str(), l[0].fixed.as_str()), ("libssl", "3.0.1", "3.0.9"));
        assert_eq!((l[1].severity.as_str(), l[1].fixed.as_str()), ("high", "0.2"));
        assert_eq!(vuln_url("CVE-2099-0001").as_deref(), Some("https://nvd.nist.gov/vuln/detail/CVE-2099-0001"));
        assert!(vuln_url("GHSA-xxxx-0000").is_none() && vuln_url("CVE-2099-1/../x").is_none());
    }

    #[test]
    fn what_runs() {
        let pod = |ns: &str, name: &str, phase: &str, cs: &[(&str, &str)]| json!({"metadata": {"namespace": ns, "name": name}, "status": {"phase": phase}, "spec": {"containers": cs.iter().map(|c| json!({"name": c.0, "image": c.1})).collect::<Vec<_>>()}});
        let pods = [
            pod("shop", "web-1", "Running", &[("web", "registry.example.com/shop/web:1.4.2"), ("proxy", "envoy:1")]),
            pod("shop", "web-2", "Running", &[("web", "registry.example.com/shop/web:1.4.2"), ("proxy", "envoy:1")]),
            pod("shop", "job-1", "Succeeded", &[("job", "registry.example.com/shop/job:1")]),
            pod("blog", "db-0", "Pending", &[("db", "postgres:16")]),
        ];
        let r = running(&pods.iter().collect::<Vec<_>>());
        assert_eq!(r.iter().map(|x| (x.ns.as_str(), x.image.as_str())).collect::<Vec<_>>(), vec![("blog", "postgres:16"), ("shop", "envoy:1"), ("shop", "registry.example.com/shop/web:1.4.2")]);
        assert_eq!(where_words(&r[2]), "web in 2 pods");
        assert_eq!(where_words(&r[0]), "db in db-0");
    }

    #[test]
    fn settings_hold_no_secret() {
        let c = Conf { url: "https://aqua.example.com".into(), user: "me".into(), keep: true, ..Default::default() };
        assert_eq!(Conf::from_json(&c.json()), c);
        assert!(!c.json().to_string().contains("password"));
        assert!(c.complete());
        assert!(!Conf { user: String::new(), ..c.clone() }.complete());
        assert!(!Conf { url: "http://aqua.example.com".into(), ..c.clone() }.complete());
        assert!(Conf { url: "http://127.0.0.1:8080".into(), ..c.clone() }.complete());
        // A new address or user is a new login.
        assert_ne!(c.binding(), Conf { url: "https://other.example.com".into(), ..c.clone() }.binding());
        assert_ne!(c.binding(), Conf { user: "you".into(), ..c.clone() }.binding());
        assert_eq!(check_url("").unwrap_err(), "Enter the address of the Aqua console.");
    }

    /// A stand-in console on 127.0.0.1: answers what a real one would, and keeps what it was asked.
    fn stand_in(token_ok: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(vec![]));
        let log = seen.clone();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut buf = vec![];
                let mut b = [0u8; 4096];
                loop {
                    match s.read(&mut b) {
                        Ok(n) if n > 0 => buf.extend_from_slice(&b[..n]),
                        _ => break,
                    }
                    let t = String::from_utf8_lossy(&buf);
                    if let Some(h) = t.find("\r\n\r\n") {
                        let len = t[..h].lines().find_map(|l| l.to_lowercase().strip_prefix("content-length: ").and_then(|x| x.trim().parse::<usize>().ok())).unwrap_or(0);
                        if buf.len() >= h + 4 + len {
                            break;
                        }
                    }
                }
                let text = String::from_utf8_lossy(&buf).to_string();
                log.lock().unwrap().push(text.clone());
                let first = text.lines().next().unwrap_or("").to_string();
                let auth = text.lines().find_map(|l| l.to_lowercase().strip_prefix("authorization: ").map(String::from)).unwrap_or_default();
                let (code, body) = if first.starts_with("POST /api/v1/login ") {
                    if text.contains(r#""id":"me""#) && text.contains(r#""password":"s3cret""#) { ("200 OK", format!(r#"{{"token":"{token_ok}","user":{{"id":"me"}}}}"#)) } else { ("401 Unauthorized", r#"{"message":"bad"}"#.into()) }
                } else if auth != format!("bearer {token_ok}") {
                    ("401 Unauthorized", "{}".into())
                } else if first.starts_with("GET /api/v1/registries ") {
                    ("200 OK", r#"[{"name":"Docker Hub","type":"HUB","url":"https://docker.io"},{"name":"shop registry","type":"V2","url":"https://registry.example.com"}]"#.into())
                } else if first.starts_with("GET /api/v2/images/shop%20registry/shop/web/1.4.2/vulnerabilities") {
                    ("200 OK", r#"{"count":1,"page":1,"pagesize":500,"result":[{"name":"CVE-2099-1234","aqua_severity":"critical","resource":{"name":"libssl","version":"3.0.1"},"fix_version":"3.0.9"}]}"#.into())
                } else if first.starts_with("GET /api/v2/images/shop%20registry/shop/web/1.4.2 ") {
                    ("200 OK", r#"{"registry":"shop registry","name":"shop/web:1.4.2","repository":"shop/web","tag":"1.4.2","crit_vulns":1,"high_vulns":0,"med_vulns":2,"low_vulns":0,"scan_status":"finished","scan_date":"2026-12-01T10:00:00Z"}"#.into())
                } else {
                    ("404 Not Found", r#"{"message":"not found"}"#.into())
                };
                let _ = s.write_all(format!("HTTP/1.1 {code}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        (format!("http://127.0.0.1:{port}"), seen)
    }

    #[test]
    fn talks_to_a_stand_in() {
        let (url, seen) = stand_in("tok-1");
        let conf = Conf { url, user: "me".into(), ..Default::default() };
        let pw = Secret("s3cret".into());
        let s = Session { client: Client::new(&conf).ok().unwrap(), user: "me".into(), pw: &pw, token: Arc::default() };
        let regs = s.registries().unwrap();
        assert_eq!(regs.len(), 2);
        match s.image(&regs, "registry.example.com/shop/web:1.4.2").unwrap() {
            Known::Found(v) => assert_eq!((v.critical, v.medium, v.registry.as_str()), (1, 2, "shop registry")),
            k => panic!("{k:?}"),
        }
        assert_eq!(s.image(&regs, "registry.example.com/shop/api:9").unwrap(), Known::Unknown("Aqua doesn't have it".into()));
        assert!(matches!(s.image(&regs, "other.example.org/x:1").unwrap(), Known::Unknown(w) if w.contains("other.example.org")));
        let Known::Found(v) = s.image(&regs, "registry.example.com/shop/web:1.4.2").unwrap() else { panic!() };
        let l = s.vulns("registry.example.com/shop/web:1.4.2", &v).unwrap();
        assert_eq!((l.len(), l[0].id.as_str(), l[0].fixed.as_str()), (1, "CVE-2099-1234", "3.0.9"));
        let asked = seen.lock().unwrap().clone();
        // One login, then only GETs; the password only in the login, the token never in a path.
        assert_eq!(asked.iter().filter(|r| r.starts_with("POST ")).count(), 1);
        assert!(asked.iter().filter(|r| !r.starts_with("POST /api/v1/login ")).all(|r| r.starts_with("GET ") && !r.contains("s3cret")));
        // A wrong password: refused as a login, and the error doesn't hold it.
        let bad = Secret("wrong-sesame".into());
        let s2 = Session { client: Client::new(&conf).ok().unwrap(), user: "me".into(), pw: &bad, token: Arc::default() };
        let e = s2.registries().unwrap_err();
        assert!(matches!(e, Fail::Login(_)) && !format!("{e:?}").contains("sesame"));
        // An expired token: logged in again once, with the password in memory.
        let s3 = Session { client: Client::new(&conf).ok().unwrap(), user: "me".into(), pw: &pw, token: Arc::new(Mutex::new(Some("old".into()))) };
        assert!(s3.registries().is_ok());
        assert_eq!(s3.token.lock().unwrap().as_deref(), Some("tok-1"));
        // Plain http only to this computer.
        assert!(Client::new(&Conf { url: "http://aqua.example.com".into(), ..conf.clone() }).is_err());
    }
}
