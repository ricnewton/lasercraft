//! One owner's application display/import preferences, separate from every document.
use crate::{
    automation::ActionError,
    keymap::{Action, Chord, Keymap, Overrides},
    panels::PanelLayout,
    svg_import::SvgUnitProfile,
};
use serde::{Deserialize, Serialize};
use std::{fs::File, io::Read, path::PathBuf};

const MAX_BYTES: u64 = crate::application_storage::PREFERENCES_MAX_BYTES as u64;
/// Favourite font families kept, each at most `MAX_FAMILY_BYTES` long.
pub const MAX_FAVORITE_FONTS: usize = 64;
/// How many recently used templates the template browser remembers.
pub const MAX_RECENT_TEMPLATES: usize = 6;
const MAX_FAMILY_BYTES: usize = 256;

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum DisplayUnits {
    #[default]
    Mm,
    In,
}
/// `value` with `decimals` places, trailing zeros and negative zero dropped.
fn trimmed(decimals: usize, value: f64) -> String {
    let text = format!("{value:.decimals$}");
    match text.trim_end_matches('0').trim_end_matches('.') {
        "-0" | "" => "0".into(),
        text => text.into(),
    }
}

/// Lengths are millimetres everywhere; these convert only what a field shows
/// and what is typed into it. Kerf, speed, lines per cm and font size keep their own units.
impl DisplayUnits {
    pub fn label(self) -> &'static str {
        match self {
            Self::Mm => "mm",
            Self::In => "in",
        }
    }
    pub fn mm_per_unit(self) -> f64 {
        match self {
            Self::Mm => 1.,
            Self::In => 25.4,
        }
    }
    /// A length in this unit, 2 decimals in mm and 3 in inches, trailing zeros
    /// and negative zero dropped: 25.4 mm is "25.4" or "1".
    pub fn format_length(self, mm: f64) -> String {
        let decimals = match self {
            Self::Mm => 2,
            Self::In => 3,
        };
        trimmed(decimals, mm / self.mm_per_unit())
    }
    /// A typed length in this unit, in millimetres. Plain numbers only, as in
    /// Studio: "25.4mm", "1+1", "1e3" and "inf" are refused.
    pub fn parse_length(self, text: &str) -> Option<f64> {
        let text = text.trim();
        if !text
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'+' | b'-'))
        {
            return None;
        }
        let mm = text.parse::<f64>().ok()? * self.mm_per_unit();
        mm.is_finite().then_some(mm)
    }
    /// The same draft shown in another unit; text that is not a number is kept.
    /// Millimetres keep 3 decimals so an inch draft is not rounded on commit.
    pub fn convert_draft(self, text: &str, to: Self) -> String {
        match self.parse_length(text) {
            Some(mm) if self != to && to == Self::Mm => trimmed(3, mm),
            Some(mm) if self != to => to.format_length(mm),
            _ => text.into(),
        }
    }
    /// The canvas grid that grid snapping uses: 5 mm, or 0.2 in.
    pub fn grid_mm(self) -> f64 {
        match self {
            Self::Mm => 5.,
            Self::In => 5.08,
        }
    }
}

/// Where the bed's corners were last marked on a bed photo, so the next photo
/// from the same camera spot (same size, same bed) needs no marking.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BedPhotoCorners {
    pub pixel_width: u32,
    pub pixel_height: u32,
    pub bed_width_mm: f64,
    pub bed_height_mm: f64,
    /// Photo pixels of the area's top-left, top-right, bottom-right and
    /// bottom-left corners.
    pub corners: [crate::model::Point; 4],
    pub area: crate::bed_photo::BedRect,
}
impl BedPhotoCorners {
    fn valid(&self) -> bool {
        let finite = |v: f64| v.is_finite();
        self.pixel_width > 0
            && self.pixel_height > 0
            && finite(self.bed_width_mm)
            && finite(self.bed_height_mm)
            && self.corners.iter().all(|p| finite(p.x) && finite(p.y))
            && [self.area.x, self.area.y, self.area.width, self.area.height]
                .into_iter()
                .all(finite)
    }
}

/// Light or dark colours for the app; `system` follows the desktop.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}
impl Appearance {
    /// The next choice in the Settings menu cycle.
    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }
}

/// Studio's Settings ▸ Editor ▸ Auto-snapping, plus snapping to the canvas grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Snapping {
    /// Snap to other objects' edges, centres and nodes, the bed and ruler guides (on by default).
    pub objects: bool,
    /// Also snap to the canvas grid (5 mm, or 0.2 in) while snapping is on (off by default).
    pub grid: bool,
}
impl Default for Snapping {
    fn default() -> Self {
        Self {
            objects: true,
            grid: false,
        }
    }
}

