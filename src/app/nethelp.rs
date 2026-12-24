//! Network Lab: helpers, for what can't be done from outside or with what a container has. Off for every
//! cluster until it's switched on for that one; then still behind the lock and a confirmation each time.
//! A helper carries a label of its own, ends by itself, and is removed; what's left is shown.

use super::face::many;
use super::nettry::Ran;
use super::ops::{ago, ns_of, obj, table, text, Item};
use super::pg::panel;
use super::podxray::Go;
use super::work::{name_of, said};
use super::*;

/// The label every helper has, and nothing else.
const LABEL: (&str, &str) = ("kubedog-helper", "netlab");
pub(super) const DEFAULT_IMAGE: &str = concat!("ghcr.io/pezzking/kubedog-helper:", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Prefs {
    pub enabled: bool,
    /// The clusters that may get helpers.
    pub on: Vec<String>,
    /// (image, tag) per cluster; under "": for all.
    pub images: HashMap<String, (String, String)>,
    fallbacks: HashMap<String, String>,
}

impl Prefs {
    pub fn json(&self) -> Value {
        serde_json::json!({"enabled": self.enabled, "on": self.on, "images": self.images, "fallbacks": self.fallbacks})
    }
    pub fn from_json(v: &Value) -> Prefs {
        let on: Vec<String> = v["on"].as_array().into_iter().flatten().filter_map(|x| x.as_str().map(String::from)).collect();
        let mut fallbacks: HashMap<String, String> = v["fallbacks"].as_object().into_iter().flatten()
            .filter_map(|(k, x)| Some((k.clone(), x.as_str()?.to_owned()))).collect();
        if let Some(old) = v["ns"].as_str().filter(|n| !n.is_empty()) {
            for ctx in &on {
                fallbacks.entry(ctx.clone()).or_insert_with(|| old.to_owned());
            }
        }
        Prefs {
            enabled: v["enabled"].as_bool().unwrap_or_else(|| v["on"].as_array().is_some_and(|a| a.iter().any(|c| c.as_str().is_some_and(|n|!n.is_empty())))),
            on,
            images: v["images"].as_object().into_iter().flatten().map(|(k, x)| (k.clone(), (text(&x[0]), text(&x[1])))).collect(),
            fallbacks,
        }
    }
    fn namespace(&self, ctx: &str, selected: Option<&str>, selected_ctx: Option<&str>, default: &str) -> Result<String, String> {
        let ns = selected.filter(|_| selected_ctx.is_none_or(|c| c == ctx))
            .or_else(|| self.fallbacks.get(ctx).map(String::as_str))
            .unwrap_or(default);
        if ns.is_empty() || ns.len() > 63 || ns.starts_with('-') || ns.ends_with('-')
            || !ns.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
            return Err("Choose a valid namespace in Settings → Helpers.".into());
        }
        Ok(ns.to_owned())
    }
}

/// Only what an image's name may hold; never something that could be taken for an option.
pub(super) fn check_image(image: &str) -> Result<(), String> {
    let ok = !image.is_empty()
        && image.len() <= 255
        && image.as_bytes()[0].is_ascii_alphanumeric()
        && image.bytes().all(|b| b.is_ascii_alphanumeric() || b"./:_-".contains(&b))
        && !image.contains("//")
        && !image.contains("..")
        // After the last slash there's no colon: the tag has a field of its own.
        && !image.rsplit('/').next().unwrap_or("").contains(':');
    if ok { Ok(()) } else { Err("Write an image without its tag, like registry.example.com/tools/kubedog-helper".into()) }
}

/// A tag, or a digest.
pub(super) fn check_tag(tag: &str) -> Result<(), String> {
    let t = tag.trim_start_matches('@');
    let digest = t.strip_prefix("sha256:").map(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit()));
    let plain = !tag.starts_with('@') && !t.is_empty() && t.len() <= 128 && !t.starts_with(['.', '-']) && t.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    if digest.unwrap_or(plain) { Ok(()) } else { Err("Write a tag like v1.2, or a digest like sha256:…".into()) }
}

/// The full name.
fn full(image: &str, tag: &str) -> Result<String, String> {
    check_image(image)?;
    check_tag(tag)?;
    let t = tag.trim_start_matches('@');
    Ok(if t.starts_with("sha256:") { format!("{image}@{t}") } else { format!("{image}:{t}") })
}

/// A full name that the cluster gave.
fn check_full(s: &str) -> Result<String, String> {
    match s.split_once('@') {
        Some((i, d)) => full(i.rsplit_once('/').filter(|(_, l)| l.contains(':')).map(|_| i.rsplit_once(':').unwrap().0).unwrap_or(i), d),
        None => {
            let (i, t) = s.rsplit_once(':').ok_or("no tag")?;
            full(i, t)
        }
    }
}

fn label_json() -> Value {
    let mut m = serde_json::Map::new();
    m.insert(LABEL.0.into(), LABEL.1.into());
    Value::Object(m)
}

