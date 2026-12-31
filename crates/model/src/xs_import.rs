//! Open xTool Studio `.xs` projects: each canvas becomes a sheet and each display object
//! the nearest Lasercraft shape, with its Score, Engrave or Cut power, speed and passes.
//! Anything else is skipped and named in the returned notes. The format is described in
//! `lasercraft-research:notes/docs/research/studio-ui/project-format-2026-12.md`.
use crate::{
    compound::CompoundOutline,
    corners::RectangleCorners,
    curves::CurveTransform,
    design::{Design, DesignError, DesignSheet, MAX_SHEETS},
    layers::layers_for_colours,
    material_context::{ProfileOrigin, VectorAssignment, VectorOperation},
    model::{
        Document, GroupMember, MAX_SHAPES, Point, Shape, ShapeGroup, TabPlacement,
        normalize_project_name,
    },
    output::{OutputScope, OutputScopeState},
    project::MAX_PROJECT_BYTES,
    raster::{self, BitmapMode, EngraveSettings, RasterAssetRef},
    svg_import::ImportWarnings,
    text::{FontRef, FontRegistry, SavedOutline, TextSpec},
};
use kurbo::{Affine, BezPath};
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};

/// An opened Studio project and plain-language notes on what was skipped.
pub struct XsImport {
    pub design: Design,
    pub notes: Vec<String>,
}

/// Settings keys that map onto Lasercraft's, or that only name the laser and head.
const MAPPED: [&str; 37] = [
    "power",
    "speed",
    "repeat",
    "density",
    "bitmapMode",
    "laser",
    "processHead",
    "enableKerf",
    "kerfDistance",
    "enableOverCut",
    "overCutDistance",
    "enableBreakPoint",
    "breakPointGenMode",
    "breakPointMode",
    "breakPointCount",
    "breakPointDistance",
    "breakPointSize",
    "breakPointPower",
    "cuttingDrop",
    "sinkingMethod",
    "cuttingDropValue",
    "firstCuttingDropValue",
    "descentIntervalDescent",
    "descentPerStep",
    "defocus",
    "defocus_distance",
    "bitmapScanMode",
    "scanAngle",
    "angleType",
    "crossAngle",
    "ramp",
    "ramp_length",
    "ramp_min_power",
    "ramp_outer_edge",
    "fill_type",
    "offset_fill_direction",
    "processingType",
];

pub fn import_xs(bytes: &[u8], fonts: &FontRegistry) -> Result<XsImport, DesignError> {
    if bytes.len() > MAX_PROJECT_BYTES {
        return Err(DesignError::ResourceLimit);
    }
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| DesignError::Invalid)?;
    let mut files = HashMap::new();
    let mut total = 0u64;
    for i in 0..zip.len() {
        let entry = zip.by_index(i).map_err(|_| DesignError::Invalid)?;
        let name = entry.name().map_err(|_| DesignError::Invalid)?.into_owned();
        let mut bytes = Vec::new();
        entry
            .take(MAX_PROJECT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| DesignError::Invalid)?;
        total += bytes.len() as u64;
        if total > MAX_PROJECT_BYTES as u64 {
            return Err(DesignError::ResourceLimit);
        }
        files.insert(name, bytes);
    }
    // `None` when the file is missing or damaged, told apart from present
    // but empty values.
    let json = |name: &str| -> Option<Value> {
        files.get(name).and_then(|b| serde_json::from_slice(b).ok())
    };
    let project = json("project.json").unwrap_or_default();
    let canvases = project["modules"]["canvases"]
        .as_array()
        .filter(|c| !c.is_empty())
        .ok_or(DesignError::Invalid)?
        .clone();
    let profiles = json("profiles.json").unwrap_or_default()["profiles"].clone();
    let device = project["activeDeviceId"]
        .as_str()
        .or_else(|| project["modules"]["devices"][0].as_str())
        .and_then(|id| json(&format!("devices/device-{id}.json")));
    let resources = Resources {
        files: &files,
        vectors: shared_paths(&files),
        fonts,
    };
    let mut notes = ImportWarnings::default();
    let mut read = Vec::new();
    for canvas_id in canvases.iter().filter_map(Value::as_str) {
        if read.len() == MAX_SHEETS {
            notes.note("Canvases past the sheet limit were skipped");
            break;
        }
        let canvas = json(&format!("canvases/{canvas_id}.json"));
        let mut complete = canvas.is_some();
        let canvas = canvas.unwrap_or_default();
        let mut displays = Vec::new();
        let chunks = canvas["chunkLayout"]["chunkIndexes"]
            .as_array()
            .cloned()
            .unwrap_or_else(|| vec![0.into()]);
        for chunk in chunks.iter().filter_map(Value::as_u64) {
            match json(&format!("canvases/{canvas_id}/displays-{chunk}.json"))
                .and_then(|chunk| chunk["displays"].as_array().cloned())
            {
                Some(chunk) => displays.extend(chunk),
                None => complete = false,
            }
        }
        displays.sort_by(|a, b| num(a, "zOrder").total_cmp(&num(b, "zOrder")));
        read.push((canvas_id, canvas, complete, displays));
    }
    // A colour is the same layer on every sheet.
    let colours: Vec<u32> = read
        .iter()
        .flat_map(|(_, _, _, displays)| displays)
        .filter(|display| display["type"] != "BITMAP")
        .filter_map(|display| layer_colour(display["layerTag"].as_str()?))
        .collect();
    let (layers, overflow) = layers_for_colours(&colours, &HashSet::new());
    if overflow {
        notes.note(
            "The Studio project has more colours than there are layers, so some share a layer",
        );
    }
    let mut sheets = Vec::new();
    let mut active_sheet_id = 1;
    for (canvas_id, canvas, complete, displays) in read {
        // Without the device record the canvas's Output and settings are
        // unknown: import its objects with Output off rather than guess.
        let mode = device
            .as_ref()
            .map(|device| &device["processing"][canvas_id]["modes"]["LASER_PLANE"])
            .filter(|mode| mode.is_object());
        let mut document =
            canvas_document(&displays, mode, &profiles, &layers, &resources, &mut notes)?;
        // Studio lists the highest order first and, when it processes by layer,
        // runs the list from the top. Otherwise it cuts after everything else.
        let by_layer = mode.is_some_and(processes_by_layer);
        let cutting: HashSet<u8> = document
            .processing_settings
            .iter()
            .filter(|binding| !by_layer && binding.active_operation == VectorOperation::Cut)
            .map(|binding| binding.layer)
            .collect();
        document.layers.sort_by_key(|entry| {
            let order = canvas["layerData"]
                .as_object()
                .into_iter()
                .flatten()
                .filter(|(tag, _)| {
                    layer_colour(tag).and_then(|colour| layers.get(&colour)) == Some(&entry.layer)
                })
                .filter_map(|(_, data)| data["order"].as_u64())
                .max();
            (cutting.contains(&entry.layer), std::cmp::Reverse(order))
        });
        let id = sheets.len() as u64 + 1;
        if project["activeCanvasId"].as_str() == Some(canvas_id) {
            active_sheet_id = id;
        }
        let title = canvas["title"]
            .as_str()
            .unwrap_or("")
            .replace("{panel}", "Canvas");
        let name = crate::design::normalize_sheet_name(&title)
            .ok()
            .filter(|name| {
                !sheets
                    .iter()
                    .any(|s: &DesignSheet| s.name.eq_ignore_ascii_case(name))
            })
            .unwrap_or_else(|| format!("Sheet {id}"));
        if !complete {
            notes.note(format!(
                "Part of sheet \"{name}\" is missing or damaged in the Studio file, so some of its objects are missing"
            ));
        }
        sheets.push(DesignSheet {
            id,
            name,
            processing_defaults: VectorAssignment::defaults(0),
            document,
        });
    }
    if sheets.is_empty() {
        return Err(DesignError::Invalid);
    }
    Ok(XsImport {
        design: Design {
            format: crate::design::DESIGN_FORMAT.to_owned(),
            version: crate::design::DESIGN_VERSION,
            name: project["projectName"]
                .as_str()
                .and_then(|name| normalize_project_name(name).ok()),
            active_sheet_id,
            sheets,
        },
        notes: notes.messages(),
    })
}