/// Unsaved projects are copied to application data for crash recovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Autosave {
    /// On by default.
    pub enabled: bool,
    /// Seconds between recovery copies of a project that keeps changing (5–600, default 30).
    pub interval_s: u32,
}
impl Default for Autosave {
    fn default() -> Self {
        Self {
            enabled: true,
            interval_s: 30,
        }
    }
}
/// The allowed autosave intervals, in seconds.
pub const AUTOSAVE_INTERVAL_S: std::ops::RangeInclusive<u32> = 5..=600;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PreferenceSnapshot {
    pub svg_import_profile: SvgUnitProfile,
    pub display_units: DisplayUnits,
    /// Font families starred in the font drawer, in the order they were starred.
    pub favorite_fonts: Vec<String>,
    /// Template ids most recently used from the template browser, newest first.
    pub recent_templates: Vec<String>,
    /// Keyboard shortcuts changed from their defaults, by action.
    pub shortcuts: Overrides,
    pub snapping: Snapping,
    pub autosave: Autosave,
    pub appearance: Appearance,
    /// The last marked bed photo corners.
    #[serde(default)]
    pub bed_photo_corners: Option<BedPhotoCorners>,
    /// Ruler guides, kept for this session only (Studio saves none).
    pub guides: Vec<crate::snapping::Guide>,
    /// Which side panels are hidden and whether the sides are swapped.
    #[serde(default)]
    pub panel_layout: PanelLayout,
    /// The readable keymap file (`keymap.json` in the config folder): changed
    /// shortcuts are written there too, and edits to it apply at once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keymap_file: Option<PathBuf>,
    pub persistence_available: bool,
    pub diagnostic: Option<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredPreferences {
    schema_version: u32,
    svg_import_profile: SvgUnitProfile,
    display_units: DisplayUnits,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    favorite_fonts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recent_templates: Vec<String>,
    #[serde(default, skip_serializing_if = "Overrides::is_empty")]
    shortcuts: Overrides,
    #[serde(default, skip_serializing_if = "is_default")]
    snapping: Snapping,
    #[serde(default, skip_serializing_if = "is_default")]
    autosave: Autosave,
    #[serde(
        default,
        skip_serializing_if = "is_default",
        deserialize_with = "layout_or_default"
    )]
    panel_layout: PanelLayout,
    #[serde(default, skip_serializing_if = "is_default")]
    appearance: Appearance,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bed_photo_corners: Option<BedPhotoCorners>,
}
/// A saved layout this build can't read starts from the default layout
/// rather than losing every other preference.
fn layout_or_default<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<PanelLayout, D::Error> {
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(serde_json::from_value(value).unwrap_or_default())
}
fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct V1Preferences {
    schema_version: u32,
    svg_import_profile: SvgUnitProfile,
}
/// Bounded and free of control characters, so the largest favourites list
/// (quotes and backslashes escape to two bytes) stays within `MAX_BYTES`.
fn valid_family(family: &str) -> bool {
    !family.is_empty() && family.len() <= MAX_FAMILY_BYTES && !family.chars().any(char::is_control)
}
fn decode(bytes: &[u8]) -> Result<StoredPreferences, String> {
    // Inspect only the version first, then decode the original bytes strictly;
    // never normalize through Value and lose duplicate-field rejection.
    #[derive(Deserialize)]
    struct Version {
        schema_version: u32,
    }
    let version: Version = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
    match version.schema_version {
        1 => {
            let old: V1Preferences = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
            debug_assert_eq!(old.schema_version, 1);
            Ok(StoredPreferences {
                schema_version: 2,
                svg_import_profile: old.svg_import_profile,
                display_units: DisplayUnits::Mm,
                favorite_fonts: vec![],
                recent_templates: vec![],
                shortcuts: Overrides::new(),
                snapping: Snapping::default(),
                autosave: Autosave::default(),
                panel_layout: PanelLayout::default(),
                appearance: Appearance::default(),
                bed_photo_corners: None,
            })
        }
        2 => {
            let mut stored: StoredPreferences =
                serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
            // Templates may be renamed or removed; forget ids no longer known.
            stored
                .recent_templates
                .retain(|id| crate::templates::find(id).is_some());
            stored.recent_templates.truncate(MAX_RECENT_TEMPLATES);
            if stored.favorite_fonts.len() > MAX_FAVORITE_FONTS
                || stored
                    .favorite_fonts
                    .iter()
                    .any(|family| !valid_family(family))
            {
                return Err("Favourite fonts are out of range".into());
            }
            if !AUTOSAVE_INTERVAL_S.contains(&stored.autosave.interval_s) {
                return Err("Autosave interval is out of range".into());
            }
            Keymap::new(&stored.shortcuts)?;
            if stored.bed_photo_corners.is_some_and(|c| !c.valid()) {
                return Err("Bed photo corners are out of range".into());
            }
            Ok(stored)
        }
        _ => Err("Unsupported application preference schema version".into()),
    }
}

pub(crate) struct Preferences {
    path: Option<PathBuf>,
    keymap: Option<PathBuf>,
    database: Option<PathBuf>,
    snapshot: PreferenceSnapshot,
}

/// Absolute XDG paths only; a relative XDG_CONFIG_HOME does not override the
/// platform default (`~/.config`, or `%APPDATA%` on Windows).
pub fn application_path() -> Option<PathBuf> {
    configuration_path(
        std::env::var_os("XDG_CONFIG_HOME"),
        crate::platform::default_config_home(),
    )
}
fn configuration_path(
    xdg: Option<std::ffi::OsString>,
    default: Option<PathBuf>,
) -> Option<PathBuf> {
    xdg.map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or(default)
        .map(|p| p.join("lasercraft/svg-import-preference.json"))
}
/// `keymap.json` beside the application preferences.
pub fn keymap_path() -> Option<PathBuf> {
    application_path().and_then(|path| Some(path.parent()?.join("keymap.json")))
}

/// At most `MAX_BYTES` of `path`; `None` when the file does not exist.
fn read_capped(path: &std::path::Path) -> Result<Option<Vec<u8>>, String> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    // Check the length before allocating file contents, then cap the actual
    // read too (a file can grow after metadata is inspected).
    if file.metadata().map_err(|e| e.to_string())?.len() > MAX_BYTES {
        return Err("file exceeds size limit".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("file exceeds size limit".into());
    }
    Ok(Some(bytes))
}

