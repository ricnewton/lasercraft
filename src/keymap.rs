//! The action registry: every named editor action with its stable id, label,
//! category, the key context it works in and its default key chords, plus the
//! owner's overrides and conflict checks. Shortcuts, menus, the command
//! palette, tooltips and the cheat sheet all read from here. GPUI-free; the
//! app turns a key press into a [`Chord`] and asks [`Keymap::action`]. Escape
//! and the arrow-key nudges stay fixed.
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fmt};

/// Most chords one action can have.
pub const MAX_CHORDS: usize = 4;

/// Where an action is grouped in menus, the palette and the cheat sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    File,
    Edit,
    Object,
    Arrange,
    Text,
    View,
    Tools,
    Device,
    Settings,
    Help,
}
impl Category {
    pub const ALL: &[Category] = &[
        Self::File,
        Self::Edit,
        Self::Object,
        Self::Arrange,
        Self::Text,
        Self::View,
        Self::Tools,
        Self::Device,
        Self::Settings,
        Self::Help,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Edit => "Edit",
            Self::Object => "Object",
            Self::Arrange => "Arrange",
            Self::Text => "Text",
            Self::View => "View",
            Self::Tools => "Tools",
            Self::Device => "Device",
            Self::Settings => "Settings",
            Self::Help => "Help",
        }
    }
}

/// Which focus a key binding needs. A key press is offered to the innermost
/// focused layer first (menu, palette, dialog, text field), and only reaches
/// these contexts when that layer lets it through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyContext {
    /// Works everywhere in the editor, even while typing in a field.
    Global,
    /// The editor owns the keyboard: no field or text draft is being typed in.
    Editor,
    /// The canvas has focus (single-letter tool keys).
    Canvas,
}
impl KeyContext {
    pub fn label(self) -> &'static str {
        match self {
            Self::Global => "Anywhere",
            Self::Editor => "Editor",
            Self::Canvas => "Canvas",
        }
    }
}

