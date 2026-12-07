//! One-shot, owner-scoped instruction fault selection. No production protocol
//! implementation or expected-output generator is used here.
use super::*;

pub(super) struct RequestFault {
    activation: u64,
    kind: String,
    route: String,
    remaining: u64,
    owner: Owner,
    connection: u64,
}

pub(super) fn arm(shared: &Shared, command: &Value) -> Result<Value, String> {
    let object = command.as_object().ok_or("request fault object")?;
    if object
        .keys()
        .any(|k| !["action", "kind", "route", "occurrence"].contains(&k.as_str()))
    {
        return Err("request fault fields".into());
    }
    let kind = command["kind"]
        .as_str()
        .filter(|k| {
            [
                "disconnect",
                "malformed",
                "position-invalid-axis",
                "late",
                "wrong-id",
                "runtime-wrong-task",
                "runtime-unknown-mode",
            ]
            .contains(k)
        })
        .ok_or("request fault kind")?;
    let route = command["route"]
        .as_str()
        .filter(|r| {
            r.starts_with('/')
                && r.len() <= 128
                && r.is_ascii()
                && !r.bytes().any(|b| b.is_ascii_control())
        })
        .ok_or("request fault route")?;
    if kind.starts_with("runtime-") && route != "/v1/device/runtime-infos" {
        return Err("runtime fault requires runtime route".into());
    }
    if kind == "position-invalid-axis" && route != "/v1/peripheral/param" {
        return Err("invalid-axis fault requires position route".into());
    }
    if ["late", "wrong-id"].contains(&kind)
        && !["/v1/device/runtime-infos", "/v1/peripheral/param"].contains(&route)
    {
        return Err("timing/correlation request fault requires runtime or placement route".into());
    }
    let occurrence = match command.get("occurrence") {
        None => 1,
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=32).contains(n))
            .ok_or("request fault occurrence")?,
    };
    let receipt = {
        let mut s = shared.state.lock().unwrap();
        if s.read_hold.is_some()
            || s.request_fault.is_some()
            || s.settings_fault.is_some()
            || !s.machine.state["fault"].is_null()
            || !s.machine.state["auto_fault"].is_null()
        {
            return Err("conflicting fault already armed".into());
        }
        let owners: Vec<_> = s
            .sessions
            .iter()
            .filter_map(|(key, v)| {
                v.instruction
                    .as_ref()
                    .filter(|c| {
                        v.admitted
                            && !c.closed.load(Ordering::SeqCst)
                            && !c.retiring.load(Ordering::SeqCst)
                    })
                    .map(|c| ((key.clone(), v.generation), c.id))
            })
            .collect();
        if owners.len() != 1 || s.resetting || shared.shutdown.load(Ordering::SeqCst) {
            return Err("request fault requires one live admitted owner".into());
        }
        let activation = s
            .next_request_fault
            .checked_add(1)
            .ok_or("request fault activation exhausted")?;
        s.next_request_fault = activation;
        let (owner, connection) = owners.into_iter().next().unwrap();
        let receipt = json!({"activation":activation,"fault_kind":kind,"route":route,"occurrence":occurrence,"connection":connection,"generation":owner.1,"semantics":"modelled"});
        s.request_fault = Some(RequestFault {
            activation,
            kind: kind.into(),
            route: route.into(),
            remaining: occurrence,
            owner,
            connection,
        });
        shared.observer.lock().unwrap().event(
            s.machine.state["clock"].as_u64().unwrap_or(0),
            "request_fault_armed",
            receipt.clone(),
        );
        receipt
    };
    Ok(json!({"ok":true,"request_fault":receipt}))
}

