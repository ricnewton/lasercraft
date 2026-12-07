//! Local passive geometry only. Session/document admission belongs to the caller;
//! no live marking phase, device epoch, wire operation or projection is restored.
use crate::device_error::DeviceError::{self, Refused};
use crate::mark_area::{MarkAreaStore, MarkingPoint, MarkingShape, valid_passive_coordinate};
use crate::marking::round_one_decimal;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoveryPoint {
    #[schemars(range(min = 0, max = 300))]
    pub x_mm: f64,
    #[schemars(range(min = 0, max = 300))]
    pub y_mm: f64,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoveryRegion {
    #[schemars(length(min = 1, max = 256))]
    pub source_id: String,
    #[schemars(extend("enum" = ["rectangle", "line"]))]
    pub shape: MarkingShape,
    #[schemars(length(min = 2, max = 2))]
    pub points: Vec<RecoveryPoint>,
    pub selected: bool,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoveryGeometry {
    #[schemars(extend("const" = 1))]
    pub version: u32,
    #[schemars(length(min = 1, max = 256))]
    pub regions: Vec<RecoveryRegion>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecoveryIdMapping {
    pub source_id: String,
    pub destination_id: String,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct RecoveryReceipt {
    pub mappings: Vec<RecoveryIdMapping>,
    pub marking_revision: u64,
    pub overlay_revision: u64,
}

/// Caller must bound serialized input before deserialization. All model validation
/// and checked revision changes complete before the store is modified.
pub fn recover_into(
    store: &mut MarkAreaStore,
    geometry: &RecoveryGeometry,
    expected_marking_revision: u64,
    expected_overlay_revision: u64,
) -> Result<RecoveryReceipt, DeviceError> {
    if geometry.version != 1 || geometry.regions.is_empty() || geometry.regions.len() > 256 {
        return Err(Refused("invalid_recovery_geometry"));
    }
    let mut ids = BTreeSet::new();
    let mut selected = 0;
    for region in &geometry.regions {
        if region.source_id.is_empty()
            || region.source_id.len() > 256
            || region.source_id.chars().any(char::is_control)
            || !ids.insert(region.source_id.clone())
        {
            return Err(Refused("invalid_recovery_id"));
        }
        selected += usize::from(region.selected);
        if selected > 1 {
            return Err(Refused("invalid_recovery_selection"));
        }
        let valid_count = match region.shape {
            MarkingShape::Rectangle | MarkingShape::Line => region.points.len() == 2,
            MarkingShape::Circle => region.points.len() == 3,
            MarkingShape::Polygon => (4..=257).contains(&region.points.len()),
        };
        if !valid_count {
            return Err(Refused("invalid_recovery_point_count"));
        }
        for p in &region.points {
            if [p.x_mm, p.y_mm]
                .into_iter()
                .any(|v| !valid_passive_coordinate(v) || round_one_decimal(v) != v)
            {
                return Err(Refused("invalid_recovery_coordinate"));
            }
        }
    }
    let mut regions = Vec::with_capacity(geometry.regions.len());
    let mut mappings = Vec::with_capacity(geometry.regions.len());
    for source in &geometry.regions {
        let mut destination_id = None;
        for _ in 0..8 {
            let candidate = format!("recovered-area-{:032x}", rand::random::<u128>());
            if ids.insert(candidate.clone()) {
                destination_id = Some(candidate);
                break;
            }
        }
        let destination_id = destination_id.ok_or(Refused("recovery_id_allocation_failed"))?;
        regions.push(MarkAreaStore::passive_path_region(
            destination_id.clone(),
            source.shape,
            source
                .points
                .iter()
                .map(|p| MarkingPoint {
                    x_mm: p.x_mm,
                    y_mm: p.y_mm,
                })
                .collect(),
            source.selected,
        )?);
        mappings.push(RecoveryIdMapping {
            source_id: source.source_id.clone(),
            destination_id,
        });
    }
    store.install_passive_recovery(
        expected_marking_revision,
        expected_overlay_revision,
        regions,
    )?;
    Ok(RecoveryReceipt {
        mappings,
        marking_revision: store.marking_revision,
        overlay_revision: store.overlay_revision,
    })
}

/// Capture only confirmed overlays. Active drafts and their staged regions never
/// enter the saved workspace.
pub(crate) fn snapshot(store: &MarkAreaStore) -> Option<RecoveryGeometry> {
    if store.overlays.is_empty() {
        return None;
    }
    Some(RecoveryGeometry {
        version: 1,
        regions: store
            .overlays
            .iter()
            .map(|r| RecoveryRegion {
                source_id: r.id.clone(),
                shape: r.shape,
                points: r
                    .points
                    .iter()
                    .map(|p| RecoveryPoint {
                        x_mm: p.x_mm,
                        y_mm: p.y_mm,
                    })
                    .collect(),
                selected: r.selected,
            })
            .collect(),
    })
}

pub(crate) fn validate(geometry: &RecoveryGeometry) -> Result<(), DeviceError> {
    if serde_json::to_vec(geometry)
        .map_err(|_| Refused("invalid_recovery_geometry"))?
        .len()
        > 256 * 1024
    {
        return Err(Refused("recovery_geometry_size_limit"));
    }
    recover_into(&mut MarkAreaStore::default(), geometry, 0, 0).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn passive_circle_and_closed_polygon_recompute_display_projection() {
        let mut g = geometry();
        let point = |x_mm, y_mm| RecoveryPoint { x_mm, y_mm };
        g.regions[0].shape = MarkingShape::Circle;
        g.regions[0].points = vec![point(10., 20.), point(20., 10.), point(30., 20.)];
        let mut store = MarkAreaStore::default();
        recover_into(&mut store, &g, 0, 0).unwrap();
        let crate::mark_area::MarkAreaProjection::FiniteCircle(circle) =
            &store.overlays[0].projection
        else {
            panic!("finite circle");
        };
        assert_eq!(circle.center_mm.x_mm, 20.);
        assert_eq!(circle.radius_mm, 10.);
        g.regions[0].points = vec![point(10., 10.), point(20., 20.), point(30., 30.)];
        let mut diagonal = MarkAreaStore::default();
        recover_into(&mut diagonal, &g, 0, 0).unwrap();
        assert_eq!(
            diagonal.overlays[0].projection,
            crate::mark_area::MarkAreaProjection::NonFiniteCircle
        );
        g.regions[0].shape = MarkingShape::Polygon;
        g.regions[0].points = vec![
            point(10., 10.),
            point(20., 10.),
            point(20., 20.),
            point(10., 10.),
        ];
        let mut polygon = MarkAreaStore::default();
        recover_into(&mut polygon, &g, 0, 0).unwrap();
        assert_eq!(
            snapshot(&polygon).unwrap().regions[0].points,
            g.regions[0].points
        );
        g.regions[0].points[3] = point(15., 15.);
        assert!(recover_into(&mut MarkAreaStore::default(), &g, 0, 0).is_err());
        g.regions[0].points = vec![point(10., 10.); 258];
        assert!(recover_into(&mut MarkAreaStore::default(), &g, 0, 0).is_err());
    }

    #[test]
    fn active_draft_refuses_recovery_without_mutation() {
        use crate::mark_area::{MarkAreaDraft, MarkAreaPhase};
        let mut store = MarkAreaStore::default();
        store
            .open(MarkAreaDraft {
                id: "active".into(),
                shape: MarkingShape::Rectangle,
                document_id: "doc".into(),
                document_revision: 1,
                connection_epoch: 1,
                owner_generation: 0,
                owner_token: 0,
                phase: MarkAreaPhase::Starting,
                temporary: vec![],
                review_points: None,
                review_shape: None,
                review_circle: None,
                regions: vec![],
                selected_region_id: None,
                can_start: false,
                can_select_mode: false,
                can_undo: false,
                can_end: false,
                can_done: false,
                can_retire: false,
                last_sequence: 0,
                warning: None,
                error: None,
                pending_operation: None,
                next_operation: 1,
                last_completed_operation: None,
                pending_completion: None,
                exit_for_done: false,
                next_region: 1,
            })
            .unwrap();
        let before = store.clone();
        assert!(
            recover_into(
                &mut store,
                &geometry(),
                before.marking_revision,
                before.overlay_revision
            )
            .is_err()
        );
        assert_eq!(store, before);
    }
    fn geometry() -> RecoveryGeometry {
        serde_json::from_value(json!({"version":1,"regions":[{"source_id":"old-rectangle","shape":"rectangle","points":[{"x_mm":10.0,"y_mm":20.0},{"x_mm":30.0,"y_mm":40.0}],"selected":true}]})).unwrap()
    }
    #[test]
    fn decimal_rectangle_points_are_preserved_exactly() {
        let mut input = geometry();
        input.regions[0].points = vec![
            RecoveryPoint {
                x_mm: 64.8,
                y_mm: 81.4,
            },
            RecoveryPoint {
                x_mm: 217.9,
                y_mm: 202.9,
            },
        ];
        let mut store = MarkAreaStore::default();
        recover_into(&mut store, &input, 0, 0).unwrap();
        for (restored, original) in store.overlays[0]
            .points
            .iter()
            .zip(&input.regions[0].points)
        {
            assert_eq!(restored.x_mm, original.x_mm);
            assert_eq!(restored.y_mm, original.y_mm);
        }
    }
    #[test]
    fn signed_out_of_bed_geometry_round_trips_as_passive_only() {
        let mut input = geometry();
        input.regions[0].points = vec![
            RecoveryPoint {
                x_mm: 85.6,
                y_mm: -0.8,
            },
            RecoveryPoint {
                x_mm: 301.2,
                y_mm: -1.3,
            },
        ];
        let encoded = serde_json::to_vec(&input).unwrap();
        let decoded: RecoveryGeometry = serde_json::from_slice(&encoded).unwrap();
        let mut store = MarkAreaStore::default();
        recover_into(&mut store, &decoded, 0, 0).unwrap();
        assert!(store.draft.is_none());
        assert_eq!(
            snapshot(&store).unwrap().regions[0].points,
            input.regions[0].points
        );
        assert_ne!(store.overlays[0].id, input.regions[0].source_id);
        assert_eq!(
            store.overlays[0].projection,
            crate::mark_area::MarkAreaProjection::FinitePath
        );
        // Recovery schema remains geometry-only: no wire state or authority.
        assert!(!String::from_utf8(encoded).unwrap().contains("owner_epoch"));
    }

    #[test]
    fn recovered_rectangle_has_fresh_identity_and_revision_and_old_ids_fail() {
        let mut store = MarkAreaStore::default();
        let receipt = recover_into(&mut store, &geometry(), 0, 0).unwrap();
        assert_eq!((receipt.marking_revision, receipt.overlay_revision), (1, 1));
        assert_eq!(receipt.mappings[0].source_id, "old-rectangle");
        assert_ne!(receipt.mappings[0].destination_id, "old-rectangle");
        assert!(store.preview("old-rectangle", 1).is_err());
        assert!(
            store
                .preview(&receipt.mappings[0].destination_id, 0)
                .is_err()
        );
        assert_eq!(store.overlays[0].points[0].x_mm, 10.);
        assert!(store.overlays[0].selected);
        let before = store.clone();
        assert!(recover_into(&mut store, &geometry(), 1, 1).is_err());
        assert_eq!(store, before);
        store
            .delete(&receipt.mappings[0].destination_id, 1)
            .unwrap();
        let next = recover_into(&mut store, &geometry(), 1, 2).unwrap();
        assert_ne!(
            next.mappings[0].destination_id,
            receipt.mappings[0].destination_id
        );
    }
    #[test]
    fn invalid_geometry_and_stale_revisions_are_atomic() {
        let mut cases = vec![];
        for n in [f64::NAN, f64::INFINITY, -1_000_000.1, 1_000_000.1, 10.01] {
            let mut g = geometry();
            g.regions[0].points[0].x_mm = n;
            cases.push(g);
        }
        for shape in [MarkingShape::Circle, MarkingShape::Polygon] {
            let mut g = geometry();
            g.regions[0].shape = shape;
            cases.push(g);
        }
        let mut g = geometry();
        g.regions[0].points.pop();
        cases.push(g);
        let mut g = geometry();
        let extra = g.regions[0].points[0].clone();
        g.regions[0].points.push(extra);
        cases.push(g);
        let mut g = geometry();
        g.regions[0].points[1].x_mm = 10.;
        cases.push(g);
        let mut g = geometry();
        g.regions.push(g.regions[0].clone());
        cases.push(g);
        let mut g = geometry();
        let mut second = g.regions[0].clone();
        second.source_id = "second".into();
        g.regions.push(second);
        cases.push(g);
        for id in [String::new(), "x".repeat(257), "bad\n".into()] {
            let mut g = geometry();
            g.regions[0].source_id = id;
            cases.push(g);
        }
        let mut g = geometry();
        g.version = 2;
        cases.push(g);
        let mut g = geometry();
        g.regions.clear();
        cases.push(g);
        let mut g = geometry();
        g.regions = vec![g.regions[0].clone(); 257];
        cases.push(g);
        for g in cases {
            let mut store = MarkAreaStore::default();
            assert!(recover_into(&mut store, &g, 0, 0).is_err());
            assert_eq!(store, MarkAreaStore::default());
        }
        let mut store = MarkAreaStore::default();
        assert!(recover_into(&mut store, &geometry(), 1, 0).is_err());
        assert!(recover_into(&mut store, &geometry(), 0, 1).is_err());
        assert_eq!(store, MarkAreaStore::default());
        store.overlay_revision = u64::MAX;
        let before = store.clone();
        assert!(recover_into(&mut store, &geometry(), 0, u64::MAX).is_err());
        assert_eq!(store, before);
    }
    #[test]
    fn schema_refuses_authority_projection_and_unknown_fields() {
        for (pointer, key) in [
            ("", "draft"),
            ("/regions/0", "projection"),
            ("/regions/0/points/0", "epoch"),
        ] {
            let mut value = serde_json::to_value(geometry()).unwrap();
            value.pointer_mut(pointer).unwrap()[key] = json!({});
            assert!(serde_json::from_value::<RecoveryGeometry>(value).is_err());
        }
    }
    #[test]
    fn line_is_validated_without_authored_document_or_wire_state() {
        let mut g = geometry();
        g.regions[0].shape = MarkingShape::Line;
        let mut store = MarkAreaStore::default();
        recover_into(&mut store, &g, 0, 0).unwrap();
        assert!(store.draft.is_none());
        let mut bad = g;
        bad.regions[0].points[1] = bad.regions[0].points[0].clone();
        assert!(recover_into(&mut MarkAreaStore::default(), &bad, 0, 0).is_err());
    }
}