/// A new name; names only have to differ.
pub(super) fn new_name(what: &str) -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
    format!("kubedog-{what}-{:x}", (t / 1000) & 0xff_ffff_ffff)
}

/// What kind of pod is made.
#[derive(Clone, PartialEq, Debug)]
pub(super) enum Make {
    /// On a node, with all its rights: for captures.
    Node(String),
    /// On a node's network, without rights.
    NodeNet(String),
    /// In a namespace, as any pod there.
    Plain,
}

/// The pod, as JSON: our label only, no token, a time limit, small.
pub(super) fn pod_json(name: &str, ns: &str, image: &str, make: &Make, secs: u64, openshift: bool) -> Value {
    let mut sec = serde_json::json!({"allowPrivilegeEscalation": false, "runAsNonRoot": true, "capabilities": {"drop": ["ALL"]}, "seccompProfile": {"type": "RuntimeDefault"}});
    // OpenShift gives a user by itself.
    if !openshift {
        sec["runAsUser"] = 65534.into();
    }
    if matches!(make, Make::Node(_)) {
        sec = serde_json::json!({"privileged": true, "runAsUser": 0});
    }
    let mut spec = serde_json::json!({
        "restartPolicy": "Never",
        "activeDeadlineSeconds": secs + 120,
        "automountServiceAccountToken": false,
        "enableServiceLinks": false,
        "terminationGracePeriodSeconds": 0,
        "containers": [{
            "name": "tools", "image": image, "command": ["sleep", (secs + 110).to_string()], "securityContext": sec,
            "resources": {"requests": {"cpu": "10m", "memory": "32Mi"}, "limits": {"cpu": "500m", "memory": "128Mi"}},
        }],
    });
    match make {
        Make::Node(n) => {
            spec["nodeName"] = n.as_str().into();
            spec["hostPID"] = true.into();
            spec["hostNetwork"] = true.into();
            spec["tolerations"] = serde_json::json!([{"operator": "Exists"}]);
        }
        Make::NodeNet(n) => {
            spec["nodeName"] = n.as_str().into();
            spec["hostNetwork"] = true.into();
            spec["dnsPolicy"] = "ClusterFirstWithHostNet".into();
            spec["tolerations"] = serde_json::json!([{"operator": "Exists"}]);
        }
        Make::Plain => {}
    }
    serde_json::json!({"apiVersion": "v1", "kind": "Pod", "metadata": {"name": name, "namespace": ns, "labels": label_json()}, "spec": spec})
}

fn strs(l: &[&str]) -> Vec<String> {
    l.iter().map(|s| s.to_string()).collect()
}

pub(super) fn waiting_problem(reason:&str)->Option<&'static str>{
    match reason {
        "ErrImagePull"|"ImagePullBackOff"=>Some("Cannot pull the helper image. Check the registry, tag and pull permissions."),
        "InvalidImageName"=>Some("Invalid helper image. Check Settings > Helpers."),
        "CreateContainerConfigError"|"CreateContainerError"=>Some("Cannot start the helper. Check the namespace policy and image configuration."),
        _=>None,
    }
}

