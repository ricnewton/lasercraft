//! Internal ordinary vector routing over source-world Float32 contours.
//! This module never changes an explicit legacy preparation or a document policy.

use crate::curves::{
    CanonicalSamplingRefusal, CurveGeometry, CurveSamplingPolicy, CurveTransform,
    canonical_native_polyline, ellipse_geometry, processing_polyline,
};
use crate::model::{Document, Point, ProcessingMode, Shape};
use crate::prepared_processing::{PreparedDocument, PreparedItem};
use crate::score::{PlanarTranslation, quantize};
use crate::vector_ordering::{
    PlanningContour, PlanningMode, PlanningPoint, plan_bucket, traversal_indices,
};
use crate::{
    curves::{CurveApproximation, curve_arithmetic_allowance},
    model::ProcessingDocumentOrdering,
};
use std::collections::{BTreeMap, HashMap, HashSet};

pub const ORDINARY_PLANNER_REVISION: &str = "ordinary_canonical_world_native_sampling_v4";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndependentSamplingReason {
    SelectorUnqualified,
    UnsupportedArcConversion,
    ResourceLimit,
    BoundUnavailable,
}

impl IndependentSamplingReason {
    pub fn summary(self) -> &'static str {
        match self {
            Self::SelectorUnqualified => "selector_unqualified",
            Self::UnsupportedArcConversion => "unsupported_arc_conversion",
            Self::ResourceLimit => "resource_limit",
            Self::BoundUnavailable => "bound_unavailable",
        }
    }
}

