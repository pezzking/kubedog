//! Dex: the parts that decide (no drawing): what a line of its log means (and how it's cleaned of what could
//! identify a person), the figures behind the charts, where its storage is and whether that is well, the verdict
//! and what to do. Everything here is pure, and tested at the bottom.

use super::config::{self, Config};
use super::*;

// ---------- the log ----------

/// What a line of Dex's log says went wrong, as one of Kubedog's own rules.
pub(super) fn log_rule(line: &str) -> Option<&'static str> {
    let l = line.to_lowercase();
    let has = |x: &str| l.contains(x);
    let net = has("connection refused") || has("no such host") || has("i/o timeout") || has("no route to host") || has("connection reset") || has("network is unreachable") || has("context deadline exceeded");
    if has("unregistered redirect_uri") || has("invalid redirect_uri") {
        Some("redirect")
    } else if has("password authentication failed") || has("access denied for user") || (has("role") && has("does not exist")) || has("no pg_hba.conf entry") {
        Some("storage-auth")
    } else if has("ssl is not enabled on the server") || has("server does not support ssl") {
        Some("storage-ssl")
    } else if has("database") && has("does not exist") {
        Some("storage-db")
    } else if (has("failed to initialize storage") || has("failed to open database") || has("failed to ping") || has("pq:") || has("sql:") || has(":5432") || has(":3306") || has(":2379")) && net {
        Some("storage-down")
    } else if (has("ldap result code 49") || has("ldap: initial bind") || has("ldap: bind") || (has("ldap") && has("invalid credentials"))) && !has("user") || has("ldap result code 49") || has("ldap: initial bind") {
        Some("ldap-bind")
    } else if has("ldap") && (net || has("result code 200") || has("network error") || has("starttls")) {
        Some("ldap-net")
    } else if has("x509") && (has("unknown authority") || has("not valid") || has("expired") || has("doesn't contain any ip sans") || has("cannot validate certificate") || has("is valid for") || has("failed to verify")) {
        Some("tls-trust")
    } else if has("did not match the issuer") || has("issuer did not match") || (has("oidc: issuer") && has("match")) {
        Some("issuer")
    } else if has("failed to open connector") || has("failed to create connector") || has("failed to initialize connector") || has("unknown connector type") || has("parse connector config") || has("connector type") && has("not supported") {
        Some("connector-config")
    } else if has("error parsing config file") || has("invalid config") || has("failed to parse config") || has("no storage supplied") || has("yaml: unmarshal") || has("yaml: line") || has("could not open config") || (has("config") && has("no such file or directory")) {
        Some("config-invalid")
    } else if has("failed to rotate keys") || has("failed to get keys") || has("failed to initialize signer") || has("keys rotation") && has("fail") {
        Some("keys")
    } else if has("address already in use") || has("failed to listen") {
        Some("port")
    } else {
        None
    }
}

/// (what is, what to do) for a rule.
pub(super) fn rule_words(rule: &str) -> (&'static str, &'static str) {
    match rule {
        "storage-down" => ("Its storage can't be reached", "Dex can't connect to the database (or etcd) its config names. Check that the host and port are right, that the database is running, and that a network policy lets Dex through."),
        "storage-auth" => ("Its storage refused the login", "The database says Dex's user or password isn't right. Check the user and password in Dex's config against the database's own; the one in the config may be older than the one set there."),
        "storage-ssl" => ("The database doesn't take TLS", "Dex asks for an encrypted connection and the database doesn't offer one. Turn TLS on in the database, or set the storage's ssl mode to disable if the network is yours."),
        "storage-db" => ("The database isn't there", "The server answers, but has no database of the name in Dex's config. Make it, or name the right one."),
        "ldap-bind" => ("LDAP refused Dex's own login", "The bind DN and password Dex uses to search the directory were refused (LDAP result code 49). Check bindDN and bindPW in the LDAP connector, and that the account isn't locked."),
        "ldap-net" => ("The LDAP server can't be reached", "Dex can't connect to the LDAP host in the connector, or the TLS handshake fails. Check the host and port, ldaps against StartTLS, and that a network policy or firewall lets Dex through."),
        "tls-trust" => ("A certificate isn't trusted", "Dex doesn't trust the certificate of a server it talks to (LDAP, an OIDC provider or the database): its authority is unknown, it has expired, or its name doesn't match. Add the authority (rootCA) to the connector, or renew the certificate."),
        "issuer" => ("The issuer doesn't match", "The address a provider announces as its issuer isn't the one written in the connector. Use the issuer exactly as the provider's /.well-known/openid-configuration says, with or without a slash at the end."),
        "connector-config" => ("A connector's settings are wrong", "Dex couldn't start one of its connectors. Check its type and the settings under its config; the log line says which one."),
        "config-invalid" => ("Dex can't read its config", "The config file is missing, isn't valid YAML, or lacks something Dex needs (issuer, storage). Check the file mounted in the pod, and its path in Dex's arguments."),
        "redirect" => ("A redirect address isn't registered", "An app asked Dex to send people back to an address its static client doesn't list. Add that exact address to the client's redirectURIs, or fix the address the app uses."),
        "keys" => ("Signing keys can't be rotated", "Dex couldn't make or store a new signing key, usually because its storage can't be written. Check the storage, then restart Dex."),
        "port" => ("A port is already taken", "Something else listens on a port Dex's config asks for (web, telemetry or gRPC). Give them different ports."),
        _ => ("Something went wrong", "See its log."),
    }
}

/// Words that mark a value in a log line as a person's or a secret: whatever follows them is left out.
const PRIVATE: [&str; 17] = ["username", "user", "email", "password", "token", "code", "secret", "state", "nonce", "id_token", "access_token", "refresh_token", "cookie", "authorization", "bearer", "login", "name"];

