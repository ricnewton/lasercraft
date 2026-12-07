//! Local creation/edit buffer; shared text services own font resolution and geometry.
use lasercraft::command::{AddTextArgs, Command, NoArgs, SetTextArgs};
use lasercraft::curves::CurveTransform;
use lasercraft::model::Point;
use lasercraft::session::{CommandRequest, LiveReply, SessionHandle, SessionMetadata};
use lasercraft::text::{FontRef, TextAlign, TextBox, TextOrientation, TextPlacement, TextSpec};
use lasercraft::text_variables::{CsvTable, TextVariables};
use lasercraft::warp::Warp;

pub const DEFAULT_FONT: &str = "e82542aed8293f49fc83c4aaea566b1f6b4fc7a9ab5da11e6fb9bc0973b5324b";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextOrigin {
    pub document_id: String,
    pub revision: u64,
    pub selection_epoch: u64,
    pub selected: u64,
}

/// A tool choice carries no Session edit ownership. The clicked document point
/// may start a draft only while this exact editor source and selection remain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArmedText {
    pub origin: TextOrigin,
    pub generation: u64,
}

/// Show the shortest hash prefix that distinguishes otherwise identical visible
/// variants. An exact duplicate retains its inventory row number as a last tie.
pub fn font_choice_label(fonts: &[FontRef], index: usize) -> String {
    let font = &fonts[index];
    let peers = fonts.iter().enumerate().filter(|(other_index, other)| {
        *other_index != index
            && other.family == font.family
            && other.style == font.style
            && other.postscript_name == font.postscript_name
            && other.face_index == font.face_index
    });
    let mut prefix_len = 8;
    for (_, other) in peers {
        while prefix_len < font.sha256.len()
            && font.sha256[..prefix_len] == other.sha256[..prefix_len]
        {
            prefix_len += 1;
        }
    }
    let duplicate = fonts.iter().enumerate().any(|(other_index, other)| {
        other_index != index
            && other.family == font.family
            && other.style == font.style
            && other.postscript_name == font.postscript_name
            && other == font
    });
    format!(
        "{} · {} · {} · {}â¦ / face {}{}",
        font.family,
        font.style,
        font.postscript_name,
        &font.sha256[..prefix_len],
        font.face_index,
        if duplicate {
            format!(" / row {}", index + 1)
        } else {
            String::new()
        }
    )
}

/// A style row under its family: the style alone, with an identity suffix
/// only where two installed faces share the family and style.
pub fn font_row_label(fonts: &[FontRef], index: usize) -> String {
    let font = &fonts[index];
    let peers: Vec<_> = fonts
        .iter()
        .enumerate()
        .filter(|(other_index, other)| {
            *other_index != index && other.family == font.family && other.style == font.style
        })
        .collect();
    let mut label = font.style.clone();
    if peers.is_empty() {
        return label;
    }
    label.push_str(&format!(" · {}", font.postscript_name));
    if peers
        .iter()
        .all(|(_, other)| other.postscript_name != font.postscript_name)
    {
        return label;
    }
    label.push_str(&format!(" / face {}", font.face_index));
    if peers.iter().all(|(_, other)| {
        other.postscript_name != font.postscript_name || other.face_index != font.face_index
    }) {
        return label;
    }
    // The full label computes a collision-safe prefix (or row for an exact
    // duplicate), and is used only at this otherwise indistinguishable seam.
    font_choice_label(fonts, index)
}

/// The caret and selection of the text being typed, in bed millimetres:
/// the caret as a line from the top to the bottom of its line, and one
/// quad per selected stretch of a line. Empty when the layout is for other
/// text (the preview still shaping) or a range falls inside a character.
/// A font as people name it: its family, and its style unless that is Regular.
pub fn font_name(font: &FontRef) -> String {
    if font.style.eq_ignore_ascii_case("Regular") {
        format!("“{}”", font.family)
    } else {
        format!("“{} {}”", font.family, font.style)
    }
}

/// The warning shown when an opened project names fonts that aren't installed.
pub fn missing_fonts_warning(missing: &[FontRef]) -> Option<String> {
    let names: Vec<String> = missing.iter().map(font_name).collect();
    match names.as_slice() {
        [] => None,
        [one] => Some(format!(
            "Font {one} isn't installed · its text keeps its saved shape; pick another font to edit it"
        )),
        _ => Some(format!(
            "Fonts {} aren't installed · their text keeps its saved shape; pick other fonts to edit it",
            names.join(", ")
        )),
    }
}

pub fn caret_marks(
    layout: &lasercraft::text::TextLayout,
    transform: CurveTransform,
    text: &str,
    selection: std::ops::Range<usize>,
    cursor: usize,
) -> (Option<[Point; 2]>, Vec<[Point; 4]>) {
    if layout.text() != Some(text) || selection.end > text.len() || cursor > text.len() {
        return (None, vec![]);
    }
    let world = |p: Point, dy: f64| {
        transform
            .apply(layout.place(Point {
                x: p.x,
                y: p.y + dy,
            }))
            .ok()
    };
    let (top, bottom) = (-layout.ascent_mm, -layout.descent_mm);
    let caret = layout
        .caret(cursor)
        .and_then(|p| Some([world(p, top)?, world(p, bottom)?]));
    let mut quads = vec![];
    let mut start = selection.start;
    while start < selection.end {
        let end = text[start..selection.end]
            .find('\n')
            .map_or(selection.end, |i| start + i);
        if let (Some(a), Some(b)) = (layout.caret(start), layout.caret(end))
            && let (Some(p0), Some(p1), Some(p2), Some(p3)) = (
                world(a, top),
                world(b, top),
                world(b, bottom),
                world(a, bottom),
            )
        {
            quads.push([p0, p1, p2, p3]);
        }
        start = end + 1;
    }
    (caret, quads)
}

/// Studio shows the em size beside the point size; 72 pt is one inch.
pub fn size_mm_label(size_pt: Option<f64>) -> String {
    size_pt
        .filter(|pt| pt.is_finite() && *pt > 0.)
        .map_or_else(String::new, |pt| format!("{:.1} mm", pt * 25.4 / 72.))
}

