//! Dex's config file, read without its secrets. The file holds client secrets, bind passwords, password hashes and
//! keys, so it isn't read as a whole: a small reader of the part of YAML that config files use walks the lines, and
//! the value of every key that looks like a secret is skipped as it's met (never made into a string, never kept).
//! What comes out is a short summary of whitelisted settings (`prune`), and from that the typed `Config` the page
//! is drawn from. The only thing kept of a secret is that there is one, and, when it's written as a reference to an
//! environment variable (`$GITHUB_SECRET`), that variable's name. Errors say a line number and nothing of the line.

use serde_json::{json, Map, Value};

/// A config file is a few kilobytes; more than this isn't one.
const MAX_TEXT: usize = 1 << 20;
const MAX_DEPTH: usize = 24;

// ---------- which keys hold secrets ----------

/// Whether the value under a key may be a secret: anything with a name like a secret, password, hash, token or
/// key. It's too wide on purpose (`passwordConnector` is only a name); a few harmless keys are let through.
pub(super) fn secret_key(key: &str) -> bool {
    let k: String = key.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    // Not secrets: how often the signing keys change, how long tokens last, and whether the built-in passwords are on.
    if matches!(k.as_str(), "signingkeys" | "keysrotationperiod" | "enablepassworddb" | "idtokens" | "refreshtokens") {
        return false;
    }
    ["secret", "password", "passwd", "pass", "hash", "token", "key", "credential", "assertion", "dsn", "connection", "pw"].iter().any(|p| k.contains(p))
}

/// A key that names an environment variable (`secretEnv: GRAFANA_SECRET`): the value is a name, not a secret.
fn names_env(key: &str) -> bool {
    key.to_lowercase().ends_with("env")
}

/// `$NAME` or `${NAME}`: the name of the environment variable.
pub(super) fn env_ref(v: &str) -> Option<&str> {
    let n = v.strip_prefix('$')?;
    let n = n.strip_prefix('{').and_then(|x| x.strip_suffix('}')).unwrap_or(n);
    (!n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !n.starts_with(|c: char| c.is_ascii_digit())).then_some(n)
}

