//! The rows of the lists as they were last time, kept on this computer (only when switched on in Settings), so a
//! page shows something while its cluster is still being read. Rows for the table only: never the objects, never
//! secrets or events, and nothing concludes anything from them.

use super::*;
use resources::{Cell, SortKey, Tone};

/// Older than this isn't shown any more.
const MOST_AGE: u64 = 7 * 24 * 3600;
/// No more rows than this are kept per list.
const MOST_ROWS: usize = 20_000;
/// A list is written at most this often.
const SAVE_EVERY: Duration = Duration::from_secs(60);

const TONES: [Tone; 9] = [Tone::Normal, Tone::Muted, Tone::Success, Tone::Fresh, Tone::Young, Tone::Warning, Tone::Danger, Tone::Info, Tone::Link];

/// Which kinds are kept: not what holds secrets, and not events (old ones say nothing).
pub(super) fn kept_kind(kind: Kind) -> bool {
    !matches!(kind, Kind::Secrets | Kind::Events)
}

fn folder() -> Option<std::path::PathBuf> {
    Some(kube::data_dir()?.join("lists"))
}

/// A file name from a cluster's name: nothing of the name itself goes into the path.
fn file(ctx: &str, kind: Kind) -> Option<std::path::PathBuf> {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in ctx.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x100000001b3);
    }
    Some(folder()?.join(format!("{h:016x}-{kind:?}.json")))
}

pub(super) fn to_json(ctx: &str, kind: Kind, rows: &[Row], saved: u64) -> String {
    let rows: Vec<Value> = rows
        .iter()
        .take(MOST_ROWS)
        .map(|r| {
            let cells: Vec<Value> = r
                .cells
                .iter()
                .map(|c| {
                    let sort = match &c.sort {
                        SortKey::Num(n) => serde_json::json!(n),
                        SortKey::Text(t) => serde_json::json!(t),
                    };
                    serde_json::json!([c.text, TONES.iter().position(|t| *t == c.tone).unwrap_or(0), sort])
                })
                .collect();
            let work = r.workload.as_ref().map(|(k, n)| serde_json::json!([format!("{k:?}"), n]));
            serde_json::json!([r.ns, r.name, cells, r.req, work])
        })
        .collect();
    serde_json::json!({"v": 1, "ctx": ctx, "kind": format!("{kind:?}"), "saved": saved, "rows": rows}).to_string()
}

/// The rows in a kept file, and when they were kept. None when it's of another cluster or kind, or not understood.
pub(super) fn from_json(text: &str, ctx: &str, kind: Kind) -> Option<(Vec<Row>, u64)> {
    let v: Value = serde_json::from_str(text).ok()?;
    if v["v"] != 1 || v["ctx"].as_str() != Some(ctx) || v["kind"].as_str() != Some(format!("{kind:?}").as_str()) {
        return None;
    }
    let width = kind.all_columns().len();
    let mut rows = vec![];
    for r in v["rows"].as_array()? {
        let cells: Vec<Cell> = r[2]
            .as_array()?
            .iter()
            .map(|c| Cell {
                text: c[0].as_str().unwrap_or("").to_string(),
                tone: c[1].as_u64().and_then(|i| TONES.get(i as usize).copied()).unwrap_or(Tone::Normal),
                sort: match &c[2] {
                    Value::String(t) => SortKey::Text(t.clone()),
                    n => SortKey::Num(n.as_f64().unwrap_or(0.0)),
                },
            })
            .collect();
        // Kept by a version with other columns: not shown under the wrong headings.
        if cells.len() < width {
            return None;
        }
        let mut req = [0.0; 4];
        for (i, x) in req.iter_mut().enumerate() {
            *x = r[3][i].as_f64().unwrap_or(0.0);
        }
        let workload = match (r[4][0].as_str(), r[4][1].as_str()) {
            (Some(k), Some(n)) => [Kind::Deployments, Kind::StatefulSets, Kind::DaemonSets].into_iter().find(|x| format!("{x:?}") == k).map(|k| (k, n.to_string())),
            _ => None,
        };
        rows.push(Row { ns: r[0].as_str()?.to_string(), name: r[1].as_str()?.to_string(), cells, req, workload });
    }
    Some((rows, v["saved"].as_u64()?))
}

/// What was kept of a list, when it isn't too old.
pub(super) fn load(ctx: &str, kind: Kind) -> Option<(Vec<Row>, u64)> {
    if !kept_kind(kind) {
        return None;
    }
    let text = std::fs::read_to_string(file(ctx, kind)?).ok()?;
    let (rows, saved) = from_json(&text, ctx, kind)?;
    let now = kube::now_secs().max(0) as u64;
    (saved <= now && now - saved <= MOST_AGE && !rows.is_empty()).then_some((rows, saved))
}

