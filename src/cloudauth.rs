//! Signing in to AWS (EKS) and Google Cloud (GKE) without their programs: tokens, sign-ins and the list of a
//! person's clusters. No drawing here. Every request goes through `Ask`, to one of the clouds' own fixed hosts
//! (`host_ok`); tests hand in an `Ask` of their own, so nothing here can be pointed elsewhere from outside.
//! Nothing is created or changed in a cloud: listing, describing and signing in only.

use ring::{digest, hmac};
use serde_json::{json, Value};

// ---------------------------------------------------------------- small tools

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn sha256(b: &[u8]) -> String {
    hex(digest::digest(&digest::SHA256, b).as_ref())
}

fn hmac256(key: &[u8], msg: &[u8]) -> Vec<u8> {
    hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), msg).as_ref().to_vec()
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
const B64_URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn b64_with(b: &[u8], abc: &[u8; 64], pad: bool) -> String {
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(abc[(n >> 18) as usize & 63] as char);
        out.push(abc[(n >> 12) as usize & 63] as char);
        if c.len() > 1 {
            out.push(abc[(n >> 6) as usize & 63] as char);
        } else if pad {
            out.push('=');
        }
        if c.len() > 2 {
            out.push(abc[n as usize & 63] as char);
        } else if pad {
            out.push('=');
        }
    }
    out
}

/// Base64 for web addresses, without the filling at the end.
pub fn b64_url(b: &[u8]) -> String {
    b64_with(b, B64_URL, false)
}

/// Plain base64 read back (white space skipped). None when it isn't base64.
pub fn b64_read(s: &str) -> Option<Vec<u8>> {
    let mut out = vec![];
    let (mut n, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        let v = B64.iter().position(|x| *x == c).or_else(|| B64_URL.iter().position(|x| *x == c))? as u32;
        n = n << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((n >> bits) as u8);
        }
    }
    Some(out)
}

/// As AWS wants a value written in an address: everything but letters, digits and `-_.~` as %XX.
pub fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Seconds since 1970 as (2026, 12, 2, 13, 5, 59), in UTC.
pub fn civil(t: i64) -> (i64, i64, i64, i64, i64, i64) {
    let (days, rest) = (t.div_euclid(86400), t.rem_euclid(86400));
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    (yoe + era * 400 + i64::from(m <= 2), m, d, rest / 3600, rest % 3600 / 60, rest % 60)
}

/// "20261202T130559Z".
fn amz_date(t: i64) -> String {
    let (y, mo, d, h, mi, s) = civil(t);
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}Z")
}

/// "2026-12-02T13:05:59Z".
pub fn rfc3339(t: i64) -> String {
    let (y, mo, d, h, mi, s) = civil(t);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

pub fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

// ---------------------------------------------------------------- requests

/// One request to a cloud. `body` None is a GET.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Req {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

/// Sends a request and gives (status, text). Errors are in Kubedog's words and hold nothing of the request.
pub type Ask<'a> = &'a dyn Fn(&Req) -> Result<(u16, String), String>;

/// A region as AWS writes them (`eu-west-1`, `us-gov-west-1`): only that goes into a host name.
pub fn china_region(r: &str) -> bool {
    matches!(r, "cn-north-1" | "cn-northwest-1")
}

fn aws_host(service: &str, region: &str) -> String {
    let suffix = if china_region(region) { "amazonaws.com.cn" } else { "amazonaws.com" };
    format!("{service}.{region}.{suffix}")
}

pub fn region_ok(r: &str) -> bool {
    if china_region(r) { return true; }
    let parts: Vec<&str> = r.split('-').collect();
    (3..=4).contains(&parts.len()) && r.len() <= 20 && parts[..parts.len() - 1].iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_lowercase())) && parts.last().is_some_and(|p| p.len() == 1 && p.bytes().all(|b| b.is_ascii_digit())) && !r.starts_with("cn-")
}

/// A cluster name as EKS and GKE allow them.
pub fn name_ok(n: &str) -> bool {
    !n.is_empty() && n.len() <= 100 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A Google project id: lower-case letters, digits and hyphens (older ones also `:` and `.` for a domain).
pub fn project_ok(p: &str) -> bool {
    (4..=63).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b':')) && p.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
}

/// A Google location (`europe-west4`, `europe-west4-a`).
pub fn location_ok(l: &str) -> bool {
    !l.is_empty() && l.len() <= 40 && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Whether a host is one of the clouds' own that Kubedog talks to. Everything else is refused before it's asked.
pub fn host_ok(host: &str) -> bool {
    if matches!(host, "oauth2.googleapis.com" | "container.googleapis.com" | "cloudresourcemanager.googleapis.com") {
        return true;
    }
    if let Some(region) = host.strip_prefix("portal.sso.").and_then(|h|h.strip_suffix(".api.amazonwebservices.com.cn")) {
        return china_region(region);
    }
    if let Some(rest) = host.strip_suffix(".amazonaws.com.cn") {
        return ["sts.", "eks.", "oidc."].iter().any(|pre| rest.strip_prefix(pre).is_some_and(china_region));
    }
    let Some(rest) = host.strip_suffix(".amazonaws.com") else { return false };
    ["sts.", "eks.", "oidc.", "portal.sso."].iter().any(|pre| rest.strip_prefix(pre).is_some_and(|r| region_ok(r) && !china_region(r)))
}

fn host_of(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    (!host.contains('@') && !host.contains(':')).then_some(host)
}

/// The real way out: HTTPS, certificates checked, no redirects, the environment's proxy, and only to `host_ok`.
pub fn ask(r: &Req) -> Result<(u16, String), String> {
    let host = host_of(&r.url).filter(|h| host_ok(h)).ok_or("That isn't an address of AWS or Google that Kubedog talks to.")?;
    let agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(std::time::Duration::from_secs(8)))
        .timeout_global(Some(std::time::Duration::from_secs(20)))
        .user_agent("Kubedog")
        .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
        .build()
        .new_agent();
    let fail = |_| format!("{host} can't be reached from this computer.");
    let mut resp = match &r.body {
        Some(b) => {
            let mut q = agent.post(&r.url);
            for (k, v) in &r.headers {
                q = q.header(k, v);
            }
            q.send(b.as_str()).map_err(fail)?
        }
        None => {
            let mut q = agent.get(&r.url);
            for (k, v) in &r.headers {
                q = q.header(k, v);
            }
            q.call().map_err(fail)?
        }
    };
    let status = resp.status().as_u16();
    let text = resp.body_mut().with_config().limit(4 * 1024 * 1024).read_to_string().map_err(|_| format!("The answer of {host} couldn't be read."))?;
    Ok((status, text))
}

/// What a cloud's refusal means, in Kubedog's words. The cloud's own text isn't passed on: it may name accounts.
fn refused(what: &str, status: u16) -> String {
    match status {
        401 | 403 => format!("{what}: the login was refused, or it may not do this ({status})."),
        404 => format!("{what}: not found (404)."),
        429 => format!("{what}: asked too often, try again in a moment (429)."),
        s if s >= 500 => format!("{what}: the cloud has a problem of its own ({s})."),
        s => format!("{what}: refused ({s})."),
    }
}

// ---------------------------------------------------------------- AWS: signing

/// Keys of an AWS login. `token` belongs to keys that last a while (a role, a browser sign-in).
#[derive(Clone, PartialEq, Default)]
pub struct Keys {
    pub id: String,
    pub secret: String,
    pub token: Option<String>,
    /// When they end (seconds since 1970); None for keys that don't.
    pub until: Option<i64>,
}

impl std::fmt::Debug for Keys {
    // Never the secret, wherever this is printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Keys(…)")
    }
}

fn signing_key(secret: &str, date: &str, region: &str, service: &str) -> Vec<u8> {
    let k = hmac256(format!("AWS4{secret}").as_bytes(), date.as_bytes());
    let k = hmac256(&k, region.as_bytes());
    let k = hmac256(&k, service.as_bytes());
    hmac256(&k, b"aws4_request")
}

/// AWS's signature (version 4) over a request written out their way. `query` and `headers` as (name, value), the
/// headers' names in lower case; both are sorted here.
fn signature(keys: &Keys, t: i64, region: &str, service: &str, method: &str, path: &str, query: &[(String, String)], headers: &[(String, String)], payload_hash: &str) -> (String, String) {
    let (amz, date) = (amz_date(t), amz_date(t)[..8].to_string());
    let mut q: Vec<String> = query.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect();
    q.sort();
    let mut h: Vec<(String, String)> = headers.iter().map(|(k, v)| (k.to_lowercase(), v.trim().to_string())).collect();
    h.sort();
    let signed = h.iter().map(|x| x.0.as_str()).collect::<Vec<_>>().join(";");
    let canonical = format!("{method}\n{path}\n{}\n{}\n{signed}\n{payload_hash}", q.join("&"), h.iter().map(|(k, v)| format!("{k}:{v}\n")).collect::<String>());
    let scope = format!("{date}/{region}/{service}/aws4_request");
    let to_sign = format!("AWS4-HMAC-SHA256\n{amz}\n{scope}\n{}", sha256(canonical.as_bytes()));
    (hex(&hmac256(&signing_key(&keys.secret, &date, region, service), to_sign.as_bytes())), signed)
}

/// An address that carries its own signature (a "presigned" one), valid for `expires` seconds.
fn presigned(keys: &Keys, t: i64, region: &str, service: &str, host: &str, path: &str, query: &[(&str, &str)], more_headers: &[(&str, &str)], expires: u32, payload_hash: &str) -> String {
    let mut headers: Vec<(String, String)> = vec![("host".into(), host.into())];
    headers.extend(more_headers.iter().map(|(k, v)| (k.to_string(), v.to_string())));
    let mut names: Vec<String> = headers.iter().map(|h| h.0.to_lowercase()).collect();
    names.sort();
    let mut q: Vec<(String, String)> = query.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    q.push(("X-Amz-Algorithm".into(), "AWS4-HMAC-SHA256".into()));
    q.push(("X-Amz-Credential".into(), format!("{}/{}/{region}/{service}/aws4_request", keys.id, &amz_date(t)[..8])));
    q.push(("X-Amz-Date".into(), amz_date(t)));
    q.push(("X-Amz-Expires".into(), expires.to_string()));
    if let Some(tok) = &keys.token {
        q.push(("X-Amz-Security-Token".into(), tok.clone()));
    }
    q.push(("X-Amz-SignedHeaders".into(), names.join(";")));
    let (sig, _) = signature(keys, t, region, service, "GET", path, &q, &headers, payload_hash);
    let mut parts: Vec<String> = q.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect();
    parts.sort();
    format!("https://{host}{path}?{}&X-Amz-Signature={sig}", parts.join("&"))
}

/// A request with AWS's signature in its `Authorization` header.
fn signed(keys: &Keys, t: i64, region: &str, service: &str, host: &str, path: &str, query: &[(&str, &str)], body: Option<(&str, &str)>) -> Req {
    let payload = sha256(body.map(|b| b.1).unwrap_or("").as_bytes());
    let mut headers: Vec<(String, String)> = vec![("host".into(), host.into()), ("x-amz-date".into(), amz_date(t))];
    if let Some((kind, _)) = body {
        headers.push(("content-type".into(), kind.into()));
    }
    if let Some(tok) = &keys.token {
        headers.push(("x-amz-security-token".into(), tok.clone()));
    }
    let q: Vec<(String, String)> = query.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
    let (sig, names) = signature(keys, t, region, service, if body.is_some() { "POST" } else { "GET" }, path, &q, &headers, &payload);
    let auth = format!("AWS4-HMAC-SHA256 Credential={}/{}/{region}/{service}/aws4_request, SignedHeaders={names}, Signature={sig}", keys.id, &amz_date(t)[..8]);
    let mut parts: Vec<String> = q.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect();
    parts.sort();
    let mut out: Vec<(String, String)> = headers.into_iter().filter(|h| h.0 != "host").collect();
    out.push(("authorization".into(), auth));
    Req { url: format!("https://{host}{path}{}{}", if parts.is_empty() { "" } else { "?" }, parts.join("&")), headers: out, body: body.map(|b| b.1.to_string()) }
}

/// How long EKS takes such a token, less a minute to be on the safe side.
pub const EKS_TOKEN_SECS: i64 = 14 * 60;

