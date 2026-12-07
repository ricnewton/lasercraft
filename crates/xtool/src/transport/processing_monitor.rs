//! Shared processing monitor. Simulator time changes scheduling, never
//! capability, correlated task completion or physical admission authority.
use super::*;
use parking_lot::Condvar;

/// Bounded wake generation; no queued commands or Session/owner references.
/// Command producer lock order is command -> wake. Waiters never hold wake
/// while acquiring command or processing locks, including after spurious wakes.
#[derive(Default)]
pub(super) struct ProcessingWake {
    version: Mutex<u64>,
    changed: Condvar,
}
impl ProcessingWake {
    pub(super) fn notify(&self) -> io::Result<()> {
        {
            let mut version = self.version.lock();
            *version = version.saturating_add(1);
        }
        self.changed.notify_all();
        Ok(())
    }
    fn wait(
        &self,
        time: &dyn TransportTime,
        deadline: Instant,
        mut ready: impl FnMut() -> Result<bool, UploadSessionError>,
    ) -> Result<(), UploadSessionError> {
        loop {
            let seen = {
                let version = self.version.lock();
                if *version == u64::MAX {
                    return Err(UploadSessionError::Protocol);
                }
                *version
            };
            if ready()? || time.now() >= deadline {
                return Ok(());
            }
            let mut version = self.version.lock();
            if *version != seen {
                continue;
            }
            // A signal between the readiness check and wait changed the generation;
            // Condvar wait atomically releases this mutex, closing the remaining race.
            self.changed.wait(&mut version);
        }
    }
}
struct PollSignal(Arc<ProcessingWake>);
impl IoControl for PollSignal {
    fn interrupt(&self) -> io::Result<()> {
        self.0.notify()
    }
    fn set_read_timeout(&self, _: Option<Duration>) -> io::Result<()> {
        Ok(())
    }
    fn set_write_timeout(&self, _: Option<Duration>) -> io::Result<()> {
        Ok(())
    }
}
fn wait_poll(
    instruction: &RetainedInstructionSession,
    control: &UploadControl,
) -> Result<(), UploadSessionError> {
    let time = instruction.ws.time.clone();
    let deadline = time
        .now()
        .checked_add(Duration::from_millis(250))
        .ok_or(UploadSessionError::Protocol)?;
    let lease = time
        .arm_interrupt(
            deadline,
            IoControlHandle::new(Arc::new(PollSignal(control.processing_wake.clone()))),
        )
        .map_err(|_| UploadSessionError::Transport)?;
    let result = control.processing_wake.wait(time.as_ref(), deadline, || {
        if instruction.interrupt.is_cancelled() || control.cancelled() {
            return Ok(true);
        }
        Ok(control.command.lock().is_some())
    });
    // Reap outside wake/command locks; a dispatched timer can notify this wake.
    drop(lease);
    result
}

/// Entered only through an explicit, policy-bound admission. Read cadence and
/// deadlines are implementation policy, not firmware measurements. This monitor
/// does not refresh the retained physical-admission runtime cache.
/// Returns true only for a confirmed finish or stop with a reusable session.
#[cfg(test)]
pub(in crate::transport) fn monitor_simulated_processing(
    instruction: &mut RetainedInstructionSession,
    identity: UploadIdentity,
    control: &UploadControl,
) -> Result<bool, UploadSessionError> {
    monitor_processing(instruction, identity, control, true)
}