/// The same for the value of a secret's key: only what's plainly a variable's name (capitals with an underscore,
/// `$GITHUB_SECRET`). A password that happens to begin with a dollar sign is not taken for one.
fn env_ref_strict(v: &str) -> Option<String> {
    let n = env_ref(v)?;
    (n.len() >= 5 && n.contains('_') && n.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')).then(|| format!("${n}"))
}

// ---------- the reader ----------

fn indent(l: &str) -> usize {
    l.len() - l.trim_start_matches(' ').len()
}

fn blank(l: &str) -> bool {
    let t = l.trim();
    t.is_empty() || t.starts_with('#')
}

fn is_item(c: &str) -> bool {
    c == "-" || c.starts_with("- ")
}

/// Cuts a trailing comment: a `#` that follows a space, outside quotes.
fn cut_comment(s: &str) -> &str {
    let (mut quote, mut prev) = (None::<char>, ' ');
    for (i, c) in s.char_indices() {
        match quote {
            Some(q) => {
                if c == q && prev != '\\' {
                    quote = None;
                }
            }
            None => {
                if (c == '"' || c == '\'') && matches!(prev, ' ' | '[' | '{' | ',' | ':') {
                    quote = Some(c);
                } else if c == '#' && (i == 0 || prev == ' ') {
                    return s[..i].trim_end();
                }
            }
        }
        prev = c;
    }
    s.trim_end()
}

/// `key: rest` → (key, rest). The colon has to be followed by a space or end the line, outside quotes.
fn key_split(c: &str) -> Option<(String, &str)> {
    if let Some(q) = c.chars().next().filter(|c| *c == '"' || *c == '\'') {
        let end = c[1..].find(q)? + 1;
        let rest = c[end + 1..].strip_prefix(':')?;
        return (rest.is_empty() || rest.starts_with(' ')).then(|| (c[1..end].to_string(), rest.trim_start()));
    }
    if c.starts_with(['[', '{', '|', '>', '&', '*', '!', '%', '@', '`']) {
        return None;
    }
    let b = c.as_bytes();
    (0..b.len()).find(|&i| b[i] == b':' && (i + 1 == b.len() || b[i + 1] == b' ')).map(|i| (c[..i].trim().to_string(), c[i + 1..].trim_start()))
}

/// Takes off `&anchor` and `!tag` before a value.
fn strip_props(s: &str) -> &str {
    let mut s = s.trim_start();
    while s.starts_with('&') || s.starts_with("!!") || (s.starts_with('!') && s.len() > 1) {
        s = s.split_once(' ').map(|x| x.1).unwrap_or("").trim_start();
    }
    s
}

/// What a value is by itself: a string, a number, a truth value, or nothing.
fn plain(raw: &str) -> Value {
    let t = raw.trim();
    match t {
        "" | "~" | "null" | "Null" | "NULL" => Value::Null,
        "true" | "True" | "TRUE" => Value::Bool(true),
        "false" | "False" | "FALSE" => Value::Bool(false),
        _ => t.parse::<i64>().ok().filter(|_| !t.starts_with('0') || t == "0").map(Value::from).unwrap_or_else(|| Value::String(t.to_string())),
    }
}

/// The text of a quoted scalar, and what follows its closing quote.
fn unquote(s: &str) -> Option<(String, &str)> {
    let q = s.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let mut out = String::new();
    let mut it = s[1..].char_indices();
    while let Some((i, c)) = it.next() {
        if q == '\'' {
            if c == '\'' {
                if s[1 + i + 1..].starts_with('\'') {
                    out.push('\'');
                    it.next();
                    continue;
                }
                return Some((out, &s[1 + i + 1..]));
            }
            out.push(c);
        } else if c == '\\' {
            match it.next() {
                Some((_, 'n')) => out.push('\n'),
                Some((_, 't')) => out.push('\t'),
                Some((_, e)) => out.push(e),
                None => return None,
            }
        } else if c == '"' {
            return Some((out, &s[1 + i + 1..]));
        } else {
            out.push(c);
        }
    }
    None
}

/// How a scalar under a key is taken.
#[derive(Clone, Copy, PartialEq)]
enum Take {
    /// Kept as written.
    Plain,
    /// Under a secret's key: only the name of an environment variable is kept.
    Secret,
    /// Under a key that names an environment variable.
    EnvName,
}

fn take_of(key: &str) -> Take {
    if names_env(key) {
        Take::EnvName
    } else if secret_key(key) {
        Take::Secret
    } else {
        Take::Plain
    }
}

/// A scalar as written (quoted or not), taken as `how` says.
fn scalar(raw: &str, how: Take) -> Value {
    let text = match unquote(raw.trim()) {
        Some((t, _)) => t,
        None => cut_comment(raw).trim().to_string(),
    };
    match how {
        Take::Plain => plain(&text),
        Take::Secret => env_ref_strict(&text).map(Value::String).unwrap_or(Value::Null),
        Take::EnvName => {
            let ok = !text.is_empty() && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !text.starts_with(|c: char| c.is_ascii_digit());
            if ok { Value::String(format!("${text}")) } else { Value::Null }
        }
    }
}

struct Reader {
    lines: Vec<String>,
    i: usize,
}

impl Reader {
    fn new(text: &str) -> Reader {
        let mut lines: Vec<String> = vec![];
        for l in text.lines() {
            let l = l.trim_end_matches('\r').replace('\t', " ");
            let t = l.trim_end();
            // The first document only.
            if t == "---" || t.starts_with("--- ") {
                if lines.iter().any(|x| !blank(x)) {
                    break;
                }
                continue;
            }
            if t == "..." {
                break;
            }
            lines.push(l);
        }
        Reader { lines, i: 0 }
    }

    /// The next line that holds something: its indent and its text.
    fn peek(&mut self) -> Option<(usize, String)> {
        while self.i < self.lines.len() && blank(&self.lines[self.i]) {
            self.i += 1;
        }
        let l = self.lines.get(self.i)?;
        Some((indent(l), l.trim().to_string()))
    }

    fn at(&self) -> usize {
        self.i + 1
    }

    /// Goes past a nested part, and counts its items when it's a list. Nothing in it is read.
    fn skip(&mut self, m: usize, same: bool) -> Value {
        let mut items = 0;
        let mut seq = false;
        while self.i < self.lines.len() {
            let l = &self.lines[self.i];
            if blank(l) {
                self.i += 1;
                continue;
            }
            let (ind, c) = (indent(l), l.trim());
            if ind < m || (same && ind == m && !is_item(c)) {
                break;
            }
            if ind == m && is_item(c) {
                items += 1;
                seq = true;
            }
            self.lines[self.i].clear();
            self.i += 1;
        }
        if seq { json!({ "$count": items }) } else { Value::Null }
    }

    fn block(&mut self, depth: usize) -> Result<Value, usize> {
        if depth > MAX_DEPTH {
            return Err(self.at());
        }
        let Some((n, c)) = self.peek() else { return Ok(Value::Null) };
        if is_item(&c) {
            self.seq(n, depth)
        } else if key_split(&c).is_some() {
            self.map(n, depth)
        } else {
            // A value on its own line (a whole file that is one scalar).
            self.i += 1;
            Ok(scalar(&c, Take::Plain))
        }
    }

    fn map(&mut self, n: usize, depth: usize) -> Result<Value, usize> {
        let mut out = Map::new();
        while let Some((m, c)) = self.peek() {
            if m < n || (m == n && is_item(&c)) {
                break;
            }
            if m > n {
                return Err(self.at());
            }
            let Some((key, rest)) = key_split(&c) else { return Err(self.at()) };
            let rest = rest.to_string();
            self.i += 1;
            let v = self.value(n, &rest, &key, depth)?;
            out.insert(key, v);
        }
        Ok(Value::Object(out))
    }

    fn seq(&mut self, n: usize, depth: usize) -> Result<Value, usize> {
        let mut out = vec![];
        while let Some((m, c)) = self.peek() {
            if m != n || !is_item(&c) {
                if m > n {
                    return Err(self.at());
                }
                break;
            }
            let after = &c[1..];
            let rest = after.trim_start();
            if rest.is_empty() || rest.starts_with('#') {
                self.i += 1;
                match self.peek() {
                    Some((k, _)) if k > n => out.push(self.block(depth + 1)?),
                    _ => out.push(Value::Null),
                }
            } else if is_item(rest) || key_split(cut_comment(rest)).is_some() {
                // The item is a map (or a list) that starts on the dash's own line: that line is read as if the dash
                // were spaces.
                let pad = n + 1 + (after.len() - rest.len());
                self.lines[self.i] = format!("{}{}", " ".repeat(pad), rest);
                out.push(self.block(depth + 1)?);
            } else {
                let rest = rest.to_string();
                self.i += 1;
                out.push(self.value(n, &rest, "", depth)?);
            }
        }
        Ok(Value::Array(out))
    }

    /// What follows `key:` (already on `rest`) at indent `n`, and what's under it.
    fn value(&mut self, n: usize, rest: &str, key: &str, depth: usize) -> Result<Value, usize> {
        let how = take_of(key);
        let drop = how != Take::Plain;
        let rest = cut_comment(strip_props(rest)).to_string();
        if rest.is_empty() {
            return match self.peek() {
                Some((m, _)) if m > n => Ok(if drop { self.skip(m, false) } else { self.block(depth + 1)? }),
                Some((m, c)) if m == n && is_item(&c) => Ok(if drop { self.skip(m, true) } else { self.seq(n, depth + 1)? }),
                _ => Ok(Value::Null),
            };
        }
        if rest.starts_with('|') || rest.starts_with('>') {
            return Ok(self.block_scalar(n, drop));
        }
        if rest.starts_with('[') || rest.starts_with('{') {
            let mut text = rest.clone();
            let mut tries = 0;
            while !balanced(&text) && self.i < self.lines.len() && tries < 200 {
                text.push(' ');
                text.push_str(cut_comment(self.lines[self.i].trim()));
                self.lines[self.i].clear();
                self.i += 1;
                tries += 1;
            }
            return Ok(match Flow::new(&text).value(drop, 0) {
                Some(v) if drop && v.is_array() => json!({ "$count": v.as_array().map(|a| a.len()).unwrap_or(0) }),
                Some(v) if !drop => v,
                Some(_) => Value::Null,
                None => return Err(self.i.max(1)),
            });
        }
        // A quoted scalar over several lines, or a plain one continued on deeper lines.
        let mut raw = rest;
        if raw.starts_with(['"', '\'']) && unquote(&raw).is_none() {
            let mut tries = 0;
            while unquote(&raw).is_none() && self.i < self.lines.len() && tries < 200 {
                raw.push(' ');
                raw.push_str(self.lines[self.i].trim());
                self.lines[self.i].clear();
                self.i += 1;
                tries += 1;
            }
        } else {
            while let Some((m, c)) = self.peek() {
                if m <= n || is_item(&c) || key_split(&c).is_some() {
                    break;
                }
                raw.push(' ');
                raw.push_str(cut_comment(&c));
                self.lines[self.i].clear();
                self.i += 1;
            }
        }
        Ok(scalar(&raw, how))
    }

    /// `|` and `>`: the lines that are indented deeper than the key. Kept (cut short) unless they're under a secret.
    fn block_scalar(&mut self, n: usize, drop: bool) -> Value {
        let mut text = String::new();
        let mut block = None;
        while self.i < self.lines.len() {
            let l = &self.lines[self.i];
            if l.trim().is_empty() {
                self.i += 1;
                continue;
            }
            let ind = indent(l);
            if ind <= n || block.map(|b| ind < b).unwrap_or(false) {
                break;
            }
            block.get_or_insert(ind);
            if !drop && text.len() < 400 {
                text.push_str(l.trim());
                text.push('\n');
            }
            self.lines[self.i].clear();
            self.i += 1;
        }
        if drop { Value::Null } else { Value::String(text.trim_end().to_string()) }
    }
}

/// Whether every bracket opened in a flow value is closed.
fn balanced(s: &str) -> bool {
    let (mut depth, mut quote, mut prev) = (0i32, None::<char>, ' ');
    for c in s.chars() {
        match quote {
            Some(q) => {
                if c == q && prev != '\\' {
                    quote = None;
                }
            }
            None => match c {
                '"' | '\'' if matches!(prev, ' ' | '[' | '{' | ',' | ':') => quote = Some(c),
                '[' | '{' => depth += 1,
                ']' | '}' => depth -= 1,
                _ => {}
            },
        }
        prev = c;
    }
    depth <= 0 && quote.is_none()
}

/// `[a, b]` and `{k: v}` on one line.
struct Flow {
    c: Vec<char>,
    p: usize,
}

impl Flow {
    fn new(s: &str) -> Flow {
        Flow { c: s.chars().collect(), p: 0 }
    }

    fn ws(&mut self) {
        while self.c.get(self.p).map(|c| c.is_whitespace()).unwrap_or(false) {
            self.p += 1;
        }
    }

    /// One value. Under `drop` nothing is kept, only lists are counted.
    fn value(&mut self, drop: bool, depth: usize) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.ws();
        match self.c.get(self.p)? {
            '[' => {
                self.p += 1;
                let mut out = vec![];
                loop {
                    self.ws();
                    match self.c.get(self.p)? {
                        ']' => {
                            self.p += 1;
                            return Some(Value::Array(out));
                        }
                        ',' => self.p += 1,
                        _ => {
                            let v = self.value(drop, depth + 1)?;
                            out.push(if drop { Value::Null } else { v });
                        }
                    }
                }
            }
            '{' => {
                self.p += 1;
                let mut out = Map::new();
                loop {
                    self.ws();
                    match self.c.get(self.p)? {
                        '}' => {
                            self.p += 1;
                            return Some(Value::Object(out));
                        }
                        ',' => self.p += 1,
                        _ => {
                            let key = self.word(true)?;
                            let key = unquote(&key).map(|x| x.0).unwrap_or(key);
                            self.ws();
                            if self.c.get(self.p) == Some(&':') {
                                self.p += 1;
                            }
                            let how = take_of(&key);
                            let v = self.item(how, drop || how != Take::Plain, depth + 1)?;
                            out.insert(key, v);
                        }
                    }
                }
            }
            _ => self.item(Take::Plain, drop, depth),
        }
    }

    fn item(&mut self, how: Take, drop: bool, depth: usize) -> Option<Value> {
        self.ws();
        match self.c.get(self.p)? {
            '[' | '{' => {
                let v = self.value(drop, depth)?;
                Some(if drop { v.as_array().map(|a| json!({ "$count": a.len() })).unwrap_or(Value::Null) } else { v })
            }
            _ => {
                let w = self.word(false)?;
                Some(scalar(&w, if drop && how == Take::Plain { Take::Secret } else { how }))
            }
        }
    }

    /// A word up to a comma or a closing bracket (or, for a key, a colon): quoted or not.
    fn word(&mut self, key: bool) -> Option<String> {
        self.ws();
        let q = self.c.get(self.p).copied().filter(|c| *c == '"' || *c == '\'');
        let start = self.p;
        if let Some(q) = q {
            self.p += 1;
            while let Some(c) = self.c.get(self.p) {
                if *c == '\\' && q == '"' {
                    self.p += 1;
                } else if *c == q {
                    self.p += 1;
                    let s: String = self.c[start..self.p].iter().collect();
                    return Some(s);
                }
                self.p += 1;
            }
            return None;
        }
        while let Some(c) = self.c.get(self.p) {
            let colon = key && *c == ':' && self.c.get(self.p + 1).map(|n| n.is_whitespace()).unwrap_or(true);
            if matches!(c, ',' | ']' | '}') || colon {
                break;
            }
            self.p += 1;
        }
        Some(self.c[start..self.p].iter().collect::<String>().trim().to_string())
    }
}

