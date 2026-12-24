//! Optional Rancher management API. Only the server address goes in preferences.
use super::work::said;
use super::*;
use std::sync::mpsc::{self, Receiver};

struct Cluster {
    name: String,
    id: String,
    state: String,
    ready: String,
    connected: String,
}

struct Session {
    token: String,
    clusters: Vec<Cluster>,
    partial: bool,
}

#[derive(Default)]
pub(super) struct Connection {
    url: String,
    user: String,
    secret: String,
    api: bool,
    session: Option<Session>,
    pending: Option<Receiver<Result<Session, String>>>,
    error: String,
}

pub(super) fn server(input: &str) -> Result<String, String> {
    let url = grafana::check_url(input).map_err(|e| e.replace("Grafana's", "Rancher's"))?;
    let uri: ureq::http::Uri = url.parse().map_err(|_| "Invalid Rancher address.")?;
    if !url.starts_with("https://") || uri.path() != "/" || url.contains(['\\', '%']) {
        return Err("Enter the HTTPS server address only, without the dashboard path.".into());
    }
    Ok(url)
}

fn response(mut r: ureq::http::Response<ureq::Body>) -> Result<Value, String> {
    match r.status().as_u16() {
        200..=299 => (),
        401 => return Err("Sign-in failed or expired. For SSO, use a Rancher API token.".into()),
        403 => {
            return Err("Rancher denied access. Check the account and cluster permissions.".into())
        }
        300..=399 => {
            return Err("Rancher redirected the request. Enter the final HTTPS address.".into())
        }
        code => {
            return Err(format!(
                "Rancher returned HTTP {code}. Check the server address and login method."
            ))
        }
    }
    let bytes = r
        .body_mut()
        .with_config()
        .limit(32 * 1024 * 1024)
        .read_to_vec()
        .map_err(|_| "Could not read the Rancher response (32 MiB limit).")?;
    serde_json::from_slice(&bytes)
        .map_err(|_| "Expected the Rancher API. Check the address or SSO configuration.".into())
}

fn inventory(data: &Value, token: String) -> Result<Session, String> {
    let rows = data["data"]
        .as_array()
        .ok_or("Rancher did not return a cluster list.")?;
    let mut clusters = Vec::new();
    for row in rows {
        let condition = |kind: &str| {
            row["conditions"]
                .as_array()
                .and_then(|a| a.iter().find(|c| c["type"] == kind))
                .and_then(|c| c["status"].as_str())
                .unwrap_or("Unknown")
                .to_owned()
        };
        let id = row["id"].as_str().ok_or("Missing Rancher cluster ID.")?;
        clusters.push(Cluster {
            name: row["name"].as_str().unwrap_or(id).to_owned(),
            id: id.into(),
            state: row["state"].as_str().unwrap_or("Unknown").into(),
            ready: condition("Ready"),
            connected: condition("Connected"),
        });
    }
    clusters.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(Session {
        token,
        clusters,
        partial: data["pagination"]["next"]
            .as_str()
            .is_some_and(|s| !s.is_empty()),
    })
}

fn read(
    agent: &ureq::Agent,
    url: &str,
    user: Option<String>,
    secret: String,
) -> Result<Session, String> {
    let token = if let Some(user) = user {
        let body = serde_json::json!({"username":user,"password":secret,"responseType":"json"})
            .to_string();
        let login = agent
            .post(format!("{url}/v3-public/localProviders/local?action=login"))
            .header("Content-Type", "application/json")
            .header("Accept", "application/json")
            .send(body.as_bytes())
            .map_err(|e| ai::report_trouble(&e))?;
        response(login)?["token"]
            .as_str()
            .ok_or("No session token returned. Try a Rancher API token.")?
            .to_owned()
    } else {
        secret
    };
    if token.is_empty() || !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("Invalid Rancher token.".into());
    }
    let r = agent
        .get(format!("{url}/v3/clusters?limit=-1"))
        .header("Accept", "application/json")
        .header("Authorization", format!("Bearer {token}"))
        .call()
        .map_err(|e| ai::report_trouble(&e))?;
    inventory(&response(r)?, token)
}

impl Connection {
    fn start(&mut self, ui: &Ui) {
        let url = match server(&self.url) {
            Ok(url) => url,
            Err(e) => {
                self.error = e;
                return;
            }
        };
        let (user, secret) = if let Some(s) = self.session.take() {
            (None, s.token)
        } else {
            if self.secret.is_empty() || (!self.api && self.user.trim().is_empty()) {
                self.error = "Enter your local username and password or an API token.".into();
                return;
            }
            (
                (!self.api).then(|| self.user.trim().to_owned()),
                std::mem::take(&mut self.secret),
            )
        };
        self.url = url.clone();
        self.error.clear();
        let (tx, rx) = mpsc::channel();
        self.pending = Some(rx);
        let repaint = ui.ctx().clone();
        std::thread::spawn(move || {
            let result = ai::report_agent(&url, false, "", 30)
                .and_then(|agent| read(&agent, &url, user, secret));
            let _ = tx.send(result);
            repaint.request_repaint();
        });
    }

