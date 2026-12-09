//! The docking layout: which panels sit in which dock, how they are tabbed
//! and split, how big each dock is, and which panels float over the canvas.
//!
//! A layout is a plain value. Every edit goes through a method here and ends
//! with [`PanelLayout::normalize`], so a layout is always self-consistent:
//! every registered panel appears exactly once, only in a dock it allows, no
//! group is empty and every size is in range. That makes the saved form
//! canonical and lets the CLI, MCP and the GUI share one set of edits.
use crate::panels::{Dock, Panel};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Panels shown as tabs in one slot of a dock. The active tab is shown.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Group {
    pub panels: Vec<Panel>,
    /// Index into `panels` of the tab shown.
    #[serde(default)]
    pub active: usize,
    /// Share of the dock's length this group takes, relative to the other
    /// groups of the dock.
    #[serde(default = "one")]
    pub weight: f32,
}

fn one() -> f32 {
    1.
}

impl Group {
    pub fn new(panels: impl IntoIterator<Item = Panel>) -> Self {
        Self {
            panels: panels.into_iter().collect(),
            active: 0,
            weight: 1.,
        }
    }
    fn with_weight(mut self, weight: f32) -> Self {
        self.weight = weight;
        self
    }
}

/// One dock: its groups split along the dock (top to bottom in a side dock,
/// left to right in the bottom dock) and its size across (width of a side
/// dock, height of the bottom dock).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DockLayout {
    #[serde(default)]
    pub groups: Vec<Group>,
    pub size: f32,
    /// Collapsed docks keep their panels but take no room.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub collapsed: bool,
}

impl DockLayout {
    fn new(size: f32, groups: impl IntoIterator<Item = Group>) -> Self {
        Self {
            groups: groups.into_iter().collect(),
            size,
            collapsed: false,
        }
    }
}

/// A panel floating over the canvas, in pixels from the canvas area's top
/// left corner, or, with `window`, in an operating-system window of its own
/// (`x` and `y` are then unused; the window manager places it).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Floating {
    pub panel: Panel,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub window: bool,
}

/// Where a moved panel goes.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case", tag = "kind", deny_unknown_fields)]
pub enum Target {
    /// A tab in group `group` of `dock`, or a new group when the dock has
    /// fewer groups.
    Tab { dock: Dock, group: usize },
    /// A new group of its own, inserted before group `index` of `dock` (at
    /// the end when `index` is past the last group).
    Split { dock: Dock, index: usize },
    /// Floating over the canvas.
    Float {
        x: f32,
        y: f32,
        #[serde(default)]
        width: Option<f32>,
        #[serde(default)]
        height: Option<f32>,
    },
    /// In a window of its own.
    Window {
        #[serde(default)]
        width: Option<f32>,
        #[serde(default)]
        height: Option<f32>,
    },
}

/// Where a panel is now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Docked {
        dock: Dock,
        group: usize,
        tab: usize,
    },
    Floating(usize),
}

/// A toolbar that can be docked or float.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Toolbar {
    /// The drawing tools: select, text, shapes, measure and the rest.
    Tools,
    /// Transform, arrange and per-kind tools for the selection.
    Selection,
}

impl Toolbar {
    pub const ALL: [Toolbar; 2] = [Toolbar::Tools, Toolbar::Selection];
    pub fn title(self) -> &'static str {
        match self {
            Toolbar::Tools => "Tools",
            Toolbar::Selection => "Selection toolbar",
        }
    }
}

/// Where a toolbar sits: in a strip along the top of the window, down the
/// left or right edge, or floating over the top of the canvas.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ToolbarPlace {
    Top,
    Left,
    Right,
    Float,
}

/// Where each toolbar sits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Toolbars {
    #[serde(default = "tools_default")]
    pub tools: ToolbarPlace,
    #[serde(default = "selection_default")]
    pub selection: ToolbarPlace,
    /// Project tabs share the menu bar's row instead of a row of their own.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tabs_beside_menus: bool,
}

fn tools_default() -> ToolbarPlace {
    ToolbarPlace::Left
}
fn selection_default() -> ToolbarPlace {
    ToolbarPlace::Top
}