pub(super) fn monitor_processing(
    instruction: &mut RetainedInstructionSession,
    identity: UploadIdentity,
    control: &UploadControl,
    simulated: bool,
) -> Result<bool, UploadSessionError> {
    if !simulated && !instruction.ws.time.is_system() {
        return Err(UploadSessionError::Admission);
    }
    let time = instruction.ws.time.clone();
    let mut elapsed_clock = ProcessingElapsedClock {
        modelled_duration_ms: control.modelled_duration_ms,
        ..ProcessingElapsedClock::default()
    };
    let mut snapshot = ProcessingSnapshot {
        attempt_id: identity.attempt,
        connection_epoch: identity.connection_epoch,
        state: "configured_unobserved".into(),
        raw_mode: None,
        raw_sub_mode: None,
        command_acknowledged: None,
        command: None,
        error: None,
        simulated,
        elapsed: None,
    };
    control.update_processing(|processing| *processing = Some(snapshot.clone()));
    let result = (|| {
        loop {
            if instruction.interrupt.is_cancelled() || control.cancelled() {
                return Err(UploadSessionError::Cancelled);
            }
            // Claim the slot: a claimed command can no longer be replaced.
            let command = control.command.lock().as_mut().map(|pending| {
                pending.sent = true;
                pending.name.clone()
            });
            let commanded = command.is_some();
            if let Some(command) = command {
                let deadline = time.now() + Duration::from_secs(3);
                let _command_lease = instruction
                    .operation_guard(deadline, RuntimePhase::Runtime)
                    .map_err(|_| UploadSessionError::Transport)?;
                let id = instruction
                    .reserve_ids(1, RuntimePhase::Runtime)
                    .map_err(|_| UploadSessionError::Protocol)?;
                let timestamp = wall_timestamp_ms()?;
                let frame = upload_protocol::encode(
                    4,
                    &serde_json::to_vec(&serde_json::json!({
                        "method":"PUT", "url":"/v1/processing/state", "params":{"action":command},
                        "data":{}, "timestamp":timestamp, "transactionId":id
                    }))
                    .map_err(|_| UploadSessionError::Protocol)?,
                )
                .map_err(|_| UploadSessionError::Protocol)?;
                // From here on the command may have reached the device.
                snapshot.command = Some(ProcessingCommandStatus {
                    command: command.clone(),
                    outcome: ProcessingCommandOutcome::Sent,
                    code: None,
                });
                control.update_processing(|processing| *processing = Some(snapshot.clone()));
                instruction
                    .send_fixed(frame, deadline, RuntimePhase::Runtime)
                    .map_err(|_| UploadSessionError::Transport)?;
                let mut unsolicited = 0;
                loop {
                    let Some(frame) = instruction
                        .read_packet(deadline, &mut unsolicited, RuntimePhase::Runtime)
                        .map_err(|_| UploadSessionError::Transport)?
                    else {
                        continue;
                    };
                    match upload_protocol::classify_json_frame(
                        &frame,
                        SocketRole::Instruction,
                        Some(CommandCorrelation {
                            transaction_id: id,
                            kind: CommandKind::ProcessingStop,
                        }),
                        identity.channel,
                    )
                    .map_err(|_| UploadSessionError::Protocol)?
                    {
                        Inbound::Reply {
                            kind: CommandKind::ProcessingStop,
                            code,
                            ..
                        } => {
                            // A refusal is the command's outcome; the job
                            // itself may well still be running, so keep
                            // monitoring the same task.
                            snapshot.command = Some(ProcessingCommandStatus {
                                command: command.clone(),
                                outcome: if code == 0 {
                                    ProcessingCommandOutcome::Acknowledged
                                } else {
                                    ProcessingCommandOutcome::Refused
                                },
                                code: (code != 0).then_some(code),
                            });
                            if code == 0 {
                                snapshot.command_acknowledged = Some(command);
                            }
                            break;
                        }
                        Inbound::Reply { .. } => return Err(UploadSessionError::Protocol),
                        _ => (),
                    }
                    count_unsolicited(&mut unsolicited)
                        .map_err(|_| UploadSessionError::Protocol)?;
                }
            }
            let timestamp = wall_timestamp_ms()?;
            let (_, runtime) = instruction
                .read_runtime(timestamp, time.now())
                .map_err(|_| UploadSessionError::Transport)?;
            let public = runtime.public().ok_or(UploadSessionError::Protocol)?;
            if instruction.interrupt.is_cancelled() || control.cancelled() {
                return Err(UploadSessionError::Cancelled);
            }
            // Serialize completion publication with a newly queued Stop. A Stop
            // accepted during a valid runtime exchange must be sent on the next lap.
            let mut pending_command = control.command.lock();
            snapshot.state =
                processing_state(public.mode.as_deref(), public.sub_mode.as_deref()).into();
            snapshot.raw_mode = public.mode;
            snapshot.raw_sub_mode = public.sub_mode;
            let bound_event = instruction
                .simulated_completion
                .as_ref()
                .filter(|event| event.identity == identity);
            let runtime_matches = bound_event
                .is_some_and(|event| runtime.reply()["data"]["curMode"]["taskId"] == event.task_id);
            if !active_processing_task_bound(&snapshot.state, runtime_matches) {
                // A queued Stop must not bypass identity validation. Publish
                // fail-closed under command -> processing lock order, so a
                // later caller cannot admit against the old active snapshot.
                snapshot.state = "unknown".into();
                snapshot.error = Some("Protocol".into());
                snapshot.elapsed = elapsed_clock.observe(&snapshot.state, time.now());
                control.update_processing(|processing| *processing = Some(snapshot.clone()));
                return Err(UploadSessionError::Protocol);
            }
            // A queued Stop is sent on the next lap only while this read
            // still binds an active state to this task; any other state is
            // resolved below first.
            if !commanded
                && pending_command.as_ref().is_some_and(|c| c.name == "stop")
                && matches!(snapshot.state.as_str(), "prepared" | "working" | "paused")
            {
                continue;
            }
            let completion =
                bound_event.filter(|_| runtime_matches || (!simulated && snapshot.state == "idle"));
            if completion.is_some_and(|observation| observation.stopped) {
                snapshot.state = "stopped".into();
            } else if snapshot.command_acknowledged.as_deref() != Some("stop")
                && completion.is_some_and(|observation| observation.finished)
            {
                snapshot.state = "finished".into();
            } else if snapshot.state == "finished" {
                // A runtime mode alone cannot bind completion to this attempt.
                snapshot.state = "unknown".into();
            }
            if snapshot.state == "idle" {
                snapshot.state = if snapshot.command_acknowledged.as_deref() == Some("stop") {
                    "stopped"
                } else if !simulated
                    && instruction
                        .simulated_completion
                        .as_ref()
                        .is_some_and(|event| !event.started)
                {
                    "prepared"
                } else {
                    snapshot.error =
                        Some("Processing interrupted; idle does not prove completion".into());
                    "interrupted"
                }
                .into();
            }
            if !simulated && matches!(snapshot.state.as_str(), "finished" | "stopped") {
                // No command mutex is held across socket I/O. A newly accepted
                // Stop wins over terminal publication when we regain the lock.
                drop(pending_command);
                confirm_physical_process_terminal(
                    instruction,
                    identity,
                    snapshot.state == "finished",
                )?;
                pending_command = control.command.lock();
                if !commanded && pending_command.as_ref().is_some_and(|c| c.name == "stop") {
                    continue;
                }
            }
            snapshot.elapsed = elapsed_clock.observe(&snapshot.state, time.now());
            if let Some(queued) = pending_command.as_ref().filter(|c| !c.sent) {
                snapshot.command = Some(ProcessingCommandStatus {
                    command: queued.name.clone(),
                    outcome: ProcessingCommandOutcome::Queued,
                    code: None,
                });
            }
            control.update_processing(|processing| *processing = Some(snapshot.clone()));
            // Release only the claimed command: a Stop that replaced an
            // unclaimed Pause meanwhile stays queued for the next lap.
            if pending_command.as_ref().is_some_and(|c| c.sent) {
                *pending_command = None;
            }
            drop(pending_command);
            if matches!(
                snapshot.state.as_str(),
                "finished" | "stopped" | "interrupted"
            ) {
                return Ok(matches!(snapshot.state.as_str(), "finished" | "stopped"));
            }
            if snapshot.state == "unknown" {
                return Err(UploadSessionError::Protocol);
            }
            wait_poll(instruction, control)?;
        }
    })();
    // Monitoring is over: a command still waiting in the slot was never
    // sent and never will be.
    let unsent = control
        .command
        .lock()
        .take_if(|pending| !pending.sent)
        .map(|pending| ProcessingCommandStatus {
            command: pending.name,
            outcome: ProcessingCommandOutcome::Unsent,
            code: None,
        });
    if result.is_err() || unsent.is_some() {
        if unsent.is_some() {
            snapshot.command = unsent;
        }
        if let Err(error) = &result {
            snapshot.state = "unknown".into();
            snapshot.error = Some(format!("{error:?}"));
            snapshot.elapsed = elapsed_clock.observe(&snapshot.state, time.now());
        }
        control.update_processing(|processing| *processing = Some(snapshot));
    }
    result
}