/// The font drawer's sections: starred families in starring order, then
/// families this project uses, then every other family, each listed once.
/// Empty sections are left out.
pub fn drawer_sections(
    fonts: &[FontRef],
    query: &str,
    favorites: &[String],
    used: &[String],
) -> Vec<(&'static str, Vec<usize>)> {
    let rows = family_rows(fonts, query);
    let row = |family: &String| rows.iter().copied().find(|i| &fonts[*i].family == family);
    let starred: Vec<usize> = favorites.iter().filter_map(row).collect();
    let mut in_project: Vec<usize> = vec![];
    for index in used.iter().filter_map(row) {
        if !starred.contains(&index) && !in_project.contains(&index) {
            in_project.push(index);
        }
    }
    let rest = rows
        .iter()
        .copied()
        .filter(|i| !starred.contains(i) && !in_project.contains(i))
        .collect();
    [
        ("Favourites", starred),
        ("In this project", in_project),
        ("All fonts", rest),
    ]
    .into_iter()
    .filter(|(_, rows)| !rows.is_empty())
    .collect()
}

/// One row per family for the font drawer, in inventory order: the index of
/// its Regular face, or its first face, for each family with a face that
/// matches the search. Styles are chosen separately.
pub fn family_rows(fonts: &[FontRef], query: &str) -> Vec<usize> {
    let mut rows: Vec<usize> = vec![];
    for (index, font) in fonts.iter().enumerate() {
        if !font_matches(font, query) {
            continue;
        }
        match rows
            .iter_mut()
            .find(|row| fonts[**row].family == font.family)
        {
            Some(row) if fonts[*row].style != "Regular" && font.style == "Regular" => *row = index,
            Some(_) => {}
            None => rows.push(index),
        }
    }
    rows
}
pub fn font_matches(font: &FontRef, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    query.is_empty()
        || [
            font.family.as_str(),
            font.style.as_str(),
            font.postscript_name.as_str(),
            font.sha256.as_str(),
        ]
        .into_iter()
        .any(|value| value.to_lowercase().contains(&query))
}

impl ArmedText {
    pub fn current(&self, metadata: &SessionMetadata, selection_epoch: u64) -> bool {
        self.origin.document_id == metadata.document_id
            && self.origin.revision == metadata.revision
            && self.origin.selection_epoch == selection_epoch
    }
}

#[derive(Clone, Debug, Default)]
pub enum TextIntent {
    #[default]
    Create,
    Edit {
        id: u64,
        original: Box<TextSpec>,
        placement: TextPlacement,
    },
}
pub type PreviewKey = (
    u64,
    [String; 9],
    TextAlign,
    bool,
    bool,
    TextBox,
    u64,
    TextOrientation,
    Option<Warp>,
    Option<usize>,
    Option<Box<TextVariables>>,
);

pub struct TextLoad {
    pub intent: TextIntent,
    pub origin: TextOrigin,
    pub fonts: Vec<FontRef>,
    pub inventory_notice: Option<String>,
}

/// Installed fonts, a notice when the inventory is incomplete, and the fonts
/// the open project names that aren't installed.
pub struct FontInventory {
    pub fonts: Vec<FontRef>,
    pub notice: Option<String>,
    pub missing: Vec<FontRef>,
}

pub fn list_font_inventory(handle: &SessionHandle) -> Result<FontInventory, String> {
    let reply = handle.request(Command::ListFonts(NoArgs {}));
    if !reply.ok {
        return Err(reply
            .error
            .unwrap_or_else(|| "Font inventory unavailable".into()));
    }
    let result = reply.result.ok_or("Font inventory returned no result")?;
    let fonts =
        serde_json::from_value(result["fonts"].clone()).map_err(|error| error.to_string())?;
    let missing =
        serde_json::from_value(result["missing"].clone()).map_err(|error| error.to_string())?;
    let notice = if result["inventory"]["discovery_available"] == false {
        Some("Local font inventory unavailable; bundled font remains admitted".into())
    } else if result["inventory"]["inventory_complete"] == false {
        Some("Local font inventory is incomplete; choose an admitted face".into())
    } else {
        None
    };
    Ok(FontInventory {
        fonts,
        notice,
        missing,
    })
}

#[cfg(test)]
pub fn load_registration(
    handle: &SessionHandle,
    expected: &SessionMetadata,
    selected: u64,
) -> Result<TextLoad, String> {
    load_for_intent(handle, expected, selected, false)
}
#[cfg(test)]
pub fn load_for_intent(
    handle: &SessionHandle,
    expected: &SessionMetadata,
    selected: u64,
    edit: bool,
) -> Result<TextLoad, String> {
    load_for_intent_with_origin(handle, expected, selected, edit, None)
}

/// A clicked Text placement must retain the selection epoch observed at the
/// pointer event. Font discovery may not rebase it to a later equal selection.
pub fn load_for_intent_with_origin(
    handle: &SessionHandle,
    expected: &SessionMetadata,
    selected: u64,
    edit: bool,
    clicked_origin: Option<&TextOrigin>,
) -> Result<TextLoad, String> {
    let (document, vector, metadata) = handle.editor_snapshot();
    if metadata.document_id != expected.document_id || metadata.revision != expected.revision {
        return Err("Document changed before Text creation".into());
    }
    if clicked_origin.is_some_and(|origin| {
        origin.document_id != metadata.document_id
            || origin.revision != metadata.revision
            || origin.selection_epoch != vector.selection_epoch
            || origin.selected != selected
    }) {
        return Err("Text placement origin changed".into());
    }
    if vector.active_vector.is_some() {
        return Err("Finish or discard Vector before creating Text".into());
    }
    let intent = if edit {
        use lasercraft::{
            composition::SelectionTarget,
            model::{GroupMember, Shape},
        };
        if vector.selection_targets != vec![SelectionTarget::Shape { id: selected }] {
            return Err("Select exactly one standalone Text label".into());
        }
        if lasercraft::composition::parent(&document, GroupMember::Shape { id: selected }).is_some()
        {
            return Err("Editing grouped Text is not available yet".into());
        }
        let Some(Shape::Text {
            spec,
            transform,
            layout,
            ..
        }) = document.shapes.iter().find(|shape| shape.id() == selected)
        else {
            return Err("Select an existing Text label".into());
        };
        TextIntent::Edit {
            id: selected,
            original: Box::new(spec.clone()),
            placement: TextPlacement::Centered {
                center_x_mm: transform.translate_x
                    + layout.advance_width_mm * transform.scale_x / 2.,
                baseline_y_mm: transform.translate_y,
            },
        }
    } else {
        TextIntent::Create
    };
    let FontInventory {
        fonts,
        notice: inventory_notice,
        ..
    } = list_font_inventory(handle)?;
    let origin = clicked_origin.cloned().unwrap_or(TextOrigin {
        document_id: metadata.document_id,
        revision: metadata.revision,
        selection_epoch: vector.selection_epoch,
        selected,
    });
    handle.set_text_edit_pending(
        true,
        &origin.document_id,
        origin.revision,
        origin.selection_epoch,
    )?;
    Ok(TextLoad {
        intent,
        origin,
        fonts,
        inventory_notice,
    })
}

