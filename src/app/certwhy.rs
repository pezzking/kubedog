//! Certificates (cert-manager): why one is stuck and what to do, from its request, order and challenge, its issuer and
//! what the cluster and the certificate authority said; and which ingresses and gateways use its secret. What is
//! decided is here, with its tests; the card at the top of the Certificates page draws it. Reading only.

use super::dash::line;
use super::face::many;
use super::ops::{ns_of, obj, text};
use super::opsec::cert_state;
use super::pg::{label_at, panel, pill};
use super::podxray::Go;
use super::work::{name_of, said};
use super::*;

pub(super) const CERTS: &str = "certificates.cert-manager.io";
pub(super) const REQUESTS: &str = "certificaterequests.cert-manager.io";
pub(super) const ORDERS: &str = "orders.acme.cert-manager.io";
pub(super) const CHALLENGES: &str = "challenges.acme.cert-manager.io";
const ISSUERS: &str = "issuers.cert-manager.io";
const CLUSTER_ISSUERS: &str = "clusterissuers.cert-manager.io";
pub(super) const GATEWAYS: &str = "gateways.gateway.networking.k8s.io";

/// One thing about a certificate, in plain words: what it is, what it means, what was said, what to do.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Why {
    pub tone: Tone,
    pub title: String,
    pub why: String,
    /// What cert-manager or the authority said, cut short.
    pub said: String,
    pub todo: String,
}

fn why(tone: Tone, title: impl Into<String>, why: impl Into<String>, said: &str, todo: impl Into<String>) -> Why {
    Why { tone, title: title.into(), why: why.into(), said: truncate(said.trim(), 280), todo: todo.into() }
}

fn has(m: &str, any: &[&str]) -> bool {
    any.iter().any(|n| m.contains(n))
}

