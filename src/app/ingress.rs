//! Ingresses: what answers behind each one (from the lists of services and endpoints), a check of its
//! addresses from this computer (only on a click, with the Network Lab's test), and the rules grouped by host.

use super::dash::line;
use super::face::many;
use super::nettest::{self, Done, Target};
use super::ops::ns_of;
use super::pg::{label_at, pill};
use super::work::{name_of, said};
use super::*;

/// How long a check is waited for before its cell offers it again.
const WAIT: i64 = 40;

/// One way through an ingress: a host and path, and the service behind it.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Rule {
    /// Empty for a rule (or the default backend) that's for every host.
    pub host: String,
    pub path: String,
    pub service: String,
    pub port: String,
    pub tls: bool,
}

pub(super) fn rules(o: &Value) -> Vec<Rule> {
    let mut out = vec![];
    let mut add = |host: &str, path: &str, b: &Value| {
        if let Some(s) = b["service"]["name"].as_str() {
            let p = &b["service"]["port"];
            let port = p["number"].as_i64().map(|n| n.to_string()).or(p["name"].as_str().map(String::from)).unwrap_or_default();
            out.push(Rule { host: host.to_string(), path: if path.is_empty() { "/".into() } else { path.to_string() }, service: s.to_string(), port, tls: resources::ingress_tls(o, host) });
        }
    };
    add("", "/", &o["spec"]["defaultBackend"]);
    for r in o["spec"]["rules"].as_array().into_iter().flatten() {
        for p in r["http"]["paths"].as_array().into_iter().flatten() {
            add(r["host"].as_str().unwrap_or(""), p["path"].as_str().unwrap_or("/"), &p["backend"]);
        }
    }
    out
}

/// A service behind an ingress: whether it exists and how many of its pods are ready, as far as that's known.
/// The last says it's an ExternalName service: a name elsewhere, with no pods of its own.
pub(super) type Backend = (String, Option<bool>, Option<(usize, usize)>, bool);

/// One service's state in words. Not known is said, never shown as fine.
pub(super) fn backend_words(b: &Backend) -> (Tone, String) {
    if b.3 {
        return (Tone::Normal, "an external name, no pods of its own".into());
    }
    match (b.1, b.2) {
        (Some(false), _) => (Tone::Danger, format!("service {} not found", b.0)),
        (_, Some((0, 0))) => (Tone::Warning, "no pods".into()),
        (_, Some((0, n))) => (Tone::Danger, format!("0 of {} ready", many(n as i64, "pod"))),
        (_, Some((r, n))) => (if r < n { Tone::Warning } else { Tone::Success }, format!("{r} of {} ready", many(n as i64, "pod"))),
        _ => (Tone::Muted, "not known".into()),
    }
}

fn rank(t: Tone) -> u8 {
    match t {
        Tone::Danger => 3,
        Tone::Warning => 2,
        Tone::Success | Tone::Normal => 0,
        _ => 1,
    }
}

/// All services of an ingress in one line: the worst is named.
pub(super) fn backends_words(l: &[Backend]) -> (Tone, String) {
    let mut l: Vec<&Backend> = l.iter().collect();
    l.sort_by(|a, b| a.0.cmp(&b.0));
    l.dedup_by(|a, b| a.0 == b.0);
    match l.as_slice() {
        [] => (Tone::Muted, "-".into()),
        [one] => backend_words(one),
        many_ => {
            let worst = many_.iter().max_by_key(|b| rank(backend_words(b).0)).unwrap();
            let (t, w) = backend_words(worst);
            if rank(t) == 0 {
                let (r, n) = many_.iter().filter_map(|b| b.2).fold((0, 0), |a, x| (a.0 + x.0, a.1 + x.1));
                return (Tone::Success, format!("{r} of {n} pods ready, {} services", many_.len()));
            }
            let others = many_.iter().filter(|b| rank(backend_words(b).0) > 0).count().saturating_sub(1);
            let named = if w.starts_with("service ") { w } else { format!("{}: {w}", worst.0) };
            (t, if others > 0 { format!("{named} (and {others} more)") } else { named })
        }
    }
}

