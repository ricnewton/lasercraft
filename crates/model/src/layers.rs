//! Layers (the cut list). Every vector object is on one of 16 colours, and each
//! colour in use is a layer with its own settings and Output switch. Objects
//! follow their layer's settings unless they have their own (a per-object
//! override). The order of `Document::layers` is the order the job runs in.
use crate::material_context::{
    FillSettingsPatch, ProfileOrigin, VectorAssignment, VectorOperation,
};
use crate::model::{Document, DocumentError, ProcessSettingsPatch};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

pub const LAYER_COUNT: u8 = 16;
pub const DEFAULT_LAYER: u8 = 1;
/// The 16 layer colours, numbered 1-16 as in Studio's Move to menu. Studio's
/// colour 3 (#FF7F56) and 10 (#00BEFE) are recorded from Studio; the rest are
/// Lasercraft's own, distinct on the white canvas and clear of each other.
pub const LAYER_COLOURS: [u32; 16] = [
    0x000000, 0xe5322d, 0xff7f56, 0xf5a623, 0xc9a800, 0x00c715, 0x0b7a3e, 0x00a3a3, 0x1a237e,
    0x00befe, 0x6a3fd9, 0xc23fd9, 0xe0409a, 0x8b5a2b, 0x7a7a7a, 0x6b8e23,
];

pub(crate) fn default_layer() -> u8 {
    DEFAULT_LAYER
}
pub(crate) fn is_default_layer(layer: &u8) -> bool {
    *layer == DEFAULT_LAYER
}
pub(crate) fn yes() -> bool {
    true
}
pub(crate) fn is_yes(value: &bool) -> bool {
    *value
}

/// The 0xRRGGBB colour of a layer number (1-16).
pub fn colour(layer: u8) -> u32 {
    LAYER_COLOURS[usize::from(layer.clamp(1, LAYER_COUNT)) - 1]
}

/// Layers for the colours of a multicolour import, in first-seen order: each
/// colour takes the nearest layer colour not in `used` and not already taken.
/// Once no layer is free, a colour shares the nearest layer, and `overflow`
/// reports it. One colour (or none) maps to nothing:
/// a single-colour import stays on the default layer.
pub fn layers_for_colours(colours: &[u32], used: &HashSet<u8>) -> (HashMap<u32, u8>, bool) {
    let mut distinct: Vec<u32> = Vec::new();
    for colour in colours {
        if !distinct.contains(colour) {
            distinct.push(*colour);
        }
    }
    let mut map = HashMap::new();
    if distinct.len() < 2 {
        return (map, false);
    }
    let distance = |a: u32, b: u32| {
        [16, 8, 0]
            .into_iter()
            .map(|shift| {
                let d = i64::from((a >> shift) & 0xff) - i64::from((b >> shift) & 0xff);
                d * d
            })
            .sum::<i64>()
    };
    let nearest = |c: u32, layers: &mut dyn Iterator<Item = u8>| {
        layers.min_by_key(|layer| distance(c, colour(*layer)))
    };
    let mut overflow = false;
    for c in distinct {
        let taken: HashSet<u8> = map.values().copied().collect();
        let free = nearest(
            c,
            &mut (1..=LAYER_COUNT).filter(|l| !used.contains(l) && !taken.contains(l)),
        );
        let layer = free.or_else(|| {
            overflow = true;
            // No layer is free: share the nearest layer of all.
            nearest(c, &mut (1..=LAYER_COUNT))
        });
        if let Some(layer) = layer {
            map.insert(c, layer);
        }
    }
    (map, overflow)
}