/// The number in "wrong status code '404'".
fn status_code(m: &str) -> Option<u16> {
    let rest = m.split("wrong status code").nth(1)?;
    let digits: String = rest.chars().skip_while(|c| !c.is_ascii_digit()).take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

/// What a message from cert-manager or from a certificate authority means, for the cases people meet most. The first
/// rule that fits wins: (title, what it means, what to do).
pub(super) fn explain(msg: &str) -> Option<(&'static str, &'static str, &'static str)> {
    let m = msg.to_lowercase();
    let m = m.as_str();
    if has(m, &["ratelimited", "rate limit", "too many certificates", "too many failed authorizations", "too many new orders"]) {
        return Some(("The authority is limiting requests", "Public authorities such as Let's Encrypt give only so many certificates per name per week and allow only a few failures per hour. The message says until when.", "Wait until the time in the message. While testing, use the authority's staging server. Don't delete and make the certificate again: every try counts."));
    }
    if has(m, &["caa record", "error:caa", "caa:"]) {
        return Some(("A CAA record forbids this authority", "The domain has a CAA record in DNS that doesn't name the authority cert-manager asks.", "Add the authority to the domain's CAA record, or remove the record."));
    }
    if has(m, &["rejectedidentifier", "policy forbids", "forbidden by policy", "invalid domain", "cannot issue for", "domain name is not allowed", "not allowed by policy"]) {
        return Some(("The authority won't issue for that name", "Public authorities refuse names they can't check: internal names (.local, .internal), IP addresses, or a wildcard asked with the wrong challenge.", "Use a name on a public domain, or an issuer from your own CA for internal names. A wildcard needs the DNS-01 challenge."));
    }
    if has(m, &["x509:", "unknown authority", "tls: failed to verify"]) && !m.contains("self check") {
        return Some(("cert-manager doesn't trust the server's certificate", "The server it talks to (the authority, Vault or another) shows a certificate signed by an authority cert-manager doesn't know, or one that has expired.", "Give the issuer the server's CA (caBundle), or renew the server's own certificate."));
    }
    // The challenge address, checked from inside the cluster first.
    if let Some(code) = status_code(m) {
        return Some(match code {
            404 => ("The challenge address answers 404", "cert-manager fetched the challenge address from inside the cluster and the ingress controller has nothing there: the solver's ingress isn't picked up (another ingress class), or another ingress owns the host.", "Check that the issuer's http01 solver names the class your controller uses (class or ingressClassName) and that no other ingress or rule catches /.well-known/acme-challenge/."),
            301 | 302 | 307 | 308 => ("The challenge address redirects", "The address answers with a redirect (usually http to https) before cert-manager's solver can answer.", "Let /.well-known/acme-challenge/ through without a redirect (for the solver's ingress, switch the controller's ssl-redirect off), or use the DNS-01 challenge."),
            500..=599 => ("The challenge address answers with an error", "The ingress controller got the request, but what is behind it fails: the solver pod isn't ready, or doesn't exist.", "Look at the solver pod (its name starts with cm-acme-http-solver) in the certificate's namespace: pending, or can't pull its image?"),
            _ => ("The challenge address refuses the request", "Something in front of the ingress (a login page, a firewall with rules, an allow-list) answers instead of the solver.", "Let the path /.well-known/acme-challenge/ through, for everyone."),
        });
    }
    if has(m, &["timeout during connect", "likely firewall problem"]) {
        return Some(("The authority can't reach the cluster on port 80", "The authority fetches http://name/.well-known/acme-challenge/… from the internet; nothing answered.", "Open port 80 from the internet to the ingress controller (firewall, security group, load balancer) and check that the name points to it. If the cluster isn't public, use DNS-01."));
    }
    if has(m, &["invalid response from", "error:unauthorized"]) {
        return Some(("The authority got a wrong answer", "It fetched the challenge address and got something else than the token: another server (an old address in DNS), or a redirect to another page.", "Check where the name points in DNS (an old address is the usual cause) and that /.well-known/acme-challenge/ reaches the solver."));
    }
    // DNS-01.
    if (m.contains("zone") && m.contains("not found")) || has(m, &["no matching zone", "could not find the start of authority", "zone not found", "no hosted zone", "could not find zone", "no zone found", "hosted zone"]) {
        return Some(("The DNS zone isn't found", "cert-manager looks for the zone that holds the name in your DNS account and finds none: a wrong zone or domain in the solver, another account, or a private zone.", "Check the zone, domain or hostedZoneID settings of the issuer's dns01 solver, and that its account can see the zone."));
    }
    if has(m, &["accessdenied", "access denied", "not authorized to perform", "unauthorizedoperation", "invalid credentials", "authfailure", "signaturedoesnotmatch", "security token included in the request is invalid", "expiredtoken", "invalid api token", "invalid api key", "403 forbidden", "code 403", "status 403", "401 unauthorized", "code 401"]) && !m.contains("vault") {
        return Some(("The DNS provider refuses cert-manager's login", "To add the TXT record, cert-manager logs in to your DNS service with the credentials in a secret; the service says no (wrong or expired, or too few rights).", "Check the secret named in the issuer's dns01 solver, and that its account may create and delete TXT records in this zone."));
    }
    if has(m, &["waiting for dns-01 challenge propagation", "not yet propagated"]) {
        return Some(("Waiting for the DNS record to show up", "cert-manager put a TXT record (_acme-challenge) in the zone and waits until the DNS servers it asks return it. That is slow when the zone updates slowly, or when the cluster's DNS answers from a private copy of the zone and never sees the public record.", "Give it a few minutes. If it stays: look the TXT record up from outside; with split DNS point cert-manager's --dns01-recursive-nameservers at public servers."));
    }
    if has(m, &["nxdomain", "no such host", "dns problem", "no valid a records", "no valid ip addresses"]) {
        return Some(("The name isn't in DNS", "The check looks the name up and finds no record (or one for another address).", "Create the DNS record for the name, pointing at the ingress or load balancer; wait for it to spread. cert-manager then tries again."));
    }
    if has(m, &["failed to perform self check get request"]) {
        return Some(("cert-manager can't reach its own challenge address", "Before it asks the authority, cert-manager fetches the challenge address from inside the cluster, and gets no answer: the name points to an address the cluster can't reach (often the load balancer's public address, from inside), a firewall blocks it, or nothing listens on port 80.", "From a pod, fetch the address in the message. If only that fails, fix the load balancer's routing from inside, or point the name at the controller inside. DNS-01 avoids all of it."));
    }
    // Vault.
    if m.contains("vault") && has(m, &["permission denied", "403", "denied", "unauthorized"]) {
        return Some(("Vault refuses cert-manager", "Vault answers, but the login or the policy of the role cert-manager uses doesn't allow signing on that path.", "Check the issuer's Vault role and policy (it must be allowed to sign on the PKI path) and that its token, AppRole or Kubernetes login is still valid."));
    }
    if m.contains("vault") && has(m, &["connection refused", "no such host", "i/o timeout", "dial tcp", "sealed"]) {
        return Some(("Vault can't be reached, or is sealed", "cert-manager can't get an answer from Vault, or Vault is sealed.", "Check that Vault is up and unsealed, and that the address in the issuer is right."));
    }
    // Secrets and issuers.
    if has(m, &["error getting keypair", "keypair"]) || (m.contains("secret") && m.contains("not found")) {
        return Some(("A secret it needs isn't there", "The issuer or the certificate points to a secret (the CA's key pair, a DNS login, an account key) that doesn't exist where it looks.", "Create it or fix its name. A ClusterIssuer reads its secrets in the cert-manager namespace, an Issuer in its own."));
    }
    if has(m, &["issuer.cert-manager.io", "clusterissuer.cert-manager.io", "issuer \""]) && m.contains("not found") {
        return Some(("The issuer isn't there", "The certificate names an issuer that doesn't exist.", "Make the issuer, or fix issuerRef: its name and its kind (Issuer or ClusterIssuer)."));
    }
    if has(m, &["acme account", "register acme", "registering account", "failed to register", "error initializing issuer", "account does not exist", "invalidemail", "invalid contact", "error getting acme client"]) {
        return Some(("Signing up with the authority failed", "cert-manager makes an account at the authority when the issuer starts. It failed: an e-mail address the authority refuses, a server it can't reach, or an account key that was removed at the other end.", "Check the issuer's email and server address (staging and production differ) and that the cluster can reach the server. For a lost account, remove the account key secret so a new one is made."));
    }
    if m.contains("denied") && has(m, &["approver", "certificaterequest", "request has been denied"]) {
        return Some(("An approver denied the request", "A policy (such as approver-policy) refused this request: the name, the usage or the issuer isn't allowed for this namespace.", "Read the message and the policy: allow it there, or change the certificate to what the policy permits."));
    }
    if has(m, &["not approved", "has not been approved", "waiting for approval"]) {
        return Some(("Nobody has approved the request", "A request has to be approved before it's signed. cert-manager approves its own by default; when an approver policy or another approver is in use, it hasn't yet.", "Look at the approver (approver-policy or another) for this issuer and namespace; the request's events say who decides."));
    }
    if has(m, &["dial tcp", "i/o timeout", "connection refused", "no route to host", "tls handshake timeout"]) && has(m, &["acme", "https://"]) {
        return Some(("cert-manager can't reach the authority", "The connection to the authority's server fails: DNS, a firewall or proxy, or the server is down.", "Try the address in the message from a pod in the cert-manager namespace; check the proxy settings of cert-manager if the cluster has no direct way out."));
    }
    None
}

// ---------- the chain: certificate, request, order, challenge, issuer ----------

pub(super) enum Issuer<'a> {
    Found(&'a Value),
    /// The lists were read and it isn't in them.
    Missing,
    /// Not known: the list wasn't read.
    Unknown,
    /// An issuer of another group (a cloud's or a company's own): not judged.
    Other,
}

pub(super) struct Chain<'a> {
    pub cert: &'a Value,
    pub requests: Vec<&'a Value>,
    pub orders: Vec<&'a Value>,
    pub challenges: Vec<&'a Value>,
    pub issuer: Issuer<'a>,
    /// Requests, orders and challenges were read.
    pub steps_read: bool,
}

