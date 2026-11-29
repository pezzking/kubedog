//! Secrets without their values: the list asks kubectl for names, types and key names only; one secret's values are read when its page is opened.

use super::*;
use ops::{ns_of, text};
use work::name_of;

/// What kubectl prints for the list of secrets: one line each, tabs between the parts. A key gives its name and how
/// long its (base64) value is, never the value.
const LIST: &str = "go-template={{range .items}}{{.metadata.namespace}}{{\"\\t\"}}{{.metadata.name}}{{\"\\t\"}}{{.type}}{{\"\\t\"}}{{.metadata.creationTimestamp}}{{\"\\t\"}}{{.metadata.resourceVersion}}{{\"\\t\"}}{{if .metadata.ownerReferences}}owned{{end}}{{\"\\t\"}}{{if .immutable}}immutable{{end}}{{\"\\t\"}}{{range $k, $v := .data}}{{$k}}={{if $v}}{{len $v}}{{else}}0{{end}},{{end}}{{\"\\t\"}}{{range $k, $v := .metadata.labels}}{{$k}}={{$v}},{{end}}{{\"\\n\"}}{{end}}";

/// How kubectl is asked to print a list of this kind.
pub(super) fn output(kind: Kind) -> [String; 2] {
    ["-o".into(), if kind == Kind::Secrets { LIST.into() } else { "json".into() }]
}

/// The objects in kubectl's answer to a list asked with `output`.
pub(super) fn items(kind: Kind, text: &str) -> Result<Vec<Value>, String> {
    if kind == Kind::Secrets {
        let l = listed(text);
        // Something came, and none of it is a line of the list: say so, rather than show no secrets.
        if l.is_empty() && !text.trim().is_empty() {
            return Err("kubectl's list of secrets can't be read".into());
        }
        Ok(l)
    } else {
        kube::parse_items(text)
    }
}

/// From the lines of `LIST` to objects. They hold no `data`: the key names and sizes are under `keys`, so nothing that
/// looks for values finds any.
fn listed(text: &str) -> Vec<Value> {
    let pairs = |t: &str| -> Vec<(String, String)> { t.split(',').filter_map(|p| p.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect() };
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() < 9 || f[1].is_empty() {
                return None;
            }
            let keys: serde_json::Map<String, Value> = pairs(f[7]).into_iter().map(|(k, n)| (k, Value::from(n.parse::<u64>().unwrap_or(0) * 3 / 4))).collect();
            let labels: serde_json::Map<String, Value> = pairs(f[8]).into_iter().map(|(k, v)| (k, Value::String(v))).collect();
            let mut md = serde_json::json!({"namespace": f[0], "name": f[1], "creationTimestamp": f[3], "resourceVersion": f[4]});
            if !labels.is_empty() {
                md["labels"] = Value::Object(labels);
            }
            if f[5] == "owned" {
                md["ownerReferences"] = serde_json::json!([{}]);
            }
            Some(serde_json::json!({"metadata": md, "type": f[2], "immutable": f[6] == "immutable", "keys": keys}))
        })
        .collect()
}

/// How kubectl is told to save changed keys. The patch can hold a secret's values, so it goes on kubectl's input, not
/// on its command line where other programs can read it. Windows has no name for "the input" that kubectl can open:
/// there the patch is still an argument.
pub(super) fn patch_args(ctx: &str, resource: &str, name: &str, ns: Vec<String>, patch: &str, windows: bool) -> (Vec<String>, Option<String>) {
    let mut a: Vec<String> = ["--context", ctx, "patch", resource, name, "--type", "merge"].iter().map(|s| s.to_string()).collect();
    let input = if windows {
        a.extend(["-p".to_string(), patch.to_string()]);
        None
    } else {
        a.extend(["--patch-file".to_string(), "/dev/stdin".to_string()]);
        Some(patch.to_string())
    };
    a.extend(ns);
    (a, input)
}

