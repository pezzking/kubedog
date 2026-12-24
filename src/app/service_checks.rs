//! Structured references only. No registry connections, DNS queries or log reads.
use super::ops::{ns_of, obj, table, worst_first, Item};
use super::podxray::Go;
use super::work::name_of;
use super::*;

fn hostname(raw: &str) -> Option<String> {
    let s = raw.trim().trim_end_matches('.').to_ascii_lowercase();
    (s.len() <= 253
        && s.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        }))
    .then_some(s)
}
fn dns_names(o: &Value) -> std::collections::BTreeSet<String> {
    let tags = &o["metadata"]["annotations"];
    [
        "external-dns.alpha.kubernetes.io/hostname",
        "external-dns.kubernetes.io/hostname",
    ]
    .iter()
    .filter_map(|k| tags[*k].as_str())
    .flat_map(|x| x.split(','))
    .filter_map(hostname)
    .collect()
}
fn failed_registry(status: &Value) -> Option<String> {
    if !matches!(
        status["state"]["waiting"]["reason"].as_str(),
        Some("ErrImagePull" | "ImagePullBackOff")
    ) {
        return None;
    }
    let (registry, _) = status["image"].as_str()?.split_once('/')?;
    if !registry.contains(['.', ':']) && registry != "localhost" {
        return None;
    }
    let host = if let Some((host, port)) = registry.split_once(':') {
        port.parse::<u16>().ok()?;
        host
    } else {
        registry
    };
    hostname(host)
}

fn backend_services(rule: &Value) -> impl Iterator<Item = &str> {
    rule["http"]["paths"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p["backend"]["service"]["name"].as_str())
}

