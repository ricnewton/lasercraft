//! Published JSON schema for `load_json` documents in the current format.
//!
//! Older format versions are refused by the model, so only the current one is described.
use crate::composition::SelectionTarget;
use crate::material_catalogue::RecipeKey;
use crate::material_context::FillSettings;
use crate::output::OutputScope;
use crate::text::TextSpec;
use schemars::{JsonSchema, Schema, SchemaGenerator};
use serde_json::{Value, json};

pub(crate) fn document(generator: &mut SchemaGenerator) -> Schema {
    let schemas = Schemas {
        target: of::<SelectionTarget>(generator),
        recipe_key: of::<RecipeKey>(generator),
        fill: of::<FillSettings>(generator),
        text_spec: of::<TextSpec>(generator),
        output_scope: of::<OutputScope>(generator),
        corners: of::<crate::corners::RectangleCorners>(generator),
    };
    Schema::try_from(load_document_schema(&schemas)).expect("document schema is an object")
}

fn of<T: JsonSchema>(generator: &mut SchemaGenerator) -> Value {
    generator.subschema_for::<T>().to_value()
}

struct Schemas {
    target: Value,
    recipe_key: Value,
    fill: Value,
    text_spec: Value,
    output_scope: Value,
    corners: Value,
}

fn number(min: f64, max: f64, exclusive_min: bool) -> Value {
    if exclusive_min {
        json!({"type":"number","exclusiveMinimum":min,"maximum":max})
    } else {
        json!({"type":"number","minimum":min,"maximum":max})
    }
}

/// A shape object; every property except `optional` is required.
fn shape(kind: &str, mut properties: Value, optional: &[&str]) -> Value {
    properties["kind"] = json!({"const":kind});
    properties["id"] = json!({"type":"integer","minimum":1});
    let required: Vec<_> = properties
        .as_object()
        .unwrap()
        .keys()
        .filter(|key| !optional.contains(&key.as_str()))
        .cloned()
        .collect();
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}