/// The token EKS takes: a signed "who am I" address for AWS, bound to the cluster's name. Made on this computer;
/// nothing is asked over the network.
pub fn eks_token(keys: &Keys, region: &str, cluster: &str, t: i64) -> Result<String, String> {
    if !region_ok(region) || !name_ok(cluster) {
        return Err("The region or the cluster's name isn't one AWS would give.".into());
    }
    let host = aws_host("sts", region);
    let url = presigned(keys, t, region, "sts", &host, "/", &[("Action", "GetCallerIdentity"), ("Version", "2011-06-15")], &[("x-k8s-aws-id", cluster)], 60, &sha256(b""));
    Ok(format!("k8s-aws-v1.{}", b64_url(url.as_bytes())))
}

/// What kubectl expects from a login helper on its output.
pub fn exec_credential(token: &str, until: i64) -> String {
    json!({ "kind": "ExecCredential", "apiVersion": "client.authentication.k8s.io/v1", "spec": {}, "status": { "expirationTimestamp": rfc3339(until), "token": token } }).to_string()
}

// ---------------------------------------------------------------- AWS: profiles on the computer

/// A profile from `~/.aws`, as far as Kubedog can use it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Profile {
    pub name: String,
    pub region: String,
    pub how: How,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum How {
    /// Keys written in the file.
    Keys(Keys),
    /// "Act as this role", with the keys of another profile.
    Role { arn: String, source: String },
    WebIdentity { arn: String, file: String },
    /// AWS's sign-in in the browser.
    Sso { start_url: String, sso_region: String, account: String, role: String },
    /// Something Kubedog doesn't do; why, in words.
    No(String),
    #[default]
    Empty,
}

/// The sections of an AWS file: `[name]` and `key = value` lines.
fn ini(text: &str) -> Vec<(String, Vec<(String, String)>)> {
    let mut out: Vec<(String, Vec<(String, String)>)> = vec![];
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('#') || line.starts_with(';') || line.is_empty() {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            out.push((name.trim().to_string(), vec![]));
        } else if let (Some((k, v)), Some(last)) = (line.split_once('='), out.last_mut()) {
            last.1.push((k.trim().to_lowercase(), v.trim().to_string()));
        }
    }
    out
}

/// The profiles of `~/.aws/config` and `~/.aws/credentials` together, by name.
pub fn profiles(config: &str, credentials: &str) -> Vec<Profile> {
    let (config, credentials) = (ini(config), ini(credentials));
    let sessions: Vec<&(String, Vec<(String, String)>)> = config.iter().filter(|s| s.0.starts_with("sso-session ")).collect();
    let mut names: Vec<String> = vec![];
    for (n, _) in &credentials {
        names.push(n.clone());
    }
    for (n, _) in &config {
        if let Some(n) = n.strip_prefix("profile ").map(str::trim).or((n == "default").then_some("default")) {
            names.push(n.to_string());
        }
    }
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|name| {
            let get = |key: &str| -> Option<String> {
                let from = |list: &[(String, Vec<(String, String)>)], section: &str| list.iter().filter(|s| s.0 == section).find_map(|s| s.1.iter().find(|kv| kv.0 == key).map(|kv| kv.1.clone()));
                from(&credentials, &name).or_else(|| from(&config, &format!("profile {name}"))).or_else(|| if name == "default" { from(&config, "default") } else { None }).filter(|v| !v.is_empty())
            };
            let how = if let (Some(id), Some(secret)) = (get("aws_access_key_id"), get("aws_secret_access_key")) {
                How::Keys(Keys { id, secret, token: get("aws_session_token"), until: None })
            } else if let Some(arn) = get("role_arn") {
                match (get("source_profile"),get("web_identity_token_file")) {
                    (None,Some(file))=>How::WebIdentity{arn,file},
                    (Some(_),Some(_))=>How::No("choose either source_profile or web_identity_token_file".into()),
                    (Some(source),None) => How::Role { arn, source },
                    (None,None) => How::No("this role has no supported source profile or web identity file".into()),
                }
            } else if let (Some(account), Some(role)) = (get("sso_account_id"), get("sso_role_name")) {
                let session = get("sso_session").and_then(|s| sessions.iter().find(|x| x.0 == format!("sso-session {s}")));
                let of = |key: &str| session.and_then(|s| s.1.iter().find(|kv| kv.0 == key).map(|kv| kv.1.clone())).or_else(|| get(key));
                match (of("sso_start_url"), of("sso_region")) {
                    (Some(start_url), Some(sso_region)) => How::Sso { start_url, sso_region, account, role },
                    _ => How::No("its browser sign-in has no address or region".into()),
                }
            } else if get("credential_process").is_some() {
                How::No("it gets its keys from a program (credential_process), which Kubedog doesn't start".into())
            } else {
                How::No("it has no keys, role or browser sign-in".into())
            };
            Profile { region: get("region").unwrap_or_default(), name, how }
        })
        .collect()
}

/// Where AWS keeps its two files, as the environment says or in the home folder.
pub fn aws_files(home: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
    // In tests only the folder handed in is read, whatever the environment of who runs them says.
    let or = |var: &str, name: &str| std::env::var(var).ok().filter(|s| !s.is_empty() && !cfg!(test)).map(std::path::PathBuf::from).unwrap_or_else(|| home.join(".aws").join(name));
    (or("AWS_CONFIG_FILE", "config"), or("AWS_SHARED_CREDENTIALS_FILE", "credentials"))
}

/// Reads the profiles of this computer. Reading only; an absent file is an empty one.
pub fn read_profiles(home: &std::path::Path) -> Vec<Profile> {
    let (config, credentials) = aws_files(home);
    profiles(&std::fs::read_to_string(config).unwrap_or_default(), &std::fs::read_to_string(credentials).unwrap_or_default())
}

fn between<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let rest = text.split_once(&format!("<{tag}>"))?.1;
    Some(rest.split_once(&format!("</{tag}>"))?.0.trim())
}

/// "2026-12-02T13:05:59Z" as seconds since 1970.
pub fn read_time(s: &str) -> Option<i64> {
    let n: Vec<i64> = s.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).take(6).filter_map(|p| p.parse().ok()).collect();
    let [y, m, d, h, mi, sec] = n[..] else { return None };
    let (y2, m2) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2.rem_euclid(400);
    let doy = (153 * m2 + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some((era * 146097 + doe - 719468) * 86400 + h * 3600 + mi * 60 + sec)
}

/// Takes a role with the keys of another login ("act as this role"): keys that last an hour.
pub fn assume_role(ask: Ask, keys: &Keys, region: &str, arn: &str, t: i64) -> Result<Keys, String> {
    if !region_ok(region) {
        return Err("The region isn't one AWS would give.".into());
    }
    if !arn.starts_with("arn:aws") || arn.len() > 2048 || !arn.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("The role's name (role_arn) isn't one AWS would give.".into());
    }
    let body = format!("Action=AssumeRole&Version=2011-06-15&RoleArn={}&RoleSessionName=kubedog", enc(arn));
    let req = signed(keys, t, region, "sts", &aws_host("sts", region), "/", &[], Some(("application/x-www-form-urlencoded; charset=utf-8", &body)));
    let (status, text) = ask(&req)?;
    role_answer(status,&text)
}

fn role_answer(status:u16,text:&str)->Result<Keys,String>{
    if status != 200 {
        return Err(refused("Taking the role", status));
    }
    match (between(&text, "AccessKeyId"), between(&text, "SecretAccessKey"), between(&text, "SessionToken")) {
        (Some(id), Some(secret), Some(token)) => Ok(Keys { id: id.into(), secret: secret.into(), token: Some(token.into()), until: between(&text, "Expiration").and_then(read_time) }),
        _ => Err("Taking the role: AWS's answer holds no keys.".into()),
    }
}

// A profile must never turn an arbitrary local file into a request body.
fn web_role(ask:Ask,home:&std::path::Path,region:&str,arn:&str,file:&str)->Result<Keys,String>{
    use std::io::Read;
    let partition=if china_region(region){"aws-cn"}else if region.starts_with("us-gov-"){"aws-us-gov"}else{"aws"};
    let prefix=format!("arn:{partition}:iam::");
    if !region_ok(region) || arn.len()>2048 || !arn.strip_prefix(&prefix).and_then(|v|v.split_once(":role/")).is_some_and(|(account,role)|account.len()==12 && account.bytes().all(|b|b.is_ascii_digit()) && !role.is_empty() && role.bytes().all(|b|b.is_ascii_alphanumeric() || b"+=,.@_-/".contains(&b))){
        return Err("Check the web identity role and region.".into())
    }
    let dir=home.join(".aws").join("web-identity");
    let path=if let Some(rest)=file.strip_prefix("~/"){home.join(rest)}else{std::path::PathBuf::from(file)};
    let invalid="Use a regular token file directly under ~/.aws/web-identity/.";
    if path.parent()!=Some(dir.as_path()) || !path.symlink_metadata().is_ok_and(|m|m.is_file()) || !dir.symlink_metadata().is_ok_and(|m|m.is_dir()){
        return Err(invalid.into())
    }
    let mut raw=String::new();
    std::fs::File::open(path).and_then(|f|f.take(20002).read_to_string(&mut raw)).map_err(|_|invalid.to_string())?;
    let token=raw.trim();
    if raw.len()>=20002 || token.len()>20000 || token.split('.').count()!=3 || !token.split('.').all(|part|!part.is_empty() && part.bytes().all(|b|b.is_ascii_alphanumeric() || b"-_".contains(&b))){
        return Err("Expected an OIDC token in the web identity file.".into())
    }
    let req=Req{url:format!("https://{}/",aws_host("sts",region)),headers:vec![("content-type".into(),"application/x-www-form-urlencoded".into())],body:Some(format!("Action=AssumeRoleWithWebIdentity&Version=2011-06-15&RoleSessionName=kubedog&RoleArn={}&WebIdentityToken={}",enc(arn),enc(token)))};
    let (status,response)=ask(&req).map_err(|_|"Could not reach AWS for web identity sign-in.")?;
    role_answer(status,&response)
}

// ---------------------------------------------------------------- AWS: sign-in in the browser (IAM Identity Center)

/// What a browser sign-in gave: kept in the keychain, never elsewhere.
#[derive(Clone, PartialEq, Default)]
pub struct Sso {
    pub sso_region: String,
    pub start_url: String,
    pub client_id: String,
    pub client_secret: String,
    pub access: String,
    pub access_until: i64,
    pub refresh: Option<String>,
}

impl Sso {
    pub fn json(&self) -> Value {
        json!({ "sso_region": self.sso_region, "start_url": self.start_url, "client_id": self.client_id, "client_secret": self.client_secret, "access": self.access, "access_until": self.access_until, "refresh": self.refresh })
    }

    pub fn from_json(v: &Value) -> Option<Sso> {
        let s = |k: &str| v[k].as_str().map(String::from);
        Some(Sso { sso_region: s("sso_region")?, start_url: s("start_url")?, client_id: s("client_id")?, client_secret: s("client_secret")?, access: s("access")?, access_until: v["access_until"].as_i64()?, refresh: s("refresh") })
    }
}

/// The start of a browser sign-in: what the person types on AWS's page, and what Kubedog asks with meanwhile.
#[derive(Clone, PartialEq, Default)]
pub struct Device {
    pub login_id:String,
    pub client_id: String,
    pub client_secret: String,
    pub device_code: String,
    pub user_code: String,
    /// AWS's page, with the code filled in.
    pub page: String,
    pub interval: u64,
    pub until: i64,
}

/// A start address of AWS's sign-in: `https://<name>.awsapps.com/start` and the like. It's only sent to AWS, but
/// a typed one is still checked for its shape.
fn china_portal(host:&str)->bool {
    host.ends_with(".awsapps.cn") || host.ends_with(".amazonaws.cn") || host.ends_with(".amazonaws.com.cn")
}
pub fn start_url_ok(u: &str) -> bool {
    host_of(u).is_some_and(|h| h.bytes().all(|c|c.is_ascii_alphanumeric() || matches!(c,b'.'|b'-')) && (china_portal(h) || h.ends_with(".awsapps.com") || h.ends_with(".app.aws") || h.ends_with(".aws.amazon.com") || h.ends_with(".amazonaws.com"))) && u.len() <= 300 && u.bytes().all(|b| b.is_ascii_graphic())
}

