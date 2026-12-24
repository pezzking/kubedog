//! Sidebar and session choices follow the active set of kubeconfig contexts.
use super::*;

#[derive(Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub(super) struct Layout {
    switches: HashMap<String, String>,
    favorites: Vec<(String, String)>,
    expanded: HashSet<String>,
    session: Option<Session>,
    last_power: String,
}

fn key(active: &[String]) -> String {
    let mut names: Vec<_> = active.iter().collect();
    names.sort_unstable();
    serde_json::to_string(&names).unwrap()
}

impl KubedogApp {
    fn layout(&self) -> Option<&Layout> {
        self.prefs.layouts.get(&self.layout_key)
    }

    pub(super) fn switches(&self) -> &HashMap<String, String> {
        self.layout().map_or(&self.prefs.powers, |l| &l.switches)
    }
    pub(super) fn switches_mut(&mut self) -> &mut HashMap<String, String> {
        self.prefs
            .layouts
            .get_mut(&self.layout_key)
            .map_or(&mut self.prefs.powers, |l| &mut l.switches)
    }
    pub(super) fn favorites(&self) -> &[(String, String)] {
        self.layout()
            .map_or(&self.prefs.fav_pages, |l| &l.favorites)
    }
    pub(super) fn favorites_mut(&mut self) -> &mut Vec<(String, String)> {
        self.prefs
            .layouts
            .get_mut(&self.layout_key)
            .map_or(&mut self.prefs.fav_pages, |l| &mut l.favorites)
    }
    pub(super) fn layout_label(&self) -> String {
        if self.layout_key.is_empty() {
            return "Defaults for clusters opened for the first time".into();
        }
        if self.active.len() == 1 {
            format!("Saved for {}", ctx_label(&self.active[0]))
        } else {
            format!(
                "Saved for this combination of {} clusters",
                self.active.len()
            )
        }
    }
    pub(super) fn select_layout(&mut self) {
        self.layout_key = key(&self.active);
        self.prefs
            .layouts
            .entry(self.layout_key.clone())
            .or_insert_with(|| Layout {
                switches: self.prefs.powers.clone(),
                favorites: self.prefs.fav_pages.clone(),
                ..Default::default()
            });
    }
    pub(super) fn record_layout(&mut self, now: &Session) -> bool {
        let Some(l) = self.prefs.layouts.get_mut(&self.layout_key) else {
            return false;
        };
        if l.session.as_ref() == Some(now) {
            return false;
        }
        if powers::power_of(self.view).is_some() {
            l.last_power = now.view.clone();
        }
        l.session = Some(now.clone());
        true
    }
    pub(super) fn leave_layout(&mut self) {
        if self.layout_key.is_empty() {
            return;
        }
        self.ns_find = Default::default();
        self.powers.sel = None;
        self.pg_sel = None;
        self.es_sel = None;
        self.silo_sel = None;
        self.pu_sel = None;
        self.vllm_sel = None;
        self.dex.sel = None;
        self.redis_sel = None;
        self.incident.sel = None;
        self.grafana.sel = None;
        self.hive.node = None;
        self.proxmox.sel = None;
        self.aqua.sel = None;
        self.layout_filters.insert(
            std::mem::take(&mut self.layout_key),
            (
                std::mem::take(&mut self.search),
                std::mem::take(&mut self.node_filter),
                std::mem::take(&mut self.filter_stash),
            ),
        );
    }
    pub(super) fn restore_page(&mut self, s: Session) {
        if let Some(v) = view_from_name(&s.view)
            .filter(|v| !powers::power_of(*v).is_some_and(|id| self.power_off(id)))
        {
            self.view = self.keda_alias(v);
        }
        self.set_ns_pick(NsPick {
            ns: s.ns,
            multi: s.ns_multi,
            ctx: s.ns_ctx,
        });
        self.argo_ns = s.argo_ns;
        self.other_ns = s.other_ns;
        self.collapsed = s.collapsed.into_iter().collect();
    }
    pub(super) fn restore_layout(&mut self) -> bool {
        (self.search, self.node_filter, self.filter_stash) = self
            .layout_filters
            .remove(&self.layout_key)
            .unwrap_or_default();
        if let Some(s) = self.layout().and_then(|l| l.session.clone()) {
            self.restore_page(s);
            true
        } else {
            if self.screenshot.is_none() {
                self.collapsed.clear();
            }
            false
        }
    }
    pub(super) fn switch_layout(&mut self) {
        if self.layout_key.is_empty() {
            return;
        }
        self.leave_layout();
        self.select_layout();
        self.close_detail();
        self.custom_sel = None;
        self.back.clear();
        self.forward.clear();
        self.ns_filter = None;
        self.ns_multi.clear();
        self.argo_ns = None;
        self.other_ns = None;
        if powers::power_of(self.view).is_some() {
            self.view = View::PowerOverview;
        }
        self.restore_layout();
    }
}