fn load_document_schema(s: &Schemas) -> Value {
    // Local coordinates and transforms may lie outside the page; the shared
    // controller validates determinants and transformed bounds.
    let point = json!({"type":"object","properties":{"x":{"type":"number"},"y":{"type":"number"}},"required":["x","y"],"additionalProperties":false});
    let transform = json!({"type":"object","properties":{
    "scale_x":{"type":"number"},"scale_y":{"type":"number"},
    "skew_x":{"type":"number"},"skew_y":{"type":"number"},
    "translate_x":{"type":"number"},"translate_y":{"type":"number"}
},"required":["scale_x","scale_y","translate_x","translate_y"],"additionalProperties":false,
    "description":"Finite nonsingular affine transform of either orientation; determinant and transformed bounds are validated by the shared controller."});
    let segments = [
        object_schema(json!({"kind":{"const":"line"},"to":point})),
        object_schema(json!({"kind":{"const":"quadratic"},"control":point,"to":point})),
        object_schema(
            json!({"kind":{"const":"cubic"},"control1":point,"control2":point,"to":point}),
        ),
        object_schema(
            json!({"kind":{"const":"arc"},"center":point,"axis_u":point,"axis_v":point,"start_angle":{"type":"number"},"sweep_angle":{"type":"number"},"to":point}),
        ),
    ];
    let shapes = [
        shape(
            "rectangle",
            json!({"x":number(0.0,300.0,false),"y":number(0.0,300.0,false),"width":number(0.0,300.0,true),"height":number(0.0,300.0,true),"transform":transform,
            "reflection":{"type":"object","properties":{"x":{"type":"boolean"},"y":{"type":"boolean"}},"required":["x","y"],"additionalProperties":false},"corners":s.corners.clone()}),
            &["transform", "reflection", "corners"],
        ),
        shape(
            "path",
            json!({"points":{"type":"array","items":point,"minItems":2,"maxItems":1024},"transform":transform}),
            &["transform"],
        ),
        shape(
            "curve_path",
            json!({"geometry":{"type":"object","properties":{"start":point,"segments":{"type":"array","minItems":1,"maxItems":1024,"items":{"oneOf":segments}}},"required":["start","segments"],"additionalProperties":false},"transform":transform,"closed":{"type":"boolean"}}),
            &["closed"],
        ),
        shape(
            "text",
            json!({"spec":s.text_spec.clone(),"transform":transform}),
            &[],
        ),
        shape(
            "ellipse",
            json!({"radius_x":{"type":"number","exclusiveMinimum":0},"radius_y":{"type":"number","exclusiveMinimum":0},"transform":transform}),
            &[],
        ),
        shape(
            "line",
            json!({"start":point,"end_point":point,"transform":transform}),
            &["transform"],
        ),
        shape(
            "regular_polygon",
            json!({"nominal_width":number(0.0,300.0,true),"nominal_height":number(0.0,300.0,true),"count":{"type":"integer","minimum":3,"maximum":60},"transform":transform}),
            &[],
        ),
        shape(
            "star",
            json!({"nominal_width":number(0.0,300.0,true),"nominal_height":number(0.0,300.0,true),"count":{"type":"integer","minimum":5,"maximum":60},"inner_scale":{"type":"number","minimum":0.001,"maximum":1.0},"transform":transform}),
            &[],
        ),
    ];
    let int32 = json!({"type":"integer","minimum":-2147483648i64,"maximum":2147483647});
    let ids = json!({"type":"array","maxItems":crate::model::MAX_SHAPES,"uniqueItems":true,"items":{"type":"integer","minimum":1}});
    json!({"type":"object","properties":{
        "version":{"const":crate::model::DOCUMENT_VERSION},
        "name":{"type":"string","minLength":1,"maxLength":128,"description":"Optional trimmed project name; control characters and UTF-8 byte limits are checked by the controller."},
        "width_mm":number(0.001,300.0,false),
        "height_mm":number(0.001,300.0,false),
        "shapes":{"type":"array","maxItems":500,"items":{"oneOf":shapes}},
        "processing_settings":{"type":"array","maxItems":500,"items":vector_assignment_schema(s)},
        "material_contexts":{"type":"array","maxItems":1,"items":material_context_schema(s)},
        "groups":{"type":"array","maxItems":250,"items":{"type":"object","properties":{"id":{"type":"integer","minimum":1},"members":{"type":"array","minItems":1,"maxItems":750,"uniqueItems":true,"items":s.target.clone()}},"required":["id","members"],"additionalProperties":false},"description":"Nested group forest; maximum depth 32, unique parents and no cycles. Total memberships at most 750; validated by the controller."},
        "object_names":{"type":"array","maxItems":750,"items":{"type":"object","properties":{"target":s.target.clone(),"name":{"type":"string","minLength":1,"maxLength":128}},"required":["target","name"],"additionalProperties":false}},
        "hidden_shape_ids":ids.clone(),
        "locked_shape_ids":ids.clone(),
        "clip_masks":{"type":"array","maxItems":crate::model::MAX_SHAPES,"items":{"type":"object","properties":{"mask":{"type":"integer","minimum":1},"members":{"type":"array","minItems":1,"maxItems":crate::model::MAX_SHAPES,"uniqueItems":true,"items":{"type":"integer","minimum":1}}},"required":["mask","members"],"additionalProperties":false},"description":"Clipping masks: a closed vector shape that clips images and closed shapes. A shape is in at most one; validated by the controller."},
        "processing_ordering":{"enum":["document_order","stable_layer_priority","auto_contained_nearby"]},
        "planning_assignments":{"type":"array","maxItems":crate::model::MAX_SHAPES,"items":{"type":"object","properties":{"shape_id":{"type":"integer","minimum":1},"layer_id":int32,"priority_id":int32},"required":["shape_id","layer_id","priority_id"],"additionalProperties":false}},
        "layers":{"type":"array","maxItems":16,"items":{"type":"object","properties":{"layer":{"type":"integer","minimum":1,"maximum":16},"output":{"type":"boolean"},"settings":vector_assignment_schema(s)},"required":["layer","settings"],"additionalProperties":false},"description":"The cut list: layers in the order the job runs them; each colour once."},
        "output_scopes":{"type":"array","maxItems":1,"items":{"type":"object","properties":{"scope":s.output_scope.clone(),"disabled_shape_ids":ids},"required":["scope","disabled_shape_ids"],"additionalProperties":false}}
    },"required":["version","width_mm","height_mm","shapes","processing_settings","material_contexts","groups","processing_ordering","planning_assignments","output_scopes"],"additionalProperties":false})
}
fn object_schema(properties: Value) -> Value {
    let required: Vec<_> = properties.as_object().unwrap().keys().cloned().collect();
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}
fn profile_origin_schema(s: &Schemas) -> Value {
    let hash = json!({"type":"string","pattern":"^[0-9a-f]{64}$"});
    json!({"oneOf":[object_schema(json!({"kind":{"enum":["software_default","custom"]}})),object_schema(json!({"kind":{"const":"official_recipe"},"provenance":object_schema(json!({"recipe_key":s.recipe_key.clone(),"variant_id":{"type":"integer","minimum":0},"catalogue_snapshot_sha256":hash,"source_manifest_sha256":hash,"source_detail_sha256":hash,"recipe_sha256":hash,"excluded_by_device_projection":{"type":"array","maxItems":32,"items":{"type":"string","minLength":1,"maxLength":128}}}))}))]})
}
fn vector_assignment_schema(s: &Schemas) -> Value {
    let scalar = object_schema(
        json!({"power_percent":number(0.,100.,false),"speed_mm_s":{"type":"number","exclusiveMinimum":0},"passes":{"type":"integer","minimum":1,"maximum":10}}),
    );
    let profile = object_schema(json!({"settings":scalar,"origin":profile_origin_schema(s)}));
    let mut schema = object_schema(
        json!({"shape_id":{"type":"integer","minimum":0},"active_operation":{"enum":["score","fill","cut"]},"score":profile,"cut":profile,"fill":object_schema(json!({"settings":s.fill.clone(),"origin":profile_origin_schema(s)}))}),
    );
    // Optional: layer 1 and following it are the defaults.
    schema["properties"]["layer"] = json!({"type":"integer","minimum":1,"maximum":16});
    schema["properties"]["follow_layer"] = json!({"type":"boolean"});
    schema
}
fn material_context_schema(s: &Schemas) -> Value {
    let hash = json!({"type":"string","pattern":"^[0-9a-f]{64}$"});
    let recommendation = json!({"type":["number","null"],"minimum":0,"maximum":10000});
    object_schema(
        json!({"scope":s.output_scope.clone(),"software_target":{"const":"m1_ultra20_w_planar"},"material":{"oneOf":[{"type":"null"},object_schema(json!({"id":{"type":"integer","minimum":1},"name":{"type":"string","minLength":1,"maxLength":256},"category":{"type":"string","maxLength":80},"catalogue_snapshot_sha256":hash,"source_manifest_sha256":hash,"source_detail_sha256":hash}))]},"effective_thickness_mm":number(0.,10000.,false),"recommendations":object_schema(json!({"fan_gear":{"type":["integer","null"],"minimum":0,"maximum":4},"purifier_gear":{"type":["integer","null"],"minimum":0,"maximum":4},"purifier_v3":recommendation,"backpack":recommendation,"ap2_mini":recommendation})),"precaution_codes":{"oneOf":[{"type":"null"},{"type":"array","maxItems":32,"items":{"enum":["FLAMMABLE","PEEL_FILM_BEFORE","TURN_ON_AIR_PUMP","ODOR_PROTECTION","SURFACE_PRETREATMENT","CLOSE_TO_EXHAUST","Anti-Static Cleaning","THICK_METAL_RISK","MATERIAL_MIRROR","CLEAN_AFTER","HIGH_REFLECT","HIGH_TRANSMIT","OXIDATION","HOT_SURFACE_WARN"]}}]},"defaults":{"oneOf":[{"type":"null"},vector_assignment_schema(s)]}}),
    )
}
