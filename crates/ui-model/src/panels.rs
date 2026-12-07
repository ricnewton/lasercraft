//! The panel registry: every panel the editor can show, with its title,
//! icon, the docks it may sit in, its sizes and whether it opens by default.
//! The activity bar, the View menu, the layout presets and the CLI all read
//! this table, so a new panel is one row here plus its render function.
use serde::{Deserialize, Serialize};

/// A dockable panel. The serialized name is stable: saved layouts and the
/// CLI use it.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Panel {
    /// Layers, the cut list and the object tree.
    Objects,
    /// Undo history: the named steps, newest first.
    History,
    /// Device, material and the selection's processing settings.
    Properties,
}

/// A region a panel can be docked in. The canvas always keeps the centre.
#[derive(
    Clone,
    Copy,
    Debug,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Dock {
    Left,
    Right,
    Bottom,
}

impl Dock {
    pub const ALL: [Dock; 3] = [Dock::Left, Dock::Right, Dock::Bottom];
    /// Side docks stack their groups top to bottom; the bottom dock lays
    /// them out left to right.
    pub fn is_side(self) -> bool {
        !matches!(self, Dock::Bottom)
    }
    pub fn title(self) -> &'static str {
        match self {
            Dock::Left => "Left",
            Dock::Right => "Right",
            Dock::Bottom => "Bottom",
        }
    }
}

/// The picture on a panel's activity bar button. The GUI maps each to one of
/// its own icons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelIcon {
    Layers,
    History,
    Settings,
}

/// One row of the registry.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelSpec {
    pub panel: Panel,
    pub title: &'static str,
    pub icon: PanelIcon,
    /// Docks the panel may sit in. Every panel may also float.
    pub docks: &'static [Dock],
    /// Where the default layout puts it.
    pub default_dock: Dock,
    /// Smallest width (side docks) or height (bottom dock) it stays usable at.
    pub min_size: f32,
    /// Width (side docks) or height (bottom dock) of a fresh dock holding it.
    pub default_size: f32,
    /// Shown in a fresh layout.
    pub open_by_default: bool,
}

const ANY_DOCK: &[Dock] = &[Dock::Left, Dock::Right, Dock::Bottom];
const SIDE_DOCKS: &[Dock] = &[Dock::Left, Dock::Right];

/// Every panel, in activity bar order.
pub const REGISTRY: &[PanelSpec] = &[
    PanelSpec {
        panel: Panel::Objects,
        title: "Objects",
        icon: PanelIcon::Layers,
        docks: ANY_DOCK,
        default_dock: Dock::Left,
        min_size: 180.,
        default_size: 220.,
        open_by_default: true,
    },
    PanelSpec {
        panel: Panel::History,
        title: "History",
        icon: PanelIcon::History,
        docks: ANY_DOCK,
        default_dock: Dock::Left,
        min_size: 120.,
        default_size: 220.,
        open_by_default: true,
    },
    PanelSpec {
        panel: Panel::Properties,
        title: "Properties",
        icon: PanelIcon::Settings,
        // The inspector's rows are laid out for a tall, narrow column.
        docks: SIDE_DOCKS,
        default_dock: Dock::Right,
        min_size: 260.,
        default_size: 283.,
        open_by_default: true,
    },
];

impl Panel {
    /// Every panel, in activity bar order.
    pub fn all() -> impl Iterator<Item = Panel> {
        REGISTRY.iter().map(|spec| spec.panel)
    }
    pub fn spec(self) -> &'static PanelSpec {
        REGISTRY
            .iter()
            .find(|spec| spec.panel == self)
            .expect("every panel has a registry row")
    }
    pub fn title(self) -> &'static str {
        self.spec().title
    }
    pub fn allows(self, dock: Dock) -> bool {
        self.spec().docks.contains(&dock)
    }
    /// The name saved layouts and the CLI use.
    pub fn id(self) -> &'static str {
        match self {
            Panel::Objects => "objects",
            Panel::History => "history",
            Panel::Properties => "properties",
        }
    }
    pub fn from_id(id: &str) -> Option<Panel> {
        Panel::all().find(|panel| panel.id() == id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_panel_has_one_registry_row_that_allows_its_default_dock() {
        for spec in REGISTRY {
            assert_eq!(REGISTRY.iter().filter(|s| s.panel == spec.panel).count(), 1);
            assert!(spec.panel.allows(spec.default_dock), "{:?}", spec.panel);
            assert!(spec.min_size <= spec.default_size);
            assert_eq!(Panel::from_id(spec.panel.id()), Some(spec.panel));
            assert_eq!(
                serde_json::to_value(spec.panel).unwrap(),
                serde_json::json!(spec.panel.id())
            );
        }
    }
}