impl Default for Toolbars {
    /// Tools down the left edge, the selection toolbar docked at the top.
    fn default() -> Self {
        Self {
            tools: tools_default(),
            selection: selection_default(),
            tabs_beside_menus: false,
        }
    }
}

impl Toolbars {
    pub fn get(&self, toolbar: Toolbar) -> ToolbarPlace {
        match toolbar {
            Toolbar::Tools => self.tools,
            Toolbar::Selection => self.selection,
        }
    }
    pub fn set(&mut self, toolbar: Toolbar, place: ToolbarPlace) {
        match toolbar {
            Toolbar::Tools => self.tools = place,
            Toolbar::Selection => self.selection = place,
        }
    }
    /// The toolbars in a place, tools first.
    pub fn at(&self, place: ToolbarPlace) -> impl Iterator<Item = Toolbar> + '_ {
        Toolbar::ALL
            .into_iter()
            .filter(move |toolbar| self.get(*toolbar) == place)
    }
}

/// Widest a side dock may grow and tallest the bottom dock may grow.
pub const MAX_DOCK_SIZE: f32 = 640.;
/// Smallest share a group can be dragged down to.
const MIN_WEIGHT: f32 = 0.1;
/// Height of a panel window that was never sized.
pub const WINDOW_HEIGHT: f32 = 560.;
/// Size of a floating panel that was never sized.
pub const FLOAT_WIDTH: f32 = 280.;
pub const FLOAT_HEIGHT: f32 = 360.;
const MIN_FLOAT: f32 = 120.;

/// The whole layout. Saved in app preferences as `panel_layout`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields, try_from = "LayoutWire")]
pub struct PanelLayout {
    pub left: DockLayout,
    pub right: DockLayout,
    pub bottom: DockLayout,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub floating: Vec<Floating>,
    /// Closed panels. They keep their place and come back there.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden: BTreeSet<Panel>,
    #[serde(default)]
    pub toolbars: Toolbars,
}

/// The saved form before normalizing. Every field may be left out, so `{}`
/// is the default layout and `{"hidden":["history"]}` hides one panel.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct LayoutWire {
    #[serde(default)]
    left: Option<DockLayout>,
    #[serde(default)]
    right: Option<DockLayout>,
    #[serde(default)]
    bottom: Option<DockLayout>,
    #[serde(default)]
    floating: Vec<Floating>,
    #[serde(default)]
    hidden: BTreeSet<Panel>,
    #[serde(default)]
    toolbars: Toolbars,
}

impl TryFrom<LayoutWire> for PanelLayout {
    type Error = String;
    fn try_from(wire: LayoutWire) -> Result<Self, String> {
        let default = PanelLayout::default();
        let mut layout = PanelLayout {
            left: wire.left.unwrap_or(default.left),
            right: wire.right.unwrap_or(default.right),
            bottom: wire.bottom.unwrap_or(default.bottom),
            floating: wire.floating,
            hidden: wire.hidden,
            toolbars: wire.toolbars,
        };
        for size in [&layout.left.size, &layout.right.size, &layout.bottom.size] {
            if !size.is_finite() {
                return Err("dock sizes must be finite numbers".into());
            }
        }
        layout.normalize();
        Ok(layout)
    }
}

/// A ready-made layout.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    /// Objects above History on the left, Properties on the right, the
    /// selection toolbar docked at the top: close to xTool Studio.
    Default,
    /// For small windows such as 1100×740: Objects and History share one
    /// narrow tab group, Properties is narrower and the project tabs sit
    /// beside the menus.
    Compact,
    /// For big screens: wider docks, and the tools in the top strip beside
    /// the selection toolbar.
    Wide,
}

impl Preset {
    pub const ALL: [Preset; 3] = [Preset::Default, Preset::Compact, Preset::Wide];
    pub fn layout(self) -> PanelLayout {
        let mut layout = PanelLayout::default();
        match self {
            Preset::Default => {}
            Preset::Compact => {
                layout.left = DockLayout::new(190., [Group::new([Panel::Objects, Panel::History])]);
                layout.right.size = 260.;
                layout.toolbars.tabs_beside_menus = true;
            }
            Preset::Wide => {
                layout.left.size = 280.;
                layout.right.size = 340.;
                layout.toolbars.tools = ToolbarPlace::Top;
            }
        }
        layout.normalize();
        layout
    }
}