fn made_by(o: &Value, kind: &str, name: &str) -> bool {
    o["metadata"]["ownerReferences"].as_array().into_iter().flatten().any(|r| r["kind"] == kind && r["name"] == name)
}

fn newest<'a>(l: &[&'a Value]) -> Option<&'a Value> {
    l.iter().copied().max_by_key(|o| (pod::time_of(&o["metadata"]["creationTimestamp"]).unwrap_or(0), name_of(o).to_string()))
}

fn minutes_old(o: &Value, now: i64) -> i64 {
    pod::time_of(&o["metadata"]["creationTimestamp"]).map(|t| (now - t) / 60).unwrap_or(0)
}

/// How long cert-manager waits after n failed tries: an hour, doubling, at most 32 hours.
pub(super) fn backoff_secs(tries: i64) -> i64 {
    3600 * (1i64 << (tries.clamp(1, 6) - 1))
}

fn challenge_words(c: &Value) -> (String, String) {
    let kind = c["spec"]["type"].as_str().unwrap_or("").to_uppercase();
    let name = text(&c["spec"]["dnsName"]);
    (if kind.is_empty() { "challenge".into() } else { kind }, name)
}

/// Why a certificate isn't well, the root first, and what to do about each. For one that's well there is nothing.
pub(super) fn why_stuck(ch: &Chain, now: i64) -> Vec<Why> {
    let o = ch.cert;
    let st = &o["status"];
    let (tone, word, by_state) = cert_state(o, now);
    if tone == Tone::Success {
        return vec![];
    }
    let mut out: Vec<Why> = vec![];
    // The issuer.
    match &ch.issuer {
        Issuer::Missing => {
            let (kind, name) = (o["spec"]["issuerRef"]["kind"].as_str().unwrap_or("Issuer"), text(&o["spec"]["issuerRef"]["name"]));
            out.push(why(Tone::Danger, "The issuer isn't there", format!("The certificate asks {kind} “{name}” to sign it, and the cluster has none with that name{}.", if kind == "Issuer" { " in this namespace" } else { "" }), "", "Make the issuer, or fix issuerRef: its name, and its kind (an Issuer only works in its own namespace; a ClusterIssuer in all)."));
        }
        Issuer::Found(i) => {
            if let Some(c) = pod::cond(i, "Ready").filter(|c| c["status"] != "True") {
                let msg = c["message"].as_str().unwrap_or("");
                let (t, w, d) = explain(msg).unwrap_or(("The issuer isn't ready", "cert-manager can't sign with this issuer yet, so nothing it is asked to sign gets done.", "Open the issuer: its message says what's wrong."));
                out.push(why(Tone::Danger, format!("{t} (the issuer {} isn't ready)", name_of(i)), w, msg, d));
            }
        }
        _ => {}
    }
    // The last try: its request, the order it made and the challenges of that.
    let req = newest(&ch.requests);
    let mine = |o: &&&Value| req.map(|r| made_by(o, "CertificateRequest", name_of(r))).unwrap_or(true);
    let orders: Vec<&Value> = ch.orders.iter().filter(mine).copied().collect();
    let order = newest(&orders);
    let chals: Vec<&Value> = ch.challenges.iter().filter(|c| order.map(|o| made_by(c, "Order", name_of(o))).unwrap_or(true)).copied().collect();
    if let Some(r) = req {
        let said = |c: Option<&Value>| c.and_then(|c| c["message"].as_str()).unwrap_or("").to_string();
        let (approved, denied, invalid, ready) = (pod::cond(r, "Approved"), pod::cond(r, "Denied"), pod::cond(r, "InvalidRequest"), pod::cond(r, "Ready"));
        if denied.map(|c| c["status"] == "True").unwrap_or(false) || approved.map(|c| c["status"] == "False").unwrap_or(false) {
            let m = said(denied.or(approved));
            let (t, w, d) = explain(&m).unwrap_or(("An approver denied the request", "A policy (such as approver-policy) refused this request: the name, the usage or the issuer isn't allowed for this namespace.", "Read the message and the policy: allow it there, or change the certificate to what the policy permits."));
            out.push(why(Tone::Danger, t, w, &m, d));
        } else if approved.is_none() && minutes_old(r, now) >= 5 && ready.map(|c| c["status"] != "True").unwrap_or(true) {
            let (t, w, d) = explain("not approved").unwrap_or_default();
            out.push(why(Tone::Warning, t, w, "", d));
        } else if invalid.map(|c| c["status"] == "True").unwrap_or(false) {
            out.push(why(Tone::Danger, "The request is invalid", "cert-manager's own checks of the request failed (a usage, a key size, a name).", &said(invalid), "Read the message: the Certificate's fields (usages, names, private key) are what to fix."));
        } else if let Some(c) = ready.filter(|c| c["status"] != "True" && matches!(c["reason"].as_str(), Some("Failed"))) {
            let m = c["message"].as_str().unwrap_or("");
            // An order says more; the request's own words only when there is none, or when they are specific.
            match explain(m) {
                Some((t, w, d)) => out.push(why(Tone::Danger, t, w, m, d)),
                None if order.is_none() => out.push(why(Tone::Danger, "The request failed", "The issuer couldn't sign it.", m, "Open the request: its message and events say why.")),
                None => {}
            }
        }
    }
    // Challenges, one line per kind of trouble.
    let mut by: Vec<(Why, Vec<String>)> = vec![];
    for c in chals.iter().filter(|c| !matches!(c["status"]["state"].as_str(), Some("valid"))) {
        let st = c["status"]["state"].as_str().unwrap_or("pending");
        let reason = c["status"]["reason"].as_str().unwrap_or("");
        let (kind, name) = challenge_words(c);
        let failed = matches!(st, "invalid" | "errored" | "expired");
        if reason.is_empty() && !failed {
            if c["status"]["presented"] != true && minutes_old(c, now) >= 5 {
                by.push((why(Tone::Warning, "The challenge hasn't started", "cert-manager has to put up the proof of the name (a page or a DNS record) and hasn't after minutes.", "", "Look at the cert-manager controller's pod (logs and events) in its namespace."), vec![name]));
            }
            continue;
        }
        let (t, w, d) = explain(reason).unwrap_or(if failed { ("The challenge failed", "The authority couldn't verify the name.", "Read the message: it says which check failed.") } else { ("The challenge isn't done", "cert-manager is waiting for the check of the name to pass.", "Read the message: it says what the check found.") });
        let w = why(if failed { Tone::Danger } else { Tone::Warning }, t, w, &format!("{kind} for {name}{}{reason}", if reason.is_empty() { "" } else { ": " }), d);
        match by.iter_mut().find(|b| b.0.title == w.title) {
            Some(b) => b.1.push(name),
            None => by.push((w, vec![name])),
        }
    }
    let had_challenge = !by.is_empty();
    for (mut w, names) in by {
        if names.len() > 1 {
            w.why = format!("{} For {}.", w.why, some_names(&names));
        }
        out.push(w);
    }
    if let Some(o) = order {
        if matches!(o["status"]["state"].as_str(), Some("invalid" | "errored" | "expired")) {
            let m = o["status"]["reason"].as_str().unwrap_or("");
            let state = text(&o["status"]["state"]);
            // A challenge says more than the order does: the order only when it says something specific, or nothing else is known.
            if !had_challenge || explain(m).is_some() {
                let (t, w, d) = explain(m).unwrap_or(("The authority turned the order down", "The authority marked the order as not valid. Its challenges say which name failed and why.", "Read the challenge for the name; fix what it says, and cert-manager makes a new order."));
                out.push(why(Tone::Danger, t, w, &format!("order {state}{}{m}", if m.is_empty() { "" } else { ": " }), d));
            }
        }
    }
    // Waiting after failures.
    let tries = st["failedIssuanceAttempts"].as_i64().unwrap_or(0);
    if tries > 0 {
        let after = pod::time_of(&st["lastFailureTime"]).map(|t| t + backoff_secs(tries));
        let when = match after {
            Some(t) if t > now => format!(" The next try is in about {}.", kube::human_duration(t - now)),
            Some(_) => " It is due to try again now.".to_string(),
            None => String::new(),
        };
        out.push(why(Tone::Info, "It waits before trying again", format!("cert-manager has failed {} to issue this certificate and waits longer after each one: an hour, then two, up to 32 hours.{when}", many(tries, "time")), "", format!("After the cause is fixed, ask for a new try at once: cmctl renew {} -n {} (or delete the failed request). Otherwise it tries again by itself.", name_of(o), ns_of(o))));
    }
    // No request at all though it is being issued.
    if ch.steps_read && req.is_none() && pod::cond(o, "Issuing").map(|c| c["status"] == "True").unwrap_or(false) && out.iter().all(|w| w.tone == Tone::Info) {
        let waited = pod::cond(o, "Issuing").and_then(|c| pod::time_of(&c["lastTransitionTime"])).map(|t| (now - t) / 60).unwrap_or(0);
        if waited >= 10 {
            out.push(why(Tone::Warning, "cert-manager hasn't made a request", "The certificate says it's being issued, but no request for it exists: cert-manager's controller is busy, down or not allowed to make it.", "", "Look at the cert-manager controller's pod in its namespace: logs and events."));
        }
    }
    if out.is_empty() {
        // Nothing found in the chain: what the certificate itself says.
        let ready = pod::cond(o, "Ready");
        let m = ready.and_then(|c| c["message"].as_str()).unwrap_or("");
        let reason = ready.and_then(|c| c["reason"].as_str()).unwrap_or("");
        if let Some((t, w, d)) = explain(m) {
            out.push(why(if tone == Tone::Info { Tone::Info } else { Tone::Danger }, t, w, m, d));
        } else if tone != Tone::Info {
            let more = match reason {
                "IncorrectIssuer" | "SecretMismatch" | "InvalidKeyUsages" | "RequestChanged" => "The secret holds a certificate that doesn't fit what the Certificate asks now (another issuer, key or usage); cert-manager replaces it.",
                _ => "",
            };
            let todo = if ch.steps_read { "Open the certificate: its events say more. Check cert-manager's controller if there are none." } else { "Look at its requests, orders and challenges (the button below the table); they are not read yet." };
            out.push(why(tone, word, more, if by_state.is_empty() { m } else { &by_state }, todo));
        }
    }
    out.sort_by_key(|w| match w.tone { Tone::Danger => 0, Tone::Warning => 1, Tone::Info => 2, _ => 3 });
    out
}