const GROUPS_MENU: &[&str] = &[
    "Essentials",
    "Databases",
    "Storage",
    "AI & Inference",
    "NVIDIA & GPUs",
    "Networking",
    "Observability",
    "Security & Secrets",
    "GitOps & Delivery",
    "Messaging",
    "Scaling",
    "Infrastructure",
    "Cost & Tools",
];

fn category(v: View) -> usize {
    match powers::power_of(v).unwrap_or("") {
        "postgres" | "elastic" | "datastores" | "redis" | "mongodb" => 1,
        "silo" | "ceph" | "longhorn" | "trident" | "linstor" | "snapshots" | "backups" => 2,
        "vllm" | "inference" | "kserve" | "inferencepools" | "kuberay" | "lws" => 3,
        "gpu" | "accelerators" => 4,
        "netservices" | "serviceplane" => 5,
        "prom" | "grafana" | "telemetry" | "elasticstack" => 6,
        "vault" | "certs" | "dex" | "keycloak" | "runtimepolicy" | "secrets" => 7,
        "argo" | "flux" | "rollouts" | "flagger" | "tekton" | "releases" | "deliverytools" => 8,
        "pulsar" | "kafka" | "rabbitmq" => 9,
        "autoscaling" | "keda" | "kueue" => 10,
        "openshift" | "proxmox" | "rancher" | "crossplane" | "kubevirt" | "knative" => 11,
        "platformtools" => 12,
        _ => 0,
    }
}

fn summary(v: View) -> &'static str {
    match powers::power_of(v).unwrap_or("") {
        "incident" | "needs" => "Findings and investigations",
        "readiness" => "Cluster checks",
        "security" | "aqua" | "policies" => "Access and policy checks",
        "netlab" | "gateways" | "metallb" => "Routes and connectivity",
        "shell" => "Cluster terminals",
        "hive" => "Pod resource usage",
        "postgres" => "Backups and recovery",
        "elastic" => "ECK clusters and licences",
        "redis" => "Redis and Valkey",
        "mongodb" => "MongoDB clusters",
        "snapshots" => "Snapshot readiness",
        "linstor" => "Piraeus clusters",
        "trident" => "Storage orchestrators",
        "ceph" => "Rook clusters and pools",
        "longhorn" => "Volumes and replicas",
        "backups" => "Backup and restore jobs",
        "vllm" => "Models and GPU load",
        "kserve" => "Inference services",
        "inferencepools" => "Inference routing",
        "kuberay" => "Ray clusters and services",
        "lws" => "Leader and worker groups",
        "gpu" => "Drivers and allocation",
        "prom" | "grafana" => "Alerts and dashboards",
        "elasticstack" => "Kibana and collectors",
        "secrets" => "Secret synchronisation",
        "certs" => "Issuers and expiry",
        "dex" | "keycloak" => "Identity providers",
        "argo" | "flux" => "Reconciliation status",
        "releases" => "Release history",
        "rollouts" | "flagger" => "Canary deployments",
        "tekton" => "Pipelines and tasks",
        "pulsar" | "kafka" | "rabbitmq" => "Messaging clusters",
        "autoscaling" => "Scaling rules",
        "kueue" => "Queues and admission",
        "openshift" => "Versions and updates",
        "proxmox" | "kubevirt" => "Virtual machines",
        "crossplane" => "Providers and resources",
        "knative" => "Services and revisions",
        _ => "Pod status unavailable",
    }
}

