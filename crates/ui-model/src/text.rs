//! The text tool's panel view model: which drawer is open (fonts, styles,
//! sizes or more options), the font search, and the font drawer's sections.
use lasercraft_model::text::FontRef;

/// A drawer of the text controls. One is open at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextDrawer {
    Fonts,
    Styles,
    Sizes,
    More,
}

/// What the text controls keep between frames.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextPanel {
    pub drawer: Option<TextDrawer>,
    pub font_search: String,
}

impl TextPanel {
    pub fn is_open(&self, drawer: TextDrawer) -> bool {
        self.drawer == Some(drawer)
    }
    pub fn any_open(&self) -> bool {
        self.drawer.is_some()
    }
    /// Opens `drawer`, closing any other.
    pub fn open(&mut self, drawer: TextDrawer) {
        self.drawer = Some(drawer);
    }
    /// Opens `drawer`, or closes it when it is the one open.
    pub fn toggle(&mut self, drawer: TextDrawer) {
        self.drawer = (!self.is_open(drawer)).then_some(drawer);
    }
    /// Closes `drawer` if it is open.
    pub fn close(&mut self, drawer: TextDrawer) {
        if self.is_open(drawer) {
            self.drawer = None;
        }
    }
    pub fn close_all(&mut self) {
        self.drawer = None;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_drawer_is_open_at_a_time() {
        let mut panel = TextPanel::default();
        assert!(!panel.any_open());
        panel.toggle(TextDrawer::Fonts);
        assert!(panel.is_open(TextDrawer::Fonts));
        panel.toggle(TextDrawer::Sizes);
        assert!(panel.is_open(TextDrawer::Sizes) && !panel.is_open(TextDrawer::Fonts));
        panel.close(TextDrawer::Fonts);
        assert!(panel.is_open(TextDrawer::Sizes));
        panel.toggle(TextDrawer::Sizes);
        assert!(!panel.any_open());
        panel.open(TextDrawer::More);
        panel.close_all();
        assert_eq!(panel.drawer, None);
    }
}
