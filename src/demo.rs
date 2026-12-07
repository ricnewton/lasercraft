//! The `--demo` scene: a night-sky coaster set in a finger-jointed box, laid
//! out on one 300 × 300 mm sheet of 3 mm plywood. It is built with the same
//! actions the editor uses, on a private controller with no application
//! storage, so building it never changes the user's saved editor defaults.
//! The app opens the finished document with `load_json`.
use crate::{
    Controller,
    automation::{self, ActionError},
};
use serde_json::{Value, json};

/// Coaster diameter, and the box inside that holds a stack of them.
const COASTER: f64 = 80.;
const STOCK: f64 = 3.;

/// The demo document as `load_json` takes it.
pub fn document() -> Result<Value, ActionError> {
    let mut demo = Demo(Controller::new(), Default::default());
    demo.build()?;
    Ok(json!(demo.0.document()))
}

/// The demo's operations, in the order the job runs them.
#[derive(Clone, Copy)]
enum Operation {
    Engrave,
    Score,
    Cut,
}
use Operation::{Cut, Engrave, Score};

/// The controller, and the targets for each operation's layer.
struct Demo(Controller, [Vec<Value>; 3]);

fn target(id: u64) -> Value {
    json!({"kind":"shape","id":id})
}

impl Demo {
    fn act(&mut self, name: &str, arguments: Value) -> Result<Value, ActionError> {
        automation::run_action(&mut self.0, name, arguments)
    }
    fn epoch(&self) -> u64 {
        self.0.vector_state().selection_epoch
    }
    fn new_id(&mut self, name: &str, arguments: Value) -> Result<u64, ActionError> {
        let reply = self.act(name, arguments)?;
        reply["id"]
            .as_u64()
            .ok_or_else(|| ActionError::new("internal_error", format!("{name} returned no id")))
    }
    fn ellipse(&mut self, cx: f64, cy: f64, d: f64) -> Result<u64, ActionError> {
        self.new_id(
            "add_ellipse",
            json!({"x":cx-d/2.,"y":cy-d/2.,"width":d,"height":d}),
        )
    }
    fn star(&mut self, cx: f64, cy: f64, d: f64) -> Result<u64, ActionError> {
        let epoch = self.epoch();
        self.new_id(
            "create_star",
            json!({"x":cx-d/2.,"y":cy-d/2.,"width":d,"height":d,"expected_selection_epoch":epoch}),
        )
    }
    fn path(&mut self, points: &[(f64, f64)]) -> Result<u64, ActionError> {
        let mut points: Vec<_> = points.iter().map(|&(x, y)| json!({"x":x,"y":y})).collect();
        points.push(points[0].clone());
        self.new_id("add_path", json!({"points":points}))
    }
    fn text(
        &mut self,
        text: &str,
        size_pt: f64,
        cx: f64,
        baseline: f64,
        curve: f64,
    ) -> Result<u64, ActionError> {
        self.new_id(
            "add_text",
            json!({"spec":{"text":text,"font":{"family":"Arvo"},"font_size_pt":size_pt,
                "letter_spacing":1.5,"align":"center","curve":curve},
                "placement":{"center_x_mm":cx,"baseline_y_mm":baseline}}),
        )
    }
    /// Boolean of the shapes; the first is the back-most operand.
    fn combine(&mut self, ids: &[u64], operation: &str) -> Result<u64, ActionError> {
        let targets: Vec<_> = ids.iter().map(|&id| target(id)).collect();
        let reply = self.act(
            "combine_targets",
            json!({"targets":targets,"operation":operation}),
        )?;
        reply["ids"][0]
            .as_u64()
            .ok_or_else(|| ActionError::new("internal_error", "Combine returned no shape"))
    }
    /// Copies around a centre; returns the source and every copy.
    fn around(&mut self, id: u64, cx: f64, cy: f64, copies: u32) -> Result<Vec<u64>, ActionError> {
        let reply = self.act(
            "array_targets",
            json!({"targets":[target(id)],"layout":{"kind":"circular","center":{"x":cx,"y":cy},"copies":copies}}),
        )?;
        let mut ids = vec![id];
        ids.extend(
            reply["shape_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64),
        );
        Ok(ids)
    }
    fn bounds(&mut self, ids: &[u64]) -> Result<(f64, f64, f64, f64), ActionError> {
        let targets: Vec<_> = ids.iter().map(|&id| target(id)).collect();
        let reply = self.act("targets_bounds", json!({"targets":targets}))?;
        let b = reply.get("bounds").unwrap_or(&reply);
        let n = |key: &str| b[key].as_f64().unwrap_or_default();
        Ok((n("x"), n("y"), n("width"), n("height")))
    }
    fn move_to(&mut self, ids: &[u64], x: f64, y: f64) -> Result<(), ActionError> {
        let (left, top, _, _) = self.bounds(ids)?;
        let targets: Vec<_> = ids.iter().map(|&id| target(id)).collect();
        self.act(
            "translate_targets",
            json!({"targets":targets,"delta_x":x-left,"delta_y":y-top}),
        )?;
        Ok(())
    }
    /// Puts the shapes on an operation's layer once the artwork is drawn.
    fn process(&mut self, ids: &[u64], operation: Operation) {
        self.1[operation as usize].extend(ids.iter().map(|&id| target(id)));
    }
    /// One layer per operation, in the order a job runs them: Engrave,
    /// Score, then Cut, so parts are marked before they drop out. The
    /// settings are starting points for 3 mm plywood, not qualified recipes.
    fn layers(&mut self) -> Result<(), ActionError> {
        let edits = [
            (
                json!({"layer":1,"operation":"fill","fill":{"power_percent":35.,"speed_mm_s":200.}}),
                1,
            ),
            (
                json!({"layer":10,"operation":"score","score":{"power_percent":30.,"speed_mm_s":60.}}),
                10,
            ),
            (
                json!({"layer":2,"operation":"cut","cut":{"power_percent":100.,"speed_mm_s":8.}}),
                2,
            ),
        ];
        for (position, (operation, (edit, layer))) in
            self.1.clone().into_iter().zip(edits).enumerate()
        {
            self.act(
                "set_targets_layer",
                json!({"targets":operation,"layer":layer}),
            )?;
            self.act("set_layer", edit)?;
            self.act("move_layer", json!({"layer":layer,"position":position}))?;
        }
        Ok(())
    }
    fn name_group(&mut self, group: u64, name: &str) -> Result<(), ActionError> {
        self.act(
            "rename_object",
            json!({"target":{"kind":"group","id":group},"name":name}),
        )?;
        Ok(())
    }
    fn group(&mut self, ids: &[u64], name: &str) -> Result<(), ActionError> {
        let targets: Vec<_> = ids.iter().map(|&id| target(id)).collect();
        let reply = self.act("group_targets", json!({"targets":targets}))?;
        let group = reply["group_id"]
            .as_u64()
            .ok_or_else(|| ActionError::new("internal_error", "Group returned no id"))?;
        self.name_group(group, name)
    }

    fn build(&mut self) -> Result<(), ActionError> {
        self.act("rename_project", json!({"name":"Night sky coaster box"}))?;
        let lid = self.make_box()?;
        self.lid_artwork(lid)?;
        let coasters = [(250., 50.), (250., 145.), (50., 240.), (145., 240.)];
        self.coaster(coasters[0], "SUN", Self::sun)?;
        self.coaster(coasters[1], "MOON", Self::moon)?;
        self.coaster(coasters[2], "PEAKS", Self::peaks)?;
        self.coaster(coasters[3], "STARS", Self::stars)?;
        self.gift_tag()?;
        self.layers()
    }

    /// The box panels, re-laid to share the sheet; returns the lid's top-left.
    fn make_box(&mut self) -> Result<(f64, f64), ActionError> {
        let side = COASTER + 6. + 2. * STOCK;
        let reply = self.act(
            "generate",
            json!({"kind":"box","width_mm":side,"depth_mm":side,"height_mm":32.,
                "thickness_mm":STOCK,"center":{"x":150.,"y":150.}}),
        )?;
        let ids: Vec<u64> = reply["ids"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_u64)
            .collect();
        let [front, back, left, right, bottom, top] = ids[..] else {
            return Err(ActionError::new("internal_error", "Box has six panels"));
        };
        let gap = 6.;
        let column = 8. + side + gap;
        let lid = (8., 8.);
        self.move_to(&[top], lid.0, lid.1)?;
        self.move_to(&[bottom], column, 8.)?;
        let walls = 8. + side + gap;
        self.move_to(&[front], 8., walls)?;
        self.move_to(&[back], column, walls)?;
        self.move_to(&[left], 8., walls + 32. + gap)?;
        self.move_to(&[right], column, walls + 32. + gap)?;
        for (id, name) in [
            (front, "Front"),
            (back, "Back"),
            (left, "Left side"),
            (right, "Right side"),
            (bottom, "Bottom"),
            (top, "Lid"),
        ] {
            self.act("rename_object", json!({"target":target(id),"name":name}))?;
        }
        let group = self
            .0
            .document()
            .groups
            .last()
            .map(|g| g.id)
            .ok_or_else(|| ActionError::new("internal_error", "The box panels are not grouped"))?;
        self.1[Cut as usize].push(json!({"kind":"group","id":group}));
        self.name_group(group, "Box")?;
        self.front_stars(front)?;
        Ok(lid)
    }

    /// A row of stars across the front wall.
    fn front_stars(&mut self, front: u64) -> Result<(), ActionError> {
        let (x, y, w, h) = self.bounds(&[front])?;
        let star = self.star(x + w / 2., y + h / 2., 9.)?;
        let mut stars = vec![star];
        let reply = self.act(
            "array_targets",
            json!({"targets":[target(star)],"layout":{"kind":"grid","columns":5,"rows":1,
                "x_spacing":14.,"y_spacing":1.,"spacing":"center_to_center"}}),
        )?;
        stars.extend(
            reply["shape_ids"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_u64),
        );
        let (_, _, row, _) = self.bounds(&stars)?;
        self.move_to(&stars, x + (w - row) / 2., y + (h - 9.) / 2.)?;
        self.process(&stars, Engrave);
        self.group(&stars, "Front wall stars")
    }

    /// Mountains under a crescent moon in a scored ring, and a title.
    fn lid_artwork(&mut self, (x, y): (f64, f64)) -> Result<(), ActionError> {
        let side = COASTER + 6. + 2. * STOCK;
        let (cx, cy, d) = (x + side / 2., y + side / 2. - 5., 62.);
        let ring = self.ellipse(cx, cy, d + 4.)?;
        self.process(&[ring], Score);
        let mut art = self.landscape(cx, cy, d)?;
        let moon = self.crescent(cx + 12., cy - 14., 15.)?;
        art.push(moon);
        for (dx, dy, size) in [
            (-16., -16., 5.),
            (-6., -22., 3.5),
            (-22., -4., 3.),
            (2., -10., 2.5),
            (22., -2., 3.),
        ] {
            art.push(self.star(cx + dx, cy + dy, size)?);
        }
        self.process(&art, Engrave);
        let title = self.text("NIGHT SKY", 13., cx, y + side - 7., 0.)?;
        self.process(&[title], Engrave);
        art.extend([ring, title]);
        self.group(&art, "Lid artwork")
    }

    /// A mountain range clipped to a disk of diameter `d`.
    fn landscape(&mut self, cx: f64, cy: f64, d: f64) -> Result<Vec<u64>, ActionError> {
        let r = d / 2.;
        let mut ids = vec![];
        for (ridge, depth) in [
            (
                &[
                    (-1.1, 0.35),
                    (-0.6, -0.05),
                    (-0.35, 0.15),
                    (0.05, -0.3),
                    (0.45, 0.1),
                    (0.7, -0.05),
                    (1.1, 0.3),
                ][..],
                0.,
            ),
            (
                &[
                    (-1.1, 0.6),
                    (-0.7, 0.35),
                    (-0.3, 0.55),
                    (0.25, 0.3),
                    (0.75, 0.5),
                    (1.1, 0.45),
                ][..],
                1.,
            ),
        ] {
            let mut points: Vec<_> = ridge
                .iter()
                .map(|&(px, py)| (cx + px * r, cy + py * r))
                .collect();
            points.extend([(cx + 1.1 * r, cy + 1.1 * r), (cx - 1.1 * r, cy + 1.1 * r)]);
            let range = self.path(&points)?;
            let disk = self.ellipse(cx, cy, d - depth)?;
            ids.push(self.combine(&[range, disk], "intersect")?);
        }
        // The near range is cut out of the far one, so a thin unburnt line
        // separates them.
        let far = ids[0];
        let near = ids[1];
        let gap = self.act(
            "offset_targets",
            json!({"targets":[target(near)],"settings":{"distance_mm":1.2}}),
        )?;
        if let Some(outline) = gap["ids"][0].as_u64() {
            ids[0] = self.combine(&[far, outline], "subtract")?;
        }
        Ok(ids)
    }

    fn crescent(&mut self, cx: f64, cy: f64, d: f64) -> Result<u64, ActionError> {
        let moon = self.ellipse(cx, cy, d)?;
        let shadow = self.ellipse(cx + d * 0.28, cy - d * 0.12, d * 0.85)?;
        self.combine(&[moon, shadow], "subtract")
    }

    /// A round coaster: cut outline, scored inner ring, engraved motif and
    /// a curved label.
    fn coaster(
        &mut self,
        (cx, cy): (f64, f64),
        label: &str,
        motif: fn(&mut Self, f64, f64) -> Result<Vec<u64>, ActionError>,
    ) -> Result<(), ActionError> {
        let blank = self.ellipse(cx, cy, COASTER)?;
        self.process(&[blank], Cut);
        let ring = self.ellipse(cx, cy, COASTER - 8.)?;
        self.process(&[ring], Score);
        let mut art = motif(self, cx, cy - 4.)?;
        art.push(self.text(label, 12., cx, cy + 30., 60.)?);
        self.process(&art, Engrave);
        art.extend([blank, ring]);
        self.group(&art, &format!("{} coaster", title_case(label)))
    }

    fn sun(&mut self, cx: f64, cy: f64) -> Result<Vec<u64>, ActionError> {
        let disk = self.ellipse(cx, cy, 20.)?;
        let ray = self.path(&[(cx - 2., cy - 14.), (cx, cy - 24.), (cx + 2., cy - 14.)])?;
        let mut ids = self.around(ray, cx, cy, 12)?;
        ids.push(disk);
        Ok(ids)
    }

    fn moon(&mut self, cx: f64, cy: f64) -> Result<Vec<u64>, ActionError> {
        let mut ids = vec![self.crescent(cx - 3., cy, 34.)?];
        for (dx, dy, size) in [(14., -12., 7.), (18., 6., 4.), (8., 16., 3.)] {
            ids.push(self.star(cx + dx, cy + dy, size)?);
        }
        Ok(ids)
    }

    fn peaks(&mut self, cx: f64, cy: f64) -> Result<Vec<u64>, ActionError> {
        let mut ids = vec![];
        for (ridge, base) in [
            (
                &[
                    (-26., 4.),
                    (-12., -14.),
                    (-6., -6.),
                    (4., -20.),
                    (16., -2.),
                    (26., 4.),
                ][..],
                12.,
            ),
            (
                &[
                    (-26., 8.),
                    (-16., 0.),
                    (-6., 8.),
                    (8., -4.),
                    (20., 6.),
                    (26., 4.),
                ][..],
                12.,
            ),
        ] {
            let mut points: Vec<_> = ridge.iter().map(|&(x, y)| (cx + x, cy + y)).collect();
            points.extend([(cx + 26., cy + base), (cx - 26., cy + base)]);
            ids.push(self.path(&points)?);
        }
        // A thin unburnt line between the ranges, as on the lid.
        let gap = self.act(
            "offset_targets",
            json!({"targets":[target(ids[1])],"settings":{"distance_mm":1.2}}),
        )?;
        if let Some(outline) = gap["ids"][0].as_u64() {
            ids[0] = self.combine(&[ids[0], outline], "subtract")?;
        }
        ids.push(self.ellipse(cx + 14., cy - 16., 9.)?);
        Ok(ids)
    }

    fn stars(&mut self, cx: f64, cy: f64) -> Result<Vec<u64>, ActionError> {
        let big = self.star(cx, cy, 24.)?;
        let small = self.star(cx, cy - 20., 5.)?;
        let mut ids = self.around(small, cx, cy, 10)?;
        ids.push(big);
        Ok(ids)
    }

    /// A gift tag with a hole, engraved with a star and a short message.
    fn gift_tag(&mut self) -> Result<(), ActionError> {
        let (cx, cy, w, h) = (250., 240., 48., 80.);
        let reply = self.act(
            "generate",
            json!({"kind":"tag","width_mm":w,"height_mm":h,"corner_radius_mm":6.,
                "hole_diameter_mm":5.,"hole_x_mm":w/2.,"hole_y_mm":9.,"center":{"x":cx,"y":cy}}),
        )?;
        let tag = reply["ids"][0]
            .as_u64()
            .ok_or_else(|| ActionError::new("internal_error", "Tag returned no shape"))?;
        self.process(&[tag], Cut);
        let star = self.star(cx, cy - 12., 16.)?;
        let text = self.new_id(
            "add_text",
            json!({"spec":{"text":"MADE WITH\nLASERCRAFT","font":{"family":"Arvo"},"font_size_pt":11.,
                "letter_spacing":1.,"align":"center"},"placement":{"center_x_mm":cx,"baseline_y_mm":cy+12.}}),
        )?;
        self.process(&[star, text], Engrave);
        self.group(&[tag, star, text], "Gift tag")
    }
}

fn title_case(word: &str) -> String {
    let lower = word.to_lowercase();
    let mut chars = lower.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{material_context::VectorOperation, model::Document};

    #[test]
    fn demo_engraves_scores_and_cuts_on_one_sheet() {
        let document: Document = serde_json::from_value(document().unwrap()).unwrap();
        let layers: Vec<_> = document
            .layers
            .iter()
            .map(|l| (l.layer, l.settings.active_operation))
            .collect();
        assert_eq!(
            layers,
            [
                (1, VectorOperation::Fill),
                (10, VectorOperation::Score),
                (2, VectorOperation::Cut)
            ],
            "Engrave, then Score, then Cut"
        );
        let on = |layer| {
            document
                .processing_settings
                .iter()
                .filter(|b| b.layer == layer && b.follow_layer)
                .count()
        };
        // Six box panels, four coasters and the tag; a ring on the lid and
        // on each coaster; everything else is engraved artwork.
        assert_eq!((on(2), on(10)), (11, 5));
        assert!(on(1) > 40, "{}", on(1));
        assert_eq!(
            on(1) + on(10) + on(2),
            document.shapes.len(),
            "every object follows its layer"
        );
    }

    /// #344: the demo used to fail Process with "Job summary exceeds local
    /// 16 KiB limit".
    #[test]
    fn demo_prepares_with_a_bounded_summary() {
        let mut controller = crate::Controller::new();
        controller
            .load_json(&serde_json::to_vec(&document().unwrap()).unwrap())
            .unwrap();
        let context = crate::job::PlanarJobContext {
            profile: crate::job::PlanarSetupProfile::M1Ultra20WNeutralOffline,
            manual_distance_mm: Some(10.0),
            material_category: crate::job::MaterialCategory::Wood,
            translation: crate::score::PlanarTranslation::document_coordinates(),
        };
        let job = controller.prepare_job(context).unwrap();
        crate::automation::job_summary(&job).unwrap();
    }
}
