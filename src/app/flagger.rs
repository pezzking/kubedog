//! Flagger's canaries: how far traffic has moved to the new version, which check of the analysis failed, and
//! where each is (analysing, promoted, rolled back).

use super::face::Side;
use super::ops::{ago, ns_of, summary, table, text, worst_first, Item};
use super::podxray::Go;
use super::work::name_of;
use super::*;

pub(super) const CANARIES: &str = "canaries.flagger.app";

fn promoted(o: &Value) -> Option<&Value> {
    o["status"]["conditions"].as_array()?.iter().find(|c| c["type"] == "Promoted")
}

/// Where a canary is: (tone, word, why).
pub(super) fn canary_state(o: &Value) -> (Tone, String, String) {
    let st = &o["status"];
    let failed = st["failedChecks"].as_i64().unwrap_or(0);
    let mut why = promoted(o).and_then(|c| c["message"].as_str()).map(|m| truncate(m.trim(), 300)).unwrap_or_default();
    if o["spec"]["skipAnalysis"] == true {
        why = if why.is_empty() { "the analysis is skipped".into() } else { format!("the analysis is skipped; {why}") };
    }
    let (t, w) = match st["phase"].as_str().unwrap_or("") {
        "" => (Tone::Muted, "Not started"),
        "Initializing" => (Tone::Info, "Starting"),
        "Initialized" => (Tone::Success, "Ready"),
        "Succeeded" => (Tone::Success, "Promoted"),
        "Progressing" if failed > 0 => (Tone::Warning, "Checks fail"),
        "Progressing" => (Tone::Info, "Analysing"),
        "Waiting" => (Tone::Info, "Waiting to start"),
        "WaitingPromotion" => (Tone::Info, "Waiting to promote"),
        "Promoting" => (Tone::Info, "Promoting"),
        "Finalising" => (Tone::Info, "Finishing"),
        "Failed" => (Tone::Danger, "Rolled back"),
        "Terminating" | "Terminated" => (Tone::Muted, "Removed"),
        p => return (Tone::Warning, p.to_string(), why),
    };
    (t, w.to_string(), why)
}

/// How much traffic has moved, in words.
pub(super) fn traffic(o: &Value) -> String {
    let (a, st) = (&o["spec"]["analysis"], &o["status"]);
    let phase = st["phase"].as_str().unwrap_or("");
    let iters = a["iterations"].as_i64().unwrap_or(0);
    let done = st["iterations"].as_i64().unwrap_or(0);
    let matched = a["match"].as_array().map(|m| !m.is_empty()).unwrap_or(false);
    let steps: Vec<i64> = a["stepWeights"].as_array().into_iter().flatten().filter_map(|v| v.as_i64()).collect();
    let max = a["maxWeight"].as_i64().or(steps.last().copied());
    let analysing = matches!(phase, "Progressing" | "WaitingPromotion");
    match phase {
        "Promoting" | "Finalising" => return "all of it is moving to the new version".into(),
        "Failed" => return "all of it is back on the stable version".into(),
        _ if !analysing => return "all of it on the stable version".into(),
        _ => {}
    }
    if iters > 0 && max.is_none() {
        let n = format!("run {done} of {iters}");
        return if matched { format!("A/B: requests that match go to the new version, {n}") } else if a["mirror"] == true { format!("a copy of the traffic goes to the new version, {n}") } else { format!("blue/green: none moves until it's promoted, {n}") };
    }
    let w = st["canaryWeight"].as_i64().unwrap_or(0);
    let step = a["stepWeight"].as_i64().map(|s| format!(" by {s}%")).or(if steps.is_empty() { None } else { Some(" in steps".into()) }).unwrap_or_default();
    match max {
        Some(m) => format!("{w}% on the new version, up to {m}%{step}"),
        None => format!("{w}% on the new version"),
    }
}

/// The checks of its analysis: its metrics and webhooks by name.
pub(super) fn checks(o: &Value) -> Vec<String> {
    let a = &o["spec"]["analysis"];
    a["metrics"].as_array().into_iter().flatten().chain(a["webhooks"].as_array().into_iter().flatten()).filter_map(|m| m["name"].as_str()).map(|s| s.to_string()).collect()
}