/// A start address as it's kept and compared: however it was typed (a `/` or `#/` at the end, capitals in the
/// host), the same sign-in gets the same name in the keychain.
pub fn start_url_norm(u: &str) -> String {
    let u = u.trim().trim_end_matches(['/', '#']);
    match u.strip_prefix("https://").or_else(|| u.strip_prefix("HTTPS://")) {
        Some(rest) => {
            let (host, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
            format!("https://{}{path}", host.to_lowercase())
        }
        None => u.to_string(),
    }
}

fn post_json(ask: Ask, url: String, body: Value) -> Result<(u16, Value), String> {
    let (status, text) = ask(&Req { url, headers: vec![("content-type".into(), "application/json".into())], body: Some(body.to_string()) })?;
    Ok((status, serde_json::from_str(&text).unwrap_or(Value::Null)))
}

/// Begins a browser sign-in: registers Kubedog as a program with AWS (no secret of the person) and asks for a code.
pub fn sso_begin(ask: Ask, sso_region: &str, start_url: &str, t: i64) -> Result<Device, String> {
    if !region_ok(sso_region) || !start_url_ok(start_url) || china_region(sso_region) != host_of(start_url).is_some_and(china_portal) {
        return Err("The sign-in's address or region isn't one AWS would give.".into());
    }
    let base = format!("https://{}",aws_host("oidc",sso_region));
    let (status, v) = post_json(ask, format!("{base}/client/register"), json!({ "clientName": "kubedog", "clientType": "public", "scopes": ["sso:account:access"] }))?;
    let (Some(client_id), Some(client_secret)) = (v["clientId"].as_str(), v["clientSecret"].as_str()) else { return Err(refused("Starting the sign-in", status)) };
    let (status, d) = post_json(ask, format!("{base}/device_authorization"), json!({ "clientId": client_id, "clientSecret": client_secret, "startUrl": start_url }))?;
    let (Some(device_code), Some(user_code)) = (d["deviceCode"].as_str(), d["userCode"].as_str()) else { return Err(refused("Starting the sign-in", status)) };
    // Only AWS's own page is opened in the browser.
    let page = d["verificationUriComplete"].as_str().or(d["verificationUri"].as_str()).filter(|p| host_of(p).is_some_and(|h| h.bytes().all(|c|c.is_ascii_alphanumeric() || matches!(c,b'.'|b'-')) &&
        if china_region(sso_region) {china_portal(h)} else {h.ends_with(".amazonaws.com") || h.ends_with(".awsapps.com") || h.ends_with(".aws.amazon.com") || h.ends_with(".aws")})).ok_or("Starting the sign-in: AWS named no page of its own to sign in on.")?;
    Ok(Device { login_id:sso_login_id(start_url,sso_region), client_id: client_id.into(), client_secret: client_secret.into(), device_code: device_code.into(), user_code: user_code.into(), page: page.into(), interval: d["interval"].as_u64().unwrap_or(5).clamp(1, 30), until: t + d["expiresIn"].as_i64().unwrap_or(600) })
}

/// Asks whether the person has signed in. Ok(None): not yet.
pub fn sso_poll(ask: Ask, sso_region: &str, start_url: &str, d: &Device, t: i64) -> Result<Option<Sso>, String> {
    if d.login_id!=sso_login_id(start_url,sso_region) || !region_ok(sso_region) || !start_url_ok(start_url) || china_region(sso_region) != host_of(start_url).is_some_and(china_portal) {return Err("Check the AWS sign-in region and address.".into())}
    let (status, v) = post_json(ask, format!("https://{}/token",aws_host("oidc",sso_region)), json!({ "clientId": d.client_id, "clientSecret": d.client_secret, "grantType": "urn:ietf:params:oauth:grant-type:device_code", "deviceCode": d.device_code }))?;
    match (v["accessToken"].as_str(), v["error"].as_str()) {
        (Some(access), _) => Ok(Some(Sso { sso_region: sso_region.into(), start_url: start_url.into(), client_id: d.client_id.clone(), client_secret: d.client_secret.clone(), access: access.into(), access_until: t + v["expiresIn"].as_i64().unwrap_or(3600), refresh: v["refreshToken"].as_str().map(String::from) })),
        (None, Some("authorization_pending" | "slow_down")) => Ok(None),
        (None, Some("expired_token")) => Err("The sign-in took too long. Start it again.".into()),
        (None, Some("access_denied")) => Err("The sign-in was refused on AWS's page.".into()),
        _ => Err(refused("The sign-in", status)),
    }
}

/// What an ended sign-in's error carries, as against a network that's away.
pub const SIGN_IN_AGAIN: &str = "Sign in again";

/// A sign-in that still holds, renewed without the browser when AWS allows that. Err: the person has to sign in again.
pub fn sso_fresh(ask: Ask, s: &Sso, t: i64) -> Result<Sso, String> {
    if s.access_until - t > 120 {
        return Ok(s.clone());
    }
    let ended = format!("The sign-in with AWS has ended. {SIGN_IN_AGAIN}.");
    let ended = ended.as_str();
    let Some(refresh) = &s.refresh else { return Err(ended.into()) };
    if !region_ok(&s.sso_region) || china_region(&s.sso_region) != host_of(&s.start_url).is_some_and(china_portal) {
        return Err(ended.into());
    }
    let (_, v) = post_json(ask, format!("https://{}/token", aws_host("oidc",&s.sso_region)), json!({ "clientId": s.client_id, "clientSecret": s.client_secret, "grantType": "refresh_token", "refreshToken": refresh }))?;
    let access = v["accessToken"].as_str().ok_or(ended)?;
    Ok(Sso { access: access.into(), access_until: t + v["expiresIn"].as_i64().unwrap_or(3600), refresh: v["refreshToken"].as_str().map(String::from).or(s.refresh.clone()), ..s.clone() })
}

fn sso_get(ask: Ask, s: &Sso, path: &str, query: &[(&str, &str)]) -> Result<Value, String> {
    if !region_ok(&s.sso_region) || china_region(&s.sso_region) != host_of(&s.start_url).is_some_and(china_portal) {
        return Err("The sign-in's region isn't one AWS would give.".into());
    }
    let q: Vec<String> = query.iter().map(|(k, v)| format!("{k}={}", enc(v))).collect();
    let host = if china_region(&s.sso_region) {format!("portal.sso.{}.api.amazonwebservices.com.cn",s.sso_region)} else {aws_host("portal.sso",&s.sso_region)};
    let (status, text) = ask(&Req { url: format!("https://{host}{path}?{}", q.join("&")), headers: vec![("x-amz-sso_bearer_token".into(), s.access.clone())], body: None })?;
    if status != 200 {
        return Err(refused("Asking AWS's sign-in", status));
    }
    serde_json::from_str(&text).map_err(|_| "AWS's answer couldn't be read.".to_string())
}

fn sso_list(ask:Ask,s:&Sso,path:&str,field:&str,account:Option<&str>)->Result<Vec<Value>,String>{
    let mut list=Vec::new();
    let mut tokens=std::collections::HashSet::new();
    let mut next=String::new();
    for _ in 0..100 {
        let mut query=vec![];
        if let Some(account)=account {query.push(("account_id",account))}
        query.push(("max_result","100"));
        if !next.is_empty(){query.push(("next_token",&next))}
        let mut page=sso_get(ask,s,path,&query)?;
        list.append(page[field].as_array_mut().ok_or("AWS returned an incomplete list.")?);
        let Some(token)=page["nextToken"].as_str().filter(|t|!t.is_empty()) else {return Ok(list)};
        if !tokens.insert(token.to_owned()){break}
        next=token.to_owned();
    }
    Err("AWS did not finish listing the sign-in options. Try again.".into())
}

/// The accounts a sign-in may use: (number, name).
pub fn sso_accounts(ask: Ask, s: &Sso) -> Result<Vec<(String, String)>, String> {
    let v = sso_list(ask,s,"/assignment/accounts","accountList",None)?;
    Ok(v.iter().filter_map(|a| Some((a["accountId"].as_str()?.to_string(), a["accountName"].as_str().unwrap_or("").to_string()))).collect())
}

/// The roles a sign-in may take in an account.
pub fn sso_roles(ask: Ask, s: &Sso, account: &str) -> Result<Vec<String>, String> {
    let v = sso_list(ask,s,"/assignment/roles","roleList",Some(account))?;
    Ok(v.iter().filter_map(|a| a["roleName"].as_str().map(String::from)).collect())
}

/// Keys for one account and role, from a sign-in. They last about an hour.
pub fn sso_keys(ask: Ask, s: &Sso, account: &str, role: &str) -> Result<Keys, String> {
    let v = sso_get(ask, s, "/federation/credentials", &[("account_id", account), ("role_name", role)])?;
    let c = &v["roleCredentials"];
    match (c["accessKeyId"].as_str(), c["secretAccessKey"].as_str(), c["sessionToken"].as_str()) {
        (Some(id), Some(secret), Some(token)) => Ok(Keys { id: id.into(), secret: secret.into(), token: Some(token.into()), until: c["expiration"].as_i64().map(|ms| ms / 1000) }),
        _ => Err("AWS's sign-in gave no keys for that account and role.".into()),
    }
}

// Never what they hold, wherever they are printed.
impl std::fmt::Debug for Sso {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Sso(until {})", self.access_until)
    }
}

impl std::fmt::Debug for Device {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Device(…)")
    }
}

impl std::fmt::Debug for Google {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Google(…)")
    }
}

// ---------------------------------------------------------------- AWS: the clusters

/// A cluster as a cloud describes it: enough to write its kubeconfig entry. Nothing here is secret.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Found {
    pub name: String,
    /// AWS: the region. Google: the location.
    pub place: String,
    /// `https://…`
    pub server: String,
    /// The certificate authority, base64 as the clouds give it.
    pub ca: String,
}

/// An address a cloud gave for a cluster: HTTPS, a plain host, nothing else in it.
pub fn server_ok(s: &str) -> bool {
    s.strip_prefix("https://").is_some_and(|h| !h.is_empty() && h.len() <= 253 && h.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':')))
}

fn ca_ok(ca: &str) -> bool {
    !ca.is_empty() && ca.len() <= 64 * 1024 && b64_read(ca).is_some()
}

/// The names of the EKS clusters in a region.
pub fn eks_list(ask: Ask, keys: &Keys, region: &str, t: i64) -> Result<Vec<String>, String> {
    if !region_ok(region) {
        return Err("The region isn't one AWS would give.".into());
    }
    let host = aws_host("eks", region);
    let (mut out, mut next) = (vec![], None::<String>);
    for _ in 0..20 {
        let mut q = vec![("maxResults", "100")];
        if let Some(n) = &next {
            q.push(("nextToken", n.as_str()));
        }
        let (status, text) = ask(&signed(keys, t, region, "eks", &host, "/clusters", &q, None))?;
        if status != 200 {
            return Err(refused(&format!("Listing the clusters in {region}"), status));
        }
        let v: Value = serde_json::from_str(&text).map_err(|_| "AWS's answer couldn't be read.".to_string())?;
        out.extend(v["clusters"].as_array().into_iter().flatten().filter_map(|c| c.as_str()).filter(|c| name_ok(c)).map(String::from));
        next = v["nextToken"].as_str().filter(|n| !n.is_empty()).map(String::from);
        if next.is_none() {
            break;
        }
    }
    if next.is_some(){return Err("AWS returned too many EKS pages to show a complete list.".into())}
    out.sort();
    Ok(out)
}

/// One EKS cluster's address and certificate authority.
pub fn eks_describe(ask: Ask, keys: &Keys, region: &str, name: &str, t: i64) -> Result<Found, String> {
    if !region_ok(region) || !name_ok(name) {
        return Err("The region or the cluster's name isn't one AWS would give.".into());
    }
    let (status, text) = ask(&signed(keys, t, region, "eks", &aws_host("eks", region), &format!("/clusters/{name}"), &[], None))?;
    if status != 200 {
        return Err(refused(&format!("Reading cluster {name}"), status));
    }
    let v: Value = serde_json::from_str(&text).map_err(|_| "AWS's answer couldn't be read.".to_string())?;
    let (server, ca) = (v["cluster"]["endpoint"].as_str().unwrap_or(""), v["cluster"]["certificateAuthority"]["data"].as_str().unwrap_or(""));
    if !server_ok(server) || !ca_ok(ca) {
        return Err(format!("Cluster {name} has no address yet (it may still be being made)."));
    }
    Ok(Found { name: name.into(), place: region.into(), server: server.into(), ca: ca.into() })
}