/// The shortcuts a keymap file sets (action id to key chords, such as
/// `{"edit.duplicate": ["ctrl-d"]}`), checked for clashes; `None` when there
/// is no file.
pub fn read_keymap_file(path: &std::path::Path) -> Result<Option<Overrides>, String> {
    let Some(bytes) = read_capped(path)? else {
        return Ok(None);
    };
    let overrides: Overrides = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    Keymap::new(&overrides)?;
    Ok(Some(overrides))
}

impl Preferences {
    pub(crate) fn load_application(database: PathBuf) -> Self {
        Self::load_database(database, application_path()).with_keymap(keymap_path())
    }
    /// Uses `keymap` as the keymap file: its shortcuts win over the stored
    /// ones, and a missing file is written when any shortcut is changed.
    pub(crate) fn with_keymap(mut self, keymap: Option<PathBuf>) -> Self {
        self.keymap = keymap.clone();
        self.snapshot.keymap_file = keymap;
        let result = match self.keymap.as_deref().map(read_keymap_file) {
            Some(Ok(None)) if !self.snapshot.shortcuts.is_empty() => {
                self.write_keymap(&self.snapshot.shortcuts.clone())
            }
            Some(Ok(None)) | None => Ok(()),
            Some(Ok(Some(_))) => self.reload_keymap().map(drop).map_err(|e| e.message),
            Some(Err(error)) => Err(error),
        };
        if let Err(error) = result {
            self.snapshot.diagnostic = Some(format!("Keymap file: {error}"));
        }
        self
    }
    /// Applies the keymap file's shortcuts. A missing file changes nothing; a
    /// broken one is refused and the current shortcuts stay.
    pub(crate) fn reload_keymap(&mut self) -> Result<PreferenceSnapshot, ActionError> {
        let Some(path) = &self.keymap else {
            return Err(ActionError::new(
                "settings_io_error",
                "There is no keymap file",
            ));
        };
        match read_keymap_file(path) {
            Ok(Some(shortcuts)) => {
                let mut next = self.snapshot();
                next.shortcuts = shortcuts;
                self.store(next)
            }
            Ok(None) => Ok(self.snapshot()),
            Err(error) => Err(ActionError::new(
                "invalid_keymap_file",
                format!("{}: {error}; current shortcuts kept", path.display()),
            )),
        }
    }
    /// Writes `shortcuts` to the keymap file unless it already says that.
    fn write_keymap(&self, shortcuts: &Overrides) -> Result<(), String> {
        let Some(path) = &self.keymap else {
            return Ok(());
        };
        if matches!(read_keymap_file(path), Ok(Some(current)) if current == *shortcuts) {
            return Ok(());
        }
        let mut bytes = serde_json::to_vec_pretty(shortcuts).map_err(|e| e.to_string())?;
        bytes.push(b'\n');
        let parent = path.parent().ok_or("keymap path has no parent")?;
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        crate::io::write_atomic(path, &bytes).map_err(|e| e.to_string())
    }
    fn load_database(database: PathBuf, legacy: Option<PathBuf>) -> Self {
        let mut preferences = Self::load(legacy);
        let result = (|| -> Result<(), crate::application_storage::StorageError> {
            match crate::application_storage::setting(&database)? {
                Some(bytes) => {
                    if bytes.len() > MAX_BYTES as usize {
                        return Err("Application preference exceeds size limit".into());
                    }
                    let stored = decode(&bytes)?;
                    preferences.snapshot.svg_import_profile = stored.svg_import_profile;
                    preferences.snapshot.display_units = stored.display_units;
                    preferences.snapshot.favorite_fonts = stored.favorite_fonts;
                    preferences.snapshot.recent_templates = stored.recent_templates;
                    preferences.snapshot.shortcuts = stored.shortcuts;
                    preferences.snapshot.snapping = stored.snapping;
                    preferences.snapshot.autosave = stored.autosave;
                    preferences.snapshot.panel_layout = stored.panel_layout;
                    preferences.snapshot.appearance = stored.appearance;
                    preferences.snapshot.bed_photo_corners = stored.bed_photo_corners;
                    preferences.snapshot.diagnostic = None;
                }
                None if preferences.snapshot.diagnostic.is_none() => {
                    let bytes =
                        serde_json::to_vec(&StoredPreferences::from(&preferences.snapshot))?;
                    crate::application_storage::save_setting(&database, &bytes)?;
                }
                None => (),
            }
            Ok(())
        })();
        preferences.database = Some(database);
        preferences.snapshot.persistence_available = true;
        if let Err(error) = result {
            preferences.report_storage_error(error);
        }
        preferences
    }
    pub(crate) fn report_storage_error(&mut self, error: impl std::fmt::Display) {
        self.snapshot.diagnostic = Some(format!("Application library/settings: {error}"));
    }

