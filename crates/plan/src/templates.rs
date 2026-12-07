//! Independently authored, editable starter artwork. No machine/material presets.
pub struct Template {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub svg: &'static str,
    pub preview: &'static [u8],
}
pub const TEMPLATES: &[Template] = &[
    Template {
        id: "placemat",
        name: "Place mat",
        description: "280 × 180 mm rounded outline, inset border and utensil decoration. Choose Cut only for the outer outline.",
        svg: include_str!("../../../assets/templates/placemat.svg"),
        preview: include_bytes!("../../../assets/templates/placemat.png"),
    },
    Template {
        id: "coasters",
        name: "Coaster set",
        description: "Four 90 mm round coasters with inset decorative rings. Choose Cut for outer circles and Score for rings.",
        svg: include_str!("../../../assets/templates/coasters.svg"),
        preview: include_bytes!("../../../assets/templates/coasters.png"),
    },
    Template {
        id: "gift-tags",
        name: "Gift tags",
        description: "Three 45 × 69 mm tags with 5 mm hanging holes. Add your own text; choose Cut for outlines and holes.",
        svg: include_str!("../../../assets/templates/gift-tags.svg"),
        preview: include_bytes!("../../../assets/templates/gift-tags.png"),
    },
    Template {
        id: "box",
        name: "Glue-up box",
        description: "100 × 80 mm base and loose lid; 30 mm walls for nominal 3 mm sheet. Butt joints, no tabs. Check thickness, kerf and fit before cutting.",
        svg: include_str!("../../../assets/templates/box.svg"),
        preview: include_bytes!("../../../assets/templates/box.png"),
    },
];