impl KubedogApp {
    pub(super) fn service_checks(&self, ui: &mut Ui, id: &str) -> Option<Go> {
        if !matches!(id, "netservices" | "deliverytools") {
            return None;
        }
        let mut rows = vec![];
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            let read = |k| {
                self.readable_list(c, k)
                    .filter(|l| l.error.is_none() && l.fetched.is_some())
            };
            let ingresses = read(Kind::Ingresses);
            let services = read(Kind::Services);
            if id == "netservices" {
                let mut by_host = std::collections::BTreeMap::new();
                for (kind, list) in [(Kind::Ingresses, ingresses), (Kind::Services, services)] {
                    let Some(list) = list else { continue };
                    for o in &list.items {
                        if !self.ns_ok(ns_of(o)) || !o["metadata"]["deletionTimestamp"].is_null() {
                            continue;
                        }
                        for host in dns_names(o) {
                            by_host.entry(host).or_insert_with(Vec::new).push((kind, o));
                        }
                    }
                }
                for (host, owners) in by_host {
                    let count = owners.len();
                    for (kind, o) in owners {
                        let state = if count > 1 {
                            format!("{count} declarations")
                        } else {
                            "Declared".into()
                        };
                        rows.push(
                            Item::new(
                                if count > 1 { Tone::Warning } else { Tone::Info },
                                vec![
                                    self.full_name(c, o),
                                    state,
                                    host.clone(),
                                    kind.singular().into(),
                                ],
                            )
                            .go(Some(obj(
                                c,
                                kind,
                                ns_of(o),
                                name_of(o),
                            ))),
                        );
                    }
                }
                continue;
            }
            let Some(pods) = read(Kind::Pods) else {
                continue;
            };
            let mut harbor = HashMap::new();
            for &(i, product) in pods.components("deliverytools") {
                if product != "Harbor" {
                    continue;
                }
                let p = &pods.items[i];
                if self.ns_ok(ns_of(p)) && p["metadata"]["deletionTimestamp"].is_null() {
                    harbor.entry(ns_of(p)).or_insert_with(Vec::new).push(p);
                }
            }
            let mut routes = HashMap::new();
            if let Some((ings, svcs)) = ingresses.zip(services) {
                for ing in &ings.items {
                    let ns = ns_of(ing);
                    let Some(candidates) = harbor.get(ns) else {
                        continue;
                    };
                    for rule in ing["spec"]["rules"].as_array().into_iter().flatten() {
                        let Some(host) = rule["host"].as_str().and_then(hostname) else {
                            continue;
                        };
                        for service in backend_services(rule) {
                            let Some(svc) = svcs.named(ns, service) else {
                                continue;
                            };
                            let sel = &svc["spec"]["selector"];
                            if !sel.as_object().is_some_and(|m| !m.is_empty())
                                || !candidates.iter().any(|p| {
                                    podnet::selector_matches(sel, &p["metadata"]["labels"])
                                })
                            {
                                continue;
                            }
                            routes
                                .entry(host.clone())
                                .or_insert_with(std::collections::BTreeSet::new)
                                .insert((ns, service));
                        }
                    }
                }
            }
            let failed = pods.pull_errors.get_or_init(|| {
                let mut out = vec![];
                for (i, p) in pods.items.iter().enumerate() {
                    if !p["metadata"]["deletionTimestamp"].is_null() {
                        continue;
                    }
                    for key in ["initContainerStatuses", "containerStatuses"] {
                        for status in p["status"][key].as_array().into_iter().flatten() {
                            if let Some(host) = failed_registry(status) {
                                out.push((i, host));
                            }
                        }
                    }
                }
                out
            });
            for (i, host) in failed {
                let p = &pods.items[*i];
                if !self.ns_ok(ns_of(p)) {
                    continue;
                }
                let links = routes
                    .get(host)
                    .map(|refs| {
                        refs.iter()
                            .map(|(ns, n)| {
                                let count = read(Kind::EndpointSlices)
                                    .and_then(|_| self.service_ready(c, ns, n))
                                    .map(|(r, t)| format!("{r}/{t} ready"))
                                    .unwrap_or_else(|| "unknown".into());
                                format!("{ns}/{n} · {count}")
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_else(|| "No visible Harbor match".into());
                rows.push(
                    Item::new(
                        Tone::Warning,
                        vec![
                            self.full_name(c, p),
                            "Pull failed".into(),
                            host.clone(),
                            links,
                        ],
                    )
                    .go(Some(obj(c, Kind::Pods, ns_of(p), name_of(p)))),
                );
            }
        }
        if rows.is_empty() {
            return None;
        }
        let mut rows = self.op_filter(rows);
        worst_first(&mut rows);
        let (title, hint, heads) = if id == "netservices" {
            (
                "ExternalDNS declarations",
                "Shared names can be intentional. DNS ownership is unverified.",
                [
                    ("Resource", 0.30),
                    ("State", 0.2),
                    ("Hostname", 0.34),
                    ("Kind", 0.16),
                ],
            )
        } else {
            ("Registry pull failures","Host matches identify possible Harbor routes. Endpoint readiness cannot verify registry access.",[("Pod",0.25),("State",0.15),("Registry",0.24),("Harbor service",0.36)])
        };
        table(ui, title, hint, &heads, &rows, 20, "No matches.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn declarations_normalise_and_deduplicate() {
        let o = json!({"metadata":{"annotations":{"external-dns.alpha.kubernetes.io/hostname":"Web.Example.com., web.example.com,other.example.com,invalid/path"}}});
        assert_eq!(
            dns_names(&o).into_iter().collect::<Vec<_>>(),
            ["other.example.com", "web.example.com"]
        );
    }
    #[test]
    fn registry_is_an_explicit_host_only() {
        let status = |image: &str| json!({"state":{"waiting":{"reason":"ErrImagePull","message":"private"}},"image":image});
        assert_eq!(
            failed_registry(&status("registry.example.com:5000/shop/web:1")).as_deref(),
            Some("registry.example.com")
        );
        for image in ["shop/web:1", "example.com@other.example.com/web", "web:1"] {
            assert_eq!(failed_registry(&status(image)), None)
        }
        assert_eq!(
            failed_registry(&json!({"image":"registry.example.com/web"})),
            None
        );
    }
}
