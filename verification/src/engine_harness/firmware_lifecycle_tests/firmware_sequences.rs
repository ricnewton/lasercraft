//! Exactly100 recorded controller commands/seed, not100 installations.
//! Three real synthetic transfers: two applied/accepted, final failure unresolved.
use super::*;
use lasercraft::ErrorCode;
use lasercraft::machine::Machine;
use rand::{Rng, SeedableRng, rngs::StdRng};
use std::io::Write;

#[derive(Clone, Copy, Debug)]
enum Op {
    Begin,
    Probe,
    Cancel,
    RejectAccept,
    RejectProbe,
    RejectConnect,
    RejectBegin,
    HistoricalProbe,
    HistoricalAccept,
    Accept,
    Connect,
    Shutdown,
}
#[derive(Debug)]
struct Ledger {
    phase: Option<Phase>,
    binding: Option<Binding>,
    previous: String,
    installed: String,
    image: Arc<VerifiedImage>,
}
struct Sequence {
    f: Fixture,
    l: Ledger,
    old: Option<Binding>,
    calls: usize,
    seen: BTreeMap<String, usize>,
    trace: fs::File,
}
#[cfg(target_os = "linux")]
fn resources() -> Value {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    json!({"fds":fs::read_dir("/proc/self/fd").unwrap().count(),"tasks":fs::read_dir("/proc/self/task").unwrap().count(),"memory":status.lines().filter(|s|s.starts_with("VmRSS:")||s.starts_with("VmHWM:")).collect::<Vec<_>>(),"limit":"shared-process point observations; not per-session allocation or plateau proof"})
}
#[cfg(not(target_os = "linux"))]
fn resources() -> Value {
    json!({"unavailable": "process counters need Linux /proc"})
}
impl Sequence {
    fn check(&self) {
        if let Some(phase) = self.l.phase {
            let actual = self.f.snapshot();
            assert_eq!(actual.phase, phase, "input-authored phase ledger");
            assert_eq!(Some(actual.binding), self.l.binding);
            assert_eq!(
                actual.target_version,
                *self.l.image.package().application_version.as_ref().unwrap()
            );
            assert_eq!(actual.previous_version, self.l.previous);
            assert_eq!(actual.size, self.l.image.bytes().len() as u64);
            assert_eq!(actual.transferred, actual.size);
            assert_eq!(actual.sha256, self.l.image.sha256());
        }
        assert_eq!(self.f.query()["installed_firmware"], self.l.installed);
    }
    fn command(&mut self, op: Op, probe_target: bool) {
        self.calls += 1;
        assert!(self.calls <= 100);
        *self.seen.entry(format!("{op:?}")).or_default() += 1;
        writeln!(self.trace,"{}",json!({"event":"command_start","index":self.calls,"operation":format!("{op:?}"),"binding":self.l.binding,"historical":self.old,"expected_phase_before":self.l.phase,"probe_target":probe_target})).unwrap();
        self.trace.flush().unwrap();
        match op {
            Op::Begin => {
                self.l.previous = self.l.installed.clone();
                self.l.binding = Some(self.f.begin(self.l.image.clone()));
                self.l.phase = Some(Phase::Upgrading);
            }
            Op::Probe => {
                self.f.probe(self.l.binding.unwrap());
                if probe_target {
                    self.l.phase = Some(Phase::IdentityReview);
                }
            }
            Op::Cancel => {
                let actual = self.f.d.cancel_firmware().unwrap();
                if matches!(self.l.phase, Some(Phase::Upgrading | Phase::OutcomeUnknown)) {
                    self.l.phase = Some(Phase::OutcomeUnknown);
                }
                assert_eq!(
                    Some(actual.phase),
                    self.l.phase,
                    "postcommit cancel cannot fabricate cancellation/success"
                );
            }
            Op::RejectProbe => {
                self.f
                    .refused(self.l.binding.unwrap(), true, "firmware_phase_changed")
            }
            Op::RejectAccept => {
                self.f
                    .refused(self.l.binding.unwrap(), false, "firmware_phase_changed")
            }
            Op::HistoricalProbe => self
                .f
                .refused(self.old.unwrap(), true, "connection_changed"),
            Op::HistoricalAccept => {
                self.f
                    .refused(self.old.unwrap(), false, "firmware_phase_changed")
            }
            Op::RejectConnect | Op::RejectBegin => {
                let before = self.f.public();
                let wire = self.f.outgoing();
                let model = self.f.query();
                let code = match op {
                    Op::RejectConnect => self.f.d.connect().map(|_| ()).unwrap_err(),
                    Op::RejectBegin => self
                        .f
                        .d
                        .begin_firmware(self.l.image.clone(), self.f.d.connection_snapshot().epoch)
                        .map(|_| ())
                        .unwrap_err(),
                    _ => unreachable!(),
                };
                assert_eq!(
                    code.code(),
                    if matches!(op, Op::RejectConnect) {
                        "device_busy"
                    } else {
                        "connection_changed"
                    }
                );
                assert_eq!(self.f.public(), before);
                assert_eq!(self.f.outgoing(), wire);
                assert_eq!(self.f.query(), model);
            }
            Op::Accept => {
                let old_epoch = self.f.d.connection_snapshot().epoch;
                assert_eq!(
                    self.f
                        .d
                        .accept_firmware_identity(self.l.binding.unwrap())
                        .unwrap()
                        .phase,
                    Phase::Succeeded
                );
                assert!(self.f.d.connection_snapshot().epoch > old_epoch);
                assert!(self.f.d.snapshot().last_success.is_none());
                self.l.phase = Some(Phase::Succeeded);
            }
            Op::Connect => {
                let old_epoch = self.f.d.connection_snapshot().epoch;
                self.f.connect();
                assert!(self.f.d.connection_snapshot().epoch > old_epoch);
                assert_eq!(
                    self.f
                        .d
                        .snapshot()
                        .last_success
                        .unwrap()
                        .identity
                        .firmware
                        .as_deref(),
                    Some(self.l.installed.as_str())
                );
            }
            Op::Shutdown => {
                self.f.device_owner.shutdown(SHUTDOWN_LIMIT).unwrap();
            }
        }
        self.check();
        writeln!(self.trace,"{}",json!({"event":"command_complete","index":self.calls,"expected_phase":self.l.phase,"observed":self.f.public()})).unwrap();
        self.trace.flush().unwrap();
    }
    fn outcome(&mut self, applied: bool) {
        let token = self.f.query()["firmware_attempt"]["token"].clone();
        for command in [
            json!({"action":"firmware_outcome","token":token,"result":if applied{"apply"}else{"fail"}}),
            json!({"action":"firmware_reboot","token":token}),
        ] {
            assert_eq!(self.f.h.operator(command).unwrap()["ok"], true);
        }
        if applied {
            self.l.installed = self.l.image.package().application_version.clone().unwrap();
        }
        assert_eq!(self.f.query()["installed_firmware"], self.l.installed);
        assert_eq!(
            self.f.query()["firmware_attempt"]["outcome"],
            if applied { "apply" } else { "fail" }
        );
        writeln!(self.trace,"{}",json!({"event":"operator_outcome","applied":applied,"token":token,"expected_installed":self.l.installed,"counts_as_controller_command":false})).unwrap();
    }
}
fn third_image() -> Arc<VerifiedImage> {
    let bytes: Vec<u8> = (0..65_541).map(|n| ((n + 2) % 251) as u8).collect();
    let mut package = image(true).package().clone();
    package.application_version = Some("40.41.020.2020.01.ht4".into());
    package.size = bytes.len() as u64;
    package.md5 = format!("{:x}", Md5::digest(&bytes));
    Arc::new(verify_reader(&package, &bytes[..], |_, _| true).unwrap())
}
fn audit(f: &Fixture, images: &[Arc<VerifiedImage>]) -> Value {
    let bytes = fs::read(f.path.join("wire.jsonl")).unwrap();
    assert!(bytes.ends_with(b"\n"));
    let summary: Value =
        serde_json::from_slice(&fs::read(f.path.join("wire-summary.json")).unwrap()).unwrap();
    assert_eq!(summary["recorded_bytes"], bytes.len());
    assert_eq!(summary["dropped_frames"], 0);
    let packets = f.packets();
    let mut requests = vec![];
    let mut responses = vec![];
    let mut chunks: BTreeMap<u64, Vec<(usize, Vec<u8>)>> = BTreeMap::new();
    for (i, (row, payload)) in packets.iter().enumerate() {
        assert_eq!(row["seq"], i + 1);
        assert_eq!(row["size"], payload.len());
        assert_eq!(row["sha256"], format!("{:x}", Sha256::digest(payload)));
        let (kind, body) = lasercraft_simulator::wire::decode(payload).unwrap();
        if kind == 4 {
            let message = lasercraft_simulator::wire::parse(body).unwrap();
            if row["direction"] == "client → simulator" {
                requests.push((row.clone(), message));
            } else {
                responses.push((row.clone(), message));
            }
        } else if kind == 0xa1 && row["direction"] == "client → simulator" {
            assert_eq!(row["channel"], "file_stream");
            assert!(body.len() > 7);
            assert_eq!(&body[..2], &[0x81, 1]);
            let offset = body[2..7]
                .iter()
                .fold(0usize, |v, b| (v << 8) | usize::from(*b));
            chunks
                .entry(row["connection"].as_u64().unwrap())
                .or_default()
                .push((offset, body[7..].to_vec()));
        }
    }
    let upgrades = requests
        .iter()
        .filter(|(_, r)| r["url"] == "/v1/device/upgrade-mode")
        .collect::<Vec<_>>();
    assert_eq!(
        upgrades.len(),
        6,
        "no duplicate or missing firmware execution"
    );
    for pair in upgrades.as_chunks::<2>().0 {
        assert_eq!(pair[0].1["params"], json!({"mode":"ready"}));
        assert_eq!(
            pair[0].1["data"],
            json!({"force_upgrade":"1","machine_type":"MLM"})
        );
        assert_eq!(pair[1].1["params"], json!({"mode":"upgrade"}));
        assert_eq!(
            pair[1].1["data"],
            json!({"force_upgrade":1,"action":"burn","atomm":1})
        );
        assert_eq!(pair[0].0["connection"], pair[1].0["connection"]);
    }
    for (row, request) in &upgrades {
        let replies = responses
            .iter()
            .filter(|(r, v)| {
                r["connection"] == row["connection"]
                    && v["transactionId"] == request["transactionId"]
                    && v["type"] == "response"
            })
            .collect::<Vec<_>>();
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0].1["code"], 0);
        assert!(replies[0].0["seq"].as_u64() > row["seq"].as_u64());
    }
    let negotiations = requests
        .iter()
        .filter(|(_, r)| r["url"] == "/v1/filetransfer/upload")
        .collect::<Vec<_>>();
    assert_eq!(negotiations.len(), 3);
    for ((_, r), image) in negotiations.iter().zip(images) {
        assert_eq!(r["data"]["filetype"], 2);
        assert_eq!(r["data"]["filesize"], image.bytes().len());
        assert_eq!(r["data"]["digestdata"], image.package().md5);
    }
    assert_eq!(chunks.len(), 3);
    let mut raw = vec![];
    for ranges in chunks.values_mut() {
        ranges.sort_by_key(|(offset, _)| *offset);
        let mut bytes = vec![];
        for (offset, chunk) in ranges {
            assert_eq!(*offset, bytes.len(), "duplicate/missing image bytes");
            bytes.extend_from_slice(chunk);
        }
        raw.push(bytes);
    }
    for image in images {
        assert_eq!(
            raw.iter().filter(|b| b.as_slice() == image.bytes()).count(),
            1
        );
    }
    assert!(
        !requests
            .iter()
            .any(|(_, r)| r["url"] == "/v1/processing/upload/config"
                || r["url"] == "/v1/processing/state")
    );
    json!({"capture_rows":packets.len(),"sha256":format!("{:x}",Sha256::digest(bytes)),"ready":3,"commit":3,"type2_negotiations":3,"file_connections":chunks.keys().collect::<Vec<_>>(),"joined_workers":f.joined,"drops":0})
}
const BUSY: [Op; 5] = [
    Op::Probe,
    Op::Cancel,
    Op::RejectAccept,
    Op::RejectConnect,
    Op::RejectBegin,
];
const HISTORY: [Op; 7] = [
    Op::Probe,
    Op::Cancel,
    Op::RejectAccept,
    Op::RejectConnect,
    Op::RejectBegin,
    Op::HistoricalProbe,
    Op::HistoricalAccept,
];
#[test]
fn seeded_system_firmware_controller_commands() {
    let count: u64 = std::env::var("LASERCRAFT_FIRMWARE_SEQUENCE_SEEDS")
        .map(|s| s.parse().unwrap())
        .unwrap_or(1);
    let start: u64 = std::env::var("LASERCRAFT_FIRMWARE_SEQUENCE_START_SEED")
        .map(|s| s.parse().unwrap())
        .unwrap_or(0);
    assert!((1..=100).contains(&count) && start < 100 && count <= 100 - start);
    let base = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../target/reliability"));
    let batch = base
        .join("firmware-sequences")
        .join(format!("{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&batch).unwrap();
    eprintln!("Firmware sequences: {}", batch.display());
    fs::write(batch.join("manifest.json"),serde_json::to_vec_pretty(&json!({"start":start,"seeds":count,"commands_per_seed":100,"updates_per_seed":3,"source_sha256":format!("{:x}",Sha256::digest(include_bytes!("firmware_sequences.rs"))),"parent_source_sha256":format!("{:x}",Sha256::digest(include_bytes!("../firmware_lifecycle_tests.rs"))),"lock_sha256":format!("{:x}",Sha256::digest(include_bytes!("../../../../Cargo.lock"))),"scope":"SystemTime controller;2applied accepted,1failed unresolved;100commands not100installations;constructor configure/connect2additional commands, poll/operator/receipt excluded"})).unwrap()).unwrap();
    let mut totals = BTreeMap::<String, usize>::new();
    for index in start..start + count {
        let seed = 0x4649_524d_0000_0000 + index;
        let mut rng = StdRng::seed_from_u64(seed);
        let before = resources();
        let images = [image(false), image(true), third_image()];
        let f = Fixture::new();
        let path = batch.join(format!("seed-{index:03}.json"));
        let mut s = Sequence {
            trace: fs::File::create(f.path.join("commands.jsonl")).unwrap(),
            f,
            l: Ledger {
                phase: None,
                binding: None,
                previous: String::new(),
                installed: lasercraft::identity::SIMULATOR_FIRMWARE.into(),
                image: images[0].clone(),
            },
            old: None,
            calls: 0,
            seen: BTreeMap::new(),
        };
        for (cycle, image) in images.iter().enumerate() {
            s.l.image = image.clone();
            s.command(Op::Begin, false);
            let forced = if cycle == 0 {
                vec![
                    Op::Probe,
                    Op::Cancel,
                    Op::Probe,
                    Op::RejectAccept,
                    Op::RejectConnect,
                    Op::RejectBegin,
                ]
            } else {
                vec![
                    Op::HistoricalProbe,
                    Op::HistoricalAccept,
                    Op::Probe,
                    Op::RejectAccept,
                    Op::RejectConnect,
                    Op::RejectBegin,
                ]
            };
            let length = if cycle == 0 { 10 } else { 12 };
            for i in 0..length {
                let op = if i < forced.len() {
                    forced[i]
                } else if cycle == 0 {
                    BUSY[rng.random_range(0..BUSY.len())]
                } else if cycle == 1 {
                    HISTORY[rng.random_range(0..HISTORY.len())]
                } else {
                    let choices = [
                        Op::Probe,
                        Op::RejectAccept,
                        Op::RejectConnect,
                        Op::RejectBegin,
                        Op::HistoricalProbe,
                        Op::HistoricalAccept,
                    ];
                    choices[rng.random_range(0..choices.len())]
                };
                s.command(op, false);
            }
            s.outcome(cycle < 2);
            s.command(Op::Probe, cycle < 2);
            if cycle < 2 {
                let choices = if cycle == 0 {
                    vec![Op::RejectProbe, Op::Cancel, Op::RejectConnect]
                } else {
                    vec![
                        Op::RejectProbe,
                        Op::Cancel,
                        Op::RejectConnect,
                        Op::HistoricalAccept,
                    ]
                };
                for i in 0..10 {
                    let op = if i < choices.len() {
                        choices[i]
                    } else {
                        choices[rng.random_range(0..choices.len())]
                    };
                    s.command(op, false);
                }
                s.command(Op::Accept, false);
                s.command(Op::Connect, false);
                if cycle == 0 {
                    s.old = s.l.binding;
                }
            }
        }
        // Fail/reboot leaves the prior identity; no reset or invented resolution.
        assert_eq!(s.l.phase, Some(Phase::Upgrading));
        for i in 0..35 {
            let forced = [
                Op::Probe,
                Op::Cancel,
                Op::Probe,
                Op::RejectAccept,
                Op::RejectConnect,
                Op::RejectBegin,
                Op::HistoricalProbe,
                Op::HistoricalAccept,
            ];
            s.command(
                if i < forced.len() {
                    forced[i]
                } else {
                    HISTORY[rng.random_range(0..HISTORY.len())]
                },
                false,
            );
        }
        assert_eq!(s.l.phase, Some(Phase::OutcomeUnknown));
        s.command(Op::Shutdown, false);
        assert_eq!(s.calls, 100);
        if !s.f.h.connector.workers.lock().unwrap().is_empty() {
            s.f.retired();
        }
        s.f.h.shutdown().unwrap();
        let final_audit = audit(&s.f, &images);
        let receipt = json!({"seed_index":index,"seed":seed,"fixture":s.f.path,"commands":s.calls,"class_counts":s.seen,"updates":3,"applied":2,"failed_unresolved":1,"final_phase":s.l.phase,"captured_old":s.old,"current":s.l.binding,"audit":final_audit,"resources_before":before});
        for (k, v) in &s.seen {
            *totals.entry(k.clone()).or_default() += v;
        }
        let fixture = s.f.path.clone();
        drop(s);
        let after = resources();
        fs::write(
            path,
            serde_json::to_vec_pretty(
                &json!({"receipt":receipt,"resources_after_join_and_drop":after}),
            )
            .unwrap(),
        )
        .unwrap();
        println!(
            "firmware-seed {index:03} commands100 updates3 fixture {}",
            fixture.display()
        );
    }
    fs::write(batch.join("completed.json"),serde_json::to_vec_pretty(&json!({"completed_seeds":count,"commands":count*100,"updates":count*3,"class_totals":totals})).unwrap()).unwrap();
}
