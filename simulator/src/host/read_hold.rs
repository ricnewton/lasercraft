//! Modelled, one-shot aggregate Settings read gate, owned by one live session.
use super::*;

pub(super) struct ReadHold {
    activation: u64,
    owner: Owner,
    connection: u64,
    phase: &'static str,
    transaction: Option<u64>,
    deadline: tokio::time::Instant,
    retired_by_owner: Arc<AtomicBool>,
}
fn receipt(f: &ReadHold) -> Value {
    json!({"activation":f.activation,"connection":f.connection,"generation":f.owner.1,
        "route":"/v1/device/configs","phase":f.phase,"transaction_id":f.transaction,"semantics":"modelled"})
}
pub(super) fn discard(shared: &Shared, s: &mut State, reason: &str) {
    if let Some(f) = s.read_hold.take() {
        f.retired_by_owner
            .store(reason == "owner_retired", Ordering::SeqCst);
        let mut event = receipt(&f);
        event["reason"] = json!(reason);
        shared.observer.lock().unwrap().event(
            s.machine.state["clock"].as_u64().unwrap_or(0),
            "settings_read_hold_discarded",
            event,
        );
    }
    s.machine.state["settings_read_hold"] = Value::Null;
}
pub(super) fn refresh(shared: &Shared, s: &mut State) {
    let reason = s.read_hold.as_ref().and_then(|f| {
        if shared.shutdown.load(Ordering::SeqCst) || s.resetting {
            Some("shutdown_or_reset")
        } else if tokio::time::Instant::now() >= f.deadline {
            Some("deadline")
        } else if !s.sessions.get(&f.owner.0).is_some_and(|v| {
            v.admitted
                && v.generation == f.owner.1
                && v.instruction.as_ref().is_some_and(|c| {
                    c.id == f.connection
                        && !c.closed.load(Ordering::SeqCst)
                        && !c.retiring.load(Ordering::SeqCst)
                })
        }) {
            Some("owner_retired")
        } else {
            None
        }
    });
    if let Some(reason) = reason {
        discard(shared, s, reason);
    }
    s.machine.state["settings_read_hold"] = s.read_hold.as_ref().map_or(Value::Null, receipt);
}
pub(super) fn operator(shared: &Shared, command: &Value) -> Result<Value, String> {
    let mut s = shared.state.lock().unwrap();
    refresh(shared, &mut s);
    let action = command["action"].as_str().ok_or("read hold action")?;
    let event = if action == "settings_read_hold" {
        if command.as_object().is_none_or(|v| v.len() != 1) {
            return Err("read hold fields".into());
        }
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
            return Err("read hold requires one live admitted owner".into());
        }
        let activation = s
            .next_read_hold
            .checked_add(1)
            .ok_or("read hold activation exhausted")?;
        s.next_read_hold = activation;
        let (owner, connection) = owners.into_iter().next().unwrap();
        s.read_hold = Some(ReadHold {
            activation,
            owner,
            connection,
            phase: "armed",
            transaction: None,
            deadline: tokio::time::Instant::now() + Duration::from_secs(30),
            retired_by_owner: Arc::new(AtomicBool::new(false)),
        });
        "settings_read_hold_armed"
    } else {
        if command.as_object().is_none_or(|v| v.len() != 2) {
            return Err("read release fields".into());
        }
        let activation = command["activation"]
            .as_u64()
            .ok_or("read hold activation")?;
        let f = s
            .read_hold
            .as_mut()
            .filter(|f| f.activation == activation && f.phase == "held")
            .ok_or("stale read hold activation")?;
        f.phase = "released";
        "settings_read_hold_released"
    };
    refresh(shared, &mut s);
    let result = s.machine.state["settings_read_hold"].clone();
    shared.observer.lock().unwrap().event(
        s.machine.state["clock"].as_u64().unwrap_or(0),
        event,
        result.clone(),
    );
    shared.wake.notify_waiters();
    Ok(json!({"ok":true,"settings_read_hold":result}))
}
#[derive(Debug, Eq, PartialEq)]
pub(super) enum WaitOutcome {
    Released,
    OwnerClosed,
}

pub(super) async fn wait(
    shared: &Shared,
    owner: &Owner,
    c: &Connection,
    r: &Value,
) -> Result<WaitOutcome, String> {
    let selected = {
        let mut s = shared.state.lock().unwrap();
        refresh(shared, &mut s);
        let matches = s
            .read_hold
            .as_ref()
            .is_some_and(|f| f.owner == *owner && f.connection == c.id && f.phase == "armed");
        if !matches || !settings_aggregate_read(r) {
            return Ok(WaitOutcome::Released);
        }
        // Independently validate the getter before consuming the fixture.
        s.machine.instruction(r, true, owner, false)?;
        let f = s.read_hold.as_mut().unwrap();
        f.phase = "held";
        f.transaction = r["transactionId"].as_u64();
        let selected = (f.activation, f.deadline, f.retired_by_owner.clone());
        let evidence = receipt(f);
        s.machine.state["settings_read_hold"] = evidence.clone();
        shared.observer.lock().unwrap().event(
            s.machine.state["clock"].as_u64().unwrap_or(0),
            "settings_read_hold_fired",
            evidence,
        );
        selected
    };
    loop {
        let wake = shared.wake.notified();
        tokio::pin!(wake);
        wake.as_mut().enable();
        let state = {
            let mut s = shared.state.lock().unwrap();
            refresh(shared, &mut s);
            match s.read_hold.as_ref().filter(|f| f.activation == selected.0) {
                Some(f) if f.phase == "released" => {
                    let evidence = receipt(f);
                    s.read_hold = None;
                    s.machine.state["settings_read_hold"] = Value::Null;
                    shared.observer.lock().unwrap().event(
                        s.machine.state["clock"].as_u64().unwrap_or(0),
                        "settings_read_hold_completed",
                        evidence,
                    );
                    Some(true)
                }
                Some(_) => Some(false),
                None => None,
            }
        };
        match state {
            Some(true) => return Ok(WaitOutcome::Released),
            None => {
                // The selected activation records its retirement cause before
                // removal. A later close must not hide an earlier expiry/reset.
                if selected.2.load(Ordering::SeqCst) && c.closed.load(Ordering::SeqCst) {
                    return Ok(WaitOutcome::OwnerClosed);
                }
                close(c).await;
                return Err("modelled settings read hold retired".into());
            }
            Some(false) => {}
        }
        tokio::select! { _=wake=>{}, _=tokio::time::sleep_until(selected.1)=>{} }
    }
}