/// Which check failed, from what Flagger said (newest first): (check, what it said). The check is empty when
/// Flagger said it halted without naming one of them.
pub(super) fn failed_check(o: &Value, said: &[String]) -> Option<(String, String)> {
    let names = checks(o);
    let mut halt: Option<String> = None;
    for m in said {
        let low = m.to_lowercase();
        let bad = low.contains("halt") || low.contains("failed") || low.contains("rolling back") || low.contains("not receiving");
        if !bad {
            continue;
        }
        // The longest name first, so "request-duration-p99" wins over "request-duration".
        let mut by_len = names.clone();
        by_len.sort_by_key(|n| std::cmp::Reverse(n.len()));
        let builtin = |n: &str| match n {
            "request-success-rate" => low.contains("success rate"),
            "request-duration" => low.contains("request duration"),
            _ => false,
        };
        if let Some(n) = by_len.iter().find(|n| low.contains(&n.to_lowercase()) || builtin(n)) {
            return Some((n.clone(), truncate(m.trim(), 300)));
        }
        halt.get_or_insert(truncate(m.trim(), 300));
    }
    halt.map(|h| (String::new(), h))
}

impl KubedogApp {
    /// What Flagger said about a canary, newest first: its warnings from events, then its condition.
    fn canary_said(&self, ctx: &str, o: &Value) -> Vec<String> {
        let mut ev: Vec<(i64, String)> = self
            .refs(ctx, Kind::Events, ns_of(o))
            .unwrap_or_default()
            .into_iter()
            .filter(|e| e["involvedObject"]["kind"] == "Canary" && e["involvedObject"]["name"].as_str() == Some(name_of(o)) && e["type"] == "Warning")
            .map(|e| (pod::time_of(&e["lastTimestamp"]).or(pod::time_of(&e["eventTime"])).or(pod::time_of(&e["metadata"]["creationTimestamp"])).unwrap_or(0), text(&e["message"])))
            .collect();
        ev.sort_by(|a, b| b.0.cmp(&a.0));
        let mut out: Vec<String> = ev.into_iter().map(|e| e.1).take(20).collect();
        out.extend(promoted(o).and_then(|c| c["message"].as_str()).map(|s| s.to_string()));
        out
    }

