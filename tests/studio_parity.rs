//! Lasercraft's job text for Studio projects matches Studio's own job, byte for
//! byte (fixtures: `tests/fixtures/evidence/studio-parity-20261208`).
use lasercraft::job::{
    MaterialCategory, PlanarJobContext, PlanarSetupProfile, prepare_ordinary_planar_job,
};
use lasercraft::score::PlanarTranslation;

fn studio_job(name: &str) -> (String, String) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/evidence/studio-parity-20261208");
    let project = std::fs::read(dir.join(format!("{name}.xs"))).unwrap();
    let expected = std::fs::read_to_string(dir.join(format!("{name}.gcode"))).unwrap();
    let design =
        lasercraft::xs_import::import_xs(&project, &lasercraft::text::FontRegistry::bundled())
            .unwrap()
            .design;
    let job = prepare_ordinary_planar_job(
        &design.sheets[0].document,
        PlanarJobContext {
            profile: PlanarSetupProfile::M1Ultra20WNeutralOffline,
            material_category: MaterialCategory::Plastic,
            translation: PlanarTranslation::explicit_offline(29.0, 0.0),
            manual_distance_mm: Some(3.0),
        },
    )
    .unwrap();
    (job.gcode, expected)
}

fn assert_matches_studio(name: &str) {
    let (actual, expected) = studio_job(name);
    assert!(actual == expected, "{name}: job text differs from Studio's");
}

#[test]
fn runs_of_one_bucket_share_a_section_and_change_heads_with_power() {
    // Two Score powers interleaved: one bucket, a new head (no tail, no Z) per change.
    assert_matches_studio("g1-two-score-sets");
    // Score then Cut: one section each, each with its own Z move.
    assert_matches_studio("g2-score-cut-interleaved");
    // Same settings with passes: one head for the whole bucket.
    assert_matches_studio("g3-cut-repeat");
    assert_matches_studio("g7-three-scores-nested-cuts");
}

#[test]
fn equally_near_contours_follow_studio_settings_groups() {
    // A grid of equally spaced squares in two settings groups: ties go to the
    // group that appears first, as in Studio.
    assert_matches_studio("g6-large-bucket");
    assert_matches_studio("g6b-random-bucket");
}

#[test]
fn halfway_coordinates_round_like_studio() {
    assert_matches_studio("r1-halfway");
}

#[test]
fn fills_come_before_the_routed_vectors() {
    // Score, Fill and Cut interleaved: the Fills first, in document order,
    // then the Score bucket and the Cut bucket.
    assert_matches_studio("m1-score-fill-cut");
    assert_matches_studio("m2-two-fills");
}

#[test]
fn studio_cut_options_carry_over_into_the_job() {
    // Kerf offset, overcut and tabs.
    assert_matches_studio("s2-cut-options");
    // Cut focus drop, alone and mixed with plain cuts in one bucket.
    assert_matches_studio("g4-cut-drop");
    assert_matches_studio("g9-cut-drop-mixed");
    // Stepwise focus descent: Z steps down before each pass.
    assert_matches_studio("s5-cut-drop-step");
    // Score defocus raises the focus; Score kerf offsets the outline.
    assert_matches_studio("s3-score-defocus");
}

#[test]
fn offset_fill_loops_start_nearest_the_head() {
    // Offset Fills in a row, then a Score: each loop starts at the corner
    // nearest the head, and Z moves only once at the shared height.
    assert_matches_studio("s7-offset-fills");
}
