//! Writes the example projects in `examples/`, each built through the same
//! actions the editor uses. `--check` fails if a tracked file differs.
//!
//! ```sh
//! cargo run -p lasercraft-verification --bin generate_examples
//! cargo run -p lasercraft-verification --bin generate_examples -- --check
//! ```
mod build;
mod desk_tidy;
mod puzzle;
mod snowflakes;
mod wifi_sign;

use build::{Builder, Result};
use lasercraft::{Controller, score::PlanarTranslation};
use std::{fs, path::Path};

fn coaster_box() -> Result<Builder> {
    let mut builder = Builder::new("Night sky coaster box")?;
    let document = lasercraft::demo::document().map_err(|e| e.message)?;
    builder
        .controller
        .load_json(serde_json::to_string(&document)?.as_bytes())?;
    Ok(builder)
}

/// Builds one example project.
type Example = fn() -> Result<Builder>;

const EXAMPLES: [(&str, Example); 5] = [
    ("night-sky-coaster-box", coaster_box),
    ("desk-tidy", desk_tidy::build),
    ("winter-ornaments", snowflakes::build),
    ("guest-wifi-sign", wifi_sign::build),
    ("mountain-jigsaw", puzzle::build),
];

fn main() -> Result<()> {
    let check = match std::env::args().nth(1).as_deref() {
        None => false,
        Some("--check") => true,
        _ => return Err("expected --check or no arguments".into()),
    };
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .ok_or("repository path")?
        .join("examples");
    let mut stale = vec![];
    for (name, build) in EXAMPLES {
        let builder = build().map_err(|e| format!("{name}: {e}"))?;
        let bytes = builder.controller.project_bytes()?;
        // Each example must reopen unchanged and plan to a job.
        let mut reopened = Controller::new();
        reopened.load_project_bytes(&bytes)?;
        assert_eq!(reopened.document(), builder.controller.document(), "{name}");
        let preview =
            reopened.preview_processing_document(PlanarTranslation::document_coordinates())?;
        assert!(
            !preview.items.is_empty() || !preview.fill_items.is_empty(),
            "{name}"
        );
        let path = root.join(format!("{name}.lcraft"));
        if check {
            if fs::read(&path).ok().as_deref() != Some(&bytes[..]) {
                stale.push(path.display().to_string());
            }
        } else {
            fs::write(&path, &bytes)?;
            println!("{}", path.display());
        }
    }
    if !stale.is_empty() {
        return Err(format!("needs regeneration: {}", stale.join(", ")).into());
    }
    Ok(())
}
