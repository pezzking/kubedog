//! Security > Access: who may do what in the clusters shown, read from roles and bindings: "who can read secrets?",
//! "who can run commands in pods?", and the other way round, what one account, user or group may do. This was the
//! Access tab of Readiness; its code is the same. Everything is read; nothing is changed from here.

use super::face::{many, Face, Side};
use super::incident::chip_button;
use super::ops::{ns_of, table, text, worst_first, Item};
use super::pg::panel;
use super::podxray::Go;
use super::work::{name_of, said};
use super::*;

/// What can be asked: (label, verb, group, resource).
const ASKS: &[(&str, &str, &str, &str)] = &[
    ("read secrets", "get", "", "secrets"),
    ("run commands in pods", "create", "", "pods/exec"),
    ("make pods", "create", "", "pods"),
    ("delete deployments", "delete", "apps", "deployments"),
    ("change config maps", "update", "", "configmaps"),
    ("give out roles", "create", "rbac.authorization.k8s.io", "rolebindings"),
    ("raise roles", "escalate", "rbac.authorization.k8s.io", "clusterroles"),
    ("act as others", "impersonate", "", "users"),
    ("drain nodes", "create", "", "pods/eviction"),
    ("do anything", "*", "*", "*"),
];

/// Does a role's rule let this? Some(names) when only for certain objects.
pub(super) fn lets(r: &Value, verb: &str, group: &str, res: &str) -> Option<Vec<String>> {
    let has = |k: &str, x: &str| r[k].as_array().into_iter().flatten().any(|v| v.as_str() == Some(x) || v.as_str() == Some("*"));
    let resource = has("resources", res) || res.split_once('/').map(|(_, s)| r["resources"].as_array().into_iter().flatten().any(|v| v.as_str() == Some(&format!("*/{s}")))).unwrap_or(false);
    if !(has("verbs", verb) && has("apiGroups", group) && resource) {
        return None;
    }
    Some(r["resourceNames"].as_array().into_iter().flatten().map(text).collect())
}

/// Who a binding names: "ServiceAccount ns/name", "Group x"...
fn subjects(b: &Value) -> Vec<String> {
    b["subjects"].as_array().into_iter().flatten().map(|s| match s["kind"].as_str() { Some("ServiceAccount") => format!("service account {}/{}", s["namespace"].as_str().unwrap_or(ns_of(b)), text(&s["name"])), Some(k) => format!("{} {}", k.to_lowercase(), text(&s["name"])), None => text(&s["name"]) }).collect()
}

/// Accounts of the cluster itself say little.
fn own(s: &str) -> bool {
    s.contains(" system:") || s.contains(" kube-system/") || s.contains(" openshift-") || s.contains(" kube-")
}

/// The kinds Access reads.
pub(super) const KINDS: [Kind; 4] = [Kind::Roles, Kind::ClusterRoles, Kind::RoleBindings, Kind::ClusterRoleBindings];

impl KubedogApp {
    pub(super) fn access_kinds(&self) -> Vec<Kind> {
        if self.power_off("security") { vec![] } else { KINDS.to_vec() }
    }

    /// (who, how, where, only these objects, strength)
    fn who_can(&self, c: &str, verb: &str, group: &str, res: &str) -> Vec<(String, String, String, Vec<String>, Selected)> {
        let mut out = vec![];
        for (kind, ns_scope) in [(Kind::ClusterRoleBindings, false), (Kind::RoleBindings, true)] {
            for b in self.refs(c, kind, "").unwrap_or_default() {
                let ns = ns_of(b).to_string();
                if ns_scope && !self.ns_ok(&ns) {
                    continue;
                }
                let rr = &b["roleRef"];
                let role = if rr["kind"] == "Role" { self.refs(c, Kind::Roles, &ns) } else { self.refs(c, Kind::ClusterRoles, "") }.unwrap_or_default().into_iter().find(|r| r["metadata"]["name"] == rr["name"]);
                let Some(role) = role else { continue };
                let Some(names) = role["rules"].as_array().into_iter().flatten().find_map(|r| lets(r, verb, group, res)) else { continue };
                for s in subjects(b) {
                    out.push((s, format!("{} via {}", text(&rr["name"]), name_of(b)), if ns_scope { format!("in {ns}") } else { "everywhere".into() }, names.clone(), Selected { ctx: c.to_string(), kind, ns: ns.clone(), name: name_of(b).into() }));
                }
            }
        }
        out
    }

    pub(super) fn access_view(&mut self, ui: &mut Ui) {
        if self.power_off("security") {
            self.header(ui, false, None, false);
            said(ui, "Security is switched off in Settings > Superpowers.", TEXT_SUBTLE());
            return;
        }
        self.header(ui, true, Some("Security".into()), true);
        self.security_strip(ui);
        ui.add_space(8.0);
        let mut go: Option<Go> = None;
        self.page_scroll().id_salt("access").show(ui, |ui| {
            go = self.access(ui);
            ui.add_space(20.0);
        });
        if let Some(g) = go {
            self.go_to(g);
        }
    }

