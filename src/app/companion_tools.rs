//! Short-lived tools in a running pod. Data travels through exec, never the container log.
use super::*;
use serde_json::json;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Purpose {
    Capture(u64),
    Files(String, i64),
}

pub(super) fn file_user(p: &Value, target: &str) -> Option<i64> {
    let spec = &p["spec"];
    if spec["hostPID"] == true || spec["shareProcessNamespace"] == true {
        return None;
    }
    let status = pod::status_of(p, "containerStatuses", target)?;
    if !status["state"]["running"].is_object() {
        return None;
    }
    status["user"]["linux"]["uid"].as_i64().filter(|n| *n > 0)
}

fn patch(
    p: &Value,
    uid: &str,
    name: &str,
    image: &str,
    purpose: &Purpose,
) -> Result<Value, String> {
    if uid.is_empty()
        || p["metadata"]["uid"] != uid
        || !p["metadata"]["deletionTimestamp"].is_null()
        || p["status"]["phase"] != "Running"
    {
        return Err("The pod changed or stopped. Select it again.".into());
    }
    let mut tool = json!({"name":name,"image":image,"securityContext":{
        "allowPrivilegeEscalation":false,"capabilities":{"drop":["ALL"]},"seccompProfile":{"type":"RuntimeDefault"}
    }});
    let seconds = match purpose {
        Purpose::Capture(seconds) => {
            if p["spec"]["hostNetwork"] == true {
                return Err("This pod shares the node network.".into());
            }
            tool["securityContext"]["runAsUser"] = json!(0);
            tool["securityContext"]["runAsNonRoot"] = json!(false);
            tool["securityContext"]["capabilities"]["add"] = json!(["NET_RAW"]);
            seconds + 40
        }
        Purpose::Files(target, user) => {
            if file_user(p, target) != Some(*user) {
                return Err("The container user or process namespace changed.".into());
            }
            tool["targetContainerName"] = json!(target);
            tool["securityContext"]["runAsUser"] = json!(user);
            tool["securityContext"]["runAsNonRoot"] = json!(true);
            tool["securityContext"]["readOnlyRootFilesystem"] = json!(true);
            300
        }
    };
    tool["command"] = match purpose {
        Purpose::Files(..) => json!(["sh", "-c", "test $$$$ -ne 1 && exec sleep 300"]),
        Purpose::Capture(_) => json!(["sleep", seconds.to_string()]),
    };
    let mut ops = json!([
        {"op":"test","path":"/metadata/uid","value":uid},
        {"op":"test","path":"/metadata/resourceVersion","value":p["metadata"]["resourceVersion"]}
    ]);
    let add = if p["spec"]["ephemeralContainers"].is_array() {
        json!({"op":"add","path":"/spec/ephemeralContainers/-","value":tool})
    } else {
        json!({"op":"add","path":"/spec/ephemeralContainers","value":[tool]})
    };
    ops.as_array_mut().unwrap().push(add);
    Ok(ops)
}

pub(super) fn start(
    k: &Kubectl,
    sel: &Selected,
    uid: &str,
    name: &str,
    image: &str,
    purpose: &Purpose,
) -> Result<(), String> {
    let run = |args: &[&str]| {
        let mut a = vec![
            "--context".to_owned(),
            sel.ctx.clone(),
            "-n".into(),
            sel.ns.clone(),
            "--request-timeout=15s".into(),
        ];
        a.extend(args.iter().map(|x| x.to_string()));
        k.run(&a)
    };
    let get = || -> Result<Value, String> {
        let data = run(&["get", "pod", &sel.name, "-o", "json"])?;
        serde_json::from_str(&data).map_err(|_| "Cannot read the pod status.".into())
    };
    let change = patch(&get()?, uid, name, image, purpose)?;
    run(&["patch","pod",&sel.name,"--subresource=ephemeralcontainers","--type=json","-p",&change.to_string(),"-o","name"])
        .map_err(|_|"Could not add the helper. Check pod changes, namespace policy and ephemeral container permissions.")?;
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(90) {
        std::thread::sleep(Duration::from_millis(650));
        let p = get()?;
        if p["metadata"]["uid"] != uid {
            return Err("The pod changed.".into());
        }
        if let Some(s) = pod::status_of(&p, "ephemeralContainerStatuses", name) {
            let state = &s["state"];
            if state["running"].is_object() {
                return Ok(());
            }
            if state["terminated"].is_object() {
                return Err("The helper exited before it was ready.".into());
            }
            if let Some(msg) = state["waiting"]["reason"]
                .as_str()
                .and_then(nethelp::waiting_problem)
            {
                return Err(msg.into());
            }
        }
    }
    Err("The helper was not ready after 90 seconds.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tools_are_bound_to_the_reviewed_pod_and_user() {
        let mut p = json!({"metadata":{"uid":"p","resourceVersion":"9"},"status":{"phase":"Running","containerStatuses":[{"name":"web","state":{"running":{}},"user":{"linux":{"uid":1000}}}]}});
        let files = Purpose::Files("web".into(), 1000);
        let make = |p: &Value, purpose: &Purpose| patch(p, "p", "tools", "i:1", purpose);
        let v = make(&p, &files).unwrap();
        assert_eq!(v[2]["value"][0]["securityContext"]["runAsUser"], 1000);
        assert!(v[2]["value"][0]["securityContext"]["capabilities"]["add"].is_null());
        assert!(make(&p, &Purpose::Files("web".into(), 0)).is_err());
        p["spec"] = json!({"ephemeralContainers":[{}],"shareProcessNamespace":true});
        assert!(make(&p, &files).is_err());
        let cap = Purpose::Capture(15);
        let v = make(&p, &cap).unwrap();
        assert_eq!(v[2]["path"], "/spec/ephemeralContainers/-");
        assert_eq!(
            v[2]["value"]["securityContext"]["capabilities"]["add"],
            json!(["NET_RAW"])
        );
        p["spec"]["hostNetwork"] = json!(true);
        assert!(make(&p, &cap).is_err());
        assert!(patch(&p, "other", "t", "i:1", &cap).is_err())
    }
}