    pub(super) fn flagger_page(&mut self, ui: &mut Ui) -> Option<Go> {
        let mut go = None;
        let now = kube::now_secs();
        let items: Vec<Item> = self
            .op_items(CANARIES)
            .into_iter()
            .map(|(c, o)| {
                let (mut t, w, why) = canary_state(o);
                let st = &o["status"];
                let failed = st["failedChecks"].as_i64().unwrap_or(0);
                let threshold = o["spec"]["analysis"]["threshold"].as_i64();
                let phase = st["phase"].as_str().unwrap_or("");
                let said = self.canary_said(c, o);
                let check = if failed > 0 || phase == "Failed" { failed_check(o, &said) } else { None };
                let events_note = if self.refs(c, Kind::Events, ns_of(o)).is_none() { "\n(its events weren't read: the check is named only when its status says it)" } else { "" };
                if t == Tone::Success && failed > 0 {
                    t = Tone::Warning;
                }
                let check_word = match &check {
                    Some((n, _)) if !n.is_empty() => n.clone(),
                    Some(_) => "not named".into(),
                    None => "-".into(),
                };
                let target = &o["spec"]["targetRef"];
                let tip = format!(
                    "{}\n{}\nTraffic: {}\nChecks: {}{}{}{}",
                    self.full_name(c, o),
                    w,
                    traffic(o),
                    { let v = checks(o); if v.is_empty() { "none named".into() } else { v.join(", ") } },
                    check.as_ref().map(|c| format!("\n\nFailed: {}", c.1)).unwrap_or_default(),
                    if why.is_empty() { String::new() } else { format!("\n\n{why}") },
                    events_note
                );
                Item::new(t, vec![
                    self.full_name(c, o),
                    w,
                    traffic(o),
                    check_word,
                    match (failed, threshold) { (0, _) => "none".into(), (f, Some(th)) => format!("{f} of {th}"), (f, None) => f.to_string() },
                    format!("{} {}", target["kind"].as_str().unwrap_or("Deployment"), text(&target["name"])),
                    ago(now, promoted(o).and_then(|c| pod::time_of(&c["lastTransitionTime"])).or(pod::time_of(&st["lastTransitionTime"]))),
                ])
                .tip(tip)
                .go(self.custom_go(c, CANARIES, o))
            })
            .collect();
        face::show(ui, &{ let mut f = summary(&items, "canary"); f.sub = if items.len() == 1 { "1 canary".into() } else { format!("{} canaries", items.len()) }; f }, Side::None);
        ui.add_space(10.0);
        for c in self.active.clone() {
            if self.ctx_shown(&c) {
                self.scope_note(ui, &c, false);
            }
        }
        self.bad_switch(ui);
        let mut items = self.op_filter(items);
        worst_first(&mut items);
        let none = self.op_missing(CANARIES).unwrap_or("None.".into());
        go = table(ui, &format!("Canaries ({})", items.len()), "the new version gets more traffic while its checks pass; failed checks up to the threshold roll it back", &[("Canary", 0.15), ("State", 0.12), ("Traffic", 0.31), ("Failed check", 0.14), ("Failed", 0.06), ("Target", 0.13), ("Since", 0.09)], &items, 200, &none).or(go);
        for k in ["metrictemplates.flagger.app", "alertproviders.flagger.app"] {
            go = self.kind_table(ui, k).or(go);
        }
        go
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn canary(phase: &str, weight: i64, failed: i64) -> Value {
        json!({"metadata": {"namespace": "shop", "name": "web"}, "spec": {"targetRef": {"kind": "Deployment", "name": "web"}, "analysis": {"maxWeight": 50, "stepWeight": 10, "threshold": 5,
            "metrics": [{"name": "request-success-rate"}, {"name": "request-duration"}, {"name": "error-budget"}], "webhooks": [{"name": "acceptance-test"}]}},
            "status": {"phase": phase, "canaryWeight": weight, "failedChecks": failed, "conditions": [{"type": "Promoted", "message": "Canary analysis completed successfully, promotion finished."}]}})
    }

    #[test]
    fn states() {
        assert_eq!(canary_state(&canary("Succeeded", 0, 0)).1, "Promoted");
        assert_eq!(canary_state(&canary("Progressing", 20, 0)).0, Tone::Info);
        assert_eq!(canary_state(&canary("Progressing", 20, 2)), (Tone::Warning, "Checks fail".into(), "Canary analysis completed successfully, promotion finished.".into()));
        assert_eq!(canary_state(&canary("Failed", 0, 5)).0, Tone::Danger);
        assert_eq!(canary_state(&canary("", 0, 0)).1, "Not started");
        assert_eq!(canary_state(&canary("Something", 0, 0)).0, Tone::Warning);
    }

    #[test]
    fn how_much_moved() {
        assert_eq!(traffic(&canary("Progressing", 30, 0)), "30% on the new version, up to 50% by 10%");
        assert_eq!(traffic(&canary("Succeeded", 0, 0)), "all of it on the stable version");
        assert_eq!(traffic(&canary("Failed", 0, 5)), "all of it is back on the stable version");
        assert_eq!(traffic(&canary("Promoting", 50, 0)), "all of it is moving to the new version");
        let mut ab = canary("Progressing", 0, 0);
        ab["spec"]["analysis"] = json!({"iterations": 10, "match": [{"headers": {"x-canary": {"exact": "insider"}}}]});
        ab["status"]["iterations"] = json!(3);
        assert_eq!(traffic(&ab), "A/B: requests that match go to the new version, run 3 of 10");
        ab["spec"]["analysis"] = json!({"iterations": 10});
        assert_eq!(traffic(&ab), "blue/green: none moves until it's promoted, run 3 of 10");
        let mut steps = canary("Progressing", 5, 0);
        steps["spec"]["analysis"] = json!({"stepWeights": [1, 5, 10, 20]});
        assert_eq!(traffic(&steps), "5% on the new version, up to 20% in steps");
    }

    #[test]
    fn which_check_failed() {
        let c = canary("Progressing", 20, 2);
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(failed_check(&c, &s(&["Advance web.shop canary weight 20", "Halt web.shop advancement request duration 1.2s > 500ms"])).map(|x| x.0), Some("request-duration".into()));
        assert_eq!(failed_check(&c, &s(&["Halt web.shop advancement success rate 54.08% < 99%"])).map(|x| x.0), Some("request-success-rate".into()));
        assert_eq!(failed_check(&c, &s(&["Halt advancement error-budget 3 > 1"])).map(|x| x.0), Some("error-budget".into()));
        assert_eq!(failed_check(&c, &s(&["Pre-rollout check acceptance-test failed Post \"http://192.0.2.10/\": timeout"])).map(|x| x.0), Some("acceptance-test".into()));
        // Halted, but no check named: said, without a name.
        assert_eq!(failed_check(&c, &s(&["Halt advancement no values found for metric probably web.shop is not receiving traffic"])), Some((String::new(), "Halt advancement no values found for metric probably web.shop is not receiving traffic".into())));
        assert_eq!(failed_check(&c, &s(&["Advance web.shop canary weight 20"])), None);
    }
}