/// The whole file as a tree, with every secret already left out: where a secret was there is nothing (or the name
/// of the environment variable it's read from), and a list of passwords is only a count. Err is a line number.
pub(super) fn tree(text: &str) -> Result<Value, usize> {
    if text.len() > MAX_TEXT {
        return Err(0);
    }
    let mut r = Reader::new(text);
    let v = r.block(0)?;
    match r.peek() {
        None => Ok(v),
        Some(_) => Err(r.at()),
    }
}

// ---------- what is kept ----------

/// Copies the listed keys that hold plain text, a number or a truth value.
fn pick(o: &Value, keys: &[&str]) -> Value {
    let mut m = Map::new();
    for k in keys {
        match &o[*k] {
            v @ (Value::String(_) | Value::Number(_) | Value::Bool(_)) => {
                m.insert(k.to_string(), v.clone());
            }
            Value::Array(a) if a.iter().all(|x| x.is_string()) && !a.is_empty() => {
                m.insert(k.to_string(), o[*k].clone());
            }
            _ => {}
        }
    }
    Value::Object(m)
}

/// Where a secret is read from the environment, as (what it belongs to, its key, the variable).
fn env_refs(t: &Value) -> Vec<Value> {
    fn walk(v: &Value, label: &str, out: &mut Vec<Value>) {
        match v {
            Value::Object(m) => {
                for (k, x) in m {
                    match x {
                        Value::String(s) if (secret_key(k) || names_env(k)) && s.starts_with('$') => out.push(json!({ "of": label, "key": k, "var": &s[1..] })),
                        _ => walk(x, label, out),
                    }
                }
            }
            Value::Array(a) => {
                for x in a {
                    walk(x, label, out);
                }
            }
            _ => {}
        }
    }
    let mut out = vec![];
    walk(&t["storage"], "storage", &mut out);
    for (list, what) in [("connectors", "connector"), ("staticClients", "client")] {
        for (i, c) in t[list].as_array().into_iter().flatten().enumerate() {
            let name = c["id"].as_str().or_else(|| c["type"].as_str()).map(String::from).unwrap_or_else(|| format!("{}", i + 1));
            walk(c, &format!("{what} {name}"), &mut out);
        }
    }
    walk(&t["web"], "web", &mut out);
    walk(&t["grpc"], "gRPC", &mut out);
    out
}

