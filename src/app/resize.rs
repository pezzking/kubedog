//! Asking for more room for a persistent volume claim: the dialog's checks, its suggestions and the kubectl
//! arguments. Volumes only grow, and only when their storage class allows it.

use super::*;

const GI: f64 = 1073741824.0;
const MI: f64 = 1048576.0;

/// A size as typed ("20Gi", "500 Mi", "1.5Ti"), as Kubernetes wants it and in bytes. A unit is needed: a bare
/// number would be bytes, which is never what's meant.
pub(super) fn typed(t: &str) -> Result<(String, f64), String> {
    let q: String = t.chars().filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return Err("Type a size, like 20Gi.".into());
    }
    let unit = ["Mi", "Gi", "Ti", "Pi", "M", "G", "T", "P"].into_iter().find(|u| q.ends_with(u)).ok_or("Add a unit: Mi, Gi or Ti (like 20Gi).")?;
    let n = &q[..q.len() - unit.len()];
    let ok = !n.is_empty() && n.chars().all(|c| c.is_ascii_digit() || c == '.') && n.matches('.').count() <= 1 && !n.starts_with('.') && !n.ends_with('.');
    if !ok || n.parse::<f64>().map(|x| x <= 0.0).unwrap_or(true) {
        return Err("That isn't a size: a number and a unit, like 20Gi.".into());
    }
    let b = resources::mem_bytes(&q);
    Ok((q, b))
}

/// Whether the typed size can be asked for: bigger than what's asked now.
pub(super) fn check(t: &str, now: &str) -> Result<String, String> {
    let (q, b) = typed(t)?;
    let cur = resources::mem_bytes(now);
    if b <= cur {
        return Err(format!("It has to be more than {now}: a volume can't be made smaller."));
    }
    Ok(q)
}

/// A size this much bigger, rounded up to whole Gi (Mi under 1 Gi).
pub(super) fn bigger(now: &str, times: f64) -> String {
    let b = resources::mem_bytes(now) * times;
    if b >= GI {
        format!("{}Gi", (b / GI - 1e-9).ceil() as u64)
    } else {
        format!("{}Mi", (b / MI - 1e-9).ceil().max(1.0) as u64)
    }
}

/// kubectl's arguments for asking for a size. `size` comes from `check`.
pub(super) fn args(sel: &Selected, size: &str) -> Vec<String> {
    let patch = serde_json::json!({"spec": {"resources": {"requests": {"storage": size}}}}).to_string();
    let mut a: Vec<String> = ["--context", &sel.ctx, "patch", sel.kind.resource(), &sel.name, "--type", "merge", "-p", &patch].iter().map(|s| s.to_string()).collect();
    a.extend(sel.ns_args());
    a
}

impl KubedogApp {
    /// Opens the dialog for a claim (from its page or its row).
    pub(super) fn ask_resize(&mut self, sel: &Selected) {
        if self.demo {
            self.toast("Demo data: actions are turned off.".into(), true);
            return;
        }
        if !self.unlocked.contains(&sel.ctx) {
            self.dialog = Some(Dialog::Protected { ctx: sel.ctx.clone() });
            return;
        }
        // The storage class says whether it can grow: read them when they aren't (from the list's row menu).
        if !self.lists.contains_key(&Self::list_key(&sel.ctx, Kind::StorageClasses)) {
            self.fetch_list(&sel.ctx, Kind::StorageClasses);
        }
        match self.resize_dialog(sel) {
            Some(d) => self.dialog = Some(d),
            None => self.toast("This claim isn't read yet.".into(), true),
        }
    }

    /// Whether a storage class lets its volumes grow. Not read, or not allowed to read: not known.
    pub(super) fn can_grow(&self, ctx: &str, class: &str) -> Option<bool> {
        self.refs(ctx, Kind::StorageClasses, "").and_then(|l| l.into_iter().find(|x| work::name_of(x) == class).map(|sc| sc["allowVolumeExpansion"] == true))
    }

    /// The dialog as it opens, from what's read of the claim. (A picture shows it with KUBEDOG_SHOT_RESIZE=1.)
    pub(super) fn resize_dialog(&self, sel: &Selected) -> Option<Dialog> {
        let o = self.object_of(sel)?;
        let now = o["spec"]["resources"]["requests"]["storage"].as_str().unwrap_or("").to_string();
        let class = o["spec"]["storageClassName"].as_str().unwrap_or("").to_string();
        // Not read, or not allowed to read: not known.
        let grow = self.can_grow(&sel.ctx, &class);
        let full = self.claim_usage(&sel.ctx, &sel.ns, &sel.name).map(|x| format!("{:.0}% full", x.used / x.capacity.max(1.0) * 100.0));
        let size = if now.is_empty() { String::new() } else { bigger(&now, 1.5) };
        Some(Dialog::Resize { sel: sel.clone(), now, size, grow, class, full })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_as_typed() {
        assert_eq!(typed("20Gi").unwrap().0, "20Gi");
        assert_eq!(typed(" 500 Mi ").unwrap(), ("500Mi".to_string(), 500.0 * MI));
        assert_eq!(typed("1.5Ti").unwrap().0, "1.5Ti");
        for bad in ["", "20", "Gi", "-5Gi", "0Gi", "1..5Gi", ".5Gi", "5.Gi", "20Gi; rm", "20gi", "1e3Gi", "20Ki", "5m"] {
            assert!(typed(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_bigger() {
        assert_eq!(check("20Gi", "10Gi"), Ok("20Gi".into()));
        assert!(check("10Gi", "10Gi").unwrap_err().contains("can't be made smaller"));
        assert!(check("5Gi", "10Gi").is_err());
        assert!(check("10G", "10Gi").is_err(), "10 G is less than 10 Gi");
        assert_eq!(check("1Ti", "500Gi"), Ok("1Ti".into()));
    }

    #[test]
    fn suggestions() {
        assert_eq!(bigger("10Gi", 1.25), "13Gi");
        assert_eq!(bigger("10Gi", 1.5), "15Gi");
        assert_eq!(bigger("10Gi", 2.0), "20Gi");
        assert_eq!(bigger("500Mi", 1.5), "750Mi");
        assert_eq!(bigger("800Mi", 2.0), "2Gi");
        assert_eq!(bigger("10G", 1.5), "14Gi");
        // Always more than now.
        for now in ["1Gi", "3Gi", "10G", "100Mi", "1Ti"] {
            for t in [1.25, 1.5, 2.0] {
                assert!(check(&bigger(now, t), now).is_ok(), "{now} x {t}");
            }
        }
    }

    #[test]
    fn what_kubectl_gets() {
        let sel = Selected { ctx: "shop".into(), kind: Kind::PersistentVolumeClaims, ns: "db".into(), name: "data-db-0".into() };
        assert_eq!(args(&sel, "20Gi"), ["--context", "shop", "patch", "persistentvolumeclaims", "data-db-0", "--type", "merge", "-p", r#"{"spec":{"resources":{"requests":{"storage":"20Gi"}}}}"#, "-n", "db"]);
    }
}