pub fn commit_registered(
    handle: &SessionHandle,
    origin: &TextOrigin,
    spec: TextSpec,
    placement: TextPlacement,
) -> LiveReply {
    handle.request(CommandRequest {
        command: Command::AddText(AddTextArgs {
            spec,
            placement,
            expected_selection_epoch: Some(origin.selection_epoch),
        }),
        expected_document_id: Some(origin.document_id.clone()),
        expected_revision: Some(origin.revision),
        discard_document_id: None,
    })
}

pub fn commit_edit_registered(
    handle: &SessionHandle,
    origin: &TextOrigin,
    id: u64,
    spec: TextSpec,
) -> LiveReply {
    handle.request(CommandRequest {
        command: Command::SetText(SetTextArgs {
            id,
            spec,
            expected_selection_epoch: Some(origin.selection_epoch),
        }),
        expected_document_id: Some(origin.document_id.clone()),
        expected_revision: Some(origin.revision),
        discard_document_id: None,
    })
}
#[derive(Default)]
pub struct TextCreationUi {
    pub intent: TextIntent,
    pub generation: u64,
    pub active: bool,
    pub busy: bool,
    pub origin: Option<TextOrigin>,
    pub fonts: Vec<FontRef>,
    pub font_index: Option<usize>,
    /// Content, size (pt), centre X, baseline Y, letter spacing, leading,
    /// serial start, serial step and serial digits.
    pub values: [String; 9],
    pub align: TextAlign,
    pub uppercase: bool,
    pub weld: bool,
    pub text_box: TextBox,
    /// The arc the text bends along, in degrees (Studio's curve handle).
    pub curve: f64,
    pub orientation: TextOrientation,
    /// Studio's "Warp" preset, applied to the preview.
    pub warp: Option<Warp>,
    /// Variable fields' settings; the serial ones are edited in `values`.
    pub variables: Option<Box<TextVariables>>,
    pub error: Option<String>,
    pub after_selection: Option<u64>,
    pub needs_focus: bool,
    pub inventory_notice: Option<String>,
}

impl TextCreationUi {
    pub fn begin(&mut self) -> u64 {
        self.intent = TextIntent::Create;
        self.generation += 1;
        self.active = true;
        self.busy = true;
        self.origin = None;
        self.fonts.clear();
        self.font_index = None;
        self.values = [
            "HELLO".into(),
            "72".into(),
            "150".into(),
            "150".into(),
            "0".into(),
            "0".into(),
            "1".into(),
            "1".into(),
            "0".into(),
        ];
        self.variables = None;
        self.align = TextAlign::Left;
        self.uppercase = false;
        self.weld = false;
        self.text_box = TextBox::AutoWidth;
        self.curve = 0.;
        self.orientation = TextOrientation::Horizontal;
        self.warp = None;
        self.error = None;
        self.after_selection = None;
        self.needs_focus = true;
        self.inventory_notice = None;
        self.generation
    }

    pub fn accept_fonts(
        &mut self,
        generation: u64,
        origin: TextOrigin,
        fonts: Vec<FontRef>,
    ) -> bool {
        if !self.active || self.generation != generation {
            return false;
        }
        self.font_index = fonts
            .iter()
            .position(|font| font.sha256 == DEFAULT_FONT && font.face_index == 0);
        self.fonts = fonts;
        self.origin = Some(origin);
        self.busy = false;
        if self.font_index.is_none() {
            self.error =
                Some("Bundled Lato Regular face is unavailable; choose an admitted font".into());
        }
        true
    }

    pub fn accept_loaded(&mut self, generation: u64, loaded: TextLoad) -> bool {
        if !self.accept_fonts(generation, loaded.origin, loaded.fonts) {
            return false;
        }
        if let TextIntent::Edit {
            original,
            placement:
                TextPlacement::Centered {
                    center_x_mm,
                    baseline_y_mm,
                },
            ..
        } = &loaded.intent
        {
            let variables = original.variables.as_deref().cloned().unwrap_or_default();
            self.values = [
                original.text.clone(),
                original.font_size_pt.to_string(),
                center_x_mm.to_string(),
                baseline_y_mm.to_string(),
                original.letter_spacing.to_string(),
                original.leading.to_string(),
                variables.serial_start.to_string(),
                variables.serial_step.to_string(),
                variables.serial_digits.to_string(),
            ];
            self.variables = original.variables.clone();
            self.align = original.align;
            self.uppercase = original.uppercase;
            self.weld = original.weld;
            self.text_box = original.text_box;
            self.curve = original.curve;
            self.orientation = original.orientation;
            self.warp = original.warp;
            self.font_index = original.font.find_in(self.fonts.iter());
            self.error = self.font_index.is_none().then(|| {
                format!(
                    "{} isn't installed · pick a font to edit this text",
                    font_name(&original.font)
                )
            });
        }
        self.intent = loaded.intent;
        self.inventory_notice = loaded.inventory_notice;
        true
    }
    pub fn editing(&self) -> bool {
        matches!(self.intent, TextIntent::Edit { .. })
    }
    /// The font an edited text names when it isn't installed and no other
    /// font has been picked yet; the text can't be changed until one is.
    pub fn missing_font(&self) -> Option<&FontRef> {
        match &self.intent {
            TextIntent::Edit { original, .. } if self.font_index.is_none() => Some(&original.font),
            _ => None,
        }
    }
    pub fn cancel(&mut self) -> Option<TextOrigin> {
        self.generation += 1;
        self.active = false;
        self.busy = false;
        self.after_selection = None;
        self.origin.take()
    }

