//! The editor's side panels and where they sit. Each panel has a home side
//! and a width; the layout says which are hidden (collapsed to a narrow
//! strip) and whether the two sides are swapped. Saved in app preferences.
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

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
    /// Layers and the object tree.
    Objects,
    /// Device, material and the selection's processing settings.
    Properties,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Left,
    Right,
}

/// Width of a hidden panel's strip, which keeps a button to show it again.
pub const COLLAPSED_WIDTH: f32 = 40.;

impl Panel {
    /// Every panel, in the order they sit on a side, outermost last.
    pub const ALL: &[Panel] = &[Panel::Objects, Panel::Properties];
    pub fn title(self) -> &'static str {
        match self {
            Self::Objects => "Objects",
            Self::Properties => "Properties",
        }
    }
    pub fn home(self) -> Side {
        match self {
            Self::Objects => Side::Left,
            Self::Properties => Side::Right,
        }
    }
    /// Width while shown.
    pub fn width(self) -> f32 {
        match self {
            Self::Objects => 200.,
            Self::Properties => 283.,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct PanelLayout {
    /// Panels collapsed to their strip.
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub hidden: BTreeSet<Panel>,
    /// Objects on the right and Properties on the left.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub swapped: bool,
}

impl PanelLayout {
    pub fn is_open(&self, panel: Panel) -> bool {
        !self.hidden.contains(&panel)
    }
    pub fn set_open(&mut self, panel: Panel, open: bool) {
        if open {
            self.hidden.remove(&panel);
        } else {
            self.hidden.insert(panel);
        }
    }
    pub fn side(&self, panel: Panel) -> Side {
        match (panel.home(), self.swapped) {
            (side, false) => side,
            (Side::Left, true) => Side::Right,
            (Side::Right, true) => Side::Left,
        }
    }
    /// The panels on `side`, in order from the canvas outwards on the left
    /// and from the canvas outwards on the right (Objects nearest the rail).
    pub fn on(&self, side: Side) -> impl Iterator<Item = Panel> + '_ {
        Panel::ALL
            .iter()
            .copied()
            .filter(move |panel| self.side(*panel) == side)
    }
    /// Width a panel takes now: its own, or the strip when hidden.
    pub fn width(&self, panel: Panel) -> f32 {
        if self.is_open(panel) {
            panel.width()
        } else {
            COLLAPSED_WIDTH
        }
    }
    /// Width all side panels take together.
    pub fn total_width(&self) -> f32 {
        Panel::ALL.iter().map(|panel| self.width(*panel)).sum()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layouts_hide_swap_and_round_trip() {
        let mut layout = PanelLayout::default();
        assert_eq!(serde_json::to_string(&layout).unwrap(), "{}");
        assert_eq!(layout.total_width(), 483.);
        assert_eq!(layout.on(Side::Left).collect::<Vec<_>>(), [Panel::Objects]);
        layout.set_open(Panel::Properties, false);
        layout.swapped = true;
        assert_eq!(layout.total_width(), 240.);
        assert_eq!(layout.side(Panel::Properties), Side::Left);
        assert_eq!(layout.on(Side::Right).collect::<Vec<_>>(), [Panel::Objects]);
        let text = serde_json::to_string(&layout).unwrap();
        assert_eq!(text, r#"{"hidden":["properties"],"swapped":true}"#);
        assert_eq!(serde_json::from_str::<PanelLayout>(&text).unwrap(), layout);
        assert!(serde_json::from_str::<PanelLayout>(r#"{"hidden":["toolbox"]}"#).is_err());
        layout.set_open(Panel::Properties, true);
        assert!(layout.is_open(Panel::Properties));
    }
}