/// The summary that is kept: only these settings, and not one value of a secret. Shaped like the file.
pub(super) fn prune(t: &Value) -> Value {
    let pw = &t["staticPasswords"];
    let count = pw["$count"].as_u64().or_else(|| pw.as_array().map(|a| a.len() as u64)).unwrap_or(0);
    let mut storage = pick(&t["storage"]["config"], &["host", "port", "database", "file", "namespace", "endpoints"]);
    storage["ssl"] = pick(&t["storage"]["config"]["ssl"], &["mode"]);
    let mut connectors = vec![];
    for c in t["connectors"].as_array().into_iter().flatten() {
        let cfg = &c["config"];
        let mut keep = pick(cfg, &["host", "insecureNoSSL", "insecureSkipVerify", "startTLS", "bindDN", "clientID", "redirectURI", "issuer", "baseURL", "hostName", "tenant", "ssoURL", "entityIssuer", "hostedDomains", "groups", "org", "loadAllGroups", "scopes"]);
        keep["userSearch"] = pick(&cfg["userSearch"], &["baseDN"]);
        keep["groupSearch"] = pick(&cfg["groupSearch"], &["baseDN"]);
        // Organisations: the names, not their teams.
        let orgs: Vec<Value> = cfg["orgs"].as_array().into_iter().flatten().filter_map(|o| o["name"].as_str().or_else(|| o.as_str())).map(Value::from).collect();
        keep["orgs"] = Value::Array(orgs);
        connectors.push(json!({ "type": c["type"], "id": c["id"], "name": c["name"], "config": keep }));
    }
    let mut clients = vec![];
    for c in t["staticClients"].as_array().into_iter().flatten() {
        let mut k = pick(c, &["id", "name", "public", "redirectURIs"]);
        k["trustedPeers"] = c["trustedPeers"].as_array().map(|a| a.len()).unwrap_or(0).into();
        clients.push(k);
    }
    let r = &t["expiry"]["refreshTokens"];
    json!({
        "issuer": t["issuer"],
        "storage": { "type": t["storage"]["type"], "config": storage },
        "web": pick(&t["web"], &["http", "https"]),
        "grpc": pick(&t["grpc"], &["addr"]),
        "telemetry": pick(&t["telemetry"], &["http"]),
        "oauth2": { "skipApprovalScreen": t["oauth2"]["skipApprovalScreen"], "grantTypes": t["oauth2"]["grantTypes"] },
        "expiry": { "idTokens": t["expiry"]["idTokens"], "signingKeys": t["expiry"]["signingKeys"], "deviceRequests": t["expiry"]["deviceRequests"], "refreshTokens": pick(r, &["disableRotation", "reuseInterval", "validIfNotUsedFor", "absoluteLifetime"]), "rotation": t["signer"]["config"]["keysRotationPeriod"] },
        "logger": pick(&t["logger"], &["level", "format"]),
        "frontend": pick(&t["frontend"], &["issuer", "theme"]),
        "enablePasswordDB": t["enablePasswordDB"],
        "staticPasswords": count,
        "connectors": connectors,
        "staticClients": clients,
        "env": env_refs(t),
    })
}

