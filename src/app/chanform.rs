//! The Ai Agent's Channels tab: the list of channels, the form to add or change one, Try, and the look at the exact
//! message before the first save. Secrets typed here go straight to the keychain (`report::keep_secret`).

use super::face::{Face, Side};
use super::incident::chip_button;
use super::pg::pill;
use super::report::{self, cloud_of, Channel, ChannelKind, Preset, Secret, X_CHAT, X_FROM, X_HEADER, X_LANG, X_NUMBER, X_PHONE_ID, X_PORT, X_RECIPIENTS, X_SHARED_CA, X_TEMPLATE, X_TLS, X_TO, X_USER};
use super::work::said;
use super::*;
use std::collections::BTreeMap;

/// The line under every form: what goes out, and what never does.
const SENT_LINE: &str = "Sent: the cluster's name, the kind, namespace and name of what's broken, its state and Kubedog's likely cause. Never logs, values or secrets. Names are sent as they are, to whoever reads this channel.";
const SIGNAL_LINE: &str = "Signal has no service to send to: it goes through signal-cli-rest-api, a program you run yourself with a phone number registered to it. Kubedog doesn't install it.";
const WHATSAPP_LINE: &str = "Needs a WhatsApp Business account at Meta and a message template approved by Meta (its words are fixed, only the names are filled in). Meta may charge per message.";
const WHATSAPP_VALUES: &str = "Have Meta approve a template with this body, in the language chosen above. Kubedog fills in {{1}} the cluster's name for reports, {{2}} problem, solved or how many more, {{3}} what is wrong, {{4}} the likely cause and since when.";
const WEBHOOK_TOKEN: &str = "the whole value of that header, as it is: nothing like \"Bearer \" is added";

/// A place in the form, for its field and for what's wrong with it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Slot {
    Name,
    /// The address, when it holds the secret (Slack, Mattermost, Webhook, Teams, Discord, Signal's bridge).
    Address,
    /// A token: Telegram's bot, WhatsApp's, a Webhook's header.
    Token,
    /// Email's password.
    Password,
    /// Email's server (not secret: it's the host).
    Server,
    /// Not secret, kept in `Channel::extra` under this key.
    Extra(&'static str),
    Clusters,
    Tells,
    /// Its namespaces and names (`report::scope_words`).
    Namespaces,
    Names,
    Cap,
}

impl Slot {
    /// Goes to the keychain, never to prefs.json; typed once and never shown again.
    pub(super) fn secret(self) -> bool {
        matches!(self, Slot::Address | Slot::Token | Slot::Password)
    }
}

/// One field of a kind's form.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Field {
    pub(super) slot: Slot,
    pub(super) label: &'static str,
    /// Shown in the empty field.
    pub(super) hint: &'static str,
    /// Must be filled (for a secret: when there's none in the keychain for this host yet).
    pub(super) need: bool,
    /// A few words after the field.
    pub(super) note: &'static str,
}

const fn f(slot: Slot, label: &'static str, hint: &'static str, need: bool, note: &'static str) -> Field {
    Field { slot, label, hint, need, note }
}

/// The fields of a kind's form, in order (besides name, clusters, what to tell and the limit, which every kind has).
pub(super) fn fields(kind: ChannelKind) -> Vec<Field> {
    let posts = "kept in the keychain; whoever has it can post";
    match kind {
        ChannelKind::Slack => vec![f(Slot::Address, "Webhook address", "https://hooks.slack.com/services/...", true, posts)],
        ChannelKind::Mattermost => vec![f(Slot::Address, "Webhook address", "https://chat.example.com/hooks/...", true, posts)],
        ChannelKind::Teams => vec![f(Slot::Address, "Workflows address", "the address of the workflow's webhook", true, posts)],
        ChannelKind::Discord => vec![f(Slot::Address, "Webhook address", "https://discord.com/api/webhooks/...", true, posts)],
        ChannelKind::Webhook => vec![
            f(Slot::Address, "Address", "https://example.com/...", true, "kept in the keychain"),
            f(Slot::Extra(X_HEADER), "Header name", "optional, like Authorization", false, ""),
            f(Slot::Token, "Header's value", "like Bearer abc123", false, "kept in the keychain"),
        ],
        ChannelKind::Email => vec![
            f(Slot::Server, "Mail server", "mail.example.com", true, ""),
            f(Slot::Extra(X_PORT), "Port", "587", true, ""),
            f(Slot::Extra(X_TLS), "TLS", "", true, "never without TLS"),
            f(Slot::Extra(X_FROM), "From", "kubedog@example.com", true, ""),
            f(Slot::Extra(X_TO), "To", "ops@example.com, more with commas", true, ""),
            f(Slot::Extra(X_USER), "User", "optional, if the server wants a login", false, ""),
            f(Slot::Password, "Password", "with a user", false, "kept in the keychain"),
        ],
        ChannelKind::Telegram => vec![f(Slot::Token, "Bot token", "123456:ABC-DEF..., from BotFather", true, "kept in the keychain"), f(Slot::Extra(X_CHAT), "Chat id", "-1001234567890", true, "")],
        ChannelKind::WhatsApp => vec![
            f(Slot::Extra(X_PHONE_ID), "Phone number id", "Meta's id of the sending number", true, ""),
            f(Slot::Token, "Access token", "from Meta", true, "kept in the keychain"),
            f(Slot::Extra(X_TEMPLATE), "Template name", "the approved template", true, ""),
            f(Slot::Extra(X_LANG), "Language", "en_US", true, "of the template"),
            f(Slot::Extra(X_TO), "To", "+15550100, more with commas", true, ""),
        ],
        ChannelKind::Signal => vec![
            f(Slot::Address, "Bridge address", "https://signal.example.com", true, "kept in the keychain"),
            f(Slot::Extra(X_NUMBER), "Number", "+15550100, registered to the bridge", true, ""),
            f(Slot::Extra(X_RECIPIENTS), "Recipients", "+15550101, more with commas", true, ""),
        ],
    }
}

/// What a kind is, in a few words (the tiles of "Add a channel").
pub(super) fn blurb(kind: ChannelKind) -> &'static str {
    match kind {
        ChannelKind::Slack | ChannelKind::Mattermost => "incoming webhook",
        ChannelKind::Webhook => "plain JSON, any server",
        ChannelKind::Email => "your mail server",
        ChannelKind::Teams => "a Workflows address",
        ChannelKind::Telegram => "a bot and a chat",
        ChannelKind::Discord => "webhook",
        ChannelKind::Signal => "through your own bridge",
        ChannelKind::WhatsApp => "a business account",
    }
}

/// The kinds as the tiles show them: like `ChannelKind::ALL`, but the plain Webhook last.
pub(super) fn shown_order(kinds: &[ChannelKind]) -> Vec<ChannelKind> {
    let mut v: Vec<ChannelKind> = kinds.iter().copied().filter(|k| *k != ChannelKind::Webhook).collect();
    if kinds.contains(&ChannelKind::Webhook) {
        v.push(ChannelKind::Webhook);
    }
    v
}

/// "Teams, Telegram, ... and plain webhooks aren't offered while Air-gapped is on.", or None when all are offered.
pub(super) fn not_offered(airgapped: bool) -> Option<String> {
    let offered = report::kinds_offered(airgapped);
    let left: Vec<&str> = shown_order(&ChannelKind::ALL)
        .into_iter()
        .filter(|k| !offered.contains(k))
        .map(|k| match k {
            ChannelKind::Teams => "Teams",
            ChannelKind::Webhook => "plain webhooks",
            k => k.label(),
        })
        .collect();
    let (last, rest) = left.split_last()?;
    let list = if rest.is_empty() { last.to_string() } else { format!("{} and {last}", rest.join(", ")) };
    Some(format!("{list} aren't offered while Air-gapped is on."))
}

/// Does this channel need a secret in the keychain to send at all? Email only with a user name.
pub(super) fn needs_secret(ch: &Channel) -> bool {
    ch.kind != ChannelKind::Email || ch.extra.get(X_USER).is_some_and(|u| !u.trim().is_empty())
}

/// Is a secret read from the keychain enough for this channel (only a yes or no is kept of it)? The same question
/// `channels::dest` and `channels::mail_of` ask before sending.
pub(super) fn secret_ok(ch: &Channel, s: &Secret) -> bool {
    channels::secret_missing(ch, s).is_none()
}

/// What its secret is called, for "needs ... again".
pub(super) fn secret_word(kind: ChannelKind) -> &'static str {
    match kind {
        ChannelKind::Telegram | ChannelKind::WhatsApp => "its token",
        ChannelKind::Email => "its password",
        _ => "its address",
    }
}

/// What a channel needs typed again before it can send, as the list says it: "needs its address and who gets its
/// messages again". From its settings (an imported channel comes without who gets the messages) and from what the
/// one check of the keychain said (`has`; None: not known yet, taken as there). None: nothing.
pub(super) fn needs_text(ch: &Channel, has: Option<bool>) -> Option<String> {
    let mut parts = vec![];
    if needs_secret(ch) && has == Some(false) {
        parts.push(secret_word(ch.kind));
    }
    if let Some(m) = channels::settings_missing(ch) {
        parts.push(m);
    }
    match parts.as_slice() {
        [] => None,
        [a] => Some(format!("needs {a} again")),
        [a, b, ..] => Some(format!("needs {a} and {b} again")),
    }
}

/// How a row of the list is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum RowState {
    Fine,
    /// Switched off by the person.
    Off,
    /// A kind Air-gapped doesn't send to: kept, sends nothing, only Remove.
    Paused,
    /// Something has to be typed again (`needs_text`): nothing in the keychain for it, or who gets the messages
    /// (after an import).
    Needs,
}

/// The state of a row: off before paused before what it needs (an off channel sends nothing either way, so it isn't
/// counted as paused: `update::paused_count`). `has`: what the one check of the keychain said (None: not known yet,
/// taken as there; a picture always says yes).
pub(super) fn row_state(ch: &Channel, airgapped: bool, has: Option<bool>) -> RowState {
    if !ch.on {
        RowState::Off
    } else if report::paused(ch.kind, airgapped) {
        RowState::Paused
    } else if needs_text(ch, has).is_some() {
        RowState::Needs
    } else {
        RowState::Fine
    }
}

/// May Try send now (the same for the list and the form): only a saved channel that's on, not paused, has what it
/// needs, and has no send under way. Else why not, for its tip.
pub(super) fn try_ok(saved: Option<&Channel>, airgapped: bool, has: Option<bool>, busy: bool) -> Result<(), &'static str> {
    let Some(ch) = saved else { return Err("Save it first: Try sends with what is saved.") };
    match row_state(ch, airgapped, has) {
        RowState::Off => Err("It's off: switch it on and save, then try."),
        RowState::Paused => Err("Paused: Air-gapped is on."),
        RowState::Needs => Err("Edit it first: something it needs has to be typed again."),
        RowState::Fine if busy => Err("Sending..."),
        RowState::Fine => Ok(()),
    }
}