    pub fn set_align(&mut self, align: TextAlign) {
        if !self.locked(4) {
            self.align = align;
            self.error = None;
        }
    }
    /// Everything the draft's preview depends on; a change reshapes it.
    pub fn preview_key(&self) -> PreviewKey {
        (
            self.generation,
            self.values.clone(),
            self.align,
            self.uppercase,
            self.weld,
            self.text_box,
            self.curve.to_bits(),
            self.orientation,
            self.warp,
            self.font_index,
            self.variables.clone(),
        )
    }
    /// Adds a variable field at the end of the content, so the text starts
    /// filling it in; returns the new content.
    pub fn insert_field(&mut self, field: &str) -> Option<String> {
        if self.locked(0) {
            return None;
        }
        self.variables.get_or_insert_default();
        self.values[0].push_str(field);
        self.error = None;
        Some(self.values[0].clone())
    }
    pub fn set_csv(&mut self, csv: CsvTable) {
        if !self.locked(0) {
            let variables = self.variables.get_or_insert_default();
            variables.csv = Some(csv);
            variables.index = 0;
            self.error = None;
        }
    }
    /// Previews another copy: the next or previous serial number and row.
    pub fn step_copy(&mut self, by: i64) {
        if !self.locked(0)
            && let Some(variables) = &mut self.variables
            && let Ok(index) = u32::try_from(i64::from(variables.index) + by)
        {
            variables.index = index;
            self.error = None;
        }
    }
    pub fn set_uppercase(&mut self, uppercase: bool) {
        if !self.locked(4) {
            self.uppercase = uppercase;
            self.error = None;
        }
    }
    pub fn set_text_box(&mut self, text_box: TextBox) {
        if !self.locked(4) {
            // Curved and vertical text have auto width.
            if text_box != TextBox::AutoWidth {
                self.curve = 0.;
                self.orientation = TextOrientation::Horizontal;
            }
            self.text_box = text_box;
            self.error = None;
        }
    }
    pub fn set_curve(&mut self, curve: f64) {
        if !self.locked(4) {
            if curve != 0. {
                self.text_box = TextBox::AutoWidth;
                self.orientation = TextOrientation::Horizontal;
                self.warp = None;
            }
            self.curve = curve;
            self.error = None;
        }
    }
    /// Vertical text has auto width and doesn't curve.
    pub fn set_orientation(&mut self, orientation: TextOrientation) {
        if !self.locked(4) {
            if orientation != TextOrientation::Horizontal {
                self.text_box = TextBox::AutoWidth;
                self.curve = 0.;
            }
            self.orientation = orientation;
            self.error = None;
        }
    }
    /// A warp straightens a curve; text on a path can't warp.
    pub fn set_warp(&mut self, warp: Option<Warp>) {
        if !self.locked(4) {
            if warp.is_some() {
                self.curve = 0.;
            }
            self.warp = warp;
            self.error = None;
        }
    }
    pub fn set_weld(&mut self, weld: bool) {
        if !self.locked(4) {
            self.weld = weld;
            self.error = None;
        }
    }
    /// Placement fields belong to a new label; an edit keeps its position. Text
    /// in a missing font is drawn from its saved outline and waits for a new font.
    pub fn locked(&self, field: usize) -> bool {
        !self.active
            || self.busy
            || (self.editing() && (2..=3).contains(&field))
            || (field == 0 && self.missing_font().is_some())
    }
    /// Returns whether the value was taken; locked or invalid values are dropped.
    pub fn replace(&mut self, field: usize, value: &str) -> bool {
        let ok = !self.locked(field)
            && if field == 0 {
                value.len() <= 4096
            } else {
                crate::manual_setup_ui::accept_native_draft(value)
            };
        if ok {
            self.values[field] = value.into();
            self.error = None;
        }
        ok
    }