    fn poll(&mut self) {
        let Some(rx) = &self.pending else { return };
        match rx.try_recv() {
            Ok(Ok(s)) => self.session = Some(s),
            Ok(Err(e)) => self.error = e,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(_) => self.error = "Connection interrupted.".into(),
        }
        self.pending = None;
    }
}

impl KubedogApp {
    pub(super) fn rancher_panel(&mut self, ui: &mut Ui, settings: bool) {
        if settings {
            settings::title(ui,"Rancher","Connect directly when the Rancher server or agent pods are hidden. Only the HTTPS address is saved.");
        }
        if self.power_off("rancher") {
            said(
                ui,
                "Choose Auto or On for Rancher in Settings → Superpowers first.",
                TEXT_MUTED(),
            );
            return;
        }
        if !self.connected || self.active.is_empty() {
            said(
                ui,
                "Open a cluster to configure its Rancher server.",
                TEXT_MUTED(),
            );
            return;
        }
        let live = !self.demo && self.screenshot.is_none();
        let query = self.search_words();
        let bad_only = self.powers.bad_only;
        let mut open = false;
        let contexts: Vec<_> = self
            .active
            .iter()
            .filter(|c| settings || self.ctx_shown(c))
            .cloned()
            .collect();
        for ctx in contexts {
            let saved = self.prefs.rancher.get(&ctx).cloned().unwrap_or_default();
            if !settings && saved.is_empty() {
                if button(
                    ui,
                    &format!("Configure Rancher · {}", ctx_label(&ctx)),
                    false,
                    false,
                ) {
                    self.settings_section = "Rancher";
                    self.set_view(View::Settings);
                }
                continue;
            }
            let mut save = None;
            let mut remove = false;
            let state = self
                .rancher
                .entry(ctx.clone())
                .or_insert_with(|| Connection {
                    url: saved.clone(),
                    ..Default::default()
                });
            if !settings && state.url != saved {
                *state = Connection {
                    url: saved.clone(),
                    ..Default::default()
                };
            }
            state.poll();
            if self.screenshot.is_some()
                && std::env::var_os("KUBEDOG_SHOT_RANCHER").is_some()
                && !saved.is_empty()
            {
                state.session = inventory(&serde_json::json!({"data":[
                    {"name":"shop","id":"c-1","state":"active","conditions":[{"type":"Connected","status":"True"},{"type":"Ready","status":"True"}]},
                    {"name":"store","id":"c-2","state":"unavailable","conditions":[{"type":"Connected","status":"False"},{"type":"Ready","status":"False"}]}
                ]}),String::new()).ok();
            }
            ui.push_id(("rancher",&ctx),|ui| { card(ui,|ui|{
                pg::panel(ui,&ctx_label(&ctx),"Rancher management API");
                if settings {
                    ui.horizontal_wrapped(|ui|{
                        ui.label("Server URL");
                        if ui.add(egui::TextEdit::singleline(&mut state.url).hint_text("https://rancher.example.com").desired_width(u(340.0))).changed(){
                            *state=Connection{url:std::mem::take(&mut state.url),..Default::default()};
                        }
                        if live && state.url!=saved && button(ui,"Save address",false,false) {
                            match server(&state.url) {
                                Ok(url)=>{state.url=url.clone();save=Some(url);state.error.clear();}
                                Err(e)=>state.error=e,
                            }
                        }
                        if !saved.is_empty() && button(ui,"Forget server",false,true) && live {remove=true;}
                    });
                } else {said(ui,&state.url,TEXT_MUTED());}
                if state.pending.is_some() {
                    said(ui,"Reading Rancher clusters…",TEXT_MUTED());
                } else if state.session.is_some() {
                    ui.horizontal(|ui|{
                        if button(ui,"Refresh",false,false) && live {state.start(ui);}
                        if settings && button(ui,"View clusters",true,false){open=true;}
                        if button(ui,"Disconnect",false,false){*state=Connection{url:state.url.clone(),..Default::default()};}
                    });
                } else {
                    ui.horizontal_wrapped(|ui|{
                        let before=state.api;
                        ui.selectable_value(&mut state.api,false,"Local account");
                        ui.selectable_value(&mut state.api,true,"API token");
                        if before!=state.api {state.secret.clear();state.error.clear();}
                    });
                    ui.horizontal_wrapped(|ui|{
                        if !state.api {ui.add(egui::TextEdit::singleline(&mut state.user).hint_text("Username").desired_width(u(180.0)));}
                        ui.add(egui::TextEdit::singleline(&mut state.secret).password(true).hint_text(if state.api {"Bearer token"} else {"Password"}).desired_width(u(230.0)));
                        if button(ui,if state.url!=saved {"Save and connect"} else {"Connect"},true,false) && live {
                            state.start(ui);
                            if state.pending.is_some(){save=Some(state.url.clone());}
                        }
                    });
                    said(ui,"For SSO, choose API token. Connect reads the clusters this account can see.",TEXT_MUTED());
                }
                if !state.error.is_empty(){said(ui,&state.error,WARNING());}
                if let Some(s)=&state.session {
                    said(ui,&format!("{} clusters visible · refreshed on request",s.clusters.len()),TEXT_MUTED());
                    if s.partial {said(ui,"Rancher returned a partial list.",WARNING());}
                    if !settings {
                        egui::ScrollArea::both().max_height(u(320.0)).show(ui,|ui|{
                            egui::Grid::new("clusters").striped(true).spacing([u(24.0),u(6.0)]).show(ui,|ui|{
                                for h in ["Cluster","ID","State","Ready","Connected"]{ui.strong(h);}
                                ui.end_row();
                                for row in &s.clusters {
                                    let cells = [&row.name,&row.id,&row.state,&row.ready,&row.connected];
                                    let healthy = row.state == "active" && row.ready == "True" && row.connected == "True";
                                    if bad_only && healthy {continue}
                                    if !query.is_empty() && !cells.iter().any(|v|v.to_lowercase().contains(&query)){continue}
                                    for cell in cells {ui.label(cell);}
                                    ui.end_row();
                                }
                            });
                        });
                    }
                }
            }); });
            if remove {
                self.rancher.remove(&ctx);
                self.prefs.rancher.remove(&ctx);
                self.save();
            } else if let Some(url) = save {
                self.prefs.rancher.insert(ctx, url);
                self.save();
            }
            ui.add_space(u(8.0));
        }
        if open {
            if let Some(i) = powers::op_index("rancher") {
                self.set_view(View::Op(i));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};

    #[test]
    fn manual_address_enables_auto_only_for_its_context() {
        let mut a = KubedogApp::new(egui::Context::default(), Some("none".into()));
        a.prefs = prefs_from_json(
            &serde_json::json!({"rancher":{"shop":"rancher.example.com/","bad":"https://reader:password@example.com"}}),
        );
        assert_eq!(a.prefs.rancher.len(), 1);
        assert_eq!(a.prefs.rancher["shop"], "https://rancher.example.com");
        assert!(backup::export_json(&a.prefs)["settings"]["rancher"].is_null());
        a.active = vec!["other".into()];
        assert!(!a.power_shown("rancher"));
        a.active = vec!["shop".into()];
        assert!(a.power_shown("rancher"));
        a.switches_mut().insert("rancher".into(), "off".into());
        assert!(!a.power_shown("rancher"));
        for bad in [
            "http://example.com",
            "https://example.com/dashboard",
            "https://example.com?token=bad",
            "http://127.0.0.1",
        ] {
            assert!(server(bad).is_err());
        }
    }

    #[test]
    fn local_sign_in_then_read_and_refresh() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let stub = std::thread::spawn(move || {
            for i in 0..3 {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert!(reader.read_line(&mut headers).unwrap() > 0);
                }
                let headers = headers.to_ascii_lowercase();
                let answer = if i == 0 {
                    assert!(
                        headers.starts_with("post /v3-public/localproviders/local?action=login ")
                    );
                    let n = headers
                        .lines()
                        .find_map(|s| s.strip_prefix("content-length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    let mut bytes = vec![0; n];
                    reader.read_exact(&mut bytes).unwrap();
                    let body: Value = serde_json::from_slice(&bytes).unwrap();
                    assert_eq!(body["username"], "reader");
                    assert_eq!(body["password"], "sample");
                    r#"{"token":"test:sample"}"#
                } else {
                    assert!(headers.starts_with("get /v3/clusters?limit=-1 "));
                    assert!(headers.contains("authorization: bearer test:sample"));
                    r#"{"data":[{"id":"c-1","name":"shop","state":"active","conditions":[{"type":"Ready","status":"True"}]}]}"#
                };
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    answer.len(),
                    answer
                )
                .unwrap();
            }
        });
        let agent = ai::report_agent(&url, false, "", 5).unwrap();
        let s = read(&agent, &url, Some("reader".into()), "sample".into()).unwrap();
        assert_eq!(s.clusters[0].ready, "True");
        assert_eq!(s.clusters[0].connected, "Unknown");
        assert_eq!(
            read(&agent, &url, None, s.token).unwrap().clusters[0].id,
            "c-1"
        );
        stub.join().unwrap();
    }
}
