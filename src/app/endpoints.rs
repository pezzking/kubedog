//! A service's endpoints: the addresses it can be reached at, each with a copy icon. The Services list copies the
//! in-cluster address of the first port; the service's page has an Endpoints block with a line per port.
//! Made from the service as already read (and the nodes' addresses when the nodes were read): nothing new is asked.

use super::*;
use serde_json::Value;

/// The cluster's domain, unless it's known otherwise (it can't be read from a service).
pub(super) const DOMAIN: &str = "cluster.local";

/// The tip words about the domain.
pub(super) const DOMAIN_NOTE: &str = "if the cluster's domain is cluster.local";

/// One address of a port (or a word where there is none).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Line {
    /// Where it is reached: "In the cluster", "Cluster IP", ...
    pub how: &'static str,
    /// The address, to show and to copy; None when there isn't one (yet).
    pub address: Option<String>,
    /// Said beside the address, or instead of it.
    pub note: String,
    /// What the icon copies, when it isn't the address.
    pub copy: Option<String>,
    /// The address to open from this computer, when it can be (a load balancer's web port).
    pub web: Option<String>,
    /// More for the tip.
    pub tip: String,
}

impl Line {
    fn new(how: &'static str, address: impl Into<Option<String>>) -> Line {
        Line { how, address: address.into(), note: String::new(), copy: None, web: None, tip: String::new() }
    }
    fn note(mut self, n: impl Into<String>) -> Line {
        self.note = n.into();
        self
    }
    fn tip(mut self, t: impl Into<String>) -> Line {
        self.tip = t.into();
        self
    }
    fn web(mut self, w: Option<String>) -> Line {
        self.web = w;
        self
    }
    /// What the icon copies.
    pub fn copied(&self) -> Option<&str> {
        self.copy.as_deref().or(self.address.as_deref())
    }
}

/// A port and its lines.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Block {
    pub title: String,
    pub lines: Vec<Line>,
}

/// An address with its port; an IPv6 address gets its brackets.
pub(super) fn host_port(host: &str, port: i64) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

/// "http" or "https" for a port that looks like a web server's: named http, https or web, or 80, 443, 8080, 8443.
pub(super) fn web_scheme(name: &str, port: i64, protocol: &str) -> Option<&'static str> {
    if !protocol.eq_ignore_ascii_case("TCP") {
        return None;
    }
    match (name.to_ascii_lowercase().as_str(), port) {
        ("https", _) | (_, 443 | 8443) => Some("https"),
        ("http" | "web", _) | (_, 80 | 8080) => Some("http"),
        _ => None,
    }
}

/// The address to open for a web port: no port written where it's the scheme's own.
fn web_url(scheme: &str, host: &str, port: i64) -> String {
    let host = if host.contains(':') && !host.starts_with('[') { format!("[{host}]") } else { host.to_string() };
    match (scheme, port) {
        ("http", 80) | ("https", 443) => format!("{scheme}://{host}"),
        _ => format!("{scheme}://{host}:{port}"),
    }
}

fn int(v: &Value) -> Option<i64> {
    v.as_i64()
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("")
}

/// The first InternalIP of each node, from the nodes as read.
pub(super) fn node_addresses(nodes: &[&Value]) -> Vec<String> {
    nodes
        .iter()
        .filter_map(|n| n["status"]["addresses"].as_array()?.iter().find(|a| a["type"] == "InternalIP").and_then(|a| a["address"].as_str()).map(String::from))
        .collect()
}

