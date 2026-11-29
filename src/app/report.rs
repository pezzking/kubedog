//! Reporting: turns a case of the Ai-health-agent into a short message and is the only thing that sends one
//! (`report_send`). What a channel is, when a case is reported, and the keychain entries of channels.
//! No drawing here.
// Much of this is still empty and unused; take this out once it's all in use.
#![allow(dead_code)]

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
/// What is about people, not settings: left out of the settings file.
pub(super) const PERSONAL: [&str; 6] = [X_FROM, X_TO, X_USER, X_NUMBER, X_RECIPIENTS, X_CHAT];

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
    pub(super) solved: bool,
    /// At most this many messages an hour.
    pub(super) cap: u32,
    /// Not secret: see the `X_*` keys.
    pub(super) extra: BTreeMap<String, String>,
}

impl Default for Channel {
    fn default() -> Self {
        Channel { id: String::new(), kind: ChannelKind::Slack, name: String::new(), host: String::new(), on: true, ctxs: vec![], broken: true, minor: false, solved: true, cap: 10, extra: BTreeMap::new() }
    }
}

impl Channel {
    pub(super) fn json(&self) -> Value {
        serde_json::json!({"id": self.id, "kind": self.kind.id(), "name": self.name, "host": self.host, "on": self.on, "ctxs": self.ctxs, "broken": self.broken, "minor": self.minor, "solved": self.solved, "cap": self.cap, "extra": self.extra})
    }