// ---------- what uses a certificate's secret ----------

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Use {
    pub kind: &'static str,
    pub ns: String,
    pub name: String,
    /// The host it serves, when it says.
    pub host: String,
}

impl Use {
    pub fn words(&self) -> String {
        let at = if self.ns.is_empty() { self.name.clone() } else { format!("{}/{}", self.ns, self.name) };
        format!("{} {at}{}", self.kind.to_lowercase(), if self.host.is_empty() { String::new() } else { format!(" ({})", self.host) })
    }
}

/// The ingresses and gateways (Gateway API listeners) that name this secret for TLS.
pub(super) fn users(ns: &str, secret: &str, ingresses: &[&Value], gateways: &[&Value]) -> Vec<Use> {
    let mut out = vec![];
    if secret.is_empty() {
        return out;
    }
    for i in ingresses.iter().filter(|i| ns_of(i) == ns) {
        for t in i["spec"]["tls"].as_array().into_iter().flatten().filter(|t| t["secretName"] == secret) {
            let host = t["hosts"].as_array().into_iter().flatten().filter_map(|h| h.as_str()).next().unwrap_or("");
            out.push(Use { kind: "Ingress", ns: ns.into(), name: name_of(i).into(), host: host.into() });
        }
    }
    for g in gateways {
        for l in g["spec"]["listeners"].as_array().into_iter().flatten() {
            let hit = l["tls"]["certificateRefs"].as_array().into_iter().flatten().any(|r| r["name"] == secret && r["namespace"].as_str().unwrap_or(ns_of(g)) == ns && matches!(r["kind"].as_str(), None | Some("Secret")));
            if hit {
                out.push(Use { kind: "Gateway", ns: ns_of(g).into(), name: name_of(g).into(), host: text(&l["hostname"]) });
            }
        }
    }
    out.sort_by(|a, b| a.words().cmp(&b.words()));
    out.dedup();
    out
}