fn save(ctx: &str, kind: Kind, rows: &[Row]) {
    let Some(f) = file(ctx, kind) else { return };
    let Some(dir) = f.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let text = to_json(ctx, kind, rows, kube::now_secs().max(0) as u64);
    // Written beside it and moved over, so a half-written file is never read.
    let tmp = f.with_extension("part");
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let done = o.open(&tmp).and_then(|mut w| std::io::Write::write_all(&mut w, text.as_bytes()));
    if done.is_ok() {
        let _ = std::fs::rename(&tmp, &f);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Removes everything that was kept (the setting was switched off).
pub(super) fn forget_all() {
    if let Some(d) = folder() {
        let _ = std::fs::remove_dir_all(d);
    }
}

/// "3 min", "2 h", "4 days": how long ago rows were kept.
pub(super) fn ago(saved: u64) -> String {
    let s = (kube::now_secs().max(0) as u64).saturating_sub(saved);
    match s {
        0..=89 => "a moment".to_string(),
        90..=5399 => format!("{} min", (s + 30) / 60),
        5400..=129_599 => format!("{} h", (s + 1800) / 3600),
        _ => format!("{} days", (s + 43_200) / 86_400),
    }
}

impl KubedogApp {
    /// Whether rows are kept between runs. Pictures and the demo neither read nor write them.
    pub(super) fn kept_on(&self) -> bool {
        // (Test aid: KUBEDOG_SHOT_KEPT=1 keeps and shows them in a picture too, in the folder HOME points at.)
        !self.demo && if self.screenshot.is_none() { self.prefs.keep_lists } else { std::env::var("KUBEDOG_SHOT_KEPT").is_ok() }
    }

    /// Keeps a list's rows as they are now, when that's switched on and it wasn't done just before.
    pub(super) fn kept_save(&mut self, key: &str) {
        if !self.kept_on() || self.kept_at.get(key).map(|t| t.elapsed() < SAVE_EVERY).unwrap_or(false) {
            return;
        }
        let (Some(kind), Some(ctx)) = (kind_from_key(key), key.split('|').nth(1)) else { return };
        let Some(st) = self.lists.get(key).filter(|l| l.error.is_none() && l.fetched.is_some()) else { return };
        if !kept_kind(kind) {
            return;
        }
        self.kept_at.insert(key.to_string(), Instant::now());
        let (ctx, rows) = (ctx.to_string(), st.rows.clone());
        std::thread::spawn(move || save(&ctx, kind, &rows));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rows_come_back_as_they_were_kept() {
        let pod = json!({"metadata": {"name": "web-1", "namespace": "shop", "ownerReferences": [{"kind": "ReplicaSet", "name": "web-6c7"}]}, "spec": {"containers": [{"name": "app", "image": "example.com/web:1", "resources": {"requests": {"cpu": "250m"}}}]}, "status": {"phase": "Running"}});
        let rows = vec![make_row(Kind::Pods, &pod)];
        let text = to_json("shop", Kind::Pods, &rows, 1000);
        let (back, saved) = from_json(&text, "shop", Kind::Pods).unwrap();
        assert_eq!(saved, 1000);
        assert_eq!((back[0].ns.as_str(), back[0].name.as_str()), ("shop", "web-1"));
        assert_eq!(back[0].cells.iter().map(|c| (c.text.clone(), c.tone, c.sort.clone())).collect::<Vec<_>>(), rows[0].cells.iter().map(|c| (c.text.clone(), c.tone, c.sort.clone())).collect::<Vec<_>>());
        assert_eq!(back[0].req, rows[0].req);
        assert_eq!(back[0].workload, Some((Kind::Deployments, "web".to_string())));
        // Another cluster's or another kind's file, or one that isn't understood, gives nothing.
        assert!(from_json(&text, "bank", Kind::Pods).is_none());
        assert!(from_json(&text, "shop", Kind::Services).is_none());
        assert!(from_json("{}", "shop", Kind::Pods).is_none() && from_json("", "shop", Kind::Pods).is_none());
        // Nothing of an object but its row is in the file.
        assert!(!text.contains("containers") && !text.contains("ownerReferences"));
        // Secrets and events are never kept.
        assert!(!kept_kind(Kind::Secrets) && !kept_kind(Kind::Events) && kept_kind(Kind::Pods));
    }
}
