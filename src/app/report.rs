//! Reporting: turns a case of the Ai-health-agent into a short message and is the only thing that sends one
//! (`report_send`). What a channel is, when a case is reported, and the keychain entries of channels.
//! No drawing here.

use super::*;
use std::collections::{BTreeMap, VecDeque};

/// Seconds after a case opened when it's reported even without a named cause ("no clear cause yet").
pub(super) const DEADLINE: i64 = 60;

/// Keys of `Channel::extra`. None of them is a secret; the personal ones (`PERSONAL`) stay out of the settings file.
/// Email: the port of the mail server ("587").
pub(super) const X_PORT: &str = "port";
/// Email: "starttls" or "tls" (TLS from the start). Never without TLS.
pub(super) const X_TLS: &str = "tls";
/// Email: the sender's mail address.
pub(super) const X_FROM: &str = "from";
/// Email: who gets it, mail addresses separated by commas. WhatsApp: phone numbers separated by commas.
pub(super) const X_TO: &str = "to";
/// Email: the login name at the mail server (often a mail address). Its password is in the keychain.
pub(super) const X_USER: &str = "user";
/// Signal: the number registered to the bridge, that sends.
pub(super) const X_NUMBER: &str = "number";
/// Signal: who gets it, phone numbers (or group ids) separated by commas.
pub(super) const X_RECIPIENTS: &str = "recipients";
/// Telegram: the chat's id.
pub(super) const X_CHAT: &str = "chat";
/// WhatsApp: Meta's id of the sending phone number (not a phone number).
pub(super) const X_PHONE_ID: &str = "phone_id";
/// WhatsApp: the approved template's name, and its language ("en_US").
pub(super) const X_TEMPLATE: &str = "template";
pub(super) const X_LANG: &str = "lang";
/// Webhook: the name of a header that carries a token (the token itself is in the keychain), e.g. "Authorization".
pub(super) const X_HEADER: &str = "header";
/// Mattermost, Webhook, Signal's bridge, Email: "yes" when the server's certificate is also checked against the shared
/// certificate authorities of Settings (as Grafana's "Also trust the shared certificate authorities"). Off unless ticked.
pub(super) const X_SHARED_CA: &str = "shared_ca";
/// What is about people, not settings: left out of the settings file.
pub(super) const PERSONAL: [&str; 6] = [X_FROM, X_TO, X_USER, X_NUMBER, X_RECIPIENTS, X_CHAT];
/// What is a setting, not about people: the only keys that travel in the settings file (backup.rs).
pub(super) const NOT_PERSONAL: [&str; 7] = [X_PORT, X_TLS, X_PHONE_ID, X_TEMPLATE, X_LANG, X_HEADER, X_SHARED_CA];

/// The fixed hosts of the kinds that take a token, not an address: their secret is kept for this host.
pub(super) const TELEGRAM_HOST: &str = "api.telegram.org";
pub(super) const WHATSAPP_HOST: &str = "graph.facebook.com";

/// The longest name for reports.
pub(super) const NAME_MAX: usize = 32;

/// The kinds of channels, in the order they are offered.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub(super) enum ChannelKind {
    #[default]
    Slack,
    Mattermost,
    Webhook,
    Email,
    Teams,
    Telegram,
    Discord,
    Signal,
    WhatsApp,
}

impl ChannelKind {
    pub(super) const ALL: [ChannelKind; 9] = [ChannelKind::Slack, ChannelKind::Mattermost, ChannelKind::Webhook, ChannelKind::Email, ChannelKind::Teams, ChannelKind::Telegram, ChannelKind::Discord, ChannelKind::Signal, ChannelKind::WhatsApp];

    /// The word kept in prefs.json; never changes.
    pub(super) fn id(self) -> &'static str {
        match self {
            ChannelKind::Slack => "slack",
            ChannelKind::Mattermost => "mattermost",
            ChannelKind::Webhook => "webhook",
            ChannelKind::Email => "email",
            ChannelKind::Teams => "teams",
            ChannelKind::Telegram => "telegram",
            ChannelKind::Discord => "discord",
            ChannelKind::Signal => "signal",
            ChannelKind::WhatsApp => "whatsapp",
        }
    }

    pub(super) fn from_id(id: &str) -> Option<ChannelKind> {
        ChannelKind::ALL.into_iter().find(|k| k.id() == id)
    }

    /// Its name on screen.
    pub(super) fn label(self) -> &'static str {
        match self {
            ChannelKind::Slack => "Slack",
            ChannelKind::Mattermost => "Mattermost",
            ChannelKind::Webhook => "Webhook",
            ChannelKind::Email => "Email",
            ChannelKind::Teams => "Microsoft Teams",
            ChannelKind::Telegram => "Telegram",
            ChannelKind::Discord => "Discord",
            ChannelKind::Signal => "Signal",
            ChannelKind::WhatsApp => "WhatsApp",
        }
    }
}

/// A place reports go to, as kept in prefs.json. Holds no secret: the address (when it has a secret in it), tokens
/// and passwords are in the keychain under `secret_name(id, host)`.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Channel {
    /// Made when the channel is made; names its keychain entry.
    pub(super) id: String,
    pub(super) kind: ChannelKind,
    /// The name the person gives it ("#ops-alerts").
    pub(super) name: String,
    /// The host it goes to, to show and to bind its secret to ("hooks.slack.com", "mail.example.com").
    pub(super) host: String,
    pub(super) on: bool,
    /// Contexts it reports on; empty: every watched cluster.
    pub(super) ctxs: Vec<String>,
    /// What to tell: broken (Danger), not quite right (Warning), solved.
    pub(super) broken: bool,
    pub(super) minor: bool,
    /// Of the not quite right ones only those about availability (`availability`): the preset "Critical and
    /// availability" (`Preset`). False for channels from before the presets: they send what they did.
    pub(super) avail: bool,
    pub(super) solved: bool,
    /// Namespaces it reports on, as words with `*` and `!` in front to leave out (`in_scope`); empty: all.
    pub(super) ns: Vec<String>,
    /// The same for the names of what's broken.
    pub(super) names: Vec<String>,
    /// At most this many messages an hour.
    pub(super) cap: u32,
    /// Not secret: see the `X_*` keys.
    pub(super) extra: BTreeMap<String, String>,
}

impl Default for Channel {
    fn default() -> Self {
        Channel { id: String::new(), kind: ChannelKind::Slack, name: String::new(), host: String::new(), on: true, ctxs: vec![], broken: true, minor: false, avail: false, solved: true, ns: vec![], names: vec![], cap: 10, extra: BTreeMap::new() }
    }
}

impl Channel {
    pub(super) fn json(&self) -> Value {
        serde_json::json!({"id": self.id, "kind": self.kind.id(), "name": self.name, "host": self.host, "on": self.on, "ctxs": self.ctxs, "broken": self.broken, "minor": self.minor, "avail": self.avail, "solved": self.solved, "ns": self.ns, "names": self.names, "cap": self.cap, "extra": self.extra})
    }

    /// None for what isn't a channel (no id, a kind this Kubedog doesn't know).
    pub(super) fn from_json(v: &Value) -> Option<Channel> {
        let d = Channel::default();
        let id = v["id"].as_str().filter(|s| !s.is_empty())?.to_string();
        let kind = ChannelKind::from_id(v["kind"].as_str()?)?;
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let words = |k: &str| v[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str()).filter_map(scope_word).collect()).unwrap_or_default();
        Some(Channel {
            id,
            kind,
            name: s("name"),
            host: s("host"),
            on: v["on"].as_bool().unwrap_or(d.on),
            ctxs: v["ctxs"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
            broken: v["broken"].as_bool().unwrap_or(d.broken),
            minor: v["minor"].as_bool().unwrap_or(d.minor),
            avail: v["avail"].as_bool().unwrap_or(d.avail),
            solved: v["solved"].as_bool().unwrap_or(d.solved),
            ns: words("ns"),
            names: words("names"),
            cap: v["cap"].as_u64().map(|n| n.clamp(1, 1000) as u32).unwrap_or(d.cap),
            extra: v["extra"].as_object().map(|m| m.iter().filter_map(|(k, x)| Some((k.clone(), x.as_str()?.to_string()))).collect()).unwrap_or_default(),
        })
    }
}

/// What a channel keeps in the keychain, as one entry: the whole address for kinds whose address is the secret
/// (Slack, Mattermost, Webhook, Teams, Discord, Signal's bridge), a token (Telegram's bot, WhatsApp, a Webhook's
/// header), a mail password. Never logged, never shown, never in a picture.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Secret {
    pub(super) address: String,
    pub(super) token: String,
    pub(super) password: String,
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl Secret {
    /// As it's kept in the keychain.
    pub(super) fn to_text(&self) -> String {
        serde_json::json!({"address": self.address, "token": self.token, "password": self.password}).to_string()
    }
    pub(super) fn from_text(t: &str) -> Secret {
        let v: Value = serde_json::from_str(t).unwrap_or_default();
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Secret { address: s("address"), token: s("token"), password: s("password") }
    }
}

/// What a message is about.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Event {
    Problem,
    Solved,
    /// Over the hour's limit: this many more problems, as one line.
    More(usize),
}

/// One message, with only the fixed fields (see "Rules for channels"). Every text has been through `scrub`.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Message {
    /// The short name typed for the cluster for reports; never the context's name.
    pub(super) ctx_label: String,
    pub(super) event: Event,
    /// "deployment", "stateful set"... (`Kind::singular`).
    pub(super) kind: String,
    pub(super) ns: String,
    pub(super) name: String,
    /// `face::verdict`'s heading ("0/3 pods ready").
    pub(super) state: String,
    /// Kubedog's likely cause, through `detect::safe_cause`; "no clear cause yet" when there's none.
    pub(super) cause: String,
    /// When the problem began (seconds), and now.
    pub(super) since: i64,
    pub(super) now: i64,
    /// The channel's limit an hour, for the line of an `Event::More` ("More than 10 messages this hour"); 0 otherwise.
    pub(super) cap: u32,
}

/// A step of the agent, for the page's log ("What it did").
#[derive(Clone, PartialEq, Debug)]
pub(super) enum Step {
    /// Began watching a cluster (`Line::note`: what was there already).
    Watching,
    /// Opened a case (`note`: its state line).
    Opened,
    /// The AI investigated it (`note`: how it ended, in a few words).
    Investigated,
    /// A message went out (`channel`).
    Sent,
    /// It didn't go out, and why (no address in the keychain, the channel answered 404, ...). Never the address.
    NotSent(String),
    /// Held back over the hour's limit.
    Held,
    /// The problem went away (`note`: how long it lasted).
    Solved,
}

/// One line of the log. Kept in memory only, the last 500 (`Companion::log`).
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Line {
    pub(super) at: i64,
    /// The context it's about (shown with `ctx_label`); empty for none.
    pub(super) ctx: String,
    pub(super) step: Step,
    /// What it's about: "deployment web", or "4 cases".
    pub(super) about: String,
    /// A few more words, see `Step`.
    pub(super) note: String,
    /// The channel's id, for Sent, NotSent and Held.
    pub(super) channel: Option<String>,
    /// The case's id, when it's about one.
    pub(super) case: Option<u64>,
}

/// The longest the log gets.
pub(super) const LOG_MAX: usize = 500;

/// What reporting keeps while Kubedog runs (owned by this file: add fields freely).
#[derive(Default)]
pub(super) struct Reports {
    /// Per channel id: when its messages of the last hour went (for `under_cap`).
    pub(super) sent: HashMap<String, VecDeque<i64>>,
    /// Per channel id: problems held back over the limit, to become one `Event::More` (the total of `held_by`).
    pub(super) held: HashMap<String, usize>,
    /// Per channel id: not before this time again (a `Retry-After` that was asked for).
    pub(super) wait: HashMap<String, i64>,
    /// Per channel id: its last message, when, and how it went (the Channels tab's "Last message", and Try's
    /// answer). Set by `on_reported`.
    pub(super) last: HashMap<String, (i64, Result<(), String>)>,
    /// Channel ids with a send under way (a spinner for Try).
    pub(super) busy: HashSet<String>,
    /// Per (channel id, cluster's short name): how many were held back, and since when. One `More` per cluster.
    pub(super) held_by: BTreeMap<(String, String), (usize, i64)>,
    /// Cases whose problem has been decided on (sent, held or not sent), with the tone it had then: `report_tick`
    /// leaves them alone, unless one that was not quite right became broken (`decided`).
    pub(super) done: HashMap<u64, Tone>,
    /// (case, channel id, solved): what was decided once already, so nothing goes twice to a channel, whatever
    /// the answer and however late it comes.
    pub(super) asked: HashSet<(u64, String, bool)>,
    /// Sends on their way: (channel id, its host then, may it still go). `report_watch` sets each every frame; the
    /// thread asks it before every try, so nothing goes after Off, a removal or Air-gapped.
    pub(super) live: Vec<(String, String, std::sync::Arc<std::sync::atomic::AtomicBool>)>,
    /// Per channel id: no "more problems" line before this time (one didn't go); other messages aren't held by it.
    pub(super) more_wait: HashMap<String, i64>,
    /// The Incident Room was off, or the demo shown, and what was open then was put aside (`companion_pause`).
    pub(super) paused: bool,
    /// Tests only: what `report_send` would have sent (channel, message, authorities), in place of the thread. A test
    /// without it panics there, so no test can reach the keychain or the network.
    #[cfg(test)]
    pub(super) fake: Option<std::sync::Arc<std::sync::Mutex<Vec<(Channel, Message, String)>>>>,
    /// Tests only: the answer the fake gives (Ok when None).
    #[cfg(test)]
    pub(super) answer: Option<Outcome>,
}

/// The longest a send waits for a `Retry-After` by itself before trying again; a longer wait is kept for later.
const MAX_WAIT: u64 = 30;
/// The longest `Retry-After` obeyed (as `channels::retry_after` reads it): a day.
const LONGEST_WAIT: u64 = 86_400;
/// After a "more problems" line that didn't go (its count is put back): a while before it's tried again.
const MORE_AGAIN: i64 = 300;

/// What a send is, for its answer (`Msg::Reported`).
#[derive(Clone, PartialEq, Debug)]
pub(super) enum Sending {
    Problem,
    Solved,
    /// "N more problems" for a cluster's short name, held since then: put back when it doesn't go.
    More(String, usize, i64),
    /// "Try it": not counted in the hour's limit, nor as a message sent.
    Try,
}

impl Sending {
    /// As `Msg::Reported` carries it (kube.rs can't name this type): solved, try, more.
    #[cfg_attr(test, allow(dead_code))]
    pub(super) fn parts(&self) -> (bool, bool, Option<(String, usize, i64)>) {
        match self {
            Sending::Problem => (false, false, None),
            Sending::Solved => (true, false, None),
            Sending::Try => (false, true, None),
            Sending::More(l, n, t) => (false, false, Some((l.clone(), *n, *t))),
        }
    }

    pub(super) fn from_parts(solved: bool, try_it: bool, more: Option<(String, usize, i64)>) -> Sending {
        match (solved, try_it, more) {
            (_, _, Some((l, n, t))) => Sending::More(l, n, t),
            (true, _, _) => Sending::Solved,
            (_, true, _) => Sending::Try,
            _ => Sending::Problem,
        }
    }