macro_rules! actions {
    ($($variant:ident $name:literal [$($alias:literal),*] $label:literal
        $category:ident $context:ident [$($key:literal),*],)*) => {
        #[derive(
            Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash,
            Serialize, Deserialize, schemars::JsonSchema,
        )]
        pub enum Action { $(#[serde(rename = $name $(, alias = $alias)*)] $variant),* }
        impl Action {
            /// Every action, in the order menus and the shortcut list show them.
            pub const ALL: &[Action] = &[$(Action::$variant),*];
            /// Stable id such as `edit.undo`.
            pub fn name(self) -> &'static str { match self { $(Action::$variant => $name),* } }
            pub fn label(self) -> &'static str { match self { $(Action::$variant => $label),* } }
            pub fn category(self) -> Category {
                match self { $(Action::$variant => Category::$category),* }
            }
            pub fn context(self) -> KeyContext {
                match self { $(Action::$variant => KeyContext::$context),* }
            }
            pub fn default_keys(self) -> &'static [&'static str] {
                match self { $(Action::$variant => &[$($key),*]),* }
            }
            /// The action with this id (or a pre-registry name such as `undo`).
            pub fn from_name(name: &str) -> Option<Self> {
                match name {
                    $($name $(| $alias)* => Some(Action::$variant),)*
                    _ => None,
                }
            }
        }
    };
}
actions! {
    NewProject "file.new" ["new_project"] "New project" File Global ["ctrl-n"],
    OpenProject "file.open" ["open_project"] "Open…" File Global ["ctrl-o"],
    SaveProject "file.save" ["save_project"] "Save project" File Global ["ctrl-s"],
    SaveProjectAs "file.save_as" ["save_project_as"] "Save as…" File Global ["ctrl-shift-s"],
    Import "file.import" [] "Import…" File Editor ["ctrl-i"],
    Templates "file.templates" [] "Templates…" File Editor [],
    ExportSvg "file.export_svg" [] "Export SVG…" File Editor ["ctrl-e"],
    CloseProject "file.close" ["close_project"] "Close project" File Global ["ctrl-w"],
    NextProject "file.next_tab" ["next_project"] "Next project tab" File Global ["ctrl-tab"],
    PreviousProject "file.previous_tab" ["previous_project"] "Previous project tab" File Global ["ctrl-shift-tab"],
    Undo "edit.undo" ["undo"] "Undo" Edit Editor ["ctrl-z"],
    Redo "edit.redo" ["redo"] "Redo" Edit Editor ["ctrl-y", "ctrl-shift-z"],
    Cut "edit.cut" ["cut"] "Cut" Edit Editor ["ctrl-x"],
    Copy "edit.copy" ["copy"] "Copy" Edit Editor ["ctrl-c"],
    Paste "edit.paste" ["paste"] "Paste" Edit Editor ["ctrl-v"],
    CopySettings "edit.copy_settings" ["copy_settings"] "Copy processing settings" Edit Editor ["ctrl-alt-c"],
    PasteSettings "edit.paste_settings" ["paste_settings"] "Paste processing settings" Edit Editor ["ctrl-alt-v"],
    SelectAll "edit.select_all" ["select_all"] "Select all" Edit Editor ["ctrl-a"],
    SelectSameKind "edit.select_same_kind" [] "Select same kind" Edit Editor [],
    SelectSameOperation "edit.select_same_operation" [] "Select same operation" Edit Editor [],
    SelectSameSettings "edit.select_same_settings" [] "Select same settings" Edit Editor [],
    Duplicate "edit.duplicate" ["duplicate"] "Duplicate" Edit Editor ["ctrl-d"],
    Delete "edit.delete" ["delete"] "Delete" Edit Editor ["delete", "backspace"],
    DeleteDuplicates "edit.delete_duplicates" [] "Delete duplicates" Edit Editor [],
    Group "object.group" ["group"] "Group" Object Editor ["ctrl-g"],
    Ungroup "object.ungroup" ["ungroup"] "Ungroup" Object Editor ["ctrl-shift-g"],
    FlipHorizontal "object.flip_horizontal" ["flip_horizontal"] "Flip horizontal" Object Editor ["shift-h"],
    FlipVertical "object.flip_vertical" ["flip_vertical"] "Flip vertical" Object Editor ["shift-v"],
    CombineUnion "object.combine_union" ["combine_union"] "Combine: union" Object Editor ["shift-alt-u"],
    CombineSubtract "object.combine_subtract" ["combine_subtract"] "Combine: subtract" Object Editor ["shift-alt-s"],
    CombineIntersect "object.combine_intersect" ["combine_intersect"] "Combine: intersect" Object Editor ["shift-alt-i"],
    CombineExclude "object.combine_exclude" ["combine_exclude"] "Combine: exclude" Object Editor ["shift-alt-e"],
    CombineRemoveOverlap "object.combine_remove_overlap" ["combine_remove_overlap"] "Combine: remove overlap" Object Editor ["shift-alt-r"],
    GridArray "object.grid_array" [] "Grid array…" Object Editor [],
    CircularArray "object.circular_array" [] "Circular array…" Object Editor [],
    MakeClippingMask "object.make_clipping_mask" [] "Make clipping mask" Object Editor [],
    ReleaseClippingMask "object.release_clipping_mask" [] "Release clipping mask" Object Editor [],
    TraceImage "object.trace_image" [] "Trace image…" Object Editor [],
    CropImage "object.crop_image" [] "Crop image…" Object Editor [],
    ToggleLocked "object.toggle_locked" ["toggle_locked"] "Lock or unlock" Object Editor ["ctrl-alt-l"],
    ToggleHidden "object.toggle_hidden" ["toggle_hidden"] "Hide or show" Object Editor ["ctrl-alt-h"],
    BringToFront "arrange.bring_to_front" [] "Bring to front" Arrange Editor ["ctrl-shift-]"],
    BringForward "arrange.bring_forward" [] "Bring forward" Arrange Editor ["ctrl-]"],
    SendBackward "arrange.send_backward" [] "Send backward" Arrange Editor ["ctrl-["],
    SendToBack "arrange.send_to_back" [] "Send to back" Arrange Editor ["ctrl-shift-["],
    AlignLeft "arrange.align_left" ["align_left"] "Align left" Arrange Editor ["ctrl-shift-l"],
    AlignHorizontalCenter "arrange.align_horizontal_center" ["align_horizontal_center"] "Align horizontal centers" Arrange Editor ["ctrl-shift-e"],
    AlignRight "arrange.align_right" ["align_right"] "Align right" Arrange Editor ["ctrl-shift-r"],
    AlignTop "arrange.align_top" ["align_top"] "Align top" Arrange Editor ["ctrl-shift-alt-t"],
    AlignVerticalCenter "arrange.align_vertical_center" ["align_vertical_center"] "Align vertical centers" Arrange Editor ["ctrl-shift-m"],
    AlignBottom "arrange.align_bottom" ["align_bottom"] "Align bottom" Arrange Editor ["ctrl-shift-b"],
    AlignCenter "arrange.align_center" ["align_center"] "Align centers" Arrange Editor ["ctrl-shift-alt-m"],
    DistributeHorizontally "arrange.distribute_horizontally" ["distribute_horizontally"] "Distribute horizontally" Arrange Editor ["ctrl-shift-h"],
    DistributeVertically "arrange.distribute_vertically" ["distribute_vertically"] "Distribute vertically" Arrange Editor ["ctrl-shift-v"],
    DistributeHorizontalCenters "arrange.distribute_horizontal_centers" [] "Distribute horizontal centers" Arrange Editor [],
    DistributeVerticalCenters "arrange.distribute_vertical_centers" [] "Distribute vertical centers" Arrange Editor [],
    CenterOnBed "arrange.center_on_bed" [] "Center on bed" Arrange Editor [],
    FitToBed "arrange.fit_to_bed" [] "Fit to bed" Arrange Editor [],
    AlignToBed "arrange.align_to_bed" [] "Align to the bed" Arrange Editor [],
    ConvertToPath "text.convert_to_path" [] "Convert to path" Text Editor [],
    SplitText "text.split" [] "Split text" Text Editor [],
    AttachTextToPath "text.attach_to_path" [] "Attach text to path" Text Editor [],
    DetachTextFromPath "text.detach_from_path" [] "Detach text from path" Text Editor [],
    ZoomIn "view.zoom_in" [] "Zoom in" View Editor ["ctrl-="],
    ZoomOut "view.zoom_out" [] "Zoom out" View Editor ["ctrl--"],
    FitView "view.fit" [] "Fit bed in view" View Editor ["ctrl-0"],
    SnapObjects "view.snap_objects" ["snap_objects"] "Auto-snapping" View Editor ["ctrl-r"],
    SnapGrid "view.snap_grid" [] "Snap to grid" View Editor [],
    DisplayUnits "view.units" [] "Switch mm / inches" View Editor [],
    ObjectsPanel "view.objects_panel" [] "Objects panel" View Editor ["ctrl-b"],
    PropertiesPanel "view.properties_panel" [] "Properties panel" View Editor ["ctrl-alt-b"],
    HistoryPanel "view.history_panel" [] "History panel" View Editor [],
    DockSelectionToolbar "view.dock_selection_toolbar" [] "Dock selection toolbar at the top" View Editor [],
    TabsBesideMenus "view.tabs_beside_menus" [] "Project tabs beside the menus" View Editor [],
    SwapPanels "view.swap_panels" [] "Swap side panels" View Editor [],
    ResetLayout "view.reset_layout" [] "Reset panel layout" View Editor [],
    CompactLayout "view.compact_layout" [] "Compact layout for small windows" View Editor [],
    WideLayout "view.wide_layout" [] "Wide layout for big screens" View Editor [],
    EditMenu "view.edit_menu" ["edit_menu"] "Open the Edit menu" View Global ["alt-e"],
    ShowMenuBar "view.menu_bar" [] "Open the menu bar" View Global ["f10"],
    TextTool "tools.text" ["text_tool"] "Text tool" Tools Canvas ["t"],
    RectangleTool "tools.rectangle" ["rectangle_tool"] "Rectangle tool" Tools Canvas ["r"],
    CircleTool "tools.circle" ["circle_tool"] "Circle tool" Tools Canvas ["c"],
    LineTool "tools.line" ["line_tool"] "Line tool" Tools Canvas ["l"],
    MeasureTool "tools.measure" ["measure_tool"] "Measure tool" Tools Canvas ["m"],
    PenTool "tools.pen" ["pen_tool"] "Pen tool" Tools Canvas ["p"],
    ConnectDevice "device.connect" [] "Connect device…" Device Editor [],
    MoveHead "device.move_head" [] "Move head" Device Editor [],
    HomeDevice "device.home" [] "Home the laser" Device Editor [],
    MarkArea "device.mark_area" [] "Mark area…" Device Editor [],
    MaterialTest "device.material_test" [] "Material test grid…" Device Editor [],
    Preview "device.preview" [] "Preview" Device Editor [],
    Framing "device.framing" [] "Framing" Device Editor [],
    Process "device.process" [] "Process…" Device Editor [],
    SvgImportScale "settings.svg_import_scale" [] "SVG import scale: 72 or 96 px/in" Settings Editor [],
    Autosave "settings.autosave" [] "Autosave" Settings Editor [],
    MaterialLibrary "settings.material_library" [] "Material library" Settings Editor [],
    EditShortcuts "settings.keyboard_shortcuts" [] "Edit keyboard shortcuts…" Settings Global ["ctrl-k ctrl-s"],
    CommandPalette "help.command_palette" [] "Show all commands" Help Global ["ctrl-shift-p", "f1"],
    QuickOpen "help.quick_open" [] "Go to object, layer or project…" Help Global ["ctrl-p"],
    ShortcutCheatSheet "help.shortcut_cheat_sheet" [] "Keyboard shortcuts cheat sheet" Help Global ["ctrl-/"],
}
impl Action {
    /// Whether only a person may run it: it leads to laser output, so
    /// attached CLI and MCP sessions are refused.
    pub fn person_only(self) -> bool {
        matches!(self, Self::Process | Self::Framing | Self::MarkArea)
    }
    /// Whether holding the keys repeats the action.
    pub fn repeats(self) -> bool {
        matches!(
            self,
            Self::Undo | Self::Redo | Self::NextProject | Self::PreviousProject
        )
    }
}