/// A line of the log with what could name a person or be a secret taken out: values after words like user, email,
/// token and code (`email=…`, `"email":"…"`), addresses of mail, and long runs that look like tokens or keys.
pub(super) fn redact(line: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        // A word, and what follows it.
        if chars[i].is_alphanumeric() || chars[i] == '_' {
            let s = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_' || chars[i] == '.' || chars[i] == '-' || chars[i] == '@' || chars[i] == '+' || chars[i] == '/' || chars[i] == '=') {
                i += 1;
            }
            let w: String = chars[s..i].iter().collect();
            // key=value glued: the value is cut at a space or at the end of a quote.
            let (key, glued) = match w.split_once('=') {
                Some((k, v)) if !k.is_empty() => (k.to_lowercase(), Some(v.to_string())),
                _ => (w.to_lowercase(), None),
            };
            let private = PRIVATE.contains(&key.trim_matches('"').trim_start_matches("client_").trim_end_matches("_secret"));
            if let (true, Some(v)) = (private, &glued) {
                out.push_str(&w[..w.len() - v.len()]);
                if v.starts_with('"') || (v.is_empty() && chars.get(i) == Some(&'"')) {
                    // A quoted value: up to the closing quote.
                    let mut j = if v.is_empty() { i + 1 } else { i };
                    while j < chars.len() && chars[j] != '"' {
                        j += 1;
                    }
                    out.push_str("\"…\"");
                    i = (j + 1).min(chars.len());
                } else {
                    out.push('…');
                }
                continue;
            }
            if w.contains('@') && w.contains('.') {
                out.push('…');
            } else if w.len() >= 32 && !w.contains('.') && w.chars().filter(|c| c.is_ascii_digit()).count() >= 2 && w.chars().any(|c| c.is_ascii_alphabetic()) || w.starts_with("eyJ") && w.len() > 16 {
                out.push('…');
            } else {
                out.push_str(&w);
            }
            continue;
        }
        // JSON: "email":"…" and "email": "…"
        if chars[i] == '"' {
            if let Some(end) = chars[i + 1..].iter().position(|c| *c == '"') {
                let key: String = chars[i + 1..i + 1 + end].iter().collect();
                let after = i + 2 + end;
                if PRIVATE.contains(&key.to_lowercase().as_str()) && chars.get(after) == Some(&':') {
                    let mut j = after + 1;
                    while chars.get(j) == Some(&' ') {
                        j += 1;
                    }
                    if chars.get(j) == Some(&'"') {
                        let close = chars[j + 1..].iter().position(|c| *c == '"').map(|p| j + 1 + p).unwrap_or(chars.len().saturating_sub(1));
                        out.push_str(&format!("\"{key}\":\"…\""));
                        i = close + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// The lines of a log that match a rule: the last one of each rule, cleaned and shortened.
pub(super) fn log_findings(pod: &str, text: &str) -> Vec<Value> {
    let mut out: Vec<(&'static str, String)> = vec![];
    for line in text.lines() {
        if let Some(r) = log_rule(line) {
            out.retain(|x| x.0 != r);
            out.push((r, truncate(redact(line.trim()).trim(), 300)));
        }
    }
    out.into_iter().map(|(r, line)| serde_json::json!({ "pod": pod, "rule": r, "line": line })).collect()
}

/// The findings kept in an answer: (pod, rule, line).
pub(super) fn findings(data: Option<&Value>) -> Vec<(String, String, String)> {
    data.map(|d| d["found"].as_array().into_iter().flatten().map(|x| (x["pod"].as_str().unwrap_or("").to_string(), x["rule"].as_str().unwrap_or("").to_string(), x["line"].as_str().unwrap_or("").to_string())).collect()).unwrap_or_default()
}

// ---------- small words ----------

/// The tag of an image as the version: "ghcr.io/dexidp/dex:v2.41.1" is "v2.41.1"; no tag means not pinned.
pub(super) fn version_of(image: &str) -> Option<String> {
    let (no_digest, digest) = match image.split_once('@') {
        Some((a, _)) => (a, true),
        None => (image, false),
    };
    let tag = no_digest.rsplit_once(':').filter(|x| !x.1.contains('/')).map(|x| x.1);
    match tag {
        Some("latest") | None if !digest => Some("latest".into()),
        Some(t) => Some(t.to_string()),
        None => None,
    }
}

/// How a connector's type is said: "ldap" as "LDAP", "github" as "GitHub".
pub(super) fn kind_name(kind: &str) -> String {
    match kind {
        "ldap" => "LDAP".into(),
        "github" => "GitHub".into(),
        "gitlab" => "GitLab".into(),
        "gitea" => "Gitea".into(),
        "google" => "Google".into(),
        "microsoft" => "Microsoft".into(),
        "oidc" => "OpenID Connect".into(),
        "oauth" => "OAuth 2".into(),
        "saml" => "SAML".into(),
        "openshift" => "OpenShift".into(),
        "bitbucket-cloud" => "Bitbucket".into(),
        "linkedin" => "LinkedIn".into(),
        "atlassian-crowd" => "Crowd".into(),
        "authproxy" => "An authenticating proxy".into(),
        "keystone" => "Keystone".into(),
        "local" => "Passwords in Dex".into(),
        "mockCallback" => "A test login".into(),
        "" => "unknown kind".into(),
        k => k.to_string(),
    }
}

/// How storage is said: "postgres" as "PostgreSQL".
pub(super) fn storage_name(kind: &str) -> String {
    match kind {
        "postgres" => "PostgreSQL".into(),
        "mysql" => "MySQL".into(),
        "sqlite3" => "SQLite file".into(),
        "etcd" => "etcd".into(),
        "kubernetes" => "Kubernetes kinds".into(),
        "memory" => "Memory".into(),
        "" => "not known".into(),
        k => k.to_string(),
    }
}

/// How a durations as Dex writes them ("720h") is said: "30 days".
pub(super) fn long_time(d: &str) -> String {
    let secs = |s: &str| -> Option<f64> {
        let mut total = 0.0;
        let mut num = String::new();
        let mut it = s.chars().peekable();
        while let Some(c) = it.next() {
            if c.is_ascii_digit() || c == '.' {
                num.push(c);
            } else {
                let unit = if c == 'm' && it.peek() == Some(&'s') {
                    it.next();
                    0.001
                } else {
                    match c {
                        'h' => 3600.0,
                        'm' => 60.0,
                        's' => 1.0,
                        _ => return None,
                    }
                };
                total += num.parse::<f64>().ok()? * unit;
                num.clear();
            }
        }
        num.is_empty().then_some(total)
    };
    let Some(s) = secs(d) else { return d.to_string() };
    if s >= 86400.0 * 2.0 && (s / 86400.0).fract() == 0.0 {
        format!("{} days", s / 86400.0)
    } else if s >= 3600.0 && (s / 3600.0).fract() == 0.0 {
        format!("{} hours", s / 3600.0)
    } else if s >= 60.0 && (s / 60.0).fract() == 0.0 {
        format!("{} minutes", s / 60.0)
    } else {
        d.to_string()
    }
}

/// What a handler of Dex's web server does, in words; None for what isn't about signing in (health, files, themes).
pub(super) fn handler_words(h: &str) -> Option<&'static str> {
    let h = h.trim_start_matches('/');
    let h = h.split_once('/').map(|x| x.0).unwrap_or(h);
    match h {
        "token" => Some("Tokens asked for"),
        "auth" => Some("Sign-ins started"),
        "callback" => Some("Sign-ins returned by a connector"),
        "approval" => Some("Approvals"),
        "userinfo" => Some("User info asked for"),
        "keys" => Some("Signing keys fetched"),
        ".well-known" => Some("Discovery asked for"),
        "device" => Some("Device logins"),
        "introspect" => Some("Introspections"),
        "" => Some("Requests to the front"),
        _ => None,
    }
}

// ---------- the figures ----------

pub(super) const LATELY: i64 = 300;
pub(super) const ERRORS: i64 = 600;
pub(super) const RATE: i64 = 150;

/// Where half and 95% of what a histogram counted lies.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Quant {
    pub p50: Option<f64>,
    pub p95: Option<f64>,
    pub lately: bool,
}

/// The value below which the share `q` lies, from buckets (upper edge, count up to it), as Prometheus works it out.
pub(super) fn quantile(buckets: &[(f64, f64)], q: f64) -> Option<f64> {
    let mut b: Vec<(f64, f64)> = buckets.to_vec();
    b.sort_by(|x, y| x.0.partial_cmp(&y.0).unwrap_or(std::cmp::Ordering::Equal));
    let total = b.last()?.1;
    if total <= 0.0 {
        return None;
    }
    let want = q * total;
    let (mut low, mut below) = (0.0, 0.0);
    for (le, n) in &b {
        if *n >= want {
            if le.is_infinite() {
                return Some(low);
            }
            return Some(if n - below > 0.0 { low + (le - low) * (want - below) / (n - below) } else { *le });
        }
        low = *le;
        below = *n;
    }
    None
}

/// The buckets kept in an answer: [[edge, count], ...] with the last edge a huge number.
pub(super) fn edges(h: &Value) -> Vec<(f64, f64)> {
    h["b"].as_array().into_iter().flatten().filter_map(|e| Some((e[0].as_f64().map(|x| if x >= 1e300 { f64::INFINITY } else { x })?, e[1].as_f64()?))).collect()
}

/// What a histogram counted between two readings; None when the edges differ or it started again between them.
pub(super) fn minus(new: &[(f64, f64)], old: &[(f64, f64)]) -> Option<Vec<(f64, f64)>> {
    if new.len() != old.len() || new.is_empty() {
        return None;
    }
    let mut out = vec![];
    for (a, b) in new.iter().zip(old) {
        if a.0 != b.0 && !(a.0.is_infinite() && b.0.is_infinite()) || a.1 < b.1 {
            return None;
        }
        out.push((a.0, a.1 - b.1));
    }
    Some(out)
}

fn quants(b: &[(f64, f64)]) -> Quant {
    Quant { p50: quantile(b, 0.5), p95: quantile(b, 0.95), lately: false }
}

/// The oldest reading within `span` seconds of the newest one (not the newest itself).
fn base(trail: &[(i64, Value)], span: i64) -> Option<&(i64, Value)> {
    let (last, rest) = trail.split_last()?;
    rest.iter().find(|x| last.0 - x.0 <= span)
}

/// How long a request takes: lately when two readings a few minutes apart count something new, else since the start.
pub(super) fn quant_now(trail: &[(i64, Value)], key: &str) -> Quant {
    let Some(last) = trail.last() else { return Quant::default() };
    let now = edges(&last.1[key]);
    if let Some(b) = base(trail, LATELY) {
        if let Some(d) = minus(&now, &edges(&b.1[key])).filter(|d| d.last().map(|x| x.1 > 0.0).unwrap_or(false)) {
            return Quant { lately: true, ..quants(&d) };
        }
    }
    quants(&now)
}

/// A counter's rate per second between each two readings; a restart leaves a gap, which is left out.
pub(super) fn rate_series(trail: &[(i64, Value)], key: &str) -> Vec<f64> {
    trail
        .windows(2)
        .filter_map(|w| {
            let (dt, a, b) = ((w[1].0 - w[0].0) as f64, w[0].1[key].as_f64()?, w[1].1[key].as_f64()?);
            (dt > 0.0 && b >= a).then(|| (b - a) / dt)
        })
        .collect()
}

/// What a counter gained within `span` seconds of the newest reading, and the seconds that covers.
fn gained(trail: &[(i64, Value)], key: &str, span: i64) -> (f64, f64) {
    let Some(last) = trail.last() else { return (0.0, 0.0) };
    let (mut sum, mut secs) = (0.0, 0.0);
    for w in trail.windows(2).filter(|w| last.0 - w[0].0 <= span) {
        if let (Some(a), Some(b)) = (w[0].1[key].as_f64(), w[1].1[key].as_f64()) {
            if b >= a && w[1].0 > w[0].0 {
                sum += b - a;
                secs += (w[1].0 - w[0].0) as f64;
            }
        }
    }
    (sum, secs)
}

pub(super) fn rate_now(trail: &[(i64, Value)], key: &str) -> Option<f64> {
    let (sum, secs) = gained(trail, key, RATE);
    (secs > 0.0).then(|| sum / secs)
}

/// What a counter gained within `span` seconds; None without two readings in it.
pub(super) fn counted(trail: &[(i64, Value)], key: &str, span: i64) -> Option<f64> {
    let (sum, secs) = gained(trail, key, span);
    (secs > 0.0).then_some(sum)
}

/// A percentile of a histogram over the readings: each point is the last few readings together.
pub(super) fn quant_series(trail: &[(i64, Value)], key: &str, q: f64) -> Vec<f64> {
    (1..trail.len())
        .filter_map(|i| {
            let from = i.saturating_sub(3);
            quantile(&minus(&edges(&trail[i].1[key]), &edges(&trail[from].1[key]))?, q)
        })
        .collect()
}

/// What the page says about how much it's used, from the readings kept. Rates are per minute.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Load {
    pub requests: Option<f64>,
    pub tokens: Option<f64>,
    pub signins: Option<f64>,
    /// Server errors (5xx) and refused requests (4xx) in the last ten minutes; None without two readings in them.
    pub errors: Option<f64>,
    pub refused: Option<f64>,
    pub total: Option<f64>,
    pub total_errors: Option<f64>,
    pub total_refused: Option<f64>,
    pub latency: Quant,
    pub span: i64,
}

pub(super) fn load(trail: &[(i64, Value)]) -> Option<Load> {
    let last = &trail.last()?.1;
    let per_min = |k: &str| rate_now(trail, k).map(|r| r * 60.0);
    Some(Load {
        requests: per_min("requests"),
        tokens: per_min("tokens"),
        signins: per_min("signins"),
        errors: counted(trail, "e5", ERRORS),
        refused: counted(trail, "e4", ERRORS),
        total: last["requests"].as_f64(),
        total_errors: last["e5"].as_f64(),
        total_refused: last["e4"].as_f64(),
        latency: quant_now(trail, "duration"),
        span: trail.last().map(|l| l.0).unwrap_or(0) - trail.first().map(|f| f.0).unwrap_or(0),
    })
}

/// The lines of the small charts, oldest first (rates per minute).
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Series {
    pub requests: Vec<f64>,
    pub tokens: Vec<f64>,
    pub signins: Vec<f64>,
    pub errors: Vec<f64>,
    pub refused: Vec<f64>,
    pub p50: Vec<f64>,
    pub p95: Vec<f64>,
}

pub(super) fn series(trail: &[(i64, Value)]) -> Series {
    let min = |k: &str| rate_series(trail, k).into_iter().map(|x| x * 60.0).collect::<Vec<_>>();
    Series { requests: min("requests"), tokens: min("tokens"), signins: min("signins"), errors: min("e5"), refused: min("e4"), p50: quant_series(trail, "duration", 0.5), p95: quant_series(trail, "duration", 0.95) }
}

/// Seconds as the page says them: "310 ms", "1.2 s".
pub(super) fn secs(s: f64) -> String {
    if s < 1.0 {
        format!("{:.0} ms", s * 1000.0)
    } else if s < 10.0 {
        format!("{s:.1} s")
    } else {
        format!("{s:.0} s")
    }
}

/// A rate per minute: "120", "3.4", "0".
pub(super) fn per_minute(x: f64) -> String {
    if x >= 10.0 {
        format!("{x:.0}")
    } else if x >= 0.05 {
        format!("{x:.1}")
    } else {
        "0".into()
    }
}

// ---------- the signing keys ----------

/// What the public keys of its /keys say, in words: how many and (shortened) which. The keys' own parts are never
/// kept. Err for an answer that isn't a key set.
pub(super) fn keys_of(body: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(body).ok()?;
    let keys = v["keys"].as_array()?;
    let ids: Vec<Value> = keys.iter().filter_map(|k| k["kid"].as_str()).map(|k| Value::from(k.chars().take(12).collect::<String>())).collect();
    Some(serde_json::json!({ "n": keys.len(), "ids": ids }))
}

/// What discovery says: the issuer it announces. Nothing else is kept.
pub(super) fn discovery_of(body: &str) -> Option<Value> {
    let v: Value = serde_json::from_str(body).ok()?;
    Some(serde_json::json!({ "issuer": v["issuer"].as_str().map(config::no_login) }))
}

/// How long the same keys have been served, as far as the readings show: when the set of key ids changed last,
/// or None when it hasn't since the first reading (it says "since Kubedog began looking").
pub(super) fn keys_changed(trail: &[(i64, Value)]) -> Option<i64> {
    let ids = |v: &Value| v["keys"]["ids"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect::<Vec<_>>());
    let mut at = None;
    let mut prev: Option<Vec<String>> = None;
    for (t, v) in trail {
        let now = ids(v);
        if let (Some(p), Some(n)) = (&prev, &now) {
            if p != n {
                at = Some(*t);
            }
        }
        if now.is_some() {
            prev = now;
        }
    }
    at
}

// ---------- where its storage is ----------

/// Where the storage is and how it is, for the page.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Where {
    pub tone: Tone,
    pub what: String,
    pub detail: String,
    /// A service in the cluster that leads to it, to open: (namespace, name).
    pub service: Option<(String, String)>,
}

/// A host as written in the storage settings: which service in the cluster it is, if it looks like one. The port is
/// taken off. None for a host outside the cluster (an address with dots that isn't `x.ns.svc`).
pub(super) fn service_of(host: &str, own_ns: &str) -> Option<(String, String)> {
    let h = host.rsplit_once(':').filter(|x| x.1.chars().all(|c| c.is_ascii_digit())).map(|x| x.0).unwrap_or(host);
    let h = h.trim_end_matches('.');
    if h.is_empty() || h.parse::<std::net::IpAddr>().is_ok() || h.starts_with('$') {
        return None;
    }
    let h = h.strip_suffix(".svc.cluster.local").or_else(|| h.strip_suffix(".svc")).unwrap_or(h);
    let parts: Vec<&str> = h.split('.').collect();
    match parts.as_slice() {
        [name] => Some((own_ns.to_string(), name.to_string())),
        [name, ns] if h != host.trim_end_matches('.') || !ns.contains('-') || true => Some((ns.to_string(), name.to_string())),
        _ => None,
    }
}

fn pod_ready(p: &Value) -> bool {
    p["status"]["conditions"].as_array().into_iter().flatten().any(|c| c["type"] == "Ready" && c["status"] == "True")
}

/// Where Postgres or MySQL is, and whether it's well: a CloudNativePG cluster behind a service, a service with
/// pods, or somewhere outside. `services` and `pods` are None when they aren't read (or may not be).
pub(super) fn db_where(cfg: &Config, own_ns: &str, services: Option<&[&Value]>, pods: Option<&[&Value]>, cnpg: &[Value]) -> Where {
    let host = cfg.storage.host.as_str();
    let kind = storage_name(&cfg.storage.kind);
    let db = if cfg.storage.database.is_empty() { String::new() } else { format!(", database {}", cfg.storage.database) };
    if host.is_empty() {
        return Where { tone: Tone::Muted, what: format!("{kind}: no host in the config"), detail: "The config names no host for the storage.".into(), service: None };
    }
    if let Some(var) = config::env_ref(host) {
        return Where { tone: Tone::Muted, what: format!("{kind}: host from the environment ({var}){db}"), detail: "The host is read from an environment variable, so Kubedog can't say which database that is.".into(), service: None };
    }
    let Some((ns, name)) = service_of(host, own_ns) else {
        return Where { tone: Tone::Muted, what: format!("{kind} at {host}{db}"), detail: "Outside the cluster (or not a service name): Kubedog can't see how it is. Dex's log says if it can't reach it.".into(), service: None };
    };
    let Some(services) = services else {
        return Where { tone: Tone::Muted, what: format!("{kind}: {host}{db}"), detail: "Services can't be read with this account, so it can't be said which one this is.".into(), service: None };
    };
    let Some(svc) = services.iter().find(|s| s["metadata"]["name"].as_str() == Some(name.as_str()) && s["metadata"]["namespace"].as_str() == Some(ns.as_str())) else {
        return Where { tone: Tone::Warning, what: format!("{kind}: no service {name} in {ns}{db}"), detail: format!("The host {host} looks like a service in this cluster, but there is none named {name} in {ns}. If it's outside the cluster, Dex's log says if it can reach it."), service: None };
    };
    let open = Some((ns.clone(), name.clone()));
    // A CloudNativePG cluster: the service carries its name.
    let labels = &svc["metadata"]["labels"];
    let cluster = labels["cnpg.io/cluster"].as_str().map(String::from).or_else(|| svc["spec"]["selector"]["cnpg.io/cluster"].as_str().map(String::from));
    if let Some(c) = cluster {
        let mut role = String::new();
        let suffix = name.rsplit('-').next().unwrap_or("");
        let write_note = match suffix {
            "ro" => {
                role = " (read-only copies)".into();
                Some("This service leads to the read-only copies, but Dex writes: use the -rw service.")
            }
            "r" => Some("This service may lead to a read-only copy, but Dex writes: use the -rw service."),
            _ => None,
        };
        let found = cnpg.iter().find(|o| o["metadata"]["name"].as_str() == Some(c.as_str()) && o["metadata"]["namespace"].as_str() == Some(ns.as_str()));
        return match found {
            Some(o) => {
                let phase = o["status"]["phase"].as_str().unwrap_or("not known");
                let (want, ready) = (o["spec"]["instances"].as_i64().unwrap_or(0), o["status"]["readyInstances"].as_i64().unwrap_or(0));
                let healthy = phase.to_lowercase().contains("healthy") && ready >= want;
                let tone = if write_note.is_some() { Tone::Warning } else if healthy { Tone::Success } else if ready == 0 { Tone::Danger } else { Tone::Warning };
                let mut detail = format!("{phase}: {ready} of {want} instances ready.");
                if let Some(w) = write_note {
                    detail.push(' ');
                    detail.push_str(w);
                }
                Where { tone, what: format!("{kind}: CloudNativePG cluster {c} in {ns}{role}{db}"), detail, service: open }
            }
            None => Where { tone: Tone::Muted, what: format!("{kind}: CloudNativePG cluster {c} in {ns}{role}{db}"), detail: format!("{} Its state isn't read here (the Postgres page shows it).", write_note.unwrap_or("")).trim().to_string(), service: open },
        };
    }
    // Any other service: the pods behind it.
    let sel = &svc["spec"]["selector"];
    let Some(pods) = pods else {
        return Where { tone: Tone::Muted, what: format!("{kind}: service {name} in {ns}{db}"), detail: "Pods can't be read with this account.".into(), service: open };
    };
    if !sel.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
        return Where { tone: Tone::Muted, what: format!("{kind}: service {name} in {ns}{db}"), detail: "The service has no selector (its addresses are set by hand): Kubedog can't see what is behind it.".into(), service: open };
    }
    let behind: Vec<&&Value> = pods.iter().filter(|p| p["metadata"]["namespace"].as_str() == Some(ns.as_str()) && podnet::selector_matches(sel, &p["metadata"]["labels"])).collect();
    let up = behind.iter().filter(|p| pod_ready(p)).count();
    let (tone, detail) = if behind.is_empty() {
        (Tone::Danger, "No pod is behind this service: nothing answers Dex.".to_string())
    } else if up == behind.len() {
        (Tone::Success, format!("{} of {} pods behind it ready.", up, behind.len()))
    } else if up == 0 {
        (Tone::Danger, format!("0 of {} pods behind it are ready: nothing answers Dex.", behind.len()))
    } else {
        (Tone::Warning, format!("{up} of {} pods behind it ready.", behind.len()))
    };
    Where { tone, what: format!("{kind}: service {name} in {ns}{db}"), detail, service: open }
}