impl From<CanonicalSamplingRefusal> for IndependentSamplingReason {
    fn from(value: CanonicalSamplingRefusal) -> Self {
        match value {
            CanonicalSamplingRefusal::ResourceLimit => Self::ResourceLimit,
            CanonicalSamplingRefusal::BoundUnavailable => Self::BoundUnavailable,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VectorSamplingProvenance {
    Polyline,
    CanonicalWorldNativeUniformV1,
    CanonicalWorldNativeSpacedV1,
    CanonicalWorldNativeUniformV2,
    CanonicalWorldNativeSpacedV2,
    IndependentUniform256 { reason: IndependentSamplingReason },
}

impl VectorSamplingProvenance {
    pub fn summary(self) -> &'static str {
        match self {
            Self::Polyline => "polyline",
            Self::CanonicalWorldNativeUniformV1 => "canonical_world_native_uniform_v1",
            Self::CanonicalWorldNativeSpacedV1 => "canonical_world_native_spaced_v1",
            Self::CanonicalWorldNativeUniformV2 => "canonical_world_native_uniform_v2",
            Self::CanonicalWorldNativeSpacedV2 => "canonical_world_native_spaced_v2",
            Self::IndependentUniform256 { .. } => "independent_uniform_256",
        }
    }
    pub fn fallback_reason(self) -> Option<&'static str> {
        match self {
            Self::IndependentUniform256 { reason } => Some(reason.summary()),
            Self::Polyline
            | Self::CanonicalWorldNativeUniformV1
            | Self::CanonicalWorldNativeSpacedV1
            | Self::CanonicalWorldNativeUniformV2
            | Self::CanonicalWorldNativeSpacedV2 => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VectorPlanPreservation {
    MixedRasterOrFill,
    ResourceLimit,
    UnsupportedTopology,
    CoordinateDomain,
    MappingCollapse,
    SourceAssociation,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VectorPlanQualification {
    ExplicitLegacy,
    PlannedSampledContours,
    AutomaticRendererGridIdentity,
    Preserved(VectorPlanPreservation),
}

impl VectorPlanQualification {
    pub fn summary(self) -> &'static str {
        match self {
            Self::ExplicitLegacy => "explicit_legacy",
            Self::AutomaticRendererGridIdentity => {
                crate::automatic_vector_mapping::MAPPING_REVISION
            }
            Self::PlannedSampledContours => ORDINARY_PLANNER_REVISION,
            Self::Preserved(VectorPlanPreservation::MixedRasterOrFill) => {
                "preserved_mixed_raster_or_fill"
            }
            Self::Preserved(VectorPlanPreservation::ResourceLimit) => {
                "preserved_planner_resource_limit"
            }
            Self::Preserved(VectorPlanPreservation::UnsupportedTopology) => {
                "preserved_unsupported_topology"
            }
            Self::Preserved(VectorPlanPreservation::CoordinateDomain) => {
                "preserved_coordinate_domain"
            }
            Self::Preserved(VectorPlanPreservation::MappingCollapse) => {
                "preserved_mapping_collapse"
            }
            Self::Preserved(VectorPlanPreservation::SourceAssociation) => {
                "preserved_source_association"
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct VectorRecord {
    pub source_id: u64,
    pub original_contour_index: Option<u32>,
    pub source_item_index: usize,
    /// Native planner staging; empty for qualified automatic renderer-grid plans.
    pub staged_points: Vec<PlanningPoint>,
    pub effective_layer: i32,
    pub effective_priority: i32,
    pub planning_mode: PlanningMode,
    pub sampled_curve: bool,
    pub sampling_provenance: VectorSamplingProvenance,
    pub curve_approximation: Option<CurveApproximation>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VectorRun {
    pub record_index: usize,
    pub entry_index: usize,
    pub emitted_points: Vec<Point>,
    pub outline_length_mm: f64,
    /// Maximum pointwise displacement from sampled world geometry through
    /// Float32 staging, mapped arithmetic and final decimal quantization.
    pub max_mapping_displacement_mm: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VectorExecutionPlan {
    pub records: Vec<VectorRecord>,
    pub runs: Vec<VectorRun>,
    pub qualification: VectorPlanQualification,
    pub total_outline_length_mm: f64,
    pub total_processing_length_mm: f64,
}

#[derive(Clone, Debug)]
struct SelectedContour {
    points: Vec<Point>,
    ideal_points: Vec<Point>,
    curved: bool,
    provenance: VectorSamplingProvenance,
    approximation: Option<CurveApproximation>,
}

fn plain_contour(points: Vec<Point>) -> SelectedContour {
    SelectedContour {
        ideal_points: points.clone(),
        points,
        curved: false,
        provenance: VectorSamplingProvenance::Polyline,
        approximation: None,
    }
}

fn selected_curve(
    geometry: &CurveGeometry,
    transform: CurveTransform,
    explicit_close: bool,
    translation: PlanarTranslation,
    baseline_approximation: Option<CurveApproximation>,
    independent: impl FnOnce() -> Result<
        crate::curves::CurveProcessingPolyline,
        crate::curves::CurveError,
    >,
) -> Result<SelectedContour, VectorPlanPreservation> {
    selected_curve_with_native(
        geometry,
        transform,
        translation,
        baseline_approximation,
        canonical_native_polyline(geometry, transform, explicit_close),
        independent,
    )
}

fn selected_curve_with_native(
    geometry: &CurveGeometry,
    transform: CurveTransform,
    translation: PlanarTranslation,
    baseline_approximation: Option<CurveApproximation>,
    native: Result<crate::curves::NativeCanonicalPolyline, CanonicalSamplingRefusal>,
    independent: impl FnOnce() -> Result<
        crate::curves::CurveProcessingPolyline,
        crate::curves::CurveError,
    >,
) -> Result<SelectedContour, VectorPlanPreservation> {
    let native = native.and_then(|sample| {
        let affine_allowance = curve_arithmetic_allowance(geometry, transform, translation)
            .map_err(|_| CanonicalSamplingRefusal::BoundUnavailable)?;
        let arithmetic = sample.max_source_conversion_mm
            + sample.max_numeric_allowance_mm
            + sample.max_sample_f32_rounding_mm
            + affine_allowance;
        let deviation = sample.max_chord_error_mm + arithmetic;
        if !arithmetic.is_finite() || !deviation.is_finite() {
            return Err(CanonicalSamplingRefusal::BoundUnavailable);
        }
        Ok(SelectedContour {
            curved: true,
            provenance: match sample.policy {
                CurveSamplingPolicy::CanonicalWorldNativeUniformV1 => {
                    VectorSamplingProvenance::CanonicalWorldNativeUniformV1
                }
                CurveSamplingPolicy::CanonicalWorldNativeSpacedV1 => {
                    VectorSamplingProvenance::CanonicalWorldNativeSpacedV1
                }
                CurveSamplingPolicy::CanonicalWorldNativeUniformV2 => {
                    VectorSamplingProvenance::CanonicalWorldNativeUniformV2
                }
                CurveSamplingPolicy::CanonicalWorldNativeSpacedV2 => {
                    VectorSamplingProvenance::CanonicalWorldNativeSpacedV2
                }
                CurveSamplingPolicy::Uniform256V1 | CurveSamplingPolicy::AdaptiveV1 => {
                    return Err(CanonicalSamplingRefusal::BoundUnavailable);
                }
            },
            approximation: Some(CurveApproximation {
                policy: sample.policy,
                max_chord_error_mm: sample.max_chord_error_mm,
                max_quantization_error_mm: 0.0,
                max_arithmetic_error_mm: arithmetic,
                max_deviation_mm: deviation,
            }),
            points: sample.raw_points_mm,
            ideal_points: sample.ideal_points_mm,
        })
    });
    match native {
        Ok(selected) => Ok(selected),
        Err(reason) => {
            let points = independent()
                .map_err(|_| VectorPlanPreservation::SourceAssociation)?
                .points_mm;
            Ok(SelectedContour {
                ideal_points: points.clone(),
                points,
                curved: true,
                provenance: VectorSamplingProvenance::IndependentUniform256 {
                    reason: reason.into(),
                },
                approximation: baseline_approximation,
            })
        }
    }
}

fn sampled_contours(
    shape: &Shape,
    item: &crate::processing::ProcessingItem,
    translation: PlanarTranslation,
) -> Result<Vec<SelectedContour>, VectorPlanPreservation> {
    use VectorPlanPreservation::SourceAssociation;
    let points = match shape {
        Shape::Rectangle { .. } if shape.has_curve_outline() => {
            let (geometry, transform) = shape
                .curve_outline()
                .expect("curve outline")
                .map_err(|_| SourceAssociation)?;
            return selected_curve(
                &geometry,
                transform,
                false,
                translation,
                item.curve_approximation,
                || processing_polyline(&geometry, transform),
            )
            .map(|contour| vec![contour]);
        }
        Shape::Rectangle { .. } => shape
            .world_rectangle_corners()
            .map_err(|_| SourceAssociation)?
            .to_vec(),
        Shape::Line { .. } => shape
            .world_line_endpoints()
            .map_err(|_| SourceAssociation)?
            .to_vec(),
        Shape::Path { .. } => shape.world_path_points().map_err(|_| SourceAssociation)?,
        Shape::RegularPolygon {
            nominal_width,
            nominal_height,
            count,
            transform,
            ..
        } => {
            let mut p = crate::primitives::world_vertices(
                *nominal_width,
                *nominal_height,
                *count,
                None,
                *transform,
            )
            .map_err(|_| SourceAssociation)?;
            p.push(*p.first().ok_or(SourceAssociation)?);
            p
        }
        Shape::Star {
            nominal_width,
            nominal_height,
            count,
            inner_scale,
            transform,
            ..
        } => {
            let mut p = crate::primitives::world_vertices(
                *nominal_width,
                *nominal_height,
                *count,
                Some(*inner_scale),
                *transform,
            )
            .map_err(|_| SourceAssociation)?;
            p.push(*p.first().ok_or(SourceAssociation)?);
            p
        }
        Shape::CurvePath {
            geometry,
            transform,
            ..
        } => {
            return selected_curve(
                geometry,
                *transform,
                false,
                translation,
                item.curve_approximation,
                || processing_polyline(geometry, *transform),
            )
            .map(|contour| vec![contour]);
        }
        Shape::Ellipse {
            radius_x,
            radius_y,
            transform,
            ..
        } => {
            let geometry = ellipse_geometry(*radius_x, *radius_y).map_err(|_| SourceAssociation)?;
            return selected_curve_with_native(
                &geometry,
                *transform,
                translation,
                item.curve_approximation,
                crate::curves::canonical_native_primitive_ellipse(*radius_x, *radius_y, *transform),
                || processing_polyline(&geometry, *transform),
            )
            .map(|contour| vec![contour]);
        }
        Shape::Text { .. } | Shape::Outline { .. } | Shape::Code { .. } => {
            let (outline, transform) = shape.compound().ok_or(SourceAssociation)?;
            let baseline = item.contours.as_ref().ok_or(SourceAssociation)?;
            if baseline.len() != outline.contours.len() {
                return Err(SourceAssociation);
            }
            return outline
                .contours
                .iter()
                .zip(baseline)
                .map(|(source, previous)| {
                    let geometry = source.canonical_source_geometry();
                    selected_curve(
                        &geometry,
                        transform,
                        source.closed,
                        translation,
                        previous.curve_approximation,
                        || source.independent_processing_polyline(transform),
                    )
                })
                .collect();
        }
        Shape::Bitmap { .. } => return Err(VectorPlanPreservation::MixedRasterOrFill),
    };
    Ok(vec![plain_contour(points)])
}

fn stage(points: &[Point]) -> Result<Vec<PlanningPoint>, VectorPlanPreservation> {
    points
        .iter()
        .map(|p| {
            let (x, y) = (p.x as f32, p.y as f32);
            if !x.is_finite() || !y.is_finite() {
                return Err(VectorPlanPreservation::CoordinateDomain);
            }
            Ok(PlanningPoint { x, y })
        })
        .collect()
}

fn map_point(p: PlanningPoint, offset: PlanningPoint) -> Result<Point, VectorPlanPreservation> {
    let x = (p.x - offset.x) * 1.0_f32;
    let y = (p.y - offset.y) * 1.0_f32;
    if !x.is_finite() || !y.is_finite() {
        return Err(VectorPlanPreservation::CoordinateDomain);
    }
    Ok(Point {
        x: quantize(f64::from(x)).map_err(|_| VectorPlanPreservation::CoordinateDomain)?,
        y: quantize(f64::from(y)).map_err(|_| VectorPlanPreservation::CoordinateDomain)?,
    })
}

pub(crate) fn plan_ordinary_vectors(
    document: &Document,
    prepared: &PreparedDocument,
    translation: PlanarTranslation,
) -> Result<VectorExecutionPlan, VectorPlanPreservation> {
    if prepared
        .items
        .iter()
        .any(|item| !matches!(item, PreparedItem::Vector(_)))
    {
        return Err(VectorPlanPreservation::MixedRasterOrFill);
    }
    let offset = PlanningPoint {
        x: translation.x_offset_mm as f32,
        y: translation.y_offset_mm as f32,
    };
    if !offset.x.is_finite() || !offset.y.is_finite() {
        return Err(VectorPlanPreservation::CoordinateDomain);
    }
    let by_id: HashMap<u64, usize> = prepared
        .items
        .iter()
        .enumerate()
        .map(|(index, item)| (item.id(), index))
        .collect();
    if by_id.len() != prepared.items.len() {
        return Err(VectorPlanPreservation::SourceAssociation);
    }
    let mut records = Vec::new();
    let mut world = Vec::new();
    let mut buckets: BTreeMap<(usize, i32, i32, u8), Vec<usize>> = BTreeMap::new();
    let rank = document.output_rank();
    for shape in document.output_shapes(crate::output::OutputScope::PRIMARY) {
        let source_item_index = *by_id
            .get(&shape.id())
            .ok_or(VectorPlanPreservation::SourceAssociation)?;
        let PreparedItem::Vector(item) = &prepared.items[source_item_index] else {
            return Err(VectorPlanPreservation::MixedRasterOrFill);
        };
        let (layer, priority) =
            if document.processing_ordering == ProcessingDocumentOrdering::StableLayerPriority {
                let key = document
                    .planning_assignments
                    .iter()
                    .find(|key| key.shape_id == shape.id())
                    .ok_or(VectorPlanPreservation::SourceAssociation)?;
                (key.layer_id, key.priority_id)
            } else {
                (
                    1,
                    if item.mode == ProcessingMode::Cut {
                        22
                    } else {
                        21
                    },
                )
            };
        let mode = if item.mode == ProcessingMode::Cut {
            PlanningMode::InsideFirst
        } else {
            PlanningMode::Default
        };
        let contours = sampled_contours(shape, item, translation)?;
        let expected = item.contours.as_ref().map_or(1, Vec::len);
        if contours.len() != expected {
            return Err(VectorPlanPreservation::SourceAssociation);
        }
        for (index, selected) in contours.into_iter().enumerate() {
            let staged_points = stage(&selected.points)?;
            if staged_points.len() != selected.ideal_points.len() {
                return Err(VectorPlanPreservation::SourceAssociation);
            }
            let record_index = records.len();
            let contour_index = item.contours.as_ref().map(|_| index as u32);
            records.push(VectorRecord {
                source_id: shape.id(),
                original_contour_index: contour_index,
                source_item_index,
                staged_points,
                effective_layer: layer,
                effective_priority: priority,
                planning_mode: mode,
                sampled_curve: selected.curved,
                sampling_provenance: selected.provenance,
                curve_approximation: selected.approximation,
            });
            world.push(selected.ideal_points);
            buckets
                .entry((
                    rank(shape.id()),
                    layer,
                    priority,
                    if mode == PlanningMode::Default { 0 } else { 1 },
                ))
                .or_default()
                .push(record_index);
        }
    }
    if records.is_empty()
        || records
            .iter()
            .map(|r| r.source_id)
            .collect::<HashSet<_>>()
            .len()
            != prepared.items.len()
    {
        return Err(VectorPlanPreservation::SourceAssociation);
    }
    // Studio's settings group: power, speed and passes (not the cut options).
    let settings = |index: usize| match &prepared.items[records[index].source_item_index] {
        PreparedItem::Vector(item) => Some((
            item.settings.power_percent.to_bits(),
            item.settings.speed_mm_s.to_bits(),
            item.settings.passes,
        )),
        _ => None,
    };
    let mut visits = Vec::with_capacity(records.len());
    for indices in buckets.values_mut() {
        // Studio routes a bucket from its settings groups, in the order each
        // group first appears, so equally near contours go in that order.
        let mut groups = Vec::new();
        for &index in indices.iter() {
            if !groups.contains(&settings(index)) {
                groups.push(settings(index));
            }
        }
        indices.sort_by_key(|&index| groups.iter().position(|g| *g == settings(index)));
        let indices = &*indices;
        let mode = records[indices[0]].planning_mode;
        let inputs: Vec<_> = indices
            .iter()
            .map(|&index| PlanningContour {
                source_index: index,
                points: &records[index].staged_points,
            })
            .collect();
        let planned = plan_bucket(mode, &inputs).map_err(|e| match e {
            crate::vector_ordering::PlanningError::ResourceLimit => {
                VectorPlanPreservation::ResourceLimit
            }
            crate::vector_ordering::PlanningError::InvalidCoordinate
            | crate::vector_ordering::PlanningError::DistanceLimit => {
                VectorPlanPreservation::CoordinateDomain
            }
            _ => VectorPlanPreservation::UnsupportedTopology,
        })?;
        visits.extend(planned);
    }
    if visits.len() != records.len()
        || visits
            .iter()
            .map(|v| v.source_index)
            .collect::<HashSet<_>>()
            .len()
            != records.len()
    {
        return Err(VectorPlanPreservation::SourceAssociation);
    }
    let mut runs = Vec::with_capacity(visits.len());
    let mut total_outline_length_mm = 0.0;
    let mut total_processing_length_mm = 0.0;
    for visit in visits {
        let record = &records[visit.source_index];
        let indices = traversal_indices(&record.staged_points, visit.entry_index)
            .map_err(|_| VectorPlanPreservation::UnsupportedTopology)?;
        let mut points = Vec::with_capacity(indices.len());
        let mut displacement: f64 = 0.0;
        for &index in &indices {
            let mapped = map_point(record.staged_points[index], offset)?;
            let original = world[visit.source_index][index];
            let intended = Point {
                x: original.x - translation.x_offset_mm,
                y: original.y - translation.y_offset_mm,
            };
            displacement = displacement.max((mapped.x - intended.x).hypot(mapped.y - intended.y));
            points.push(mapped);
        }
        // A sampled curve may contain several chords inside one output cell.
        // The legacy compiler already coalesces those after quantization.
        if record.sampled_curve {
            points.dedup();
        }
        if points.len() < 2 || points.windows(2).any(|edge| edge[0] == edge[1]) {
            return Err(VectorPlanPreservation::MappingCollapse);
        }
        if crate::vector_ordering::is_closed(&record.staged_points) {
            let source = &world[visit.source_index];
            let first = source
                .first()
                .ok_or(VectorPlanPreservation::SourceAssociation)?;
            let last = source
                .last()
                .ok_or(VectorPlanPreservation::SourceAssociation)?;
            // An interior entry omits original index 0. Its reconstructed
            // endpoints coincide, so measuring them would hide the original
            // near-closed seam displaced by reconstruction.
            displacement += (first.x - last.x).hypot(first.y - last.y);
            let mut distinct = Vec::with_capacity(3);
            for point in &points {
                if !distinct.contains(point) {
                    distinct.push(*point);
                    if distinct.len() == 3 {
                        break;
                    }
                }
            }
            if distinct.len() < 3 {
                return Err(VectorPlanPreservation::MappingCollapse);
            }
            // Compound contours retain the legacy nonzero-axis admission
            // after mapped quantization. Apply it to all closed contours so
            // a planned path never weakens that geometry guarantee.
            let source_min_x = source.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
            let source_max_x = source.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
            let source_min_y = source.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
            let source_max_y = source.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
            let mapped_min_x = points.iter().map(|p| p.x).fold(f64::INFINITY, f64::min);
            let mapped_max_x = points.iter().map(|p| p.x).fold(f64::NEG_INFINITY, f64::max);
            let mapped_min_y = points.iter().map(|p| p.y).fold(f64::INFINITY, f64::min);
            let mapped_max_y = points.iter().map(|p| p.y).fold(f64::NEG_INFINITY, f64::max);
            if (source_max_x > source_min_x && mapped_max_x == mapped_min_x)
                || (source_max_y > source_min_y && mapped_max_y == mapped_min_y)
            {
                return Err(VectorPlanPreservation::MappingCollapse);
            }
        }
        let length = points
            .windows(2)
            .map(|edge| (edge[1].x - edge[0].x).hypot(edge[1].y - edge[0].y))
            .sum::<f64>();
        if !length.is_finite() || !displacement.is_finite() {
            return Err(VectorPlanPreservation::CoordinateDomain);
        }
        if record.curve_approximation.is_some_and(|approximation| {
            !(approximation.max_deviation_mm + displacement).is_finite()
                || !(approximation.max_quantization_error_mm + displacement).is_finite()
        }) {
            return Err(VectorPlanPreservation::CoordinateDomain);
        }
        total_outline_length_mm += length;
        let item = match &prepared.items[record.source_item_index] {
            PreparedItem::Vector(v) => v,
            _ => return Err(VectorPlanPreservation::SourceAssociation),
        };
        total_processing_length_mm += length * f64::from(item.settings.passes);
        if !total_outline_length_mm.is_finite() || !total_processing_length_mm.is_finite() {
            return Err(VectorPlanPreservation::CoordinateDomain);
        }
        runs.push(VectorRun {
            record_index: visit.source_index,
            entry_index: visit.entry_index,
            emitted_points: points,
            outline_length_mm: length,
            max_mapping_displacement_mm: displacement,
        });
    }
    Ok(VectorExecutionPlan {
        records,
        runs,
        qualification: VectorPlanQualification::PlannedSampledContours,
        total_outline_length_mm,
        total_processing_length_mm,
    })
}

#[cfg(test)]
#[path = "../../../tests/vector_planning/ordinary.rs"]
mod tests;