// ---------------------------------------------------------------- Google

/// A Google login as it's kept: gcloud's saved login, or a service account's key.
#[derive(Clone, PartialEq)]
pub enum Google {
    /// `application_default_credentials.json` of the kind "authorized_user".
    User { client_id: String, client_secret: String, refresh: String },
    /// A service account's key file.
    Account { email: String, key_pem: String, project: String },
}

/// Reads a Google login from the text of its file. The error says what kind it is when Kubedog can't use it.
pub fn google_login(text: &str) -> Result<Google, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "That isn't a login file of Google Cloud.".to_string())?;
    let s = |k: &str| v[k].as_str().filter(|x| !x.is_empty()).map(String::from);
    match v["type"].as_str() {
        Some("authorized_user") => match (s("client_id"), s("client_secret"), s("refresh_token")) {
            (Some(client_id), Some(client_secret), Some(refresh)) => Ok(Google::User { client_id, client_secret, refresh }),
            _ => Err("That login file of Google Cloud is incomplete.".into()),
        },
        Some("service_account") => match (s("client_email"), s("private_key")) {
            (Some(email), Some(key_pem)) => Ok(Google::Account { email, key_pem, project: s("project_id").unwrap_or_default() }),
            _ => Err("That key file of a service account is incomplete.".into()),
        },
        Some(other) => Err(format!("That's a Google login of a kind Kubedog doesn't use ({}).", other.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(40).collect::<String>())),
        None => Err("That isn't a login file of Google Cloud.".into()),
    }
}

/// Where gcloud keeps its saved login.
pub fn gcloud_file(home: &std::path::Path) -> std::path::PathBuf {
    let dir = std::env::var("CLOUDSDK_CONFIG").ok().filter(|s| !s.is_empty() && !cfg!(test)).map(std::path::PathBuf::from).unwrap_or_else(|| match std::env::var("APPDATA").ok().filter(|s| !s.is_empty() && cfg!(windows) && !cfg!(test)) {
        Some(a) => std::path::PathBuf::from(a).join("gcloud"),
        None => home.join(".config").join("gcloud"),
    });
    dir.join("application_default_credentials.json")
}

fn pem_der(pem: &str) -> Option<Vec<u8>> {
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    b64_read(&body).filter(|d| !d.is_empty())
}

/// The signed note (a JWT, RS256) a service account shows Google to get a token.
fn google_jwt(email: &str, key_pem: &str, t: i64) -> Result<String, String> {
    let bad = "The service account's key can't be used (it isn't an RSA key in the usual form).";
    let pair = ring::signature::RsaKeyPair::from_pkcs8(&pem_der(key_pem).ok_or(bad)?).map_err(|_| bad.to_string())?;
    let head = b64_url(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = b64_url(json!({ "iss": email, "scope": "https://www.googleapis.com/auth/cloud-platform", "aud": "https://oauth2.googleapis.com/token", "iat": t, "exp": t + 3600 }).to_string().as_bytes());
    let text = format!("{head}.{claims}");
    let mut sig = vec![0u8; pair.public().modulus_len()];
    pair.sign(&ring::signature::RSA_PKCS1_SHA256, &ring::rand::SystemRandom::new(), text.as_bytes(), &mut sig).map_err(|_| bad.to_string())?;
    Ok(format!("{text}.{}", b64_url(&sig)))
}

/// Google's access token for a login, and when it ends. This is what GKE takes as it is.
pub fn google_token(ask: Ask, login: &Google, t: i64) -> Result<(String, i64), String> {
    let body = match login {
        Google::User { client_id, client_secret, refresh } => format!("grant_type=refresh_token&client_id={}&client_secret={}&refresh_token={}", enc(client_id), enc(client_secret), enc(refresh)),
        Google::Account { email, key_pem, .. } => format!("grant_type={}&assertion={}", enc("urn:ietf:params:oauth:grant-type:jwt-bearer"), google_jwt(email, key_pem, t)?),
    };
    let (status, text) = ask(&Req { url: "https://oauth2.googleapis.com/token".into(), headers: vec![("content-type".into(), "application/x-www-form-urlencoded".into())], body: Some(body) })?;
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    match v["access_token"].as_str() {
        Some(tok) if status == 200 => Ok((tok.to_string(), t + v["expires_in"].as_i64().unwrap_or(3600))),
        _ if v["error"].as_str() == Some("invalid_grant") => Err("The login with Google has ended or was taken back. Sign in again (gcloud's saved login), or choose the key again.".into()),
        _ => Err(refused("Asking Google for a token", status)),
    }
}

fn google_get(ask: Ask, token: &str, url: String, what: &str) -> Result<Value, String> {
    let (status, text) = ask(&Req { url, headers: vec![("authorization".into(), format!("Bearer {token}"))], body: None })?;
    if status != 200 {
        return Err(refused(what, status));
    }
    serde_json::from_str(&text).map_err(|_| "Google's answer couldn't be read.".to_string())
}

/// The projects a login can see: (id, name).
pub fn google_projects(ask: Ask, token: &str) -> Result<Vec<(String, String)>, String> {
    let base="https://cloudresourcemanager.googleapis.com/v1/projects?pageSize=500";
    let mut url=base.to_string();
    let mut out=vec![];
    let mut tokens=std::collections::HashSet::new();
    for _ in 0..100 {
        let v=google_get(ask,token,url,"Listing the projects")?;
        out.extend(v["projects"].as_array().into_iter().flatten().filter(|p|p["lifecycleState"].as_str().unwrap_or("ACTIVE")=="ACTIVE").filter_map(|p|Some((p["projectId"].as_str().filter(|x|project_ok(x))?.to_owned(),p["name"].as_str().unwrap_or("").to_owned()))));
        let Some(next)=v["nextPageToken"].as_str().filter(|s|!s.is_empty()) else {
            out.sort();
            out.dedup();
            return Ok(out)
        };
        if !tokens.insert(next.to_owned()){break}
        url=format!("{base}&pageToken={}",enc(next));
    }
    Err("Google did not finish listing the projects. Try again.".into())
}

/// The GKE clusters of a project, in every location.
pub fn gke_list(ask: Ask, token: &str, project: &str) -> Result<Vec<Found>, String> {
    if !project_ok(project) {
        return Err("That isn't a project id as Google gives them.".into());
    }
    let v = google_get(ask, token, format!("https://container.googleapis.com/v1/projects/{project}/locations/-/clusters"), &format!("Listing the clusters of {project}"))?;
    let mut out: Vec<Found> = v["clusters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let (name, place) = (c["name"].as_str().filter(|n| name_ok(n))?, c["location"].as_str().filter(|l| location_ok(l))?);
            let server = format!("https://{}", c["endpoint"].as_str()?);
            let ca = c["masterAuth"]["clusterCaCertificate"].as_str()?;
            (server_ok(&server) && ca_ok(ca)).then(|| Found { name: name.into(), place: place.into(), server, ca: ca.into() })
        })
        .collect();
    out.sort_by(|a, b| (&a.name, &a.place).cmp(&(&b.name, &b.place)));
    Ok(out)
}

// ---------------------------------------------------------------- the kubeconfig file Kubedog writes

/// How kubectl gets a token for a cluster: what follows `--cluster-token`. Nothing here is secret.
#[derive(Clone, Debug, PartialEq)]
pub enum Way {
    /// A profile of `~/.aws`, read when a token is needed.
    AwsProfile { profile: String, region: String, cluster: String },
    /// Keys typed in, in the keychain under `login`.
    AwsKeys { login: String, region: String, cluster: String },
    /// A browser sign-in in the keychain under `login`, for one account and role.
    AwsSso { login: String, account: String, role: String, region: String, cluster: String },
    /// gcloud's saved login, read when a token is needed.
    GoogleSaved,
    /// A service account's key in the keychain under `login`.
    GoogleKey { login: String },
}

/// A word for an argument: letters, digits and `-_.` only, so nothing odd reaches a command line or a keychain name.
pub fn word_ok(w: &str) -> bool {
    !w.is_empty() && w.len() <= 128 && w.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

impl Way {
    pub fn args(&self) -> Vec<String> {
        let v: Vec<&str> = match self {
            Way::AwsProfile { profile, region, cluster } => vec!["aws", "profile", profile, region, cluster],
            Way::AwsKeys { login, region, cluster } => vec!["aws", "keys", login, region, cluster],
            Way::AwsSso { login, account, role, region, cluster } => vec!["aws", "sso", login, account, role, region, cluster],
            Way::GoogleSaved => vec!["google", "saved"],
            Way::GoogleKey { login } => vec!["google", "key", login],
        };
        v.into_iter().map(String::from).collect()
    }

    pub fn from_args(a: &[String]) -> Option<Way> {
        let a: Vec<&str> = a.iter().map(String::as_str).collect();
        // A profile's name is the person's own; the rest are checked words.
        let ok = |words: &[&str]| words.iter().all(|w| word_ok(w));
        match a[..] {
            ["aws", "profile", profile, region, cluster] if profile.len() <= 128 && !profile.is_empty() && region_ok(region) && name_ok(cluster) => Some(Way::AwsProfile { profile: profile.into(), region: region.into(), cluster: cluster.into() }),
            ["aws", "keys", login, region, cluster] if ok(&[login]) && region_ok(region) && name_ok(cluster) => Some(Way::AwsKeys { login: login.into(), region: region.into(), cluster: cluster.into() }),
            ["aws", "sso", login, account, role, region, cluster] if ok(&[login, account]) && !role.is_empty() && role.len() <= 128 && role.bytes().all(|b| b.is_ascii_alphanumeric() || b"+=,.@_-".contains(&b)) && region_ok(region) && name_ok(cluster) => {
                Some(Way::AwsSso { login: login.into(), account: account.into(), role: role.into(), region: region.into(), cluster: cluster.into() })
            }
            ["google", "saved"] => Some(Way::GoogleSaved),
            ["google", "key", login] if ok(&[login]) => Some(Way::GoogleKey { login: login.into() }),
            _ => None,
        }
    }

    /// The keychain entry that holds this way's login, if it has one.
    pub fn login(&self) -> Option<&str> {
        match self {
            Way::AwsKeys { login, .. } | Way::AwsSso { login, .. } | Way::GoogleKey { login } => Some(login),
            _ => None,
        }
    }
}

/// A cluster Kubedog signs in to itself, as it's remembered in the settings (no secret).
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// The name it gets in Kubedog (the context).
    pub context: String,
    pub server: String,
    pub ca: String,
    pub way: Way,
}

impl Entry {
    pub fn json(&self) -> Value {
        json!({ "context": self.context, "server": self.server, "ca": self.ca, "way": self.way.args() })
    }

    pub fn from_json(v: &Value) -> Option<Entry> {
        let way: Vec<String> = v["way"].as_array()?.iter().filter_map(|x| x.as_str().map(String::from)).collect();
        let e = Entry { context: v["context"].as_str()?.to_string(), server: v["server"].as_str()?.to_string(), ca: v["ca"].as_str()?.to_string(), way: Way::from_args(&way)? };
        (context_ok(&e.context) && server_ok(&e.server) && ca_ok(&e.ca)).then_some(e)
    }
}

pub fn context_ok(c: &str) -> bool {
    !c.is_empty() && c.len() <= 200 && c.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// The name a cluster gets: the cloud, where it is and its name, so two clusters never share one.
pub fn context_name(way_aws: bool, group: &str, place: &str, name: &str) -> String {
    let clean = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '.' { c } else { '-' }).collect::<String>();
    let parts: Vec<String> = [if way_aws { "eks" } else { "gke" }, group, place, name].iter().filter(|p| !p.is_empty()).map(|p| clean(p)).collect();
    parts.join("_")
}