#[cfg(test)]
mod wake_tests {
    use super::*;
    #[test]
    fn signal_before_wait_and_between_check_and_wait_are_not_lost() {
        let wake = ProcessingWake::default();
        wake.notify().unwrap();
        wake.wait(
            &SystemTransportTime,
            Instant::now() + Duration::from_secs(1),
            || Ok(true),
        )
        .unwrap();
        let mut checks = 0;
        wake.wait(
            &SystemTransportTime,
            Instant::now() + Duration::from_secs(1),
            || {
                checks += 1;
                if checks == 1 {
                    wake.notify().unwrap();
                    Ok(false)
                } else {
                    Ok(true)
                }
            },
        )
        .unwrap();
        assert_eq!(checks, 2, "generation changed before Condvar wait");
    }
    #[test]
    fn spurious_wake_cannot_finish_cadence_and_cancel_wakes_without_deadline() {
        let wake = Arc::new(ProcessingWake::default());
        let ready = Arc::new(AtomicBool::new(false));
        let checks = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (done, result) = std::sync::mpsc::sync_channel(1);
        let (w, r, c) = (wake.clone(), ready.clone(), checks.clone());
        let task = thread::spawn(move || {
            let result = w.wait(
                &SystemTransportTime,
                Instant::now() + Duration::from_secs(10),
                || {
                    c.fetch_add(1, Ordering::SeqCst);
                    Ok(r.load(Ordering::SeqCst))
                },
            );
            done.send(result).unwrap();
        });
        let until = Instant::now() + Duration::from_secs(1);
        while checks.load(Ordering::SeqCst) < 2 {
            assert!(Instant::now() < until, "spurious wake observation watchdog");
            wake.changed.notify_all();
            thread::yield_now();
        }
        assert!(matches!(
            result.try_recv(),
            Err(std::sync::mpsc::TryRecvError::Empty)
        ));
        ready.store(true, Ordering::SeqCst);
        wake.notify().unwrap();
        result
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .unwrap();
        task.join().unwrap();
    }
    #[test]
    fn exhausted_generation_fails_closed_instead_of_losing_future_wakes() {
        let wake = ProcessingWake::default();
        *wake.version.lock() = u64::MAX;
        assert!(matches!(
            wake.wait(
                &SystemTransportTime,
                Instant::now() + Duration::from_secs(1),
                || Ok(false)
            ),
            Err(UploadSessionError::Protocol)
        ));
    }
}
