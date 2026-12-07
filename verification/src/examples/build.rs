//! A small drawing vocabulary over the editor's actions, shared by the
//! examples. Every shape goes through the same automation the app uses.
use lasercraft::{Controller, automation};
use serde_json::{Value, json};
use std::error::Error;

pub type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// The operations an example uses, in the order its job runs them: marks
/// first, then the cuts that drop the parts out.
#[derive(Clone, Copy)]
pub enum Operation {
    Engrave,
    Score,
    Cut,
}

pub struct Builder {
    pub controller: Controller,
    /// Targets collected for each operation's layer.
    layers: [Vec<Value>; 3],
}

pub fn target(id: u64) -> Value {
    json!({"kind":"shape","id":id})
}

fn ids(reply: &Value, key: &str) -> Vec<u64> {
    reply[key]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64)
        .collect()
}

impl Builder {
    pub fn new(name: &str) -> Result<Self> {
        let mut builder = Self {
            controller: Controller::new(),
            layers: Default::default(),
        };
        builder.act("rename_project", json!({"name":name}))?;
        Ok(builder)
    }
    pub fn act(&mut self, name: &str, arguments: Value) -> Result<Value> {
        automation::run_action(&mut self.controller, name, arguments)
            .map_err(|e| format!("{name}: {}", e.message).into())
    }
    fn epoch(&self) -> u64 {
        self.controller.vector_state().selection_epoch
    }
    fn new_id(&mut self, name: &str, arguments: Value) -> Result<u64> {
        self.act(name, arguments)?["id"]
            .as_u64()
            .ok_or_else(|| format!("{name} returned no id").into())
    }
    pub fn circle(&mut self, cx: f64, cy: f64, d: f64) -> Result<u64> {
        self.new_id(
            "add_ellipse",
            json!({"x":cx-d/2.,"y":cy-d/2.,"width":d,"height":d}),
        )
    }
    pub fn rectangle(&mut self, x: f64, y: f64, w: f64, h: f64, radius: f64) -> Result<u64> {
        let epoch = self.epoch();
        self.new_id(
            "create_rectangle",
            json!({"x":x,"y":y,"width":w,"height":h,"corners":{"radius":radius},
                "expected_selection_epoch":epoch}),
        )
    }
    /// A star of `points` points; `inner` is the inner radius as a fraction
    /// of the outer one.
    pub fn star(&mut self, cx: f64, cy: f64, d: f64, points: u32, inner: f64) -> Result<u64> {
        let epoch = self.epoch();
        let id = self.new_id(
            "create_star",
            json!({"x":cx-d/2.,"y":cy-d/2.,"width":d,"height":d,"expected_selection_epoch":epoch}),
        )?;
        let epoch = self.epoch();
        self.act(
            "set_star_count",
            json!({"id":id,"count":points,"expected_selection_epoch":epoch}),
        )?;
        let epoch = self.epoch();
        self.act(
            "set_star_inner_scale",
            json!({"id":id,"inner_scale":inner,"expected_selection_epoch":epoch}),
        )?;
        Ok(id)
    }
    /// A closed polygon through the points.
    pub fn polygon(&mut self, points: &[(f64, f64)]) -> Result<u64> {
        let mut points: Vec<_> = points.iter().map(|&(x, y)| json!({"x":x,"y":y})).collect();
        points.push(points[0].clone());
        self.new_id("add_path", json!({"points":points}))
    }
    /// An open line through the points.
    pub fn line(&mut self, points: &[(f64, f64)]) -> Result<u64> {
        let points: Vec<_> = points.iter().map(|&(x, y)| json!({"x":x,"y":y})).collect();
        self.new_id("add_path", json!({"points":points}))
    }
    /// Text in `family`, centred on `cx` with its baseline at `baseline`.
    pub fn text(
        &mut self,
        text: &str,
        family: &str,
        size_pt: f64,
        (cx, baseline): (f64, f64),
        spacing: f64,
        curve: f64,
    ) -> Result<u64> {
        self.new_id(
            "add_text",
            json!({"spec":{"text":text,"font":{"family":family},"font_size_pt":size_pt,
                "letter_spacing":spacing,"align":"center","curve":curve},
                "placement":{"center_x_mm":cx,"baseline_y_mm":baseline}}),
        )
    }
    /// Text in `family` with its top-left corner at (`x`, `y`).
    pub fn text_at(
        &mut self,
        text: &str,
        family: &str,
        size_pt: f64,
        (x, y): (f64, f64),
    ) -> Result<u64> {
        self.new_id(
            "add_text",
            json!({"spec":{"text":text,"font":{"family":family},"font_size_pt":size_pt,
                "align":"left"},
                "placement":{"left_x_mm":x,"top_y_mm":y}}),
        )
    }
    /// A Boolean of the shapes; the first is the back-most operand.
    pub fn combine(&mut self, shapes: &[u64], operation: &str) -> Result<u64> {
        let targets: Vec<_> = shapes.iter().map(|&id| target(id)).collect();
        let reply = self.act(
            "combine_targets",
            json!({"targets":targets,"operation":operation}),
        )?;
        ids(&reply, "ids")
            .first()
            .copied()
            .ok_or_else(|| "combine returned no shape".into())
    }
    /// `copies` copies around a centre; returns the source and every copy.
    pub fn around(&mut self, id: u64, (cx, cy): (f64, f64), copies: u32) -> Result<Vec<u64>> {
        let reply = self.act(
            "array_targets",
            json!({"targets":[target(id)],"layout":{"kind":"circular","center":{"x":cx,"y":cy},"copies":copies}}),
        )?;
        let mut all = vec![id];
        all.extend(ids(&reply, "shape_ids"));
        Ok(all)
    }
    pub fn generate(&mut self, generator: Value) -> Result<Vec<u64>> {
        Ok(ids(&self.act("generate", generator)?, "ids"))
    }
    pub fn bounds(&mut self, shapes: &[u64]) -> Result<(f64, f64, f64, f64)> {
        let targets: Vec<_> = shapes.iter().map(|&id| target(id)).collect();
        let reply = self.act("targets_bounds", json!({"targets":targets}))?;
        let b = reply.get("bounds").unwrap_or(&reply);
        let n = |key: &str| b[key].as_f64().unwrap_or_default();
        Ok((n("x"), n("y"), n("width"), n("height")))
    }
    /// Moves the shapes so their bounds' top-left lands on (`x`, `y`).
    pub fn move_to(&mut self, shapes: &[u64], x: f64, y: f64) -> Result<()> {
        let (left, top, _, _) = self.bounds(shapes)?;
        let targets: Vec<_> = shapes.iter().map(|&id| target(id)).collect();
        self.act(
            "translate_targets",
            json!({"targets":targets,"delta_x":x-left,"delta_y":y-top}),
        )?;
        Ok(())
    }
    pub fn rotate(&mut self, shapes: &[u64], degrees: f64) -> Result<()> {
        let targets: Vec<_> = shapes.iter().map(|&id| target(id)).collect();
        self.act(
            "rotate_targets",
            json!({"targets":targets,"degrees":degrees}),
        )?;
        Ok(())
    }
    pub fn rename(&mut self, id: u64, name: &str) -> Result<()> {
        self.act("rename_object", json!({"target":target(id),"name":name}))?;
        Ok(())
    }
    /// Groups and names the shapes; returns the group's id.
    pub fn group(&mut self, shapes: &[u64], name: &str) -> Result<u64> {
        let targets: Vec<_> = shapes.iter().map(|&id| target(id)).collect();
        let group = self.act("group_targets", json!({"targets":targets}))?["group_id"]
            .as_u64()
            .ok_or("group returned no id")?;
        self.act(
            "rename_object",
            json!({"target":{"kind":"group","id":group},"name":name}),
        )?;
        Ok(group)
    }
    /// Puts the shapes on an operation's layer once the artwork is drawn.
    pub fn process(&mut self, shapes: &[u64], operation: Operation) {
        self.layers[operation as usize].extend(shapes.iter().map(|&id| target(id)));
    }
    /// One layer per operation used, in job order. The settings are starting
    /// points for 3 mm plywood, not qualified recipes: run a test grid on
    /// your own material first.
    pub fn finish_layers(&mut self) -> Result<()> {
        let edits = [
            json!({"layer":1,"operation":"fill","fill":{"power_percent":35.,"speed_mm_s":200.}}),
            json!({"layer":10,"operation":"score","score":{"power_percent":30.,"speed_mm_s":60.}}),
            json!({"layer":2,"operation":"cut","cut":{"power_percent":100.,"speed_mm_s":8.}}),
        ];
        let mut position = 0;
        for (targets, edit) in std::mem::take(&mut self.layers).into_iter().zip(edits) {
            if targets.is_empty() {
                continue;
            }
            let layer = edit["layer"].clone();
            self.act(
                "set_targets_layer",
                json!({"targets":targets,"layer":layer}),
            )?;
            self.act("set_layer", edit)?;
            self.act("move_layer", json!({"layer":layer,"position":position}))?;
            position += 1;
        }
        Ok(())
    }
}
