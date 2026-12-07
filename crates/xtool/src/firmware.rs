//! Source-derived M1 Ultra firmware catalogue and bounded image acquisition.
//! These functions perform no device I/O. Run acquisition off the GUI thread.
use md5::Md5;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::time::Duration;

pub const MAIN_CONTENT_ID: &str = "xTool-m1-ultra-firmware";
pub const LATEST_URL: &str = "https://api.xtool.com/efficacy/v1/packages/version/latest";
pub const MAX_IMAGE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_METADATA_BYTES: usize = 2_000_000;

/// Preserve vendor release and component spellings; neither proves installed identity.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
    pub release_version: String,
    pub application_version: Option<String>,
    pub minimum_app_version: Option<String>,
    pub minimum_extension_version: Option<String>,
    pub release_notes: String,
    pub required: bool,
    pub name: String,
    pub url: String,
    pub size: u64,
    pub md5: String,
}

/// Construct only after exact length and published MD5 validation. SHA-256 is a
/// local immutable image identifier, not a vendor signature or flash permission.
#[derive(Debug)]
pub struct VerifiedImage {
    package: Package,
    bytes: Vec<u8>,
    sha256: String,
}
impl VerifiedImage {
    pub fn package(&self) -> &Package {
        &self.package
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

fn text(value: &Value, key: &str, limit: usize) -> Result<String, String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= limit && !s.chars().any(char::is_control))
        .map(str::to_owned)
        .ok_or_else(|| format!("Invalid firmware metadata: {key}"))
}
fn optional_text(value: &Value, key: &str) -> Result<Option<String>, String> {
    match value.get(key) {
        None | Some(Value::Null) => Ok(None),
        _ => text(value, key, 128).map(Some),
    }
}
fn valid_url(url: &str) -> bool {
    // Pinned official storage origins. Redirects are disabled; arbitrary metadata
    // must not turn firmware download into a request to a local device or service.
    [
        "https://storage.atomm.com/efficacy/atomm-package/",
        "https://storage-us.xtool.com/efficacy/atomm-package/",
    ]
    .iter()
    .any(|prefix| url.starts_with(prefix))
        && url.len() <= 4096
        && !url
            .chars()
            .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
}
pub fn validate_package(package: &Package) -> Result<(), String> {
    let valid_text =
        |s: &str, limit| !s.is_empty() && s.len() <= limit && !s.chars().any(char::is_control);
    if !valid_text(&package.release_version, 128)
        || !valid_text(&package.name, 256)
        || package.release_notes.len() > 32_768
        || [
            &package.application_version,
            &package.minimum_app_version,
            &package.minimum_extension_version,
        ]
        .iter()
        .any(|field| field.as_ref().is_some_and(|s| !valid_text(s, 128)))
    {
        return Err("Invalid firmware package text".into());
    }
    if !(1..=MAX_IMAGE_BYTES).contains(&package.size)
        || !valid_url(&package.url)
        || package.md5.len() != 32
        || !package
            .md5
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return Err("Invalid firmware image size, URL or MD5".into());
    }
    Ok(())
}

pub fn check_request(installed_version: &str) -> Result<Value, String> {
    if installed_version.is_empty()
        || installed_version.len() > 128
        || !installed_version.is_ascii()
        || installed_version.chars().any(char::is_control)
    {
        return Err("Invalid installed firmware version".into());
    }
    Ok(
        json!({"domain":"atomm", "region":"us", "contentId":MAIN_CONTENT_ID,
        "deviceId":"", "packages":[{"contentId":MAIN_CONTENT_ID,
        "contentVersion":installed_version}]}),
    )
}