    pub fn candidate(&self) -> Result<(TextSpec, TextPlacement), String> {
        let font = self
            .font_index
            .and_then(|index| self.fonts.get(index))
            .ok_or("Choose an admitted font")?;
        let size = self.values[1]
            .trim()
            .parse::<f64>()
            .map_err(|_| "Enter font size from 1 to 1000 pt")?;
        if !size.is_finite() || !(1.0..=1000.0).contains(&size) {
            return Err("Enter font size from 1 to 1000 pt".into());
        }
        let [x, y] = [2, 3].map(|field| self.values[field].trim().parse::<f64>());
        let (Ok(x), Ok(y)) = (x, y) else {
            return Err("Enter finite text placement in mm".into());
        };
        if !x.is_finite() || !y.is_finite() {
            return Err("Enter finite text placement in mm".into());
        }
        // New text starts with its top-left at the click, as in Studio; an
        // edit keeps its position, so its centred placement is only shown.
        let placement = if self.editing() {
            TextPlacement::Centered {
                center_x_mm: x,
                baseline_y_mm: y,
            }
        } else {
            TextPlacement::TopLeft {
                left_x_mm: x,
                top_y_mm: y,
            }
        };
        // Studio's units: tenths of an em, from -20 to 100; blank is 0.
        let tenths = |field: usize, name: &str| {
            let value = self.values[field].trim();
            let value = if value.is_empty() {
                0.
            } else {
                value.parse::<f64>().unwrap_or(f64::NAN)
            };
            if value.is_finite() && (-20.0..=100.0).contains(&value) {
                Ok(value)
            } else {
                Err(format!("Enter {name} from -20 to 100"))
            }
        };
        let spec = TextSpec {
            letter_spacing: tenths(4, "letter spacing")?,
            leading: tenths(5, "leading")?,
            align: self.align,
            uppercase: self.uppercase,
            weld: self.weld,
            text_box: self.text_box,
            curve: self.curve,
            orientation: self.orientation,
            warp: self.warp,
            variables: match &self.variables {
                Some(variables) => {
                    let serial = |field: usize| self.values[field].trim().parse::<i64>();
                    let (Ok(serial_start), Ok(serial_step), Ok(digits)) =
                        (serial(6), serial(7), serial(8))
                    else {
                        return Err(
                            "Enter whole numbers for the serial start, step and digits".into()
                        );
                    };
                    Some(Box::new(TextVariables {
                        serial_start,
                        serial_step,
                        serial_digits: u32::try_from(digits).unwrap_or(u32::MAX),
                        ..(**variables).clone()
                    }))
                }
                None => None,
            },
            // An edit keeps the path the text runs along.
            path: match &self.intent {
                TextIntent::Edit { original, .. } => original.path.clone(),
                TextIntent::Create => None,
            },
            ..TextSpec::new(self.values[0].clone(), font.clone(), size)
        };
        Ok((spec, placement))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ready() -> TextCreationUi {
        let mut ui = TextCreationUi::default();
        let generation = ui.begin();
        let fonts = lasercraft::text::FontRegistry::standard().list();
        assert!(ui.accept_fonts(
            generation,
            TextOrigin {
                document_id: "doc".into(),
                revision: 4,
                selection_epoch: 2,
                selected: 1
            },
            fonts
        ));
        ui
    }
    #[test]
    fn armed_text_is_bound_to_the_document_and_selection_epoch() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let arm = ArmedText {
            origin: TextOrigin {
                document_id: metadata.document_id.clone(),
                revision: metadata.revision,
                selection_epoch: 4,
                selected: 7,
            },
            generation: 2,
        };
        assert!(arm.current(&metadata, 4));
        assert!(!arm.current(&metadata, 5));
        let mut changed = metadata.clone();
        changed.revision += 1;
        assert!(!arm.current(&changed, 4));
        changed.document_id = "another-document".into();
        changed.revision = metadata.revision;
        assert!(!arm.current(&changed, 4));
    }
    #[test]
    fn duplicate_family_and_style_faces_stay_distinguishable_and_filter_keeps_identity() {
        let mut fonts = lasercraft::text::FontRegistry::standard().list();
        let original = fonts[0].clone();
        let mut duplicate = original.clone();
        duplicate.sha256 = "f".repeat(64);
        duplicate.postscript_name = original.postscript_name.clone();
        fonts.insert(0, duplicate.clone());
        assert_ne!(font_choice_label(&fonts, 0), font_choice_label(&fonts, 1));
        assert_ne!(font_row_label(&fonts, 0), font_row_label(&fonts, 1));
        let mut same_prefix = original.clone();
        same_prefix.sha256 = format!("{}{}", &original.sha256[..8], "f".repeat(56));
        if same_prefix.sha256 == original.sha256 {
            same_prefix.sha256.replace_range(8..9, "0");
        }
        fonts.insert(0, same_prefix);
        assert_ne!(font_choice_label(&fonts, 0), font_choice_label(&fonts, 2));
        assert_ne!(font_row_label(&fonts, 0), font_row_label(&fonts, 2));
        fonts.insert(0, original.clone());
        assert_ne!(font_choice_label(&fonts, 0), font_choice_label(&fonts, 3));
        assert_ne!(font_row_label(&fonts, 0), font_row_label(&fonts, 3));
        let matches: Vec<_> = fonts
            .iter()
            .enumerate()
            .filter(|(_, font)| font_matches(font, &original.family))
            .collect();
        assert!(matches.iter().any(|(_, font)| **font == original));
        assert!(matches.iter().any(|(_, font)| **font == duplicate));
        assert!(font_matches(&duplicate, &duplicate.sha256));
    }
    #[test]
    fn ordinary_font_rows_omit_hashes_until_visible_variant_collides() {
        let fonts = lasercraft::text::FontRegistry::standard().list();
        let font = &fonts[0];
        let row = font_row_label(&fonts, 0);
        if fonts
            .iter()
            .skip(1)
            .all(|other| other.family != font.family || other.style != font.style)
        {
            assert_eq!(row, font.style);
            assert!(!row.contains(&font.sha256[..8]));
        }
    }
    #[test]
    fn exact_default_font_and_explicit_units_are_retained() {
        let mut ui = ready();
        ui.replace(0, "AV O8 i");
        ui.replace(1, "36");
        ui.replace(2, "100.25");
        ui.replace(3, "80.5");
        let (spec, placement) = ui.candidate().unwrap();
        assert_eq!(spec.font.sha256, DEFAULT_FONT);
        assert_eq!(spec.font.face_index, 0);
        assert_eq!(spec.font_size_pt, 36.);
        assert_eq!(
            placement,
            TextPlacement::TopLeft {
                left_x_mm: 100.25,
                top_y_mm: 80.5
            }
        );
    }
    #[test]
    fn editing_loads_and_changes_alignment_case_spacing_and_leading() {
        let mut ui = TextCreationUi::default();
        let generation = ui.begin();
        let fonts = lasercraft::text::FontRegistry::bundled().list();
        let original = TextSpec {
            align: TextAlign::Right,
            letter_spacing: 2.5,
            leading: -5.,
            uppercase: true,
            curve: 30.,
            ..TextSpec::new("Hi", fonts[0].clone(), 36.)
        };
        assert!(ui.accept_loaded(
            generation,
            TextLoad {
                origin: TextOrigin {
                    document_id: "doc".into(),
                    revision: 4,
                    selection_epoch: 2,
                    selected: 1,
                },
                fonts,
                intent: TextIntent::Edit {
                    id: 1,
                    original: Box::new(original.clone()),
                    placement: TextPlacement::Centered {
                        center_x_mm: 10.,
                        baseline_y_mm: 20.,
                    },
                },
                inventory_notice: None,
            }
        ));
        assert_eq!(ui.candidate().unwrap().0, original);
        ui.set_align(TextAlign::Center);
        ui.set_uppercase(false);
        ui.replace(4, "10");
        ui.replace(5, "");
        ui.replace(2, "99");
        let (edited, placement) = ui.candidate().unwrap();
        assert_eq!(
            (
                edited.align,
                edited.uppercase,
                edited.letter_spacing,
                edited.leading
            ),
            (TextAlign::Center, false, 10., 0.)
        );
        assert!(
            matches!(
                placement,
                TextPlacement::Centered {
                    center_x_mm: 10.,
                    ..
                }
            ),
            "an edit keeps its position"
        );
        // Vertical text straightens; curving it turns it horizontal again.
        ui.set_orientation(TextOrientation::VerticalUpright);
        let vertical = ui.candidate().unwrap().0;
        assert_eq!(
            (vertical.orientation, vertical.curve),
            (TextOrientation::VerticalUpright, 0.)
        );
        ui.set_curve(15.);
        assert_eq!(ui.orientation, TextOrientation::Horizontal);
        for (field, bad, name) in [(4, "101", "letter spacing"), (5, "-21", "leading")] {
            ui.replace(field, bad);
            assert!(ui.candidate().unwrap_err().contains(name));
            ui.replace(field, "0");
        }
        // A new label starts left aligned in its own case with no extra spacing.
        let created = ready().candidate().unwrap().0;
        assert_eq!(
            (
                created.align,
                created.uppercase,
                created.letter_spacing,
                created.leading
            ),
            (TextAlign::Left, false, 0., 0.)
        );
    }
    #[test]
    fn editing_text_from_another_copy_of_a_font_selects_the_installed_row() {
        let mut ui = TextCreationUi::default();
        let generation = ui.begin();
        let fonts = lasercraft::text::FontRegistry::bundled().list();
        let mut original = TextSpec::new("Hi", fonts[4].clone(), 36.);
        original.font.sha256 = "0".repeat(64);
        let origin = TextOrigin {
            document_id: "doc".into(),
            revision: 4,
            selection_epoch: 2,
            selected: 1,
        };
        assert!(ui.accept_loaded(
            generation,
            TextLoad {
                origin,
                fonts: fonts.clone(),
                intent: TextIntent::Edit {
                    id: 1,
                    original: Box::new(original),
                    placement: TextPlacement::Centered {
                        center_x_mm: 10.,
                        baseline_y_mm: 20.
                    },
                },
                inventory_notice: None,
            }
        ));
        assert_eq!((ui.font_index, ui.error.as_deref()), (Some(4), None));
        assert_eq!(ui.candidate().unwrap().0.font, fonts[4]);
    }
    #[test]
    fn the_drawer_lists_favourites_then_project_fonts_then_the_rest() {
        let font = |family: &str| FontRef {
            family: family.into(),
            style: "Regular".into(),
            postscript_name: String::new(),
            sha256: String::new(),
            face_index: 0,
        };
        let fonts = [font("Arvo"), font("Lato"), font("Inter"), font("Loma")];
        let names = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let sections = drawer_sections(
            &fonts,
            "",
            &names(&["Loma", "Gone", "Arvo"]),
            &names(&["Lato", "Arvo", "Lato"]),
        );
        assert_eq!(
            sections,
            [
                ("Favourites", vec![3, 0]),
                ("In this project", vec![1]),
                ("All fonts", vec![2]),
            ]
        );
        let searched = drawer_sections(&fonts, "in", &names(&["Loma"]), &[]);
        assert_eq!(searched, [("All fonts", vec![2])]);
    }

