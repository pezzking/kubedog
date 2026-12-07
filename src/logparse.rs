//! How serious a log line is. Rather than knowing every logger's layout, this reads a line the way
//! a person does: a JSON field or `level=` first, then the marks at the start of the line, and
//! then a level word among the first few words, where loggers put it.

use serde_json::Value;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
    Fatal,
    Other,
}

impl Level {
    pub const ALL: [Level; 7] = [Level::Fatal, Level::Error, Level::Warn, Level::Info, Level::Debug, Level::Trace, Level::Other];

    pub fn label(self) -> &'static str {
        match self {
            Level::Trace => "Trace",
            Level::Debug => "Debug",
            Level::Info => "Info",
            Level::Warn => "Warning",
            Level::Error => "Error",
            Level::Fatal => "Fatal",
            Level::Other => "Other",
        }
    }

    /// The level a word names, in any case.
    fn named(word: &str) -> Option<Level> {
        let w = word.to_ascii_lowercase();
        Some(match w.as_str() {
            "trace" | "trc" | "verbose" | "finest" | "silly" => Level::Trace,
            "debug" | "dbg" | "fine" => Level::Debug,
            "info" | "inf" | "information" | "notice" | "log" => Level::Info,
            "warn" | "wrn" | "warning" => Level::Warn,
            "error" | "err" | "eror" | "failure" => Level::Error,
            "fatal" | "ftl" | "panic" | "critical" | "crit" | "severe" | "alert" | "emerg" | "emergency" => Level::Fatal,
            _ => return None,
        })
    }

    /// Syslog's severity is what's left of the priority after taking out the facility.
    fn from_priority(p: u32) -> Level {
        [Level::Fatal, Level::Fatal, Level::Fatal, Level::Error, Level::Warn, Level::Info, Level::Info, Level::Debug][(p & 7) as usize]
    }

    /// Numbers as Node loggers write them, in tens.
    fn from_tens(n: i64) -> Level {
        match n / 10 {
            i64::MIN..=1 => Level::Trace,
            2 => Level::Debug,
            3 => Level::Info,
            4 => Level::Warn,
            5 => Level::Error,
            _ => Level::Fatal,
        }
    }
}