fn same_page(a: View, b: View) -> bool {
    network::same_entry(a, b)
        || (roomtabs::is_room(a) && roomtabs::is_room(b))
        || secpage::page_of(a) == secpage::page_of(b)
}

type Page = (View, &'static str);
fn groups(pages: Vec<Page>) -> Vec<Vec<Page>> {
    let mut out = vec![vec![]; GROUPS_MENU.len()];
    for page in pages {
        out[category(page.0)].push(page);
    }
    out
}

impl KubedogApp {
    pub(super) fn reveal_power(&mut self) {
        let i = category(self.view);
        if i != 0 {
            if let Some(l) = self.prefs.layouts.get_mut(&self.layout_key) {
                l.expanded.insert(GROUPS_MENU[i].into());
            }
        }
    }

    fn current_power(&self, v: View) -> bool {
        (self.mon_on(v) || same_page(self.view, v)) && self.selected.is_none()
    }
    pub(super) fn matching_product(&self, v: View, q: &str) -> Option<&'static str> {
        let id = powers::power_of(v)?;
        if q.is_empty()
            || (id != "silo"
                && !powers::op_index(id)
                    .is_some_and(|i| !powers::OPS[i as usize].images.is_empty()))
        {
            return None;
        }
        self.active
            .iter()
            .filter(|c| self.ctx_shown(c))
            .find_map(|c| {
                let list = self.readable_list(c, Kind::Pods)?;
                let entries = if id == "silo" {
                    list.s3_pods()
                } else {
                    list.components(id)
                };
                entries
                    .iter()
                    .find_map(|&(_, product)| product.to_lowercase().contains(q).then_some(product))
            })
    }

    // Only show a warning with direct evidence from already loaded pod lists.
    fn pod_counts(&self, v: View) -> Option<(usize, usize)> {
        let id = powers::power_of(v)?;
        if id != "silo"
            && !powers::op_index(id).is_some_and(|i| !powers::OPS[i as usize].images.is_empty())
        {
            return None;
        }
        let (mut ready, mut total) = (0, 0);
        for c in self.active.iter().filter(|c| self.ctx_shown(c)) {
            let l = self.readable_list(c, Kind::Pods)?;
            if l.error.is_some() {
                return None;
            }
            let entries = if id == "silo" {
                l.s3_pods()
            } else {
                l.components(id)
            };
            // The component index groups containers in pod order.
            let mut previous = None;
            for &(i, _) in entries {
                if previous == Some(i) {
                    continue;
                }
                previous = Some(i);
                let pod = &l.items[i];
                if !self.ns_ok(ops::ns_of(pod)) {
                    continue;
                }
                total += 1;
                if pod["status"]["conditions"].as_array().is_some_and(|a| {
                    a.iter()
                        .any(|x| x["type"] == "Ready" && x["status"] == "True")
                }) {
                    ready += 1;
                }
            }
        }
        Some((ready, total))
    }
    pub(super) fn power_menu(&mut self, ui: &mut Ui) {
        if self.nav_fav(
            ui,
            self.current_power(View::PowerOverview),
            View::PowerOverview,
            "Overview",
            "Superpowers Overview",
            None,
        ) {
            self.go_page(View::PowerOverview);
        }
        let new = self.companion_new();
        for (i, pages) in groups(self.power_pages()).into_iter().enumerate() {
            if pages.is_empty() {
                continue;
            }
            let name = GROUPS_MENU[i];
            if i != 0 {
                let selected = pages.iter().any(|p| self.current_power(p.0));
                let open = self.layout().map_or(true, |l| l.expanded.contains(name));
                let warn = pages
                    .iter()
                    .any(|p| self.pod_counts(p.0).is_some_and(|(r, t)| r < t));
                let (r, response) = ui
                    .allocate_exact_size(egui::vec2(ui.available_width(), u(27.)), Sense::click());
                let p = ui.painter();
                if response.hovered() || selected && !open {
                    p.rect_filled(
                        r,
                        CornerRadius::same(5),
                        if response.hovered() {
                            BG_HOVER()
                        } else {
                            BG_SELECTED()
                        },
                    );
                }
                let color = if selected {
                    PRIMARY_TEXT()
                } else {
                    TEXT_DEFAULT()
                };
                p.text(
                    r.left_center() + egui::vec2(u(10.), 0.),
                    egui::Align2::CENTER_CENTER,
                    if open { "⌄" } else { "›" },
                    FontId::proportional(z(14.)),
                    TEXT_MUTED(),
                );
                pg::label_at(
                    ui,
                    p,
                    r.left_center() + egui::vec2(u(22.), 0.),
                    name,
                    13.5,
                    color,
                    r.width() - u(62.),
                );
                p.text(
                    r.right_center() - egui::vec2(u(9.), 0.),
                    egui::Align2::RIGHT_CENTER,
                    pages.len(),
                    FontId::proportional(z(12.)),
                    TEXT_MUTED(),
                );
                if warn {
                    p.circle_filled(r.right_center() - egui::vec2(u(30.), 0.), u(3.), WARNING());
                }
                if response
                    .on_hover_text(if warn {
                        format!("{name} · Some pods are not ready")
                    } else {
                        pages.iter().map(|p| p.1).collect::<Vec<_>>().join(", ")
                    })
                    .clicked()
                {
                    if let Some(l) = self.prefs.layouts.get_mut(&self.layout_key) {
                        if open {
                            l.expanded.remove(name);
                        } else {
                            l.expanded.insert(name.into());
                        }
                        self.save();
                    }
                }
                if !open {
                    continue;
                }
            }
            for (v, label) in pages {
                let more = login::nav_new(v, new);
                let text = if i == 0 {
                    label.into()
                } else {
                    format!("    {label}")
                };
                if self.nav_fav(ui, self.current_power(v), v, &text, label, more.as_deref()) {
                    self.go_page(v);
                }
            }
            if i == 0 {
                ui.add_space(u(5.));
            }
        }
    }

    pub(super) fn power_overview(&mut self, ui: &mut Ui) {
        let pages = self.power_pages();
        self.header(ui, true, Some(format!("{} superpowers", pages.len())), true);
        let q = self.search_words();
        let last = self.layout().and_then(|l| view_from_name(&l.last_power));
        let mut go = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(u(8.));
            ui.heading("Superpowers");
            ui.label(
                RichText::new("Amber marks pods that are not ready in the selected namespaces.")
                    .color(TEXT_MUTED()),
            );
            if let Some((v, name)) = pages.iter().find(|p| {
                last.is_some_and(|v| {
                    same_page(p.0, v) || (monitoring::is_page(p.0) && monitoring::is_page(v))
                })
            }) {
                if button(ui, &format!("Resume {name}"), false, false) {
                    go = Some(*v);
                }
            }
            let mut shown = 0;
            for (i, mut group) in groups(pages).into_iter().enumerate() {
                let name = GROUPS_MENU[i];
                group.retain(|p| {
                    name.to_lowercase().contains(&q)
                        || p.1.to_lowercase().contains(&q)
                        || self.matching_product(p.0, &q).is_some()
                });
                if group.is_empty() {
                    continue;
                }
                shown += group.len();
                ui.add_space(u(10.));
                pg::panel(ui, name, "");
                let cols = ((ui.available_width() / u(240.)) as usize).clamp(1, 4);
                let width = (ui.available_width()
                    - ui.spacing().item_spacing.x * (cols - 1) as f32)
                    / cols as f32;
                for row in group.chunks(cols) {
                    ui.horizontal(|ui| {
                        for &(v, label) in row {
                            let (r, res) =
                                ui.allocate_exact_size(egui::vec2(width, u(60.)), Sense::click());
                            let p = ui.painter();
                            p.rect_filled(
                                r,
                                CornerRadius::same(7),
                                if res.hovered() {
                                    BG_HOVER()
                                } else {
                                    BG_MUTED()
                                },
                            );
                            let (status, col) = match self.pod_counts(v) {
                                Some((_, 0)) => ("No matching pods in scope".into(), TEXT_MUTED()),
                                Some((n, t)) => (
                                    format!("{n} of {t} pods ready"),
                                    if n < t { WARNING() } else { SUCCESS() },
                                ),
                                None => (summary(v).into(), TEXT_MUTED()),
                            };
                            let pos = r.left_center() + egui::vec2(u(13.), 0.);
                            pg::label_at(
                                ui,
                                p,
                                pos - egui::vec2(0., u(10.)),
                                label,
                                14.5,
                                PRIMARY_TEXT(),
                                width - u(32.),
                            );
                            pg::label_at(
                                ui,
                                p,
                                pos + egui::vec2(0., u(11.)),
                                &status,
                                12.5,
                                col,
                                width - u(26.),
                            );
                            if res.on_hover_text(label).clicked() {
                                go = Some(v);
                            }
                        }
                    });
                }
            }
            if shown == 0 {
                ui.label("No matching superpowers.");
            }
        });
        if let Some(v) = go {
            self.go_page(v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn app() -> KubedogApp {
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        a.prefs = Prefs::default();
        a.active = vec!["shop".into()];
        a.select_layout();
        a
    }
    #[test]
    fn separate_clusters_and_combinations_round_trip() {
        let mut a = app();
        a.switches_mut().insert("dex".into(), "off".into());
        a.favorites_mut().push(("Silo".into(), "S3 storage".into()));
        a.view = View::Silo;
        a.reveal_power();
        a.search = "transient-filter".into();
        let s = Session {
            view: "Silo".into(),
            ns: Some("objects".into()),
            collapsed: vec!["Workloads".into()],
            ..Default::default()
        };
        assert!(a.record_layout(&s));
        a.active.push("web".into());
        a.switch_layout();
        assert!(!a.power_off("dex") && a.search.is_empty() && a.favorites().is_empty());
        a.switches_mut().insert("vault".into(), "on".into());
        a.active.reverse();
        a.switch_layout();
        assert!(a.power_shown("vault"));
        a.active = vec!["web".into()];
        a.switch_layout();
        assert!(!a.power_shown("vault") && !a.power_off("dex"));
        a.active = vec!["shop".into()];
        a.switch_layout();
        assert_eq!(a.search, "transient-filter");
        let json = prefs_to_json(&a.prefs);
        assert!(backup::export_json(&a.prefs)["settings"].get("layouts").is_none());
        assert!(!json.to_string().contains("transient-filter"));
        let mut b = app();
        b.prefs = prefs_from_json(&json);
        assert!(b.restore_layout());
        assert_eq!(b.view, View::Silo);
        assert_eq!(b.ns_filter.as_deref(), Some("objects"));
        assert!(b.power_off("dex") && b.collapsed.contains("Workloads"));
        assert_eq!(b.favorites()[0].0, "Silo");
        assert!(b.layout().unwrap().expanded.contains("Storage"));
        assert_eq!(b.layout().unwrap().last_power, "Silo");
    }
    #[test]
    fn group_visibility_follows_switches_and_pod_status() {
        let mut a = app();
        let v = View::Op(powers::op_index("inference").unwrap());
        assert_eq!(GROUPS_MENU[category(v)], "AI & Inference");
        let pod = serde_json::json!({"metadata":{"namespace":"shop"},"spec":{"containers":[{"image":"ollama:1"}]},"status":{"phase":"Running","conditions":[{"type":"Ready","status":"False"}]}});
        a.lists.insert(
            KubedogApp::list_key("shop", Kind::Pods),
            ListState {
                items: vec![pod],
                fetched: Some(Instant::now()),
                ..Default::default()
            },
        );
        assert_eq!(a.pod_counts(v), Some((0, 1)));
        assert_eq!(a.matching_product(v, "ollama"), Some("Ollama"));
        assert!(groups(a.power_pages())[category(v)]
            .iter()
            .any(|p| p.0 == v));
        a.switches_mut().insert("inference".into(), "off".into());
        assert!(!a.power_pages().iter().any(|p| p.0 == v));
        assert_ne!(key(&["a,b".into()]), key(&["a".into(), "b".into()]));
    }
}