pub fn validate_layer_number(layer: u8) -> Result<(), DocumentError> {
    if (1..=LAYER_COUNT).contains(&layer) {
        Ok(())
    } else {
        Err("Layer must be a colour number from 1 to 16".into())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layer {
    /// Colour number 1-16.
    pub layer: u8,
    /// Whether the layer's objects go out with the job.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub output: bool,
    /// The settings following objects take; `shape_id` is 0.
    pub settings: VectorAssignment,
}

impl Layer {
    fn new(layer: u8, settings: &VectorAssignment) -> Self {
        let mut settings = settings.clone();
        settings.shape_id = 0;
        settings.layer = layer;
        settings.follow_layer = true;
        Self {
            layer,
            output: true,
            settings,
        }
    }
}

/// One row of the cut list, in output order.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct CutListRow {
    pub layer: u8,
    /// `#RRGGBB`.
    pub colour: String,
    pub output: bool,
    pub settings: VectorAssignment,
    pub objects: usize,
    /// Objects on the layer with their own settings.
    pub own_settings: usize,
}

/// A change to one layer; omitted fields keep the layer's values.
#[derive(Clone, Debug, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayerEdit {
    /// The layer's colour number, 1-16.
    #[schemars(range(min = 1, max = 16))]
    pub layer: u8,
    /// Whether the layer's objects go out with the job.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<bool>,
    /// The layer's operation: score, fill (Engrave), cut, foil (hot foil pen)
    /// or info (notes that never reach the laser).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<VectorOperation>,
    /// Score power, speed or passes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<ProcessSettingsPatch>,
    /// Cut power, speed, passes, kerf offset, overcut or tabs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<ProcessSettingsPatch>,
    /// Engrave (Fill) settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fill: Option<FillSettingsPatch>,
    /// Hot foil pen settings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foil: Option<crate::material_context::FoilSettingsPatch>,
}

impl LayerEdit {
    /// Apply to the layer; the following objects then take its settings.
    pub fn apply(&self, document: &mut Document) -> Result<(), DocumentError> {
        let layer = self.layer;
        if self.output.is_none()
            && self.operation.is_none()
            && self.score.is_none()
            && self.cut.is_none()
            && self.fill.is_none()
            && self.foil.is_none()
        {
            return Err("Nothing to change on the layer".into());
        }
        let entry = document
            .layers
            .iter_mut()
            .find(|entry| entry.layer == layer)
            .ok_or("No objects are on that layer")?;
        if let Some(output) = self.output {
            entry.output = output;
        }
        let s = &mut entry.settings;
        if let Some(operation) = self.operation {
            s.active_operation = operation;
        }
        for (patch, profile) in [(self.score, &mut s.score), (self.cut, &mut s.cut)] {
            if let Some(patch) = patch {
                let settings = patch.apply(profile.settings)?;
                if settings != profile.settings {
                    profile.settings = settings;
                    profile.origin = ProfileOrigin::Custom;
                }
            }
        }
        if let Some(patch) = &self.fill {
            let settings = patch.apply(s.fill.settings.clone())?;
            if settings != s.fill.settings {
                s.fill.settings = settings;
                s.fill.origin = ProfileOrigin::Custom;
            }
        }
        if let Some(patch) = &self.foil {
            let settings = patch.apply(s.foil.settings)?;
            if settings != s.foil.settings {
                s.foil.settings = settings;
                s.foil.origin = ProfileOrigin::Custom;
            }
        }
        s.validate()?;
        let settings = s.clone();
        for a in &mut document.processing_settings {
            if a.layer == layer && a.follow_layer {
                a.take_settings(&settings);
            }
        }
        Ok(())
    }
}

/// Move a layer to `position` (0 = first) in the cut list.
pub fn move_layer(
    document: &mut Document,
    layer: u8,
    position: usize,
) -> Result<(), DocumentError> {
    let from = document
        .layers
        .iter()
        .position(|entry| entry.layer == layer)
        .ok_or("No objects are on that layer")?;
    if position >= document.layers.len() {
        return Err("The cut list is shorter than that position".into());
    }
    let entry = document.layers.remove(from);
    document.layers.insert(position, entry);
    Ok(())
}

impl VectorAssignment {
    /// Same operation and profiles; the shape and layer are not compared.
    pub fn same_settings(&self, other: &Self) -> bool {
        self.active_operation == other.active_operation
            && self.score == other.score
            && self.fill == other.fill
            && self.cut == other.cut
            && self.foil == other.foil
    }
    pub fn take_settings(&mut self, from: &Self) {
        self.active_operation = from.active_operation;
        self.score = from.score.clone();
        self.fill = from.fill.clone();
        self.cut = from.cut.clone();
        self.foil = from.foil.clone();
    }
}

