//! Compound paths: join closed shapes into one even-odd path, or release one
//! into its contours.
use crate::compound::CompoundOutline;
use crate::curves::CurveError;
use kurbo::{BezPath, PathEl};

/// Each closed subpath of `paths` on its own.
fn subpaths(paths: &[BezPath]) -> Vec<BezPath> {
    let mut out: Vec<BezPath> = Vec::new();
    for el in paths.iter().flat_map(|p| p.elements()) {
        if matches!(el, PathEl::MoveTo(_)) || out.is_empty() {
            out.push(BezPath::new());
        }
        if let Some(last) = out.last_mut() {
            last.push(*el);
        }
    }
    out
}

/// Join closed world paths into one compound path that fills even-odd, as
/// Studio's "Create compound vector": a region covered by an odd number of
/// contours is filled, so nested contours become holes and crossing contours
/// cut each other. Outlines fill nonzero, so the even-odd regions are resolved
/// into contours here.
pub fn make_compound(paths: &[BezPath]) -> Result<CompoundOutline, CurveError> {
    let parts = subpaths(paths);
    if parts.is_empty() {
        return Err(CurveError::InvalidGeometry);
    }
    crate::path_ops::combine(&parts, crate::path_ops::BooleanOperation::Exclude)?
        .pop()
        .filter(|outline| !outline.contours.is_empty())
        .ok_or(CurveError::InvalidGeometry)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kurbo::{Circle, Rect, Shape as _};

    #[test]
    fn a_compound_of_nested_shapes_winds_the_inner_one_as_a_hole() {
        let outer = Rect::new(0., 0., 40., 40.).to_path(0.01);
        let inner = Circle::new((20., 20.), 5.).to_path(0.01);
        let apart = Rect::new(50., 0., 60., 10.).to_path(0.01);
        let outline = make_compound(&[outer, inner, apart]).unwrap();
        assert_eq!(outline.contours.len(), 3);
        let path = crate::path_ops::outline_path(&outline, Default::default()).unwrap();
        assert_ne!(path.winding((2., 2.).into()), 0);
        assert_eq!(path.winding((20., 20.).into()), 0, "the circle is a hole");
        assert_ne!(path.winding((55., 5.).into()), 0);
    }

    #[test]
    fn crossing_contours_leave_their_overlap_unfilled() {
        let wide = Rect::new(10., 20., 50., 30.).to_path(0.01);
        let tall = Rect::new(25., 10., 35., 40.).to_path(0.01);
        let outline = make_compound(&[wide, tall]).unwrap();
        let path = crate::path_ops::outline_path(&outline, Default::default()).unwrap();
        assert_ne!(path.winding((15., 25.).into()), 0);
        assert_ne!(path.winding((30., 15.).into()), 0);
        assert_eq!(path.winding((30., 25.).into()), 0, "the overlap is a hole");
    }
}
