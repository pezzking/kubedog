//! The shapes of a report per kind of channel (Slack, Mattermost, Webhook, Teams, Telegram, Discord, Signal,
//! WhatsApp, Email), and posting one. Only `report.rs` calls in here; nothing in here decides whether to send.
//!
//! How `report_send` (report.rs) uses this, in its thread: Email: `mail_of`, then `send_mail`. Every other kind:
//! `dest`, then `post` of each of `bodies` on its own, each retried on its own (so a retry never sends again to a
//! WhatsApp number that already got it).
//!
//! Every shape was built from each service's own documentation as read on 2026-11-29; what those pages didn't say is
//! marked "not confirmed" where it matters. No error text here ever holds an address, a token or an answer's body.

use super::report::{Channel, ChannelKind, Event, Message, Secret, TELEGRAM_HOST, WHATSAPP_HOST, X_CHAT, X_FROM, X_HEADER, X_LANG, X_NUMBER, X_PHONE_ID, X_PORT, X_RECIPIENTS, X_TEMPLATE, X_TLS, X_TO, X_USER};
use super::*;

/// Where one message goes, worked out from a channel and its secret by `dest`. Never logged, never shown: the
/// address can hold the secret (a Slack webhook, Telegram's token).
#[derive(Clone, PartialEq)]
pub(super) struct Dest {
    /// The whole address posted to. Slack, Mattermost, Webhook, Teams, Discord: the typed address; Signal: the
    /// bridge's address + "/v2/send"; Telegram: "https://api.telegram.org/bot<token>/sendMessage"; WhatsApp:
    /// "https://graph.facebook.com/<version>/<phone_id>/messages". Tests point it at 127.0.0.1.
    pub(super) url: String,
    /// A cloud is reached through the proxy of the environment; a server of your own directly.
    pub(super) cloud: bool,
    /// More headers: ("Authorization", "Bearer <token>") for WhatsApp, a Webhook's own header with its token.
    pub(super) headers: Vec<(String, String)>,
    /// Certificate authorities of your own (PEM) checked in place of this computer's own list; empty: its own.
    pub(super) ca: String,
    /// The longest one post may take, in seconds: 15, and 60 for Signal's bridge (see `dest`).
    pub(super) secs: u64,
}

impl std::fmt::Debug for Dest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Dest(..)")
    }
}

/// Why a post didn't go.
#[derive(Clone, PartialEq, Debug)]
pub(super) enum Fail {
    /// Try again later: after these seconds when the other side said so (`429` with `Retry-After`), or a moment
    /// (no answer, 5xx). The text says why in a few words, without the address.
    Again(Option<u64>, String),
    /// Trying again won't help (refused, not found, a redirect, a 4xx, a bad address).
    Stop(String),
}

/// Email's settings for one message, from the channel's `extra` and its secret.
#[derive(Clone, PartialEq)]
pub(super) struct Mail {
    /// The mail server's host and port; tests use 127.0.0.1.
    pub(super) server: String,
    pub(super) port: u16,
    /// TLS from the start (port 465) instead of STARTTLS. Never without TLS.
    pub(super) tls: bool,
    /// Login, when the server wants one; the password is from the keychain.
    pub(super) user: String,
    pub(super) password: String,
    pub(super) from: String,
    pub(super) to: Vec<String>,
    /// Certificate authorities of your own (PEM); empty: this computer's own list.
    pub(super) ca: String,
}

impl std::fmt::Debug for Mail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Mail(..)")
    }
}

// ---------- the lines every message is made of ----------

/// A piece of a line: its text, and whether a service that can shows it in bold (the first line, names).
type Piece = (String, bool);

/// "10:31 UTC" (with the date in front when it isn't the day of `now`). The app shows times in UTC everywhere
/// (`pod::when`); a bare "10:31" in a chat would be read as the reader's own time.
fn clock(t: i64, now: i64) -> String {
    let (h, m) = (t.rem_euclid(86_400) / 3600, t.rem_euclid(3600) / 60);
    if t.div_euclid(86_400) == now.div_euclid(86_400) {
        format!("{h:02}:{m:02} UTC")
    } else {
        format!("{} {h:02}:{m:02} UTC", netmap::iso_date(t))
    }
}

/// "34 minutes", "1 hour 5 minutes", "2 days".
fn lasted(secs: i64) -> String {
    let s = secs.max(0);
    let n = |k: i64, one: &str| if k == 1 { format!("1 {one}") } else { format!("{k} {one}s") };
    if s < 60 {
        "less than a minute".into()
    } else if s < 3600 {
        n(s / 60, "minute")
    } else if s < 2 * 86_400 {
        let (h, m) = (s / 3600, s % 3600 / 60);
        if m == 0 { n(h, "hour") } else { format!("{} {}", n(h, "hour"), n(m, "minute")) }
    } else {
        n(s / 86_400, "day")
    }
}

fn upper_first(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

/// "It runs out of memory" reads "it runs out of memory" after "Likely cause:"; a word in capitals stays ("OOM...").
fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match (c.next(), c.next()) {
        (Some(a), Some(b)) if a.is_uppercase() && b.is_lowercase() => a.to_lowercase().chain(s.chars().skip(1)).collect(),
        _ => s.to_string(),
    }
}

/// The lines, in pieces. Every text has been through `scrub` already (report::message).
fn pieces(m: &Message) -> Vec<Vec<Piece>> {
    let t = |s: &str| (s.to_string(), false);
    let b = |s: &str| (s.to_string(), true);
    let what = upper_first(if m.kind.trim().is_empty() { "object" } else { m.kind.trim() });
    // "Deployment web in shop", or "Node web-1" for what has no namespace.
    let mut obj = vec![t(&format!("{what} ")), b(&m.name)];
    if !m.ns.is_empty() {
        obj.push(t(" in "));
        obj.push(b(&m.ns));
    }
    match m.event {
        Event::Problem => {
            let mut state = obj;
            if !m.state.trim().is_empty() {
                state.push(t(&format!(": {}", m.state.trim())));
            }
            let c = m.cause.trim();
            let cause = if c.is_empty() || c.eq_ignore_ascii_case(companion::NO_CAUSE) { "No clear cause yet".to_string() } else { format!("Likely cause: {}", lower_first(c)) };
            vec![
                vec![b(&format!("Kubedog · {} · problem", m.ctx_label))],
                state,
                vec![t(&cause)],
                vec![t(&format!("Since {} · seen by Kubedog's own rules · open Kubedog > Ai Agent for more", clock(m.since, m.now)))],
            ]
        }
        Event::Solved => {
            let mut fine = obj;
            fine.push(t(&format!(" is fine again, after {}", lasted(m.now - m.since))));
            vec![vec![b(&format!("Kubedog · {} · solved", m.ctx_label))], fine]
        }
        Event::More(n) => vec![
            vec![b(&format!("Kubedog · {} · {n} more problem{}", m.ctx_label, if n == 1 { "" } else { "s" }))],
            vec![t(&if m.cap > 0 {
                format!("More than {} message{} this hour, so the rest are in Kubedog > Ai Agent", m.cap, if m.cap == 1 { "" } else { "s" })
            } else {
                "More messages this hour than this channel takes, so the rest are in Kubedog > Ai Agent".to_string()
            })],
        ],
    }
}

/// The lines put together: `esc` on every text, then `bold` around what may be bold.
fn render(m: &Message, esc: &dyn Fn(&str) -> String, bold: &dyn Fn(&str) -> String) -> Vec<String> {
    pieces(m).into_iter().map(|l| l.into_iter().map(|(s, strong)| if strong && !s.is_empty() { bold(&esc(&s)) } else { esc(&s) }).collect()).collect()
}

/// The few lines every message is made of, as plain text:
/// "Kubedog · shop-prod · problem", "Deployment web in shop: 0/3 pods ready", "Likely cause: …", "Since 10:31 UTC · …".
pub(super) fn lines(m: &Message) -> Vec<String> {
    render(m, &|s| s.to_string(), &|s| s.to_string())
}

fn plain(m: &Message) -> String {
    lines(m).join("\n")
}

/// Slack's mrkdwn and plain `text`: only `&`, `<` and `>` are escaped, as Slack's formatting page says; that also
/// stops `<!channel>` and links coming in from a name. No escape for `*` or `_` inside a name is documented (not
/// confirmed); Kubernetes' names have neither.
fn slack_esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Markdown (Mattermost, Discord): a backslash before what could format or link. Neither page documents an escape
/// (not confirmed); a backslash before ASCII punctuation is plain Markdown.
fn md_esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(c, '\\' | '*' | '_' | '~' | '`' | '|' | '<' | '>' | '[' | ']' | '#') {
            o.push('\\');
        }
        o.push(c);
    }
    o
}

/// WhatsApp's parameters may not hold new lines, tabs or more than 4 spaces in a row (quoted by others from the API's
/// error, not confirmed on a Meta page): every run of white space becomes one space.
fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---------- the shapes ----------

/// Slack's incoming webhook: `{"text": …, "blocks": […]}`. `text` is what notifications show. Cut at 3000
/// characters: a section's limit as commonly given (not confirmed; the page says keep `text` under 4000).
pub(super) fn slack(m: &Message) -> Value {
    let text = truncate(&slack_esc(&plain(m)), 3000);
    let rich = truncate(&render(m, &slack_esc, &|s| format!("*{s}*")).join("\n"), 3000);
    serde_json::json!({"text": text, "blocks": [{"type": "section", "text": {"type": "mrkdwn", "text": rich}}]})
}