// Independent model literals: only the supported read bundle, never arbitrary params.
fn timed_observation_request(r: &Value) -> bool {
    if r["method"] != "GET" {
        return false;
    }
    match r["url"].as_str() {
        Some("/v1/device/runtime-infos") => r["params"] == json!({}) && r["data"] == json!({}),
        Some("/v1/peripheral/param") => {
            (r["params"] == json!({"type":"workhead_ID"}) && r["data"] == json!({"action":"get"}))
                || (r["params"] == json!({"type":"position"})
                    && r["data"] == json!({"aix":"all","datatype":"absolute"}))
                || (r["params"] == json!({"type":"crossred_Offset"})
                    && ["1", "2"].iter().any(|offset| {
                        r["data"] == json!({"action":"get","offset":offset,"type":"drivingLaser"})
                    }))
        }
        _ => false,
    }
}

fn runtime_task_fault_request(r: &Value) -> bool {
    r["url"] == "/v1/device/runtime-infos" && timed_observation_request(r)
}

pub(super) fn take(shared: &Shared, owner: &Owner, c: &Connection, r: &Value) -> Option<String> {
    let fault = {
        let mut s = shared.state.lock().unwrap();
        let f = s.request_fault.as_mut()?;
        if f.owner != *owner || f.connection != c.id || r["url"] != f.route {
            return None;
        }
        if f.kind == "position-invalid-axis"
            && (r["method"] != "GET"
                || r["params"] != json!({"type":"position"})
                || r["data"] != json!({"aix":"all","datatype":"absolute"}))
        {
            return None;
        }
        if f.kind.starts_with("runtime-") && !runtime_task_fault_request(r) {
            return None;
        }
        if ["late", "wrong-id"].contains(&f.kind.as_str()) && !timed_observation_request(r) {
            return None;
        }
        f.remaining -= 1;
        if f.remaining != 0 {
            return None;
        }
        s.request_fault.take().unwrap()
    };
    shared.event("request_fault_fired", json!({"activation":fault.activation,"fault_kind":fault.kind,"route":fault.route,"transaction_id":r["transactionId"],"connection":c.id,"generation":owner.1,"semantics":"modelled"}));
    Some(fault.kind)
}

pub(super) fn discard(s: &mut State, owner: &Owner, connection: u64) -> Option<u64> {
    if s.request_fault
        .as_ref()
        .is_some_and(|f| f.owner == *owner && f.connection == connection)
    {
        s.request_fault.take().map(|f| f.activation)
    } else {
        None
    }
}

#[cfg(test)]
mod controlled_placement_selector_tests {
    use super::timed_observation_request;
    use serde_json::json;
    #[test]
    fn timing_selector_accepts_only_exact_supported_reads() {
        let mut r = json!({"method":"GET","url":"/v1/peripheral/param","params":{"type":"position"},"data":{"aix":"all","datatype":"absolute"}});
        assert!(timed_observation_request(&r));
        r["method"] = json!("POST");
        assert!(!timed_observation_request(&r));
        r["method"] = json!("GET");
        r["data"]["datatype"] = json!("relative");
        assert!(!timed_observation_request(&r));
        r["params"] = json!({"type":"crossred_Offset"});
        for offset in ["1", "2"] {
            r["data"] = json!({"action":"get","offset":offset,"type":"drivingLaser"});
            assert!(timed_observation_request(&r));
        }
        r["data"]["offset"] = json!("3");
        assert!(!timed_observation_request(&r));
        r["params"] = json!({"type":"workhead_ID"});
        r["data"] = json!({"action":"get"});
        assert!(timed_observation_request(&r));
        r["data"]["extra"] = json!(1);
        assert!(!timed_observation_request(&r));
    }
}

#[cfg(test)]
mod runtime_task_fault_tests {
    use super::*;
    #[test]
    fn task_mismatch_fault_requires_exact_canonical_runtime_read() {
        let valid = json!({"method":"GET","url":"/v1/device/runtime-infos","params":{},"data":{}});
        assert!(runtime_task_fault_request(&valid));
        for (key, value) in [
            ("method", json!("PUT")),
            ("url", json!("/v1/peripheral/param")),
            ("params", json!({"extra":1})),
            ("data", json!({"extra":1})),
        ] {
            let mut r = valid.clone();
            r[key] = value;
            assert!(!runtime_task_fault_request(&r));
        }
    }
}