fn num(value: &Value, key: &str) -> f64 {
    value[key].as_f64().unwrap_or(0.0)
}

fn affine(value: &Value) -> Affine {
    match value["transform"]
        .as_array()
        .map(|t| t.iter().map(Value::as_f64).collect::<Option<Vec<_>>>())
    {
        Some(Some(t)) if t.len() == 6 => Affine::new([t[0], t[1], t[2], t[3], t[4], t[5]]),
        _ => Affine::IDENTITY,
    }
}

/// Whether Studio runs the canvas layer by layer. Older files say so in
/// `processPath`.
fn processes_by_layer(mode: &Value) -> bool {
    let data = &mode["data"];
    match data["pathPlanning"].as_str() {
        Some("custom") => data["isProcessByLayer"] == true,
        Some("auto") => false,
        _ => data["processPath"] == "layer",
    }
}

/// The colour in a Studio layer tag, such as `#fe0002`.
fn layer_colour(tag: &str) -> Option<u32> {
    let hex = tag.strip_prefix('#').filter(|hex| hex.len() == 6)?;
    u32::from_str_radix(hex, 16).ok()
}

/// Path data that newer Studio files keep outside the displays, by its SHA-256.
type SharedPaths = HashMap<String, String>;

/// What displays refer to outside themselves.
struct Resources<'a> {
    files: &'a HashMap<String, Vec<u8>>,
    vectors: SharedPaths,
    fonts: &'a FontRegistry,
}

fn shared_paths(files: &HashMap<String, Vec<u8>>) -> SharedPaths {
    let mut paths = SharedPaths::new();
    for (name, bytes) in files {
        if !name.starts_with("vectors/svg/data-") {
            continue;
        }
        let Ok(mut chunk) = serde_json::from_slice::<Value>(bytes) else {
            continue;
        };
        let Some(entries) = chunk["entries"].as_object_mut() else {
            continue;
        };
        for (hash, path) in std::mem::take(entries) {
            // Damaged data is left out, so its object is reported as unreadable.
            if let Value::String(path) = path
                && raster::sha256(path.as_bytes()) == hash
            {
                paths.insert(hash, path);
            }
        }
    }
    paths
}

/// A PATH display's outline in canvas millimetres. Its path data is in the
/// display, or shared and named by hash.
fn world_path(display: &Value, vectors: &SharedPaths) -> Option<BezPath> {
    let data = display["dPath"].as_str().or_else(|| {
        let shared = &display["vectorRef"];
        (shared["originalField"] == "dPath")
            .then(|| vectors.get(shared["vectorHash"].as_str()?))?
            .map(String::as_str)
    })?;
    let mut path = BezPath::from_svg(data).ok()?;
    path.apply_affine(affine(display));
    Some(path)
}

fn outline(path: &BezPath, even_odd: bool) -> Option<CompoundOutline> {
    let outline = if even_odd {
        crate::path_edit::make_compound(std::slice::from_ref(path)).ok()?
    } else {
        CompoundOutline {
            contours: crate::path_ops::path_contours(path).ok()?,
        }
    };
    outline.validate().ok()?;
    Some(outline)
}

const UNKNOWN_SETTINGS: &str = "Objects whose Studio settings are missing or damaged were imported with Output off and default settings: check them before turning Output on";