/// One key with modifiers, written `ctrl-shift-alt-super-<key>`, optionally
/// followed by a second key press: `ctrl-k ctrl-s`.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Chord {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub super_key: bool,
    /// Lower case key name, such as `g`, `delete` or `tab`.
    pub key: String,
    /// The second key press of a two-step chord.
    pub then: Option<Box<Chord>>,
}
const RESERVED: [&str; 5] = ["escape", "left", "right", "up", "down"];
const MODIFIER_KEYS: [&str; 8] = [
    "ctrl", "control", "shift", "alt", "super", "cmd", "platform", "function",
];
impl Chord {
    /// The chord a key press makes, or `None` for a modifier on its own.
    pub fn pressed(key: &str, ctrl: bool, shift: bool, alt: bool, super_key: bool) -> Option<Self> {
        let key = key.to_ascii_lowercase();
        (!key.is_empty() && !MODIFIER_KEYS.contains(&key.as_str())).then_some(Self {
            ctrl,
            shift,
            alt,
            super_key,
            key,
            then: None,
        })
    }
    /// The first key press of a two-step chord, alone.
    pub fn first(&self) -> Self {
        Self {
            then: None,
            ..self.clone()
        }
    }
    /// This key press followed by `next`.
    pub fn followed_by(&self, next: Self) -> Self {
        Self {
            then: Some(Box::new(next.first())),
            ..self.first()
        }
    }
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut steps = text.split_whitespace();
        let (Some(first), second, None) = (steps.next(), steps.next(), steps.next()) else {
            return Err(format!(
                "\"{text}\" is not a key chord such as ctrl-shift-g or ctrl-k ctrl-s"
            ));
        };
        let chord = Self::parse_one(first)?;
        match second {
            Some(second) => Ok(chord.followed_by(Self::parse_one(second)?)),
            None => Ok(chord),
        }
    }
    fn parse_one(text: &str) -> Result<Self, String> {
        let lower = text.trim().to_ascii_lowercase();
        let mut chord = Self::default();
        let mut rest = lower.as_str();
        loop {
            let flag = if let Some(r) = rest.strip_prefix("ctrl-") {
                rest = r;
                &mut chord.ctrl
            } else if let Some(r) = rest.strip_prefix("shift-") {
                rest = r;
                &mut chord.shift
            } else if let Some(r) = rest.strip_prefix("alt-") {
                rest = r;
                &mut chord.alt
            } else if let Some(r) = rest.strip_prefix("super-") {
                rest = r;
                &mut chord.super_key
            } else {
                break;
            };
            *flag = true;
        }
        // One printable character, or a named key such as `delete` or `f1`.
        let named = rest.len() <= 16 && rest.chars().all(|c| c.is_ascii_alphanumeric());
        let single = rest.len() == 1 && rest.chars().all(|c| c.is_ascii_graphic());
        if !(named || single) || rest.is_empty() || MODIFIER_KEYS.contains(&rest) {
            return Err(format!(
                "\"{text}\" is not a key chord such as ctrl-shift-g"
            ));
        }
        if RESERVED.contains(&rest) {
            return Err(format!("{rest} is reserved for cancelling and nudging"));
        }
        chord.key = rest.into();
        Ok(chord)
    }
    /// Readable form for menus and the shortcut list, such as `Ctrl+Shift+G`.
    pub fn label(&self) -> String {
        let mut out = String::new();
        // On macOS Command plays Ctrl's part and Control plays Super's.
        let (ctrl, super_key) = if cfg!(target_os = "macos") {
            ("Cmd+", "Ctrl+")
        } else {
            ("Ctrl+", "Super+")
        };
        for (on, name) in [
            (self.ctrl, ctrl),
            (self.shift, "Shift+"),
            (
                self.alt,
                if cfg!(target_os = "macos") {
                    "Option+"
                } else {
                    "Alt+"
                },
            ),
            (self.super_key, super_key),
        ] {
            if on {
                out.push_str(name);
            }
        }
        let mut chars = self.key.chars();
        if let Some(first) = chars.next() {
            out.extend(first.to_uppercase());
            out.push_str(chars.as_str());
        }
        if let Some(then) = &self.then {
            out.push(' ');
            out.push_str(&then.label());
        }
        out
    }
}
impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        for (on, name) in [
            (self.ctrl, "ctrl-"),
            (self.shift, "shift-"),
            (self.alt, "alt-"),
            (self.super_key, "super-"),
        ] {
            if on {
                f.write_str(name)?;
            }
        }
        f.write_str(&self.key)?;
        match &self.then {
            Some(then) => write!(f, " {then}"),
            None => Ok(()),
        }
    }
}
impl TryFrom<String> for Chord {
    type Error = String;
    fn try_from(text: String) -> Result<Self, String> {
        Self::parse(&text)
    }
}
impl From<Chord> for String {
    fn from(chord: Chord) -> Self {
        chord.to_string()
    }
}