    pub(super) fn of(m: &Message) -> Sending {
        match m.event {
            Event::Problem => Sending::Problem,
            Event::Solved => Sending::Solved,
            Event::More(n) => Sending::More(m.ctx_label.clone(), n, m.since),
        }
    }
}

/// The note of a try's log line: it's a Sent line, but not a message about a real problem (`sent_since`).
pub(super) const TRY_NOTE: &str = "a try";
/// How often one message is tried (the first time and two more).
const TRIES: u32 = 3;

// ---------- deciding (pure) ----------

/// The kinds that may be added and are sent to. With Air-gapped on only Slack, Mattermost and Email; else all nine.
pub(super) fn kinds_offered(airgapped: bool) -> Vec<ChannelKind> {
    ChannelKind::ALL.into_iter().filter(|k| !paused(*k, airgapped)).collect()
}

/// A channel of this kind is kept but sends nothing ("Paused: Air-gapped is on").
pub(super) fn paused(kind: ChannelKind, airgapped: bool) -> bool {
    airgapped && !matches!(kind, ChannelKind::Slack | ChannelKind::Mattermost | ChannelKind::Email)
}

/// Does this channel want this message: not for a problem that was there when watching began (`old`), only for its
/// clusters (empty `ctxs`: all), Danger when `broken`, Warning when `minor`, Solved when `solved`, More always when
/// it wants problems. Off: nothing.
pub(super) fn wants(ch: &Channel, ctx: &str, tone: Tone, old: bool, event: &Event) -> bool {
    if !ch.on || old {
        return false;
    }
    let mine = ch.ctxs.is_empty() || ch.ctxs.iter().any(|c| c == ctx);
    match event {
        // Held ones of any of its clusters.
        Event::More(_) => ch.broken || ch.minor,
        Event::Problem => mine && ((tone == Tone::Danger && ch.broken) || (tone == Tone::Warning && ch.minor)),
        Event::Solved => mine && ch.solved,
    }
}

/// Which problems count for a channel: the presets offered on its form, from Kubedog's own verdicts
/// (`face::verdict`): broken is `Tone::Danger`, not quite right is `Tone::Warning`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Preset {
    /// Broken only.
    Critical,
    /// Broken, and of the not quite right only what's about availability (`availability`).
    Availability,
    /// Broken and not quite right.
    Everything,
    /// Not quite right only, without broken: could be chosen before the presets, and is kept as it was.
    MinorOnly,
}

impl Preset {
    /// The ones offered, in order.
    pub(super) const OFFERED: [Preset; 3] = [Preset::Critical, Preset::Availability, Preset::Everything];

    /// What a channel's ticks make of it; None when it tells about no problem at all.
    pub(super) fn of(ch: &Channel) -> Option<Preset> {
        Preset::from_ticks(ch.broken, ch.minor, ch.avail)
    }

    pub(super) fn from_ticks(broken: bool, minor: bool, avail: bool) -> Option<Preset> {
        match (broken, minor, avail) {
            (true, false, _) => Some(Preset::Critical),
            (true, true, true) => Some(Preset::Availability),
            (true, true, false) => Some(Preset::Everything),
            (false, true, _) => Some(Preset::MinorOnly),
            (false, false, _) => None,
        }
    }

    /// (broken, minor, avail) for this preset.
    pub(super) fn ticks(self) -> (bool, bool, bool) {
        match self {
            Preset::Critical => (true, false, false),
            Preset::Availability => (true, true, true),
            Preset::Everything => (true, true, false),
            Preset::MinorOnly => (false, true, false),
        }
    }

    pub(super) fn label(self) -> &'static str {
        match self {
            Preset::Critical => "Critical only",
            Preset::Availability => "Critical and availability",
            Preset::Everything => "Everything",
            Preset::MinorOnly => "Only not quite right",
        }
    }

    /// What it takes in, in words, from what Kubedog itself calls broken and not quite right.
    pub(super) fn includes(self) -> &'static str {
        match self {
            Preset::Critical => "What's broken: a workload with no pod ready, a rollout stuck past its deadline, pods that can't be made, a DaemonSet ready on no node, a node not ready, a volume claim whose volume is lost.",
            Preset::Availability => "What's broken, and what runs short: fewer pods (or DaemonSet nodes) ready than wanted, a rollout with no pod ready yet, a volume claim still waiting for its volume.",
            Preset::Everything => "All of that, and also: a node under pressure or with scheduling off, a paused rollout, something stuck terminating, a volume claim in a phase Kubedog doesn't know.",
            Preset::MinorOnly => "Only what's not quite right, never what's broken: chosen before these choices were here, and kept until you pick one.",
        }
    }
}

/// Is a not quite right problem about availability (fewer copies running than wanted, or nothing to run on yet)?
/// From the heading `face::verdict` gives it: "2/3 pods ready", "1/4 nodes ready", "Rolling out: ..." (a
/// Warning only while no pod is ready), a claim "Pending". Not: terminating, a paused rollout with all ready, a
/// node under pressure or cordoned.
pub(super) fn availability(kind: Kind, head: &str) -> bool {
    match kind {
        Kind::Deployments | Kind::StatefulSets | Kind::DaemonSets => {
            if head.starts_with("Rolling out") || head.ends_with("pods updated") {
                return true;
            }
            let short = |x: &str| x.split_once('/').and_then(|(a, b)| Some(a.trim().parse::<i64>().ok()? < b.trim().parse::<i64>().ok()?));
            head.strip_suffix(" pods ready").or(head.strip_suffix(" nodes ready")).and_then(short).unwrap_or(false)
        }
        Kind::PersistentVolumeClaims => head.starts_with("Pending"),
        _ => false,
    }
}

/// The longest list of words for a channel's namespaces or names.
pub(super) const SCOPE_MAX: usize = 30;

/// One word of a scope as it's kept: lowercase, `!` in front to leave out, then letters, digits, `-`, `.` and `*`
/// (what names in Kubernetes are made of, and the wildcard). None for anything else.
pub(super) fn scope_word(w: &str) -> Option<String> {
    let w = w.trim().to_lowercase();
    let body = w.strip_prefix('!').unwrap_or(&w);
    (!body.is_empty() && body.len() <= 253 && body.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b'*'))).then_some(w)
}

/// The words typed for a scope ("shop, team-*, !kube-*"), split on commas and spaces, or what's wrong with them.
pub(super) fn scope_words(text: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = vec![];
    for w in text.split([',', ' ', '\t', '\n']).filter(|w| !w.trim().is_empty()) {
        match scope_word(w) {
            Some(x) if !out.contains(&x) => out.push(x),
            Some(_) => {}
            None => return Err(format!("\"{}\" isn't a name: letters, digits, - . and * only, with ! in front to leave out.", truncate(w.trim(), 40))),
        }
    }
    if out.len() > SCOPE_MAX {
        return Err(format!("At most {SCOPE_MAX} words."));
    }
    Ok(out)
}

/// Does `text` (a namespace or a name) fall in a scope: one of the words without `!` matches it (or there are
/// none), and none of the words with `!` does. `*` stands for any letters. A cluster-wide thing (a node) has no
/// namespace: it's left out when namespaces are listed, never by the ones with `!`.
pub(super) fn in_scope(words: &[String], text: &str) -> bool {
    let (out, take): (Vec<&String>, Vec<&String>) = words.iter().partition(|w| w.starts_with('!'));
    (take.is_empty() || take.iter().any(|w| chips::glob(w, text))) && !out.iter().any(|w| chips::glob(&w[1..], text))
}

/// Does this case's problem go to this channel: it's on, for the case's cluster, the case counts under the
/// channel's preset (`Preset`, `availability`), and its namespace and name are in the channel's scope. Whether it
/// was there when watching began, was sent before or is over the hour's limit is decided elsewhere.
pub(super) fn goes(ch: &Channel, f: &Facts) -> bool {
    wants(ch, &f.ctx, f.tone, false, &Event::Problem) && (f.tone == Tone::Danger || !ch.avail || availability(f.kind, &f.head)) && in_scope(&ch.ns, &f.ns) && in_scope(&ch.names, &f.name)
}

/// May one more go out now? Drops what's older than an hour from `sent`; true while fewer than `cap` are left.
/// (The caller pushes `now` when it sends; the same shape as `companion::may_ask`.)
pub(super) fn under_cap(sent: &mut VecDeque<i64>, now: i64, cap: u32) -> bool {
    while sent.front().map(|t| now - t >= 3600).unwrap_or(false) {
        sent.pop_front();
    }
    (sent.len() as u32) < cap
}

/// Has the case's cause been named? Not when it's empty or companion's `NO_CAUSE`.
pub(super) fn named(cause: &str) -> bool {
    let c = cause.trim();
    !c.is_empty() && c != companion::NO_CAUSE
}

/// Is it time to report a case: not yet `reported`, and its cause is `named`, or `DEADLINE` seconds have passed
/// since it opened (`first`), whichever is first.
pub(super) fn due(first: i64, cause: &str, now: i64, reported: bool) -> bool {
    !reported && (named(cause) || now - first >= DEADLINE)
}

/// A name for reports of the cluster `ctx`, as typed (on the Ai Agent page) or as kept (prefs.json, a settings
/// file): the name to keep, or why it can't be one. Short, only ASCII letters, digits, `-`, `_` and `.`, so no
/// address or account name (`@`, `:`, `/`) can be in it; not the context's own name, and nothing that looks like a
/// host or an IP address (decision 7: neither goes out). Empty means: no name. The one check, for typing and for
/// sending.
pub(super) fn name_ok(t: &str, ctx: &str) -> Result<String, String> {
    let t = t.trim();
    if t.is_empty() {
        return Ok(String::new());
    }
    if t.chars().count() > NAME_MAX {
        return Err(format!("At most {NAME_MAX} letters."));
    }
    if t.contains('@') || t.contains(':') {
        return Err("No @ or : in it: it must not be an address or an account.".into());
    }
    if !t.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')) {
        return Err("Only letters, digits, - _ and . please.".into());
    }
    if t.eq_ignore_ascii_case(ctx.trim()) {
        return Err("Not the context's own name: it may tell where the cluster is. Type a short name of your own.".into());
    }
    if looks_like_host(t) {
        return Err("It looks like a host or an IP address, which must not go out. Type a short name of your own.".into());
    }
    Ok(t.to_string())
}

/// The ends of host names that are common enough to say "this is a host" (`shop.example.com`, `nas.local`).
const TLDS: &[&str] = &[
    "com", "net", "org", "edu", "gov", "mil", "int", "io", "dev", "app", "cloud", "ai", "co", "info", "biz", "me", "tech", "online", "site", "xyz", "local", "localhost", "internal", "intranet", "lan", "corp", "home", "arpa", "svc", "eu", "de", "uk", "fr", "nl", "be", "us", "ch", "at", "se", "no", "fi", "dk", "pl", "es", "it", "pt", "cz", "ru", "ua", "cn", "jp", "kr", "in", "br", "au", "ca", "nz", "za",
];

/// A dotted name ending in a known top-level domain, or only digits and dots (with a dot: `10.0.0`).
fn looks_like_host(t: &str) -> bool {
    let t = t.trim_end_matches('.');
    if !t.contains('.') {
        return false;
    }
    if t.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return true;
    }
    let end = t.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    TLDS.contains(&end.as_str())
}

/// The short name typed for a cluster for reports, when there is one that can be used (`name_ok`, then `scrub`).
/// Never the context's own name in its place.
pub(super) fn short_name(names: &HashMap<String, String>, ctx: &str) -> Option<String> {
    let n = name_ok(names.get(ctx)?, ctx).ok().filter(|n| !n.is_empty())?;
    Some(aifacts::scrub(&n)).filter(|s| !s.trim().is_empty())
}

/// The message about a case, or None when the cluster has no short name for reports in `names` (context -> name).
/// Every text goes through `aifacts::scrub`; the cause through `detect::safe_cause`; the cluster is only ever its
/// short name, never `ctx`.
#[allow(clippy::too_many_arguments)]
pub(super) fn message(names: &HashMap<String, String>, ctx: &str, event: Event, kind: Kind, ns: &str, name: &str, state: &str, cause: &str, since: i64, now: i64) -> Option<Message> {
    let ctx_label = short_name(names, ctx)?;
    let cause = if named(cause) { detect::safe_cause(cause.trim()) } else { companion::NO_CAUSE.to_string() };
    Some(Message { ctx_label, event, kind: kind.singular().to_string(), ns: aifacts::scrub(ns), name: aifacts::scrub(name), state: aifacts::scrub(&safe_state(state)), cause: aifacts::scrub(&cause), since, now, cap: 0 })
}

/// The state line as it may go: `face::verdict`'s own words ("0/3 pods ready", "Rolling out: 2/3 pods updated",
/// "Lost: its volume is gone"), which only hold letters, digits, spaces and `/ : , . ' ( ) -`. Anything else (a
/// link, markup, text someone wrote into a status) is sent as "see Kubedog", as `detect::safe_cause` does.
pub(super) fn safe_state(s: &str) -> String {
    let t = s.trim();
    let ok = t.chars().count() <= 120 && !t.contains("://") && t.chars().all(|c| c.is_ascii_alphanumeric() || " /:,.'()-".contains(c));
    if ok { t.to_string() } else { "see Kubedog".into() }
}

/// The one line for problems held back over the hour's limit: "Kubedog · shop-prod · 4 more problems".
/// `ctx_label` is a short name already (from a message that was held).
pub(super) fn more(ctx_label: &str, n: usize, since: i64, now: i64, cap: u32) -> Message {
    Message { ctx_label: ctx_label.into(), event: Event::More(n), kind: String::new(), ns: String::new(), name: String::new(), state: String::new(), cause: String::new(), since, now, cap }
}

/// The state line of a "solved" message: "is fine again, after 34 minutes".
pub(super) fn fine_again(first: i64, gone: i64) -> String {
    format!("is fine again, after {}", face::many(((gone - first).max(0) / 60).max(1), "minute"))
}

/// The made-up problem of "Try it" and of the look at the message before the first save: deployment web in shop,
/// 0/3 pods ready, it runs out of memory, since 7 minutes. `ctx_label` is what the person sees as the cluster's name.
pub(super) fn made_up(ctx_label: &str, now: i64) -> Message {
    Message { ctx_label: ctx_label.into(), event: Event::Problem, kind: "deployment".into(), ns: "shop".into(), name: "web".into(), state: "0/3 pods ready".into(), cause: "It runs out of memory".into(), since: now - 420, now, cap: 0 }
}

/// Teams' Workflows addresses (Power Automate): hosts under logic.azure.com or api.powerplatform.com.
fn teams_host(h: &str) -> bool {
    h.ends_with(".logic.azure.com") || h.ends_with(".api.powerplatform.com")
}

/// A host of a cloud service (reached through the proxy of the environment), not a server of your own.
pub(super) fn cloud_host(h: &str) -> bool {
    let h = h.to_lowercase();
    matches!(h.as_str(), "hooks.slack.com" | "discord.com" | "discordapp.com" | TELEGRAM_HOST | WHATSAPP_HOST) || teams_host(&h)
}

/// The road of a channel, decided once from what it keeps (`host`): a cloud (the environment's proxy, this computer's
/// own certificate authorities) or a server of your own (directly). The list, `dest` and `report_send` all ask this.
pub(super) fn cloud_of(ch: &Channel) -> bool {
    matches!(ch.kind, ChannelKind::Telegram | ChannelKind::WhatsApp) || cloud_host(&ch.host)
}