// ---------- the page ----------

/// A certificate, with why it isn't well and what uses it.
pub(super) struct CertView {
    pub ctx: String,
    pub ns: String,
    pub name: String,
    pub full: String,
    pub tone: Tone,
    pub word: String,
    pub whys: Vec<Why>,
    /// None when the ingresses weren't read.
    pub uses: Option<Vec<Use>>,
    pub issuer: String,
    pub go: Option<Go>,
    pub steps_read: bool,
}

impl CertView {
    /// Needs a person: the state says so, or one of its causes does.
    pub fn needs_look(&self) -> bool {
        matches!(self.tone, Tone::Danger | Tone::Warning) || self.whys.iter().any(|w| matches!(w.tone, Tone::Danger | Tone::Warning))
    }
    fn tip(&self) -> String {
        let mut t = self.full.clone();
        for w in &self.whys {
            t.push_str(&format!("\n\n{}\n{}{}{}", w.title, w.why, if w.said.is_empty() { String::new() } else { format!("\nIt says: {}", w.said) }, if w.todo.is_empty() { String::new() } else { format!("\nWhat to do: {}", w.todo) }));
        }
        t
    }
}

/// A title as a pill, what it means, what was said, what to do.
pub(super) fn why_block(ui: &mut Ui, tone: Tone, title: &str, why: &str, said_: &str, todo: &str) {
    ui.horizontal_wrapped(|ui| pill(ui, title, tone_color(tone)));
    ui.add_space(2.0);
    if !why.is_empty() {
        said(ui, why, TEXT_DEFAULT());
    }
    if !said_.is_empty() {
        ui.add(egui::Label::new(RichText::new(said_).monospace().size(z(11.5)).color(TEXT_SUBTLE())).wrap());
    }
    if !todo.is_empty() {
        ui.add(egui::Label::new(RichText::new(format!("What to do: {todo}")).size(z(12.5)).color(PRIMARY_TEXT())).wrap());
    }
    ui.add_space(6.0);
}