/// Parse the main package only. Accessory packages have different upload contracts.
/// Empty server data means no offered update; malformed data is always an error.
pub fn parse_latest(bytes: &[u8]) -> Result<Option<Package>, String> {
    if bytes.len() > MAX_METADATA_BYTES {
        return Err("Firmware metadata is too large".into());
    }
    let root: Value = serde_json::from_slice(bytes).map_err(|_| "Invalid firmware JSON")?;
    if root["code"].as_i64() != Some(0) {
        return Err("Firmware service rejected the query".into());
    }
    let rows = root["data"]
        .as_array()
        .filter(|rows| rows.len() <= 64)
        .ok_or("Invalid firmware package list")?;
    let mut result = None;
    for row in rows {
        let id = text(row, "id", 128)?;
        if id != MAIN_CONTENT_ID {
            continue;
        }
        if result.is_some() {
            return Err("Duplicate main firmware package".into());
        }
        let contents = row["contents"]
            .as_array()
            .filter(|v| v.len() == 1)
            .ok_or("Unsupported main firmware package contents")?;
        let file = &contents[0];
        let notes = row["description"]["en"].as_str().unwrap_or("");
        if notes.len() > 32_768 {
            return Err("Firmware release notes are too large".into());
        }
        let advice = row["advice"].as_u64().ok_or("Invalid firmware advice")?;
        let package = Package {
            release_version: text(row, "version", 128)?,
            application_version: optional_text(&row["extra"], "master_h3_laserservice")?,
            minimum_app_version: optional_text(&row["extra"], "minAppVersion")?,
            minimum_extension_version: optional_text(&row["extra"], "minExtVersion")?,
            release_notes: notes.to_owned(),
            required: advice == 1,
            name: text(file, "name", 256)?,
            url: text(file, "url", 4096)?,
            size: file["fileSize"].as_u64().ok_or("Invalid firmware size")?,
            md5: text(file, "md5", 32)?.to_ascii_lowercase(),
        };
        validate_package(&package)?;
        result = Some(package);
    }
    Ok(result)
}

fn agent(timeout: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .https_only(true)
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(timeout))
        .build()
        .into()
}
pub fn check_latest(installed_version: &str) -> Result<Option<Package>, String> {
    let body = serde_json::to_vec(&check_request(installed_version)?).map_err(|e| e.to_string())?;
    let mut response = agent(Duration::from_secs(30))
        .post(LATEST_URL)
        .header("Content-Type", "application/json")
        .send(body.as_slice())
        .map_err(|_| "Firmware check request failed")?;
    if !response.status().is_success() {
        return Err("Firmware check was unsuccessful".into());
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_METADATA_BYTES as u64)
        .read_to_vec()
        .map_err(|_| "Firmware metadata could not be read")?;
    parse_latest(&bytes)
}

/// The callback receives transfer bytes, not flash progress. False cancels without
/// publishing a partial image. A blocked HTTP read is bounded by the request timeout.
pub fn download(
    package: &Package,
    progress: impl FnMut(u64, u64) -> bool,
) -> Result<VerifiedImage, String> {
    validate_package(package)?;
    let mut response = agent(Duration::from_secs(300))
        .get(&package.url)
        .call()
        .map_err(|_| "Firmware download request failed")?;
    if !response.status().is_success() {
        return Err("Firmware download was unsuccessful".into());
    }
    verify_reader(package, response.body_mut().as_reader(), progress)
}