/// What to ask of an ingress: each host that can be opened, once, at its first path that can be asked as it stands.
pub(super) fn targets(o: &Value) -> Vec<Target> {
    let all = rules(o);
    let expect: Vec<String> = o["status"]["loadBalancer"]["ingress"].as_array().into_iter().flatten().filter_map(|a| a["ip"].as_str().map(String::from)).collect();
    resources::ingress_links(o)
        .into_iter()
        .filter_map(|l| {
            let t = nettest::read_target(&l.url?).ok()?;
            let path = all.iter().find(|r| r.host == l.host).map(|r| nettest::good_path(&r.path)).unwrap_or_else(|| "/".into());
            Some(Target { path, of: format!("Ingress {}/{}", ns_of(o), name_of(o)), expect: expect.clone(), ..t })
        })
        .collect()
}

/// One test in a few words: the answer and how long it took, and how long the shown certificate still holds.
pub(super) fn answer_words(d: &Done, now: i64) -> (Tone, String) {
    let Some(h) = d.head() else { return (Tone::Muted, "not known".into()) };
    let mut tone = d.tone();
    if tone != Tone::Success {
        return (tone, format!("{}: {}", h.what, h.said));
    }
    let mut w = format!("{} in {} ms", h.said, d.ms());
    if let Some(end) = d.chain.first().and_then(|c| c.not_after) {
        let days = (end - now) / 86_400;
        w.push_str(&format!(" · certificate: {} left", many(days.max(0), "day")));
        if days < 14 {
            tone = Tone::Warning;
        }
    }
    (tone, w)
}

/// Several tests in one line: the worst is named with its host.
pub(super) fn answers_words(l: &[&Done], now: i64) -> (Tone, String) {
    match l {
        [] => (Tone::Muted, "not known".into()),
        [one] => answer_words(one, now),
        _ => {
            let worst = l.iter().max_by_key(|d| rank(answer_words(d, now).0)).unwrap();
            let (t, w) = answer_words(worst, now);
            if t == Tone::Success { (t, format!("all {} answer", l.len())) } else { (t, format!("{}: {w}", worst.target.host)) }
        }
    }
}

/// The hosts as they were worked out last, and from what (the lists' versions, the filter, the namespaces).
pub(super) type Kept = Option<(String, std::rc::Rc<Vec<Host>>)>;

/// A host with everything that leads to it, over all ingresses of a cluster.
pub(super) struct Host {
    ctx: String,
    host: String,
    tls: bool,
    /// Address and class of the first ingress that has it.
    at: String,
    ways: Vec<Way>,
    targets: Vec<Target>,
}

pub(super) struct Way {
    ns: String,
    ingress: String,
    rule: Rule,
    state: (Tone, String),
    /// Other ingresses with the same host and path.
    twins: Vec<String>,
}

/// Other ingresses that claim the same host and path: (namespace, ingress, path) per way, in order.
pub(super) fn twins(ways: &[(String, String, String)]) -> Vec<Vec<String>> {
    ways.iter()
        .map(|(ns, ing, path)| {
            let mut v: Vec<String> = ways.iter().filter(|(n2, i2, p2)| p2 == path && (n2, i2) != (ns, ing)).map(|(n2, i2, _)| format!("{n2}/{i2}")).collect();
            v.sort();
            v.dedup();
            v
        })
        .collect()
}

pub(super) enum Answer {
    /// Not asked yet.
    None,
    Busy,
    Said(Tone, String, String),
}

impl KubedogApp {
    pub(super) fn ingress_of(&self, ctx: &str, ns: &str, name: &str) -> Option<&Value> {
        self.lists.get(&Self::list_key(ctx, Kind::Ingresses))?.named(ns, name)
    }