impl Document {
    pub fn layer(&self, layer: u8) -> Option<&Layer> {
        self.layers.iter().find(|entry| entry.layer == layer)
    }
    /// Place in the output order: listed layers first, the rest by number.
    pub fn layer_rank(&self, layer: u8) -> usize {
        self.layers
            .iter()
            .position(|entry| entry.layer == layer)
            .unwrap_or(self.layers.len() + usize::from(layer.saturating_sub(1)))
    }
    pub fn layer_output(&self, layer: u8) -> bool {
        self.layer(layer).is_none_or(|entry| entry.output)
    }
    /// The layer of each vector shape.
    pub fn shape_layers(&self) -> HashMap<u64, u8> {
        self.processing_settings
            .iter()
            .map(|a| (a.shape_id, a.layer))
            .collect()
    }
    /// The output rank of each vector shape; images share the first layer's.
    pub fn output_rank(&self) -> impl Fn(u64) -> usize + '_ {
        let layers = self.shape_layers();
        move |id| layers.get(&id).map_or(0, |layer| self.layer_rank(*layer))
    }
    /// The layers in use, in output order.
    pub fn cut_list(&self) -> Vec<CutListRow> {
        let mut rows: Vec<CutListRow> = Vec::new();
        for a in &self.processing_settings {
            let row = match rows.iter().position(|row| row.layer == a.layer) {
                Some(index) => &mut rows[index],
                None => {
                    rows.push(CutListRow {
                        layer: a.layer,
                        colour: format!("#{:06X}", colour(a.layer)),
                        output: self.layer_output(a.layer),
                        settings: self.layer(a.layer).map_or_else(
                            || Layer::new(a.layer, a).settings,
                            |entry| entry.settings.clone(),
                        ),
                        objects: 0,
                        own_settings: 0,
                    });
                    rows.last_mut().expect("just pushed")
                }
            };
            row.objects += 1;
            row.own_settings += usize::from(!a.follow_layer || !a.same_settings(&row.settings));
        }
        rows.sort_by_key(|row| self.layer_rank(row.layer));
        rows
    }
    pub(crate) fn validate_layers(&self) -> Result<(), DocumentError> {
        let mut seen = HashSet::new();
        for entry in &self.layers {
            validate_layer_number(entry.layer)?;
            if !seen.insert(entry.layer) || entry.settings.shape_id != 0 {
                return Err("Layers must be listed once each".into());
            }
            entry.settings.validate()?;
        }
        Ok(())
    }

    /// Bring the layers in line with an edit from `prev` to `self`:
    /// - when every object that followed a layer was changed the same way,
    ///   the layer takes the new settings;
    /// - an object that followed its layer and was changed on its own keeps
    ///   its settings as an override;
    /// - a new follower (added, pasted) joins the layer with its settings, or
    ///   keeps its own settings on its layer;
    /// - followers then share their layer's settings, every colour in use has
    ///   a layer and unused layers are dropped.
    ///
    /// A document that has never used layers (everything on layer 1, none
    /// listed) is left alone until a layer command lists its layers.
    pub fn sync_layers(&mut self, prev: &Document) {
        if !self.layers.is_empty()
            || self
                .processing_settings
                .iter()
                .any(|a| a.layer != DEFAULT_LAYER || !a.follow_layer)
        {
            self.sync(prev.followers());
        }
    }
    /// List the layers in use as they are: objects that differ from their
    /// layer keep their settings, so nothing changes for the job.
    pub fn list_layers(&mut self) {
        self.sync(self.followers());
    }
    fn followers(&self) -> HashSet<(u64, u8)> {
        self.processing_settings
            .iter()
            .filter(|a| a.follow_layer)
            .map(|a| (a.shape_id, a.layer))
            .collect()
    }
    fn sync(&mut self, followed: HashSet<(u64, u8)>) {
        for entry in &mut self.layers {
            let mut kept = self.processing_settings.iter().filter(|a| {
                a.follow_layer
                    && a.layer == entry.layer
                    && followed.contains(&(a.shape_id, a.layer))
            });
            if let Some(first) = kept.next()
                && !first.same_settings(&entry.settings)
                && kept.all(|a| a.same_settings(first))
            {
                entry.settings.take_settings(first);
            }
        }
        for a in &mut self.processing_settings {
            if !a.follow_layer {
                continue;
            }
            match self.layers.iter().position(|entry| entry.layer == a.layer) {
                None => self.layers.push(Layer::new(a.layer, a)),
                Some(j) if self.layers[j].settings.same_settings(a) => {}
                // A new follower joins the layer that has its settings.
                Some(_) if !followed.contains(&(a.shape_id, a.layer)) => {
                    match self.layers.iter().find(|e| e.settings.same_settings(a)) {
                        Some(entry) => a.layer = entry.layer,
                        None => a.follow_layer = false,
                    }
                }
                Some(_) => a.follow_layer = false,
            }
        }
        for a in &self.processing_settings {
            if !self.layers.iter().any(|entry| entry.layer == a.layer) {
                self.layers.push(Layer::new(a.layer, a));
            }
        }
        let used: HashSet<u8> = self.processing_settings.iter().map(|a| a.layer).collect();
        self.layers.retain(|entry| used.contains(&entry.layer));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_colours_take_the_nearest_free_layers() {
        let none = HashSet::new();
        // One colour stays on the default layer.
        assert!(
            layers_for_colours(&[0xff0000, 0xff0000], &none)
                .0
                .is_empty()
        );
        let (map, overflow) = layers_for_colours(&[0x000000, 0xff0000, 0x0000ff], &none);
        assert!(!overflow);
        assert_eq!(map[&0x000000], 1);
        assert_eq!(map[&0xff0000], 2);
        assert_eq!(map[&0x0000ff], 11);
        // A used layer is skipped: black goes to the next nearest (navy 9).
        let (map, _) = layers_for_colours(&[0x000000, 0xff0000], &HashSet::from([1]));
        assert_eq!(map[&0x000000], 9);
        // Seventeen colours: the last joins the nearest layer already taken.
        let colours: Vec<u32> = (0..17).map(|i| i * 0x0f0f0f).collect();
        let (map, overflow) = layers_for_colours(&colours, &none);
        assert!(overflow);
        assert_eq!(map.len(), 17);
        assert_eq!(map.values().copied().collect::<HashSet<_>>().len(), 16);
        // Every layer already in use: colours still separate, with a warning.
        let all: HashSet<u8> = (1..=LAYER_COUNT).collect();
        let (map, overflow) = layers_for_colours(&[0x000000, 0xff0000], &all);
        assert!(overflow);
        assert_eq!((map[&0x000000], map[&0xff0000]), (1, 2));
    }

    fn doc(ops: &[VectorOperation]) -> Document {
        let mut d = Document::default();
        for (i, op) in ops.iter().enumerate() {
            let mut a = VectorAssignment::defaults(i as u64 + 1);
            a.active_operation = *op;
            d.processing_settings.push(a);
        }
        d
    }

    #[test]
    fn new_objects_join_the_layer_with_their_settings_or_keep_their_own() {
        use VectorOperation::*;
        let mut d = doc(&[Score, Score]);
        d.list_layers();
        d.layers.push(Layer::new(5, &{
            let mut cut = VectorAssignment::defaults(0);
            cut.active_operation = Cut;
            cut
        }));
        let prev = d.clone();
        let mut added = doc(&[Score, Score, Cut, Fill]);
        added.layers = d.layers.clone();
        added.sync_layers(&prev);
        let placed: Vec<_> = added
            .processing_settings
            .iter()
            .map(|a| (a.layer, a.follow_layer))
            .collect();
        assert_eq!(placed, [(1, true), (1, true), (5, true), (1, false)]);
        let rows = added.cut_list();
        assert_eq!(
            (rows[0].objects, rows[0].own_settings, rows[1].objects),
            (3, 1, 1)
        );
        assert_eq!(rows[1].colour, "#C9A800");
    }

    #[test]
    fn editing_one_follower_is_an_override_and_editing_all_edits_the_layer() {
        use VectorOperation::*;
        let mut d = doc(&[Score, Score]);
        d.list_layers();
        let prev = d.clone();
        d.processing_settings[0].score.settings.power_percent = 50.;
        d.sync_layers(&prev);
        assert!(!d.processing_settings[0].follow_layer);
        assert!(d.processing_settings[1].follow_layer);
        assert_eq!(d.cut_list()[0].own_settings, 1);
        let prev = d.clone();
        d.processing_settings[1].active_operation = Cut;
        d.sync_layers(&prev);
        assert!(d.processing_settings[1].follow_layer);
        assert_eq!(d.layers[0].settings.active_operation, Cut);
    }

    #[test]
    fn unused_layers_are_dropped_and_rank_follows_the_list() {
        use VectorOperation::*;
        let mut d = doc(&[Score, Cut]);
        d.processing_settings[1].layer = 2;
        d.sync_layers(&Document::default());
        assert_eq!(d.layers[1].settings.active_operation, Cut);
        d.layers.reverse();
        assert_eq!(d.layer_rank(2), 0);
        {
            let rank = d.output_rank();
            assert!(rank(2) < rank(1));
        }
        let prev = d.clone();
        d.processing_settings.remove(1);
        d.sync_layers(&prev);
        assert_eq!(d.layers.len(), 1);
        assert!(validate_layer_number(0).is_err() && validate_layer_number(17).is_err());
    }
}