fn wait_for_tools(k:&Kubectl,ctx:&str,ns:&str,name:&str)->Result<(),String>{
    let began=Instant::now();
    loop {
        let text=k.run(&strs(&["--context",ctx,"-n",ns,"get","pod",name,"-o","json","--request-timeout=10s"]))?;
        let p:Value=serde_json::from_str(&text).map_err(|_|"Cannot read helper status.")?;
        if pod::cond(&p,"Ready").is_some_and(|c|c["status"]=="True"){return Ok(())}
        if let Some(msg)=p["status"]["containerStatuses"][0]["state"]["waiting"]["reason"].as_str().and_then(waiting_problem){return Err(msg.into())}
        if matches!(p["status"]["phase"].as_str(),Some("Failed"|"Succeeded")){return Err("Helper exited before it was ready.".into())}
        if began.elapsed()>=Duration::from_secs(90){return Err("Helper was not ready after 90 seconds. Check scheduling and image pulls.".into())}
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Makes a pod, runs a command in it, and removes the pod whatever came of it.
pub(super) fn run_in_pod(k: &Kubectl, ctx: &str, ns: &str, name: &str, manifest: &Value, command: &[String], secs: u64) -> Result<String, String> {
    with_pod(k,ctx,ns,name,manifest,|| {
        let mut a = strs(&["--context", ctx, "-n", ns, "exec", name, "-c", "tools", "--"]);
        a.extend(command.iter().cloned());
        k.run_for(&a, Duration::from_secs(secs + 30))
    })
}

pub(super) fn with_pod(k:&Kubectl,ctx:&str,ns:&str,name:&str,manifest:&Value,run:impl FnOnce()->Result<String,String>)->Result<String,String>{
    k.run_with_input(&strs(&["--context", ctx, "create", "-f", "-"]), &manifest.to_string())?;
    let r = wait_for_tools(k,ctx,ns,name).and_then(|_|run());
    let gone = k.run(&strs(&["--context", ctx, "-n", ns, "delete", "pod", name, "--wait=false", "--ignore-not-found"]));
    match (r, gone) {
        (Err(e), Err(_)) => Err(format!("{e} Cleanup failed. Check Settings > Helpers.")),
        (Ok(_), Err(_)) => Err("The command completed but cleanup failed. Check Settings > Helpers.".into()),
        (result, Ok(_)) => result,
    }
}

/// A container in a pod that runs, on the pod's own network, and what it said. It stays listed in the pod.
pub(super) fn run_beside(k: &Kubectl, ctx: &str, ns: &str, pod: &str, user: Option<i64>, image: &str, command: &[String]) -> Result<String, String> {
    let name = new_name("test");
    let spec = serde_json::json!({"securityContext": {"allowPrivilegeEscalation": false, "runAsNonRoot": true, "runAsUser": user.filter(|u| *u > 0).unwrap_or(65534), "capabilities": {"drop": ["ALL"]}, "seccompProfile": {"type": "RuntimeDefault"}}});
    // kubectl takes this only as a file; it says nothing secret.
    let file = std::env::temp_dir().join(format!("{name}.json"));
    std::fs::write(&file, spec.to_string()).map_err(|e| e.to_string())?;
    let mut a = strs(&["--context", ctx, "-n", ns, "debug", pod, &format!("--image={image}"), &format!("--container={name}"), "--profile=restricted", "--attach=false", "--quiet", &format!("--custom={}", file.display()), "--"]);
    a.extend(command.iter().cloned());
    let r = k.run(&a);
    let _ = std::fs::remove_file(&file);
    r?;
    let began = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(700));
        let p: Value = k.run(&strs(&["--context", ctx, "-n", ns, "get", "pod", pod, "-o", "json", "--request-timeout=15s"])).and_then(|t| serde_json::from_str(&t).map_err(|e| e.to_string()))?;
        let st = p["status"]["ephemeralContainerStatuses"].as_array().into_iter().flatten().find(|c| c["name"] == name.as_str()).map(|c| c["state"].clone()).unwrap_or_default();
        if st["terminated"].is_object() {
            return k.run(&strs(&["--context", ctx, "-n", ns, "logs", pod, "-c", &name, "--request-timeout=20s"]));
        }
        let late = began.elapsed() > Duration::from_secs(100);
        let w = &st["waiting"];
        let stuck = matches!(w["reason"].as_str(), Some("ErrImagePull" | "ImagePullBackOff" | "CreateContainerConfigError" | "CreateContainerError" | "InvalidImageName"));
        if stuck || late {
            return Err(format!("the helper didn't start: {}", truncate(format!("{} {}", text(&w["reason"]), text(&w["message"])).trim(), 200)));
        }
    }
}

#[derive(Clone,Debug,PartialEq)]
pub(super) struct DnsPod { name:String,uid:String,ip:std::net::IpAddr }

fn dns_pod(p:&Value)->Option<DnsPod>{
    if ns_of(p)!="kube-system" || p["metadata"]["labels"]["k8s-app"]!="kube-dns" ||
        p["status"]["phase"]!="Running" || !p["metadata"]["deletionTimestamp"].is_null(){return None}
    let ip:std::net::IpAddr=p["status"]["podIP"].as_str()?.parse().ok()?;
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast(){return None}
    Some(DnsPod{name:name_of(p).into(),uid:p["metadata"]["uid"].as_str()?.into(),ip})
}

fn dns_result(output:&str)->Result<String,String>{
    let mut resolved=false;
    let mut times=vec![];
    for line in output.lines(){
        let line=line.trim();
        if let Some(ms)=line.strip_prefix(";; Query time: ").and_then(|v|v.split_whitespace().next()).and_then(|n|n.parse::<u64>().ok()){
            times.push(ms);
        }
        let mut words=line.split_whitespace().rev();
        if words.next().is_some_and(|s|s.parse::<std::net::IpAddr>().is_ok()) && matches!(words.next(),None|Some("A"|"AAAA")){resolved=true}
    }
    if !resolved{return Err("No address returned for kubernetes.default. Check cluster DNS and network policies.".into())}
    let timing=times.into_iter().max().map(|n|format!(" · slowest answer {n} ms")).unwrap_or_default();
    Ok(format!("Resolved kubernetes.default{timing}"))
}
fn check_dns(k:&Kubectl,ctx:&str,ns:&str,image:&str,openshift:bool,target:Option<&DnsPod>)->Result<String,String>{
    let name=new_name("test");
    let pod=pod_json(&name,ns,image,&Make::Plain,15,openshift);
    let mut args=strs(&["dig","+search","+noall","+answer","+stats","+tries=1","+time=2"]);
    if let Some(server)=target{args.push(format!("@{}",server.ip));}
    args.extend(strs(&["kubernetes.default","A","kubernetes.default","AAAA"]));
    let answer=run_in_pod(k,ctx,ns,&name,&pod,&args,15).map_err(|e|{
        if is_refusal(&e){"Access denied. Check permission to create, read, exec into and remove helper pods.".to_owned()}
        else if e.contains("Cleanup failed") || e.contains("cleanup failed"){"Helper cleanup failed. Check Settings > Helpers.".to_owned()}
        else if e.starts_with("Cannot pull") || e.starts_with("Invalid helper") || e.starts_with("Cannot start the helper"){e}
        else{"Could not run dig. Check the image, scheduling and access to cluster DNS.".to_owned()}
    })?;
    dns_result(&answer)
}