/// What the storage is and how it stands. `crd` says whether the cluster has Dex's own kinds, when known.
pub(super) fn storage_where(cfg: &Config, replicas: usize, own_ns: &str, services: Option<&[&Value]>, pods: Option<&[&Value]>, cnpg: &[Value], crd: Option<bool>) -> Where {
    let s = &cfg.storage;
    match s.kind.as_str() {
        "memory" => {
            let extra = if replicas > 1 { format!(" With {replicas} pods, each has a memory of its own, so a sign-in that starts on one and ends on another fails.") } else { String::new() };
            Where { tone: if replicas > 1 { Tone::Danger } else { Tone::Warning }, what: "In memory".into(), detail: format!("Everything is lost when a pod restarts, and people are logged out.{extra} Meant for trying Dex."), service: None }
        }
        "sqlite3" => {
            let file = if s.file.is_empty() { String::new() } else { format!(" {}", s.file) };
            if replicas > 1 {
                Where { tone: Tone::Danger, what: format!("A file{file} on each pod"), detail: format!("With {replicas} pods, each has a file of its own, so a sign-in that starts on one and ends on another fails. Use a database."), service: None }
            } else {
                Where { tone: Tone::Muted, what: format!("A file{file} on the pod"), detail: "Lost when the pod is replaced, unless the file is on a volume.".into(), service: None }
            }
        }
        "kubernetes" => match crd {
            Some(false) => Where { tone: Tone::Danger, what: "Dex's own kinds in the cluster".into(), detail: "The kinds Dex keeps its state in (dex.coreos.com) aren't in this cluster, so Dex can't start. Install them, or let Dex make them.".into(), service: None },
            _ => Where { tone: Tone::Success, what: "Dex's own kinds in the cluster (dex.coreos.com)".into(), detail: "Its clients, sessions and keys are objects in the cluster, so every pod sees the same.".into(), service: None },
        },
        "etcd" => Where { tone: Tone::Muted, what: format!("etcd at {}", if s.endpoints.is_empty() { "an address not written".to_string() } else { s.endpoints.join(", ") }), detail: "Outside what Kubedog looks at: Dex's log says if it can't reach it.".into(), service: None },
        "postgres" | "mysql" => db_where(cfg, own_ns, services, pods, cnpg),
        "" => Where { tone: Tone::Warning, what: "not written".into(), detail: "The config names no storage, so Dex can't start.".into(), service: None },
        k => Where { tone: Tone::Muted, what: k.to_string(), detail: "A kind of storage Kubedog doesn't know.".into(), service: None },
    }
}

