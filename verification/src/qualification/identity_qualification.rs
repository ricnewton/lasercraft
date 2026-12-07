//! Explicit one-shot identity qualification from a private JSON configuration.
//!
//! This example is intentionally separate from the GUI and ordinary CLI/MCP.

#[cfg(target_os = "linux")]
use lasercraft_verification::support::private_qualification;

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("identity qualification needs Linux (private files through /proc)");
    std::process::exit(2);
}

#[cfg(target_os = "linux")]
fn main() {
    match unix::run() {
        Ok(outcome) => {
            println!("{}", outcome.summary);
            if let Some(warning) = outcome.storage_warning {
                eprintln!("identity qualification storage failed: {warning}");
                std::process::exit(1);
            }
            if outcome.device_error {
                eprintln!("identity qualification: device returned an error response");
                std::process::exit(2);
            }
        }
        Err(category) => {
            eprintln!("identity qualification failed: {category}");
            std::process::exit(1);
        }
    }
}

#[cfg(target_os = "linux")]
mod unix {
    use super::private_qualification::{RawReservation, output_state, parse_pin, read_config};
    use lasercraft::identity::{IdentityResponse, project_public_identity};
    use lasercraft::transport::{
        IdentityCall, QualificationEndpoint, TransportError, qualify_identity_once,
    };
    use serde::Deserialize;
    use serde_json::{Value, json};
    use std::env;
    use std::net::{IpAddr, SocketAddr};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Config {
        ip: IpAddr,
        port: u16,
        leaf_sha256: String,
        origin: String,
        session_id: String,
        connect_timeout_ms: u64,
        io_timeout_ms: u64,
        overall_timeout_ms: u64,
        raw_output_path: Option<PathBuf>,
    }

    pub struct Outcome {
        pub summary: String,
        pub storage_warning: Option<&'static str>,
        pub device_error: bool,
    }