/// Mattermost's incoming webhook: `{"text": …}` in Markdown (`text` is required). How Mattermost treats `@channel`
/// from a webhook isn't documented (not confirmed), so an `@` in a name gets an invisible space after it.
pub(super) fn mattermost(m: &Message) -> Value {
    let esc = |s: &str| md_esc(s).replace('@', "@\u{200B}");
    serde_json::json!({"text": truncate(&render(m, &esc, &|s| format!("**{s}**")).join("\n"), 16_000)})
}

fn event_id(e: Event) -> &'static str {
    match e {
        Event::Problem => "problem",
        Event::Solved => "solved",
        Event::More(_) => "more",
    }
}

/// A plain Webhook: the message's fields as they are, plus `text`. Times in seconds since 1970 (UTC).
pub(super) fn webhook(m: &Message) -> Value {
    let more = match m.event {
        Event::More(n) => n,
        _ => 0,
    };
    serde_json::json!({
        "source": "kubedog", "event": event_id(m.event), "cluster": m.ctx_label, "kind": m.kind, "namespace": m.ns,
        "name": m.name, "state": m.state, "cause": m.cause, "since": m.since, "now": m.now, "more": more, "text": plain(m),
    })
}

/// Microsoft Teams through a Workflows address: a message with one attachment of the Adaptive Card type (version
/// 1.2, as Microsoft's own example; a higher one is not confirmed for Workflows). Card text takes some Markdown and
/// how to escape it isn't documented (not confirmed), so it goes as it is. Workflows answer 202 (not confirmed on a
/// Teams page; any 2xx counts).
pub(super) fn teams(m: &Message) -> Value {
    let l = lines(m);
    let mut body = vec![serde_json::json!({"type": "TextBlock", "text": l[0], "weight": "bolder", "size": "medium", "wrap": true})];
    let last = l.len() - 1;
    for (i, t) in l.iter().enumerate().skip(1) {
        let mut b = serde_json::json!({"type": "TextBlock", "text": t, "wrap": true});
        if i == last && l.len() > 2 {
            b["isSubtle"] = true.into();
        }
        body.push(b);
    }
    serde_json::json!({
        "type": "message",
        "attachments": [{
            "contentType": "application/vnd.microsoft.card.adaptive",
            "contentUrl": null,
            "content": {"$schema": "http://adaptivecards.io/schemas/adaptive-card.json", "type": "AdaptiveCard", "version": "1.2", "body": body},
        }],
    })
}

/// Telegram's `sendMessage`: `{"chat_id": chat, "text": …}`, plain text without `parse_mode`, so nothing in it is
/// read as formatting. Not confirmed on its page: the HTTP status of a success (200) or of a rate limit (429), and a
/// `Retry-After` header; `post` reads `parameters.retry_after` from the body too. A chat id that is a number goes as a number (ids can be bigger than 32 bits), `@name` as text.
pub(super) fn telegram(m: &Message, chat: &str) -> Value {
    let chat = chat.trim();
    let id = chat.parse::<i64>().map(Value::from).unwrap_or_else(|_| Value::from(chat));
    serde_json::json!({"chat_id": id, "text": truncate(&plain(m), 4000), "link_preview_options": {"is_disabled": true}})
}

/// Discord's webhook: `{"content": …}` (up to 2000 characters), with no mentions at all (`allowed_mentions`).
/// Posted with `?wait=true` (see `dest`): its answer is then the message, with 200 (not confirmed for this route;
/// any 2xx counts). No escape is documented for its Markdown (not confirmed): a backslash, as plain Markdown.
pub(super) fn discord(m: &Message) -> Value {
    serde_json::json!({"content": truncate(&render(m, &md_esc, &|s| format!("**{s}**")).join("\n"), 1990), "allowed_mentions": {"parse": []}})
}

/// signal-cli-rest-api's `/v2/send`: `{"message": …, "number": sender, "recipients": […]}`, in `normal` text mode
/// (nothing is read as a style, nothing needs escaping).
pub(super) fn signal(m: &Message, number: &str, recipients: &[String]) -> Value {
    serde_json::json!({"message": plain(m), "number": number.trim(), "recipients": recipients, "text_mode": "normal"})
}

/// The body of the WhatsApp template the person has Meta approve, with its four values in order. Variables may not
/// be at its start or end (Meta's error 2388299), so it begins and ends with fixed words. For the form.
pub(super) const WHATSAPP_TEMPLATE: &str = "Kubedog · {{1}} · {{2}}\n{{3}}\n{{4}}\nOpen Kubedog > Ai Agent for more.";

/// The Graph API version posted to (the newest on 2026-11-29; how long it stays is not confirmed).
const GRAPH: &str = "v27.0";

/// The values filled into an approved WhatsApp template, in its order (the words around them are Meta's): the
/// cluster's short name, what happened, and two lines. Always four, none empty, for every event, because the template
/// is the same for all and a wrong count is refused (132000). Each on one line, at most 200 characters: no length of
/// a value is documented (not confirmed), only 1024 for the whole body.
pub(super) fn whatsapp_params(m: &Message) -> Vec<String> {
    let l = lines(m);
    let (word, three, four) = match m.event {
        Event::Problem => ("problem".to_string(), l[1].clone(), format!("{} · since {}", l[2], clock(m.since, m.now))),
        Event::Solved => ("solved".to_string(), l[1].clone(), format!("It began at {}", clock(m.since, m.now))),
        Event::More(n) => (format!("{n} more problem{}", if n == 1 { "" } else { "s" }), l[1].clone(), "See Kubedog > Ai Agent".to_string()),
    };
    [m.ctx_label.clone(), word, three, four].iter().map(|v| one_line(v)).map(|v| if v.is_empty() { "-".to_string() } else { truncate(&v, 200) }).collect()
}

/// Meta's Cloud API: a template message to one phone number (`to`), with `whatsapp_params` as positional values.
pub(super) fn whatsapp(m: &Message, template: &str, lang: &str, to: &str) -> Value {
    let params: Vec<Value> = whatsapp_params(m).into_iter().map(|p| serde_json::json!({"type": "text", "text": p})).collect();
    serde_json::json!({
        "messaging_product": "whatsapp", "recipient_type": "individual", "to": to.trim(), "type": "template",
        "template": {"name": template.trim(), "language": {"code": lang.trim()}, "components": [{"type": "body", "parameters": params}]},
    })
}

/// Email: (subject, text). The subject is on one line.
pub(super) fn email(m: &Message) -> (String, String) {
    let l = lines(m);
    let subject = match m.event {
        Event::More(_) => l[0].clone(),
        _ => format!("{}: {}", l[0], l[1]),
    };
    (one_line(&subject), format!("{}\n", l.join("\n")))
}

// ---------- where it goes ----------

fn extra<'a>(ch: &'a Channel, k: &str) -> &'a str {
    ch.extra.get(k).map(|s| s.trim()).unwrap_or("")
}

/// A list typed with commas (or new lines).
fn list(s: &str) -> Vec<String> {
    s.split([',', '\n', ';']).map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()
}

/// One mail address as a mail is sent from it (`lettre`'s Mailbox): the From of an Email channel. The form and
/// `settings_missing` ask this same check.
pub(super) fn mail_one_ok(s: &str) -> bool {
    s.trim().parse::<lettre::message::Mailbox>().is_ok()
}

/// Mail addresses separated by commas, `;` or new lines, each one a mail can go to: the To of an Email channel.
pub(super) fn mail_list_ok(s: &str) -> bool {
    let l = list(s);
    !l.is_empty() && l.iter().all(|t| mail_one_ok(t))
}

/// An address with its scheme in small letters ("HTTPS://x" is "https://x"), the rest as typed: what is kept and
/// what `ai::report_agent` checks are then the same.
pub(super) fn low_scheme(s: &str) -> String {
    match s.split_once("://") {
        Some((scheme, rest)) if scheme.bytes().all(|b| b.is_ascii_alphabetic()) => format!("{}://{rest}", scheme.to_ascii_lowercase()),
        _ => s.to_string(),
    }
}

/// A typed address that is the secret: an http(s) address with a host, no login in it, and exactly the host it was
/// kept for (`Channel.host`, what `report::check_address` gave at Save). Kind by kind checks of the host are
/// `check_address`'s, when it is typed.
fn address(ch: &Channel, s: &str) -> Result<String, String> {
    let s = low_scheme(s.trim());
    let s = s.as_str();
    if s.is_empty() {
        return Err("This channel needs its address again.".into());
    }
    let Ok(uri) = s.parse::<ureq::http::Uri>() else { return Err("The address kept for this channel can't be read: type it again.".into()) };
    if !matches!(uri.scheme_str(), Some("https" | "http")) || ai::host_of(s).is_empty() {
        return Err("The address kept for this channel can't be read: type it again.".into());
    }
    if uri.authority().map(|a| a.as_str().contains('@')).unwrap_or(false) {
        return Err("The address kept for this channel has a login in it: type it again without.".into());
    }
    if ch.host.trim().is_empty() || !ai::host_of(s).eq_ignore_ascii_case(ch.host.trim()) {
        return Err("The address kept for this channel is for another host: type it again.".into());
    }
    Ok(s.to_string())
}