/// A new channel may only be of a kind that's offered (`report::kinds_offered`): a form opened before Air-gapped
/// came on can't add another.
pub(super) fn may_add(kind: ChannelKind, airgapped: bool) -> Result<(), String> {
    if report::kinds_offered(airgapped).contains(&kind) {
        Ok(())
    } else {
        Err(format!("Not saved: with Air-gapped on only Slack, Mattermost and Email can be added, not {}.", kind.label()))
    }
}

/// What Remove says, from what the keychain said when its secret was taken out (None: no keychain here, as in the
/// demo). Err: the channel is kept, because its secret may still be in the keychain and nothing could take it out later.
pub(super) fn remove_word(name: &str, entry: &str, forgot: Option<Result<bool, String>>) -> Result<String, String> {
    match forgot {
        Some(Err(e)) => Err(format!("{name} is kept: its address or key couldn't be taken out of the keychain ({}). Try again; or remove the entry {entry} in the system's keychain yourself, then remove it here.", truncate(&e, 160))),
        _ => Ok(format!("{name} is removed.")),
    }
}

/// What Save adds when the secret of the old host couldn't be taken out of the keychain (the channel moved).
pub(super) fn moved_word(entry: &str, forgot: &Result<bool, String>) -> Option<String> {
    forgot.as_ref().err().map(|e| format!(" The old one couldn't be taken out of the keychain ({}): remove the entry {entry} in the system's keychain yourself.", truncate(e, 160)))
}

/// Where it goes, as the list shows it ("mail.example.com:587").
pub(super) fn goes_to(ch: &Channel) -> String {
    match (ch.kind, ch.extra.get(X_PORT)) {
        (ChannelKind::Email, Some(p)) if !p.is_empty() => format!("{}:{p}", ch.host),
        _ => ch.host.clone(),
    }
}

/// What it tells about, in words ("critical only, solved").
pub(super) fn tells(ch: &Channel) -> String {
    let mut w: Vec<String> = Preset::of(ch).map(|p| p.label().to_lowercase()).into_iter().collect();
    if ch.solved {
        w.push("solved".into());
    }
    if w.is_empty() {
        "nothing".into()
    } else {
        w.join(", ")
    }
}

/// Where it reports, in words: its clusters (`cluster` gives a context's name for reports), then its namespaces
/// and names when it has them ("all watched; namespaces !kube-*; names web-*").
pub(super) fn reach(ch: &Channel, cluster: impl Fn(&str) -> String) -> String {
    let mut out = if ch.ctxs.is_empty() { "all watched".to_string() } else { ch.ctxs.iter().map(|c| cluster(c)).collect::<Vec<_>>().join(", ") };
    for (what, l) in [("namespaces", &ch.ns), ("names", &ch.names)] {
        if !l.is_empty() {
            out += &format!("; {what} {}", l.join(", "));
        }
    }
    out
}

/// Its last message, from `Reports::last`: "7m ago, sent", "7m ago, not sent: ...", "never". And whether it went.
pub(super) fn last_text(last: Option<&(i64, Result<(), String>)>, now: i64) -> (String, Option<bool>) {
    match last {
        None => ("never".into(), None),
        Some((t, Ok(()))) => (format!("{}, sent", short_ago(now - t)), Some(true)),
        Some((t, Err(e))) => (format!("{}, not sent: {e}", short_ago(now - t)), Some(false)),
    }
}

/// How long ago, in one unit: "just now", "5m ago", "26h ago", "3d ago".
pub(super) fn short_ago(s: i64) -> String {
    match s.max(0) {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 48 * 3600 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86400),
    }
}

/// An id for a new channel: from the time and a counter only (nothing personal), letters and digits (it names a
/// keychain entry), and not one of `taken`.
pub(super) fn new_id(taken: &[&str], now_nanos: u128, n: u64) -> String {
    let mut n = n;
    loop {
        let id = format!("c{:x}{n:x}", now_nanos & 0xffff_ffff_ffff);
        if !taken.contains(&id.as_str()) {
            return id;
        }
        n += 1;
    }
}

/// The form as it's being filled. The typed secrets are only here, in memory, until Save puts them in the keychain;
/// they're never put back in the field.
#[derive(Clone, Default)]
pub(super) struct Draft {
    /// Empty: a new channel.
    pub(super) id: String,
    pub(super) kind: ChannelKind,
    pub(super) name: String,
    pub(super) on: bool,
    /// Every watched cluster, or only `ctxs` (context names).
    pub(super) all: bool,
    pub(super) ctxs: Vec<String>,
    pub(super) broken: bool,
    pub(super) minor: bool,
    pub(super) avail: bool,
    pub(super) solved: bool,
    /// The namespaces and names as typed ("shop, !kube-*").
    pub(super) ns: String,
    pub(super) names: String,
    pub(super) cap: String,
    /// Email's server.
    pub(super) server: String,
    /// The fields kept in `Channel::extra`.
    pub(super) extra: BTreeMap<String, String>,
    pub(super) address: String,
    pub(super) token: String,
    pub(super) password: String,
    /// Showing the exact message before the first save.
    pub(super) look: bool,
    /// Save was pressed: say what's wrong.
    pub(super) tried: bool,
}

impl Draft {
    pub(super) fn new(kind: ChannelKind) -> Draft {
        let mut extra = BTreeMap::new();
        if kind == ChannelKind::Email {
            extra.insert(X_PORT.to_string(), "587".to_string());
            extra.insert(X_TLS.to_string(), "starttls".to_string());
        }
        if kind == ChannelKind::WhatsApp {
            extra.insert(X_LANG.to_string(), "en_US".to_string());
        }
        Draft { kind, on: true, all: true, broken: true, solved: true, cap: "10".into(), extra, ..Default::default() }
    }

    /// To change a channel: everything but its secret, which isn't read.
    pub(super) fn of(ch: &Channel) -> Draft {
        let extra = ch.extra.clone();
        Draft {
            id: ch.id.clone(),
            kind: ch.kind,
            name: ch.name.clone(),
            on: ch.on,
            all: ch.ctxs.is_empty(),
            ctxs: ch.ctxs.clone(),
            broken: ch.broken,
            minor: ch.minor,
            avail: ch.avail,
            solved: ch.solved,
            ns: ch.ns.join(", "),
            names: ch.names.join(", "),
            cap: ch.cap.to_string(),
            server: if ch.kind == ChannelKind::Email { ch.host.clone() } else { String::new() },
            extra,
            ..Default::default()
        }
    }

    fn typed(&self, slot: Slot) -> &str {
        match slot {
            Slot::Address => self.address.trim(),
            Slot::Token => self.token.trim(),
            Slot::Password => &self.password,
            _ => "",
        }
    }

    fn forget_typed(&mut self) {
        self.address.clear();
        self.token.clear();
        self.password.clear();
    }
}

/// What Save does once the form is right.
#[derive(Clone, PartialEq, Debug)]
pub(super) struct Saving {
    /// As it goes in prefs.json (no secret).
    pub(super) ch: Channel,
    /// What was typed for the keychain (blanks: keep what's there when `merge`).
    pub(super) secret: Secret,
    /// Something was typed for the keychain.
    pub(super) typed: bool,
    /// The host is the same as before and the keychain may have it: what's left blank is taken from there.
    pub(super) merge: bool,
    /// The old host, whose keychain entry is forgotten once the new one is kept.
    pub(super) forget: Option<String>,
}