/// The kubeconfig file for these clusters. `program` is Kubedog itself, started by kubectl for a token. The file
/// holds no secret: addresses, certificate authorities and that line.
pub fn kubeconfig(entries: &[Entry], program: &str) -> String {
    let clusters: Vec<Value> = entries.iter().map(|e| json!({ "name": e.context, "cluster": { "server": e.server, "certificate-authority-data": e.ca } })).collect();
    let users: Vec<Value> = entries
        .iter()
        .map(|e| {
            let mut args = vec!["--cluster-token".to_string()];
            args.extend(e.way.args());
            json!({ "name": e.context, "user": { "exec": { "apiVersion": "client.authentication.k8s.io/v1", "command": program, "args": args, "interactiveMode": "Never", "provideClusterInfo": false } } })
        })
        .collect();
    let contexts: Vec<Value> = entries.iter().map(|e| json!({ "name": e.context, "context": { "cluster": e.context, "user": e.context } })).collect();
    // JSON is YAML too: kubectl reads it as it is.
    serde_json::to_string_pretty(&json!({ "apiVersion": "v1", "kind": "Config", "clusters": clusters, "users": users, "contexts": contexts })).unwrap_or_default()
}

// ---------------------------------------------------------------- the keychain

fn keychain(name: &str) -> Result<keyring::Entry, String> {
    keyring::Entry::new("kubedog", name).map_err(|_| "The system's keychain can't be reached.".to_string())
}

/// The keychain's name for a cloud login.
pub fn login_name(login: &str) -> String {
    format!("cloud-{login}")
}

/// Windows' keychain takes about 1,280 letters in one entry, and a sign-in or a key file is longer: what's long
/// is kept in parts, on every system the same way.
const PART: usize = 1000;
const PARTS: &str = "\u{1}parts:";

/// A secret as the entries it's kept in: the first under the name itself, the others under `name.1`, `name.2`…
pub fn in_parts(secret: &str) -> Vec<String> {
    let chars: Vec<char> = secret.chars().collect();
    if chars.len() <= PART && !secret.starts_with(PARTS) {
        return vec![secret.to_string()];
    }
    let mut out: Vec<String> = chars.chunks(PART).map(|c| c.iter().collect()).collect();
    out.insert(0, format!("{PARTS}{}", out.len()));
    out
}

/// How many more entries follow a first one.
pub fn parts_after(first: &str) -> usize {
    first.strip_prefix(PARTS).and_then(|n| n.parse().ok()).filter(|n| *n <= 64).unwrap_or(0)
}

fn one(name: &str) -> Result<Option<String>, String> {
    match keychain(name)?.get_password() {
        Ok(s) => Ok(Some(s)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(_) => Err("The system's keychain can't be read.".to_string()),
    }
}

pub fn keep(name: &str, secret: &str) -> Result<(), String> {
    let before = one(name).ok().flatten().map(|f| parts_after(&f)).unwrap_or(0);
    let parts = in_parts(secret);
    for (i, p) in parts.iter().enumerate() {
        let entry = if i == 0 { name.to_string() } else { format!("{name}.{i}") };
        keychain(&entry)?.set_password(p).map_err(|_| "The system's keychain didn't take the login.".to_string())?;
    }
    // What a longer one left behind.
    for i in parts.len()..=before {
        if let Ok(e) = keychain(&format!("{name}.{i}")) {
            let _ = e.delete_credential();
        }
    }
    Ok(())
}

pub fn kept(name: &str) -> Result<Option<String>, String> {
    let Some(first) = one(name)? else { return Ok(None) };
    let n = parts_after(&first);
    if n == 0 {
        return Ok(Some(first));
    }
    let mut all = String::new();
    for i in 1..=n {
        // A part that's gone: as if there were no login.
        let Some(p) = one(&format!("{name}.{i}"))? else { return Ok(None) };
        all.push_str(&p);
    }
    Ok(Some(all))
}

pub fn forget(name: &str) {
    let n = one(name).ok().flatten().map(|f| parts_after(&f)).unwrap_or(0);
    for i in 0..=n {
        if let Ok(e) = keychain(&if i == 0 { name.to_string() } else { format!("{name}.{i}") }) {
            let _ = e.delete_credential();
        }
    }
}

// ---------------------------------------------------------------- a token for kubectl

/// What the keychain and the files are asked for, so tests can stand in for them.
pub struct World<'a> {
    pub ask: Ask<'a>,
    pub kept: &'a dyn Fn(&str) -> Result<Option<String>, String>,
    pub keep: &'a dyn Fn(&str, &str) -> Result<(), String>,
    pub home: std::path::PathBuf,
    pub now: i64,
}

/// What `login_ended` recognises in an error, and `relogin::logged_out` in kubectl's: the person has to sign in.
pub const ENDED: &str = "You must be logged in to the server";

fn ended(why: &str) -> String {
    format!("{ENDED}: {why}")
}

/// Keys that last a while are kept until shortly before they end, so not every kubectl start asks the cloud.
fn cached_keys(w: &World, name: &str, make: &dyn Fn() -> Result<Keys, String>) -> Result<Keys, String> {
    if let Ok(Some(text)) = (w.kept)(name) {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            if let (Some(id), Some(secret), Some(until)) = (v["id"].as_str(), v["secret"].as_str(), v["until"].as_i64()) {
                if until - w.now > 300 {
                    return Ok(Keys { id: id.into(), secret: secret.into(), token: v["token"].as_str().map(String::from), until: Some(until) });
                }
            }
        }
    }
    let k = make()?;
    if let Some(until) = k.until {
        let _ = (w.keep)(name, &json!({ "id": k.id, "secret": k.secret, "token": k.token, "until": until }).to_string());
    }
    Ok(k)
}

/// The keys of a profile on this computer, following "act as this role" up to a few steps.
pub fn profile_keys(w: &World, name: &str, region: &str, depth: u8) -> Result<Keys, String> {
    let all = read_profiles(&w.home);
    let p = all.iter().find(|p| p.name == name).ok_or_else(|| format!("The AWS profile {name} isn't on this computer any more."))?;
    match &p.how {
        How::Keys(k) => Ok(k.clone()),
        How::WebIdentity{arn,file}=> web_role(w.ask,&w.home,region,arn,file),
        How::Role { arn, source } if depth < 3 => {
            let (arn, source) = (arn.clone(), source.clone());
            cached_keys(w, &format!("cloud-cache-role-{}", &sha256(format!("{name}|{arn}").as_bytes())[..24]), &|| assume_role(w.ask, &profile_keys(w, &source, region, depth + 1)?, if p.region.is_empty() { region } else { &p.region }, &arn, w.now))
        }
        How::Role { .. } => Err(format!("The AWS profile {name} takes a role through too many other profiles.")),
        How::Sso { start_url, sso_region, account, role } => {
            let login = sso_login_id(start_url, sso_region);
            sso_way_keys(w, &login, account, role, region)
        }
        How::No(why) => Err(format!("The AWS profile {name} can't be used: {why}.")),
        How::Empty => Err(format!("The AWS profile {name} is empty.")),
    }
}

/// The keychain id of a browser sign-in: one per start address, so a profile and the dialog share it.
pub fn sso_login_id(start_url: &str, sso_region: &str) -> String {
    format!("sso-{}", &sha256(format!("{}|{}", start_url_norm(start_url), sso_region.trim().to_lowercase()).as_bytes())[..20])
}

pub fn sso_way_keys(w: &World, login: &str, account: &str, role: &str, region:&str) -> Result<Keys, String> {
    let name = login_name(login);
    let text = (w.kept)(&name)?.ok_or_else(|| ended("there is no sign-in with AWS for this cluster. Sign in from Kubedog (Settings > Clusters)."))?;
    let read = |text: &str| serde_json::from_str::<Value>(text).ok().as_ref().and_then(Sso::from_json);
    let s = read(&text).ok_or_else(|| ended("the sign-in with AWS can't be read. Sign in again from Kubedog."))?;
    if china_region(region)!=china_region(&s.sso_region) {return Err("Use a sign-in from the same AWS partition as the cluster.".into())}
    cached_keys(w, &format!("cloud-cache-sso-{}", &sha256(format!("{login}|{account}|{role}").as_bytes())[..24]), &|| {
        let fresh = match sso_fresh(w.ask, &s, w.now) {
            Ok(f) => f,
            // Only a sign-in that has ended asks for a new one; a network that's away doesn't.
            Err(e) if e.contains(SIGN_IN_AGAIN) => {
                // Several kubectl start at once: another may have renewed it a moment ago.
                match (w.kept)(&name)?.as_deref().and_then(read).filter(|other| *other != s && other.access_until - w.now > 120) {
                    Some(other) => other,
                    None => return Err(ended(&e)),
                }
            }
            Err(e) => return Err(e),
        };
        if fresh != s {
            let _ = (w.keep)(&name, &fresh.json().to_string());
        }
        sso_keys(w.ask, &fresh, account, role)
    })
}

/// A short mark of a text, for a keychain name: says nothing of the text itself.
pub fn mark(s: &str) -> String {
    sha256(s.as_bytes())[..16].to_string()
}

/// Keys that were typed in, from the keychain.
pub fn typed_keys(w: &World, login: &str) -> Result<Keys, String> {
    let gone = || ended("its login isn't in the keychain any more. Add the cluster again in Kubedog (Settings > Clusters).");
    let v: Value = (w.kept)(&login_name(login))?.and_then(|t| serde_json::from_str(&t).ok()).ok_or_else(gone)?;
    Ok(Keys { id: v["id"].as_str().ok_or_else(gone)?.into(), secret: v["secret"].as_str().ok_or_else(gone)?.into(), token: None, until: None })
}

/// Takes what was kept for a cluster out of the keychain: the tokens kept for their time, and with `login` the
/// login itself (when no other cluster uses it).
pub fn forget_way(way: &Way, login: bool) {
    match way {
        Way::AwsSso { login, account, role, .. } => forget(&format!("cloud-cache-sso-{}", &sha256(format!("{login}|{account}|{role}").as_bytes())[..24])),
        Way::GoogleKey { login } => forget(&format!("cloud-cache-google-{login}")),
        _ => {}
    }
    if let (true, Some(l)) = (login, way.login()) {
        forget(&login_name(l));
    }
}

/// The token for a cluster, and when it ends. This is all `kubedog --cluster-token` does.
pub fn token(w: &World, way: &Way) -> Result<(String, i64), String> {
    let no_login = || ended("its login isn't in the keychain any more. Add the cluster again in Kubedog (Settings > Clusters).");
    match way {
        Way::AwsProfile { profile, region, cluster } => Ok((eks_token(&profile_keys(w, profile, region, 0)?, region, cluster, w.now)?, w.now + EKS_TOKEN_SECS)),
        Way::AwsKeys { login, region, cluster } => Ok((eks_token(&typed_keys(w, login)?, region, cluster, w.now)?, w.now + EKS_TOKEN_SECS)),
        Way::AwsSso { login, account, role, region, cluster } => Ok((eks_token(&sso_way_keys(w, login, account, role, region)?, region, cluster, w.now)?, w.now + EKS_TOKEN_SECS)),
        Way::GoogleSaved | Way::GoogleKey { .. } => {
            let (cache, text) = match way {
                Way::GoogleKey { login } => (format!("cloud-cache-google-{login}"), (w.kept)(&login_name(login))?.ok_or_else(no_login)?),
                _ => ("cloud-cache-google-saved".to_string(), std::fs::read_to_string(gcloud_file(&w.home)).map_err(|_| ended("gcloud's saved login isn't on this computer any more."))?),
            };
            let login = google_login(&text)?;
            // The saved login can change under us: the kept token belongs to the login it was made with.
            let mark = sha256(text.as_bytes())[..16].to_string();
            if let Ok(Some(c)) = (w.kept)(&cache) {
                if let Ok(v) = serde_json::from_str::<Value>(&c) {
                    if let (Some(tok), Some(until), Some(m)) = (v["token"].as_str(), v["until"].as_i64(), v["mark"].as_str()) {
                        if until - w.now > 300 && m == mark {
                            return Ok((tok.to_string(), until - 60));
                        }
                    }
                }
            }
            let (tok, until) = google_token(w.ask, &login, w.now).map_err(|e| if e.contains("has ended") { ended(&e) } else { e })?;
            let _ = (w.keep)(&cache, &json!({ "token": tok, "until": until, "mark": mark }).to_string());
            Ok((tok, until - 60))
        }
    }
}

