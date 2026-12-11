use lasercraft::{
    job::{
        HeadAirAssist, HeadAirAssistLevels, MaterialCategory, PlanarAccessories, PlanarJobContext,
        PlanarJobError, PlanarSetupProfile, prepare_planar_job,
    },
    model::{Document, ProcessSettings, ProcessingAssignment, ProcessingMode, Shape},
    score::PlanarTranslation,
};
use serde_json::{Value, json};
fn document(mode: ProcessingMode) -> Document {
    let mut d = Document::default();
    d.shapes.push(Shape::Rectangle {
        reflection: Default::default(),
        corners: Default::default(),
        transform: Default::default(),
        id: 1,
        x: 10.,
        y: 10.,
        width: 10.,
        height: 10.,
    });
    let settings = ProcessSettings {
        power_percent: 90.,
        speed_mm_s: 6.,
        passes: 1,
        cut_options: Default::default(),
    };
    d.processing_settings.push(
        ProcessingAssignment {
            shape_id: 1,
            active_mode: mode,
            score: (mode == ProcessingMode::Score).then_some(settings),
            cut: (mode == ProcessingMode::Cut).then_some(settings),
        }
        .into(),
    );
    d
}
fn accessories() -> PlanarAccessories {
    PlanarAccessories {
        backpack: 100,
        ap2_automatic: 500,
        duct: 3,
        purifier: 4,
        purifier_later: 50,
        head_air_assist: HeadAirAssist::Levels(HeadAirAssistLevels { cut: 4, score: 1 }),
        air_pump_v2: false,
        hot_pen: None,
    }
}
fn context(profile: PlanarSetupProfile) -> PlanarJobContext {
    PlanarJobContext {
        profile,
        material_category: MaterialCategory::Wood,
        translation: PlanarTranslation::explicit_offline(2., 3.),
        manual_distance_mm: Some(26.2),
    }
}
#[test]
fn explicit_head_keeps_slot_order_and_mode_specific_legacy_levels() {
    for (mode, level) in [(ProcessingMode::Cut, 4), (ProcessingMode::Score, 1)] {
        let job = prepare_planar_job(
            &document(mode),
            context(PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories())),
        )
        .unwrap();
        let head = job
            .gcode
            .split("# M1 LITE LASER VECTOR START\n")
            .nth(1)
            .unwrap()
            .split("# blockConfig=")
            .next()
            .unwrap();
        assert!(head.contains("G198 P84 \"M9033 V100\"\nG198 P85 \"M9401 D2 V500\"\nM9064 B3\n"));
        assert!(head.contains("M9039 C4\nG198 P69 \"M9039 C4\"\nG198 P76 \"M9039 V50\""));
        let deduction = if mode == ProcessingMode::Cut { 11 } else { 1 };
        assert!(head.contains(&format!("M9043 H{deduction} I{deduction} J{deduction} K{deduction} L{deduction} M{deduction}\"\n\nM15 S")),"{head}");
        assert!(head.contains(&format!("M15 S{level}\nM4010 S1\nM204 V0\n\n\n")));
        assert!(!head.contains("M15 S5"));
        assert!(job.gcode.contains("\"powerFactor\":0.9"));
        assert!(job.gcode.contains("S900F360"));
        assert!(job.gcode.contains("G0Z26.200"));
    }
}
#[test]
fn strict_profile_json_and_invalid_contexts() {
    let neutral = context(PlanarSetupProfile::M1Ultra20WNeutralOffline);
    assert_eq!(
        serde_json::to_value(neutral).unwrap()["profile"],
        "m1_ultra20_w_neutral_offline"
    );
    let explicit = context(PlanarSetupProfile::M1Ultra20WExplicitPlanar(accessories()));
    let value = serde_json::to_value(explicit).unwrap();
    assert_eq!(
        value["profile"]["m1_ultra20_w_explicit_planar"]["head_air_assist"]["levels"]["cut"],
        4
    );
    assert_eq!(
        serde_json::from_value::<PlanarJobContext>(value.clone()).unwrap(),
        explicit
    );
    for mut invalid in [
        json!({"levels":{"cut":5,"score":1}}),
        json!({"levels":{"cut":4}}),
        json!({"v2":{"cut":40}}),
        json!({"levels":{"cut":4,"score":1},"v2":1}),
    ] {
        let mut candidate = value.clone();
        candidate["profile"]["m1_ultra20_w_explicit_planar"]["head_air_assist"] =
            std::mem::take(&mut invalid);
        if let Ok(c) = serde_json::from_value::<PlanarJobContext>(candidate) {
            assert_eq!(
                prepare_planar_job(&document(ProcessingMode::Cut), c),
                Err(PlanarJobError::InvalidContext)
            );
        }
    }
    let mut wrong = value.clone();
    wrong["profile"]["m1_ultra20_w_explicit_planar"]["purifier"] = 3.into();
    let c: PlanarJobContext = serde_json::from_value(wrong).unwrap();
    assert_eq!(
        prepare_planar_job(&document(ProcessingMode::Cut), c),
        Err(PlanarJobError::InvalidContext)
    );
    let mut extra = value;
    extra["profile"]["m1_ultra20_w_explicit_planar"]["unknown"] = Value::Bool(true);
    assert!(serde_json::from_value::<PlanarJobContext>(extra).is_err());
}

#[test]
fn unknown_after_birch_retains_mode_purifier_but_uses_detail_fallbacks() {
    // Source-derived: Unknown clears current material detail, while undefined
    // mode updates retain Birch's purifier gear. It is not a fresh neutral setup.
    let mut retained = PlanarAccessories::neutral();
    retained.purifier = 4;
    let mut setup = context(PlanarSetupProfile::M1Ultra20WExplicitPlanar(retained));
    setup.material_category = MaterialCategory::Plastic;
    let job = prepare_planar_job(&document(ProcessingMode::Cut), setup).unwrap();
    let expected = concat!(
        "G198 P84 \"M9033 V75\"\n",
        "G198 P85 \"M9401 D2 V500\"\n",
        "M9064 B3\n",
        "G198 P70 \"M9064 B3\"\n",
        "G198 P78 \"M9064 B3\"\n",
        "M9039 C4\n",
        "G198 P69 \"M9039 C4\"\n",
        "G198 P76 \"M9039 V50\"\n",
        "G198 P76 \"M9043 H11 I11 J11 K583 L11 M11\"\n"
    );
    assert!(job.gcode.contains(expected), "{}", job.gcode);
    assert!(!job.gcode.contains("M9033 V100"));
    assert!(!job.gcode.contains("M9039 C2"));
    assert!(!job.gcode.contains("M15 S"));
}