/// What may go in a header's value: no line breaks or other control characters.
fn header_ok(v: &str) -> bool {
    !v.is_empty() && !v.chars().any(|c| c.is_control())
}

/// A header's name as a Webhook may have it: letters, digits, `-` and `_`.
pub(super) fn header_name_ok(n: &str) -> bool {
    !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// A Telegram bot token: "123456:ABC-DEF…", digits, a colon, then letters, digits, `-` and `_`. Anything else would
/// change the address it goes in.
pub(super) fn telegram_token_ok(t: &str) -> bool {
    t.split_once(':').map(|(id, k)| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()) && !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).unwrap_or(false)
}

/// A WhatsApp access token as it can go after "Bearer ": no spaces or control characters.
pub(super) fn bearer_ok(t: &str) -> bool {
    header_ok(t) && !t.contains(' ')
}

/// What a channel's settings lack before it can send (not its secret), as a few words ("who gets its messages"):
/// None when nothing. Who gets the messages doesn't travel in the settings file, so an imported channel lacks it.
/// `dest` and `mail_of` ask the same, so the list and a send never disagree.
pub(super) fn settings_missing(ch: &Channel) -> Option<&'static str> {
    let x = |k| extra(ch, k).is_empty();
    match ch.kind {
        ChannelKind::Signal if x(X_NUMBER) => Some("the number that sends"),
        ChannelKind::Signal if list(extra(ch, X_RECIPIENTS)).is_empty() => Some("who gets its messages"),
        ChannelKind::Telegram if x(X_CHAT) => Some("the chat's id"),
        ChannelKind::WhatsApp if x(X_PHONE_ID) || !extra(ch, X_PHONE_ID).bytes().all(|b| b.is_ascii_digit()) => Some("the id of the sending number"),
        ChannelKind::WhatsApp if x(X_TEMPLATE) || !extra(ch, X_TEMPLATE).bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') => Some("its template's name"),
        ChannelKind::WhatsApp if x(X_LANG) || !extra(ch, X_LANG).bytes().all(|b| b.is_ascii_alphabetic() || b == b'_') => Some("its template's language"),
        ChannelKind::WhatsApp if list(extra(ch, X_TO)).is_empty() => Some("who gets its messages"),
        ChannelKind::Webhook if !x(X_HEADER) && !header_name_ok(extra(ch, X_HEADER)) => Some("a header name of letters, digits and -"),
        ChannelKind::Email if ch.host.trim().is_empty() || !ch.host.trim().bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-') => Some("its mail server's name"),
        ChannelKind::Email if !mail_one_ok(extra(ch, X_FROM)) => Some("who it's from"),
        ChannelKind::Email if !mail_list_ok(extra(ch, X_TO)) => Some("who gets its messages"),
        _ => None,
    }
}

/// What a channel's secret (from the keychain) lacks, as a few words ("its address"): None when it's enough. The
/// Channels tab asks this once per channel and keeps only a yes or no; `dest` and `mail_of` ask it before sending.
pub(super) fn secret_missing(ch: &Channel, s: &Secret) -> Option<&'static str> {
    let header = !extra(ch, X_HEADER).is_empty();
    match ch.kind {
        ChannelKind::Telegram if !telegram_token_ok(s.token.trim()) => Some("its bot's token"),
        ChannelKind::WhatsApp if !bearer_ok(s.token.trim()) => Some("its access token"),
        ChannelKind::Telegram | ChannelKind::WhatsApp => None,
        ChannelKind::Email if !extra(ch, X_USER).is_empty() && s.password.is_empty() => Some("its mail password"),
        ChannelKind::Email => None,
        _ if address(ch, &s.address).is_err() => Some("its address"),
        ChannelKind::Webhook if header && !header_ok(s.token.trim()) => Some("its header's token"),
        _ => None,
    }
}

/// Where a channel's message goes, from its settings and its secret; `ca` are the authorities of your own
/// (`report::authorities_for`). An error says what's missing ("needs its address again"), never the address. What
/// `bodies` needs is checked here too (`settings_missing`), so a channel without its recipients never counts as sent.
///
/// Which road: `report::cloud_of`, from the host kept for it (the environment's proxy for a cloud, directly for a
/// server of your own). The host of Telegram and WhatsApp is fixed; the secret kept for another is not used.
pub(super) fn dest(ch: &Channel, secret: &Secret, ca: &str) -> Result<Dest, String> {
    if let Some(m) = secret_missing(ch, secret) {
        return Err(format!("This channel needs {m} again."));
    }
    if let Some(m) = settings_missing(ch) {
        return Err(format!("This channel needs {m}."));
    }
    let cloud = report::cloud_of(ch);
    let ca = ca.to_string();
    let d = |url: String, headers: Vec<(String, String)>, secs: u64| Ok(Dest { url, cloud, headers, ca: ca.clone(), secs });
    let fixed = |h: &str| if ch.host.trim().eq_ignore_ascii_case(h) { Ok(()) } else { Err("The token kept for this channel is for another host: type it again.".to_string()) };
    match ch.kind {
        ChannelKind::Slack | ChannelKind::Teams | ChannelKind::Mattermost => d(address(ch, &secret.address)?, vec![], 15),
        ChannelKind::Webhook => {
            let url = address(ch, &secret.address)?;
            let name = extra(ch, X_HEADER);
            let mut headers = vec![];
            if !name.is_empty() {
                // The token is the header's whole value, as typed: nothing like "Bearer " is added.
                headers.push((name.to_string(), secret.token.trim().to_string()));
            }
            d(url, headers, 15)
        }
        ChannelKind::Discord => {
            // `wait=true`: Discord says that without it "a message that is not saved does not return an error".
            let url = address(ch, &secret.address)?;
            let url = if url.contains('?') { format!("{url}&wait=true") } else { format!("{url}?wait=true") };
            // Discord wants a User-Agent of the form "DiscordBot ($url, $versionNumber)".
            let ua = format!("DiscordBot ({}, {})", env!("CARGO_PKG_REPOSITORY"), env!("CARGO_PKG_VERSION"));
            d(url, vec![("User-Agent".into(), ua)], 15)
        }
        ChannelKind::Signal => {
            let base = address(ch, &secret.address)?;
            // signal-cli-rest-api in its "normal" mode starts signal-cli (Java) for every request, which can take
            // longer than 15 seconds; a time-out counts as "try again", which could send the same message twice.
            d(format!("{}/v2/send", base.trim_end_matches('/')), vec![], 60)
        }
        ChannelKind::Telegram => {
            fixed(TELEGRAM_HOST)?;
            d(format!("https://{TELEGRAM_HOST}/bot{}/sendMessage", secret.token.trim()), vec![], 15)
        }
        ChannelKind::WhatsApp => {
            fixed(WHATSAPP_HOST)?;
            d(format!("https://{WHATSAPP_HOST}/{GRAPH}/{}/messages", extra(ch, X_PHONE_ID)), vec![("Authorization".into(), format!("Bearer {}", secret.token.trim()))], 15)
        }
        ChannelKind::Email => Err("Email goes by its mail server, not to an address.".into()),
    }
}

/// Signal's recipients in the groups the bridge takes in one request: numbers and user names can't be mixed with
/// each other or with groups, and a request takes one group at most.
fn signal_batches(all: &[String]) -> Vec<Vec<String>> {
    let number = |r: &str| r.starts_with('+') || r.bytes().all(|b| b.is_ascii_digit());
    let mut out = vec![];
    let nums: Vec<String> = all.iter().filter(|r| !r.starts_with("group.") && number(r)).cloned().collect();
    let names: Vec<String> = all.iter().filter(|r| !r.starts_with("group.") && !number(r)).cloned().collect();
    for b in [nums, names] {
        if !b.is_empty() {
            out.push(b);
        }
    }
    out.extend(all.iter().filter(|r| r.starts_with("group.")).map(|g| vec![g.clone()]));
    out
}

/// The bodies to post for a message: one for most kinds, one per phone number for WhatsApp, one per group of
/// recipients for Signal. Not for Email.
pub(super) fn bodies(ch: &Channel, m: &Message) -> Vec<Value> {
    match ch.kind {
        ChannelKind::Slack => vec![slack(m)],
        ChannelKind::Mattermost => vec![mattermost(m)],
        ChannelKind::Webhook => vec![webhook(m)],
        ChannelKind::Teams => vec![teams(m)],
        ChannelKind::Discord => vec![discord(m)],
        ChannelKind::Telegram => vec![telegram(m, extra(ch, X_CHAT))],
        ChannelKind::Signal => signal_batches(&list(extra(ch, X_RECIPIENTS))).iter().map(|r| signal(m, extra(ch, X_NUMBER), r)).collect(),
        ChannelKind::WhatsApp => list(extra(ch, X_TO)).iter().map(|to| whatsapp(m, extra(ch, X_TEMPLATE), extra(ch, X_LANG), to)).collect(),
        ChannelKind::Email => vec![],
    }
}

// ---------- posting ----------