fn canvas_document(
    displays: &[Value],
    mode: Option<&Value>,
    profiles: &Value,
    layers: &HashMap<u32, u8>,
    resources: &Resources,
    notes: &mut ImportWarnings,
) -> Result<Document, DesignError> {
    let mut document = Document::default();
    let mut groups: HashMap<&str, ShapeGroup> = HashMap::new();
    let ignored: Vec<&str> = mode
        .and_then(|mode| mode["ignoredDisplayIds"].as_array())
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let mut disabled = Vec::new();
    for display in displays {
        if document.shapes.len() == MAX_SHAPES {
            notes.note("Objects past the 100,000 object limit were skipped");
            break;
        }
        let id = document.shapes.len() as u64 + 1;
        let (settings, known) = match mode.map(|mode| settings(display, mode, profiles, notes)) {
            Some(Ok(settings)) => (settings, true),
            Some(Err(())) | None => (None, false),
        };
        let mut shape = match shape(display, id, resources, notes) {
            Ok(shape) => shape,
            Err(note) => {
                notes.note(note);
                continue;
            }
        };
        if let (Shape::Bitmap { engrave, .. }, Some((kind, values))) = (&mut shape, &settings)
            && kind == "BITMAP_ENGRAVING"
        {
            bitmap_settings(engrave, values, notes);
        }
        let mut trial = Document::default();
        trial.shapes.push(shape.clone());
        trial.initialize_vector_bindings();
        if let Some(binding) = trial.processing_settings.first_mut()
            && let Some((kind, values)) = &settings
        {
            vector_settings(binding, kind, values, notes);
        }
        if let Some(binding) = trial.processing_settings.first_mut()
            && let Some(colour) = display["layerTag"].as_str().and_then(layer_colour)
            && let Some(layer) = layers.get(&colour)
        {
            binding.layer = *layer;
        }
        if trial.validate().is_err() {
            notes.note(
                "Objects outside the work area or with geometry Lasercraft can't draw were skipped",
            );
            continue;
        }
        document.shapes.push(shape);
        document
            .processing_settings
            .extend(trial.processing_settings);
        if display["visible"] == Value::Bool(false) {
            document.hidden_shape_ids.push(id);
        }
        if !known {
            notes.note_once(UNKNOWN_SETTINGS);
            disabled.push(id);
        } else if display["id"].as_str().is_some_and(|d| ignored.contains(&d)) {
            disabled.push(id);
        }
        // Studio lists every group an object is in, innermost first.
        let mut member = GroupMember::Shape { id };
        for tag in display["groupTags"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let existed = groups.contains_key(tag);
            let next = groups.len() as u64 + 1;
            let group = groups.entry(tag).or_insert(ShapeGroup {
                id: next,
                members: vec![],
            });
            group.members.push(member);
            if existed {
                break;
            }
            member = GroupMember::Group { id: group.id };
        }
    }
    let mut groups: Vec<_> = groups.into_values().collect();
    groups.sort_by_key(|g| g.id);
    document.groups = groups;
    if !disabled.is_empty() {
        disabled.sort_unstable();
        document.output_scopes.push(OutputScopeState {
            scope: OutputScope::PRIMARY,
            disabled_shape_ids: disabled,
        });
    }
    if !layers.is_empty() {
        document.list_layers();
    }
    document
        .validate()
        .map_err(|e| DesignError::Project(crate::project::ProjectError::Document(e)))?;
    Ok(document)
}

fn shape(
    d: &Value,
    id: u64,
    resources: &Resources,
    notes: &mut ImportWarnings,
) -> Result<Shape, String> {
    let kind = d["type"].as_str().unwrap_or("");
    let name = d["name"].as_str().or(d["id"].as_str()).unwrap_or("unnamed");
    let skip = |reason: &str| format!("Studio {kind} object \"{name}\" was skipped: {reason}");
    let geometry = || skip("its geometry can't be read");
    let transform = CurveTransform::from_affine(affine(d)).map_err(|_| geometry());
    let count = || {
        (d["count"].as_u64())
            .and_then(|count| u8::try_from(count).ok())
            .ok_or_else(geometry)
    };
    Ok(match kind {
        "RECT" => Shape::Rectangle {
            id,
            reflection: Default::default(),
            corners: RectangleCorners {
                radius: num(d, "radius"),
                style: Default::default(),
            },
            x: 0.0,
            y: 0.0,
            width: num(d, "width"),
            height: num(d, "height"),
            transform: transform?,
        },
        // A circle in the box from the origin: `width` is its diameter times the transform's
        // x scale. Its centre comes from `transform`, because Studio's `x` and `y` are where
        // the box's origin lands, not the drawn bounds, once the circle is flipped.
        "CIRCLE" => {
            let t = affine(d);
            let radius = num(d, "width") / 2.0 / t.as_coeffs()[0].hypot(t.as_coeffs()[1]);
            Shape::Ellipse {
                id,
                radius_x: radius,
                radius_y: radius,
                transform: CurveTransform::from_affine(
                    t.with_translation((t * kurbo::Point::new(radius, radius)).to_vec2()),
                )
                .map_err(|_| geometry())?,
            }
        }
        "LINE" => Shape::Line {
            id,
            start: Point { x: 0.0, y: 0.0 },
            end_point: Point {
                x: num(&d["endPoint"], "x"),
                y: num(&d["endPoint"], "y"),
            },
            transform: transform?,
        },
        "REGULAR_POLYGON" => Shape::RegularPolygon {
            id,
            nominal_width: num(d, "oWidth"),
            nominal_height: num(d, "oHeight"),
            count: count()?,
            transform: transform?,
        },
        "STAR" => Shape::Star {
            id,
            nominal_width: num(d, "oWidth"),
            nominal_height: num(d, "oHeight"),
            count: count()?,
            inner_scale: num(d, "starInnerScale"),
            transform: transform?,
        },
        "PATH" => Shape::Outline {
            id,
            outline: world_path(d, &resources.vectors)
                .and_then(|path| outline(&path, d["fillRule"] == "evenodd"))
                .ok_or_else(geometry)?,
            transform: CurveTransform::default(),
        },
        "TEXT" => text(d, id, resources).ok_or_else(|| skip("its text outlines can't be read"))?,
        "BITMAP" => {
            let path = d["resourcePath"].as_str().unwrap_or("");
            let bytes = (resources.files.get(path))
                .ok_or_else(|| skip(&format!("its image \"{path}\" is missing")))?;
            let unreadable = || skip("its image can't be read");
            let png = raster::canonical_import_png(bytes).map_err(|_| unreadable())?;
            let asset = RasterAssetRef::new(raster::decode_png(&png).map_err(|_| unreadable())?);
            if [
                "brightness",
                "contrast",
                "sharpness",
                "saturation",
                "temperature",
                "tone",
            ]
            .iter()
            .any(|k| num(d, k) != 0.0)
                || d["filterList"].as_array().is_some_and(|f| !f.is_empty())
            {
                notes.note_once("Studio image adjustments and filters were not imported");
            }
            Shape::Bitmap {
                id,
                asset,
                transform: transform?,
                engrave: EngraveSettings {
                    adjust: raster::ImageAdjustments {
                        invert: d["colorInverted"] == Value::Bool(true),
                        ..Default::default()
                    },
                    ..Default::default()
                },
            }
        }
        _ => {
            return Err(format!(
                "Studio {kind} objects aren't supported and were skipped"
            ));
        }
    })
}

