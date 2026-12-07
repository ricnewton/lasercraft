//! Explicit public-catalogue acquisition for verification or prewarming a cache.
//! No device connections or owner database changes are performed.
use lasercraft::{material_catalogue::CatalogueCache, material_download};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

fn main() -> Result<(), String> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("Usage: download_materials OUTPUT_CACHE_PATH")?;
    let mut last = Instant::now() - Duration::from_secs(10);
    let catalogue = material_download::fetch(|progress| {
        if last.elapsed() >= Duration::from_secs(5) || progress.total == Some(progress.completed) {
            eprintln!(
                "{:?}: {} / {:?}",
                progress.phase, progress.completed, progress.total
            );
            last = Instant::now();
        }
        true
    })?;
    CatalogueCache::new(path.clone())
        .replace(&catalogue)
        .map_err(|e| e.to_string())?;
    let loaded = CatalogueCache::new(path.clone())
        .load()
        .map_err(|e| e.to_string())?;
    println!(
        "Saved {} materials / {} recipes to {} (snapshot {})",
        loaded.provenance.material_count,
        loaded.provenance.recipe_count,
        path.display(),
        loaded.snapshot_sha256().map_err(|e| e.to_string())?
    );
    Ok(())
}
