//! Print the ordinary Process job Lasercraft prepares for a Studio `.xs` project
//! (active canvas, Unknown material, pinned offline placement, Distance 3 mm).
use lasercraft::job::{
    MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_ordinary_planar_job,
};
use lasercraft::score::PlanarTranslation;

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: xs-gcode project.xs [distance]");
    let distance = std::env::args()
        .nth(2)
        .map(|d| d.parse().unwrap())
        .unwrap_or(3.0);
    let bytes = std::fs::read(path).unwrap();
    let import =
        lasercraft::xs_import::import_xs(&bytes, &lasercraft::text::FontRegistry::bundled())
            .unwrap();
    for note in &import.notes {
        eprintln!("note: {note}");
    }
    let design = import.design;
    let sheet = design
        .sheets
        .iter()
        .find(|s| s.id == design.active_sheet_id)
        .unwrap();
    let job = prepare_ordinary_planar_job(
        &sheet.document,
        PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Plastic,
            translation: PlanarTranslation::explicit_offline(29.0, 0.0),
            manual_distance_mm: Some(distance),
        },
    )
    .unwrap();
    if let Some(plan) = &job.processing.vector_execution_plan {
        eprintln!("qualification: {}", plan.qualification.summary());
        for r in &plan.records {
            eprintln!(
                "record {} sampling {}",
                r.source_id,
                r.sampling_provenance.summary()
            );
        }
    }
    print!("{}", job.gcode);
}