/// Editable text drawn exactly as Studio laid it out: its `charJSONs` outlines become the
/// saved outline, so the text needs its font only to be edited.
fn text(d: &Value, id: u64, resources: &Resources) -> Option<Shape> {
    let style = &d["style"];
    let mut spec = TextSpec::new(
        d["text"].as_str()?,
        FontRef {
            family: style["fontFamily"].as_str()?.to_owned(),
            style: style["fontSubfamily"]
                .as_str()
                .unwrap_or("Regular")
                .to_owned(),
            postscript_name: String::new(),
            sha256: String::new(),
            face_index: 0,
        },
        num(style, "fontSize"),
    );
    spec.letter_spacing = num(style, "letterSpacing");
    spec.leading = num(style, "leading");
    spec.align = serde_json::from_value(style["align"].clone()).unwrap_or_default();
    spec.uppercase = style["isUppercase"] == Value::Bool(true);
    spec.weld = style["isWeld"] == Value::Bool(true);
    let transform = CurveTransform::from_affine(affine(d)).ok()?;
    let mut glyphs = BezPath::new();
    for glyph in d["charJSONs"].as_array()? {
        glyphs.extend(world_path(glyph, &resources.vectors)?);
    }
    glyphs.apply_affine(affine(d).inverse());
    let outline = outline(&glyphs, false)?;
    let ink = outline.analytic_bounds(CurveTransform::default()).ok()?;
    let saved = SavedOutline {
        advance_width_mm: ink.x + ink.width,
        ascent_mm: -ink.y,
        descent_mm: -(ink.y + ink.height),
        last_baseline_mm: 0.0,
        outline,
    };
    let (layout, _) = resources.fonts.resolve(&spec, Some(&saved)).ok()?;
    Some(Shape::Text {
        id,
        spec,
        transform,
        layout,
    })
}

/// The display's processing type and its settings: the binding's base profile with each
/// patch's overrides applied in order. Override keys Lasercraft has no setting for are noted.
/// A Studio processing kind and its setting values.
type Settings = (String, Map<String, Value>);

/// A display's processing kind and settings: `Ok(None)` when Studio binds no
/// settings to it, `Err` when a profile or patch it names is missing.
fn settings(
    display: &Value,
    mode: &Value,
    profiles: &Value,
    notes: &mut ImportWarnings,
) -> Result<Option<Settings>, ()> {
    let Some(id) = display["id"].as_str() else {
        return Ok(None);
    };
    let find = |map: &Value, id: &str| -> Option<Value> {
        map.get(id)
            .or_else(|| map.as_object()?.values().find(|v| v["id"] == id))
            .cloned()
    };
    let Some(binding) = mode["bindings"].as_array().and_then(|bindings| {
        bindings.iter().rev().find(|b| {
            b["displayIds"]
                .as_array()
                .is_some_and(|ids| ids.iter().any(|i| i == id))
        })
    }) else {
        return Ok(None);
    };
    let profile = binding["baseProfileId"]
        .as_str()
        .and_then(|profile| find(profiles, profile))
        .ok_or(())?;
    let mut values = profile["values"].as_object().cloned().unwrap_or_default();
    for patch in binding["patchIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        let patch = find(&mode["patches"], patch).ok_or(())?;
        for (key, value) in patch["overrides"].as_object().into_iter().flatten() {
            if !MAPPED.contains(&key.as_str()) {
                notes.note(format!("Studio setting {key} was not imported"));
            }
            values.insert(key.clone(), value.clone());
        }
    }
    let kind = profile["processingType"].as_str().ok_or(())?;
    Ok(Some((kind.to_owned(), values)))
}

fn vector_settings(
    binding: &mut VectorAssignment,
    kind: &str,
    values: &Map<String, Value>,
    notes: &mut ImportWarnings,
) {
    let get = |key: &str| values.get(key).and_then(Value::as_f64);
    let on = |key: &str| values.get(key).and_then(Value::as_bool) == Some(true);
    let text = |key: &str| values.get(key).and_then(Value::as_str);
    let passes = get("repeat").and_then(|r| u8::try_from(r as u64).ok());
    let before = binding.clone();
    match kind {
        "VECTOR_ENGRAVING" | "VECTOR_CUTTING" => {
            let cut = kind == "VECTOR_CUTTING";
            let (operation, profile) = if cut {
                (VectorOperation::Cut, &mut binding.cut)
            } else {
                (VectorOperation::Score, &mut binding.score)
            };
            binding.active_operation = operation;
            let s = &mut profile.settings;
            s.power_percent = get("power").unwrap_or(s.power_percent);
            s.speed_mm_s = get("speed").unwrap_or(s.speed_mm_s);
            s.passes = passes.unwrap_or(s.passes);
            if cut {
                let o = &mut s.cut_options;
                o.kerf_enabled = on("enableKerf");
                o.kerf_distance_mm = get("kerfDistance").unwrap_or(o.kerf_distance_mm);
                o.overcut_enabled = on("enableOverCut");
                o.overcut_mm = get("overCutDistance").unwrap_or(o.overcut_mm);
                o.tabs_enabled = on("enableBreakPoint");
                if o.tabs_enabled && text("breakPointGenMode").is_some_and(|m| m != "auto") {
                    notes.note("Studio's hand-placed tabs were imported as evenly spaced tabs");
                }
                o.tab_placement = if text("breakPointMode") == Some("distance") {
                    TabPlacement::Spacing
                } else {
                    TabPlacement::Count
                };
                o.tab_count = get("breakPointCount").map_or(o.tab_count, |c| c as u8);
                o.tab_spacing_mm = get("breakPointDistance").unwrap_or(o.tab_spacing_mm);
                o.tab_size_mm = get("breakPointSize").unwrap_or(o.tab_size_mm);
                o.tab_power_percent = get("breakPointPower").unwrap_or(o.tab_power_percent);
                if on("cuttingDrop") {
                    if text("sinkingMethod") == Some("step") {
                        o.focus_offset_mm = get("firstCuttingDropValue").unwrap_or(0.0);
                        o.focus_step_mm = get("descentPerStep").unwrap_or(0.0);
                        o.focus_step_passes = get("descentIntervalDescent").map_or(1, |n| n as u8);
                    } else {
                        o.focus_offset_mm = get("cuttingDropValue").unwrap_or(0.0);
                    }
                }
            } else {
                if on("defocus") {
                    // Studio lowers the Score focus by the defocus distance.
                    s.cut_options.focus_offset_mm = -get("defocus_distance").unwrap_or(0.0);
                }
                let o = &mut s.cut_options;
                o.kerf_enabled = on("enableKerf");
                o.kerf_distance_mm = get("kerfDistance").unwrap_or(o.kerf_distance_mm);
            }
            profile.origin = ProfileOrigin::Custom;
        }
        "FILL_VECTOR_ENGRAVING" => {
            binding.active_operation = VectorOperation::Fill;
            let s = &mut binding.fill.settings;
            s.power_percent = get("power").unwrap_or(s.power_percent);
            s.speed_mm_s = get("speed").unwrap_or(s.speed_mm_s);
            s.passes = passes.unwrap_or(s.passes);
            s.density_lines_per_cm = get("density").map_or(s.density_lines_per_cm, |d| d as u16);
            s.scan_mode = parse(values, "bitmapScanMode").unwrap_or(s.scan_mode);
            s.scan_angle_degrees = get("scanAngle").unwrap_or(s.scan_angle_degrees);
            s.cross_angle = on("crossAngle");
            s.kerf_enabled = on("enableKerf");
            s.kerf_distance_mm = get("kerfDistance").unwrap_or(s.kerf_distance_mm);
            s.defocus_enabled = on("defocus");
            s.defocus_distance_mm = get("defocus_distance").unwrap_or(s.defocus_distance_mm);
            s.ramp_enabled = on("ramp");
            s.ramp_length_mm = get("ramp_length").unwrap_or(s.ramp_length_mm);
            s.ramp_min_power_percent = get("ramp_min_power").unwrap_or(s.ramp_min_power_percent);
            s.ramp_outer_edge = on("ramp_outer_edge");
            s.fill_type = parse(values, "fill_type").unwrap_or(s.fill_type);
            s.offset_fill_direction =
                parse(values, "offset_fill_direction").unwrap_or(s.offset_fill_direction);
            binding.fill.origin = ProfileOrigin::Custom;
        }
        _ => return,
    }
    if binding.validate().is_err() {
        notes.note("Studio settings outside Lasercraft's ranges were left at the defaults");
        *binding = before;
    }
}

