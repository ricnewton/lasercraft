//! The layer list's view model: layers in run order with their operation,
//! power and speed, which one the selection is, and the first free colour
//! for "+ New layer".
use lasercraft_model::{
    composition::{SelectionTarget, resolve_targets},
    layers::{CutListRow, LAYER_COUNT},
    material_context::VectorOperation,
    model::Document,
};
use std::collections::HashSet;

/// One layer as drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct LayerRow {
    pub layer: u8,
    pub operation: VectorOperation,
    /// The active operation's main settings, such as "50% · 75 mm/s".
    pub summary: String,
    pub output: bool,
    /// The selection is exactly this layer's objects.
    pub selected: bool,
    /// Run-order positions the up and down arrows move it to, if any.
    pub up: Option<usize>,
    pub down: Option<usize>,
}

/// The layer list as drawn.
#[derive(Clone, Debug, PartialEq)]
pub struct LayersView {
    pub rows: Vec<LayerRow>,
    /// The first colour no layer uses.
    pub free: Option<u8>,
    /// "+ New layer" can put the selection on `free`.
    pub can_add: bool,
}

/// Power and speed of a layer's active operation; pressure and speed for Foil.
pub fn summary(row: &CutListRow) -> String {
    let s = &row.settings;
    let (power, speed) = match s.active_operation {
        VectorOperation::Score => (s.score.settings.power_percent, s.score.settings.speed_mm_s),
        VectorOperation::Cut => (s.cut.settings.power_percent, s.cut.settings.speed_mm_s),
        VectorOperation::Fill => (s.fill.settings.power_percent, s.fill.settings.speed_mm_s),
        VectorOperation::Info => return "Not sent to the laser".into(),
        VectorOperation::Foil => {
            let foil = &s.foil.settings;
            return format!("{} g · {:.0} mm/s", foil.pressure_g, foil.speed_mm_s);
        }
    };
    format!("{power:.0}% · {speed:.0} mm/s")
}

/// The selection's layer when all of it is on one.
pub fn selection_layer(document: &Document, targets: &[SelectionTarget]) -> Option<u8> {
    let layers: HashSet<_> = resolve_targets(document, targets)
        .unwrap_or_default()
        .iter()
        .filter_map(|id| document.vector_assignment(*id).ok())
        .map(|a| a.layer)
        .collect();
    (layers.len() == 1)
        .then(|| layers.into_iter().next())
        .flatten()
}

/// The objects that follow a layer's settings, as selection targets, so
/// editing them edits the layer and leaves objects with their own settings
/// alone. A layer of only such objects gives all of them.
pub fn layer_targets(document: &Document, layer: u8) -> Vec<SelectionTarget> {
    let on_layer = || {
        document
            .processing_settings
            .iter()
            .filter(move |a| a.layer == layer)
    };
    let followers: Vec<_> = on_layer()
        .filter(|a| a.follow_layer)
        .map(|a| SelectionTarget::Shape { id: a.shape_id })
        .collect();
    if followers.is_empty() {
        on_layer()
            .map(|a| SelectionTarget::Shape { id: a.shape_id })
            .collect()
    } else {
        followers
    }
}

/// The layer whose objects are exactly the selection.
pub fn selected_layer(document: &Document, targets: &[SelectionTarget]) -> Option<u8> {
    let layer = selection_layer(document, targets)?;
    let mut on_layer = layer_targets(document, layer);
    let mut selected: Vec<_> = resolve_targets(document, targets)
        .unwrap_or_default()
        .into_iter()
        .map(|id| SelectionTarget::Shape { id })
        .collect();
    on_layer.sort_by_key(|t| format!("{t:?}"));
    selected.sort_by_key(|t| format!("{t:?}"));
    (on_layer == selected).then_some(layer)
}

/// The layer list for `document` with `targets` selected.
pub fn view(document: &Document, targets: &[SelectionTarget]) -> LayersView {
    let list = document.cut_list();
    let count = list.len();
    let free = (1..=LAYER_COUNT).find(|layer| list.iter().all(|row| row.layer != *layer));
    let selected = selected_layer(document, targets);
    let rows = list
        .iter()
        .enumerate()
        .map(|(index, row)| LayerRow {
            layer: row.layer,
            operation: row.settings.active_operation,
            summary: summary(row),
            output: row.output,
            selected: selected == Some(row.layer),
            up: index.checked_sub(1),
            down: (index + 1 < count).then_some(index + 1),
        })
        .collect();
    LayersView {
        rows,
        free,
        can_add: free.is_some() && !targets.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lasercraft_model::{material_context::VectorAssignment, model::Shape};

    fn document() -> (Document, [u64; 3]) {
        let mut doc = Document::default();
        let mut ids = [0; 3];
        for (i, id) in ids.iter_mut().enumerate() {
            *id = doc.next_id().unwrap();
            doc.shapes.push(Shape::Rectangle {
                reflection: Default::default(),
                corners: Default::default(),
                transform: Default::default(),
                id: *id,
                x: 10. + 20. * i as f64,
                y: 10.,
                width: 10.,
                height: 10.,
            });
            let mut assignment = VectorAssignment::defaults(*id);
            if i == 2 {
                assignment.layer = 2;
                assignment.active_operation = VectorOperation::Cut;
            }
            doc.processing_settings.push(assignment);
        }
        (doc, ids)
    }

    #[test]
    fn layers_list_in_run_order_with_the_selected_layer_and_a_free_colour() {
        let (doc, [a, b, c]) = document();
        let shape = |id| SelectionTarget::Shape { id };
        let view = view(&doc, &[shape(a), shape(b)]);
        assert_eq!(
            view.rows.iter().map(|r| r.layer).collect::<Vec<_>>(),
            [1, 2]
        );
        assert!(view.rows[0].selected && !view.rows[1].selected);
        assert_eq!((view.rows[0].up, view.rows[0].down), (None, Some(1)));
        assert_eq!((view.rows[1].up, view.rows[1].down), (Some(0), None));
        assert_eq!(view.rows[1].operation, VectorOperation::Cut);
        assert_eq!((view.free, view.can_add), (Some(3), true));

        // Part of a layer is not the layer; nothing selected can't add one.
        assert_eq!(selected_layer(&doc, &[shape(a)]), None);
        assert_eq!(selection_layer(&doc, &[shape(a)]), Some(1));
        assert_eq!(selection_layer(&doc, &[shape(a), shape(c)]), None);
        let none = super::view(&doc, &[]);
        assert!(!none.can_add && none.rows.iter().all(|r| !r.selected));
        assert_eq!(layer_targets(&doc, 2), [shape(c)]);
    }
}
