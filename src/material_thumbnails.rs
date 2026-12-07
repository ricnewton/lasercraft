//! Lazy, public material photographs. Call from a background executor, never render.
//! Offline callers can read the same persistent cache without starting a request.
use crate::material_catalogue::is_public_material_url;
use sha2::{Digest, Sha256};
use std::{
    io::Cursor,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_DOWNLOAD: u64 = 8 * 1024 * 1024;

pub fn cache_directory() -> Option<PathBuf> {
    crate::application_storage::application_path()
        .and_then(|p| p.parent().map(|p| p.join("material-thumbnails")))
}
pub fn cache_path(directory: &Path, url: &str) -> Result<PathBuf, String> {
    if !is_public_material_url(url) {
        return Err("Material image URL is not a supported public source".into());
    }
    Ok(directory.join(format!("{:x}.png", Sha256::digest(url.as_bytes()))))
}
fn existing(path: &Path) -> bool {
    if !std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() < 1024 * 1024) {
        return false;
    }
    let Ok(mut reader) = image::ImageReader::open(path) else {
        return false;
    };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(256);
    limits.max_image_height = Some(256);
    limits.max_alloc = Some(1024 * 1024);
    reader.limits(limits);
    reader
        .decode()
        .is_ok_and(|image| image.width() > 0 && image.height() > 0)
}
/// Fetch one photograph. The UI owns a bounded queue (at most four workers).
pub fn fetch(url: &str, directory: &Path, allow_network: bool) -> Result<PathBuf, String> {
    let path = cache_path(directory, url)?;
    if existing(&path) {
        return Ok(path);
    }
    if !allow_network {
        return Err("Material image is not cached offline".into());
    }
    let started = Instant::now();
    let mut current = url.to_owned();
    for _ in 0..=3 {
        if !is_public_material_url(&current) {
            return Err("Material image redirect is not a supported public source".into());
        }
        let remaining = Duration::from_secs(15)
            .checked_sub(started.elapsed())
            .ok_or("Material image request timed out")?;
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .https_only(true)
            .proxy(None)
            .max_redirects(0)
            .timeout_global(Some(remaining))
            .build()
            .into();
        let mut response = agent
            .get(&current)
            .call()
            .map_err(|e| format!("Material image request failed: {e}"))?;
        if response.status().is_redirection() {
            current = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or("Material image redirect has no valid URL")?
                .to_owned();
            continue;
        }
        if !response.status().is_success() {
            return Err("Material image server did not return an image".into());
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_DOWNLOAD)
            .read_to_vec()
            .map_err(|e| format!("Material image download failed: {e}"))?;
        store_image(&path, &bytes)?;
        return Ok(path);
    }
    Err("Material image redirect limit reached".into())
}

fn store_image(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() as u64 > MAX_DOWNLOAD {
        return Err("Material image exceeds download limit".into());
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let image = reader
        .decode()
        .map_err(|e| format!("Material image decode failed: {e}"))?
        .thumbnail(256, 256);
    let mut encoded = Cursor::new(Vec::new());
    image
        .write_to(&mut encoded, image::ImageFormat::Png)
        .map_err(|e| e.to_string())?;
    std::fs::create_dir_all(path.parent().ok_or("Missing thumbnail directory")?)
        .map_err(|e| e.to_string())?;
    crate::io::write_atomic(path, encoded.get_ref()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn mapping_uses_primary_public_images_and_excludes_effects_and_test_hosts() {
        let mut record = crate::material_catalogue::MaterialRecord {
            id: 1,
            raw_list: serde_json::json!({"images":["https://image-res.xtool.com/resource/material.png"]}),
            raw_detail: serde_json::json!({"images":["https://image-res-test.xtool.com/resource/test.png"],"effectImages":["https://storage-us.atomm.com/resource/effect.png"]}),
            source_list_sha256: String::new(),
            source_detail_sha256: String::new(),
        };
        assert_eq!(
            record.thumbnail_url(),
            Some("https://image-res.xtool.com/resource/material.png")
        );
        record.raw_detail["images"] =
            serde_json::json!(["https://storage-us.atomm.com/resource/actual.jpg"]);
        assert_eq!(
            record.thumbnail_url(),
            Some("https://storage-us.atomm.com/resource/actual.jpg")
        );
        for url in [
            "http://image-res.xtool.com/resource/a",
            "https://image-res.xtool.com.evil/resource/a",
            "https://user@image-res.xtool.com/resource/a",
            "https://image-res.xtool.com:443/resource/a",
            "https://127.0.0.1/resource/a",
            "file:///etc/passwd",
        ] {
            assert!(!is_public_material_url(url));
        }
    }
    #[test]
    #[ignore = "explicit live public image acquisition; never part of offline tests"]
    fn public_material_photographs_fetch_and_restart_offline() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/material-thumbnail-evidence/cache");
        for url in [
            "https://image-res.xtool.com/resource/static/xtool/mt/material/0712/P5020092.png",
            "https://image-res.xtool.com/resource/static/xtool/mt/material/0712/P5020104.png",
            "https://image-res.xtool.com/resource/xtool/xcs-cms/materials/1f8c5dd4-b422-45c1-b3ec-8297d14eb363/4.png",
        ] {
            let path = fetch(url, &directory, true).unwrap();
            assert_eq!(fetch(url, &directory, false).unwrap(), path);
            let bytes = std::fs::read(&path).unwrap();
            println!("{} {:x} {}", url, Sha256::digest(&bytes), path.display());
        }
    }
    #[test]
    fn decoded_thumbnail_survives_offline_restart_and_bad_download_keeps_it() {
        let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/thumbnail-tests")
            .join(format!("{}", std::process::id()));
        let url = "https://image-res.xtool.com/resource/synthetic.png";
        let path = cache_path(&directory, url).unwrap();
        assert!(fetch(url, &directory, false).is_err());
        let mut source = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(600, 300)
            .write_to(&mut source, image::ImageFormat::Png)
            .unwrap();
        store_image(&path, source.get_ref()).unwrap();
        assert_eq!(fetch(url, &directory, false).unwrap(), path);
        assert_eq!(
            image::ImageReader::open(&path)
                .unwrap()
                .into_dimensions()
                .unwrap(),
            (256, 128)
        );
        assert!(store_image(&path, b"not an image").is_err());
        assert!(fetch(url, &directory, false).is_ok());
        let valid = std::fs::read(&path).unwrap();
        std::fs::write(&path, &valid[..valid.len() / 2]).unwrap();
        assert!(fetch(url, &directory, false).is_err());
        std::fs::remove_dir_all(directory).unwrap();
    }
}