/// Seconds to wait from an answer: the `Retry-After` header (seconds; a date isn't read), else `retry_after` in the
/// body (Discord: a decimal) or `parameters.retry_after` (Telegram). At most a day.
fn retry_after(header: Option<&str>, body: &Value) -> Option<u64> {
    let h = header.and_then(|h| h.trim().parse::<u64>().ok());
    let b = || body["retry_after"].as_f64().or(body["parameters"]["retry_after"].as_f64()).filter(|s| s.is_finite() && *s >= 0.0).map(|s| s.ceil() as u64);
    h.or_else(b).map(|s| s.min(86_400))
}

/// What an answer means: only 2xx is sent. Pure, so it's tested without a server. The words are fixed: nothing of
/// the body is shown.
fn answer(status: u16, retry_header: Option<&str>, body: &str) -> Result<(), Fail> {
    let v: Value = serde_json::from_str(body).unwrap_or_default();
    // Meta's WhatsApp says to go by its error code, not the status (which isn't documented for these).
    let meta = v["error"]["code"].as_i64();
    match status {
        200..=299 => Ok(()),
        300..=399 => Err(Fail::Stop("It answered with a redirect, which isn't followed: check the address.".into())),
        429 if v["challenge_tokens"].is_array() => Err(Fail::Stop("Signal limits the sending number: lift it at the bridge (a captcha), then send again.".into())),
        429 => Err(Fail::Again(retry_after(retry_header, &v), "It asked to wait: too many messages.".into())),
        500..=599 => Err(Fail::Again(retry_after(retry_header, &v), format!("The service had trouble ({status})."))),
        _ if matches!(meta, Some(4 | 80007 | 130429 | 131056 | 131057)) => Err(Fail::Again(None, "It asked to wait: too many messages.".into())),
        _ if matches!(meta, Some(1 | 2 | 131000 | 131016 | 133004)) => Err(Fail::Again(None, "The service had trouble for a moment.".into())),
        _ if matches!(meta, Some(0 | 190)) => Err(Fail::Stop("It refused the access token: it may have run out.".into())),
        _ if matches!(meta, Some(132000 | 132001 | 132012)) => Err(Fail::Stop("It refused the template: check its name, language and that it has four values.".into())),
        _ if v["parameters"]["migrate_to_chat_id"].is_i64() => Err(Fail::Stop("The chat became a supergroup with a new id: type the new one.".into())),
        401 | 403 => Err(Fail::Stop(format!("It refused ({status}): the address or token may be old, or not allowed to post there."))),
        404 | 410 => Err(Fail::Stop(format!("It isn't there any more ({status}): the webhook may have been removed."))),
        413 => Err(Fail::Stop("The message was too big for it.".into())),
        400..=499 => Err(Fail::Stop(format!("It refused the message ({status})."))),
        _ => Err(Fail::Stop(format!("It answered {status}, which isn't understood."))),
    }
}

/// Posts one body (JSON) with `ai::report_agent`. Only a 2xx counts as sent; a 3xx is a `Stop` (no redirects).
pub(super) fn post(d: &Dest, body: &Value) -> Result<(), Fail> {
    let agent = ai::report_agent(&d.url, d.cloud, &d.ca, d.secs).map_err(Fail::Stop)?;
    let mut r = agent.post(&d.url).header("Content-Type", "application/json").header("Accept", "application/json");
    for (k, v) in &d.headers {
        if !header_ok(v) {
            return Err(Fail::Stop("A header has characters that can't be sent.".into()));
        }
        r = r.header(k.as_str(), v.as_str());
    }
    let mut resp = match r.send(body.to_string()) {
        Ok(r) => r,
        Err(e) => return Err(post_trouble(&e)),
    };
    let status = resp.status().as_u16();
    if (200..300).contains(&status) {
        return Ok(());
    }
    let retry = resp.headers().get("retry-after").and_then(|h| h.to_str().ok()).map(String::from);
    let text = resp.body_mut().with_config().limit(64_000).read_to_string().unwrap_or_default();
    answer(status, retry.as_deref(), &text)
}

/// Whether a failed post may be tried again: only when nothing can have reached the other side (its name wasn't
/// found, nothing answered, the connection wasn't made in time). A timeout or a broken line after that may come
/// after the message arrived: then it isn't sent again, so nobody gets it twice.
fn again_ok(e: &ureq::Error) -> bool {
    match e {
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => true,
        ureq::Error::Timeout(t) => matches!(t, ureq::Timeout::Resolve | ureq::Timeout::Connect),
        ureq::Error::Io(x) => x.kind() == std::io::ErrorKind::ConnectionRefused,
        _ => false,
    }
}

/// A post that didn't get an answer, in fixed words: `Again` only when `again_ok`; otherwise it stops, and says
/// when it may have arrived.
fn post_trouble(e: &ureq::Error) -> Fail {
    let why = ai::report_trouble(e);
    if again_ok(e) && !why.contains("certificate") {
        return Fail::Again(None, why);
    }
    if matches!(e, ureq::Error::Timeout(_) | ureq::Error::Io(_)) {
        return Fail::Stop(format!("{} It may have arrived, so it isn't sent again.", why.trim_end()));
    }
    Fail::Stop(why)
}

// ---------- Email ----------

/// Email's settings from a channel and its secret; `ca` as for `dest`. The server is the channel's host; port 465
/// means TLS from the start unless `tls` says otherwise; never without TLS.
pub(super) fn mail_of(ch: &Channel, secret: &Secret, ca: &str) -> Result<Mail, String> {
    if ch.kind != ChannelKind::Email {
        return Err("That isn't an Email channel.".into());
    }
    if let Some(m) = secret_missing(ch, secret) {
        return Err(format!("This channel needs {m} again."));
    }
    if let Some(m) = settings_missing(ch) {
        return Err(format!("This channel needs {m}."));
    }
    let server = ch.host.trim().to_lowercase();
    let port = match extra(ch, X_PORT) {
        "" => None,
        p => Some(p.parse::<u16>().ok().filter(|p| *p > 0).ok_or("The mail server's port must be a number.")?),
    };
    let tls = match extra(ch, X_TLS) {
        "tls" => true,
        "starttls" => false,
        "" => port == Some(465),
        _ => return Err("Choose STARTTLS or TLS from the start.".into()),
    };
    let port = port.unwrap_or(if tls { 465 } else { 587 });
    let user = extra(ch, X_USER).to_string();
    let from = extra(ch, X_FROM).to_string();
    let to = list(extra(ch, X_TO));
    Ok(Mail { server, port, tls, user, password: secret.password.clone(), from, to, ca: ca.to_string() })
}

/// The mail itself, as lettre builds it (no server needed). Plain text; the subject on one line.
fn mail_message(mail: &Mail, subject: &str, text: &str) -> Result<lettre::Message, String> {
    use lettre::message::{header::ContentType, Mailbox};
    let from: Mailbox = mail.from.parse().map_err(|_| "The sender's mail address can't be read.".to_string())?;
    let mut b = lettre::Message::builder().from(from).subject(one_line(subject)).header(ContentType::TEXT_PLAIN);
    for t in &mail.to {
        b = b.to(t.parse::<Mailbox>().map_err(|_| "A mail address in To can't be read.".to_string())?);
    }
    b.body(text.to_string()).map_err(|_| "The mail couldn't be put together.".to_string())
}

/// The transport: STARTTLS required (never falls back to plain) or TLS from the start, the name checked against the
/// server's certificate, about 15 seconds per step. Own authorities are added to this computer's list (lettre's way
/// with the platform verifier), where `report_agent` uses them in its place.
fn mailer(mail: &Mail) -> Result<lettre::SmtpTransport, Fail> {
    use lettre::transport::smtp::authentication::Credentials;
    use lettre::transport::smtp::client::{Certificate, Tls, TlsParameters};
    let mut p = TlsParameters::builder(mail.server.clone());
    if !mail.ca.trim().is_empty() {
        let c = Certificate::from_pem(mail.ca.as_bytes()).ok().filter(|_| mail.ca.contains("-----BEGIN CERTIFICATE-----")).ok_or_else(|| Fail::Stop("The certificate authorities in Settings can't be read.".into()))?;
        p = p.add_root_certificate(c);
    }
    let p = p.build_rustls().map_err(|_| Fail::Stop("A safe connection to the mail server couldn't be set up.".into()))?;
    let mut b = lettre::SmtpTransport::builder_dangerous(mail.server.as_str())
        // "dangerous" only because TLS is chosen by hand on the next line: always one of these two.
        .port(mail.port)
        .tls(if mail.tls { Tls::Wrapper(p) } else { Tls::Required(p) })
        .timeout(Some(Duration::from_secs(15)));
    if !mail.user.is_empty() {
        b = b.credentials(Credentials::new(mail.user.clone(), mail.password.clone()));
    }
    Ok(b.build())
}