    /// None for what isn't a channel (no id, a kind this Kubedog doesn't know).
    pub(super) fn from_json(v: &Value) -> Option<Channel> {
        let d = Channel::default();
        let id = v["id"].as_str().filter(|s| !s.is_empty())?.to_string();
        let kind = ChannelKind::from_id(v["kind"].as_str()?)?;
        let s = |k: &str| v[k].as_str().unwrap_or("").to_string();
        Some(Channel {
            id,
            kind,
            name: s("name"),
            host: s("host"),
            on: v["on"].as_bool().unwrap_or(d.on),
            ctxs: v["ctxs"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
            broken: v["broken"].as_bool().unwrap_or(d.broken),
            minor: v["minor"].as_bool().unwrap_or(d.minor),
            solved: v["solved"].as_bool().unwrap_or(d.solved),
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
    /// Per channel id: problems held back over the limit, to become one `Event::More`.
    pub(super) held: HashMap<String, usize>,
    /// Per channel id: not before this time again (a `Retry-After` that was asked for).
    pub(super) wait: HashMap<String, i64>,
    /// Per channel id: its last message, when, and how it went (the Channels tab's "Last message", and Try's
    /// answer). Set by `on_reported`.
    pub(super) last: HashMap<String, (i64, Result<(), String>)>,
    /// Channel ids with a send under way (a spinner for Try).
    pub(super) busy: HashSet<String>,
}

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
    let _ = (ch, ctx, tone, old, event);
    false
}

/// May one more go out now? Drops what's older than an hour from `sent`; true while fewer than `cap` are left.
/// (The caller pushes `now` when it sends; the same shape as `companion::may_ask`.)
pub(super) fn under_cap(sent: &mut VecDeque<i64>, now: i64, cap: u32) -> bool {
    let _ = (sent, now, cap);
    false
}

/// Has the case's cause been named? Not when it's empty or companion's `NO_CAUSE`.
pub(super) fn named(cause: &str) -> bool {
    let _ = cause;
    false
}

/// Is it time to report a case: not yet `reported`, and its cause is `named`, or `DEADLINE` seconds have passed
/// since it opened (`first`), whichever is first.
pub(super) fn due(first: i64, cause: &str, now: i64, reported: bool) -> bool {
    let _ = (first, cause, now, reported);
    false
}

/// The message about a case, or None when the cluster has no short name for reports in `names` (context -> name).
/// Every text goes through `aifacts::scrub`; the cause through `detect::safe_cause`; the cluster is only ever its
/// short name, never `ctx`.
#[allow(clippy::too_many_arguments)]
pub(super) fn message(names: &HashMap<String, String>, ctx: &str, event: Event, kind: Kind, ns: &str, name: &str, state: &str, cause: &str, since: i64, now: i64) -> Option<Message> {
    let _ = (names, ctx, event, kind, ns, name, state, cause, since, now);
    None
}

/// The made-up problem of "Try it" and of the look at the message before the first save: deployment web in shop,
/// 0/3 pods ready, it runs out of memory, since 7 minutes. `ctx_label` is what the person sees as the cluster's name.
pub(super) fn made_up(ctx_label: &str, now: i64) -> Message {
    Message { ctx_label: ctx_label.into(), event: Event::Problem, kind: "deployment".into(), ns: "shop".into(), name: "web".into(), state: "0/3 pods ready".into(), cause: "It runs out of memory".into(), since: now - 420, now }
}

/// A typed address checked for its kind: the host it goes to, and whether that is a cloud (reached through the
/// proxy of the environment) or a server of your own. https only (http only for 127.0.0.1), no user or password in
/// it, the fixed host for Slack, Discord, Teams' Workflows; Telegram and WhatsApp take no address. The error says
/// what's wrong, without the address.
pub(super) fn check_address(kind: ChannelKind, text: &str) -> Result<(String, bool), String> {
    let _ = (kind, text);
    Err("Not checked yet.".into())
}

/// The one gate before anything is sent: never in a picture or the demo, never to a channel that's off, never to
/// a kind that's paused by Air-gapped.
pub(super) fn gate(on: bool, screenshot: bool, demo: bool, airgapped: bool, kind: ChannelKind) -> Result<(), String> {
    let _ = (on, screenshot, demo, airgapped, kind);
    Err("Not built yet.".into())
}

// ---------- the keychain (only here; never from a pure function, so tests don't touch it) ----------

/// The keychain's name of a channel's secret: bound to the host it was typed for ("report-<id>@<host>").
pub(super) fn secret_name(id: &str, host: &str) -> String {
    format!("report-{id}@{}", host.to_lowercase())
}

/// Puts a channel's secret in the keychain.
pub(super) fn keep_secret(id: &str, host: &str, s: &Secret) -> Result<(), String> {
    let e = keyring::Entry::new("kubedog", &secret_name(id, host)).map_err(|e| format!("The system's keychain: {e}"))?;
    ai::keep_in(&e, &s.to_text())
}

/// A channel's secret, when there is one for that host.
pub(super) fn read_secret(id: &str, host: &str) -> Result<Option<Secret>, String> {
    Ok(ai::read_entry(&secret_name(id, host), "It")?.map(|t| Secret::from_text(&t)))
}

/// Takes a channel's secret out of the keychain; true when there was one. Only that name: there is no older one.
pub(super) fn forget_secret(id: &str, host: &str) -> bool {
    ai::forget_entry(&secret_name(id, host))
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

    /// A case opened, got its cause or was investigated: report it to the channels that want it, when it's `due`
    /// (else `report_tick` comes back to it). Not for an `old` one; not without a short name for its cluster.
    pub(super) fn report_case(&mut self, case: u64) {
        let _ = case;
    }

    /// Every frame (from `companion_tick`, before anything else there): cases whose `DEADLINE` passed, held
    /// messages that may go now as one `Event::More`, waits after a `Retry-After` that are over. With the Incident
    /// Room off (`power_off("incident")`) nothing is sent.
    pub(super) fn report_tick(&mut self) {}

    /// A case was solved: "solved" to each channel that was sent its problem and wants Solved.
    pub(super) fn report_solved(&mut self, case: u64) {
        let _ = case;
    }

    /// The answer of a send (`Msg::Reported`): put on the case (`Case::sent` / `Case::solved_sent`), in the log
    /// (Sent / NotSent), and a wait when `retry_after` was given.
    pub(super) fn on_reported(&mut self, channel: String, case: Option<u64>, solved: bool, result: Result<(), String>, retry_after: Option<u64>) {
        let _ = (channel, case, solved, result, retry_after);
    }

    /// "Send again" on a case card: its problem once more to every channel that wants it, whether it went before
    /// or not (under the hour's limit, like any other).
    pub(super) fn report_again(&mut self, case: u64) {
        let _ = case;
    }

    /// The only way out: nothing with the Incident Room off (`power_off("incident")`); checks `gate`, reads the secret from the keychain, shapes the message (`channels`) and
    /// posts it in `self.spawn`, which answers with `Msg::Reported`. Retries twice, obeys `Retry-After`, never logs
    /// or shows an address.
    pub(super) fn report_send(&mut self, ch: &Channel, msg: Message, case: Option<u64>) {
        let _ = (ch, msg, case);
    }

    /// "Try it with a made-up problem": one message about deployment web in shop, to that channel only.
    pub(super) fn report_try(&mut self, channel_id: &str) {
        let _ = channel_id;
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
        let c = Channel { id: "c1".into(), kind: ChannelKind::Email, name: "ops".into(), host: "mail.example.com".into(), on: false, ctxs: vec!["shop-prod".into()], broken: true, minor: true, solved: false, cap: 4, extra };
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
}