fn helper_identity(p:&Value)->Option<String>{
    let name=name_of(p);
    let valid=["kubedog-test-","kubedog-capture-","kubedog-shell-","kubedog-usage-"].iter().any(|prefix|name.strip_prefix(prefix).is_some_and(|s|!s.is_empty() && s.bytes().all(|b|b.is_ascii_hexdigit())));
    if !valid || p["metadata"]["labels"][LABEL.0]!=LABEL.1 || p["spec"]["automountServiceAccountToken"]!=false || p["spec"]["containers"][0]["name"]!="tools" || !p["metadata"]["deletionTimestamp"].is_null(){return None}
    p["metadata"]["uid"].as_str().filter(|v|!v.is_empty()).map(String::from)
}

impl KubedogApp {
    pub(super) fn helpers_on(&self, ctx: &str) -> bool {
        self.prefs.netlab.enabled && !self.power_off("netlab") && self.prefs.netlab.on.iter().any(|c| c == ctx)
    }

    pub(super) fn is_openshift(&self, ctx: &str) -> bool {
        self.lists.get(&Self::list_key(ctx, Kind::CustomResourceDefinitions)).map(|l| l.items.iter().any(|o| o["metadata"]["name"] == "clusterversions.config.openshift.io")).unwrap_or(false)
    }

    /// The cluster's own tools image, on OpenShift.
    pub(super) fn ask_tools(&mut self) {
        for c in self.active.clone() {
            if self.helpers_on(&c) && self.is_openshift(&c) {
                let a = strs(&["--context", &c, "-n", "openshift", "get", "imagestreamtags.image.openshift.io", "tools:latest", "-o", "json", "--request-timeout=15s"]);
                self.ask(&format!("nettools|{c}"), 3600, false, move |k| {
                    let v: Value = serde_json::from_str(&k.run(&a)?).map_err(|e| e.to_string())?;
                    Ok(Value::String(text(&v["image"]["dockerImageReference"])).to_string())
                });
            }
        }
    }

    /// The image a helper in this cluster runs: filled in for it, for all, the cluster's own, or ours.
    pub(super) fn helper_image(&self, ctx: &str) -> Result<String, String> {
        for k in [ctx, ""] {
            if let Some((i, t)) = self.prefs.netlab.images.get(k).filter(|x| !x.0.is_empty()) {
                return full(i, if !t.is_empty() { t } else if i == "nicolaka/netshoot" { "v0.13" } else { env!("CARGO_PKG_VERSION") }).map_err(|e| format!("The image in Settings: {e}"));
            }
        }
        if self.is_openshift(ctx) {
            return match self.answer(&format!("nettools|{ctx}")) {
                Some(Ok(v)) => check_full(v.as_str().unwrap_or("")).map_err(|_| "The cluster's own tools image isn't known: fill in an image in Settings > Helpers.".into()),
                Some(Err(_)) => Err("The cluster's own tools image can't be read: fill in an image in Settings > Helpers.".into()),
                None => Err("Still looking for the cluster's own tools image.".into()),
            };
        }
        Ok(DEFAULT_IMAGE.into())
    }

    /// Why a helper can't be used here, or the image it would run.
    pub(super) fn helper_ready(&self, ctx: &str) -> Result<String, String> {
        if !self.helpers_on(ctx) {
            return Err("Helpers are off for this cluster: switch them on in Settings > Helpers.".into());
        }
        self.helper_image(ctx)
    }

    pub(super) fn note_run(&mut self, ctx: &str, what: String, place: String) {
        self.netlab.tries.ran.push(Ran { at: kube::now_secs(), ctx: ctx.into(), what, place });
    }

    pub(super) fn start_helper_dns(&mut self,ctx:&str,ns:&str,image:&str,target:Option<DnsPod>){
        if let Some(server)=&target{
            let current=self.readable_list(ctx,Kind::Pods).filter(|l|l.error.is_none()).and_then(|l|l.named("kube-system",&server.name)).and_then(dns_pod);
            if current.as_ref()!=Some(server){return self.toast("DNS pod changed. Review the test again.".into(),true)}
        }
        if self.demo || self.screenshot.is_some() || !self.unlocked.contains(ctx) || self.helper_ready(ctx).as_deref().ok()!=Some(image) || self.tools_namespace(ctx).as_deref().ok()!=Some(ns){return}
        let openshift=self.is_openshift(ctx);
        let (ctx,ns,image)=(ctx.to_string(),ns.to_string(),image.to_string());
        self.busy+=1;
        self.spawn(move|k|Msg::ActionDone{what:target.as_ref().map(|p|format!("DNS via {}",p.name)).unwrap_or_else(||"Cluster DNS".into()),result:check_dns(k,&ctx,&ns,&image,openshift,target.as_ref())});
    }