/// The certificate authorities a channel's server is checked against besides (mail) or instead of (web) this
/// computer's own: the shared ones of Settings, only for a server of your own whose channel ticks `X_SHARED_CA`.
pub(super) fn authorities_for(ch: &Channel, shared: &str) -> String {
    let ticked = ch.extra.get(X_SHARED_CA).map(|v| v == "yes").unwrap_or(false);
    if ticked && !cloud_of(ch) { shared.to_string() } else { String::new() }
}

/// The kinds that may tick `X_SHARED_CA`: those that go to a server of your own.
pub(super) fn takes_shared_ca(kind: ChannelKind) -> bool {
    matches!(kind, ChannelKind::Mattermost | ChannelKind::Webhook | ChannelKind::Signal | ChannelKind::Email)
}

/// A typed address checked for its kind: the host it goes to, and whether that is a cloud (reached through the
/// proxy of the environment) or a server of your own. https only (http only for 127.0.0.1), no user or password in
/// it, the fixed host for Slack, Discord, Teams' Workflows; Telegram and WhatsApp take no address (their fixed host
/// comes back, for the keychain entry). Email takes the mail server's name alone ("mail.example.com"). The error
/// says what's wrong, without the address.
pub(super) fn check_address(kind: ChannelKind, text: &str) -> Result<(String, bool), String> {
    let t = text.trim();
    match kind {
        ChannelKind::Telegram | ChannelKind::WhatsApp => {
            let host = if kind == ChannelKind::Telegram { TELEGRAM_HOST } else { WHATSAPP_HOST };
            return if t.is_empty() { Ok((host.into(), true)) } else { Err(format!("{} takes no address: its token goes in the keychain.", kind.label())) };
        }
        ChannelKind::Email => {
            let ok = !t.is_empty() && t.len() <= 253 && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-') && !t.starts_with(['.', '-']) && !t.ends_with(['.', '-']) && !t.contains("..");
            if !ok {
                return Err("Type the mail server's name alone, without https://, a port or a user.".into());
            }
            let h = t.to_lowercase();
            let cloud = cloud_host(&h);
            return Ok((h, cloud));
        }
        _ => {}
    }
    if t.is_empty() {
        return Err("The address is missing.".into());
    }
    if t.len() > 2048 || t.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("That isn't an address.".into());
    }
    let Some((scheme, rest)) = t.split_once("://") else { return Err("That isn't an address: it begins with https://.".into()) };
    let scheme = scheme.to_lowercase();
    let auth_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, path) = rest.split_at(auth_end);
    if authority.contains('@') {
        return Err("No user name or password in the address.".into());
    }
    let host = ai::host_of(t);
    if host.is_empty() || authority.is_empty() {
        return Err("That isn't an address.".into());
    }
    match scheme.as_str() {
        "https" => {}
        "http" if host == "127.0.0.1" => {}
        _ => return Err("Only https addresses are used (plain http only to 127.0.0.1, this computer).".into()),
    }
    let tail = |p: &str| path.strip_prefix(p).map(|r| !r.trim_matches('/').is_empty()).unwrap_or(false);
    let fits = match kind {
        ChannelKind::Slack => host == "hooks.slack.com" && scheme == "https" && tail("/services/"),
        ChannelKind::Discord => matches!(host.as_str(), "discord.com" | "discordapp.com") && scheme == "https" && tail("/api/webhooks/"),
        ChannelKind::Teams => teams_host(&host) && scheme == "https",
        _ => true,
    };
    if !fits {
        return Err(match kind {
            ChannelKind::Slack => "A Slack address is the one Slack gives for an incoming webhook: hooks.slack.com/services/ and more after it.",
            ChannelKind::Discord => "A Discord address is the one Discord gives for a webhook: discord.com/api/webhooks/ and more after it.",
            _ => "A Teams address is the one a workflow gives (Workflows, \"When a Teams webhook request is received\").",
        }
        .into());
    }
    let cloud = cloud_host(&host);
    Ok((host, cloud))
}

/// The one gate before anything is sent: never in a picture or the demo, never to a channel that's off, never to
/// a kind that's paused by Air-gapped.
pub(super) fn gate(on: bool, screenshot: bool, demo: bool, airgapped: bool, kind: ChannelKind) -> Result<(), String> {
    if screenshot {
        return Err("Nothing is sent from a picture.".into());
    }
    if demo {
        return Err("Nothing is sent with sample data.".into());
    }
    if !on {
        return Err("The channel is off.".into());
    }
    if paused(kind, airgapped) {
        return Err("Paused: Air-gapped is on.".into());
    }
    Ok(())
}

/// What a case is, for deciding: its plain fields (taken from `companion::Case`).
#[derive(Clone, Debug)]
pub(super) struct Facts {
    pub(super) id: u64,
    pub(super) ctx: String,
    pub(super) tone: Tone,
    pub(super) old: bool,
    /// Put aside while the Incident Room was off or the demo shown: sent only by "Send again".
    pub(super) put_aside: bool,
    pub(super) first: i64,
    pub(super) gone: Option<i64>,
    pub(super) cause: String,
    pub(super) kind: Kind,
    pub(super) ns: String,
    pub(super) name: String,
    pub(super) head: String,
}

/// What to do about one channel.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Do {
    Send(Channel, Message),
    /// Held back over the hour's limit (or while the channel asked to wait), counted for the cluster's short name.
    Hold(Channel, String),
    /// Not sent, and why (fixed words); with the channel when it's about one.
    Skip(Option<String>, String),
}

/// Waiting after a `Retry-After`?
fn waiting(rep: &Reports, id: &str, now: i64) -> bool {
    rep.wait.get(id).map(|t| *t > now).unwrap_or(false)
}

/// Was this case's problem decided on already, at this tone? One that was decided while not quite right is
/// decided again when it becomes broken (to the channels that only want broken ones; no channel gets it twice).
pub(super) fn decided(rep: &Reports, id: u64, tone: Tone) -> bool {
    rep.done.get(&id).map(|t| !(*t == Tone::Warning && tone == Tone::Danger)).unwrap_or(false)
}

/// A case's problem: what to do per channel. Nothing for an old or solved case, nothing before it's `due`, and only
/// once per case (and once per case and channel); `again` ("Send again") asks once more, whether it went before or
/// not. Over the hour's limit it's held.
pub(super) fn decide_problem(f: &Facts, chans: &[Channel], names: &HashMap<String, String>, rep: &mut Reports, now: i64, air: bool, again: bool) -> Vec<Do> {
    if f.old || f.gone.is_some() || (f.put_aside && !again) {
        return vec![];
    }
    if !again && !due(f.first, &f.cause, now, decided(rep, f.id, f.tone)) {
        return vec![];
    }
    rep.done.insert(f.id, f.tone);
    let want: Vec<&Channel> = chans.iter().filter(|c| goes(c, f)).collect();
    if want.is_empty() {
        return vec![];
    }
    let Some(msg) = message(names, &f.ctx, Event::Problem, f.kind, &f.ns, &f.name, &f.head, &f.cause, f.first, now) else {
        return vec![Do::Skip(None, "Give this cluster a name for reports.".into())];
    };
    let mut out = vec![];
    for ch in want {
        if !rep.asked.insert((f.id, ch.id.clone(), false)) && !again {
            continue;
        }
        if paused(ch.kind, air) {
            out.push(Do::Skip(Some(ch.id.clone()), "Paused: Air-gapped is on.".into()));
        } else if waiting(rep, &ch.id, now) || !under_cap(rep.sent.entry(ch.id.clone()).or_default(), now, ch.cap) {
            out.push(Do::Hold(ch.clone(), msg.ctx_label.clone()));
        } else {
            out.push(Do::Send(ch.clone(), msg.clone()));
        }
    }
    out
}

/// A case was solved: "solved" to each channel in `got` (that was sent its problem) and wants Solved, once. Not held
/// over the limit (a "solved" isn't a problem to count): then it isn't sent, and the log says so.
pub(super) fn decide_solved(f: &Facts, chans: &[Channel], names: &HashMap<String, String>, rep: &mut Reports, got: &[String], now: i64, air: bool) -> Vec<Do> {
    let gone = f.gone.unwrap_or(now);
    let want: Vec<&Channel> = chans.iter().filter(|c| got.contains(&c.id) && wants(c, &f.ctx, f.tone, false, &Event::Solved)).filter(|c| !rep.asked.contains(&(f.id, c.id.clone(), true))).collect();
    if want.is_empty() {
        return vec![];
    }
    let Some(msg) = message(names, &f.ctx, Event::Solved, f.kind, &f.ns, &f.name, &fine_again(f.first, gone), &f.cause, f.first, gone) else {
        for c in &want {
            rep.asked.insert((f.id, c.id.clone(), true));
        }
        return vec![Do::Skip(None, "Give this cluster a name for reports.".into())];
    };
    let mut out = vec![];
    for ch in want {
        rep.asked.insert((f.id, ch.id.clone(), true));
        if paused(ch.kind, air) {
            out.push(Do::Skip(Some(ch.id.clone()), "Paused: Air-gapped is on.".into()));
        } else if waiting(rep, &ch.id, now) {
            out.push(Do::Skip(Some(ch.id.clone()), "The channel asked to wait a while.".into()));
        } else if !under_cap(rep.sent.entry(ch.id.clone()).or_default(), now, ch.cap) {
            out.push(Do::Skip(Some(ch.id.clone()), format!("Over the hour's limit of {}.", face::many(ch.cap as i64, "message"))));
        } else {
            out.push(Do::Send(ch.clone(), msg.clone()));
        }
    }
    out
}

/// Counts one held back problem for a channel and a cluster's short name.
pub(super) fn hold(rep: &mut Reports, ch: &str, label: &str, now: i64) {
    let e = rep.held_by.entry((ch.to_string(), label.to_string())).or_insert((0, now));
    e.0 += 1;
    *rep.held.entry(ch.to_string()).or_default() += 1;
}

/// The held back problems that may go now, as one `More` line per channel (one cluster at a time; the next comes
/// on a later call). Those of a channel that's gone are forgotten; an off or paused one keeps them.
pub(super) fn mores(rep: &mut Reports, chans: &[Channel], now: i64, air: bool) -> Vec<(Channel, Message)> {
    rep.held_by.retain(|(id, _), _| chans.iter().any(|c| &c.id == id));
    rep.held.retain(|id, n| *n > 0 && chans.iter().any(|c| &c.id == id));
    let mut out = vec![];
    for ch in chans {
        if !wants(ch, "", Tone::Danger, false, &Event::More(0)) || paused(ch.kind, air) || waiting(rep, &ch.id, now) || rep.more_wait.get(&ch.id).is_some_and(|t| *t > now) {
            continue;
        }
        let Some(key) = rep.held_by.keys().find(|k| k.0 == ch.id).cloned() else { continue };
        if !under_cap(rep.sent.entry(ch.id.clone()).or_default(), now, ch.cap) {
            continue;
        }
        let Some((n, since)) = rep.held_by.remove(&key) else { continue };
        if let Some(t) = rep.held.get_mut(&ch.id) {
            *t = t.saturating_sub(n);
        }
        out.push((ch.clone(), more(&key.1, n, since, now, ch.cap)));
    }
    out
}

/// A "more problems" line that didn't go: its count back with the cluster's short name, to go with the next one.
pub(super) fn put_back(rep: &mut Reports, ch: &str, label: &str, n: usize, since: i64) {
    let e = rep.held_by.entry((ch.to_string(), label.to_string())).or_insert((0, since));
    e.0 += n;
    e.1 = e.1.min(since);
    *rep.held.entry(ch.to_string()).or_default() += n;
}

/// A text of a failure with nothing of the secret in it: when it holds the address, a token or a password (it
/// shouldn't), only fixed words are left.
fn plain(why: &str, s: &Secret) -> String {
    let leaks = [&s.address, &s.token, &s.password].iter().any(|x| x.len() >= 4 && why.contains(x.as_str()));
    if leaks || why.contains("://") {
        "It couldn't be sent.".into()
    } else {
        aifacts::scrub(why)
    }
}

/// What a send says when it was stopped on its way: the Incident Room or the channel was switched off, the channel
/// was removed or moved, or Air-gapped came on (`still_goes`).
pub(super) const STOPPED: &str = "Not sent: it was switched off, or Air-gapped came on, while it waited to go.";

/// Tries one step up to `TRIES` times: again after `Fail::Again` (waiting what the other side asked, up to
/// `MAX_WAIT`, or 2 seconds); a longer wait is given back to be kept. Stops on `Fail::Stop`, and on `Fail::Maybe`
/// (then `maybe_arrived`: it may have arrived). Before every try `go`
/// is asked whether it may still go (`still_goes`, kept up to date by `report_watch`).
fn retrying(mut f: impl FnMut() -> Result<(), channels::Fail>, mut sleep: impl FnMut(u64), s: &Secret, go: &dyn Fn() -> bool) -> Outcome {
    use channels::Fail;
    let end = |result: Result<(), String>, retry_after: Option<u64>, maybe_arrived: bool| Outcome { result, retry_after, partly: false, maybe_arrived };
    for n in 1..=TRIES {
        if !go() {
            return end(Err(STOPPED.into()), None, false);
        }
        match f() {
            Ok(()) => return end(Ok(()), None, false),
            Err(Fail::Stop(why)) => return end(Err(plain(&why, s)), None, false),
            Err(Fail::Maybe(why)) => return end(Err(plain(&why, s)), None, true),
            Err(Fail::Again(after, why)) => {
                let why = plain(&why, s);
                if after.map(|a| a > MAX_WAIT).unwrap_or(false) {
                    return end(Err(why), after, false);
                }
                if n == TRIES {
                    return end(Err(format!("{} Tried {TRIES} times.", why.trim_end())), after, false);
                }
                sleep(after.unwrap_or(2));
            }
        }
    }
    end(Err("It couldn't be sent.".into()), None, false)
}

/// What came of a send: how it went, a `Retry-After` to keep, and `partly`: it went to some of its recipients
/// (WhatsApp's numbers, Signal's groups) but not all; then it counts as sent (nothing is held or sent to them twice)
/// and `result` says why the rest didn't get it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Outcome {
    pub(super) result: Result<(), String>,
    pub(super) retry_after: Option<u64>,
    pub(super) partly: bool,
    /// It didn't go, but it may have arrived (a timeout or a broken line after it was sent): not sent again, and a
    /// "more problems" count isn't put back.
    pub(super) maybe_arrived: bool,
}