/// The addresses of a service, a block per port. `nodes` are the nodes' addresses when the nodes were read
/// (None when they weren't). Nothing here is a secret: only what the service says about itself.
pub(super) fn of(svc: &Value, nodes: Option<&[String]>) -> Vec<Block> {
    let (name, ns) = (text(&svc["metadata"]["name"]), text(&svc["metadata"]["namespace"]));
    let spec = &svc["spec"];
    let ty = spec["type"].as_str().unwrap_or("ClusterIP");
    if ty == "ExternalName" {
        let ext = text(&spec["externalName"]);
        let line = Line::new("External name", Some(ext.to_string()).filter(|e| !e.is_empty())).note(if ext.is_empty() { "not set" } else { "" }).tip("The name this service points to: the cluster's DNS answers with it. It has no address of its own.");
        return vec![Block { title: "External name".into(), lines: vec![line] }];
    }
    let ip = text(&spec["clusterIP"]);
    let headless = ip == "None";
    let balancer: Vec<String> = svc["status"]["loadBalancer"]["ingress"].as_array().into_iter().flatten().filter_map(|i| i["ip"].as_str().or(i["hostname"].as_str())).map(String::from).collect();
    let externals: Vec<String> = spec["externalIPs"].as_array().into_iter().flatten().filter_map(|v| v.as_str()).map(String::from).collect();
    let ports: Vec<&Value> = spec["ports"].as_array().into_iter().flatten().collect();
    let dns = |suffix: &str| format!("{name}.{ns}.svc{suffix}");
    if ports.is_empty() {
        // A service without ports still has its name.
        let mut lines = vec![Line::new("In the cluster", dns(&format!(".{DOMAIN}"))).tip(format!("{DOMAIN_NOTE}.\nThis service lists no ports."))];
        lines.push(Line::new("Short name", dns("")).tip("Works from any namespace."));
        if headless {
            lines.push(Line::new("Cluster IP", None).note("headless: one address per pod"));
        }
        return vec![Block { title: "no ports".into(), lines }];
    }
    ports
        .iter()
        .map(|p| {
            let (pname, port, proto) = (text(&p["name"]), int(&p["port"]).unwrap_or(0), p["protocol"].as_str().unwrap_or("TCP"));
            let target = p["targetPort"].as_i64().map(|n| n.to_string()).or_else(|| p["targetPort"].as_str().map(String::from)).unwrap_or_else(|| port.to_string());
            let title = format!("{}{port}/{proto} to pod port {target}", if pname.is_empty() { String::new() } else { format!("{pname}  ") });
            let scheme = web_scheme(pname, port, proto);
            let mut lines = vec![
                Line::new("In the cluster", format!("{}:{port}", dns(&format!(".{DOMAIN}")))).tip(format!("From a pod, {DOMAIN_NOTE}.")),
                Line::new("Short name", format!("{}:{port}", dns(""))).tip("From a pod in any namespace; in this namespace, the name alone works too."),
            ];
            if headless {
                lines.push(Line::new("Cluster IP", None).note("headless: one address per pod"));
            } else if !ip.is_empty() {
                lines.push(Line::new("Cluster IP", host_port(ip, port)).tip("From inside the cluster; this computer can't reach it."));
            }
            if let (true, Some(np)) = (matches!(ty, "NodePort" | "LoadBalancer"), int(&p["nodePort"])) {
                lines.push(match nodes {
                    Some(n) if !n.is_empty() => {
                        let others = if n.len() > 1 { format!("\nEvery node answers on this port: {} nodes.", n.len()) } else { String::new() };
                        Line::new("Node port", host_port(&n[0], np)).tip(format!("A node's own address.{others}"))
                    }
                    _ => {
                        let mut l = Line::new("Node port", None).note(format!("any node's address:{np}")).tip("The nodes' addresses weren't read: any node's address works with this port.");
                        l.copy = Some(np.to_string());
                        l
                    }
                });
            }
            if ty == "LoadBalancer" {
                if balancer.is_empty() {
                    lines.push(Line::new("Load balancer", None).note("waiting for an address"));
                }
                for a in &balancer {
                    lines.push(Line::new("Load balancer", host_port(a, port)).web(scheme.map(|s| web_url(s, a, port))));
                }
            }
            for a in &externals {
                lines.push(Line::new("External IP", host_port(a, port)).tip("An address the service is also reached at (spec.externalIPs)."));
            }
            Block { title, lines }
        })
        .collect()
}