/// A Studio string value Lasercraft names the same way, such as `zMode`.
fn parse<T: serde::de::DeserializeOwned>(values: &Map<String, Value>, key: &str) -> Option<T> {
    serde_json::from_value(values.get(key)?.clone()).ok()
}

fn bitmap_settings(
    engrave: &mut EngraveSettings,
    values: &Map<String, Value>,
    notes: &mut ImportWarnings,
) {
    let get = |key: &str| values.get(key).and_then(Value::as_f64);
    let mut next = *engrave;
    next.power_percent = get("power").unwrap_or(next.power_percent);
    next.speed_mm_s = get("speed").unwrap_or(next.speed_mm_s);
    next.passes = get("repeat").map_or(next.passes, |r| r as u8);
    next.density_lines_cm = get("density").map_or(next.density_lines_cm, |d| d as u16);
    if let Some(mode) = values.get("bitmapMode").and_then(Value::as_str) {
        match BitmapMode::ALL
            .into_iter()
            .find(|m| m.label().eq_ignore_ascii_case(mode))
        {
            Some(mode) => next.mode = mode,
            None => notes.note(format!("Studio bitmap mode {mode} was not imported")),
        }
    }
    if next.validate().is_ok() {
        *engrave = next;
    } else {
        notes.note("Studio settings outside Lasercraft's ranges were left at the defaults");
    }
}