    pub fn run() -> Result<Outcome, &'static str> {
        let mut args = env::args_os();
        let _program = args.next();
        let path = args
            .next()
            .ok_or("expected one private configuration path")?;
        if args.next().is_some() {
            return Err("expected one private configuration path");
        }
        let config: Config = read_config(Path::new(&path))?;
        let pin = parse_pin(&config.leaf_sha256)?;
        let reservation = config
            .raw_output_path
            .as_deref()
            .map(RawReservation::new)
            .transpose()?;
        let address = SocketAddr::new(config.ip, config.port);
        let endpoint = QualificationEndpoint {
            address,
            session_id: config.session_id,
            origin: config.origin,
            leaf_sha256: pin,
        };
        let timestamp_ms = u64::try_from(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(|_| "system clock is before Unix epoch")?
                .as_millis(),
        )
        .map_err(|_| "system timestamp is out of range")?;
        let call = IdentityCall {
            timestamp_ms,
            transaction_id: 1,
            connect_timeout: Duration::from_millis(config.connect_timeout_ms),
            io_timeout: Duration::from_millis(config.io_timeout_ms),
            overall_timeout: Duration::from_millis(config.overall_timeout_ms),
        };
        match qualify_identity_once(&endpoint, call) {
            Ok(response) => {
                let storage_warning = save_raw(reservation, &response.reply).err();
                let summary = success_summary(
                    &response,
                    output_state(config.raw_output_path.is_some(), storage_warning),
                );
                Ok(Outcome {
                    summary: serde_json::to_string(&summary)
                        .map_err(|_| "summary serialization failed")?,
                    storage_warning,
                    device_error: false,
                })
            }
            Err(TransportError::Device(response)) => {
                let storage_warning = save_raw(reservation, &response.reply).err();
                let summary = json!({
                    "status": "device_error",
                    "raw_output": output_state(config.raw_output_path.is_some(), storage_warning),
                });
                Ok(Outcome {
                    summary: serde_json::to_string(&summary)
                        .map_err(|_| "summary serialization failed")?,
                    storage_warning,
                    device_error: true,
                })
            }
            Err(error) => Err(error_category(error)),
        }
    }

    fn success_summary(response: &IdentityResponse, raw_output: &str) -> Value {
        let public = project_public_identity(response).unwrap_or_default();
        json!({
            "status": "identity_response",
            "machine_type": public.machine_type,
            "firmware": public.firmware,
            "laser_power": public.laser_power,
            "raw_output": raw_output,
        })
    }

    fn save_raw(reservation: Option<RawReservation>, reply: &Value) -> Result<(), &'static str> {
        let Some(reservation) = reservation else {
            return Ok(());
        };
        let raw =
            serde_json::to_vec_pretty(reply).map_err(|_| "raw response serialization failed")?;
        reservation.commit(&raw)
    }

    fn error_category(error: TransportError) -> &'static str {
        match error {
            TransportError::InvalidConfiguration(_) | TransportError::Start(_) => {
                "invalid qualification configuration"
            }
            TransportError::Timeout => "timeout",
            TransportError::Cancelled => "cancelled",
            TransportError::Disconnected => "connection closed",
            TransportError::Io(_) | TransportError::Tls(_) => "TLS or socket failure",
            TransportError::WebSocket(_) => "WebSocket failure",
            TransportError::WrongMessageType
            | TransportError::OversizedMessage
            | TransportError::TooManyUnsolicitedMessages
            | TransportError::InvalidIdentityFrame(_) => "invalid identity response",
            TransportError::Device(_) => "device returned an error response",
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs;
        use std::os::unix::fs::{PermissionsExt, symlink};

        #[test]
        fn summary_projects_nested_firmware_without_private_reply_fields() {
            let data = json!({
                "machineType": "M1 Ultra",
                "firmware": {"package_version":"v1","accessory":"synthetic-accessory-canary"},
                "laserPower": 20.0,
                "serial": "synthetic-serial-canary",
                "network": {"ip":"synthetic-network-canary"}
            });
            let response = IdentityResponse {
                reply: json!({"data":data,"token":"synthetic-token-canary"}),
                code: 0,
                message: "synthetic-message-canary".into(),
                data,
            };
            let summary = success_summary(&response, "not_requested");
            assert_eq!(summary["machine_type"], "M1 Ultra");
            assert_eq!(summary["firmware"], "v1");
            assert_eq!(summary["laser_power"], 20.0);
            let rendered = summary.to_string();
            for canary in [
                "synthetic-accessory-canary",
                "synthetic-serial-canary",
                "synthetic-network-canary",
                "synthetic-token-canary",
                "synthetic-message-canary",
            ] {
                assert!(!rendered.contains(canary));
            }
        }

        #[test]
        fn pin_parser_rejects_nonhex_and_wrong_length() {
            assert_eq!(parse_pin(&"ab".repeat(32)).unwrap(), [0xab; 32]);
            assert!(parse_pin("abc").is_err());
            assert!(parse_pin(&"gg".repeat(32)).is_err());
        }

        #[test]
        fn output_is_private_and_never_overwritten() {
            let directory = env::temp_dir().join(format!(
                "lasercraft-qualification-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&directory).unwrap();
            let path = directory.join("response.json");
            RawReservation::new(&path)
                .unwrap()
                .commit(b"secret")
                .unwrap();
            assert_eq!(fs::read(&path).unwrap(), b"secret");
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
            assert_eq!(
                RawReservation::new(&path)
                    .and_then(|reservation| reservation.commit(b"replacement")),
                Err("raw output already exists")
            );
            assert_eq!(fs::read(&path).unwrap(), b"secret");
            fs::remove_dir_all(directory).unwrap();
        }

        #[test]
        fn private_config_and_reserved_output_are_checked_before_network() {
            let directory = env::temp_dir().join(format!(
                "lasercraft-qualification-config-{}-{}",
                std::process::id(),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            fs::create_dir(&directory).unwrap();
            let config = directory.join("config.json");
            fs::write(&config, br#"{"ip":"192.0.2.1","port":28900,"leaf_sha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","origin":"atomm://renderer","session_id":"550e8400-e29b-41d4-a716-446655440000","connect_timeout_ms":100,"io_timeout_ms":100,"overall_timeout_ms":200}"#).unwrap();
            fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
            assert!(read_config::<Config>(&config).is_ok());
            fs::set_permissions(&config, fs::Permissions::from_mode(0o644)).unwrap();
            assert!(matches!(
                read_config::<Config>(&config),
                Err("configuration must have private permissions")
            ));
            let link = directory.join("config-link.json");
            symlink(&config, &link).unwrap();
            assert!(matches!(
                read_config::<Config>(&link),
                Err("configuration must be a regular file")
            ));

            let output = directory.join("reply.json");
            let reserved = RawReservation::new(&output).unwrap();
            assert!(!output.exists());
            drop(reserved);
            assert_eq!(fs::read_dir(&directory).unwrap().count(), 2);
            fs::remove_dir_all(directory).unwrap();
        }
    }
}