/// What a mail server's error means, in fixed words (its own text can hold addresses).
// (Unit tests never send: `report_send` hands its message to a fake there, so in a test build this is unused.)
#[cfg_attr(test, allow(dead_code))]
fn mail_trouble(e: &lettre::transport::smtp::Error) -> Fail {
    if e.is_transient() {
        return Fail::Again(None, "The mail server asked to try again later.".into());
    }
    if e.is_permanent() {
        let code = e.status().map(u16::from).unwrap_or(0);
        return Fail::Stop(match code {
            530 | 534 | 535 | 538 => "The mail server refused the login.".into(),
            550 | 551 | 553 => "The mail server refused who it's from or for.".into(),
            552 => "The mail was too big for the mail server.".into(),
            0 => "The mail server refused it.".into(),
            c => format!("The mail server refused it ({c})."),
        });
    }
    if e.is_tls() {
        return Fail::Stop("A safe connection to the mail server couldn't be made: its certificate isn't trusted, or its name doesn't match.".into());
    }
    if e.is_client() {
        // lettre's own refusals: STARTTLS not offered, no login way it knows, a connection not encrypted. Its text is
        // read only to choose the words, never shown.
        let t = e.to_string();
        return Fail::Stop(if t.contains("STARTTLS") || t.contains("not encrypted") {
            "The mail server doesn't offer a safe connection (STARTTLS), so nothing was sent.".into()
        } else if t.contains("authentication") || t.contains("challenge") {
            "The mail server offers no way of logging in that Kubedog knows.".into()
        } else {
            "The mail server's answers weren't understood, so nothing was sent.".into()
        });
    }
    mail_lost(&e.to_string(), e.is_timeout())
}

/// A mail server that couldn't be reached, or that went quiet: tried again only when the connection wasn't made
/// (lettre's "Connection error", read only to choose the words); a timeout or a broken line after that may come
/// after the mail was taken, so it isn't sent again.
fn mail_lost(text: &str, timeout: bool) -> Fail {
    if text.starts_with("Connection error") {
        return Fail::Again(None, "The mail server couldn't be reached.".into());
    }
    if timeout {
        return Fail::Stop("The mail server didn't answer in time. The mail may have gone, so it isn't sent again.".into());
    }
    Fail::Stop("The connection to the mail server broke off. The mail may have gone, so it isn't sent again.".into())
}