/// `kubedog --cluster-token …`: prints what kubectl expects and nothing else. Returns the exit code.
pub fn helper(args: &[String]) -> i32 {
    let Some(way) = Way::from_args(args) else {
        eprintln!("kubedog: this isn't a cluster Kubedog signs in to. Add it again in Kubedog (Settings > Clusters).");
        return 2;
    };
    let Some(home) = crate::kube::home() else {
        eprintln!("kubedog: no home folder was found.");
        return 2;
    };
    let w = World { ask: &ask, kept: &kept, keep: &keep, home, now: now() };
    match token(&w, &way) {
        Ok((tok, until)) => {
            println!("{}", exec_credential(&tok, until));
            0
        }
        Err(e) => {
            eprintln!("kubedog: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    // AWS's own published example keys: they open nothing.
    fn example() -> Keys {
        Keys { id: "AKIAIOSFODNN7EXAMPLE".into(), secret: "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY".into(), token: None, until: None }
    }

    #[test]
    fn encodings() {
        assert_eq!(b64_url(b"hello?>"), "aGVsbG8_Pg");
        assert_eq!(b64_read("aGVsbG8/Pg==").unwrap(), b"hello?>");
        assert_eq!(b64_read("aGVs\nbG8_Pg").unwrap(), b"hello?>");
        assert!(b64_read("not base64!").is_none());
        assert_eq!(enc("a b/c+d=e~f"), "a%20b%2Fc%2Bd%3De~f");
        assert_eq!(hex(&[0, 255, 16]), "00ff10");
    }

    #[test]
    fn long_secrets_are_kept_in_parts() {
        assert_eq!(in_parts("short"), ["short"]);
        let long: String = "é".repeat(2500);
        let parts = in_parts(&long);
        assert_eq!((parts.len(), parts_after(&parts[0])), (4, 3));
        // Each fits Windows' keychain (2,560 bytes, two per letter).
        assert!(parts.iter().all(|p| p.encode_utf16().count() * 2 <= 2560));
        assert_eq!(parts[1..].concat(), long);
        assert_eq!(parts_after("short"), 0);
        assert_eq!(parts_after(&format!("{PARTS}9999")), 0);
    }

    #[test]
    fn a_start_address_however_typed() {
        for typed in ["https://example.awsapps.com/start", " https://Example.awsapps.com/start/ ", "https://example.awsapps.com/start#/", "https://example.awsapps.com/start/#"] {
            assert_eq!(start_url_norm(typed), "https://example.awsapps.com/start", "{typed}");
            assert_eq!(sso_login_id(typed, "EU-central-1 "), sso_login_id("https://example.awsapps.com/start", "eu-central-1"));
        }
        assert!(start_url_ok("https://ssoins-0123456789abcdef.portal.eu-central-1.app.aws"));
        assert_ne!(sso_login_id("https://example.awsapps.com/start", "eu-central-1"), sso_login_id("https://other.awsapps.com/start", "eu-central-1"));
    }

    #[test]
    fn times() {
        assert_eq!(amz_date(1369353600), "20130524T000000Z");
        assert_eq!(rfc3339(1440938160), "2015-08-30T12:36:00Z");
        assert_eq!(read_time("2015-08-30T12:36:00Z"), Some(1440938160));
        assert_eq!(read_time("2024-02-29T23:59:59Z").map(rfc3339).as_deref(), Some("2024-02-29T23:59:59Z"));
        assert_eq!(read_time("soon"), None);
    }

    /// The example in AWS's documentation of a presigned address (S3, 24 May 2013).
    #[test]
    fn a_presigned_address_as_aws_documents_it() {
        let url = presigned(&example(), 1369353600, "us-east-1", "s3", "examplebucket.s3.amazonaws.com", "/test.txt", &[], &[], 86400, "UNSIGNED-PAYLOAD");
        assert!(url.ends_with("X-Amz-Signature=aeeed9bbccd4d02ee5c0109b86d86835f995330da4c265957d157751f604d404"), "{url}");
        assert!(url.contains("X-Amz-Credential=AKIAIOSFODNN7EXAMPLE%2F20130524%2Fus-east-1%2Fs3%2Faws4_request"));
    }

    /// The example in AWS's documentation of a signed request (IAM ListUsers, 30 August 2015).
    #[test]
    fn a_signature_as_aws_documents_it() {
        let keys = Keys { id: "AKIDEXAMPLE".into(), secret: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".into(), token: None, until: None };
        let headers = vec![("content-type".to_string(), "application/x-www-form-urlencoded; charset=utf-8".to_string()), ("host".to_string(), "iam.amazonaws.com".to_string()), ("x-amz-date".to_string(), "20150830T123600Z".to_string())];
        let query = vec![("Action".to_string(), "ListUsers".to_string()), ("Version".to_string(), "2010-05-08".to_string())];
        let (sig, names) = signature(&keys, 1440938160, "us-east-1", "iam", "GET", "/", &query, &headers, &sha256(b""));
        assert_eq!(sig, "5d672d79c15b13162d9279b0855cfba6789a8edb4c82c400e06b5924a6f2b5d7");
        assert_eq!(names, "content-type;host;x-amz-date");
    }

    #[test]
    fn the_token_for_eks() {
        let t = eks_token(&example(), "eu-west-1", "shop", 1369353600).unwrap();
        let url = String::from_utf8(b64_read(t.strip_prefix("k8s-aws-v1.").unwrap()).unwrap()).unwrap();
        assert!(url.starts_with("https://sts.eu-west-1.amazonaws.com/?Action=GetCallerIdentity&Version=2011-06-15&X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential="), "{url}");
        assert!(url.contains("&X-Amz-Expires=60&X-Amz-SignedHeaders=host%3Bx-k8s-aws-id&X-Amz-Signature="), "{url}");
        // The cluster's name is signed in: another name gives another token.
        assert_ne!(t, eks_token(&example(), "eu-west-1", "shop-test", 1369353600).unwrap());
        // Keys that last a while carry their token along.
        let mut k = example();
        k.token = Some("made/up+token".into());
        let t = eks_token(&k, "eu-west-1", "shop", 1369353600).unwrap();
        assert!(String::from_utf8(b64_read(&t[11..]).unwrap()).unwrap().contains("&X-Amz-Security-Token=made%2Fup%2Btoken&X-Amz-SignedHeaders="));
        // Nothing odd reaches a host name.
        assert!(eks_token(&example(), "eu-west-1.example.com/x", "shop", 0).is_err());
        assert!(eks_token(&example(), "eu-west-1", "shop name", 0).is_err());
        let c: Value = serde_json::from_str(&exec_credential("tok", 1440938160)).unwrap();
        assert_eq!((c["kind"].as_str(), c["status"]["token"].as_str(), c["status"]["expirationTimestamp"].as_str()), (Some("ExecCredential"), Some("tok"), Some("2015-08-30T12:36:00Z")));
    }

    #[test]
    fn more_google_projects() {
        let ask=|r:&Req|Ok((200,if r.url.ends_with("&pageToken=a%2Bb"){json!({"projects":[{"projectId":"shop-second"}]})}else{json!({"projects":[{"projectId":"shop-first"}],"nextPageToken":"a+b"})}.to_string()));
        assert_eq!(google_projects(&ask,"example").unwrap().len(),2);
        assert!(google_projects(&|_|Ok((200,json!({"nextPageToken":"again"}).to_string())),"example").is_err());
    }
    #[test]
    fn regional_login_and_multiple_pages(){
        let region="cn-north-1";
        let url="https://example.awsapps.cn/start";
        let ask=|r:&Req|{
            assert!(host_ok(host_of(&r.url).unwrap()));
            if r.url.ends_with("/client/register"){return Ok((200,json!({"clientId":"i","clientSecret":"s"}).to_string()))}
            if r.url.ends_with("/device_authorization"){return Ok((200,json!({"deviceCode":"d","userCode":"u","verificationUri":"https://start.home.awsapps.cn/"}).to_string()))}
            if r.url.ends_with("/token"){return Ok((200,json!({"accessToken":"a"}).to_string()))}
            assert!(r.url.starts_with("https://portal.sso.cn-north-1.api.amazonwebservices.com.cn/assignment/roles?account_id=123456789012&max_result=100"));
            Ok((200,if r.url.ends_with("next_token=a%2Bb"){json!({"roleList":[{"roleName":"second"}]})}else{json!({"roleList":[{"roleName":"first"}],"nextToken":"a+b"})}.to_string()))
        };
        let d=sso_begin(&ask,region,url,0).unwrap();
        assert!(sso_poll(&|_|panic!(),"cn-northwest-1",url,&d,1).is_err());
        let s=sso_poll(&ask,region,url,&d,1).unwrap().unwrap();
        assert_eq!(sso_roles(&ask,&s,"123456789012").unwrap(),["first","second"]);
        assert!(sso_accounts(&|_| Ok((200,json!({"accountList":[],"nextToken":"repeat"}).to_string())),&s).is_err());
        assert!(sso_begin(&|_|panic!(),"us-east-1",url,0).is_err());
        assert!(!host_ok("portal.sso.eu-west-1.api.amazonwebservices.com.cn"));
    }
    #[test]
    fn china_regions_use_only_their_own_sts_and_eks_hosts() {
        for region in ["cn-north-1", "cn-northwest-1"] {
            assert!(region_ok(region));
            for service in ["sts", "eks"] {
                let host = aws_host(service, region);
                assert_eq!(host, format!("{service}.{region}.amazonaws.com.cn"));
                assert!(host_ok(&host));
                assert!(!host_ok(&format!("{service}.{region}.amazonaws.com")));
            }
            assert!(host_ok(&aws_host("oidc", region)));
            let t = eks_token(&example(), region, "shop", 1369353600).unwrap();
            let url = String::from_utf8(b64_read(t.strip_prefix("k8s-aws-v1.").unwrap()).unwrap()).unwrap();
            assert_eq!(host_of(&url), Some(aws_host("sts", region).as_str()));
        }
        assert!(!region_ok("cn-other-1"));
        assert!(!host_ok("eks.cn-other-1.amazonaws.com.cn"));
    }
    #[test]
    fn only_the_clouds_own_hosts() {
        for ok in ["sts.eu-west-1.amazonaws.com", "eks.us-gov-west-1.amazonaws.com", "oidc.us-east-1.amazonaws.com", "portal.sso.ap-southeast-2.amazonaws.com", "oauth2.googleapis.com", "container.googleapis.com"] {
            assert!(host_ok(ok), "{ok}");
        }
        for no in ["example.com", "sts.amazonaws.com.example.com", "sts.eu-west-1.example.com", "sts.x.y.amazonaws.com", "eks.eu-west-1.amazonaws.com.cn", "evil.googleapis.com", "s3.eu-west-1.amazonaws.com", "sts.cn-north-1.amazonaws.com", ""] {
            assert!(!host_ok(no), "{no}");
        }
        assert_eq!(host_of("https://sts.eu-west-1.amazonaws.com/?x=1"), Some("sts.eu-west-1.amazonaws.com"));
        assert_eq!(host_of("https://someone@example.com/"), None);
        assert_eq!(host_of("http://sts.eu-west-1.amazonaws.com/"), None);
        assert!(ask(&Req { url: "https://example.com/".into(), ..Default::default() }).is_err());
        assert!(region_ok("eu-west-1") && region_ok("us-gov-east-1") && !region_ok("eu-west-1a") && !region_ok("EU-west-1") && !region_ok("eu.west-1") && !region_ok(""));
        assert!(project_ok("example-project") && !project_ok("Example") && !project_ok("a/b") && !project_ok("x"));
        assert!(server_ok("https://ABC123.gr7.eu-west-1.eks.amazonaws.com") && server_ok("https://192.0.2.10") && !server_ok("http://192.0.2.10") && !server_ok("https://a/b") && !server_ok("https://u@h"));
        assert!(start_url_ok("https://example.awsapps.com/start") && !start_url_ok("https://example.com/start") && !start_url_ok("http://example.awsapps.com/start"));
    }

    const CONFIG: &str = "[default]\nregion = eu-west-1\n\n[profile shop-admin]\nrole_arn = arn:aws:iam::123456789012:role/shop-admin\nsource_profile = default\nregion=us-east-1\n\n[profile work]\nsso_session = main\nsso_account_id = 123456789012\nsso_role_name = Viewer\n\n[sso-session main]\nsso_start_url = https://example.awsapps.com/start\nsso_region = eu-central-1\n\n[profile old-sso]\nsso_start_url = https://example.awsapps.com/start\nsso_region = eu-central-1\nsso_account_id = 123456789012\nsso_role_name = Viewer\n\n[profile tool]\ncredential_process = /usr/local/bin/some-tool\n# a comment\n[profile nothing]\nregion = eu-west-1\n";
    const CREDENTIALS: &str = "[default]\naws_access_key_id = AKIAIOSFODNN7EXAMPLE\naws_secret_access_key = wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\n\n[temp]\naws_access_key_id=AKIAIOSFODNN7EXAMPLE\naws_secret_access_key=wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY\naws_session_token=made-up\n";

    #[test]
    fn web_identity_stays_in_the_post_body(){
        let home=std::env::temp_dir().join(format!("kubedog-web-{}",std::process::id()));
        std::fs::create_dir(&home).unwrap();
        let dir=home.join(".aws/web-identity");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("shop"),"abc.def.ghi").unwrap();
        let arn="arn:aws:iam::123456789012:role/shop";
        let ask=|r:&Req|{
            assert_eq!(r.url,"https://sts.eu-west-1.amazonaws.com/");
            assert!(r.body.as_ref().unwrap().contains("WebIdentityToken=abc.def.ghi"));
            Ok((403,"abc.def.ghi".into()))
        };
        assert!(!web_role(&ask,&home,"eu-west-1",arn,"~/.aws/web-identity/shop").unwrap_err().contains("abc.def"));
        let never=|_:&Req|panic!("unexpected request");
        assert!(web_role(&never,&home,"eu-west-1",arn,"~/.aws/credentials").is_err());
        assert!(web_role(&never,&home,"cn-north-1",arn,"~/.aws/web-identity/shop").is_err());
        std::fs::remove_dir_all(home).unwrap();
    }
    #[test]
    fn profiles_of_a_computer() {
        let all = profiles(CONFIG, CREDENTIALS);
        let of = |n: &str| all.iter().find(|p| p.name == n).unwrap_or_else(|| panic!("no profile {n}"));
        assert_eq!(all.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["default", "nothing", "old-sso", "shop-admin", "temp", "tool", "work"]);
        assert_eq!((of("default").region.as_str(), &of("default").how), ("eu-west-1", &How::Keys(example())));
        assert!(matches!(&of("temp").how, How::Keys(k) if k.token.as_deref() == Some("made-up")));
        assert_eq!(of("shop-admin").how, How::Role { arn: "arn:aws:iam::123456789012:role/shop-admin".into(), source: "default".into() });
        let sso = How::Sso { start_url: "https://example.awsapps.com/start".into(), sso_region: "eu-central-1".into(), account: "123456789012".into(), role: "Viewer".into() };
        assert_eq!((&of("work").how, &of("old-sso").how), (&sso, &sso));
        assert!(matches!(&of("tool").how, How::No(why) if why.contains("credential_process")));
        assert!(matches!(&of("nothing").how, How::No(_)));
        assert!(profiles("", "").is_empty());
        // A secret is never printed with a profile.
        assert!(!format!("{:?}", all).contains("wJalr"));
    }

    /// A stand-in for the clouds: answers by the start of the address, and remembers what was asked.
    struct Cloud {
        answers: Vec<(&'static str, u16, String)>,
        asked: RefCell<Vec<Req>>,
    }

    impl Cloud {
        fn new(answers: Vec<(&'static str, u16, String)>) -> Cloud {
            Cloud { answers, asked: RefCell::new(vec![]) }
        }

        fn ask(&self, r: &Req) -> Result<(u16, String), String> {
            assert!(host_of(&r.url).is_some_and(host_ok), "asked outside the clouds: {}", r.url);
            self.asked.borrow_mut().push(r.clone());
            self.answers.iter().find(|a| r.url.starts_with(a.0)).map(|a| (a.1, a.2.clone())).ok_or_else(|| format!("nothing answers at {}", r.url))
        }
    }

    #[test]
    fn eks_clusters_are_listed_and_described() {
        let cloud = Cloud::new(vec![
            ("https://eks.eu-west-1.amazonaws.com/clusters?", 200, json!({ "clusters": ["web", "shop", "odd name"] }).to_string()),
            ("https://eks.eu-west-1.amazonaws.com/clusters/shop", 200, json!({ "cluster": { "endpoint": "https://ABC.gr7.eu-west-1.eks.amazonaws.com", "certificateAuthority": { "data": "Y2E=" } } }).to_string()),
            ("https://eks.eu-west-1.amazonaws.com/clusters/web", 200, json!({ "cluster": { "status": "CREATING" } }).to_string()),
            ("https://eks.us-east-1.amazonaws.com/", 403, "{\"message\":\"account 123456789012 may not\"}".into()),
        ]);
        let ask = |r: &Req| cloud.ask(r);
        assert_eq!(eks_list(&ask, &example(), "eu-west-1", 1369353600).unwrap(), ["shop", "web"]);
        let asked = cloud.asked.borrow()[0].clone();
        assert!(asked.headers.iter().any(|h| h.0 == "authorization" && h.1.starts_with("AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20130524/eu-west-1/eks/aws4_request, SignedHeaders=host;x-amz-date, Signature=")));
        assert!(asked.body.is_none() && asked.headers.iter().all(|h| h.0 != "host"));
        assert_eq!(eks_describe(&ask, &example(), "eu-west-1", "shop", 0).unwrap(), Found { name: "shop".into(), place: "eu-west-1".into(), server: "https://ABC.gr7.eu-west-1.eks.amazonaws.com".into(), ca: "Y2E=".into() });
        assert!(eks_describe(&ask, &example(), "eu-west-1", "web", 0).unwrap_err().contains("no address yet"));
        // A refusal is said in Kubedog's words: the cloud's own text (it names an account) isn't passed on.
        let e = eks_list(&ask, &example(), "us-east-1", 0).unwrap_err();
        assert!(e.contains("403") && !e.contains("123456789012"), "{e}");
        assert!(eks_list(&ask, &example(), "eu-west-1/../x", 0).is_err());
    }

    #[test]
    fn a_role_is_taken() {
        let xml = "<AssumeRoleResponse><AssumeRoleResult><Credentials><AccessKeyId>ASIAEXAMPLE</AccessKeyId><SecretAccessKey>made-up-secret</SecretAccessKey><SessionToken>made-up-token</SessionToken><Expiration>2015-08-30T13:36:00Z</Expiration></Credentials></AssumeRoleResult></AssumeRoleResponse>";
        let cloud = Cloud::new(vec![("https://sts.eu-west-1.amazonaws.com/", 200, xml.into())]);
        let ask = |r: &Req| cloud.ask(r);
        let k = assume_role(&ask, &example(), "eu-west-1", "arn:aws:iam::123456789012:role/shop-admin", 1440938160).unwrap();
        assert_eq!((k.id.as_str(), k.token.as_deref(), k.until), ("ASIAEXAMPLE", Some("made-up-token"), Some(1440941760)));
        let asked = cloud.asked.borrow()[0].clone();
        assert_eq!(asked.body.as_deref(), Some("Action=AssumeRole&Version=2011-06-15&RoleArn=arn%3Aaws%3Aiam%3A%3A123456789012%3Arole%2Fshop-admin&RoleSessionName=kubedog"));
        assert!(assume_role(&ask, &example(), "eu-west-1", "not a role", 0).is_err());
    }

    #[test]
    fn a_browser_sign_in() {
        let cloud = Cloud::new(vec![
            ("https://oidc.eu-central-1.amazonaws.com/client/register", 200, json!({ "clientId": "cid", "clientSecret": "csecret" }).to_string()),
            ("https://oidc.eu-central-1.amazonaws.com/device_authorization", 200, json!({ "deviceCode": "dev", "userCode": "ABCD-EFGH", "verificationUriComplete": "https://device.sso.eu-central-1.amazonaws.com/?user_code=ABCD-EFGH", "interval": 1, "expiresIn": 600 }).to_string()),
            ("https://oidc.eu-central-1.amazonaws.com/token", 400, json!({ "error": "authorization_pending" }).to_string()),
            ("https://portal.sso.eu-central-1.amazonaws.com/assignment/accounts", 200, json!({ "accountList": [{ "accountId": "123456789012", "accountName": "shop" }] }).to_string()),
            ("https://portal.sso.eu-central-1.amazonaws.com/assignment/roles", 200, json!({ "roleList": [{ "roleName": "Viewer" }] }).to_string()),
            ("https://portal.sso.eu-central-1.amazonaws.com/federation/credentials", 200, json!({ "roleCredentials": { "accessKeyId": "ASIAEXAMPLE", "secretAccessKey": "s", "sessionToken": "t", "expiration": 1440941760000i64 } }).to_string()),
        ]);
        let ask = |r: &Req| cloud.ask(r);
        let d = sso_begin(&ask, "eu-central-1", "https://example.awsapps.com/start", 1000).unwrap();
        assert_eq!((d.user_code.as_str(), d.interval, d.until), ("ABCD-EFGH", 1, 1600));
        // Not signed in yet: no error, no login.
        assert!(sso_poll(&ask, "eu-central-1", "https://example.awsapps.com/start", &d, 1001).unwrap().is_none());
        let done = Cloud::new(vec![("https://oidc.eu-central-1.amazonaws.com/token", 200, json!({ "accessToken": "acc", "expiresIn": 28800, "refreshToken": "ref" }).to_string())]);
        let s = sso_poll(&|r: &Req| done.ask(r), "eu-central-1", "https://example.awsapps.com/start", &d, 1002).unwrap().unwrap();
        assert_eq!((s.access.as_str(), s.access_until, s.refresh.as_deref()), ("acc", 29802, Some("ref")));
        assert_eq!(Sso::from_json(&s.json()), Some(s.clone()));
        assert_eq!(sso_accounts(&ask, &s).unwrap(), [("123456789012".to_string(), "shop".to_string())]);
        assert_eq!(sso_roles(&ask, &s, "123456789012").unwrap(), ["Viewer"]);
        let k = sso_keys(&ask, &s, "123456789012", "Viewer").unwrap();
        assert_eq!((k.id.as_str(), k.until), ("ASIAEXAMPLE", Some(1440941760)));
        assert!(cloud.asked.borrow().iter().filter(|r| r.url.contains("portal.sso")).all(|r| r.headers.iter().any(|h| h.0 == "x-amz-sso_bearer_token" && h.1 == "acc")));
        // Still good: nothing is asked. Nearly ended: renewed without the browser. No way to renew: sign in again.
        assert_eq!(sso_fresh(&ask, &s, 2000).unwrap(), s);
        let renewed = sso_fresh(&|r: &Req| done.ask(r), &s, 29800).unwrap();
        assert_eq!((renewed.access_until, renewed.refresh.as_deref()), (29800 + 28800, Some("ref")));
        assert!(sso_fresh(&ask, &Sso { refresh: None, ..s.clone() }, 29800).unwrap_err().contains("Sign in again"));
        // A page that isn't AWS's own is never opened.
        let odd = Cloud::new(vec![
            ("https://oidc.eu-central-1.amazonaws.com/client/register", 200, json!({ "clientId": "cid", "clientSecret": "csecret" }).to_string()),
            ("https://oidc.eu-central-1.amazonaws.com/device_authorization", 200, json!({ "deviceCode": "dev", "userCode": "A", "verificationUriComplete": "https://example.com/?user_code=A" }).to_string()),
        ]);
        assert!(sso_begin(&|r: &Req| odd.ask(r), "eu-central-1", "https://example.awsapps.com/start", 0).is_err());
        assert!(sso_begin(&ask, "eu-central-1", "https://example.com/start", 0).is_err());
    }

    #[test]
    fn google_logins_and_clusters() {
        let user = json!({ "type": "authorized_user", "client_id": "cid", "client_secret": "cs", "refresh_token": "1//made-up" }).to_string();
        let login = google_login(&user).unwrap();
        assert!(google_login("{}").is_err() && google_login("nonsense").is_err());
        assert!(google_login(&json!({ "type": "external_account" }).to_string()).unwrap_err().contains("external_account"));
        assert!(google_login(&json!({ "type": "service_account", "client_email": "reader@example-project.iam.gserviceaccount.com" }).to_string()).unwrap_err().contains("incomplete"));
        // A key that isn't one is said so, not signed with.
        let bad = Google::Account { email: "reader@example-project.iam.gserviceaccount.com".into(), key_pem: "-----BEGIN PRIVATE KEY-----\nbm90IGEga2V5\n-----END PRIVATE KEY-----\n".into(), project: "example-project".into() };
        let cloud = Cloud::new(vec![
            ("https://oauth2.googleapis.com/token", 200, json!({ "access_token": "ya29.made-up", "expires_in": 3599 }).to_string()),
            ("https://cloudresourcemanager.googleapis.com/v1/projects", 200, json!({ "projects": [{ "projectId": "example-project", "name": "Shop" }, { "projectId": "gone-project", "lifecycleState": "DELETE_REQUESTED" }] }).to_string()),
            (
                "https://container.googleapis.com/v1/projects/example-project/locations/-/clusters",
                200,
                json!({ "clusters": [{ "name": "shop", "location": "europe-west4", "endpoint": "192.0.2.10", "masterAuth": { "clusterCaCertificate": "Y2E=" } }, { "name": "half", "location": "europe-west4-a" }] }).to_string(),
            ),
        ]);
        let ask = |r: &Req| cloud.ask(r);
        assert!(google_token(&ask, &bad, 0).unwrap_err().contains("key can't be used"));
        assert_eq!(google_token(&ask, &login, 1000).unwrap(), ("ya29.made-up".to_string(), 4599));
        assert_eq!(cloud.asked.borrow()[0].body.as_deref(), Some("grant_type=refresh_token&client_id=cid&client_secret=cs&refresh_token=1%2F%2Fmade-up"));
        assert_eq!(google_projects(&ask, "ya29.made-up").unwrap(), [("example-project".to_string(), "Shop".to_string())]);
        assert_eq!(gke_list(&ask, "ya29.made-up", "example-project").unwrap(), [Found { name: "shop".into(), place: "europe-west4".into(), server: "https://192.0.2.10".into(), ca: "Y2E=".into() }]);
        assert!(gke_list(&ask, "t", "Example/../x").is_err());
        let ended = Cloud::new(vec![("https://oauth2.googleapis.com/token", 400, json!({ "error": "invalid_grant" }).to_string())]);
        assert!(google_token(&|r: &Req| ended.ask(r), &login, 0).unwrap_err().contains("has ended"));
    }

    #[test]
    fn the_kubeconfig_file_holds_no_secret() {
        let ways = [
            Way::AwsProfile { profile: "shop-admin".into(), region: "eu-west-1".into(), cluster: "shop".into() },
            Way::AwsKeys { login: "keys-1".into(), region: "eu-west-1".into(), cluster: "shop".into() },
            Way::AwsSso { login: "sso-abc".into(), account: "123456789012".into(), role: "Viewer".into(), region: "eu-west-1".into(), cluster: "shop".into() },
            Way::GoogleSaved,
            Way::GoogleKey { login: "key-1".into() },
        ];
        for w in &ways {
            assert_eq!(Way::from_args(&w.args()).as_ref(), Some(w));
        }
        for odd in [vec!["aws", "keys", "a b", "eu-west-1", "shop"], vec!["aws", "profile", "p", "eu-west-1.example.com", "shop"], vec!["aws", "keys", "k", "eu-west-1", "shop;rm"], vec!["google", "key", "../x"], vec!["azure"], vec![]] {
            assert_eq!(Way::from_args(&odd.iter().map(|s| s.to_string()).collect::<Vec<_>>()), None, "{odd:?}");
        }
        let e = Entry { context: context_name(true, "shop-admin", "eu-west-1", "shop"), server: "https://ABC.gr7.eu-west-1.eks.amazonaws.com".into(), ca: "Y2E=".into(), way: ways[0].clone() };
        assert_eq!(e.context, "eks_shop-admin_eu-west-1_shop");
        assert_eq!(Entry::from_json(&e.json()), Some(e.clone()));
        let v: Value = serde_json::from_str(&kubeconfig(&[e.clone()], "/Applications/Kubedog.app/Contents/MacOS/kubedog")).unwrap();
        assert_eq!(v["users"][0]["user"]["exec"]["args"], json!(["--cluster-token", "aws", "profile", "shop-admin", "eu-west-1", "shop"]));
        assert_eq!(v["users"][0]["user"]["exec"]["interactiveMode"], "Never");
        assert_eq!(v["clusters"][0]["cluster"]["server"], "https://ABC.gr7.eu-west-1.eks.amazonaws.com");
        assert_eq!(v["contexts"][0]["context"], json!({ "cluster": e.context, "user": e.context }));
        // An entry with an address that isn't one is dropped when the settings are read.
        let mut odd = e.json();
        odd["server"] = json!("http://192.0.2.1");
        assert_eq!(Entry::from_json(&odd), None);
    }

    /// The note a service account signs, checked by another program. By hand, with a key made for the try:
    /// `openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 -out key.pem`, then
    /// `KUBEDOG_TEST_KEY=key.pem KUBEDOG_TEST_OUT=dir cargo test a_note_signed -- --ignored`, then
    /// `openssl dgst -sha256 -verify <(openssl pkey -in key.pem -pubout) -signature dir/sig dir/text`.
    #[test]
    #[ignore]
    fn a_note_signed_for_real() {
        let pem = std::fs::read_to_string(std::env::var("KUBEDOG_TEST_KEY").expect("KUBEDOG_TEST_KEY")).unwrap();
        let jwt = google_jwt("reader@example-project.iam.gserviceaccount.com", &pem, 1440938160).unwrap();
        let parts: Vec<&str> = jwt.split('.').collect();
        assert_eq!(parts.len(), 3);
        let claims: Value = serde_json::from_slice(&b64_read(parts[1]).unwrap()).unwrap();
        assert_eq!((claims["aud"].as_str(), claims["exp"].as_i64()), (Some("https://oauth2.googleapis.com/token"), Some(1440941760)));
        let out = std::path::PathBuf::from(std::env::var("KUBEDOG_TEST_OUT").expect("KUBEDOG_TEST_OUT"));
        std::fs::write(out.join("text"), format!("{}.{}", parts[0], parts[1])).unwrap();
        std::fs::write(out.join("sig"), b64_read(parts[2]).unwrap()).unwrap();
    }

    /// A keychain in memory.
    fn world<'a>(ask: Ask<'a>, store: &'a RefCell<HashMap<String, String>>, kept: &'a dyn Fn(&str) -> Result<Option<String>, String>, keep: &'a dyn Fn(&str, &str) -> Result<(), String>, home: &std::path::Path, now: i64) -> World<'a> {
        let _ = store;
        World { ask, kept, keep, home: home.to_path_buf(), now }
    }

    #[test]
    fn a_token_for_kubectl() {
        let home = std::env::temp_dir().join(format!("kubedog-cloudauth-{}", std::process::id()));
        std::fs::create_dir_all(home.join(".aws")).unwrap();
        std::fs::write(home.join(".aws").join("config"), CONFIG).unwrap();
        std::fs::write(home.join(".aws").join("credentials"), CREDENTIALS).unwrap();
        let store: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
        let kept = |n: &str| Ok(store.borrow().get(n).cloned());
        let keep = |n: &str, s: &str| {
            store.borrow_mut().insert(n.to_string(), s.to_string());
            Ok(())
        };
        let xml = "<Credentials><AccessKeyId>ASIAEXAMPLE</AccessKeyId><SecretAccessKey>s</SecretAccessKey><SessionToken>t</SessionToken><Expiration>2015-08-30T13:36:00Z</Expiration></Credentials>";
        let cloud = Cloud::new(vec![("https://sts.us-east-1.amazonaws.com/", 200, xml.into()), ("https://oauth2.googleapis.com/token", 200, json!({ "access_token": "ya29.made-up", "expires_in": 3600 }).to_string())]);
        let ask = |r: &Req| cloud.ask(r);
        let now = 1440938160;
        let w = world(&ask, &store, &kept, &keep, &home, now);
        // Keys in a file: made on this computer, nothing asked.
        let (tok, until) = token(&w, &Way::AwsProfile { profile: "default".into(), region: "eu-west-1".into(), cluster: "shop".into() }).unwrap();
        assert!(tok.starts_with("k8s-aws-v1.") && until == now + EKS_TOKEN_SECS && cloud.asked.borrow().is_empty());
        // A role: asked once, then the keys are kept until shortly before they end.
        let role = Way::AwsProfile { profile: "shop-admin".into(), region: "eu-west-1".into(), cluster: "shop".into() };
        token(&w, &role).unwrap();
        token(&w, &role).unwrap();
        assert_eq!(cloud.asked.borrow().len(), 1);
        let later = world(&ask, &store, &kept, &keep, &home, now + 3500);
        token(&later, &role).unwrap();
        assert_eq!(cloud.asked.borrow().len(), 2);
        // A profile Kubedog can't use says why; one that's gone says so.
        assert!(token(&w, &Way::AwsProfile { profile: "tool".into(), region: "eu-west-1".into(), cluster: "shop".into() }).unwrap_err().contains("credential_process"));
        assert!(token(&w, &Way::AwsProfile { profile: "gone".into(), region: "eu-west-1".into(), cluster: "shop".into() }).unwrap_err().contains("isn't on this computer"));
        // Typed keys come from the keychain; without them, kubectl is told to log in.
        let typed = Way::AwsKeys { login: "keys-1".into(), region: "eu-west-1".into(), cluster: "shop".into() };
        assert!(token(&w, &typed).unwrap_err().starts_with(ENDED));
        keep(&login_name("keys-1"), &json!({ "id": "AKIAIOSFODNN7EXAMPLE", "secret": "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY" }).to_string()).unwrap();
        assert!(token(&w, &typed).unwrap().0.starts_with("k8s-aws-v1."));
        // A browser sign-in that isn't there: log in.
        assert!(token(&w, &Way::AwsSso { login: "sso-abc".into(), account: "123456789012".into(), role: "Viewer".into(), region: "eu-west-1".into(), cluster: "shop".into() }).unwrap_err().starts_with(ENDED));
        // Google: the token is asked for once and kept for its hour.
        keep(&login_name("key-1"), &json!({ "type": "authorized_user", "client_id": "cid", "client_secret": "cs", "refresh_token": "r" }).to_string()).unwrap();
        let before = cloud.asked.borrow().len();
        let g = Way::GoogleKey { login: "key-1".into() };
        assert_eq!(token(&w, &g).unwrap(), ("ya29.made-up".to_string(), now + 3540));
        token(&w, &g).unwrap();
        assert_eq!(cloud.asked.borrow().len(), before + 1);
        // A browser sign-in that can't be renewed because the network is away isn't "log in again"…
        let old = Sso { sso_region: "eu-central-1".into(), start_url: "https://example.awsapps.com/start".into(), client_id: "c".into(), client_secret: "s".into(), access: "a".into(), access_until: now - 10, refresh: Some("r".into()) };
        keep(&login_name("sso-abc"), &old.json().to_string()).unwrap();
        let sso = Way::AwsSso { login: "sso-abc".into(), account: "123456789012".into(), role: "Viewer".into(), region: "eu-west-1".into(), cluster: "shop".into() };
        let e = token(&w, &sso).unwrap_err();
        assert!(!e.starts_with(ENDED), "{e}");
        // …one that AWS won't renew is.
        let gone = Cloud::new(vec![("https://oidc.eu-central-1.amazonaws.com/token", 400, json!({ "error": "invalid_grant" }).to_string())]);
        let ask_gone = |r: &Req| gone.ask(r);
        let w_gone = world(&ask_gone, &store, &kept, &keep, &home, now);
        assert!(token(&w_gone, &sso).unwrap_err().starts_with(ENDED));
        // gcloud's saved login isn't there.
        assert!(token(&w, &Way::GoogleSaved).unwrap_err().starts_with(ENDED));
        let _ = std::fs::remove_dir_all(&home);
    }
}