    pub(super) fn remove_helpers(&mut self,ctx:&str,pods:&[(String,String,String)]){
        if !self.unlocked.contains(ctx) || self.demo || self.screenshot.is_some(){return}
        let Some(list)=self.readable_list(ctx,Kind::Pods).filter(|l|l.error.is_none()) else{return};
        let items:Vec<_>=pods.iter().filter(|(ns,name,uid)|{
            list.named(ns,name).is_some_and(|p|helper_identity(p).as_ref()==Some(uid))
        }).map(|(ns,name,_)|(ctx.to_owned(),ns.clone(),name.clone())).collect();
        if items.len()!=pods.len() || items.is_empty(){return self.toast("Helper list changed. Review it again.".into(),true)}
        let calls=picks::calls(picks::Verb::Delete,"pods",ctx,&items);
        self.busy+=1;
        self.spawn(move|k|Msg::ActionDone{what:"Removing helper pods".into(),result:picks::run_calls(k,&calls)});
    }

    /// Helpers that are still there.
    pub(super) fn leftovers(&mut self, ui: &mut Ui) -> Option<Go> {
        let now = kube::now_secs();
        let mut l: Vec<Item> = vec![];
        let mut groups=std::collections::BTreeMap::new();
        for c in self.active.iter().filter(|c|self.ctx_shown(c)){
            let Some(list)=self.readable_list(c,Kind::Pods).filter(|l|l.error.is_none()) else{continue};
            for p in list.items.iter().filter(|p|self.ns_ok(ns_of(p))){
                let Some(uid)=helper_identity(p) else{continue};
                let over=matches!(p["status"]["phase"].as_str(),Some("Succeeded"|"Failed"));
                l.push(Item::new(if over{Tone::Muted}else{Tone::Warning},vec![format!("{}/{}",ns_of(p),name_of(p)),if over{"Ended".into()}else{"Still active".into()},text(&p["spec"]["nodeName"]),ago(now,pod::time_of(&p["metadata"]["creationTimestamp"])),ctx_label(c)]).go(Some(obj(c,Kind::Pods,ns_of(p),name_of(p)))));
                groups.entry(c.clone()).or_insert_with(Vec::new).push((ns_of(p).to_owned(),name_of(p).to_owned(),uid));
            }
        }
        if l.is_empty(){return None}
        let go=table(ui,&format!("Helpers still listed ({})",l.len()),"Removing a running helper interrupts its test.",&[("Pod",0.36),("State",0.2),("Node",0.18),("Made",0.12),("Cluster",0.14)],&l,20,"");
        for (ctx,pods) in groups{
            if button(ui,&format!("Remove all listed helpers in {} ({})",ctx_label(&ctx),pods.len()),false,false) && self.screenshot.is_none(){
                let names=pods.iter().map(|(ns,n,_)|format!("{ns}/{n}")).collect::<Vec<_>>().join("\n");
                let body=format!("Remove these helper pods from {}? Running tests will stop.\n{names}",ctx_label(&ctx));
                self.request(Action::RemoveHelpers{ctx,pods},"Remove helper pods".into(),body,"Remove",true);
            }
        }
        ui.add_space(10.0);
        go
    }

