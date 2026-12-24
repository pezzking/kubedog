//! Optional diagnostics in a separate, unprivileged pod.
use super::*;
use nethelp::{new_name, pod_json, Make};
use serde_json::json;

fn shell_args(ctx: &str, ns: &str, name: &str) -> Vec<String> {
    [
        "--context",
        ctx,
        "-n",
        ns,
        "exec",
        "-it",
        name,
        "-c",
        "tools",
        "--",
        "/bin/sh",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect()
}

fn eligible(pvc: &Value, uid: &str) -> bool {
    !uid.is_empty()
        && pvc["metadata"]["uid"] == uid
        && pvc["metadata"]["deletionTimestamp"].is_null()
        && pvc["status"]["phase"] == "Bound"
        && pvc["spec"]["volumeName"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
        && (pvc["spec"]["volumeMode"].is_null() || pvc["spec"]["volumeMode"] == "Filesystem")
}

fn volume_pod(sel: &Selected, name: &str, image: &str, openshift: bool) -> Value {
    let mut pod = pod_json(name, &sel.ns, image, &Make::Plain, 20, openshift);
    pod["spec"]["volumes"] =
        json!([{"name":"data","persistentVolumeClaim":{"claimName":sel.name,"readOnly":true}}]);
    pod["spec"]["containers"][0]["volumeMounts"] =
        json!([{"name":"data","mountPath":"/volume","readOnly":true}]);
    pod
}

fn measure(
    k: &Kubectl,
    sel: &Selected,
    uid: &str,
    image: &str,
    openshift: bool,
) -> Result<String, String> {
    let get = |args: &[&str]| {
        let mut a = vec![
            "--context".into(),
            sel.ctx.clone(),
            "-n".into(),
            sel.ns.clone(),
            "get".into(),
        ];
        a.extend(args.iter().map(|s| s.to_string()));
        k.run(&a)
    };
    let claims=get(&["pods","-o","jsonpath={range .items[*].spec.volumes[*]}{.persistentVolumeClaim.claimName}{\"\\n\"}{end}"])?;
    if claims.lines().any(|line| line.trim() == sel.name) {
        return Err("A pod already references this claim.".into());
    }
    let pvc: Value = serde_json::from_str(&get(&["pvc", &sel.name, "-o", "json"])?)
        .map_err(|_| "Cannot check the claim.")?;
    if !eligible(&pvc, uid) {
        return Err("The claim changed or is no longer bound.".into());
    }
    let name = new_name("usage");
    let pod = volume_pod(sel, &name, image, openshift);
    let out = nethelp::run_in_pod(
        k,
        &sel.ctx,
        &sel.ns,
        &name,
        &pod,
        &["df".into(), "-kP".into(), "/volume".into()],
        20,
    )?;
    let disk = podfiles::parse_df(&out)
        .into_iter()
        .find(|d| d.mount == "/volume")
        .ok_or("The helper did not report the mounted volume.")?;
    Ok(format!(
        "{:.1}% used · {:.2} GiB free",
        100. * disk.used / disk.size,
        disk.avail / 1073741824.
    ))
}

impl KubedogApp {
    pub(super) fn helper_shell(&mut self, ctx: &str, ns: &str, image: &str) {
        if self.demo
            || self.screenshot.is_some()
            || !self.unlocked.contains(ctx)
            || self.helper_ready(ctx).as_deref().ok() != Some(image)
            || self.tools_namespace(ctx).as_deref().ok() != Some(ns)
        {
            return;
        }
        let name = new_name("shell");
        let manifest = pod_json(&name, ns, image, &Make::Plain, 780, self.is_openshift(ctx));
        let (ctx, ns, image) = (ctx.to_owned(), ns.to_owned(), image.to_owned());
        let (tx, ui) = (self.tx.clone(), self.egui_ctx.clone());
        self.toast("Starting the tools pod…".into(), false);
        self.spawn(move |k| {
            let result = nethelp::with_pod(k, &ctx, &ns, &name, &manifest, || {
                let (session, rx) = std::sync::mpsc::channel();
                tx.send(Msg::ToolsReady {
                    ctx: ctx.clone(),
                    ns: ns.clone(),
                    name: name.clone(),
                    image,
                    session,
                })
                .map_err(|_| "Window closed.")?;
                ui.request_repaint();
                let alive = rx
                    .recv_timeout(Duration::from_secs(30))
                    .map_err(|_| "Could not open the terminal.")?;
                let began = Instant::now();
                while alive.load(std::sync::atomic::Ordering::SeqCst)
                    && began.elapsed() < Duration::from_secs(900)
                {
                    std::thread::sleep(Duration::from_millis(500));
                }
                Ok(String::new())
            });
            Msg::ToolsClosed(result)
        });
    }

    pub(super) fn attach_tools(
        &mut self,
        ctx: &str,
        ns: &str,
        name: &str,
        image: &str,
        session: std::sync::mpsc::Sender<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    ) {
        if self.demo
            || self.screenshot.is_some()
            || !self.active.iter().any(|c| c == ctx)
            || !self.unlocked.contains(ctx)
            || self.helper_ready(ctx).as_deref().ok() != Some(image)
            || self.tools_namespace(ctx).as_deref().ok() != Some(ns)
        {
            return;
        }
        let Some((program, mut args)) = self.kubectl.program() else {
            return;
        };
        args.extend(shell_args(ctx, ns, name));
        let env = self.builtin_env();
        if let Err(e) = self.term.spawn_for(
            format!("{} · {ns} · tools", ctx_label(ctx)),
            &program,
            &args,
            &env,
            None,
            &self.egui_ctx,
            ctx.to_owned(),
            None,
        ) {
            return self.toast(e, true);
        }
        if let Some(alive) = self.term.active_alive() {
            let _ = session.send(alive);
        }
    }

    pub(super) fn offer_volume_helper(&mut self, ui: &mut Ui, sel: &Selected, pvc: &Value) {
        let Some(uid) = pvc["metadata"]["uid"].as_str() else {
            return;
        };
        if !eligible(pvc, uid) || self.demo || self.screenshot.is_some() {
            return;
        }
        let Ok(image) = self.helper_ready(&sel.ctx) else {
            return;
        };
        let Some(pods) = self
            .readable_list(&sel.ctx, Kind::Pods)
            .filter(|l| l.error.is_none())
        else {
            return;
        };
        if pods
            .items
            .iter()
            .filter(|p| p["metadata"]["namespace"] == sel.ns)
            .any(|p| {
                p["spec"]["volumes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .any(|v| v["persistentVolumeClaim"]["claimName"] == sel.name)
            })
        {
            return;
        }
        if button(ui, "Measure with a read-only mount", false, false) {
            let body=format!("In {} attach {}/{} read-only to a temporary pod using {image}? This may trigger storage attachment and delay another pod. Kubedog checks for pod references again, runs df, then requests deletion. No service account token is mounted.",ctx_label(&sel.ctx),sel.ns,sel.name);
            self.request(
                Action::MeasureClaim {
                    sel: sel.clone(),
                    uid: uid.into(),
                    image,
                },
                "Measure volume usage".into(),
                body,
                "Attach read-only",
                true,
            );
        }
    }

    pub(super) fn measure_claim(&mut self, sel: Selected, uid: String, image: String) {
        if self.demo
            || self.screenshot.is_some()
            || !self.unlocked.contains(&sel.ctx)
            || self.helper_ready(&sel.ctx).ok() != Some(image.clone())
        {
            return;
        }
        let openshift = self.is_openshift(&sel.ctx);
        self.busy += 1;
        self.spawn(move |k| Msg::ActionDone {
            what: format!("Usage of {}/{}", sel.ns, sel.name),
            result: measure(k, &sel, &uid, &image, openshift),
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_bound_filesystems_and_both_mount_flags() {
        let mut pvc =
            json!({"metadata":{"uid":"u"},"status":{"phase":"Bound"},"spec":{"volumeName":"pv"}});
        assert!(eligible(&pvc, "u"));
        assert!(!eligible(&pvc, "other"));
        pvc["spec"]["volumeMode"] = json!("Block");
        assert!(!eligible(&pvc, "u"));
        pvc["spec"]["volumeMode"] = json!("Filesystem");
        pvc["status"]["phase"] = json!("Pending");
        assert!(!eligible(&pvc, "u"));
        let sel = Selected {
            ctx: "c".into(),
            ns: "shop".into(),
            name: "db".into(),
            kind: Kind::PersistentVolumeClaims,
        };
        let v = volume_pod(&sel, "test", "i:1", false);
        assert_eq!(
            v["spec"]["volumes"][0]["persistentVolumeClaim"]["readOnly"],
            true
        );
        assert_eq!(
            v["spec"]["containers"][0]["volumeMounts"][0]["readOnly"],
            true
        );
    }
    #[test]
    fn shell_is_bounded_and_unprivileged() {
        let args = shell_args("c", "shop", "tool");
        assert!(args.iter().any(|s| s == "exec"));
        let p = pod_json("tool", "shop", "i:1", &Make::Plain, 780, false);
        assert_eq!(p["spec"]["activeDeadlineSeconds"], 900);
        assert_eq!(p["spec"]["automountServiceAccountToken"], false);
        assert_eq!(
            p["spec"]["containers"][0]["securityContext"]["runAsNonRoot"],
            true
        );
        assert!(p["spec"]["hostNetwork"].is_null());
    }
}

#[test]
#[ignore]
fn claim_and_shell_in_disposable_kind() {
    let k = nethelp::tests::kind();
    let sel = Selected {
        ctx: "kind-kubedog-netlab".into(),
        kind: Kind::PersistentVolumeClaims,
        ns: "default".into(),
        name: "sample-data".into(),
    };
    let uid = std::env::var("KUBEDOG_CLAIM_UID").unwrap();
    let image = std::env::var("KUBEDOG_IMAGE").unwrap();
    let name = new_name("shell");
    let pod = pod_json(&name, &sel.ns, &image, &Make::Plain, 780, false);
    nethelp::with_pod(&k, &sel.ctx, &sel.ns, &name, &pod, || {
        let mut args = shell_args(&sel.ctx, &sel.ns, &name);
        args.retain(|a| a != "-it");
        args.extend([
            "-c".into(),
            "test ! -e /var/run/secrets/kubernetes.io/serviceaccount/token && id -u".into(),
        ]);
        let user = k.run(&args)?;
        let log = k.run(
            &[
                "--context",
                &sel.ctx,
                "-n",
                &sel.ns,
                "logs",
                &name,
                "-c",
                "tools",
            ]
            .map(String::from),
        )?;
        if user.trim() != "65534" || !log.trim().is_empty() {
            return Err("Unexpected user or shell data in logs".into());
        }
        Ok(String::new())
    })
    .unwrap();
    assert!(measure(&k, &sel, &uid, &image, false)
        .unwrap()
        .contains("% used"));
}