/// The rows the editor starts with: every key with its value in plain text. None for a secret that's only listed:
/// its values aren't here, and saving empty ones would wipe the real ones.
pub(super) fn rows_to_edit(o: &Value, secret: bool) -> Option<Vec<(String, String)>> {
    if resources::listed_keys(o).is_some() {
        return None;
    }
    let plain = |raw: &str| if secret { b64_decode(raw).and_then(|b| String::from_utf8(b).ok()).unwrap_or_default() } else { raw.to_string() };
    Some(o["data"].as_object().into_iter().flatten().map(|(k, v)| (k.clone(), plain(v.as_str().unwrap_or("")))).collect())
}

/// The one secret whose page is open.
#[derive(Default)]
pub(super) struct Open {
    /// Which one (`Selected::key`); empty when none.
    pub key: String,
    /// The version in the list when it was asked for: a newer one in the list means read again.
    rv: String,
    pub loading: bool,
    /// The whole secret, or why it couldn't be read.
    pub got: Option<Result<Value, String>>,
}

impl KubedogApp {
    /// Reads the secret whose page is open, once, and again when the list shows it has changed.
    pub(super) fn secret_read(&mut self, sel: &Selected) {
        if self.demo || sel.kind != Kind::Secrets {
            return;
        }
        let Some(rv) = self.lists.get(&Self::list_key(&sel.ctx, Kind::Secrets)).and_then(|l| l.items.iter().find(|o| name_of(o) == sel.name && ns_of(o) == sel.ns)).map(|o| text(&o["metadata"]["resourceVersion"])) else { return };
        let key = sel.key();
        let o = &mut self.secret_open;
        if o.key == key && (o.loading || o.rv == rv) {
            return;
        }
        if o.key != key {
            o.got = None;
        }
        (o.key, o.rv, o.loading) = (key.clone(), rv, true);
        let args: Vec<String> = ["--context", &sel.ctx, "-n", &sel.ns, "get", "secret", &sel.name, "-o", "json", &format!("--request-timeout={}", kube::REQUEST_TIMEOUT)].iter().map(|s| s.to_string()).collect();
        self.spawn(move |k| Msg::Text { key: format!("secret|{key}"), result: k.run(&args) });
    }

    /// kubectl's answer for a secret. One that's no longer open is dropped.
    pub(super) fn on_secret(&mut self, key: &str, result: Result<String, String>) {
        let o = &mut self.secret_open;
        if o.key != key {
            return;
        }
        o.loading = false;
        o.got = Some(result.and_then(|t| serde_json::from_str::<Value>(&t).map_err(|_| "kubectl's answer can't be read".to_string())));
    }

    /// Away from a secret's page: its values leave memory.
    pub(super) fn secret_forget(&mut self) {
        if !self.secret_open.key.is_empty() && self.selected.as_ref().map(|s| s.key()) != Some(self.secret_open.key.clone()) {
            // Its YAML and what was being edited hold the values too.
            self.yaml.remove(&format!("yaml|{}", self.secret_open.key));
            if self.data_edit.as_ref().is_some_and(|e| e.0 == self.secret_open.key) {
                self.data_edit = None;
            }
            self.secret_open = Open::default();
        }
    }

