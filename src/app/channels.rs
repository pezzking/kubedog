//! The shapes of a report per kind of channel (Slack, Mattermost, Webhook, Teams, Telegram, Discord, Signal,
//! WhatsApp, Email), and posting one. Only `report.rs` calls in here; nothing in here decides whether to send.
//!
//! How `report_send` (report.rs) uses this, in its thread: Email: `mail_of`, then `send_mail`. Every other kind:
//! `dest`, then `post` of each of `bodies` on its own, each retried on its own (so a retry never sends again to a
//! WhatsApp number that already got it).
// Much of this is still empty and unused; take this out once it's all in use.
#![allow(dead_code)]

use super::report::{Channel, Message, Secret};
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
    /// Certificate authorities of your own (PEM) trusted as well; empty: this computer's own list.
    pub(super) ca: String,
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

/// The few lines every message is made of, as plain text:
/// "Kubedog · shop-prod · problem", "Deployment web in shop: 0/3 pods ready", "Likely cause: …", "Since 10:31 · …".
pub(super) fn lines(m: &Message) -> Vec<String> {
    let _ = m;
    vec![]
}

/// Slack's incoming webhook: `{"text": …, "blocks": […]}`.
pub(super) fn slack(m: &Message) -> Value {
    let _ = m;
    Value::Null
}

/// Mattermost's incoming webhook: `{"text": …}` in Markdown (`text` is required).
pub(super) fn mattermost(m: &Message) -> Value {
    let _ = m;
    Value::Null
}

/// A plain Webhook: the message's fields as they are, plus `text`.
pub(super) fn webhook(m: &Message) -> Value {
    let _ = m;
    Value::Null
}

/// Microsoft Teams through a Workflows address: a message with one attachment of the Adaptive Card type.
pub(super) fn teams(m: &Message) -> Value {
    let _ = m;
    Value::Null
}

/// Telegram's `sendMessage`: `{"chat_id": chat, "text": …}`.
pub(super) fn telegram(m: &Message, chat: &str) -> Value {
    let _ = (m, chat);
    Value::Null
}

/// Discord's webhook: `{"content": …}`.
pub(super) fn discord(m: &Message) -> Value {
    let _ = m;
    Value::Null
}

/// signal-cli-rest-api's `/v2/send`: `{"message": …, "number": sender, "recipients": […]}`.
pub(super) fn signal(m: &Message, number: &str, recipients: &[String]) -> Value {
    let _ = (m, number, recipients);
    Value::Null
}

/// The values filled into an approved WhatsApp template, in its order (the words around them are Meta's).
pub(super) fn whatsapp_params(m: &Message) -> Vec<String> {
    let _ = m;
    vec![]
}

/// Meta's Cloud API: a template message to one phone number (`to`), with `whatsapp_params`.
pub(super) fn whatsapp(m: &Message, template: &str, lang: &str, to: &str) -> Value {
    let _ = (m, template, lang, to);
    Value::Null
}

/// Email: (subject, text).
pub(super) fn email(m: &Message) -> (String, String) {
    let _ = m;
    (String::new(), String::new())
}

/// Where a channel's message goes, from its settings and its secret; `ca` are the authorities of your own
/// (Settings). An error says what's missing ("needs its address again"), never the address.
pub(super) fn dest(ch: &Channel, secret: &Secret, ca: &str) -> Result<Dest, String> {
    let _ = (ch, secret, ca);
    Err("Not built yet.".into())
}

/// The bodies to post for a message: one for most kinds, one per phone number for WhatsApp. Not for Email.
pub(super) fn bodies(ch: &Channel, m: &Message) -> Vec<Value> {
    let _ = (ch, m);
    vec![]
}

/// Posts one body (JSON) with `ai::report_agent`. Only a 2xx counts as sent; a 3xx is a `Stop` (no redirects).
pub(super) fn post(d: &Dest, body: &Value) -> Result<(), Fail> {
    let _ = (d, body);
    Err(Fail::Stop("Not built yet.".into()))
}

/// Email's settings from a channel and its secret; `ca` as for `dest`.
pub(super) fn mail_of(ch: &Channel, secret: &Secret, ca: &str) -> Result<Mail, String> {
    let _ = (ch, secret, ca);
    Err("Not built yet.".into())
}

/// Sends one mail with `lettre` (SMTP, STARTTLS or TLS from the start, certificates checked, about 15 seconds).
pub(super) fn send_mail(mail: &Mail, subject: &str, text: &str) -> Result<(), Fail> {
    let _ = (mail, subject, text);
    Err(Fail::Stop("Not built yet.".into()))
}