    pub(crate) fn load(path: Option<PathBuf>) -> Self {
        let mut snapshot = PreferenceSnapshot {
            svg_import_profile: SvgUnitProfile::Studio72,
            display_units: DisplayUnits::Mm,
            favorite_fonts: vec![],
            recent_templates: vec![],
            shortcuts: Overrides::new(),
            snapping: Snapping::default(),
            autosave: Autosave::default(),
            appearance: Appearance::default(),
            bed_photo_corners: None,
            guides: vec![],
            panel_layout: PanelLayout::default(),
            keymap_file: None,
            persistence_available: path.is_some(),
            diagnostic: None,
        };
        if let Some(path) = &path {
            let read = read_capped(path)
                .map_err(|e| format!("Application preference: {e}"))
                .and_then(|bytes| bytes.map(|bytes| decode(&bytes)).transpose());
            match read {
                Ok(Some(stored)) => {
                    snapshot.svg_import_profile = stored.svg_import_profile;
                    snapshot.display_units = stored.display_units;
                    snapshot.favorite_fonts = stored.favorite_fonts;
                    snapshot.recent_templates = stored.recent_templates;
                    snapshot.shortcuts = stored.shortcuts;
                    snapshot.snapping = stored.snapping;
                    snapshot.autosave = stored.autosave;
                    snapshot.panel_layout = stored.panel_layout;
                    snapshot.appearance = stored.appearance;
                    snapshot.bed_photo_corners = stored.bed_photo_corners;
                }
                Ok(None) => (),
                Err(error) => {
                    snapshot.diagnostic = Some(format!(
                        "Application preference load failed; using Studio 72 and mm: {error}"
                    ))
                }
            }
        } else {
            snapshot.diagnostic = Some("Application preference persistence is unavailable".into());
        }
        Self {
            path,
            keymap: None,
            database: None,
            snapshot,
        }
    }
    pub(crate) fn snapshot(&self) -> PreferenceSnapshot {
        self.snapshot.clone()
    }
    pub(crate) fn current(&self) -> &PreferenceSnapshot {
        &self.snapshot
    }
    pub(crate) fn set(
        &mut self,
        profile: SvgUnitProfile,
    ) -> Result<PreferenceSnapshot, ActionError> {
        let mut next = self.snapshot();
        next.svg_import_profile = profile;
        self.store(next)
    }
    pub(crate) fn set_display_units(
        &mut self,
        units: DisplayUnits,
    ) -> Result<PreferenceSnapshot, ActionError> {
        let mut next = self.snapshot();
        next.display_units = units;
        self.store(next)
    }
    /// Star or unstar a font family; unknown families are kept so a favourite
    /// survives a font being uninstalled for a while.
    pub(crate) fn set_font_favorite(
        &mut self,
        family: &str,
        favorite: bool,
    ) -> Result<PreferenceSnapshot, ActionError> {
        let family = family.trim();
        if !valid_family(family) {
            return Err(ActionError::new(
                "invalid_arguments",
                format!("Font family must be 1 to {MAX_FAMILY_BYTES} bytes of text"),
            ));
        }
        let mut next = self.snapshot();
        next.favorite_fonts.retain(|name| name != family);
        if favorite {
            if next.favorite_fonts.len() >= MAX_FAVORITE_FONTS {
                return Err(ActionError::new(
                    "resource_limit",
                    format!("Up to {MAX_FAVORITE_FONTS} fonts can be favourites"),
                ));
            }
            next.favorite_fonts.push(family.to_owned());
        }
        self.store(next)
    }
    /// Puts a template first among the recently used, keeping the newest few.
    pub(crate) fn use_template(&mut self, id: &str) -> Result<PreferenceSnapshot, ActionError> {
        if crate::templates::find(id).is_none() {
            return Err(ActionError::new(
                "invalid_arguments",
                format!("There is no template {id:?}"),
            ));
        }
        let mut next = self.snapshot();
        next.recent_templates.retain(|known| known != id);
        next.recent_templates.insert(0, id.to_owned());
        next.recent_templates.truncate(MAX_RECENT_TEMPLATES);
        self.store(next)
    }
    /// Binds `action` to `keys`, or back to its defaults for `None`; refuses a
    /// chord another action uses.
    pub(crate) fn set_shortcut(
        &mut self,
        action: Action,
        keys: Option<Vec<Chord>>,
    ) -> Result<PreferenceSnapshot, ActionError> {
        let map = Keymap::new(&self.snapshot.shortcuts)
            .and_then(|map| map.with(action, keys))
            .map_err(|message| ActionError::new("shortcut_conflict", message))?;
        let mut next = self.snapshot();
        next.shortcuts = map.overrides().clone();
        self.store(next)
    }
    pub(crate) fn reset_shortcuts(&mut self) -> Result<PreferenceSnapshot, ActionError> {
        let mut next = self.snapshot();
        next.shortcuts.clear();
        self.store(next)
    }
    /// Turn object or grid snapping on or off; `None` keeps the current value.
    pub(crate) fn set_snapping(
        &mut self,
        objects: Option<bool>,
        grid: Option<bool>,
    ) -> Result<PreferenceSnapshot, ActionError> {
        let mut next = self.snapshot();
        next.snapping.objects = objects.unwrap_or(next.snapping.objects);
        next.snapping.grid = grid.unwrap_or(next.snapping.grid);
        self.store(next)
    }
    /// Turn autosave on or off or change its interval; `None` keeps the current value.
    pub(crate) fn set_autosave(
        &mut self,
        enabled: Option<bool>,
        interval_s: Option<u32>,
    ) -> Result<PreferenceSnapshot, ActionError> {
        let mut next = self.snapshot();
        next.autosave.enabled = enabled.unwrap_or(next.autosave.enabled);
        next.autosave.interval_s = interval_s.unwrap_or(next.autosave.interval_s);
        if !AUTOSAVE_INTERVAL_S.contains(&next.autosave.interval_s) {
            return Err(ActionError::new(
                "invalid_arguments",
                format!(
                    "Autosave interval must be {} to {} seconds",
                    AUTOSAVE_INTERVAL_S.start(),
                    AUTOSAVE_INTERVAL_S.end()
                ),
            ));
        }
        self.store(next)
    }
    /// Replace the side panel layout.
    pub(crate) fn set_panel_layout(
        &mut self,
        layout: PanelLayout,
    ) -> Result<PreferenceSnapshot, ActionError> {
        let mut next = self.snapshot();
        next.panel_layout = layout;
        self.store(next)
    }
    /// Changes the saved panel layout; a refused edit changes nothing.
    pub(crate) fn edit_panel_layout(
        &mut self,
        edit: impl FnOnce(&mut PanelLayout) -> Result<(), String>,
    ) -> Result<PreferenceSnapshot, ActionError> {
        let mut next = self.snapshot();
        edit(&mut next.panel_layout)
            .map_err(|refusal| ActionError::new("invalid_arguments", refusal))?;
        self.store(next)
    }
    pub(crate) fn set_appearance(
        &mut self,
        appearance: Appearance,
    ) -> Result<PreferenceSnapshot, ActionError> {
        let mut next = self.snapshot();
        next.appearance = appearance;
        self.store(next)
    }
    /// Remember (or with `None` forget) the last marked bed photo corners.
    pub(crate) fn set_bed_photo_corners(
        &mut self,
        corners: Option<BedPhotoCorners>,
    ) -> Result<PreferenceSnapshot, ActionError> {
        if corners.is_some_and(|c| !c.valid()) {
            return Err(ActionError::new(
                "invalid_arguments",
                "Bed photo corners need a photo size and finite positions",
            ));
        }
        let mut next = self.snapshot();
        next.bed_photo_corners = corners;
        self.store(next)
    }
    /// Replace the session's ruler guides; nothing is written to disk.
    pub(crate) fn set_guides(
        &mut self,
        guides: Vec<crate::snapping::Guide>,
    ) -> Result<PreferenceSnapshot, ActionError> {
        if guides.len() > crate::snapping::MAX_GUIDES
            || guides.iter().any(|g| !g.position.is_finite())
        {
            return Err(ActionError::new(
                "invalid_arguments",
                format!(
                    "Up to {} guides at finite positions",
                    crate::snapping::MAX_GUIDES
                ),
            ));
        }
        self.snapshot.guides = guides;
        Ok(self.snapshot())
    }
    fn store(&mut self, next: PreferenceSnapshot) -> Result<PreferenceSnapshot, ActionError> {
        if self.snapshot.svg_import_profile == next.svg_import_profile
            && self.snapshot.display_units == next.display_units
            && self.snapshot.favorite_fonts == next.favorite_fonts
            && self.snapshot.recent_templates == next.recent_templates
            && self.snapshot.shortcuts == next.shortcuts
            && self.snapshot.snapping == next.snapping
            && self.snapshot.autosave == next.autosave
            && self.snapshot.panel_layout == next.panel_layout
            && self.snapshot.appearance == next.appearance
            && self.snapshot.bed_photo_corners == next.bed_photo_corners
        {
            return Ok(self.snapshot());
        }
        let write = (|| -> Result<(), crate::application_storage::StorageError> {
            let bytes = serde_json::to_vec(&StoredPreferences::from(&next))?;
            if let Some(database) = &self.database {
                return crate::application_storage::save_setting(database, &bytes);
            }
            let path = self
                .path
                .as_ref()
                .ok_or("Application preference persistence is unavailable")?;
            let parent = path
                .parent()
                .ok_or("Application preference path has no parent")?;
            std::fs::create_dir_all(parent)?;
            Ok(crate::io::write_atomic(path, &bytes)?)
        })();
        match write {
            Ok(()) => {
                if self.snapshot.shortcuts != next.shortcuts
                    && let Err(error) = self.write_keymap(&next.shortcuts)
                {
                    let message = format!("Keymap file write failed: {error}");
                    self.snapshot = PreferenceSnapshot {
                        diagnostic: Some(message.clone()),
                        ..next
                    };
                    return Err(ActionError::new("settings_io_error", message));
                }
                self.snapshot = PreferenceSnapshot {
                    diagnostic: None,
                    ..next
                };
                Ok(self.snapshot())
            }
            Err(error) => {
                let message = format!("Application preference write failed: {error}");
                self.snapshot.diagnostic = Some(message.clone());
                Err(ActionError::new("settings_io_error", message))
            }
        }
    }
}

