use lasercraft::{
    job::{MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_planar_job},
    job_archive::{DESCRIPTION_FILENAME, LASER_TASK_FILENAME, build_single_laser_archive},
    model::Document,
    score::PlanarTranslation,
};
use std::io::{Cursor, Read};

#[test]
fn retained_curves_prepare_and_package_without_changing_document_or_passes() {
    let document = Document::from_json(include_bytes!(
        "../tests/fixtures/documents/curves-saved.json"
    ))
    .unwrap();
    let before = document.clone();
    let prepared = prepare_planar_job(
        &document,
        PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            manual_distance_mm: None,
            material_category: MaterialCategory::Plastic,
            translation: PlanarTranslation::document_coordinates(),
        },
    )
    .unwrap();
    let packaged = build_single_laser_archive(prepared.gcode.as_bytes()).unwrap();
    let mut zip = zip::ZipArchive::new(Cursor::new(&packaged.zip_bytes)).unwrap();
    assert_eq!(zip.len(), 2);
    let mut job = String::new();
    zip.by_name(LASER_TASK_FILENAME)
        .unwrap()
        .read_to_string(&mut job)
        .unwrap();
    assert_eq!(job, prepared.gcode);
    let mut description = String::new();
    zip.by_name(DESCRIPTION_FILENAME)
        .unwrap()
        .read_to_string(&mut description)
        .unwrap();
    let description: serde_json::Value = serde_json::from_str(&description).unwrap();
    assert_eq!(description["task_total"], 1);
    assert_eq!(description["t_0"]["cycle_num"], 1);
    assert_eq!(description["t_0"]["file_name"], LASER_TASK_FILENAME);
    assert_eq!(prepared.processing.items.len(), document.shapes.len());
    for item in &prepared.processing.items {
        assert!(item.max_curve_deviation().is_some());
        assert_eq!(item.passes(), 1);
    }
    assert_eq!(job.matches("# M1 LITE LASER VECTOR START\n").count(), 2);
    assert!(!prepared.machine_sequence_verified);
    assert!(!prepared.device_acceptance_verified);
    assert!(!packaged.machine_sequence_verified);
    assert!(!packaged.device_acceptance_verified);
    assert_eq!(document, before);
}
