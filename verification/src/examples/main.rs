//! Writes the example projects in `examples/`, each built through the same
//! actions the editor uses. Projects made by hand in the app are kept as
//! files and only re-saved, so they stay in the current format. `--check`
//! fails if a tracked file differs.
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
use serde_json::json;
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

/// File name, tab name and builder of each generated example.
const EXAMPLES: [(&str, &str, Example); 5] = [
    ("night-sky-coaster-box", "Coasters and box", coaster_box),
    ("desk-tidy", "Tray and pen pot", desk_tidy::build),
    (
        "winter-ornaments",
        "Snowflakes and bauble",
        snowflakes::build,
    ),
    ("guest-wifi-sign", "Sign", wifi_sign::build),
    ("mountain-jigsaw", "Puzzle", puzzle::build),
];

/// Projects designed in the app, with a tab for each sheet of stock.
const KEPT: [&str; 2] = ["shoe-care-box", "shoe-care-trays"];

/// Saves the example, after checking it reopens unchanged and every tab
/// plans to a job, or notes it as stale under `--check`.
fn save(controller: &Controller, path: &Path, check: bool, stale: &mut Vec<String>) -> Result<()> {
    let name = path.display().to_string();
    let bytes = controller.project_bytes()?;
    let mut reopened = Controller::new();
    reopened.load_project_bytes(&bytes)?;
    assert_eq!(reopened.document(), controller.document(), "{name}");
    for sheet in reopened.sheets() {
        let mut tab = Controller::new();
        tab.load_project_bytes(&bytes)?;
        tab.switch_sheet(sheet.id)
            .map_err(|e| format!("{name}: {e:?}"))?;
        // A tab may turn its output off, like the foil pen layout.
        if !tab.document().output_scopes.is_empty() {
            continue;
        }
        let preview = tab.preview_processing_document(PlanarTranslation::document_coordinates())?;
        assert!(
            !preview.items.is_empty() || !preview.fill_items.is_empty(),
            "{name}: {}",
            sheet.name
        );
    }
    if check {
        if fs::read(path).ok().as_deref() != Some(&bytes[..]) {
            stale.push(name);
        }
    } else {
        fs::write(path, &bytes)?;
        println!("{name}");
    }
    Ok(())
}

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
    for (name, tab, build) in EXAMPLES {
        let mut builder = build().map_err(|e| format!("{name}: {e}"))?;
        let sheet = builder.controller.active_sheet_id();
        builder.act("rename_sheet", json!({"sheet_id": sheet, "name": tab}))?;
        let path = root.join(format!("{name}.lcraft"));
        save(&builder.controller, &path, check, &mut stale)?;
    }
    for name in KEPT {
        let path = root.join(format!("{name}.lcraft"));
        let mut controller = Controller::new();
        controller
            .load_project_bytes(&fs::read(&path)?)
            .map_err(|e| format!("{name}: {e:?}"))?;
        save(&controller, &path, check, &mut stale)?;
    }
    if !stale.is_empty() {
        return Err(format!("needs regeneration: {}", stale.join(", ")).into());
    }
    Ok(())
}