/// What the Services list copies for a service: the in-cluster address of its first port (the name alone when it has
/// none; the external name for an ExternalName service), and the words for the tip.
pub(super) fn first(svc: &Value) -> Option<(String, String)> {
    let (name, ns) = (text(&svc["metadata"]["name"]), text(&svc["metadata"]["namespace"]));
    if name.is_empty() {
        return None;
    }
    if svc["spec"]["type"] == "ExternalName" {
        let ext = text(&svc["spec"]["externalName"]);
        return (!ext.is_empty()).then(|| (ext.to_string(), format!("{ext}\nThe external name this service points to.")));
    }
    let ports: Vec<i64> = svc["spec"]["ports"].as_array().into_iter().flatten().filter_map(|p| int(&p["port"])).collect();
    let dns = format!("{name}.{ns}.svc");
    Some(match ports.as_slice() {
        [] => (dns.clone(), format!("{dns}\nIn the cluster; this service lists no ports.")),
        [one] => (format!("{dns}:{one}"), format!("{dns}:{one}\nIn the cluster, from any namespace.")),
        [one, rest @ ..] => (format!("{dns}:{one}"), format!("{dns}:{one}\nIn the cluster, from any namespace: the first port. Others: {}.", rest.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(", "))),
    })
}

impl KubedogApp {
    /// The Endpoints block on a service's page: a line per address, each with its copy icon.
    pub(super) fn endpoints_card(&self, ui: &mut Ui, sel: &Selected, svc: &Value) {
        // The nodes only when they were read already.
        let nodes = self.refs(&sel.ctx, Kind::Nodes, "").map(|n| node_addresses(&n));
        let blocks = of(svc, nodes.as_deref());
        card(ui, |ui| {
            pg::panel(ui, "Endpoints", "copy an address; in the cluster they work from pods, not from this computer");
            ui.spacing_mut().item_spacing.y = u(2.0);
            for (bi, b) in blocks.iter().enumerate() {
                if bi > 0 {
                    ui.add_space(u(6.0));
                }
                // The title is left out when its one line says the same.
                if !(b.lines.len() == 1 && b.lines[0].how == b.title) {
                    ui.label(RichText::new(&b.title).size(z(12.5)).color(TEXT_SUBTLE()));
                }
                for l in &b.lines {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(egui::vec2(u(104.0), u(20.0)), Sense::hover());
                        pg::label_at(ui, ui.painter(), r.left_center() + egui::vec2(u(10.0), 0.0), l.how, 12.0, TEXT_MUTED(), r.width() - u(10.0));
                        let st = link::Style::new(12.5).mono();
                        match (&l.address, l.copied()) {
                            (Some(a), Some(c)) => {
                                let tip = if l.tip.is_empty() { c.to_string() } else { format!("{c}\n{}", l.tip) };
                                link::show(ui, &link::Addr::new(a, c).open(l.web.as_deref()).more(&tip), st);
                                if !l.note.is_empty() {
                                    ui.label(RichText::new(&l.note).size(z(12.0)).color(TEXT_SUBTLE()));
                                }
                            }
                            (None, Some(c)) => {
                                ui.label(RichText::new(&l.note).size(z(12.5)).color(TEXT_MUTED()));
                                link::copy_icon(ui, 12.5, c, &l.tip);
                            }
                            _ => {
                                ui.label(RichText::new(&l.note).size(z(12.5)).color(if l.note.starts_with("waiting") { WARNING() } else { TEXT_MUTED() }));
                            }
                        }
                    });
                }
            }
        });
        ui.add_space(10.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn svc(ty: &str, ip: &str, ports: Value) -> Value {
        json!({"metadata": {"name": "web", "namespace": "shop"}, "spec": {"type": ty, "clusterIP": ip, "ports": ports}})
    }

    fn lines(b: &Block) -> Vec<(&'static str, Option<&str>, &str)> {
        b.lines.iter().map(|l| (l.how, l.address.as_deref(), l.note.as_str())).collect()
    }

    #[test]
    fn a_cluster_ip_service() {
        let s = svc("ClusterIP", "10.96.0.12", json!([{"name": "http", "port": 80, "protocol": "TCP", "targetPort": 8080}, {"port": 9090, "protocol": "TCP", "targetPort": "metrics"}]));
        let b = of(&s, None);
        assert_eq!(b.len(), 2);
        assert_eq!(b[0].title, "http  80/TCP to pod port 8080");
        assert_eq!(lines(&b[0]), vec![("In the cluster", Some("web.shop.svc.cluster.local:80"), ""), ("Short name", Some("web.shop.svc:80"), ""), ("Cluster IP", Some("10.96.0.12:80"), "")]);
        assert_eq!(b[1].title, "9090/TCP to pod port metrics");
        assert_eq!(b[1].lines[2].address.as_deref(), Some("10.96.0.12:9090"));
        // Nothing here is for this computer: nothing opens.
        assert!(b.iter().flat_map(|b| &b.lines).all(|l| l.web.is_none()));
    }

    #[test]
    fn a_headless_service_has_one_address_per_pod() {
        let s = svc("ClusterIP", "None", json!([{"port": 5432, "protocol": "TCP"}]));
        let b = of(&s, None);
        assert_eq!(lines(&b[0]), vec![("In the cluster", Some("web.shop.svc.cluster.local:5432"), ""), ("Short name", Some("web.shop.svc:5432"), ""), ("Cluster IP", None, "headless: one address per pod")]);
        assert_eq!(b[0].lines[2].copied(), None);
    }

    #[test]
    fn a_node_port_service() {
        let s = svc("NodePort", "10.96.0.13", json!([{"name": "http", "port": 80, "nodePort": 30080, "protocol": "TCP"}]));
        let nodes = vec!["192.0.2.10".to_string(), "192.0.2.11".to_string()];
        let b = of(&s, Some(&nodes));
        assert_eq!(b[0].lines[3].how, "Node port");
        assert_eq!(b[0].lines[3].address.as_deref(), Some("192.0.2.10:30080"));
        assert!(b[0].lines[3].tip.contains("2 nodes"));
        // Not read: any node's address, and the icon copies the port.
        let b = of(&s, None);
        let l = &b[0].lines[3];
        assert_eq!((l.address.as_deref(), l.note.as_str(), l.copied()), (None, "any node's address:30080", Some("30080")));
        // Read, with none found: the same.
        assert_eq!(of(&s, Some(&[]))[0].lines[3].note, "any node's address:30080");
        // A ClusterIP service has no node port to show, whatever the port says.
        assert_eq!(of(&svc("ClusterIP", "10.96.0.14", json!([{"port": 80, "nodePort": 30081}])), None)[0].lines.len(), 3);
    }

    #[test]
    fn a_load_balancer_service() {
        let mut s = svc("LoadBalancer", "10.96.0.15", json!([{"name": "http", "port": 80, "nodePort": 30090, "protocol": "TCP"}, {"name": "https", "port": 443, "nodePort": 30091, "protocol": "TCP"}, {"name": "db", "port": 5432, "protocol": "TCP"}, {"name": "dns", "port": 53, "protocol": "UDP"}]));
        // Waiting.
        let b = of(&s, None);
        assert_eq!(b[0].lines.last().map(|l| (l.how, l.address.clone(), l.note.as_str())), Some(("Load balancer", None, "waiting for an address")));
        s["status"] = json!({"loadBalancer": {"ingress": [{"ip": "198.51.100.7"}, {"hostname": "lb.example.com"}]}});
        let b = of(&s, None);
        let lb = |i: usize| b[i].lines.iter().filter(|l| l.how == "Load balancer").map(|l| (l.address.clone().unwrap(), l.web.clone())).collect::<Vec<_>>();
        // A web port is also a link, one that's the scheme's own has no port in it.
        assert_eq!(lb(0), vec![("198.51.100.7:80".to_string(), Some("http://198.51.100.7".to_string())), ("lb.example.com:80".to_string(), Some("http://lb.example.com".to_string()))]);
        assert_eq!(lb(1)[0], ("198.51.100.7:443".to_string(), Some("https://198.51.100.7".to_string())));
        // Not a web port, or not TCP: copy only.
        assert_eq!(lb(2)[0], ("198.51.100.7:5432".to_string(), None));
        assert_eq!(lb(3)[0], ("198.51.100.7:53".to_string(), None));
        // Its port without a node port has no node line.
        assert!(!b[2].lines.iter().any(|l| l.how == "Node port"));
    }

    #[test]
    fn external_ips_are_copy_only() {
        let mut s = svc("ClusterIP", "10.96.0.16", json!([{"port": 8080, "protocol": "TCP"}]));
        s["spec"]["externalIPs"] = json!(["192.0.2.50"]);
        let l = &of(&s, None)[0].lines;
        assert_eq!((l[3].how, l[3].address.as_deref(), l[3].web.clone()), ("External IP", Some("192.0.2.50:8080"), None));
    }

    #[test]
    fn an_external_name_service() {
        let mut s = svc("ExternalName", "", json!([]));
        s["spec"]["externalName"] = json!("db.example.com");
        let b = of(&s, None);
        assert_eq!(b.len(), 1);
        assert_eq!(lines(&b[0]), vec![("External name", Some("db.example.com"), "")]);
        s["spec"]["externalName"] = json!("");
        assert_eq!(of(&s, None)[0].lines[0].address, None);
    }

    #[test]
    fn a_service_without_ports_has_its_name() {
        let b = of(&svc("ClusterIP", "10.96.0.17", json!([])), None);
        assert_eq!(b[0].title, "no ports");
        assert_eq!(lines(&b[0]), vec![("In the cluster", Some("web.shop.svc.cluster.local"), ""), ("Short name", Some("web.shop.svc"), "")]);
    }

    #[test]
    fn ipv6_gets_its_brackets() {
        assert_eq!(host_port("fd00::12", 80), "[fd00::12]:80");
        assert_eq!(host_port("[fd00::12]", 80), "[fd00::12]:80");
        assert_eq!(host_port("10.96.0.1", 80), "10.96.0.1:80");
        assert_eq!(web_url("http", "2001:db8::7", 8080), "http://[2001:db8::7]:8080");
    }

    #[test]
    fn which_ports_look_like_the_web() {
        assert_eq!(web_scheme("http", 9000, "TCP"), Some("http"));
        assert_eq!(web_scheme("web", 9000, "TCP"), Some("http"));
        assert_eq!(web_scheme("https", 9000, "TCP"), Some("https"));
        assert_eq!(web_scheme("", 443, "TCP"), Some("https"));
        assert_eq!(web_scheme("", 8443, "TCP"), Some("https"));
        assert_eq!(web_scheme("", 8080, "TCP"), Some("http"));
        assert_eq!(web_scheme("metrics", 9090, "TCP"), None);
        assert_eq!(web_scheme("http", 80, "UDP"), None);
    }

    #[test]
    fn the_list_copies_the_first_port() {
        let (a, tip) = first(&svc("ClusterIP", "10.96.0.12", json!([{"port": 80}, {"port": 443}, {"port": 8080}]))).unwrap();
        assert_eq!(a, "web.shop.svc:80");
        assert!(tip.starts_with("web.shop.svc:80\n") && tip.contains("Others: 443, 8080"));
        assert_eq!(first(&svc("ClusterIP", "None", json!([{"port": 5432}]))).unwrap().0, "web.shop.svc:5432");
        assert_eq!(first(&svc("ClusterIP", "10.96.0.12", json!([]))).unwrap().0, "web.shop.svc");
        let mut e = svc("ExternalName", "", json!([]));
        e["spec"]["externalName"] = json!("db.example.com");
        assert_eq!(first(&e).unwrap().0, "db.example.com");
        e["spec"]["externalName"] = json!("");
        assert_eq!(first(&e), None);
        assert_eq!(first(&json!({})), None);
    }

    #[test]
    fn node_addresses_are_the_internal_ones() {
        let a = json!({"status": {"addresses": [{"type": "ExternalIP", "address": "198.51.100.1"}, {"type": "InternalIP", "address": "192.0.2.10"}]}});
        let b = json!({"status": {"addresses": [{"type": "Hostname", "address": "worker-2"}]}});
        let c = json!({"status": {"addresses": [{"type": "InternalIP", "address": "192.0.2.11"}]}});
        assert_eq!(node_addresses(&[&a, &b, &c]), vec!["192.0.2.10", "192.0.2.11"]);
    }
}
