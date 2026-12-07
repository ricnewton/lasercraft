use lasercraft::{
    accessory_policy::ProcessAccessoryPolicy as Policy,
    job::{HeadAirAssist, PlanarAccessories, PlanarSetupProfile},
    material_context::MaterialContext,
    model::Document,
};
use serde_json::json;

fn birch() -> Document {
    Document::from_json(include_bytes!(
        "../tests/fixtures/documents/birch-transfer.json"
    ))
    .unwrap()
}
fn accessories(document: &Document) -> PlanarAccessories {
    let PlanarSetupProfile::M1Ultra20WExplicitPlanar(value) =
        Policy::SourceRecommended.resolve(document).unwrap()
    else {
        panic!("expected resolved recommendation")
    };
    value
}
#[test]
fn fresh_unknown_and_birch_resolve_distinct_source_defaults() {
    assert_eq!(
        accessories(&Document::default()),
        PlanarAccessories::neutral()
    );
    let mut unknown = Document::default();
    unknown.material_contexts.push(MaterialContext::default());
    assert_eq!(accessories(&unknown), PlanarAccessories::neutral());
    let expected = PlanarAccessories {
        backpack: 100,
        purifier: 4,
        ..PlanarAccessories::neutral()
    };
    assert_eq!(accessories(&birch()), expected);
}
#[test]
fn unknown_retains_mode_gears_but_ignores_stale_current_detail() {
    let mut document = birch();
    let context = &mut document.material_contexts[0];
    context.material = None;
    context.defaults = None;
    context.recommendations.ap2_mini = Some(70.);
    context.recommendations.purifier_v3 = Some(70.);
    assert_eq!(
        accessories(&document),
        PlanarAccessories {
            purifier: 4,
            ..PlanarAccessories::neutral()
        }
    );
}
#[test]
fn missing_detail_values_fall_back_without_resetting_mode_fields() {
    let mut document = birch();
    let recommendations = &mut document.material_contexts[0].recommendations;
    recommendations.backpack = None;
    recommendations.ap2_mini = None;
    recommendations.purifier_v3 = None;
    assert_eq!(
        accessories(&document),
        PlanarAccessories {
            purifier: 4,
            ..PlanarAccessories::neutral()
        }
    );
    let recommendations = &mut document.material_contexts[0].recommendations;
    recommendations.fan_gear = Some(0);
    recommendations.purifier_gear = Some(0);
    recommendations.purifier_v3 = Some(0.);
    assert_eq!(accessories(&document), PlanarAccessories::neutral());
}
#[test]
fn explicit_and_neutral_policies_survive_material_changes() {
    let explicit = PlanarAccessories {
        head_air_assist: HeadAirAssist::Levels(lasercraft::job::HeadAirAssistLevels {
            cut: 4,
            score: 1,
        }),
        ..PlanarAccessories::neutral()
    };
    for document in [Document::default(), birch()] {
        assert_eq!(
            Policy::Explicit(explicit).resolve(&document).unwrap(),
            PlanarSetupProfile::M1Ultra20WExplicitPlanar(explicit)
        );
        assert_eq!(
            Policy::NeutralOffline.resolve(&document).unwrap(),
            PlanarSetupProfile::M1Ultra20WNeutralOffline
        );
    }
}
#[test]
fn positive_ap2_uses_rounding_and_unqualified_tuples_are_refused() {
    let mut document = birch();
    // Positive 49.95 rounds to the admitted 500; no truncation to 499.
    document.material_contexts[0].recommendations.ap2_mini = Some(49.95);
    assert_eq!(accessories(&document).ap2_automatic, 500);
    for value in [0.01, 50.05, 101., f64::MAX] {
        document.material_contexts[0].recommendations.ap2_mini = Some(value);
        assert!(
            Policy::SourceRecommended.resolve(&document).is_err(),
            "AP2 {value}"
        );
    }
    for value in [
        None,
        Some(0.),
        Some(-1.),
        Some(f64::NAN),
        Some(f64::INFINITY),
    ] {
        document.material_contexts[0].recommendations.ap2_mini = value;
        assert_eq!(accessories(&document).ap2_automatic, 500);
    }
    for (backpack, later) in [(100.5, 50.), (100., 50.5), (74., 50.), (100., 256.)] {
        let recommendations = &mut document.material_contexts[0].recommendations;
        recommendations.backpack = Some(backpack);
        recommendations.purifier_v3 = Some(later);
        assert!(Policy::SourceRecommended.resolve(&document).is_err());
    }
}
#[test]
fn policy_serialization_is_closed_and_explicit_values_stay_validated() {
    for policy in [
        Policy::NeutralOffline,
        Policy::SourceRecommended,
        Policy::Explicit(PlanarAccessories::neutral()),
    ] {
        assert_eq!(
            serde_json::from_value::<Policy>(serde_json::to_value(policy).unwrap()).unwrap(),
            policy
        );
    }
    for value in [
        json!("auto"),
        json!({"source_recommended":{"extra":true}}),
        json!({"explicit":{"backpack":75,"ap2_automatic":500,"duct":3,"purifier":2,"purifier_later":50,"head_air_assist":"off","extra":true}}),
    ] {
        assert!(serde_json::from_value::<Policy>(value).is_err());
    }
    assert!(
        Policy::Explicit(PlanarAccessories {
            backpack: 74,
            ..PlanarAccessories::neutral()
        })
        .resolve(&birch())
        .is_err()
    );
}

#[test]
fn backpack_zero_is_not_the_missing_or_nonfinite_fallback() {
    let mut document = birch();
    document.material_contexts[0].recommendations.backpack = Some(0.);
    assert!(Policy::SourceRecommended.resolve(&document).is_err());
    // Pure resolver boundary checks: nonfinite metadata cannot be loaded from
    // a valid project, but the source fallback differs from finite zero.
    for value in [None, Some(f64::NAN), Some(f64::INFINITY)] {
        document.material_contexts[0].recommendations.backpack = value;
        assert_eq!(accessories(&document).backpack, 75);
    }
}