impl KubedogApp {
    /// Every certificate in the shown clusters and namespaces, with its chain read as far as the lists go.
    pub(super) fn cert_views(&self, now: i64) -> Vec<CertView> {
        let reading = |k: &str| self.op_missing(k).map(|w| w.starts_with("reading")).unwrap_or(false);
        let steps_read = self.powers.slow && !reading(REQUESTS) && !reading(ORDERS) && !reading(CHALLENGES);
        let mut out = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            let (reqs, orders, chals) = (self.op_all(c, REQUESTS), self.op_all(c, ORDERS), self.op_all(c, CHALLENGES));
            let mut reqs_of: HashMap<(&str, &str), Vec<&Value>> = HashMap::new();
            for r in reqs {
                let owner = r["metadata"]["ownerReferences"].as_array().into_iter().flatten().find(|o| o["kind"] == "Certificate").and_then(|o| o["name"].as_str()).or(r["metadata"]["annotations"]["cert-manager.io/certificate-name"].as_str());
                if let Some(n) = owner {
                    reqs_of.entry((ns_of(r), n)).or_default().push(r);
                }
            }
            let mut orders_of: HashMap<(&str, &str), Vec<&Value>> = HashMap::new();
            for o in orders {
                if let Some(n) = o["metadata"]["ownerReferences"].as_array().into_iter().flatten().find(|r| r["kind"] == "CertificateRequest").and_then(|r| r["name"].as_str()) {
                    orders_of.entry((ns_of(o), n)).or_default().push(o);
                }
            }
            let mut chals_of: HashMap<(&str, &str), Vec<&Value>> = HashMap::new();
            for ch in chals {
                if let Some(n) = ch["metadata"]["ownerReferences"].as_array().into_iter().flatten().find(|r| r["kind"] == "Order").and_then(|r| r["name"].as_str()) {
                    chals_of.entry((ns_of(ch), n)).or_default().push(ch);
                }
            }
            let (issuers, clusters) = (self.op_all(c, ISSUERS), self.op_all(c, CLUSTER_ISSUERS));
            let issuers_read = self.crd_index(ISSUERS).is_none() || !reading(ISSUERS);
            let clusters_read = self.crd_index(CLUSTER_ISSUERS).is_none() || !reading(CLUSTER_ISSUERS);
            let ings: Option<Vec<&Value>> = self.refs(c, Kind::Ingresses, "").map(|l| l.into_iter().collect());
            let gws: Vec<&Value> = self.op_all(c, GATEWAYS).iter().collect();
            for (cx, o) in self.op_items(CERTS).into_iter().filter(|x| x.0 == c.as_str()) {
                let (ns, name) = (ns_of(o), name_of(o));
                let r: Vec<&Value> = reqs_of.get(&(ns, name)).cloned().unwrap_or_default();
                let ords: Vec<&Value> = r.iter().flat_map(|r| orders_of.get(&(ns, name_of(r))).cloned().unwrap_or_default()).collect();
                let cs: Vec<&Value> = ords.iter().flat_map(|o| chals_of.get(&(ns, name_of(o))).cloned().unwrap_or_default()).collect();
                let iref = &o["spec"]["issuerRef"];
                let (iname, ikind, igroup) = (iref["name"].as_str().unwrap_or(""), iref["kind"].as_str().unwrap_or("Issuer"), iref["group"].as_str().unwrap_or("cert-manager.io"));
                let issuer = if igroup != "cert-manager.io" {
                    Issuer::Other
                } else if ikind == "ClusterIssuer" {
                    match clusters.iter().find(|i| name_of(i) == iname) {
                        Some(i) => Issuer::Found(i),
                        None if clusters_read && self.op_missing(CLUSTER_ISSUERS).is_none() => Issuer::Missing,
                        None => Issuer::Unknown,
                    }
                } else {
                    match issuers.iter().find(|i| name_of(i) == iname && ns_of(i) == ns) {
                        Some(i) => Issuer::Found(i),
                        None if issuers_read && self.op_missing(ISSUERS).is_none() => Issuer::Missing,
                        None => Issuer::Unknown,
                    }
                };
                let chain = Chain { cert: o, requests: r, orders: ords, challenges: cs, issuer, steps_read };
                let (tone, word, _) = cert_state(o, now);
                let secret = o["spec"]["secretName"].as_str().unwrap_or("");
                out.push(CertView {
                    ctx: cx.to_string(),
                    ns: ns.into(),
                    name: name.into(),
                    full: self.full_name(cx, o),
                    tone,
                    word,
                    whys: why_stuck(&chain, now),
                    uses: ings.as_ref().map(|i| users(ns, secret, i, &gws)),
                    issuer: text(&iref["name"]),
                    go: self.custom_go(cx, CERTS, o),
                    steps_read,
                });
            }
        }
        out
    }

    /// Where a use leads when clicked.
    fn use_go(&self, ctx: &str, u: &Use) -> Option<Go> {
        match u.kind {
            "Ingress" => Some(obj(ctx, Kind::Ingresses, &u.ns, &u.name)),
            _ => {
                let idx = self.crd_index(GATEWAYS)?;
                Some(Go::Custom(crds::CustomSel { ctx: ctx.into(), idx, ns: u.ns.clone(), name: u.name.clone() }))
            }
        }
    }

    /// The certificates that need a person, the worst first: why, and what to do.
    pub(super) fn certs_why(&mut self, ui: &mut Ui, views: &[CertView]) -> Option<Go> {
        let mut rows: Vec<&CertView> = views.iter().filter(|v| v.needs_look()).collect();
        if rows.is_empty() {
            return None;
        }
        let rank = |v: &CertView| v.whys.iter().map(|w| w.tone).chain([v.tone]).map(|t| match t { Tone::Danger => 0, Tone::Warning => 1, _ => 2 }).min().unwrap_or(2);
        rows.sort_by(|a, b| rank(a).cmp(&rank(b)).then(a.full.cmp(&b.full)));
        let id = ui.id().with("certs-why-all");
        let all: bool = ui.data(|d| d.get_temp(id)).unwrap_or(false);
        let limit = if all { 40 } else { 4 };
        let mut go = None;
        let mut more = None;
        card(ui, |ui| {
            panel(ui, &format!("Needs a look ({})", rows.len()), "why a certificate is stuck, and what to do; the worst first");
            for v in rows.iter().take(limit) {
                let (rect, resp) = line(ui, u(24.0), true);
                let col = tone_color(if rank(v) == 0 { Tone::Danger } else { Tone::Warning });
                ui.painter().circle_filled(egui::pos2(rect.left() + u(5.0), rect.center().y), u(4.5), col);
                let right = format!("{} · issuer {}", v.word, if v.issuer.is_empty() { "-" } else { &v.issuer });
                let rw = (rect.width() * 0.4).min(u(300.0));
                label_at(ui, ui.painter(), egui::pos2(rect.left() + u(18.0), rect.center().y), &v.full, 13.5, TEXT_DEFAULT(), rect.width() - rw - u(40.0));
                label_at(ui, ui.painter(), egui::pos2(rect.right() - rw, rect.center().y), &right, 12.0, col, rw);
                if resp.on_hover_text(truncate(&v.tip(), 1500)).clicked() {
                    go = v.go.clone();
                }
                ui.indent(("why", &v.full), |ui| {
                    for w in v.whys.iter().take(2) {
                        why_block(ui, w.tone, &w.title, &w.why, &w.said, &w.todo);
                    }
                    if v.whys.len() > 2 {
                        said(ui, &format!("and {} more: hover the name above", v.whys.len() - 2), TEXT_SUBTLE());
                    }
                    if !v.steps_read && v.whys.iter().all(|w| w.todo.starts_with("Look at its requests")) {
                        said(ui, "Its requests, orders and challenges are being read.", TEXT_SUBTLE());
                    }
                    match &v.uses {
                        None => said(ui, "What uses its secret isn't known: the ingresses couldn't be read.", TEXT_SUBTLE()),
                        Some(u) if u.is_empty() => said(ui, "Nothing found that uses its secret (ingresses and gateways).", TEXT_SUBTLE()),
                        Some(l) => {
                            ui.horizontal_wrapped(|ui| {
                                said(ui, "Used by", TEXT_SUBTLE());
                                for x in l.iter().take(5) {
                                    if ui.add(egui::Label::new(RichText::new(x.words()).size(z(12.5)).color(PRIMARY_TEXT())).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text("Open it").clicked() {
                                        go = self.use_go(&v.ctx, x);
                                    }
                                }
                                if l.len() > 5 {
                                    said(ui, &format!("and {} more", l.len() - 5), TEXT_SUBTLE());
                                }
                            });
                        }
                    }
                });
                ui.add_space(6.0);
            }
            if rows.len() > limit {
                if button(ui, &format!("Show all {}", rows.len()), false, false) {
                    more = Some(true);
                }
            } else if all && rows.len() > 4 && button(ui, "Show fewer", false, false) {
                more = Some(false);
            }
        });
        ui.add_space(12.0);
        if let Some(m) = more {
            ui.data_mut(|d| d.insert_temp(id, m));
        }
        go
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn now() -> i64 {
        kube::parse_time("2026-01-10T12:00:00Z").unwrap()
    }

    fn cert(ready: &str, reason: &str, msg: &str, extra: Value) -> Value {
        let mut c = json!({"metadata": {"name": "web-tls", "namespace": "shop"}, "spec": {"secretName": "web-tls", "issuerRef": {"name": "letsencrypt", "kind": "ClusterIssuer"}}, "status": {"conditions": [{"type": "Ready", "status": ready, "reason": reason, "message": msg}]}});
        for (k, v) in extra.as_object().unwrap() {
            c["status"][k] = v.clone();
        }
        c
    }

    fn owned(kind: &str, name: &str, of_kind: &str, of: &str, status: Value) -> Value {
        json!({"metadata": {"name": name, "namespace": "shop", "creationTimestamp": "2026-01-10T11:00:00Z", "ownerReferences": [{"kind": of_kind, "name": of}]}, "spec": {}, "status": status, "kind": kind})
    }

    fn titles(w: &[Why]) -> Vec<String> {
        w.iter().map(|w| w.title.clone()).collect()
    }

    #[test]
    fn the_usual_messages() {
        let t = |m: &str| explain(m).map(|e| e.0);
        assert_eq!(t("Failed to create Order: 429 urn:ietf:params:acme:error:rateLimited: too many certificates"), Some("The authority is limiting requests"));
        assert_eq!(t("Waiting for HTTP-01 challenge propagation: wrong status code '404', expected '200'"), Some("The challenge address answers 404"));
        assert_eq!(t("Waiting for HTTP-01 challenge propagation: wrong status code '308', expected '200'"), Some("The challenge address redirects"));
        assert_eq!(t("Waiting for HTTP-01 challenge propagation: wrong status code '503', expected '200'"), Some("The challenge address answers with an error"));
        assert_eq!(t("Waiting for HTTP-01 challenge propagation: failed to perform self check GET request 'http://shop.example.com/.well-known/acme-challenge/x': Get \"http://shop.example.com\": dial tcp 192.0.2.7:80: i/o timeout"), Some("cert-manager can't reach its own challenge address"));
        assert_eq!(t("Waiting for DNS-01 challenge propagation: DNS record for \"shop.example.com\" not yet propagated"), Some("Waiting for the DNS record to show up"));
        assert_eq!(t("error from provider: AccessDenied: User is not authorized to perform: route53:ChangeResourceRecordSets"), Some("The DNS provider refuses cert-manager's login"));
        assert_eq!(t("could not find the start of authority for _acme-challenge.shop.example.com"), Some("The DNS zone isn't found"));
        assert_eq!(t("Error presenting challenge: no matching zone found"), Some("The DNS zone isn't found"));
        assert_eq!(t("Error presenting challenge: Cloudflare API error: zone example.com not found"), Some("The DNS zone isn't found"));
        assert_eq!(t("acme: error code 400 \"urn:ietf:params:acme:error:dns\" \"DNS problem: NXDOMAIN looking up A for shop.example.com\""), Some("The name isn't in DNS"));
        assert_eq!(t("Timeout during connect (likely firewall problem)"), Some("The authority can't reach the cluster on port 80"));
        assert_eq!(t("Failed to register ACME account: 400 urn:ietf:params:acme:error:invalidEmail"), Some("Signing up with the authority failed"));
        assert_eq!(t("Error getting keypair for CA issuer: secret \"ca-key\" not found"), Some("A secret it needs isn't there"));
        assert_eq!(t("The CertificateRequest was denied by an approver"), Some("An approver denied the request"));
        assert_eq!(t("Get \"https://acme.example.com/directory\": x509: certificate signed by unknown authority"), Some("cert-manager doesn't trust the server's certificate"));
        assert_eq!(t("vault: 403 permission denied"), Some("Vault refuses cert-manager"));
        assert_eq!(t("something nobody has seen"), None);
        assert_eq!(status_code("wrong status code '404', expected '200'"), Some(404));
    }

    #[test]
    fn a_challenge_that_fails() {
        let c = cert("False", "Issuing", "Issuing certificate as Secret does not exist", json!({"failedIssuanceAttempts": 2, "lastFailureTime": "2026-01-10T10:00:00Z", "conditions": [{"type": "Ready", "status": "False", "reason": "DoesNotExist", "message": "Issuing certificate as Secret does not exist"}, {"type": "Issuing", "status": "True", "reason": "Failed", "message": "The certificate request has failed"}]}));
        let issuer = json!({"metadata": {"name": "letsencrypt"}, "status": {"conditions": [{"type": "Ready", "status": "True"}]}});
        let req = owned("CertificateRequest", "web-tls-1", "Certificate", "web-tls", json!({"conditions": [{"type": "Approved", "status": "True"}, {"type": "Ready", "status": "False", "reason": "Failed", "message": "Failed to wait for order resource \"web-tls-1-123\" to become ready: order is in \"invalid\" state"}]}));
        let ord = owned("Order", "web-tls-1-123", "CertificateRequest", "web-tls-1", json!({"state": "invalid", "reason": "Failed to finalize order"}));
        let ch1 = {
            let mut x = owned("Challenge", "web-tls-1-123-1", "Order", "web-tls-1-123", json!({"state": "pending", "reason": "Waiting for HTTP-01 challenge propagation: wrong status code '404', expected '200'", "presented": true}));
            x["spec"] = json!({"type": "HTTP-01", "dnsName": "shop.example.com"});
            x
        };
        let ch2 = {
            let mut x = owned("Challenge", "web-tls-1-123-2", "Order", "web-tls-1-123", json!({"state": "pending", "reason": "Waiting for HTTP-01 challenge propagation: wrong status code '404', expected '200'", "presented": true}));
            x["spec"] = json!({"type": "HTTP-01", "dnsName": "www.example.com"});
            x
        };
        let chain = Chain { cert: &c, requests: vec![&req], orders: vec![&ord], challenges: vec![&ch1, &ch2], issuer: Issuer::Found(&issuer), steps_read: true };
        let w = why_stuck(&chain, now());
        let t = titles(&w);
        // The 404 is said once, for both names; the request and the order add nothing the challenge doesn't say.
        assert_eq!(t.iter().filter(|x| x.as_str() == "The challenge address answers 404").count(), 1, "{t:?}");
        let n = w.iter().find(|w| w.title == "The challenge address answers 404").unwrap();
        assert!(n.why.contains("shop.example.com") && n.why.contains("www.example.com") && n.said.starts_with("HTTP-01 for shop.example.com"), "{n:?}");
        assert!(n.todo.contains("ingressClassName"));
        // Two failures, the last at 10:00: the next try is after 2 hours, at noon: due now.
        let wait = w.iter().find(|w| w.title == "It waits before trying again").unwrap();
        assert!(wait.why.contains("2 times") && wait.why.contains("due to try again now") && wait.todo.contains("cmctl renew web-tls -n shop"), "{wait:?}");
        assert_eq!(w.last().unwrap().tone, Tone::Info);
        assert_eq!(w[0].tone, Tone::Warning);
    }

    #[test]
    fn issuer_trouble_comes_first() {
        let c = cert("False", "Pending", "Issuing certificate as Secret does not exist", json!({}));
        let missing = Chain { cert: &c, requests: vec![], orders: vec![], challenges: vec![], issuer: Issuer::Missing, steps_read: true };
        let w = why_stuck(&missing, now());
        assert_eq!(w[0].title, "The issuer isn't there");
        assert!(w[0].why.contains("ClusterIssuer “letsencrypt”"));
        let bad = json!({"metadata": {"name": "letsencrypt"}, "status": {"conditions": [{"type": "Ready", "status": "False", "reason": "ErrRegisterACMEAccount", "message": "Failed to register ACME account: 400 urn:ietf:params:acme:error:invalidEmail"}]}});
        let w = why_stuck(&Chain { issuer: Issuer::Found(&bad), ..missing }, now());
        assert!(w[0].title.starts_with("Signing up with the authority failed") && w[0].title.contains("letsencrypt isn't ready"), "{:?}", w[0]);
        assert_eq!(w[0].tone, Tone::Danger);
    }

    #[test]
    fn requests_nobody_approved_and_dns_01() {
        let c = cert("False", "DoesNotExist", "Issuing certificate as Secret does not exist", json!({"conditions": [{"type": "Ready", "status": "False", "reason": "DoesNotExist", "message": "x"}, {"type": "Issuing", "status": "True", "lastTransitionTime": "2026-01-10T11:00:00Z"}]}));
        let req = owned("CertificateRequest", "web-tls-1", "Certificate", "web-tls", json!({"conditions": [{"type": "Ready", "status": "False", "reason": "Pending", "message": "Waiting on approval"}]}));
        let w = why_stuck(&Chain { cert: &c, requests: vec![&req], orders: vec![], challenges: vec![], issuer: Issuer::Unknown, steps_read: true }, now());
        assert_eq!(w[0].title, "Nobody has approved the request");
        let dns = {
            let mut x = owned("Challenge", "c1", "Order", "o1", json!({"state": "pending", "reason": "Waiting for DNS-01 challenge propagation: DNS record for \"shop.example.com\" not yet propagated", "presented": true}));
            x["spec"] = json!({"type": "DNS-01", "dnsName": "shop.example.com"});
            x
        };
        let ord = owned("Order", "o1", "CertificateRequest", "web-tls-1", json!({"state": "pending"}));
        let ok = owned("CertificateRequest", "web-tls-1", "Certificate", "web-tls", json!({"conditions": [{"type": "Approved", "status": "True"}, {"type": "Ready", "status": "False", "reason": "Pending"}]}));
        let w = why_stuck(&Chain { cert: &c, requests: vec![&ok], orders: vec![&ord], challenges: vec![&dns], issuer: Issuer::Unknown, steps_read: true }, now());
        assert_eq!(titles(&w), vec!["Waiting for the DNS record to show up"]);
        assert_eq!(w[0].tone, Tone::Warning);
    }

    #[test]
    fn well_and_unread() {
        let ok = cert("True", "Ready", "", json!({"notAfter": "2026-03-01T00:00:00Z", "renewalTime": "2026-02-01T00:00:00Z"}));
        assert!(why_stuck(&Chain { cert: &ok, requests: vec![], orders: vec![], challenges: vec![], issuer: Issuer::Missing, steps_read: true }, now()).is_empty());
        // Not ready, and its requests aren't read: it says so, and what to do.
        let c = cert("False", "Failed", "something odd", json!({}));
        let w = why_stuck(&Chain { cert: &c, requests: vec![], orders: vec![], challenges: vec![], issuer: Issuer::Unknown, steps_read: false }, now());
        assert_eq!(w.len(), 1);
        assert!(w[0].todo.starts_with("Look at its requests"), "{:?}", w[0]);
        assert_eq!((backoff_secs(1), backoff_secs(3), backoff_secs(9)), (3600, 4 * 3600, 32 * 3600));
        // It is being issued, with no request for ten minutes.
        let i = cert("False", "DoesNotExist", "x", json!({"conditions": [{"type": "Ready", "status": "False", "reason": "DoesNotExist", "message": "x"}, {"type": "Issuing", "status": "True", "lastTransitionTime": "2026-01-10T11:00:00Z"}]}));
        let w = why_stuck(&Chain { cert: &i, requests: vec![], orders: vec![], challenges: vec![], issuer: Issuer::Unknown, steps_read: true }, now());
        assert_eq!(w[0].title, "cert-manager hasn't made a request");
    }

    #[test]
    fn what_uses_a_secret() {
        let ing = json!({"metadata": {"name": "web", "namespace": "shop"}, "spec": {"tls": [{"hosts": ["shop.example.com"], "secretName": "web-tls"}]}});
        let other = json!({"metadata": {"name": "api", "namespace": "shop"}, "spec": {"tls": [{"secretName": "api-tls"}]}});
        let elsewhere = json!({"metadata": {"name": "web", "namespace": "docs"}, "spec": {"tls": [{"secretName": "web-tls"}]}});
        let gw = json!({"metadata": {"name": "public", "namespace": "edge"}, "spec": {"listeners": [{"name": "https", "hostname": "*.example.com", "tls": {"certificateRefs": [{"name": "web-tls", "namespace": "shop"}]}}, {"name": "x", "tls": {"certificateRefs": [{"name": "web-tls"}]}}]}});
        let u = users("shop", "web-tls", &[&ing, &other, &elsewhere], &[&gw]);
        assert_eq!(u.iter().map(|u| u.words()).collect::<Vec<_>>(), vec!["gateway edge/public (*.example.com)", "ingress shop/web (shop.example.com)"]);
        assert!(users("shop", "", &[&ing], &[]).is_empty());
    }
}