    /// A secret that's only listed: its keys and their sizes, and how the reading of its values stands.
    pub(super) fn secret_listed(&self, ui: &mut Ui, sel: &Selected, keys: &[(String, usize)]) {
        ui.add_space(8.0);
        ui.label(RichText::new(format!("Data ({})", keys.len())).color(TEXT_SUBTLE()).strong());
        let open = &self.secret_open;
        match open.got.as_ref().filter(|_| open.key == sel.key()) {
            Some(Err(e)) => {
                ui.label(RichText::new("The values can't be read.").color(WARNING()));
                ui.add(egui::Label::new(RichText::new(truncate(e, 400)).size(z(12.0)).color(TEXT_MUTED())).wrap());
            }
            _ => {
                ui.label(RichText::new("Reading the values…").color(TEXT_MUTED()));
            }
        }
        if keys.is_empty() {
            return;
        }
        card(ui, |ui| {
            for (k, n) in keys {
                ui.horizontal(|ui| {
                    left_cell(ui, [z(280.0), 18.0], egui::Label::new(RichText::new(k).monospace().size(z(12.5)).color(PRIMARY_TEXT())).truncate()).on_hover_text(k);
                    ui.label(RichText::new(format!("{n} bytes")).size(z(12.0)).color(TEXT_SUBTLE()));
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO: &str = "shop\tweb-tls\tkubernetes.io/tls\t2026-11-01T10:00:00Z\t812\towned\t\ttls.crt=1600,tls.key=2240,\tapp=web,tier=front,\nshop\tapi-login\tOpaque\t2026-11-02T10:00:00Z\t955\t\timmutable\tpassword=24,user=8,\t\n";

    #[test]
    fn the_list_holds_names_and_sizes_and_no_values() {
        let l = items(Kind::Secrets, TWO).unwrap();
        assert_eq!(l.len(), 2);
        let (a, b) = (&l[0], &l[1]);
        assert_eq!((ns_of(a), name_of(a), text(&a["type"])), ("shop", "web-tls", "kubernetes.io/tls".to_string()));
        assert_eq!(text(&a["metadata"]["resourceVersion"]), "812");
        assert_eq!(a["metadata"]["labels"], serde_json::json!({"app": "web", "tier": "front"}));
        assert!(a["metadata"]["ownerReferences"].is_array() && b["metadata"]["ownerReferences"].is_null());
        assert!(a["immutable"] == false && b["immutable"] == true);
        // No `data` at all: whatever looks for values finds none.
        assert!(a["data"].is_null() && b["data"].is_null());
        assert_eq!(resources::listed_keys(b), Some(vec![("password".to_string(), 18), ("user".to_string(), 6)]));
        // The list's row: type, how many keys, their names.
        let row = make_row(Kind::Secrets, b);
        assert!(row.cells.iter().any(|c| c.text == "password, user"), "{:?}", row.cells.iter().map(|c| c.text.clone()).collect::<Vec<_>>());
        // Nothing, and lines that aren't whole.
        assert!(items(Kind::Secrets, "").unwrap().is_empty());
        assert!(items(Kind::Secrets, "shop\tx\n\n").is_err());
        // Other kinds are read as before.
        assert_eq!(items(Kind::ConfigMaps, r#"{"items": [{"metadata": {"name": "c"}}]}"#).unwrap().len(), 1);
    }

    #[test]
    fn only_secrets_are_asked_without_values() {
        assert_eq!(output(Kind::Pods), ["-o".to_string(), "json".to_string()]);
        let o = output(Kind::Secrets);
        assert!(o[1].starts_with("go-template="));
        // Of the data only the names and lengths are printed.
        assert!(o[1].contains("{{$k}}={{if $v}}{{len $v}}{{else}}0{{end}},") && !o[1].contains("{{$v}},{{end}}{{\"\\t\"}}{{range $k, $v := .metadata"));
        assert!(!o[1].contains("annotations"), "an annotation can hold the whole secret as it was last applied");
    }

    #[test]
    fn a_saved_value_isnt_on_the_command_line() {
        let patch = r#"{"data":{"password":"bWFkZS11cA=="}}"#;
        let (a, input) = patch_args("shop", "secrets", "api-login", vec!["-n".into(), "shop".into()], patch, false);
        assert!(!a.iter().any(|x| x.contains("bWFkZS11cA")), "{a:?}");
        assert_eq!(input.as_deref(), Some(patch));
        assert!(a.windows(2).any(|w| w[0] == "--patch-file" && w[1] == "/dev/stdin") && a.ends_with(&["-n".to_string(), "shop".to_string()]));
        // Windows: as before.
        let (a, input) = patch_args("shop", "secrets", "api-login", vec![], patch, true);
        assert!(input.is_none() && a.windows(2).any(|w| w[0] == "-p" && w[1] == patch));
    }

    #[test]
    fn a_listed_secret_cant_be_edited() {
        let listed = &items(Kind::Secrets, TWO).unwrap()[1];
        assert_eq!(rows_to_edit(listed, true), None);
        // The whole secret, as read for its page.
        let whole = serde_json::json!({"metadata": {"name": "api-login"}, "data": {"user": "d2Vi"}});
        assert_eq!(rows_to_edit(&whole, true), Some(vec![("user".to_string(), "web".to_string())]));
        let cm = serde_json::json!({"data": {"LEVEL": "info"}});
        assert_eq!(rows_to_edit(&cm, false), Some(vec![("LEVEL".to_string(), "info".to_string())]));
    }
}