impl Default for PanelLayout {
    /// Objects above History on the left, Properties on the right, close to
    /// xTool Studio's arrangement.
    fn default() -> Self {
        let mut layout = Self {
            left: DockLayout::new(
                Panel::Objects.spec().default_size,
                [
                    Group::new([Panel::Objects]).with_weight(3.),
                    Group::new([Panel::History]),
                ],
            ),
            right: DockLayout::new(
                Panel::Properties.spec().default_size,
                [Group::new([Panel::Properties])],
            ),
            bottom: DockLayout::new(200., []),
            floating: Vec::new(),
            hidden: BTreeSet::new(),
            toolbars: Toolbars::default(),
        };
        layout.normalize();
        layout
    }
}

impl PanelLayout {
    pub fn dock(&self, dock: Dock) -> &DockLayout {
        match dock {
            Dock::Left => &self.left,
            Dock::Right => &self.right,
            Dock::Bottom => &self.bottom,
        }
    }
    pub fn dock_mut(&mut self, dock: Dock) -> &mut DockLayout {
        match dock {
            Dock::Left => &mut self.left,
            Dock::Right => &mut self.right,
            Dock::Bottom => &mut self.bottom,
        }
    }

    pub fn place(&self, panel: Panel) -> Option<Place> {
        for dock in Dock::ALL {
            for (group, g) in self.dock(dock).groups.iter().enumerate() {
                if let Some(tab) = g.panels.iter().position(|p| *p == panel) {
                    return Some(Place::Docked { dock, group, tab });
                }
            }
        }
        self.floating
            .iter()
            .position(|f| f.panel == panel)
            .map(Place::Floating)
    }

    /// The dock a panel sits in, if it is docked.
    pub fn dock_of(&self, panel: Panel) -> Option<Dock> {
        match self.place(panel)? {
            Place::Docked { dock, .. } => Some(dock),
            Place::Floating(_) => None,
        }
    }

    /// Shown somewhere: not closed and not in a collapsed dock.
    pub fn is_open(&self, panel: Panel) -> bool {
        !self.hidden.contains(&panel)
            && match self.place(panel) {
                Some(Place::Docked { dock, .. }) => !self.dock(dock).collapsed,
                Some(Place::Floating(_)) => true,
                None => false,
            }
    }

    /// Open and the shown tab of its group (a floating panel is always shown).
    pub fn is_visible(&self, panel: Panel) -> bool {
        self.is_open(panel)
            && match self.place(panel) {
                Some(Place::Docked { dock, group, .. }) => {
                    self.shown_tab(dock, group) == Some(panel)
                }
                _ => true,
            }
    }