/// Checks the form. `id`: the channel's id (a new one for a new channel). `old`: the channel as it's saved now.
/// `had`: the keychain has a secret for `old` (as checked once). `address`: what `report::check_address` said of the
/// typed address (None when none was typed or the kind takes none). Errors are per place in the form.
pub(super) fn check(d: &Draft, id: &str, old: Option<&Channel>, had: bool, address: Option<Result<(String, bool), String>>) -> Result<Saving, Vec<(Slot, String)>> {
    let mut errs: Vec<(Slot, String)> = vec![];
    let name = d.name.trim();
    if name.is_empty() {
        errs.push((Slot::Name, "Give it a name.".into()));
    }
    let cap = d.cap.trim().parse::<u32>().ok().filter(|n| (1..=1000).contains(n));
    if cap.is_none() {
        errs.push((Slot::Cap, "A number from 1 to 1000.".into()));
    }
    if !d.all && d.ctxs.is_empty() {
        errs.push((Slot::Clusters, "Pick a cluster, or All watched.".into()));
    }
    if !d.broken && !d.minor {
        errs.push((Slot::Tells, "Pick which problems: Solved is only sent for what was reported.".into()));
    }
    let mut scope = |slot: Slot, text: &str| match report::scope_words(text) {
        Ok(w) => w,
        Err(e) => {
            errs.push((slot, e));
            vec![]
        }
    };
    let (ns, names) = (scope(Slot::Namespaces, &d.ns), scope(Slot::Names, &d.names));
    let old = old.filter(|o| o.kind == d.kind);
    let kept = |o: &Channel| (o.host.clone(), cloud_of(o));
    // The host is what `report::check_address` says, for every kind: what the secret is bound to and what
    // `channels::dest` compares the kept address with.
    let host: Option<(String, bool)> = match d.kind {
        ChannelKind::Telegram | ChannelKind::WhatsApp => report::check_address(d.kind, "").ok(),
        ChannelKind::Email if d.server.trim().is_empty() => {
            errs.push((Slot::Server, "Needed.".into()));
            None
        }
        ChannelKind::Email => match report::check_address(d.kind, &d.server) {
            Ok(h) => Some(h),
            Err(e) => {
                errs.push((Slot::Server, e));
                None
            }
        },
        _ => match address {
            Some(Ok((h, c))) => Some((h.to_lowercase(), c)),
            Some(Err(e)) => {
                errs.push((Slot::Address, e));
                None
            }
            None => match old {
                Some(o) => Some(kept(o)),
                None => {
                    errs.push((Slot::Address, "Type the address.".into()));
                    None
                }
            },
        },
    };
    let moved = match (&host, old) {
        (Some((h, _)), Some(o)) => !h.eq_ignore_ascii_case(&o.host),
        _ => false,
    };
    // Typed again: a new channel, a new host (the old one's secret is forgotten), or nothing in the keychain.
    let fresh = old.is_none() || moved || !had;
    let mut extra = BTreeMap::new();
    for fl in fields(d.kind) {
        match fl.slot {
            Slot::Extra(k) => {
                let v = d.extra.get(k).map(|s| s.trim().to_string()).unwrap_or_default();
                if fl.need && v.is_empty() {
                    errs.push((fl.slot, "Needed.".into()));
                } else if k == X_PORT && v.parse::<u16>().map(|p| p == 0).unwrap_or(true) {
                    errs.push((fl.slot, "A port number, like 587 or 465.".into()));
                } else if k == X_TLS && !matches!(v.as_str(), "starttls" | "tls") {
                    errs.push((fl.slot, "STARTTLS or TLS from the start.".into()));
                } else if k == X_FROM && !v.is_empty() && !channels::mail_one_ok(&v) {
                    errs.push((fl.slot, "One mail address, like kubedog@example.com.".into()));
                } else if k == X_TO && d.kind == ChannelKind::Email && !v.is_empty() && !channels::mail_list_ok(&v) {
                    errs.push((fl.slot, "Mail addresses, separated by commas.".into()));
                } else if k == X_HEADER && !v.is_empty() && !channels::header_name_ok(&v) {
                    errs.push((fl.slot, "Letters, digits, - and _ only.".into()));
                } else if k == X_PHONE_ID && !v.bytes().all(|b| b.is_ascii_digit()) {
                    errs.push((fl.slot, "Digits only: Meta's id of the number, not the number.".into()));
                } else if k == X_TEMPLATE && !v.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
                    errs.push((fl.slot, "Lowercase letters, digits and _, as Meta names it.".into()));
                } else if k == X_LANG && !v.bytes().all(|b| b.is_ascii_alphabetic() || b == b'_') {
                    errs.push((fl.slot, "Like en_US.".into()));
                }
                if !v.is_empty() {
                    extra.insert(k.to_string(), v);
                }
            }
            s if s.secret() && fl.need && fresh && d.typed(s).is_empty() && !errs.iter().any(|x| x.0 == s) => {
                errs.push((s, if moved { "Type it again: it was kept for the old address, which is forgotten.".into() } else { "Needed.".into() }));
            }
            _ => {}
        }
    }
    // Needed only with another field.
    if fresh && d.kind == ChannelKind::Email && extra.contains_key(X_USER) && d.password.is_empty() {
        errs.push((Slot::Password, if moved { "Type it again: it was kept for the old server.".into() } else { "Needed with a user.".into() }));
    }
    if fresh && d.kind == ChannelKind::Webhook && extra.contains_key(X_HEADER) && d.token.trim().is_empty() {
        errs.push((Slot::Token, "Needed with a header name.".into()));
    }
    // What's typed must be what a send takes (the same checks as `channels::dest`).
    let token = d.token.trim();
    if !token.is_empty() && !errs.iter().any(|x| x.0 == Slot::Token) {
        match d.kind {
            ChannelKind::Telegram if !channels::telegram_token_ok(token) => errs.push((Slot::Token, "That isn't a bot token: it looks like 123456:ABC-DEF...".into())),
            ChannelKind::WhatsApp if !channels::bearer_ok(token) => errs.push((Slot::Token, "No spaces in it: only the token, without Bearer.".into())),
            ChannelKind::Webhook if token.chars().any(|c| c.is_control()) => errs.push((Slot::Token, "One line, without control characters.".into())),
            _ => {}
        }
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    let (host, _) = host.unwrap_or_default();
    if report::takes_shared_ca(d.kind) && d.extra.get(X_SHARED_CA).is_some_and(|v| v == "yes") {
        extra.insert(X_SHARED_CA.into(), "yes".into());
    }
    let secret = Secret { address: d.typed(Slot::Address).to_string(), token: d.typed(Slot::Token).to_string(), password: d.password.clone() };
    let typed = secret != Secret::default();
    let ctxs = if d.all { vec![] } else { d.ctxs.clone() };
    let ch = Channel { id: id.into(), kind: d.kind, name: name.into(), host: host.clone(), on: d.on, ctxs, broken: d.broken, minor: d.minor, avail: d.avail && d.minor, solved: d.solved, ns, names, cap: cap.unwrap_or(10), extra };
    Ok(Saving { ch, secret, typed, merge: !fresh, forget: old.filter(|_| moved).map(|o| o.host.clone()) })
}

/// What `Saving::secret` becomes once merged with what the keychain had: the blanks filled from `old`.
pub(super) fn merged(typed: &Secret, old: &Secret) -> Secret {
    let pick = |a: &str, b: &str| if a.is_empty() { b.to_string() } else { a.to_string() };
    Secret { address: pick(&typed.address, &old.address), token: pick(&typed.token, &old.token), password: pick(&typed.password, &old.password) }
}

/// What the Channels tab keeps while Kubedog runs (owned by this file: add fields freely).
#[derive(Default)]
pub(super) struct ChanForm {
    /// The channel being added or changed, by id ("" for a new one); None: just the list.
    pub(super) open: Option<String>,
    /// The form, while `open`.
    pub(super) draft: Option<Draft>,
    /// What's wrong in the form, after Save.
    pub(super) errs: Vec<(Slot, String)>,
    /// A few words after Save, Remove or the keychain ("Saved: its address is kept in the keychain").
    pub(super) word: Option<(String, bool)>,
    /// Whether the keychain has a channel's secret, by its keychain name: checked once (in a thread), never in a
    /// picture. None: the keychain couldn't say.
    pub(super) has: HashMap<String, Option<bool>>,
    asking: HashSet<String>,
    tx: Option<Sender<(String, Option<bool>)>>,
    rx: Option<Receiver<(String, Option<bool>)>>,
    /// The channel whose Remove waits for a yes.
    pub(super) removing: Option<String>,
    /// For new ids.
    made: u64,
    /// The picture's made-up channels are in.
    shot: bool,
}

impl KubedogApp {
    /// The keychain may be used: never in a picture or the demo.
    fn chan_keychain(&self) -> bool {
        self.screenshot.is_none() && !self.demo
    }

    /// Whether the keychain has this channel's secret; a picture takes it as there.
    fn chan_has(&self, ch: &Channel) -> Option<bool> {
        if !self.chan_keychain() {
            return Some(true);
        }
        self.chanform.has.get(&report::secret_name(&ch.id, &ch.host)).copied().flatten()
    }

    /// Asks the keychain once per channel and host, in a thread; only yes or no comes back.
    fn chan_check_keychain(&mut self) {
        if !self.chan_keychain() {
            return;
        }
        if let Some(rx) = &self.chanform.rx {
            while let Ok((k, v)) = rx.try_recv() {
                self.chanform.asking.remove(&k);
                self.chanform.has.insert(k, v);
            }
        }
        for ch in self.prefs.channels.clone() {
            let key = report::secret_name(&ch.id, &ch.host);
            if !needs_secret(&ch) || self.chanform.has.contains_key(&key) || self.chanform.asking.contains(&key) {
                continue;
            }
            if self.chanform.tx.is_none() {
                let (tx, rx) = channel();
                self.chanform.tx = Some(tx);
                self.chanform.rx = Some(rx);
            }
            let Some(tx) = self.chanform.tx.clone() else { continue };
            self.chanform.asking.insert(key.clone());
            let ctx = self.egui_ctx.clone();
            std::thread::spawn(move || {
                let v = report::read_secret(&ch.id, &ch.host).ok().map(|s| s.is_some_and(|s| secret_ok(&ch, &s)));
                let _ = tx.send((key, v));
                ctx.request_repaint();
            });
        }
    }

    /// A cluster as the form shows it: its name for reports (one that can be used), else its name in Kubedog.
    fn chan_ctx_name(&self, ctx: &str) -> String {
        report::short_name(&self.prefs.report_names, ctx).unwrap_or_else(|| ctx_label(ctx))
    }

    /// The Channels tab of the Ai Agent page.
    pub(super) fn channels_tab(&mut self, ui: &mut Ui) {
        self.chan_check_keychain();
        let air = self.airgapped();
        let paused = if air { update::paused_count(&self.prefs.channels) } else { 0 };
        if air {
            let head = match paused {
                0 => "Air-gapped is on".to_string(),
                1 => "Air-gapped is on: 1 channel is paused".to_string(),
                n => format!("Air-gapped is on: {n} channels are paused"),
            };
            face::show(ui, &Face { tone: Tone::Muted, head, sub: "only Slack, Mattermost and Email are used; Settings > About".into(), notes: vec![], pills: vec![], facts: vec![] }, Side::None);
            ui.add_space(8.0);
        }
        said(ui, "Where reports go. Nothing is sent until a channel is added. An address or key goes in the system's keychain and is never shown again.", TEXT_SUBTLE());
        ui.add_space(6.0);
        if !self.prefs.channels.is_empty() {
            self.chan_list(ui, air);
            ui.add_space(10.0);
        }
        let editing = self.chanform.draft.as_ref().is_some_and(|d| !d.id.is_empty());
        card(ui, |ui| {
            if !editing {
                self.chan_kinds(ui, air);
            }
            if self.chanform.draft.is_some() {
                if !editing {
                    ui.add_space(10.0);
                }
                self.chan_form(ui, air);
            }
        });
    }