    fn ingress_backend(&self, ctx: &str, ns: &str, service: &str) -> Backend {
        let svc = self.readable_list(ctx, Kind::Services).map(|l| l.named(ns, service));
        if svc.flatten().is_some_and(|s| s["spec"]["type"] == "ExternalName") {
            return (service.to_string(), Some(true), None, true);
        }
        (service.to_string(), svc.map(|s| s.is_some()), self.service_ready(ctx, ns, service), false)
    }

    /// Why what's behind an ingress isn't known: still being read, refused, or failed. Never shown as fine.
    pub(super) fn ingress_unknown(&self, ctx: &str) -> String {
        self.missing(ctx, Kind::Services).or_else(|| self.missing(ctx, Kind::EndpointSlices)).unwrap_or_else(|| "not known".into())
    }

    /// "not known" with its reason in its place.
    fn ingress_why(&self, ctx: &str, state: (Tone, String)) -> (Tone, String) {
        if state.0 == Tone::Muted && state.1.contains("not known") { (state.0, state.1.replace("not known", &self.ingress_unknown(ctx))) } else { state }
    }

    /// What answers behind an ingress, in one line.
    pub(super) fn ingress_backends(&self, ctx: &str, o: &Value) -> (Tone, String) {
        let mut seen: Vec<Backend> = vec![];
        for r in rules(o) {
            if !seen.iter().any(|b| b.0 == r.service) {
                seen.push(self.ingress_backend(ctx, ns_of(o), &r.service));
            }
        }
        self.ingress_why(ctx, backends_words(&seen))
    }

    /// Asks the addresses from this computer. Only from a click.
    pub(super) fn ingress_check(&mut self, l: Vec<Target>) {
        if self.screenshot.is_some() || self.demo {
            return;
        }
        let now = kube::now_secs();
        for t in &l {
            self.ingress_asked.insert(t.label(), now);
        }
        self.net_test(l);
    }

    pub(super) fn ingress_answer(&self, l: &[Target]) -> Answer {
        let now = kube::now_secs();
        let mut done: Vec<&Done> = vec![];
        let mut busy = false;
        for t in l {
            let asked = self.ingress_asked.get(&t.label()).copied();
            let d = self.netlab.done.iter().find(|d| d.target.label() == t.label() && d.target.mode == t.mode);
            match (asked, d) {
                (Some(a), Some(d)) if d.at >= a => done.push(d),
                (Some(a), _) if now - a < WAIT => busy = true,
                (_, Some(d)) => done.push(d),
                _ => {}
            }
        }
        if busy {
            return Answer::Busy;
        }
        if done.is_empty() {
            return Answer::None;
        }
        let (t, w) = answers_words(&done, now);
        let tip = done.iter().map(|d| format!("{}\n{}", d.target.label(), d.steps.iter().map(|s| format!("  {}: {}", s.what, s.said)).collect::<Vec<_>>().join("\n"))).collect::<Vec<_>>().join("\n\n");
        Answer::Said(t, w, tip)
    }

    /// The Answer cell and the same on the By host page: "Check" until it's asked, then what came back. Returns what to ask.
    pub(super) fn ingress_answer_cell(&self, ui: &mut Ui, l: &[Target]) -> Option<Vec<Target>> {
        if l.is_empty() {
            ui.add(egui::Label::new(RichText::new("-").color(TEXT_SUBTLE()).size(z(14.0))).selectable(false)).on_hover_text("No address that can be asked as it stands.");
            return None;
        }
        let link = |ui: &mut Ui, text: &str, col: Color32, tip: String| {
            let r = ui.add(egui::Label::new(RichText::new(text).color(col).size(z(14.0))).truncate().selectable(false).sense(Sense::click())).on_hover_cursor(egui::CursorIcon::PointingHand);
            r.on_hover_text(tip).clicked()
        };
        let what = if l.len() == 1 { l[0].label() } else { format!("its {} addresses", l.len()) };
        let how = "It goes out from this computer, with its DNS and VPN. Certificates are checked; the page itself isn't read.";
        match self.ingress_answer(l) {
            Answer::Busy => {
                ui.add(egui::Label::new(RichText::new("asking…").color(TEXT_MUTED()).size(z(14.0))).selectable(false));
                None
            }
            Answer::None => link(ui, "Check", PRIMARY_TEXT(), format!("Ask {what} now.\n{how}")).then(|| l.to_vec()),
            Answer::Said(t, w, tip) => link(ui, &w, tone_color(t), format!("{tip}\n\nClick to ask again. All steps are in Network Lab.")).then(|| l.to_vec()),
        }
    }