    /// The open panels of a group, in tab order.
    pub fn open_tabs(&self, dock: Dock, group: usize) -> Vec<Panel> {
        self.dock(dock)
            .groups
            .get(group)
            .map(|g| {
                g.panels
                    .iter()
                    .copied()
                    .filter(|p| !self.hidden.contains(p))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The tab a group shows: its active tab, or the first open one when the
    /// active tab is closed.
    pub fn shown_tab(&self, dock: Dock, group: usize) -> Option<Panel> {
        let g = self.dock(dock).groups.get(group)?;
        g.panels
            .get(g.active)
            .filter(|p| !self.hidden.contains(p))
            .copied()
            .or_else(|| self.open_tabs(dock, group).first().copied())
    }

    /// Groups of a dock that have an open panel, with their indices.
    pub fn shown_groups(&self, dock: Dock) -> Vec<usize> {
        if self.dock(dock).collapsed {
            return Vec::new();
        }
        (0..self.dock(dock).groups.len())
            .filter(|group| self.shown_tab(dock, *group).is_some())
            .collect()
    }

    /// Room a dock takes across: its size, or nothing when it shows no panel.
    pub fn extent(&self, dock: Dock) -> f32 {
        if self.shown_groups(dock).is_empty() {
            0.
        } else {
            self.dock(dock).size
        }
    }

    /// Room each dock takes when docks and canvas share `width` by `height`
    /// pixels: a canvas at least `min_canvas` square is kept, shrinking the
    /// side docks together and the bottom dock as needed, so a dock widened
    /// in a big window never squeezes the canvas out of a small one.
    pub fn fitted_extents(&self, width: f32, height: f32, min_canvas: f32) -> [f32; 3] {
        let (left, right) = (self.extent(Dock::Left), self.extent(Dock::Right));
        let room = (width - min_canvas).max(0.);
        let scale = if left + right > room {
            room / (left + right)
        } else {
            1.
        };
        let bottom = self.extent(Dock::Bottom).min((height - min_canvas).max(0.));
        [left * scale, right * scale, bottom]
    }

    /// Shows or closes a panel. Showing one also expands its dock and makes
    /// it the shown tab of its group.
    pub fn set_open(&mut self, panel: Panel, open: bool) {
        if open {
            self.hidden.remove(&panel);
            self.activate(panel);
        } else {
            self.hidden.insert(panel);
        }
        self.normalize();
    }

    /// What the activity bar does: a panel already in view closes, any other
    /// opens and comes to the front.
    pub fn toggle(&mut self, panel: Panel) {
        let visible = self.is_visible(panel);
        self.set_open(panel, !visible);
    }

    /// Makes `panel` the shown tab of its group and expands its dock.
    pub fn activate(&mut self, panel: Panel) {
        if let Some(Place::Docked { dock, group, tab }) = self.place(panel) {
            let d = self.dock_mut(dock);
            d.collapsed = false;
            d.groups[group].active = tab;
        }
    }

    pub fn set_collapsed(&mut self, dock: Dock, collapsed: bool) {
        self.dock_mut(dock).collapsed = collapsed;
    }

    /// Moves a panel. A dock the panel does not allow refuses the move.
    pub fn move_panel(&mut self, panel: Panel, target: Target) -> Result<(), String> {
        if let Target::Tab { dock, .. } | Target::Split { dock, .. } = target
            && !panel.allows(dock)
        {
            return Err(format!(
                "{} can't dock {}",
                panel.title(),
                match dock {
                    Dock::Left => "on the left",
                    Dock::Right => "on the right",
                    Dock::Bottom => "at the bottom",
                }
            ));
        }
        let size = match self.place(panel) {
            Some(Place::Floating(index)) => {
                let f = self.floating[index];
                Some((f.width, f.height))
            }
            _ => None,
        };
        // Leave an emptied group in place so the target's index still
        // points where it pointed; normalize drops it afterwards.
        self.remove(panel);
        match target {
            Target::Tab { dock, group } => {
                let groups = &mut self.dock_mut(dock).groups;
                match groups.get_mut(group) {
                    Some(g) => {
                        g.panels.push(panel);
                        g.active = g.panels.len() - 1;
                    }
                    None => groups.push(Group::new([panel])),
                }
            }
            Target::Split { dock, index } => {
                let groups = &mut self.dock_mut(dock).groups;
                let weight = if groups.is_empty() {
                    1.
                } else {
                    groups.iter().map(|g| g.weight).sum::<f32>() / groups.len() as f32
                };
                groups.insert(
                    index.min(groups.len()),
                    Group::new([panel]).with_weight(weight),
                );
            }
            Target::Float {
                x,
                y,
                width,
                height,
            } => {
                let (w, h) = size.unwrap_or((FLOAT_WIDTH, FLOAT_HEIGHT));
                self.floating.push(Floating {
                    panel,
                    x,
                    y,
                    width: width.unwrap_or(w),
                    height: height.unwrap_or(h),
                    window: false,
                });
            }
            Target::Window { width, height } => {
                let (w, h) =
                    size.unwrap_or((panel.spec().default_size.max(FLOAT_WIDTH), WINDOW_HEIGHT));
                self.floating.push(Floating {
                    panel,
                    x: 0.,
                    y: 0.,
                    width: width.unwrap_or(w),
                    height: height.unwrap_or(h),
                    window: true,
                });
            }
        }
        self.hidden.remove(&panel);
        if let Target::Tab { dock, .. } | Target::Split { dock, .. } = target {
            self.dock_mut(dock).collapsed = false;
        }
        self.normalize();
        Ok(())
    }

    fn remove(&mut self, panel: Panel) {
        for dock in Dock::ALL {
            for g in &mut self.dock_mut(dock).groups {
                if let Some(tab) = g.panels.iter().position(|p| *p == panel) {
                    g.panels.remove(tab);
                    if g.active > tab {
                        g.active -= 1;
                    }
                }
            }
        }
        self.floating.retain(|f| f.panel != panel);
    }

    /// Sets a dock's size across, kept between the smallest size its panels
    /// need and [`MAX_DOCK_SIZE`].
    pub fn resize_dock(&mut self, dock: Dock, size: f32) {
        if size.is_finite() {
            self.dock_mut(dock).size = size;
            self.normalize();
        }
    }

    /// Moves the divider between groups `first` and `second` of a dock (the
    /// next group shown after `first`) so that `first` takes `fraction` of
    /// the two groups' joint length.
    pub fn resize_split(&mut self, dock: Dock, first: usize, second: usize, fraction: f32) {
        let groups = &mut self.dock_mut(dock).groups;
        if first >= second || second >= groups.len() || !fraction.is_finite() {
            return;
        }
        let total = groups[first].weight + groups[second].weight;
        let fraction = fraction.clamp(MIN_WEIGHT, 1. - MIN_WEIGHT);
        groups[first].weight = total * fraction;
        groups[second].weight = total * (1. - fraction);
    }

    /// Open panels that have a window of their own.
    pub fn windowed(&self) -> impl Iterator<Item = Floating> + '_ {
        self.floating
            .iter()
            .filter(|f| f.window && !self.hidden.contains(&f.panel))
            .copied()
    }

    /// Moves and sizes a floating panel. Sizes have a floor so a panel can't
    /// be shrunk out of reach.
    pub fn set_float_bounds(&mut self, panel: Panel, x: f32, y: f32, width: f32, height: f32) {
        if let Some(f) = self.floating.iter_mut().find(|f| f.panel == panel)
            && [x, y, width, height].iter().all(|v| v.is_finite())
        {
            *f = Floating {
                x,
                y,
                width: width.max(MIN_FLOAT),
                height: height.max(MIN_FLOAT),
                ..*f
            };
        }
    }

    /// Puts each side dock's panels on the other side.
    pub fn swap_sides(&mut self) {
        std::mem::swap(&mut self.left, &mut self.right);
    }

    /// Restores the invariants: each registered panel once, only in a dock it
    /// allows, no empty groups, valid tab indices and sizes in range.
    pub fn normalize(&mut self) {
        let mut seen = BTreeSet::new();
        let mut misplaced = Vec::new();
        for dock in Dock::ALL {
            for g in &mut self.dock_mut(dock).groups {
                g.panels.retain(|panel| {
                    if !seen.insert(*panel) {
                        return false;
                    }
                    if !panel.allows(dock) {
                        misplaced.push(*panel);
                        return false;
                    }
                    true
                });
            }
        }
        self.floating.retain(|f| seen.insert(f.panel));
        for panel in Panel::all() {
            if !seen.contains(&panel) {
                misplaced.push(panel);
            }
        }
        for panel in misplaced {
            let dock = panel.spec().default_dock;
            self.dock_mut(dock).groups.push(Group::new([panel]));
        }
        for dock in Dock::ALL {
            let min = self
                .dock(dock)
                .groups
                .iter()
                .flat_map(|g| &g.panels)
                .map(|p| p.spec().min_size)
                .fold(100., f32::max);
            let d = self.dock_mut(dock);
            d.groups.retain(|g| !g.panels.is_empty());
            for g in &mut d.groups {
                g.active = g.active.min(g.panels.len() - 1);
                g.weight = if g.weight.is_finite() {
                    g.weight.max(MIN_WEIGHT)
                } else {
                    1.
                };
            }
            d.size = if d.size.is_finite() {
                d.size.clamp(min, MAX_DOCK_SIZE)
            } else {
                min
            };
        }
        for f in &mut self.floating {
            f.width = f.width.max(MIN_FLOAT);
            f.height = f.height.max(MIN_FLOAT);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn panels(layout: &PanelLayout, dock: Dock) -> Vec<Vec<Panel>> {
        layout
            .dock(dock)
            .groups
            .iter()
            .map(|g| g.panels.clone())
            .collect()
    }

    #[test]
    fn default_layout_is_objects_over_history_left_and_properties_right() {
        let layout = PanelLayout::default();
        assert_eq!(
            panels(&layout, Dock::Left),
            [vec![Panel::Objects], vec![Panel::History]]
        );
        assert_eq!(panels(&layout, Dock::Right), [vec![Panel::Properties]]);
        assert_eq!(layout.extent(Dock::Bottom), 0.);
        assert_eq!(layout.extent(Dock::Right), 283.);
        for panel in Panel::all() {
            assert!(layout.is_visible(panel), "{panel:?}");
        }
    }

    #[test]
    fn saved_layouts_round_trip_and_partial_ones_fill_in_defaults() {
        let mut layout = PanelLayout::default();
        layout
            .move_panel(
                Panel::History,
                Target::Tab {
                    dock: Dock::Right,
                    group: 0,
                },
            )
            .unwrap();
        layout.set_open(Panel::Objects, false);
        let text = serde_json::to_string(&layout).unwrap();
        assert_eq!(serde_json::from_str::<PanelLayout>(&text).unwrap(), layout);

        let partial: PanelLayout = serde_json::from_str(r#"{"hidden":["history"]}"#).unwrap();
        assert!(!partial.is_open(Panel::History));
        assert_eq!(
            serde_json::from_str::<PanelLayout>("{}").unwrap(),
            PanelLayout::default()
        );
        assert!(serde_json::from_str::<PanelLayout>(r#"{"hidden":["toolbox"]}"#).is_err());
        assert!(serde_json::from_str::<PanelLayout>(r#"{"swapped":true}"#).is_err());
    }

    #[test]
    fn normalize_puts_every_panel_in_once_and_only_where_it_may_dock() {
        let mut layout: PanelLayout = serde_json::from_str(
            r#"{"left":{"groups":[{"panels":["objects","objects"],"active":7},{"panels":[]}],"size":5},
                "right":{"groups":[],"size":9999},
                "bottom":{"groups":[{"panels":["properties"]}],"size":200}}"#,
        )
        .unwrap();
        assert_eq!(
            panels(&layout, Dock::Left),
            [vec![Panel::Objects], vec![Panel::History]]
        );
        assert_eq!(layout.left.groups[0].active, 0);
        assert_eq!(layout.left.size, 180.);
        // Properties can't sit at the bottom, so it goes home to the right.
        assert_eq!(panels(&layout, Dock::Right), [vec![Panel::Properties]]);
        assert_eq!(layout.right.size, MAX_DOCK_SIZE);
        assert!(panels(&layout, Dock::Bottom).is_empty());
        let again = layout.clone();
        layout.normalize();
        assert_eq!(layout, again);
    }

    #[test]
    fn moving_tabs_splits_and_floats_a_panel() {
        let mut layout = PanelLayout::default();
        // History joins Objects as a tab; the emptied group goes away.
        layout
            .move_panel(
                Panel::History,
                Target::Tab {
                    dock: Dock::Left,
                    group: 0,
                },
            )
            .unwrap();
        assert_eq!(
            panels(&layout, Dock::Left),
            [vec![Panel::Objects, Panel::History]]
        );
        assert!(layout.is_visible(Panel::History));
        assert!(!layout.is_visible(Panel::Objects));
        assert!(layout.is_open(Panel::Objects));

        // Split it back out below, then send Objects to the bottom dock.
        layout
            .move_panel(
                Panel::History,
                Target::Split {
                    dock: Dock::Left,
                    index: 1,
                },
            )
            .unwrap();
        assert_eq!(
            panels(&layout, Dock::Left),
            [vec![Panel::Objects], vec![Panel::History]]
        );
        layout
            .move_panel(
                Panel::Objects,
                Target::Split {
                    dock: Dock::Bottom,
                    index: 0,
                },
            )
            .unwrap();
        assert_eq!(layout.extent(Dock::Bottom), 200.);
        assert_eq!(layout.dock_of(Panel::Objects), Some(Dock::Bottom));

        // Moving a panel to a later group of its own dock counts indices
        // from before the move.
        layout
            .move_panel(
                Panel::History,
                Target::Tab {
                    dock: Dock::Bottom,
                    group: 0,
                },
            )
            .unwrap();
        assert_eq!(
            panels(&layout, Dock::Bottom),
            [vec![Panel::Objects, Panel::History]]
        );
        assert_eq!(layout.extent(Dock::Left), 0.);

        layout
            .move_panel(
                Panel::History,
                Target::Float {
                    x: 40.,
                    y: 30.,
                    width: None,
                    height: None,
                },
            )
            .unwrap();
        assert_eq!(layout.place(Panel::History), Some(Place::Floating(0)));
        assert_eq!(layout.floating[0].width, FLOAT_WIDTH);
        layout.set_float_bounds(Panel::History, 10., 20., 50., 500.);
        assert_eq!(layout.floating[0].width, MIN_FLOAT);
        assert!(layout.is_visible(Panel::History));

        assert!(
            layout
                .move_panel(
                    Panel::Properties,
                    Target::Tab {
                        dock: Dock::Bottom,
                        group: 0
                    }
                )
                .is_err()
        );
        assert_eq!(layout.dock_of(Panel::Properties), Some(Dock::Right));
    }

    #[test]
    fn a_panel_in_its_own_window_keeps_its_size_and_docks_back() {
        let mut layout = PanelLayout::default();
        layout
            .move_panel(
                Panel::History,
                Target::Window {
                    width: Some(320.),
                    height: None,
                },
            )
            .unwrap();
        let w: Vec<_> = layout.windowed().collect();
        assert_eq!(w.len(), 1);
        assert_eq!(
            (w[0].panel, w[0].width, w[0].height),
            (Panel::History, 320., WINDOW_HEIGHT)
        );
        assert!(layout.is_visible(Panel::History));
        let json = serde_json::to_value(&layout).unwrap();
        assert_eq!(json["floating"][0]["window"], true);
        let back: PanelLayout = serde_json::from_value(json).unwrap();
        assert_eq!(back, layout);

        layout.set_open(Panel::History, false);
        assert_eq!(layout.windowed().count(), 0);
        layout.set_open(Panel::History, true);
        layout
            .move_panel(
                Panel::History,
                Target::Split {
                    dock: Dock::Left,
                    index: 9,
                },
            )
            .unwrap();
        assert_eq!(layout.windowed().count(), 0);
        assert_eq!(layout.dock_of(Panel::History), Some(Dock::Left));
        // A panel floating over the canvas is not windowed and says nothing
        // about windows when saved.
        layout
            .move_panel(
                Panel::History,
                Target::Float {
                    x: 1.,
                    y: 2.,
                    width: None,
                    height: None,
                },
            )
            .unwrap();
        assert_eq!(layout.windowed().count(), 0);
        assert!(
            serde_json::to_value(&layout).unwrap()["floating"][0]
                .get("window")
                .is_none()
        );
    }

    #[test]
    fn closing_toggling_and_collapsing_keep_each_panels_place() {
        let mut layout = PanelLayout::default();
        layout.toggle(Panel::Properties);
        assert!(!layout.is_open(Panel::Properties));
        assert_eq!(layout.extent(Dock::Right), 0.);
        layout.toggle(Panel::Properties);
        assert_eq!(layout.extent(Dock::Right), 283.);

        // A tab behind another comes to the front instead of closing.
        layout
            .move_panel(
                Panel::History,
                Target::Tab {
                    dock: Dock::Left,
                    group: 0,
                },
            )
            .unwrap();
        layout.toggle(Panel::Objects);
        assert!(layout.is_visible(Panel::Objects));
        layout.set_open(Panel::Objects, false);
        assert_eq!(layout.shown_tab(Dock::Left, 0), Some(Panel::History));

        layout.set_collapsed(Dock::Left, true);
        assert_eq!(layout.extent(Dock::Left), 0.);
        assert!(!layout.is_open(Panel::History));
        layout.set_open(Panel::History, true);
        assert!(!layout.left.collapsed);
    }

    #[test]
    fn docks_shrink_to_leave_the_canvas_room_in_a_small_window() {
        let mut layout = PanelLayout::default();
        layout.resize_dock(Dock::Left, 600.);
        layout.resize_dock(Dock::Right, 600.);
        layout
            .move_panel(
                Panel::History,
                Target::Split {
                    dock: Dock::Bottom,
                    index: 0,
                },
            )
            .unwrap();
        layout.resize_dock(Dock::Bottom, 600.);
        assert_eq!(
            layout.fitted_extents(2000., 1200., 240.),
            [600., 600., 600.]
        );
        let [left, right, bottom] = layout.fitted_extents(800., 500., 240.);
        assert_eq!(left + right, 560.);
        assert_eq!(left, right);
        assert_eq!(bottom, 260.);
        assert_eq!(layout.fitted_extents(100., 100., 240.), [0., 0., 0.]);
    }

    #[test]
    fn toolbars_default_to_tools_left_and_selection_top_and_move() {
        let mut layout = PanelLayout::default();
        assert_eq!(
            layout.toolbars.at(ToolbarPlace::Left).collect::<Vec<_>>(),
            [Toolbar::Tools]
        );
        assert_eq!(layout.toolbars.get(Toolbar::Selection), ToolbarPlace::Top);
        layout.toolbars.set(Toolbar::Tools, ToolbarPlace::Top);
        assert_eq!(
            layout.toolbars.at(ToolbarPlace::Top).collect::<Vec<_>>(),
            [Toolbar::Tools, Toolbar::Selection]
        );
        let text = serde_json::to_string(&layout).unwrap();
        assert_eq!(serde_json::from_str::<PanelLayout>(&text).unwrap(), layout);
        let partial: PanelLayout =
            serde_json::from_str(r#"{"toolbars":{"selection":"float"}}"#).unwrap();
        assert_eq!(partial.toolbars.tools, ToolbarPlace::Left);
        assert_eq!(partial.toolbars.selection, ToolbarPlace::Float);
        assert!(!partial.toolbars.tabs_beside_menus);
        assert!(
            !serde_json::to_string(&partial)
                .unwrap()
                .contains("tabs_beside_menus")
        );
        let beside: PanelLayout =
            serde_json::from_str(r#"{"toolbars":{"tabs_beside_menus":true}}"#).unwrap();
        assert!(beside.toolbars.tabs_beside_menus);
        assert!(Preset::Compact.layout().toolbars.tabs_beside_menus);
    }

    #[test]
    fn presets_are_normal_layouts_and_default_is_the_default() {
        assert_eq!(Preset::Default.layout(), PanelLayout::default());
        let compact = Preset::Compact.layout();
        assert_eq!(
            panels(&compact, Dock::Left),
            [vec![Panel::Objects, Panel::History]]
        );
        assert!(compact.extent(Dock::Left) + compact.extent(Dock::Right) < 483.);
        let wide = Preset::Wide.layout();
        assert!(wide.extent(Dock::Left) + wide.extent(Dock::Right) > 483.);
        assert_eq!(wide.toolbars.tools, ToolbarPlace::Top);
        for preset in Preset::ALL {
            let mut again = preset.layout();
            again.normalize();
            assert_eq!(again, preset.layout());
        }
    }

    #[test]
    fn resizing_keeps_docks_and_splits_in_range() {
        let mut layout = PanelLayout::default();
        layout.resize_dock(Dock::Left, 50.);
        assert_eq!(layout.left.size, 180.);
        layout.resize_dock(Dock::Left, 300.);
        assert_eq!(layout.left.size, 300.);
        layout.resize_split(Dock::Left, 0, 1, 0.5);
        assert_eq!(layout.left.groups[0].weight, layout.left.groups[1].weight);
        layout.resize_split(Dock::Left, 0, 1, 0.);
        assert!(layout.left.groups[0].weight > 0.);
        layout.swap_sides();
        assert_eq!(layout.dock_of(Panel::Objects), Some(Dock::Right));
        assert_eq!(layout.dock_of(Panel::Properties), Some(Dock::Left));
    }
}