    /// The list of channels.
    fn chan_list(&mut self, ui: &mut Ui, air: bool) {
        let now = kube::now_secs();
        let list = self.prefs.channels.clone();
        let mut edit: Option<Channel> = None;
        let mut try_it: Option<String> = None;
        let mut remove: Option<String> = None;
        card(ui, |ui| {
            let btn = u(118.0);
            let widths = |ui: &Ui| {
                let rest = (ui.available_width() - btn).max(u(200.0));
                [0.23, 0.24, 0.15, 0.19, 0.19].map(|p| rest * p)
            };
            let w = widths(ui);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                for (i, h) in ["Channel", "Goes to", "Clusters", "Tells", "Last message"].iter().enumerate() {
                    cell(ui, w[i], |ui| {
                        ui.label(RichText::new(*h).size(z(11.5)).color(TEXT_SUBTLE()));
                    });
                }
            });
            for ch in &list {
                ui.separator();
                let state = row_state(ch, air, self.chan_has(ch));
                let open = self.chanform.draft.as_ref().is_some_and(|d| d.id == ch.id);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    cell(ui, w[0], |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            let col = match state {
                                RowState::Fine => SUCCESS(),
                                RowState::Needs => WARNING(),
                                _ => TEXT_PLACEHOLDER(),
                            };
                            let (r, _) = ui.allocate_exact_size(egui::vec2(u(12.0), u(14.0)), Sense::hover());
                            ui.painter().circle_filled(r.center(), u(4.5), col);
                            ui.add(egui::Label::new(RichText::new(&ch.name).size(z(13.0)).color(if open { PRIMARY_TEXT() } else { TEXT_DEFAULT() })).truncate()).on_hover_text(&ch.name);
                        });
                        ui.label(RichText::new(ch.kind.label()).size(z(11.5)).color(TEXT_SUBTLE()));
                    });
                    cell(ui, w[1], |ui| {
                        ui.add(egui::Label::new(RichText::new(goes_to(ch)).size(z(12.5)).color(TEXT_MUTED())).truncate()).on_hover_text(goes_to(ch));
                        if state != RowState::Paused {
                            match (ch.on, cloud_of(ch)) {
                                (false, _) => pill(ui, "off", TEXT_PLACEHOLDER()),
                                (true, true) => pill(ui, "cloud", WARNING()),
                                (true, false) => pill(ui, "your server", SUCCESS()),
                            }
                        }
                    });
                    let clusters = reach(ch, |c| self.chan_ctx_name(c));
                    cell(ui, w[2], |ui| {
                        ui.add(egui::Label::new(RichText::new(clusters).size(z(12.5)).color(TEXT_MUTED())).wrap());
                    });
                    cell(ui, w[3], |ui| {
                        ui.add(egui::Label::new(RichText::new(tells(ch)).size(z(12.5)).color(TEXT_MUTED())).wrap());
                    });
                    cell(ui, w[4], |ui| {
                        let (t, col) = match state {
                            RowState::Paused => ("Paused: Air-gapped is on".to_string(), WARNING()),
                            RowState::Needs => (needs_text(ch, self.chan_has(ch)).unwrap_or_default(), WARNING()),
                            _ if self.reports.busy.contains(&ch.id) => ("sending...".to_string(), TEXT_SUBTLE()),
                            _ => match last_text(self.reports.last.get(&ch.id), now) {
                                (t, None) => (t, TEXT_PLACEHOLDER()),
                                (t, Some(true)) => (t, TEXT_MUTED()),
                                (t, Some(false)) => (t, DANGER()),
                            },
                        };
                        ui.add(egui::Label::new(RichText::new(t).size(z(12.5)).color(col)).wrap());
                    });
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if state == RowState::Paused {
                        if button(ui, "Remove", false, false) {
                            remove = Some(ch.id.clone());
                        }
                    } else {
                        let may = try_ok(Some(ch), air, self.chan_has(ch), self.reports.busy.contains(&ch.id));
                        let r = ui.add_enabled_ui(may.is_ok(), |ui| button(ui, "Try", false, false));
                        if r.inner {
                            try_it = Some(ch.id.clone());
                        }
                        r.response.on_hover_text(may.err().unwrap_or("Sends one message about a made-up problem: deployment web in shop."));
                        if button(ui, "Edit", false, false) {
                            edit = Some(ch.clone());
                        }
                    }
                });
                if self.chanform.removing.as_deref() == Some(&ch.id) {
                    ui.horizontal_wrapped(|ui| {
                        said(ui, &format!("Remove {}? Its address or key is taken out of the keychain too.", ch.name), WARNING());
                        if button(ui, "Remove", false, true) {
                            remove = Some(ch.id.clone());
                        }
                        if button(ui, "Keep it", false, false) {
                            self.chanform.removing = None;
                        }
                    });
                }
            }
        });
        if let Some(id) = remove {
            if self.chanform.removing.as_deref() == Some(&id) {
                self.chan_remove(&id);
            } else {
                self.chanform.removing = Some(id);
            }
        }
        if let Some(id) = try_it {
            self.report_try(&id);
        }
        if let Some(ch) = edit {
            self.chan_open(Draft::of(&ch));
        }
    }

    /// "Add a channel": a tile per kind that may be added.
    fn chan_kinds(&mut self, ui: &mut Ui, air: bool) {
        pg::panel(ui, "Add a channel", "");
        let picked = self.chanform.draft.as_ref().filter(|d| d.id.is_empty()).map(|d| d.kind);
        let mut start = None;
        // Tiles in rows of as many as fit.
        let kinds = shown_order(&report::kinds_offered(air));
        let (tile, gap) = (u(150.0), 8.0);
        let per = (((ui.available_width() + gap) / (tile + u(20.0) + gap)).floor() as usize).max(1);
        for some in kinds.chunks(per) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(gap, gap);
                for &k in some {
                    let on = picked == Some(k);
                    let r = Frame::new()
                        .fill(if on { PRIMARY_TEXT().gamma_multiply(0.12) } else { BG_MUTED() })
                        .stroke(Stroke::new(1.0, if on { PRIMARY_TEXT() } else { BORDER_SUBTLE() }))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.set_width(tile);
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                ui.label(RichText::new(k.label()).size(z(13.0)).strong().color(TEXT_DEFAULT()));
                                ui.label(RichText::new(blurb(k)).size(z(11.5)).color(TEXT_SUBTLE()));
                            });
                        })
                        .response
                        .interact(Sense::click())
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if r.clicked() && !on {
                        start = Some(k);
                    }
                }
            });
            ui.add_space(gap);
        }
        if let Some(line) = not_offered(air) {
            ui.add_space(4.0);
            said(ui, &line, TEXT_PLACEHOLDER());
        }
        if let Some(k) = start {
            // Switching the kind of a new one keeps what's common.
            let mut d = Draft::new(k);
            if let Some(old) = self.chanform.draft.as_ref().filter(|d| d.id.is_empty()) {
                d.name = old.name.clone();
                d.all = old.all;
                d.ctxs = old.ctxs.clone();
                (d.broken, d.minor, d.avail, d.solved, d.cap) = (old.broken, old.minor, old.avail, old.solved, old.cap.clone());
                (d.ns, d.names) = (old.ns.clone(), old.names.clone());
            }
            self.chan_open(d);
        }
    }

    fn chan_open(&mut self, d: Draft) {
        self.chanform.open = Some(d.id.clone());
        self.chanform.draft = Some(d);
        self.chanform.errs.clear();
        self.chanform.word = None;
        self.chanform.removing = None;
    }

    fn chan_close(&mut self) {
        self.chanform.open = None;
        self.chanform.draft = None;
        self.chanform.errs.clear();
    }

    /// The form of the open draft.
    fn chan_form(&mut self, ui: &mut Ui, air: bool) {
        let Some(mut d) = self.chanform.draft.take() else { return };
        let old = self.prefs.channels.iter().find(|c| c.id == d.id && !d.id.is_empty()).cloned();
        // Only for a channel whose secret is needed and kept: what the keychain said of it.
        let has = old.as_ref().filter(|o| needs_secret(o)).map(|o| self.chan_has(o));
        let errs = self.chanform.errs.clone();
        let err = |ui: &mut Ui, s: Slot| {
            if let Some((_, e)) = errs.iter().find(|x| x.0 == s) {
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(z(140.0));
                    said(ui, e, DANGER());
                });
            }
        };
        let mut save = false;
        let mut close = false;
        let mut try_it = false;
        let mut remove = false;
        if let Some(o) = &old {
            pg::panel(ui, &format!("Change {}", o.name), o.kind.label());
            if let Some(n) = needs_text(o, has.flatten()) {
                said(ui, &format!("It {n}: type it below. A channel from a settings file comes without its secret and without who gets the messages."), WARNING());
                ui.add_space(4.0);
            }
        }
        if d.look {
            self.chan_look(ui, &d, &mut save, &mut close);
            if close {
                d.look = false;
                close = false;
            }
        } else {
            row(ui, "Name", |ui| {
                ui.add(egui::TextEdit::singleline(&mut d.name).hint_text(if d.kind == ChannelKind::Email { "ops@example.com" } else { "#ops-alerts" }).desired_width(u(260.0).min(ui.available_width())));
            });
            err(ui, Slot::Name);
            for fl in fields(d.kind) {
                row(ui, fl.label, |ui| {
                    let w = u(300.0).min(ui.available_width());
                    match fl.slot {
                        Slot::Extra(k) if k == X_TLS => {
                            let v = d.extra.get(k).cloned().unwrap_or_else(|| "starttls".into());
                            for (id, t, port) in [("starttls", "STARTTLS", "587"), ("tls", "TLS from the start", "465")] {
                                if chip_button(ui, t, v == id) {
                                    d.extra.insert(k.to_string(), id.to_string());
                                    // The usual port goes with it, unless another one was typed.
                                    if d.extra.get(X_PORT).is_none_or(|p| p.is_empty() || p == "587" || p == "465") {
                                        d.extra.insert(X_PORT.to_string(), port.to_string());
                                    }
                                }
                            }
                        }
                        Slot::Extra(k) => {
                            let v = d.extra.entry(k.to_string()).or_default();
                            ui.add(egui::TextEdit::singleline(v).hint_text(fl.hint).desired_width(if k == X_PORT { u(70.0) } else { w }));
                        }
                        Slot::Server => {
                            ui.add(egui::TextEdit::singleline(&mut d.server).hint_text(fl.hint).desired_width(w));
                        }
                        s => {
                            // A secret: typed once, never shown again. What the keychain has is only said.
                            let moved = s == Slot::Password && old.as_ref().is_some_and(|o| !o.host.eq_ignore_ascii_case(d.server.trim()));
                            // A Webhook's token is only there with a header name.
                            let unused = s == Slot::Token && d.kind == ChannelKind::Webhook && old.as_ref().is_none_or(|o| !o.extra.contains_key(X_HEADER));
                            let hint = match has {
                                Some(Some(true)) | Some(None) if !moved && !unused => "kept in the keychain; type to change it",
                                _ => fl.hint,
                            };
                            let v = match s {
                                Slot::Address => &mut d.address,
                                Slot::Token => &mut d.token,
                                _ => &mut d.password,
                            };
                            ui.add(egui::TextEdit::singleline(v).password(true).hint_text(hint).desired_width(w));
                        }
                    }
                    // Said once: in the field when it's kept already, else after it.
                    let note = if has.is_some_and(|h| h != Some(false)) && fl.slot.secret() && !(fl.slot == Slot::Token && d.kind == ChannelKind::Webhook) { fl.note.trim_start_matches("kept in the keychain").trim_start_matches("; ") } else { fl.note };
                    if !note.is_empty() {
                        ui.label(RichText::new(note).size(z(11.5)).color(TEXT_PLACEHOLDER()));
                    }
                });
                if fl.slot == Slot::Token && d.kind == ChannelKind::Webhook {
                    ui.horizontal_wrapped(|ui| {
                        ui.add_space(z(140.0));
                        said(ui, WEBHOOK_TOKEN, TEXT_PLACEHOLDER());
                    });
                }
                err(ui, fl.slot);
            }
            // Clusters: context names are kept; the form shows their names for reports.
            let mut cands: Vec<String> = self.active.clone();
            for c in self.prefs.ai.watch.keys().chain(d.ctxs.iter()) {
                if !cands.contains(c) {
                    cands.push(c.clone());
                }
            }
            let shown: Vec<(String, String)> = cands.iter().map(|c| (c.clone(), self.chan_ctx_name(c))).collect();
            row(ui, "Clusters", |ui| {
                if chip_button(ui, "All watched", d.all) {
                    d.all = true;
                    d.ctxs.clear();
                }
                for (c, name) in &shown {
                    let on = !d.all && d.ctxs.contains(c);
                    if chip_button(ui, name, on) {
                        d.all = false;
                        if on {
                            d.ctxs.retain(|x| x != c);
                        } else {
                            d.ctxs.push(c.clone());
                        }
                    }
                }
            });
            err(ui, Slot::Clusters);
            let unnamed: Vec<&str> = shown.iter().filter(|(c, _)| (d.all || d.ctxs.contains(c)) && report::short_name(&self.prefs.report_names, c).is_none()).map(|(_, n)| n.as_str()).collect();
            if !unnamed.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(z(140.0));
                    said(ui, &format!("Nothing is sent for {} until it has a name for reports (Cases tab).", unnamed.join(", ")), TEXT_PLACEHOLDER());
                });
            }
            // Which problems: the presets; one chosen before them (only the not quite right) is shown while it's set.
            let now_preset = Preset::from_ticks(d.broken, d.minor, d.avail);
            row(ui, "Problems", |ui| {
                for p in Preset::OFFERED.into_iter().chain((now_preset == Some(Preset::MinorOnly)).then_some(Preset::MinorOnly)) {
                    if chip_button(ui, p.label(), now_preset == Some(p)) {
                        (d.broken, d.minor, d.avail) = p.ticks();
                    }
                }
            });
            if let Some(p) = now_preset {
                under(ui, p.includes());
            }
            err(ui, Slot::Tells);
            row(ui, "When solved", |ui| {
                if chip_button(ui, "Tell", d.solved) {
                    d.solved = true;
                }
                if chip_button(ui, "Don't tell", !d.solved) {
                    d.solved = false;
                }
            });
            for (slot, label, hint) in [(Slot::Namespaces, "Namespaces", "all; or like shop, team-*, !kube-*"), (Slot::Names, "Names", "all; or like web-*, !*-canary")] {
                row(ui, label, |ui| {
                    let v = if slot == Slot::Namespaces { &mut d.ns } else { &mut d.names };
                    let w = (ui.available_width() - 8.0).clamp(u(120.0), u(300.0));
                    ui.add(egui::TextEdit::singleline(v).hint_text(hint).desired_width(w));
                });
                err(ui, slot);
            }
            under(ui, "* stands for any letters; ! in front leaves out. A node has no namespace: it isn't sent once namespaces are listed. Names are of what's broken: a workload, a node, a volume claim.");
            row(ui, "At most", |ui| {
                ui.add(egui::TextEdit::singleline(&mut d.cap).desired_width(u(44.0)));
                ui.label(RichText::new("messages an hour; more become one line \"4 more problems\"").size(z(11.5)).color(TEXT_PLACEHOLDER()));
            });
            err(ui, Slot::Cap);
            if report::takes_shared_ca(d.kind) {
                let n = self.prefs.authorities.matches("-----BEGIN CERTIFICATE-----").count();
                let on = d.extra.get(X_SHARED_CA).is_some_and(|v| v == "yes");
                row(ui, "Certificate", |ui| {
                    if chip_button(ui, "This computer's authorities", !on) {
                        d.extra.remove(X_SHARED_CA);
                    }
                    let r = ui.add_enabled_ui(n > 0 || on, |ui| chip_button(ui, &format!("The shared authorities ({n})"), on));
                    if r.inner {
                        d.extra.insert(X_SHARED_CA.to_string(), "yes".to_string());
                    }
                    r.response.on_hover_text("The shared certificate authorities of Settings > Special monitoring, for a server of your own signed by an authority of your own. For a web address only those are then trusted; for mail they're added to this computer's own.");
                });
            }
            row(ui, "Sends", |ui| {
                if chip_button(ui, "On", d.on) {
                    d.on = true;
                }
                if chip_button(ui, "Off", !d.on) {
                    d.on = false;
                }
            });
            ui.add_space(6.0);
            said(ui, SENT_LINE, TEXT_SUBTLE());
            match d.kind {
                ChannelKind::Signal => said(ui, SIGNAL_LINE, TEXT_MUTED()),
                ChannelKind::WhatsApp => {
                    said(ui, WHATSAPP_LINE, TEXT_MUTED());
                    ui.add_space(4.0);
                    said(ui, WHATSAPP_VALUES, TEXT_MUTED());
                    Frame::new().fill(BG_MUTED()).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(8)).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        for l in channels::WHATSAPP_TEMPLATE.lines() {
                            ui.add(egui::Label::new(RichText::new(l).monospace().size(z(12.0)).color(TEXT_DEFAULT())).wrap());
                        }
                    });
                }
                _ => {}
            }
            if old.is_some() && report::paused(d.kind, air) {
                said(ui, "Paused: Air-gapped is on. Its settings are kept; nothing is sent to it.", WARNING());
            }
            ui.add_space(8.0);
            let busy = self.reports.busy.contains(&d.id);
            ui.horizontal_wrapped(|ui| {
                let may = try_ok(old.as_ref(), air, old.as_ref().and_then(|o| self.chan_has(o)), busy);
                let r = ui.add_enabled_ui(may.is_ok(), |ui| button(ui, "Try it with a made-up problem", true, false));
                try_it = r.inner;
                if let Err(why) = may {
                    r.response.on_disabled_hover_text(why);
                }
                if busy {
                    ui.spinner();
                }
                if button(ui, "Save", false, false) {
                    save = true;
                }
                if old.is_some() && button(ui, "Remove", false, false) {
                    remove = true;
                }
                if button(ui, "Close", false, false) {
                    close = true;
                }
            });
            if let Some(o) = &old {
                let (t, ok) = last_text(self.reports.last.get(&o.id), kube::now_secs());
                if ok.is_some() {
                    said(ui, &format!("Last message: {t}"), if ok == Some(false) { DANGER() } else { TEXT_SUBTLE() });
                }
            }
        }
        if let Some((w, ok)) = &self.chanform.word {
            said(ui, w, if *ok { SUCCESS() } else { DANGER() });
        }
        self.chanform.draft = Some(d);
        if save {
            self.chan_save();
        }
        if try_it {
            if let Some(id) = old.as_ref().map(|o| o.id.clone()) {
                self.report_try(&id);
            }
        }
        if remove {
            if let Some(o) = &old {
                self.chanform.removing = Some(o.id.clone());
            }
        }
        if close {
            if let Some(d) = self.chanform.draft.as_mut() {
                d.forget_typed();
            }
            self.chan_close();
        }
    }

    /// The exact message, before a new channel is saved for the first time.
    fn chan_look(&mut self, ui: &mut Ui, d: &Draft, save: &mut bool, back: &mut bool) {
        let pick = if d.all { self.active.iter().find(|c| self.watched(c).is_some()).or(self.active.first()).cloned() } else { d.ctxs.first().cloned() };
        let label = pick.and_then(|c| report::short_name(&self.prefs.report_names, &c)).unwrap_or_else(|| "(the cluster's name for reports)".into());
        let lines = channels::lines(&report::made_up(&label, kube::now_secs()));
        pg::panel(ui, "This is what a message looks like", "");
        said(ui, &format!("Each problem is sent to {} like this, with its own names. Saving sends nothing; Try sends this one.", d.name.trim()), TEXT_SUBTLE());
        ui.add_space(6.0);
        Frame::new().fill(BG_MUTED()).corner_radius(CornerRadius::same(6)).inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if lines.is_empty() {
                said(ui, "(no lines)", TEXT_PLACEHOLDER());
            }
            for l in &lines {
                ui.add(egui::Label::new(RichText::new(l).monospace().size(z(12.5)).color(TEXT_DEFAULT())).wrap());
            }
        });
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if button(ui, "Save", true, false) {
                *save = true;
            }
            if button(ui, "Back", false, false) {
                *back = true;
            }
        });
    }

    /// Save: the secret to the keychain first, then the channel to prefs.json. A new channel shows its message first.
    fn chan_save(&mut self) {
        let Some(mut d) = self.chanform.draft.clone() else { return };
        let old = self.prefs.channels.iter().find(|c| c.id == d.id && !d.id.is_empty()).cloned();
        let had = old.as_ref().map(|o| self.chan_has(o) != Some(false)).unwrap_or(false);
        let id = match &old {
            Some(o) => o.id.clone(),
            None => {
                self.chanform.made += 1;
                let taken: Vec<&str> = self.prefs.channels.iter().map(|c| c.id.as_str()).collect();
                let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|t| t.as_nanos()).unwrap_or_default();
                new_id(&taken, t, self.chanform.made)
            }
        };
        // A form opened before Air-gapped came on: a kind that isn't offered now isn't added (nothing is kept).
        if old.is_none() {
            if let Err(w) = may_add(d.kind, self.airgapped()) {
                self.chanform.word = Some((w, false));
                d.look = false;
                self.chanform.draft = Some(d);
                return;
            }
        }
        let takes_address = fields(d.kind).iter().any(|f| f.slot == Slot::Address);
        let address = (takes_address && !d.address.trim().is_empty()).then(|| report::check_address(d.kind, d.address.trim()));
        d.tried = true;
        let s = match check(&d, &id, old.as_ref(), had, address) {
            Ok(s) => s,
            Err(e) => {
                self.chanform.errs = e;
                self.chanform.word = None;
                // Back to the form, where it's said what's wrong.
                d.look = false;
                self.chanform.draft = Some(d);
                return;
            }
        };
        self.chanform.errs.clear();
        // The first time: the exact message, and Save once more.
        if old.is_none() && !d.look {
            d.look = true;
            self.chanform.draft = Some(d);
            return;
        }
        if self.demo {
            self.chanform.word = Some(("Not in the demo: nothing is saved.".into(), false));
            self.chanform.draft = Some(d);
            return;
        }
        let host = s.ch.host.clone();
        let mut kept = false;
        let mut left: Option<String> = None;
        if self.chan_keychain() {
            let need_old = s.merge && (s.typed || needs_secret(&s.ch));
            let before = if need_old {
                match report::read_secret(&id, &host) {
                    Ok(o) => o.unwrap_or_default(),
                    Err(e) => {
                        self.chanform.word = Some((format!("Not saved: {}", truncate(&e, 200)), false));
                        self.chanform.draft = Some(d);
                        return;
                    }
                }
            } else {
                Secret::default()
            };
            let secret = if s.merge { merged(&s.secret, &before) } else { s.secret.clone() };
            if needs_secret(&s.ch) && !secret_ok(&s.ch, &secret) {
                let slot = match s.ch.kind {
                    ChannelKind::Email => Slot::Password,
                    ChannelKind::Webhook if !secret.address.is_empty() => Slot::Token,
                    ChannelKind::Telegram | ChannelKind::WhatsApp => Slot::Token,
                    _ => Slot::Address,
                };
                self.chanform.errs = vec![(slot, "Needed: the keychain has none for it.".into())];
                self.chanform.draft = Some(d);
                return;
            }
            if s.typed {
                if let Err(e) = report::keep_secret(&id, &host, &secret) {
                    self.chanform.word = Some((format!("Not saved: {}", truncate(&e, 200)), false));
                    self.chanform.draft = Some(d);
                    return;
                }
                kept = true;
            }
            if let Some(oh) = &s.forget {
                let r = report::forget_secret(&id, oh);
                left = moved_word(&report::secret_name(&id, oh), &r);
                self.chanform.has.remove(&report::secret_name(&id, oh));
            }
            if needs_secret(&s.ch) {
                self.chanform.has.insert(report::secret_name(&id, &host), Some(true));
            }
        }
        match self.prefs.channels.iter_mut().find(|c| c.id == id) {
            Some(c) => *c = s.ch.clone(),
            None => self.prefs.channels.push(s.ch.clone()),
        }
        self.save();
        let what = match s.ch.kind {
            ChannelKind::Telegram | ChannelKind::WhatsApp => "its token is",
            ChannelKind::Email => "its password is",
            _ => "its address is",
        };
        let word = if kept { format!("Saved: {what} kept in the keychain.") } else { "Saved.".to_string() };
        let ok = left.is_none();
        let word = word + left.as_deref().unwrap_or("");
        let mut nd = Draft::of(&s.ch);
        nd.forget_typed();
        d.forget_typed();
        self.chanform.open = Some(id);
        self.chanform.draft = Some(nd);
        self.chanform.word = Some((word, ok));
    }

    /// Takes a channel out, and its secret out of the keychain. When the keychain refuses, the channel stays (else
    /// its secret would stay where nothing in Kubedog can take it out) and the page says so.
    fn chan_remove(&mut self, id: &str) {
        self.chanform.removing = None;
        if self.demo {
            self.chanform.word = Some(("Not in the demo: nothing is removed.".into(), false));
            return;
        }
        let Some(ch) = self.prefs.channels.iter().find(|c| c.id == id).cloned() else { return };
        let entry = report::secret_name(&ch.id, &ch.host);
        let forgot = self.chan_keychain().then(|| report::forget_secret(&ch.id, &ch.host));
        let word = match remove_word(&ch.name, &entry, forgot) {
            Ok(w) => w,
            Err(w) => {
                self.chanform.word = Some((w, false));
                return;
            }
        };
        self.chanform.has.remove(&entry);
        self.prefs.channels.retain(|c| c.id != id);
        self.save();
        if self.chanform.draft.as_ref().is_some_and(|d| d.id == id) {
            self.chan_close();
        }
        self.chanform.word = Some((word, true));
    }

    /// For a picture (KUBEDOG_SHOT_CHANNELS=1, called every frame of a screenshot while it's set): made-up channels
    /// in `self.prefs.channels`, never saved, no keychain. Must do nothing when they're there already.
    /// KUBEDOG_SHOT_CHANFORM opens the form: a kind's id ("slack", "email", ...) for a new one, "edit" for the first
    /// made-up channel, "look" for the message before the first save.
    pub(super) fn shot_channels(&mut self) {
        if self.screenshot.is_none() || self.chanform.shot || self.prefs.channels.iter().any(|c| c.id.starts_with("shot-")) {
            return;
        }
        self.chanform.shot = true;
        let ctx = self.active.first().cloned().unwrap_or_else(|| "shop-prod".into());
        let now = kube::now_secs();
        let mk = |id: &str, kind, name: &str, host: &str, on, ctxs: Vec<String>, minor, solved, extra: &[(&str, &str)]| Channel {
            id: id.into(),
            kind,
            name: name.into(),
            host: host.into(),
            on,
            ctxs,
            broken: true,
            minor,
            solved,
            cap: 10,
            extra: extra.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            ..Default::default()
        };
        self.prefs.channels.extend([
            mk("shot-1", ChannelKind::Slack, "#ops-alerts", "hooks.slack.com", true, vec![ctx.clone()], false, true, &[]),
            mk("shot-2", ChannelKind::Mattermost, "Platform team", "chat.example.com", true, vec![], true, true, &[]),
            mk("shot-3", ChannelKind::Email, "ops@example.com", "mail.example.com", true, vec![ctx.clone()], false, false, &[(X_PORT, "587"), (X_TLS, "starttls"), (X_FROM, "kubedog@example.com"), (X_TO, "ops@example.com")]),
            mk("shot-4", ChannelKind::Signal, "On call", "signal.example.com", false, vec![ctx.clone()], false, false, &[(X_NUMBER, "+15550100"), (X_RECIPIENTS, "+15550101")]),
            // On, and of a kind Air-gapped pauses: so a picture can show a paused channel.
            mk("shot-5", ChannelKind::Teams, "Ops team", "teams.example.com", true, vec![], true, false, &[]),
        ]);
        // One with a preset and a scope: what runs short too, not in the system's namespaces.
        if let Some(c) = self.prefs.channels.iter_mut().find(|c| c.id == "shot-1") {
            (c.broken, c.minor, c.avail) = Preset::Availability.ticks();
            c.ns = vec!["!kube-*".into()];
        }
        self.reports.last.insert("shot-1".into(), (now - 300, Ok(())));
        self.reports.last.insert("shot-2".into(), (now - 26 * 3600, Ok(())));
        self.reports.last.insert("shot-3".into(), (now - 720, Ok(())));
        let form = std::env::var("KUBEDOG_SHOT_CHANFORM").unwrap_or_default();
        let new = |kind| {
            let mut d = Draft::new(kind);
            d.name = shot_name(kind).into();
            d.all = false;
            d.ctxs = vec![ctx.clone()];
            d
        };
        match form.as_str() {
            "" => {}
            "edit" => {
                let ch = self.prefs.channels[0].clone();
                self.chan_open(Draft::of(&ch));
            }
            "look" => {
                let mut d = new(ChannelKind::Email);
                d.server = "mail.example.com".into();
                d.extra.insert(X_FROM.into(), "kubedog@example.com".into());
                d.extra.insert(X_TO.into(), "ops@example.com".into());
                d.look = true;
                self.chan_open(d);
            }
            k => {
                if let Some(kind) = ChannelKind::from_id(k) {
                    self.chan_open(new(kind));
                }
            }
        }
    }
}

