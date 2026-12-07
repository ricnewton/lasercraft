//! Local native review state; no socket work and no serialized live provenance.
use lasercraft::{
    ErrorCode, device::GuestProfileSetup, placement_evidence::PlacementObservationSummary,
    placement_setup::LocalDistanceObservation,
};
use serde_json::{Value, json};
use std::{
    fs::{self, File},
    io::Read,
    os::unix::fs::MetadataExt,
    path::Path,
    sync::Arc,
};

const MAX_PROFILE_BYTES: u64 = 16_384;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProfileTicket {
    pub serial: u64,
    pub epoch: u64,
}
pub struct LoadedProfile {
    pub fields: Value,
    pub label: String,
    pub ticket: ProfileTicket,
}

pub fn load_profile(path: &Path, ticket: ProfileTicket) -> Result<LoadedProfile, String> {
    let before = fs::symlink_metadata(path).map_err(|_| "Connection setup unavailable")?;
    if !before.file_type().is_file() || before.len() > MAX_PROFILE_BYTES {
        return Err("Connection setup must be a regular JSON file of at most 16384 bytes".into());
    }
    let file = File::open(path).map_err(|_| "Connection setup unavailable")?;
    let after = file
        .metadata()
        .map_err(|_| "Connection setup unavailable")?;
    if !after.is_file()
        || before.dev() != after.dev()
        || before.ino() != after.ino()
        || after.len() > MAX_PROFILE_BYTES
    {
        return Err("Connection setup changed while opening".into());
    }
    let mut bytes = Vec::with_capacity(after.len() as usize);
    file.take(MAX_PROFILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "Connection setup read failed")?;
    if bytes.len() as u64 > MAX_PROFILE_BYTES {
        return Err("Connection setup exceeds 16384 bytes".into());
    }
    let setup: GuestProfileSetup =
        serde_json::from_slice(&bytes).map_err(|_| "The connection setup file is not valid")?;
    if setup.expected_identity.firmware.is_none() {
        return Err("The connection setup must name the machine's firmware version".into());
    }
    let label = format!(
        "{}:{} · {} / {}W · firmware {}\nCertificate SHA-256 {}",
        setup.ip,
        setup.port,
        setup.expected_identity.machine_type,
        setup.expected_identity.laser_power,
        setup
            .expected_identity
            .firmware
            .as_deref()
            .unwrap_or("unknown"),
        setup.leaf_sha256
    );
    let fields = json!({"ip":setup.ip,"port":setup.port,"leaf_sha256":setup.leaf_sha256,"timezone":setup.timezone,"expected_identity":setup.expected_identity});
    // Reuse the shared strict validator on an inert owner. Configure never
    // connects; this instance has no retained socket or worker.
    lasercraft::device::DeviceOwner::new(None)
        .client()
        .configure_guest(setup, 0)
        .map_err(|code| format!("Invalid connection setup: {code}"))?;
    Ok(LoadedProfile {
        fields,
        label,
        ticket,
    })
}

#[derive(Default)]
pub struct PlacementUi {
    pub observation: Option<PlacementObservationSummary>,
    pub distance: Option<Arc<LocalDistanceObservation>>,
    pub unchanged: bool,
    pub loaded: Option<LoadedProfile>,
    pub dialog: Option<ProfileTicket>,
    serial: u64,
    last_age_repaint: Option<std::time::Instant>,
    pub epoch: Option<u64>,
    pub message: String,
}
impl PlacementUi {
    /// Repaint age labels only. This never changes either observation's clocks.
    pub fn age_repaint_due(&mut self, now: std::time::Instant) -> bool {
        if self.distance.is_none() && self.observation.is_none() {
            return false;
        }
        if self.last_age_repaint.is_none_or(|previous| {
            now.saturating_duration_since(previous) >= std::time::Duration::from_secs(1)
        }) {
            self.last_age_repaint = Some(now);
            true
        } else {
            false
        }
    }