// ---------- what to say ----------

/// One thing Kubedog notices, with what to do about it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Note {
    pub tone: Tone,
    pub title: String,
    pub detail: String,
    pub todo: String,
}

/// Where a Dex stands, in a word.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum State {
    Working,
    /// Up, with something to look at.
    Look,
    /// Some of its pods are ready.
    Partly,
    Starting,
    Down,
    Broken,
}

impl State {
    pub fn word(self) -> &'static str {
        match self {
            State::Working => "Working",
            State::Look => "To look at",
            State::Partly => "Partly up",
            State::Starting => "Starting",
            State::Down => "Down",
            State::Broken => "Broken",
        }
    }
    pub fn tone(self) -> Tone {
        match self {
            State::Working => Tone::Success,
            State::Look | State::Partly => Tone::Warning,
            State::Starting => Tone::Info,
            State::Down | State::Broken => Tone::Danger,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Verdict {
    pub state: State,
    pub headline: String,
    pub why: Vec<String>,
    pub todo: Vec<String>,
}

/// Everything the notes and the verdict are worked out from.
pub(super) struct Input<'a> {
    pub f: &'a Found,
    pub cfg: Option<&'a Config>,
    pub data: Option<&'a Value>,
    pub load: Option<&'a Load>,
    pub storage: Option<&'a Where>,
    /// The hosts that ingresses and routes lead to this Dex by; None while they aren't known.
    pub hosts: Option<&'a [String]>,
    /// Whether the person agreed to look inside.
    pub allowed: bool,
}

fn crashing(state: &str) -> bool {
    matches!(state, "CrashLoopBackOff" | "Error" | "OOMKilled" | "RunContainerError" | "CreateContainerError")
}

/// Everything worth saying, worst first.
pub(super) fn notes(i: &Input, log: bool) -> Vec<Note> {
    let f = i.f;
    let mut out: Vec<Note> = vec![];
    let mut add = |tone: Tone, title: &str, detail: String, todo: &str| out.push(Note { tone, title: title.into(), detail, todo: todo.into() });
    let (up, all) = (f.pods.iter().filter(|p| p.ready).count(), f.pods.len());
    add(if up >= all { Tone::Success } else if up == 0 { Tone::Danger } else { Tone::Warning }, "Pods", format!("{up} of {all} ready"), "");
    if log {
        for (pod, rule, line) in findings(i.data) {
            let (title, what) = rule_words(&rule);
            add(Tone::Danger, title, format!("{what} In the log of {pod}: {line}"), "");
        }
    }
    let stuck = |s: &str| f.pods.iter().filter(|p| p.state == s).count();
    if stuck("Unschedulable") > 0 {
        add(Tone::Danger, &format!("{} can't be placed on a node", face::many(stuck("Unschedulable") as i64, "pod")), "No node takes them: not enough room, or a taint isn't tolerated.".into(), "See the pod's Scheduling tab.");
    }
    if stuck("OOMKilled") > 0 {
        add(Tone::Danger, "Killed for using too much memory", "The container's memory limit is lower than Dex needs.".into(), "Raise the memory limit of the Dex container.");
    }
    if stuck("ImagePullBackOff") + stuck("ErrImagePull") > 0 {
        add(Tone::Danger, "Its image can't be pulled", format!("The image is {}.", f.image), "See the pod's Events: the name, the tag, or the login to the registry.");
    }
    let crash = f.pods.iter().filter(|p| !p.ready && crashing(&p.state)).count();
    if crash > 0 && stuck("OOMKilled") == 0 {
        add(Tone::Danger, "It keeps stopping", format!("{} restarting. Dex stops at its start when its config or its storage is wrong.", face::many(crash as i64, "pod")), "Read the reason below, or the pod's log.");
    }
    if let Some(d) = i.data {
        let (asked, healthy) = (d["asked"].as_u64().unwrap_or(0), d["healthy"].as_u64().unwrap_or(0));
        if asked > 0 {
            if healthy >= asked {
                add(Tone::Success, "Health", "every ready pod says it's well (/healthz)".into(), "");
            } else {
                add(Tone::Danger, "Health", format!("{} of {asked} ready pods don't say they're well", asked - healthy), "Look at the log of those pods.");
            }
        }
        if let (0, Some(code)) = (d["got"].as_u64().unwrap_or(0), d["refused"].as_u64()) {
            add(Tone::Muted, "How much it's used isn't known", format!("its metrics answered {code}"), "");
        }
        if let Some(e) = i.load.and_then(|l| l.errors).filter(|e| *e >= 1.0) {
            add(Tone::Warning, "Server errors", format!("{:.0} in the last 10 minutes: Dex failed to answer.", e), "Read its log; a storage or connector that fails shows there.");
        }
        if let Some(r) = i.load.and_then(|l| l.refused).filter(|r| *r >= 5.0) {
            add(Tone::Muted, "Requests refused", format!("{r:.0} in the last 10 minutes. Usually an app with a wrong client ID or secret, or an address that isn't registered for it."), "");
        }
        if let Some(keys) = d["keys"].as_object() {
            if keys.get("n").and_then(|n| n.as_u64()) == Some(0) {
                add(Tone::Danger, "It serves no signing keys", "Its /keys is empty, so no app can check a token.".into(), "Look at the storage: keys are made and kept there.");
            }
        }
        if let (Some(c), Some(said)) = (i.cfg, d["discovery"]["issuer"].as_str()) {
            if !c.issuer.is_empty() && said.trim_end_matches('/') != c.issuer.trim_end_matches('/') {
                add(Tone::Warning, "It announces another issuer", format!("Its config says {}, and /.well-known/openid-configuration says {said}.", c.issuer), "Apps check tokens against the announced one: make them the same.");
            }
        }
        for e in d["errors"].as_array().into_iter().flatten().filter_map(|e| e.as_str()) {
            add(Tone::Warning, "Couldn't ask a pod", e.to_string(), "");
        }
    }
    if let Some(c) = i.cfg {
        if let Some(w) = i.storage {
            if matches!(w.tone, Tone::Warning | Tone::Danger) {
                add(w.tone, "Storage", format!("{}. {}", w.what, w.detail), "");
            }
        }
        if c.connectors.is_empty() && !c.password_db {
            add(Tone::Warning, "Nobody can sign in", "The config has no connectors and the passwords of its own are off.".into(), "Add a connector, or turn enablePasswordDB on with staticPasswords.");
        }
        for k in &c.connectors {
            let name = if k.id.is_empty() { kind_name(&k.kind) } else { k.id.clone() };
            for u in &k.unsafe_ {
                add(Tone::Warning, &format!("Connector {name}: not safe"), format!("{}{}.", u[..1].to_uppercase(), &u[1..]), "");
            }
            if !k.redirect.is_empty() && !c.issuer.is_empty() && k.redirect.trim_end_matches('/') != format!("{}/callback", c.issuer.trim_end_matches('/')) {
                add(Tone::Warning, &format!("Connector {name}: its redirect address differs"), format!("It sends people back to {}, and Dex's own callback is {}/callback. The provider has to be told the same address.", k.redirect, c.issuer.trim_end_matches('/')), "Make redirectURI the issuer plus /callback, and the same at the provider.");
            }
        }
        if c.issuer.starts_with("http://") && !config::host_of(&c.issuer).starts_with("localhost") && !config::host_of(&c.issuer).starts_with("127.") {
            add(Tone::Muted, "Its issuer isn't https", format!("{} is plain http: logins cross the network unencrypted, and many apps refuse such an issuer.", c.issuer), "");
        }
        if let (Some(h), false) = (i.hosts, c.issuer.is_empty()) {
            let host = config::host_of(&c.issuer);
            if !h.iter().any(|x| *x == host) {
                add(Tone::Muted, "No ingress or route for its issuer", format!("The issuer's host is {host}; the ingresses and routes that lead to this Dex are for {}.", if h.is_empty() { "no host".to_string() } else { h.join(", ") }), "If something else (a load balancer) carries that host, nothing is wrong.");
            }
        }
        if c.telemetry.is_empty() && f.telemetry_port.is_none() {
            add(Tone::Muted, "Its telemetry is off", "Without telemetry.http in the config Dex has no /healthz and /metrics of its own, so how much it's used isn't seen.".into(), "Add telemetry: http: 0.0.0.0:5558 to the config.");
        }
        if !c.grpc.is_empty() {
            add(Tone::Muted, "Its gRPC API is on", format!("It listens on {}: anyone who reaches that port can change clients, so keep it inside, with TLS.", c.grpc), "");
        }
        if c.storage.kind == "memory" || c.storage.kind == "sqlite3" {
            // said under Storage
        } else if all == 1 && up == 1 {
            add(Tone::Muted, "One pod only", "While it restarts nobody can sign in.".into(), "Two pods keep sign-in up through a restart (with storage they share).");
        }
    } else if all == 1 && up == 1 {
        add(Tone::Muted, "One pod only", "While it restarts nobody can sign in.".into(), "Two pods keep sign-in up through a restart (with storage they share).");
    }
    if let Some(v) = version_of(&f.image) {
        if v == "latest" {
            add(Tone::Muted, "Its image isn't pinned", "The tag is latest (or none): a restart may bring a newer Dex with other defaults.".into(), "Name a version.");
        }
    }
    let rank = |t: Tone| match t {
        Tone::Danger => 0,
        Tone::Warning => 1,
        _ => 2,
    };
    out.sort_by_key(|n| rank(n.tone));
    out
}

/// The state, a line in plain words, why, and what to do.
pub(super) fn verdict(i: &Input) -> Verdict {
    let f = i.f;
    let (up, all) = (f.pods.iter().filter(|p| p.ready).count(), f.pods.len());
    let list = notes(i, true);
    let bad: Vec<&Note> = list.iter().filter(|n| matches!(n.tone, Tone::Danger | Tone::Warning) && n.title != "Pods").collect();
    let danger = list.iter().filter(|n| n.tone == Tone::Danger && n.title != "Pods").count();
    let state = if up == all {
        if bad.is_empty() { State::Working } else { State::Look }
    } else if up == 0 {
        if f.pods.iter().any(|p| crashing(&p.state)) || danger > 0 && f.pods.iter().all(|p| p.restarts > 0) {
            State::Broken
        } else if f.pods.iter().all(|p| matches!(p.state.as_str(), "Pending" | "ContainerCreating" | "PodInitializing" | "" | "Not ready")) && f.pods.iter().all(|p| p.restarts == 0) {
            State::Starting
        } else {
            State::Down
        }
    } else {
        State::Partly
    };
    let signing = i.cfg.map(|c| {
        let mut kinds: Vec<String> = c.connectors.iter().map(|k| kind_name(&k.kind)).collect();
        if c.password_db {
            kinds.push("passwords kept in Dex".into());
        }
        kinds.dedup();
        match kinds.len() {
            0 => String::new(),
            1 => format!("People sign in with {}.", kinds[0]),
            n => format!("People sign in with {} or {}.", kinds[..n - 1].join(", "), kinds[n - 1]),
        }
    });
    let headline = match state {
        State::Working => format!("Dex is up: {up} of {all} pods ready."),
        State::Look => format!("Dex is up ({up} of {all} pods ready), with something to look at."),
        State::Partly => format!("Only {up} of {all} pods are ready: Dex answers, but with less room."),
        State::Starting => "Dex is starting: no pod is ready yet.".to_string(),
        State::Down => format!("Nobody can sign in: {} ready.", if all == 1 { "the pod isn't".to_string() } else { format!("none of the {} pods is", all) }),
        State::Broken => format!("Dex doesn't stay up: {} ready and {} stopping.", if all == 1 { "its pod isn't".to_string() } else { format!("none of its {} pods is", all) }, if all == 1 { "it keeps" } else { "they keep" }),
    };
    let mut why: Vec<String> = vec![];
    if matches!(state, State::Working | State::Look) {
        why.extend(signing.filter(|s| !s.is_empty()));
    }
    // A finding of the log is said by its title (what to do is below, and the line itself is on the page).
    why.extend(bad.iter().take(3).map(|n| match n.detail.split_once(" In the log of ") {
        Some(_) => n.title.clone(),
        None => format!("{}: {}", n.title, n.detail),
    }));
    if why.is_empty() && state == State::Working && !i.allowed {
        why.push("Look inside to see how it is used and whether it's well.".into());
    }
    let todo: Vec<String> = findings(i.data).first().map(|(_, r, _)| rule_words(r).1.to_string()).into_iter().chain(bad.iter().filter(|n| !n.todo.is_empty()).take(2).map(|n| n.todo.clone())).take(3).collect();
    Verdict { state, headline, why, todo }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rules_from_the_log() {
        let cases = [
            ("time=2026-12-17T10:00:00Z level=ERROR msg=\"failed to initialize storage: failed to connect to database: dial tcp 10.0.0.5:5432: connect: connection refused\"", "storage-down"),
            ("failed to initialize storage: pq: password authentication failed for user \"dex\"", "storage-auth"),
            ("failed to initialize storage: pq: SSL is not enabled on the server", "storage-ssl"),
            ("pq: database \"dex\" does not exist", "storage-db"),
            ("failed to initialize storage: dial tcp: lookup dex-db-rw on 10.96.0.10:53: no such host", "storage-down"),
            ("ldap: initial bind for user failed: LDAP Result Code 49 \"Invalid Credentials\"", "ldap-bind"),
            ("Failed to login user: ldap: failed to connect: dial tcp 192.0.2.10:636: i/o timeout", "ldap-net"),
            ("LDAP Result Code 200 \"Network Error\": remote error: tls: handshake failure", "ldap-net"),
            ("x509: certificate signed by unknown authority", "tls-trust"),
            ("oidc: issuer did not match the issuer returned by provider, expected \"https://sso.example.com\" got \"https://sso.example.com/\"", "issuer"),
            ("failed to initialize connector corp: parse connector config: yaml: unmarshal errors", "connector-config"),
            ("error parsing config file /etc/dex/config.yaml: yaml: line 4: mapping values are not allowed", "config-invalid"),
            ("Unregistered redirect_uri (\"http://localhost:5555/callback\").", "redirect"),
            ("failed to rotate keys: storage not reachable", "keys"),
            ("listen tcp 0.0.0.0:5556: bind: address already in use", "port"),
        ];
        for (line, rule) in cases {
            assert_eq!(log_rule(line), Some(rule), "{line}");
        }
        for fine in ["level=INFO msg=\"listening on\" server=http address=0.0.0.0:5556", "keys rotated", "performing authorization code flow"] {
            assert_eq!(log_rule(fine), None, "{fine}");
        }
        // Every rule has words of its own.
        for r in ["storage-down", "storage-auth", "storage-ssl", "storage-db", "ldap-bind", "ldap-net", "tls-trust", "issuer", "connector-config", "config-invalid", "redirect", "keys", "port"] {
            assert_ne!(rule_words(r).0, "Something went wrong", "{r}");
        }
    }

    #[test]
    fn a_log_line_is_cleaned_of_people_and_secrets() {
        let line = "time=2026-12-17T10:00:00Z level=ERROR msg=\"Failed to login user\" username=jane.doe@example.com email=\"jane.doe@example.com\" token=abc123def456 code=\"made-up-auth-code\" connector_id=ldap err=\"Unregistered redirect_uri\" id_token=eyJhbGciOiJSUzI1NiJ9.eyJzdWIiOiIxMjMifQ.c2lnbmF0dXJl client_secret=hunter2";
        let r = redact(line);
        for s in ["jane.doe", "abc123def456", "made-up-auth-code", "eyJhbGci", "hunter2", "@example.com"] {
            assert!(!r.contains(s), "{s} in {r}");
        }
        // What the rules and the reader need stays.
        assert!(r.contains("connector_id=ldap") && r.contains("Unregistered redirect_uri") && r.contains("level=ERROR"), "{r}");
        // JSON lines.
        let j = redact("{\"level\":\"ERROR\",\"msg\":\"login failed\",\"username\":\"jane\",\"email\": \"jane@example.com\",\"connector_id\":\"ldap\"}");
        assert!(!j.contains("jane") && j.contains("\"connector_id\":\"ldap\"") && j.contains("login failed"), "{j}");
        // A long opaque run is a token; a host name or a path isn't.
        assert!(!redact("got a2f8e1c9b7d64f5aa3c0e9d8b7a6f5e4d3c2b1a0 back").contains("a2f8e1"));
        assert!(redact("lookup login.example.com on 10.96.0.10:53 /etc/dex/config.yaml").contains("login.example.com on 10.96.0.10:53 /etc/dex/config.yaml"));
        // The findings carry the cleaned line only.
        let f = log_findings("dex-1", &format!("{line}\nUnregistered redirect_uri (\"http://x\") username=jane\n"));
        let all = serde_json::to_string(&f).unwrap();
        assert!(!all.contains("jane") && !all.contains("hunter2") && all.contains("redirect"), "{all}");
    }

    fn pod_json(ready: bool, labels: Value) -> Value {
        json!({ "metadata": { "namespace": "auth", "labels": labels }, "status": { "conditions": [{ "type": "Ready", "status": if ready { "True" } else { "False" } }] } })
    }

    fn cfg_with(host: &str) -> Config {
        Config { storage: config::Storage { kind: "postgres".into(), host: host.into(), database: "dex".into(), port: Some(5432), ..Default::default() }, ..Default::default() }
    }

    #[test]
    fn where_the_storage_is() {
        let svc = |name: &str, labels: Value, selector: Value| json!({ "metadata": { "name": name, "namespace": "db", "labels": labels }, "spec": { "selector": selector } });
        let rw = svc("dex-db-rw", json!({ "cnpg.io/cluster": "dex-db" }), json!({ "cnpg.io/cluster": "dex-db", "role": "primary" }));
        let ro = svc("dex-db-ro", json!({ "cnpg.io/cluster": "dex-db" }), json!({ "cnpg.io/cluster": "dex-db", "role": "replica" }));
        let plain = svc("pg", json!({}), json!({ "app": "pg" }));
        let services = [&rw, &ro, &plain];
        let pods_v = [pod_json(true, json!({ "app": "pg" })), pod_json(false, json!({ "app": "pg" }))];
        let pods: Vec<&Value> = pods_v.iter().map(|p| p).collect();
        let pods_v2: Vec<Value> = pods_v.iter().map(|p| { let mut q = p.clone(); q["metadata"]["namespace"] = "db".into(); q }).collect();
        let pods2: Vec<&Value> = pods_v2.iter().collect();
        let cluster = |phase: &str, ready: i64| json!({ "metadata": { "name": "dex-db", "namespace": "db" }, "spec": { "instances": 3 }, "status": { "phase": phase, "readyInstances": ready } });
        // CloudNativePG: found by the service's labels, its health from the cluster.
        let w = db_where(&cfg_with("dex-db-rw.db.svc.cluster.local"), "auth", Some(&services), Some(&pods), &[cluster("Cluster in healthy state", 3)]);
        assert_eq!((w.tone, w.service.clone()), (Tone::Success, Some(("db".into(), "dex-db-rw".into()))));
        assert!(w.what.contains("CloudNativePG cluster dex-db in db") && w.detail.contains("3 of 3 instances ready"), "{w:?}");
        let w = db_where(&cfg_with("dex-db-rw.db"), "auth", Some(&services), Some(&pods), &[cluster("Waiting for the instances to become active", 1)]);
        assert_eq!(w.tone, Tone::Warning);
        assert_eq!(db_where(&cfg_with("dex-db-rw.db.svc"), "auth", Some(&services), Some(&pods), &[cluster("Cluster in healthy state", 0)]).tone, Tone::Danger, "none ready");
        // Dex writes: the read-only service is a mistake.
        let w = db_where(&cfg_with("dex-db-ro.db.svc"), "auth", Some(&services), Some(&pods), &[cluster("Cluster in healthy state", 3)]);
        assert!(w.tone == Tone::Warning && w.detail.contains("-rw"), "{w:?}");
        // Without the cluster's kind read: still says which it is.
        assert!(db_where(&cfg_with("dex-db-rw.db.svc"), "auth", Some(&services), Some(&pods), &[]).what.contains("CloudNativePG"));
        // A service with pods behind it.
        let w = db_where(&cfg_with("pg.db.svc:5432"), "auth", Some(&services), Some(&pods2), &[]);
        assert_eq!((w.tone, w.detail.as_str()), (Tone::Warning, "1 of 2 pods behind it ready."));
        assert_eq!(db_where(&cfg_with("pg.db.svc"), "auth", Some(&services), Some(&[]), &[]).tone, Tone::Danger, "no pod behind it");
        // A bare name is a service in Dex's own namespace; not there is said.
        let w = db_where(&cfg_with("postgres"), "auth", Some(&services), Some(&pods), &[]);
        assert!(w.what.contains("no service postgres in auth"), "{w:?}");
        // Outside, an address, a variable, services not readable, nothing written.
        for (host, has) in [("db.example.com:5432", "db.example.com"), ("192.0.2.7", "192.0.2.7"), ("$DB_HOST", "DB_HOST"), ("", "no host")] {
            let w = db_where(&cfg_with(host), "auth", Some(&services), Some(&pods), &[]);
            assert!(w.tone == Tone::Muted && w.what.contains(has) && w.service.is_none(), "{host}: {w:?}");
        }
        assert!(db_where(&cfg_with("pg.db.svc"), "auth", None, None, &[]).detail.contains("can't be read"));
        assert_eq!(service_of("pg.db.svc:5432", "x"), Some(("db".into(), "pg".into())));
        assert_eq!(service_of("db.example.com", "x"), None, "two names and no svc: taken as service.namespace only when short");
    }

    #[test]
    fn storage_verdicts() {
        let kind = |k: &str| Config { storage: config::Storage { kind: k.into(), file: "/var/dex/dex.db".into(), ..Default::default() }, ..Default::default() };
        let w = storage_where(&kind("memory"), 1, "auth", None, None, &[], None);
        assert!(w.tone == Tone::Warning && w.detail.contains("lost when a pod restarts") && w.detail.contains("logged out"), "{w:?}");
        let w = storage_where(&kind("memory"), 2, "auth", None, None, &[], None);
        assert!(w.tone == Tone::Danger && w.detail.contains("each has a memory of its own"), "{w:?}");
        assert_eq!(storage_where(&kind("sqlite3"), 2, "auth", None, None, &[], None).tone, Tone::Danger);
        assert_eq!(storage_where(&kind("sqlite3"), 1, "auth", None, None, &[], None).tone, Tone::Muted);
        assert_eq!(storage_where(&kind("kubernetes"), 2, "auth", None, None, &[], Some(true)).tone, Tone::Success);
        assert_eq!(storage_where(&kind("kubernetes"), 2, "auth", None, None, &[], Some(false)).tone, Tone::Danger);
        assert_eq!(storage_where(&kind(""), 1, "auth", None, None, &[], None).tone, Tone::Warning);
        assert_eq!(storage_where(&kind("etcd"), 1, "auth", None, None, &[], None).tone, Tone::Muted);
    }

    fn found(pods: Vec<Pod>) -> Found {
        Found { id: PgId { ctx: "c".into(), ns: "auth".into(), name: "dex".into() }, pods, image: "ghcr.io/dexidp/dex:v2.41.1".into(), labels: json!({ "app": "dex" }), web_port: 5556, web_tls: false, web_flag: false, telemetry_port: Some(5558), source: None, env: vec![], env_from: vec![] }
    }

    fn pod(name: &str, ready: bool, state: &str, restarts: i64) -> Pod {
        Pod { name: name.into(), node: "n1".into(), ready, restarts, state: state.into(), container: "dex".into(), made: None }
    }

    #[test]
    fn the_verdict() {
        let two = found(vec![pod("dex-a", true, "", 0), pod("dex-b", true, "", 0)]);
        let cfg = config::Config::from_value(&config::read("issuer: https://login.example.com/dex\nstorage:\n  type: postgres\n  config:\n    host: db.example.com\ntelemetry:\n  http: 0.0.0.0:5558\nconnectors:\n- type: ldap\n  id: ldap\n  config:\n    host: ldap.example.com:636\n- type: github\n  id: github\n  config: {clientID: x, redirectURI: https://login.example.com/dex/callback}\n").unwrap());
        let i = Input { f: &two, cfg: Some(&cfg), data: None, load: None, storage: None, hosts: None, allowed: false };
        let v = verdict(&i);
        assert_eq!(v.state, State::Working);
        assert!(v.headline.contains("2 of 2") && v.why[0].contains("LDAP or GitHub"), "{v:?}");
        // One pod down: partly; none: down; crashing: broken; waiting for a node: starting.
        let part = found(vec![pod("dex-a", true, "", 0), pod("dex-b", false, "Pending", 0)]);
        assert_eq!(verdict(&Input { f: &part, ..i_of(&cfg) }).state, State::Partly);
        let none = found(vec![pod("dex-a", false, "Not ready", 3), pod("dex-b", false, "Not ready", 3)]);
        assert_eq!(verdict(&Input { f: &none, ..i_of(&cfg) }).state, State::Down);
        let crash = found(vec![pod("dex-a", false, "CrashLoopBackOff", 5)]);
        let d = json!({ "found": log_findings("dex-a", "failed to initialize storage: pq: password authentication failed for user \"dex\"\n"), "asked": 0 });
        let v = verdict(&Input { f: &crash, data: Some(&d), ..i_of(&cfg) });
        assert_eq!(v.state, State::Broken);
        assert!(v.why.iter().any(|w| w.contains("refused the login")) && v.todo.iter().any(|t| t.contains("user or password")), "{v:?}");
        let boot = found(vec![pod("dex-a", false, "ContainerCreating", 0)]);
        assert_eq!(verdict(&Input { f: &boot, ..i_of(&cfg) }).state, State::Starting);
        // Up, but errors lately: something to look at.
        let load = Load { errors: Some(7.0), ..Default::default() };
        let d = json!({ "asked": 2, "healthy": 2, "got": 2 });
        let v = verdict(&Input { f: &two, data: Some(&d), load: Some(&load), ..i_of(&cfg) });
        assert_eq!(v.state, State::Look);
        assert!(v.why.iter().any(|w| w.contains("Server errors")), "{v:?}");
    }

    fn i_of<'a>(cfg: &'a Config) -> Input<'a> {
        // Only for filling the rest of an Input; the pods are always given.
        static EMPTY: std::sync::OnceLock<Found> = std::sync::OnceLock::new();
        let f = EMPTY.get_or_init(|| found(vec![]));
        Input { f, cfg: Some(cfg), data: None, load: None, storage: None, hosts: None, allowed: false }
    }

    #[test]
    fn notes_about_the_setup() {
        let mut two = found(vec![pod("dex-a", true, "", 0), pod("dex-b", true, "", 0)]);
        two.telemetry_port = None;
        let text = "issuer: http://dex.example.com/dex\nstorage:\n  type: memory\nconnectors:\n- type: ldap\n  id: ldap\n  config:\n    host: ldap.example.com:389\n    insecureNoSSL: true\n- type: github\n  id: gh\n  config: {redirectURI: https://other.example.com/callback}\ngrpc:\n  addr: 0.0.0.0:5557\n";
        let cfg = config::Config::from_value(&config::read(text).unwrap());
        let st = storage_where(&cfg, 2, "auth", None, None, &[], None);
        let hosts = vec!["login.example.com".to_string()];
        let n = notes(&Input { f: &two, cfg: Some(&cfg), data: None, load: None, storage: Some(&st), hosts: Some(&hosts), allowed: false }, true);
        let titles: Vec<&str> = n.iter().map(|n| n.title.as_str()).collect();
        for t in ["Storage", "Connector ldap: not safe", "Connector gh: its redirect address differs", "Its issuer isn't https", "No ingress or route for its issuer", "Its telemetry is off", "Its gRPC API is on"] {
            assert!(titles.contains(&t), "{t} in {titles:?}");
        }
        // Worst first.
        assert_eq!(n[0].tone, Tone::Danger);
        // No connectors and no passwords: nobody signs in.
        let c = config::Config::from_value(&config::read("issuer: https://login.example.com\n").unwrap());
        assert!(notes(&Input { f: &two, cfg: Some(&c), data: None, load: None, storage: None, hosts: None, allowed: false }, true).iter().any(|n| n.title == "Nobody can sign in"));
        // The announced issuer against the written one, and no keys.
        let d = json!({ "discovery": { "issuer": "https://login.example.com/other" }, "keys": { "n": 0, "ids": [] } });
        let t: Vec<String> = notes(&Input { f: &two, cfg: Some(&c), data: Some(&d), load: None, storage: None, hosts: None, allowed: true }, true).into_iter().map(|n| n.title).collect();
        assert!(t.contains(&"It announces another issuer".to_string()) && t.contains(&"It serves no signing keys".to_string()), "{t:?}");
    }

    #[test]
    fn figures_from_the_readings() {
        let reading = |t: i64, requests: f64, e5: f64, buckets: [f64; 3]| (t, json!({ "requests": requests, "tokens": requests / 2.0, "signins": requests / 4.0, "e5": e5, "e4": 0, "duration": { "b": [[0.05, buckets[0]], [0.5, buckets[1]], [1.7976931348623157e308, buckets[2]]] } }));
        let trail = vec![reading(0, 100.0, 0.0, [10.0, 50.0, 60.0]), reading(60, 220.0, 0.0, [30.0, 150.0, 170.0]), reading(120, 340.0, 5.0, [50.0, 250.0, 280.0])];
        let l = load(&trail).unwrap();
        assert!((l.requests.unwrap() - 120.0).abs() < 1e-6, "{l:?}");
        assert!((l.signins.unwrap() - 30.0).abs() < 1e-6);
        assert_eq!((l.errors, l.refused), (Some(5.0), Some(0.0)));
        assert!(l.latency.lately && l.latency.p50.unwrap() > 0.05 && l.latency.p95.unwrap() <= 0.5, "{:?}", l.latency);
        let s = series(&trail);
        assert_eq!(s.requests.len(), 2);
        assert!((s.requests[0] - 120.0).abs() < 1e-6 && s.errors == vec![0.0, 5.0 / 60.0 * 60.0]);
        // A restart (the counter fell) leaves a gap and not a negative rate.
        let restarted = vec![reading(0, 500.0, 0.0, [1.0, 2.0, 3.0]), reading(60, 20.0, 0.0, [1.0, 2.0, 3.0])];
        assert!(rate_series(&restarted, "requests").is_empty());
        assert_eq!(per_minute(120.0), "120");
        assert_eq!(per_minute(3.456), "3.5");
        assert_eq!(per_minute(0.0), "0");
        assert_eq!(secs(0.31), "310 ms");
    }

    #[test]
    fn keys_and_what_they_say() {
        let k = keys_of(r#"{"keys":[{"use":"sig","kty":"RSA","kid":"0123456789abcdef0123","alg":"RS256","n":"MADE-UP-MODULUS","e":"AQAB"},{"kid":"b"}]}"#).unwrap();
        assert_eq!(k["n"], 2);
        assert_eq!(k["ids"], json!(["0123456789ab", "b"]));
        assert!(!k.to_string().contains("MADE-UP-MODULUS"), "only the ids are kept");
        assert!(keys_of("<html>").is_none());
        assert_eq!(discovery_of(r#"{"issuer":"https://u:pw@login.example.com/dex","jwks_uri":"x"}"#).unwrap()["issuer"], "https://login.example.com/dex");
        let t = |at: i64, ids: &[&str]| (at, json!({ "keys": { "n": ids.len(), "ids": ids } }));
        assert_eq!(keys_changed(&[t(0, &["a"]), t(60, &["a"])]), None);
        assert_eq!(keys_changed(&[t(0, &["a"]), t(60, &["a"]), t(120, &["a", "b"])]), Some(120));
    }

    #[test]
    fn words() {
        assert_eq!(long_time("720h"), "30 days");
        assert_eq!(long_time("24h"), "24 hours");
        assert_eq!(long_time("6h"), "6 hours");
        assert_eq!(long_time("5m"), "5 minutes");
        assert_eq!(long_time("3s"), "3s");
        assert_eq!(long_time("soon"), "soon");
        assert_eq!(version_of("ghcr.io/dexidp/dex:v2.41.1").as_deref(), Some("v2.41.1"));
        assert_eq!(version_of("ghcr.io/dexidp/dex").as_deref(), Some("latest"));
        assert_eq!(version_of("ghcr.io/dexidp/dex@sha256:abc"), None);
        assert_eq!(kind_name("ldap"), "LDAP");
        assert_eq!(handler_words("/token"), Some("Tokens asked for"));
        assert_eq!(handler_words("/auth/{connector}"), Some("Sign-ins started"));
        assert_eq!(handler_words("/healthz"), None);
        assert_eq!(handler_words("/static"), None);
    }
}