/// Sends one mail with `lettre` (SMTP, STARTTLS or TLS from the start, certificates checked, about 15 seconds).
/// Blocking: only in a thread.
#[cfg_attr(test, allow(dead_code))]
pub(super) fn send_mail(mail: &Mail, subject: &str, text: &str) -> Result<(), Fail> {
    use lettre::Transport;
    let msg = mail_message(mail, subject, text).map_err(Fail::Stop)?;
    let t = mailer(mail)?;
    t.send(&msg).map(|_| ()).map_err(|e| mail_trouble(&e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::sync::{Arc, Mutex};

    /// 2026-11-29 10:38 UTC; the problem began at 10:31.
    const NOW: i64 = 1_795_948_680;

    fn msg(event: Event) -> Message {
        let mut m = report::made_up("shop-prod", NOW);
        m.event = event;
        m
    }

    fn chan(kind: ChannelKind, host: &str, extra: &[(&str, &str)]) -> Channel {
        let extra: BTreeMap<String, String> = extra.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Channel { id: "c1".into(), kind, name: "ops".into(), host: host.into(), extra, ..Default::default() }
    }

    fn sec(address: &str, token: &str, password: &str) -> Secret {
        Secret { address: address.into(), token: token.into(), password: password.into() }
    }

    #[test]
    fn the_time_is_ten_thirty_one() {
        assert_eq!(clock(NOW - 420, NOW), "10:31 UTC");
        assert_eq!(clock(NOW - 86_400, NOW), "2026-11-28 10:38 UTC");
        assert_eq!(lasted(34 * 60 + 20), "34 minutes");
        assert_eq!(lasted(60), "1 minute");
        assert_eq!(lasted(3600 + 300), "1 hour 5 minutes");
        assert_eq!(lasted(7200), "2 hours");
        assert_eq!(lasted(5), "less than a minute");
        assert_eq!(lasted(3 * 86_400), "3 days");
    }

    #[test]
    fn the_lines() {
        assert_eq!(
            lines(&msg(Event::Problem)),
            vec![
                "Kubedog · shop-prod · problem",
                "Deployment web in shop: 0/3 pods ready",
                "Likely cause: it runs out of memory",
                "Since 10:31 UTC · seen by Kubedog's own rules · open Kubedog > Ai Agent for more",
            ]
        );
        let mut s = msg(Event::Solved);
        s.kind = "volume claim".into();
        s.name = "data-db-2".into();
        s.since = NOW - 34 * 60;
        assert_eq!(lines(&s), vec!["Kubedog · shop-prod · solved", "Volume claim data-db-2 in shop is fine again, after 34 minutes"]);
        let mut more = msg(Event::More(4));
        more.cap = 10;
        more.ctx_label = "shop-test".into();
        assert_eq!(lines(&more), vec!["Kubedog · shop-test · 4 more problems", "More than 10 messages this hour, so the rest are in Kubedog > Ai Agent"]);
        more.cap = 0;
        assert_eq!(lines(&more)[1], "More messages this hour than this channel takes, so the rest are in Kubedog > Ai Agent");
        assert_eq!(lines(&msg(Event::More(1)))[0], "Kubedog · shop-prod · 1 more problem");
        // No clear cause, another cause, and a node (no namespace).
        let mut n = msg(Event::Problem);
        n.cause = companion::NO_CAUSE.into();
        assert_eq!(lines(&n)[2], "No clear cause yet");
        n.cause = "Service web doesn't exist".into();
        assert_eq!(lines(&n)[2], "Likely cause: service web doesn't exist");
        n.cause = "OOMKilled".into();
        assert_eq!(lines(&n)[2], "Likely cause: OOMKilled");
        n.kind = "node".into();
        n.ns = String::new();
        n.name = "web-1".into();
        n.state = "not ready".into();
        assert_eq!(lines(&n)[1], "Node web-1: not ready");
    }

    #[test]
    fn slack_shape() {
        let v = slack(&msg(Event::Problem));
        assert_eq!(
            v,
            serde_json::json!({
                "text": "Kubedog · shop-prod · problem\nDeployment web in shop: 0/3 pods ready\nLikely cause: it runs out of memory\nSince 10:31 UTC · seen by Kubedog's own rules · open Kubedog &gt; Ai Agent for more",
                "blocks": [{"type": "section", "text": {"type": "mrkdwn", "text": "*Kubedog · shop-prod · problem*\nDeployment *web* in *shop*: 0/3 pods ready\nLikely cause: it runs out of memory\nSince 10:31 UTC · seen by Kubedog's own rules · open Kubedog &gt; Ai Agent for more"}}]
            })
        );
        // A name can't bring in a mention or a link.
        let mut m = msg(Event::Problem);
        m.state = "<!channel> & <https://example.com|x>".into();
        let t = slack(&m).to_string();
        assert!(!t.contains("<!channel>") && !t.contains("<https") && t.contains("&lt;!channel&gt; &amp; &lt;https://example.com|x&gt;"));
    }

    #[test]
    fn mattermost_shape() {
        assert_eq!(
            mattermost(&msg(Event::Problem)),
            serde_json::json!({"text": "**Kubedog · shop-prod · problem**\nDeployment **web** in **shop**: 0/3 pods ready\nLikely cause: it runs out of memory\nSince 10:31 UTC · seen by Kubedog's own rules · open Kubedog \\> Ai Agent for more"})
        );
        let mut m = msg(Event::Problem);
        m.state = "*bold* _x_ @channel [a](b)".into();
        let t = mattermost(&m)["text"].as_str().unwrap().to_string();
        assert!(t.contains("\\*bold\\* \\_x\\_ @\u{200B}channel \\[a\\](b)"), "{t}");
    }

    #[test]
    fn webhook_shape() {
        let v = webhook(&msg(Event::Problem));
        assert_eq!(
            v,
            serde_json::json!({
                "source": "kubedog", "event": "problem", "cluster": "shop-prod", "kind": "deployment", "namespace": "shop", "name": "web",
                "state": "0/3 pods ready", "cause": "It runs out of memory", "since": NOW - 420, "now": NOW, "more": 0,
                "text": lines(&msg(Event::Problem)).join("\n"),
            })
        );
        assert_eq!(webhook(&msg(Event::More(3)))["more"], 3);
        assert_eq!(webhook(&msg(Event::Solved))["event"], "solved");
    }

    #[test]
    fn teams_shape() {
        let v = teams(&msg(Event::Problem));
        assert_eq!(v["type"], "message");
        let a = &v["attachments"];
        assert_eq!(a.as_array().unwrap().len(), 1);
        assert_eq!(a[0]["contentType"], "application/vnd.microsoft.card.adaptive");
        let c = &a[0]["content"];
        assert_eq!((c["type"].as_str(), c["version"].as_str()), (Some("AdaptiveCard"), Some("1.2")));
        assert_eq!(c["body"][0], serde_json::json!({"type": "TextBlock", "text": "Kubedog · shop-prod · problem", "weight": "bolder", "size": "medium", "wrap": true}));
        assert_eq!(c["body"][1], serde_json::json!({"type": "TextBlock", "text": "Deployment web in shop: 0/3 pods ready", "wrap": true}));
        assert_eq!(c["body"][3]["isSubtle"], true);
        assert_eq!(c["body"].as_array().unwrap().len(), 4);
        assert_eq!(teams(&msg(Event::Solved))["attachments"][0]["content"]["body"].as_array().unwrap().len(), 2);
    }

    #[test]
    fn telegram_shape() {
        let text = lines(&msg(Event::Problem)).join("\n");
        assert_eq!(telegram(&msg(Event::Problem), "-1001234567890"), serde_json::json!({"chat_id": -1001234567890i64, "text": text, "link_preview_options": {"is_disabled": true}}));
        assert_eq!(telegram(&msg(Event::Problem), "@shop_alerts")["chat_id"], "@shop_alerts");
        // Plain text: no parse_mode, so `*` and `<b>` stay as they are.
        assert!(telegram(&msg(Event::Problem), "1").get("parse_mode").is_none());
    }

    #[test]
    fn discord_shape() {
        assert_eq!(
            discord(&msg(Event::Problem)),
            serde_json::json!({
                "content": "**Kubedog · shop-prod · problem**\nDeployment **web** in **shop**: 0/3 pods ready\nLikely cause: it runs out of memory\nSince 10:31 UTC · seen by Kubedog's own rules · open Kubedog \\> Ai Agent for more",
                "allowed_mentions": {"parse": []}
            })
        );
        let mut m = msg(Event::Problem);
        m.state = "x".repeat(5000);
        assert!(discord(&m)["content"].as_str().unwrap().chars().count() <= 2000);
    }

    #[test]
    fn signal_shape() {
        let r = vec!["+15555550101".to_string()];
        assert_eq!(
            signal(&msg(Event::Problem), "+15555550100", &r),
            serde_json::json!({"message": lines(&msg(Event::Problem)).join("\n"), "number": "+15555550100", "recipients": ["+15555550101"], "text_mode": "normal"})
        );
        // Numbers, user names and groups go in requests of their own; one group per request.
        let c = chan(ChannelKind::Signal, "127.0.0.1", &[(X_NUMBER, "+15555550100"), (X_RECIPIENTS, "+15555550101, group.YQ==, +15555550102, ops.01, group.Yg==")]);
        let b = bodies(&c, &msg(Event::Problem));
        let rs: Vec<Value> = b.iter().map(|x| x["recipients"].clone()).collect();
        assert_eq!(rs, vec![serde_json::json!(["+15555550101", "+15555550102"]), serde_json::json!(["ops.01"]), serde_json::json!(["group.YQ=="]), serde_json::json!(["group.Yg=="])]);
    }

    #[test]
    fn whatsapp_shape() {
        let p = whatsapp_params(&msg(Event::Problem));
        assert_eq!(p, vec!["shop-prod", "problem", "Deployment web in shop: 0/3 pods ready", "Likely cause: it runs out of memory · since 10:31 UTC"]);
        assert_eq!(
            whatsapp(&msg(Event::Problem), "kubedog_report", "en_US", "+15555550103"),
            serde_json::json!({
                "messaging_product": "whatsapp", "recipient_type": "individual", "to": "+15555550103", "type": "template",
                "template": {"name": "kubedog_report", "language": {"code": "en_US"}, "components": [{"type": "body", "parameters": [
                    {"type": "text", "text": "shop-prod"}, {"type": "text", "text": "problem"},
                    {"type": "text", "text": "Deployment web in shop: 0/3 pods ready"},
                    {"type": "text", "text": "Likely cause: it runs out of memory · since 10:31 UTC"},
                ]}]},
            })
        );
        // Four values for every event, none empty, none with a new line, a tab or a run of spaces.
        let mut odd = msg(Event::Problem);
        odd.state = "a\nb\tc      d".into();
        odd.ctx_label = String::new();
        for m in [msg(Event::Solved), msg(Event::More(2)), odd] {
            let p = whatsapp_params(&m);
            assert_eq!(p.len(), 4);
            assert!(p.iter().all(|v| !v.is_empty() && !v.contains(['\n', '\t', '\r']) && !v.contains("  ")), "{p:?}");
        }
        assert_eq!(whatsapp_params(&msg(Event::More(2)))[1], "2 more problems");
        // The template's text starts and ends with fixed words, and has the four places.
        assert!(WHATSAPP_TEMPLATE.starts_with("Kubedog") && WHATSAPP_TEMPLATE.ends_with('.') && (1..=4).all(|i| WHATSAPP_TEMPLATE.contains(&format!("{{{{{i}}}}}"))));
        // One body per number.
        let c = chan(ChannelKind::WhatsApp, "", &[(X_TO, "+15555550103,+15555550104"), (X_TEMPLATE, "kubedog_report"), (X_LANG, "en_US")]);
        let b = bodies(&c, &msg(Event::Problem));
        assert_eq!(b.iter().map(|x| x["to"].as_str().unwrap()).collect::<Vec<_>>(), vec!["+15555550103", "+15555550104"]);
    }

    #[test]
    fn email_shape() {
        let (s, t) = email(&msg(Event::Problem));
        assert_eq!(s, "Kubedog · shop-prod · problem: Deployment web in shop: 0/3 pods ready");
        assert_eq!(t, format!("{}\n", lines(&msg(Event::Problem)).join("\n")));
        let mut m = msg(Event::Problem);
        m.state = "a\r\nBcc: x@example.com".into();
        assert!(!email(&m).0.contains(['\r', '\n']));
        assert_eq!(email(&msg(Event::More(4))).0, "Kubedog · shop-prod · 4 more problems");
    }

    #[test]
    fn every_kind_has_its_bodies() {
        let m = msg(Event::Problem);
        for k in ChannelKind::ALL {
            let c = chan(k, "", &[(X_CHAT, "1"), (X_NUMBER, "+15555550100"), (X_RECIPIENTS, "+15555550101"), (X_TO, "+15555550103"), (X_TEMPLATE, "t"), (X_LANG, "en_US")]);
            assert_eq!(bodies(&c, &m).len(), if k == ChannelKind::Email { 0 } else { 1 }, "{k:?}");
        }
    }

    /// Something that must never be seen in an error.
    const SECRET: &str = "zz-secret-marker-41";

    #[test]
    fn where_it_goes() {
        let slack_url = format!("https://hooks.slack.com/services/T0/B0/{SECRET}");
        let d = dest(&chan(ChannelKind::Slack, "hooks.slack.com", &[]), &sec(&slack_url, "", ""), "").unwrap();
        assert_eq!((d.url.as_str(), d.cloud, d.headers.len()), (slack_url.as_str(), true, 0));
        assert_eq!(format!("{d:?}"), "Dest(..)");
        let d = dest(&chan(ChannelKind::Mattermost, "chat.example.com", &[]), &sec("https://chat.example.com/hooks/k", "", ""), "PEM").unwrap();
        assert!(!d.cloud && d.ca == "PEM");
        let d = dest(&chan(ChannelKind::Discord, "discord.com", &[]), &sec("https://discord.com/api/webhooks/1/x", "", ""), "").unwrap();
        assert_eq!(d.url, "https://discord.com/api/webhooks/1/x?wait=true");
        assert!(d.headers[0].0 == "User-Agent" && d.headers[0].1.starts_with("DiscordBot (https://"));
        let d = dest(&chan(ChannelKind::Signal, "127.0.0.1", &[(X_NUMBER, "+15555550100"), (X_RECIPIENTS, "+15555550101")]), &sec("http://127.0.0.1:8080/", "", ""), "").unwrap();
        assert_eq!((d.url.as_str(), d.cloud), ("http://127.0.0.1:8080/v2/send", false));
        // Signal's bridge has more time: it can start Java for every request.
        assert_eq!(d.secs, 60);
        let d = dest(&chan(ChannelKind::Telegram, TELEGRAM_HOST, &[(X_CHAT, "-100")]), &sec("", "123:AbC-d_e", ""), "").unwrap();
        assert_eq!((d.url.as_str(), d.cloud, d.secs), ("https://api.telegram.org/bot123:AbC-d_e/sendMessage", true, 15));
        // A token kept for another host (or none) isn't used.
        assert!(dest(&chan(ChannelKind::Telegram, "", &[(X_CHAT, "-100")]), &sec("", "123:AbC-d_e", ""), "").is_err());
        assert!(dest(&chan(ChannelKind::Slack, "", &[]), &sec(&slack_url, "", ""), "").is_err());
        // The road is the host's.
        let d = dest(&chan(ChannelKind::Webhook, "discord.com", &[]), &sec("https://discord.com/api/webhooks/1/x", "", ""), "").unwrap();
        assert!(d.cloud);
        let w = chan(ChannelKind::WhatsApp, WHATSAPP_HOST, &[(X_PHONE_ID, "1055"), (X_TEMPLATE, "kubedog_report"), (X_LANG, "en_US"), (X_TO, "+15555550103")]);
        let d = dest(&w, &sec("", "EAAtok", ""), "").unwrap();
        assert_eq!(d.url, "https://graph.facebook.com/v27.0/1055/messages");
        assert_eq!(d.headers, vec![("Authorization".to_string(), "Bearer EAAtok".to_string())]);
        let d = dest(&chan(ChannelKind::Webhook, "hooks.example.com", &[(X_HEADER, "X-Token")]), &sec("https://hooks.example.com/in", "tok", ""), "").unwrap();
        assert_eq!(d.headers, vec![("X-Token".to_string(), "tok".to_string())]);
        assert!(dest(&chan(ChannelKind::Teams, "x.api.powerplatform.com", &[]), &sec("https://x.api.powerplatform.com/p?sig=1", "", ""), "").unwrap().headers.is_empty());
    }

    #[test]
    fn where_it_goes_never_says_the_secret() {
        let s = format!("https://hooks.slack.com/services/{SECRET}");
        let bad: Vec<(Channel, Secret)> = vec![
            (chan(ChannelKind::Slack, "hooks.slack.com", &[]), sec("", "", "")),
            (chan(ChannelKind::Slack, "other.example.com", &[]), sec(&s, "", "")),
            (chan(ChannelKind::Slack, "hooks.slack.com", &[]), sec(&format!("https://u:{SECRET}@hooks.slack.com/x"), "", "")),
            (chan(ChannelKind::Slack, "hooks.slack.com", &[]), sec(&format!("ftp://{SECRET}"), "", "")),
            (chan(ChannelKind::Slack, "hooks.slack.com", &[]), sec(&format!("not an address {SECRET}"), "", "")),
            (chan(ChannelKind::Telegram, TELEGRAM_HOST, &[(X_CHAT, "1")]), sec("", &format!("123:{SECRET}/../x"), "")),
            (chan(ChannelKind::Telegram, TELEGRAM_HOST, &[]), sec("", "123:abc", "")),
            (chan(ChannelKind::Webhook, "hooks.example.com", &[(X_HEADER, "X-Token")]), sec("https://hooks.example.com/in", &format!("{SECRET}\r\nX: y"), "")),
            (chan(ChannelKind::Webhook, "hooks.example.com", &[(X_HEADER, "X-Token")]), sec("https://hooks.example.com/in", "", "")),
            (chan(ChannelKind::WhatsApp, WHATSAPP_HOST, &[(X_PHONE_ID, "1/2"), (X_TEMPLATE, "t"), (X_LANG, "en"), (X_TO, "+1")]), sec("", SECRET, "")),
            (chan(ChannelKind::WhatsApp, WHATSAPP_HOST, &[(X_PHONE_ID, "12"), (X_TEMPLATE, "t"), (X_LANG, "en")]), sec("", SECRET, "")),
            (chan(ChannelKind::Signal, "127.0.0.1", &[(X_NUMBER, "+1")]), sec("http://127.0.0.1:8080", "", "")),
            (chan(ChannelKind::Email, "mail.example.com", &[]), sec(&s, SECRET, SECRET)),
        ];
        for (c, x) in bad {
            let e = dest(&c, &x, "").expect_err(&format!("{:?}", c.kind));
            assert!(!e.contains(SECRET) && !e.contains("hooks.slack.com") && !e.contains("://"), "{e}");
        }
    }

    // ---------- a tiny HTTP server on 127.0.0.1, only for these tests ----------

    /// Answers each connection with `answer` (status line, headers, body) and keeps what came in.
    fn server(answer: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(vec![]));
        let s = seen.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { break };
                c.set_read_timeout(Some(Duration::from_secs(5))).ok();
                let mut buf = vec![];
                let mut one = [0u8; 4096];
                // The head, then as many bytes as Content-Length says.
                let mut want = None;
                loop {
                    let n = c.read(&mut one).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&one[..n]);
                    if want.is_none() {
                        if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&buf[..end]).to_lowercase();
                            let len = head.lines().find_map(|l| l.strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                            want = Some(end + 4 + len);
                        }
                    }
                    if want.map(|w| buf.len() >= w).unwrap_or(false) {
                        break;
                    }
                }
                s.lock().unwrap().push(String::from_utf8_lossy(&buf).to_string());
                let _ = c.write_all(answer.as_bytes());
                let _ = c.flush();
            }
        });
        (addr, seen)
    }

    fn to(addr: &str, path: &str) -> Dest {
        Dest { url: format!("{addr}{path}"), cloud: false, headers: vec![], ca: String::new(), secs: 15 }
    }

    fn no_secret(r: &Result<(), Fail>) {
        let t = format!("{r:?}");
        assert!(!t.contains(SECRET) && !t.contains("127.0.0.1") && !t.contains("ratelimit-body"), "{t}");
    }

    #[test]
    fn posts_and_200_is_sent() {
        let (a, seen) = server("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
        let mut d = to(&a, &format!("/hooks/{SECRET}"));
        d.headers = vec![("User-Agent".into(), "DiscordBot (https://example.com, 1)".into()), ("X-Token".into(), "tok-1".into())];
        let body = slack(&msg(Event::Problem));
        assert_eq!(post(&d, &body), Ok(()));
        let got = seen.lock().unwrap().clone();
        assert_eq!(got.len(), 1);
        let low = got[0].to_lowercase();
        assert!(got[0].starts_with(&format!("POST /hooks/{SECRET} HTTP/1.1")));
        assert!(low.contains("content-type: application/json") && low.contains("x-token: tok-1"));
        // The User-Agent of the request takes the place of the agent's own ("Kubedog").
        assert!(low.contains("user-agent: discordbot (https://example.com, 1)") && !low.contains("user-agent: kubedog"), "{low}");
        let sent: Value = serde_json::from_str(&got[0][got[0].find("\r\n\r\n").unwrap() + 4..]).unwrap();
        assert_eq!(sent, body);
    }

    #[test]
    fn no_content_is_sent_too() {
        let (a, _) = server("HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n");
        assert_eq!(post(&to(&a, "/x"), &discord(&msg(Event::Problem))), Ok(()));
        let (a, _) = server("HTTP/1.1 201 Created\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]");
        assert_eq!(post(&to(&a, "/v2/send"), &serde_json::json!({})), Ok(()));
    }

    #[test]
    fn a_redirect_stops_and_isnt_followed() {
        let (a, seen) = server("HTTP/1.1 302 Found\r\nLocation: /elsewhere\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        let r = post(&to(&a, &format!("/{SECRET}")), &serde_json::json!({}));
        assert!(matches!(r, Err(Fail::Stop(_))), "{r:?}");
        no_secret(&r);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(seen.lock().unwrap().len(), 1);
    }

    #[test]
    fn too_many_waits_as_asked() {
        let (a, _) = server("HTTP/1.1 429 Too Many Requests\r\nRetry-After: 30\r\nContent-Length: 15\r\nConnection: close\r\n\r\nratelimit-body.");
        let r = post(&to(&a, &format!("/{SECRET}")), &serde_json::json!({}));
        assert!(matches!(r, Err(Fail::Again(Some(30), _))), "{r:?}");
        no_secret(&r);
        // Discord's and Telegram's way: in the body.
        let (a, _) = server("HTTP/1.1 429 Too Many Requests\r\nContent-Type: application/json\r\nContent-Length: 50\r\nConnection: close\r\n\r\n{\"message\": \"limited\", \"retry_after\": 4.2, \"g\": 0}");
        assert!(matches!(post(&to(&a, "/x"), &serde_json::json!({})), Err(Fail::Again(Some(5), _))));
    }

    #[test]
    fn trouble_there_is_tried_again() {
        let (a, _) = server("HTTP/1.1 500 Internal Server Error\r\nContent-Length: 15\r\nConnection: close\r\n\r\nratelimit-body.");
        let r = post(&to(&a, &format!("/{SECRET}")), &serde_json::json!({}));
        assert!(matches!(r, Err(Fail::Again(None, _))), "{r:?}");
        no_secret(&r);
        let (a, _) = server("HTTP/1.1 404 Not Found\r\nContent-Length: 15\r\nConnection: close\r\n\r\nratelimit-body.");
        let r = post(&to(&a, &format!("/{SECRET}")), &serde_json::json!({}));
        assert!(matches!(r, Err(Fail::Stop(_))), "{r:?}");
        no_secret(&r);
    }

    #[test]
    fn sent_then_no_answer_isnt_sent_again() {
        // It reads the whole request, then hangs up without an answer: the message may have arrived.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let a = format!("http://{}", l.local_addr().unwrap());
        let n = Arc::new(Mutex::new(0));
        let k = n.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { break };
                *k.lock().unwrap() += 1;
                let mut one = [0u8; 4096];
                let _ = c.read(&mut one);
                drop(c);
            }
        });
        let r = post(&to(&a, &format!("/{SECRET}")), &serde_json::json!({}));
        assert!(matches!(&r, Err(Fail::Stop(w)) if w.contains("isn't sent again")), "{r:?}");
        no_secret(&r);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(*n.lock().unwrap(), 1);
        // Only what can't have reached the other side is tried again.
        assert!(again_ok(&ureq::Error::HostNotFound) && again_ok(&ureq::Error::ConnectionFailed));
        assert!(again_ok(&ureq::Error::Timeout(ureq::Timeout::Connect)) && again_ok(&ureq::Error::Timeout(ureq::Timeout::Resolve)));
        assert!(!again_ok(&ureq::Error::Timeout(ureq::Timeout::Global)) && !again_ok(&ureq::Error::Timeout(ureq::Timeout::RecvResponse)));
        assert!(again_ok(&ureq::Error::Io(std::io::Error::from(std::io::ErrorKind::ConnectionRefused))));
        assert!(!again_ok(&ureq::Error::Io(std::io::Error::from(std::io::ErrorKind::ConnectionReset))));
        assert!(matches!(post_trouble(&ureq::Error::Timeout(ureq::Timeout::Global)), Fail::Stop(w) if w.starts_with("It didn't answer in time. It may have arrived")));
        // Mail: only a connection that wasn't made is tried again.
        assert!(matches!(mail_lost("Connection error: refused", false), Fail::Again(None, _)));
        assert!(matches!(mail_lost("Connection error: timed out", true), Fail::Again(None, _)));
        assert!(matches!(mail_lost("network error: timed out", true), Fail::Stop(_)));
        assert!(matches!(mail_lost("network error: reset", false), Fail::Stop(_)));
    }

    #[test]
    fn a_scheme_in_capitals_is_the_same() {
        assert_eq!(low_scheme("HTTPS://hooks.slack.com/services/T0/B0/X1"), "https://hooks.slack.com/services/T0/B0/X1");
        assert_eq!(low_scheme("Http://127.0.0.1:8080/v2"), "http://127.0.0.1:8080/v2");
        assert_eq!(low_scheme("no scheme"), "no scheme");
        // Kept as typed at Save ("HTTP://127.0.0.1:port"): read the same way when it's sent, and it goes.
        let (a, seen) = server("HTTP/1.1 201 Created\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]");
        let typed = a.replacen("http://", "HTTP://", 1);
        let ch = chan(ChannelKind::Signal, "127.0.0.1", &[(X_NUMBER, "+15550100"), (X_RECIPIENTS, "+15550101")]);
        let d = dest(&ch, &sec(&typed, "", ""), "").unwrap();
        assert!(d.url.starts_with("http://127.0.0.1"));
        assert_eq!(post(&d, &serde_json::json!({})), Ok(()));
        assert_eq!(seen.lock().unwrap().len(), 1);
        // And the check of the agent itself takes either.
        assert!(ai::report_agent(&typed, false, "", 15).is_ok());
        assert!(ai::report_agent("HTTPS://chat.example.com/hooks/x", false, "", 15).is_ok());
        assert!(ai::report_agent("HTTP://192.0.2.10/x", false, "", 15).is_err());
    }

    #[test]
    fn mail_addresses_as_a_mail_takes_them() {
        assert!(mail_one_ok("kubedog@example.com") && mail_one_ok("Kubedog <alerts@example.com>"));
        assert!(!mail_one_ok("ops@") && !mail_one_ok("a@example.com, b@example.com") && !mail_one_ok(""));
        assert!(mail_list_ok("a@example.com, b@example.com") && mail_list_ok("a@example.com;b@example.com\nc@example.com"));
        assert!(!mail_list_ok("a@b c@d") && !mail_list_ok("") && !mail_list_ok("ops@example.com, ops@"));
    }

    #[test]
    fn nobody_there_and_bad_addresses() {
        // A port nobody listens on (taken, then let go).
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let r = post(&to(&format!("http://127.0.0.1:{port}"), &format!("/{SECRET}")), &serde_json::json!({}));
        assert!(matches!(r, Err(Fail::Again(None, _))), "{r:?}");
        no_secret(&r);
        // Plain http anywhere but 127.0.0.1 is refused before anything goes out.
        let r = post(&Dest { url: format!("http://192.0.2.10/{SECRET}"), cloud: false, headers: vec![], ca: String::new(), secs: 15 }, &serde_json::json!({}));
        assert!(matches!(r, Err(Fail::Stop(_))), "{r:?}");
        assert!(!format!("{r:?}").contains(SECRET));
    }

    #[test]
    fn answers() {
        assert_eq!(answer(200, None, "ok"), Ok(()));
        assert_eq!(answer(202, None, ""), Ok(()));
        assert!(matches!(answer(301, None, ""), Err(Fail::Stop(_))));
        assert!(matches!(answer(429, Some(" 7 "), ""), Err(Fail::Again(Some(7), _))));
        assert!(matches!(answer(429, Some("Wed, 21 Oct 2026 07:28:00 GMT"), ""), Err(Fail::Again(None, _))));
        assert!(matches!(answer(429, None, r#"{"ok":false,"error_code":429,"parameters":{"retry_after":7}}"#), Err(Fail::Again(Some(7), _))));
        assert!(matches!(answer(429, Some("999999"), ""), Err(Fail::Again(Some(86_400), _))));
        // Signal's limit needs a person (a captcha): stop.
        assert!(matches!(answer(429, None, r#"{"error":"x","challenge_tokens":["t"]}"#), Err(Fail::Stop(_))));
        assert!(matches!(answer(503, Some("10"), ""), Err(Fail::Again(Some(10), _))));
        // WhatsApp: its code decides.
        assert!(matches!(answer(400, None, r#"{"error":{"code":131056}}"#), Err(Fail::Again(None, _))));
        assert!(matches!(answer(400, None, r#"{"error":{"code":190}}"#), Err(Fail::Stop(_))));
        assert!(matches!(answer(400, None, r#"{"error":{"code":132000}}"#), Err(Fail::Stop(_))));
        assert!(matches!(answer(403, None, "action_prohibited"), Err(Fail::Stop(_))));
        // Never the body.
        let r = answer(400, None, "invalid_payload secret-thing");
        assert!(!format!("{r:?}").contains("secret-thing"));
    }

    /// Whether a failed post may be tried again: only when nothing can have reached the other side (its name wasn't
/// found, nothing answered, the connection wasn't made in time). A timeout or a broken line after that may come
/// after the message arrived: then it isn't sent again, so nobody gets it twice.
fn again_ok(e: &ureq::Error) -> bool {
    match e {
        ureq::Error::HostNotFound | ureq::Error::ConnectionFailed => true,
        ureq::Error::Timeout(t) => matches!(t, ureq::Timeout::Resolve | ureq::Timeout::Connect),
        ureq::Error::Io(x) => x.kind() == std::io::ErrorKind::ConnectionRefused,
        _ => false,
    }
}

/// A post that didn't get an answer, in fixed words: `Again` only when `again_ok`; otherwise it stops, and says
/// when it may have arrived.
fn post_trouble(e: &ureq::Error) -> Fail {
    let why = ai::report_trouble(e);
    if again_ok(e) && !why.contains("certificate") {
        return Fail::Again(None, why);
    }
    if matches!(e, ureq::Error::Timeout(_) | ureq::Error::Io(_)) {
        return Fail::Stop(format!("{} It may have arrived, so it isn't sent again.", why.trim_end()));
    }
    Fail::Stop(why)
}

// ---------- Email ----------

    fn mail_chan() -> Channel {
        chan(ChannelKind::Email, "Mail.Example.com", &[(X_PORT, "465"), (X_FROM, "Kubedog <alerts@example.com>"), (X_TO, "ops@example.com, oncall@example.com"), (X_USER, "alerts@example.com")])
    }

    #[test]
    fn mail_settings() {
        let m = mail_of(&mail_chan(), &sec("", "", "pw"), "PEM").unwrap();
        assert_eq!((m.server.as_str(), m.port, m.tls, m.user.as_str(), m.password.as_str()), ("mail.example.com", 465, true, "alerts@example.com", "pw"));
        assert_eq!(m.to, vec!["ops@example.com", "oncall@example.com"]);
        assert_eq!(m.ca, "PEM");
        assert_eq!(format!("{m:?}"), "Mail(..)");
        // STARTTLS on 587 by default; never without TLS.
        let mut c = mail_chan();
        c.extra.remove(X_PORT);
        let m = mail_of(&c, &sec("", "", "pw"), "").unwrap();
        assert_eq!((m.port, m.tls), (587, false));
        c.extra.insert(X_TLS.into(), "none".into());
        assert!(mail_of(&c, &sec("", "", "pw"), "").is_err());
        // What's missing is said, without the password or an address.
        let e = mail_of(&mail_chan(), &sec("", "", ""), "").unwrap_err();
        assert!(e.contains("password"));
        let mut c = mail_chan();
        c.extra.insert(X_TO.into(), "ops@example.com, not a mail".into());
        let e = mail_of(&c, &sec("", "", SECRET), "").unwrap_err();
        assert!(!e.contains(SECRET) && !e.contains("not a mail"));
        let mut c = mail_chan();
        c.host = "mail.example.com/x".into();
        assert!(mail_of(&c, &sec("", "", "pw"), "").is_err());
        // No login at all is fine (a relay on your own network).
        let mut c = mail_chan();
        c.extra.remove(X_USER);
        assert!(mail_of(&c, &Secret::default(), "").is_ok());
    }

    #[test]
    fn the_mail_itself() {
        let m = mail_of(&mail_chan(), &sec("", "", "pw"), "").unwrap();
        let (s, t) = email(&msg(Event::Problem));
        let built = String::from_utf8(mail_message(&m, &s, &t).unwrap().formatted()).unwrap();
        assert!(built.contains("From: Kubedog <alerts@example.com>"));
        assert!(built.contains("To: ops@example.com, oncall@example.com"));
        assert!(built.contains("Content-Type: text/plain; charset=utf-8"));
        // The subject has "·", so it's encoded; the body holds the lines.
        assert!(built.contains("Subject: Kubedog =?utf-8?b?wrc=?= shop-prod"), "{built}");
        assert!(!built.contains("pw"));
        // A line break in a subject can't start a header of its own.
        let built = String::from_utf8(mail_message(&m, "a\r\nBcc: x@example.com", "b").unwrap().formatted()).unwrap();
        assert!(!built.contains("\r\nBcc:"));
    }

    #[test]
    fn a_mailer_without_a_server() {
        // Building one connects to nothing; an unreadable own authority is refused with fixed words.
        let mut m = mail_of(&mail_chan(), &sec("", "", "pw"), "").unwrap();
        assert!(mailer(&m).is_ok());
        m.ca = "not a certificate".into();
        assert_eq!(mailer(&m).err(), Some(Fail::Stop("The certificate authorities in Settings can't be read.".into())));
    }
}