    pub fn open_profile(&mut self, authoritative_epoch: u64) -> ProfileTicket {
        self.serial = self.serial.wrapping_add(1);
        let ticket = ProfileTicket {
            serial: self.serial,
            epoch: authoritative_epoch,
        };
        self.dialog = Some(ticket);
        self.loaded = None;
        ticket
    }
    pub fn accepts_profile(&self, ticket: ProfileTicket, current_epoch: u64) -> bool {
        self.dialog == Some(ticket) && ticket.epoch == current_epoch
    }
    pub fn accept_profile(
        &mut self,
        ticket: ProfileTicket,
        current_epoch: u64,
        result: Result<LoadedProfile, String>,
    ) -> bool {
        if !self.accepts_profile(ticket, current_epoch) {
            return false;
        }
        self.dialog = None;
        match result {
            Ok(profile) => {
                self.loaded = Some(profile);
                self.message = "Connection setup loaded for review; not connected".into();
            }
            Err(error) => self.message = error,
        }
        true
    }
    pub fn observe_epoch(&mut self, epoch: u64) -> bool {
        if self.epoch == Some(epoch) {
            return false;
        }
        self.epoch = Some(epoch);
        self.observation = None;
        self.distance = None;
        self.unchanged = false;
        true
    }
    /// Value edits remove authority; they never mint a replacement timestamp.
    pub fn distance_edited(&mut self) {
        self.distance = None;
        self.unchanged = false;
    }
    pub fn measured_now(&mut self, distance_mm: f64) -> Result<(), &'static str> {
        self.distance = Some(Arc::new(
            LocalDistanceObservation::measured_now(distance_mm, true).map_err(|e| e.code())?,
        ));
        self.unchanged = false;
        self.message =
            "New manual reading recorded; acknowledge unchanged physical setup before adoption"
                .into();
        Ok(())
    }
    pub fn ready(
        &self,
        epoch: u64,
        draft_distance: f64,
    ) -> Result<(String, Arc<LocalDistanceObservation>), &'static str> {
        let observation = self
            .observation
            .as_ref()
            .ok_or("Read the machine position first")?;
        if !observation.fresh
            || !observation.current_binding
            || observation.connection_epoch != epoch
        {
            return Err("The machine position is out of date; read it again");
        }
        if !self.unchanged {
            return Err("Confirm that the machine setup has not changed");
        }
        let distance = self
            .distance
            .as_ref()
            .filter(|distance| distance.distance_mm() == draft_distance)
            .ok_or("Record the actual manual reading with I measured this now")?;
        Ok((observation.observation_id.clone(), distance.clone()))
    }
    pub fn distance_label(&self) -> String {
        self.distance.as_ref().map_or_else(
            || "No actual-time manual reading recorded".into(),
            |distance| {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .ok()
                    .map(|value| value.as_millis());
                let age = now
                    .and_then(|now| now.checked_sub(u128::from(distance.observed_at_ms())))
                    .map_or("future/clock changed".into(), |age| {
                        format!("{}s old", age / 1000)
                    });
                format!(
                    "Manual reading {} mm · observed {} ms UTC · {age} · expires after 15 minutes",
                    distance.distance_mm(),
                    distance.observed_at_ms()
                )
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn repaint_tick_does_not_renew_manual_reading() {
        let mut ui = PlacementUi::default();
        let now = std::time::Instant::now();
        assert!(!ui.age_repaint_due(now));
        ui.measured_now(10.).unwrap();
        let original = ui.distance.as_ref().unwrap().clone();
        assert!(ui.age_repaint_due(now));
        assert!(!ui.age_repaint_due(now + std::time::Duration::from_millis(999)));
        assert!(ui.age_repaint_due(now + std::time::Duration::from_secs(1)));
        assert!(Arc::ptr_eq(&original, ui.distance.as_ref().unwrap()));
        assert_eq!(
            original.observed_at_ms(),
            ui.distance.as_ref().unwrap().observed_at_ms()
        );
    }
    #[test]
    fn dialog_uses_authoritative_open_epoch_and_refuses_later_change() {
        let mut ui = PlacementUi {
            epoch: Some(2),
            ..Default::default()
        };
        let ticket = ui.open_profile(3);
        assert!(ui.accepts_profile(ticket, 3));
        assert!(!ui.accepts_profile(ticket, 4));
        let newer = ui.open_profile(3);
        assert!(!ui.accepts_profile(ticket, 3));
        assert!(ui.accepts_profile(newer, 3));
    }
    #[test]
    fn edits_and_review_never_replace_measurement_capsule() {
        let mut ui = PlacementUi::default();
        ui.measured_now(10.0).unwrap();
        let original = ui.distance.as_ref().unwrap().clone();
        let timestamp = original.observed_at_ms();
        ui.unchanged = true;
        ui.unchanged = false;
        ui.unchanged = true;
        assert!(Arc::ptr_eq(&original, ui.distance.as_ref().unwrap()));
        assert_eq!(ui.distance.as_ref().unwrap().observed_at_ms(), timestamp);
        ui.distance_edited();
        assert!(ui.distance.is_none());
        assert!(!ui.unchanged);
        assert_eq!(original.distance_mm(), 10.0);
        ui.measured_now(11.0).unwrap();
        assert!(!Arc::ptr_eq(&original, ui.distance.as_ref().unwrap()));
    }
    #[test]
    fn loader_bounds_regular_file_schema_and_exact_firmware() {
        let dir =
            std::env::temp_dir().join(format!("lasercraft-native-profile-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("guest.json");
        let ticket = ProfileTicket {
            serial: 1,
            epoch: 2,
        };
        let profile = json!({"ip":"127.0.0.1","port":28900,"leaf_sha256":"ab".repeat(32),"timezone":"UTC","expected_identity":{"machine_type":"M1 Ultra","laser_power":20.0,"firmware":"test-v1"}});
        fs::write(&path, serde_json::to_vec(&profile).unwrap()).unwrap();
        assert!(load_profile(&path, ticket).is_ok());
        let mut unknown = profile.clone();
        unknown["token"] = json!("not-admitted");
        fs::write(&path, unknown.to_string()).unwrap();
        assert!(load_profile(&path, ticket).is_err());
        let mut missing = profile;
        missing["expected_identity"]["firmware"] = Value::Null;
        fs::write(&path, missing.to_string()).unwrap();
        assert!(load_profile(&path, ticket).is_err());
        fs::write(&path, vec![b' '; 16385]).unwrap();
        assert!(load_profile(&path, ticket).is_err());
        let link = dir.join("link.json");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(load_profile(&link, ticket).is_err());
        assert!(load_profile(&dir, ticket).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