    #[test]
    fn size_shows_its_em_height_in_millimetres() {
        assert_eq!(size_mm_label(Some(72.)), "25.4 mm");
        assert_eq!(size_mm_label(Some(36.)), "12.7 mm");
        assert_eq!(size_mm_label(Some(0.)), "");
        assert_eq!(size_mm_label(None), "");
    }

    #[test]
    fn the_font_drawer_lists_each_family_once_preferring_regular() {
        let face = |family: &str, style: &str| FontRef {
            family: family.into(),
            style: style.into(),
            postscript_name: format!("{family}-{style}"),
            sha256: String::new(),
            face_index: 0,
        };
        let fonts = [
            face("Inter", "Bold"),
            face("Lato", "Regular"),
            face("Inter", "Regular"),
            face("Inter", "Italic"),
            face("Mono", "Light"),
        ];
        assert_eq!(family_rows(&fonts, ""), [2, 1, 4]);
        assert_eq!(family_rows(&fonts, "ital"), [3]);
        assert_eq!(family_rows(&fonts, "lato"), [1]);
    }
    #[test]
    fn cancellation_rejects_late_registration_and_invalid_numeric_values() {
        let mut ui = ready();
        for value in ["", "NaN", "0", "1001"] {
            ui.replace(1, value);
            assert!(ui.candidate().is_err());
        }
        let generation = ui.generation;
        let origin = ui.cancel().unwrap();
        assert!(!ui.accept_fonts(generation, origin, vec![]));
        assert!(!ui.active);
    }
}

#[cfg(test)]
pub(crate) mod registration_tests {
    use super::*;
    use serde_json::json;