/// Actions whose keys differ from their defaults.
pub type Overrides = BTreeMap<Action, Vec<Chord>>;

/// A chord already bound to another action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub chord: Chord,
    pub action: Action,
}
impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(
            f,
            "{} is already the shortcut for {} ({})",
            self.chord.label(),
            self.action.label(),
            self.action.context().label()
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keymap {
    overrides: Overrides,
}
impl Keymap {
    /// Applies all saved overrides, then refuses the map if any two actions
    /// share a chord (checked on the whole map, so swaps are allowed).
    pub fn new(overrides: &Overrides) -> Result<Self, String> {
        let map = overrides
            .iter()
            .try_fold(Self::default(), |map, (action, keys)| {
                map.bind(*action, Some(keys.clone()))
            })?;
        match Action::ALL
            .iter()
            .find_map(|action| map.conflict(*action, &map.keys(*action)))
        {
            Some(conflict) => Err(conflict.to_string()),
            None => Ok(map),
        }
    }
    pub fn overrides(&self) -> &Overrides {
        &self.overrides
    }
    pub fn keys(&self, action: Action) -> Vec<Chord> {
        self.overrides.get(&action).cloned().unwrap_or_else(|| {
            action
                .default_keys()
                .iter()
                .map(|key| Chord::parse(key).expect("default chord"))
                .collect()
        })
    }
    pub fn action(&self, chord: &Chord) -> Option<Action> {
        Action::ALL
            .iter()
            .copied()
            .find(|action| self.keys(*action).contains(chord))
    }
    /// Whether `chord` starts a two-step chord, so the app waits for the
    /// second key instead of running anything.
    pub fn starts_sequence(&self, chord: &Chord) -> bool {
        chord.then.is_none()
            && Action::ALL.iter().any(|action| {
                self.keys(*action)
                    .iter()
                    .any(|key| key.then.is_some() && key.first() == *chord)
            })
    }
    /// The action already bound to `chord`, or to a chord that clashes with
    /// it because one starts the other (`ctrl-k` and `ctrl-k ctrl-s`).
    fn clash(&self, chord: &Chord) -> Option<Action> {
        self.action(chord).or_else(|| {
            Action::ALL.iter().copied().find(|action| {
                self.keys(*action).iter().any(|key| {
                    (key.then.is_some() != chord.then.is_some()) && key.first() == chord.first()
                })
            })
        })
    }
    /// The first of `keys` another action already uses.
    pub fn conflict(&self, action: Action, keys: &[Chord]) -> Option<Conflict> {
        keys.iter().find_map(|chord| {
            self.clash(chord)
                .filter(|other| *other != action)
                .map(|other| Conflict {
                    chord: chord.clone(),
                    action: other,
                })
        })
    }
    /// The keymap with `action` bound to `keys`, or to its defaults for `None`.
    pub fn with(&self, action: Action, keys: Option<Vec<Chord>>) -> Result<Self, String> {
        let next = self.bind(action, keys)?;
        match self.conflict(action, &next.keys(action)) {
            Some(conflict) => Err(conflict.to_string()),
            None => Ok(next),
        }
    }
    /// `with` without the conflict check.
    fn bind(&self, action: Action, keys: Option<Vec<Chord>>) -> Result<Self, String> {
        let mut keys = keys.unwrap_or_else(|| Self::default().keys(action));
        let mut seen = Vec::new();
        keys.retain(|chord| {
            let fresh = !seen.contains(chord);
            seen.push(chord.clone());
            fresh
        });
        if keys.len() > MAX_CHORDS {
            return Err(format!(
                "{} can have at most {MAX_CHORDS} shortcuts",
                action.label()
            ));
        }
        let mut next = self.clone();
        if keys == Self::default().keys(action) {
            next.overrides.remove(&action);
        } else {
            next.overrides.insert(action, keys);
        }
        Ok(next)
    }
}

/// How well `query` matches `text` for the command palette: every query
/// character must appear in order (case ignored, spaces in the query
/// skipped). Higher is better; runs of characters and word starts score more.
pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    let text: Vec<char> = text.to_lowercase().chars().collect();
    let mut score = 0;
    let mut at = 0;
    let mut previous: Option<usize> = None;
    for wanted in query.to_lowercase().chars().filter(|c| !c.is_whitespace()) {
        let found = at + text[at..].iter().position(|c| *c == wanted)?;
        score += 1;
        if previous.is_some_and(|p| p + 1 == found) {
            score += 5;
        }
        if found == 0 || !text[found - 1].is_alphanumeric() {
            score += 8;
        }
        score -= (found - at).min(10) as i32 / 3;
        previous = Some(found);
        at = found + 1;
    }
    Some(score)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn chord(text: &str) -> Chord {
        Chord::parse(text).unwrap()
    }
    #[test]
    fn saved_swaps_load_whatever_the_order() {
        let map = Keymap::default()
            .with(Action::Group, Some(vec![chord("ctrl-j")]))
            .unwrap()
            .with(Action::Duplicate, Some(vec![chord("ctrl-g")]))
            .unwrap();
        let loaded = Keymap::new(map.overrides()).unwrap();
        assert_eq!(loaded, map);
        assert_eq!(loaded.action(&chord("ctrl-g")), Some(Action::Duplicate));
        let clash = Overrides::from([(Action::Duplicate, vec![chord("ctrl-g")])]);
        assert!(Keymap::new(&clash).is_err());
    }
    #[test]
    fn chords_parse_format_and_label() {
        let c = chord(" Alt-CTRL-shift-G ");
        assert!(c.ctrl && c.shift && c.alt && !c.super_key);
        assert_eq!(c.to_string(), "ctrl-shift-alt-g");
        let mac = cfg!(target_os = "macos");
        let label = if mac {
            "Cmd+Shift+Option+G"
        } else {
            "Ctrl+Shift+Alt+G"
        };
        assert_eq!(c.label(), label);
        assert_eq!(chord("ctrl--").key, "-");
        let label = if mac { "Ctrl+Delete" } else { "Super+Delete" };
        assert_eq!(chord("super-delete").label(), label);
        assert_eq!(
            chord("ctrl-tab"),
            Chord::pressed("Tab", true, false, false, false).unwrap()
        );
        assert_eq!(Chord::pressed("shift", false, true, false, false), None);
        for bad in [
            "",
            "ctrl-",
            "ctrl-shift",
            "ctrl-a b c",
            "ctrl-k escape",
            "hyper-x",
            "escape",
            "shift-left",
        ] {
            assert!(Chord::parse(bad).is_err(), "{bad}");
        }
        let json = serde_json::to_string(&c).unwrap();
        assert_eq!(json, "\"ctrl-shift-alt-g\"");
        assert_eq!(serde_json::from_str::<Chord>(&json).unwrap(), c);
        assert!(serde_json::from_str::<Chord>("\"escape\"").is_err());
    }
    #[test]
    fn two_step_chords_parse_and_clash_with_their_first_key() {
        let save = chord("ctrl-k  ctrl-S");
        assert_eq!(save.to_string(), "ctrl-k ctrl-s");
        let label = if cfg!(target_os = "macos") {
            "Cmd+K Cmd+S"
        } else {
            "Ctrl+K Ctrl+S"
        };
        assert_eq!(save.label(), label);
        assert_eq!(chord("ctrl-k").followed_by(chord("ctrl-s")), save);
        let json = serde_json::to_string(&save).unwrap();
        assert_eq!(serde_json::from_str::<Chord>(&json).unwrap(), save);
        let map = Keymap::default();
        assert!(map.starts_sequence(&chord("ctrl-k")));
        assert!(!map.starts_sequence(&chord("ctrl-s")));
        assert_eq!(map.action(&save), Some(Action::EditShortcuts));
        assert_eq!(map.action(&chord("ctrl-k")), None);
        assert!(
            map.with(Action::Group, Some(vec![chord("ctrl-k")]))
                .is_err()
        );
        assert!(
            map.with(Action::Group, Some(vec![chord("ctrl-k ctrl-g")]))
                .is_ok()
        );
        assert!(
            map.with(Action::Duplicate, Some(vec![chord("ctrl-g ctrl-g")]))
                .is_err()
        );
    }
    #[test]
    fn registry_ids_are_unique_dotted_and_accept_old_names() {
        let mut ids = Vec::new();
        for action in Action::ALL {
            let id = action.name();
            let (category, rest) = id.split_once('.').expect("dotted id");
            assert_eq!(category, format!("{:?}", action.category()).to_lowercase());
            assert!(!rest.is_empty() && !action.label().is_empty());
            assert_eq!(Action::from_name(id), Some(*action));
            assert_eq!(serde_json::to_string(action).unwrap(), format!("\"{id}\""));
            ids.push(id);
        }
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), Action::ALL.len());
        // Saved overrides from before the registry keep loading.
        let old: Overrides = serde_json::from_str(r#"{"duplicate":["ctrl-j"]}"#).unwrap();
        assert_eq!(old[&Action::Duplicate], [chord("ctrl-j")]);
        assert_eq!(Action::from_name("text_tool"), Some(Action::TextTool));
        assert_eq!(Action::from_name("edit.nothing"), None);
    }
    #[test]
    fn fuzzy_scores_prefer_word_starts_and_runs() {
        assert!(fuzzy_score("xyz", "Undo").is_none());
        assert!(fuzzy_score("", "Undo").is_some());
        let group = fuzzy_score("grp", "Object: Group").unwrap();
        assert!(group > fuzzy_score("grp", "Edit: Paste processing settings").unwrap_or(-99));
        assert_eq!(
            fuzzy_score("al le", "Arrange: Align left"),
            fuzzy_score("alle", "Arrange: Align left")
        );
        assert!(
            fuzzy_score("undo", "Edit: Undo").unwrap()
                > fuzzy_score("undo", "Edit: Duplicate and nudge objects").unwrap_or(-99)
        );
    }
    #[test]
    fn defaults_are_valid_and_distinct() {
        let map = Keymap::default();
        let mut all = Vec::new();
        for action in Action::ALL {
            for key in map.keys(*action) {
                assert_eq!(map.action(&key), Some(*action), "{key}");
                all.push(key);
            }
        }
        let count = all.len();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), count);
        assert_eq!(Keymap::new(&Overrides::new()).unwrap(), map);
    }
    #[test]
    fn overrides_refuse_conflicts_and_reset() {
        let map = Keymap::default();
        assert_eq!(
            map.with(Action::Duplicate, Some(vec![chord("ctrl-g")]))
                .unwrap_err(),
            format!(
                "{} is already the shortcut for Group (Editor)",
                chord("ctrl-g").label()
            )
        );
        let map = map
            .with(
                Action::Duplicate,
                Some(vec![chord("ctrl-j"), chord("ctrl-j")]),
            )
            .unwrap();
        assert_eq!(map.keys(Action::Duplicate), [chord("ctrl-j")]);
        assert_eq!(map.action(&chord("ctrl-j")), Some(Action::Duplicate));
        assert_eq!(map.action(&chord("ctrl-d")), None);
        // A freed default can be taken; resetting its owner then conflicts.
        let map = map
            .with(Action::Group, Some(vec![chord("ctrl-d")]))
            .unwrap();
        assert!(map.with(Action::Duplicate, None).is_err());
        let map = map.with(Action::Group, None).unwrap();
        let map = map.with(Action::Duplicate, None).unwrap();
        assert_eq!(map, Keymap::default());
        // Unbinding and binding back to the defaults keeps only real changes.
        let map = map.with(Action::Delete, Some(vec![])).unwrap();
        assert_eq!(map.action(&chord("delete")), None);
        assert!(
            map.with(Action::Undo, Some(vec![chord("a")]))
                .unwrap()
                .with(Action::Undo, Some(vec![chord("ctrl-z")]))
                .unwrap()
                .overrides()
                .keys()
                .eq([&Action::Delete])
        );
        let five = ["f1", "f2", "f3", "f4", "f5"].map(chord).to_vec();
        assert!(map.with(Action::Undo, Some(five)).is_err());
        let mut saved = Overrides::new();
        saved.insert(Action::Cut, vec![chord("ctrl-c")]);
        assert!(Keymap::new(&saved).is_err());
    }
}