/// A small Studio project in the documented layout: two canvases, every documented display
/// kind, a mirrored circle, a stretched and turned circle, a group inside a group, a hidden
/// object, Output off, an embedded bitmap and Score, Cut, Engrave and bitmap settings with
/// one patch.
#[cfg(any(test, feature = "test-support"))]
pub fn sample_xs() -> Vec<u8> {
    use serde_json::json;
    use std::io::Write;
    let mut png = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut png, 4, 4);
        encoder.set_color(png::ColorType::Grayscale);
        let mut writer = encoder.write_header().unwrap();
        writer
            .write_image_data(&[0, 80, 160, 240].repeat(4))
            .unwrap();
    }
    let bitmap = format!("resources/{}.png", raster::sha256(&png));
    let display = |id: &str, kind: &str, t: [f64; 6], extra: Value| {
        let mut d = json!({"id": id, "type": kind, "transform": t, "zOrder": 0, "visible": true,
            "groupTags": [], "x": t[4], "y": t[5]});
        d.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        d
    };
    let at = |x: f64, y: f64| [1., 0., 0., 1., x, y];
    let glyph =
        |d: &str| json!({"type": "PATH", "dPath": d, "transform": [0.5, 0., 0., 0.5, 60., 120.]});
    // Newer Studio versions keep path data in a shared file, named by its hash.
    let path = "M10 60 C20 50 30 70 40 60 L40 80 L10 80 Z M15 70 L20 70 L20 75 Z";
    let path_hash = raster::sha256(path.as_bytes());
    let vectors =
        json!({"bucketType": "svg", "chunkIndex": 0, "entries": {path_hash.as_str(): path}});
    let first = json!({"canvasId": "c1", "chunkIndex": 0, "displays": [
        display("rect", "RECT", at(10., 10.), json!({"width": 40, "height": 20, "radius": 3, "groupTags": ["g-2", "g-1"], "zOrder": 1})),
        // Mirrored: the drawn circle spans x 60 to 80, but Studio's `x` is 80.
        display("circle", "CIRCLE", [-0.01, 0., 0., 0.01, 80., 10.], json!({"width": 20, "height": 20, "groupTags": ["g-2", "g-1"], "zOrder": 2})),
        display("line", "LINE", at(10., 40.), json!({"endPoint": {"x": 30, "y": 0}, "visible": false, "groupTags": ["g-1"], "zOrder": 3})),
        display("polygon", "REGULAR_POLYGON", at(100., 10.), json!({"count": 6, "oWidth": 20, "oHeight": 20, "zOrder": 4})),
        display("star", "STAR", at(130., 10.), json!({"count": 5, "starInnerScale": 0.382, "oWidth": 20, "oHeight": 20, "zOrder": 5})),
        display("path", "PATH", at(0., 0.), json!({"zOrder": 6, "fillRule": "evenodd",
            "vectorRef": {"vectorHash": path_hash, "bucketType": "svg", "originalField": "dPath"}})),
        display("text", "TEXT", [0.5, 0., 0., 0.5, 60., 120.], json!({"zOrder": 7, "text": "Hi",
            "style": {"fontSize": 36, "fontFamily": "Lato", "fontSubfamily": "Regular", "align": "center",
                      "letterSpacing": 0, "leading": 0},
            "charJSONs": [glyph("M0 0 L10 0 L10 -18 L0 -18 Z"), glyph("M12 0 L16 0 L16 -18 L12 -18 Z")]})),
        display("bitmap", "BITMAP", [2.5, 0., 0., 2.5, 100., 100.], json!({"zOrder": 8, "resourcePath": bitmap,
            "originWidth": 4, "originHeight": 4})),
        display("qr", "QRCODE", at(0., 0.), json!({"zOrder": 9})),
    ]});
    let second = json!({"canvasId": "c2", "chunkIndex": 0, "displays": [
        display("plate", "RECT", at(20., 20.), json!({"width": 50, "height": 50})),
        // Stretched to 40 by 20, then turned 30°: Studio keeps the stretch in `transform`.
        display("oval", "CIRCLE", [0.02 * 0.75f64.sqrt(), 0.01, -0.005, 0.01 * 0.75f64.sqrt(), 100., 100.],
            json!({"width": 40, "height": 20, "zOrder": 1})),
    ]});
    let profile = |kind: &str, values: Value| json!({"id": format!("profile:{kind}"), "processingType": kind, "values": values});
    let profiles = json!({"profiles": {
        "profile:VECTOR_ENGRAVING": profile("VECTOR_ENGRAVING", json!({"power": 10, "speed": 100, "repeat": 1, "laser": "laser_20W"})),
        "profile:VECTOR_CUTTING": profile("VECTOR_CUTTING", json!({"power": 80, "speed": 10, "repeat": 2})),
        "profile:FILL_VECTOR_ENGRAVING": profile("FILL_VECTOR_ENGRAVING", json!({"power": 30, "speed": 200, "repeat": 1, "density": 100})),
        "profile:BITMAP_ENGRAVING": profile("BITMAP_ENGRAVING", json!({"power": 40, "speed": 300, "repeat": 1, "density": 50, "bitmapMode": "Jarvis"})),
    }});
    let bind = |kind: &str, ids: &[&str], patches: &[&str]| json!({"baseProfileId": format!("profile:{kind}"), "displayIds": ids, "patchIds": patches});
    let device = json!({"id": "ZH009-1", "processing": {
        "c1": {"modes": {"LASER_PLANE": {
            "ignoredDisplayIds": ["star"],
            "patches": {"patch:1": {"id": "patch:1", "overrides": {"power": 85, "enableBreakPoint": true}}},
            "bindings": [
                bind("VECTOR_CUTTING", &["rect", "deleted"], &["patch:1"]),
                bind("VECTOR_ENGRAVING", &["circle", "line", "polygon", "star"], &[]),
                bind("FILL_VECTOR_ENGRAVING", &["path", "text"], &[]),
                bind("BITMAP_ENGRAVING", &["bitmap"], &[]),
            ]}}},
        "c2": {"modes": {"LASER_PLANE": {"bindings": [bind("VECTOR_CUTTING", &["plate"], &[])]}}},
    }});
    let canvas = |id: &str, title: &str| json!({"id": id, "title": title, "chunkLayout": {"chunkIndexes": [0]}});
    let files = [
        ("project.json", json!({"projectName": "Coaster set", "activeCanvasId": "c2", "activeDeviceId": "ZH009-1",
            "modules": {"canvases": ["c1", "c2"], "devices": ["ZH009-1"]}}).to_string().into_bytes()),
        ("profiles.json", profiles.to_string().into_bytes()),
        ("canvases/c1.json", canvas("c1", "{panel}1").to_string().into_bytes()),
        ("canvases/c1/displays-0.json", first.to_string().into_bytes()),
        ("canvases/c2.json", canvas("c2", "{panel}2").to_string().into_bytes()),
        ("canvases/c2/displays-0.json", second.to_string().into_bytes()),
        ("devices/device-ZH009-1.json", device.to_string().into_bytes()),
        ("vectors/svg/data-0.json", vectors.to_string().into_bytes()),
        (bitmap.as_str(), png.clone()),
    ];
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in files {
        zip.start_file(name, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened() -> XsImport {
        import_xs(&sample_xs(), &FontRegistry::bundled()).unwrap()
    }

    #[test]
    fn canvases_become_named_sheets_of_a_named_project() {
        let import = opened();
        let design = &import.design;
        assert_eq!(design.name.as_deref(), Some("Coaster set"));
        let names: Vec<_> = design.sheets.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Canvas1", "Canvas2"]);
        assert_eq!(design.active_sheet_id, 2);
        design.validate().unwrap();
    }

    #[test]
    fn each_display_kind_maps_to_the_nearest_shape() {
        let document = &opened().design.sheets[0].document;
        let kinds: Vec<_> = document
            .shapes
            .iter()
            .map(|s| {
                serde_json::to_value(s).unwrap()["kind"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            kinds,
            [
                "rectangle",
                "ellipse",
                "line",
                "regular_polygon",
                "star",
                "outline",
                "text",
                "bitmap"
            ]
        );
        let Shape::Rectangle {
            corners,
            width,
            transform,
            ..
        } = &document.shapes[0]
        else {
            unreachable!()
        };
        assert_eq!(
            (corners.radius, *width, transform.translate_x),
            (3.0, 40.0, 10.0)
        );
        let (x, y, width, height) = document.shapes[1].bounds();
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(
            near(x, 60.) && near(y, 10.) && near(width, 20.) && near(height, 20.),
            "{:?}",
            document.shapes[1].bounds()
        );
        let Shape::Outline { outline, .. } = &document.shapes[5] else {
            unreachable!()
        };
        assert_eq!(outline.contours.len(), 2, "the inner square is a hole");
    }

    #[test]
    fn shared_path_data_that_does_not_match_its_hash_is_reported() {
        let damaged = edited(|file, bytes| {
            Some(if file.starts_with("vectors/") {
                let text = String::from_utf8(bytes).unwrap();
                text.replace("M10 60", "M11 60").into_bytes()
            } else {
                bytes
            })
        });
        let shapes = |import: &XsImport| import.design.sheets[0].document.shapes.len();
        assert_eq!(shapes(&damaged), shapes(&opened()) - 1);
        assert!(
            damaged
                .notes
                .iter()
                .any(|note| note.contains("geometry can't be read")),
            "{:?}",
            damaged.notes
        );
    }

    #[test]
    fn studio_layer_colours_become_layers_shared_by_all_sheets() {
        let recoloured = |planning: Value, colour: &dyn Fn(&str) -> &'static str| {
            let import = edited(|name, bytes| {
                if name.starts_with("devices/") {
                    let mut file: Value = serde_json::from_slice(&bytes).unwrap();
                    file["processing"]["c1"]["modes"]["LASER_PLANE"]["data"] = planning.clone();
                    return Some(serde_json::to_vec(&file).unwrap());
                }
                if !name.starts_with("canvases/c") {
                    return Some(bytes);
                }
                let mut file: Value = serde_json::from_slice(&bytes).unwrap();
                for display in file["displays"].as_array_mut().into_iter().flatten() {
                    let tag = colour(display["id"].as_str().unwrap());
                    display["layerTag"] = tag.into();
                }
                file["layerData"] = serde_json::json!({
                    "#fe0002": {"order": 3}, "#00c715": {"order": 1}, "#000000": {"order": 2}});
                Some(serde_json::to_vec(&file).unwrap())
            });
            import.design
        };
        let auto = || serde_json::json!({"pathPlanning": "auto", "isProcessByLayer": true});
        let colours = |id: &str| match id {
            "rect" | "plate" => "#fe0002",
            "path" | "text" => "#00c715",
            _ => "#000000",
        };
        let design = recoloured(auto(), &colours);
        let layer = |sheet: usize, id| {
            let document = &design.sheets[sheet].document;
            document.vector_assignment(id).unwrap().layer
        };
        // Red, green and black take the nearest of the 16 layer colours.
        assert_eq!(
            [layer(0, 1), layer(0, 6), layer(0, 7), layer(0, 2)],
            [2, 6, 6, 1]
        );
        assert_eq!(layer(1, 1), 2, "red is the same layer on the second sheet");
        let first = &design.sheets[0].document;
        let order = |design: &Design| -> Vec<u8> {
            let layers = &design.sheets[0].document.layers;
            layers.iter().map(|entry| entry.layer).collect()
        };
        assert_eq!(order(&design), [1, 6, 2], "the layer that cuts runs last");
        for planning in [
            serde_json::json!({"pathPlanning": "custom", "isProcessByLayer": true}),
            serde_json::json!({"processPath": "layer"}),
        ] {
            let by_layer = recoloured(planning, &colours);
            assert_eq!(order(&by_layer), [2, 1, 6], "Studio's list, from the top");
        }
        let cut = first.vector_assignment(1).unwrap();
        assert_eq!(cut.cut.settings.power_percent, 85., "settings are kept");
        // One colour stays on the default layer, as for other imports.
        let plain = recoloured(auto(), &|_| "#fe0002");
        let bindings = &plain.sheets[0].document.processing_settings;
        assert!(bindings.iter().all(|binding| binding.layer == 1));
    }

    #[test]
    fn a_stretched_and_turned_circle_keeps_its_size() {
        let document = &opened().design.sheets[1].document;
        // Semi-axes 20 and 10 turned 30° about the centre the transform gives the box's middle.
        let (x, y, width, height) = document.shapes[1].bounds();
        let (half_w, half_h) = (325f64.sqrt(), 175f64.sqrt());
        let (cx, cy) = (
            100. + 1000. * (0.02 * 0.75f64.sqrt() - 0.005),
            100. + 1000. * (0.01 + 0.01 * 0.75f64.sqrt()),
        );
        let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
        assert!(
            near(x, cx - half_w)
                && near(y, cy - half_h)
                && near(width, 2. * half_w)
                && near(height, 2. * half_h),
            "{:?}",
            document.shapes[1].bounds()
        );
    }

    #[test]
    fn text_keeps_its_style_and_draws_studios_outlines() {
        let document = &opened().design.sheets[0].document;
        let Shape::Text {
            spec,
            layout,
            transform,
            ..
        } = &document.shapes[6]
        else {
            unreachable!()
        };
        assert_eq!(
            (
                spec.text.as_str(),
                spec.font.family.as_str(),
                spec.font_size_pt
            ),
            ("Hi", "Lato", 36.0)
        );
        assert_eq!(spec.align, crate::text::TextAlign::Center);
        assert!(layout.is_saved_outline());
        let ink = layout.outline.analytic_bounds(*transform).unwrap();
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(
            near(ink.x, 60.) && near(ink.y, 111.) && near(ink.width, 8.) && near(ink.height, 9.),
            "{ink:?}"
        );
    }

    #[test]
    fn settings_groups_visibility_and_output_carry_over() {
        let import = opened();
        let document = &import.design.sheets[0].document;
        let binding = |id: u64| {
            document
                .processing_settings
                .iter()
                .find(|b| b.shape_id == id)
                .unwrap()
        };
        let cut = binding(1);
        assert_eq!(cut.active_operation, VectorOperation::Cut);
        assert_eq!(
            (
                cut.cut.settings.power_percent,
                cut.cut.settings.speed_mm_s,
                cut.cut.settings.passes
            ),
            (85.0, 10.0, 2)
        );
        assert_eq!(binding(2).score.settings.speed_mm_s, 100.0);
        let fill = binding(6);
        assert_eq!(
            (
                fill.active_operation,
                fill.fill.settings.density_lines_per_cm
            ),
            (VectorOperation::Fill, 100)
        );
        let Shape::Bitmap { engrave, .. } = &document.shapes[7] else {
            unreachable!()
        };
        assert_eq!(
            (
                engrave.power_percent,
                engrave.density_lines_cm,
                engrave.mode
            ),
            (40.0, 50, BitmapMode::Jarvis)
        );
        let members: Vec<_> = document.groups.iter().map(|g| &g.members[..]).collect();
        assert_eq!(
            members,
            [
                &[GroupMember::Shape { id: 1 }, GroupMember::Shape { id: 2 }][..],
                &[GroupMember::Group { id: 1 }, GroupMember::Shape { id: 3 }],
            ]
        );
        assert_eq!(document.hidden_shape_ids, [3]);
        assert!(!document.output_enabled(OutputScope::PRIMARY, 5));
        assert_eq!(
            import.notes,
            ["Studio QRCODE objects aren't supported and were skipped"]
        );
    }

    /// The sample with each file passed through `edit`; `None` leaves it out.
    fn edited(edit: impl Fn(&str, Vec<u8>) -> Option<Vec<u8>>) -> XsImport {
        use std::io::Write;
        let mut sample = zip::ZipArchive::new(Cursor::new(sample_xs())).unwrap();
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for i in 0..sample.len() {
            let mut entry = sample.by_index(i).unwrap();
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            let name = entry.name().unwrap().into_owned();
            let Some(bytes) = edit(&name, bytes) else {
                continue;
            };
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(&bytes).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        import_xs(&bytes, &FontRegistry::bundled()).unwrap()
    }

    fn without(name: &'static str) -> XsImport {
        edited(|file, bytes| (file != name).then_some(bytes))
    }

    fn output_on(import: &XsImport) -> Vec<Vec<bool>> {
        import
            .design
            .sheets
            .iter()
            .map(|sheet| {
                let document = &sheet.document;
                document
                    .shapes
                    .iter()
                    .map(|shape| document.output_enabled(OutputScope::PRIMARY, shape.id()))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn missing_device_settings_import_every_object_with_output_off() {
        for import in [
            without("devices/device-ZH009-1.json"),
            edited(|file, bytes| {
                Some(if file.starts_with("devices/") {
                    b"{damaged".to_vec()
                } else {
                    bytes
                })
            }),
        ] {
            assert!(output_on(&import).iter().flatten().all(|on| !on));
            assert!(
                import.notes.iter().any(|n| n == UNKNOWN_SETTINGS),
                "{:?}",
                import.notes
            );
        }
    }

    #[test]
    fn cut_options_and_score_defocus_carry_over() {
        let mut binding = VectorAssignment::defaults(0);
        let mut notes = ImportWarnings::default();
        let values = |json: Value| json.as_object().unwrap().clone();
        vector_settings(
            &mut binding,
            "VECTOR_CUTTING",
            &values(serde_json::json!({
                "enableKerf": true, "kerfDistance": 0.2,
                "enableOverCut": true, "overCutDistance": 1,
                "enableBreakPoint": true, "breakPointMode": "distance",
                "breakPointDistance": 15, "breakPointSize": 0.5, "breakPointPower": 0,
                "cuttingDrop": true, "sinkingMethod": "one", "cuttingDropValue": 1.5
            })),
            &mut notes,
        );
        let cut = binding.cut.settings.cut_options;
        assert!(cut.kerf_enabled && cut.overcut_enabled && cut.tabs_enabled);
        assert_eq!((cut.kerf_distance_mm, cut.overcut_mm), (0.2, 1.0));
        assert_eq!(cut.tab_placement, TabPlacement::Spacing);
        assert_eq!((cut.tab_spacing_mm, cut.tab_size_mm), (15.0, 0.5));
        assert_eq!(cut.focus_offset_mm, 1.5);
        // Studio's defocus lowers the Score focus; Score has a kerf offset too.
        vector_settings(
            &mut binding,
            "VECTOR_ENGRAVING",
            &values(serde_json::json!({
                "defocus": true, "defocus_distance": 2, "enableKerf": true, "kerfDistance": 0.3
            })),
            &mut notes,
        );
        let score = binding.score.settings.cut_options;
        assert_eq!(score.focus_offset_mm, -2.0);
        assert!(score.kerf_enabled && score.score_compatible());
        assert_eq!(score.kerf_distance_mm, 0.3);
        // Stepwise descent: the first drop, then a step every N passes.
        let mut binding = VectorAssignment::defaults(0);
        vector_settings(
            &mut binding,
            "VECTOR_CUTTING",
            &values(serde_json::json!({
                "cuttingDrop": true, "sinkingMethod": "step", "firstCuttingDropValue": 1,
                "descentIntervalDescent": 2, "descentPerStep": 0.5
            })),
            &mut notes,
        );
        let cut = binding.cut.settings.cut_options;
        assert_eq!(
            (0..5)
                .map(|pass| cut.pass_focus_mm(pass))
                .collect::<Vec<_>>(),
            [1.0, 1.0, 1.5, 1.5, 2.0]
        );
        assert!(notes.messages().is_empty(), "{:?}", notes.messages());
    }

    #[test]
    fn missing_profiles_or_patches_import_their_objects_with_output_off() {
        let full = output_on(&opened());
        let import = without("profiles.json");
        // Every object bound to a profile; the oval has no Studio settings.
        let output = output_on(&import);
        assert!(output[0].iter().all(|on| !on));
        assert_eq!(output[1], [false, true]);
        assert!(import.notes.iter().any(|n| n == UNKNOWN_SETTINGS));
        // The rectangle's patch raised its power: without it the
        // rectangle must not quietly cut at the base power.
        let import = edited(|file, bytes| {
            Some(if file.starts_with("devices/") {
                String::from_utf8(bytes)
                    .unwrap()
                    .replace(
                        "\"patch:1\":{\"id\":\"patch:1\"",
                        "\"gone\":{\"id\":\"gone\"",
                    )
                    .into_bytes()
            } else {
                bytes
            })
        });
        let output = output_on(&import);
        assert!(!output[0][0], "the rectangle's patch is missing");
        assert_eq!(output[0][1..], full[0][1..]);
        assert_eq!(output[1], full[1]);
        assert!(import.notes.iter().any(|n| n == UNKNOWN_SETTINGS));
        assert!(!opened().notes.iter().any(|n| n == UNKNOWN_SETTINGS));
    }

    #[test]
    fn a_missing_canvas_chunk_is_named_in_a_note() {
        let import = without("canvases/c2/displays-0.json");
        assert!(import.design.sheets[1].document.shapes.is_empty());
        assert!(
            import.notes.iter().any(|n| n
                == "Part of sheet \"Canvas2\" is missing or damaged in the Studio file, so some of its objects are missing"),
            "{:?}",
            import.notes
        );
        assert!(
            !opened()
                .notes
                .iter()
                .any(|n| n.starts_with("Part of sheet"))
        );
    }

    #[test]
    fn a_bitmap_whose_image_is_missing_is_skipped_with_a_note() {
        let import = edited(|file, bytes| (!file.starts_with("resources/")).then_some(bytes));
        let shapes = &import.design.sheets[0].document.shapes;
        assert_eq!(shapes.len(), 7);
        assert!(!shapes.iter().any(|s| matches!(s, Shape::Bitmap { .. })));
        assert!(
            import.notes.iter().any(|note| note.starts_with(
                "Studio BITMAP object \"bitmap\" was skipped: its image \"resources/"
            ) && note.ends_with(".png\" is missing")),
            "{:?}",
            import.notes
        );
    }

    #[test]
    fn a_file_that_is_not_a_studio_project_is_refused() {
        let fonts = FontRegistry::bundled();
        assert!(import_xs(b"not a zip", &fonts).is_err());
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file("project.json", zip::write::SimpleFileOptions::default())
            .unwrap();
        assert!(import_xs(&zip.finish().unwrap().into_inner(), &fonts).is_err());
    }
}