    /// Well-formed arguments, so a refusal reflects the pending-text guard.
    pub(crate) fn guard_probe(action: &str) -> serde_json::Value {
        match action {
            "prepare_job" | "begin_prepared_preview" => {
                json!({"context":{"profile":"m1_ultra20_w_neutral_offline","material_category":"plastic","translation":{"x_offset_mm":0.0,"y_offset_mm":0.0,"provenance":"document_coordinates"},"manual_distance_mm":10.0}})
            }
            "save_file" | "open_file" => json!({"path":"/nonexistent/lasercraft-guard-probe.json"}),
            _ => json!({}),
        }
    }
    #[test]
    fn live_preview_matches_create_and_edit_without_mutating_session() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let metadata = handle.metadata();
        let mut ui = TextCreationUi::default();
        let generation = ui.begin();
        let loaded = load_registration(&handle, &metadata, 0).unwrap();
        assert!(ui.accept_loaded(generation, loaded));
        let origin = ui.origin.clone().unwrap();
        let before = handle.document();
        let (spec, placement) = ui.candidate().unwrap();
        let guard = (
            &*origin.document_id,
            origin.revision,
            origin.selection_epoch,
        );
        let (preview, id) = handle
            .preview_text(guard, None, spec.clone(), placement)
            .unwrap();
        assert_eq!(handle.document(), before);
        assert_eq!(handle.metadata().revision, origin.revision);
        assert!(
            handle
                .preview_text(
                    (
                        &origin.document_id,
                        origin.revision + 1,
                        origin.selection_epoch
                    ),
                    None,
                    spec.clone(),
                    placement
                )
                .is_err()
        );
        assert!(
            handle
                .preview_text(
                    (
                        &origin.document_id,
                        origin.revision,
                        origin.selection_epoch + 1
                    ),
                    None,
                    spec.clone(),
                    placement
                )
                .is_err()
        );
        assert!(
            handle
                .preview_text(
                    ("other", origin.revision, origin.selection_epoch),
                    None,
                    spec.clone(),
                    placement
                )
                .is_err()
        );
        let reply = commit_registered(&handle, &origin, spec, placement);
        assert!(reply.ok, "{reply:?}");
        assert_eq!(preview, handle.document());
        handle
            .set_text_edit_pending(
                false,
                &origin.document_id,
                origin.revision,
                origin.selection_epoch,
            )
            .unwrap();
        let epoch = handle.editor_snapshot().1.selection_epoch;
        let rotated = handle.action("rotate_targets", json!({"targets":[{"kind":"shape","id":id}],"degrees":27.,"expected_selection_epoch":epoch}), false);
        assert!(rotated.ok, "{rotated:?}");
        let loaded = load_for_intent(&handle, &handle.metadata(), id, true).unwrap();
        let generation = ui.begin();
        assert!(ui.accept_loaded(generation, loaded));
        let origin = ui.origin.clone().unwrap();
        let before = handle.document();
        ui.replace(0, "O8 AV");
        ui.replace(1, "36");
        let (mut spec, placement) = ui.candidate().unwrap();
        let guard = (
            &*origin.document_id,
            origin.revision,
            origin.selection_epoch,
        );
        spec.text.clear();
        assert!(
            handle
                .preview_text(guard, Some(id), spec, placement)
                .is_err()
        );
        let (spec, placement) = ui.candidate().unwrap();
        let (preview, preview_id) = handle
            .preview_text(guard, Some(id), spec.clone(), placement)
            .unwrap();
        assert_eq!(id, preview_id);
        assert_eq!(handle.document(), before);
        assert_eq!(handle.metadata().revision, origin.revision);
        assert_ne!(preview.shapes, before.shapes);
        let reply = commit_edit_registered(&handle, &origin, id, spec);
        assert!(reply.ok, "{reply:?}");
        assert_eq!(preview, handle.document());
    }

    #[test]
    fn read_only_inventory_resolves_exact_font_without_pending_edit() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let before = handle.metadata();
        let fonts = list_font_inventory(&handle).unwrap().fonts;
        assert!(
            fonts
                .iter()
                .any(|font| font.sha256 == DEFAULT_FONT && font.face_index == 0)
        );
        assert_eq!(handle.metadata(), before);
        assert!(handle.action("new_document", json!({}), true).ok);
    }
    fn registered(handle: &SessionHandle) -> TextCreationUi {
        let mut ui = TextCreationUi::default();
        let generation = ui.begin();
        let loaded = load_registration(handle, &handle.metadata(), 0).unwrap();
        assert!(ui.accept_fonts(generation, loaded.origin, loaded.fonts));
        ui.replace(0, "AV O8 i");
        ui.replace(1, "36");
        ui.replace(2, "100");
        ui.replace(3, "80");
        ui
    }
    #[test]
    fn clicked_origin_refuses_away_and_back_selection_before_font_load() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let id = handle.add_rectangle(10.0, 10.0, 20.0, 20.0).unwrap();
        let selected = json!({"targets":[{"kind":"shape","id":id}],"change":"replace"});
        assert!(handle.action("select_targets", selected.clone(), false).ok);
        let (_, vector, metadata) = handle.editor_snapshot();
        let clicked = TextOrigin {
            document_id: metadata.document_id.clone(),
            revision: metadata.revision,
            selection_epoch: vector.selection_epoch,
            selected: id,
        };
        assert!(
            handle
                .action(
                    "select_targets",
                    json!({"targets":[],"change":"replace"}),
                    false
                )
                .ok
        );
        assert!(handle.action("select_targets", selected, false).ok);
        let (_, returned, still_same_document) = handle.editor_snapshot();
        assert_eq!(still_same_document.document_id, metadata.document_id);
        assert_eq!(still_same_document.revision, metadata.revision);
        assert_ne!(returned.selection_epoch, clicked.selection_epoch);
        assert_eq!(returned.selection_targets, vector.selection_targets);
        let before = handle.document_snapshot().0;
        let refusal = load_for_intent_with_origin(&handle, &metadata, id, false, Some(&clicked));
        assert_eq!(
            refusal.err().as_deref(),
            Some("Text placement origin changed")
        );
        assert_eq!(handle.document_snapshot().0, before);
        let replacement = handle.action("new_document", json!({}), true);
        assert!(
            replacement.ok,
            "pending Text was unexpectedly registered: {:?}",
            replacement.error
        );
        assert!(handle.document_snapshot().0.shapes.is_empty());
    }
    #[test]
    fn selected_edit_origin_refuses_away_and_back_with_same_text_id() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let mut draft = registered(&handle);
        let (spec, placement) = draft.candidate().unwrap();
        let reply = commit_registered(&handle, draft.origin.as_ref().unwrap(), spec, placement);
        assert!(reply.ok);
        let id = reply.result.unwrap()["id"].as_u64().unwrap();
        draft.cancel();
        let (_, vector, metadata) = handle.editor_snapshot();
        let clicked = TextOrigin {
            document_id: metadata.document_id.clone(),
            revision: metadata.revision,
            selection_epoch: vector.selection_epoch,
            selected: id,
        };
        assert!(
            handle
                .action(
                    "select_targets",
                    json!({"targets":[],"change":"replace"}),
                    false
                )
                .ok
        );
        assert!(
            handle
                .action(
                    "select_targets",
                    json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
                    false
                )
                .ok
        );
        let (_, returned, same_document) = handle.editor_snapshot();
        assert_eq!(same_document, metadata);
        assert_eq!(returned.selection_targets, vector.selection_targets);
        assert_ne!(returned.selection_epoch, clicked.selection_epoch);
        let before = handle.document_snapshot().0;
        let refusal = load_for_intent_with_origin(&handle, &metadata, id, true, Some(&clicked));
        assert_eq!(
            refusal.err().as_deref(),
            Some("Text placement origin changed")
        );
        assert_eq!(handle.document_snapshot().0, before);
        assert!(handle.action("new_document", json!({}), true).ok);
    }
    #[test]
    fn registered_creation_blocks_save_and_preparation_then_commits_once_with_undo() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let before = handle.metadata();
        let mut ui = registered(&handle);
        for action in ["save_file", "prepare_job", "new_document"] {
            assert_eq!(
                handle
                    .action(action, guard_probe(action), false)
                    .code
                    .as_deref(),
                Some("unfinished_text")
            );
        }
        ui.replace(0, "refused\ttab");
        let (spec, placement) = ui.candidate().unwrap();
        let rejected = commit_registered(&handle, ui.origin.as_ref().unwrap(), spec, placement);
        assert!(!rejected.ok);
        assert_eq!(handle.metadata().revision, before.revision);
        assert!(handle.document_snapshot().0.shapes.is_empty());
        assert_eq!(
            handle
                .action("prepare_job", guard_probe("prepare_job"), false)
                .code
                .as_deref(),
            Some("unfinished_text")
        );
        ui.replace(0, "AV O8 i");
        let (spec, placement) = ui.candidate().unwrap();
        let reply = commit_registered(&handle, ui.origin.as_ref().unwrap(), spec, placement);
        assert!(reply.ok, "{:?}", reply.error);
        assert_eq!(handle.metadata().revision, before.revision + 1);
        let (doc, vector, _) = handle.editor_snapshot();
        assert_eq!(doc.shapes.len(), 1);
        assert!(vector.selection.is_some());
        let geometry = crate::geometry::Geometry::document(&doc);
        assert!(geometry.error.is_none());
        assert!(geometry.outlines[0].filled);
        assert!(geometry.outlines[0].contours.len() > 7);
        let origin = ui.cancel().unwrap();
        handle
            .set_text_edit_pending(
                false,
                &origin.document_id,
                origin.revision,
                origin.selection_epoch,
            )
            .unwrap();
        assert!(handle.action("undo", json!({}), false).ok);
        assert!(handle.document_snapshot().0.shapes.is_empty());
        assert!(handle.action("redo", json!({}), false).ok);
        assert_eq!(handle.document_snapshot().0.shapes.len(), 1);
    }
    #[test]
    fn existing_edit_admission_refuses_non_text_multi_group_and_grouped_leaf_without_pending() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let rectangle = handle.action(
            "add_rectangle",
            json!({"x":10,"y":10,"width":20,"height":20}),
            false,
        );
        assert!(rectangle.ok);
        assert!(load_for_intent(&handle, &handle.metadata(), 1, true).is_err());
        let mut create = registered(&handle);
        let (spec, placement) = create.candidate().unwrap();
        let reply = commit_registered(&handle, create.origin.as_ref().unwrap(), spec, placement);
        assert!(reply.ok);
        let id = reply.result.unwrap()["id"].as_u64().unwrap();
        create.cancel();
        let targets = json!([{"kind":"shape","id":1},{"kind":"shape","id":id}]);
        assert!(
            handle
                .action(
                    "select_targets",
                    json!({"targets":targets,"change":"replace"}),
                    false
                )
                .ok
        );
        assert!(load_for_intent(&handle, &handle.metadata(), id, true).is_err());
        let grouped = handle.action("group_targets", json!({"targets":targets}), false);
        assert!(grouped.ok, "{:?}", grouped.error);
        assert!(load_for_intent(&handle, &handle.metadata(), id, true).is_err());
        assert!(
            handle
                .action(
                    "select_targets",
                    json!({"targets":[{"kind":"shape","id":id}],"change":"replace"}),
                    false
                )
                .ok
        );
        assert!(
            load_for_intent(&handle, &handle.metadata(), id, true)
                .err()
                .unwrap()
                .contains("grouped")
        );
        assert_ne!(
            handle
                .action("save_file", guard_probe("save_file"), false)
                .code
                .as_deref(),
            Some("unfinished_text")
        );
    }
    #[test]
    fn existing_edit_late_load_and_old_cleanup_cannot_replace_new_registration() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let mut created = registered(&handle);
        let (spec, placement) = created.candidate().unwrap();
        let reply = commit_registered(&handle, created.origin.as_ref().unwrap(), spec, placement);
        assert!(reply.ok);
        created.cancel();
        let id = reply.result.unwrap()["id"].as_u64().unwrap();
        let mut ui = TextCreationUi::default();
        let generation = ui.begin();
        let old = load_for_intent(&handle, &handle.metadata(), id, true).unwrap();
        let old_origin = old.origin.clone();
        ui.cancel();
        ui.begin();
        assert!(!ui.accept_loaded(generation, old));
        assert_eq!(ui.values[0], "HELLO");
        assert!(
            handle
                .action(
                    "select_targets",
                    json!({"targets":[],"change":"replace"}),
                    false
                )
                .ok
        );
        let new = load_registration(&handle, &handle.metadata(), 0).unwrap();
        assert!(
            handle
                .set_text_edit_pending(
                    false,
                    &old_origin.document_id,
                    old_origin.revision,
                    old_origin.selection_epoch
                )
                .is_err()
        );
        assert_eq!(
            handle
                .action("save_file", guard_probe("save_file"), false)
                .code
                .as_deref(),
            Some("unfinished_text")
        );
        handle
            .set_text_edit_pending(
                false,
                &new.origin.document_id,
                new.origin.revision,
                new.origin.selection_epoch,
            )
            .unwrap();
        assert_ne!(
            handle
                .action("save_file", guard_probe("save_file"), false)
                .code
                .as_deref(),
            Some("unfinished_text")
        );
        assert!(load_for_intent(&handle, &handle.metadata(), id, true).is_err());
    }
    #[test]
    fn selection_and_revision_changes_refuse_old_creation_without_extra_artwork() {
        let handle_owner = lasercraft::session::SessionOwner::new().unwrap();
        let handle = handle_owner.client();
        let ui = registered(&handle);
        assert!(
            handle
                .action(
                    "add_rectangle",
                    json!({"x":10,"y":10,"width":20,"height":20}),
                    false
                )
                .ok
        );
        let (spec, placement) = ui.candidate().unwrap();
        assert_eq!(
            commit_registered(&handle, ui.origin.as_ref().unwrap(), spec, placement)
                .code
                .as_deref(),
            Some("stale_revision")
        );
        assert!(
            handle
                .action(
                    "select_targets",
                    json!({"targets":[{"kind":"shape","id":1}],"change":"replace"}),
                    false
                )
                .ok
        );
        let mut ui = registered(&handle);
        assert!(
            handle
                .action(
                    "select_targets",
                    json!({"targets":[],"change":"replace"}),
                    false
                )
                .ok
        );
        let (spec, placement) = ui.candidate().unwrap();
        assert_eq!(
            commit_registered(&handle, ui.origin.as_ref().unwrap(), spec, placement)
                .code
                .as_deref(),
            Some("selection_changed")
        );
        assert_eq!(handle.document_snapshot().0.shapes.len(), 1);
        let origin = ui.cancel().unwrap();
        handle
            .set_text_edit_pending(
                false,
                &origin.document_id,
                origin.revision,
                origin.selection_epoch,
            )
            .unwrap();
        assert_ne!(
            handle
                .action("prepare_job", guard_probe("prepare_job"), false)
                .code
                .as_deref(),
            Some("unfinished_text")
        );
    }
}