/// Also supports local archived bytes through the identical integrity boundary.
pub fn verify_reader(
    package: &Package,
    mut reader: impl Read,
    mut progress: impl FnMut(u64, u64) -> bool,
) -> Result<VerifiedImage, String> {
    validate_package(package)?;
    let mut bytes = Vec::new();
    let mut md5 = Md5::new();
    let mut sha256 = Sha256::new();
    let mut buffer = [0_u8; 64 * 1024];
    if !progress(0, package.size) {
        return Err("Firmware download cancelled".into());
    }
    loop {
        // Read one extra byte to distinguish exact length from a dishonest server.
        let limit = ((package.size - bytes.len() as u64 + 1) as usize).min(buffer.len());
        let count = reader
            .read(&mut buffer[..limit])
            .map_err(|_| "Firmware image read failed")?;
        if count == 0 {
            break;
        }
        if bytes.len() as u64 + count as u64 > package.size {
            return Err("Firmware image exceeds declared size".into());
        }
        bytes.extend_from_slice(&buffer[..count]);
        md5.update(&buffer[..count]);
        sha256.update(&buffer[..count]);
        if !progress(bytes.len() as u64, package.size) {
            return Err("Firmware download cancelled".into());
        }
    }
    if bytes.len() as u64 != package.size || format!("{:x}", md5.finalize()) != package.md5 {
        return Err("Firmware image length or MD5 mismatch".into());
    }
    Ok(VerifiedImage {
        package: package.clone(),
        bytes,
        sha256: format!("{:x}", sha256.finalize()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    const CAPTURE: &[u8] = include_bytes!(
        "../../../tests/fixtures/evidence/firmware-research-20261021/latest-response.json"
    );
    fn fixture() -> Package {
        let mut p = parse_latest(CAPTURE).unwrap().unwrap();
        p.size = 3;
        p.md5 = format!("{:x}", Md5::digest(b"abc"));
        p
    }
    #[test]
    fn captured_metadata_preserves_distinct_versions() {
        let p = parse_latest(CAPTURE).unwrap().unwrap();
        assert_eq!(p.release_version, "40.41.018");
        assert_eq!(
            p.application_version.as_deref(),
            Some("40.41.018.2020.01.ht4")
        );
        assert_eq!(p.minimum_app_version.as_deref(), Some("1.7.0"));
        assert_eq!(p.size, 69_037_625);
        assert_eq!(p.md5, "da0dfe4046c200b8bd3bd8dedc968263");
        assert_eq!(check_request("40.41.016.2020.01").unwrap()["region"], "us");
    }
    #[test]
    fn malformed_metadata_is_not_no_update() {
        for bytes in [
            b"{}".as_slice(),
            b"{\"code\":1,\"data\":[]}",
            b"{\"code\":0,\"data\":null}",
        ] {
            assert!(parse_latest(bytes).is_err());
        }
        assert_eq!(parse_latest(b"{\"code\":0,\"data\":[]}").unwrap(), None);
        let base: Value = serde_json::from_slice(CAPTURE).unwrap();
        for (key, value) in [
            ("url", json!("http://127.0.0.1/package")),
            (
                "url",
                json!("https://storage.atomm.com.evil/efficacy/atomm-package/x"),
            ),
            ("fileSize", json!(MAX_IMAGE_BYTES + 1)),
            ("fileSize", json!(true)),
            ("md5", json!("zz")),
        ] {
            let mut v = base.clone();
            v["data"][0]["contents"][0][key] = value;
            assert!(parse_latest(&serde_json::to_vec(&v).unwrap()).is_err());
        }
        let mut v = base.clone();
        v["data"]
            .as_array_mut()
            .unwrap()
            .push(base["data"][0].clone());
        assert!(parse_latest(&serde_json::to_vec(&v).unwrap()).is_err());
    }
    #[test]
    fn vendor_advice_does_not_confuse_force_with_silence() {
        // Pinned shared runtime sN: DEFAULT=0, FORCE=1, SILENCE=2.
        let mut value: Value = serde_json::from_slice(CAPTURE).unwrap();
        for (advice, required) in [(0, false), (1, true), (2, false)] {
            value["data"][0]["advice"] = json!(advice);
            assert_eq!(
                parse_latest(&serde_json::to_vec(&value).unwrap())
                    .unwrap()
                    .unwrap()
                    .required,
                required
            );
        }
    }
    #[test]
    fn integrity_boundary_rejects_partial_extra_corrupt_and_cancelled() {
        let p = fixture();
        let image = verify_reader(&p, &b"abc"[..], |_, _| true).unwrap();
        assert_eq!(image.bytes(), b"abc");
        assert_eq!(
            image.sha256(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        for bytes in [b"ab".as_slice(), b"abcd", b"abd"] {
            assert!(verify_reader(&p, bytes, |_, _| true).is_err());
        }
        assert!(verify_reader(&p, &b"abc"[..], |done, _| done == 0).is_err());
    }
}