    /// Settings > Helpers.
    pub(super) fn settings_netlab(&mut self, ui: &mut Ui) {
        settings::title(ui, "Helpers", "Temporary diagnostic tools for selected clusters. Each run requires confirmation.");
        if let Some(go)=self.leftovers(ui){self.go_to(go);return}
        if ui.checkbox(&mut self.prefs.netlab.enabled,"Allow helpers in selected clusters").changed() {
            self.save();
            if self.prefs.netlab.enabled { self.ask_tools(); }
        }
        if !self.prefs.netlab.enabled {
            said(ui, "Helpers are off. Saved cluster and image choices are kept.", TEXT_MUTED());
            return;
        }
        said(ui, "Network overviews and tests from this computer work without helpers. For in-cluster tests, choose where Kubedog may create a temporary pod or container.", TEXT_SUBTLE());
        ui.add_space(8.0);
        let mut changed = false;
        let mut names: Vec<String> = self.active.clone();
        for c in &self.prefs.netlab.on {
            if !names.contains(c) {
                names.push(c.clone());
            }
        }
        card(ui, |ui| {
            panel(ui, "Helpers may be used in", if names.is_empty() { "open a cluster to see it here" } else { "Cluster locks still apply" });
            for c in &names {
                let mut on = self.prefs.netlab.on.contains(c);
                if ui.checkbox(&mut on, ctx_label(c)).changed() {
                    self.prefs.netlab.on.retain(|x| x != c);
                    if on {
                        self.prefs.netlab.on.push(c.clone());
                    }
                    changed = true;
                }
            }
        });
        ui.add_space(8.0);
        let mut errors: Vec<String> = vec![];
        card(ui, |ui| {
            panel(ui, "Image", "Leave blank to use the default");
            said(ui, &format!("Kubernetes uses {DEFAULT_IMAGE}. OpenShift uses its own tools image."), TEXT_MUTED());
            let rows: Vec<(String, String)> = std::iter::once((String::new(), "All clusters".to_string())).chain(names.iter().filter(|c| self.prefs.netlab.on.contains(c)).map(|c| (c.clone(), ctx_label(c)))).collect();
            for (key, label) in rows {
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(egui::vec2(u(150.0), u(26.0)), Layout::left_to_right(Align::Center), |ui| {
                        ui.set_min_width(u(150.0));
                        ui.add(egui::Label::new(RichText::new(&label).size(z(13.0)).color(TEXT_MUTED())).truncate());
                    });
                    let mut v = self.prefs.netlab.images.get(&key).cloned().unwrap_or_default();
                    let a = ui.add(egui::TextEdit::singleline(&mut v.0).hint_text("image").desired_width(u(330.0)));
                    let b = ui.add(egui::TextEdit::singleline(&mut v.1).hint_text("tag or digest").desired_width(u(170.0)));
                    if a.changed() || b.changed() {
                        v = (v.0.trim().to_string(), v.1.trim().to_string());
                        if v.0.is_empty() && v.1.is_empty() {
                            self.prefs.netlab.images.remove(&key);
                        } else {
                            self.prefs.netlab.images.insert(key.clone(), v.clone());
                        }
                    }
                    changed |= a.lost_focus() || b.lost_focus();
                    if !v.0.is_empty() {
                        if let Err(e) = check_image(&v.0).and_then(|_| if v.1.is_empty() { Ok(()) } else { check_tag(&v.1) }) {
                            errors.push(format!("{label}: {e}"));
                        } else if v.1 == "latest" {
                            errors.push(format!("{label}: “latest” can be another image tomorrow. A fixed tag or a digest is safer."));
                        }
                    }
                });
            }
            for e in &errors {
                said(ui, e, WARNING());
            }
            for c in names.iter().filter(|c| self.prefs.netlab.on.contains(c)) {
                said(ui, &match self.helper_image(c) { Ok(i) => format!("{}: uses {i}", ctx_label(c)), Err(e) => format!("{}: {e}", ctx_label(c)) }, TEXT_PLACEHOLDER());
            }
            said(ui, "A blank tag on a custom mirror uses the Kubedog version. The cluster pulls the image after confirmation.", TEXT_PLACEHOLDER());
        });
        ui.add_space(8.0);
        card(ui, |ui| {
            panel(ui, "Helper namespaces", "Automatic");
            said(ui, "Pod and volume tools run in the target namespace. Network tests use the source namespace.", TEXT_MUTED());
            said(ui, "DNS and shell use the selected namespace. With all or several selected, they use the fallback. Node helpers always use the fallback.", TEXT_MUTED());
            for c in &names {
                if !self.prefs.netlab.on.contains(c) { continue; }
                let default = self.default_ns(c);
                let mut value = self.prefs.netlab.fallbacks.get(c).cloned().unwrap_or_default();
                ui.push_id(c, |ui| ui.horizontal_wrapped(|ui| {
                    ui.label(format!("{} fallback", ctx_label(c)));
                    let r = ui.add(egui::TextEdit::singleline(&mut value).hint_text(&default).desired_width(u(180.0)));
                    if r.changed() {
                        if value.is_empty() {
                            self.prefs.netlab.fallbacks.remove(c);
                        } else {
                            self.prefs.netlab.fallbacks.insert(c.clone(), value);
                        }
                    }
                    changed |= r.lost_focus();
                    match self.node_namespace(c) {
                        Err(e) => said(ui, &e, WARNING()),
                        Ok(_) => if let Ok(ns) = self.tools_namespace(c) {
                            said(ui, &format!("DNS and shell → {ns}"), TEXT_MUTED());
                        },
                    }
                }));
            }
        });
        for c in names.iter().filter(|c|self.active.contains(c)).cloned().collect::<Vec<_>>(){
            let Ok(image)=self.helper_ready(&c) else{continue};
            let Ok(ns) = self.tools_namespace(&c) else { continue };
            let mut targets=vec![None];
            if let Some(list)=self.readable_list(&c,Kind::Pods).filter(|l|l.error.is_none()){
                targets.extend(list.items.iter().filter_map(dns_pod).map(Some));
            }
            ui.horizontal_wrapped(|ui|{
                if button(ui,&format!("Tools shell · {}",ctx_label(&c)),false,false) && self.screenshot.is_none() {
                    let body=format!("Open the built-in terminal with a shell in a new pod in {ns} on {} with {image}? It can reach services available to that namespace. No service account token or node privileges. Exit to remove it. It stops after 15 minutes.",ctx_label(&c));
                    self.request(Action::HelperShell{ctx:c.clone(),ns:ns.clone(),image:image.clone()},"Open tools shell".into(),body,"Start shell",true);
                }
                for target in targets{
                    let via=target.as_ref().map(|p|format!("{} ({})",p.name,p.ip)).unwrap_or_else(||"cluster resolver".into());
                    if button(ui,&format!("Test DNS · {} · {via}",ctx_label(&c)),false,false) && self.screenshot.is_none() {
                        let body=format!("In {} create a temporary pod in {} using {}. Query kubernetes.default (A and AAAA) through {via} for up to 15 seconds, then delete the pod. No service account token is mounted.",ctx_label(&c),ns,image);
                        self.request(Action::HelperDns{ctx:c.clone(),ns:ns.clone(),image:image.clone(),target},"Test cluster DNS".into(),body,"Run",false);
                    }
                }
            });
        }
        if changed {
            self.save();
            self.ask_tools();
        }
    }

    pub(super) fn node_namespace(&self, ctx: &str) -> Result<String, String> {
        self.prefs.netlab.namespace(ctx, None, None, &self.default_ns(ctx))
    }

    pub(super) fn tools_namespace(&self, ctx: &str) -> Result<String, String> {
        let selected = self.ns_filter.as_deref().filter(|_| self.ns_multi.is_empty());
        self.prefs.netlab.namespace(ctx, selected, self.ns_ctx.as_deref(), &self.default_ns(ctx))
    }
}