/// Reads a config file: the summary of its settings, or the line it can't be read at. Nothing of its text is in either.
pub(super) fn read(text: &str) -> Result<Value, String> {
    match tree(text) {
        Ok(t) if t.is_object() => Ok(prune(&t)),
        Ok(_) => Err("it isn't a list of settings".into()),
        Err(0) => Err("it's too big to be a config file".into()),
        Err(n) => Err(format!("it can't be read near line {n}")),
    }
}

// ---------- the typed summary ----------

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Storage {
    pub kind: String,
    pub host: String,
    pub port: Option<u16>,
    pub database: String,
    pub ssl: String,
    pub file: String,
    pub endpoints: Vec<String>,
    pub namespace: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Connector {
    pub kind: String,
    pub id: String,
    pub name: String,
    /// (what it is, its value), for the page.
    pub details: Vec<(&'static str, String)>,
    /// Where the login service sends people back to, as the connector's own settings say.
    pub redirect: String,
    /// What is unsafe about how it's set up, in words.
    pub unsafe_: Vec<&'static str>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Client {
    pub id: String,
    pub name: String,
    pub redirects: Vec<String>,
    pub public: bool,
    pub peers: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Config {
    pub issuer: String,
    pub storage: Storage,
    pub web_http: String,
    pub web_https: String,
    pub telemetry: String,
    pub grpc: String,
    pub connectors: Vec<Connector>,
    pub clients: Vec<Client>,
    /// (what, as written or "default", the value)
    pub expiry: Vec<(&'static str, String, bool)>,
    pub password_db: bool,
    pub static_passwords: usize,
    pub grants: Vec<String>,
    pub skip_approval: bool,
    pub theme: String,
    pub log_level: String,
    /// Secrets that are read from the environment: (what they belong to, the key, the variable).
    pub env: Vec<(String, String, String)>,
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

fn list(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().map(text).filter(|x| !x.is_empty()).collect()
}

/// A web address without what comes before an `@` (a login in it), so none is ever shown.
pub(super) fn no_login(u: &str) -> String {
    match (u.find("://"), u.find('@')) {
        (Some(s), Some(a)) if a > s + 3 && !u[s + 3..a].contains('/') => format!("{}{}", &u[..s + 3], &u[a + 1..]),
        _ => u.to_string(),
    }
}

fn port_of(addr: &str) -> Option<u16> {
    addr.rsplit_once(':').and_then(|x| x.1.trim_end_matches('/').parse().ok())
}

impl Config {
    /// The typed summary, from what `read` gave.
    pub(super) fn from_value(v: &Value) -> Config {
        let s = &v["storage"];
        let sc = &s["config"];
        let storage = Storage {
            kind: text(&s["type"]),
            host: no_login(&text(&sc["host"])),
            port: sc["port"].as_u64().and_then(|p| u16::try_from(p).ok()).or_else(|| text(&sc["port"]).parse().ok()),
            database: text(&sc["database"]),
            ssl: text(&sc["ssl"]["mode"]),
            file: text(&sc["file"]),
            endpoints: list(&sc["endpoints"]).iter().map(|e| no_login(e)).collect(),
            namespace: text(&sc["namespace"]),
        };
        let connectors = v["connectors"].as_array().into_iter().flatten().map(connector).collect();
        let clients = v["staticClients"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| Client { id: text(&c["id"]), name: text(&c["name"]), redirects: list(&c["redirectURIs"]).iter().map(|u| no_login(u)).collect(), public: c["public"] == true, peers: c["trustedPeers"].as_u64().unwrap_or(0) as usize })
            .collect();
        let e = &v["expiry"];
        let r = &e["refreshTokens"];
        // The defaults are the ones Dex documents.
        let one = |label: &'static str, got: &Value, default: &str| -> (&'static str, String, bool) {
            let t = text(got);
            if t.is_empty() { (label, default.to_string(), true) } else { (label, t, false) }
        };
        let mut expiry = vec![one("ID tokens", &e["idTokens"], "24h"), one("Signing keys change every", if e["rotation"].is_null() { &e["signingKeys"] } else { &e["rotation"] }, "6h"), one("A refresh token that isn't used lasts", &r["validIfNotUsedFor"], "2160h"), one("A refresh token lasts at most", &r["absoluteLifetime"], "3960h")];
        if r["disableRotation"] == true {
            expiry.push(("Refresh tokens", "are not replaced when used".into(), false));
        }
        Config {
            issuer: no_login(&text(&v["issuer"])),
            storage,
            web_http: text(&v["web"]["http"]),
            web_https: text(&v["web"]["https"]),
            telemetry: text(&v["telemetry"]["http"]),
            grpc: text(&v["grpc"]["addr"]),
            connectors,
            clients,
            expiry,
            password_db: v["enablePasswordDB"] == true,
            static_passwords: v["staticPasswords"].as_u64().unwrap_or(0) as usize,
            grants: list(&v["oauth2"]["grantTypes"]),
            skip_approval: v["oauth2"]["skipApprovalScreen"] == true,
            theme: text(&v["frontend"]["theme"]),
            log_level: text(&v["logger"]["level"]),
            env: v["env"].as_array().into_iter().flatten().map(|e| (text(&e["of"]), text(&e["key"]), text(&e["var"]))).collect(),
        }
    }

    /// The port Dex's telemetry listens on (its health and metrics), when the config turns it on.
    pub(super) fn telemetry_port(&self) -> Option<u16> {
        (!self.telemetry.is_empty()).then(|| port_of(&self.telemetry)).flatten()
    }

    /// The port of its web server, and whether it's served with TLS (in which case Kubedog doesn't ask it).
    pub(super) fn web_port(&self) -> Option<(u16, bool)> {
        if !self.web_http.is_empty() {
            port_of(&self.web_http).map(|p| (p, false))
        } else {
            port_of(&self.web_https).map(|p| (p, true))
        }
    }

    /// The part of the issuer's address after the host: "/dex".
    pub(super) fn issuer_path(&self) -> String {
        issuer_path(&self.issuer)
    }
}

pub(super) fn issuer_path(issuer: &str) -> String {
    let rest = issuer.split_once("://").map(|x| x.1).unwrap_or(issuer);
    let p = rest.find('/').map(|i| &rest[i..]).unwrap_or("");
    p.trim_end_matches('/').to_string()
}

/// The host of an address, without port.
pub(super) fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|x| x.1).unwrap_or(url);
    let h = rest.split('/').next().unwrap_or("");
    h.rsplit_once(':').filter(|x| x.1.chars().all(|c| c.is_ascii_digit())).map(|x| x.0).unwrap_or(h).to_string()
}

fn connector(c: &Value) -> Connector {
    let cfg = &c["config"];
    let kind = text(&c["type"]);
    let mut d: Vec<(&'static str, String)> = vec![];
    let mut add = |label: &'static str, v: String| {
        if !v.is_empty() {
            d.push((label, no_login(&v)));
        }
    };
    let mut unsafe_ = vec![];
    match kind.as_str() {
        "ldap" => {
            add("Server", text(&cfg["host"]));
            let tls = if cfg["insecureNoSSL"] == true {
                unsafe_.push("it talks to the LDAP server without TLS: passwords travel unencrypted");
                "none"
            } else if cfg["startTLS"] == true {
                "StartTLS"
            } else {
                "TLS (ldaps)"
            };
            add("TLS", tls.to_string());
            if cfg["insecureSkipVerify"] == true {
                unsafe_.push("it doesn't check the LDAP server's certificate");
            }
            add("Bind as", text(&cfg["bindDN"]));
            add("Users under", text(&cfg["userSearch"]["baseDN"]));
            add("Groups under", text(&cfg["groupSearch"]["baseDN"]));
        }
        _ => {
            add("Server", text(&cfg["hostName"]));
            add("Server", text(&cfg["baseURL"]));
            add("Issuer", text(&cfg["issuer"]));
            add("Client ID", text(&cfg["clientID"]));
            add("Tenant", text(&cfg["tenant"]));
            add("Sign-in address", text(&cfg["ssoURL"]));
            let orgs = list(&cfg["orgs"]);
            let orgs = if orgs.is_empty() { list(&Value::Array(vec![cfg["org"].clone()])) } else { orgs };
            add(if kind == "github" { "Organisations" } else { "Groups" }, if orgs.is_empty() { list(&cfg["groups"]).join(", ") } else { orgs.join(", ") });
            add("Domains", list(&cfg["hostedDomains"]).join(", "));
            if cfg["insecureSkipVerify"] == true {
                unsafe_.push("it doesn't check the provider's certificate");
            }
        }
    }
    Connector { kind, id: text(&c["id"]), name: text(&c["name"]), details: d, redirect: no_login(&text(&cfg["redirectURI"])), unsafe_ }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All of these are made up. Every one that is a secret must be nowhere in what is kept.
    const SECRETS: [&str; 12] = [
        "pg-Pa55-made-up",
        "ldap-bind-Pa55-made-up",
        "gh-secret-made-up",
        "grafana-secret-made-up",
        "$2a$10$made-up-hash-made-up",
        "admin@example.com",
        "08a8684b-db88-4b73-90a9",
        "PRIVATE-KEY-BODY-made-up",
        "flow-secret-made-up",
        "tok-made-up-1234",
        "caller-made-up-pw",
        "multi-line-secret-made-up",
    ];

    const FILE: &str = r#"
# Dex, made up
issuer: https://login.example.com/dex
storage:
  type: postgres
  config:
    host: dex-db-rw.auth.svc.cluster.local
    port: 5432
    database: dex
    user: dex
    password: pg-Pa55-made-up
    ssl:
      mode: verify-full
      caFile: /etc/ssl/ca.crt
web:
  http: 0.0.0.0:5556
telemetry:
  http: 0.0.0.0:5558
grpc:
  addr: 0.0.0.0:5557
  tlsCert: /etc/dex/grpc.crt
  tlsKey: /etc/dex/grpc.key
oauth2:
  skipApprovalScreen: true
expiry:
  idTokens: 12h   # shorter than the default
  signingKeys: "6h"
  refreshTokens:
    validIfNotUsedFor: 720h
connectors:
  - type: ldap
    id: ldap
    name: Company LDAP
    config:
      host: ldap.example.com:636
      bindDN: cn=svc-dex,dc=example,dc=com
      bindPW: ldap-bind-Pa55-made-up
      userSearch:
        baseDN: ou=people,dc=example,dc=com
        filter: "(objectClass=person)"
        username: uid
      groupSearch:
        baseDN: ou=groups,dc=example,dc=com
  - type: github
    id: github
    name: GitHub
    config:
      clientID: made-up-id
      clientSecret: gh-secret-made-up
      redirectURI: https://login.example.com/dex/callback
      orgs:
        - name: example
          teams:
            - admins
  - type: oidc
    id: corp
    name: "Corp SSO"
    config:
      issuer: https://sso.example.com
      clientID: abc
      clientSecret: $CORP_CLIENT_SECRET
      privateKey: |
        -----BEGIN PRIVATE KEY-----
        PRIVATE-KEY-BODY-made-up
        -----END PRIVATE KEY-----
      extra: {clientSecret: flow-secret-made-up, scopes: [a, b], token: tok-made-up-1234}
staticClients:
  - id: grafana
    name: Grafana
    secret: grafana-secret-made-up
    redirectURIs:
      - https://grafana.example.com/login/generic_oauth
  - id: argo
    name: 'Argo CD'
    secretEnv: ARGO_CLIENT_SECRET
    redirectURIs: ["https://argo.example.com/auth/callback", "https://argo.example.com/other"]
  - id: cli
    public: true
    redirectURIs:
    - http://localhost:8000
    trustedPeers: [grafana]
enablePasswordDB: true
staticPasswords:
- email: "admin@example.com"
  hash: "$2a$10$made-up-hash-made-up"
  username: admin
  userID: "08a8684b-db88-4b73-90a9-3cd1661f5466"
- email: "second@example.com"
  hash: "$2a$10$made-up-hash-made-up"
  username: second
  userID: "x"
"#;

    #[test]
    fn reads_the_settings() {
        let c = Config::from_value(&read(FILE).unwrap());
        assert_eq!(c.issuer, "https://login.example.com/dex");
        assert_eq!(c.issuer_path(), "/dex");
        assert_eq!((c.storage.kind.as_str(), c.storage.host.as_str(), c.storage.port, c.storage.database.as_str(), c.storage.ssl.as_str()), ("postgres", "dex-db-rw.auth.svc.cluster.local", Some(5432), "dex", "verify-full"));
        assert_eq!((c.telemetry_port(), c.web_port(), c.grpc.as_str()), (Some(5558), Some((5556, false)), "0.0.0.0:5557"));
        assert_eq!(c.connectors.iter().map(|x| (x.kind.as_str(), x.id.as_str(), x.name.as_str())).collect::<Vec<_>>(), vec![("ldap", "ldap", "Company LDAP"), ("github", "github", "GitHub"), ("oidc", "corp", "Corp SSO")]);
        let ldap = &c.connectors[0];
        assert!(ldap.details.contains(&("Server", "ldap.example.com:636".to_string())) && ldap.details.contains(&("TLS", "TLS (ldaps)".to_string())) && ldap.details.contains(&("Users under", "ou=people,dc=example,dc=com".to_string())), "{:?}", ldap.details);
        assert!(ldap.unsafe_.is_empty());
        let gh = &c.connectors[1];
        assert!(gh.details.contains(&("Organisations", "example".to_string())) && gh.details.contains(&("Client ID", "made-up-id".to_string())), "{:?}", gh.details);
        assert_eq!(gh.redirect, "https://login.example.com/dex/callback");
        assert_eq!(c.clients.iter().map(|x| (x.id.as_str(), x.name.as_str(), x.redirects.len(), x.public, x.peers)).collect::<Vec<_>>(), vec![("grafana", "Grafana", 1, false, 0), ("argo", "Argo CD", 2, false, 0), ("cli", "", 1, true, 1)]);
        assert_eq!(c.clients[2].redirects, vec!["http://localhost:8000"]);
        // What's written is shown as written; what isn't is the default, and says so.
        assert_eq!(c.expiry[0], ("ID tokens", "12h".to_string(), false));
        assert_eq!(c.expiry[1], ("Signing keys change every", "6h".to_string(), false));
        assert_eq!(c.expiry[2], ("A refresh token that isn't used lasts", "720h".to_string(), false));
        assert_eq!(c.expiry[3], ("A refresh token lasts at most", "3960h".to_string(), true));
        assert!(c.password_db && c.skip_approval);
        assert_eq!(c.static_passwords, 2, "counted, not read");
    }

    #[test]
    fn no_secret_is_kept() {
        let kept = read(FILE).unwrap();
        let c = Config::from_value(&kept);
        let whole = tree(FILE).unwrap();
        for (what, held) in [("the summary", kept.to_string()), ("the typed summary", format!("{c:?}")), ("the tree as it was read", whole.to_string())] {
            for s in SECRETS.iter().chain(["8a8684b", "second@example.com", "BEGIN PRIVATE", "-----"].iter()) {
                assert!(!held.contains(s), "{s} is in {what}: {held}");
            }
        }
        // The only thing known of a secret that came from the environment is the variable's name.
        assert!(c.env.contains(&("connector corp".to_string(), "clientSecret".to_string(), "CORP_CLIENT_SECRET".to_string())), "{:?}", c.env);
        assert!(c.env.contains(&("client argo".to_string(), "secretEnv".to_string(), "ARGO_CLIENT_SECRET".to_string())), "{:?}", c.env);
        assert_eq!(c.env.len(), 2, "{:?}", c.env);
    }

    #[test]
    fn a_dollar_password_isnt_taken_for_a_variable() {
        // `$Passw0rd` or `$HOME` aren't how a variable is written for a secret; a name in capitals with an underscore is.
        let t = tree("a:\n  password: $Passw0rd\n  clientSecret: $HOME\n  bindPW: '${LDAP_BIND_PW}'\n  token: $ABCDEFGH\n").unwrap();
        assert_eq!(t["a"], json!({ "password": null, "clientSecret": null, "bindPW": "$LDAP_BIND_PW", "token": null }));
        // A value that isn't secret keeps a reference as written, for the page to say "from the environment".
        assert_eq!(tree("host: $DB_HOST\nport: 5432\n").unwrap(), json!({ "host": "$DB_HOST", "port": 5432 }));
        assert_eq!(env_ref("${DB_HOST}"), Some("DB_HOST"));
        assert_eq!(env_ref("$1"), None);
        assert_eq!(env_ref("plain"), None);
    }

    #[test]
    fn secrets_in_every_shape_are_dropped() {
        let t = tree(concat!(
            "outer:\n",
            "  clientSecret: \"quoted-secret-made-up\"\n",
            "  Client_Secret: 'single-secret-made-up'\n",
            "  apiKey: >-\n    folded-secret-made-up\n    second-line-secret\n",
            "  password: long-secret\n    continued-secret-made-up\n",
            "  secrets: [one-made-up, two-made-up]\n",
            "  credentials:\n    user: u-made-up\n    pass: p-made-up\n",
            "  nested: {bindPW: x-made-up, list: [a, {token: y-made-up}], ok: fine}\n",
            "  note: \"line one\n    line two\"\n",
            "  after: visible\n",
        ))
        .unwrap();
        let held = t.to_string();
        for s in ["quoted-secret", "single-secret", "folded-secret", "second-line", "long-secret", "continued-secret", "one-made-up", "two-made-up", "u-made-up", "p-made-up", "x-made-up", "y-made-up"] {
            assert!(!held.contains(s), "{s} kept: {held}");
        }
        assert_eq!(t["outer"]["after"], "visible");
        assert_eq!(t["outer"]["nested"]["ok"], "fine");
        assert_eq!(t["outer"]["note"], "line one line two");
        assert_eq!(t["outer"]["secrets"], json!({ "$count": 2 }));
    }

    #[test]
    fn urls_lose_what_is_before_an_at_sign() {
        assert_eq!(no_login("postgres://dex:hunter2@db.example.com:5432/dex"), "postgres://db.example.com:5432/dex");
        assert_eq!(no_login("https://login.example.com/a@b"), "https://login.example.com/a@b");
        assert_eq!(no_login("ldap.example.com:389"), "ldap.example.com:389");
        let c = Config::from_value(&read("issuer: https://u:p-made-up@login.example.com/dex\nstorage:\n  type: etcd\n  config:\n    endpoints:\n      - https://e:pw-made-up@etcd.example.com:2379\n").unwrap());
        assert!(!format!("{c:?}").contains("made-up") && c.issuer == "https://login.example.com/dex" && c.storage.endpoints == vec!["https://etcd.example.com:2379"], "{c:?}");
    }

    #[test]
    fn a_broken_file_says_where_and_nothing_else() {
        let e = read("issuer: x\nstorage:\n  type: memory\n    bad: indent-secret-made-up\n").unwrap_err();
        assert!(e.contains("line") && !e.contains("made-up"), "{e}");
        assert!(read("not: [unclosed, secret-made-up").is_err());
        assert!(read("- a\n- b\n").is_err());
        assert!(read(&"x".repeat(MAX_TEXT + 1)).unwrap_err().contains("too big"));
        // Nothing at all is a file with no settings.
        assert_eq!(Config::from_value(&read("").unwrap_or(json!({}))).connectors, Config::default().connectors);
    }

    #[test]
    fn the_odd_shapes_of_yaml_are_read() {
        // Windows line ends, a document marker, a list as deep as its key, comments, anchors, flow maps.
        let t = tree("---\r\nissuer: &iss https://login.example.com # here\r\nconnectors:\r\n- type: github # one\r\n  id: gh\r\n  config: {clientID: abc, orgs: [{name: example}]}\r\nlogger: {level: debug}\r\n---\r\nissuer: other\r\n").unwrap();
        assert_eq!(t["issuer"], "https://login.example.com");
        assert_eq!(t["connectors"][0]["config"]["orgs"][0]["name"], "example");
        assert_eq!(t["logger"]["level"], "debug");
        // A bad flow value is a line, and a value that looks like a key in a list is a key.
        assert!(tree("a: {b: [c\n").is_err());
        assert_eq!(tree("list:\n  - a: 1\n    b: two\n  - plain: \"x: y\"\n").unwrap()["list"][1]["plain"], "x: y");
        assert_eq!(tree("url: http://example.com:8080/x\nname: 'it''s'\n").unwrap(), json!({ "url": "http://example.com:8080/x", "name": "it's" }));
    }

    #[test]
    fn what_is_unsafe_is_said() {
        let c = Config::from_value(&read("connectors:\n  - type: ldap\n    id: l\n    config:\n      host: ldap.example.com:389\n      insecureNoSSL: true\n      insecureSkipVerify: true\n  - type: oidc\n    id: o\n    config:\n      insecureSkipVerify: true\n      issuer: https://sso.example.com\n").unwrap());
        assert_eq!(c.connectors[0].unsafe_.len(), 2);
        assert!(c.connectors[0].details.contains(&("TLS", "none".to_string())));
        assert_eq!(c.connectors[1].unsafe_.len(), 1);
        assert_eq!(host_of("https://login.example.com:8443/dex"), "login.example.com");
        assert_eq!(host_of("login.example.com"), "login.example.com");
    }

    #[test]
    fn secret_looking_keys() {
        for k in ["clientSecret", "bindPW", "password", "hash", "privateKey", "tlsKey", "token", "secret", "apiKey", "Client_Secret", "staticPasswords", "accessToken", "dsn"] {
            assert!(secret_key(k), "{k}");
        }
        for k in ["clientID", "issuer", "host", "baseDN", "redirectURI", "signingKeys", "keysRotationPeriod", "enablePasswordDB", "idTokens", "orgs", "type", "name", "id"] {
            assert!(!secret_key(k), "{k}");
        }
    }
}