    fn access(&mut self, ui: &mut Ui) -> Option<Go> {
        let mut go = None;
        card(ui, |ui| {
            panel(ui, "Who can…", "");
            ui.horizontal_wrapped(|ui| {
                for (i, a) in ASKS.iter().enumerate() {
                    if chip_button(ui, a.0, self.security.ask == i) {
                        self.security.ask = i;
                    }
                }
            });
        });
        ui.add_space(10.0);
        let (label, verb, group, res) = ASKS[self.security.ask.min(ASKS.len() - 1)];
        let gone = self.not_read(&KINDS);
        let mut items: Vec<Item> = vec![];
        for c in self.active.clone().iter().filter(|c| self.ctx_shown(c)) {
            for (who, how, where_, names, sel) in self.who_can(c, verb, group, res) {
                let mine = own(&who);
                let t = if mine { Tone::Muted } else if where_ == "everywhere" && names.is_empty() { Tone::Danger } else if names.is_empty() { Tone::Warning } else { Tone::Info };
                items.push(Item::new(t, vec![who, where_, how, if names.is_empty() { "all of them".into() } else { some_names(&names) }]).go(Some(Go::Object(sel))));
            }
        }
        items.sort_by(|a, b| a.cells.cmp(&b.cells));
        items.dedup_by(|a, b| a.cells == b.cells);
        let people = items.iter().filter(|i| i.tone != Tone::Muted).count();
        face::show(ui, &Face { tone: if gone.is_empty() { Tone::Info } else { Tone::Muted }, head: format!("{} can {label}", many(people as i64, "account or group").replace("account or groups", "accounts or groups")), sub: format!("besides {} of the cluster itself", items.len() - people), notes: if gone.is_empty() { vec![] } else { vec![format!("Not all of it can be read: {}.", gone.join("; "))] }, pills: vec![], facts: vec![] }, Side::None);
        ui.add_space(10.0);
        let mut l = self.op_filter(items);
        worst_first(&mut l);
        go = table(ui, &format!("Who can {label} ({})", l.len()), "through roles and bindings; groups are named as they are", &[("Who", 0.36), ("Where", 0.16), ("How", 0.34), ("Which", 0.14)], &l, 200, "No one.").or(go);
        // The other way round.
        card(ui, |ui| {
            panel(ui, "What can this one do?", "part of an account's, user's or group's name");
            filter_box(ui, &mut self.security.who, "name", u(320.0));
        });
        let q = self.security.who.trim().to_lowercase();
        if q.len() >= 2 {
            ui.add_space(8.0);
            let mut rules: Vec<Item> = vec![];
            for c in self.active.clone().iter().filter(|c| self.ctx_shown(c)) {
                for (kind, scoped) in [(Kind::ClusterRoleBindings, false), (Kind::RoleBindings, true)] {
                    for b in self.refs(c, kind, "").unwrap_or_default() {
                        for s in subjects(b).into_iter().filter(|s| s.to_lowercase().contains(&q)) {
                            let rr = &b["roleRef"];
                            let role = if rr["kind"] == "Role" { self.refs(c, Kind::Roles, ns_of(b)) } else { self.refs(c, Kind::ClusterRoles, "") }.unwrap_or_default().into_iter().find(|r| r["metadata"]["name"] == rr["name"]);
                            for r in role.map(|r| r["rules"].as_array().cloned().unwrap_or_default()).unwrap_or_default() {
                                let (verbs, what, t) = objects::rule_words(&r);
                                rules.push(Item::new(if t == Tone::Normal { Tone::Muted } else { t }, vec![s.clone(), verbs, what, if scoped { format!("in {}", ns_of(b)) } else { "everywhere".into() }, text(&rr["name"])]).go(Some(Go::Object(Selected { ctx: c.clone(), kind, ns: ns_of(b).into(), name: name_of(b).into() }))));
                            }
                        }
                    }
                }
            }
            worst_first(&mut rules);
            go = table(ui, &format!("May do ({})", rules.len()), "risky rules first", &[("Who", 0.24), ("Verbs", 0.2), ("On", 0.28), ("Where", 0.12), ("Role", 0.16)], &rules, 200, "No binding names it.").or(go);
        }
        go
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rights() {
        let r = |v: Value| lets(&v, "get", "", "secrets");
        assert_eq!(r(json!({"verbs": ["get"], "apiGroups": [""], "resources": ["secrets"]})), Some(vec![]));
        assert_eq!(r(json!({"verbs": ["*"], "apiGroups": ["*"], "resources": ["*"]})), Some(vec![]));
        assert_eq!(r(json!({"verbs": ["get"], "apiGroups": [""], "resources": ["secrets"], "resourceNames": ["one"]})), Some(vec!["one".into()]));
        assert_eq!(r(json!({"verbs": ["list"], "apiGroups": [""], "resources": ["secrets"]})), None);
        assert_eq!(r(json!({"verbs": ["get"], "apiGroups": ["apps"], "resources": ["*"]})), None);
        assert_eq!(subjects(&json!({"metadata": {"namespace": "n"}, "subjects": [{"kind": "ServiceAccount", "name": "a"}, {"kind": "Group", "name": "g"}]})), vec!["service account n/a", "group g"]);
        assert!(own("group system:masters") && !own("user ann"));
    }
}