/// The text without terminal codes (colours, cursor moves, window titles).
pub fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match it.next() {
            // A control sequence ends at its letter.
            Some('[') => {
                for c in it.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // A title ends at a bell, or at an escape and a backslash.
            Some(']') => {
                while let Some(c) = it.next() {
                    if c == '\u{7}' {
                        break;
                    }
                    if c == '\u{1b}' {
                        it.next_if_eq(&'\\');
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Whether a word is a moment like 2024-01-02T15:04:05.1Z.
fn is_moment(w: &str) -> bool {
    let b = w.as_bytes();
    b.len() >= 20 && b[..4].iter().all(u8::is_ascii_digit) && b[4] == b'-' && b[7] == b'-' && b[10] == b'T' && b[13] == b':' && b[16] == b':'
}

/// Where the time kubectl puts in front of a line is, as (start, end): at the very start, or right after a name in
/// square brackets. None when the line has none there.
pub fn stamp_span(line: &str) -> Option<(usize, usize)> {
    let start = if line.starts_with('[') { line.find("] ").map(|i| i + 2)? } else { 0 };
    let word = line[start..].split(' ').next()?;
    is_moment(word).then_some((start, start + word.len()))
}

/// Where `needle` (in small letters) is in `text`, in any case: byte ranges, in order, never overlapping.
pub fn marks(text: &str, needle: &str) -> Vec<(usize, usize)> {
    if needle.is_empty() {
        return vec![];
    }
    // The same places as in `text` are needed: a letter whose small form is longer or shorter moves them.
    let mut low = text.to_lowercase();
    if low.len() != text.len() {
        low = text.to_ascii_lowercase();
    }
    let mut out = vec![];
    let mut at = 0;
    while let Some(i) = low[at..].find(needle) {
        let (a, b) = (at + i, at + i + needle.len());
        if text.is_char_boundary(a) && text.is_char_boundary(b) {
            out.push((a, b));
        }
        at = b;
    }
    out
}

/// A line without the "[pod/name/container]" kubectl puts in front of it when several are read together.
pub fn without_source(line: &str) -> &str {
    if line.starts_with("[pod/") {
        if let Some((_, after)) = line.split_once("] ") {
            return after;
        }
    }
    line
}

/// Split off what kubectl adds in front ("[pod/name/container]" and the time).
pub fn split_prefixes(line: &str) -> (&str, &str) {
    let mut rest = line;
    if rest.starts_with("[pod/") {
        if let Some((_, after)) = rest.split_once("] ") {
            rest = after;
        }
    }
    if let Some((first, after)) = rest.split_once(' ') {
        if is_moment(first) {
            rest = after;
        }
    }
    line.split_at(line.len() - rest.len())
}

/// Names loggers give the field.
pub fn is_level_field(k: &str) -> bool {
    let k = k.trim_start_matches('@').to_ascii_lowercase().replace(['_', '-', '.'], "");
    matches!(k.as_str(), "level" | "lvl" | "l" | "severity" | "severitytext" | "loglevel" | "levelname")
}

fn from_json(v: &Value) -> Option<Level> {
    let o = v.as_object()?;
    let value = |v: &Value| match v {
        Value::String(s) => Level::named(s.trim()),
        Value::Number(n) => n.as_i64().map(Level::from_tens),
        _ => None,
    };
    o.iter()
        .filter(|(k, _)| is_level_field(k))
        .find_map(|(_, v)| value(v))
        // One level down: {"log": {"level": ...}}.
        .or_else(|| o.get("log").and_then(|l| l.as_object()).and_then(|l| l.iter().filter(|(k, _)| is_level_field(k)).find_map(|(_, v)| value(v))))
}

/// `level=warn`, `severity="error"` anywhere in the line.
fn from_pairs(t: &str) -> Option<Level> {
    t.split_whitespace().find_map(|w| {
        let (k, v) = w.split_once('=')?;
        if is_level_field(k) { Level::named(v.trim_matches(|c| c == '"' || c == '\'' || c == ',')) } else { None }
    })
}

/// Kubernetes' own programs: a letter, the month and day, then the time ("E0102 15:04:05...").
fn from_klog(t: &str) -> Option<Level> {
    let (head, after) = t.split_once(' ')?;
    let b = head.as_bytes();
    if b.len() != 5 || !b[1..].iter().all(u8::is_ascii_digit) || !after.trim_start().starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    match b[0] {
        b'I' => Some(Level::Info),
        b'W' => Some(Level::Warn),
        b'E' => Some(Level::Error),
        b'F' => Some(Level::Fatal),
        _ => None,
    }
}

/// A level among the first words. It counts when it's in capitals, in brackets, or followed by a
/// colon or a dash at the start, so "no error found" stays what it is.
fn from_words(t: &str) -> Option<Level> {
    for (i, w) in t.split_whitespace().take(7).enumerate() {
        let mark = |c: char| !c.is_alphanumeric();
        let bare = w.trim_matches(mark);
        // "main|WARN|text" holds several.
        for part in bare.split('|') {
            let Some(l) = Level::named(part) else { continue };
            let capitals = part.chars().all(|c| c.is_ascii_uppercase()) && part != "LOG";
            let bracketed = w.starts_with(['[', '(', '<']) && w.ends_with([']', ')', '>', ':']);
            let opening = i == 0 && w.ends_with([':', '-']) || i == 0 && t[w.len().min(t.len())..].trim_start().starts_with("- ");
            if capitals || bracketed || opening {
                return Some(l);
            }
        }
    }
    None
}

/// The level of one log line (the part after kubectl's prefixes).
pub fn level_of(body: &str) -> Level {
    let t = body.trim();
    if t.starts_with('{') {
        if let Ok(v) = serde_json::from_str::<Value>(t) {
            return from_json(&v).unwrap_or(Level::Other);
        }
    }
    if let Some(n) = t.strip_prefix('<').and_then(|r| r.split_once('>')).and_then(|x| x.0.parse::<u32>().ok()).filter(|n| *n < 192) {
        return Level::from_priority(n);
    }
    from_klog(t).or_else(|| from_pairs(t)).or_else(|| from_words(t)).unwrap_or(Level::Other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_the_text_looked_for_is() {
        assert_eq!(marks("GET /cart 500 Error: error again", "error"), vec![(14, 19), (21, 26)]);
        assert_eq!(marks("nothing here", "error"), vec![]);
        assert_eq!(marks("anything", ""), vec![], "nothing looked for: nothing marked");
        assert_eq!(marks("aaa", "aa"), vec![(0, 2)], "never overlapping");
        // Letters of more than one byte before the place: the place is still where the text is.
        let t = "Zoë says ERROR";
        let m = marks(t, "error");
        assert_eq!(m.len(), 1);
        assert_eq!(&t[m[0].0..m[0].1], "ERROR");
        // A letter whose small form is longer (İ): the places still fit the line.
        let t = "İstanbul TIMEOUT";
        let m = marks(t, "timeout");
        assert_eq!(m.iter().map(|x| &t[x.0..x.1]).collect::<Vec<_>>(), vec!["TIMEOUT"]);
    }

    #[test]
    fn where_the_time_is() {
        let t = "2026-11-29T10:00:07.123456789Z";
        assert_eq!(stamp_span(&format!("{t} INFO request served")), Some((0, t.len())));
        // After the container's name, as with several containers.
        assert_eq!(stamp_span(&format!("[web] {t} INFO x")), Some((6, 6 + t.len())));
        assert_eq!(stamp_span(&format!("[pod/web-1/app] {t} x")), Some((16, 16 + t.len())));
        // Where a line is from can be left out; a line that only looks a bit like it stays whole.
        assert_eq!(without_source("[pod/web-1/app] 2026-11-29T10:00:00Z hi"), "2026-11-29T10:00:00Z hi");
        assert_eq!(without_source("plain [pod/x] text"), "plain [pod/x] text");
        assert_eq!(without_source("[pod/web-1/app]"), "[pod/web-1/app]");
        // No time in front: a time further on is the program's own text.
        assert_eq!(stamp_span(&format!("INFO at {t}")), None);
        assert_eq!(stamp_span("[web] INFO x"), None);
        assert_eq!(stamp_span(""), None);
        assert_eq!(stamp_span("[half open"), None);
    }

    #[test]
    fn levels() {
        for (line, want) in [
            (r#"{"level":"warn","msg":"x"}"#, Level::Warn),
            (r#"{"log.level":"error"}"#, Level::Error),
            (r#"{"log":{"level":"debug"}}"#, Level::Debug),
            (r#"{"severity":"INFO","level_detail":"error"}"#, Level::Info),
            (r#"{"level":50,"msg":"x"}"#, Level::Error),
            (r#"{"msg":"ERROR in text"}"#, Level::Other),
            ("E0102 15:04:05.123456    1234 main.go:42] boom", Level::Error),
            ("2024-01-02 15:04:05,123 - app - WARNING - careful", Level::Warn),
            ("2024-01-02 15:04:05.123  INFO 1 --- [main] c.e.App : started", Level::Info),
            ("[2024-01-02 15:04:05 +0000] [7] [ERROR] worker died", Level::Error),
            ("E, [2024-01-02T15:04:05.1 #12] ERROR -- : no", Level::Error),
            ("<11>1 2024-01-02T15:04:05Z host app 1 - - failed", Level::Error),
            (r#"time=2024 level=debug msg="x""#, Level::Debug),
            (r#"ts=1 severity="error" ERR"#, Level::Error),
            ("[error] something broke", Level::Error),
            ("WARN: low disk", Level::Warn),
            ("warning: low disk", Level::Warn),
            ("12:00:01|main|FATAL|gone", Level::Fatal),
            ("just text", Level::Other),
            ("no error found", Level::Other),
            ("the cache had an error: none", Level::Other),
            ("one two three four five six seven ERROR", Level::Other),
            ("", Level::Other),
        ] {
            assert_eq!(level_of(line), want, "{line}");
        }
    }

    #[test]
    fn prefixes_and_codes() {
        let (head, body) = split_prefixes("[pod/a/b] 2024-01-02T15:04:05.1Z ERROR x");
        assert_eq!((head, body), ("[pod/a/b] 2024-01-02T15:04:05.1Z ", "ERROR x"));
        assert_eq!(split_prefixes("2024-01-02T15:04:05Z hé").1, "hé");
        assert_eq!(split_prefixes("plain text"), ("", "plain text"));
        assert_eq!(strip_ansi("\u{1b}[31;1mred\u{1b}[0m \u{1b}]0;title\u{7}ok\u{1b}[2K"), "red ok");
        assert_eq!(strip_ansi("cut \u{1b}["), "cut ");
    }
}