impl From<&PreferenceSnapshot> for StoredPreferences {
    fn from(snapshot: &PreferenceSnapshot) -> Self {
        Self {
            schema_version: 2,
            svg_import_profile: snapshot.svg_import_profile,
            display_units: snapshot.display_units,
            favorite_fonts: snapshot.favorite_fonts.clone(),
            recent_templates: snapshot.recent_templates.clone(),
            shortcuts: snapshot.shortcuts.clone(),
            snapping: snapshot.snapping,
            autosave: snapshot.autosave,
            panel_layout: snapshot.panel_layout.clone(),
            appearance: snapshot.appearance,
            bed_photo_corners: snapshot.bed_photo_corners,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    fn directory() -> PathBuf {
        let p = std::env::temp_dir().join(format!(
            "lc-preferences-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&p).unwrap();
        p
    }
    #[test]
    fn preferences_restart_default_set_reload_and_noop() {
        let dir = directory();
        let path = dir.join("settings.json");
        let mut owner = Preferences::load(Some(path.clone()));
        assert_eq!(
            owner.snapshot().svg_import_profile,
            SvgUnitProfile::Studio72
        );
        owner.set(SvgUnitProfile::Studio72).unwrap();
        assert!(!path.exists());
        owner.set(SvgUnitProfile::Svg96).unwrap();
        assert_eq!(
            Preferences::load(Some(path.clone()))
                .snapshot()
                .svg_import_profile,
            SvgUnitProfile::Svg96
        );
        owner.set(SvgUnitProfile::Studio72).unwrap();
        assert_eq!(
            Preferences::load(Some(path)).snapshot().svg_import_profile,
            SvgUnitProfile::Studio72
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn preferences_invalid_stores_fall_back_without_overwrite() {
        let dir = directory();
        let path = dir.join("settings.json");
        for bytes in [
            b"{broken".to_vec(),
            vec![b' '; 4097],
            b"{\"schema_version\":2,\"svg_import_profile\":\"svg96\"}".to_vec(),
            b"{\"schema_version\":1,\"svg_import_profile\":\"unknown\"}".to_vec(),
        ] {
            std::fs::write(&path, &bytes).unwrap();
            let snapshot = Preferences::load(Some(path.clone())).snapshot();
            assert_eq!(snapshot.svg_import_profile, SvgUnitProfile::Studio72);
            assert!(snapshot.diagnostic.is_some());
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(
            Preferences::load(Some(path))
                .snapshot()
                .diagnostic
                .is_some()
        );
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn preferences_rename_failure_keeps_effective_value_and_cleans_owned_temp() {
        let dir = directory();
        let path = dir.join("settings.json");
        let mut owner = Preferences::load(Some(path.clone()));
        std::fs::create_dir(&path).unwrap(); // deterministic rename failure, even as root
        assert_eq!(
            owner.set(SvgUnitProfile::Svg96).unwrap_err().code,
            "settings_io_error"
        );
        assert_eq!(
            owner.snapshot().svg_import_profile,
            SvgUnitProfile::Studio72
        );
        assert!(owner.snapshot().diagnostic.is_some());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn display_units_migrate_v1_without_rewrite_and_preserve_both_fields() {
        let dir = directory();
        let path = dir.join("settings.json");
        let legacy = br#"{"schema_version":1,"svg_import_profile":"svg96"}"#;
        std::fs::write(&path, legacy).unwrap();
        let mut owner = Preferences::load(Some(path.clone()));
        assert_eq!(owner.snapshot().display_units, DisplayUnits::Mm);
        assert_eq!(owner.snapshot().svg_import_profile, SvgUnitProfile::Svg96);
        owner.set_display_units(DisplayUnits::Mm).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), legacy); // no-op does not migrate/write
        owner.set_display_units(DisplayUnits::In).unwrap();
        let stored: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(
            stored,
            serde_json::json!({"schema_version":2,"svg_import_profile":"svg96","display_units":"in"})
        );
        owner.set(SvgUnitProfile::Studio72).unwrap();
        let restarted = Preferences::load(Some(path.clone())).snapshot();
        assert_eq!(restarted.display_units, DisplayUnits::In);
        assert_eq!(restarted.svg_import_profile, SvgUnitProfile::Studio72);
        assert!(restarted.diagnostic.is_none());
        let accepted_bytes = std::fs::read(&path).unwrap();
        let backup = dir.join("accepted.json");
        std::fs::rename(&path, &backup).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(
            owner.set_display_units(DisplayUnits::Mm).unwrap_err().code,
            "settings_io_error"
        );
        assert_eq!(owner.snapshot().display_units, DisplayUnits::In);
        assert_eq!(
            owner.snapshot().svg_import_profile,
            SvgUnitProfile::Studio72
        );
        assert_eq!(std::fs::read(&backup).unwrap(), accepted_bytes);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2); // no owned temp leak
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn display_units_strict_versions_keep_invalid_original_bytes() {
        let dir = directory();
        let path = dir.join("settings.json");
        for bytes in [
            r#"{"schema_version":1,"svg_import_profile":"svg96","display_units":"in"}"#,
            r#"{"schema_version":2,"svg_import_profile":"svg96"}"#,
            r#"{"schema_version":2,"display_units":"in"}"#,
            r#"{"schema_version":2,"svg_import_profile":"svg96","display_units":null}"#,
            r#"{"schema_version":2,"svg_import_profile":"svg96","display_units":"inch"}"#,
            r#"{"schema_version":2,"svg_import_profile":"svg96","display_units":"in","extra":0}"#,
            r#"{"schema_version":2,"svg_import_profile":"svg96","display_units":"in","display_units":"mm"}"#,
            r#"{"schema_version":2,"schema_version":1,"svg_import_profile":"svg96","display_units":"in"}"#,
            r#"{"schema_version":3,"svg_import_profile":"svg96","display_units":"in"}"#,
        ] {
            std::fs::write(&path, bytes).unwrap();
            let snapshot = Preferences::load(Some(path.clone())).snapshot();
            assert_eq!(snapshot.display_units, DisplayUnits::Mm);
            assert_eq!(snapshot.svg_import_profile, SvgUnitProfile::Studio72);
            assert!(snapshot.diagnostic.is_some(), "{bytes}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bytes);
        }
        let mut unavailable = Preferences::load(None);
        assert_eq!(
            unavailable
                .set_display_units(DisplayUnits::In)
                .unwrap_err()
                .code,
            "settings_io_error"
        );
        assert_eq!(unavailable.snapshot().display_units, DisplayUnits::Mm);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn database_migrates_preferences_once_and_retains_both_settings() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/preferences-db-tests")
            .join(format!(
                "{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
        std::fs::create_dir_all(&dir).unwrap();
        let legacy = dir.join("legacy.json");
        let database = dir.join("library.sqlite3");
        let original = br#"{"schema_version":2,"svg_import_profile":"svg96","display_units":"in"}"#;
        std::fs::write(&legacy, original).unwrap();
        let mut preferences = Preferences::load_database(database.clone(), Some(legacy.clone()));
        assert_eq!(preferences.snapshot().display_units, DisplayUnits::In);
        preferences.set(SvgUnitProfile::Studio72).unwrap();
        assert_eq!(std::fs::read(&legacy).unwrap(), original);
        let restarted = Preferences::load_database(database, Some(legacy));
        assert_eq!(
            restarted.snapshot().svg_import_profile,
            SvgUnitProfile::Studio72
        );
        assert_eq!(restarted.snapshot().display_units, DisplayUnits::In);
        assert!(restarted.snapshot().diagnostic.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn recent_templates_survive_a_reload_newest_first() {
        let dir = directory();
        let path = dir.join("settings.json");
        let mut owner = Preferences::load(Some(path.clone()));
        let ids: Vec<&str> = (crate::templates::TEMPLATES.iter().take(8))
            .map(|t| t.id)
            .collect();
        for id in &ids {
            owner.use_template(id).unwrap();
        }
        owner.use_template(ids[4]).unwrap();
        let expected = [ids[4], ids[7], ids[6], ids[5], ids[3], ids[2]];
        assert_eq!(owner.snapshot().recent_templates, expected);
        assert_eq!(
            owner.use_template("no-such").unwrap_err().code,
            "invalid_arguments"
        );
        assert_eq!(
            Preferences::load(Some(path.clone()))
                .snapshot()
                .recent_templates,
            expected
        );
        // A renamed template is forgotten, not an error.
        std::fs::write(&path, format!(r#"{{"schema_version":2,"svg_import_profile":"svg96","display_units":"mm","recent_templates":["gone","{}"]}}"#, ids[0])).unwrap();
        let renamed = Preferences::load(Some(path));
        assert_eq!(renamed.snapshot().recent_templates, [ids[0]]);
        assert!(renamed.snapshot().diagnostic.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn favourite_fonts_are_starred_in_order_and_survive_a_restart() {
        let dir = directory();
        let path = dir.join("settings.json");
        let mut owner = Preferences::load(Some(path.clone()));
        owner.set_font_favorite("Arvo", true).unwrap();
        owner.set_font_favorite(" Lato ", true).unwrap();
        owner.set_font_favorite("Arvo", true).unwrap();
        assert_eq!(owner.snapshot().favorite_fonts, ["Lato", "Arvo"]);
        owner.set_font_favorite("Lato", false).unwrap();
        owner.set_display_units(DisplayUnits::In).unwrap();
        let restarted = Preferences::load(Some(path.clone()));
        assert_eq!(restarted.snapshot().favorite_fonts, ["Arvo"]);
        assert_eq!(restarted.snapshot().display_units, DisplayUnits::In);
        for family in ["", &"x".repeat(MAX_FAMILY_BYTES + 1)] {
            assert_eq!(
                owner.set_font_favorite(family, true).unwrap_err().code,
                "invalid_arguments"
            );
        }
        assert_eq!(
            owner.set_font_favorite("A\nB", true).unwrap_err().code,
            "invalid_arguments"
        );
        // The longest list, every name escaping to twice its length, still reloads.
        for index in 1..MAX_FAVORITE_FONTS {
            let name = format!("{index:02}{}", "\"".repeat(MAX_FAMILY_BYTES - 2));
            owner.set_font_favorite(&name, true).unwrap();
        }
        let full = Preferences::load(Some(path.clone()));
        assert_eq!(full.snapshot().favorite_fonts.len(), MAX_FAVORITE_FONTS);
        assert!(full.snapshot().diagnostic.is_none());
        assert_eq!(
            owner.set_font_favorite("One more", true).unwrap_err().code,
            "resource_limit"
        );
        std::fs::write(&path, br#"{"schema_version":2,"svg_import_profile":"svg96","display_units":"in","favorite_fonts":[""]}"#).unwrap();
        let invalid = Preferences::load(Some(path));
        assert!(invalid.snapshot().favorite_fonts.is_empty());
        assert!(invalid.snapshot().diagnostic.is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn shortcuts_persist_refuse_conflicts_and_reset() {
        let dir = directory();
        let path = dir.join("settings.json");
        let mut owner = Preferences::load(Some(path.clone()));
        let keys = |text: &str| Some(vec![Chord::parse(text).unwrap()]);
        owner
            .set_shortcut(Action::Duplicate, keys("ctrl-j"))
            .unwrap();
        let error = owner
            .set_shortcut(Action::Group, keys("ctrl-j"))
            .unwrap_err();
        assert_eq!(error.code, "shortcut_conflict");
        assert!(error.message.contains("Duplicate"), "{}", error.message);
        let restarted = Preferences::load(Some(path.clone())).snapshot();
        assert_eq!(restarted.shortcuts, owner.snapshot().shortcuts);
        assert_eq!(
            restarted.shortcuts[&Action::Duplicate],
            keys("ctrl-j").unwrap()
        );
        owner.reset_shortcuts().unwrap();
        assert!(
            Preferences::load(Some(path.clone()))
                .snapshot()
                .shortcuts
                .is_empty()
        );
        std::fs::write(&path, br#"{"schema_version":2,"svg_import_profile":"svg96","display_units":"in","shortcuts":{"cut":["ctrl-c"]}}"#).unwrap();
        let invalid = Preferences::load(Some(path)).snapshot();
        assert!(invalid.shortcuts.is_empty() && invalid.diagnostic.is_some());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn keymap_file_follows_changes_and_hand_edits_apply_on_reload() {
        let dir = directory();
        let keymap = dir.join("keymap.json");
        let load =
            || Preferences::load(Some(dir.join("prefs.json"))).with_keymap(Some(keymap.clone()));
        let keys = |text: &str| Some(vec![Chord::parse(text).unwrap()]);
        let mut owner = load();
        // No file until a shortcut changes.
        assert!(!keymap.exists());
        owner
            .set_shortcut(Action::Duplicate, keys("ctrl-j"))
            .unwrap();
        let text = std::fs::read_to_string(&keymap).unwrap();
        assert!(
            text.contains("\"edit.duplicate\": [\n    \"ctrl-j\""),
            "{text}"
        );
        // A hand edit applies on reload and wins at the next start.
        std::fs::write(
            &keymap,
            r#"{"edit.duplicate": ["ctrl-shift-j"], "object.group": []}"#,
        )
        .unwrap();
        let after = owner.reload_keymap().unwrap();
        assert_eq!(
            after.shortcuts[&Action::Duplicate],
            keys("ctrl-shift-j").unwrap()
        );
        assert!(after.shortcuts[&Action::Group].is_empty());
        assert_eq!(load().snapshot().shortcuts, after.shortcuts);
        // A broken or clashing file is refused and the shortcuts stay.
        for bad in [
            r#"{"edit.duplicate": ["ctrl-g"]}"#,
            r#"{"no.such": []}"#,
            "{",
        ] {
            std::fs::write(&keymap, bad).unwrap();
            let error = owner.reload_keymap().unwrap_err();
            assert_eq!(error.code, "invalid_keymap_file");
            assert_eq!(owner.snapshot().shortcuts, after.shortcuts);
        }
        assert!(
            load()
                .snapshot()
                .diagnostic
                .unwrap()
                .starts_with("Keymap file")
        );
        // An empty file means the defaults.
        std::fs::write(&keymap, "{}").unwrap();
        owner.reload_keymap().unwrap();
        assert!(owner.snapshot().shortcuts.is_empty());
    }

    #[test]
    fn bed_photo_corners_survive_a_restart_and_can_be_forgotten() {
        let dir = directory();
        let path = dir.join("settings.json");
        let mut owner = Preferences::load(Some(path.clone()));
        assert_eq!(owner.snapshot().bed_photo_corners, None);
        let point = |x, y| crate::model::Point { x, y };
        let corners = BedPhotoCorners {
            pixel_width: 80,
            pixel_height: 60,
            bed_width_mm: 300.0,
            bed_height_mm: 300.0,
            corners: [
                point(4., 3.),
                point(76., 3.),
                point(76., 57.),
                point(4., 57.),
            ],
            area: crate::bed_photo::BedRect {
                x: 0.0,
                y: 0.0,
                width: 300.0,
                height: 300.0,
            },
        };
        owner.set_bed_photo_corners(Some(corners)).unwrap();
        assert_eq!(
            Preferences::load(Some(path.clone()))
                .snapshot()
                .bed_photo_corners,
            Some(corners)
        );
        let mut bad = corners;
        bad.corners[0].x = f64::NAN;
        assert!(owner.set_bed_photo_corners(Some(bad)).is_err());
        owner.set_bed_photo_corners(None).unwrap();
        let stored: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(stored.get("bed_photo_corners").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn appearance_defaults_to_system_and_survives_a_restart() {
        let dir = directory();
        let path = dir.join("settings.json");
        let mut owner = Preferences::load(Some(path.clone()));
        assert_eq!(owner.snapshot().appearance, Appearance::System);
        owner.set_appearance(Appearance::Dark).unwrap();
        let stored: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(stored["appearance"], "dark");
        assert_eq!(
            Preferences::load(Some(path.clone())).snapshot().appearance,
            Appearance::Dark
        );
        owner.set_appearance(Appearance::System).unwrap();
        let stored: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(stored.get("appearance").is_none());
        assert_eq!(Appearance::Dark.next(), Appearance::System);
        std::fs::remove_dir_all(dir).unwrap();
    }
    #[test]
    fn display_units_format_and_parse_lengths() {
        use DisplayUnits::{In, Mm};
        for (units, mm, shown) in [
            (Mm, 25.4, "25.4"),
            (Mm, 100.0, "100"),
            (Mm, 1.23456, "1.23"),
            (Mm, -0.0001, "0"),
            (In, 25.4, "1"),
            (In, 31.75, "1.25"),
            (In, 2., "0.079"),
            (In, -76.2, "-3"),
            (In, 0.0001, "0"),
        ] {
            assert_eq!(units.format_length(mm), shown);
        }
        assert_eq!(Mm.label(), "mm");
        assert_eq!(In.label(), "in");
        assert_eq!(In.parse_length("1"), Some(25.4));
        assert_eq!(In.parse_length(" 0.25 "), Some(6.35));
        assert_eq!(In.parse_length("-.5"), Some(-12.7));
        assert_eq!(Mm.parse_length("+3.5"), Some(3.5));
        for refused in [
            "", "25.4mm", "1in", "1+1", "1e3", "inf", "NaN", "1,5", "-", ".",
        ] {
            assert_eq!(In.parse_length(refused), None, "{refused}");
            assert_eq!(Mm.parse_length(refused), None, "{refused}");
        }
        assert_eq!(In.convert_draft("0.2", Mm), "5.08");
        assert_eq!(In.convert_draft("0.015", Mm), "0.381");
        assert_eq!(Mm.convert_draft("10", In), "0.394");
        assert_eq!(Mm.convert_draft("26.250", Mm), "26.250");
        assert_eq!(In.convert_draft("-", Mm), "-");
        assert!((In.grid_mm() - 0.2 * 25.4).abs() < 1e-12);
    }
    #[test]
    fn preferences_config_paths_are_absolute_and_narrow() {
        let xdg = std::env::temp_dir().join("xdg");
        let default = std::env::temp_dir().join("config");
        let file = "lasercraft/svg-import-preference.json";
        assert_eq!(
            configuration_path(Some(xdg.clone().into()), Some(default.clone())).unwrap(),
            xdg.join(file)
        );
        assert_eq!(
            configuration_path(Some("relative".into()), Some(default.clone())).unwrap(),
            default.join(file)
        );
        assert!(configuration_path(None, None).is_none());
    }
}