/// What a helper is made of, in a sentence for the confirmation.
pub(super) fn in_words(make: &Make, image: &str, secs: u64, ns: &str, control: bool) -> String {
    let t = many((secs + 120) as i64, "second");
    match make {
        Make::Node(n) => format!("This makes a pod with all rights on node “{n}” (privileged, the node's network and processes) in namespace “{ns}”, from image {image}. It's removed afterwards, and ends by itself after {t}.{}", if control { " This is a control plane node." } else { "" }),
        Make::NodeNet(n) => format!("This makes a pod on the network of node “{n}”, without rights, in namespace “{ns}”, from image {image}. It's removed afterwards, and ends by itself after {t}.{}", if control { " This is a control plane node." } else { "" }),
        Make::Plain => format!("This makes a pod in namespace “{ns}”, without rights and without an app's labels, from image {image}. It's removed afterwards, and ends by itself after {t}."),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    #[test]
    fn dns_accepts_addresses_only(){
        assert!(dns_result("192.0.2.1").is_ok());
        assert!(dns_result("2001:db8::1").is_ok());
        assert!(dns_result(";; connection timed out").is_err());
        assert!(dns_result("").is_err());
        assert!(dns_result(";; SERVER: 192.0.2.1").is_err());
        assert!(dns_result("example.com. 30 IN A 192.0.2.1\n;; Query time: 23 msec").unwrap().contains("23 ms"));
        assert!(dns_pod(&serde_json::json!({"metadata":{"namespace":"shop","labels":{"k8s-app":"kube-dns"}}})).is_none());
    }
    #[test]
    #[ignore]
    fn dns_in_disposable_kind(){
        let k=kind();
        let image=std::env::var("KUBEDOG_IMAGE").unwrap();
        let ctx="kind-kubedog-netlab";
        let pods:Value=serde_json::from_str(&k.run(&strs(&["--context",ctx,"-n","kube-system","get","pods","-l","k8s-app=kube-dns","-o","json"])).unwrap()).unwrap();
        let servers:Vec<_>=pods["items"].as_array().unwrap().iter().filter_map(dns_pod).collect();
        assert!(!servers.is_empty());
        for target in std::iter::once(None).chain(servers.iter().map(Some)){
            let answer=check_dns(&k,ctx,"default",&image,false,target).unwrap();
            assert!(answer.contains("ms"));
        }
    }
    #[test]
    fn helper_cleanup_is_scoped(){
        let mut p=pod_json("kubedog-test-abc","shop","example.com/tools:1",&Make::Plain,10,false);
        assert!(helper_identity(&p).is_none());
        p["metadata"]["uid"]="one".into();
        assert_eq!(helper_identity(&p).as_deref(),Some("one"));
        p["metadata"]["name"]="web-1".into();
        assert!(helper_identity(&p).is_none());
    }
    #[test]
    fn images() {
        assert_eq!(check_full(DEFAULT_IMAGE).unwrap(), full("ghcr.io/pezzking/kubedog-helper", env!("CARGO_PKG_VERSION")).unwrap());
        assert_eq!(full("nicolaka/netshoot", "v0.13").unwrap(), "nicolaka/netshoot:v0.13");
        let d = format!("sha256:{}", "a".repeat(64));
        assert_eq!(full("registry.example.com:5000/tools/net", &d).unwrap(), format!("registry.example.com:5000/tools/net@{d}"));
        assert_eq!(full("x", &format!("@{d}")).unwrap(), format!("x@{d}"));
        for (i, t) in [("", "v1"), ("--image=x", "v1"), ("a b", "v1"), ("x:v1", "v2"), ("x;rm", "v1"), ("x\n", "v1"), ("../x", "v1"), ("x//y", "v1"), ("x", ""), ("x", "-v1"), ("x", "v 1"), ("x", "sha256:abc"), ("x", "@v1"), ("x", "v1,y"), ("x$(id)", "v1")] {
            assert!(full(i, t).is_err(), "{i} {t}");
        }
        assert!(check_full(&format!("quay.io/okd/content@{d}")).is_ok());
        assert!(check_full("registry.example.com:5000/a/b:v1").is_ok());
        assert!(check_full("--x@y").is_err() && check_full("").is_err());
    }

    #[test]
    fn what_is_made() {
        for make in [Make::Node("worker-1".into()), Make::NodeNet("worker-1".into()), Make::Plain] {
            for os in [true, false] {
                let p = pod_json("n", "ns", "img:1", &make, 30, os);
                // Our label only, no token, and an end of its own.
                assert_eq!(p["metadata"]["labels"], serde_json::json!({"kubedog-helper": "netlab"}));
                assert_eq!(p["spec"]["automountServiceAccountToken"], false);
                assert_eq!(p["spec"]["activeDeadlineSeconds"], 150);
                assert_eq!(p["spec"]["containers"][0]["command"], serde_json::json!(["sleep", "140"]));
                assert_eq!(p["spec"]["restartPolicy"], "Never");
                let s = &p["spec"]["containers"][0]["securityContext"];
                // Rights only for captures.
                assert_eq!(s["privileged"] == true, matches!(make, Make::Node(_)));
                assert_eq!(p["spec"]["hostPID"] == true, matches!(make, Make::Node(_)));
                assert_eq!(p["spec"]["hostNetwork"] == true, make != Make::Plain);
                assert_eq!(p["spec"]["nodeName"].is_string(), make != Make::Plain);
                if make == Make::Plain {
                    assert_eq!(s["runAsUser"].is_null(), os);
                    assert_eq!(s["capabilities"]["drop"][0], "ALL");
                }
            }
        }
        assert!(in_words(&Make::Node("m".into()), "i:1", 30, "default", true).contains("control plane"));
        assert!(new_name("x").starts_with("kubedog-x-"));
    }

    #[test]
    fn kept() {
        let p = Prefs { enabled:true, on: vec!["a".into()], images: [("a".to_string(), ("x".to_string(), "v1".to_string()))].into(), fallbacks: [("a".into(), "tools".into())].into() };
        assert_eq!(Prefs::from_json(&p.json()), p);
        assert_eq!(Prefs::from_json(&Value::Null), Prefs::default());
        // Nothing is on by itself.
        assert!(waiting_problem("ImagePullBackOff").is_some() && waiting_problem("ContainerCreating").is_none());
        assert!(Prefs::default().on.is_empty());
        assert!(Prefs::from_json(&serde_json::json!({"on":["shop"]})).enabled);
        assert!(!Prefs::from_json(&serde_json::json!({"enabled":false,"on":["shop"]})).enabled);
    }

    #[test]
    fn namespace_selection_is_scoped_to_the_cluster() {
        let mut p = Prefs::from_json(&serde_json::json!({"on":["a","b"],"ns":"tools"}));
        p.fallbacks.insert("b".into(), "diagnostics".into());
        let p = Prefs::from_json(&p.json());
        let pick = |ctx, selected, owner| p.namespace(ctx, selected, owner, "team").unwrap();
        assert_eq!(pick("a", Some("shop"), Some("a")), "shop");
        assert_eq!(pick("a", None, None), "tools");
        assert_eq!(pick("b", Some("shop"), Some("a")), "diagnostics");
        assert_eq!(pick("b", Some("shop"), None), "shop");
        assert_eq!(pick("c", None, None), "team");
        for bad in ["", "-n", "bad name", "a-", "a.b", &"x".repeat(64)] {
            assert!(p.namespace("a", Some(bad), None, "default").is_err());
        }
    }

    /// The throwaway cluster, and nothing else.
    pub(in crate::app) fn kind() -> Kubectl {
        // The computer's own kubectl (tests don't find it by themselves), with the throwaway cluster's own file.
        let k = Kubectl { bin: kube::find_program("kubectl"), kubeconfig: Some(std::env::var("KUBEDOG_KIND").unwrap()), ..Kubectl::detect() };
        let server = k.run(&strs(&["--context", "kind-kubedog-netlab", "config", "view", "--minify", "-o", "jsonpath={.clusters[0].cluster.server}"])).unwrap();
        assert!(server.starts_with("https://127.0.0.1:"), "{server}");
        k
    }
}