    /// List or By host, above the Ingresses.
    pub(super) fn ingress_switch(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            for (word, on) in [("List", false), ("By host", true)] {
                if button(ui, word, self.prefs.ingress_by_host == on, false) && self.prefs.ingress_by_host != on {
                    self.prefs.ingress_by_host = on;
                    self.save();
                }
            }
            ui.label(RichText::new(if self.prefs.ingress_by_host { "every address once, with all that leads to it" } else { "" }).size(z(12.0)).color(TEXT_PLACEHOLDER()));
        });
        ui.add_space(6.0);
    }

    /// The hosts, worked out again only when a list, the filter or the namespaces changed.
    fn ingress_hosts_kept(&mut self) -> std::rc::Rc<Vec<Host>> {
        let gens: Vec<u64> = self.active.iter().flat_map(|c| [Kind::Ingresses, Kind::Services, Kind::EndpointSlices, Kind::Pods].map(|k| self.lists.get(&Self::list_key(c, k)).map(|l| l.gen + l.fetched.is_some() as u64 * 7 + l.error.is_some() as u64 * 13).unwrap_or(0))).collect();
        let key = format!("{}|{:?}|{:?}|{:?}|{:?}|{gens:?}", self.search, self.ns_filter, self.ns_multi, self.ns_ctx, self.active);
        match &self.ingress_kept {
            Some((k, v)) if *k == key => v.clone(),
            _ => {
                let v = std::rc::Rc::new(self.ingress_hosts());
                self.ingress_kept = Some((key, v.clone()));
                v
            }
        }
    }

    fn ingress_hosts(&self) -> Vec<Host> {
        let q = self.search_words();
        let mut out: Vec<Host> = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            let Some(list) = self.lists.get(&Self::list_key(c, Kind::Ingresses)) else { continue };
            let mut hosts = HashMap::new();
            // Each service once: many rules lead to the same one.
            let mut states: HashMap<(String, String), (Tone, String)> = HashMap::new();
            for o in list.items.iter().filter(|o| self.ns_ok(ns_of(o))) {
                let addr = o["status"]["loadBalancer"]["ingress"].as_array().into_iter().flatten().filter_map(|a| a["ip"].as_str().or(a["hostname"].as_str())).collect::<Vec<_>>().join(", ");
                let class = o["spec"]["ingressClassName"].as_str().unwrap_or("");
                let at = [addr.as_str(), class].iter().filter(|x| !x.is_empty()).copied().collect::<Vec<_>>().join(" · ");
                for r in rules(o) {
                    let i = *hosts.entry(r.host.clone()).or_insert_with(|| {
                        let i = out.len();
                        out.push(Host { ctx: c.clone(), host: r.host.clone(), tls: r.tls, at: at.clone(), ways: vec![], targets: vec![] });
                        i
                    });
                    let state = states.entry((ns_of(o).to_string(), r.service.clone())).or_insert_with(|| self.ingress_why(c, backend_words(&self.ingress_backend(c, ns_of(o), &r.service)))).clone();
                    out[i].tls |= r.tls;
                    out[i].ways.push(Way { ns: ns_of(o).to_string(), ingress: name_of(o).to_string(), rule: r, state, twins: vec![] });
                }
            }
        }
        for h in &mut out {
            // A rule for every host isn't one address: nothing clashes there.
            if !h.host.is_empty() {
                let keys: Vec<(String, String, String)> = h.ways.iter().map(|w| (w.ns.clone(), w.ingress.clone(), w.rule.path.clone())).collect();
                for (w, t) in h.ways.iter_mut().zip(twins(&keys)) {
                    w.twins = t;
                }
            }
            // What's asked is what the heading says: the same http or https, at the first path that can be asked.
            if resources::plain_host(&h.host) {
                if let (Ok(t), Some(w)) = (nettest::read_target(&format!("{}://{}", if h.tls { "https" } else { "http" }, h.host)), h.ways.first()) {
                    h.targets = vec![Target { path: nettest::good_path(&w.rule.path), of: format!("Ingress {}/{}", w.ns, w.ingress), ..t }];
                }
            }
            h.ways.sort_by(|a, b| (&a.rule.path, &a.ns, &a.ingress).cmp(&(&b.rule.path, &b.ns, &b.ingress)));
        }
        out.retain(|h| q.is_empty() || h.host.to_lowercase().contains(&q) || h.ways.iter().any(|w| w.ingress.to_lowercase().contains(&q) || w.rule.service.to_lowercase().contains(&q) || w.ns.to_lowercase().contains(&q)));
        // What needs a look comes first, then by name; the rule for every host last.
        out.sort_by_key(|h| (std::cmp::Reverse(h.ways.iter().map(|w| rank(w.state.0).max(if w.twins.is_empty() { 0 } else { 2 })).max().unwrap_or(0)), h.host.is_empty(), h.host.clone(), h.ctx.clone()));
        out
    }

    /// Every host once: its address, what leads to it and what answers there.
    pub(super) fn ingress_hosts_page(&mut self, ui: &mut Ui) {
        let hosts = self.ingress_hosts_kept();
        let many_ctx = self.active.len() > 1;
        let mut open: Option<Selected> = None;
        let mut ask: Vec<Target> = vec![];
        let twice = hosts.iter().filter(|h| h.ways.iter().any(|w| !w.twins.is_empty())).count();
        // Not read yet, or refused, is said: never "none".
        let none = self.active.iter().filter(|c| self.ctx_shown(c)).find_map(|c| self.missing(c, Kind::Ingresses)).unwrap_or_else(|| "No hosts, in the namespaces that are shown.".into());
        self.page_scroll().show(ui, |ui| {
            if hosts.is_empty() {
                said(ui, &none, TEXT_SUBTLE());
                return;
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(many(hosts.len() as i64, "host")).size(z(14.5)).strong().color(TEXT_DEFAULT()));
                if twice > 0 {
                    pill(ui, &format!("{twice} claimed twice"), WARNING());
                }
                let all: Vec<Target> = hosts.iter().flat_map(|h| h.targets.iter().cloned()).take(nettest::MOST).collect();
                if !all.is_empty() && button(ui, &if all.len() == 1 { "Check it".to_string() } else { format!("Check all {}", all.len()) }, false, false) {
                    ask.extend(all);
                }
            });
            if twice > 0 {
                said(ui, "The same host and path in two ingresses: which one answers depends on the controller.", TEXT_MUTED());
            }
            ui.add_space(8.0);
            for h in hosts.iter() {
                card(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
                        let scheme = if h.tls { "https" } else { "http" };
                        if h.host.is_empty() {
                            ui.label(RichText::new("any host").size(z(14.5)).strong().color(TEXT_DEFAULT())).on_hover_text("Rules without a host, and default backends: for every name that reaches the controller.");
                        } else {
                            // One that can be opened is a link; a wildcard is text. Either has the copy icon.
                            let url = format!("{scheme}://{}", h.host);
                            let plain = resources::plain_host(&h.host);
                            link::show(ui, &link::Addr::new(&url, &url).open(plain.then_some(url.as_str())).why(if plain { "" } else { "A wildcard: there is no one address to open." }), link::Style::new(14.5));
                        }
                        let at = if many_ctx { [ctx_label(&h.ctx), h.at.clone()].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(" · ") } else { h.at.clone() };
                        ui.label(RichText::new(at).size(z(12.5)).color(TEXT_SUBTLE()));
                        if !h.tls && !h.host.is_empty() {
                            pill(ui, "no certificate", WARNING());
                        }
                        if !h.targets.is_empty() {
                            ui.add_space(u(8.0));
                            if let Some(l) = self.ingress_answer_cell(ui, &h.targets) {
                                ask.extend(l);
                            }
                        }
                    });
                    ui.add_space(2.0);
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for w in &h.ways {
                        let (r, resp) = line(ui, u(27.0), true);
                        let (x, wd, y) = (r.left() + u(14.0), r.width() - u(14.0), r.center().y);
                        label_at(ui, ui.painter(), egui::pos2(r.left(), y), "└", 12.5, TEXT_PLACEHOLDER(), u(12.0));
                        // The address of the rule, when it can be written as one (not a pattern, not a rule for every host).
                        let whole = format!("{}://{}{}", if h.tls { "https" } else { "http" }, h.host, w.rule.path);
                        let mut copied = false;
                        if resources::plain_host(&h.host) && podxray::plain_path(&w.rule.path) {
                            copied = link::text_icon_at(ui, resp.id.with("copy"), x, y, &w.rule.path, 13.0, TEXT_DEFAULT(), wd * 0.2, &whole, &whole);
                        } else {
                            label_at(ui, ui.painter(), egui::pos2(x, y), &w.rule.path, 13.0, TEXT_DEFAULT(), wd * 0.2);
                        }
                        label_at(ui, ui.painter(), egui::pos2(x + wd * 0.22, y), &format!("→ service {}{}", w.rule.service, if w.rule.port.is_empty() { String::new() } else { format!(" :{}", w.rule.port) }), 13.0, TEXT_MUTED(), wd * 0.26);
                        label_at(ui, ui.painter(), egui::pos2(x + wd * 0.5, y), &w.state.1, 13.0, if w.state.0 == Tone::Muted { TEXT_SUBTLE() } else { tone_color(w.state.0) }, wd * 0.2);
                        let (from, col) = if w.twins.is_empty() { (format!("ingress {}/{}", w.ns, w.ingress), TEXT_SUBTLE()) } else { (format!("ingress {}/{}: same host and path as {}", w.ns, w.ingress, w.twins.join(", ")), WARNING()) };
                        label_at(ui, ui.painter(), egui::pos2(x + wd * 0.72, y), &from, 12.5, col, wd * 0.28);
                        if resp.on_hover_text(format!("{}{}\n→ service {}: {}\n{from}\nClick for the ingress", h.host, w.rule.path, w.rule.service, w.state.1)).clicked() && !copied {
                            open = Some(Selected { ctx: h.ctx.clone(), kind: Kind::Ingresses, ns: w.ns.clone(), name: w.ingress.clone() });
                        }
                    }
                });
                ui.add_space(6.0);
            }
        });
        if open.is_some() {
            self.pending_open = open;
        }
        if !ask.is_empty() {
            self.ingress_check(ask);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ing() -> Value {
        json!({"metadata": {"name": "shop", "namespace": "shop"}, "spec": {
            "defaultBackend": {"service": {"name": "fallback", "port": {"name": "http"}}},
            "tls": [{"hosts": ["shop.example.com"], "secretName": "shop-tls"}],
            "rules": [
                {"host": "shop.example.com", "http": {"paths": [{"path": "/api(/|$)(.*)", "backend": {"service": {"name": "api", "port": {"number": 8080}}}}, {"path": "/", "backend": {"service": {"name": "web", "port": {"number": 80}}}}]}},
                {"host": "docs.example.com", "http": {"paths": [{"path": "/guide", "backend": {"service": {"name": "docs", "port": {"number": 80}}}}, {"backend": {"resource": {"kind": "Bucket"}}}]}},
                {"host": "*.tenants.example.com", "http": {"paths": [{"path": "/", "backend": {"service": {"name": "tenant", "port": {"number": 80}}}}]}},
            ]}, "status": {"loadBalancer": {"ingress": [{"ip": "192.0.2.20"}]}}})
    }

    #[test]
    fn indexed_backends_keep_namespaces_and_unknown_readiness_separate() {
        let mut app = KubedogApp::new(egui::Context::default(), Some("none".into()));
        let list = |items| ListState { items, fetched: Some(Instant::now()), ..Default::default() };
        app.lists.insert(KubedogApp::list_key("c", Kind::Services), list(vec![
            json!({"metadata":{"namespace":"shop","name":"web"}}),
            json!({"metadata":{"namespace":"other","name":"web"},"spec":{"type":"ExternalName"}}),
        ]));
        assert_eq!(app.ingress_backend("c", "shop", "web"), ("web".into(), Some(true), None, false));
        assert_eq!(app.ingress_backend("c", "other", "web"), ("web".into(), Some(true), None, true));
        let key = KubedogApp::list_key("c", Kind::EndpointSlices);
        let slice = json!({"metadata":{"namespace":"shop","labels":{"kubernetes.io/service-name":"web"}},
            "endpoints":[{"addresses":["192.0.2.1"]},{"addresses":["192.0.2.2"],"conditions":{"ready":false}}]});
        app.lists.insert(key.clone(), list(vec![slice.clone(), slice]));
        assert_eq!(app.service_ready("c", "shop", "web"), Some((1, 2)));
        assert_eq!(app.service_ready("c", "other", "web"), Some((0, 0)));
        let st = app.lists.get_mut(&key).unwrap();
        st.items.clear();
        st.invalidate_lookups();
        assert_eq!(app.service_ready("c", "shop", "web"), Some((0, 0)));
    }

    #[test]
    fn rules_of_an_ingress() {
        let r = rules(&ing());
        let got: Vec<(&str, &str, &str, &str, bool)> = r.iter().map(|r| (r.host.as_str(), r.path.as_str(), r.service.as_str(), r.port.as_str(), r.tls)).collect();
        assert_eq!(got, vec![
            ("", "/", "fallback", "http", false),
            ("shop.example.com", "/api(/|$)(.*)", "api", "8080", true),
            ("shop.example.com", "/", "web", "80", true),
            ("docs.example.com", "/guide", "docs", "80", false),
            ("*.tenants.example.com", "/", "tenant", "80", false),
        ]);
        assert!(rules(&Value::Null).is_empty());
    }

    #[test]
    fn what_is_asked() {
        let t = targets(&ing());
        // A pattern can't be asked as it stands, so the top is; a wildcard and the rule for every host aren't asked.
        assert_eq!(t.iter().map(|t| t.label()).collect::<Vec<_>>(), vec!["https://shop.example.com/", "http://docs.example.com/guide"]);
        assert!(t.iter().all(|t| t.of == "Ingress shop/shop" && t.expect == vec!["192.0.2.20".to_string()]));
        assert!(targets(&Value::Null).is_empty());
    }

    #[test]
    fn backends_in_words() {
        let b = |n: &str, e: Option<bool>, r: Option<(usize, usize)>| -> Backend { (n.to_string(), e, r, false) };
        // An ExternalName service has no pods and that's as it should be: said, not warned about.
        let ext: Backend = ("mail".into(), Some(true), None, true);
        assert_eq!(backends_words(&[ext.clone()]), (Tone::Normal, "an external name, no pods of its own".into()));
        assert_eq!(backends_words(&[ext.clone(), b("web", Some(true), Some((2, 2)))]).1, "2 of 2 pods ready, 2 services");
        assert_eq!(backends_words(&[ext, b("web", Some(true), Some((0, 2)))]), (Tone::Danger, "web: 0 of 2 pods ready".into()));
        assert_eq!(backends_words(&[]), (Tone::Muted, "-".into()));
        assert_eq!(backends_words(&[b("web", Some(true), Some((3, 3)))]), (Tone::Success, "3 of 3 pods ready".into()));
        assert_eq!(backends_words(&[b("web", Some(true), Some((1, 2)))]), (Tone::Warning, "1 of 2 pods ready".into()));
        assert_eq!(backends_words(&[b("web", Some(true), Some((0, 2)))]), (Tone::Danger, "0 of 2 pods ready".into()));
        assert_eq!(backends_words(&[b("web", Some(true), Some((0, 0)))]), (Tone::Warning, "no pods".into()));
        assert_eq!(backends_words(&[b("docs", Some(false), None)]), (Tone::Danger, "service docs not found".into()));
        // Refused or not read is never fine.
        assert_eq!(backends_words(&[b("web", None, None)]), (Tone::Muted, "not known".into()));
        // The same service on two paths counts once.
        assert_eq!(backends_words(&[b("web", Some(true), Some((1, 1))), b("web", Some(true), Some((1, 1)))]), (Tone::Success, "1 of 1 pod ready".into()));
        assert_eq!(backends_words(&[b("web", Some(true), Some((2, 2))), b("api", Some(true), Some((3, 3)))]), (Tone::Success, "5 of 5 pods ready, 2 services".into()));
        assert_eq!(backends_words(&[b("web", Some(true), Some((2, 2))), b("api", Some(true), Some((0, 3))), b("docs", Some(false), None)]).0, Tone::Danger);
        assert_eq!(backends_words(&[b("web", Some(true), Some((2, 2))), b("api", Some(true), Some((1, 3)))]), (Tone::Warning, "api: 1 of 3 pods ready".into()));
        assert_eq!(backends_words(&[b("web", Some(true), Some((2, 2))), b("api", None, None)]), (Tone::Muted, "api: not known".into()));
        assert_eq!(backends_words(&[b("web", Some(true), Some((1, 2))), b("api", Some(false), None)]), (Tone::Danger, "service api not found (and 1 more)".into()));
    }

    #[test]
    fn the_same_address_twice() {
        let k = |ns: &str, i: &str, p: &str| (ns.to_string(), i.to_string(), p.to_string());
        let t = twins(&[k("shop", "shop", "/"), k("shop", "shop", "/api"), k("shop", "old-api", "/api"), k("lab", "shop", "/")]);
        assert_eq!(t, vec![vec!["lab/shop".to_string()], vec!["shop/old-api".to_string()], vec!["shop/shop".to_string()], vec!["shop/shop".to_string()]]);
        // Two paths of one ingress to the same place aren't a clash.
        assert!(twins(&[k("shop", "shop", "/"), k("shop", "shop", "/")]).iter().all(|v| v.is_empty()));
    }

    #[test]
    fn answers_in_words() {
        let now = 1_800_000_000;
        let t = nettest::read_target("https://shop.example.com").unwrap();
        let step = |what: &'static str, tone: Tone, said: &str, ms: u64| nettest::Step { what, tone, said: said.into(), ms: Some(ms), more: vec![] };
        let cert = |days: i64| certs::CertInfo { not_after: Some(now + days * 86_400 + 60), ..Default::default() };
        let fine = Done { target: t.clone(), at: now, steps: vec![step("Connection", Tone::Success, "connected", 20), step("Answer", Tone::Success, "200: it answers", 64)], chain: vec![cert(61)] };
        assert_eq!(answer_words(&fine, now), (Tone::Success, "200: it answers in 84 ms · certificate: 61 days left".into()));
        let soon = Done { chain: vec![cert(9)], ..fine.clone() };
        assert_eq!(answer_words(&soon, now), (Tone::Warning, "200: it answers in 84 ms · certificate: 9 days left".into()));
        let bad = Done { target: Target { host: "api.example.com".into(), ..t.clone() }, steps: vec![step("Answer", Tone::Danger, "503: nothing behind it can answer", 12)], chain: vec![], at: now };
        assert_eq!(answer_words(&bad, now), (Tone::Danger, "Answer: 503: nothing behind it can answer".into()));
        assert_eq!(answers_words(&[&fine, &fine], now), (Tone::Success, "all 2 answer".into()));
        assert_eq!(answers_words(&[&fine, &bad], now), (Tone::Danger, "api.example.com: Answer: 503: nothing behind it can answer".into()));
        assert_eq!(answers_words(&[], now).0, Tone::Muted);
    }
}