/// What the sending thread does: the secret (read by `read`, the keychain, only here), the shape, the post (or the
/// mail), each body retried on its own, and `go` asked before each. Fixed words only in what comes back.
#[allow(clippy::too_many_arguments)]
fn deliver(ch: &Channel, msg: &Message, read: impl FnOnce() -> Result<Option<Secret>, String>, ca: &str, post: impl Fn(&channels::Dest, &Value) -> Result<(), channels::Fail>, mail: impl Fn(&channels::Mail, &str, &str) -> Result<(), channels::Fail>, mut sleep: impl FnMut(u64), go: &dyn Fn() -> bool) -> Outcome {
    let no = |why: String| Outcome { result: Err(why), retry_after: None, partly: false, maybe_arrived: false };
    let secret = match read() {
        Ok(Some(s)) => s,
        Ok(None) => return no("It needs its address again.".into()),
        Err(_) => return no("The system's keychain couldn't be read.".into()),
    };
    if ch.kind == ChannelKind::Email {
        let m = match channels::mail_of(ch, &secret, ca) {
            Ok(m) => m,
            Err(why) => return no(plain(&why, &secret)),
        };
        let (subject, text) = channels::email(msg);
        return retrying(|| mail(&m, &subject, &text), &mut sleep, &secret, go);
    }
    let d = match channels::dest(ch, &secret, ca) {
        Ok(d) => d,
        Err(why) => return no(plain(&why, &secret)),
    };
    post_all(&channels::bodies(ch, msg), |b| post(&d, b), sleep, &secret, go)
}

/// Posts each body, each retried on its own (so a retry never sends again what already went); stops at the
/// first that doesn't go. When some went before that, it's `partly` sent.
fn post_all(bodies: &[Value], post: impl Fn(&Value) -> Result<(), channels::Fail>, mut sleep: impl FnMut(u64), secret: &Secret, go: &dyn Fn() -> bool) -> Outcome {
    if bodies.is_empty() {
        return Outcome { result: Err("There's nothing to send to: it needs who gets its messages.".into()), retry_after: None, partly: false, maybe_arrived: false };
    }
    for (i, b) in bodies.iter().enumerate() {
        let Outcome { result, retry_after, maybe_arrived, .. } = retrying(|| post(b), &mut sleep, secret, go);
        if let Err(why) = result {
            let partly = i > 0;
            let why = if partly { format!("Sent to {} of {}; the rest didn't get it: {why}", i, bodies.len()) } else { why };
            return Outcome { result: Err(why), retry_after, partly, maybe_arrived };
        }
    }
    Outcome { result: Ok(()), retry_after: None, partly: false, maybe_arrived: false }
}

/// May a send that's on its way still go: the Incident Room on and not quiet, its channel still there, on, for the
/// same host, and not paused by Air-gapped (`gate`). Asked by the thread before every try (through `Reports::live`).
pub(super) fn still_goes(chans: &[Channel], id: &str, host: &str, quiet: bool, air: bool) -> bool {
    !quiet && chans.iter().any(|c| c.id == id && c.host.eq_ignore_ascii_case(host) && gate(c.on, false, false, air, c.kind).is_ok())
}

// ---------- the keychain (only here; never from a pure function, so tests don't touch it) ----------

/// The keychain's name of a channel's secret: bound to the host it was typed for ("report-<id>@<host>").
pub(super) fn secret_name(id: &str, host: &str) -> String {
    format!("report-{id}@{}", host.to_lowercase())
}

/// Puts a channel's secret in the keychain.
pub(super) fn keep_secret(id: &str, host: &str, s: &Secret) -> Result<(), String> {
    if cfg!(test) {
        return Err("Tests don't use the keychain.".into());
    }
    let e = keyring::Entry::new("kubedog", &secret_name(id, host)).map_err(|e| format!("The system's keychain: {e}"))?;
    ai::keep_in(&e, &s.to_text())
}

/// A channel's secret, when there is one for that host.
pub(super) fn read_secret(id: &str, host: &str) -> Result<Option<Secret>, String> {
    if cfg!(test) {
        return Err("Tests don't use the keychain.".into());
    }
    Ok(ai::read_entry(&secret_name(id, host), "It")?.map(|t| Secret::from_text(&t)))
}

/// Takes a channel's secret out of the keychain: Ok(true) when there was one, Ok(false) when there was none, Err
/// when the keychain refused (then it may still be there). Only that name: there is no older one.
pub(super) fn forget_secret(id: &str, host: &str) -> Result<bool, String> {
    if cfg!(test) {
        return Err("Tests don't use the keychain.".into());
    }
    ai::delete_entry(&secret_name(id, host))
}


/// A case's plain fields, for deciding.
pub(super) fn facts(c: &companion::Case) -> Facts {
    Facts { id: c.id, ctx: c.sel.ctx.clone(), tone: c.tone, old: c.old, put_aside: c.report_old, first: c.first, gone: c.gone, cause: c.cause.clone(), kind: c.sel.kind, ns: c.sel.ns.clone(), name: c.sel.name.clone(), head: c.head.clone() }
}

/// "deployment web", as the log says it.
fn about_of(f: &Facts) -> String {
    format!("{} {}", f.kind.singular(), f.name)
}

impl KubedogApp {
    /// Adds a line to the agent's log (the time is now when `at` is 0); the oldest go past `LOG_MAX`.
    pub(super) fn agent_log(&mut self, mut line: Line) {
        if line.at == 0 {
            line.at = kube::now_secs();
        }
        self.companion.log.push_back(line);
        while self.companion.log.len() > LOG_MAX {
            self.companion.log.pop_front();
        }
    }

    /// Nothing is decided, held, logged or sent: the Incident Room is off, or this is a picture or the demo.
    fn reports_quiet(&self) -> bool {
        self.power_off("incident") || self.screenshot.is_some() || self.demo
    }