/// A cell of the list, of a fixed width.
fn cell(ui: &mut Ui, w: f32, add: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(egui::vec2(w, u(34.0)), Layout::top_down(Align::Min), |ui| {
        ui.set_width(w - 8.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        add(ui)
    });
    ui.add_space(8.0);
}

/// A line of the form: its label at the left, then what's in it.
fn row(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        ui.allocate_ui_with_layout(egui::vec2(z(132.0), u(22.0)), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(z(132.0));
            ui.label(RichText::new(label).size(z(12.5)).color(TEXT_MUTED()));
        });
        add(ui)
    });
    ui.add_space(2.0);
}

/// A line under a row of the form, lined up with the row's fields, wrapping there.
fn under(ui: &mut Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.add_space(z(140.0));
        ui.vertical(|ui| said(ui, text, TEXT_PLACEHOLDER()));
    });
}

/// A made-up name that fits the kind, for a new channel's form in a picture.
fn shot_name(kind: ChannelKind) -> &'static str {
    match kind {
        ChannelKind::Slack => "#ops-alerts",
        ChannelKind::Mattermost => "Platform team",
        ChannelKind::Email => "ops@example.com",
        ChannelKind::Teams => "Ops team",
        ChannelKind::Telegram | ChannelKind::Signal | ChannelKind::WhatsApp => "On call",
        ChannelKind::Discord => "Ops server",
        ChannelKind::Webhook => "Our alert tool",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slack() -> Channel {
        Channel { id: "c1".into(), kind: ChannelKind::Slack, name: "#ops".into(), host: "hooks.slack.com".into(), ..Default::default() }
    }

    #[test]
    fn which_fields_a_kind_has() {
        let slots = |k| fields(k).into_iter().map(|f| f.slot).collect::<Vec<_>>();
        for k in [ChannelKind::Slack, ChannelKind::Mattermost, ChannelKind::Teams, ChannelKind::Discord] {
            assert_eq!(slots(k), vec![Slot::Address]);
        }
        assert_eq!(slots(ChannelKind::Email), vec![Slot::Server, Slot::Extra(X_PORT), Slot::Extra(X_TLS), Slot::Extra(X_FROM), Slot::Extra(X_TO), Slot::Extra(X_USER), Slot::Password]);
        assert_eq!(slots(ChannelKind::Telegram), vec![Slot::Token, Slot::Extra(X_CHAT)]);
        assert_eq!(slots(ChannelKind::WhatsApp), vec![Slot::Extra(X_PHONE_ID), Slot::Token, Slot::Extra(X_TEMPLATE), Slot::Extra(X_LANG), Slot::Extra(X_TO)]);
        assert_eq!(slots(ChannelKind::Signal), vec![Slot::Address, Slot::Extra(X_NUMBER), Slot::Extra(X_RECIPIENTS)]);
        assert_eq!(slots(ChannelKind::Webhook), vec![Slot::Address, Slot::Extra(X_HEADER), Slot::Token]);
        // Only the keychain's slots are secret; every kind has a field for each thing its secret holds.
        assert!(Slot::Address.secret() && Slot::Token.secret() && Slot::Password.secret() && !Slot::Server.secret() && !Slot::Extra(X_TO).secret());
        for k in ChannelKind::ALL {
            assert!(!blurb(k).is_empty());
            assert!(fields(k).iter().all(|f| !f.label.is_empty()));
        }
    }

    #[test]
    fn what_isnt_offered() {
        assert_eq!(not_offered(true).as_deref(), Some("Teams, Telegram, Discord, Signal, WhatsApp and plain webhooks aren't offered while Air-gapped is on."));
        assert_eq!(not_offered(false), None);
        let all = shown_order(&ChannelKind::ALL);
        assert_eq!(all.last(), Some(&ChannelKind::Webhook));
        assert_eq!(all.len(), 9);
        assert_eq!(shown_order(&report::kinds_offered(true)), vec![ChannelKind::Slack, ChannelKind::Mattermost, ChannelKind::Email]);
    }

    #[test]
    fn row_states() {
        let sig = [(X_NUMBER.to_string(), "+15550100".to_string()), (X_RECIPIENTS.to_string(), "+15550101".to_string())];
        let mut ch = Channel { kind: ChannelKind::Signal, on: false, host: "127.0.0.1".into(), extra: sig.clone().into(), ..slack() };
        // Off before paused before what it needs: an off channel isn't counted as paused (as the top bar counts).
        assert_eq!(row_state(&ch, true, Some(false)), RowState::Off);
        assert_eq!(row_state(&ch, false, Some(false)), RowState::Off);
        let on = Channel { on: true, ..ch.clone() };
        assert_eq!(row_state(&on, true, Some(false)), RowState::Paused);
        let both = [on.clone(), ch.clone(), slack()];
        assert_eq!(both.iter().filter(|c| row_state(c, true, Some(true)) == RowState::Paused).count(), update::paused_count(&both));
        ch.on = true;
        assert_eq!(row_state(&ch, false, Some(false)), RowState::Needs);
        assert_eq!(needs_text(&ch, Some(false)).as_deref(), Some("needs its address again"));
        // Not known yet (or a picture): taken as there.
        assert_eq!(row_state(&ch, false, None), RowState::Fine);
        assert_eq!(row_state(&ch, false, Some(true)), RowState::Fine);
        // Imported: no recipients. Said without the keychain, and with it.
        ch.extra.clear();
        assert_eq!(needs_text(&ch, None).as_deref(), Some("needs the number that sends again"));
        assert_eq!(needs_text(&ch, Some(false)).as_deref(), Some("needs its address and the number that sends again"));
        ch.extra.insert(X_NUMBER.into(), "+15550100".into());
        assert_eq!(needs_text(&ch, Some(true)).as_deref(), Some("needs who gets its messages again"));
        assert_eq!(row_state(&ch, false, Some(true)), RowState::Needs);
        ch.kind = ChannelKind::Slack;
        assert_eq!(row_state(&ch, true, Some(true)), RowState::Fine);
        // Email without a login needs nothing from the keychain, but needs who it's from and for.
        let mut mail = Channel { kind: ChannelKind::Email, host: "mail.example.com".into(), ..slack() };
        assert!(!needs_secret(&mail));
        assert_eq!(needs_text(&mail, Some(false)).as_deref(), Some("needs who it's from again"));
        mail.extra.insert(X_FROM.into(), "kubedog@example.com".into());
        mail.extra.insert(X_TO.into(), "ops@example.com".into());
        assert_eq!(row_state(&mail, false, Some(false)), RowState::Fine);
        mail.extra.insert(X_USER.into(), "kubedog".into());
        assert!(needs_secret(&mail));
        assert_eq!(row_state(&mail, false, Some(false)), RowState::Needs);
        assert_eq!(needs_text(&mail, Some(false)).as_deref(), Some("needs its password again"));
        // Telegram and WhatsApp from a file: their chat or numbers.
        let tg = Channel { kind: ChannelKind::Telegram, host: report::TELEGRAM_HOST.into(), ..slack() };
        assert_eq!(needs_text(&tg, Some(true)).as_deref(), Some("needs the chat's id again"));
    }

    #[test]
    fn what_a_secret_must_hold() {
        let s = |a: &str, t: &str, p: &str| Secret { address: a.into(), token: t.into(), password: p.into() };
        assert!(secret_ok(&slack(), &s("https://hooks.slack.com/services/T/B/x", "", "")));
        assert!(!secret_ok(&slack(), &s("", "t", "")));
        // Kept for another host: not enough, as for a send.
        assert!(!secret_ok(&slack(), &s("https://example.com/services/T/B/x", "", "")));
        let tg = Channel { kind: ChannelKind::Telegram, host: report::TELEGRAM_HOST.into(), ..slack() };
        assert!(secret_ok(&tg, &s("", "123:abc", "")) && !secret_ok(&tg, &s("a", "", "")));
        // Telegram's token has its shape, as a send wants it.
        assert!(!secret_ok(&tg, &s("", "not a token", "")));
        let mut wh = Channel { kind: ChannelKind::Webhook, host: "example.com".into(), ..slack() };
        assert!(secret_ok(&wh, &s("https://example.com/x", "", "")));
        wh.extra.insert(X_HEADER.into(), "Authorization".into());
        assert!(!secret_ok(&wh, &s("https://example.com/x", "", "")) && secret_ok(&wh, &s("https://example.com/x", "Bearer t", "")));
        // The same answer as a send's own check, for every kind.
        for k in ChannelKind::ALL {
            let c = Channel { kind: k, ..slack() };
            for x in [s("", "", ""), s("https://hooks.slack.com/services/T/B/x", "123:abc", "pw")] {
                assert_eq!(secret_ok(&c, &x), channels::secret_missing(&c, &x).is_none(), "{k:?}");
            }
        }
    }

    #[test]
    fn list_words() {
        let mut ch = slack();
        assert_eq!(tells(&ch), "critical only, solved");
        ch.minor = true;
        assert_eq!(tells(&ch), "everything, solved");
        ch.avail = true;
        ch.solved = false;
        assert_eq!(tells(&ch), "critical and availability");
        (ch.broken, ch.minor) = (false, false);
        assert_eq!(tells(&ch), "nothing");
        ch.minor = true;
        assert_eq!(tells(&ch), "only not quite right");
        let name = |c: &str| format!("<{c}>");
        assert_eq!(reach(&ch, name), "all watched");
        (ch.ctxs, ch.ns, ch.names) = (vec!["a".into(), "b".into()], vec!["shop".into(), "!kube-*".into()], vec!["web-*".into()]);
        assert_eq!(reach(&ch, name), "<a>, <b>; namespaces shop, !kube-*; names web-*");
        assert!(cloud_of(&ch));
        let mm = Channel { kind: ChannelKind::Mattermost, host: "chat.example.com".into(), ..slack() };
        assert!(!cloud_of(&mm));
        // The road is the host's: a Webhook to a cloud's host goes as a cloud.
        assert!(cloud_of(&Channel { kind: ChannelKind::Webhook, host: "discord.com".into(), ..slack() }));
        let mut mail = Channel { kind: ChannelKind::Email, host: "mail.example.com".into(), ..slack() };
        assert_eq!(goes_to(&mail), "mail.example.com");
        mail.extra.insert(X_PORT.into(), "587".into());
        assert_eq!(goes_to(&mail), "mail.example.com:587");
        assert_eq!(last_text(None, 1000), ("never".to_string(), None));
        assert_eq!((short_ago(5), short_ago(302), short_ago(26 * 3600), short_ago(4 * 86400)), ("just now".into(), "5m ago".into(), "26h ago".into(), "4d ago".into()));
        assert_eq!(last_text(Some(&(400, Ok(()))), 1000), ("10m ago, sent".to_string(), Some(true)));
        assert_eq!(last_text(Some(&(400, Err("nothing answers".into()))), 1000).1, Some(false));
    }

    #[test]
    fn ids_for_new_channels() {
        let a = new_id(&[], 123_456_789, 1);
        assert!(a.starts_with('c') && a.chars().all(|c| c.is_ascii_alphanumeric()));
        let b = new_id(&[a.as_str()], 123_456_789, 1);
        assert_ne!(a, b);
        assert_ne!(new_id(&[], 123_456_789, 2), a);
        // It names a keychain entry: nothing in it but letters and digits.
        assert!(report::secret_name(&b, "hooks.slack.com").starts_with(&format!("report-{b}@")));
    }

    #[test]
    fn a_new_channel() {
        let mut d = Draft::new(ChannelKind::Slack);
        // Nothing filled in.
        let e = check(&d, "c1", None, false, None).unwrap_err();
        assert!(e.iter().any(|x| x.0 == Slot::Name) && e.iter().any(|x| x.0 == Slot::Address));
        d.name = " #ops-alerts ".into();
        d.address = "https://hooks.slack.com/services/T/B/x".into();
        // What check_address says of the address is shown under it, as it is.
        let e = check(&d, "c1", None, false, Some(Err("Only https.".into()))).unwrap_err();
        assert_eq!(e, vec![(Slot::Address, "Only https.".to_string())]);
        let s = check(&d, "c1", None, false, Some(Ok(("Hooks.Slack.com".into(), true)))).unwrap();
        assert_eq!((s.ch.id.as_str(), s.ch.name.as_str(), s.ch.host.as_str(), s.ch.cap), ("c1", "#ops-alerts", "hooks.slack.com", 10));
        assert!(s.typed && !s.merge && s.forget.is_none());
        assert_eq!(s.secret.address, "https://hooks.slack.com/services/T/B/x");
        assert!(cloud_of(&s.ch) && s.ch.ctxs.is_empty() && s.ch.on);
        // The secret is never in what prefs.json keeps.
        assert!(!s.ch.json().to_string().contains("services/T/B"));
        // The rest of the form.
        d.cap = "0".into();
        d.all = false;
        d.broken = false;
        let e = check(&d, "c1", None, false, Some(Ok(("hooks.slack.com".into(), true)))).unwrap_err();
        assert_eq!(e.iter().map(|x| x.0).collect::<Vec<_>>(), vec![Slot::Cap, Slot::Clusters, Slot::Tells]);
        d.cap = "abc".into();
        assert!(check(&d, "c1", None, false, None).unwrap_err().iter().any(|x| x.0 == Slot::Cap));
        d.cap = "4".into();
        d.ctxs = vec!["admin@shop-prod".into()];
        d.minor = true;
        let s = check(&d, "c1", None, false, Some(Ok(("hooks.slack.com".into(), true)))).unwrap();
        // The context's name is kept: that's what `wants` compares.
        assert_eq!((s.ch.cap, s.ch.ctxs.clone(), s.ch.broken, s.ch.minor), (4, vec!["admin@shop-prod".to_string()], false, true));
        assert!(s.ch.ns.is_empty() && s.ch.names.is_empty() && !s.ch.avail);
        // A preset and a scope.
        (d.broken, d.minor, d.avail) = Preset::Availability.ticks();
        (d.ns, d.names) = (" team-*, !team-old ".into(), "Web-*".into());
        let s = check(&d, "c1", None, false, Some(Ok(("hooks.slack.com".into(), true)))).unwrap();
        assert_eq!((s.ch.avail, s.ch.ns.clone(), s.ch.names.clone()), (true, vec!["team-*".to_string(), "!team-old".to_string()], vec!["web-*".to_string()]));
        assert_eq!(Draft::of(&s.ch).ns, "team-*, !team-old");
        d.names = "web/api, x".into();
        assert_eq!(check(&d, "c1", None, false, Some(Ok(("hooks.slack.com".into(), true)))).unwrap_err().iter().map(|x| x.0).collect::<Vec<_>>(), vec![Slot::Names]);
    }

    #[test]
    fn changing_a_channel() {
        let old = slack();
        let mut d = Draft::of(&old);
        assert!(d.address.is_empty());
        // Nothing typed, the keychain has it: kept as it is, nothing to the keychain.
        let s = check(&d, "c1", Some(&old), true, None).unwrap();
        assert!(!s.typed && s.merge && s.forget.is_none());
        assert_eq!(s.ch, old);
        // The keychain has nothing: it must be typed again.
        let e = check(&d, "c1", Some(&old), false, None).unwrap_err();
        assert_eq!(e[0].0, Slot::Address);
        // A new address on another host: the old one's secret is forgotten.
        d.address = "https://hooks.slack.com/services/T/B/y".into();
        let s = check(&d, "c1", Some(&old), true, Some(Ok(("hooks.slack.com".into(), true)))).unwrap();
        assert!(s.typed && s.forget.is_none());
        let mm = Channel { kind: ChannelKind::Mattermost, host: "chat.example.com".into(), ..slack() };
        let mut d = Draft::of(&mm);
        d.address = "https://chat2.example.com/hooks/x".into();
        let s = check(&d, "c1", Some(&mm), true, Some(Ok(("chat2.example.com".into(), false)))).unwrap();
        assert_eq!(s.forget.as_deref(), Some("chat.example.com"));
        assert!(!s.merge);
        // The shared authorities only when ticked, and only for a kind that goes to a server of your own.
        d.extra.insert(X_SHARED_CA.into(), "yes".into());
        let s = check(&d, "c1", Some(&mm), true, Some(Ok(("chat2.example.com".into(), false)))).unwrap();
        assert_eq!(s.ch.extra.get(X_SHARED_CA).map(|s| s.as_str()), Some("yes"));
        let mut d = Draft::of(&old);
        d.extra.insert(X_SHARED_CA.into(), "yes".into());
        assert!(!check(&d, "c1", Some(&old), true, None).unwrap().ch.extra.contains_key(X_SHARED_CA));
    }

    #[test]
    fn try_only_where_it_can_go() {
        let mut ch = slack();
        assert_eq!(try_ok(Some(&ch), false, Some(true), false), Ok(()));
        assert!(try_ok(None, false, Some(true), false).unwrap_err().starts_with("Save it first"));
        assert!(try_ok(Some(&ch), false, Some(true), true).is_err());
        assert!(try_ok(Some(&ch), false, Some(false), false).unwrap_err().starts_with("Edit it first"));
        ch.on = false;
        assert!(try_ok(Some(&ch), false, Some(true), false).unwrap_err().starts_with("It's off"));
        let sig = Channel { kind: ChannelKind::Signal, host: "127.0.0.1".into(), ..slack() };
        assert_eq!(try_ok(Some(&sig), true, Some(true), false), Err("Paused: Air-gapped is on."));
    }

    #[test]
    fn air_gapped_adds_only_what_it_offers() {
        assert!(may_add(ChannelKind::Telegram, false).is_ok() && may_add(ChannelKind::Slack, true).is_ok() && may_add(ChannelKind::Email, true).is_ok());
        assert!(may_add(ChannelKind::Telegram, true).unwrap_err().contains("not Telegram"));
        assert!(may_add(ChannelKind::Teams, true).is_err());
    }

    #[test]
    fn a_secret_that_stays_in_the_keychain_is_said() {
        let e = "report-c1@hooks.slack.com";
        assert_eq!(remove_word("#ops", e, Some(Ok(true))), Ok("#ops is removed.".to_string()));
        assert_eq!(remove_word("#ops", e, Some(Ok(false))), Ok("#ops is removed.".to_string()));
        assert_eq!(remove_word("#ops", e, None), Ok("#ops is removed.".to_string()));
        let w = remove_word("#ops", e, Some(Err("access denied".into()))).unwrap_err();
        assert!(w.starts_with("#ops is kept") && w.contains(e) && w.contains("access denied"), "{w}");
        assert_eq!(moved_word(e, &Ok(true)), None);
        assert_eq!(moved_word(e, &Ok(false)), None);
        assert!(moved_word(e, &Err("locked".into())).unwrap().contains(e));
    }

    #[test]
    fn mail_addresses_as_a_send_takes_them() {
        let mut d = Draft::new(ChannelKind::Email);
        d.name = "ops".into();
        d.server = "mail.example.com".into();
        for (from, to, bad) in [("ops@", "ops@example.com", Some(Slot::Extra(X_FROM))), ("kubedog@example.com, b@example.com", "ops@example.com", Some(Slot::Extra(X_FROM))), ("kubedog@example.com", "a@b c@d", Some(Slot::Extra(X_TO))), ("kubedog@example.com", "a@example.com; b@example.com", None)] {
            d.extra.insert(X_FROM.into(), from.into());
            d.extra.insert(X_TO.into(), to.into());
            let r = check(&d, "c2", None, false, None);
            match bad {
                Some(slot) => assert_eq!(r.unwrap_err().iter().map(|x| x.0).collect::<Vec<_>>(), vec![slot], "{from} {to}"),
                None => {
                    // What the form takes, a send takes too.
                    let ch = r.unwrap().ch;
                    assert_eq!(channels::settings_missing(&ch), None);
                }
            }
        }
    }

    #[test]
    fn email_form() {
        let mut d = Draft::new(ChannelKind::Email);
        d.name = "ops".into();
        d.server = "https://mail.example.com".into();
        d.extra.insert(X_FROM.into(), "kubedog@example.com".into());
        d.extra.insert(X_TO.into(), "ops@example.com, oncall".into());
        let e = check(&d, "c2", None, false, None).unwrap_err();
        assert_eq!(e.iter().map(|x| x.0).collect::<Vec<_>>(), vec![Slot::Server, Slot::Extra(X_TO)]);
        d.server = "Mail.Example.com".into();
        d.extra.insert(X_TO.into(), "ops@example.com, oncall@example.com".into());
        // No login: no password, nothing for the keychain.
        let s = check(&d, "c2", None, false, None).unwrap();
        assert_eq!((s.ch.host.as_str(), s.typed), ("mail.example.com", false));
        assert_eq!(s.ch.extra.get(X_TLS).map(|s| s.as_str()), Some("starttls"));
        // A login wants its password.
        d.extra.insert(X_USER.into(), "kubedog".into());
        assert_eq!(check(&d, "c2", None, false, None).unwrap_err(), vec![(Slot::Password, "Needed with a user.".to_string())]);
        d.password = "pw".into();
        let s = check(&d, "c2", None, false, None).unwrap();
        assert_eq!(s.secret.password, "pw");
        assert!(!s.ch.json().to_string().contains("\"pw\""));
        // Another server: typed again, the old entry forgotten.
        let old = s.ch.clone();
        let mut d = Draft::of(&old);
        d.server = "mail2.example.com".into();
        let e = check(&d, "c2", Some(&old), true, None).unwrap_err();
        assert_eq!(e, vec![(Slot::Password, "Type it again: it was kept for the old server.".to_string())]);
        d.password = "pw2".into();
        assert_eq!(check(&d, "c2", Some(&old), true, None).unwrap().forget.as_deref(), Some("mail.example.com"));
        // A bad port.
        let mut d = Draft::of(&old);
        d.extra.insert(X_PORT.into(), "99999".into());
        assert!(check(&d, "c2", Some(&old), true, None).unwrap_err().iter().any(|x| x.0 == Slot::Extra(X_PORT)));
        // The server's name is checked by report::check_address, as for every kind.
        for bad in ["ops@mail.example.com", "mail.example.com:25", ""] {
            let mut d = Draft::of(&old);
            d.server = bad.into();
            assert!(check(&d, "c2", Some(&old), true, None).unwrap_err().iter().any(|x| x.0 == Slot::Server), "{bad}");
        }
        let mut d = Draft::of(&old);
        d.server = "127.0.0.1".into();
        d.password = "pw".into();
        assert_eq!(check(&d, "c2", Some(&old), true, None).unwrap().ch.host, "127.0.0.1");
    }

    #[test]
    fn token_kinds_and_webhook() {
        let mut d = Draft::new(ChannelKind::Telegram);
        d.name = "ops".into();
        d.extra.insert(X_CHAT.into(), "-100123".into());
        assert_eq!(check(&d, "c3", None, false, None).unwrap_err(), vec![(Slot::Token, "Needed.".to_string())]);
        d.token = "abc".into();
        assert_eq!(check(&d, "c3", None, false, None).unwrap_err()[0].0, Slot::Token);
        d.token = "123:abc".into();
        let s = check(&d, "c3", None, false, None).unwrap();
        assert_eq!((s.ch.host.as_str(), s.secret.token.as_str()), (report::TELEGRAM_HOST, "123:abc"));
        assert!(!s.ch.json().to_string().contains("123:abc"));
        let mut d = Draft::new(ChannelKind::WhatsApp);
        d.name = "ops".into();
        assert_eq!(check(&d, "c4", None, false, None).unwrap_err().len(), 4);
        let mut d = Draft::new(ChannelKind::Webhook);
        d.name = "hook".into();
        d.address = "https://example.com/in".into();
        d.extra.insert(X_HEADER.into(), "Authorization".into());
        let ok = || Some(Ok(("example.com".to_string(), false)));
        assert_eq!(check(&d, "c5", None, false, ok()).unwrap_err(), vec![(Slot::Token, "Needed with a header name.".to_string())]);
        d.extra.insert(X_HEADER.into(), "Bad Header".into());
        d.token = "t".into();
        assert_eq!(check(&d, "c5", None, false, ok()).unwrap_err()[0].0, Slot::Extra(X_HEADER));
        let mut d = Draft::new(ChannelKind::Signal);
        d.name = "On call".into();
        assert_eq!(check(&d, "c6", None, false, None).unwrap_err().iter().map(|x| x.0).collect::<Vec<_>>(), vec![Slot::Address, Slot::Extra(X_NUMBER), Slot::Extra(X_RECIPIENTS)]);
    }

    #[test]
    fn merging_with_the_keychain() {
        let typed = Secret { address: String::new(), token: "new".into(), password: String::new() };
        let old = Secret { address: "https://example.com/in".into(), token: "old".into(), password: String::new() };
        assert_eq!(merged(&typed, &old), Secret { address: "https://example.com/in".into(), token: "new".into(), password: String::new() });
    }
}