    /// Every frame, before anything else in `report_tick`: tells each send on its way whether it may still go
    /// (`still_goes`). Sends whose answer came are gone from the list already (`on_reported`).
    fn report_watch(&mut self) {
        // A send whose thread is over holds its flag no more (two can be on their way to one channel).
        self.reports.live.retain(|l| std::sync::Arc::strong_count(&l.2) > 1);
        if self.reports.live.is_empty() {
            return;
        }
        let (quiet, air) = (self.reports_quiet(), self.airgapped());
        for (id, host, go) in &self.reports.live {
            go.store(still_goes(&self.prefs.channels, id, host, quiet, air), std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// Carries out what was decided for a case: sends, holds (counted, and in the log), and says what wasn't sent.
    /// `solved`: about its "solved" message (the log line's note says so).
    fn report_do(&mut self, f: &Facts, dos: Vec<Do>, solved: bool) {
        let now = kube::now_secs();
        let tag = if solved { "solved" } else { "" };
        for d in dos {
            match d {
                Do::Send(ch, msg) => self.report_send(&ch, msg, Some(f.id)),
                Do::Hold(ch, label) => {
                    hold(&mut self.reports, &ch.id, &label, now);
                    let note = if waiting(&self.reports, &ch.id, now) { "the channel asked to wait a while".to_string() } else { format!("more than {} this hour", face::many(ch.cap as i64, "message")) };
                    self.agent_log(Line { at: now, ctx: f.ctx.clone(), step: Step::Held, about: about_of(f), note, channel: Some(ch.id), case: Some(f.id) });
                }
                Do::Skip(ch, why) => self.agent_log(Line { at: now, ctx: f.ctx.clone(), step: Step::NotSent(why), about: about_of(f), note: tag.into(), channel: ch, case: Some(f.id) }),
            }
        }
    }

    /// A case opened, got its cause or was investigated: report it to the channels that want it, when it's `due`
    /// (else `report_tick` comes back to it). Not for an `old` one; not without a short name for its cluster.
    pub(super) fn report_case(&mut self, case: u64) {
        if self.reports_quiet() {
            return;
        }
        let Some(f) = self.companion.cases.iter().find(|c| c.id == case).map(facts) else { return };
        let (now, air) = (kube::now_secs(), self.airgapped());
        let dos = decide_problem(&f, &self.prefs.channels, &self.prefs.report_names, &mut self.reports, now, air, false);
        self.report_do(&f, dos, false);
    }

    /// Every frame (from `companion_tick`, before anything else there): sends on their way told whether they may
    /// still go, cases whose `DEADLINE` passed, held messages that may go now as one `Event::More`, waits after a
    /// `Retry-After` that are over. With the Incident Room off (`power_off("incident")`) nothing is sent, and what
    /// was open is put aside once (`companion_pause`), so it isn't sent when it's switched on again.
    pub(super) fn report_tick(&mut self) {
        self.report_watch();
        if self.reports_quiet() {
            if self.screenshot.is_none() && !self.reports.paused {
                self.reports.paused = true;
                self.companion_pause();
            }
            return;
        }
        self.reports.paused = false;
        if self.prefs.channels.is_empty() {
            return;
        }
        let now = kube::now_secs();
        self.reports.wait.retain(|_, t| *t > now);
        let late: Vec<u64> = self.companion.cases.iter().filter(|c| c.gone.is_none() && !c.old && !c.report_old && !decided(&self.reports, c.id, c.tone) && now - c.first >= DEADLINE).map(|c| c.id).collect();
        for id in late {
            self.report_case(id);
        }
        if self.reports.held.values().any(|n| *n > 0) {
            let air = self.airgapped();
            for (ch, msg) in mores(&mut self.reports, &self.prefs.channels, now, air) {
                self.report_send(&ch, msg, None);
            }
        }
    }

    /// A case was solved: "solved" to each channel that was sent its problem and wants Solved.
    pub(super) fn report_solved(&mut self, case: u64) {
        if self.reports_quiet() {
            return;
        }
        let Some((f, got)) = self.companion.cases.iter().find(|c| c.id == case).map(|c| (facts(c), c.sent.iter().filter(|s| s.2.is_ok()).map(|s| s.0.clone()).collect::<Vec<_>>())) else { return };
        if got.is_empty() {
            return;
        }
        let (now, air) = (kube::now_secs(), self.airgapped());
        let dos = decide_solved(&f, &self.prefs.channels, &self.prefs.report_names, &mut self.reports, &got, now, air);
        self.report_do(&f, dos, true);
    }

    /// The answer of a send (`Msg::Reported`): put on the case (`Case::sent` / `Case::solved_sent`), in the log
    /// (Sent / NotSent / Held), a wait when `retry_after` was given (up to `LONGEST_WAIT`), and a "more problems"
    /// count put back when its line didn't go. A send that went `partly` counts as sent, and says who didn't get it.
    pub(super) fn on_reported(&mut self, channel: String, case: Option<u64>, what: Sending, out: Outcome) {
        let Outcome { result, retry_after, partly, maybe_arrived } = out;
        let now = kube::now_secs();
        let solved = what == Sending::Solved;
        self.reports.busy.remove(&channel);
        self.reports.last.insert(channel.clone(), (now, result.clone()));
        if let Some(s) = retry_after {
            self.reports.wait.insert(channel.clone(), now + s.min(LONGEST_WAIT) as i64);
        }
        let went = result.is_ok() || partly;
        let mut on_case = None;
        let mut gone = false;
        if let Some(id) = case {
            if let Some(c) = self.companion.cases.iter_mut().find(|c| c.id == id) {
                let list = if solved { &mut c.solved_sent } else { &mut c.sent };
                list.push((channel.clone(), now, if went { Ok(()) } else { result.clone() }));
                on_case = Some((c.sel.ctx.clone(), format!("{} {}", c.sel.kind.singular(), c.sel.name)));
                gone = c.gone.is_some();
            }
        }
        let (ctx, about) = on_case.unwrap_or_else(|| match &what {
            Sending::More(_, n, _) => (String::new(), format!("{} more", face::many(*n as i64, "problem"))),
            Sending::Try => (String::new(), "a made-up problem".into()),
            _ => (String::new(), String::new()),
        });
        // A "more problems" line that didn't go: its count comes back, and waits a while before it's tried again.
        // Not when it may have arrived: then its problems would be counted twice.
        if let (Sending::More(label, n, since), false, false) = (&what, went, maybe_arrived) {
            put_back(&mut self.reports, &channel, label, *n, *since);
            self.reports.more_wait.insert(channel.clone(), now + MORE_AGAIN);
        }
        // A problem the channel asked to wait long for is held, to go with the next "more problems" line.
        let label = short_name(&self.prefs.report_names, &ctx);
        // One line per channel per message. The note says "solved" for a "solved" message, "a try" for a try.
        let tag = match what {
            Sending::Solved => "solved",
            Sending::Try => TRY_NOTE,
            _ => "",
        }
        .to_string();
        let (step, note) = match (&result, retry_after, label) {
            (Ok(()), _, _) => (Step::Sent, tag),
            (Err(why), _, _) if partly => (Step::Sent, if tag.is_empty() { format!("not to all: {why}") } else { format!("{tag}, not to all: {why}") }),
            (Err(_), Some(w), Some(l)) if w > MAX_WAIT && case.is_some() && what == Sending::Problem => {
                hold(&mut self.reports, &channel, &l, now);
                (Step::Held, "the channel asked to wait a while".to_string())
            }
            (Err(why), _, _) => (Step::NotSent(why.clone()), tag),
        };
        self.agent_log(Line { at: now, ctx, step, about, note, channel: Some(channel), case });
        // Solved while its problem was on its way: now it can be told.
        if went && !solved && gone {
            if let Some(id) = case {
                self.report_solved(id);
            }
        }
    }

    /// "Send again" on a case card: its problem once more to every channel that wants it, whether it went before
    /// or not (under the hour's limit, like any other).
    pub(super) fn report_again(&mut self, case: u64) {
        if self.reports_quiet() {
            return;
        }
        let Some(f) = self.companion.cases.iter().find(|c| c.id == case).map(facts) else { return };
        let (now, air) = (kube::now_secs(), self.airgapped());
        let dos = decide_problem(&f, &self.prefs.channels, &self.prefs.report_names, &mut self.reports, now, air, true);
        self.report_do(&f, dos, false);
    }

    /// The only way out (with `report_try`, which comes here too): see `send`.
    pub(super) fn report_send(&mut self, ch: &Channel, msg: Message, case: Option<u64>) {
        let what = Sending::of(&msg);
        self.send(ch, msg, case, what);
    }

    /// Nothing with the Incident Room off (`power_off("incident")`), in a picture or the demo; checks `gate`, reads
    /// the secret from the keychain (in the thread), shapes the message (`channels`) and posts it in `self.spawn`,
    /// which answers with `Msg::Reported`. Retries twice, obeys `Retry-After`, never logs or shows an address. Every
    /// send but a try counts in the hour's limit. The thread asks before every try whether it may still go
    /// (`Reports::live`).
    fn send(&mut self, ch: &Channel, msg: Message, case: Option<u64>, what: Sending) {
        if self.reports_quiet() {
            return;
        }
        let now = kube::now_secs();
        let air = self.airgapped();
        let no = |why: String| Outcome { result: Err(why), retry_after: None, partly: false, maybe_arrived: false };
        if let Err(why) = gate(ch.on, self.screenshot.is_some(), self.demo, air, ch.kind) {
            return self.on_reported(ch.id.clone(), case, what, no(why));
        }
        if waiting(&self.reports, &ch.id, now) {
            return self.on_reported(ch.id.clone(), case, what, no("The channel asked to wait a while.".into()));
        }
        if what != Sending::Try {
            self.reports.sent.entry(ch.id.clone()).or_default().push_back(now);
        }
        self.reports.busy.insert(ch.id.clone());
        let go = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        self.reports.live.push((ch.id.clone(), ch.host.clone(), go.clone()));
        let ca = authorities_for(ch, &self.prefs.authorities);
        let ch = ch.clone();
        // Tests never reach the keychain or the network: they hand in what the thread would answer.
        #[cfg(test)]
        {
            let _ = go;
            let fake = self.reports.fake.clone().expect("a test reached report_send without Reports::fake: it would read the keychain and post");
            fake.lock().unwrap().push((ch.clone(), msg.clone(), ca));
            let out = self.reports.answer.clone().unwrap_or(Outcome { result: Ok(()), retry_after: None, partly: false, maybe_arrived: false });
            return self.on_reported(ch.id.clone(), case, what, out);
        }
        #[cfg(not(test))]
        self.spawn(move |_| {
            let may = || go.load(std::sync::atomic::Ordering::SeqCst);
            let out = deliver(&ch, &msg, || read_secret(&ch.id, &ch.host), &ca, channels::post, channels::send_mail, |s| std::thread::sleep(Duration::from_secs(s)), &may);
            let (solved, try_it, more) = what.parts();
            Msg::Reported { channel: ch.id.clone(), case, solved, try_it, more, result: out.result, retry_after: out.retry_after, partly: out.partly, maybe_arrived: out.maybe_arrived }
        });
    }

    /// "Try it with a made-up problem": one message about deployment web in shop, to that channel only, with the
    /// short name of one of its clusters (or "test"). Not counted in the hour's limit, nor as a message sent.
    pub(super) fn report_try(&mut self, channel_id: &str) {
        let Some(ch) = self.prefs.channels.iter().find(|c| c.id == channel_id).cloned() else { return };
        if self.reports_quiet() {
            let why = if self.power_off("incident") { "The Incident Room is off." } else { "Nothing is sent from a picture or with sample data." };
            self.reports.last.insert(ch.id.clone(), (kube::now_secs(), Err(why.into())));
            return;
        }
        let names = &self.prefs.report_names;
        let label = ch.ctxs.iter().chain(self.active.iter()).find_map(|c| short_name(names, c)).unwrap_or_else(|| "test".into());
        self.send(&ch, made_up(&label, kube::now_secs()), None, Sending::Try);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_kept_and_read_back() {
        let mut extra = BTreeMap::new();
        extra.insert(X_PORT.to_string(), "587".to_string());
        extra.insert(X_TO.to_string(), "ops@example.com".to_string());
        let c = Channel { id: "c1".into(), kind: ChannelKind::Email, name: "ops".into(), host: "mail.example.com".into(), on: false, ctxs: vec!["shop-prod".into()], broken: true, minor: true, avail: true, solved: false, ns: vec!["!kube-*".into()], names: vec!["web-*".into()], cap: 4, extra };
        assert_eq!(Channel::from_json(&c.json()), Some(c.clone()));
        // Nothing secret in it: there's no place for one.
        let j = c.json().to_string();
        assert!(!j.contains("password") && !j.contains("token") && !j.contains("address"));
        // What isn't a channel is left out; what's missing takes its default.
        assert_eq!(Channel::from_json(&serde_json::json!({"id": "x", "kind": "carrier-pigeon"})), None);
        assert_eq!(Channel::from_json(&serde_json::json!({"kind": "slack"})), None);
        let d = Channel::from_json(&serde_json::json!({"id": "x", "kind": "slack"})).unwrap();
        assert!(d.on && d.broken && !d.minor && d.solved && d.cap == 10);
    }

    #[test]
    fn air_gapped() {
        assert_eq!(kinds_offered(true), vec![ChannelKind::Slack, ChannelKind::Mattermost, ChannelKind::Email]);
        assert_eq!(kinds_offered(false), ChannelKind::ALL.to_vec());
        assert!(paused(ChannelKind::Signal, true) && !paused(ChannelKind::Slack, true) && !paused(ChannelKind::Signal, false));
    }

    #[test]
    fn kinds_by_name() {
        for k in ChannelKind::ALL {
            assert_eq!(ChannelKind::from_id(k.id()), Some(k));
            assert!(!k.label().is_empty());
        }
        assert_eq!(ChannelKind::ALL.iter().map(|k| k.id()).collect::<HashSet<_>>().len(), 9);
    }

    #[test]
    fn secrets() {
        assert_eq!(secret_name("c1", "Hooks.Slack.com"), "report-c1@hooks.slack.com");
        let s = Secret { address: "https://hooks.slack.com/services/T/B/x".into(), token: "t".into(), password: "p".into() };
        assert_eq!(Secret::from_text(&s.to_text()), s);
        assert_eq!(format!("{s:?}"), "Secret(..)");
    }

    fn chan(id: &str) -> Channel {
        Channel { id: id.into(), kind: ChannelKind::Slack, name: "#ops".into(), host: "hooks.slack.com".into(), ..Default::default() }
    }

    fn names() -> HashMap<String, String> {
        let mut n = HashMap::new();
        n.insert("admin@shop-prod.192.0.2.10:6443".to_string(), "shop-prod".to_string());
        n
    }

    fn case(id: u64, first: i64, cause: &str) -> Facts {
        Facts { id, ctx: "admin@shop-prod.192.0.2.10:6443".into(), tone: Tone::Danger, old: false, put_aside: false, first, gone: None, cause: cause.into(), kind: Kind::Deployments, ns: "shop".into(), name: "web".into(), head: "0/3 pods ready".into() }
    }

    fn sends(d: &[Do]) -> Vec<&str> {
        d.iter().filter_map(|x| if let Do::Send(c, _) = x { Some(c.id.as_str()) } else { None }).collect()
    }

    #[test]
    fn who_wants_what() {
        let p = Event::Problem;
        let mut c = chan("a");
        assert!(wants(&c, "x", Tone::Danger, false, &p));
        // Not for what was there when watching began, nor when it's off.
        assert!(!wants(&c, "x", Tone::Danger, true, &p));
        c.on = false;
        assert!(!wants(&c, "x", Tone::Danger, false, &p) && !wants(&c, "x", Tone::Danger, false, &Event::Solved) && !wants(&c, "x", Tone::Danger, false, &Event::More(2)));
        c.on = true;
        // Only its clusters.
        c.ctxs = vec!["x".into()];
        assert!(wants(&c, "x", Tone::Danger, false, &p) && !wants(&c, "y", Tone::Danger, false, &p));
        // Not quite right only when ticked.
        assert!(!wants(&c, "x", Tone::Warning, false, &p));
        c.minor = true;
        assert!(wants(&c, "x", Tone::Warning, false, &p));
        // Solved only when ticked.
        assert!(wants(&c, "x", Tone::Danger, false, &Event::Solved));
        c.solved = false;
        assert!(!wants(&c, "x", Tone::Danger, false, &Event::Solved));
        // More when it wants problems at all.
        assert!(wants(&c, "", Tone::Danger, false, &Event::More(3)));
        c.broken = false;
        c.minor = false;
        assert!(!wants(&c, "x", Tone::Danger, false, &p) && !wants(&c, "", Tone::Danger, false, &Event::More(3)));
        // Muted or fine is never a problem.
        assert!(!wants(&chan("b"), "x", Tone::Muted, false, &p));
    }

    #[test]
    fn presets_from_the_ticks_and_back() {
        // A channel from before the presets: what it sent, it still sends.
        let old = Channel::from_json(&serde_json::json!({"id": "c1", "kind": "slack", "broken": true, "minor": true})).unwrap();
        assert_eq!((Preset::of(&old), old.avail, old.ns.clone(), old.names.clone()), (Some(Preset::Everything), false, vec![], vec![]));
        assert_eq!(Preset::of(&chan("a")), Some(Preset::Critical));
        let only = Channel::from_json(&serde_json::json!({"id": "c2", "kind": "slack", "broken": false, "minor": true})).unwrap();
        assert_eq!(Preset::of(&only), Some(Preset::MinorOnly));
        for p in Preset::OFFERED {
            let (broken, minor, avail) = p.ticks();
            assert_eq!(Preset::from_ticks(broken, minor, avail), Some(p));
            assert!(!p.includes().is_empty() && !p.label().is_empty());
        }
        assert_eq!(Preset::from_ticks(false, false, true), None);
        // Kept and read back; a word that isn't a name is dropped when read.
        let mut c = chan("a");
        (c.avail, c.minor, c.ns, c.names) = (true, true, vec!["shop".into(), "!kube-*".into()], vec!["web-*".into()]);
        assert_eq!(Channel::from_json(&c.json()), Some(c.clone()));
        let mut j = c.json();
        j["names"] = serde_json::json!(["web-*", "a b", "x@example.com", "API"]);
        assert_eq!(Channel::from_json(&j).unwrap().names, vec!["web-*".to_string(), "api".to_string()]);
    }

    #[test]
    fn what_is_about_availability() {
        let now = 1_800_000_000;
        let d = |spec: Value, status: Value| serde_json::json!({"metadata": {"name": "web", "generation": 1}, "spec": spec, "status": status});
        let head = |k: Kind, o: &Value| face::verdict(k, o, now).1;
        // From Kubedog's own verdicts, so a change in their words shows here.
        let short = d(serde_json::json!({"replicas": 3}), serde_json::json!({"replicas": 3, "readyReplicas": 2, "updatedReplicas": 3, "observedGeneration": 1}));
        assert!(availability(Kind::Deployments, &head(Kind::Deployments, &short)));
        let paused = d(serde_json::json!({"replicas": 3, "paused": true}), serde_json::json!({"replicas": 3, "readyReplicas": 3, "updatedReplicas": 3, "observedGeneration": 1}));
        assert_eq!(face::verdict(Kind::Deployments, &paused, now).0, Tone::Warning);
        assert!(!availability(Kind::Deployments, &head(Kind::Deployments, &paused)));
        let rolling = d(serde_json::json!({"replicas": 3}), serde_json::json!({"replicas": 1, "readyReplicas": 0, "updatedReplicas": 1, "observedGeneration": 1}));
        assert_eq!(face::verdict(Kind::Deployments, &rolling, now).0, Tone::Warning);
        assert!(availability(Kind::Deployments, &head(Kind::Deployments, &rolling)));
        let ds = serde_json::json!({"metadata": {"name": "agent"}, "spec": {}, "status": {"desiredNumberScheduled": 4, "numberReady": 1, "updatedNumberScheduled": 4}});
        assert!(availability(Kind::DaemonSets, &head(Kind::DaemonSets, &ds)));
        let sts = serde_json::json!({"metadata": {"name": "db"}, "spec": {"replicas": 3}, "status": {"replicas": 3, "readyReplicas": 1}});
        assert!(availability(Kind::StatefulSets, &head(Kind::StatefulSets, &sts)));
        let pending = serde_json::json!({"metadata": {"name": "data"}, "status": {"phase": "Pending"}});
        assert!(availability(Kind::PersistentVolumeClaims, &head(Kind::PersistentVolumeClaims, &pending)));
        let odd = serde_json::json!({"metadata": {"name": "data"}, "status": {"phase": "Odd"}});
        assert!(!availability(Kind::PersistentVolumeClaims, &head(Kind::PersistentVolumeClaims, &odd)));
        let pressed = serde_json::json!({"metadata": {"name": "node-1"}, "spec": {}, "status": {"conditions": [{"type": "Ready", "status": "True"}, {"type": "MemoryPressure", "status": "True", "message": "low"}]}});
        assert_eq!(face::verdict(Kind::Nodes, &pressed, now).0, Tone::Warning);
        assert!(!availability(Kind::Nodes, &head(Kind::Nodes, &pressed)));
        let cordoned = serde_json::json!({"metadata": {"name": "node-1"}, "spec": {"unschedulable": true}, "status": {"conditions": [{"type": "Ready", "status": "True"}]}});
        assert!(!availability(Kind::Nodes, &head(Kind::Nodes, &cordoned)));
        let leaving = serde_json::json!({"metadata": {"name": "web", "deletionTimestamp": "2027-01-15T08:00:00Z"}, "spec": {"replicas": 3}, "status": {}});
        assert!(!availability(Kind::Deployments, &head(Kind::Deployments, &leaving)));
        assert!(!availability(Kind::Deployments, "3/3 pods ready") && !availability(Kind::Deployments, "x/y pods ready"));
    }

    #[test]
    fn scopes() {
        let w = |t: &str| scope_words(t).unwrap();
        assert_eq!(w(" shop, team-* !kube-*,,shop "), vec!["shop", "team-*", "!kube-*"]);
        assert_eq!(w(""), Vec::<String>::new());
        assert_eq!(w("Shop"), vec!["shop"]);
        for bad in ["a/b", "x@example.com", "!", "web_1", "\"web\""] {
            assert!(scope_words(bad).is_err(), "{bad}");
        }
        assert!(scope_words(&(0..31).map(|i| format!("n{i}")).collect::<Vec<_>>().join(",")).is_err());
        // Nothing listed: all. Only words with !: all but those. Words without: only those.
        assert!(in_scope(&[], "shop") && in_scope(&[], ""));
        let not_sys = w("!kube-*, !openshift-*");
        assert!(in_scope(&not_sys, "shop") && !in_scope(&not_sys, "kube-system") && !in_scope(&not_sys, "openshift-dns"));
        let teams = w("team-*, shop, !team-old");
        assert!(in_scope(&teams, "team-a") && in_scope(&teams, "shop") && !in_scope(&teams, "team-old") && !in_scope(&teams, "data"));
        // A node has no namespace: left out when namespaces are listed, not by the ones with !.
        assert!(!in_scope(&teams, "") && in_scope(&not_sys, ""));
        assert!(in_scope(&w("*-canary"), "web-canary") && !in_scope(&w("!*-canary"), "web-canary") && in_scope(&w("!*-canary"), "web"));
    }

    #[test]
    fn which_case_goes_where() {
        let mut c = chan("a");
        let broken = case(1, 0, "");
        let mut short = case(2, 0, "");
        (short.tone, short.head) = (Tone::Warning, "2/3 pods ready".into());
        let mut leaving = case(3, 0, "");
        (leaving.tone, leaving.head) = (Tone::Warning, "Terminating for 2h".into());
        let mut node = case(4, 0, "");
        (node.kind, node.ns, node.name, node.head) = (Kind::Nodes, String::new(), "node-1".into(), "Not ready".into());
        let all = [&broken, &short, &leaving, &node];
        let goes_to = |c: &Channel| all.iter().map(|f| goes(c, f)).collect::<Vec<_>>();
        // Critical only (the default).
        assert_eq!(goes_to(&c), vec![true, false, false, true]);
        (c.broken, c.minor, c.avail) = Preset::Availability.ticks();
        assert_eq!(goes_to(&c), vec![true, true, false, true]);
        (c.broken, c.minor, c.avail) = Preset::Everything.ticks();
        assert_eq!(goes_to(&c), vec![true, true, true, true]);
        (c.broken, c.minor, c.avail) = Preset::MinorOnly.ticks();
        assert_eq!(goes_to(&c), vec![false, true, true, false]);
        // Scopes: namespaces (the node is left out once namespaces are listed), names, clusters.
        (c.broken, c.minor, c.avail) = Preset::Everything.ticks();
        c.ns = vec!["shop".into()];
        assert_eq!(goes_to(&c), vec![true, true, true, false]);
        c.ns = vec!["!shop".into()];
        assert_eq!(goes_to(&c), vec![false, false, false, true]);
        c.ns = vec![];
        c.names = vec!["!web".into()];
        assert_eq!(goes_to(&c), vec![false, false, false, true]);
        c.names = vec!["node-*".into()];
        assert_eq!(goes_to(&c), vec![false, false, false, true]);
        c.names = vec![];
        c.ctxs = vec!["other".into()];
        assert_eq!(goes_to(&c), vec![false, false, false, false]);
        c.ctxs = vec![];
        c.on = false;
        assert_eq!(goes_to(&c), vec![false, false, false, false]);
        // decide_problem follows it: a case out of scope goes nowhere, and says nothing.
        let mut rep = Reports::default();
        let mut d = chan("d");
        d.names = vec!["api-*".into()];
        assert!(decide_problem(&broken, &[d.clone()], &names(), &mut rep, 100, false, false).is_empty());
        d.names = vec!["web*".into()];
        assert_eq!(sends(&decide_problem(&case(9, 0, ""), &[d], &names(), &mut rep, 100, false, false)), vec!["d"]);
    }

    #[test]
    fn ten_an_hour() {
        let mut q = VecDeque::new();
        for t in 0..10 {
            assert!(under_cap(&mut q, t * 60, 10));
            q.push_back(t * 60);
        }
        // The eleventh in that hour is held; an hour after the first, one may go.
        assert!(!under_cap(&mut q, 700, 10));
        assert!(under_cap(&mut q, 3600, 10));
        assert_eq!(q.len(), 9);
        assert!(!under_cap(&mut VecDeque::new(), 0, 0));
    }

    #[test]
    fn held_ones_become_one_line() {
        let chans = vec![chan("a")];
        let mut rep = Reports::default();
        let now = 10_000;
        rep.sent.insert("a".into(), (0..10).map(|i| now - 100 + i).collect());
        let n = names();
        let mut held = 0;
        for id in 1..=4 {
            let d = decide_problem(&case(id, now - 30, "It runs out of memory"), &chans, &n, &mut rep, now, false, false);
            assert_eq!(d, vec![Do::Hold(chans[0].clone(), "shop-prod".into())]);
            hold(&mut rep, "a", "shop-prod", now);
            held += 1;
        }
        assert_eq!(rep.held["a"], held);
        // Still over the limit: nothing yet.
        assert!(mores(&mut rep, &chans, now + 60, false).is_empty());
        // An hour later: one line for all four.
        let m = mores(&mut rep, &chans, now + 3600, false);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].1, more("shop-prod", 4, now, now + 3600, 10));
        assert_eq!(m[0].1.event, Event::More(4));
        assert!(rep.held_by.is_empty() && rep.held.get("a").copied().unwrap_or(0) == 0);
        assert!(mores(&mut rep, &chans, now + 3700, false).is_empty());
        // A channel that's gone forgets its own.
        hold(&mut rep, "gone", "shop-prod", now);
        mores(&mut rep, &chans, now, false);
        assert!(rep.held_by.is_empty() && !rep.held.contains_key("gone"));
        // Paused by Air-gapped keeps them.
        let sig = Channel { kind: ChannelKind::Signal, ..chan("s") };
        hold(&mut rep, "s", "shop-prod", now);
        assert!(mores(&mut rep, std::slice::from_ref(&sig), now, true).is_empty());
        assert_eq!(rep.held["s"], 1);
        // While a channel asked to wait, it waits.
        rep.wait.insert("s".into(), now + 10);
        assert!(mores(&mut rep, std::slice::from_ref(&sig), now, false).is_empty());
        assert_eq!(mores(&mut rep, std::slice::from_ref(&sig), now + 10, false).len(), 1);
    }

    #[test]
    fn the_message() {
        let n = names();
        let ctx = "admin@shop-prod.192.0.2.10:6443";
        let m = message(&n, ctx, Event::Problem, Kind::Deployments, "shop", "web", "0/3 pods ready", "It runs out of memory", 100, 200).unwrap();
        // Nothing but the fixed fields, as they are.
        assert_eq!(m, Message { ctx_label: "shop-prod".into(), event: Event::Problem, kind: "deployment".into(), ns: "shop".into(), name: "web".into(), state: "0/3 pods ready".into(), cause: "It runs out of memory".into(), since: 100, now: 200, cap: 0 });
        // The cluster is its short name, never the context's name or a part of it.
        let all = format!("{m:?}");
        assert!(!all.contains('@') && !all.contains("192.0.2.10") && !all.contains("admin"));
        // No short name, no message; nor one that holds an address or an account.
        assert!(message(&HashMap::new(), ctx, Event::Problem, Kind::Deployments, "shop", "web", "x", "", 1, 2).is_none());
        for bad in ["", "  ", "admin@shop", "192.0.2.10:6443", "https://x"] {
            let mut b = HashMap::new();
            b.insert(ctx.to_string(), bad.to_string());
            assert!(message(&b, ctx, Event::Problem, Kind::Deployments, "shop", "web", "x", "", 1, 2).is_none(), "{bad}");
        }
        // A text that looks like a token is taken out.
        let tok = "a8Kq2Zx9Lm4Np7Rt1Vw3Yb6Cd0Ef5Gh";
        let m = message(&n, ctx, Event::Problem, Kind::Pods, "shop", "web-1", &format!("token={tok}"), "", 1, 2).unwrap();
        assert!(!format!("{m:?}").contains(tok), "{m:?}");
        // Plain values come through as they are.
        let m = message(&n, ctx, Event::Problem, Kind::PersistentVolumeClaims, "shop", "data-db-2", "Pending", "", 1, 2).unwrap();
        assert_eq!((m.name.as_str(), m.state.as_str(), m.kind.as_str()), ("data-db-2", "Pending", "volume claim"));
        // No cause yet says so; a cause that's not Kubedog's own words is not sent.
        assert_eq!(m.cause, companion::NO_CAUSE);
        let m = message(&n, ctx, Event::Problem, Kind::Pods, "shop", "web-1", "x", "Warning: some text of an event", 1, 2).unwrap();
        assert_eq!(m.cause, "see Kubedog");
        // Solved says for how long it was broken.
        assert_eq!(fine_again(0, 34 * 60 + 10), "is fine again, after 34 minutes");
        assert_eq!(fine_again(0, 20), "is fine again, after 1 minute");
    }

    #[test]
    fn when_it_goes() {
        assert!(!named("") && !named(companion::NO_CAUSE) && named("It runs out of memory"));
        // Not before the cause is named; after the deadline anyway; never twice.
        assert!(!due(100, "", 120, false) && !due(100, companion::NO_CAUSE, 159, false));
        assert!(due(100, "It runs out of memory", 101, false) && due(100, companion::NO_CAUSE, 160, false));
        assert!(!due(100, "It runs out of memory", 500, true));

        let chans = vec![chan("a"), chan("b")];
        let (n, mut rep) = (names(), Reports::default());
        let now = 1000;
        assert!(decide_problem(&case(1, now - 20, companion::NO_CAUSE), &chans, &n, &mut rep, now, false, false).is_empty());
        let d = decide_problem(&case(1, now - 20, "It runs out of memory"), &chans, &n, &mut rep, now, false, false);
        assert_eq!(sends(&d), vec!["a", "b"]);
        // Once per case and channel, whatever comes later (investigated, the deadline).
        assert!(decide_problem(&case(1, now - 100, "It runs out of memory"), &chans, &n, &mut rep, now, false, false).is_empty());
        // The deadline, without a cause.
        let d = decide_problem(&case(2, now - 60, ""), &chans, &n, &mut rep, now, false, false);
        let Do::Send(_, m) = &d[0] else { panic!("{d:?}") };
        assert_eq!(m.cause, companion::NO_CAUSE);
        // Old and solved ones never.
        let mut o = case(3, 0, "It runs out of memory");
        o.old = true;
        assert!(decide_problem(&o, &chans, &n, &mut rep, now, false, false).is_empty());
        o.old = false;
        o.gone = Some(now);
        assert!(decide_problem(&o, &chans, &n, &mut rep, now, false, false).is_empty());
        // No short name: said once, nothing sent.
        let mut x = case(4, 0, "It runs out of memory");
        x.ctx = "other".into();
        assert_eq!(decide_problem(&x, &chans, &n, &mut rep, now, false, false), vec![Do::Skip(None, "Give this cluster a name for reports.".into())]);
        assert!(decide_problem(&x, &chans, &n, &mut rep, now, false, false).is_empty());
        // Paused by Air-gapped: said, not sent, not held.
        let sig = vec![Channel { kind: ChannelKind::Signal, ..chan("s") }];
        assert_eq!(decide_problem(&case(5, 0, "x"), &sig, &n, &mut rep, now, true, false), vec![Do::Skip(Some("s".into()), "Paused: Air-gapped is on.".into())]);
        // Send again: once more, to each that wants it.
        assert_eq!(sends(&decide_problem(&case(1, 0, "x"), &chans, &n, &mut rep, now, false, true)), vec!["a", "b"]);
    }

    #[test]
    fn solved_only_where_its_problem_went() {
        let mut chans = vec![chan("a"), chan("b"), chan("c")];
        chans[2].solved = false;
        let (n, mut rep) = (names(), Reports::default());
        let mut f = case(1, 1000, "x");
        f.gone = Some(1000 + 34 * 60);
        let got = vec!["a".to_string(), "c".to_string()];
        let d = decide_solved(&f, &chans, &n, &mut rep, &got, 5000, false);
        assert_eq!(sends(&d), vec!["a"]);
        let Do::Send(_, m) = &d[0] else { panic!() };
        assert_eq!((m.event, m.state.as_str(), m.since, m.now), (Event::Solved, "is fine again, after 34 minutes", 1000, 1000 + 34 * 60));
        assert!(decide_solved(&f, &chans, &n, &mut rep, &got, 5000, false).is_empty());
        assert!(decide_solved(&case(2, 0, "x"), &chans, &n, &mut rep, &[], 5000, false).is_empty());
    }

    #[test]
    fn addresses() {
        use ChannelKind::*;
        let ok = |k, t: &str| check_address(k, t).unwrap_or_else(|e| panic!("{t}: {e}"));
        assert_eq!(ok(Slack, "https://hooks.slack.com/services/T0/B0/x1"), ("hooks.slack.com".into(), true));
        assert_eq!(ok(Discord, "https://discord.com/api/webhooks/1/x"), ("discord.com".into(), true));
        assert_eq!(ok(Discord, "https://discordapp.com/api/webhooks/1/x"), ("discordapp.com".into(), true));
        assert_eq!(ok(Teams, "https://prod-01.westeurope.logic.azure.com:443/workflows/a/triggers/manual/paths/invoke?sig=x"), ("prod-01.westeurope.logic.azure.com".into(), true));
        assert_eq!(ok(Teams, "https://default1.environment.api.powerplatform.com/powerautomate/x"), ("default1.environment.api.powerplatform.com".into(), true));
        assert_eq!(ok(Mattermost, "https://chat.example.com/hooks/abc"), ("chat.example.com".into(), false));
        assert_eq!(ok(Webhook, "https://alerts.example.com/in"), ("alerts.example.com".into(), false));
        assert_eq!(ok(Signal, "http://127.0.0.1:8080"), ("127.0.0.1".into(), false));
        assert_eq!(ok(Telegram, ""), ("api.telegram.org".into(), true));
        assert_eq!(ok(WhatsApp, " "), ("graph.facebook.com".into(), true));
        assert_eq!(ok(Email, "Mail.Example.com"), ("mail.example.com".into(), false));
        let bad = [
            (Slack, "http://hooks.slack.com/services/T0/B0/x1"),
            (Slack, "https://hooks.slack.com.example.com/services/T0/B0/x1"),
            (Slack, "https://hooks.slack.com@example.com/services/T0/B0/x1"),
            (Slack, "https://hooks.slack.com/services/"),
            (Slack, "https://example.com/services/T0/B0/x1"),
            (Discord, "https://example.com/api/webhooks/1/x"),
            (Teams, "https://xlogic.azure.com/workflows/x"),
            (Teams, "https://outlook.office.com/webhook/x"),
            (Mattermost, "http://chat.example.com/hooks/abc"),
            (Mattermost, "http://localhost:8065/hooks/abc"),
            (Mattermost, "http://127.0.0.2/hooks/abc"),
            (Mattermost, "https://admin:pass1234@chat.example.com/hooks/abc"),
            (Webhook, "ftp://alerts.example.com/in"),
            (Webhook, "alerts.example.com/in"),
            (Webhook, "https://alerts.example.com/a b"),
            (Webhook, ""),
            (Telegram, "https://api.telegram.org/bot1:x/sendMessage"),
            (WhatsApp, "https://graph.facebook.com/v1/1/messages"),
            (Email, "smtp://mail.example.com"),
            (Email, "admin@mail.example.com"),
            (Email, "mail.example.com:587"),
        ];
        for (k, t) in bad {
            let e = check_address(k, t).expect_err(t);
            // The error never holds the address, nor its host.
            assert!(!e.is_empty());
            let host = ai::host_of(t);
            // (Slack's and Discord's own host may be named: it's theirs, not the one typed.)
            assert!((t.trim().is_empty() || !e.contains(t.trim())) && (host.is_empty() || cloud_host(&host) || !e.contains(&host)), "{t}: {e}");
        }
        assert!(!cloud_host("chat.example.com") && cloud_host("hooks.slack.com") && cloud_host("api.telegram.org") && cloud_host("graph.facebook.com"));
    }

    #[test]
    fn the_gate() {
        use ChannelKind::*;
        assert!(gate(true, false, false, false, Signal).is_ok() && gate(true, false, false, true, Slack).is_ok());
        assert!(gate(true, true, false, false, Slack).is_err());
        assert!(gate(true, false, true, false, Slack).is_err());
        assert!(gate(false, false, false, false, Slack).is_err());
        assert_eq!(gate(true, false, false, true, Signal), Err("Paused: Air-gapped is on.".into()));
    }

    #[test]
    fn tries_three_times() {
        use channels::Fail;
        let s = Secret { address: "https://hooks.slack.com/services/T0/B0/x1".into(), ..Default::default() };
        let run = |answers: Vec<Result<(), Fail>>| {
            let mut a = answers.into_iter();
            let mut slept = vec![];
            let o = retrying(|| a.next().unwrap_or(Ok(())), |x| slept.push(x), &s, &|| true);
            (o.result, o.retry_after, slept, a.count())
        };
        assert_eq!(run(vec![Ok(())]), (Ok(()), None, vec![], 0));
        assert_eq!(run(vec![Err(Fail::Again(None, "Busy.".into())), Err(Fail::Again(Some(5), "Busy.".into())), Ok(())]), (Ok(()), None, vec![2, 5], 0));
        // Three times at most, and the last wait is given back.
        let (r, after, slept, left) = run(vec![Err(Fail::Again(None, "Nothing answers at that address.".into())), Err(Fail::Again(None, "x".into())), Err(Fail::Again(Some(7), "Nothing answers at that address.".into())), Ok(())]);
        assert_eq!((r, after, slept, left), (Err("Nothing answers at that address. Tried 3 times.".into()), Some(7), vec![2, 2], 1));
        // Stop is the end; a long wait isn't slept but kept for later.
        assert_eq!(run(vec![Err(Fail::Stop("Not found.".into())), Ok(())]), (Err("Not found.".into()), None, vec![], 1));
        assert_eq!(run(vec![Err(Fail::Again(Some(600), "Too many.".into())), Ok(())]), (Err("Too many.".into()), Some(600), vec![], 1));
        // A text that holds the secret becomes fixed words.
        assert_eq!(run(vec![Err(Fail::Stop(format!("refused: {}", s.address)))]).0, Err("It couldn't be sent.".into()));
    }

    #[test]
    fn the_thread_without_a_network() {
        let ch = chan("a");
        let m = made_up("shop-prod", 1000);
        let never_post = |_: &channels::Dest, _: &Value| -> Result<(), channels::Fail> { panic!("posted") };
        let never_mail = |_: &channels::Mail, _: &str, _: &str| -> Result<(), channels::Fail> { panic!("mailed") };
        // No secret, or a keychain that can't be read: nothing goes, fixed words.
        assert_eq!(deliver(&ch, &m, || Ok(None), "", never_post, never_mail, |_| {}, &|| true).result, Err("It needs its address again.".into()));
        assert_eq!(deliver(&ch, &m, || Err("keychain says: report-a@hooks.slack.com".into()), "", never_post, never_mail, |_| {}, &|| true).result, Err("The system's keychain couldn't be read.".into()));
        // With a made-up secret it goes as far as channels.rs lets it, and never says the address.
        let s = Secret { address: "https://hooks.slack.com/services/T0/B0/x1".into(), ..Default::default() };
        let r = deliver(&ch, &m, || Ok(Some(s.clone())), "", |_, _| Ok(()), never_mail, |_| {}, &|| true).result;
        if let Err(e) = r {
            assert!(!e.contains("hooks.slack.com") && !e.contains("x1"), "{e}");
        }
    }

    #[test]
    fn each_body_on_its_own() {
        use channels::Fail;
        use std::cell::RefCell;
        let s = Secret::default();
        let (b1, b2) = (serde_json::json!({"to": "1"}), serde_json::json!({"to": "2"}));
        // The first is busy once, then goes; the second goes once, not again.
        let posted = RefCell::new(vec![]);
        let busy = RefCell::new(1);
        let r = post_all(
            &[b1.clone(), b2.clone()],
            |b| {
                posted.borrow_mut().push(b["to"].as_str().unwrap().to_string());
                if b == &b1 && *busy.borrow() > 0 {
                    *busy.borrow_mut() -= 1;
                    return Err(Fail::Again(Some(1), "Busy.".into()));
                }
                Ok(())
            },
            |_| {},
            &s,
            &|| true,
        );
        assert_eq!(r, Outcome { result: Ok(()), retry_after: None, partly: false, maybe_arrived: false });
        assert_eq!(*posted.borrow(), vec!["1", "1", "2"]);
        // Stopped at the first: the second never goes.
        let posted = RefCell::new(vec![]);
        let r = post_all(
            &[b1.clone(), b2.clone()],
            |b| {
                posted.borrow_mut().push(b["to"].as_str().unwrap().to_string());
                Err(Fail::Stop("Not found.".into()))
            },
            |_| {},
            &s,
            &|| true,
        );
        assert_eq!((r.result, r.partly, posted.borrow().clone()), (Err("Not found.".into()), false, vec!["1".to_string()]));
        assert!(post_all(&[], |_| Ok(()), |_| {}, &s, &|| true).result.is_err());
        // The first went, the second was asked to wait long: partly sent, and the wait is given back.
        let r = post_all(&[b1.clone(), b2.clone(), serde_json::json!({"to": "3"})], |b| if b == &b2 { Err(Fail::Again(Some(120), "It asked to wait: too many messages.".into())) } else { Ok(()) }, |_| {}, &s, &|| true);
        assert_eq!((r.partly, r.retry_after), (true, Some(120)));
        assert_eq!(r.result, Err("Sent to 1 of 3; the rest didn't get it: It asked to wait: too many messages.".into()));
    }

    #[test]
    fn switched_off_on_its_way_stops_the_thread() {
        use channels::Fail;
        use std::cell::{Cell, RefCell};
        let s = Secret::default();
        // Busy, a wait of 25 seconds, and meanwhile it was switched off: not tried again.
        let tries = Cell::new(0);
        let may = Cell::new(true);
        let r = retrying(
            || {
                tries.set(tries.get() + 1);
                Err(Fail::Again(Some(25), "The service had trouble (503).".into()))
            },
            |_| may.set(false),
            &s,
            &|| may.get(),
        );
        assert_eq!((r.result, tries.get()), (Err(STOPPED.into()), 1));
        // Between two recipients: the second isn't sent to.
        let posted = RefCell::new(0);
        let r = post_all(&[serde_json::json!({}), serde_json::json!({})], |_| {
            *posted.borrow_mut() += 1;
            may.set(false);
            Ok(())
        }, |_| {}, &s, &|| { may.get() || *posted.borrow() == 0 });
        assert_eq!((*posted.borrow(), r.partly), (1, true));
        // Whether it may still go: the room, the channel there with its host, on, not paused.
        let mut chans = vec![chan("a")];
        assert!(still_goes(&chans, "a", "hooks.slack.com", false, false));
        assert!(!still_goes(&chans, "a", "hooks.slack.com", true, false));
        assert!(!still_goes(&chans, "b", "hooks.slack.com", false, false));
        assert!(!still_goes(&chans, "a", "chat.example.com", false, false));
        chans[0].on = false;
        assert!(!still_goes(&chans, "a", "hooks.slack.com", false, false));
        let sig = vec![Channel { kind: ChannelKind::Signal, host: "127.0.0.1".into(), ..chan("s") }];
        assert!(still_goes(&sig, "s", "127.0.0.1", false, false) && !still_goes(&sig, "s", "127.0.0.1", false, true));
    }

    #[test]
    fn the_flag_of_a_send_on_its_way_follows_the_settings() {
        let (mut a, _) = sending_app();
        let go = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        a.reports.live.push(("a".into(), "hooks.slack.com".into(), go.clone()));
        let ord = std::sync::atomic::Ordering::SeqCst;
        a.report_tick();
        assert!(go.load(ord));
        // The Incident Room switched off: told at the next frame.
        a.prefs.powers.insert("incident".into(), "off".into());
        a.report_tick();
        assert!(!go.load(ord));
        a.prefs.powers.insert("incident".into(), "on".into());
        a.report_tick();
        assert!(go.load(ord));
        // The channel removed.
        a.prefs.channels.clear();
        a.report_tick();
        assert!(!go.load(ord));
        // Two on their way to one channel: the answer of one leaves the other's flag followed.
        a.prefs.channels.push(chan("a"));
        let other = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        a.reports.live.push(("a".into(), "hooks.slack.com".into(), other.clone()));
        a.on_reported("a".into(), None, Sending::Problem, Outcome { result: Ok(()), retry_after: None, partly: false, maybe_arrived: false });
        drop(go);
        a.report_tick();
        assert_eq!(a.reports.live.len(), 1);
        a.prefs.powers.insert("incident".into(), "off".into());
        a.report_tick();
        assert!(!other.load(ord));
        drop(other);
        a.report_tick();
        assert!(a.reports.live.is_empty());
    }

    #[test]
    fn worse_is_told() {
        // Not quite right, to a channel that only wants broken: nothing. Broken later: once.
        let chans = vec![chan("a")];
        let (n, mut rep) = (names(), Reports::default());
        let mut f = case(1, 0, "It runs out of memory");
        f.tone = Tone::Warning;
        assert!(decide_problem(&f, &chans, &n, &mut rep, 100, false, false).is_empty());
        assert!(decided(&rep, 1, Tone::Warning) && !decided(&rep, 1, Tone::Danger));
        f.tone = Tone::Danger;
        assert_eq!(sends(&decide_problem(&f, &chans, &n, &mut rep, 200, false, false)), vec!["a"]);
        assert!(decide_problem(&f, &chans, &n, &mut rep, 300, false, false).is_empty());
        // A channel that got it while not quite right doesn't get it twice.
        let mut both = chan("b");
        both.minor = true;
        let mut rep = Reports::default();
        f.tone = Tone::Warning;
        assert_eq!(sends(&decide_problem(&f, std::slice::from_ref(&both), &n, &mut rep, 100, false, false)), vec!["b"]);
        f.tone = Tone::Danger;
        assert!(decide_problem(&f, &[both], &n, &mut rep, 200, false, false).is_empty());
    }

    fn app() -> KubedogApp {
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        a.prefs.powers.insert("incident".into(), "on".into());
        a.prefs.channels.push(chan("a"));
        a.prefs.report_names = names();
        a
    }

    #[test]
    fn nothing_goes_from_a_picture_the_demo_or_with_the_room_off() {
        for how in 0..3 {
            let mut a = app();
            // A picture; the demo alone; the Incident Room off alone. Never without one of them here: that would
            // reach the keychain.
            match how {
                0 => {}
                1 => {
                    a.demo = true;
                    a.screenshot = None;
                }
                _ => {
                    a.prefs.powers.insert("incident".into(), "off".into());
                    a.screenshot = None;
                }
            }
            assert!(a.reports_quiet(), "{how}");
            let ch = a.prefs.channels[0].clone();
            a.report_send(&ch, made_up("shop-prod", kube::now_secs()), None);
            a.report_try("a");
            a.report_tick();
            a.report_case(1);
            a.report_solved(1);
            a.report_again(1);
            // Not a thing started, counted or written down.
            assert!(a.reports.busy.is_empty() && a.reports.sent.is_empty() && a.reports.done.is_empty() && a.companion.log.is_empty(), "{how}");
            assert!(a.rx.try_recv().is_err());
            // Try says why.
            assert!(a.reports.last.get("a").map(|l| l.1.is_err()).unwrap_or(false));
        }
    }

    /// A test app that may "send" (no picture, no demo, the Incident Room on), with a fake in place of the keychain
    /// and the network: what would have gone is in the list it gives back.
    fn sending_app() -> (KubedogApp, std::sync::Arc<std::sync::Mutex<Vec<(Channel, Message, String)>>>) {
        let mut a = app();
        a.screenshot = None;
        a.demo = false;
        a.prefs.airgapped = false;
        let fake = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        a.reports.fake = Some(fake.clone());
        assert!(!a.reports_quiet());
        (a, fake)
    }

    const CTX: &str = "admin@shop-prod.192.0.2.10:6443";

    fn real_case(id: u64, name: &str, cause: &str, ago: i64) -> companion::Case {
        let sel = Selected { ctx: CTX.into(), kind: Kind::Deployments, ns: "shop".into(), name: name.into() };
        companion::Case::for_test(id, sel, Tone::Danger, "0/3 pods ready", cause, kube::now_secs() - ago, false)
    }

    fn whats(a: &KubedogApp) -> Vec<String> {
        a.companion.log.iter().map(|l| agentpage::what(l, &|id| agentpage::chan_label(&a.prefs.channels, id))).collect()
    }

    #[test]
    fn a_real_case_is_reported_once_and_solved() {
        let (mut a, fake) = sending_app();
        // Its cause isn't named and the minute isn't over: nothing yet.
        a.companion.cases.push(real_case(7, "web", "", 10));
        a.report_case(7);
        a.report_tick();
        assert!(fake.lock().unwrap().is_empty());
        // The minute is over: sent once, with "no clear cause yet", the short name and never the context's name.
        a.companion.cases[0].first = kube::now_secs() - DEADLINE - 1;
        a.report_tick();
        a.report_tick();
        a.report_case(7);
        {
            let f = fake.lock().unwrap();
            assert_eq!(f.len(), 1);
            let (ch, m, ca) = &f[0];
            assert_eq!((ch.id.as_str(), m.ctx_label.as_str(), m.cause.as_str(), m.event, ca.as_str()), ("a", "shop-prod", companion::NO_CAUSE, Event::Problem, ""));
            assert!(!format!("{m:?}").contains("192.0.2.10") && !format!("{m:?}").contains("admin"));
        }
        assert_eq!(a.companion.cases[0].sent.len(), 1);
        let l = a.companion.log.back().unwrap();
        assert_eq!((&l.step, l.channel.as_deref(), l.case, l.note.as_str()), (&Step::Sent, Some("a"), Some(7), ""));
        assert_eq!(whats(&a).last().unwrap(), "Sent to #ops (Slack)");
        // Solved: "solved" to where the problem went, once.
        a.companion.cases[0].gone = Some(kube::now_secs());
        a.report_solved(7);
        a.report_solved(7);
        {
            let f = fake.lock().unwrap();
            assert_eq!(f.len(), 2);
            assert_eq!(f[1].1.event, Event::Solved);
        }
        assert_eq!(a.companion.cases[0].solved_sent.len(), 1);
        assert_eq!(whats(&a).last().unwrap(), "Sent \"solved\" to #ops (Slack)");
        // The card says both, per channel.
        let c = &a.companion.cases[0];
        let f = agentpage::CaseFacts { old: false, put_aside: false, first: c.first, cause: &c.cause, gone: true, sent: &c.sent, solved_sent: &c.solved_sent, named: true, wanted: 1, held: false };
        assert!(agentpage::case_lines(&f, kube::now_secs(), &|id| format!("#{id}"), &|_| "now".into())[0].1.starts_with("Sent to #a: problem now, solved now"));
    }

    #[test]
    fn a_named_cause_goes_at_once_and_old_ones_never() {
        let (mut a, fake) = sending_app();
        a.companion.cases.push(real_case(1, "web", "It runs out of memory", 5));
        let mut old = real_case(2, "db", "It runs out of memory", 500);
        old.old = true;
        a.companion.cases.push(old);
        a.report_case(1);
        a.report_case(2);
        a.report_tick();
        let f = fake.lock().unwrap();
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].1.name.as_str(), f[0].1.cause.as_str()), ("web", "It runs out of memory"));
    }

    #[test]
    fn nothing_leaves_without_a_name_or_when_paused() {
        let (mut a, fake) = sending_app();
        // A name from prefs.json or a file that can't be one counts as none.
        a.prefs.report_names.insert(CTX.into(), "admin@shop-prod".into());
        a.companion.cases.push(real_case(1, "web", "It runs out of memory", 5));
        a.report_case(1);
        assert!(fake.lock().unwrap().is_empty());
        assert_eq!(a.companion.log.back().map(|l| l.step.clone()), Some(Step::NotSent("Give this cluster a name for reports.".into())));
        // Air-gapped pauses a Signal channel: the gate refuses before anything leaves.
        let (mut a, fake) = sending_app();
        a.prefs.channels = vec![Channel { kind: ChannelKind::Signal, host: "127.0.0.1".into(), ..chan("s") }];
        a.prefs.airgapped = true;
        a.companion.cases.push(real_case(1, "web", "It runs out of memory", 5));
        a.report_case(1);
        let ch = a.prefs.channels[0].clone();
        a.report_send(&ch, made_up("shop-prod", kube::now_secs()), None);
        assert!(fake.lock().unwrap().is_empty());
        assert!(whats(&a).iter().all(|w| w.starts_with("Not sent to #ops (Signal)")), "{:?}", whats(&a));
        assert!(whats(&a).iter().any(|w| w.ends_with("Paused: Air-gapped is on")));
    }

    #[test]
    fn over_the_limit_held_then_one_line() {
        let (mut a, fake) = sending_app();
        a.prefs.channels[0].cap = 1;
        a.companion.cases.push(real_case(1, "web", "It runs out of memory", 5));
        a.companion.cases.push(real_case(2, "api", "It runs out of memory", 5));
        a.report_case(1);
        a.report_case(2);
        assert_eq!(fake.lock().unwrap().len(), 1);
        let l = a.companion.log.back().unwrap();
        assert_eq!((&l.step, l.case, l.channel.as_deref()), (&Step::Held, Some(2), Some("a")));
        assert_eq!(whats(&a).last().unwrap(), "Held back for #ops (Slack): more than 1 message this hour");
        // An hour later: one line, which names the limit.
        for t in a.reports.sent.values_mut().flat_map(|q| q.iter_mut()) {
            *t -= 3600;
        }
        a.report_tick();
        let f = fake.lock().unwrap();
        assert_eq!(f.len(), 2);
        assert_eq!((f[1].1.event, f[1].1.cap), (Event::More(1), 1));
        assert_eq!(channels::lines(&f[1].1)[1], "More than 1 message this hour, so the rest are in Kubedog > Ai Agent");
    }

    #[test]
    fn a_failed_send_is_one_line_per_channel() {
        let (mut a, fake) = sending_app();
        a.prefs.channels.push(chan("b"));
        a.reports.answer = Some(Outcome { result: Err("Nothing answers at that address.".into()), retry_after: None, partly: false, maybe_arrived: false });
        a.companion.cases.push(real_case(1, "web", "It runs out of memory", 5));
        a.report_case(1);
        assert_eq!(fake.lock().unwrap().len(), 2);
        let notsent: Vec<&Line> = a.companion.log.iter().filter(|l| matches!(l.step, Step::NotSent(_))).collect();
        assert_eq!(notsent.iter().map(|l| l.channel.as_deref()).collect::<Vec<_>>(), vec![Some("a"), Some("b")]);
        assert_eq!(whats(&a).last().unwrap(), "Not sent to #ops (Slack): Nothing answers at that address");
        // Shared authorities only for a server of your own that ticks them.
        let (mut a, fake) = sending_app();
        a.prefs.authorities = "PEM".into();
        let mut mm = Channel { kind: ChannelKind::Mattermost, host: "chat.example.com".into(), ..chan("m") };
        a.report_send(&mm, made_up("shop-prod", 1), None);
        mm.extra.insert(X_SHARED_CA.into(), "yes".into());
        a.report_send(&mm, made_up("shop-prod", 1), None);
        let mut sl = chan("a");
        sl.extra.insert(X_SHARED_CA.into(), "yes".into());
        a.report_send(&sl, made_up("shop-prod", 1), None);
        assert_eq!(fake.lock().unwrap().iter().map(|x| x.2.clone()).collect::<Vec<_>>(), vec!["", "PEM", ""]);
    }

    #[test]
    fn an_answer_is_written_down() {
        let mut a = app();
        a.reports.busy.insert("a".into());
        let no = |why: &str, after| Outcome { result: Err(why.into()), retry_after: after, partly: false, maybe_arrived: false };
        a.on_reported("a".into(), None, Sending::Try, no("Nothing answers at that address. Tried 3 times.", Some(120)));
        assert!(a.reports.busy.is_empty());
        assert!(a.reports.wait["a"] > kube::now_secs() + 100);
        assert_eq!(a.reports.last["a"].1, Err("Nothing answers at that address. Tried 3 times.".into()));
        let l = a.companion.log.back().unwrap();
        assert_eq!((&l.step, l.about.as_str(), l.channel.as_deref()), (&Step::NotSent("Nothing answers at that address. Tried 3 times.".into()), "a made-up problem", Some("a")));
        a.on_reported("a".into(), None, Sending::Try, Outcome { result: Ok(()), retry_after: None, partly: false, maybe_arrived: false });
        assert_eq!(a.companion.log.back().unwrap().step, Step::Sent);
        // A wait longer than an hour is obeyed as asked (a day at most).
        a.on_reported("a".into(), None, Sending::Problem, no("It asked to wait: too many messages.", Some(14_400)));
        assert!(a.reports.wait["a"] >= kube::now_secs() + 14_400 - 5);
        a.on_reported("a".into(), None, Sending::Problem, no("It asked to wait: too many messages.", Some(999_999)));
        assert!(a.reports.wait["a"] <= kube::now_secs() + 86_400);
    }

    #[test]
    fn a_try_isnt_counted() {
        let (mut a, fake) = sending_app();
        a.prefs.channels[0].cap = 2;
        for _ in 0..5 {
            a.report_try("a");
        }
        assert_eq!(fake.lock().unwrap().len(), 5);
        assert!(a.reports.sent.get("a").map(|q| q.is_empty()).unwrap_or(true));
        let log: Vec<&Line> = a.companion.log.iter().collect();
        assert_eq!(agentpage::sent_since(&log, 0), 0);
        assert_eq!(whats(&a).last().unwrap(), "Sent to #ops (Slack): a try");
        // A real problem afterwards goes: the hour's limit is the real ones'.
        a.companion.cases.push(real_case(1, "web", "It runs out of memory", 5));
        a.report_case(1);
        assert_eq!(fake.lock().unwrap().len(), 6);
        let log: Vec<&Line> = a.companion.log.iter().collect();
        assert_eq!(agentpage::sent_since(&log, 0), 1);
    }

    #[test]
    fn a_more_line_that_didnt_go_comes_back() {
        let (mut a, fake) = sending_app();
        hold(&mut a.reports, "a", "shop-prod", 100);
        hold(&mut a.reports, "a", "shop-prod", 120);
        hold(&mut a.reports, "a", "shop-prod", 130);
        a.reports.answer = Some(Outcome { result: Err("The service had trouble (503). Tried 3 times.".into()), retry_after: None, partly: false, maybe_arrived: false });
        a.report_tick();
        assert_eq!(fake.lock().unwrap().len(), 1);
        assert_eq!(fake.lock().unwrap()[0].1.event, Event::More(3));
        // Not sent: the 3 are held again, since the first, and the next "more problems" line waits a while.
        assert_eq!(a.reports.held_by.get(&("a".to_string(), "shop-prod".to_string())), Some(&(3, 100)));
        assert_eq!(a.reports.held["a"], 3);
        a.report_tick();
        assert_eq!(fake.lock().unwrap().len(), 1);
        // Other messages aren't held by it: a "solved" goes at once.
        assert!(!waiting(&a.reports, "a", kube::now_secs()));
        a.reports.answer = None;
        let mut done = real_case(9, "db", "It runs out of memory", 5);
        done.sent.push(("a".into(), 1, Ok(())));
        done.gone = Some(kube::now_secs());
        a.companion.cases.push(done);
        a.report_solved(9);
        assert_eq!(fake.lock().unwrap().last().unwrap().1.event, Event::Solved);
        let before = fake.lock().unwrap().len();
        // Asked to wait long: the same.
        a.reports.more_wait.clear();
        a.reports.wait.clear();
        a.reports.answer = Some(Outcome { result: Err("It asked to wait: too many messages.".into()), retry_after: Some(120), partly: false, maybe_arrived: false });
        a.report_tick();
        assert_eq!(a.reports.held["a"], 3);
        assert_eq!(fake.lock().unwrap().len(), before + 1);
        // When it goes, they're gone.
        a.reports.wait.clear();
        a.reports.more_wait.clear();
        a.reports.answer = None;
        a.report_tick();
        assert!(a.reports.held_by.is_empty() && a.reports.held.get("a").copied().unwrap_or(0) == 0);
        assert_eq!(fake.lock().unwrap().len(), before + 2);
    }

    #[test]
    fn a_more_line_that_may_have_arrived_isnt_counted_again() {
        let (mut a, fake) = sending_app();
        hold(&mut a.reports, "a", "shop-prod", 100);
        hold(&mut a.reports, "a", "shop-prod", 120);
        a.reports.answer = Some(Outcome { result: Err("It didn't answer in time. It may have arrived, so it isn't sent again.".into()), retry_after: None, partly: false, maybe_arrived: true });
        a.report_tick();
        assert_eq!(fake.lock().unwrap()[0].1.event, Event::More(2));
        // It may have arrived: the 2 aren't put back, so they're never counted twice.
        assert!(a.reports.held_by.is_empty() && a.reports.held.get("a").copied().unwrap_or(0) == 0);
        a.reports.more_wait.clear();
        a.report_tick();
        assert_eq!(fake.lock().unwrap().len(), 1);
        assert!(whats(&a).last().unwrap().contains("may have arrived"));
    }

    #[test]
    fn a_step_that_may_have_arrived_says_so() {
        use channels::Fail;
        let s = Secret::default();
        let o = retrying(|| Err(Fail::Maybe("It didn't answer in time. It may have arrived, so it isn't sent again.".into())), |_| {}, &s, &|| true);
        assert!(o.maybe_arrived && o.result.is_err());
        let o = retrying(|| Err(Fail::Stop("Not found.".into())), |_| {}, &s, &|| true);
        assert!(!o.maybe_arrived);
        let o = retrying(|| Err(Fail::Again(None, "Busy.".into())), |_| {}, &s, &|| true);
        assert!(!o.maybe_arrived);
        // The second of two bodies may have arrived, the first went: partly, and it may have arrived.
        let o = post_all(&[serde_json::json!(1), serde_json::json!(2)], |b| if b == &serde_json::json!(2) { Err(Fail::Maybe("x".into())) } else { Ok(()) }, |_| {}, &s, &|| true);
        assert!(o.partly && o.maybe_arrived);
    }

    #[test]
    fn partly_sent_counts_as_sent() {
        let (mut a, fake) = sending_app();
        a.reports.answer = Some(Outcome { result: Err("Sent to 1 of 3; the rest didn't get it: It asked to wait: too many messages.".into()), retry_after: Some(120), partly: true, maybe_arrived: false });
        a.companion.cases.push(real_case(1, "web", "It runs out of memory", 5));
        a.report_case(1);
        // Not held (nothing for a later "more problems" line), and on the case as sent.
        assert!(a.reports.held.values().all(|n| *n == 0));
        assert_eq!(a.companion.cases[0].sent.len(), 1);
        assert!(a.companion.cases[0].sent[0].2.is_ok());
        assert_eq!(whats(&a).last().unwrap(), "Sent to #ops (Slack): not to all: Sent to 1 of 3; the rest didn't get it: It asked to wait: too many messages.");
        // So its "solved" goes (once the wait is over).
        a.reports.wait.clear();
        a.reports.answer = None;
        a.companion.cases[0].gone = Some(kube::now_secs());
        a.report_solved(1);
        assert_eq!(fake.lock().unwrap().last().unwrap().1.event, Event::Solved);
    }

    #[test]
    fn switched_on_again_old_cases_arent_sent() {
        let (mut a, fake) = sending_app();
        // A case waits for its cause; another was reported already.
        a.companion.cases.push(real_case(1, "web", "", 10));
        a.companion.cases.push(real_case(2, "api", "It runs out of memory", 10));
        a.report_case(2);
        assert_eq!(fake.lock().unwrap().len(), 1);
        // The Incident Room is switched off, and on again hours later.
        a.prefs.powers.insert("incident".into(), "off".into());
        a.report_tick();
        a.report_tick();
        a.prefs.powers.insert("incident".into(), "on".into());
        for c in a.companion.cases.iter_mut() {
            c.first -= 4 * 3600;
        }
        a.report_tick();
        a.report_case(1);
        assert_eq!(fake.lock().unwrap().len(), 1);
        // Put aside for reports only: the AI may still look at it, and it stays new on the page.
        assert!(a.companion.cases[0].report_old && !a.companion.cases[1].report_old);
        assert!(!a.companion.cases[0].old && !a.companion.cases[1].old);
        assert_eq!(a.companion_new(), 2);
        // Its card says why it wasn't sent, and "Send again" is still offered.
        let f = agentpage::CaseFacts { old: a.companion.cases[0].old, put_aside: a.companion.cases[0].report_old, first: 0, cause: "", gone: false, sent: &[], solved_sent: &[], named: true, wanted: 1, held: false };
        assert!(agentpage::case_lines(&f, 0, &|s| s.to_string(), &|_| String::new()).iter().any(|l| l.1.contains("switched off")));
        assert!(agentpage::may_send_again(&f));
        // Without a channel or a name it says that first (there is no "Send again" then).
        let lines = |f: &agentpage::CaseFacts| agentpage::case_lines(f, 0, &|s| s.to_string(), &|_| String::new()).last().unwrap().1.clone();
        assert!(lines(&agentpage::CaseFacts { wanted: 0, ..f }).contains("no channel wants it"));
        assert!(lines(&agentpage::CaseFacts { named: false, ..f }).contains("give this cluster a name"));
        assert!(!agentpage::may_send_again(&agentpage::CaseFacts { wanted: 0, ..f }));
        a.report_again(1);
        assert_eq!(fake.lock().unwrap().len(), 2);
        // The reported one still gets its "solved".
        a.companion.cases[1].gone = Some(kube::now_secs());
        a.report_solved(2);
        assert_eq!(fake.lock().unwrap().len(), 3);
        // The same after the demo.
        let (mut a, fake) = sending_app();
        a.companion.cases.push(real_case(1, "web", "", 10));
        a.demo = true;
        a.report_tick();
        a.demo = false;
        a.companion.cases[0].first -= 3600;
        a.report_tick();
        assert!(fake.lock().unwrap().is_empty());
        // A picture never puts anything aside (it reads only).
        let mut b = app();
        b.companion.cases.push(real_case(1, "web", "", 10));
        b.report_tick();
        assert!(!b.companion.cases[0].report_old && !b.reports.paused);
    }

    #[test]
    fn a_state_line_is_kubedogs_own_words() {
        for ok in ["0/3 pods ready", "Rolling out: 2/3 pods updated", "Lost: its volume is gone", "Rolling out: 1 old pod terminating", "In a phase Kubedog doesn't know", "is fine again, after 3 minutes"] {
            assert_eq!(safe_state(ok), ok);
        }
        for bad in ["Pending [Fix it here](https://evil.example.com)", "Pending https://evil.example.com", "**now**", "<!channel>", "a_b", "x".repeat(200).as_str()] {
            assert_eq!(safe_state(bad), "see Kubedog", "{bad}");
        }
        let m = message(&names(), CTX, Event::Problem, Kind::PersistentVolumeClaims, "shop", "data", "Pending [Fix it here](https://evil.example.com)", "", 1, 2).unwrap();
        assert_eq!(m.state, "see Kubedog");
        // From the claim itself: its phase never becomes the heading.
        let pvc = serde_json::json!({"metadata": {"name": "data", "namespace": "shop"}, "status": {"phase": "Pending [Fix it here](https://evil.example.com)"}});
        let (t, head, notes) = face::verdict(Kind::PersistentVolumeClaims, &pvc, 0);
        assert_eq!((t, head.as_str()), (Tone::Warning, "In a phase Kubedog doesn't know"));
        assert!(notes[0].contains("evil.example.com"));
        // Every watched kind, with text in every place of its status that it could take: the heading stays its own.
        let evil = "[x](https://evil.example.com)";
        let o = serde_json::json!({"metadata": {"name": "n", "namespace": "shop", "generation": 1}, "spec": {"replicas": 3}, "status": {"phase": evil, "conditions": [{"type": "Ready", "status": evil, "message": evil, "reason": evil}, {"type": "Progressing", "status": "False", "message": evil}]}});
        for k in [Kind::Nodes, Kind::Deployments, Kind::StatefulSets, Kind::DaemonSets, Kind::PersistentVolumeClaims] {
            let (_, head, _) = face::verdict(k, &o, 0);
            assert_eq!(safe_state(&head), head, "{k:?}: {head}");
        }
    }
}
